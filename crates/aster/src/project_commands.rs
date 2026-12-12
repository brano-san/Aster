use aster_core::project_commands::{Catalog, Command, Identity, Request};
use aster_platform::Platform;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::path::Path;

#[derive(Deserialize)]
struct Document {
    commands: Vec<Command>,
}

pub fn load<P: Platform>(request: Request) -> Result<Option<Catalog>, String> {
    let cwd = request.cwd.or_else(|| request.pid.and_then(crate::process_folder::current::<P>)).or(request.fallback);
    let Some(root) = cwd.as_deref().and_then(crate::git_info::root::<P>) else { return Ok(None) };
    read(&Path::new(&root).join(".aster").join("commands.toml"), crate::config_dir::<P>(), request.grant.as_ref()).map_err(|e| e.to_string())
}

fn digest(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes) { write!(hex, "{byte:02x}").unwrap(); }
    hex
}

fn read(path: &Path, data: Option<&Path>, grant: Option<&Identity>) -> io::Result<Option<Catalog>> {
    match fs::metadata(path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return Err(io::Error::other("expected a regular command file")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    }
    let bytes = fs::read(path)?;
    let commands = toml::from_str::<Document>(std::str::from_utf8(&bytes).map_err(io::Error::other)?).map_err(io::Error::other)?.commands;
    let identity = Identity { path: path.to_owned(), digest: digest(&bytes) };
    let marker = data.map(|dir| dir.join("trusted-project-commands").join(digest(path.as_os_str().as_encoded_bytes())).join(&identity.digest));
    if grant == Some(&identity) {
        let marker = marker.as_ref().ok_or_else(|| io::Error::other("data directory unavailable"))?;
        fs::create_dir_all(marker.parent().unwrap())?;
        match fs::File::create_new(marker) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    let trusted = marker.is_some_and(|p| p.is_file());
    Ok(Some(Catalog { identity, trusted, commands }))
}

#[cfg(test)]
#[path = "../test/project_commands.rs"]
mod tests;
