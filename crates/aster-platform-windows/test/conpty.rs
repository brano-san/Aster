use super::*;
use std::io::Write;
use std::time::Duration;

#[path = "../../aster-platform/test/pty_read.rs"]
mod pty_read;

fn closed(error: &std::io::Error) -> bool { error.kind() == std::io::ErrorKind::BrokenPipe }

#[test]
fn arguments_are_quoted_by_the_windows_rules() {
    assert_eq!(quote_arg("plain"), "plain");
    assert_eq!(quote_arg(""), "\"\"");
    assert_eq!(quote_arg("with space"), "\"with space\"");
    assert_eq!(quote_arg("say \"hi\""), "\"say \\\"hi\\\"\"");
    assert_eq!(quote_arg("C:\\dir with space\\"), "\"C:\\dir with space\\\\\"");
    assert_eq!(command_line("cmd.exe", &["/k".into(), "echo a b".into()]), "cmd.exe /k \"echo a b\"");
}

#[test]
fn environment_overrides_replace_variables_case_insensitively() {
    let block = environment(&[("PATH".into(), "x".into()), ("ASTER_TEST_VAR".into(), "1".into())], None);
    let text = String::from_utf16_lossy(&block);
    let vars: Vec<&str> = text.split('\0').filter(|s| !s.is_empty()).collect();
    assert_eq!(vars.iter().filter(|v| v.to_uppercase().starts_with("PATH=")).count(), 1);
    assert!(vars.contains(&"PATH=x"));
    assert!(vars.contains(&"ASTER_TEST_VAR=1"));
    assert!(block.ends_with(&[0, 0]));
}

#[test]
fn a_spawned_shell_echoes_through_the_pseudo_console_and_reports_its_exit_code() {
    let req = SpawnRequest { command: "cmd.exe".into(), args: vec!["/c".into(), "echo aster-ok && exit 3".into()], cols: 80, rows: 24, ..Default::default() };
    let (exit, output) = run(&req);
    assert_eq!(exit, Some(3));
    assert!(output.contains("aster-ok"), "{output:?}");
}

#[test]
fn interactive_powershell_marks_output_and_reports_native_exit_code() {
    let modules = std::path::PathBuf::from(std::env::var_os("ProgramFiles").unwrap()).join("WindowsPowerShell").join("Modules");
    let req = SpawnRequest {
        command: "powershell.exe".into(),
        args: vec!["-NoLogo".into(), "-NoProfile".into()],
        local_environment: Some(Box::default()),
        env: vec![("PSModulePath".into(), modules.to_string_lossy().into_owned())],
        cols: 80,
        rows: 24,
        ..Default::default()
    };
    let mut spawned = spawn(&req).expect("conpty spawn");
    let reader = spawned.reader;
    let (tx, rx) = std::sync::mpsc::channel();
    let collector = std::thread::spawn(move || pty_read::chunks(reader, closed, |data| tx.send(data.to_vec()).is_ok()));
    spawned.writer.write_all(b"\x1b[1;1R").unwrap();
    let mut output = String::new();
    let mut wait_for = |needle| {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !output.contains(needle) {
            let Ok(bytes) = rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())) else { return false };
            output.push_str(&String::from_utf8_lossy(&bytes));
        }
        true
    };
    let started = wait_for("\x1b]133;B");
    let finished = if started {
        spawned.writer.write_all(b"cmd /d /c \"echo aster-native & exit 7\"\r").unwrap();
        wait_for("\x1b]133;D;7")
    } else {
        false
    };
    spawned.pty.kill();
    let _ = (spawned.wait)();
    collector.join().unwrap().unwrap();
    assert!(started && finished, "{output:?}");
    assert!(output.contains("\x1b]133;C"));
    assert!(output.contains("aster-native"));
}

fn run(req: &SpawnRequest) -> (Option<u32>, String) {
    let mut spawned = spawn(req).expect("conpty spawn");
    let reader = spawned.reader;
    let collector = std::thread::spawn(move || pty_read::collect(reader, closed));
    let _ = spawned.writer.write_all(b"\x1b[1;1R");
    let exit = (spawned.wait)();
    (exit, String::from_utf8_lossy(&collector.join().unwrap().unwrap()).into_owned())
}

