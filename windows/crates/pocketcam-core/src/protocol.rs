use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};

pub const PACKET_MAGIC: [u8; 4] = *b"PKCM";
pub const PROTOCOL_VERSION: u8 = 1;
pub const HEADER_SIZE: usize = 12;
pub const MAX_PAYLOAD_SIZE: usize = 16 * 1024 * 1024;

pub const FLAG_KEYFRAME: u16 = 0x0001;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MessageType {
    VideoH264 = 0x01,
    DeviceState = 0x02,
    Ping = 0x03,
    Pong = 0x04,
    ControlCmd = 0x10,
}

impl TryFrom<u8> for MessageType {
    type Error = io::Error;
    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0x01 => Ok(Self::VideoH264),
            0x02 => Ok(Self::DeviceState),
            0x03 => Ok(Self::Ping),
            0x04 => Ok(Self::Pong),
            0x10 => Ok(Self::ControlCmd),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unknown message type 0x{value:02x}"),
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub msg_type: MessageType,
    pub flags: u16,
    pub payload: Vec<u8>,
}

impl Packet {
    pub fn write_to<W: Write>(&self, writer: &mut W) -> io::Result<()> {
        let mut hdr = [0u8; HEADER_SIZE];
        hdr[0..4].copy_from_slice(&PACKET_MAGIC);
        hdr[4] = PROTOCOL_VERSION;
        hdr[5] = self.msg_type as u8;
        hdr[6..8].copy_from_slice(&self.flags.to_le_bytes());
        let len = u32::try_from(self.payload.len()).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "payload exceeds u32 length")
        })?;
        hdr[8..12].copy_from_slice(&len.to_le_bytes());
        writer.write_all(&hdr)?;
        writer.write_all(&self.payload)?;
        Ok(())
    }

    pub fn read_from<R: Read>(reader: &mut R) -> io::Result<Self> {
        let mut hdr = [0u8; HEADER_SIZE];
        reader.read_exact(&mut hdr)?;
        if hdr[0..4] != PACKET_MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid packet magic",
            ));
        }
        if hdr[4] != PROTOCOL_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported protocol version {}", hdr[4]),
            ));
        }
        let msg_type = MessageType::try_from(hdr[5])?;
        let flags = u16::from_le_bytes([hdr[6], hdr[7]]);
        let len = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) as usize;
        if len > MAX_PAYLOAD_SIZE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("payload length {len} exceeds max"),
            ));
        }
        let mut payload = vec![0u8; len];
        reader.read_exact(&mut payload)?;
        Ok(Self {
            msg_type,
            flags,
            payload,
        })
    }
}

#[derive(Debug, Clone)]
pub struct VideoFramePacket<'a> {
    pub pts_us: u64,
    pub width: u16,
    pub height: u16,
    pub is_keyframe: bool,
    pub annex_b: &'a [u8],
}

