use crate::{accessibility, err};
use aster_core::config::WindowFrame;
use aster_core::input::{CursorIcon, Event, HitArea, Key, Mods, MouseButton, PasteTarget, Preedit};
use aster_core::notifications::{Notification, NotificationEnd};
use aster_gfx::render::Rect;
use aster_platform::{DockSlide, DockSpec, Placement, PlatformError, Waker, Window, WindowHandler, WindowId, WindowOptions, WindowSystem};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use windows::core::{w, BOOL, Owned, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dxgi::{IDXGISwapChain2, DXGI_PRESENT_TEST};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CLOAK, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromRect, MonitorFromWindow, ScreenToClient, ValidateRect, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObjectEx};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::Ime::{ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext, ImmSetCandidateWindow, ImmSetCompositionWindow, CANDIDATEFORM, CFS_EXCLUDE, CFS_POINT, COMPOSITIONFORM, GCS_COMPSTR, GCS_CURSORPOS, GCS_RESULTSTR, HIMC, IME_COMPOSITION_STRING, ISC_SHOWUICOMPOSITIONWINDOW};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_WAKE: u32 = WM_APP + 1;
const WM_HUB_EVENT: u32 = WM_APP + 3;
const TIMER_ID: usize = 1;
const OCCLUSION_TIMER: usize = 2;
const MOVE_TIMER: usize = 3;
const SESSION_SAVE_LIMIT: std::time::Duration = std::time::Duration::from_secs(3);
const HOTKEY_ID: i32 = 1;

fn bring_forward(hwnd: HWND) {
    unsafe {
        if GetForegroundWindow() != hwnd {
            let input = INPUT { r#type: INPUT_MOUSE, ..Default::default() };
            SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
        }
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

enum HubEvent {
    Open(WindowOptions, Option<aster_platform::OpenId>),
    OpenFirst,
    Capture(WindowId, Vec<Event>),
    ContinueQuit,
    Close(WindowId),
    Accessible(WindowId),
    Balloon(WindowId, Notification),
    WithdrawBalloon(u64),
    Toast(crate::notifications::TrackedToast),
    NotificationEvent(WindowId, Event),
}

#[derive(Clone)]
struct HubQueue {
    hwnd: isize,
    tx: mpsc::Sender<HubEvent>,
    delivery: Arc<crate::hub_queue::Delivery>,
    wake: Arc<WakeSignal>,
    clipboard: crate::clipboard::Clipboard,
}

type SharedBlurHost = Rc<RefCell<Option<crate::blur::BlurHost>>>;

impl HubQueue {
    fn post(&self, event: HubEvent) {
        if self.tx.send(event).is_ok() {
            self.delivery.post(|| self.signal(), || self.fallback());
        }
    }

    fn signal(&self) -> bool {
        unsafe { PostMessageW(Some(HWND(self.hwnd as _)), WM_HUB_EVENT, WPARAM(0), LPARAM(0)).is_ok() }
    }

    fn fallback(&self) {
        if let Err(e) = unsafe { SetEvent(self.wake.handle()) } {
            tracing::error!("window event wake: {e}");
        }
    }
}

#[derive(Default)]
pub(crate) struct FrameSync {
    pub waitable: Cell<HANDLE>,
    pub waited: Cell<bool>,
    pub skipped: Cell<bool>,
    defer: Cell<Option<std::time::Instant>>,
    pub exposed: Cell<bool>,
    pub composition: RefCell<Option<crate::d3d::Composition>>,
    occluded: RefCell<Option<IDXGISwapChain2>>,
    hidden: Cell<bool>,
}

impl FrameSync {
    fn after_frame(&self, repeat: bool, now: std::time::Instant) {
        self.defer.set((repeat && self.skipped.replace(false)).then(|| now + std::time::Duration::from_millis(16)));
    }

    fn pending(&self, now: std::time::Instant) -> Option<std::time::Instant> {
        self.defer.get().filter(|deadline| *deadline > now && !self.exposed.get())
    }

    pub(crate) fn wait_for_visibility(&self, hwnd: HWND, swap: &IDXGISwapChain2) {
        if self.hidden.get() || unsafe { IsIconic(hwnd).as_bool() } { return; }
        if unsafe { SetTimer(Some(hwnd), OCCLUSION_TIMER, 200, None) } != 0 { *self.occluded.borrow_mut() = Some(swap.clone()); }
    }

    fn stop_probe(&self, hwnd: HWND) {
        self.occluded.borrow_mut().take();
        unsafe { let _ = KillTimer(Some(hwnd), OCCLUSION_TIMER); }
    }

    fn probe(&self, hwnd: HWND) -> bool {
        let visible = self.occluded.borrow().as_ref().is_none_or(|swap| unsafe { swap.Present(0, DXGI_PRESENT_TEST) } != DXGI_STATUS_OCCLUDED);
        if visible { self.stop_probe(hwnd); }
        visible
    }
}

fn frame_style(frame: WindowFrame) -> WINDOW_STYLE {
    if frame == WindowFrame::None { WS_POPUP | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX } else { WS_OVERLAPPEDWINDOW }
}

pub struct Win32Window {
    frame: Cell<WindowFrame>,
    id: WindowId,
    hub: HWND,
    queue: HubQueue,
    clipboard: RefCell<crate::clipboard::Clipboard>,
    closing: Cell<bool>,
    hwnd: Cell<HWND>,
    redraw: Cell<bool>,
    size: Cell<(u32, u32)>,
    dpi: Cell<u32>,
    cursor: Cell<CursorIcon>,
    tracking: Cell<bool>,
    nc_tracking: Cell<bool>,
    high_surrogate: Cell<u16>,
    ime_area: Cell<Rect>,
    restore: Cell<Option<(WINDOWPLACEMENT, isize)>>,
    dock_spec: Cell<Option<DockSpec>>,
    dock_slide: Cell<Option<DockSlide>>,
    positioning: Cell<bool>,
    minimized: Cell<bool>,
    background_blur: RefCell<Option<crate::blur::BackgroundBlur>>,
    blur_host: SharedBlurHost,
    pub(crate) sync: Rc<FrameSync>,
    accessibility: OnceCell<Rc<accessibility::Accessibility>>,
    taskbar: OnceCell<Option<windows::Win32::UI::Shell::ITaskbarList3>>,
}

struct SystemClipboard(isize);

impl crate::clipboard::Access for SystemClipboard {
    fn open(&mut self) -> bool {
        unsafe { OpenClipboard(Some(HWND(self.0 as _))).is_ok() }
    }

    fn close(&mut self) {
        unsafe { let _ = CloseClipboard(); }
    }

    fn read(&mut self, images: bool) -> Option<std::io::Result<aster_platform::ClipboardData>> {
        clipboard_data(images)
    }

    type Text = Vec<u8>;

    fn sequence(&self) -> u32 {
        unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
    }

    fn prepare(&self, text: String, html: Option<String>) -> (Self::Text, Option<String>) {
        let mut unicode = Vec::with_capacity((text.len() + 1) * 2);
        for unit in text.encode_utf16().chain(std::iter::once(0)) {
            unicode.extend_from_slice(&unit.to_le_bytes());
        }
        (unicode, html.as_deref().map(clipboard_html))
    }

    fn write(&mut self, unicode: Self::Text, html: Option<String>) -> bool {
        unsafe {
            if EmptyClipboard().is_err() || !offer_clipboard(CF_UNICODETEXT.0 as u32, &unicode) { return false; }
            if let Some(html) = html {
                let format = RegisterClipboardFormatW(w!("HTML Format"));
                if format != 0 { offer_clipboard(format, html.as_bytes()); }
            }
        }
        true
    }
}

impl Win32Window {
    fn new(id: WindowId, hub: HWND, queue: HubQueue, blur_host: SharedBlurHost, frame: WindowFrame) -> Self {
        Self {
            frame: Cell::new(frame),
            id,
            hub,
            clipboard: RefCell::new(queue.clipboard.clone()),
            queue,
            closing: Cell::new(false),
            hwnd: Cell::new(HWND::default()),
            redraw: Cell::new(true),
            size: Cell::new((0, 0)),
            dpi: Cell::new(96),
            cursor: Cell::new(CursorIcon::Default),
            tracking: Cell::new(false),
            nc_tracking: Cell::new(false),
            high_surrogate: Cell::new(0),
            ime_area: Cell::new(Rect::default()),
            restore: Cell::new(None),
            dock_spec: Cell::new(None),
            dock_slide: Cell::new(None),
            positioning: Cell::new(false),
            minimized: Cell::new(false),
            background_blur: RefCell::new(None),
            blur_host,
            sync: Rc::new(FrameSync::default()),
            accessibility: OnceCell::new(),
            taskbar: OnceCell::new(),
        }
    }

    pub(crate) fn hwnd(&self) -> HWND {
        self.hwnd.get()
    }

    fn frame_visibility(&self, visible: bool) {
        self.sync.hidden.set(!visible);
        self.sync.exposed.set(true);
        if !visible { self.sync.stop_probe(self.hwnd()); }
        self.redraw.set(visible);
    }

    fn apply_background_blur(&self, amount: f32) -> bool {
        let mut blur = self.background_blur.borrow_mut();
        if amount == 0.0 {
            blur.take();
            return false;
        }
        let result: windows::core::Result<()> = (|| {
            if let Some(blur) = blur.as_ref() {
                return blur.set_amount(amount);
            }
            let mut host = self.blur_host.borrow_mut();
            if host.is_none() {
                *host = Some(crate::blur::BlurHost::new()?);
            }
            *blur = Some(crate::blur::BackgroundBlur::new(host.as_ref().unwrap(), self.hwnd(), amount)?);
            Ok(())
        })();
        if let Err(error) = result {
            blur.take();
            tracing::debug!("background blur unavailable: {error}");
            return false;
        }
        true
    }

    fn full(&self) -> bool {
        let r = self.restore.take();
        let on = r.is_some();
        self.restore.set(r);
        on
    }

    fn leave_full(&self) {
        let Some((wp, style)) = self.restore.take() else { return };
        let h = self.hwnd();
        unsafe {
            SetWindowLongPtrW(h, GWL_STYLE, style);
            let _ = SetWindowPos(h, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOZORDER);
            let _ = SetWindowPlacement(h, &wp);
        }
    }

    fn enter_full(&self) {
        let h = self.hwnd();
        unsafe {
            let mut wp = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            let _ = GetWindowPlacement(h, &mut wp);
            if wp.showCmd == SW_HIDE.0 as u32 { wp.showCmd = SW_SHOWNORMAL.0 as u32; }
            let style = GetWindowLongPtrW(h, GWL_STYLE);
            self.restore.set(Some((wp, style)));
            SetWindowLongPtrW(h, GWL_STYLE, style & !(WS_OVERLAPPEDWINDOW.0 as isize));
        }
        cover_monitor(h, Some(HWND_TOP), SWP_FRAMECHANGED | SWP_NOOWNERZORDER);
    }

    fn keep_full(&self) {
        if unsafe { IsIconic(self.hwnd()).as_bool() } { return; }
        cover_monitor(self.hwnd(), None, SWP_NOZORDER | SWP_NOACTIVATE);
    }

    fn post(&self, msg: u32, wp: usize) {
        unsafe {
            let _ = PostMessageW(Some(self.hwnd()), msg, WPARAM(wp), LPARAM(0));
        }
    }
}

fn cover_monitor(hwnd: HWND, after: Option<HWND>, flags: SET_WINDOW_POS_FLAGS) {
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        if !GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() { return; }
        let r = mi.rcMonitor;
        let _ = SetWindowPos(hwnd, after, r.left, r.top, r.right - r.left, r.bottom - r.top, flags);
    }
}

struct WakeSignal {
    targets: aster_platform::window_wake::Targets,
    pending: AtomicBool,
    closed: AtomicBool,
    fallback: OwnedHandle,
}

impl WakeSignal {
    fn new() -> Result<Arc<Self>, PlatformError> {
        let handle = unsafe { CreateEventW(None, false, false, None) }.map_err(err)?;
        Ok(Arc::new(Self {
            targets: Default::default(),
            pending: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            fallback: unsafe { OwnedHandle::from_raw_handle(handle.0) },
        }))
    }

    fn handle(&self) -> HANDLE { HANDLE(self.fallback.as_raw_handle()) }
}

#[derive(Clone)]
pub struct Win32Waker {
    hwnd: isize,
    signal: Arc<WakeSignal>,
}

impl Waker for Win32Waker {
    fn wake(&self) { self.signal(None); }
    fn wake_window(&self, window: WindowId) { self.signal(Some(window)); }
    fn wake_effects(&self, window: WindowId) {
        self.signal.targets.effects(window);
        self.notify();
    }
}

impl Win32Waker {
    fn signal(&self, window: Option<WindowId>) {
        self.signal.targets.request(window);
        self.notify();
    }

    fn notify(&self) {
        self.post(|| unsafe { PostMessageW(Some(HWND(self.hwnd as _)), WM_WAKE, WPARAM(0), LPARAM(0)).is_ok() });
    }

    fn post(&self, send: impl FnOnce() -> bool) {
        if self.signal.closed.load(Ordering::Acquire) || self.signal.pending.swap(true, Ordering::AcqRel) { return; }
        if !send() {
            self.signal.pending.swap(false, Ordering::AcqRel);
            if let Err(error) = unsafe { SetEvent(self.signal.handle()) } {
                tracing::error!("wake event: {error}");
            }
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn clipboard_html(fragment: &str) -> String {
    let prefix = "<html><body><!--StartFragment-->";
    let suffix = "<!--EndFragment--></body></html>";
    let header = |start, end, first, last| format!("Version:1.0\r\nStartHTML:{start:010}\r\nEndHTML:{end:010}\r\nStartFragment:{first:010}\r\nEndFragment:{last:010}\r\n");
    let start = header(0, 0, 0, 0).len();
    let first = start + prefix.len();
    let last = first + fragment.len();
    let mut data = header(start, last + suffix.len(), first, last);
    data.push_str(prefix);
    data.push_str(fragment);
    data.push_str(suffix);
    data.push('\0');
    data
}

unsafe fn offer_clipboard(format: u32, bytes: &[u8]) -> bool {
    let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) else { return false };
    let memory = Owned::new(memory);
    let destination = GlobalLock(*memory).cast::<u8>();
    if destination.is_null() { return false; }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), destination, bytes.len());
    let _ = GlobalUnlock(*memory);
    transfer_clipboard(memory, |handle| SetClipboardData(format, Some(handle)).is_ok())
}

fn transfer_clipboard(memory: Owned<HGLOBAL>, publish: impl FnOnce(HANDLE) -> bool) -> bool {
    if !publish(HANDLE(memory.0)) { return false; }
    let _ = Owned::into_raw(memory);
    true
}

fn clipboard_size(unicode: bool, bytes: usize) -> std::io::Result<()> {
    const MAX_BLOCK: usize = crate::clipboard::MAX_BYTES * 2 + 4096;
    if unicode && (bytes > MAX_BLOCK || bytes & 1 != 0) { return Err(std::io::Error::other("clipboard text exceeds size limit")); }
    if !unicode && bytes > aster_platform::MAX_CLIPBOARD_IMAGE { return Err(std::io::Error::other("clipboard image exceeds size limit")); }
    Ok(())
}

fn decode_clipboard(units: &[u16], limit: usize) -> std::io::Result<String> {
    let characters = || char::decode_utf16(units.iter().copied().take_while(|&unit| unit != 0)).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER));
    let bytes = characters().map(char::len_utf8).sum::<usize>();
    if bytes > limit { return Err(std::io::Error::other("clipboard text exceeds size limit")); }
    let mut text = String::with_capacity(bytes);
    text.extend(characters());
    Ok(text)
}

