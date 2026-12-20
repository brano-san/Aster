use std::ffi::c_void;
use windows::Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation};
use windows_core::Owned;
use windows::Win32::Foundation::{HANDLE, UNICODE_STRING};
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Threading::{OpenProcess, PEB, PROCESS_BASIC_INFORMATION, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ};

const PEB_PROCESS_PARAMETERS: usize = std::mem::offset_of!(PEB, ProcessParameters);
const PARAMETERS_CURRENT_DIRECTORY: usize = 0x38;
const MAX_PATH_BYTES: u16 = 32_768;

fn read_bytes<const N: usize>(process: HANDLE, at: usize) -> Option<[u8; N]> {
    let mut bytes = [0; N];
    let mut read = 0;
    unsafe { ReadProcessMemory(process, at as *const c_void, bytes.as_mut_ptr().cast(), N, Some(&mut read)) }.ok()?;
    (read == N).then_some(bytes)
}

fn directory_descriptor(bytes: &[u8]) -> Option<(usize, usize)> {
    let bytes: &[u8; size_of::<UNICODE_STRING>()] = bytes.try_into().ok()?;
    let length = u16::from_ne_bytes(bytes[..2].try_into().ok()?);
    let capacity = u16::from_ne_bytes(bytes[2..4].try_into().ok()?);
    let buffer = usize::from_ne_bytes(bytes[std::mem::offset_of!(UNICODE_STRING, Buffer)..].try_into().ok()?);
    if buffer == 0 || length > capacity || !capacity.is_multiple_of(2) { return None; }
    buffer.checked_add(usize::from(length))?;
    Some((buffer, directory_units(length)?))
}

fn directory_units(length: u16) -> Option<usize> {
    (length != 0 && length <= MAX_PATH_BYTES && length.is_multiple_of(2)).then_some(usize::from(length) / 2)
}

pub fn current_directory(pid: u32) -> Option<String> {
    if cfg!(not(target_pointer_width = "64")) {
        return None;
    }
    unsafe {
        let process = Owned::new(OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid).ok()?);
        let mut info = PROCESS_BASIC_INFORMATION::default();
        let status = NtQueryInformationProcess(*process, ProcessBasicInformation, &mut info as *mut _ as *mut c_void, size_of::<PROCESS_BASIC_INFORMATION>() as u32, std::ptr::null_mut());
        if status.is_err() || info.PebBaseAddress.is_null() {
            return None;
        }
        let params = usize::from_ne_bytes(read_bytes(*process, (info.PebBaseAddress as usize).checked_add(PEB_PROCESS_PARAMETERS)?)?);
        if params == 0 { return None; }
        let at = params.checked_add(PARAMETERS_CURRENT_DIRECTORY)?;
        let descriptor = read_bytes::<{ size_of::<UNICODE_STRING>() }>(*process, at)?;
        let (buffer, count) = directory_descriptor(&descriptor)?;
        let mut units = vec![0u16; count];
        let bytes = size_of_val(units.as_slice());
        let mut read = 0;
        ReadProcessMemory(*process, buffer as *const c_void, units.as_mut_ptr().cast(), bytes, Some(&mut read)).ok()?;
        if read != bytes { return None; }
        let path = String::from_utf16_lossy(&units);
        let trimmed = path.trim_end_matches('\\');
        Some(if trimmed.ends_with(':') { format!("{trimmed}\\") } else { trimmed.to_owned() })
    }
}

pub fn spawn_task(command: &mut std::process::Command) -> std::io::Result<aster_platform::child_pipe::Task> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::os::windows::process::CommandExt;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject};
    use windows::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED};
    let job = unsafe { OwnedHandle::from_raw_handle(CreateJobObjectW(None, None)?.0) };
    let mut child = aster_platform::spawn_lock::spawn(command.creation_flags((CREATE_NO_WINDOW | CREATE_SUSPENDED).0))?;
    let assigned = unsafe { AssignProcessToJobObject(HANDLE(job.as_raw_handle()), HANDLE(child.as_raw_handle())) };
    if let Err(error) = assigned.map_err(std::io::Error::from).and_then(|_| resume_child(child.id())) {
        let _ = child.kill();
        child.wait()?;
        return Err(error);
    }
    let stop_tree = Box::new(move || unsafe { let _ = TerminateJobObject(HANDLE(job.as_raw_handle()), 1); });
    Ok(aster_platform::child_pipe::Task { child, stop_tree })
}

