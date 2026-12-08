use crate::{NotificationReports, VtEvent};
use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;

const LIMIT: usize = 1024;
const MAX_PENDING: usize = 32;

#[derive(Default)]
struct Parts {
    title: Vec<u8>,
    body: Vec<u8>,
    report: NotificationReports,
}

#[derive(Default)]
pub(crate) struct Notifications {
    pending: BTreeMap<String, Parts>,
}

pub(crate) fn text(bytes: &[u8]) -> String {
    let input = String::from_utf8_lossy(bytes);
    let mut chars = input.chars().filter(|c| !c.is_control());
    let mut out: String = chars.by_ref().take(LIMIT).collect();
    if chars.next().is_some() { out.pop(); out.push('…'); }
    out
}

impl Notifications {
    pub fn parse(&mut self, payload: &[u8]) -> Option<VtEvent> {
        if let Some(body) = payload.strip_prefix(b"9;") {
            let first = body.split(|&b| b == b';').next()?;
            if std::str::from_utf8(first).ok().and_then(|v| v.parse::<u8>().ok()).is_some_and(|n| (1..=12).contains(&n)) { return None; }
            let body = text(body);
            if body.is_empty() { return None; }
            return Some(VtEvent::Notify { title: String::new(), body, id: String::new(), report: NotificationReports::default() });
        }
        if let Some(fields) = payload.strip_prefix(b"777;notify;") {
            let mut fields = fields.splitn(2, |&b| b == b';');
            return Some(VtEvent::Notify { title: text(fields.next()?), body: text(fields.next().unwrap_or_default()), id: String::new(), report: NotificationReports::default() });
        }
        let fields = payload.strip_prefix(b"99;")?;
        let separator = fields.iter().position(|&b| b == b';')?;
        let metadata = std::str::from_utf8(&fields[..separator]).ok()?;
        let data = &fields[separator+1..];
        let (mut id, mut part) = ("", "title");
        let (mut done, mut encoded, mut close, mut report) = (true, false, false, false);
        for (key, value) in metadata.split(':').filter_map(|field| field.split_once('=')) {
            match key {
                "i" => id = value,
                "p" => part = value,
                "d" => done = value != "0",
                "e" => encoded = value == "1",
                "c" => close = value == "1",
                "a" => report = value.split(',').any(|a| a == "report"),
                _ => {}
            }
        }
        if id.len() > 128 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.+".contains(&b)) { return None; }
        if part == "close" {
            self.pending.remove(id);
            return Some(VtEvent::CloseNotification(id.to_owned()));
        }
        if !matches!(part, "title" | "body") { return None; }
        if !done && self.pending.len() >= MAX_PENDING && !self.pending.contains_key(id) { return None; }
        let decoded;
        let bytes = if encoded {
            decoded = crate::graphics::base64(data, &AtomicBool::new(false))?;
            &decoded[..]
        } else { data };
        let mut parts = self.pending.remove(id).unwrap_or_default();
        let field = if part == "title" { &mut parts.title } else { &mut parts.body };
        let capacity = (4 * (LIMIT + 1)).saturating_sub(field.len());
        field.extend(bytes.iter().copied().filter(|&b| b >= 32 && b != 127).take(capacity));
        parts.report.activation |= report && !id.is_empty();
        parts.report.close |= close && !id.is_empty();
        if done {
            Some(VtEvent::Notify { title: text(&parts.title), body: text(&parts.body), id: id.into(), report: parts.report })
        } else {
            self.pending.insert(id.into(), parts);
            None
        }
    }
}

#[cfg(test)]
#[path = "../test/program_notifications.rs"]
mod tests;
