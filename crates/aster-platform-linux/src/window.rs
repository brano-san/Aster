use crate::accessibility::Bridge;
use crate::system_settings::{Setting, Settings};
use aster_core::config::WindowFrame;
use aster_core::accessibility::{Action as AccessibilityAction, Tree as AccessibilityTree};
use aster_core::input::{CursorIcon, Event, HitArea, Key, Mods, MouseButton, PasteTarget, Preedit};
use aster_core::keyboard_protocol::FunctionalKey;
use aster_core::notifications::Notification;
use aster_gfx::render::Rect;
use aster_platform::key_layout::layout_char;
use aster_platform::monitors::{choose_monitor, correct_offscreen, monitor_at, Bounds, Monitor, NormalBounds};
use aster_platform::{dock_rect, DockSlide, DockSpec, Edge, Placement, PlatformError, Waker, Window, WindowHandler, WindowId, WindowOptions, WindowSystem};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::cursor::CursorIcon as WinitCursor;
use winit::data_transfer::{DataTransferSend, DataTransferSendBuilder, TypeHint};
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, Ime, MouseButton as WinitButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, AsyncRequestSerial, ControlFlow, DndAction, EventLoop, EventLoopProxy, OwnedDisplayHandle};
use winit::keyboard::{Key as WinitKey, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::monitor::Fullscreen;
use winit::platform::{wayland::WindowAttributesWayland, x11::WindowAttributesX11};
use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use winit::window::{ImeCapabilities, ImeEnableRequest, ImeRequest, ImeRequestData, ResizeDirection, Theme, UserAttentionType, WindowAttributes, WindowLevel};

const DEFAULT_SIZE: (f64, f64) = (1000.0, 640.0);
const MIN_SIZE: (f64, f64) = (360.0, 200.0);
const RESIZE_BORDER: f32 = 5.0;
const DOUBLE_CLICK: Duration = Duration::from_millis(500);
const WHEEL_PIXELS_PER_NOTCH: f32 = 40.0;

static DISPLAY: OnceLock<OwnedDisplayHandle> = OnceLock::new();

pub(crate) fn display() -> Option<OwnedDisplayHandle> {
    DISPLAY.get().cloned()
}

enum Command {
    Shortcut(Option<(Key, Mods)>, Box<dyn FnOnce(bool) + Send>),
    Open(WindowOptions, Option<aster_platform::OpenId>),
    Close(WindowId),
    TerminalClipboard(WindowId, bool, aster_platform::ClipboardReceiver),
    Copy(String, Option<String>, Option<aster_platform::ClipboardFailure>),
    PastePrimary(WindowId, PasteTarget),
    CopyPrimary(String),
}

fn copy_result<T, E: std::fmt::Display>(result: Result<T, E>, failure: Option<aster_platform::ClipboardFailure>) {
    if let Err(e) = result {
        tracing::warn!("cannot set the clipboard: {e}");
        if let Some(report) = failure { report(); }
    }
}

fn clipboard_offer(text: String, html: Option<String>) -> Box<dyn DataTransferSend> {
    let offer = DataTransferSendBuilder::new(text).with_type(TypeHint::Plaintext, |text: &String, _| Some(text.clone()));
    match html {
        Some(html) => offer.with_type(TypeHint::Html, move |_, _| Some(html.clone())).build(),
        None => offer.build(),
    }
}

fn primary_selection(el: &dyn ActiveEventLoop) -> Option<&dyn winit::event_loop::primary_selection::PrimarySelectionExt> {
    let ext = el.primary_selection_ext();
    if ext.is_none() {
        static UNAVAILABLE: std::sync::Once = std::sync::Once::new();
        UNAVAILABLE.call_once(|| tracing::debug!("primary selection is unavailable"));
    }
    ext
}

type Commands = Rc<RefCell<Vec<Command>>>;

pub struct LinuxWindow {
    frame: Cell<WindowFrame>,
    id: WindowId,
    raw: Arc<dyn winit::window::Window>,
    commands: Commands,
    clipboard_failure: RefCell<Option<aster_platform::ClipboardFailure>>,
    notification_tx: mpsc::Sender<(WindowId, Event)>,
    notification_waker: LinuxWaker,
    accessibility: Arc<Bridge>,
    accessibility_origin: Cell<Option<(i32, i32)>>,
    size: Cell<(u32, u32)>,
    scale: Cell<f32>,
    cursor: Cell<CursorIcon>,
    edge: Cell<Option<ResizeDirection>>,
    timer: Cell<Option<Instant>>,
    occluded: Cell<bool>,
    requested: aster_platform::presentation::Schedule,
    pub(crate) exposed: std::rc::Rc<Cell<bool>>,
    dock_spec: Cell<Option<DockSpec>>,
    dock_slide: Cell<Option<DockSlide>>,
    position: Cell<Option<(i32, i32)>>,
    translucent: bool,
    blur_requested: Cell<bool>,
    settings: Rc<Settings>,
    normal: Cell<NormalBounds>,
    moved: Cell<bool>,
}

impl Drop for LinuxWindow {
    fn drop(&mut self) { crate::launcher_progress::set(self.id, None); }
}

impl LinuxWindow {
    pub(crate) fn winit(&self) -> &Arc<dyn winit::window::Window> {
        &self.raw
    }

    pub(crate) fn is_wayland(&self) -> bool {
        self.raw.display_handle().is_ok_and(|h| matches!(h.as_raw(), RawDisplayHandle::Wayland(_)))
    }

    fn observe_bounds(&self) -> Bounds {
        self.moved.set(false);
        let (w, h) = self.size.get();
        let at = self.raw.outer_position().unwrap_or(PhysicalPosition::new(0, 0));
        let mut normal = self.normal.get();
        let bounds = normal.observe((at.x, at.y, w as i32, h as i32), self.free_size());
        self.normal.set(normal);
        bounds
    }

    fn reveal(&self) {
        if self.raw.is_minimized() == Some(true) { self.raw.set_minimized(false); }
        self.raw.focus_window();
    }

    fn free_size(&self) -> bool {
        !self.raw.is_maximized() && self.raw.fullscreen().is_none()
    }

    fn place(&self, (x, y, w, h): Bounds) {
        let _ = self.raw.request_surface_size(PhysicalSize::new(w.max(1) as u32, h.max(1) as u32).into());
        self.raw.set_outer_position(PhysicalPosition::new(x, y).into());
    }

    fn apply_dock(&self, spec: DockSpec, monitors: &[Monitor]) {
        self.dock_slide.set(None);
        let current = self.raw.current_monitor().and_then(|monitor| monitor.position())
            .and_then(|point| monitor_at(monitors, (point.x, point.y)));
        let Some(monitor) = choose_monitor(monitors, current, spec.screen) else { return };
        if self.raw.is_maximized() { self.raw.set_maximized(false); }
        self.raw.set_window_level(if spec.on_top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal });
        let rect = dock_rect(monitor.work, spec);
        self.place(rect);
        if spec.edge == Edge::Top {
            self.dock_slide.set(Some(DockSlide::top(rect, monitor.bounds.1)));
        }
    }

    fn displays_changed(&self, monitors: &[Monitor]) {
        if self.is_wayland() { return; }
        if let Some(spec) = self.dock_spec.get() {
            self.apply_dock(spec, monitors);
        } else if self.free_size() && self.raw.is_minimized() != Some(true) {
            if let Ok(at) = self.raw.outer_position() {
                let (w, h) = self.size.get();
                if let Some(bounds) = correct_offscreen((at.x, at.y, w as i32, h as i32), monitors) {
                    self.place(bounds);
                }
            }
        }
    }

    fn track_edge(&self, x: f32, y: f32) {
        let (w, h) = self.size.get();
        self.set_edge(if self.frame.get() != WindowFrame::System && self.free_size() { resize_edge(x, y, (w as f32, h as f32), RESIZE_BORDER * self.scale.get()) } else { None });
    }

    fn set_edge(&self, edge: Option<ResizeDirection>) {
        if edge == self.edge.replace(edge) {
            return;
        }
        let icon = edge.map_or_else(|| cursor(self.cursor.get()), WinitCursor::from);
        self.raw.set_cursor(icon.into());
    }
}

