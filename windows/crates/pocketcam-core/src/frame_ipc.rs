//! Wire format for the local Windows Named Pipe (`\\.\pipe\PocketCamFrame`)
//! connecting `pocketcam.exe` (Session 1) to `pocketcam_vcam.dll` inside `FrameServer` (Session 0).

use std::io::{self, Read, Write};

pub const IPC_MAGIC: [u8; 4] = *b"PCVF";

/// Client request sent by the Virtual Camera DLL to poll for a frame.
/// Bytes 0..7: `last_seq: u64` (0 on first poll)
/// Bytes 8..11: `req_width: u32`
/// Bytes 12..15: `req_height: u32`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FramePollRequest {
    pub last_seq: u64,
    pub req_width: u32,
    pub req_height: u32,
}

impl FramePollRequest {
    pub fn to_bytes(self) -> [u8; 16] {
        let mut buf = [0u8; 16];
        buf[0..8].copy_from_slice(&self.last_seq.to_le_bytes());
        buf[8..12].copy_from_slice(&self.req_width.to_le_bytes());
        buf[12..16].copy_from_slice(&self.req_height.to_le_bytes());
        buf
    }

    pub fn from_bytes(buf: [u8; 16]) -> Self {
        Self {
            last_seq: u64::from_le_bytes(buf[0..8].try_into().unwrap()),
            req_width: u32::from_le_bytes(buf[8..12].try_into().unwrap()),
            req_height: u32::from_le_bytes(buf[12..16].try_into().unwrap()),
        }
    }
}

/// Response header written by `pocketcam.exe` back to `pocketcam_vcam.dll`.
/// - `seq`: monotonically increasing frame index (`0` if no active stream)
/// - `width`, `height`: NV12 image dimensions
/// - `data_len`: byte count of NV12 payload immediately following (`0` if `seq == last_seq` or standby)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameResponseHeader {
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    pub data_len: u32,
}

impl FrameResponseHeader {
    pub const SIZE: usize = 24;

    pub fn write_to<W: Write>(&self, w: &mut W) -> io::Result<()> {
        let mut buf = [0u8; Self::SIZE];
        buf[0..4].copy_from_slice(&IPC_MAGIC);
        buf[4..12].copy_from_slice(&self.seq.to_le_bytes());
        buf[12..16].copy_from_slice(&self.width.to_le_bytes());
        buf[16..20].copy_from_slice(&self.height.to_le_bytes());
        buf[20..24].copy_from_slice(&self.data_len.to_le_bytes());
        w.write_all(&buf)
    }

    pub fn read_from<R: Read>(r: &mut R) -> io::Result<Self> {
        let mut buf = [0u8; Self::SIZE];
        r.read_exact(&mut buf)?;
        if buf[0..4] != IPC_MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid frame IPC magic",
            ));
        }
        Ok(Self {
            seq: u64::from_le_bytes(buf[4..12].try_into().unwrap()),
            width: u32::from_le_bytes(buf[12..16].try_into().unwrap()),
            height: u32::from_le_bytes(buf[16..20].try_into().unwrap()),
            data_len: u32::from_le_bytes(buf[20..24].try_into().unwrap()),
        })
    }
}
