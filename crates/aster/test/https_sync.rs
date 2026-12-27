use super::*;
use std::cell::RefCell;

#[test]
fn conditional_updates_report_the_current_etag_after_a_precondition_failure() {
    let methods = RefCell::new(Vec::new());
    let transport = |method: &str, fields: Headers, body: &[u8]| {
        methods.borrow_mut().push(method.to_owned());
        if method == "PUT" {
            assert!(fields.contains(&("If-Match".into(), "\"old\"".into())));
            assert_eq!(body, b"local");
            Ok((412, vec![], vec![]))
        } else { Ok((200, vec![("ETag".into(), "\"new\"".into())], b"remote".to_vec())) }
    };
    assert_eq!(write(&transport, "local", Some("\"old\"")), Err(Issue::HttpConflict(Some("\"new\"".into()))));
    assert_eq!(*methods.borrow(), ["PUT","GET"]);
    assert_eq!(write(&|_, h, _| {
        assert!(h.contains(&("If-None-Match".into(), "*".into())));
        Ok((201, vec![("etag".into(), "\"created\"".into())], vec![]))
    }, "new", None).unwrap().as_deref(), Some("\"created\""));
    assert!(etag(&vec![("etag".into(), "W/\"weak\"".into())]).is_none());
}

#[test]
fn a_conflict_without_a_strong_tag_does_not_probe_with_a_put() {
    let fixture = Fixture::new("weak-conflict");
    fixture.set_remote(0.9);
    for tag in [None, Some("W/\"weak\"")] {
        let methods = RefCell::new(Vec::new());
        let report = exchange(&fixture.config(), &Mutex::default(), "Desk", &fixture.prefs, Operation::Automatic, |method, _, _| {
            methods.borrow_mut().push(method.to_owned());
            let headers = tag.map(|value| ("ETag".into(), value.into())).into_iter().collect();
            Ok((200, headers, fixture.stored.borrow().as_ref().unwrap().0.as_bytes().to_vec()))
        });
        assert!(matches!(report, Err(Issue::HttpConflict(None))));
        assert_eq!(*methods.borrow(), ["GET"]);
    }
}

#[test]
fn a_probe_checks_the_version_even_if_the_server_ignores_if_none_match() {
    let fixture = Fixture::new("probe-race");
    fixture.set_remote(0.8);
    let report = exchange(&fixture.config(), &Mutex::default(), "Desk", &fixture.prefs, Operation::Automatic, |method, headers, body| {
        let (snapshot, version) = fixture.stored.borrow().clone().unwrap();
        let tag = format!("\"{version}\"");
        if method == "GET" {
            fixture.set_remote(0.9);
            return Ok((200, vec![("ETag".into(), tag)], snapshot.into_bytes()));
        }
        assert!(headers.contains(&("If-None-Match".into(), "*".into())));
        if headers.iter().any(|(name, value)| name == "If-Match" && *value != tag) { return Ok((412, vec![], vec![])); }
        fixture.store(String::from_utf8(body.to_vec()).unwrap());
        Ok((200, vec![], vec![]))
    });
    assert_eq!(report.err(), Some(Issue::HttpConflict(Some("\"1\"".into()))));
    assert_eq!((fixture.local(), fixture.remote()), (0.4, 0.9));
}

#[test]
fn sync_rejections_keep_their_kind_until_display() {
    assert!(matches!(read(&|_, _, _| Ok((200, vec![], vec![255]))), Err(Issue::Encoding)));
    assert!(matches!(read(&|_, _, _| Ok((403, vec![], vec![]))), Err(Issue::Http(403))));
}

#[test]
fn failed_token_clear_is_reported() {
    let result = write_token("https://sync.example/config", String::new(), |_| false, |_, _| unreachable!());
    assert_eq!(result, Err(Issue::CredentialWrite));
}

