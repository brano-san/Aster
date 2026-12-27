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
    sections: Option<sync::Sections>,
    #[serde(default)]
    place: String,
    #[serde(default)]
    known: sync::Known,
    #[serde(default)]
    refused: bool,
}

fn target(prefs: &Preferences) -> String {
    digest(&serde_json::json!([prefs.backend, prefs.url, prefs.name, prefs.parts]).to_string())
}

fn place(prefs: &Preferences) -> String { target(&Preferences { parts: Vec::new(), ..prefs.clone() }) }

fn automatic(remote: &Document, baseline: Option<&Baseline>, known: bool, local_changed: bool, plan: &sync::Plan) -> sync::Direction {
    if plan.settled() { return sync::Direction::Nothing; }
    let Some(base) = baseline else { return if known && !plan.unmet { plan.direction(false, false) } else { sync::Direction::Conflict } };
    plan.direction(local_changed, remote.tag.is_none() || remote.tag != base.tag)
}

#[derive(Serialize, Deserialize)]
struct Sent {
    text: String,
    local: String,
    target: String,
    #[serde(default)]
    sections: Option<sync::Sections>,
    #[serde(default)]
    place: String,
    #[serde(default)]
    known: sync::Known,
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

pub(crate) fn exchange(path: &Path, access: &Mutex<crate::config_file::ConfigAccess>, machine: &str, prefs: &Preferences, operation: Operation, request: impl Fn(&str, Headers, &[u8]) -> Result<Response, Issue>) -> Result<Report, Issue> {
    let (report, unpublished) = pass(path, access, machine, prefs, operation, &request)?;
    if !unpublished { return Ok(report); }
    Ok(match pass(path, access, machine, prefs, Operation::Automatic, &request) {
        Ok((next, _)) => crate::sync::followed(report, next),
        Err(error) => {
            tracing::warn!("sections kept during sync are not sent yet: {}", error.message());
            report
        }
    })
}

fn pass(path: &Path, access: &Mutex<crate::config_file::ConfigAccess>, machine: &str, prefs: &Preferences, operation: Operation, request: impl Fn(&str, Headers, &[u8]) -> Result<Response, Issue>) -> Result<(Report, bool), Issue> {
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
        return Ok((Report { synced, ..Default::default() }, false));
    }
    let (local, config) = crate::config_file::with_access(access, |guard| guard.load_sync(path))?;
    if !prefs.same_target(&config.sync) || operation == Operation::Automatic && !config.sync.automatic { return Err(Issue::Changed); }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let mark = |text: &str, sections: Option<&sync::Sections>| sync::extract_agreed(text, &prefs.parts, sections).map(|text| digest(&text)).map_err(Issue::Snapshot);
    let sent_path = path.with_file_name(format!("sync-https-{}.pending.json", digest(url)));
    let state = load::<Baseline>(&state_path)?;
    let place = place(prefs);
    let sent = load::<Sent>(&sent_path)?.flatten().filter(|sent| sent.target == target(prefs) || sent.place == place);
    let delivered = remote.as_ref().and_then(|doc| sent.filter(|sent| sent.text == digest(&doc.text))
        .map(|sent| Baseline { tag: doc.tag.clone(), local: sent.local, target: sent.target, saved: Some(now), sections: sent.sections, place: sent.place, known: sent.known, refused: false }));
    let damaged = matches!(state, Some(None)) && delivered.is_none();
    if let Some(base) = &delivered {
        check()?;
        save(&state_path, base)?;
    }
    let received = delivered.is_some();
    let stored = delivered.or(state.flatten());
    let base = stored.as_ref().filter(|base| base.target == target(prefs));
    let known = stored.as_ref().filter(|base| base.place == place).map(|base| &base.known);
    let record = stored.as_ref().filter(|_| base.is_some() || known.is_some());
    let accepted = matches!(operation, Operation::Download(_));
    let remember = |text: &str, sections: &sync::Sections| sync::remember(text, &prefs.parts, sections, known, accepted).map_err(Issue::Snapshot);
    let origin = crate::sync::new_origin();
    let ids = [remote.as_ref().and_then(|doc| doc.tag.as_deref()), base.and_then(|base| base.tag.as_deref())].map(Option::unwrap_or_default);
    let agreed = base.map(|base| sync::Base { sections: base.sections.as_ref(), snapshot: ids[1] });
    let plan = |remote: Option<&Document>| sync::Plan::new(&local, remote.map(|doc| sync::Snapshot { text: &doc.text, id: ids[0] }), &prefs.parts, agreed, known, &origin).map_err(Issue::Snapshot);
    let upload = matches!(operation, Operation::Upload { .. } | Operation::KeepLocal(_));
    let plan = plan(remote.as_ref()).or_else(|error| if upload { plan(None) } else { Err(error) })?;
    let local_changed = base.map(|base| Ok::<_, Issue>(mark(&local, base.sections.as_ref())? != base.local)).transpose()?.unwrap_or(true);
    let mut tag = remote.as_ref().and_then(|doc| doc.tag.clone());
    let direction = match &operation {
        Operation::Download(_) => sync::Direction::Download,
        Operation::Upload { .. } if damaged && remote.is_some() && !plan.settled() => sync::Direction::Conflict,
        Operation::Upload { .. } | Operation::KeepLocal(_) => sync::Direction::Upload,
        Operation::Automatic => remote.as_ref().map_or(sync::Direction::Upload, |doc| automatic(doc, base, known.is_some(), local_changed, &plan)),
        _ => return Err(Issue::Changed),
    };
    let writes = matches!(direction, sync::Direction::Upload | sync::Direction::Conflict);
    let waits = operation == Operation::Automatic && writes && !plan.edited(base.is_some() && local_changed) && (remote.is_some() || record.is_some());
    let withheld = waits && base.is_some_and(|base| (remote.is_none() || base.tag == tag) && crate::sync::withheld(base.refused, base.saved, now));
    let untagged = waits && direction == sync::Direction::Upload && remote.is_some() && tag.is_none();
    let mut refused = withheld;
    if let Some((doc, version)) = remote.as_ref().zip(tag.as_ref()).filter(|_| waits && !withheld && direction == sync::Direction::Conflict) {
        let headers = vec![("If-Match".into(), version.clone()), ("If-None-Match".into(), "*".into()), ("Content-Type".into(), "application/toml; charset=utf-8".into())];
        let probe = request("PUT", headers, doc.text.as_bytes())?;
        refused = crate::sync::declined(&if probe.0 == 412 { Ok(()) } else { Err(Issue::Http(probe.0)) });
    }
    let mut offered = refused && direction == sync::Direction::Upload;
    let mut unpublished = false;
    let (merged, sections) = match direction {
        _ if withheld && !received && !local_changed && (remote.is_none() || base.is_some_and(|base| base.place == place && base.sections.as_ref() == Some(&plan.undisputed.1))) =>
            return Ok((Report { synced: base.and_then(|base| base.saved), ..Default::default() }, false)),
        _ if refused => plan.undisputed,
        sync::Direction::Conflict => return Err(Issue::HttpConflict(tag)),
        sync::Direction::Download => {
            if remote.is_none() { return Err(Issue::Missing); }
            unpublished = plan.unpublished && prefs.automatic;
            (plan.taken, plan.agreed)
        }
        sync::Direction::Upload if !untagged => {
            if remote.is_some() && tag.is_none() { return Err(Issue::StrongTag); }
            let expected = match &operation {
                Operation::KeepLocal(value) => value.as_deref(),
                Operation::Automatic if remote.is_some() => tag.as_deref(),
                _ => stored.as_ref().and_then(|b| b.tag.as_deref()).or(tag.as_deref()),
            };
            check()?;
            let snapshot = plan.snapshot(machine, now).map_err(Issue::Snapshot)?;
            let sections = plan.sent();
            let known = remember(&local, &sections)?;
            save(&sent_path, &Sent { text: digest(&snapshot), local: mark(&local, Some(&sections))?, target: target(prefs), sections: Some(sections), place: place.clone(), known })?;
            let written = write(&request, &snapshot, expected);
            refused = waits && crate::sync::declined(&written);
            offered = refused;
            if refused { plan.undisputed } else {
                tag = written?;
                (plan.kept, plan.announced)
            }
        }
        _ if !received && !local_changed && base.is_some_and(|base| base.tag == tag && base.place == place && base.sections.as_ref() == Some(&plan.agreed)) =>
            return Ok((Report { synced: base.and_then(|base| base.saved), ..Default::default() }, false)),
        _ => (plan.kept, plan.agreed),
    };
    check()?;
    crate::config_file::with_access(access, |guard| guard.save_sync(path, &local, &merged))?;
    let state = if let Some(record) = record.filter(|_| refused && remote.is_none()) {
        let sections = if base.is_some() { record.sections.clone() } else { Some(Default::default()) };
        let known = remember(&merged, sections.as_ref().unwrap_or(&Default::default()))?;
        Baseline { tag: record.tag.clone(), local: mark(&merged, sections.as_ref())?, target: target(prefs), saved: Some(now), sections, place, known, refused }
    } else {
        let known = remember(&merged, &sections)?;
        Baseline { tag, local: mark(&merged, Some(&sections))?, target: target(prefs), saved: Some(now), sections: Some(sections), place, known, refused }
    };
    check()?;
    save(&state_path, &state)?;
    if !offered { crate::sync::forget(&sent_path)?; }
    let applied = direction == sync::Direction::Download || merged != local;
    Ok((Report { saved: Some(now), synced: Some(now), applied, ..Default::default() }, unpublished))
}

#[cfg(test)]
#[path = "../test/https_sync.rs"]
mod tests;
