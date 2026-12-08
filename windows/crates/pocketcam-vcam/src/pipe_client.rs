use pocketcam_core::FRAME_PIPE_NAME;
use pocketcam_core::frame_ipc::{FramePollRequest, FrameResponseHeader};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::time::{Duration, Instant};

pub struct PipeFrameReader {
    pipe: Option<File>,
    last_connect_attempt: Instant,
    last_seq: u64,
    pub src_width: u32,
    pub src_height: u32,
    pub raw_nv12: Vec<u8>,
    last_frame_at: Instant,
}

impl PipeFrameReader {
    pub fn new() -> Self {
        Self {
            pipe: None,
            last_connect_attempt: Instant::now() - Duration::from_secs(5),
            last_seq: 0,
            src_width: 0,
            src_height: 0,
            raw_nv12: Vec::new(),
            last_frame_at: Instant::now() - Duration::from_secs(10),
        }
    }

    pub fn poll(&mut self, req_width: u32, req_height: u32) -> bool {
        if self.pipe.is_none() {
            if self.last_connect_attempt.elapsed() < Duration::from_millis(250) {
                return self.has_fresh_frame();
            }
            self.last_connect_attempt = Instant::now();
            match OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(0)
                .open(FRAME_PIPE_NAME)
            {
                Ok(f) => {
                    self.pipe = Some(f);
                    self.last_seq = 0;
                }
                Err(_) => return self.has_fresh_frame(),
            }
        }

        let Some(pipe) = self.pipe.as_mut() else {
            return false;
        };

        let req = FramePollRequest {
            last_seq: self.last_seq,
            req_width,
            req_height,
        };
        if pipe.write_all(&req.to_bytes()).is_err() {
            self.pipe = None;
            return self.has_fresh_frame();
        }

        let hdr = match FrameResponseHeader::read_from(pipe) {
            Ok(h) => h,
            Err(_) => {
                self.pipe = None;
                return self.has_fresh_frame();
            }
        };

        if hdr.seq == 0 {
            return false;
        }

        if hdr.data_len > 0 && hdr.data_len <= 32 * 1024 * 1024 {
            self.raw_nv12.resize(hdr.data_len as usize, 0);
            if pipe.read_exact(&mut self.raw_nv12).is_err() {
                self.pipe = None;
                return self.has_fresh_frame();
            }
            self.src_width = hdr.width;
            self.src_height = hdr.height;
            self.last_seq = hdr.seq;
            self.last_frame_at = Instant::now();
            return true;
        }

        if hdr.seq == self.last_seq && !self.raw_nv12.is_empty() {
            self.last_frame_at = Instant::now();
            return true;
        }

        self.has_fresh_frame()
    }

    fn has_fresh_frame(&self) -> bool {
        !self.raw_nv12.is_empty() && self.last_frame_at.elapsed() < Duration::from_secs(2)
    }
}
