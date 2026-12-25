use aster_core::sync::{self, Issue, Operation, Preferences, Report};
use aster_platform::{Platform, http::{Headers, Response}};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{io, path::Path, sync::Mutex, time::{SystemTime, UNIX_EPOCH}};

#[derive(Serialize, Deserialize)]
struct Baseline {
    tag: Option<String>,
    local: String,
    #[serde(default)]
    target: String,
    #[serde(default)]
    saved: Option<u64>,
    #[serde(default)]
    sections: bool,
}

fn target(prefs: &Preferences) -> String {
    digest(&serde_json::json!([prefs.backend, prefs.url, prefs.name, prefs.parts]).to_string())
}

fn automatic(remote: &Document, baseline: Option<&Baseline>, local_hash: &str, prefs: &Preferences) -> sync::Direction {
    let Some(base) = baseline.filter(|b| b.target == target(prefs)) else { return sync::Direction::Conflict };
    sync::decide(base.local != local_hash, remote.tag.is_none() || remote.tag != base.tag)
}

#[derive(Serialize, Deserialize)]
struct Sent {
    text: String,
    local: String,
    target: String,
    #[serde(default)]
    sections: bool,
}

fn load<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<Option<T>>, Issue> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes).inspect_err(|error| tracing::warn!("unreadable sync state: {error}")).ok())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn save(path: &Path, value: &impl Serialize) -> Result<(), Issue> {
    crate::sync::atomic_write(path, &serde_json::to_string(value).map_err(|error| Issue::Io(error.to_string()))?)
}

struct Document { text: String, tag: Option<String> }

fn digest(value: &str) -> String {
    use std::fmt::Write;
    let mut result = String::new();
    for byte in Sha256::digest(value.as_bytes()) { write!(result, "{byte:02x}").unwrap(); }
    result
}

fn key(url: &str) -> String { format!("sync/https/{}", digest(url.trim())) }

pub fn set_token<P: Platform>(url: &str, token: String) -> Result<(), Issue> {
    write_token(url, token, P::try_secret_delete, P::secret_set)
}

fn write_token(url: &str, token: String, delete: impl FnOnce(&str) -> bool, set: impl FnOnce(&str, &str) -> bool) -> Result<(), Issue> {
    aster_platform::http::validate("GET", url.trim(), &[], &[]).map_err(|_| Issue::Request)?;
    if token.is_empty() { return delete(&key(url)).then_some(()).ok_or(Issue::CredentialWrite); }
    if !token.bytes().all(|b| b.is_ascii_graphic()) { return Err(Issue::Token); }
    if set(&key(url), &token) { Ok(()) } else { Err(Issue::CredentialWrite) }
}

fn etag(headers: &Headers) -> Option<String> {
    headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("etag")).map(|(_, v)| v.trim())
        .filter(|v| v.len() >= 2 && v.starts_with('"') && v.ends_with('"') && v[1..v.len()-1].bytes().all(|b| b >= 0x21 && b != b'"' && b != 0x7f)).map(str::to_owned)
}

fn read(request: &impl Fn(&str, Headers, &[u8]) -> Result<Response, Issue>) -> Result<Option<Document>, Issue> {
    let (status, headers, body) = request("GET", Headers::new(), &[])?;
    match status {
        200 => Ok(Some(Document { text: String::from_utf8(body).map_err(|_| Issue::Encoding)?, tag: etag(&headers) })),
        404 => Ok(None),
        status => Err(Issue::Http(status)),
    }
}

fn write(request: &impl Fn(&str, Headers, &[u8]) -> Result<Response, Issue>, text: &str, expected: Option<&str>) -> Result<Option<String>, Issue> {
    let condition = match expected { Some(tag) => ("If-Match".into(), tag.into()), None => ("If-None-Match".into(), "*".into()) };
    let (status, headers, _) = request("PUT", vec![condition, ("Content-Type".into(), "application/toml; charset=utf-8".into())], text.as_bytes())?;
    if status == 412 { return Err(Issue::HttpConflict(read(request)?.and_then(|d| d.tag))); }
    if !(200..300).contains(&status) { return Err(Issue::Http(status)); }
    if let Some(tag) = etag(&headers) { return Ok(Some(tag)); }
    let doc = read(request)?.ok_or(Issue::Missing)?;
    if !sync::same_snapshot(&doc.text, text) { return Err(Issue::HttpConflict(doc.tag)); }
    Ok(doc.tag)
}

pub fn perform<P: Platform>(path: &Path, access: &Mutex<crate::config_file::ConfigAccess>, machine: &str, prefs: &Preferences, operation: Operation) -> Result<Report, Issue> {
    let url = prefs.url.trim();
    aster_platform::http::validate("GET", url, &[], &[]).map_err(|_| Issue::Request)?;
    let token = P::secret_get(&key(url)).filter(|value| !value.is_empty()).ok_or(Issue::MissingToken)?;
    let request = |method: &str, mut headers: Headers, body: &[u8]| {
        headers.push(("Authorization".into(), format!("Bearer {token}")));
        P::http_request(method, url, &headers, body, &|| crate::command_output::check().is_ok()).map_err(|_| Issue::Transport)
    };
    exchange(path, access, machine, prefs, operation, request)
}

