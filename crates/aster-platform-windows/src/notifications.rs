use aster_core::notifications::{Notification, Target};
use windows::core::{HSTRING, IInspectable};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{ToastDismissedEventArgs, ToastNotification, ToastNotificationManager};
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

pub(crate) fn withdraw(ticket: u64) -> windows::core::Result<()> {
    let Some(id) = app_id()? else { return Ok(()) };
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)?; }
    let _apartment = Apartment;
    ToastNotificationManager::History()?.RemoveGroupedTagWithId(&HSTRING::from(format!("{ticket:x}")), &group(), &id)
}

pub(crate) fn toast(notification: &Notification, clicked: impl Fn() + Send + 'static, dismissed: impl Fn() + Send + 'static) -> windows::core::Result<Option<ToastNotification>> {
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
    toast.Dismissed(&TypedEventHandler::<ToastNotification, ToastDismissedEventArgs>::new(move |_, _| {
        dismissed();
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