fn clipboard_data(images: bool) -> Option<std::io::Result<aster_platform::ClipboardData>> {
    use aster_platform::ClipboardData;
    use windows::Win32::System::Ole::{CF_DIB, CF_DIBV5};
    unsafe {
        let png = RegisterClipboardFormatW(w!("PNG"));
        let formats = [CF_UNICODETEXT.0 as u32, png, CF_DIBV5.0 as u32, CF_DIB.0 as u32];
        formats.into_iter().filter(|&f| f != 0 && (images || f == CF_UNICODETEXT.0 as u32)).find_map(|format| {
            let memory = HGLOBAL(GetClipboardData(format).ok()?.0);
            let len = GlobalSize(memory);
            let unicode = format == CF_UNICODETEXT.0 as u32;
            if let Err(error) = clipboard_size(unicode, len) { return Some(Err(error)); }
            let src = GlobalLock(memory);
            if src.is_null() { return None; }
            let data = if unicode {
                let units = std::slice::from_raw_parts(src.cast::<u16>(), len / 2);
                units.first().is_some_and(|&n| n != 0).then(|| decode_clipboard(units, crate::clipboard::MAX_BYTES).map(ClipboardData::Text))
            } else {
                let bytes = std::slice::from_raw_parts(src.cast::<u8>(), len).to_vec();
                Some(Ok(if format == png { ClipboardData::Png(bytes) } else { ClipboardData::Dib(bytes) }))
            };
            let _ = GlobalUnlock(memory);
            data
        })
    }
}

impl Window for Win32Window {
    fn accessibility_active(&self) -> bool {
        self.accessibility.get().is_some()
    }

    fn update_accessibility(&self, tree: aster_core::accessibility::Tree) {
        if let Some(accessibility) = self.accessibility.get() {
            if accessibility.update(tree) { self.queue.post(HubEvent::Accessible(self.id)); }
        }
    }

    fn id(&self) -> WindowId {
        self.id
    }

    fn activate(&self) {
        bring_forward(self.hwnd());
    }

    fn notify(&self, notification: Notification) {
        let queue = self.queue.clone();
        let window = self.id;
        let fallback = notification.clone();
        let started = std::thread::Builder::new().name("aster-notification".into()).spawn(move || {
            let activate = queue.clone();
            let dismiss = queue.clone();
            let target = notification.target;
            match crate::notifications::toast(&notification,
                move || activate.post(HubEvent::NotificationEvent(window, Event::NotificationClicked(target))),
                move |reason| dismiss.post(HubEvent::NotificationEvent(window, Event::NotificationEnded(target, reason)))) {
                Ok(Some(toast)) => queue.post(HubEvent::Toast(crate::notifications::TrackedToast::new(window, target, toast))),
                Ok(None) => queue.post(HubEvent::Balloon(window, notification)),
                Err(error) => {
                    tracing::debug!("toast notification: {error}");
                    queue.post(HubEvent::Balloon(window, notification));
                }
            }
        });
        if started.is_err() {
            self.queue.post(HubEvent::Balloon(window, fallback));
        }
    }

    fn withdraw_notification(&self, ticket: u64) {
        self.queue.post(HubEvent::WithdrawBalloon(ticket));
        let started = std::thread::Builder::new().name("aster-notification-withdraw".into()).spawn(move || {
            if let Err(e) = crate::notifications::withdraw(ticket) { tracing::debug!("withdraw notification: {e}"); }
        });
        if let Err(e) = started { tracing::debug!("withdraw notification: {e}"); }
    }

    fn set_surface(&self, backdrop: aster_core::config::Backdrop, blur: f32) -> aster_platform::Surface {
        use aster_core::config::Backdrop;
        use windows::Win32::Graphics::Dwm::{DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE};
        let h = self.hwnd();
        let backdrop = if self.apply_background_blur(blur) { Backdrop::None } else { backdrop };
        let kind = match backdrop {
            Backdrop::None => DWMSBT_NONE,
            Backdrop::Mica => DWMSBT_MAINWINDOW,
            Backdrop::Acrylic => DWMSBT_TRANSIENTWINDOW,
        };
        let applied = unsafe { DwmSetWindowAttribute(h, DWMWA_SYSTEMBACKDROP_TYPE, &kind as *const _ as _, size_of_val(&kind) as u32).is_ok() };
        aster_platform::Surface { translucent: true, backdrop: applied && backdrop != Backdrop::None }
    }

