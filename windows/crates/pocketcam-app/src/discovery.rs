use mdns_sd::{ServiceDaemon, ServiceEvent};
use pocketcam_core::{BONJOUR_SERVICE_TYPE, DEFAULT_PORT, usbmuxd};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceTransport {
    Usb { device_id: u32, serial: String },
    Wifi { addr: String, port: u16 },
}

#[derive(Debug, Clone)]
pub struct DiscoveredPhone {
    pub key: String,
    pub display_name: String,
    pub transport: DeviceTransport,
    #[allow(dead_code)]
    pub last_seen: Instant,
}

pub struct DiscoveryService {
    devices: Arc<Mutex<Vec<DiscoveredPhone>>>,
    _stop: Arc<std::sync::atomic::AtomicBool>,
}

impl DiscoveryService {
    pub fn start() -> Self {
        let devices = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));

        // Thread 1: USB device polling via Apple usbmuxd (127.0.0.1:27015)
        let dev_usb = devices.clone();
        let stop_usb = stop.clone();
        thread::spawn(move || {
            let mut usb_map: HashMap<String, DiscoveredPhone> = HashMap::new();
            while !stop_usb.load(std::sync::atomic::Ordering::SeqCst) {
                if let Ok(list) = usbmuxd::list_usb_devices() {
                    let now = Instant::now();
                    usb_map.clear();
                    for d in list {
                        let short_serial: String = d.serial_number.chars().take(8).collect();
                        let key = format!("usb:{}", d.device_id);
                        usb_map.insert(
                            key.clone(),
                            DiscoveredPhone {
                                key,
                                display_name: format!("iPhone (USB · {short_serial})"),
                                transport: DeviceTransport::Usb {
                                    device_id: d.device_id,
                                    serial: d.serial_number,
                                },
                                last_seen: now,
                            },
                        );
                    }
                    merge_devices(&dev_usb, "usb:", &usb_map);
                }
                thread::sleep(Duration::from_millis(1200));
            }
        });

        // Thread 2: Wi-Fi Bonjour/mDNS discovery (_pocketcam._tcp.local.)
        let dev_wifi = devices.clone();
        let stop_wifi = stop.clone();
        thread::spawn(move || {
            let Ok(mdns) = ServiceDaemon::new() else {
                return;
            };
            let Ok(receiver) = mdns.browse(BONJOUR_SERVICE_TYPE) else {
                return;
            };
            let mut wifi_map: HashMap<String, DiscoveredPhone> = HashMap::new();
            while !stop_wifi.load(std::sync::atomic::Ordering::SeqCst) {
                match receiver.recv_timeout(Duration::from_millis(500)) {
                    Ok(ServiceEvent::ServiceResolved(info)) => {
                        let ip = info
                            .get_addresses_v4()
                            .into_iter()
                            .next()
                            .map(|a| a.to_string());
                        if let Some(ip) = ip {
                            let port = if info.get_port() > 0 {
                                info.get_port()
                            } else {
                                DEFAULT_PORT
                            };
                            let fullname = info.get_fullname().to_string();
                            let friendly = fullname
                                .split('.')
                                .next()
                                .unwrap_or("iPhone")
                                .to_string();
                            let key = format!("wifi:{ip}:{port}");
                            wifi_map.insert(
                                key.clone(),
                                DiscoveredPhone {
                                    key,
                                    display_name: format!("{friendly} (Wi-Fi · {ip})"),
                                    transport: DeviceTransport::Wifi { addr: ip, port },
                                    last_seen: Instant::now(),
                                },
                            );
                            merge_devices(&dev_wifi, "wifi:", &wifi_map);
                        }
                    }
                    Ok(ServiceEvent::ServiceRemoved(_, fullname)) => {
                        let friendly = fullname.split('.').next().unwrap_or("");
                        wifi_map.retain(|_, v| !v.display_name.starts_with(friendly));
                        merge_devices(&dev_wifi, "wifi:", &wifi_map);
                    }
                    _ => {}
                }
            }
        });

        Self {
            devices,
            _stop: stop,
        }
    }

    pub fn snapshot(&self) -> Vec<DiscoveredPhone> {
        self.devices.lock().unwrap().clone()
    }
}

fn merge_devices(
    shared: &Arc<Mutex<Vec<DiscoveredPhone>>>,
    prefix: &str,
    map: &HashMap<String, DiscoveredPhone>,
) {
    let mut guard = shared.lock().unwrap();
    guard.retain(|d| !d.key.starts_with(prefix));
    guard.extend(map.values().cloned());
    guard.sort_by(|a, b| a.key.cmp(&b.key));
}
