mod client;
mod discovery;
mod h264_decoder;
mod pipe_server;
mod vcam_manager;

use client::{ConnectionTelemetry, StreamClientHandle};
use discovery::{DeviceTransport, DiscoveryService};
use eframe::egui::{self, Color32, ColorImage, RichText, TextureHandle, TextureOptions};
use pipe_server::{FramePipeServer, SharedFrameSlot};
use pocketcam_core::DEFAULT_PORT;
use pocketcam_core::protocol::{ControlCommand, DeviceState};
use std::sync::{Arc, Mutex};
use vcam_manager::{VirtualCameraController, is_vcam_dll_registered, trigger_register_vcam};

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 740.0])
            .with_min_inner_size([920.0, 580.0])
            .with_title("PocketCam — iPhone Webcam Studio"),
        ..Default::default()
    };

    eframe::run_native(
        "PocketCam",
        options,
        Box::new(|cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(PocketCamApp::new()))
        }),
    )
}

struct PocketCamApp {
    discovery: DiscoveryService,
    frame_slot: Arc<Mutex<SharedFrameSlot>>,
    _pipe_server: FramePipeServer,
    telemetry: Arc<Mutex<ConnectionTelemetry>>,
    client: Option<StreamClientHandle>,
    vcam: VirtualCameraController,
    vcam_error: Option<String>,
    manual_ip: String,
    preview_tex: Option<TextureHandle>,
    last_preview_seq: u64,
    // Local UI shadow state for smooth sliders
    ui_zoom: f32,
    ui_focus_auto: bool,
    ui_focus_pos: f32,
    ui_exp_auto: bool,
    ui_iso: f32,
    ui_shutter_us: u32,
    ui_ev_bias: f32,
    ui_wb_auto: bool,
    ui_wb_kelvin: f32,
    ui_wb_tint: f32,
    ui_torch: f32,
    ui_bitrate_mbps: f32,
    last_synced_cam: String,
}

impl PocketCamApp {
    fn new() -> Self {
        let frame_slot = Arc::new(Mutex::new(SharedFrameSlot::default()));
        let pipe_server = FramePipeServer::start(frame_slot.clone());
        let mut vcam = VirtualCameraController::new();
        let mut vcam_error = None;
        if is_vcam_dll_registered() {
            if let Err(e) = vcam.start() {
                vcam_error = Some(e);
            }
        }

        Self {
            discovery: DiscoveryService::start(),
            frame_slot,
            _pipe_server: pipe_server,
            telemetry: Arc::new(Mutex::new(ConnectionTelemetry {
                status_text: "Select an iPhone via USB or Wi-Fi".into(),
                ..Default::default()
            })),
            client: None,
            vcam,
            vcam_error,
            manual_ip: format!("192.168.1.100:{DEFAULT_PORT}"),
            preview_tex: None,
            last_preview_seq: 0,
            ui_zoom: 1.0,
            ui_focus_auto: true,
            ui_focus_pos: 0.5,
            ui_exp_auto: true,
            ui_iso: 100.0,
            ui_shutter_us: 16666,
            ui_ev_bias: 0.0,
            ui_wb_auto: true,
            ui_wb_kelvin: 5200.0,
            ui_wb_tint: 0.0,
            ui_torch: 0.0,
            ui_bitrate_mbps: 10.0,
            last_synced_cam: String::new(),
        }
    }

    fn connect(&mut self, transport: DeviceTransport) {
        if let Some(prev) = self.client.take() {
            prev.disconnect();
        }
        self.client = Some(StreamClientHandle::connect(
            transport,
            self.frame_slot.clone(),
            self.telemetry.clone(),
        ));
    }

    fn send(&self, cmd: ControlCommand) {
        if let Some(c) = &self.client {
            c.send_command(cmd);
        }
    }

