use super::*;
use std::os::windows::io::AsRawHandle;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{LockFileEx, LOCKFILE_EXCLUSIVE_LOCK};
use windows::Win32::System::IO::OVERLAPPED;

#[test]
fn lock_contends_with_legacy_owner_and_releases_on_drop() {
    const CHILD: &str = "ASTER_TEST_LEGACY_LOCK";
    if let Some(path) = std::env::var_os(CHILD) {
        assert!(try_lock(Path::new(&path)).unwrap().is_none());
        return;
    }
    let path = std::env::temp_dir().join(format!("aster-lock-{}.tmp", std::process::id()));
    let legacy = File::create_new(&path).unwrap();
    unsafe {
        LockFileEx(HANDLE(legacy.as_raw_handle()), LOCKFILE_EXCLUSIVE_LOCK, None, 1, 0, &mut OVERLAPPED::default()).unwrap();
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "config_lock::tests::lock_contends_with_legacy_owner_and_releases_on_drop"])
        .env(CHILD, &path).output().unwrap();
    assert!(output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    drop(legacy);
    let owner = try_lock(&path).unwrap().unwrap();
    assert!(try_lock(&path).unwrap().is_none());
    drop(owner);
    drop(lock(&path).unwrap());
    std::fs::remove_file(path).unwrap();
}
