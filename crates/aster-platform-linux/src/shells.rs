use aster_core::profile::Profile;
use aster_platform::SpawnRequest;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

pub(crate) struct ShellStartup {
    directory: PathBuf,
    file: PathBuf,
}

impl ShellStartup {
    pub(crate) fn path(&self) -> &Path { &self.file }

    pub(crate) fn recover(file: &str) -> std::io::Result<Option<Self>> {
        use std::os::unix::fs::MetadataExt;
        if file.is_empty() { return Ok(None); }
        let file = PathBuf::from(file);
        let invalid = || std::io::Error::new(std::io::ErrorKind::InvalidData,"invalid shell startup directory");
        let directory = file.parent().ok_or_else(invalid)?.to_owned();
        if directory.parent() != Some(std::env::temp_dir().as_path()) || !matches!(file.file_name().and_then(|n| n.to_str()),Some("bashrc"|".zshenv"|"marks.fish")) { return Err(invalid()); }
        if !directory.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.strip_prefix("aster-shell-").is_some_and(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_alphanumeric()))) { return Err(invalid()); }
        match directory.symlink_metadata() {
            Ok(meta) if meta.is_dir() && meta.uid() == unsafe { libc::getuid() } && meta.mode() & 0o077 == 0 => Ok(Some(Self {directory,file})),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            _ => Err(invalid()),
        }
    }
}

impl Drop for ShellStartup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
        let _ = std::fs::remove_dir(&self.directory);
    }
}

pub(crate) fn startup(req: &SpawnRequest, args: &mut Vec<String>, env: &mut Vec<CString>) -> Option<ShellStartup> {
    if req.local_environment.as_ref()?.disable_shell_integration { return None; }
    let shell = Path::new(&req.command).file_name()?.to_str()?;
    if matches!(shell, "pwsh" | "powershell") {
        if let Some(integrated) = aster_platform::shell_hooks::interactive_powershell_args(args) {
            *args = integrated;
        }
        return None;
    }
    let fish = shell == "fish";
    if fish {
        aster_platform::shell_hooks::interactive_fish_args(args, "")?;
    } else if !args.iter().all(|arg| matches!(arg.as_str(), "-i" | "-l" | "-il" | "-li" | "--login")) {
        return None;
    }
    let (file, script) = match shell {
        "bash" => ("bashrc", aster_platform::BASH_MARKS),
        "zsh" => (".zshenv", aster_platform::ZSH_MARKS),
        "fish" => ("marks.fish", aster_platform::FISH_MARKS),
        _ => return None,
    };
    let prefix = std::env::temp_dir().join("aster-shell-XXXXXX");
    let mut directory = CString::new(prefix.as_os_str().as_bytes()).ok()?.into_bytes_with_nul();
    if unsafe { libc::mkdtemp(directory.as_mut_ptr().cast()) }.is_null() {
        return None;
    }
    directory.pop();
    let directory = PathBuf::from(std::ffi::OsStr::from_bytes(&directory));
    let startup = ShellStartup { file: directory.join(file), directory };
    if let Err(error) = std::fs::write(&startup.file, script) {
        tracing::warn!("could not prepare shell integration: {error}");
        return None;
    }
    if fish {
        *args = aster_platform::shell_hooks::interactive_fish_args(args, startup.file.to_str()?)?;
    } else if shell == "bash" {
        let path = startup.file.to_str()?.to_owned();
        let login = args.iter().any(|arg| arg != "-i");
        if login {
            let previous = env.iter().find_map(|entry| entry.as_bytes().strip_prefix(b"PROMPT_COMMAND=")).map(<[u8]>::to_vec);
            set_env(env, b"ASTER_BASH_RC", path.as_bytes());
            set_env(env, b"ASTER_BASH_PREVIOUS_PROMPT", previous.as_deref().unwrap_or_default());
            set_env(env, b"PROMPT_COMMAND", aster_platform::BASH_LOGIN_BRIDGE.as_bytes());
        } else {
            *args = vec!["--rcfile".into(), path, "-i".into()];
        }
    } else {
        let previous = env.iter().find_map(|entry| entry.as_bytes().strip_prefix(b"ZDOTDIR=")).map(<[u8]>::to_vec);
        if let Some(previous) = previous {
            set_env(env, b"ASTER_ZDOTDIR_SET", b"1");
            set_env(env, b"ASTER_ZDOTDIR", &previous);
        } else {
            set_env(env, b"ASTER_ZDOTDIR_SET", b"0");
        }
        set_env(env, b"ZDOTDIR", startup.directory.as_os_str().as_bytes());
    }
    Some(startup)
}

fn set_env(env: &mut Vec<CString>, name: &[u8], value: &[u8]) {
    let entry = [name, b"=", value].concat();
    env.retain(|s| s.as_bytes().strip_prefix(name).is_none_or(|suffix| !suffix.starts_with(b"=")));
    if let Ok(entry) = CString::new(entry) {
        env.push(entry);
    }
}

fn user_shell(mut size: usize) -> Option<String> {
    let uid = unsafe { libc::getuid() };
    let mut buffer = Vec::new();
    loop {
        buffer.try_reserve(size - buffer.len()).ok()?;
        buffer.resize(size, 0u8);
        let mut entry = std::mem::MaybeUninit::<libc::passwd>::uninit();
        let mut result = std::ptr::null_mut();
        let status = unsafe { libc::getpwuid_r(uid, entry.as_mut_ptr(), buffer.as_mut_ptr().cast(), size, &mut result) };
        if status == libc::ERANGE {
            size = size.checked_mul(2)?;
            continue;
        }
        if status != 0 || result.is_null() { return None; }
        let shell = unsafe { (*result).pw_shell };
        return (!shell.is_null()).then(|| unsafe { std::ffi::CStr::from_ptr(shell) }.to_string_lossy().into_owned());
    }
}

fn login_shell() -> Option<String> {
    let from_passwd = user_shell(1024);
    from_passwd.filter(|s| Path::new(s).is_file()).or_else(|| std::env::var("SHELL").ok().filter(|s| Path::new(s).is_file()))
}

pub fn listed_shells(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| l.starts_with('/')) {
        let name = Path::new(line).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !out.iter().any(|s| Path::new(s).file_name().map(|n| n.to_string_lossy() == name).unwrap_or(false)) {
            out.push(line.to_owned());
        }
    }
    out
}


pub fn detect() -> Vec<Profile> {
    let mut out = Vec::new();
    let default = std::env::var("SHELL").ok().filter(|s| Path::new(s).is_absolute() && Path::new(s).is_file()).or_else(login_shell).unwrap_or_else(|| "/bin/sh".into());
    let name = Path::new(&default).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "sh".into());
    out.push(Profile::new("local:default", &format!("User default ({name})"), &default, &["-l"]));
    let listed = std::fs::read_to_string("/etc/shells").or_else(|_| std::fs::read_to_string("/usr/share/defaults/etc/shells")).unwrap_or_default();
    for shell in listed_shells(&listed).into_iter().filter(|s| Path::new(s).is_file()) {
        let base = Path::new(&shell).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if base == name || base == "nologin" || base == "false" {
            continue;
        }
        out.push(Profile::new(&format!("local:{base}"), &base, &shell, &["-l"]));
    }
    out
}

#[cfg(test)]
#[path = "../test/shells.rs"]
mod tests;