    fn sync_ui_from_state(&mut self, st: &DeviceState) {
        if self.last_synced_cam != st.active_camera_id {
            self.last_synced_cam = st.active_camera_id.clone();
            self.ui_zoom = st.zoom;
            self.ui_focus_auto = st.focus_auto;
            self.ui_focus_pos = st.focus_position;
            self.ui_exp_auto = st.exposure_auto;
            self.ui_iso = st.iso;
            self.ui_shutter_us = st.shutter_us;
            self.ui_ev_bias = st.ev_bias;
            self.ui_wb_auto = st.wb_auto;
            self.ui_wb_kelvin = st.wb_kelvin;
            self.ui_wb_tint = st.wb_tint;
            self.ui_torch = st.torch;
            self.ui_bitrate_mbps = st.bitrate_bps as f32 / 1_000_000.0;
        }
    }
}

impl eframe::App for PocketCamApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ctx.request_repaint_after(std::time::Duration::from_millis(16));

        let (connected, status_text, dev_state, frame_opt, seq, fps, kbps) = {
            let t = self.telemetry.lock().unwrap();
            (
                t.connected,
                t.status_text.clone(),
                t.device_state.clone(),
                t.preview_frame.clone(),
                t.preview_seq,
                t.fps_measured,
                t.bitrate_kbps,
            )
        };

        if let Some(st) = &dev_state {
            self.sync_ui_from_state(st);
        }

        if seq != self.last_preview_seq {
            if let Some(frame) = frame_opt {
                let image = ColorImage::from_rgba_unmultiplied(
                    [frame.width as usize, frame.height as usize],
                    &frame.rgba,
                );
                match &mut self.preview_tex {
                    Some(tex) => tex.set(image, TextureOptions::LINEAR),
                    None => {
                        self.preview_tex =
                            Some(ctx.load_texture("preview", image, TextureOptions::LINEAR));
                    }
                }
                self.last_preview_seq = seq;
            }
        }

        egui::Panel::top("top_bar").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.heading("PocketCam");
                ui.separator();

                let badge_color = if connected {
                    Color32::from_rgb(46, 204, 113)
                } else {
                    Color32::from_rgb(241, 196, 15)
                };
                ui.colored_label(badge_color, format!("● {status_text}"));

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let registered = is_vcam_dll_registered();
                    if !registered {
                        if ui.button("Register Virtual Camera (Admin)").clicked() {
                            if let Err(e) = trigger_register_vcam() {
                                self.vcam_error = Some(e);
                            } else {
                                self.vcam_error = None;
                            }
                        }
                    } else if self.vcam.is_active() {
                        if ui.button("Stop Virtual Camera").clicked() {
                            self.vcam.stop();
                        }
                        ui.colored_label(
                            Color32::from_rgb(46, 204, 113),
                            "Virtual Webcam: ACTIVE",
                        );
                    } else {
                        if ui.button("Start Virtual Camera").clicked() {
                            match self.vcam.start() {
                                Ok(()) => self.vcam_error = None,
                                Err(e) => self.vcam_error = Some(e),
                            }
                        }
                        ui.colored_label(Color32::GRAY, "Virtual Webcam: Stopped");
                    }
                });
            });
            if let Some(err) = &self.vcam_error {
                ui.colored_label(Color32::from_rgb(231, 76, 60), err);
            }
            ui.add_space(4.0);
        });

        egui::Panel::right("controls_panel")
            .resizable(true)
            .default_size(330.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.heading("Device Connection");
                    ui.add_space(4.0);
                    let devices = self.discovery.snapshot();
                    if devices.is_empty() {
                        ui.label(
                            RichText::new("Scanning USB (usbmuxd) & Wi-Fi (Bonjour)...")
                                .weak()
                                .italics(),
                        );
                    } else {
                        for dev in devices {
                            if ui.button(&dev.display_name).clicked() {
                                self.connect(dev.transport);
                            }
                        }
                    }

                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.manual_ip)
                                .desired_width(175.0)
                                .hint_text("192.168.1.x:55888"),
                        );
                        if ui.button("Connect IP").clicked() {
                            let raw = self.manual_ip.trim();
                            let (addr, port) = if let Some((h, p)) = raw.split_once(':') {
                                (h.to_string(), p.parse::<u16>().unwrap_or(DEFAULT_PORT))
                            } else {
                                (raw.to_string(), DEFAULT_PORT)
                            };
                            self.connect(DeviceTransport::Wifi { addr, port });
                        }
                    });

                    if connected {
                        if ui.button("Disconnect").clicked() {
                            if let Some(c) = self.client.take() {
                                c.disconnect();
                            }
                            let mut t = self.telemetry.lock().unwrap();
                            t.connected = false;
                            t.status_text = "Disconnected".into();
                        }
                    }

                    ui.separator();

                    let Some(st) = dev_state else {
                        ui.label(
                            RichText::new("Connect your iPhone running PocketCam to unlock lenses and manual camera controls.")
                                .weak(),
                        );
                        return;
                    };

                    ui.heading("Lenses");
                    ui.horizontal_wrapped(|ui| {
                        for cam in &st.cameras {
                            let active = cam.id == st.active_camera_id;
                            if ui.selectable_label(active, &cam.name).clicked() {
                                self.send(ControlCommand::SetCamera {
                                    camera_id: cam.id.clone(),
                                });
                            }
                        }
                    });

                    ui.separator();
                    ui.heading("Video Format & Bitrate");
                    ui.horizontal_wrapped(|ui| {
                        for p in &st.presets {
                            let selected = (p.width == st.width && p.height == st.height && p.fps == st.fps)
                                || (p.width == st.height && p.height == st.width && p.fps == st.fps);
                            let label = format!("{}p{}", p.height, p.fps);
                            if ui.selectable_label(selected, label).clicked() {
                                self.send(ControlCommand::SetFormat {
                                    width: p.width,
                                    height: p.height,
                                    fps: p.fps,
                                });
                            }
                        }
                    });

                    if ui
                        .add(
                            egui::Slider::new(&mut self.ui_bitrate_mbps, 2.0..=25.0)
                                .text("Mbps"),
                        )
                        .changed()
                    {
                        self.send(ControlCommand::SetBitrate {
                            bps: (self.ui_bitrate_mbps * 1_000_000.0) as u32,
                        });
                    }

                    ui.horizontal(|ui| {
                        ui.label("Orientation:");
                        for (label, mode) in [
                            ("Land R", "landscapeRight"),
                            ("Land L", "landscapeLeft"),
                            ("Portrait", "portrait"),
                        ] {
                            if ui.selectable_label(st.orientation == mode, label).clicked() {
                                self.send(ControlCommand::SetOrientation {
                                    mode: mode.into(),
                                });
                            }
                        }
                    });

                    let mut mirror = st.mirror;
                    if ui.checkbox(&mut mirror, "Mirror Video").changed() {
                        self.send(ControlCommand::SetMirror { enabled: mirror });
                    }

                    ui.separator();
                    ui.heading("Optics & Exposure");

                    let active_cam = st.cameras.iter().find(|c| c.id == st.active_camera_id);
                    let min_z = active_cam.map(|c| c.min_zoom).unwrap_or(1.0);
                    let max_z = active_cam.map(|c| c.max_zoom).unwrap_or(8.0).max(min_z + 0.1);
                    if ui
                        .add(egui::Slider::new(&mut self.ui_zoom, min_z..=max_z).text("Zoom"))
                        .changed()
                    {
                        self.send(ControlCommand::SetZoom {
                            value: self.ui_zoom,
                        });
                    }

                    ui.horizontal(|ui| {
                        if ui.checkbox(&mut self.ui_focus_auto, "Auto Focus").changed() {
                            self.send(ControlCommand::SetFocus {
                                auto: self.ui_focus_auto,
                                value: self.ui_focus_pos,
                            });
                        }
                    });
                    if !self.ui_focus_auto {
                        if ui
                            .add(
                                egui::Slider::new(&mut self.ui_focus_pos, 0.0..=1.0)
                                    .text("Focus Dist"),
                            )
                            .changed()
                        {
                            self.send(ControlCommand::SetFocus {
                                auto: false,
                                value: self.ui_focus_pos,
                            });
                        }
                    }

                    if ui
                        .checkbox(&mut self.ui_exp_auto, "Auto Exposure")
                        .changed()
                    {
                        self.send(ControlCommand::SetExposure {
                            auto: self.ui_exp_auto,
                            iso: self.ui_iso,
                            shutter_us: self.ui_shutter_us,
                        });
                    }
                    if self.ui_exp_auto {
                        if ui
                            .add(egui::Slider::new(&mut self.ui_ev_bias, -3.0..=3.0).text("EV Bias"))
                            .changed()
                        {
                            self.send(ControlCommand::SetEvBias {
                                value: self.ui_ev_bias,
                            });
                        }
                    } else {
                        let min_iso = active_cam.map(|c| c.min_iso).unwrap_or(50.0);
                        let max_iso = active_cam.map(|c| c.max_iso).unwrap_or(3200.0).max(min_iso + 1.0);
                        let min_shutter = active_cam.map(|c| c.min_shutter_us).unwrap_or(100);
                        let max_shutter = active_cam.map(|c| c.max_shutter_us).unwrap_or(100_000).max(min_shutter + 100);
                        let iso_changed = ui
                            .add(egui::Slider::new(&mut self.ui_iso, min_iso..=max_iso).text("ISO"))
                            .changed();
                        let sh_changed = ui
                            .add(
                                egui::Slider::new(&mut self.ui_shutter_us, min_shutter..=max_shutter)
                                    .logarithmic(true)
                                    .text("Shutter µs"),
                            )
                            .changed();
                        if iso_changed || sh_changed {
                            self.send(ControlCommand::SetExposure {
                                auto: false,
                                iso: self.ui_iso,
                                shutter_us: self.ui_shutter_us,
                            });
                        }
                    }

                    if ui.checkbox(&mut self.ui_wb_auto, "Auto White Balance").changed() {
                        self.send(ControlCommand::SetWb {
                            auto: self.ui_wb_auto,
                            kelvin: self.ui_wb_kelvin,
                            tint: self.ui_wb_tint,
                        });
                    }
                    if !self.ui_wb_auto {
                        let k = ui
                            .add(egui::Slider::new(&mut self.ui_wb_kelvin, 2500.0..=9000.0).text("Kelvin"))
                            .changed();
                        let t = ui
                            .add(egui::Slider::new(&mut self.ui_wb_tint, -100.0..=100.0).text("Tint"))
                            .changed();
                        if k || t {
                            self.send(ControlCommand::SetWb {
                                auto: false,
                                kelvin: self.ui_wb_kelvin,
                                tint: self.ui_wb_tint,
                            });
                        }
                    }

                    if active_cam.map(|c| c.has_torch).unwrap_or(false) {
                        if ui
                            .add(egui::Slider::new(&mut self.ui_torch, 0.0..=1.0).text("Torch"))
                            .changed()
                        {
                            self.send(ControlCommand::SetTorch {
                                value: self.ui_torch,
                            });
                        }
                    }

                    ui.horizontal(|ui| {
                        ui.label("Stabilization:");
                        for mode in ["off", "standard", "cinematic"] {
                            if ui.selectable_label(st.stabilization == mode, mode).clicked() {
                                self.send(ControlCommand::SetStabilization { mode: mode.into() });
                            }
                        }
                    });
                });
            });

        egui::CentralPanel::default().show(ui, |ui| {
            ui.vertical_centered(|ui| {
                if let Some(tex) = &self.preview_tex {
                    let avail = ui.available_size();
                    let tex_size = tex.resolution_vec2();
                    let scale = (avail.x / tex_size.x).min((avail.y - 28.0) / tex_size.y).min(1.5);
                    let display_size = tex_size * scale.max(0.1);
                    ui.image((tex.id(), display_size));
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!(
                            "{}x{} · {:.1} fps · {:.0} kbps",
                            tex_size.x as u32, tex_size.y as u32, fps, kbps
                        ))
                        .monospace()
                        .weak(),
                    );
                } else {
                    ui.add_space(ui.available_height() * 0.42);
                    ui.heading("Waiting for iPhone Video Stream");
                    ui.label(
                        RichText::new(
                            "1. Open PocketCam on your iPhone\n2. Plug in via USB or join the same Wi-Fi network\n3. Select your iPhone on the right panel",
                        )
                        .weak(),
                    );
                }
            });
        });
    }
}
