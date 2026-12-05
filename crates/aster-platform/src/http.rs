use crate::PlatformError;

pub const MAX_RESPONSE: usize = 16 * 1024 * 1024;
pub type Headers = Vec<(String, String)>;
pub type Response = (u16, Headers, Vec<u8>);

pub struct Endpoint<'a> { pub host: &'a str, pub port: u16, pub resource: String }

pub fn validate<'a>(method: &str, url: &'a str, headers: &[(String, String)], body: &[u8]) -> Result<Endpoint<'a>, PlatformError> {
    let bad = || PlatformError::new(-1, "Invalid HTTPS request");
    if !matches!(method, "GET" | "PUT") || body.len() > MAX_RESPONSE || url.contains(['#', '\\'])
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
        || headers.iter().any(|(k, v)| k.is_empty() || !k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') || v.chars().any(char::is_control)) { return Err(bad()); }
    let rest = url.strip_prefix("https://").ok_or_else(bad)?;
    let (authority, resource) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    if authority.is_empty() || authority.contains('@') { return Err(bad()); }
    let (host, suffix) = if let Some(ip) = authority.strip_prefix('[') {
        let (ip, suffix) = ip.split_once(']').ok_or_else(bad)?;
        ip.parse::<std::net::Ipv6Addr>().map_err(|_| bad())?;
        (ip, suffix)
    } else {
        let split = authority.find(':').unwrap_or(authority.len());
        let (name, suffix) = authority.split_at(split);
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.')) { return Err(bad()); }
        (name, suffix)
    };
    let port = if suffix.is_empty() { 443 } else { suffix.strip_prefix(':').and_then(|p| p.parse::<u16>().ok()).filter(|p| *p != 0).ok_or_else(bad)? };
    let resource = if resource.starts_with('/') { resource.into() } else { format!("/{resource}") };
    Ok(Endpoint { host, port, resource })
}
