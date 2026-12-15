use crate::zmodem::Transfer;
use crossbeam_channel::{bounded, Receiver, Sender};
use std::ops::{Deref, DerefMut};

pub struct Transfers {
    available: Receiver<Box<Transfer>>,
    release: Sender<Box<Transfer>>,
    issued: std::sync::atomic::AtomicUsize,
    next: std::sync::Mutex<usize>,
    ready: std::sync::Condvar,
}

impl Transfers {
    pub fn new(transfer: Transfer) -> Self {
        let (release, available) = bounded(1);
        release.send(Box::new(transfer)).unwrap();
        Self { available, release, issued: Default::default(), next: Default::default(), ready: Default::default() }
    }

    pub fn turn(&self) -> Turn<'_> {
        Turn { owner: self, current: Some(self.available.recv().unwrap()) }
    }

    pub fn turn_until(&self, cancelled: &Receiver<()>) -> Option<Turn<'_>> {
        let current = self.available.try_recv().ok().or_else(|| crossbeam_channel::select! {
            recv(cancelled) -> _ => None,
            recv(self.available) -> turn => turn.ok(),
        });
        current.map(|current| Turn { owner: self, current: Some(current) })
    }

    #[cfg(test)]
    pub fn occupied(&self) -> bool { self.available.is_empty() }
}

pub struct Turn<'a> {
    owner: &'a Transfers,
    current: Option<Box<Transfer>>,
}

impl<'a> Turn<'a> {
    pub fn delivery(self) -> Delivery<'a> {
        let owner = self.owner;
        let number = owner.issued.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        drop(self);
        let next = owner.next.lock().unwrap();
        let next = owner.ready.wait_while(next, |next| *next != number).unwrap();
        Delivery { next, ready: &owner.ready }
    }
}

pub struct Delivery<'a> {
    next: std::sync::MutexGuard<'a, usize>,
    ready: &'a std::sync::Condvar,
}

impl Drop for Delivery<'_> {
    fn drop(&mut self) {
        *self.next = self.next.wrapping_add(1);
        self.ready.notify_all();
    }
}

impl Deref for Turn<'_> {
    type Target = Transfer;
    fn deref(&self) -> &Self::Target { self.current.as_deref().unwrap() }
}

impl DerefMut for Turn<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target { self.current.as_deref_mut().unwrap() }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.owner.release.try_send(self.current.take().unwrap()).unwrap();
    }
}

#[cfg(test)]
#[path = "../test/transfer_order.rs"]
mod tests;
