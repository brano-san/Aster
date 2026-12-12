use crate::{graphics::FileReader, Terminal};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ImageFileTransfer {
    Off,
    #[default]
    LocalProgramsOnly,
    Always,
}

type Foreground = fn(u32) -> Option<(u32, String)>;

pub(crate) struct Shell {
    pub pid: u32,
    hostname: Option<String>,
    foreground: Foreground,
}

pub(crate) struct Request {
    reader: FileReader,
    check: Option<(u32, Foreground)>,
}

fn remote(command: &str, process: bool) -> bool {
    let command = command.trim();
    if process && command.contains(char::is_whitespace) && remote(command, false) { return true; }
    let (program, args) = if process {
        (command, "")
    } else if let Some(quote @ ('"' | '\'')) = command.chars().next() {
        let Some(parts) = command[1..].split_once(quote) else { return true };
        parts
    } else {
        command.split_once(char::is_whitespace).unwrap_or((command, ""))
    };
    let mut words = args.split_whitespace();
    let name = program.rsplit(['/', '\\']).next().unwrap_or_default().trim_matches(['"', '\'']).to_ascii_lowercase();
    match name.strip_suffix(".exe").unwrap_or(&name) {
        "ssh" | "mosh" | "mosh-client" | "telnet" | "wsl" | "wslhost" => true,
        "docker" | "podman" | "kubectl" => process || words.any(|word| word == "exec"),
        _ => false,
    }
}

impl Terminal {
    pub fn set_image_source(&mut self, reader: FileReader, foreground: Foreground, hostname: Option<String>, local: bool, program: &str) {
        self.graphics_file = Some(reader);
        self.image_shell = (local && !remote(program, true)).then_some(Shell { pid: 0, hostname, foreground });
    }

    pub fn set_image_shell_pid(&mut self, pid: u32) {
        if let Some(shell) = self.image_shell.as_mut() { shell.pid = pid; }
    }

    pub(crate) fn image_file_request(&self) -> Option<Request> {
        let reader = self.graphics_file?;
        let check = match self.image_file_transfer {
            ImageFileTransfer::Off => return None,
            ImageFileTransfer::Always => None,
            ImageFileTransfer::LocalProgramsOnly => {
                let shell = self.image_shell.as_ref()?;
                let host = self.cwd_host();
                if shell.pid == 0 || (!host.is_empty() && !host.eq_ignore_ascii_case("localhost")
                    && !shell.hostname.as_ref().is_some_and(|s| host.eq_ignore_ascii_case(s))) { return None; }
                if self.command_oversized() || self.running_command().is_some_and(|s| remote(s, false)) { return None; }
                Some((shell.pid, shell.foreground))
            }
        };
        Some(Request { reader, check })
    }
}

impl Request {
    pub fn authorize(self) -> Option<FileReader> {
        if let Some((pid, foreground)) = self.check {
            let (child, program) = foreground(pid)?;
            if child == 0 || child == pid || program.is_empty() || remote(&program, true) { return None; }
        }
        Some(self.reader)
    }
}

#[cfg(test)]
#[path = "../test/image_file.rs"]
mod tests;
