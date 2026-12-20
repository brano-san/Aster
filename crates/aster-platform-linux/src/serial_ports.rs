use std::io;
use std::path::Path;

pub fn enumerate() -> io::Result<Vec<(String, String)>> {
    scan(Path::new("/sys/class/tty"), Path::new("/dev"))
}

fn scan(class: &Path, devices: &Path) -> io::Result<Vec<(String, String)>> {
    let mut ports = Vec::new();
    for entry in class.read_dir()? {
        let entry = entry?;
        let name = entry.file_name();
        let path = devices.join(&name);
        if !path.exists() { continue; }
        let description = if name.to_str().is_some_and(|s| s.starts_with("rfcomm")) {
            "Bluetooth".to_owned()
        } else {
            let Some(label) = describe(&entry.path().join("device")) else { continue };
            label
        };
        ports.push((path.to_string_lossy().into_owned(), description));
    }
    Ok(ports)
}

fn describe(device: &Path) -> Option<String> {
    let device = device.canonicalize().ok()?;
    let subsystem = device.join("subsystem").canonicalize().ok()?;
    match subsystem.file_name()?.to_str()? {
        "amba" | "pnp" | "serial-base" => Some(String::new()),
        "pci" => Some("PCI".into()),
        "usb" => usb_label(device.parent()?),
        "usb-serial" => usb_label(device.parent()?.parent()?),
        _ => None,
    }
}

fn usb_label(device: &Path) -> Option<String> {
    let read = |key| std::fs::read_to_string(device.join(key)).ok().map(|value| value.trim().to_owned());
    for key in ["idVendor", "idProduct"] {
        u16::from_str_radix(&read(key)?, 16).ok()?;
    }
    Some(["product", "manufacturer"].into_iter().filter_map(read).find(|s| !s.is_empty()).unwrap_or_else(|| "USB serial".into()))
}

#[cfg(test)]
#[path = "../test/serial_ports.rs"]
mod tests;