impl Window for LinuxWindow {
    fn id(&self) -> WindowId {
        self.id
    }

    fn accessibility_active(&self) -> bool {
        self.accessibility.active()
    }

    fn update_accessibility(&self, tree: AccessibilityTree) {
        self.accessibility.update(self.id, tree, self.accessibility_origin.get());
    }

    fn size(&self) -> (u32, u32) {
        self.size.get()
    }

    fn set_client_size(&self, width: u32, height: u32) {
        let _ = self.raw.request_surface_size(PhysicalSize::new(width, height).into());
    }

    fn restore_placement(&self, p: Placement) {
        self.place((p.x, p.y, p.width, p.height));
        self.normal.set(NormalBounds::new((p.x, p.y, p.width, p.height)));
        self.raw.set_maximized(p.maximized);
    }

    fn scale(&self) -> f32 {
        self.scale.get()
    }

    fn request_redraw(&self) {
        self.requested.request(Instant::now());
    }

    fn set_title(&self, title: &str) {
        self.raw.set_title(title);
    }

    fn set_cursor(&self, icon: CursorIcon) {
        let previous = self.cursor.replace(icon);
        if previous == icon { return; }
        if previous == CursorIcon::Hidden || icon == CursorIcon::Hidden {
            self.raw.set_cursor_visible(icon != CursorIcon::Hidden);
        }
        if icon != CursorIcon::Hidden && self.edge.get().is_none() {
            self.raw.set_cursor(cursor(icon).into());
        }
    }

    fn begin_move(&self) { let _ = self.raw.drag_window(); }

    fn minimize(&self) {
        self.raw.set_minimized(true);
    }

    fn toggle_maximize(&self) {
        if self.raw.fullscreen().is_some() {
            return self.raw.set_fullscreen(None);
        }
        self.raw.set_maximized(!self.raw.is_maximized());
    }

    fn is_maximized(&self) -> bool {
        self.raw.is_maximized()
    }

    fn toggle_fullscreen(&self) {
        let full = self.raw.fullscreen().is_some();
        self.raw.set_fullscreen((!full).then_some(Fullscreen::Borderless(None)));
    }

    fn is_fullscreen(&self) -> bool {
        self.raw.fullscreen().is_some()
    }

    fn close(&self) {
        self.commands.borrow_mut().push(Command::Close(self.id));
    }

    fn activate(&self) {
        self.reveal();
    }

    fn notify(&self, notification: Notification) {
        let window = self.id;
        let tx = self.notification_tx.clone();
        let waker = self.notification_waker.clone();
        let started = std::thread::Builder::new().name("aster-notification".into()).spawn(move || {
            match crate::notifications::show(&notification) {
                Ok(Some(event)) => {
                    if tx.send((window, event)).is_ok() { waker.wake(); }
                }
                Ok(None) => {}
                Err(error) => tracing::warn!("desktop notification: {error}"),
            }
        });
        if let Err(error) = started {
            tracing::warn!("cannot start desktop notification: {error}");
        }
    }

    fn open_window(&self, opts: WindowOptions) {
        self.commands.borrow_mut().push(Command::Open(opts, None));
    }

    fn open_window_for(&self, request: aster_platform::OpenId, opts: WindowOptions) {
        self.commands.borrow_mut().push(Command::Open(opts, Some(request)));
    }

    fn placement(&self) -> Placement {
        let (x, y, width, height) = self.observe_bounds();
        Placement { x, y, width, height, maximized: self.raw.is_maximized() }
    }

    const USES_PRIMARY_SELECTION: bool = true;

    fn set_primary_selection(&self, text: &str) {
        if !text.is_empty() { self.commands.borrow_mut().push(Command::CopyPrimary(text.to_owned())); }
    }

    fn primary_selection_text(&self, target: PasteTarget) -> Option<String> {
        self.commands.borrow_mut().push(Command::PastePrimary(self.id, target));
        None
    }

    fn terminal_clipboard(&self, images: bool, receive: aster_platform::ClipboardReceiver) -> std::io::Result<()> {
        self.commands.borrow_mut().push(Command::TerminalClipboard(self.id, images, receive));
        Ok(())
    }

    fn set_clipboard_failure(&self, failure: aster_platform::ClipboardFailure) {
        self.clipboard_failure.replace(Some(failure));
    }

    fn set_clipboard_text(&self, text: &str) {
        if !text.is_empty() {
            self.commands.borrow_mut().push(Command::Copy(text.to_owned(), None, self.clipboard_failure.borrow().clone()));
        }
    }

    fn set_clipboard_html(&self, text: &str, html: &str) {
        if !text.is_empty() { self.commands.borrow_mut().push(Command::Copy(text.to_owned(), Some(html.to_owned()), self.clipboard_failure.borrow().clone())); }
    }

    fn set_ime_area(&self, area: Rect) {
        let data = ImeRequestData::default().with_cursor_area(PhysicalPosition::new(area.x as i32, area.y as i32).into(), PhysicalSize::new(area.w as u32, area.h as u32).into());
        let _ = self.raw.request_ime_update(ImeRequest::Update(data));
    }

    fn is_dark_mode(&self) -> bool {
        self.settings.dark.get()
    }

    fn set_dark(&self, dark: bool) {
        self.raw.set_theme(Some(if dark { Theme::Dark } else { Theme::Light }));
    }

    fn set_timer(&self, ms: u32) {
        self.timer.set(Some(Instant::now() + Duration::from_millis(ms.into())));
    }

    fn set_surface(&self, _backdrop: aster_core::config::Backdrop, blur: f32) -> aster_platform::Surface {
        let requested = self.translucent && blur > 0.0 && self.is_wayland();
        if self.blur_requested.replace(requested) != requested {
            self.raw.set_blur(requested);
        }
        aster_platform::Surface { translucent: self.translucent, backdrop: false }
    }

    fn request_attention(&self) {
        self.raw.request_user_attention(Some(UserAttentionType::Informational));
    }

    fn set_visible(&self, visible: bool) {
        self.exposed.set(true);
        self.raw.set_visible(visible);
        if visible {
            self.reveal();
            self.raw.request_redraw();
        }
    }

    fn set_frame(&self, frame: WindowFrame) {
        if self.frame.replace(frame) != frame {
            self.raw.set_decorations(frame == WindowFrame::System);
            self.edge.set(None);
            self.raw.set_cursor(cursor(self.cursor.get()).into());
            self.raw.request_redraw();
        }
    }

    fn is_visible(&self) -> bool {
        shown(self.raw.is_visible(), self.raw.is_minimized())
    }

    fn can_draw(&self) -> bool {
        crate::capture::current().is_some() || (!self.occluded.get() && self.is_visible())
    }

    fn is_foreground(&self) -> bool {
        self.raw.has_focus()
    }

    fn dock(&self, spec: Option<DockSpec>) {
        self.dock_spec.set(spec);
        if self.is_wayland() { return; }
        if let Some(spec) = spec {
            let monitors = crate::monitors::collect(self.raw.available_monitors(), self.raw.primary_monitor());
            self.apply_dock(spec, &monitors);
        } else {
            self.dock_slide.set(None);
            self.raw.set_window_level(WindowLevel::Normal);
        }
    }

    fn dock_slide(&self) -> Option<DockSlide> {
        self.dock_slide.get().filter(|_| self.free_size() && self.raw.is_minimized() != Some(true))
    }

    fn screen_position(&self) -> Option<(i32, i32)> {
        self.position.get().or_else(|| self.dock_slide.get().map(|slide| (slide.x, slide.shown_y)))
    }

    fn set_position(&self, x: i32, y: i32) -> bool {
        if !self.raw.display_handle().is_ok_and(|h| matches!(h.as_raw(), RawDisplayHandle::Xlib(_) | RawDisplayHandle::Xcb(_))) {
            return false;
        }
        self.raw.set_outer_position(PhysicalPosition::new(x, y).into());
        true
    }

