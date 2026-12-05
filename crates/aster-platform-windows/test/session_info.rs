use super::*;

#[test]
fn local_session_info_reads_processor_topology_memory_and_windows_version() {
    let info = collect().unwrap();
    assert!(!info.cpu.is_empty() && info.cores > 0);
    assert!(info.os.starts_with("Windows ") && info.os.chars().any(|c| c.is_ascii_digit()));
    assert!(info.total_bytes > 0 && info.free_bytes <= info.total_bytes);
    assert!(info.uptime_seconds > 0);
}
