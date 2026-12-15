use super::*;

#[test]
fn silent_command_fixture() {
    if std::env::var_os("ASTER_TEST_SILENT_CHILD").is_some() {
        let _ = io::stdin().read_exact(&mut [0]);
    }
}

#[test]
fn cancellation_after_spawn_reaps_silent_child_and_interrupts_readers() {
    let (input, _writer) = io::pipe().unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.arg("--exact").arg("command_output::tests::silent_command_fixture").env("ASTER_TEST_SILENT_CHILD", "1").stdin(input);
    let started = std::cell::Cell::new(false);
    let result = within(Duration::from_secs(30), move || started.replace(true), || run::<crate::Native>(command));
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
}

#[test]
fn inherited_writer_does_not_pin_a_reader_and_limits_are_distinct() {
    let (reader, _inherited) = io::pipe().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = crate::Native::child_pipe(reader).unwrap().spawn(move |reader| {
        let _ = read(reader, false);
        tx.send(()).unwrap();
    }).unwrap();
    drop(worker);
    rx.try_recv().unwrap();
    let mut diagnostic = io::repeat(7).take(65536);
    assert_eq!(read(&mut diagnostic, true).unwrap().len(), 8192);
    assert_eq!(diagnostic.limit(), 0);
    assert_eq!(read(&mut io::repeat(7), false).unwrap_err().kind(), io::ErrorKind::FileTooLarge);
    assert!(check().is_ok());
}