    fn set_global_hotkey(&self, key: Option<(Key, Mods)>, report: Box<dyn FnOnce(bool) + Send>) {
        self.commands.borrow_mut().push(Command::Shortcut(key, report));
    }

    fn set_progress(&self, progress: Option<aster_core::app::Progress>) { crate::launcher_progress::set(self.id, progress); }
}

fn shown(visible: Option<bool>, minimized: Option<bool>) -> bool {
    visible.unwrap_or(true) && minimized != Some(true)
}

fn cursor(icon: CursorIcon) -> WinitCursor {
    match icon {
        CursorIcon::Hidden | CursorIcon::Default => WinitCursor::Default,
        CursorIcon::Text => WinitCursor::Text,
        CursorIcon::Hand => WinitCursor::Pointer,
        CursorIcon::ResizeHorizontal => WinitCursor::EwResize,
        CursorIcon::ResizeVertical => WinitCursor::NsResize,
    }
}

pub(crate) fn resize_edge(x: f32, y: f32, (w, h): (f32, f32), border: f32) -> Option<ResizeDirection> {
    let corner = border * 3.0;
    let (left, right, top, bottom) = (x < border, x >= w - border, y < border, y >= h - border);
    let (near_left, near_right, near_top, near_bottom) = (x < corner, x >= w - corner, y < corner, y >= h - corner);
    Some(match () {
        _ if (top && near_left) || (left && near_top) => ResizeDirection::NorthWest,
        _ if (top && near_right) || (right && near_top) => ResizeDirection::NorthEast,
        _ if (bottom && near_left) || (left && near_bottom) => ResizeDirection::SouthWest,
        _ if (bottom && near_right) || (right && near_bottom) => ResizeDirection::SouthEast,
        _ if top => ResizeDirection::North,
        _ if bottom => ResizeDirection::South,
        _ if left => ResizeDirection::West,
        _ if right => ResizeDirection::East,
        _ => return None,
    })
}

pub(crate) fn map_key(physical: PhysicalKey, unmodified: &WinitKey) -> Key {
    if let WinitKey::Named(named) = unmodified {
        let key = match named {
            NamedKey::ArrowUp => Some(Key::Up),
            NamedKey::ArrowDown => Some(Key::Down),
            NamedKey::ArrowLeft => Some(Key::Left),
            NamedKey::ArrowRight => Some(Key::Right),
            NamedKey::PageUp => Some(Key::PageUp),
            NamedKey::PageDown => Some(Key::PageDown),
            NamedKey::Home => Some(Key::Home),
            NamedKey::End => Some(Key::End),
            NamedKey::Enter => Some(Key::Enter),
            NamedKey::Escape => Some(Key::Escape),
            NamedKey::Backspace => Some(Key::Backspace),
            NamedKey::Delete => Some(Key::Delete),
            NamedKey::Insert => Some(Key::Insert),
            NamedKey::Tab => Some(Key::Tab),
            NamedKey::ContextMenu => Some(Key::Apps),
            NamedKey::Control => Some(Key::Control),
            NamedKey::Shift => Some(Key::Shift),
            NamedKey::Alt | NamedKey::AltGraph => Some(Key::Alt),
            NamedKey::Meta => Some(Key::Meta),
            other => function_key(other),
        };
        if let Some(k) = key {
            return k;
        }
    }
    let position = position_char(physical);
    if let (PhysicalKey::Code(code), None) = (physical, position) {
        if let Some(k) = us_position(code) {
            return k;
        }
    }
    let symbol = match unmodified {
        WinitKey::Character(text) => text.chars().next().filter(|c| c.len_utf8() == text.len()),
        _ => None,
    };
    if let Some(c) = layout_char(position, symbol) {
        return Key::Char(c);
    }
    match unmodified {
        WinitKey::Character(text) => text.chars().next().filter(|c| c.is_ascii_graphic()).map_or(Key::Other, |c| Key::Char(c.to_ascii_uppercase())),
        _ => Key::Other,
    }
}

fn position_char(physical: PhysicalKey) -> Option<char> {
    let PhysicalKey::Code(code) = physical else { return None };
    match us_position(code) {
        Some(Key::Char(c)) => Some(c),
        _ => None,
    }
}

fn update_locks(mut locks: u8, physical: PhysicalKey, plain: &WinitKey, resolved: &WinitKey, shift: bool, first_press: bool) -> u8 {
    if first_press {
        match resolved {
            WinitKey::Named(NamedKey::CapsLock) => locks ^= 64,
            WinitKey::Named(NamedKey::NumLock) => locks ^= 128,
            _ => {}
        }
    }
    if let (WinitKey::Character(base), WinitKey::Character(text)) = (plain, resolved) {
        let lower = base.to_lowercase();
        let upper = base.to_uppercase();
        if upper != lower && (text.as_str() == upper || text.as_str() == lower) {
            locks = (locks & !64) | (u8::from((text.as_str() == upper) ^ shift) * 64);
        }
    }
    if matches!(physical, PhysicalKey::Code(KeyCode::Numpad0 | KeyCode::Numpad1 | KeyCode::Numpad2 | KeyCode::Numpad3 | KeyCode::Numpad4 |
        KeyCode::Numpad5 | KeyCode::Numpad6 | KeyCode::Numpad7 | KeyCode::Numpad8 | KeyCode::Numpad9)) && !shift {
        let numeric = matches!(resolved, WinitKey::Character(s) if s.len() == 1 && s.as_bytes()[0].is_ascii_digit());
        locks = (locks & !128) | (u8::from(numeric) * 128);
    }
    locks
}

fn keypad_center(resolved: &WinitKey) -> FunctionalKey {
    if matches!(resolved, WinitKey::Character(s) if s == "5") { FunctionalKey::Pad5 } else { FunctionalKey::PadBegin }
}

fn char_of(key: &WinitKey) -> Option<char> {
    match key {
        WinitKey::Character(text) => text.chars().next(),
        _ => None,
    }
}

fn key_details(event: &winit::event::KeyEvent, key: Key, mods: Mods, locks: u8) -> aster_core::keyboard_protocol::KeyDetails {
    let base = position_char(event.physical_key).map(|c| c.to_ascii_lowercase());
    let functional = match event.physical_key {
        PhysicalKey::Code(code) => match code {
            KeyCode::Numpad5 => Some(keypad_center(&event.logical_key)),
            KeyCode::Numpad0 | KeyCode::Numpad1 | KeyCode::Numpad2 | KeyCode::Numpad3 | KeyCode::Numpad4 |
            KeyCode::Numpad6 | KeyCode::Numpad7 | KeyCode::Numpad8 | KeyCode::Numpad9 => {
                match key {
                    Key::Left => Some(FunctionalKey::PadLeft), Key::Right => Some(FunctionalKey::PadRight), Key::Up => Some(FunctionalKey::PadUp), Key::Down => Some(FunctionalKey::PadDown),
                    Key::PageUp => Some(FunctionalKey::PadPageUp), Key::PageDown => Some(FunctionalKey::PadPageDown), Key::Home => Some(FunctionalKey::PadHome), Key::End => Some(FunctionalKey::PadEnd),
                    Key::Insert => Some(FunctionalKey::PadInsert), _ => FunctionalKey::pad_digit([KeyCode::Numpad0, KeyCode::Numpad1, KeyCode::Numpad2, KeyCode::Numpad3, KeyCode::Numpad4,
                        KeyCode::Numpad5, KeyCode::Numpad6, KeyCode::Numpad7, KeyCode::Numpad8, KeyCode::Numpad9].iter().position(|k| *k == code).unwrap()),
                }
            }
            KeyCode::NumpadDecimal => Some(if key == Key::Delete { FunctionalKey::PadDelete } else { FunctionalKey::PadDecimal }),
            KeyCode::NumpadEnter => Some(FunctionalKey::PadEnter), KeyCode::NumpadEqual => Some(FunctionalKey::PadEqual), KeyCode::NumpadComma => Some(FunctionalKey::PadSeparator),
            KeyCode::ShiftRight => Some(FunctionalKey::RightShift), KeyCode::ControlRight => Some(FunctionalKey::RightControl), KeyCode::AltRight => Some(FunctionalKey::RightAlt), KeyCode::MetaRight => Some(FunctionalKey::RightMeta),
            KeyCode::CapsLock => Some(FunctionalKey::CapsLock), KeyCode::ScrollLock => Some(FunctionalKey::ScrollLock), KeyCode::NumLock => Some(FunctionalKey::NumLock), KeyCode::PrintScreen => Some(FunctionalKey::PrintScreen), KeyCode::Pause => Some(FunctionalKey::Pause),
            KeyCode::MediaPlayPause => Some(FunctionalKey::MediaPlayPause), KeyCode::MediaStop => Some(FunctionalKey::MediaStop), KeyCode::MediaTrackNext => Some(FunctionalKey::MediaNext), KeyCode::MediaTrackPrevious => Some(FunctionalKey::MediaPrevious),
            KeyCode::AudioVolumeDown => Some(FunctionalKey::VolumeDown), KeyCode::AudioVolumeUp => Some(FunctionalKey::VolumeUp), KeyCode::AudioVolumeMute => Some(FunctionalKey::VolumeMute),
            _ => None,
        },
        _ => None,
    };
    aster_core::keyboard_protocol::KeyDetails { locks, altgr: false, repeat: event.repeat, unmodified: char_of(&event.key_without_modifiers),
        shifted: mods.shift.then(|| char_of(&event.logical_key)).flatten(), base, functional: functional.map(|key| key as u32), text: event.text.as_deref().unwrap_or_default().into() }
}

