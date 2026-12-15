pub fn device_name(component: &str) -> bool {
    let stem = component.split('.').next().unwrap_or_default().trim_end();
    if ["CON", "NUL", "AUX", "PRN", "CONIN$", "CONOUT$"].iter().any(|name| stem.eq_ignore_ascii_case(name)) { return true; }
    let Some((prefix, number)) = stem.split_at_checked(3) else { return false };
    (prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT"))
        && matches!(number, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
}

pub fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() || dir == "." {
        name.to_owned()
    } else if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

pub fn parent(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) => "/".to_owned(),
        Some(i) => trimmed[..i].to_owned(),
        None if path.starts_with('/') => "/".to_owned(),
        None => ".".to_owned(),
    }
}

#[cfg(test)]
#[path = "../test/remote_path.rs"]
mod tests;
