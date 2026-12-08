use pocketcam_core::{VCAM_CLSID_STR, VCAM_FRIENDLY_NAME};
use std::path::PathBuf;
use windows::Win32::Media::MediaFoundation::{
    IMFVirtualCamera, MFCreateVirtualCamera, MFStartup, MFShutdown, MFVirtualCameraAccess_CurrentUser,
    MFVirtualCameraLifetime_Session, MFVirtualCameraType_SoftwareCameraSource, MF_VERSION,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegOpenKeyExW};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

pub struct VirtualCameraController {
    vcam: Option<IMFVirtualCamera>,
}

impl VirtualCameraController {
    pub fn new() -> Self {
        Self { vcam: None }
    }

    pub fn is_active(&self) -> bool {
        self.vcam.is_some()
    }

    pub fn start(&mut self) -> Result<(), String> {
        if self.vcam.is_some() {
            return Ok(());
        }
        if !is_vcam_dll_registered() {
            return Err(
                "Virtual Camera COM DLL is not registered yet. Click 'Register Virtual Camera (Admin)' first."
                    .into(),
            );
        }

        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, 0).map_err(|e| format!("MFStartup: {e}"))?;

            let friendly = HSTRING::from(VCAM_FRIENDLY_NAME);
            let clsid = HSTRING::from(VCAM_CLSID_STR);
            let vcam = MFCreateVirtualCamera(
                MFVirtualCameraType_SoftwareCameraSource,
                MFVirtualCameraLifetime_Session,
                MFVirtualCameraAccess_CurrentUser,
                &friendly,
                &clsid,
                None,
            )
            .map_err(|e| format!("MFCreateVirtualCamera failed: {e}"))?;

            vcam.Start(None)
                .map_err(|e| format!("IMFVirtualCamera::Start failed: {e}"))?;
            self.vcam = Some(vcam);
        }
        Ok(())
    }

    pub fn stop(&mut self) {
        if let Some(vcam) = self.vcam.take() {
            unsafe {
                let _ = vcam.Stop();
                let _ = vcam.Remove();
                let _ = vcam.Shutdown();
                let _ = MFShutdown();
            }
        }
    }
}

impl Drop for VirtualCameraController {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn is_vcam_dll_registered() -> bool {
    let subkey: Vec<u16> = format!("SOFTWARE\\Classes\\CLSID\\{VCAM_CLSID_STR}\\InprocServer32\0")
        .encode_utf16()
        .collect();
    unsafe {
        let mut hkey = Default::default();
        let res = RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            KEY_READ,
            &mut hkey,
        );
        if res.is_ok() {
            let _ = RegCloseKey(hkey);
            true
        } else {
            false
        }
    }
}

pub fn find_vcam_dll_next_to_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let candidate = dir.join("pocketcam_vcam.dll");
    if candidate.exists() {
        return Some(candidate);
    }
    None
}

/// Launches elevated PowerShell (`runas`) to copy `pocketcam_vcam.dll` into
/// `C:\ProgramData\PocketCam\` (readable by Windows FrameServer) and run `regsvr32 /s`.
pub fn trigger_register_vcam() -> Result<(), String> {
    let dll = find_vcam_dll_next_to_exe().ok_or_else(|| {
        "pocketcam_vcam.dll not found next to pocketcam-app.exe. Build the workspace first.".to_string()
    })?;
    let dll_str = dll.to_string_lossy().replace('\'', "''");
    let cmd = format!(
        "-NoProfile -ExecutionPolicy Bypass -Command \"$dir='C:\\ProgramData\\PocketCam'; New-Item -ItemType Directory -Force -Path $dir | Out-Null; $dst=Join-Path $dir 'pocketcam_vcam.dll'; Copy-Item -Force -LiteralPath '{dll_str}' -Destination $dst; icacls $dir /grant '*S-1-1-0:(OI)(CI)RX' /T | Out-Null; & regsvr32.exe /s $dst\""
    );
    let args = HSTRING::from(cmd);
    let ret = unsafe {
        ShellExecuteW(
            None,
            w!("runas"),
            w!("powershell.exe"),
            &args,
            None,
            SW_SHOWNORMAL,
        )
    };
    if (ret.0 as isize) <= 32 {
        return Err("UAC elevation was cancelled or failed.".into());
    }
    Ok(())
}
