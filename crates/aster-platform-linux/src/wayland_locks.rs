use crate::keyboard_locks::{symbol, Library, Pointer};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::fs::File;
use std::io::Read;
use std::os::fd::FromRawFd;
use std::ptr::{null_mut, NonNull};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::Receiver;

#[repr(C)]
union Argument {
    uint: u32,
    fd: c_int,
    string: *const c_char,
    pointer: Pointer,
}

type Dispatch = unsafe extern "C" fn(Pointer, Pointer, u32, Pointer, *const Argument) -> c_int;
type Marshal = unsafe extern "C" fn(Pointer, u32, Pointer, u32, u32, ...) -> Pointer;
type Destroy = unsafe extern "C" fn(Pointer);

struct Wayland {
    marshal: Marshal,
    listener: unsafe extern "C" fn(Pointer, Dispatch, Pointer, Pointer) -> c_int,
    destroy: Destroy,
    registry: Pointer,
    seat: Pointer,
    keyboard: Pointer,
}

impl Wayland {
    fn new(lib: &Library) -> Option<Self> {
        Some(Self {
            marshal: symbol!(lib, "wl_proxy_marshal_flags", Marshal),
            listener: symbol!(lib, "wl_proxy_add_dispatcher", unsafe extern "C" fn(Pointer, Dispatch, Pointer, Pointer) -> c_int),
            destroy: symbol!(lib, "wl_proxy_destroy", Destroy),
            registry: lib.address(c"wl_registry_interface")?.as_ptr(),
            seat: lib.address(c"wl_seat_interface")?.as_ptr(),
            keyboard: lib.address(c"wl_keyboard_interface")?.as_ptr(),
        })
    }
}

struct Xkb {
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
    fn new(lib: &Library) -> Option<Self> {
        let context_new = symbol!(lib, "xkb_context_new", unsafe extern "C" fn(c_int) -> Pointer);
        Some(Self {
            context_unref: symbol!(lib, "xkb_context_unref", Destroy),
            keymap: symbol!(lib, "xkb_keymap_new_from_string", unsafe extern "C" fn(Pointer, *const c_char, c_int, c_int) -> Pointer),
            keymap_unref: symbol!(lib, "xkb_keymap_unref", Destroy),
            state: symbol!(lib, "xkb_state_new", unsafe extern "C" fn(Pointer) -> Pointer),
            state_unref: symbol!(lib, "xkb_state_unref", Destroy),
            update: symbol!(lib, "xkb_state_update_mask", unsafe extern "C" fn(Pointer, u32, u32, u32, u32, u32, u32) -> u32),
            led: symbol!(lib, "xkb_state_led_name_is_active", unsafe extern "C" fn(Pointer, *const c_char) -> c_int),
            context: NonNull::new(unsafe { context_new(0) })?.as_ptr(),
        })
    }

    fn read_keymap(&self, file: File, format: u32, size: u32) -> Pointer {
        if format != 1 || size == 0 || size > 16 * 1024 * 1024 { return null_mut(); }
        let mut bytes = Vec::new();
        if file.take(size.into()).read_to_end(&mut bytes).is_err() || bytes.last() != Some(&0) { return null_mut(); }
        unsafe {
            let keymap = (self.keymap)(self.context, bytes.as_ptr().cast(), 1, 0);
            if keymap.is_null() { return null_mut(); }
            let state = (self.state)(keymap);
            (self.keymap_unref)(keymap);
            state
        }
    }
}

impl Drop for Xkb {
    fn drop(&mut self) { unsafe { (self.context_unref)(self.context); } }
}

struct Seat {
    proxy: Pointer,
    version: u32,
    keyboard: Pointer,
    state: Pointer,
    focused: bool,
}

struct Observer<'a> {
    api: Wayland,
    xkb: Xkb,
    seats: HashMap<u32, Seat>,
    result: &'a AtomicU8,
}

impl Observer<'_> {
    unsafe fn release_keyboard(&self, seat: &mut Seat) {
        if !seat.keyboard.is_null() {
            if seat.version >= 3 { (self.api.marshal)(seat.keyboard, 0, null_mut(), seat.version, 1); }
            else { (self.api.destroy)(seat.keyboard); }
            seat.keyboard = null_mut();
        }
        if !seat.state.is_null() { (self.xkb.state_unref)(seat.state); seat.state = null_mut(); }
        seat.focused = false;
    }

    unsafe fn remove(&mut self, name: u32) {
        if let Some(mut seat) = self.seats.remove(&name) {
            self.release_keyboard(&mut seat);
            if seat.version >= 5 { (self.api.marshal)(seat.proxy, 3, null_mut(), seat.version, 1); }
            else { (self.api.destroy)(seat.proxy); }
        }
    }
}

unsafe extern "C" fn registry_event(data: Pointer, proxy: Pointer, event: u32, _: Pointer, args: *const Argument) -> c_int {
    let observer = &mut *data.cast::<Observer>();
    let name = (*args).uint;
    if event == 1 { observer.remove(name); }
    if event == 0 && CStr::from_ptr((*args.add(1)).string) == c"wl_seat" {
        let version = (*args.add(2)).uint.min(5);
        let seat = (observer.api.marshal)(proxy, 0, observer.api.seat, version, 0, name, c"wl_seat".as_ptr(), version, null_mut::<c_void>());
        if !seat.is_null() {
            observer.remove(name);
            observer.seats.insert(name, Seat { proxy: seat, version, keyboard: null_mut(), state: null_mut(), focused: false });
            if (observer.api.listener)(seat, seat_event, data, null_mut()) != 0 { observer.remove(name); }
        }
    }
    0
}

