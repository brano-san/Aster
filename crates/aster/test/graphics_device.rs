use super::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Debug)]
struct Device {
    id: u32,
    software: bool,
    lost: Rc<Cell<bool>>,
}

struct Factory {
    created: RefCell<Vec<(u32, Rc<Cell<bool>>)>>,
    hardware_fails: bool,
}

impl Factory {
    fn new(hardware_fails: bool) -> Self {
        Self { created: RefCell::new(Vec::new()), hardware_fails }
    }

    fn create(&self, software: bool) -> Result<Device, String> {
        if !software && self.hardware_fails { return Err("no adapter".into()); }
        let mut created = self.created.borrow_mut();
        let id = created.len() as u32 + 1;
        let lost = Rc::new(Cell::new(false));
        created.push((id, lost.clone()));
        Ok(Device { id, software, lost })
    }

    fn lose(&self, id: u32) {
        self.created.borrow()[id as usize - 1].1.set(true);
    }
}

fn lost(device: &Device) -> bool {
    device.lost.get()
}

#[test]
fn a_device_lost_while_no_window_draws_is_replaced_on_the_next_request() {
    let factory = Factory::new(false);
    let mut slot = None;
    assert_eq!(current(&mut slot, false, lost, |s| factory.create(s)).unwrap().id, 1);
    factory.lose(1);
    assert_eq!(current(&mut slot, false, lost, |s| factory.create(s)).unwrap().id, 2);
    assert_eq!(current(&mut slot, false, lost, |s| factory.create(s)).unwrap().id, 2);
}

#[test]
fn a_late_loss_report_keeps_the_device_another_window_already_recreated() {
    let factory = Factory::new(false);
    let mut slot = None;
    current(&mut slot, false, lost, |s| factory.create(s)).unwrap();
    factory.lose(1);
    forget_lost(&mut slot, lost);
    assert_eq!(current(&mut slot, false, lost, |s| factory.create(s)).unwrap().id, 2);
    forget_lost(&mut slot, lost);
    assert_eq!(current(&mut slot, false, lost, |s| factory.create(s)).unwrap().id, 2);
    assert_eq!(factory.created.borrow().len(), 2);
}

#[test]
fn hardware_failure_falls_back_to_software_once() {
    let factory = Factory::new(true);
    let mut slot = None;
    let device = current(&mut slot, false, lost, |s| factory.create(s)).unwrap();
    assert!(device.software);
    assert!(current(&mut slot, true, lost, |_| Err::<Device, _>("unused".to_string())).unwrap().software);
    assert!(Factory::new(true).create(false).is_err());
    let mut empty: Option<Device> = None;
    assert!(current(&mut empty, true, lost, |_| Err::<Device, _>("software failed".to_string())).is_err());
    assert!(empty.is_none());
}
