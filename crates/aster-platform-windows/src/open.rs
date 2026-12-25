use std::io;
use aster_platform::open_queue::{Completion, Queue};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::UI::Shell::{AssocIsDangerous, ShellExecuteExW, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

fn initialize() -> io::Result<windows_core::StaApartment> {
    windows_core::init_sta().map_err(io::Error::other)
}

fn execute(target: &str) -> io::Result<()> {
    let path = HSTRING::from(target);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpVerb: w!("open"),
        lpFile: PCWSTR(path.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.map_err(io::Error::other)
}

pub(super) fn enqueue(target: &str, done: Completion) {
    static WORKER: Queue<windows_core::StaApartment> = Queue::new(initialize, execute);
    WORKER.submit(target, done);
}

pub(super) fn executable_type(path: &std::path::Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let Some(extension) = name.rfind('.').map(|at| &name[at..]) else { return false };
    let listed = |list: &str| list.split(';').any(|item| item.trim().eq_ignore_ascii_case(extension));
    listed(".py;.pyw;.pyz;.pyzw;.jar;.jnlp") || std::env::var("PATHEXT").is_ok_and(|list| listed(&list))
        || unsafe { AssocIsDangerous(&HSTRING::from(extension)) }.as_bool()
}

#[cfg(test)]
#[path = "../test/open.rs"]
mod tests;
