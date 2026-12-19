use aster_core::notifications::{Notification, NotificationEnd, Target};
use windows::core::{HSTRING, IInspectable};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{ToastDismissalReason, ToastDismissedEventArgs, ToastNotification, ToastNotificationManager};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::Shell::GetCurrentProcessExplicitAppUserModelID;

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() }
    }
}

fn xml_text(text: &str) -> String {
    let mut escaped = String::new();
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            c if c.is_control() || matches!(c, '\u{FFFE}' | '\u{FFFF}') => escaped.push(' '),
            c => escaped.push(c),
        }
    }
    escaped
}

fn app_id() -> windows::core::Result<Option<HSTRING>> {
    let Ok(raw_id) = (unsafe { GetCurrentProcessExplicitAppUserModelID() }) else { return Ok(None) };
    let id = unsafe { HSTRING::from_wide(raw_id.as_wide()) };
    unsafe { CoTaskMemFree(Some(raw_id.0.cast())) };
    Ok((!id.is_empty()).then_some(id))
}

fn group() -> HSTRING { HSTRING::from(format!("aster-{:x}", std::process::id())) }

pub(crate) struct TrackedToast {
    window: aster_platform::WindowId,
    target: Target,
    _toast: ToastNotification,
    missing: bool,
}

impl TrackedToast {
    pub(crate) fn new(window: aster_platform::WindowId, target: Target, toast: ToastNotification) -> Self {
        Self { window, target, _toast: toast, missing: false }
    }
}

fn history_tickets() -> windows::core::Result<Option<std::collections::HashSet<u64>>> {
    let Some(id) = app_id()? else { return Ok(None) };
    let entries = ToastNotificationManager::History()?.GetHistoryWithId(&id)?;
    let group = group();
    let mut tickets = std::collections::HashSet::new();
    for index in 0..entries.Size()? {
        let entry = entries.GetAt(index)?;
        if entry.Group()? == group {
            if let Ok(ticket) = u64::from_str_radix(&entry.Tag()?.to_string_lossy(), 16) { tickets.insert(ticket); }
        }
    }
    Ok(Some(tickets))
}

pub(crate) fn track_history(forget: impl Fn(aster_platform::WindowId, Target) + Send + 'static) -> std::sync::mpsc::Sender<TrackedToast> {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    let (send, receive) = mpsc::channel::<TrackedToast>();
    std::thread::spawn(move || {
        let apartment = unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.ok().map(|()| Apartment);
        let mut recent = std::collections::VecDeque::<Option<TrackedToast>>::new();
        let interval = Duration::from_secs(5);
        let mut next = Instant::now() + interval;
        loop {
            let watching = apartment.is_some() && recent.iter().flatten().any(|entry| matches!(entry.target, Target::Program { .. }));
            if watching && Instant::now() >= next {
                if let Ok(Some(tickets)) = history_tickets() {
                    for slot in &mut recent {
                        let Some(entry) = slot else { continue };
                        let Target::Program { ticket, .. } = entry.target else { continue };
                        let missing = !tickets.contains(&ticket);
                        if missing && entry.missing {
                            forget(entry.window, entry.target);
                            *slot = None;
                        } else {
                            entry.missing = missing;
                        }
                    }
                }
                next = Instant::now() + interval;
            }
            let entry = if watching {
                match receive.recv_timeout(next.saturating_duration_since(Instant::now())) {
                    Ok(entry) => entry,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            } else {
                let Ok(entry) = receive.recv() else { return };
                next = Instant::now() + interval;
                entry
            };
            if recent.len() == 64 {
                if let Some(old) = recent.pop_front().flatten() { forget(old.window, old.target); }
            }
            recent.push_back(Some(entry));
        }
    });
    send
}

fn dismissal(reason: ToastDismissalReason) -> NotificationEnd {
    match reason {
        ToastDismissalReason::UserCanceled | ToastDismissalReason::ApplicationHidden => NotificationEnd::Dismissed,
        _ => NotificationEnd::TimedOut,
    }
}

pub(crate) fn withdraw(ticket: u64) -> windows::core::Result<()> {
    let Some(id) = app_id()? else { return Ok(()) };
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)?; }
    let _apartment = Apartment;
    ToastNotificationManager::History()?.RemoveGroupedTagWithId(&HSTRING::from(format!("{ticket:x}")), &group(), &id)
}

pub(crate) fn toast(notification: &Notification, clicked: impl Fn() + Send + Sync + 'static, dismissed: impl Fn(NotificationEnd) + Send + Sync + 'static) -> windows::core::Result<Option<ToastNotification>> {
    let Some(id) = app_id()? else { return Ok(None) };
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)?; }
    let _apartment = Apartment;
    let doc = XmlDocument::new()?;
    let title = xml_text(&notification.title);
    let body = xml_text(&notification.body);
    doc.LoadXml(&HSTRING::from(format!("<toast><visual><binding template=\"ToastGeneric\"><text>{title}</text><text>{body}</text></binding></visual></toast>")))?;
    let toast = ToastNotification::CreateToastNotification(&doc)?;
    if let Target::Program { ticket, .. } = notification.target {
        toast.SetTag(&HSTRING::from(format!("{ticket:x}")))?;
        toast.SetGroup(&group())?;
    }
    toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(move |_, _| {
        clicked();
        Ok(())
    }))?;
    toast.Dismissed(&TypedEventHandler::<ToastNotification, ToastDismissedEventArgs>::new(move |_, args| {
        if let Some(reason) = args.as_ref().and_then(|args| args.Reason().ok()) { dismissed(dismissal(reason)); }
        Ok(())
    }))?;
    if !notification.is_withdrawn() {
        ToastNotificationManager::CreateToastNotifierWithId(&id)?.Show(&toast)?;
        if notification.is_withdrawn() {
            if let Target::Program { ticket, .. } = notification.target { withdraw(ticket)?; }
        }
    }
    Ok(Some(toast))
}

#[cfg(test)]
#[path = "../test/notifications.rs"]
mod tests;
