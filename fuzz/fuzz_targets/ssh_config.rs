#![no_main]

use aster_ssh::config;
use libfuzzer_sys::fuzz_target;
use std::path::Path;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    let ssh_dir = Path::new("/home/fuzz/.ssh");
    let home = Path::new("/home/fuzz");
    let mut parts = text.splitn(5, '\0');
    let root = parts.next().unwrap_or_default();
    let files = config::VirtualIncludes::new([
        ssh_dir.join("conf.d/10.conf"),
        ssh_dir.join("conf.d/20.conf"),
        ssh_dir.join("nested/extra.conf"),
        home.join(".hidden.conf"),
    ].into_iter().zip(parts));
    let entries = files.parse(root, ssh_dir, home);
    let _ = files.aliases(root, ssh_dir, home);
    if let Some(entry) = entries.first() {
        let _ = files.resolve(root, ssh_dir, home, &entry.alias);
    }
});