fn exchange(path: &Path, access: &Mutex<crate::config_file::ConfigAccess>, machine: &str, prefs: &Preferences, operation: Operation, request: impl Fn(&str, Headers, &[u8]) -> Result<Response, Issue>) -> Result<Report, Issue> {
    let url = prefs.url.trim();
    let check = || crate::command_output::check().map_err(|_| Issue::Changed);
    let request = |method: &str, headers: Headers, body: &[u8]| {
        check()?;
        let response = request(method, headers, body);
        if check().is_err() {
            if method == "PUT" {
                tracing::warn!("sync cancelled during upload, remote result unknown");
                return Err(Issue::Transport);
            }
            return Err(Issue::Changed);
        }
        response
    };
    let remote = read(&request)?;
    let state_path = path.with_file_name(format!("sync-https-{}.json", digest(url)));
    if operation == Operation::List {
        if let Some(d) = remote { sync::metadata(&d.text).map_err(Issue::Snapshot)?; }
        let synced = load::<Baseline>(&state_path).ok().flatten().flatten().filter(|base| base.target == target(prefs)).and_then(|base| base.saved);
        return Ok(Report { synced, ..Default::default() });
    }
    let (local, config) = crate::config_file::with_access(access, |guard| guard.load_sync(path))?;
    if !prefs.same_target(&config.sync) || operation == Operation::Automatic && !config.sync.automatic { return Err(Issue::Changed); }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let snapshot = sync::extract_at(&local, &prefs.parts, machine, now).map_err(Issue::Snapshot)?;
    let fingerprint = |text| sync::extract_at(text, &prefs.parts, "", 0).map(|s| digest(&s)).map_err(Issue::Snapshot);
    let local_hash = fingerprint(&local)?;
    let sent_path = path.with_file_name(format!("sync-https-{}.pending.json", digest(url)));
    let state = load::<Baseline>(&state_path)?;
    let sent = load::<Sent>(&sent_path)?.flatten().filter(|sent| sent.target == target(prefs));
    let delivered = remote.as_ref().and_then(|doc| sent.filter(|sent| sent.text == digest(&doc.text))
        .map(|sent| Baseline { tag: doc.tag.clone(), local: sent.local, target: sent.target, saved: Some(now), sections: sent.sections }));
    let damaged = matches!(state, Some(None)) && delivered.is_none();
    if let Some(base) = &delivered {
        check()?;
        save(&state_path, base)?;
    }
    let received = delivered.is_some();
    let baseline = delivered.or(state.flatten());
    let unlisted = baseline.as_ref().is_none_or(|base| !base.sections && base.target == target(prefs));
    let kept = remote.as_ref().filter(|_| unlisted).map(|doc| sync::keep_new_sections(&local, &doc.text, &prefs.parts).map_err(Issue::Snapshot)).transpose()?;
    let same = remote.as_ref().is_some_and(|doc| sync::same_snapshot(&doc.text, &snapshot));
    let remote_tag = remote.as_ref().and_then(|d| d.tag.clone());
    let direction = match &operation {
        Operation::Download(_) => sync::Direction::Download,
        Operation::Upload { .. } if damaged && remote.is_some() && !same => sync::Direction::Conflict,
        Operation::Upload { .. } | Operation::KeepLocal(_) => sync::Direction::Upload,
        Operation::Automatic if same => sync::Direction::Nothing,
        Operation::Automatic => match (&remote, &baseline) {
            (None, _) => sync::Direction::Upload,
            (Some(doc), Some(base)) if unlisted => {
                let remote_changed = doc.tag.is_none() || doc.tag != base.tag;
                let edited = digest(&sync::extract_unlisted(&local, &prefs.parts).map_err(Issue::Snapshot)?) != base.local;
                sync::decide(edited || !remote_changed || kept.as_ref().is_some_and(|(_, clash)| *clash), remote_changed)
            }
            (Some(doc), base) => automatic(doc, base.as_ref(), &local_hash, prefs),
        },
        _ => return Err(Issue::Changed),
    };
    let mut tag = remote_tag;
    let mut applied = false;
    let merged = match direction {
        sync::Direction::Conflict => return Err(Issue::HttpConflict(tag)),
        sync::Direction::Download => {
            applied = true;
            let source = kept.map(|(source, _)| source).or_else(|| remote.map(|doc| doc.text)).ok_or(Issue::Missing)?;
            sync::merge(&local, &source, &prefs.parts).map_err(Issue::Snapshot)?
        }
        sync::Direction::Upload => {
            if remote.is_some() && tag.is_none() { return Err(Issue::StrongTag); }
            let expected = match &operation {
                Operation::KeepLocal(value) => value.as_deref(),
                _ => baseline.as_ref().and_then(|b| b.tag.as_deref()).or(tag.as_deref()),
            };
            check()?;
            save(&sent_path, &Sent { text: digest(&snapshot), local: local_hash.clone(), target: target(prefs), sections: true })?;
            tag = write(&request, &snapshot, expected)?;
            local.clone()
        }
        sync::Direction::Nothing if !received && baseline.as_ref().is_some_and(|b| b.local == local_hash && b.tag == tag && b.target == target(prefs)) => return Ok(Report { synced: baseline.and_then(|b| b.saved), ..Default::default() }),
        sync::Direction::Nothing => local.clone(),
    };
    check()?;
    crate::config_file::with_access(access, |guard| guard.save_sync(path, &local, &merged))?;
    let state = Baseline { tag, local: fingerprint(&merged)?, target: target(prefs), saved: Some(now), sections: true };
    check()?;
    save(&state_path, &state)?;
    match std::fs::remove_file(&sent_path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    Ok(Report { saved: Some(now), synced: Some(now), applied, ..Default::default() })
}

#[cfg(test)]
#[path = "../test/https_sync.rs"]
mod tests;