fn function_key(named: &NamedKey) -> Option<Key> {
    const KEYS: [NamedKey; 35] = [NamedKey::F1, NamedKey::F2, NamedKey::F3, NamedKey::F4, NamedKey::F5, NamedKey::F6, NamedKey::F7, NamedKey::F8, NamedKey::F9, NamedKey::F10, NamedKey::F11, NamedKey::F12, NamedKey::F13, NamedKey::F14, NamedKey::F15, NamedKey::F16, NamedKey::F17, NamedKey::F18, NamedKey::F19, NamedKey::F20, NamedKey::F21, NamedKey::F22, NamedKey::F23, NamedKey::F24, NamedKey::F25, NamedKey::F26, NamedKey::F27, NamedKey::F28, NamedKey::F29, NamedKey::F30, NamedKey::F31, NamedKey::F32, NamedKey::F33, NamedKey::F34, NamedKey::F35];
    KEYS.iter().position(|k| k == named).map(|i| Key::F(i as u8 + 1))
}

fn us_position(code: KeyCode) -> Option<Key> {
    let letters = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let letter_codes = [
        KeyCode::KeyA, KeyCode::KeyB, KeyCode::KeyC, KeyCode::KeyD, KeyCode::KeyE, KeyCode::KeyF, KeyCode::KeyG, KeyCode::KeyH, KeyCode::KeyI, KeyCode::KeyJ, KeyCode::KeyK, KeyCode::KeyL, KeyCode::KeyM,
        KeyCode::KeyN, KeyCode::KeyO, KeyCode::KeyP, KeyCode::KeyQ, KeyCode::KeyR, KeyCode::KeyS, KeyCode::KeyT, KeyCode::KeyU, KeyCode::KeyV, KeyCode::KeyW, KeyCode::KeyX, KeyCode::KeyY, KeyCode::KeyZ,
    ];
    if let Some(i) = letter_codes.iter().position(|&k| k == code) {
        return letters.chars().nth(i).map(Key::Char);
    }
    let digit_codes = [KeyCode::Digit0, KeyCode::Digit1, KeyCode::Digit2, KeyCode::Digit3, KeyCode::Digit4, KeyCode::Digit5, KeyCode::Digit6, KeyCode::Digit7, KeyCode::Digit8, KeyCode::Digit9];
    if let Some(i) = digit_codes.iter().position(|&k| k == code) {
        return Some(Key::Char((b'0' + i as u8) as char));
    }
    Some(match code {
        KeyCode::Space => Key::Space,
        KeyCode::Backquote => Key::Char('`'),
        KeyCode::Comma => Key::Char(','),
        KeyCode::Period => Key::Char('.'),
        KeyCode::Equal => Key::Char('='),
        KeyCode::Minus => Key::Char('-'),
        KeyCode::Slash => Key::Char('/'),
        KeyCode::Backslash => Key::Char('\\'),
        KeyCode::BracketLeft => Key::Char('['),
        KeyCode::BracketRight => Key::Char(']'),
        KeyCode::Semicolon => Key::Char(';'),
        KeyCode::Quote => Key::Char('\''),
        KeyCode::NumpadAdd => Key::NumPlus,
        KeyCode::NumpadSubtract => Key::NumMinus,
        KeyCode::NumpadMultiply => Key::NumStar,
        KeyCode::NumpadDivide => Key::NumSlash,
        _ => return None,
    })
}

pub(crate) fn mods(state: ModifiersState) -> Mods {
    Mods { ctrl: state.control_key(), shift: state.shift_key(), alt: state.alt_key(), meta: state.meta_key() }
}

pub(crate) fn control_char(key: Key) -> Option<char> {
    match key {
        Key::Char(c) if c.is_ascii_uppercase() => Some(((c as u8) & 0x1f) as char),
        Key::Char('[') => Some('\u{1b}'),
        Key::Char('\\') => Some('\u{1c}'),
        Key::Char(']') => Some('\u{1d}'),
        _ => None,
    }
}

fn plain_level(text: &str, plain: Option<char>, shift: bool) -> bool {
    text.is_empty() || shift && text.is_ascii() || plain.is_some_and(|c| text.chars().flat_map(char::to_lowercase).eq(c.to_lowercase()))
}

pub(crate) fn chars_for(key: Key, m: Mods, text: Option<&str>, plain: Option<char>) -> impl Iterator<Item = Event> + '_ {
    let text = text.unwrap_or_default();
    let ctrl = m.ctrl && (!m.alt || plain_level(text, plain, m.shift));
    let control = match text {
        _ if !ctrl => None,
        "^" => Some('\u{1e}'),
        "_" => Some('\u{1f}'),
        _ => control_char(key),
    };
    let alt_prefix = m.alt && (ctrl || !m.ctrl);
    control.into_iter().chain(if ctrl { "" } else { text }.chars()).map(move |c| if alt_prefix { Event::AltChar(c) } else { Event::Char(c) })
}

fn wheel(delta: MouseScrollDelta, scale: f32) -> Option<Event> {
    match delta {
        MouseScrollDelta::LineDelta(x, y) => Some(Event::Wheel { dx: -x, dy: y }),
        MouseScrollDelta::PixelDelta(p) => Some(Event::PreciseWheel {
            dx: -p.x as f32, dy: p.y as f32, pixels_per_notch: WHEEL_PIXELS_PER_NOTCH * scale,
        }),
        _ => None,
    }
}

#[derive(Clone)]
pub struct LinuxWaker {
    proxy: EventLoopProxy,
    pending: Arc<aster_platform::window_wake::Targets>,
}

impl Waker for LinuxWaker {
    fn wake(&self) {
        if self.pending.request(None) { self.proxy.wake_up(); }
    }

    fn wake_effects(&self, window: WindowId) {
        if self.pending.effects(window) { self.proxy.wake_up(); }
    }

    fn wake_window(&self, window: WindowId) {
        if self.pending.request(Some(window)) { self.proxy.wake_up(); }
    }
}

pub struct LinuxWindows {
    event_loop: EventLoop,
    pending: Arc<aster_platform::window_wake::Targets>,
}

impl WindowSystem for LinuxWindows {
    type Window = LinuxWindow;
    type Waker = LinuxWaker;

    fn new() -> Result<Self, PlatformError> {
        let event_loop = EventLoop::new().map_err(|e| PlatformError::new(-1, format!("cannot connect to the display server: {e}")))?;
        let _ = DISPLAY.set(event_loop.owned_display_handle());
        Ok(Self { event_loop, pending: Arc::default() })
    }

