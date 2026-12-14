use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use base64::Engine;
use serde_json::{json, Map};

pub const WINDOWS: &str = "windows-x86_64";
pub const LINUX: &str = "linux-x86_64";

pub fn render_manifest(version: &str, notes: &str, pub_date: &str, platforms: &[(&str, String, String)]) -> String {
    let mut map = Map::new();
    for (platform, url, signature) in platforms {
        map.insert((*platform).to_owned(), json!({ "url": url, "signature": signature }));
    }
    let doc = json!({ "version": version, "notes": notes, "pub_date": pub_date, "platforms": map });
    serde_json::to_string_pretty(&doc).unwrap_or_default() + "\n"
}

pub fn platform_of_asset(name: &str) -> Option<&'static str> {
    if !name.starts_with("aster-") {
        None
    } else if name.ends_with("-x86_64-windows.zip") {
        Some(WINDOWS)
    } else if name.ends_with("-x86_64-linux.tar.gz") {
        Some(LINUX)
    } else {
        None
    }
}

pub fn delivery_payload(version: &str, platform: &str, url: &str, archive: &str) -> String {
    format!("aster-update:1\n{version}\n{platform}\n{url}\n{archive}")
}

pub fn base64_encode(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    STANDARD_NO_PAD.decode(text.trim().trim_end_matches('=')).ok()
}

#[cfg(test)]
#[path = "../test/update.rs"]
mod tests;
