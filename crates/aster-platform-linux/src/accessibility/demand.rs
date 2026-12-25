use std::future::poll_fn;
use std::pin::Pin;
use std::task::Poll;
use tokio::sync::mpsc;
use zbus::connection::Builder;
use zbus::export::futures_core::Stream;
use zbus::proxy::SignalStream;
use zbus::{OwnedVariant, Proxy};

const SERVICE: &str = "org.a11y.Bus";
const PATH: &str = "/org/a11y/bus";
const STATUS: &str = "org.a11y.Status";

pub(super) struct Demand {
    properties: Proxy<'static>,
    changes: SignalStream<'static>,
}

impl Demand {
    pub(super) async fn follow() -> zbus::Result<Self> {
        let session = Builder::session().method_timeout(super::TIMEOUT).build().await?;
        let properties = Proxy::new(&session, SERVICE, PATH, "org.freedesktop.DBus.Properties").await?;
        let changes = properties.receive_signal("PropertiesChanged").await?;
        Ok(Self { properties, changes })
    }

    async fn flag(&self, name: &str) -> Option<bool> {
        let value: OwnedVariant = self.properties.call("Get", &(STATUS, name)).await
            .inspect_err(|error| tracing::debug!("accessibility status {name}: {error}")).ok()?;
        bool::try_from(value).ok()
    }
}

pub(super) fn wanted(enabled: Option<bool>, reader: Option<bool>) -> bool {
    enabled != Some(false) || reader != Some(false)
}

pub(super) async fn read(demand: Option<&Demand>) -> bool {
    let Some(demand) = demand else { return true };
    wanted(demand.flag("IsEnabled").await, demand.flag("ScreenReaderEnabled").await)
}

pub(super) enum Wake {
    Tree,
    Status,
    Closed,
}

pub(super) async fn next(changed: &mut mpsc::Receiver<()>, demand: &mut Option<Demand>) -> Wake {
    poll_fn(|cx| {
        if let Poll::Ready(value) = changed.poll_recv(cx) {
            return Poll::Ready(if value.is_some() { Wake::Tree } else { Wake::Closed });
        }
        if let Some(following) = demand {
            if let Poll::Ready(signal) = Pin::new(&mut following.changes).poll_next(cx) {
                if signal.is_some() { return Poll::Ready(Wake::Status); }
                *demand = None;
            }
        }
        Poll::Pending
    }).await
}
