#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Preview { install: bool },
    Apply(u64),
    SessionInfo,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Unsupported,
    MarksUnavailable,
    Ambiguous,
    Incomplete,
    Control,
    Limit,
    Command,
    Timeout,
    Startup,
    StartupChanged,
    Exit(u32,String),
    Expired,
    Unavailable,
    Encoding,
    Closed,
    Detail(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Report {
    Preview { token: u64, file: String, removed: String, added: String },
    Unchanged,
    Applied,
    SessionInfo(String),
    Error(Error),
}

pub fn integration(shell: &str) -> Result<(&'static str, String), Error> {
    let (path, body) = match shell.trim().rsplit('/').next() {
        Some("bash") => (".bashrc", include_str!("../../aster-platform/src/bash_marks.sh").split_once("__aster_command_status()").map(|(_, tail)| format!("if [[ $- == *i* && -z ${{ASTER_SHELL_INTEGRATION-}} ]]; then\nASTER_SHELL_INTEGRATION=1\n__aster_command_status(){tail}\nfi"))),
        Some("zsh") => (".zshrc", include_str!("../../aster-platform/src/zsh_marks.sh").split_once("if [[ -o interactive ]]").map(|(_, tail)| format!("if [[ -o interactive ]]{tail}"))),
        Some("fish") => (".config/fish/conf.d/aster.fish", Some(include_str!("../../aster-platform/src/fish_marks.fish").to_owned())),
        _ => return Err(Error::Unsupported),
    };
    let body = body.ok_or(Error::MarksUnavailable)?.replace("\r\n", "\n");
    Ok((path, body))
}

pub fn session_line(shell: &str) -> Result<String, Error> {
    let name = shell.rsplit(['/', '\\']).next().unwrap_or_default();
    let name = name.strip_suffix(".exe").unwrap_or(name);
    if !matches!(name, "bash" | "zsh" | "fish") {
        return Ok(format!("if [ -n \"$ZSH_VERSION\" ]; then {}; elif [ -n \"$BASH_VERSION\" ]; then {}; fi", session_line("zsh")?, session_line("bash")?));
    }
    let (_, body) = integration(name)?;
    let encoded = body.trim_end().replace('\\', "\\\\").replace('\n', "\\n");
    Ok(if name == "fish" {
        format!("printf '%b' '{}' | source", encoded.replace('\\', "\\\\").replace('\'', "\\'"))
    } else {
        format!("eval $'{}'", encoded.replace('\'', "\\'"))
    })
}

#[cfg(test)]
#[path = "../test/remote_shell.rs"]
mod tests;