    fn request_attention(&self) {
        let h = self.hwnd();
        if h.is_invalid() || unsafe { GetForegroundWindow() } == h {
            return;
        }
        let info = FLASHWINFO { cbSize: size_of::<FLASHWINFO>() as u32, hwnd: h, dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG, uCount: 0, dwTimeout: 0 };
        unsafe {
            let _ = FlashWindowEx(&info);
        }
    }

    fn open_window(&self, opts: WindowOptions) {
        self.queue.post(HubEvent::Open(opts, None));
    }

    fn open_window_for(&self, request: aster_platform::OpenId, opts: WindowOptions) {
        self.queue.post(HubEvent::Open(opts, Some(request)));
    }

    fn size(&self) -> (u32, u32) {
        self.size.get()
    }

    fn set_client_size(&self, width: u32, height: u32) {
        unsafe {
            let mut r = RECT::default();
            if GetWindowRect(self.hwnd(), &mut r).is_err() { return; }
            let (w, h) = self.size();
            let edge = |end: i32, new: u32, old: u32| (i64::from(end) + i64::from(new) - i64::from(old)).clamp(i32::MIN.into(), i32::MAX.into()) as i32;
            r.right = edge(r.right, width, w);
            r.bottom = edge(r.bottom, height, h);
            let r = if crate::d3d::hidden() { r } else { within_monitor(r) };
            let _ = SetWindowPos(self.hwnd(), None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            update_size(self);
        }
    }

    fn restore_placement(&self, p: Placement) {
        let r = within_monitor(saved_rect(p));
        unsafe {
            let _ = SetWindowPos(self.hwnd(), None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        if p.maximized != self.is_maximized() { self.toggle_maximize(); }
    }

    fn scale(&self) -> f32 {
        self.dpi.get() as f32 / 96.0
    }

    fn request_redraw(&self) {
        self.sync.defer.set(None);
        self.redraw.set(true);
    }

    fn set_title(&self, title: &str) {
        let w = wide(title);
        unsafe {
            let _ = SetWindowTextW(self.hwnd(), PCWSTR(w.as_ptr()));
        }
    }

    fn set_cursor(&self, cursor: CursorIcon) {
        if self.cursor.replace(cursor) != cursor {
            unsafe {
                let mut pos = POINT::default();
                if GetCursorPos(&mut pos).is_ok() && WindowFromPoint(pos) == self.hwnd() {
                    SetCursor(load_cursor(cursor));
                }
            }
        }
    }

    fn begin_move(&self) {
        unsafe { let _ = ReleaseCapture(); }
        self.post(WM_SYSCOMMAND, (SC_MOVE | HTCAPTION) as usize);
    }

    fn minimize(&self) {
        self.post(WM_SYSCOMMAND, SC_MINIMIZE as usize);
    }

    fn toggle_maximize(&self) {
        if self.full() {
            return self.leave_full();
        }
        let cmd = if self.is_maximized() { SC_RESTORE } else { SC_MAXIMIZE };
        self.post(WM_SYSCOMMAND, cmd as usize);
    }

    fn is_maximized(&self) -> bool {
        unsafe { IsZoomed(self.hwnd()).as_bool() }
    }

    fn toggle_fullscreen(&self) {
        if self.full() {
            self.leave_full();
        } else {
            self.enter_full();
        }
    }

    fn is_fullscreen(&self) -> bool {
        self.full()
    }

    fn close(&self) {
        if !self.closing.replace(true) { self.queue.post(HubEvent::Close(self.id)); }
    }

    fn request_quit(&self) {
        self.queue.post(HubEvent::ContinueQuit);
    }

    fn placement(&self) -> Placement {
        let mut wp = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        match self.restore.get() {
            Some((saved, _)) => wp = saved,
            None => unsafe {
                let _ = GetWindowPlacement(self.hwnd(), &mut wp);
            },
        }
        let r = wp.rcNormalPosition;
        Placement { x: r.left, y: r.top, width: r.right - r.left, height: r.bottom - r.top, maximized: wp.showCmd == SW_SHOWMAXIMIZED.0 as u32 }
    }

    const USES_PRIMARY_SELECTION: bool = false;

    fn set_primary_selection(&self, _: &str) {}

    fn primary_selection_text(&self, _: PasteTarget) -> Option<String> { None }

    fn set_clipboard_failure(&self, failure: aster_platform::ClipboardFailure) {
        self.clipboard.borrow_mut().failure = Some(failure);
    }

    fn terminal_clipboard(&self, images: bool, receive: aster_platform::ClipboardReceiver) -> std::io::Result<()> {
        self.clipboard.borrow().read(images, receive)
    }

    fn clipboard_queue(&self) -> Option<aster_core::folders::ClipboardQueue> { Some(self.clipboard.borrow().deferred()) }

    fn set_clipboard_text(&self, text: &str) {
        self.clipboard.borrow().write(text, None);
    }

    fn set_clipboard_html(&self, text: &str, html: &str) {
        self.clipboard.borrow().write(text, Some(html));
    }

    fn set_ime_area(&self, area: Rect) {
        self.ime_area.set(area);
    }

    fn is_dark_mode(&self) -> bool {
        crate::dark_mode()
    }

    fn set_dark(&self, dark: bool) {
        apply_dark(self.hwnd(), dark);
    }

    fn set_timer(&self, ms: u32) {
        unsafe { SetTimer(Some(self.hwnd()), TIMER_ID, ms.max(1), None) };
    }

    fn set_visible(&self, visible: bool) {
        self.frame_visibility(visible);
        let h = self.hwnd();
        unsafe {
            if visible {
                if !IsIconic(h).as_bool() {
                    let _ = ShowWindow(h, SW_SHOW);
                }
                bring_forward(h);
            } else {
                let _ = ShowWindow(h, SW_HIDE);
            }
        }
    }

    fn set_frame(&self, frame: WindowFrame) {
        if self.frame.replace(frame) == frame { return; }
        let style = |old: isize| (old & !((WS_OVERLAPPEDWINDOW.0 | WS_POPUP.0) as isize)) | (frame_style(frame).0 as isize);
        if let Some((placement, old)) = self.restore.take() {
            self.restore.set(Some((placement, style(old))));
            return;
        }
        let hwnd = self.hwnd();
        unsafe {
            let old = GetWindowLongPtrW(hwnd, GWL_STYLE);
            SetWindowLongPtrW(hwnd, GWL_STYLE, style(old));
            let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
        self.request_redraw();
    }

    fn is_visible(&self) -> bool {
        let h = self.hwnd();
        unsafe { IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() }
    }

    fn can_draw(&self) -> bool {
        crate::d3d::capture_path().is_some() || (!self.sync.hidden.get() && !unsafe { IsIconic(self.hwnd()).as_bool() } && self.sync.occluded.borrow().is_none())
    }

    fn is_foreground(&self) -> bool {
        unsafe { GetForegroundWindow() == self.hwnd() }
    }

    fn dock(&self, spec: Option<DockSpec>) {
        self.dock_spec.set(spec);
        self.dock_slide.set(crate::monitors::place_dock(self.hwnd(), spec));
    }

    fn dock_slide(&self) -> Option<DockSlide> {
        self.dock_slide.get().filter(|_| !self.is_fullscreen() && !self.is_maximized() && !unsafe { IsIconic(self.hwnd()).as_bool() })
    }

    fn screen_position(&self) -> Option<(i32, i32)> {
        let mut rect = RECT::default();
        unsafe { GetWindowRect(self.hwnd(), &mut rect).ok()?; }
        Some((rect.left, rect.top))
    }

    fn set_position(&self, x: i32, y: i32) -> bool {
        self.positioning.set(true);
        let moved = unsafe { SetWindowPos(self.hwnd(), None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) }.is_ok();
        self.positioning.set(false);
        moved
    }

    fn set_progress(&self, progress: Option<aster_core::app::Progress>) {
        use aster_core::app::ProgressState;
        use windows::Win32::UI::Shell::{TBPF_ERROR, TBPF_INDETERMINATE, TBPF_NOPROGRESS, TBPF_NORMAL, TBPF_PAUSED};
        let Some(list) = self.taskbar.get_or_init(taskbar) else { return };
        let h = self.hwnd();
        unsafe {
            let Some(p) = progress else {
                let _ = list.SetProgressState(h, TBPF_NOPROGRESS);
                return;
            };
            let state = match p.state {
                ProgressState::Normal => TBPF_NORMAL,
                ProgressState::Error => TBPF_ERROR,
                ProgressState::Paused => TBPF_PAUSED,
                ProgressState::Indeterminate => TBPF_INDETERMINATE,
            };
            let _ = list.SetProgressState(h, state);
            if p.state != ProgressState::Indeterminate {
                let done = if p.state == ProgressState::Error { 100 } else { u64::from(p.percent) };
                let _ = list.SetProgressValue(h, done, 100);
            }
        }
    }

    fn set_global_hotkey(&self, key: Option<(Key, Mods)>, report: Box<dyn FnOnce(bool) + Send>) {
        unsafe {
            let _ = UnregisterHotKey(Some(self.hub), HOTKEY_ID);
            let Some((key, mods)) = key else { return report(true) };
            let Some(vk) = vk_of(key) else { return report(false) };
            let mut m = MOD_NOREPEAT;
            if mods.ctrl {
                m |= MOD_CONTROL;
            }
            if mods.alt {
                m |= MOD_ALT;
            }
            if mods.shift {
                m |= MOD_SHIFT;
            }
            if mods.meta {
                m |= MOD_WIN;
            }
            report(RegisterHotKey(Some(self.hub), HOTKEY_ID, m, vk).is_ok());
        }
    }
}

fn saved_rect(p: Placement) -> RECT {
    let width = p.width.max(1);
    let height = p.height.max(1);
    let left = p.x.min(i32::MAX - width);
    let top = p.y.min(i32::MAX - height);
    RECT { left, top, right: left + width, bottom: top + height }
}

fn fit_rect(r: RECT, area: RECT) -> RECT {
    let w = r.right.saturating_sub(r.left).clamp(0, area.right.saturating_sub(area.left).max(0));
    let h = r.bottom.saturating_sub(r.top).clamp(0, area.bottom.saturating_sub(area.top).max(0));
    let left = r.left.clamp(area.left, area.right - w);
    let top = r.top.clamp(area.top, area.bottom - h);
    RECT { left, top, right: left + w, bottom: top + h }
}

fn within_monitor(r: RECT) -> RECT {
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let monitor = unsafe { MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST) };
    if !unsafe { GetMonitorInfoW(monitor, &mut mi) }.as_bool() {
        return r;
    }
    fit_rect(r, mi.rcWork)
}

fn load_cursor(c: CursorIcon) -> Option<HCURSOR> {
    let id = match c {
        CursorIcon::Hidden => return None,
        CursorIcon::Default => IDC_ARROW,
        CursorIcon::Text => IDC_IBEAM,
        CursorIcon::Hand => IDC_HAND,
        CursorIcon::ResizeHorizontal => IDC_SIZEWE,
        CursorIcon::ResizeVertical => IDC_SIZENS,
    };
    unsafe { LoadCursorW(None, id).ok() }
}

fn cloak(hwnd: HWND, on: bool) {
    let v = BOOL::from(on);
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CLOAK, &v as *const BOOL as _, 4);
    }
}

pub(crate) fn apply_dark(hwnd: HWND, dark: bool) {
    let v = BOOL::from(dark);
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &v as *const BOOL as _, 4);
    }
}

