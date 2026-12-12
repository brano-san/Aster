use std::io;
use std::sync::{OnceLock, mpsc::{sync_channel, SyncSender}};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

fn start(mut open: impl FnMut(&str) + Send + 'static) -> io::Result<SyncSender<String>> {
    let (tx, rx) = sync_channel::<String>(64);
    std::thread::Builder::new().name("aster-open".into()).spawn(move || {
        let _apartment = match crate::shell_link::Apartment::enter() {
            Ok(apartment) => apartment,
            Err(error) => {
                tracing::warn!("cannot initialize resource opener: {error}");
                return;
            }
        };
        for target in rx { open(&target); }
    })?;
    Ok(tx)
}

fn execute(target: &str) {
    let path = HSTRING::from(target);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpVerb: w!("open"),
        lpFile: PCWSTR(path.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    if let Err(error) = unsafe { ShellExecuteExW(&mut info) } {
        tracing::warn!("cannot open resource: {error}");
    }
}

pub(super) fn enqueue(target: &str) {
    static WORKER: OnceLock<io::Result<SyncSender<String>>> = OnceLock::new();
    if target.contains('\0') || target.is_empty() { return; }
    match WORKER.get_or_init(|| start(execute)) {
        Ok(sender) => {
            if sender.try_send(target.to_owned()).is_err() { tracing::warn!("resource opener busy or unavailable"); }
        }
        Err(error) => tracing::warn!("cannot start resource opener: {error}"),
    }
}

#[cfg(test)]
#[path = "../test/open.rs"]
mod tests;