    fn waker(&self) -> LinuxWaker {
        LinuxWaker { proxy: self.event_loop.create_proxy(), pending: self.pending.clone() }
    }

    fn run<H: WindowHandler<Self>>(mut self, first: WindowOptions, handler: H) -> Result<(), PlatformError> {
        let (commands, waiting) = if first.visible {
            (vec![Command::Open(first, None)], None)
        } else {
            (Vec::new(), Some(WindowOptions { visible: true, ..first }))
        };
        let commands = Rc::new(RefCell::new(commands));
        let (hotkey_tx, hotkeys) = mpsc::channel();
        let (notification_tx, notification_events) = mpsc::channel();
        let (setting_tx, setting_changes) = mpsc::channel();
        let waker = self.waker();
        let setting_waker = waker.clone();
        crate::system_settings::watch(move |setting| {
            let sent = setting_tx.send(setting).is_ok();
            if sent { setting_waker.wake(); }
            sent
        });
        let (action_tx, accessibility_actions) = mpsc::sync_channel(256);
        let accessibility_refresh = Arc::new(AtomicBool::new(false));
        let ready = accessibility_refresh.clone();
        let action_waker = waker.clone();
        let ready_waker = waker.clone();
        let accessibility = Arc::new(Bridge::start(move |window, action| {
            if action_tx.try_send((window, action)).is_err() { return false; }
            action_waker.wake();
            true
        }, move || {
            ready.store(true, Ordering::Release);
            ready_waker.wake();
        }));
        let session_ended = Arc::new(AtomicBool::new(false));
        let ended = session_ended.clone();
        let end_waker = waker.clone();
        crate::session_end::watch(move || {
            ended.store(true, Ordering::Release);
            end_waker.wake();
        });
        let mut app = Loop { handler, nodes: Vec::new(), commands, waiting, shortcut: None, hotkey_tx, hotkeys, notification_tx, notification_events, notification_waker: waker, accessibility, accessibility_actions, accessibility_refresh, transfers: Transfers::default(), pending: self.pending.clone(), next_id: 1, mods: ModifiersState::empty(), locks: 0, keyboard_locks: crate::keyboard_locks::KeyboardLocks::start(self.event_loop.owned_display_handle()), started: false, error: None, monitors: Vec::new(), next_monitor_scan: None, setting_changes, settings: Rc::default(), session_ended };
        if let Some(key) = app.waiting.as_ref().and_then(|_| app.handler.background_hotkey()) {
            app.commands.borrow_mut().push(Command::Shortcut(Some(key), Box::new(|bound| if !bound { tracing::warn!("global hotkey is unavailable before the first window opens"); })));
        }
        self.event_loop.run_on_demand_ext().ok_or_else(|| PlatformError::new(-1, "event loop cannot run on demand"))?.run_app_on_demand(&mut app).map_err(|e| PlatformError::new(-1, format!("event loop: {e}")))?;
        app.error.map_or(Ok(()), Err)
    }
}

fn startup_error(error: PlatformError, running: bool) -> Option<PlatformError> {
    tracing::error!("{error}");
    (!running).then_some(error)
}

fn dispatch_hotkeys<T>(events: &mpsc::Receiver<()>, windows: &[T], mut activate: impl FnMut(&T)) -> bool {
    let mut summoned = false;
    for () in events.try_iter() {
        match windows.first() {
            Some(window) => activate(window),
            None => summoned = true,
        }
    }
    summoned
}

struct Node {
    window: LinuxWindow,
    last_click: Option<(MouseButton, Instant, f32, f32, u8)>,
    pointer: (f32, f32),
}

struct Loop<H> {
    shortcut: Option<crate::global_shortcut::Shortcut>,
    hotkey_tx: mpsc::Sender<()>,
    hotkeys: mpsc::Receiver<()>,
    handler: H,
    nodes: Vec<Node>,
    commands: Commands,
    waiting: Option<WindowOptions>,
    notification_tx: mpsc::Sender<(WindowId, Event)>,
    notification_events: mpsc::Receiver<(WindowId, Event)>,
    notification_waker: LinuxWaker,
    accessibility: Arc<Bridge>,
    accessibility_actions: mpsc::Receiver<(WindowId, AccessibilityAction)>,
    accessibility_refresh: Arc<AtomicBool>,
    setting_changes: mpsc::Receiver<Setting>,
    settings: Rc<Settings>,
    session_ended: Arc<AtomicBool>,
    monitors: Vec<Monitor>,
    next_monitor_scan: Option<Instant>,
    transfers: Transfers,
    pending: Arc<aster_platform::window_wake::Targets>,
    next_id: WindowId,
    mods: ModifiersState,
    locks: u8,
    keyboard_locks: crate::keyboard_locks::KeyboardLocks,
    started: bool,
    error: Option<PlatformError>,
}

const TRANSFER_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Transfers {
    reads: Reads<TransferData>,
    text_bytes: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    clipboard: HashMap<AsyncRequestSerial, ClipboardRequest>,
    drags: HashMap<winit::data_transfer::DataTransferId, FileDrag>,
}

enum TransferData {
    Paths(Vec<String>),
    Clipboard(std::io::Result<aster_platform::ClipboardData>),
}

struct ClipboardRequest {
    reading: Option<u64>,
    window: WindowId,
    deadline: Instant,
    target: ClipboardTarget,
}

struct ClipboardReply(Option<aster_platform::ClipboardReceiver>);

impl ClipboardReply {
    fn complete(mut self, data: std::io::Result<aster_platform::ClipboardData>) {
        if let Some(receive) = self.0.take() { receive(data); }
    }
}

impl Drop for ClipboardReply {
    fn drop(&mut self) {
        if let Some(receive) = self.0.take() { receive(Err(std::io::ErrorKind::Interrupted.into())); }
    }
}

enum ClipboardTarget {
    Terminal(bool, ClipboardReply),
    Primary(PasteTarget),
}

impl Transfers {
    fn next_deadline(&self) -> Option<Instant> {
        self.clipboard.values().map(|r| r.deadline)
            .chain(self.drags.values().filter(|d| d.paths.is_none()).map(|d| d.deadline)).min()
    }

    fn expire(&mut self, now: Instant) {
        self.drags.retain(|_, d| d.paths.is_some() || d.deadline > now);
        let expired: Vec<_> = self.clipboard.iter().filter(|(_, r)| r.deadline <= now).map(|(&serial, _)| serial).collect();
        for serial in expired {
            if let Some(ClipboardRequest { target: ClipboardTarget::Terminal(_, receive), .. }) = self.clipboard.remove(&serial) {
                receive.complete(Err(std::io::ErrorKind::TimedOut.into()));
            }
        }
    }

    fn close(&mut self, id: WindowId) {
        self.clipboard.retain(|_, r| r.window != id);
        self.drags.retain(|_, d| d.window != id);
    }

    fn take_clipboard(&mut self, ticket: u64) -> Option<ClipboardRequest> {
        let serial = self.clipboard.iter().find_map(|(&s, r)| (r.reading == Some(ticket)).then_some(s))?;
        self.clipboard.remove(&serial)
    }

    fn drag(&self, serial: AsyncRequestSerial) -> Option<winit::data_transfer::DataTransferId> {
        self.drags.iter().find_map(|(&id, d)| (d.serial == serial && d.paths.is_none()).then_some(id))
    }
}

struct FileDrag {
    reading: Option<u64>,
    serial: AsyncRequestSerial,
    deadline: Instant,
    window: WindowId,
    position: (f32, f32),
    paths: Option<Vec<String>>,
    dropped: bool,
}

use crate::transfer_reads::{Reads, drop_paths};
#[cfg(test)]
use crate::transfer_reads::{file_uri_path, MAX_DROP_BYTES, MAX_DROP_FILES};

impl<H: WindowHandler<LinuxWindows>> Loop<H> {
    fn drag_event(&mut self, window: WindowId, event: Event) {
        if let Some(node) = self.nodes.iter().find(|n| n.window.id == window) {
            self.handler.event(&node.window, event);
        }
    }

