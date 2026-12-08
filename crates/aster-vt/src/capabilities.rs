use std::fmt::Write;

pub(crate) fn answers(names: &[u8]) -> Vec<u8> {
    let mut reply = String::new();
    for field in names.split(|&byte| byte == b';') {
        let hex = std::str::from_utf8(field).unwrap_or_default();
        let name = crate::osc::decode_hex(hex);
        let value = match name.as_deref() {
            Some("TN") => "Aster",
            Some("Co" | "colors") => "256",
            Some("RGB") => "8/8/8",
            Some("Smulx") => "\x1b[4:%p1%dm",
            Some("Setulc") => "\x1b[58:2::%p1%{65536}%/%d:%p1%{256}%/%{255}%&%d:%p1%{255}%&%dm",
            Some("Ss") => "\x1b[%p1%d q",
            Some("Se") => "\x1b[0 q",
            Some("Tc") => "",
            _ => { reply.push_str("\x1bP0+r\x1b\\"); continue; }
        };
        reply.push_str("\x1bP1+r");
        reply.push_str(hex);
        if !value.is_empty() {
            reply.push('=');
            for byte in value.bytes() { let _ = write!(reply, "{byte:02X}"); }
        }
        reply.push_str("\x1b\\");
    }
    reply.into_bytes()
}
