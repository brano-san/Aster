use super::*;
use std::io::{Read, Write};

#[path = "../../aster-platform/test/pty_read.rs"]
mod pty_read;

#[test]
fn a_shell_runs_in_the_pty_with_its_size_and_reports_the_exit_code() {
    let req = SpawnRequest { command: "sh".into(), args: vec!["-c".into(), "stty size; echo aster-$ASTER_TEST; exit 3".into()], env: vec![("ASTER_TEST".into(), "ok".into())], cols: 91, rows: 17, ..Default::default() };
    let mut spawned = spawn(&req).expect("spawn");
    let reader = spawned.reader;
    let collector = std::thread::spawn(move || pty_read::collect(reader, |e| e.raw_os_error() == Some(libc::EIO)));
    let _ = spawned.writer.flush();
    assert_eq!((spawned.wait)(), Some(3));
    drop(spawned.pty);
    drop(spawned.writer);
    let out = String::from_utf8_lossy(&collector.join().unwrap().unwrap()).into_owned();
    assert!(out.contains("17 91"), "{out:?}");
    assert!(out.contains("aster-ok"), "{out:?}");
}

#[test]
fn environment_overrides_replace_inherited_variables() {
    let env = environment(&[("HOME".into(), "/x".into())]);
    let homes: Vec<_> = env.iter().filter(|e| e.to_bytes().starts_with(b"HOME=")).collect();
    assert_eq!(homes.len(), 1);
    assert_eq!(homes[0].to_bytes(), b"HOME=/x");
}

fn simulate_shutdown(exit_on: Option<libc::c_int>) -> (Vec<libc::c_int>, Duration) {
    let alive = std::cell::Cell::new(true);
    let mut signals = Vec::new();
    let mut elapsed = Duration::ZERO;
    let mut signal = |sig| {
        signals.push(sig);
        if Some(sig) == exit_on {
            alive.set(false);
        }
    };
    hang_up(&mut signal);
    escalate(|| alive.get(), signal, |interval| {
        assert_eq!(interval, Duration::from_millis(50));
        elapsed += interval;
    });
    (signals, elapsed)
}

#[test]
fn a_group_that_exits_on_hangup_needs_no_escalation() {
    assert_eq!(simulate_shutdown(Some(libc::SIGHUP)), (vec![libc::SIGHUP, libc::SIGCONT], Duration::ZERO));
}

#[test]
fn a_group_that_exits_on_term_is_spared_kill() {
    assert_eq!(simulate_shutdown(Some(libc::SIGTERM)), (vec![libc::SIGHUP, libc::SIGCONT, libc::SIGTERM], TERM_AFTER));
}

#[test]
fn a_surviving_group_receives_kill_after_both_delays() {
    assert_eq!(simulate_shutdown(None), (vec![libc::SIGHUP, libc::SIGCONT, libc::SIGTERM, libc::SIGKILL], TERM_AFTER + KILL_AFTER));
}

#[test]
fn a_shell_that_ignores_hangup_exits_on_term() {
    let req = SpawnRequest { command: "sh".into(), args: vec!["-c".into(), r#"trap "" HUP; printf ready; sleep 30"#.into()], ..Default::default() };
    let mut spawned = spawn(&req).expect("spawn");
    let mut ready = [0; 5];
    spawned.reader.read_exact(&mut ready).expect("shell ready");
    assert_eq!(&ready, b"ready");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send((spawned.wait)()).unwrap());
    spawned.pty.kill();
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).expect("shell exit"), Some(128 + libc::SIGTERM as u32));
}