    fn file_drag(&mut self, el: &dyn ActiveEventLoop, id: winit::window::WindowId, event: &WindowEvent) -> bool {
        match event {
            WindowEvent::DragEntered { id: transfer, position } => {
                let Some(window) = self.nodes.iter().find(|n| n.window.raw.id() == id).map(|n| n.window.id) else { return true };
                let _ = el.set_valid_dnd_actions(*transfer, &[DndAction::Copy]);
                let position = position.map_or((0.0, 0.0), |p| (p.x as f32, p.y as f32));
                self.transfers.drags.remove(transfer);
                match el.fetch_data_transfer(*transfer, &TypeHint::UriList) {
                    Ok(serial) => {
                        self.transfers.drags.insert(*transfer, FileDrag { reading: None, serial, deadline: Instant::now() + TRANSFER_TIMEOUT, window, position, paths: None, dropped: false });
                    }
                    Err(e) => tracing::debug!("dropped data has no file list: {e}"),
                }
                true
            }
            WindowEvent::DragPosition { id: transfer, position, .. } => {
                let Some(drag) = self.transfers.drags.get_mut(transfer) else { return true };
                drag.position = (position.x as f32, position.y as f32);
                if let Some(count) = drag.paths.as_ref().map(Vec::len).filter(|&n| n > 0) {
                    let (window, (x, y)) = (drag.window, drag.position);
                    self.drag_event(window, Event::FileDragOver { x, y, count });
                }
                true
            }
            WindowEvent::DragDropped { id: transfer, .. } => {
                let Some(drag) = self.transfers.drags.get_mut(transfer) else { return true };
                if let Some(paths) = drag.paths.take() {
                    let (window, (x, y)) = (drag.window, drag.position);
                    self.transfers.drags.remove(transfer);
                    self.drag_event(window, if paths.is_empty() { Event::FileDragLeave } else { Event::FilesDropped { x, y, paths } });
                } else {
                    drag.dropped = true;
                }
                true
            }
            WindowEvent::DragLeft { id: transfer } => {
                if let Some(drag) = self.transfers.drags.get(transfer).filter(|drag| !drag.dropped) {
                    let window = drag.window;
                    self.transfers.drags.remove(transfer);
                    self.drag_event(window, Event::FileDragLeave);
                }
                true
            }
            _ => false,
        }
    }

    fn complete_reads(&mut self) {
        while let Some((ticket, result)) = self.transfers.reads.completed() {
            self.transfers.expire(Instant::now());
            match result {
                TransferData::Paths(paths) => {
                    let Some((&transfer, drag)) = self.transfers.drags.iter_mut().find(|(_, d)| d.reading == Some(ticket)) else { continue };
                    let (window, (x, y)) = (drag.window, drag.position);
                    if drag.dropped {
                        self.transfers.drags.remove(&transfer);
                        self.drag_event(window, if paths.is_empty() { Event::FileDragLeave } else { Event::FilesDropped { x, y, paths } });
                    } else {
                        let count = paths.len();
                        drag.paths = Some(paths);
                        if count > 0 { self.drag_event(window, Event::FileDragOver { x, y, count }); }
                    }
                }
                TransferData::Clipboard(data) => {
                    let Some(request) = self.transfers.take_clipboard(ticket) else { continue };
                    match request.target {
                        ClipboardTarget::Terminal(_, reply) => reply.complete(data),
                        ClipboardTarget::Primary(input) => match data {
                            Ok(aster_platform::ClipboardData::ReservedText(text, _credit)) => self.drag_event(request.window, input.event(text)),
                            Ok(_) => {}
                            Err(error) => tracing::debug!("clipboard text is unreadable: {error}"),
                        }
                    }
                }
            }
        }
    }

    fn settle(&mut self, el: &dyn ActiveEventLoop) {
        if !self.started {
            return;
        }
        loop {
            let commands = std::mem::take(&mut *self.commands.borrow_mut());
            if commands.is_empty() {
                break;
            }
            for command in commands {
                match command {
                    Command::Open(_, request) if self.session_ended.load(Ordering::Acquire) => self.handler.open_failed(request),
                    Command::Open(opts, request) => self.open(el, opts, request),
                    Command::Shortcut(key, report) => {
                        let tx = self.hotkey_tx.clone();
                        let wake = self.notification_waker.clone();
                        crate::global_shortcut::Shortcut::set(&mut self.shortcut, key, report, move || {
                            if tx.send(()).is_ok() { wake.wake(); }
                        });
                    }
                    Command::Close(id) => self.close(id),
                    Command::TerminalClipboard(window, images, receive) => {
                        if let Ok(Some(id)) = el.clipboard() {
                            let png = TypeHint::Image { extension_hint: Some("png") };
                            if let Some((serial, image)) = [(TypeHint::Plaintext, false), (png, true)].into_iter()
                                .filter(|(_, image)| images || !image)
                                .find_map(|(hint, image)| el.fetch_data_transfer(id, &hint).ok().map(|serial| (serial, image))) {
                                self.transfers.clipboard.insert(serial, ClipboardRequest {
                                    reading: None, window, deadline: Instant::now() + TRANSFER_TIMEOUT, target: ClipboardTarget::Terminal(image, ClipboardReply(Some(receive))),
                                });
                                continue;
                            }
                        }
                        receive(Ok(aster_platform::ClipboardData::Text(String::new())));
                    }
                    Command::PastePrimary(window, target) => {
                        if let Some(ext) = primary_selection(el) {
                            match ext.primary_selection().map_err(|e| e.to_string()).and_then(|id| id.map(|id| el.fetch_data_transfer(id, &TypeHint::Plaintext).map_err(|e| e.to_string())).transpose()) {
                                Ok(Some(serial)) => { self.transfers.clipboard.insert(serial, ClipboardRequest { reading: None, window, deadline: Instant::now() + TRANSFER_TIMEOUT, target: ClipboardTarget::Primary(target) }); }
                                Ok(None) => {}
                                Err(e) => tracing::debug!("cannot read primary selection: {e}"),
                            }
                        }
                    }
                    Command::CopyPrimary(text) => {
                        if let Some(ext) = primary_selection(el) {
                            if let Err(e) = ext.set_primary_selection(clipboard_offer(text, None)) { tracing::debug!("cannot set primary selection: {e}"); }
                        }
                    }
                    Command::Copy(text, html, failure) => copy_result(el.set_clipboard(clipboard_offer(text, html)), failure),
                }
            }
        }
        if self.nodes.is_empty() && self.waiting.is_none() {
            el.exit();
        }
    }

    fn scan_monitors(&mut self, el: &dyn ActiveEventLoop) {
        if self.nodes.iter().all(|node| node.window.is_wayland()) {
            self.next_monitor_scan = None;
            return;
        }
        let now = Instant::now();
        if self.next_monitor_scan.is_some_and(|next| now < next) {
            return;
        }
        self.next_monitor_scan = Some(now + Duration::from_secs(1));
        let monitors = crate::monitors::collect(el.available_monitors(), el.primary_monitor());
        if self.monitors != monitors {
            self.monitors = monitors;
            for node in &self.nodes {
                node.window.displays_changed(&self.monitors);
            }
        }
    }

