use pocketcam_core::FRAME_PIPE_NAME;
use pocketcam_core::frame_ipc::{FramePollRequest, FrameResponseHeader};
use std::io::{Read, Write};
use std::os::windows::io::FromRawHandle;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{FlushFileBuffers, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::core::{PCWSTR, w};

#[derive(Default)]
pub struct SharedFrameSlot {
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    pub nv12: Vec<u8>,
}

pub struct FramePipeServer {
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl FramePipeServer {
    pub fn start(slot: Arc<Mutex<SharedFrameSlot>>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let handle = thread::spawn(move || {
            run_pipe_loop(slot, stop_flag);
        });
        Self {
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for FramePipeServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake any blocking ConnectNamedPipe by briefly dialing the pipe
        let _ = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(FRAME_PIPE_NAME);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn run_pipe_loop(slot: Arc<Mutex<SharedFrameSlot>>, stop: Arc<AtomicBool>) {
    let pipe_name: Vec<u16> = format!("{FRAME_PIPE_NAME}\0").encode_utf16().collect();
    // Allow FrameServer (LocalService / AppContainer / Everyone) in Session 0 to connect.
    let sddl = w!("D:(A;;GA;;;WD)(A;;GA;;;AC)");

    while !stop.load(Ordering::SeqCst) {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl,
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
        };
        if ok.is_err() {
            thread::sleep(std::time::Duration::from_millis(200));
            continue;
        }

        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };

        let pipe = unsafe {
            CreateNamedPipeW(
                PCWSTR(pipe_name.as_ptr()),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                4 * 1024 * 1024,
                4096,
                0,
                Some(&sa),
            )
        };
        unsafe {
            let _ = LocalFree(Some(windows::Win32::Foundation::HLOCAL(sd.0)));
        }

        if pipe == INVALID_HANDLE_VALUE || pipe.is_invalid() {
            thread::sleep(std::time::Duration::from_millis(200));
            continue;
        }

        let connected = unsafe { ConnectNamedPipe(pipe, None) };
        let is_connected = connected.is_ok()
            || unsafe { windows::Win32::Foundation::GetLastError() }
                == windows::Win32::Foundation::ERROR_PIPE_CONNECTED;

        if !is_connected || stop.load(Ordering::SeqCst) {
            unsafe { let _ = CloseHandle(pipe); }
            continue;
        }

        let pipe_raw = pipe.0 as isize;
        let slot_clone = slot.clone();
        let stop_clone = stop.clone();
        thread::spawn(move || {
            serve_pipe_client(HANDLE(pipe_raw as *mut _), slot_clone, stop_clone);
        });
    }
}

fn serve_pipe_client(pipe: HANDLE, slot: Arc<Mutex<SharedFrameSlot>>, stop: Arc<AtomicBool>) {
    let mut file = unsafe { std::fs::File::from_raw_handle(pipe.0) };
    let mut req_buf = [0u8; 16];

    while !stop.load(Ordering::SeqCst) {
        if file.read_exact(&mut req_buf).is_err() {
            break;
        }
        let req = FramePollRequest::from_bytes(req_buf);
        let (hdr, payload): (FrameResponseHeader, Option<Vec<u8>>) = {
            let guard = slot.lock().unwrap();
            if guard.seq == 0 || guard.nv12.is_empty() {
                (
                    FrameResponseHeader {
                        seq: 0,
                        width: 0,
                        height: 0,
                        data_len: 0,
                    },
                    None,
                )
            } else if guard.seq == req.last_seq {
                (
                    FrameResponseHeader {
                        seq: guard.seq,
                        width: guard.width,
                        height: guard.height,
                        data_len: 0,
                    },
                    None,
                )
            } else {
                (
                    FrameResponseHeader {
                        seq: guard.seq,
                        width: guard.width,
                        height: guard.height,
                        data_len: guard.nv12.len() as u32,
                    },
                    Some(guard.nv12.clone()),
                )
            }
        };

        if hdr.write_to(&mut file).is_err() {
            break;
        }
        if let Some(bytes) = payload {
            if file.write_all(&bytes).is_err() {
                break;
            }
        }
    }

    unsafe {
        let _ = FlushFileBuffers(HANDLE(std::os::windows::io::AsRawHandle::as_raw_handle(&file)));
        let _ = DisconnectNamedPipe(HANDLE(std::os::windows::io::AsRawHandle::as_raw_handle(&file)));
    }
}
