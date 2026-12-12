use super::{BINARY, CONSOLE_FILES};
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{SetFileInformationByHandle, FileDispositionInfo, FileRenameInfo, DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_RENAME_INFO, FILE_SHARE_READ};

pub(super) fn nonce() -> io::Result<u128> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(u128::from_le_bytes(bytes))
}

fn rename(file: &File, destination: &Path) -> io::Result<()> {
    let path: Vec<u16> = destination.as_os_str().encode_wide().collect();
    let bytes = size_of_val(path.as_slice());
    let size = size_of::<FILE_RENAME_INFO>() + bytes;
    let mut data = vec![0usize; size.div_ceil(size_of::<usize>())];
    let info = data.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    unsafe {
        (*info).FileNameLength = bytes as u32;
        std::ptr::copy_nonoverlapping(path.as_ptr(), (&raw mut (*info).FileName).cast(), path.len());
        SetFileInformationByHandle(HANDLE(file.as_raw_handle()), FileRenameInfo, info.cast(), size as u32)
    }.map_err(io::Error::other)
}

fn discard(file: &File, path: &Path) {
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    if let Err(error) = unsafe {
        SetFileInformationByHandle(HANDLE(file.as_raw_handle()), FileDispositionInfo, (&raw const info).cast(), size_of_val(&info) as u32)
    } {
        tracing::warn!("could not remove {}: {error}", path.display());
    }
}

struct Replacement {
    live: PathBuf,
    temporary: PathBuf,
    backup: PathBuf,
    staged: File,
    original: Option<File>,
    published: bool,
}

impl Replacement {
    fn prepare(dir: &Path, name: &str, mut input: impl Read) -> io::Result<Self> {
        let id = nonce()?;
        let temporary = dir.join(format!("{name}.{id:032x}.tmp"));
        let mut staged = OpenOptions::new().write(true).create_new(true).share_mode(FILE_SHARE_READ.0)
            .access_mode(GENERIC_WRITE.0 | DELETE.0 | FILE_READ_ATTRIBUTES.0).open(&temporary)?;
        if let Err(error) = io::copy(&mut input, &mut staged).and_then(|_| staged.sync_all()) {
            discard(&staged, &temporary);
            return Err(error);
        }
        Ok(Self { live: dir.join(name), temporary, backup: dir.join(format!("{name}.{id:032x}.previous")), staged, original: None, published: false })
    }

    fn publish(&mut self) -> io::Result<()> {
        match OpenOptions::new().read(true).access_mode(DELETE.0 | FILE_READ_ATTRIBUTES.0)
            .share_mode(FILE_SHARE_READ.0).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0).open(&self.live) {
            Ok(file) => {
                let info = file.metadata()?;
                if !info.is_file() || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                rename(&file, &self.backup)?;
                self.original = Some(file);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        rename(&self.staged, &self.live)?;
        self.published = true;
        Ok(())
    }

    fn restore(&mut self) -> io::Result<()> {
        if self.published {
            rename(&self.staged, &self.temporary)?;
            self.published = false;
        }
        if let Some(file) = &self.original { rename(file, &self.live)?; }
        Ok(())
    }
}

impl Drop for Replacement {
    fn drop(&mut self) {
        if !self.published { discard(&self.staged, &self.temporary); }
    }
}

pub(super) fn install_payload(dir: &Path, source: &Path, console: Option<[&[u8]; 2]>) -> io::Result<()> {
    let dir = dir.canonicalize()?;
    let mut files = Vec::new();
    if let Some(pair) = console {
        for (name, data) in CONSOLE_FILES.into_iter().zip(pair) {
            files.push(Replacement::prepare(&dir, name, data)?);
        }
    }
    files.push(Replacement::prepare(&dir, BINARY, File::open(source)?)?);
    if let Err(error) = files.iter_mut().try_for_each(Replacement::publish) {
        let failures = rollback(&mut files);
        if failures.is_empty() { return Err(error); }
        return Err(io::Error::other(format!("{error}\n{}", failures.join("\n"))));
    }
    for file in files {
        if let Some(original) = &file.original { discard(original, &file.backup); }
    }
    Ok(())
}

fn rollback(files: &mut [Replacement]) -> Vec<String> {
    let mut failures = Vec::new();
    for file in files.iter_mut().rev() {
        if let Err(restore) = file.restore() {
            failures.push(format!("{}: {restore}", file.backup.display()));
        }
    }
    failures
}

#[cfg(test)]
#[path = "../test/installer_payload.rs"]
mod tests;
