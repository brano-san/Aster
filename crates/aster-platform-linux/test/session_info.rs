use super::*;

#[test]
fn proc_info_counts_physical_cores_and_converts_kibibytes() {
    let one = "processor: 0\nmodel name: Example\nphysical id: 0\ncore id: 0\n";
    let text = format!("{one}\n{one}\n{}", one.replace("core id: 0", "core id: 1"));
    let info = parse("Linux".into(), &text, "MemTotal: 1024 kB\nMemFree: 3 kB", "83.48 110.22").unwrap();
    assert_eq!((info.cores, info.free_bytes, info.total_bytes, info.uptime_seconds), (2, 3072, 1048576, 83));
}

#[test]
fn available_memory_includes_reclaimable_cache() {
    let info = parse("Linux".into(), "processor: 0", "MemTotal: 24 kB\nMemFree: 3 kB\nMemAvailable: 12 kB", "1.0").unwrap();
    assert_eq!(info.free_bytes, 12 * 1024);
}
