use std::io;
use aster_platform::open_queue::{Completion, Queue};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

fn initialize() -> io::Result<crate::shell_link::Apartment> {
    crate::shell_link::Apartment::enter().map_err(io::Error::other)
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
    static WORKER: Queue<crate::shell_link::Apartment> = Queue::new(initialize, execute);
    WORKER.submit(target, done);
}

#[cfg(test)]
#[path = "../test/open.rs"]
mod tests;