fn resume_child(pid: u32) -> std::io::Result<()> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Thread32First, Thread32Next, THREADENTRY32, TH32CS_SNAPTHREAD};
    use windows::Win32::System::Threading::{GetProcessIdOfThread, OpenThread, ResumeThread, THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME};
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)?;
        let _owned = OwnedHandle::from_raw_handle(snapshot.0);
        let mut entry = THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..Default::default() };
        Thread32First(snapshot, &mut entry)?;
        loop {
            if entry.th32OwnerProcessID == pid {
                let thread = OpenThread(THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION, false, entry.th32ThreadID)?;
                let _thread = OwnedHandle::from_raw_handle(thread.0);
                if GetProcessIdOfThread(thread) != pid { return Err(std::io::ErrorKind::NotFound.into()); }
                if ResumeThread(thread) == u32::MAX { return Err(std::io::Error::last_os_error()); }
                return Ok(());
            }
            Thread32Next(snapshot, &mut entry)?;
        }
    }
}

#[cfg(test)]
#[path = "../test/process.rs"]
mod tests;

#[derive(Default)]
struct Family {
    own: String,
    children: Vec<(u32, String)>,
}

pub fn children(pid: u32) -> Vec<(u32, String)> {
    families(&[pid]).unwrap_or_default().remove(&pid).unwrap_or_default().children
}

pub fn foreground_children(pids: &[u32]) -> Vec<Option<(u32, String)>> {
    let families = families(pids).unwrap_or_default();
    pids.iter().map(|pid| {
        let children = &families.get(pid)?.children;
        (children.len() == 1).then(|| children[0].clone())
    }).collect()
}

pub fn probe_children(pids: &[u32]) -> std::io::Result<Vec<String>> {
    let mut families = families(pids)?;
    Ok(pids.iter().filter_map(|pid| families.remove(pid)).flat_map(|family| family.children.into_iter().map(|(_, name)| name)).collect())
}

fn families(pids: &[u32]) -> std::io::Result<std::collections::HashMap<u32, Family>> {
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    let mut families: std::collections::HashMap<_, _> = pids.iter().map(|&pid| (pid, Family::default())).collect();
    if families.is_empty() { return Ok(families); }
    unsafe {
        let snapshot = Owned::new(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).map_err(std::io::Error::other)?);
        #[cfg(test)]
        tests::SNAPSHOTS.with(|n| n.set(n.get() + 1));
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(*snapshot, &mut entry);
        while more.is_ok() {
            let pid = entry.th32ProcessID;
            let parent = entry.th32ParentProcessID;
            let own = families.contains_key(&pid);
            if own || families.contains_key(&parent) {
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                #[cfg(test)]
                tests::DECODED.with(|n| n.set(n.get() + 1));
                let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                if own { families.get_mut(&pid).unwrap().own = name.clone(); }
                if parent != pid {
                    if let Some(family) = families.get_mut(&parent) {
                        family.children.push((pid, name));
                    }
                }
            }
            more = Process32NextW(*snapshot, &mut entry);
        }
        if let Err(error) = more {
            if error.code() != windows::Win32::Foundation::ERROR_NO_MORE_FILES.to_hresult() {
                return Err(std::io::Error::other(error));
            }
        }
    }
    for (&pid, Family { own, children }) in &mut families {
        if children.is_empty() { continue; }
        let born = created(pid);
        children.retain(|(_, name)| !name.eq_ignore_ascii_case(own) && !name.eq_ignore_ascii_case("conhost.exe") && !name.eq_ignore_ascii_case("OpenConsole.exe"));
        children.retain(|&(id, _)| may_be_child(born, created(id)));
    }
    Ok(families)
}

fn created(pid: u32) -> Option<u64> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetProcessTimes, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let process = Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        let (mut created, mut exited, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        GetProcessTimes(*process, &mut created, &mut exited, &mut kernel, &mut user).ok().map(|_| u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
    }
}

fn may_be_child(parent: Option<u64>, child: Option<u64>) -> bool {
    !matches!((parent, child), (Some(parent), Some(child)) if child < parent)
}
