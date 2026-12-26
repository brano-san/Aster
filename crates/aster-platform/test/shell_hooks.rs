use super::*;

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

#[test]
fn fish_paths_are_quoted_for_the_init_command() {
    assert_eq!(fish_quote("/tmp/aster-shell-x/marks.fish"), "'/tmp/aster-shell-x/marks.fish'");
    assert_eq!(fish_quote("/tmp/it's"), r"'/tmp/it\'s'");
    assert_eq!(fish_quote(r"/tmp/a\b"), r"'/tmp/a\\b'");
}

#[test]
fn interactive_fish_shells_source_the_marks_after_their_config() {
    for args in [&[][..], &["-l"], &["-i"], &["--login"], &["-il"], &["--interactive"]] {
        let mut expected = strings(args);
        expected.extend(strings(&["--init-command", "source '/tmp/m.fish'"]));
        assert_eq!(interactive_fish_args(&strings(args), "/tmp/m.fish"), Some(expected));
    }
}

#[test]
fn fish_running_a_command_or_script_is_left_alone() {
    assert_eq!(interactive_fish_args(&strings(&["-c", "echo hi"]), "/tmp/m.fish"), None);
    assert_eq!(interactive_fish_args(&strings(&["script.fish"]), "/tmp/m.fish"), None);
}

#[test]
fn powershell_without_a_command_gets_the_marks() {
    let args = interactive_powershell_args(&strings(&["-NoLogo"])).unwrap();
    assert_eq!(&args[..3], ["-NoLogo", "-NoExit", "-EncodedCommand"]);
    assert_eq!(interactive_powershell_args(&strings(&["-Command", "dir"])), None);
}

#[test]
fn interactive_startup_plan_matches_both_adapters() {
    for args in [&[][..], &["-i"], &["-i", "-i"]] {
        assert_eq!(startup_plan(&strings(args), || panic!()), Some(StartupPlan::Interactive));
    }
    for flag in ["-l", "-il", "-li", "--login"] {
        let args = strings(&["-i", flag]);
        assert_eq!(startup_plan(&args, || false), Some(StartupPlan::Login));
        assert_eq!(startup_plan(&args, || true), None);
    }
    assert_eq!(startup_plan(&strings(&["-c", "one"]), || panic!()), None);
    assert_eq!(startup_file_args("a b".into()), ["--rcfile", "a b", "-i"]);
}

#[cfg(windows)]
fn bash() -> Option<std::path::PathBuf> {
    let output = std::process::Command::new("git").arg("--exec-path").output().ok()?;
    let folder = std::path::PathBuf::from(String::from_utf8(output.stdout).ok()?.trim());
    folder.ancestors().map(|folder| folder.join("usr/bin/bash.exe")).find(|path| path.is_file())
}

#[cfg(not(windows))]
fn bash() -> Option<std::path::PathBuf> {
    std::process::Command::new("bash").arg("--version").output().ok().map(|_| "bash".into())
}

struct Home(std::path::PathBuf);

impl Drop for Home {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

fn marks_of(bash: &std::path::Path, home: &std::path::Path, args: &[String], env: &[(&str, &str)]) -> Vec<String> {
    use std::io::{Read, Write};
    let (mut output, writer) = std::io::pipe().unwrap();
    let mut command = std::process::Command::new(if cfg!(windows) { bash } else { std::path::Path::new("setsid") });
    if !cfg!(windows) { command.arg(bash); }
    command.args(["--noprofile", "--noediting"]).args(args).env_remove("PROMPT_COMMAND").env_remove("PS0").env("HOME", home).envs(env.iter().copied())
        .stdin(std::process::Stdio::piped()).stdout(writer.try_clone().unwrap()).stderr(writer);
    let mut child = command.spawn().unwrap();
    drop(command);
    child.stdin.take().unwrap().write_all(b"true\nfalse\n(exit 7)\nexit\n").unwrap();
    let mut text = String::new();
    output.read_to_string(&mut text).unwrap();
    child.wait().unwrap();
    text.split("\x1b]133;").skip(1).flat_map(|part| {
        let (mark, rest) = part.split_once('\x07').unwrap();
        let hooks = rest.lines().filter(|line| line.starts_with("hook "));
        std::iter::once(mark.trim_end_matches(";redraw=1")).chain(hooks).map(str::to_owned).collect::<Vec<_>>()
    }).collect()
}

#[test]
fn bash_reports_every_command_with_its_status_and_keeps_the_prompt_hook_of_the_user() {
    let Some(bash) = crate::prerequisite::prerequisite(bash(), "bash") else { return };
    let home = Home(std::env::temp_dir().join(format!("aster-bash-marks-{}", std::process::id())));
    std::fs::create_dir(&home.0).unwrap();
    let script = home.0.join("marks").to_str().unwrap().replace('\\', "/");
    std::fs::write(&script, crate::BASH_MARKS).unwrap();
    let hook = r#"echo "hook $?""#;
    std::fs::write(home.0.join(".bashrc"), format!("PS1='> '\nPROMPT_COMMAND='{hook}'\n")).unwrap();
    let commands = strings(&["A", "B", "C", "D;0", "hook 0", "A", "B", "C", "D;1", "hook 1", "A", "B", "C", "D;7", "hook 7", "A", "B", "C"]);
    let interactive = marks_of(&bash, &home.0, &startup_file_args(script.clone()), &[]);
    assert_eq!(interactive, [strings(&["D;0", "hook 0"]), commands.clone()].concat());
    let login = [("ASTER_BASH_RC", script.as_str()), ("ASTER_BASH_PREVIOUS_PROMPT", hook), ("PROMPT_COMMAND", crate::BASH_LOGIN_BRIDGE)];
    assert_eq!(marks_of(&bash, &home.0, &strings(&["-l", "-i"]), &login), commands);
}
