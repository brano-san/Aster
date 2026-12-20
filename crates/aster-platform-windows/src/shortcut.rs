use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use aster_platform::PlatformError;
use windows::core::{HSTRING, Interface};
use windows::Win32::System::Com::{IPersistFile, STGM_READ};
use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Programs, IShellLinkW, SHChangeNotify, SHCNE_CREATE, SHCNE_DELETE, SHCNE_ID, SHCNE_UPDATEITEM, SHCNF_PATHW, SLGP_RAWPATH, PropertiesSystem::IPropertyStore};
use crate::{shell_link, shell_path::known_folder};

fn io_error(error: io::Error) -> PlatformError {
    PlatformError::new(error.raw_os_error().unwrap_or_default().into(), error.to_string())
}

pub(crate) fn notify(path: &Path, event: SHCNE_ID) {
    let path = HSTRING::from(path);
    unsafe { SHChangeNotify(event, SHCNF_PATHW, Some(path.as_ptr().cast()), None) };
}

fn load(path: &Path) -> windows::core::Result<IShellLinkW> {
    let link = shell_link::new()?;
    let file: IPersistFile = link.cast()?;
    unsafe { file.Load(&HSTRING::from(path), STGM_READ)? };
    Ok(link)
}

fn target(link: &IShellLinkW) -> windows::core::Result<PathBuf> {
    let mut buffer = vec![0; 32768];
    unsafe { link.GetPath(&mut buffer, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)? };
    let end = buffer.iter().position(|&v| v == 0).unwrap_or(buffer.len());
    Ok(PathBuf::from(OsString::from_wide(&buffer[..end])))
}

pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    a == b || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

fn save(path: &Path, exe: &Path) -> windows::core::Result<()> {
    let link = shell_link::for_exe(exe)?;
    let store: IPropertyStore = link.cast()?;
    shell_link::set_app_id(&store)?;
    unsafe {
        store.Commit()?;
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(path), true)
    }
}

fn update(path: &Path, exe: &Path, change: Option<bool>) -> Result<bool, PlatformError> {
    let exists = path.try_exists().map_err(io_error)?;
    if exists && !points_to(path, exe) {
        if change == Some(true) {
            return Err(io_error(io::Error::new(io::ErrorKind::AlreadyExists, path.display().to_string())));
        }
        return Ok(false);
    }
    if change.is_none() { return Ok(exists); }
    if change == Some(false) {
        if !exists { return Ok(false); }
        match std::fs::remove_file(path) {
            Ok(()) => notify(path, SHCNE_DELETE),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(error)),
        }
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(io_error)?;
    }
    save(path, exe).map_err(crate::err)?;
    notify(path, if exists { SHCNE_UPDATEITEM } else { SHCNE_CREATE });
    Ok(true)
}

pub fn apply(change: Option<bool>) -> Result<bool, PlatformError> {
    let exe = std::env::current_exe().map_err(io_error)?;
    apply_for(change, &exe)
}

pub(crate) fn apply_for(change: Option<bool>, exe: &Path) -> Result<bool, PlatformError> {
    let _com = windows_core::init_sta().map_err(crate::err)?;
    update_menu(&start_menu_path()?, legacy_path().as_deref(), exe, change)
}

fn start_menu_path() -> Result<PathBuf, PlatformError> {
    Ok(known_folder(&FOLDERID_Programs).map_err(crate::err)?.join("Aster.lnk"))
}

fn desktop_path() -> Result<PathBuf, PlatformError> {
    Ok(known_folder(&FOLDERID_Desktop).map_err(crate::err)?.join("Aster.lnk"))
}

fn legacy_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(PathBuf::from).filter(|path| path.is_absolute())
        .map(|path| path.join(r"Microsoft\Windows\Start Menu\Programs\Aster.lnk"))
}

fn update_menu(path: &Path, legacy: Option<&Path>, exe: &Path, change: Option<bool>) -> Result<bool, PlatformError> {
    use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_COPY_ALLOWED};
    if !path.try_exists().map_err(io_error)? {
        if let Some(old) = legacy.filter(|old| *old != path && points_to(old, exe)) {
            if change == Some(false) { return update(old, exe, change); }
            if let Some(parent) = path.parent() { std::fs::create_dir_all(parent).map_err(io_error)?; }
            unsafe { MoveFileExW(&HSTRING::from(old), &HSTRING::from(path), MOVEFILE_COPY_ALLOWED) }.map_err(crate::err)?;
            notify(old, SHCNE_DELETE);
            notify(path, SHCNE_CREATE);
        }
    }
    update(path, exe, change)
}

pub(crate) fn installed_shortcuts(exe: &Path) -> Result<(bool, bool), PlatformError> {
    let _com = windows_core::init_sta().map_err(crate::err)?;
    let menu = start_menu_path()?;
    let start = if menu.try_exists().map_err(io_error)? {
        points_to(&menu, exe)
    } else {
        legacy_path().is_some_and(|old| old != menu && points_to(&old, exe))
    };
    Ok((start, update(&desktop_path()?, exe, None)?))
}

pub(crate) fn apply_desktop_for(change: bool, exe: &Path) -> Result<(), PlatformError> {
    let _com = windows_core::init_sta().map_err(crate::err)?;
    update(&desktop_path()?, exe, Some(change)).map(|_| ())
}

pub(crate) fn apply_start_menu_for(change: bool, exe: &Path) -> Result<(), PlatformError> {
    apply_for(Some(change), exe).map(|_| ())
}

fn points_to(path: &Path, exe: &Path) -> bool {
    load(path).and_then(|link| target(&link)).is_ok_and(|target| same_path(&target, exe))
}

#[cfg(test)]
#[path = "../test/shortcut.rs"]
mod tests;
