use aster_core::session_info::SystemInfo;
use std::{collections::BTreeSet, fs, io};

fn value<'a>(lines: &'a str, key: &str) -> Option<&'a str> {
    lines.lines().filter_map(|line| line.split_once(':')).find(|(name, _)| name.trim() == key).map(|(_, v)| v.trim())
}

fn parse(os: String, cpu: &str, memory: &str, uptime: &str) -> io::Result<SystemInfo> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    let name = ["model name", "Hardware", "Processor", "cpu model", "machine"].into_iter().find_map(|k| value(cpu, k)).unwrap_or(std::env::consts::ARCH);
    let cores: BTreeSet<_> = cpu.split("\n\n").filter_map(|record| Some((value(record, "physical id")?, value(record, "core id")?))).collect();
    let cores = if cores.is_empty() { cpu.lines().filter(|l| l.split_once(':').is_some_and(|(k, _)| k.trim() == "processor")).count() } else { cores.len() };
    let bytes = |key| value(memory, key).and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok()?.checked_mul(1024)).ok_or_else(invalid);
    let uptime_seconds = uptime.split_whitespace().next().and_then(|s| s.split('.').next()?.parse::<u64>().ok()).ok_or_else(invalid)?;
    Ok(SystemInfo { os, cpu: name.to_owned(), cores: if cores == 0 { std::thread::available_parallelism()?.get() } else { cores },
        total_bytes: bytes("MemTotal")?, free_bytes: bytes("MemAvailable").or_else(|_| bytes("MemFree"))?, uptime_seconds })
}

pub(crate) fn collect() -> io::Result<SystemInfo> {
    use aster_platform::Platform;
    let release = fs::read_to_string("/proc/sys/kernel/osrelease")?;
    let os = format!("{} (Linux {})", crate::Linux::os_version(), release.trim());
    parse(os, &fs::read_to_string("/proc/cpuinfo")?, &fs::read_to_string("/proc/meminfo")?, &fs::read_to_string("/proc/uptime")?)
}

#[cfg(test)]
#[path = "../test/session_info.rs"]
mod tests;
