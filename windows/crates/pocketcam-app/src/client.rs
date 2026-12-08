use crate::discovery::DeviceTransport;
use crate::h264_decoder::{DecodedFrame, H264Decoder};
use crate::pipe_server::SharedFrameSlot;
use pocketcam_core::protocol::{ControlCommand, DeviceState, MessageType, Packet, VideoFramePacket};
use pocketcam_core::usbmuxd;
use std::io::BufReader;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct ConnectionTelemetry {
    pub connected: bool,
    pub status_text: String,
    pub device_state: Option<DeviceState>,
    pub preview_frame: Option<Arc<DecodedFrame>>,
    pub preview_seq: u64,
    pub fps_measured: f32,
    pub bitrate_kbps: f32,
}

pub struct StreamClientHandle {
    cmd_tx: mpsc::Sender<ControlCommand>,
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

impl StreamClientHandle {
    pub fn connect(
        transport: DeviceTransport,
        frame_slot: Arc<Mutex<SharedFrameSlot>>,
        telemetry: Arc<Mutex<ConnectionTelemetry>>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<ControlCommand>();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();

        let join = thread::spawn(move || {
            run_client_thread(transport, cmd_rx, stop_flag, frame_slot, telemetry);
        });

        Self {
            cmd_tx,
            stop,
            join: Some(join),
        }
    }

    pub fn send_command(&self, cmd: ControlCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn disconnect(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for StreamClientHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn open_stream(transport: &DeviceTransport) -> Result<TcpStream, String> {
    match transport {
        DeviceTransport::Usb { device_id, .. } => {
            usbmuxd::connect_usb_device(*device_id, pocketcam_core::DEFAULT_PORT)
                .map_err(|e| format!("USB connect failed: {e}"))
        }
        DeviceTransport::Wifi { addr, port } => {
            let target = format!("{addr}:{port}");
            let sock = target
                .parse()
                .map_err(|e| format!("Invalid address {target}: {e}"))?;
            TcpStream::connect_timeout(&sock, Duration::from_secs(3))
                .map_err(|e| format!("Wi-Fi connect failed: {e}"))
        }
    }
}

fn run_client_thread(
    transport: DeviceTransport,
    cmd_rx: mpsc::Receiver<ControlCommand>,
    stop: Arc<AtomicBool>,
    frame_slot: Arc<Mutex<SharedFrameSlot>>,
    telemetry: Arc<Mutex<ConnectionTelemetry>>,
) {
    {
        let mut t = telemetry.lock().unwrap();
        t.connected = false;
        t.status_text = "Connecting...".into();
    }

    let stream = match open_stream(&transport) {
        Ok(s) => s,
        Err(err) => {
            let mut t = telemetry.lock().unwrap();
            t.connected = false;
            t.status_text = err;
            return;
        }
    };

    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let mut write_stream = match stream.try_clone() {
        Ok(s) => s,
        Err(e) => {
            let mut t = telemetry.lock().unwrap();
            t.status_text = format!("Socket clone failed: {e}");
            return;
        }
    };

    // Writer thread for outgoing control commands + periodic keepalive
    let stop_writer = stop.clone();
    thread::spawn(move || {
        while !stop_writer.load(Ordering::SeqCst) {
            match cmd_rx.recv_timeout(Duration::from_millis(250)) {
                Ok(cmd) => {
                    if let Ok(pkt) = cmd.to_packet() {
                        if pkt.write_to(&mut write_stream).is_err() {
                            break;
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    });

    let mut decoder = match H264Decoder::new() {
        Ok(d) => d,
        Err(e) => {
            let mut t = telemetry.lock().unwrap();
            t.status_text = format!("H.264 decoder init failed: {e}");
            return;
        }
    };

    {
        let mut t = telemetry.lock().unwrap();
        t.connected = true;
        t.status_text = match &transport {
            DeviceTransport::Usb { .. } => "Connected via USB".into(),
            DeviceTransport::Wifi { addr, port } => format!("Connected via Wi-Fi ({addr}:{port})"),
        };
    }

    let mut reader = BufReader::with_capacity(256 * 1024, stream);
    let mut seq = 0u64;
    let mut win_start = Instant::now();
    let mut win_frames = 0u32;
    let mut win_bytes = 0usize;

    while !stop.load(Ordering::SeqCst) {
        match Packet::read_from(&mut reader) {
            Ok(pkt) => match pkt.msg_type {
                MessageType::DeviceState => {
                    if let Ok(state) = serde_json::from_slice::<DeviceState>(&pkt.payload) {
                        let mut t = telemetry.lock().unwrap();
                        t.device_state = Some(state);
                    }
                }
                MessageType::VideoH264 => {
                    win_bytes += pkt.payload.len();
                    if let Ok(vf) = VideoFramePacket::parse(pkt.flags, &pkt.payload) {
                        if let Ok(Some(decoded)) =
                            decoder.decode_annex_b(vf.pts_us, vf.width, vf.height, vf.annex_b)
                        {
                            seq += 1;
                            win_frames += 1;

                            {
                                let mut slot = frame_slot.lock().unwrap();
                                slot.seq = seq;
                                slot.width = decoded.width;
                                slot.height = decoded.height;
                                slot.nv12.resize(decoded.nv12.len(), 0);
                                slot.nv12.copy_from_slice(&decoded.nv12);
                            }

                            let mut t = telemetry.lock().unwrap();
                            t.preview_frame = Some(decoded);
                            t.preview_seq = seq;
                            let elapsed = win_start.elapsed().as_secs_f32();
                            if elapsed >= 0.75 {
                                t.fps_measured = win_frames as f32 / elapsed;
                                t.bitrate_kbps = (win_bytes as f32 * 8.0 / 1000.0) / elapsed;
                                win_start = Instant::now();
                                win_frames = 0;
                                win_bytes = 0;
                            }
                        }
                    }
                }
                MessageType::Ping => {
                    // Ignored on client
                }
                MessageType::Pong | MessageType::ControlCmd => {}
            },
            Err(err) => {
                if !stop.load(Ordering::SeqCst) {
                    let mut t = telemetry.lock().unwrap();
                    t.connected = false;
                    t.status_text = format!("Disconnected: {err}");
                }
                break;
            }
        }
    }

    let mut slot = frame_slot.lock().unwrap();
    slot.seq = 0;
}