#[test]
fn cmd_keeps_a_working_comspec_and_receives_expanded_aster_environment() {
    let spec = aster_core::environment::LocalEnvironment {
        global: [("ASTER".into(), "1".into()), ("ASTER_TEST_BASE".into(), "global".into())].into(),
        profile: [("ASTER_ENV_TEST".into(), "$ASTER_TEST_BASE".into())].into(),
        refresh: true, disable_shell_integration: false,
    };
    let req = SpawnRequest {
        command: "cmd.exe".into(),
        args: vec!["/d".into(), "/c".into(), "%COMSPEC% /d /c echo aster-%ASTER%-%ASTER_ENV_TEST%".into()],
        local_environment: Some(Box::new(spec)),
        cols: 80, rows: 24,
        ..Default::default()
    };
    let (exit, output) = run(&req);
    assert_eq!(exit, Some(0), "{output:?}");
    assert!(output.contains("aster-1-global"), "{output:?}");
}

#[test]
fn only_a_bundled_process_failure_retries_once_on_the_system_console() {
    for (enabled, bundled, expected) in [(true, true, vec![true, false]), (true, false, vec![true]), (false, false, vec![false])] {
        let mut calls = Vec::new();
        let result = with_console(enabled, |prefer| {
            calls.push(prefer);
            Err::<(), _>(LaunchError { source: PlatformError::new(1, "failed"), bundled_process: bundled && prefer })
        });
        assert!(result.is_err());
        assert_eq!(calls, expected);
    }
}

#[test]
fn pipe_ends_are_owned_before_the_second_pipe_is_created() {
    fn owned<T>(_: &T) -> bool { std::mem::needs_drop::<T>() }
    let (reader, writer) = pipe().unwrap();
    assert!(owned(&reader) && owned(&writer));
    let mut probe = writer.try_clone().unwrap();
    drop((reader, writer));
    assert_eq!(probe.write(b"x").unwrap_err().kind(), std::io::ErrorKind::BrokenPipe);
}

#[test]
fn console_coordinates_are_positive_and_bounded() {
    let size = console_size(0, u16::MAX);
    assert_eq!((size.X, size.Y), (1, i16::MAX));
}

#[test]
fn launch_rejects_embedded_terminators() {
    let mut req = SpawnRequest { command: "shell".into(), args: vec!["a\0b".into()], ..Default::default() };
    assert!(validate_launch(&req).is_err());
    req.args.clear();
    req.env.push(("K".into(), "v\0OTHER=1".into()));
    assert!(validate_launch(&req).is_err());
    req.env.clear();
    assert!(validate_launch(&req).is_ok());
}

#[test]
fn failed_conpty_start_closes_pipes_before_console() {
    struct Trace(&'static str, Arc<Mutex<Vec<&'static str>>>);
    impl Drop for Trace {
        fn drop(&mut self) { self.1.lock().unwrap().push(self.0); }
    }
    for launched in [false, true] {
        let log = Arc::new(Mutex::new(Vec::new()));
        let trace = |name| Trace(name, log.clone());
        let starting = Starting { input: trace("input"), output: trace("output"), console: trace("console") };
        let result = starting.launch(|_| launched.then_some(()).ok_or(()), |console, ()| Arc::new(console));
        if let Ok(ref running) = result { drop(running.console.clone()); }
        drop(result);
        assert_eq!(*log.lock().unwrap(), ["input", "output", "console"]);
    }
}

#[test]
fn console_closes_once_after_last_resize() {
    let count = Arc::new(());
    let slot = Mutex::new(Some(count.clone()));
    let _ = std::panic::catch_unwind(|| {
        let _resize = slot.lock().unwrap();
        panic!("resize failed");
    });
    close(&slot);
    close(&slot);
    assert_eq!(Arc::strong_count(&count), 1);
}

#[test]
fn typed_pipe_drains_before_eof() {
    use std::io::Read;
    let (mut reader, mut writer) = pipe().unwrap();
    writer.write_all(b"end").unwrap();
    drop(writer);
    let mut data = Vec::new();
    reader.read_to_end(&mut data).unwrap();
    assert_eq!(data, b"end");
}

#[test]
fn failed_process_launch_releases_initialized_attributes() {
    let req = SpawnRequest { command: r".\aster-missing\invalid?command.exe".into(), system_console: true, cols: 80, rows: 24, ..Default::default() };
    let error = spawn(&req).err().unwrap();
    assert!(error.message.contains("cannot start"));
}

#[test]
fn launch_cwd_preserves_unpaired_surrogate() {
    use std::os::windows::ffi::OsStringExt;
    let path = std::ffi::OsString::from_wide(&[67, 58, 92, 0xd810]);
    assert_eq!(launch_cwd(std::path::Path::new(&path)), [67, 58, 92, 0xd810, 0]);
}
