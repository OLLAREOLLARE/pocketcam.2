pub mod frame_ipc;
pub mod protocol;
pub mod usbmuxd;

pub const DEFAULT_PORT: u16 = 55888;
pub const BONJOUR_SERVICE_TYPE: &str = "_pocketcam._tcp.local.";
pub const VCAM_CLSID_STR: &str = "{9D6B5E2A-4C1F-4A88-9F1E-3B2D7A1C8E01}";
pub const VCAM_FRIENDLY_NAME: &str = "PocketCam iPhone Camera";
pub const FRAME_PIPE_NAME: &str = r"\\.\pipe\PocketCamFrame";