    fn open(&mut self, el: &dyn ActiveEventLoop, opts: WindowOptions, request: Option<aster_platform::OpenId>) {
        let mut attrs = WindowAttributes::default()
            .with_title(opts.title)
            .with_window_icon(crate::desktop::window_icon())
            .with_decorations(opts.frame == WindowFrame::System)
            .with_min_surface_size(LogicalSize::new(MIN_SIZE.0, MIN_SIZE.1))
            .with_theme(Some(if opts.dark { Theme::Dark } else { Theme::Light }));
        let placement = opts.placement.filter(|p| p.width > 100 && p.height > 100);
        attrs = match placement {
            Some(p) => attrs.with_surface_size(PhysicalSize::new(p.width as u32, p.height as u32)).with_maximized(p.maximized),
            None => attrs.with_surface_size(LogicalSize::new(DEFAULT_SIZE.0, DEFAULT_SIZE.1)),
        };
        let display = display().and_then(|d| d.display_handle().ok().map(|h| h.as_raw()));
        let visual = display.and_then(crate::gl::window_visual);
        let translucent = visual.is_some_and(|v| v.transparent);
        attrs = attrs.with_transparent(translucent);
        let app_id = crate::desktop::APP_ID;
        if matches!(display, Some(RawDisplayHandle::Wayland(_))) {
            attrs = attrs.with_platform_attributes(Box::new(WindowAttributesWayland::default().with_name(app_id, app_id)));
        } else {
            let mut x11 = WindowAttributesX11::default().with_name(app_id, app_id);
            if let Some(id) = visual.filter(|v| v.transparent).and_then(|v| v.x11_visual) {
                x11 = x11.with_x11_visual(id);
            }
            attrs = attrs.with_platform_attributes(Box::new(x11));
        }
        let raw: Arc<dyn winit::window::Window> = match el.create_window(attrs) {
            Ok(raw) => Arc::from(raw),
            Err(e) => {
                self.handler.open_failed(request);
                self.error = startup_error(PlatformError::new(-1, format!("cannot open a window: {e}")), !self.nodes.is_empty());
                return;
            }
        };
        let data = ImeRequestData::default().with_cursor_area(PhysicalPosition::new(0, 0).into(), PhysicalSize::new(0, 0).into());
        if let Some(request) = ImeEnableRequest::new(ImeCapabilities::new().with_cursor_area(), data) {
            let _ = raw.request_ime_update(ImeRequest::Enable(request));
        }
        let size = raw.surface_size();
        let id = self.next_id;
        self.next_id += 1;
        let origin = raw.outer_position().ok().map(|at| (at.x, at.y));
        let (x, y) = origin.unwrap_or_default();
        let normal = placement.map_or((x, y, size.width as i32, size.height as i32), |p| (p.x, p.y, p.width, p.height));
        let window = LinuxWindow {
            frame: Cell::new(opts.frame),
            id,
            scale: Cell::new(raw.scale_factor() as f32),
            raw,
            commands: self.commands.clone(),
            clipboard_failure: RefCell::default(),
            notification_tx: self.notification_tx.clone(),
            notification_waker: self.notification_waker.clone(),
            accessibility: self.accessibility.clone(),
            accessibility_origin: Cell::new(origin),
            size: Cell::new((size.width, size.height)),
            cursor: Cell::new(CursorIcon::Default),
            edge: Cell::new(None),
            timer: Cell::new(None),
            occluded: Cell::new(false),
            requested: Default::default(),
            exposed: std::rc::Rc::new(Cell::new(true)),
            dock_spec: Cell::new(None),
            dock_slide: Cell::new(None),
            position: Cell::new(None),
            translucent,
            blur_requested: Cell::new(false),
            settings: self.settings.clone(),
            normal: Cell::new(NormalBounds::new(normal)),
            moved: Cell::new(false),
        };
        self.nodes.push(Node { window, last_click: None, pointer: (0.0, 0.0) });
        self.error = None;
        let node = self.nodes.last().expect("node");
        match self.handler.created_for(&node.window, placement.is_some(), request) {
            aster_core::config::StartState::Normal => {}
            aster_core::config::StartState::Maximized => node.window.raw.set_maximized(true),
            aster_core::config::StartState::FullScreen => node.window.raw.set_fullscreen(Some(Fullscreen::Borderless(None))),
        }
        self.handler.event(&node.window, Event::Animations(self.settings.animations.get()));
        if node.window.accessibility_active() {
            self.handler.event(&node.window, Event::AccessibilityRefresh);
        }
        if crate::capture::current().is_some() {
            if let Ok(keys) = std::env::var("ASTER_CAPTURE_KEYS") {
                let events = self.notification_tx.clone();
                let wake = self.notification_waker.clone();
                let id = node.window.id;
                match aster_platform::capture::playback(&keys, move |batch| {
                    for event in batch {
                        if events.send((id, event)).is_err() { return; }
                    }
                    wake.wake_window(id);
                }) {
                    Ok(first) => for event in first { self.handler.event(&node.window, event); },
                    Err(error) => tracing::error!("capture input: {error}"),
                }
            }
        }
    }

    fn end_session(&mut self) {
        self.waiting = None;
        for node in &self.nodes {
            self.handler.event(&node.window, Event::SessionEnding);
            self.commands.borrow_mut().push(Command::Close(node.window.id));
        }
    }

    fn close(&mut self, id: WindowId) {
        let Some(i) = self.nodes.iter().position(|n| n.window.id == id) else { return };
        let node = self.nodes.remove(i);
        self.accessibility.remove(id);
        self.transfers.close(id);
        self.handler.destroyed(&node.window);
    }

    fn fire_timers(&mut self) {
        let now = Instant::now();
        for node in &self.nodes {
            if node.window.timer.get().is_some_and(|at| at <= now) {
                node.window.timer.set(None);
                self.handler.event(&node.window, Event::Timer);
            }
        }
    }

    fn button(&mut self, i: usize, pressed: bool, button: MouseButton) {
        let (handler, node) = (&mut self.handler, &mut self.nodes[i]);
        let w = &node.window;
        let (x, y) = node.pointer;
        if !pressed {
            return handler.event(w, Event::MouseUp { x, y, button });
        }
        if let (MouseButton::Left, Some(edge)) = (button, w.edge.get()) {
            let _ = w.raw.drag_resize_window(edge);
            return;
        }
        let now = Instant::now();
        let slop = 4.0 * w.scale.get();
        let clicks = match node.last_click {
            Some((b, t, lx, ly, n)) if b == button && now.duration_since(t) <= DOUBLE_CLICK && (x - lx).abs() <= slop && (y - ly).abs() <= slop => n % 3 + 1,
            _ => 1,
        };
        node.last_click = Some((button, now, x, y, clicks));
        match (handler.hit_test(w, x, y), button) {
            (HitArea::Caption, MouseButton::Left) if clicks == 2 => w.toggle_maximize(),
            (HitArea::Caption, MouseButton::Left) => {
                let _ = w.raw.drag_window();
            }
            (HitArea::Caption, MouseButton::Right) => w.raw.show_window_menu(PhysicalPosition::new(x as f64, y as f64).into()),
            _ => handler.event(w, Event::MouseDown { x, y, button, clicks: clicks.min(2) }),
        }
    }

