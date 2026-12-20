use aster_core::input::Event;
use aster_core::notifications::Notification;
use std::collections::HashMap;
use std::future::{poll_fn, Future};
use std::io;
use std::pin::Pin;
use std::task::Poll;
use std::time::Duration;
use zbus::export::futures_core::Stream;
use zbus::message::Type;
use zbus::{MatchRule, Message, MessageStream, OwnedVariant};

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const BUS: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";

fn escaped(text: &str) -> String {
    let mut body = String::new();
    for c in text.chars().take(1024).filter(|c| !c.is_control()) {
        match c {
            '&' => body.push_str("&amp;"),
            '<' => body.push_str("&lt;"),
            '>' => body.push_str("&gt;"),
            _ => body.push(c),
        }
    }
    body
}

pub(crate) fn show(notification: &Notification) -> io::Result<Option<Event>> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let clicked = runtime.block_on(crate::desktop::bus_call(Duration::from_secs(60), notify(notification)))?;
    Ok((clicked && !notification.is_withdrawn()).then_some(Event::NotificationClicked(notification.target)))
}

#[derive(Debug, PartialEq, Eq)]
enum Signal {
    Action(String, u32),
    Closed(String, u32),
    Lost(String),
}

fn signal(message: &Message) -> Option<Signal> {
    let header = message.header();
    if header.message_type() != Type::Signal { return None; }
    let sender = header.sender()?.as_str();
    let member = header.member()?.as_str();
    let path = header.path()?.as_str();
    let interface = header.interface()?.as_str();
    let body = message.body();
    if sender == BUS && path == BUS_PATH && interface == BUS && member == "NameOwnerChanged" {
        let (name, old, _): (&str, &str, &str) = body.deserialize().ok()?;
        return (name == SERVICE && !old.is_empty()).then(|| Signal::Lost(old.to_owned()));
    }
    if path != PATH || interface != SERVICE { return None; }
    match member {
        "ActionInvoked" => {
            let (id, action): (u32, &str) = body.deserialize().ok()?;
            (action == "default").then(|| Signal::Action(sender.to_owned(), id))
        }
        "NotificationClosed" => {
            let (id, _): (u32, u32) = body.deserialize().ok()?;
            Some(Signal::Closed(sender.to_owned(), id))
        }
        _ => None,
    }
}

fn outcome(signal: Signal, owner: &str, id: u32) -> Option<bool> {
    match signal {
        Signal::Action(sender, target) if sender == owner && target == id => Some(true),
        Signal::Closed(sender, target) if sender == owner && target == id => Some(false),
        Signal::Lost(old) if old == owner => Some(false),
        _ => None,
    }
}

async fn with_early_signals(stream: &mut (impl Stream<Item = zbus::Result<Message>> + Unpin), reply: impl Future<Output = zbus::Result<Message>>) -> zbus::Result<(Message, Vec<Signal>)> {
    let mut early = Vec::new();
    let mut reply = std::pin::pin!(reply);
    let response = poll_fn(|cx| loop {
        if let Poll::Ready(result) = reply.as_mut().poll(cx) { return Poll::Ready(result); }
        match Pin::new(&mut *stream).poll_next(cx) {
            Poll::Ready(Some(Ok(message))) => {
                if let Some(event) = signal(&message) {
                    if early.len() == 64 { return Poll::Ready(Err(zbus::Error::Failure("too many pending notification signals".into()))); }
                    early.push(event);
                }
            }
            Poll::Ready(Some(Err(error))) => return Poll::Ready(Err(error)),
            Poll::Ready(None) => return Poll::Ready(Err(zbus::Error::Failure("notification connection closed".into()))),
            Poll::Pending => return Poll::Pending,
        }
    }).await?;
    Ok((response, early))
}

async fn notify(notification: &Notification) -> zbus::Result<bool> {
    let bus = zbus::connection::Builder::session().method_timeout(Duration::from_secs(3)).build().await?;
    let daemon = zbus::fdo::DBusProxy::new(&bus).await?;
    let owner = MatchRule::builder().msg_type(Type::Signal).sender(BUS).path(BUS_PATH)
        .interface(BUS).member("NameOwnerChanged").arg(0, SERVICE).build()?;
    let events = MatchRule::builder().msg_type(Type::Signal).sender(SERVICE).path(PATH).interface(SERVICE).build()?;
    daemon.add_match_rule(owner).await?;
    daemon.add_match_rule(events).await?;
    let mut stream = MessageStream::from(&bus);
    if notification.is_withdrawn() { return Ok(false); }
    let actions = vec!["default", notification.action.as_str()];
    let hints = HashMap::<&str, OwnedVariant>::new();
    let body = ("Aster", 0u32, "", notification.title.as_str(), escaped(&notification.body), actions, hints, 12_000i32);
    let reply = bus.call_method(Some(SERVICE), PATH, Some(SERVICE), "Notify", &body);
    let (reply, early) = with_early_signals(&mut stream, reply).await?;
    let id: u32 = reply.body().deserialize()?;
    let header = reply.header();
    let owner = header.sender().ok_or_else(|| zbus::Error::Failure("missing notification sender".into()))?.as_str();
    let close = async {
        bus.call_method(Some(owner), PATH, Some(SERVICE), "CloseNotification", &(id,)).await?;
        Ok(())
    };
    follow(stream, early, owner, id, || notification.is_withdrawn(), close).await
}

async fn follow(
    mut stream: impl Stream<Item = zbus::Result<Message>> + Unpin,
    early: Vec<Signal>,
    owner: &str,
    id: u32,
    withdrawn: impl Fn() -> bool,
    close: impl Future<Output = zbus::Result<()>>,
) -> zbus::Result<bool> {
    let mut early = early.into_iter();
    loop {
        if withdrawn() {
            drop(stream);
            close.await?;
            return Ok(false);
        }
        let event = match early.next() {
            Some(event) => event,
            None => {
                let next = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx));
                match tokio::time::timeout(Duration::from_millis(100), next).await {
                    Err(_) => continue,
                    Ok(None) => return Ok(false),
                    Ok(Some(message)) => {
                        let Some(event) = signal(&message?) else { continue };
                        event
                    }
                }
            }
        };
        if let Some(clicked) = outcome(event, owner, id) { return Ok(clicked); }
    }
}

#[cfg(test)]
#[path = "../test/notifications.rs"]
mod tests;
