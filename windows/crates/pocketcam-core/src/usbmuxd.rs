use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

pub const USBMUXD_ADDR: &str = "127.0.0.1:27015";
const USBMUX_VERSION_PLIST: u32 = 1;
const USBMUX_MSG_PLIST: u32 = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbDevice {
    pub device_id: u32,
    pub serial_number: String,
    pub connection_type: String,
}

fn write_plist_packet(stream: &mut TcpStream, tag: u32, xml_body: &str) -> io::Result<()> {
    let payload = xml_body.as_bytes();
    let total_len = u32::try_from(16 + payload.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "plist too large"))?;
    let mut hdr = [0u8; 16];
    hdr[0..4].copy_from_slice(&total_len.to_le_bytes());
    hdr[4..8].copy_from_slice(&USBMUX_VERSION_PLIST.to_le_bytes());
    hdr[8..12].copy_from_slice(&USBMUX_MSG_PLIST.to_le_bytes());
    hdr[12..16].copy_from_slice(&tag.to_le_bytes());
    stream.write_all(&hdr)?;
    stream.write_all(payload)?;
    Ok(())
}

fn read_plist_packet(stream: &mut TcpStream) -> io::Result<String> {
    let mut hdr = [0u8; 16];
    stream.read_exact(&mut hdr)?;
    let total_len = u32::from_le_bytes(hdr[0..4].try_into().unwrap()) as usize;
    if total_len < 16 || total_len > 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid usbmuxd packet length {total_len}"),
        ));
    }
    let mut body = vec![0u8; total_len - 16];
    stream.read_exact(&mut body)?;
    String::from_utf8(body).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Lists iOS devices currently attached over USB via Apple's usbmuxd service.
pub fn list_usb_devices() -> io::Result<Vec<UsbDevice>> {
    let mut stream = TcpStream::connect_timeout(
        &USBMUXD_ADDR.parse().unwrap(),
        Duration::from_millis(500),
    )?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;

    let req = concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>",
        "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">",
        "<plist version=\"1.0\"><dict>",
        "<key>MessageType</key><string>ListDevices</string>",
        "<key>ClientVersionString</key><string>PocketCam</string>",
        "<key>ProgName</key><string>PocketCam</string>",
        "<key>kLibUSBMuxVersion</key><integer>3</integer>",
        "</dict></plist>"
    );
    write_plist_packet(&mut stream, 1, req)?;
    let xml = read_plist_packet(&mut stream)?;
    Ok(parse_device_list_plist(&xml))
}

/// Opens a tunneled TCP stream to `port` on the specified USB iOS device.
pub fn connect_usb_device(device_id: u32, port: u16) -> io::Result<TcpStream> {
    let mut stream = TcpStream::connect_timeout(
        &USBMUXD_ADDR.parse().unwrap(),
        Duration::from_millis(750),
    )?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;

    // usbmuxd expects the TCP port in network byte order inside the integer tag.
    let net_port = ((port & 0x00FF) << 8) | ((port & 0xFF00) >> 8);
    let req = format!(
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>",
            "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">",
            "<plist version=\"1.0\"><dict>",
            "<key>MessageType</key><string>Connect</string>",
            "<key>ClientVersionString</key><string>PocketCam</string>",
            "<key>ProgName</key><string>PocketCam</string>",
            "<key>kLibUSBMuxVersion</key><integer>3</integer>",
            "<key>DeviceID</key><integer>{device_id}</integer>",
            "<key>PortNumber</key><integer>{net_port}</integer>",
            "</dict></plist>"
        ),
        device_id = device_id,
        net_port = net_port
    );
    write_plist_packet(&mut stream, 2, &req)?;
    let xml = read_plist_packet(&mut stream)?;
    let code = parse_result_number(&xml).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "missing usbmuxd Result code")
    })?;
    if code != 0 {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("usbmuxd connect failed with code {code}"),
        ));
    }
    Ok(stream)
}