unsafe extern "C" fn seat_event(data: Pointer, proxy: Pointer, event: u32, _: Pointer, args: *const Argument) -> c_int {
    let observer = &mut *data.cast::<Observer>();
    if event != 0 { return 0; }
    let Some(name) = observer.seats.iter().find_map(|(&name, seat)| (seat.proxy == proxy).then_some(name)) else { return 0 };
    if let Some(mut seat) = observer.seats.remove(&name) {
        if (*args).uint & 2 == 0 { observer.release_keyboard(&mut seat); }
        else if seat.keyboard.is_null() {
            seat.keyboard = (observer.api.marshal)(proxy, 1, observer.api.keyboard, seat.version, 0, null_mut::<c_void>());
            if !seat.keyboard.is_null() && (observer.api.listener)(seat.keyboard, keyboard_event, data, null_mut()) != 0 {
                observer.release_keyboard(&mut seat);
            }
        }
        observer.seats.insert(name, seat);
    }
    0
}

unsafe extern "C" fn keyboard_event(data: Pointer, proxy: Pointer, event: u32, _: Pointer, args: *const Argument) -> c_int {
    let observer = &mut *data.cast::<Observer>();
    let file = (event == 0).then(|| File::from_raw_fd((*args.add(1)).fd));
    let Some(seat) = observer.seats.values_mut().find(|seat| seat.keyboard == proxy) else { return 0 };
    match event {
        0 => {
            if !seat.state.is_null() { (observer.xkb.state_unref)(seat.state); }
            seat.state = observer.xkb.read_keymap(file.unwrap(), (*args).uint, (*args.add(2)).uint);
        }
        1 => seat.focused = true,
        2 => seat.focused = false,
        4 if seat.focused && !seat.state.is_null() => {
            (observer.xkb.update)(seat.state, (*args.add(1)).uint, (*args.add(2)).uint, (*args.add(3)).uint, 0, 0, (*args.add(4)).uint);
            let caps = (observer.xkb.led)(seat.state, c"Caps Lock".as_ptr()) > 0;
            let num = (observer.xkb.led)(seat.state, c"Num Lock".as_ptr()) > 0;
            observer.result.store((u8::from(caps) * 64) | (u8::from(num) * 128), Ordering::Release);
        }
        _ => {}
    }
    0
}

fn initialize(listener: c_int, mut roundtrip: impl FnMut() -> c_int) -> bool {
    listener == 0 && (0..3).all(|_| roundtrip() >= 0)
}

pub(super) fn watch(display: Pointer, updates: &Receiver<()>, result: &AtomicU8) -> Option<()> {
    let lib = Library::open(c"libwayland-client.so.0")?;
    let xkb_lib = Library::open(c"libxkbcommon.so.0")?;
    let mut observer = Observer { api: Wayland::new(&lib)?, xkb: Xkb::new(&xkb_lib)?, seats: HashMap::new(), result };
    let create_queue = symbol!(lib, "wl_display_create_queue", unsafe extern "C" fn(Pointer) -> Pointer);
    let create_wrapper = symbol!(lib, "wl_proxy_create_wrapper", unsafe extern "C" fn(Pointer) -> Pointer);
    let set_queue = symbol!(lib, "wl_proxy_set_queue", unsafe extern "C" fn(Pointer, Pointer));
    let destroy_wrapper = symbol!(lib, "wl_proxy_wrapper_destroy", Destroy);
    let destroy_queue = symbol!(lib, "wl_event_queue_destroy", Destroy);
    let roundtrip = symbol!(lib, "wl_display_roundtrip_queue", unsafe extern "C" fn(Pointer, Pointer) -> c_int);
    let pending = symbol!(lib, "wl_display_dispatch_queue_pending", unsafe extern "C" fn(Pointer, Pointer) -> c_int);
    unsafe {
        let queue = NonNull::new(create_queue(display))?.as_ptr();
        let wrapper = create_wrapper(display);
        if wrapper.is_null() { destroy_queue(queue); return None; }
        set_queue(wrapper, queue);
        let registry = (observer.api.marshal)(wrapper, 1, observer.api.registry, 1, 0, null_mut::<c_void>());
        destroy_wrapper(wrapper);
        if !registry.is_null() {
            let data = (&mut observer as *mut Observer).cast();
            if initialize((observer.api.listener)(registry, registry_event, data, null_mut()), || roundtrip(display, queue)) {
                loop {
                    let status = match updates.recv_timeout(std::time::Duration::from_millis(100)) {
                        Ok(()) => roundtrip(display, queue),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => pending(display, queue),
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                    if status < 0 { break; }
                }
            }
            for name in observer.seats.keys().copied().collect::<Vec<_>>() { observer.remove(name); }
            (observer.api.destroy)(registry);
        }
        destroy_queue(queue);
    }
    Some(())
}

#[cfg(test)]
#[path = "../test/wayland_locks.rs"]
mod tests;
