use super::*;

#[test]
fn failed_store_still_reaps_the_child() {
    use std::process::{Command, Stdio};
    let mut child = Command::new(std::env::current_exe().unwrap()).arg("--list")
        .stdin(Stdio::null()).stdout(Stdio::null()).spawn().unwrap();
    assert!(!store_succeeded(&mut child, "value"));
    assert!(!std::path::Path::new(&format!("/proc/{}", child.id())).exists());
}