#[test]
fn closing_after_the_shell_was_reaped_signals_nothing() {
    let req = SpawnRequest { command: "sh".into(), args: vec!["-c".into(), r#"trap "" HUP; sleep 30 & printf ready; exit 0"#.into()], ..Default::default() };
    let mut spawned = spawn(&req).expect("spawn");
    let mut ready = [0; 5];
    spawned.reader.read_exact(&mut ready).expect("shell ready");
    let group = spawned.pty.pid() as libc::pid_t;
    assert_eq!((spawned.wait)(), Some(0));
    assert_eq!(unsafe { libc::kill(-group, 0) }, 0);
    spawned.pty.kill();
    std::thread::sleep(TERM_AFTER + Duration::from_millis(500));
    let alive = unsafe { libc::kill(-group, 0) } == 0;
    unsafe { libc::kill(-group, libc::SIGKILL); }
    assert!(alive);
}

#[test]
fn attaching_after_fork_does_not_duplicate_the_master() {
    let (master, _peer) = std::os::unix::net::UnixStream::pair().unwrap();
    let target = std::fs::read_link(format!("/proc/self/fd/{}", master.as_raw_fd())).unwrap();
    let _attached = attach(master.into(), 42, None);
    let count = std::fs::read_dir("/proc/self/fd").unwrap().flatten()
        .filter_map(|entry| std::fs::read_link(entry.path()).ok())
        .filter(|path| path == &target).count();
    assert_eq!(count, 1);
}

#[test]
fn spawn_reports_exec_failure_before_returning_a_pty() {
    let req = SpawnRequest { command: "/dev/null/missing".into(), ..Default::default() };
    assert!(spawn(&req).is_err());
}

#[test]
fn launch_uses_the_child_search_path() {
    let exe = std::env::current_exe().unwrap();
    let req = SpawnRequest {
        command: exe.file_name().unwrap().to_string_lossy().into_owned(),
        args: vec!["--list".into(), "--exact".into(), "no-tests".into()],
        env: vec![("PATH".into(), exe.parent().unwrap().to_string_lossy().into_owned())],
        ..Default::default()
    };
    assert_eq!((spawn(&req).unwrap().wait)(), Some(0));
}

#[test]
fn immediate_exit_is_reaped_with_its_status() {
    let req = SpawnRequest { command: std::env::current_exe().unwrap().to_string_lossy().into_owned(), args: vec!["--list".into(), "--exact".into(), "no-tests".into()], ..Default::default() };
    let spawned = spawn(&req).unwrap();
    assert_eq!((spawned.wait)(), Some(0));
}

#[test]
fn both_pty_ends_are_close_on_exec_before_fork() {
    let (master, slave) = open_pair(&winsize(80, 24)).unwrap();
    for fd in [master, slave] {
        let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) };
        assert!(flags >= 0 && flags & libc::FD_CLOEXEC != 0);
    }
}

#[test]
fn argument_errors_omit_the_value() {
    assert!(!cstr("private\0value").unwrap_err().message.contains("private"));
}

#[test]
fn parent_pid_ignores_comm_and_rejects_malformed_numbers() {
    assert_eq!(parent_pid(b"341 (x) y\n\xff) S 19 55"), Some(19));
    for stat in [b"1 (x S 1".as_slice(), b"1 (x) S", b"1 (x) S +1", b"1 (x) S 1\xff", b"1 (x) S 4294967296"] {
        assert_eq!(parent_pid(stat), None);
    }
}

#[test]
fn adopt_accepts_non_utf8_comm_and_reaps_once() {
    let req = SpawnRequest {
        command: "/bin/sh".into(),
        args: vec!["-c".into(), "printf 'abc)defghijklmя' > /proc/self/comm; printf ready; read answer; exit 23".into()],
        cols: 80, rows: 24, ..Default::default()
    };
    let mut original = spawn(&req).unwrap();
    let mut ready = [0; 5];
    original.reader.read_exact(&mut ready).unwrap();
    assert_eq!(&ready, b"ready");
    let pid = original.pty.pid();
    let master = original.pty.handover_master().unwrap();
    drop(original);
    assert!(std::fs::read_to_string(format!("/proc/{pid}/stat")).is_err());
    let mut recovered = adopt(master, pid, "").unwrap();
    recovered.writer.write_all(b"done\n").unwrap();
    assert_eq!((recovered.wait)(), Some(23));
    assert_eq!(unsafe { libc::waitpid(pid as i32, std::ptr::null_mut(), libc::WNOHANG) }, -1);
    assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ECHILD));
}

#[test]
fn closing_frees_a_writer_stuck_on_input_nobody_reads() {
    let script = "stty raw -echo; setsid sleep 30 & echo $!; exec sleep 30";
    let req = SpawnRequest { command: "sh".into(), args: vec!["-c".into(), script.into()], ..Default::default() };
    let mut spawned = spawn(&req).expect("spawn");
    let mut line = Vec::new();
    let mut byte = [0; 1];
    while byte[0] != b'\n' {
        spawned.reader.read_exact(&mut byte).expect("holder pid");
        line.push(byte[0]);
    }
    let holder: libc::pid_t = String::from_utf8_lossy(&line).trim().parse().expect("pid");
    let mut writer = spawned.writer;
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || { let _ = done.send(writer.write_all(&vec![b'a'; 1 << 20])); });
    let blocked = finished.recv_timeout(Duration::from_millis(500)).is_err();
    spawned.pty.kill();
    let released = finished.recv_timeout(Duration::from_secs(3));
    unsafe { libc::kill(holder, libc::SIGKILL); }
    let _ = (spawned.wait)();
    assert!(blocked);
    assert_eq!(released.expect("the writer returns").unwrap_err().kind(), std::io::ErrorKind::BrokenPipe);
}
