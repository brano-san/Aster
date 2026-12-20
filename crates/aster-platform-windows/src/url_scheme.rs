use crate::shell_registry::{self, quoted, Value};
use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};

const PATH: &str = r"Software\Classes\aster";

pub fn set(enabled: bool) -> bool {
    let ok = if enabled {
        let Ok(exe) = std::env::current_exe() else { return false };
        shell_registry::set(&format!(r"{PATH}\shell\open\command"), &[("", Value::Text(quoted(&exe, " url \"%1\"")))]).is_ok()
            && shell_registry::set(&format!(r"{PATH}\DefaultIcon"), &[("", Value::Text(quoted(&exe, ",0")))]).is_ok()
            && shell_registry::set(PATH, &[("", Value::text("URL:Aster Protocol")), ("URL Protocol", Value::text(""))]).is_ok()
    } else {
        shell_registry::remove(PATH)
    };
    if ok {
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    }
    ok
}
