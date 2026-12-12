use aster_platform::{ClipboardData, ClipboardReceiver};
use std::io;
use std::sync::mpsc;
use std::time::Duration;

pub(crate) trait Access: Send + 'static {
    fn open(&mut self) -> bool;
    fn read(&mut self, images: bool) -> Option<io::Result<ClipboardData>>;
    fn write(&mut self, text: String, html: Option<String>);
    fn close(&mut self);
}

enum Operation {
    Read(bool, ClipboardReceiver),
    Write(String, Option<String>),
    Deferred(aster_core::folders::DeferredText),
}

#[derive(Clone)]
pub(crate) struct Clipboard(mpsc::Sender<Operation>);

impl Clipboard {
    pub fn start(mut access: impl Access) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new().name("aster-clipboard".into()).spawn(move || {
            for operation in rx {
                let operation = match operation {
                    Operation::Deferred(read) => match read() {
                        Some(text) if !text.is_empty() => Operation::Write(text, None),
                        _ => continue,
                    },
                    other => other,
                };
                let opened = (0..10).any(|attempt| {
                    if attempt > 0 { std::thread::sleep(Duration::from_millis(5)); }
                    access.open()
                });
                match operation {
                    Operation::Read(images, receive) => {
                        let data = opened.then(|| access.read(images)).flatten();
                        if opened { access.close(); }
                        receive(data.unwrap_or_else(|| Ok(ClipboardData::Text(String::new()))));
                    }
                    Operation::Write(text, html) if opened => {
                        access.write(text, html);
                        access.close();
                    }
                    Operation::Write(..) => tracing::debug!("clipboard busy"),
                    Operation::Deferred(_) => unreachable!(),
                }
            }
        })?;
        Ok(Self(tx))
    }

    pub fn read(&self, images: bool, receive: ClipboardReceiver) -> io::Result<()> {
        self.0.send(Operation::Read(images, receive)).map_err(|_| io::Error::other("clipboard worker stopped"))
    }

    pub fn deferred(&self) -> aster_core::folders::ClipboardQueue {
        let queue = self.0.clone();
        std::sync::Arc::new(move |read| {
            if queue.send(Operation::Deferred(read)).is_err() { tracing::warn!("clipboard worker stopped"); }
        })
    }

    pub fn write(&self, text: &str, html: Option<&str>) {
        if !text.is_empty() && self.0.send(Operation::Write(text.to_owned(), html.map(str::to_owned))).is_err() {
            tracing::warn!("clipboard worker stopped");
        }
    }
}

#[cfg(test)]
#[path = "../test/clipboard.rs"]
mod tests;
