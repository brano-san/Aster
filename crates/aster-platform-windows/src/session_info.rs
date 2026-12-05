use aster_core::session_info::SystemInfo;
use std::io;
use windows::core::w;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows::Win32::System::SystemInformation::{GetLogicalProcessorInformationEx, GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX, RelationProcessorCore};

fn cpu_name() -> io::Result<String> {
    let mut buffer = [0u16; 256];
    let mut bytes = size_of_val(&buffer) as u32;
    unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, w!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"), w!("ProcessorNameString"), RRF_RT_REG_SZ, None,
        Some(buffer.as_mut_ptr().cast()), Some(&mut bytes)) }.ok().map_err(io::Error::other)?;
    Ok(String::from_utf16_lossy(&buffer[..buffer.iter().position(|&n| n == 0).unwrap_or(buffer.len())]).trim().to_owned())
}

fn cores() -> io::Result<usize> {
    let mut bytes = 0;
    let _ = unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut bytes) };
    if bytes == 0 { return Err(io::Error::last_os_error()); }
    let mut storage = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
    unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, Some(storage.as_mut_ptr().cast()), &mut bytes) }.map_err(io::Error::other)?;
    let mut records = unsafe { std::slice::from_raw_parts(storage.as_ptr().cast::<u8>(), bytes as usize) };
    let mut count = 0;
    while !records.is_empty() {
        let size = records.get(4..8).and_then(|b| b.try_into().ok()).map(u32::from_ne_bytes).unwrap_or(0) as usize;
        if size < 8 || size > records.len() { return Err(io::ErrorKind::InvalidData.into()); }
        records = &records[size..];
        count += 1;
    }
    Ok(count)
}

pub(crate) fn collect() -> io::Result<SystemInfo> {
    let mut mem = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { GlobalMemoryStatusEx(&mut mem) }.map_err(io::Error::other)?;
    Ok(SystemInfo { os: format!("Windows {}", crate::defterm_registration::os_version()), cpu: cpu_name()?, cores: cores()?,
        total_bytes: mem.ullTotalPhys, free_bytes: mem.ullAvailPhys, uptime_seconds: unsafe { GetTickCount64() } / 1000 })
}

#[cfg(test)]
#[path = "../test/session_info.rs"]
mod tests;
