use std::os::windows::ffi::OsStrExt;
use windows::core::{s, HRESULT, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HMODULE};
use windows_core::Owned;
use windows::Win32::System::Console::{ClosePseudoConsole, CreatePseudoConsole, ResizePseudoConsole, COORD, HPCON};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_APPLICATION_DIR};

type Create = unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> HRESULT;
type Resize = unsafe extern "system" fn(HPCON, COORD) -> HRESULT;
type Close = unsafe extern "system" fn(HPCON);

struct Library(Owned<HMODULE>);

unsafe impl Send for Library {}

struct Functions {
    _library: Library,
    create: Create,
    resize: Resize,
    close: Close,
}

impl Functions {
    fn load() -> Option<Self> {
        let exe = std::env::current_exe().ok()?;
        let directory = exe.parent()?;
        let path = directory.join("conpty.dll");
        if !path.is_file() || !directory.join("OpenConsole.exe").is_file() { return None; }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        unsafe {
            let library = Library(Owned::new(LoadLibraryExW(PCWSTR(wide.as_ptr()), None, LOAD_LIBRARY_SEARCH_APPLICATION_DIR).ok()?));
            let create = GetProcAddress(*library.0, s!("ConptyCreatePseudoConsole"))?;
            let resize = GetProcAddress(*library.0, s!("ConptyResizePseudoConsole"))?;
            let close = GetProcAddress(*library.0, s!("ConptyClosePseudoConsole"))?;
            Some(Self {
                _library: library,
                create: std::mem::transmute::<unsafe extern "system" fn() -> isize, Create>(create),
                resize: std::mem::transmute::<unsafe extern "system" fn() -> isize, Resize>(resize),
                close: std::mem::transmute::<unsafe extern "system" fn() -> isize, Close>(close),
            })
        }
    }
}

fn choose<T>(enabled: bool, load: impl FnOnce() -> Option<T>, create: impl FnOnce(&T) -> Option<HPCON>) -> Option<(T, HPCON)> {
    let functions = enabled.then(load).flatten()?;
    let handle = create(&functions)?;
    Some((functions, handle))
}

pub(crate) struct LiveConsole {
    functions: Option<Functions>,
    handle: HPCON,
}

impl LiveConsole {
    pub fn create(enabled: bool, size: COORD, input: HANDLE, output: HANDLE, flags: u32) -> windows::core::Result<Self> {
        let bundled = choose(enabled, Functions::load, |f| {
            let mut handle = HPCON::default();
            unsafe { (f.create)(size, input, output, flags, &mut handle) }.ok().ok()?;
            Some(handle)
        });
        if let Some((functions, handle)) = bundled { return Ok(Self { functions: Some(functions), handle }); }
        let handle = unsafe { CreatePseudoConsole(size, input, output, flags)? };
        Ok(Self { functions: None, handle })
    }

    pub fn bundled(&self) -> bool { self.functions.is_some() }

    pub fn handle(&self) -> HPCON { self.handle }

    pub fn resize(&self, size: COORD) {
        let handle = self.handle;
        unsafe {
            if let Some(f) = &self.functions { let _ = (f.resize)(handle, size); }
            else { let _ = ResizePseudoConsole(handle, size); }
        }
    }
}

impl Drop for LiveConsole {
    fn drop(&mut self) {
        let handle = self.handle;
        unsafe {
            if let Some(f) = &self.functions { (f.close)(handle); }
            else { ClosePseudoConsole(handle); }
        }
    }
}

#[cfg(test)]
#[path = "../test/console_api.rs"]
mod tests;