#[test]
fn cancelled_https_upload_does_not_resume_when_target_returns() {
    use std::{rc::Rc, cell::Cell, time::Duration};
    let dir = crate::test_dir::TestDir::new("cancel-https");
    let path = dir.join("config.toml");
    let mut config = aster_core::config::Config::default();
    config.sync.backend = sync::Backend::Https;
    config.sync.url = "https://sync.example/config".into();
    config.sync.automatic = true;
    let original = config.to_text();
    std::fs::write(&path, &original).unwrap();
    let access = Mutex::default();
    for stop in ["GET", "PUT", ""] {
        let cancelled = Rc::new(Cell::new(false));
        let flag = cancelled.clone();
        let calls = RefCell::new(Vec::new());
        let reply = crate::command_output::within(Duration::from_secs(30), move || flag.get(), || {
            exchange(&path, &access, "local", &config.sync, Operation::Automatic, |method, _, _| {
                calls.borrow_mut().push(method.to_owned());
                if method == stop { cancelled.set(true); }
                if method == "GET" { Ok((404, vec![], vec![])) }
                else { Ok((201, vec![("etag".into(), "\"updated\"".into())], vec![])) }
            })
        });
        if stop == "GET" { assert_eq!(calls.borrow().len(), 1); }
        if stop.is_empty() { assert!(reply.is_ok()); }
        else {
            assert!(matches!(reply, Err(Issue::Changed | Issue::Transport)));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
            assert!(!dir.join(format!("sync-https-{}.json", digest(&config.sync.url))).exists());
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Answer { Normal, Lost, Refused }

struct Fixture {
    dir: crate::test_dir::TestDir,
    prefs: Preferences,
    stored: RefCell<Option<(String, u32)>>,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let dir = crate::test_dir::TestDir::new(name);
        let prefs = Preferences { backend: sync::Backend::Https, url: "https://sync.example/config".into(), name: "Shared".into(),
            parts: vec![sync::Part::Appearance], automatic: true, ..Default::default() };
        let fixture = Self { dir, prefs, stored: RefCell::new(None) };
        let mut config = aster_core::config::Config { sync: fixture.prefs.clone(), ..Default::default() };
        config.appearance.opacity = 0.4;
        std::fs::write(fixture.config(), config.to_text()).unwrap();
        fixture
    }

    fn config(&self) -> std::path::PathBuf { self.dir.join("config.toml") }

    fn state(&self) -> std::path::PathBuf { self.dir.join(format!("sync-https-{}.json", digest(&self.prefs.url))) }

    fn set_local(&self, opacity: f32) {
        let mut config = aster_core::config::Config::parse(&std::fs::read_to_string(self.config()).unwrap()).unwrap();
        config.appearance.opacity = opacity;
        std::fs::write(self.config(), config.to_text()).unwrap();
    }

    fn save_prefs(&self) {
        let mut config = aster_core::config::Config::parse(&std::fs::read_to_string(self.config()).unwrap()).unwrap();
        config.sync = self.prefs.clone();
        std::fs::write(self.config(), config.to_text()).unwrap();
    }

    fn local(&self) -> f32 {
        aster_core::config::Config::parse(&std::fs::read_to_string(self.config()).unwrap()).unwrap().appearance.opacity
    }

    fn set_remote(&self, opacity: f32) {
        let text = sync::extract_at(&format!("[appearance]\nopacity = {opacity}\n"), &self.prefs.parts, "Laptop", 7).unwrap();
        self.store(text);
    }

    fn store(&self, text: String) {
        let mut stored = self.stored.borrow_mut();
        let version = stored.as_ref().map_or(1, |(_, version)| version + 1);
        *stored = Some((text, version));
    }

    fn remote(&self) -> f32 {
        let text = sync::merge("", &self.stored.borrow().as_ref().unwrap().0, &self.prefs.parts).unwrap();
        aster_core::config::Config::parse(&text).unwrap().appearance.opacity
    }

    fn sync(&self, operation: Operation, answer: Answer) -> Result<Report, Issue> {
        exchange(&self.config(), &Mutex::default(), "Desk", &self.prefs, operation, |method, headers, body| {
            let tag = self.stored.borrow().as_ref().map(|(_, version)| format!("\"{version}\""));
            let fields = |tag: Option<String>| tag.map(|tag| ("ETag".to_owned(), tag)).into_iter().collect();
            if method == "GET" {
                let text = self.stored.borrow().as_ref().map(|(text, _)| text.clone().into_bytes());
                return Ok(text.map_or((404, vec![], vec![]), |text| (200, fields(tag), text)));
            }
            let expected = headers.iter().find(|(name, _)| name == "If-Match").map(|(_, value)| value.clone());
            if expected != tag || tag.is_some() && headers.contains(&("If-None-Match".into(), "*".into())) { return Ok((412, vec![], vec![])); }
            if answer == Answer::Refused { return Ok((500, vec![], vec![])); }
            self.store(String::from_utf8(body.to_vec()).unwrap());
            if answer == Answer::Lost { return Err(Issue::Transport); }
            Ok((200, fields(self.stored.borrow().as_ref().map(|(_, version)| format!("\"{version}\""))), vec![]))
        })
    }

    fn automatic(&self) -> Result<Report, Issue> { self.sync(Operation::Automatic, Answer::Normal) }
}

#[test]
fn an_automatic_change_of_the_target_does_not_replace_the_remote() {
    for case in ["same target", "another name", "fewer parts", "no target in the state"] {
        let mut fixture = Fixture::new("https-parts");
        fixture.prefs.parts.push(sync::Part::Profiles);
        fixture.save_prefs();
        fixture.automatic().unwrap();
        assert!(fixture.automatic().unwrap().saved.is_none());
        match case {
            "another name" => fixture.prefs.name = "Other".into(),
            "fewer parts" => fixture.prefs.parts.truncate(1),
            "no target in the state" => {
                let base: Baseline = load(&fixture.state()).unwrap().unwrap().unwrap();
                std::fs::write(fixture.state(), serde_json::json!({ "local": base.local, "tag": base.tag }).to_string()).unwrap();
            }
            _ => {}
        }
        fixture.save_prefs();
        fixture.set_local(0.5);
        let result = fixture.automatic();
        let known = matches!(case, "same target" | "fewer parts");
        if known { result.unwrap(); } else { assert_eq!(result.err(), Some(Issue::HttpConflict(Some("\"1\"".into()))), "{case}"); }
        assert_eq!((fixture.local(), fixture.remote()), (0.5, if known { 0.5 } else { 0.4 }), "{case}");
    }
}

#[test]
fn an_upload_whose_answer_was_lost_is_recognized_as_our_own() {
    for (synced_before, refused, manual) in [(false, false, false), (true, false, false), (true, true, false), (true, true, true)] {
        let case = format!("synced before {synced_before}, refused {refused}, manual {manual}");
        let fixture = Fixture::new("https-lost");
        if synced_before { fixture.automatic().unwrap(); }
        fixture.set_local(0.5);
        assert!(matches!(fixture.sync(Operation::Automatic, Answer::Lost), Err(Issue::Transport)), "{case}");
        assert_eq!(fixture.remote(), 0.5);
        fixture.set_local(0.6);
        let upload = || if manual { Operation::Upload { name: "Shared".into(), new: false } } else { Operation::Automatic };
        if refused { assert_eq!(fixture.sync(upload(), Answer::Refused).err(), Some(Issue::Http(500)), "{case}"); }
        let report = fixture.sync(upload(), Answer::Normal).unwrap();
        assert!(report.saved.is_some() && !report.applied, "{case}");
        assert_eq!((fixture.local(), fixture.remote()), (0.6, 0.6), "{case}");
        assert!(fixture.automatic().unwrap().saved.is_none(), "{case}");
        fixture.set_remote(0.8);
        assert!(fixture.automatic().unwrap().applied, "{case}");
        assert_eq!(fixture.local(), 0.8, "{case}");
    }
}

#[test]
fn a_change_from_another_machine_after_a_lost_answer_is_still_a_question() {
    let fixture = Fixture::new("https-other");
    fixture.automatic().unwrap();
    fixture.set_local(0.5);
    assert!(fixture.sync(Operation::Automatic, Answer::Lost).is_err());
    fixture.set_remote(0.8);
    fixture.set_local(0.6);
    for _ in 0..2 { assert_eq!(fixture.automatic().err(), Some(Issue::HttpConflict(Some("\"3\"".into())))); }
    assert_eq!((fixture.local(), fixture.remote()), (0.6, 0.8));
}

#[test]
fn a_damaged_baseline_ends_in_a_comparison_or_a_question() {
    let damages: [&[u8]; 4] = [b"", b"{", b"{}", b"\xff\xfe"];
    for damage in damages {
        let fixture = Fixture::new("https-damaged");
        fixture.automatic().unwrap();
        std::fs::write(fixture.state(), damage).unwrap();
        fixture.automatic().unwrap();
        assert!(fixture.automatic().unwrap().saved.is_none());

        fixture.set_remote(0.8);
        std::fs::write(fixture.state(), damage).unwrap();
        for changed in [0.4, 0.6] {
            fixture.set_local(changed);
            for operation in [Operation::Automatic, Operation::Upload { name: "Shared".into(), new: false }] {
                assert_eq!(fixture.sync(operation, Answer::Normal).err(), Some(Issue::HttpConflict(Some("\"2\"".into()))));
                assert_eq!((fixture.local(), fixture.remote()), (changed, 0.8));
            }
        }
        fixture.sync(Operation::KeepLocal(Some("\"2\"".into())), Answer::Normal).unwrap();
        assert_eq!((fixture.local(), fixture.remote()), (0.6, 0.6));
        assert!(fixture.automatic().unwrap().saved.is_none());
    }
}

#[test]
fn the_first_https_pass_with_a_section_list_asks_only_about_a_real_difference() {
    for (remote, conflict) in [(None, false), (Some("[appearance]\nopacity = 0.8\n[colors]\n"), false), (Some("[appearance]\nopacity = 0.8\n[font]\nthicken = false\nfaint-opacity = 0.5\n"), true)] {
        let fixture = Fixture::new("https-sections");
        let mut config = aster_core::config::Config::parse(&std::fs::read_to_string(fixture.config()).unwrap()).unwrap();
        config.font.thicken = true;
        std::fs::write(fixture.config(), config.to_text()).unwrap();
        let old = sync::extract_at(&config.to_text(), &fixture.prefs.parts, "", 0).unwrap();
        fixture.store(old.clone());
        let base = Baseline { tag: Some("\"1\"".into()), local: digest(&old), target: target(&fixture.prefs), saved: Some(3), sections: None, place: String::new(), known: Default::default(), refused: false };
        save(&fixture.state(), &base).unwrap();
        let laptop = |text: &str| sync::Plan::new(text, Some(sync::Snapshot { text: &old, id: "\"1\"" }), &fixture.prefs.parts, Some(sync::Base { sections: None, snapshot: "\"1\"" }), None, "laptop").unwrap().snapshot("Laptop", 10).unwrap();
        if let Some(remote) = remote { fixture.store(laptop(remote)); }
        let result = fixture.automatic();
        assert_eq!(result.is_err(), conflict);
        let config = aster_core::config::Config::parse(&std::fs::read_to_string(fixture.config()).unwrap()).unwrap();
        assert!(config.font.thicken);
        assert_eq!(config.appearance.opacity, if remote.is_some() && !conflict { 0.8 } else { 0.4 });
        if remote.is_none() { assert!(fixture.stored.borrow().as_ref().unwrap().0.contains("thicken")); }
        if !conflict { assert!(fixture.automatic().unwrap().saved.is_none()); }
    }
}

#[test]
fn a_section_that_cannot_be_sent_does_not_fail_every_pass_until_it_is_edited() {
    let font = |fixture: &Fixture, opacity: f32| {
        let mut config = aster_core::config::Config::parse(&std::fs::read_to_string(fixture.config()).unwrap()).unwrap();
        config.font.faint_opacity = opacity;
        std::fs::write(fixture.config(), config.to_text()).unwrap();
    };
    for (server, tag, status) in [("no tag", None, 200), ("weak tag", Some("W/"), 200), ("read only", Some(""), 405), ("forbidden", Some(""), 403)] {
        let fixture = Fixture::new("https-download-only");
        font(&fixture, 0.3);
        fixture.set_remote(0.8);
        let puts = std::cell::Cell::new(0);
        let sync = |operation| exchange(&fixture.config(), &Mutex::default(), "Desk", &fixture.prefs, operation, |method, _, _| {
            if method == "PUT" {
                puts.set(puts.get() + 1);
                return Ok((status, vec![], vec![]));
            }
            let (text, version) = fixture.stored.borrow().clone().unwrap();
            Ok((200, tag.map(|tag| ("ETag".to_owned(), format!("{tag}\"{version}\""))).into_iter().collect(), text.into_bytes()))
        });
        let error = Some(if status == 200 { Issue::StrongTag } else { Issue::Http(status) });
        sync(Operation::Download("Shared".into())).unwrap();
        for _ in 0..3 { assert_eq!(sync(Operation::Automatic).err(), None, "{server}"); }
        assert_eq!(puts.get(), i32::from(status != 200), "{server}");
        fixture.set_remote(0.6);
        for _ in 0..3 { assert_eq!(sync(Operation::Automatic).err(), None, "{server}"); }
        assert_eq!((fixture.local(), puts.get()), (0.6, 2 * i32::from(status != 200)), "{server}");
        font(&fixture, 0.4);
        for _ in 0..2 { assert_eq!(sync(Operation::Automatic).err(), error, "{server}: an edit"); }
        font(&fixture, 0.3);
        assert_eq!(sync(Operation::Automatic).err(), None, "{server}: the edit is taken back");
        if status != 200 {
            let sent = puts.get();
            let mut state: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(fixture.state()).unwrap()).unwrap();
            state["saved"] = (state["saved"].as_u64().unwrap() - 3600).into();
            std::fs::write(fixture.state(), state.to_string()).unwrap();
            for _ in 0..3 { assert_eq!(sync(Operation::Automatic).err(), None, "{server}: an hour later"); }
            assert_eq!(puts.get(), sent + 1, "{server}: an hour later");
            fixture.set_local(0.5);
            assert_eq!(sync(Operation::Automatic).err(), error, "{server}: an edit of an agreed section");
        }
    }
}

#[test]
fn the_previous_version_reads_the_state() {
    #[derive(Deserialize)]
    struct Previous { tag: Option<String>, local: String, target: String, saved: Option<u64> }
    let fixture = Fixture::new("https-previous");
    fixture.automatic().unwrap();
    let state: Previous = load(&fixture.state()).unwrap().unwrap().unwrap();
    assert!(state.tag.as_deref() == Some("\"1\"") && !state.local.is_empty() && state.target == target(&fixture.prefs) && state.saved.is_some());
}
