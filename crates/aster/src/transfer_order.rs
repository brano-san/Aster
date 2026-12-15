use crate::zmodem::Transfer;
use crossbeam_channel::{bounded, Receiver, Sender};
use std::ops::{Deref, DerefMut};

pub struct Transfers {
    available: Receiver<Box<Transfer>>,
    release: Sender<Box<Transfer>>,
}

impl Transfers {
    pub fn new(transfer: Transfer) -> Self {
        let (release, available) = bounded(1);
        release.send(Box::new(transfer)).unwrap();
        Self { available, release }
    }

    pub fn turn(&self) -> impl DerefMut<Target = Transfer> + '_ {
        Turn { owner: self, current: Some(self.available.recv().unwrap()) }
    }

    #[cfg(test)]
    pub fn occupied(&self) -> bool { self.available.is_empty() }
}

struct Turn<'a> {
    owner: &'a Transfers,
    current: Option<Box<Transfer>>,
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
