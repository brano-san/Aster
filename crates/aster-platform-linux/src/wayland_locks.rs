use crate::keyboard_locks::{load_library, Pointer};
use libloading::Library;
use std::collections::HashMap;
use std::ffi::{c_char, c_int};
use std::fs::File;
use std::ptr::{null_mut, NonNull};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use wayland_client::backend::Backend;
use wayland_client::protocol::{wl_keyboard, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};

type Destroy = unsafe extern "C" fn(Pointer);

struct Xkb {
    _library: Library,
    context: Pointer,
    context_unref: Destroy,
    keymap: unsafe extern "C" fn(Pointer, *const c_char, c_int, c_int) -> Pointer,
    keymap_unref: Destroy,
    state: unsafe extern "C" fn(Pointer) -> Pointer,
    state_unref: Destroy,
    update: unsafe extern "C" fn(Pointer, u32, u32, u32, u32, u32, u32) -> u32,
    led: unsafe extern "C" fn(Pointer, *const c_char) -> c_int,
}

impl Xkb {
    fn new(lib: Library) -> Option<Self> {
        let context_new = unsafe { lib.get::<unsafe extern "C" fn(c_int) -> Pointer>("xkb_context_new") }.ok()?;
        Some(Self {
            context_unref: *unsafe { lib.get::<Destroy>("xkb_context_unref") }.ok()?,
            keymap: *unsafe { lib.get::<unsafe extern "C" fn(Pointer, *const c_char, c_int, c_int) -> Pointer>("xkb_keymap_new_from_string") }.ok()?,
            keymap_unref: *unsafe { lib.get::<Destroy>("xkb_keymap_unref") }.ok()?,
            state: *unsafe { lib.get::<unsafe extern "C" fn(Pointer) -> Pointer>("xkb_state_new") }.ok()?,
            state_unref: *unsafe { lib.get::<Destroy>("xkb_state_unref") }.ok()?,
            update: *unsafe { lib.get::<unsafe extern "C" fn(Pointer, u32, u32, u32, u32, u32, u32) -> u32>("xkb_state_update_mask") }.ok()?,
            led: *unsafe { lib.get::<unsafe extern "C" fn(Pointer, *const c_char) -> c_int>("xkb_state_led_name_is_active") }.ok()?,
            context: NonNull::new(unsafe { context_new(0) })?.as_ptr(),
            _library: lib,
        })
    }

    fn read_keymap(&self, file: File, size: u32) -> Pointer {
        let Some(bytes) = keymap_bytes(&file, size) else { return null_mut() };
        unsafe {
            let keymap = (self.keymap)(self.context, bytes.as_ptr().cast(), 1, 0);
            if keymap.is_null() { return null_mut(); }
            let state = (self.state)(keymap);
            (self.keymap_unref)(keymap);
            state
        }
    }
}

fn keymap_bytes(file: &File, size: u32) -> Option<Vec<u8>> {
    if size == 0 || size > 16 * 1024 * 1024 { return None; }
    let mut bytes = vec![0; size as usize];
    std::os::unix::fs::FileExt::read_exact_at(file, &mut bytes, 0).ok()?;
    (bytes.last() == Some(&0)).then_some(bytes)
}

impl Drop for Xkb {
    fn drop(&mut self) { unsafe { (self.context_unref)(self.context); } }
}

struct Seat {
    proxy: wl_seat::WlSeat,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    state: Pointer,
    focused: bool,
}

impl Seat {
    fn clear_state(&mut self, xkb: &Xkb) {
        if !self.state.is_null() {
            unsafe { (xkb.state_unref)(self.state); }
            self.state = null_mut();
        }
    }

    fn release_keyboard(&mut self, xkb: &Xkb, backend: &Backend) {
        if let Some(keyboard) = self.keyboard.take() {
            if keyboard.version() >= 3 { keyboard.release(); }
            else { let _ = backend.destroy_object(&keyboard.id()); }
        }
        self.clear_state(xkb);
        self.focused = false;
    }
}

struct Observer {
    xkb: Xkb,
    seats: HashMap<u32, Seat>,
    result: Arc<AtomicU8>,
}

