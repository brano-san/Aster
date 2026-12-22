use super::*;
use std::io::{BufRead, BufReader, Read};

#[test]
fn the_working_directory_of_another_process_is_read_from_its_parameters() {
    let dir = std::env::temp_dir();
    let mut child = std::process::Command::new("cmd.exe")
        .args(["/d", "/c", "echo ready& pause"])
        .current_dir(&dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn cmd");
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    let seen = current_directory(child.id());
    let _ = child.kill();
    let _ = output.read_to_string(&mut String::new());
    let _ = child.wait();
    assert_eq!(line.trim_end(), "ready");
    let expected = dir.to_string_lossy().trim_end_matches('\\').to_lowercase();
    assert_eq!(seen.map(|s| s.to_lowercase()), Some(expected));
}

#[test]
fn a_missing_process_has_no_directory() {
    assert_eq!(current_directory(0), None);
}

#[test]
fn directory_reads_require_whole_utf16_units() {
    assert_eq!(directory_units(0), None);
    assert_eq!(directory_units(1), None);
    assert_eq!(directory_units(2), Some(1));
    assert_eq!(directory_units(MAX_PATH_BYTES - 1), None);
    assert_eq!(directory_units(MAX_PATH_BYTES), Some(usize::from(MAX_PATH_BYTES) / 2));
    assert_eq!(directory_units(MAX_PATH_BYTES + 2), None);
}

#[test]
fn a_process_created_before_the_parent_is_not_its_child() {
    assert!(!may_be_child(Some(200), Some(100)));
    assert!(may_be_child(Some(100), Some(100)));
    assert!(may_be_child(Some(100), Some(200)));
    assert!(may_be_child(None, Some(100)));
    assert!(may_be_child(Some(200), None));
}

#[test]
fn a_spawned_process_is_listed_as_a_child_created_after_its_parent() {
    let mut child = std::process::Command::new("cmd.exe")
        .args(["/c", "ping -n 3 127.0.0.1 >nul"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("spawn cmd");
    let listed = children(std::process::id()).iter().any(|&(id, _)| id == child.id());
    let order = created(std::process::id()).zip(created(child.id())).map(|(parent, own)| parent <= own);
    let _ = child.kill();
    let _ = child.wait();
    assert!(listed);
    assert_eq!(order, Some(true));
}

thread_local! {
    pub static SNAPSHOTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub static DECODED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn foreground_batch_counts_snapshots_and_filters_before_decoding() {
    use aster_platform::Platform;
    for tabs in [1, 32, 40, 100] {
        SNAPSHOTS.set(0);
        DECODED.set(0);
        let pids: Vec<u32> = (0..tabs).map(|i| u32::MAX - i).collect();
        let results = crate::Windows::foreground_children(&pids);
        eprintln!("foreground tabs={tabs} snapshots={} names={}", SNAPSHOTS.get(), DECODED.get());
        assert_eq!(results, vec![None; tabs as usize]);
        assert_eq!(SNAPSHOTS.get(), 1);
        assert_eq!(DECODED.get(), 0);
    }
}

#[test]
fn command_probe_queries_all_children_in_a_single_snapshot() {
    let pids: Vec<_> = (0..32).map(|i| u32::MAX - i).collect();
    SNAPSHOTS.set(0);
    assert!(!pids.iter().any(|&pid| !children(pid).is_empty()));
    let individual = SNAPSHOTS.get();
    SNAPSHOTS.set(0);
    let busy = !probe_children(&pids).unwrap().is_empty();
    eprintln!("MEASURE individual snapshots={individual}");
    assert_eq!(individual, 32);
    eprintln!("MEASURE command snapshots={}", SNAPSHOTS.get());
    assert!(!busy);
    assert_eq!(SNAPSHOTS.get(), 1);
}

#[test]
fn command_tree_fixture() {
    match std::env::var("ASTER_TEST_COMMAND_TREE").as_deref() {
        Ok("parent") => {
            let mut child = tree_fixture("leaf").spawn().unwrap();
            let _ = child.wait();
        }
        Ok("leaf") => {
            println!("leaf={}", std::process::id());
            let _ = std::io::stdin().read_exact(&mut [0]);
        }
        _ => {}
    }
}

fn tree_fixture(stage: &str) -> std::process::Command {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "process::tests::command_tree_fixture", "--nocapture"]).env("ASTER_TEST_COMMAND_TREE", stage);
    command
}

#[test]
fn cancel_command_reaps_immediate_descendant() {
    use std::io::BufRead;
    use windows::Win32::Foundation::WAIT_OBJECT_0;
    use windows::Win32::System::Threading::{PROCESS_SYNCHRONIZE, WaitForSingleObject};
    let mut task = spawn_task(tree_fixture("parent").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped())).unwrap();
    let mut lines = std::io::BufReader::new(task.child.stdout.take().unwrap()).lines();
    let pid = lines.find_map(|line| line.unwrap().split_once("leaf=")?.1.parse().ok()).unwrap();
    let leaf = unsafe { Owned::new(OpenProcess(PROCESS_SYNCHRONIZE, false, pid).unwrap()) };
    (task.stop_tree)();
    task.child.wait().unwrap();
    let stopped = unsafe { WaitForSingleObject(*leaf, 5000) };
    assert_eq!(stopped, WAIT_OBJECT_0);
}

#[test]
fn directory_descriptor_requires_complete_bounded_data() {
    let mut bytes = [0; size_of::<UNICODE_STRING>()];
    bytes[..2].copy_from_slice(&6u16.to_ne_bytes());
    bytes[2..4].copy_from_slice(&8u16.to_ne_bytes());
    assert_eq!(directory_descriptor(&bytes), None);
    bytes[std::mem::offset_of!(UNICODE_STRING, Buffer)..].copy_from_slice(&32usize.to_ne_bytes());
    assert_eq!(directory_descriptor(&bytes), Some((32, 3)));
    assert_eq!(directory_descriptor(&bytes[..bytes.len() - 1]), None);
    for capacity in [4u16, 7] {
        bytes[2..4].copy_from_slice(&capacity.to_ne_bytes());
        assert_eq!(directory_descriptor(&bytes), None);
    }
}