pub fn parse_device_list_plist(xml: &str) -> Vec<UsbDevice> {
    let mut devices = Vec::new();
    let Some(list_start) = xml.find("<key>DeviceList</key>") else {
        return devices;
    };
    let rest = &xml[list_start..];
    let Some(arr_start) = rest.find("<array>") else {
        return devices;
    };
    let Some(arr_end) = rest[arr_start..].find("</array>") else {
        return devices;
    };
    let array_body = &rest[arr_start..arr_start + arr_end];

    let mut pos = 0;
    while let Some(dict_rel) = array_body[pos..].find("<dict>") {
        let dict_start = pos + dict_rel;
        let Some(end_rel) = find_matching_dict_end(&array_body[dict_start..]) else {
            break;
        };
        let dict = &array_body[dict_start..dict_start + end_rel];
        pos = dict_start + end_rel;

        let conn_type = extract_tag_value(dict, "ConnectionType", "string").unwrap_or_default();
        if conn_type != "USB" {
            continue;
        }
        let Some(dev_id_str) = extract_tag_value(dict, "DeviceID", "integer") else {
            continue;
        };
        let Ok(device_id) = dev_id_str.trim().parse::<u32>() else {
            continue;
        };
        let serial_number = extract_tag_value(dict, "SerialNumber", "string").unwrap_or_default();
        devices.push(UsbDevice {
            device_id,
            serial_number,
            connection_type: conn_type,
        });
    }
    devices
}

pub fn parse_result_number(xml: &str) -> Option<i32> {
    extract_tag_value(xml, "Number", "integer")?.trim().parse::<i32>().ok()
}

fn find_matching_dict_end(s: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = 0;
    while i < s.len() {
        if s[i..].starts_with("<dict>") {
            depth += 1;
            i += 6;
        } else if s[i..].starts_with("</dict>") {
            depth = depth.saturating_sub(1);
            i += 7;
            if depth == 0 {
                return Some(i);
            }
        } else {
            i += 1;
        }
    }
    None
}

fn extract_tag_value(xml: &str, key: &str, value_tag: &str) -> Option<String> {
    let needle = format!("<key>{key}</key>");
    let key_pos = xml.find(&needle)?;
    let after_key = &xml[key_pos + needle.len()..];
    let open = format!("<{value_tag}>");
    let close = format!("</{value_tag}>");
    let start = after_key.find(&open)? + open.len();
    let end = after_key[start..].find(&close)?;
    Some(after_key[start..start + end].trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_usbmuxd_device_list() {
        let sample = r#"
        <?xml version="1.0" encoding="UTF-8"?>
        <plist version="1.0">
        <dict>
            <key>DeviceList</key>
            <array>
                <dict>
                    <key>DeviceID</key><integer>7</integer>
                    <key>MessageType</key><string>Attached</string>
                    <key>Properties</key>
                    <dict>
                        <key>ConnectionType</key><string>USB</string>
                        <key>DeviceID</key><integer>7</integer>
                        <key>SerialNumber</key><string>00008130-001A2B3C</string>
                    </dict>
                </dict>
                <dict>
                    <key>DeviceID</key><integer>9</integer>
                    <key>Properties</key>
                    <dict>
                        <key>ConnectionType</key><string>Network</string>
                        <key>SerialNumber</key><string>WIFI-ONLY</string>
                    </dict>
                </dict>
            </array>
        </dict>
        </plist>"#;

        let devs = parse_device_list_plist(sample);
        assert_eq!(devs.len(), 1);
        assert_eq!(devs[0].device_id, 7);
        assert_eq!(devs[0].serial_number, "00008130-001A2B3C");
    }

    #[test]
    fn parses_result_code() {
        let xml = "<plist><dict><key>MessageType</key><string>Result</string><key>Number</key><integer>0</integer></dict></plist>";
        assert_eq!(parse_result_number(xml), Some(0));
    }
}