impl Observer {
    fn remove(&mut self, name: u32, backend: &Backend) {
        if let Some(mut seat) = self.seats.remove(&name) {
            seat.release_keyboard(&self.xkb, backend);
            if seat.proxy.version() >= 5 { seat.proxy.release(); }
            else { let _ = backend.destroy_object(&seat.proxy.id()); }
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for Observer {
    fn event(state: &mut Self, registry: &wl_registry::WlRegistry, event: wl_registry::Event, _: &(), conn: &Connection, queue: &QueueHandle<Self>) {
        match event {
            wl_registry::Event::Global { name, interface, version } if interface == "wl_seat" && version > 0 => {
                state.remove(name, &conn.backend());
                let proxy = registry.bind(name, version.min(5), queue, name);
                state.seats.insert(name, Seat { proxy, keyboard: None, state: null_mut(), focused: false });
            }
            wl_registry::Event::GlobalRemove { name } => state.remove(name, &conn.backend()),
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, u32> for Observer {
    fn event(state: &mut Self, proxy: &wl_seat::WlSeat, event: wl_seat::Event, name: &u32, conn: &Connection, queue: &QueueHandle<Self>) {
        let wl_seat::Event::Capabilities { capabilities } = event else { return };
        let Some(seat) = state.seats.get_mut(name).filter(|s| s.proxy == *proxy) else { return };
        let bits = match capabilities {
            WEnum::Value(value) => value.bits(),
            WEnum::Unknown(bits) => bits,
        };
        if bits & wl_seat::Capability::Keyboard.bits() == 0 {
            seat.release_keyboard(&state.xkb, &conn.backend());
        } else if seat.keyboard.is_none() {
            seat.keyboard = Some(proxy.get_keyboard(queue, *name));
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, u32> for Observer {
    fn event(observer: &mut Self, proxy: &wl_keyboard::WlKeyboard, event: wl_keyboard::Event, name: &u32, _: &Connection, _: &QueueHandle<Self>) {
        let Some(seat) = observer.seats.get_mut(name).filter(|s| s.keyboard.as_ref() == Some(proxy)) else { return };
        let xkb = &observer.xkb;
        match event {
            wl_keyboard::Event::Keymap { format, fd, size } => {
                seat.clear_state(xkb);
                if format == WEnum::Value(wl_keyboard::KeymapFormat::XkbV1) {
                    seat.state = xkb.read_keymap(File::from(fd), size);
                }
            }
            wl_keyboard::Event::Enter { .. } => seat.focused = true,
            wl_keyboard::Event::Leave { .. } => seat.focused = false,
            wl_keyboard::Event::Modifiers { mods_depressed, mods_latched, mods_locked, group, .. } if seat.focused && !seat.state.is_null() => unsafe {
                (xkb.update)(seat.state, mods_depressed, mods_latched, mods_locked, 0, 0, group);
                let caps = (xkb.led)(seat.state, c"Caps Lock".as_ptr()) > 0;
                let num = (xkb.led)(seat.state, c"Num Lock".as_ptr()) > 0;
                observer.result.store((u8::from(caps) * 64) | (u8::from(num) * 128), Ordering::Release);
            },
            _ => {}
        }
    }
}

fn initialize(registered: bool, mut roundtrip: impl FnMut() -> bool) -> bool {
    registered && (0..3).all(|_| roundtrip())
}

pub(super) fn watch(display: Pointer, updates: &Receiver<()>, result: Arc<AtomicU8>) -> Option<()> {
    let xkb_lib = load_library("libxkbcommon.so.0")?;
    let mut observer = Observer { xkb: Xkb::new(xkb_lib)?, seats: HashMap::new(), result };
    let backend = unsafe { Backend::from_foreign_display(display.cast()) };
    let conn = Connection::from_backend(backend.clone());
    let mut queue = conn.new_event_queue::<Observer>();
    let registry = conn.display().get_registry(&queue.handle(), ());
    if initialize(registry.is_alive(), || queue.roundtrip(&mut observer).is_ok()) {
        loop {
            let status = match updates.recv_timeout(std::time::Duration::from_millis(100)) {
                Ok(()) => queue.roundtrip(&mut observer),
                Err(RecvTimeoutError::Timeout) => queue.dispatch_pending(&mut observer),
                Err(RecvTimeoutError::Disconnected) => break,
            };
            if status.is_err() || backend.last_error().is_some() { break; }
        }
    }
    for name in observer.seats.keys().copied().collect::<Vec<_>>() { observer.remove(name, &backend); }
    let _ = backend.destroy_object(&registry.id());
    let _ = conn.flush();
    Some(())
}

#[cfg(test)]
#[path = "../test/wayland_locks.rs"]
mod tests;
