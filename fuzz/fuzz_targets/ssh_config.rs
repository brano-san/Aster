#![no_main]

use aster_ssh::config;
use libfuzzer_sys::fuzz_target;
use std::path::Path;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    let ssh_dir = Path::new("/home/fuzz/.ssh");
    let home = Path::new("/home/fuzz");
    let read = |_: &Path| Some(text.to_owned());
    let entries = config::parse(text, ssh_dir, home, &read);
    let _ = config::aliases(text, ssh_dir, home, &read);
    if let Some(entry) = entries.first() {
        let _ = config::resolve(text, ssh_dir, home, &read, &entry.alias);
    }
});