fn system_animations() -> bool {
    let mut enabled = BOOL::default();
    let result = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&mut enabled as *mut BOOL).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default()) };
    result.map_or(true, |_| enabled.as_bool())
}

pub(crate) struct Node<H> {
    window: Win32Window,
    queue: RefCell<VecDeque<Event>>,
    ready: Cell<bool>,
    focused_at: Cell<Option<std::time::Instant>>,
    shared: *const Shared<H>,
}

type Nodes<H> = Rc<Vec<Rc<Node<H>>>>;

struct Shared<H> {
    tray: crate::tray::Tray,
    toasts: OnceCell<mpsc::Sender<crate::notifications::TrackedToast>>,
    new_window: WindowOptions,
    quit_window: Cell<Option<WindowId>>,
    queue: HubQueue,
    events: mpsc::Receiver<HubEvent>,
    dispatching: Cell<bool>,
    handler: RefCell<H>,
    nodes: RefCell<Nodes<H>>,
    dead: RefCell<Vec<Rc<Node<H>>>>,
    woken: Cell<bool>,
    next_id: Cell<WindowId>,
    hinst: HINSTANCE,
    hub: HWND,
    wake: Arc<WakeSignal>,
    blur_host: SharedBlurHost,
    apartment: Option<crate::drop_target::Apartment>,
}

impl<H: WindowHandler<Win32>> Node<H> {
    fn shared(&self) -> &Shared<H> {
        unsafe { &*self.shared }
    }

    fn send(&self, ev: Event) {
        self.queue.borrow_mut().push_back(ev);
        self.shared().flush();
    }

    fn hit_test(&self, x: f32, y: f32) -> HitArea {
        if !self.ready.get() {
            return HitArea::Client;
        }
        self.shared().handler.try_borrow_mut().map_or(HitArea::Client, |mut h| h.hit_test(&self.window, x, y))
    }

    fn redraw_now(&self) {
        let sh = self.shared();
        match sh.handler.try_borrow_mut() {
            Ok(mut h) if self.ready.get() => {
                self.window.redraw.set(false);
                self.window.sync.skipped.set(false);
                h.redraw(&self.window);
                self.window.sync.after_frame(self.window.redraw.get(), std::time::Instant::now());
            }
            _ => self.window.redraw.set(true),
        }
        sh.flush();
    }
}

impl<H: WindowHandler<Win32>> Shared<H> {
    fn new(system: &Win32, new_window: WindowOptions, handler: H) -> Result<Self, PlatformError> {
        let (tx, events) = mpsc::channel();
        let clipboard = crate::clipboard::Clipboard::start(SystemClipboard(system.hub.0 as isize))
            .map_err(|e| PlatformError::new(e.raw_os_error().unwrap_or_default().into(), e.to_string()))?;
        Ok(Self {
            queue: HubQueue { hwnd: system.hub.0 as isize, tx, clipboard, delivery: Arc::default(), wake: system.wake.clone() },
            dispatching: Cell::new(false),
            events,
            tray: crate::tray::Tray::new(system.hub, system.hinst),
            toasts: OnceCell::new(),
            quit_window: Cell::new(None),
            new_window,
            handler: RefCell::new(handler),
            nodes: RefCell::default(),
            dead: RefCell::default(),
            woken: Cell::new(false),
            next_id: Cell::new(1),
            hinst: system.hinst,
            hub: system.hub,
            wake: system.wake.clone(),
            blur_host: Rc::default(),
            apartment: crate::drop_target::Apartment::enter(),
        })
    }

    fn nodes(&self) -> Nodes<H> {
        self.nodes.borrow().clone()
    }

    fn flush(&self) {
        let Ok(mut h) = self.handler.try_borrow_mut() else { return };
        loop {
            let dead = std::mem::take(&mut *self.dead.borrow_mut());
            for n in &dead {
                h.destroyed(&n.window);
            }
            if self.woken.replace(false) {
                let targets = self.wake.targets.take();
                let nodes = self.nodes();
                if nodes.is_empty() && h.background_woken() {
                    self.queue.post(HubEvent::OpenFirst);
                }
                if !nodes.is_empty() { h.before_wake(); }
                targets.dispatch_with(nodes.iter(), |n| n.window.id, |n, full| {
                    if full { h.woken(&n.window); } else { h.effects_ready(&n.window); }
                });
            }
            let mut idle = dead.is_empty();
            for n in self.nodes().iter() {
                loop {
                    let next = n.queue.borrow_mut().pop_front();
                    let Some(ev) = next else { break };
                    idle = false;
                    h.event(&n.window, ev);
                    if self.quit_window.get() == Some(n.window.id) && !n.window.closing.get() && !h.confirming_close(&n.window) {
                        self.quit_window.set(None);
                        h.quitting(false);
                    }
                }
            }
            if idle && !self.woken.get() && self.dead.borrow().is_empty() {
                break;
            }
        }
        let had_icon = self.tray.installed.get();
        self.tray.set_enabled(h.tray_enabled());
        if had_icon && !self.tray.installed.get() && self.nodes.borrow().is_empty() {
            unsafe { PostQuitMessage(0) };
        }
    }

    fn draw_ready(&self) {
        let now = std::time::Instant::now();
        for node in self.nodes().iter() {
            let window = &node.window;
            if node.ready.get() && window.redraw.get() && window.sync.pending(now).is_none() { node.redraw_now(); }
        }
    }

    fn tray_command(&self, command: crate::tray::Command) {
        use crate::tray::Action;
        let recent = recent_window(&self.nodes.borrow());
        match command.resolve(recent) {
            Action::Exit => unsafe { PostQuitMessage(0) },
            Action::Close(n) => {
                n.window.set_visible(true);
                if let Ok(mut handler) = self.handler.try_borrow_mut() {
                    handler.quitting(true);
                }
                self.quit_window.set(Some(n.window.id));
                n.send(Event::CloseRequested);
            }
            Action::Show(n) => n.window.set_visible(true),
            Action::Open => self.queue.post(HubEvent::Open(self.new_window.clone(), None)),
        }
    }

    unsafe fn open_window(&self, opts: WindowOptions, request: Option<aster_platform::OpenId>) {
        if let Err(e) = self.open(opts, request) {
            self.handler.borrow_mut().open_failed(request);
            tracing::error!("cannot open window: {e}");
        }
    }

    unsafe fn open(&self, opts: WindowOptions, request: Option<aster_platform::OpenId>) -> Result<(), PlatformError> {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        let node = Rc::new(Node { window: Win32Window::new(id, self.hub, self.queue.clone(), self.blur_host.clone(), opts.frame), queue: RefCell::default(), ready: Cell::new(false), focused_at: Cell::new(None), shared: self });
        let sys = GetDpiForSystem() as f32 / 96.0;
        let title = wide(&opts.title);
        let hidden = crate::d3d::hidden();
        let (ex, at) = if hidden { (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, -32000) } else { (WS_EX_APPWINDOW, CW_USEDEFAULT) };
        let wanted = std::env::var("ASTER_CAPTURE_SIZE").ok().filter(|_| hidden).and_then(|v| v.split_once(',').and_then(|(w, h)| Some((w.trim().parse::<f32>().ok()?, h.trim().parse::<f32>().ok()?))));
        let (width, height) = wanted.unwrap_or((1000.0, 640.0));
        CREATING.set(Some(Rc::into_raw(node.clone()).cast()));
        let result = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | ex,
            WINDOW_CLASS,
            PCWSTR(title.as_ptr()),
            frame_style(opts.frame),
            at,
            at,
            (width * sys) as i32,
            (height * sys) as i32,
            None,
            None,
            Some(self.hinst),
            None,
        );
        if let Some(ptr) = CREATING.take() {
            drop(Rc::from_raw(ptr.cast::<Node<H>>()));
        }
        let hwnd = result.inspect_err(|_| {
            let hwnd = node.window.hwnd();
            if registered(hwnd) == Some(Rc::as_ptr(&node).cast()) {
                detach::<Node<H>>(hwnd);
            }
        }).map_err(err)?;
        let mut maximized = false;
        let placement = opts.placement.filter(|p| !hidden && p.width > 100 && p.height > 100);
        if let Some(p) = placement {
            let saved = saved_rect(p);
            let room = within_monitor(saved);
            let wp = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, showCmd: SW_HIDE.0 as u32, rcNormalPosition: room, ..Default::default() };
            let _ = SetWindowPlacement(hwnd, &wp);
            maximized = p.maximized;
        }
        node.window.dpi.set(GetDpiForWindow(hwnd));
        apply_dark(hwnd, opts.dark);
        if self.apartment.is_none() || !crate::drop_target::register(hwnd) {
            windows::Win32::UI::Shell::DragAcceptFiles(hwnd, true);
        }
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        update_size(&node.window);
        Rc::make_mut(&mut self.nodes.borrow_mut()).push(node.clone());
        if let Ok(mut h) = self.handler.try_borrow_mut() {
            match h.created_for(&node.window, placement.is_some(), request) {
                aster_core::config::StartState::Normal => {}
                aster_core::config::StartState::Maximized => maximized = true,
                aster_core::config::StartState::FullScreen => {
                    node.window.enter_full();
                    update_size(&node.window);
                }
            }
        }
        node.queue.borrow_mut().push_back(Event::Animations(system_animations()));
        node.ready.set(true);
        self.flush();
        node.redraw_now();
        if hidden {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            if let Ok(keys) = std::env::var("ASTER_CAPTURE_KEYS") {
                let queue = self.queue.clone();
                let id = node.window.id;
                match aster_platform::capture::playback(&keys, move |batch| queue.post(HubEvent::Capture(id, batch))) {
                    Ok(first) => node.queue.borrow_mut().extend(first),
                    Err(error) => tracing::error!("capture input: {error}"),
                }
                self.wake.targets.request(None);
                self.woken.set(true);
            }
        } else if opts.visible {
            cloak(hwnd, true);
            let _ = ShowWindow(hwnd, if maximized { SW_SHOWMAXIMIZED } else { SW_SHOW });
            update_size(&node.window);
            self.flush();
            node.redraw_now();
            cloak(hwnd, false);
        } else {
            node.window.frame_visibility(false);
        }
        Ok(())
    }

    fn destroyed(&self, hwnd: HWND) {
        let mut nodes = self.nodes.borrow_mut();
        let Some(i) = nodes.iter().position(|n| n.window.hwnd() == hwnd) else { return };
        let node = Rc::make_mut(&mut nodes).remove(i);
        let quitting = self.quit_window.get() == Some(node.window.id);
        self.dead.borrow_mut().push(node);
        let last = nodes.is_empty();
        drop(nodes);
        self.flush();
        if last && (quitting || !self.tray.installed.get()) {
            unsafe { PostQuitMessage(0) };
        } else if quitting {
            self.quit_window.set(None);
            self.queue.post(HubEvent::ContinueQuit);
        }
    }
}