    fn dispatch(&mut self, i: usize, event: WindowEvent) {
        let held = self.mods;
        let (handler, node) = (&mut self.handler, &mut self.nodes[i]);
        let w = &node.window;
        match event {
            WindowEvent::RedrawRequested => {
                w.requested.expose(&w.exposed);
                handler.redraw(w);
                w.requested.pace(Instant::now());
            }
            WindowEvent::Occluded(hidden) => {
                w.exposed.set(true);
                if w.occluded.replace(hidden) && !hidden { w.request_redraw(); }
            }
            WindowEvent::Moved(at) => {
                w.position.set(Some((at.x, at.y)));
                w.moved.set(true);
                if !w.is_wayland() && w.accessibility_origin.replace(Some((at.x, at.y))) != Some((at.x, at.y)) && w.accessibility_active() {
                    handler.event(w, Event::AccessibilityRefresh);
                }
            }
            WindowEvent::SurfaceResized(size) => {
                w.exposed.set(true);
                w.size.set((size.width, size.height));
                w.moved.set(true);
                handler.event(w, Event::Resized { width: size.width, height: size.height });
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                w.scale.set(scale_factor as f32);
                handler.event(w, Event::ScaleChanged(scale_factor as f32));
            }
            WindowEvent::CloseRequested => handler.event(w, Event::CloseRequested),
            WindowEvent::Focused(focused) => {
                if focused { self.keyboard_locks.refresh(); }
                self.mods = ModifiersState::empty();
                handler.event(w, Event::Focus(focused));
            }
            WindowEvent::ModifiersChanged(m) => {
                self.mods = m.state();
                handler.event(w, Event::Modifiers(mods(m.state())));
            }
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. } => {
                let pressed = event.state == ElementState::Pressed;
                let key = map_key(event.physical_key, &event.key_without_modifiers);
                let m = mods(held);
                self.locks = update_locks(self.keyboard_locks.take(self.locks), event.physical_key, &event.key_without_modifiers, &event.logical_key, m.shift, pressed && !event.repeat);
                if !pressed && matches!(event.logical_key, WinitKey::Named(NamedKey::CapsLock | NamedKey::NumLock)) { self.keyboard_locks.refresh(); }
                handler.event(w, Event::NativeKey { key, mods: m, pressed, details: key_details(&event, key, m, self.locks) });
                if pressed && !key.is_modifier() {
                    for ev in chars_for(key, m, event.text.as_deref(), char_of(&event.key_without_modifiers)) {
                        handler.event(w, ev);
                    }
                }
            }
            WindowEvent::Ime(Ime::Preedit(text, cursor)) => handler.event(w, Event::Preedit(Preedit::new(text, cursor.map(|(start, _)| start)))),
            WindowEvent::Ime(Ime::Commit(text)) => {
                handler.event(w, Event::Preedit(Preedit::default()));
                for c in text.chars() {
                    handler.event(w, Event::Char(c));
                }
            }
            WindowEvent::PointerMoved { position, primary, .. } if primary => {
                let (x, y) = (position.x as f32, position.y as f32);
                node.pointer = (x, y);
                w.track_edge(x, y);
                handler.event(w, Event::MouseMove { x, y });
            }
            WindowEvent::PointerLeft { .. } => {
                w.set_edge(None);
                handler.event(w, Event::MouseLeave);
            }
            WindowEvent::PointerButton { state, position, button, .. } => {
                node.pointer = (position.x as f32, position.y as f32);
                let mapped = match button.mouse_button() {
                    Some(WinitButton::Left) => Some(MouseButton::Left),
                    Some(WinitButton::Right) => Some(MouseButton::Right),
                    Some(WinitButton::Middle) => Some(MouseButton::Middle),
                    Some(WinitButton::Back) => Some(MouseButton::Back),
                    Some(WinitButton::Forward) => Some(MouseButton::Forward),
                    _ => None,
                };
                if let Some(b) = mapped {
                    self.button(i, state == ElementState::Pressed, b);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if let Some(event) = wheel(delta, w.scale.get()) {
                    handler.event(w, event);
                }
            }
            _ => {}
        }
    }
}

impl<H: WindowHandler<LinuxWindows>> ApplicationHandler for Loop<H> {
    fn can_create_surfaces(&mut self, el: &dyn ActiveEventLoop) {
        self.started = true;
        self.settle(el);
    }

    fn proxy_wake_up(&mut self, el: &dyn ActiveEventLoop) {
        let targets = self.pending.take();
        self.complete_reads();
        for event in self.setting_changes.try_iter().filter_map(|setting| self.settings.apply(setting)) {
            for node in &self.nodes {
                self.handler.event(&node.window, event.clone());
            }
        }
        let woken = self.waiting.is_some() && self.handler.background_woken();
        if dispatch_hotkeys(&self.hotkeys, &self.nodes, |node| self.handler.event(&node.window, Event::GlobalHotkey)) || woken {
            self.commands.borrow_mut().extend(self.waiting.take().map(|opts| Command::Open(opts, None)));
        }
        for (window, event) in self.notification_events.try_iter() {
            let Some(window) = self.handler.notification_event(window, &event) else { continue };
            if let Some(node) = self.nodes.iter().find(|node| node.window.id == window) {
                self.handler.event(&node.window, event);
            }
        }
        if self.accessibility_refresh.swap(false, Ordering::AcqRel) {
            for node in &self.nodes {
                self.handler.event(&node.window, Event::AccessibilityRefresh);
            }
        }
        for (window, action) in self.accessibility_actions.try_iter() {
            if let Some(node) = self.nodes.iter().find(|node| node.window.id == window) {
                if matches!(action, AccessibilityAction::Focus(_)) && !node.window.raw.has_focus() {
                    node.window.activate();
                }
                self.handler.event(&node.window, Event::Accessibility(action));
            }
        }
        if self.session_ended.load(Ordering::Acquire) {
            self.end_session();
            return self.settle(el);
        }
        if !self.nodes.is_empty() { self.handler.before_wake(); }
        targets.dispatch_with(&self.nodes, |node| node.window.id, |node, full| {
            if full { self.handler.woken(&node.window); } else { self.handler.effects_ready(&node.window); }
        });
        self.settle(el);
    }

    fn window_event(&mut self, el: &dyn ActiveEventLoop, id: winit::window::WindowId, event: WindowEvent) {
        if self.file_drag(el, id, &event) {
            self.settle(el);
            return;
        }
        if let WindowEvent::DataTransferReceived { serial, value, .. } = event {
            self.transfers.expire(Instant::now());
            let wake = self.notification_waker.clone();
            if let Some(transfer) = self.transfers.drag(serial) {
                if self.transfers.drags[&transfer].reading.is_some() { return; }
                let job = self.transfers.reads.submit(move || {
                    TransferData::Paths(value.try_read().map(drop_paths).unwrap_or_default())
                }, move || wake.wake());
                match job {
                    Ok(ticket) => self.transfers.drags.get_mut(&transfer).unwrap().reading = Some(ticket),
                    Err(error) => {
                        tracing::warn!("cannot read dragged files: {error}");
                        if let Some(drag) = self.transfers.drags.remove(&transfer) { self.drag_event(drag.window, Event::FileDragLeave); }
                    }
                }
            } else if let Some(request) = self.transfers.clipboard.get_mut(&serial) {
                if request.reading.is_some() { return; }
                let image = matches!(request.target, ClipboardTarget::Terminal(true, _));
                let used = self.transfers.text_bytes.clone();
                let job = self.transfers.reads.submit(move || {
                    use aster_platform::{ClipboardData, MAX_CLIPBOARD_IMAGE};
                    use std::io::Read;
                    let data = if image {
                        value.try_read().ok_or_else(|| std::io::Error::other("clipboard image is unreadable")).and_then(|reader| {
                            let mut bytes = Vec::new();
                            reader.take(MAX_CLIPBOARD_IMAGE as u64 + 1).read_to_end(&mut bytes)?;
                            if bytes.len() > MAX_CLIPBOARD_IMAGE { return Err(std::io::Error::other("clipboard image exceeds size limit")); }
                            Ok(ClipboardData::Png(bytes))
                        })
                    } else {
                        value.try_as_string()
                            .and_then(|text| crate::transfer_reads::charge(text, &used))
                    };
                    TransferData::Clipboard(data)
                }, move || wake.wake());
                match job {
                    Ok(ticket) => request.reading = Some(ticket),
                    Err(error) => {
                        tracing::warn!("cannot read clipboard: {error}");
                        if let Some(ClipboardRequest { target: ClipboardTarget::Terminal(_, reply), .. }) = self.transfers.clipboard.remove(&serial) {
                            reply.complete(Err(error));
                        }
                    }
                }
            }
        } else if let Some(i) = self.nodes.iter().position(|n| n.window.raw.id() == id) {
            self.dispatch(i, event);
        }
        self.settle(el);
    }

    fn about_to_wait(&mut self, el: &dyn ActiveEventLoop) {
        self.transfers.expire(Instant::now());
        self.fire_timers();
        self.settle(el);
        self.scan_monitors(el);
        let now = Instant::now();
        for node in &self.nodes {
            let w = &node.window;
            if w.moved.get() { w.observe_bounds(); }
            if w.requested.due(now) {
                self.handler.redraw(w);
                w.requested.pace(now);
            }
        }
        self.settle(el);
        let frames = self.nodes.iter().filter_map(|n| n.window.requested.next());
        let checkpoint = self.handler.before_wait(Instant::now());
        let next = self.nodes.iter().filter_map(|n| n.window.timer.get()).chain(self.next_monitor_scan).chain(self.transfers.next_deadline()).chain(checkpoint).chain(frames).min();
        el.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

#[cfg(test)]
#[path = "../test/window.rs"]
mod tests;
