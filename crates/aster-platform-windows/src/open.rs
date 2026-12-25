use std::io;
use aster_platform::open_queue::{Completion, Queue};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::UI::Shell::{AssocIsDangerous, AssocQueryStringW, ShellExecuteExW, ASSOCF_INIT_IGNOREUNKNOWN, ASSOCSTR_PROGID, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW};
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

const SCRIPTS: &str = ".py;.pyw;.pyc;.pyo;.pyz;.pyzw;.sh;.bash;.zsh;.fish;.ksh;.csh;.rb;.rbw;.pl;.php;.phar;.tcl;.tk;.lua;.ahk;.ah2;.au3;.r;.rscript;.jl;.groovy;.gvy;.csx;.fsx;.fsscript;.ps1xml;.psm1";
const PROGRAMS: &str = ".jar;.jnlp;.application;.diagcab;.xll;.appx;.appxbundle;.msix;.msixbundle;.appinstaller;.rdp;.wsb;.diagcfg;.diagpkg";

fn extension(path: &std::path::Path) -> Option<String> {
    let name = path.file_name()?.to_string_lossy();
    name.rfind('.').map(|at| name[at..].to_owned())
}

pub(super) fn executable_type(path: &std::path::Path) -> bool {
    let Some(extension) = extension(path) else { return false };
    let listed = |list: &str| list.split(';').any(|item| item.trim().eq_ignore_ascii_case(&extension));
    listed(SCRIPTS) || listed(PROGRAMS) || std::env::var("PATHEXT").is_ok_and(|list| listed(&list))
        || unsafe { AssocIsDangerous(&HSTRING::from(extension.as_str())) }.as_bool()
}

pub(super) fn has_association(path: &std::path::Path) -> bool {
    let mut length = 0;
    extension(path).is_some_and(|extension| unsafe {
        AssocQueryStringW(ASSOCF_INIT_IGNOREUNKNOWN, ASSOCSTR_PROGID, &HSTRING::from(extension), PCWSTR::null(), None, &mut length)
    }.is_ok())
}

#[cfg(test)]
#[path = "../test/open.rs"]
mod tests;
