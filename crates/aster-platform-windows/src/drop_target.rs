use aster_core::input::Event;
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard, PoisonError};
use windows::core::{implement, Ref, Result};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, POINTL, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
use windows::Win32::System::Ole::{IDropTarget, IDropTarget_Impl, OleInitialize, OleUninitialize, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop, CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_APP};

pub(crate) const WM_DROP_EVENT: u32 = WM_APP + 6;

thread_local! {
    static NEXT_EVENT: Cell<isize> = const { Cell::new(0) };
    static PENDING: RefCell<Option<(HWND, LPARAM, Event)>> = const { RefCell::new(None) };
}

#[implement(IDropTarget)]
struct DropTarget {
    window: usize,
    paths: Mutex<Vec<String>>,
}

impl DropTarget {
    fn hwnd(&self) -> HWND {
        HWND(self.window as *mut c_void)
    }

    fn paths(&self) -> MutexGuard<'_, Vec<String>> {
        self.paths.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn post(&self, event: Event) {
        dispatch(self.hwnd(), event, |key| {
            unsafe { SendMessageW(self.hwnd(), WM_DROP_EVENT, Some(WPARAM(0)), Some(key)) };
        });
    }

    fn client(&self, pt: &POINTL) -> (f32, f32) {
        let mut p = POINT { x: pt.x, y: pt.y };
        unsafe {
            let _ = ScreenToClient(self.hwnd(), &mut p);
        }
        (p.x as f32, p.y as f32)
    }

    fn effect(&self, effect: *mut DROPEFFECT) {
        if !effect.is_null() {
            unsafe { *effect = if self.paths().is_empty() { DROPEFFECT_NONE } else { DROPEFFECT_COPY } };
        }
    }
}

fn dropped_paths(data: &IDataObject) -> Vec<String> {
    let format = FORMATETC { cfFormat: CF_HDROP.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
    let Ok(mut medium) = (unsafe { data.GetData(&format) }) else { return Vec::new() };
    let paths = if medium.tymed == TYMED_HGLOBAL.0 as u32 {
        paths_from_drop(HDROP(unsafe { medium.u.hGlobal.0 }))
    } else { Vec::new() };
    unsafe { ReleaseStgMedium(&mut medium) };
    paths
}

pub(super) fn paths_from_drop(drop: HDROP) -> Vec<String> {
    if drop.0.is_null() { return Vec::new(); }
    let bytes = unsafe { windows::Win32::System::Memory::GlobalSize(windows::Win32::Foundation::HGLOBAL(drop.0)) };
    if bytes == 0 || bytes > 4 * 1024 * 1024 { return Vec::new(); }
    query_paths(|i, buf| unsafe { DragQueryFileW(drop, i, buf) })
}

fn query_paths(mut query: impl FnMut(u32, Option<&mut [u16]>) -> u32) -> Vec<String> {
    let count = query(u32::MAX, None);
    if count > 4096 { return Vec::new(); }
    let mut remaining = 1 << 20;
    let mut paths = Vec::with_capacity(count as usize);
    for i in 0..count {
        let len = query(i, None) as usize;
        if !(1..=32767).contains(&len) || len > remaining { return Vec::new(); }
        remaining -= len;
        let mut buf = vec![0u16; len + 1];
        let got = query(i, Some(&mut buf)) as usize;
        if got != len { return Vec::new(); }
        paths.push(String::from_utf16_lossy(&buf[..got]));
    }
    paths
}

impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        *self.paths() = data.as_ref().map(dropped_paths).unwrap_or_default();
        self.effect(effect);
        let count = self.paths().len();
        if count > 0 {
            let (x, y) = self.client(pt);
            self.post(Event::FileDragOver { x, y, count });
        }
        Ok(())
    }

    fn DragOver(&self, _keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.effect(effect);
        let count = self.paths().len();
        if count > 0 {
            let (x, y) = self.client(pt);
            self.post(Event::FileDragOver { x, y, count });
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        self.paths().clear();
        self.post(Event::FileDragLeave);
        Ok(())
    }

    fn Drop(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let mut paths = std::mem::take(&mut *self.paths());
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

pub(crate) struct Apartment(std::marker::PhantomData<std::rc::Rc<()>>);

impl Apartment {
    pub(crate) fn enter() -> Option<Self> {
        unsafe { OleInitialize(None) }.ok().map(|_| Self(std::marker::PhantomData))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) { unsafe { OleUninitialize() }; }
}

pub(crate) fn register(hwnd: HWND) -> bool {
    let target: IDropTarget = DropTarget { window: hwnd.0 as usize, paths: Mutex::default() }.into();
    unsafe { RegisterDragDrop(hwnd, &target) }.is_ok()
}

pub(crate) fn revoke(hwnd: HWND) {
    unsafe {
        let _ = RevokeDragDrop(hwnd);
    }
}

fn dispatch(hwnd: HWND, event: Event, send: impl FnOnce(LPARAM)) {
    let key = LPARAM(NEXT_EVENT.get().wrapping_add(1));
    NEXT_EVENT.set(key.0);
    let previous = PENDING.replace(Some((hwnd, key, event)));
    send(key);
    PENDING.set(previous);
}

pub(crate) fn take_event(hwnd: HWND, key: LPARAM) -> Option<Event> {
    PENDING.with_borrow_mut(|pending| pending.take_if(|(window, token, _)| *window == hwnd && *token == key).map(|(_, _, event)| event))
}

#[cfg(test)]
#[path = "../test/drop_target.rs"]
mod tests;
