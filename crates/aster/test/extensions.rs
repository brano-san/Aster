use super::*;

#[test]
fn missing_command_and_stopped_host_report_to_the_originating_window() {
    #[cfg(windows)]
    use aster_platform_windows::Windows as Native;
    #[cfg(target_os = "linux")]
    use aster_platform_linux::Linux as Native;
    let (tx, rx) = unbounded();
    let (host, worker) = Host::start::<Native>(None, move |event| tx.send(event).unwrap()).unwrap();
    let request = || Request::Run { extension: "missing".into(), command: "run".into(), title: String::new(), cwd: None, cwd_pid: None };
    host.send(2, request());
    assert!(matches!(rx.recv_timeout(std::time::Duration::from_secs(5)), Ok(Event::CommandFailed(2, CommandError::Missing))));
    drop(host);
    drop(worker);
    let (input, pending) = unbounded();
    drop(pending);
    let (post, events) = unbounded();
    Host(input, Arc::new(move |event| post.send(event).unwrap())).send(3, request());
    assert!(matches!(events.try_recv(), Ok(Event::CommandFailed(3, CommandError::Stopped))));
}

fn archive(version: &str) -> Vec<u8> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, text) in [("extension.toml", format!("id='hello'\nname='Hello'\nversion='{version}'\npermissions=['pane.output']\n")), ("readme.txt", "text".into())] {
        zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

struct Installation {
    data: crate::test_dir::TestDir,
    updates: Sender<(String, u64, Update)>,
    _events: crossbeam_channel::Receiver<(String, u64, Update)>,
    state: State,
}

impl Installation {
    fn new(name: &str) -> Self {
        let (updates, _events) = unbounded();
        Self { data: crate::test_dir::TestDir::new(name), updates, _events, state: State::default() }
    }

    fn root(&self) -> PathBuf { self.data.join("extensions") }

    fn scan(&mut self) { self.state.reconcile::<crate::Native>(Some(&self.root()), &self.updates); }

    fn install(&mut self, version: &str) -> Result<(), String> {
        let result = self.state.install(Some(&self.root()), &archive(version), None).map_err(|error| error.message());
        self.scan();
        result
    }

    fn remove(&mut self) -> Result<(), String> {
        let result = self.state.remove(Some(&self.root()), "hello").map_err(|error| error.message());
        self.scan();
        result
    }

    fn decide(&mut self, allow: bool) {
        let grant = (&self.state.mounted["hello"].installed.manifest).into();
        self.state.decide(Some(&self.root()), grant, allow).map_err(|error| error.message()).unwrap();
        self.scan();
    }

    fn permission(&self) -> Option<Status> { self.state.mounted["hello"].permission_status.clone() }

    fn leftovers(&self) -> Vec<String> {
        fs::read_dir(self.root()).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).filter(|name| name.starts_with(STAGING_PREFIX)).collect()
    }
}

#[test]
fn removed_extension_takes_its_permissions_with_it() {
    for (allow, status) in [(true, None), (false, Some(Status::Revoked))] {
        let mut hello = Installation::new("extension-grant");
        hello.install("1.0").unwrap();
        assert_eq!(hello.permission(), Some(Status::NeedsPermission));
        hello.decide(allow);
        assert_eq!(hello.permission(), status);
        hello.remove().unwrap();
        assert!(hello.leftovers().is_empty() && hello.state.errors.is_empty());
        hello.install("1.0").unwrap();
        assert_eq!(hello.permission(), Some(Status::NeedsPermission));
        hello.decide(allow);
        hello.install("2.0").unwrap();
        hello.remove().unwrap();
        hello.install("1.0").unwrap();
        assert_eq!(hello.permission(), Some(Status::NeedsPermission));
    }
}

#[cfg(windows)]
#[test]
fn removal_blocked_by_an_open_file_leaves_the_extension_whole() {
    use std::os::windows::fs::OpenOptionsExt;
    let mut hello = Installation::new("extension-open");
    hello.install("1.0").unwrap();
    hello.decide(true);
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(hello.root().join("hello/readme.txt")).unwrap();
    assert!(hello.remove().is_err());
    assert_eq!(hello.permission(), None);
    assert!(hello.state.errors.is_empty() && hello.leftovers().is_empty());
    assert!(hello.root().join("hello/extension.toml").exists());
    drop(held);
    hello.remove().unwrap();
    hello.install("1.0").unwrap();
    assert_eq!(hello.permission(), Some(Status::NeedsPermission));
}

#[test]
fn interrupted_removals_are_finished_or_replaced_by_an_installation() {
    let mut hello = Installation::new("extension-remnant");
    hello.install("1.0").unwrap();
    let staged = hello.root().join(format!("{REMOVED_PREFIX}1-1"));
    fs::create_dir(&staged).unwrap();
    fs::rename(hello.root().join("hello"), staged.join("original")).unwrap();
    hello.scan();
    assert!(!staged.exists() && hello.state.mounted.is_empty() && hello.state.errors.is_empty());
    let folder = hello.root().join("hello");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("notes.txt"), "mine").unwrap();
    hello.scan();
    assert_eq!(hello.state.errors.len(), 1);
    hello.install("1.0").unwrap();
    assert!(hello.state.errors.is_empty() && !folder.join("notes.txt").exists());
    let kept = hello.leftovers();
    assert_eq!(kept.len(), 1);
    assert_eq!(fs::read_to_string(hello.root().join(&kept[0]).join("original/notes.txt")).unwrap(), "mine");
    assert!(hello.install("1.0").is_err());
}