fn recent_window<H>(nodes: &[Rc<Node<H>>]) -> Option<Rc<Node<H>>> {
    nodes.iter().max_by_key(|n| (n.focused_at.get(), n.window.id)).cloned()
}

const WINDOW_CLASS: PCWSTR = w!("AsterWindow");
const HUB_CLASS: PCWSTR = w!("AsterHub");

type HubDispatch = unsafe fn(*const (), u32, WPARAM, LPARAM);

thread_local! {
    static TASKBAR_CREATED: u32 = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    static HUB: Cell<Option<(*const (), HubDispatch)>> = const { Cell::new(None) };
    static CREATING: Cell<Option<*const ()>> = const { Cell::new(None) };
    static WINDOWS: RefCell<std::collections::HashMap<isize, *const ()>> = RefCell::default();
}

unsafe extern "system" fn hub_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if !matches!(msg, WM_WAKE | WM_HUB_EVENT | WM_HOTKEY | crate::tray::CALLBACK) && !TASKBAR_CREATED.with(|&id| id != 0 && msg == id) {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    if let Some((ctx, dispatch)) = HUB.get() {
        dispatch(ctx, msg, wp, lp);
    }
    LRESULT(0)
}

unsafe fn hub_dispatch<H: WindowHandler<Win32>>(ctx: *const (), msg: u32, wp: WPARAM, lp: LPARAM) {
    let sh = &*(ctx as *const Shared<H>);
    if msg == WM_WAKE {
        sh.wake.pending.swap(false, Ordering::AcqRel);
        sh.woken.set(true);
        sh.flush();
        return;
    }
    if TASKBAR_CREATED.with(|&id| msg == id) {
        sh.tray.taskbar_created();
        if !sh.tray.installed.get() && sh.nodes.borrow().is_empty() {
            PostQuitMessage(0);
        }
        return;
    }
    if msg == crate::tray::CALLBACK {
        if let Some((window, event)) = sh.tray.balloon_event(wp, lp) {
            sh.queue.post(HubEvent::NotificationEvent(window, event));
        } else if let Some(command) = sh.tray.command(wp, lp) {
            sh.tray_command(command);
        }
        return;
    }
    if msg == WM_HOTKEY {
        if let Some(n) = sh.nodes().first() {
            n.send(Event::GlobalHotkey);
            if n.window.redraw.get() {
                n.redraw_now();
            }
        } else {
            sh.queue.post(HubEvent::OpenFirst);
        }
        return;
    }
    drain_hub(sh);
}

unsafe fn drain_hub<H: WindowHandler<Win32>>(sh: &Shared<H>) {
    if sh.dispatching.get() { return; }
    if sh.handler.try_borrow_mut().is_err() {
        sh.queue.fallback();
        return;
    }
    sh.dispatching.set(true);
    sh.queue.delivery.drain(|| dispatch_one(sh), || {
        if !sh.queue.signal() { sh.queue.fallback(); }
    });
    sh.dispatching.set(false);
}

unsafe fn dispatch_one<H: WindowHandler<Win32>>(sh: &Shared<H>) {
    match sh.events.try_recv() {
        Ok(HubEvent::Close(window)) => {
            if let Some(node) = sh.nodes().iter().find(|node| node.window.id == window) {
                if let Err(error) = DestroyWindow(node.window.hwnd()) {
                    node.window.closing.set(false);
                    tracing::warn!("window close failed: {error}");
                }
            }
        }
        Ok(HubEvent::Accessible(window)) => {
            if let Some(node) = sh.nodes().iter().find(|node| node.window.id == window) {
                if let Some(provider) = node.window.accessibility.get() { provider.notify(); }
            }
        }
        Ok(HubEvent::ContinueQuit) => sh.tray_command(crate::tray::Command::Quit),
        Ok(HubEvent::Open(opts, request)) => sh.open_window(opts, request),
        Ok(HubEvent::OpenFirst) => {
            if sh.nodes.borrow().is_empty() { sh.open_window(sh.new_window.clone(), None); }
        }
        Ok(HubEvent::Capture(window, batch)) => {
            if let Some(n) = sh.nodes().iter().find(|n| n.window.id == window) {
                for ev in batch {
                    n.send(ev);
                }
                if n.window.redraw.get() {
                    n.redraw_now();
                }
            }
        }
        Ok(HubEvent::Balloon(window, notification)) => {
            let Some(window) = sh.handler.borrow_mut().notification_window(window, notification.target, false) else { return };
            if !notification.is_withdrawn() && sh.nodes().iter().any(|n| n.window.id == window) {
                sh.tray.balloon(window, notification);
            }
        }
        Ok(HubEvent::WithdrawBalloon(ticket)) => sh.tray.withdraw(ticket),
        Ok(HubEvent::Toast(toast)) => {
            if sh.toasts.get().is_none() {
                let queue = sh.queue.clone();
                match crate::notifications::track_history(move |window, target| {
                    queue.post(HubEvent::NotificationEvent(window, Event::NotificationEnded(target, NotificationEnd::Forgotten)));
                }) {
                    Ok(history) => { let _ = sh.toasts.set(history); }
                    Err(error) => tracing::debug!("notification history: {error}"),
                }
            }
            if let Some(history) = sh.toasts.get() { let _ = history.send(toast); }
        }
        Ok(HubEvent::NotificationEvent(window, event)) => {
            let Some(window) = sh.handler.borrow_mut().notification_event(window, &event) else { return };
            if let Some(n) = sh.nodes().iter().find(|n| n.window.id == window) {
                n.send(event);
                if n.window.redraw.get() {
                    n.redraw_now();
                }
            }
        }
        Err(_) => {}
    }
}

pub struct Win32 {
    hinst: HINSTANCE,
    hub: HWND,
    wake: Arc<WakeSignal>,
}

impl Drop for Win32 {
    fn drop(&mut self) {
        self.wake.closed.store(true, Ordering::Release);
        unsafe {
            let _ = UnregisterHotKey(Some(self.hub), HOTKEY_ID);
            let _ = DestroyWindow(self.hub);
        }
    }
}

struct WindowClass(HINSTANCE);

impl WindowClass {
    unsafe fn register<H: WindowHandler<Win32>>(instance: HINSTANCE) -> Result<Self, PlatformError> {
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc::<H>),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: LoadIconW(Some(instance), crate::APP_ICON).unwrap_or_default(),
            lpszClassName: WINDOW_CLASS,
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 { return Err(err(windows::core::Error::from_thread())); }
        Ok(Self(instance))
    }
}

impl Drop for WindowClass {
    fn drop(&mut self) {
        unsafe { let _ = UnregisterClassW(WINDOW_CLASS, Some(self.0)); }
    }
}

fn registered(hwnd: HWND) -> Option<*const ()> {
    WINDOWS.with_borrow(|windows| windows.get(&(hwnd.0 as isize)).copied())
}

unsafe fn attach(hwnd: HWND, ptr: *const ()) {
    WINDOWS.with_borrow_mut(|windows| windows.insert(hwnd.0 as isize, ptr));
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
}

unsafe fn retain<T>(hwnd: HWND) -> Option<Rc<T>> {
    let ptr = registered(hwnd)?.cast::<T>();
    if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != ptr as isize { return None; }
    Rc::increment_strong_count(ptr);
    Some(Rc::from_raw(ptr))
}

unsafe fn detach<T>(hwnd: HWND) {
    let ptr = WINDOWS.with_borrow_mut(|windows| windows.remove(&(hwnd.0 as isize)));
    if let Some(ptr) = ptr {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(Rc::from_raw(ptr.cast::<T>()));
    }
}

struct DispatchScope<'a, H>(&'a Shared<H>);

