use aster_core::input::Event;
use std::cell::{Cell, RefCell};
use windows::core::{implement, Ref, Result};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, POINTL, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
use windows::Win32::System::Ole::{IDropTarget, IDropTarget_Impl, OleInitialize, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop, CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_APP};

pub(crate) const WM_DROP_EVENT: u32 = WM_APP + 6;

thread_local! {
    static OLE: Cell<bool> = const { Cell::new(false) };
}

#[implement(IDropTarget)]
struct DropTarget {
    hwnd: HWND,
    paths: RefCell<Vec<String>>,
}

impl DropTarget {
    fn post(&self, event: Event) {
        let event = Box::into_raw(Box::new(event));
        unsafe { SendMessageW(self.hwnd, WM_DROP_EVENT, Some(WPARAM(0)), Some(LPARAM(event as isize))) };
    }

    fn client(&self, pt: &POINTL) -> (f32, f32) {
        let mut p = POINT { x: pt.x, y: pt.y };
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut p);
        }
        (p.x as f32, p.y as f32)
    }

    fn effect(&self, effect: *mut DROPEFFECT) {
        if !effect.is_null() {
            unsafe { *effect = if self.paths.borrow().is_empty() { DROPEFFECT_NONE } else { DROPEFFECT_COPY } };
        }
    }
}

fn dropped_paths(data: &IDataObject) -> Vec<String> {
    let format = FORMATETC { cfFormat: CF_HDROP.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
    let Ok(mut medium) = (unsafe { data.GetData(&format) }) else { return Vec::new() };
    let drop = HDROP(unsafe { medium.u.hGlobal.0 });
    let count = unsafe { DragQueryFileW(drop, u32::MAX, None) };
    let mut paths = Vec::with_capacity(count as usize);
    for i in 0..count {
        let len = unsafe { DragQueryFileW(drop, i, None) } as usize;
        let mut buf = vec![0u16; len + 1];
        let got = unsafe { DragQueryFileW(drop, i, Some(&mut buf)) } as usize;
        paths.push(String::from_utf16_lossy(&buf[..got]));
    }
    unsafe { ReleaseStgMedium(&mut medium) };
    paths
}

impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        *self.paths.borrow_mut() = data.as_ref().map(dropped_paths).unwrap_or_default();
        self.effect(effect);
        let count = self.paths.borrow().len();
        if count > 0 {
            let (x, y) = self.client(pt);
            self.post(Event::FileDragOver { x, y, count });
        }
        Ok(())
    }

    fn DragOver(&self, _keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.effect(effect);
        let count = self.paths.borrow().len();
        if count > 0 {
            let (x, y) = self.client(pt);
            self.post(Event::FileDragOver { x, y, count });
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        self.paths.borrow_mut().clear();
        self.post(Event::FileDragLeave);
        Ok(())
    }

    fn Drop(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let mut paths = std::mem::take(&mut *self.paths.borrow_mut());
        if paths.is_empty() {
            paths = data.as_ref().map(dropped_paths).unwrap_or_default();
        }
        if !effect.is_null() {
            unsafe { *effect = if paths.is_empty() { DROPEFFECT_NONE } else { DROPEFFECT_COPY } };
        }
        let (x, y) = self.client(pt);
        if paths.is_empty() {
            self.post(Event::FileDragLeave);
        } else {
            self.post(Event::FilesDropped { x, y, paths });
        }
        Ok(())
    }
}

pub(crate) fn register(hwnd: HWND) -> bool {
    if !OLE.get() {
        if unsafe { OleInitialize(None) }.is_err() {
            return false;
        }
        OLE.set(true);
    }
    let target: IDropTarget = DropTarget { hwnd, paths: RefCell::new(Vec::new()) }.into();
    unsafe { RegisterDragDrop(hwnd, &target) }.is_ok()
}

pub(crate) fn revoke(hwnd: HWND) {
    unsafe {
        let _ = RevokeDragDrop(hwnd);
    }
}

pub(crate) unsafe fn take_event(lp: LPARAM) -> Option<Event> {
    let event = lp.0 as *mut Event;
    (!event.is_null()).then(|| *unsafe { Box::from_raw(event) })
}
