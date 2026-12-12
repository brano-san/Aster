use aster_core::input::{Key, Mods};
use std::collections::HashMap;
use std::future::{poll_fn, Future};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;
use zbus::{Connection, Proxy};
use zbus::export::futures_core::Stream;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const SERVICE: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const INTERFACE: &str = "org.freedesktop.portal.GlobalShortcuts";
const ACTION: &str = "toggle-window";

type Error = Box<dyn std::error::Error + Send + Sync>;
type Properties = HashMap<String, OwnedValue>;

async fn connect() -> Result<Connection, Error> {
    Ok(zbus::connection::Builder::session()?.method_timeout(Duration::from_secs(3)).build().await?)
}

async fn probe() -> Result<Connection, Error> {
    tokio::time::timeout(Duration::from_secs(2), async {
        let bus = connect().await?;
        let portal = Proxy::new(&bus, SERVICE, PATH, INTERFACE).await?;
        if portal.get_property::<u32>("version").await? == 0 { return Err("unsupported shortcut portal".into()); }
        drop(portal);
        Ok::<_, Error>(bus)
    }).await?
}

pub fn available() -> bool {
    tokio::runtime::Builder::new_current_thread().enable_all().build().is_ok_and(|rt| rt.block_on(probe()).is_ok())
}

fn trigger(key: Key, mods: Mods) -> Option<String> {
    let name = match key {
        Key::Char(c) if c.is_ascii_alphanumeric() => c.to_ascii_lowercase().to_string(),
        Key::Char(c) => match c {
            '\x60' => "grave", '-' => "minus", '=' => "equal", ',' => "comma", '.' => "period", '/' => "slash",
            '\\' => "backslash", ';' => "semicolon", '\'' => "apostrophe", '[' => "bracketleft", ']' => "bracketright",
            _ => return None,
        }.into(),
        Key::F(n) => format!("F{n}"),
        Key::Enter => "Return".into(), Key::PageUp => "Page_Up".into(), Key::PageDown => "Page_Down".into(),
        Key::Backspace => "BackSpace".into(), Key::Space => "space".into(), Key::Apps => "Menu".into(),
        Key::NumPlus => "KP_Add".into(), Key::NumMinus => "KP_Subtract".into(), Key::NumStar => "KP_Multiply".into(), Key::NumSlash => "KP_Divide".into(),
        Key::Up | Key::Down | Key::Left | Key::Right | Key::Home | Key::End | Key::Tab | Key::Escape | Key::Delete | Key::Insert => format!("{key:?}"),
        _ => return None,
    };
    let mut parts = Vec::new();
    for (enabled, text) in [(mods.ctrl, "CTRL"), (mods.alt, "ALT"), (mods.shift, "SHIFT"), (mods.meta, "LOGO")] {
        if enabled { parts.push(text); }
    }
    parts.push(&name);
    Some(parts.join("+"))
}

async fn reply_within<T>(reply: impl Future<Output = Option<T>>, limit: Duration) -> Result<T, Error> {
    tokio::time::timeout(limit, reply).await?.ok_or_else(|| "shortcut request closed".into())
}

async fn while_open<T>(closed: &mut (impl Stream + Unpin), task: impl Future<Output = T>) -> Option<T> {
    let mut task = std::pin::pin!(task);
    poll_fn(|cx| {
        if Pin::new(&mut *closed).poll_next(cx).is_ready() { Poll::Ready(None) } else { task.as_mut().poll(cx).map(Some) }
    }).await
}

async fn response<B: zbus::export::serde::Serialize + zbus::zvariant::DynamicType>(
    bus: &Connection, portal: &Proxy<'_>, token: &str, method: &str, body: &B,
) -> Result<Properties, Error> {
    let sender = bus.unique_name().ok_or("missing bus name")?.as_str().trim_start_matches(':').replace('.', "_");
    let path = format!("{PATH}/request/{sender}/{token}");
    let request = Proxy::new(bus, SERVICE, path.as_str(), "org.freedesktop.portal.Request").await?;
    let mut replies = request.receive_signal("Response").await?;
    let handle: OwnedObjectPath = portal.call(method, body).await?;
    if handle.as_str() != path { return Err("unexpected shortcut request handle".into()); }
    let reply = reply_within(poll_fn(|cx| Pin::new(&mut replies).poll_next(cx)), Duration::from_secs(120)).await?;
    let (status, properties): (u32, Properties) = reply.body().deserialize()?;
    if status != 0 { return Err("shortcut request declined".into()); }
    Ok(properties)
}