impl<H> Drop for DispatchScope<'_, H> {
    fn drop(&mut self) {
        HUB.set(None);
        unsafe {
            let nodes = self.0.nodes.borrow().clone();
            for node in nodes.iter() {
                let _ = DestroyWindow(node.window.hwnd());
            }
            while let Some(key) = WINDOWS.with_borrow(|windows| windows.keys().next().copied()) {
                detach::<Node<H>>(HWND(key as _));
            }
        }
    }
}

impl WindowSystem for Win32 {
    type Window = Win32Window;
    type Waker = Win32Waker;

    fn new() -> Result<Self, PlatformError> {
        if let Err(error) = crate::shell_link::set_process_id() {
            tracing::warn!("could not set the application ID: {error}");
        }
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let hinst: HINSTANCE = GetModuleHandleW(None).map_err(err)?.into();
            let wc = WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(hub_proc), hInstance: hinst, lpszClassName: HUB_CLASS, ..Default::default() };
            if RegisterClassExW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(err(windows::core::Error::from_thread()));
            }
            let wake = WakeSignal::new()?;
            let hub = CreateWindowExW(WS_EX_TOOLWINDOW, HUB_CLASS, PCWSTR::null(), WS_POPUP, 0, 0, 0, 0, None, None, Some(hinst), None).map_err(err)?;
            Ok(Self { hinst, hub, wake })
        }
    }

    fn waker(&self) -> Win32Waker {
        Win32Waker { hwnd: self.hub.0 as isize, signal: self.wake.clone() }
    }

    fn run<H: WindowHandler<Self>>(self, first: WindowOptions, handler: H) -> Result<(), PlatformError> {
        unsafe {
            let _class = WindowClass::register::<H>(self.hinst)?;
            let shared = Shared::new(&self, WindowOptions { placement: None, visible: true, ..first.clone() }, handler)?;
            let _scope = DispatchScope(&shared);
            HUB.set(Some((&shared as *const Shared<H> as *const (), hub_dispatch::<H> as HubDispatch)));
            shared.open(first, None).and_then(|()| message_loop(&shared))
        }
    }
}

unsafe fn update_size(w: &Win32Window) -> bool {
    let mut rc = RECT::default();
    let _ = GetClientRect(w.hwnd(), &mut rc);
    let size = ((rc.right - rc.left).max(0) as u32, (rc.bottom - rc.top).max(0) as u32);
    let changed = size != w.size.get();
    w.size.set(size);
    changed
}

fn pump_pass(hub: HWND, mut message: impl FnMut(bool) -> Option<MSG>, mut dispatch: impl FnMut(&MSG)) -> bool {
    for index in 0..32 {
        let Some(msg) = message(index == 0) else { break };
        if msg.message == WM_QUIT {
            return false;
        }
        if msg.hwnd == hub && msg.message == WM_HUB_EVENT { break; }
        dispatch(&msg);
    }
    true
}

unsafe fn pump(msg: &mut MSG, hub: HWND) -> bool {
    pump_pass(hub, |timer| {
        (timer && PeekMessageW(msg, None, WM_TIMER, WM_TIMER, PM_REMOVE).as_bool()
            || PeekMessageW(msg, None, 0, 0, PM_REMOVE).as_bool()).then_some(*msg)
    }, |msg| {
        let _ = TranslateMessage(msg);
        DispatchMessageW(msg);
    })
}

fn wait_timeout(limit: u32, deadline: Option<std::time::Instant>, now: std::time::Instant) -> u32 {
    let Some(deadline) = deadline else { return limit };
    let ms = deadline.saturating_duration_since(now).as_nanos().div_ceil(1_000_000);
    ms.min(u128::from(limit)) as u32
}

fn frame_signaled(index: usize, result: usize, active: usize) -> bool {
    result < active && index + 1 == result
}

fn wait_set(handles: &[HANDLE]) -> (&[HANDLE], u32) {
    if handles.len() > 63 { (&handles[..63], 16) } else { (handles, 1000) }
}

#[derive(Default)]
struct FrameWait {
    deferred: Option<std::time::Instant>,
    dirty: Vec<usize>,
    paced: Vec<usize>,
    handles: Vec<HANDLE>,
}

impl FrameWait {
    fn active(&self) -> (&[HANDLE], u32) {
        let (handles, limit) = wait_set(&self.handles);
        (handles, if self.dirty.len() > self.paced.len() { 0 } else { limit })
    }

    fn prepare<H>(&mut self, nodes: &[Rc<Node<H>>], wake: HANDLE) {
        let now = std::time::Instant::now();
        self.deferred = None;
        self.dirty.clear();
        self.paced.clear();
        self.handles.clear();
        for (index, node) in nodes.iter().enumerate() {
            if !node.window.redraw.get() { continue; }
            if let Some(at) = node.window.sync.pending(now) {
                self.deferred = Some(self.deferred.map_or(at, |old| old.min(at)));
                continue;
            }
            self.dirty.push(index);
            let handle = node.window.sync.waitable.get();
            if handle.is_invalid() || node.window.sync.waited.get() { continue; }
            if self.handles.is_empty() { self.handles.push(wake); }
            self.paced.push(index);
            self.handles.push(handle);
        }
    }
}

