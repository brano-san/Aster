use crate::system_request::{run, QUERY_TIMEOUT};
use aster_core::input::Event;
use std::cell::Cell;
use std::future::poll_fn;
use std::pin::Pin;
use std::time::Duration;
use zbus::export::futures_core::Stream;
use zbus::proxy::SignalStream;
use zbus::{Message, OwnedVariant, Proxy, Variant};

const SERVICE: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const INTERFACE: &str = "org.freedesktop.portal.Settings";
const APPEARANCE: &str = "org.freedesktop.appearance";
const COLOR_SCHEME: &str = "color-scheme";
const SCHEMA: &str = "org.gnome.desktop.interface";
const KEY: &str = "enable-animations";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Setting {
    Dark(bool),
    Animations(bool),
}

pub(crate) struct Settings {
    pub dark: Cell<bool>,
    pub animations: Cell<bool>,
}

impl Default for Settings {
    fn default() -> Self { Self { dark: Cell::new(true), animations: Cell::new(true) } }
}

impl Settings {
    pub fn apply(&self, setting: Setting) -> Option<Event> {
        match setting {
            Setting::Dark(dark) => (self.dark.replace(dark) != dark).then_some(Event::ThemeChanged { dark }),
            Setting::Animations(on) => (self.animations.replace(on) != on).then_some(Event::Animations(on)),
        }
    }
}

fn setting(namespace: &str, key: &str, mut value: &Variant) -> Option<Setting> {
    while let Variant::Variant(inner) = value { value = inner; }
    match (namespace, key, value) {
        (APPEARANCE, COLOR_SCHEME, Variant::U32(scheme)) => Some(Setting::Dark(*scheme == 1)),
        (SCHEMA, KEY, Variant::Bool(on)) => Some(Setting::Animations(*on)),
        _ => None,
    }
}

fn changed(message: &Message) -> Option<Setting> {
    let body = message.body();
    let (namespace, key, value): (&str, &str, Variant) = body.deserialize().ok()?;
    setting(namespace, key, &value)
}

async fn connect() -> zbus::Result<(Proxy<'static>, SignalStream<'static>)> {
    let bus = zbus::connection::Builder::session().method_timeout(Duration::from_secs(3)).build().await?;
    let portal = Proxy::new(&bus, SERVICE, PATH, INTERFACE).await?;
    let changes = portal.receive_signal("SettingChanged").await?;
    Ok((portal, changes))
}

async fn read(portal: &Proxy<'_>, namespace: &str, key: &str) -> Option<Setting> {
    let value: OwnedVariant = portal.call("Read", &(namespace, key)).await
        .inspect_err(|error| tracing::debug!("desktop setting {key}: {error}")).ok()?;
    setting(namespace, key, &value)
}

async fn report_current(ask: impl AsyncFn(&str, &str) -> Option<Setting>, local: impl FnOnce() -> Option<Setting>, report: impl Fn(Setting) -> bool) -> bool {
    let dark = match ask(APPEARANCE, COLOR_SCHEME).await {
        None => ask(APPEARANCE, COLOR_SCHEME).await,
        known => known,
    };
    if dark.is_some_and(|setting| !report(setting)) { return false; }
    ask(SCHEMA, KEY).await.or_else(local).is_none_or(report)
}

async fn follow(report: impl Fn(Setting) -> bool) {
    let session = connect().await.inspect_err(|error| tracing::debug!("desktop settings: {error}")).ok();
    let ask = async |namespace: &str, key: &str| match &session {
        Some((portal, _)) => read(portal, namespace, key).await,
        None => None,
    };
    if !report_current(ask, || query("gsettings", &["get", SCHEMA, KEY], QUERY_TIMEOUT).map(Setting::Animations), &report).await { return; }
    let Some((_portal, mut changes)) = session else { return };
    while let Some(message) = poll_fn(|cx| Pin::new(&mut changes).poll_next(cx)).await {
        if changed(&message).is_some_and(|setting| !report(setting)) { return; }
    }
}

pub(crate) fn watch(report: impl Fn(Setting) -> bool + Send + 'static) {
    let started = std::thread::Builder::new().name("aster-settings".into()).spawn(move || {
        match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(runtime) => runtime.block_on(follow(report)),
            Err(error) => tracing::warn!("desktop settings: {error}"),
        }
    });
    if let Err(error) = started { tracing::warn!("desktop settings: {error}"); }
}

fn query(program: &str, args: &[&str], timeout: Duration) -> Option<bool> {
    let output = run(crate::child_env::command(program).args(args), true, timeout).ok()?;
    parse(std::str::from_utf8(&output).ok()?)
}

fn parse(output: &str) -> Option<bool> {
    let mut value = output.trim();
    if let Some(tuple) = value.strip_prefix('(') {
        value = tuple.strip_suffix(')')?.trim_end().strip_suffix(',')?.trim();
    }
    while let Some(variant) = value.strip_prefix('<') {
        value = variant.strip_suffix('>')?.trim();
    }
    value.parse().ok()
}

#[cfg(test)]
#[path = "../test/system_settings.rs"]
mod tests;