struct Registration(Option<Box<dyn FnOnce(bool) + Send>>);

impl Drop for Registration {
    fn drop(&mut self) {
        if let Some(report) = self.0.take() { report(false); }
    }
}

async fn listen(trigger: String, description: String, bound: &AtomicBool, mut registration: Registration, activate: impl Fn()) -> Result<(), Error> {
    let bus = probe().await?;
    let portal = Proxy::new(&bus, SERVICE, PATH, INTERFACE).await?;
    let options = HashMap::from([("handle_token", Value::from("create")), ("session_handle_token", Value::from("aster"))]);
    let mut info = response(&bus, &portal, "create", "CreateSession", &(options,)).await?;
    let handle = String::try_from(info.remove("session_handle").ok_or("missing shortcut session")?)?;
    let path = OwnedObjectPath::try_from(handle)?;
    let session = Proxy::new(&bus, SERVICE, path.as_str(), "org.freedesktop.portal.Session").await?;
    let mut closed = session.receive_signal("Closed").await?;
    let mut activations = portal.receive_signal("Activated").await?;
    let shortcut = HashMap::from([("description", Value::from(description)), ("preferred_trigger", Value::from(trigger))]);
    let options = HashMap::from([("handle_token", Value::from("bind"))]);
    let mut info = while_open(&mut closed, response(&bus, &portal, "bind", "BindShortcuts", &(&path, [(ACTION, shortcut)].as_slice(), "", options))).await.ok_or("shortcut session closed")??;
    let shortcuts = Vec::<(String, Properties)>::try_from(info.remove("shortcuts").ok_or("missing shortcut bindings")?)?;
    if !shortcuts.iter().any(|(id, _)| id == ACTION) { return Err("global shortcut was not bound".into()); }
    bound.store(true, Ordering::Release);
    if let Some(report) = registration.0.take() { report(true); }
    while let Some(Some(signal)) = while_open(&mut closed, poll_fn(|cx| Pin::new(&mut activations).poll_next(cx))).await {
        let (session, id, _, _): (OwnedObjectPath, String, u64, Properties) = signal.body().deserialize()?;
        if session == path && id == ACTION { activate(); }
    }
    Ok(())
}

pub(crate) struct Shortcut {
    key: (Key, Mods),
    bound: Arc<AtomicBool>,
    _cancel: tokio::sync::oneshot::Sender<()>,
}

impl Shortcut {
    pub fn set(slot: &mut Option<Self>, key: Option<(Key, Mods)>, report: Box<dyn FnOnce(bool) + Send>, activate: impl Fn() + Send + 'static) {
        if slot.as_ref().is_some_and(|s| Some(s.key) == key && s.bound.load(Ordering::Acquire)) { return report(true); }
        *slot = None;
        let Some((key, mods)) = key else { return report(true) };
        let Some(trigger) = trigger(key, mods) else { return report(false) };
        let registration = Registration(Some(report));
        let description = aster_core::i18n::t("Show or hide window").to_owned();
        let bound = Arc::new(AtomicBool::new(false));
        let state = bound.clone();
        let (cancel, mut done) = tokio::sync::oneshot::channel();
        let thread = std::thread::Builder::new().name("aster-global-shortcut".into()).spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(Error::from).and_then(|rt| rt.block_on(async {
                let mut worker = std::pin::pin!(listen(trigger, description, &state, registration, activate));
                poll_fn(|cx| if Pin::new(&mut done).poll(cx).is_ready() { Poll::Ready(Ok(())) } else { worker.as_mut().poll(cx) }).await
            }));
            state.store(false, Ordering::Release);
            if let Err(error) = result { tracing::warn!("global shortcut: {error}"); }
        });
        if thread.is_ok() { *slot = Some(Self { key: (key, mods), bound, _cancel: cancel }); }
    }
}

#[cfg(test)]
#[path = "../test/global_shortcut.rs"]
mod tests;