unsafe fn message_loop<H: WindowHandler<Win32>>(sh: &Shared<H>) -> Result<(), PlatformError> {
    let mut msg = MSG::default();
    let mut frames = FrameWait::default();
    loop {
        if !pump(&mut msg, sh.hub) && sh.nodes().is_empty() {
            return Ok(());
        }
        drain_hub(sh);
        let deadline = sh.handler.borrow_mut().before_wait(std::time::Instant::now());
        let nodes = sh.nodes();
        frames.prepare(&nodes, sh.wake.handle());
        let deadline = deadline.into_iter().chain(frames.deferred).min();
        if frames.dirty.is_empty() {
            let result = MsgWaitForMultipleObjectsEx(Some(&[sh.wake.handle()]), wait_timeout(u32::MAX, deadline, std::time::Instant::now()), QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            if result == WAIT_FAILED { return Err(err(windows::core::Error::from_thread())); }
            if result == WAIT_OBJECT_0 {
                sh.woken.set(true);
                sh.flush();
            }
            continue;
        }
        if !frames.paced.is_empty() {
            let (active, timeout) = frames.active();
            let r = MsgWaitForMultipleObjectsEx(Some(active), wait_timeout(timeout, deadline, std::time::Instant::now()), QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            if r == WAIT_FAILED { return Err(err(windows::core::Error::from_thread())); }
            let k = r.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
            if k == 0 {
                sh.woken.set(true);
                sh.flush();
            }
            for (i, &index) in frames.paced.iter().enumerate() {
                if frame_signaled(i, k, active.len()) || WaitForSingleObjectEx(frames.handles[i + 1], 0, false) == WAIT_OBJECT_0 {
                    nodes[index].window.sync.waited.set(true);
                }
            }
        }
        for &index in &frames.dirty {
            let n = &nodes[index];
            let s = &n.window.sync;
            if n.ready.get() && n.window.redraw.get() && (s.waited.get() || s.waitable.get().is_invalid()) {
                n.redraw_now();
            }
        }
    }
}

fn frame_thickness(dpi: u32) -> i32 {
    unsafe { GetSystemMetricsForDpi(SM_CXFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) }
}

fn lparam_point(lp: LPARAM) -> POINT {
    POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 }
}

fn mods() -> Mods {
    let down = |vk: VIRTUAL_KEY| unsafe { GetKeyState(vk.0 as i32) } < 0;
    Mods { ctrl: down(VK_CONTROL), shift: down(VK_SHIFT), alt: down(VK_MENU), meta: down(VK_LWIN) || down(VK_RWIN) }
}

pub(crate) fn vk_of(key: Key) -> Option<u32> {
    let vk = match key {
        Key::Up => VK_UP,
        Key::Down => VK_DOWN,
        Key::Left => VK_LEFT,
        Key::Right => VK_RIGHT,
        Key::PageUp => VK_PRIOR,
        Key::PageDown => VK_NEXT,
        Key::Home => VK_HOME,
        Key::End => VK_END,
        Key::Enter => VK_RETURN,
        Key::Escape => VK_ESCAPE,
        Key::Backspace => VK_BACK,
        Key::Delete => VK_DELETE,
        Key::Insert => VK_INSERT,
        Key::Tab => VK_TAB,
        Key::Space => VK_SPACE,
        Key::F(n) if (1..=24).contains(&n) => VIRTUAL_KEY(VK_F1.0 + n as u16 - 1),
        Key::Char('`') => VK_OEM_3,
        Key::Char(';') => VK_OEM_1,
        Key::Char('/') => VK_OEM_2,
        Key::Char('[') => VK_OEM_4,
        Key::Char('\\') => VK_OEM_5,
        Key::Char(']') => VK_OEM_6,
        Key::Char('\'') => VK_OEM_7,
        Key::Char(',') => VK_OEM_COMMA,
        Key::Char('.') => VK_OEM_PERIOD,
        Key::Char('=') => VK_OEM_PLUS,
        Key::Char('-') => VK_OEM_MINUS,
        Key::Char(c) if c.is_ascii_uppercase() || c.is_ascii_digit() => VIRTUAL_KEY(c as u16),
        _ => return None,
    };
    Some(vk.0 as u32)
}

fn map_key(vk: u16) -> Key {
    let vk = VIRTUAL_KEY(vk);
    match vk {
        VK_UP => Key::Up,
        VK_DOWN => Key::Down,
        VK_LEFT => Key::Left,
        VK_RIGHT => Key::Right,
        VK_PRIOR => Key::PageUp,
        VK_NEXT => Key::PageDown,
        VK_HOME => Key::Home,
        VK_END => Key::End,
        VK_RETURN => Key::Enter,
        VK_ESCAPE => Key::Escape,
        VK_BACK => Key::Backspace,
        VK_DELETE => Key::Delete,
        VK_INSERT => Key::Insert,
        VK_TAB => Key::Tab,
        VK_CONTROL | VK_LCONTROL | VK_RCONTROL => Key::Control,
        VK_SHIFT | VK_LSHIFT | VK_RSHIFT => Key::Shift,
        VK_MENU | VK_LMENU | VK_RMENU => Key::Alt,
        VK_LWIN | VK_RWIN => Key::Meta,
        VK_SPACE => Key::Space,
        VK_APPS => Key::Apps,
        VK_OEM_1 => Key::Char(';'),
        VK_OEM_2 => Key::Char('/'),
        VK_OEM_3 => Key::Char('`'),
        VK_OEM_4 => Key::Char('['),
        VK_OEM_5 => Key::Char('\\'),
        VK_OEM_6 => Key::Char(']'),
        VK_OEM_7 => Key::Char('\''),
        VK_OEM_COMMA => Key::Char(','),
        VK_OEM_PERIOD => Key::Char('.'),
        VK_OEM_PLUS => Key::Char('='),
        VK_OEM_MINUS => Key::Char('-'),
        VK_ADD => Key::NumPlus,
        VK_SUBTRACT => Key::NumMinus,
        VK_MULTIPLY => Key::NumStar,
        VK_DIVIDE => Key::NumSlash,
        _ if (VK_F1.0..=VK_F24.0).contains(&vk.0) => Key::F((vk.0 - VK_F1.0 + 1) as u8),
        _ if (VK_NUMPAD0.0..=VK_NUMPAD9.0).contains(&vk.0) => Key::Char((b'0' + (vk.0 - VK_NUMPAD0.0) as u8) as char),
        _ if (b'A' as u16..=b'Z' as u16).contains(&vk.0) || (b'0' as u16..=b'9' as u16).contains(&vk.0) => Key::Char(vk.0 as u8 as char),
        _ => Key::Other,
    }
}

fn preedit_from_utf16(units: &[u16], cursor: i32) -> Preedit {
    let text = String::from_utf16_lossy(units);
    let cursor = usize::try_from(cursor).ok().filter(|&c| c <= units.len()).map(|c| String::from_utf16_lossy(&units[..c]).len());
    Preedit::new(text, cursor)
}

struct ImeContext(HWND, HIMC);

impl ImeContext {
    fn acquire(hwnd: HWND) -> Option<Self> {
        let handle = unsafe { ImmGetContext(hwnd) };
        if handle.is_invalid() { return None; }
        Some(Self(hwnd, handle))
    }
}

impl Drop for ImeContext {
    fn drop(&mut self) {
        unsafe { let _ = ImmReleaseContext(self.0, self.1); }
    }
}

unsafe fn composition(hwnd: HWND) -> Preedit {
    let Some(context) = ImeContext::acquire(hwnd) else { return Preedit::default() };
    let himc = context.1;
    let bytes = ImmGetCompositionStringW(himc, GCS_COMPSTR, None, 0);
    let mut units = vec![0u16; usize::try_from(bytes).unwrap_or(0) / 2];
    let got = if units.is_empty() { 0 } else { ImmGetCompositionStringW(himc, GCS_COMPSTR, Some(units.as_mut_ptr() as _), (units.len() * 2) as u32) };
    units.truncate(usize::try_from(got).unwrap_or(0) / 2);
    let cursor = ImmGetCompositionStringW(himc, GCS_CURSORPOS, None, 0);
    preedit_from_utf16(&units, cursor)
}

fn is_caption_button(wp: WPARAM) -> bool {
    matches!(wp.0 as u32, HTMINBUTTON | HTMAXBUTTON | HTCLOSE)
}

unsafe extern "system" fn wndproc<H: WindowHandler<Win32>>(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        if registered(hwnd).is_some() { return LRESULT(0); }
        let Some(ptr) = CREATING.take() else { return LRESULT(0) };
        (*ptr.cast::<Node<H>>()).window.hwnd.set(hwnd);
        attach(hwnd, ptr);
        if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != ptr as isize {
            detach::<Node<H>>(hwnd);
            return LRESULT(0);
        }
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    if msg == WM_NCDESTROY {
        detach::<Node<H>>(hwnd);
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let Some(node) = retain::<Node<H>>(hwnd) else {
        return DefWindowProcW(hwnd, msg, wp, lp);
    };
    if msg == WM_DESTROY {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    }
    match handle(&node, hwnd, msg, wp, lp) {
        Some(r) => r,
        None => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn utf16_char(w: &Win32Window, u: u16) -> Option<char> {
    if (0xD800..0xDC00).contains(&u) {
        w.high_surrogate.set(u);
        None
    } else if (0xDC00..0xE000).contains(&u) {
        let hi = w.high_surrogate.replace(0);
        if hi == 0 { return None; }
        char::decode_utf16([hi, u]).next().and_then(Result::ok)
    } else {
        w.high_surrogate.set(0);
        char::from_u32(u as u32)
    }
}

unsafe fn handle<H: WindowHandler<Win32>>(s: &Node<H>, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let w = &s.window;
    if w.frame.get() == WindowFrame::System && !w.full() && matches!(msg, WM_NCCALCSIZE | WM_NCHITTEST | WM_NCMOUSEMOVE | WM_NCMOUSELEAVE | WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK | WM_NCLBUTTONUP | WM_NCMBUTTONDOWN | WM_NCMBUTTONDBLCLK | WM_NCMBUTTONUP) { return None; }
    let client_xy = || {
        let p = lparam_point(lp);
        (p.x as f32, p.y as f32)
    };
    let screen_xy = || {
        let mut p = lparam_point(lp);
        let _ = ScreenToClient(hwnd, &mut p);
        (p.x as f32, p.y as f32)
    };
    match msg {
        WM_GETOBJECT if lp.0 as i32 == windows::Win32::UI::Accessibility::UiaRootObjectId && s.ready.get() => {
            let first = w.accessibility.get().is_none();
            let provider = w.accessibility.get_or_init(|| Rc::new(accessibility::Accessibility::new(hwnd))).clone();
            if first {
                s.send(Event::AccessibilityRefresh);
            }
            Some(provider.raw(hwnd, wp, lp))
        }
        accessibility::MESSAGE => {
            if let Some(provider) = w.accessibility.get() {
                for action in provider.drain_actions() {
                    if matches!(action, aster_core::accessibility::Action::Focus(_)) && GetFocus() != hwnd {
                        w.activate();
                    }
                    s.send(Event::Accessibility(action));
                }
                provider.notify();
            }
            Some(LRESULT(0))
        }
        WM_NCCALCSIZE if wp.0 != 0 => {
            if lp.0 == 0 { return Some(LRESULT(0)); }
            let p = lp.0 as *mut NCCALCSIZE_PARAMS;
            let top = (*p).rgrc[0].top;
            let r = DefWindowProcW(hwnd, msg, wp, lp);
            let inset = if IsZoomed(hwnd).as_bool() && !w.full() { frame_thickness(w.dpi.get()) } else { 0 };
            (*p).rgrc[0].top = top.saturating_add(inset);
            Some(r)
        }
        WM_NCHITTEST => {
            let def = DefWindowProcW(hwnd, msg, wp, lp);
            if def.0 as u32 != HTCLIENT {
                return Some(def);
            }
            let (x, y) = screen_xy();
            if !IsZoomed(hwnd).as_bool() && !w.full() && y < frame_thickness(w.dpi.get()) as f32 / 2.0 {
                return Some(LRESULT(HTTOP as isize));
            }
            let ht = match s.hit_test(x, y) {
                HitArea::Client => HTCLIENT,
                HitArea::Caption => HTCAPTION,
                HitArea::Minimize => HTMINBUTTON,
                HitArea::Maximize => HTMAXBUTTON,
                HitArea::Close => HTCLOSE,
            };
            Some(LRESULT(ht as isize))
        }
        WM_NCMOUSEMOVE => {
            if !w.nc_tracking.get() {
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE | TME_NONCLIENT, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
                w.nc_tracking.set(true);
            }
            let (x, y) = screen_xy();
            s.send(Event::MouseMove { x, y });
            None
        }
        WM_NCMOUSELEAVE => {
            w.nc_tracking.set(false);
            s.send(Event::MouseLeave);
            None
        }
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if is_caption_button(wp) => {
            let (x, y) = screen_xy();
            s.send(Event::MouseDown { x, y, button: MouseButton::Left, clicks: 1 });
            Some(LRESULT(0))
        }
        WM_NCLBUTTONUP if is_caption_button(wp) => {
            let (x, y) = screen_xy();
            s.send(Event::MouseUp { x, y, button: MouseButton::Left });
            Some(LRESULT(0))
        }
        WM_NCMBUTTONDOWN | WM_NCMBUTTONDBLCLK if wp.0 as u32 == HTCAPTION => {
            let (x, y) = screen_xy();
            s.send(Event::MouseDown { x, y, button: MouseButton::Middle, clicks: 1 });
            Some(LRESULT(0))
        }
        WM_NCMBUTTONUP if wp.0 as u32 == HTCAPTION => {
            let (x, y) = screen_xy();
            s.send(Event::MouseUp { x, y, button: MouseButton::Middle });
            Some(LRESULT(0))
        }
        WM_MOUSEMOVE => {
            if !w.tracking.get() {
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
                w.tracking.set(true);
            }
            let (x, y) = client_xy();
            s.send(Event::MouseMove { x, y });
            Some(LRESULT(0))
        }
        WM_MOUSELEAVE => {
            w.tracking.set(false);
            s.send(Event::MouseLeave);
            Some(LRESULT(0))
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONDBLCLK | WM_MBUTTONDOWN | WM_MBUTTONDBLCLK | WM_XBUTTONDOWN | WM_XBUTTONDBLCLK => {
            let button = match msg {
                WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => MouseButton::Left,
                WM_RBUTTONDOWN | WM_RBUTTONDBLCLK => MouseButton::Right,
                WM_MBUTTONDOWN | WM_MBUTTONDBLCLK => MouseButton::Middle,
                _ if (wp.0 >> 16) & 0xFFFF == XBUTTON1 as usize => MouseButton::Back,
                _ => MouseButton::Forward,
            };
            let clicks = if matches!(msg, WM_LBUTTONDBLCLK | WM_RBUTTONDBLCLK | WM_MBUTTONDBLCLK | WM_XBUTTONDBLCLK) { 2 } else { 1 };
            SetCapture(hwnd);
            let (x, y) = client_xy();
            s.send(Event::Modifiers(mods()));
            s.send(Event::MouseDown { x, y, button, clicks });
            Some(LRESULT(if matches!(msg, WM_XBUTTONDOWN | WM_XBUTTONDBLCLK) { 1 } else { 0 }))
        }
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_XBUTTONUP => {
            let button = match msg {
                WM_LBUTTONUP => MouseButton::Left,
                WM_RBUTTONUP => MouseButton::Right,
                WM_MBUTTONUP => MouseButton::Middle,
                _ if (wp.0 >> 16) & 0xFFFF == XBUTTON1 as usize => MouseButton::Back,
                _ => MouseButton::Forward,
            };
            const ANY: usize = 0x0001 | 0x0002 | 0x0010 | 0x0020 | 0x0040;
            if wp.0 & ANY == 0 {
                let _ = ReleaseCapture();
            }
            let (x, y) = client_xy();
            s.send(Event::MouseUp { x, y, button });
            Some(LRESULT(if msg == WM_XBUTTONUP { 1 } else { 0 }))
        }
        crate::drop_target::WM_DROP_EVENT => {
            if let Some(event) = crate::drop_target::take_event(hwnd, lp) {
                s.send(event);
            }
            Some(LRESULT(0))
        }
        WM_DROPFILES => {
            use windows::Win32::UI::Shell::{DragFinish, HDROP};
            let drop = HDROP(wp.0 as _);
            let paths = crate::drop_target::paths_from_drop(drop);
            DragFinish(drop);
            if !paths.is_empty() {
                s.send(Event::DroppedFiles(paths));
            }
            Some(LRESULT(0))
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as f32 / WHEEL_DELTA as f32;
            let (x, y) = screen_xy();
            s.send(Event::MouseMove { x, y });
            s.send(Event::Modifiers(mods()));
            s.send(if msg == WM_MOUSEWHEEL { Event::Wheel { dx: 0.0, dy: delta } } else { Event::Wheel { dx: delta, dy: 0.0 } });
            Some(LRESULT(0))
        }
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => {
            let vk = wp.0 as u16;
            let sys = matches!(msg, WM_SYSKEYDOWN | WM_SYSKEYUP);
            if sys && vk == VK_F4.0 {
                return None;
            }
            let pressed = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
            let key = map_key(vk);
            let held = mods();
            if key.is_modifier() {
                s.send(Event::Modifiers(held));
            }
            s.send(Event::NativeKey { key, mods: held, pressed, details: crate::keyboard::details(vk, lp.0, pressed) });
            Some(LRESULT(0))
        }
        WM_CHAR => {
            if let Some(c) = utf16_char(w, wp.0 as u16) {
                s.send(Event::Char(c));
            }
            Some(LRESULT(0))
        }
        WM_SYSCHAR => {
            if let Some(c) = utf16_char(w, wp.0 as u16) {
                s.send(Event::AltChar(c));
            }
            Some(LRESULT(0))
        }
        WM_DISPLAYCHANGE => {
            if w.full() {
                w.keep_full();
            } else if let Some(spec) = w.dock_spec.get() {
                w.dock(Some(spec));
            } else if crate::d3d::capture_path().is_none() {
                crate::monitors::recover_normal_window(w.hwnd());
            }
            None
        }
        WM_SHOWWINDOW => {
            if s.ready.get() || wp.0 != 0 { w.frame_visibility(wp.0 != 0); }
            None
        }
        WM_SIZE => {
            w.sync.exposed.set(true);
            if wp.0 as u32 == SIZE_MINIMIZED {
                w.minimized.set(true);
                w.sync.stop_probe(hwnd);
            } else {
                if w.minimized.replace(false) && w.full() { w.keep_full(); }
                if update_size(w) {
                    let (width, height) = w.size.get();
                    s.send(Event::Resized { width, height });
                }
                s.redraw_now();
            }
            Some(LRESULT(0))
        }
        WM_DPICHANGED => {
            if lp.0 == 0 { return Some(LRESULT(0)); }
            let dpi = ((wp.0 >> 16) & 0xFFFF) as u32;
            w.dpi.set(dpi);
            s.send(Event::ScaleChanged(dpi as f32 / 96.0));
            if w.full() {
                w.keep_full();
            } else if !w.positioning.get() && !IsZoomed(hwnd).as_bool() {
                let r = within_monitor(*(lp.0 as *const RECT));
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            Some(LRESULT(0))
        }
        WM_GETMINMAXINFO => {
            if lp.0 == 0 { return Some(LRESULT(0)); }
            let mmi = &mut *(lp.0 as *mut MINMAXINFO);
            let sc = w.dpi.get() as f32 / 96.0;
            mmi.ptMinTrackSize = POINT { x: (360.0 * sc) as i32, y: (200.0 * sc) as i32 };
            Some(LRESULT(0))
        }
        WM_PAINT => {
            w.sync.exposed.set(true);
            let _ = ValidateRect(Some(hwnd), None);
            s.redraw_now();
            Some(LRESULT(0))
        }
        WM_ENTERSIZEMOVE => {
            SetTimer(Some(hwnd), MOVE_TIMER, 16, None);
            None
        }
        WM_EXITSIZEMOVE => {
            let _ = KillTimer(Some(hwnd), MOVE_TIMER);
            None
        }
        WM_ENTERIDLE => {
            if w.redraw.get() {
                s.redraw_now();
            }
            None
        }
        WM_ERASEBKGND => Some(LRESULT(1)),
        WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
            SetCursor(load_cursor(w.cursor.get()));
            Some(LRESULT(1))
        }
        WM_SETFOCUS | WM_KILLFOCUS => {
            w.high_surrogate.set(0);
            if msg == WM_SETFOCUS {
                s.focused_at.set(Some(std::time::Instant::now()));
            }
            s.send(Event::Focus(msg == WM_SETFOCUS));
            None
        }
        WM_SETTINGCHANGE => {
            s.send(Event::Animations(system_animations()));
            if lp.0 != 0 && PCWSTR(lp.0 as *const u16).to_string().is_ok_and(|v| v == "ImmersiveColorSet") {
                s.send(Event::ThemeChanged { dark: crate::dark_mode() });
            }
            None
        }
        WM_IME_SETCONTEXT => Some(DefWindowProcW(hwnd, msg, wp, LPARAM(lp.0 & !(ISC_SHOWUICOMPOSITIONWINDOW as isize)))),
        WM_IME_STARTCOMPOSITION => {
            let a = w.ime_area.get();
            let Some(context) = ImeContext::acquire(hwnd) else { return Some(LRESULT(0)) };
            let himc = context.1;
            let cf = COMPOSITIONFORM { dwStyle: CFS_POINT, ptCurrentPos: POINT { x: a.x as i32, y: a.y as i32 }, ..Default::default() };
            let _ = ImmSetCompositionWindow(himc, &cf);
            let area = RECT { left: a.x as i32, top: a.y as i32, right: a.right() as i32, bottom: a.bottom() as i32 };
            let cand = CANDIDATEFORM { dwIndex: 0, dwStyle: CFS_EXCLUDE, ptCurrentPos: POINT { x: a.x as i32, y: a.bottom() as i32 }, rcArea: area };
            let _ = ImmSetCandidateWindow(himc, &cand);
            Some(LRESULT(0))
        }
        WM_IME_COMPOSITION => {
            let flags = IME_COMPOSITION_STRING(lp.0 as u32);
            let committed = (flags.0 & GCS_RESULTSTR.0) != 0;
            let r = if committed { DefWindowProcW(hwnd, msg, wp, lp) } else { LRESULT(0) };
            let preedit = if (flags.0 & GCS_COMPSTR.0) != 0 { composition(hwnd) } else { Preedit::default() };
            if committed || (flags.0 & GCS_COMPSTR.0) != 0 {
                s.send(Event::Preedit(preedit));
            }
            Some(r)
        }
        WM_IME_ENDCOMPOSITION => {
            s.send(Event::Preedit(Preedit::default()));
            Some(LRESULT(0))
        }
        WM_CLOSE => {
            s.send(Event::CloseRequested);
            Some(LRESULT(0))
        }
        WM_ENDSESSION => {
            if wp.0 != 0 {
                s.send(Event::SessionEnding);
                let saving = s.shared().handler.try_borrow_mut().ok().and_then(|mut handler| handler.take_session_save());
                if saving.is_some_and(|saved| saved.recv_timeout(SESSION_SAVE_LIMIT) == Err(std::sync::mpsc::RecvTimeoutError::Timeout)) {
                    tracing::warn!("the session was not saved before the system ended it");
                }
                let _ = DestroyWindow(hwnd);
            }
            Some(LRESULT(0))
        }
        WM_DESTROY => {
            s.ready.set(false);
            let _ = KillTimer(Some(hwnd), MOVE_TIMER);
            crate::drop_target::revoke(hwnd);
            if let Some(provider) = w.accessibility.get() {
                provider.disconnect(hwnd);
            }
            s.shared().destroyed(hwnd);
            Some(LRESULT(0))
        }
        WM_TIMER if wp.0 == OCCLUSION_TIMER => {
            if !w.is_visible() { w.sync.stop_probe(hwnd); }
            else if w.sync.probe(hwnd) { s.redraw_now(); }
            Some(LRESULT(0))
        }
        WM_TIMER if wp.0 == MOVE_TIMER => {
            s.shared().draw_ready();
            Some(LRESULT(0))
        }
        WM_TIMER if wp.0 == TIMER_ID => {
            let _ = KillTimer(Some(hwnd), TIMER_ID);
            s.send(Event::Timer);
            Some(LRESULT(0))
        }
        _ => None,
    }
}

fn taskbar() -> Option<windows::Win32::UI::Shell::ITaskbarList3> {
    unsafe {
        let list: windows::Win32::UI::Shell::ITaskbarList3 = windows_core::create_instance(&windows::Win32::UI::Shell::TaskbarList).ok()?;
        list.HrInit().ok()?;
        Some(list)
    }
}

#[cfg(test)]
pub(crate) use tests::with_test_window;

#[cfg(test)]
#[path = "../test/window.rs"]
mod tests;