impl<'a> VideoFramePacket<'a> {
    pub fn parse(flags: u16, payload: &'a [u8]) -> io::Result<Self> {
        if payload.len() < 12 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "video frame payload too short",
            ));
        }
        let pts_us = u64::from_le_bytes(payload[0..8].try_into().unwrap());
        let width = u16::from_le_bytes(payload[8..10].try_into().unwrap());
        let height = u16::from_le_bytes(payload[10..12].try_into().unwrap());
        Ok(Self {
            pts_us,
            width,
            height,
            is_keyframe: (flags & FLAG_KEYFRAME) != 0,
            annex_b: &payload[12..],
        })
    }

    pub fn encode(pts_us: u64, width: u16, height: u16, is_keyframe: bool, annex_b: &[u8]) -> Packet {
        let mut payload = Vec::with_capacity(12 + annex_b.len());
        payload.extend_from_slice(&pts_us.to_le_bytes());
        payload.extend_from_slice(&width.to_le_bytes());
        payload.extend_from_slice(&height.to_le_bytes());
        payload.extend_from_slice(annex_b);
        Packet {
            msg_type: MessageType::VideoH264,
            flags: if is_keyframe { FLAG_KEYFRAME } else { 0 },
            payload,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CameraInfo {
    pub id: String,
    pub name: String,
    pub position: String,
    pub device_type: String,
    pub min_zoom: f32,
    pub max_zoom: f32,
    pub has_torch: bool,
    pub supports_manual_focus: bool,
    pub min_iso: f32,
    pub max_iso: f32,
    pub min_shutter_us: u32,
    pub max_shutter_us: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FormatPreset {
    pub width: u16,
    pub height: u16,
    pub fps: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceState {
    pub device_name: String,
    pub active_camera_id: String,
    pub cameras: Vec<CameraInfo>,
    pub presets: Vec<FormatPreset>,
    pub width: u16,
    pub height: u16,
    pub fps: u16,
    pub bitrate_bps: u32,
    pub zoom: f32,
    pub focus_auto: bool,
    pub focus_position: f32,
    pub exposure_auto: bool,
    pub iso: f32,
    pub shutter_us: u32,
    pub ev_bias: f32,
    pub wb_auto: bool,
    pub wb_kelvin: f32,
    pub wb_tint: f32,
    pub torch: f32,
    pub stabilization: String,
    pub orientation: String,
    pub mirror: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum ControlCommand {
    SetCamera {
        #[serde(rename = "cameraId")]
        camera_id: String,
    },
    SetFormat {
        width: u16,
        height: u16,
        fps: u16,
    },
    SetBitrate {
        bps: u32,
    },
    SetZoom {
        value: f32,
    },
    SetFocus {
        auto: bool,
        value: f32,
    },
    SetExposure {
        auto: bool,
        iso: f32,
        #[serde(rename = "shutterUs")]
        shutter_us: u32,
    },
    SetEvBias {
        value: f32,
    },
    SetWb {
        auto: bool,
        kelvin: f32,
        tint: f32,
    },
    SetTorch {
        value: f32,
    },
    SetStabilization {
        mode: String,
    },
    SetOrientation {
        mode: String,
    },
    SetMirror {
        enabled: bool,
    },
    RequestKeyframe,
}

impl ControlCommand {
    pub fn to_packet(&self) -> io::Result<Packet> {
        let payload = serde_json::to_vec(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        Ok(Packet {
            msg_type: MessageType::ControlCmd,
            flags: 0,
            payload,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn roundtrip_video_packet() {
        let pkt = VideoFramePacket::encode(123_456_789, 1920, 1080, true, &[0, 0, 0, 1, 0x67, 0x42]);
        let mut buf = Vec::new();
        pkt.write_to(&mut buf).unwrap();

        let mut cursor = Cursor::new(buf);
        let decoded = Packet::read_from(&mut cursor).unwrap();
        assert_eq!(decoded.msg_type, MessageType::VideoH264);
        let frame = VideoFramePacket::parse(decoded.flags, &decoded.payload).unwrap();
        assert_eq!(frame.pts_us, 123_456_789);
        assert_eq!(frame.width, 1920);
        assert_eq!(frame.height, 1080);
        assert!(frame.is_keyframe);
        assert_eq!(frame.annex_b, &[0, 0, 0, 1, 0x67, 0x42]);
    }

    #[test]
    fn serialize_control_command() {
        let cmd = ControlCommand::SetExposure {
            auto: false,
            iso: 400.0,
            shutter_us: 8333,
        };
        let pkt = cmd.to_packet().unwrap();
        let json: serde_json::Value = serde_json::from_slice(&pkt.payload).unwrap();
        assert_eq!(json["cmd"], "set_exposure");
        assert_eq!(json["auto"], false);
        assert_eq!(json["iso"], 400.0);
        assert_eq!(json["shutterUs"], 8333);
    }

    #[test]
    fn reject_bad_magic() {
        let bad = b"BAD!01000000";
        let mut cursor = Cursor::new(bad);
        assert!(Packet::read_from(&mut cursor).is_err());
    }
}
