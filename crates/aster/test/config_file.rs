use super::*;
use std::path::PathBuf;

use crate::test_dir::TestDir as ConfigDir;

impl ConfigDir {
    fn file(&self) -> PathBuf {
        self.join("config.toml")
    }
}

#[test]
fn welcome_is_requested_only_by_the_reader_that_created_the_config() {
    let dir = ConfigDir::new("first-run");
    let path = dir.file();
    let (first, created) = read_initial(&path).unwrap();
    assert!(created);
    assert_eq!(read_initial(&path).unwrap(), (first, false));
}

#[test]
fn stale_settings_and_vault_updates_preserve_each_others_changes() {
    let dir = ConfigDir::new("merge");
    let path = dir.file();
    let mut settings = Config::default();
    let mut access = ConfigAccess::default();
    access.save_settings(&path, &mut settings, "", None).unwrap();
    access.save_vault(&path, "", "first", None).unwrap();
    settings.vault.remember_minutes = 35;
    access.save_settings(&path, &mut settings, "", None).unwrap();
    access.save_vault(&path, "first", "second", None).unwrap();
    assert!(access.save_vault(&path, "first", "", None).is_err());
    let saved = access.load(&path).unwrap();
    assert_eq!(saved.vault.remember_minutes, 35);
    assert_eq!(saved.vault.sealed, "second");
}

#[test]
fn unreadable_config_is_preserved_after_failed_writes() {
    let dir = ConfigDir::new("invalid");
    let path = dir.file();
    fs::write(&path, "[invalid").unwrap();
    let mut access = ConfigAccess::default();
    assert!(access.save_vault(&path, "", "new", None).is_err());
    assert!(access.save_settings(&path, &mut Config::default(), "", None).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"[invalid");
}

#[test]
fn future_config_is_preserved_by_settings_and_vault_writes() {
    let dir = ConfigDir::new("future-version");
    let path = dir.file();
    let original = "version = 50\nfuture = true\n[vault]\nsealed = 'current'\n";
    fs::write(&path, original).unwrap();
    let mut access = ConfigAccess::default();
    assert!(access.load(&path).unwrap().read_only());
    assert_eq!(access.save_vault(&path, "current", "new", None).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(access.save_settings(&path, &mut Config::default(), "", None).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
}

#[test]
fn raw_save_repairs_invalid_toml_and_retains_user_formatting() {
    let dir = ConfigDir::new("raw-repair");
    let path = dir.file();
    let broken = "[terminal]\nfont-size = ]";
    fs::write(&path, broken).unwrap();
    let repaired = "# user layout\nversion = 1\n\n[terminal]\nfont-size = 19\n";
    let access = ConfigAccess::default();
    let config = access.save_raw(&path, Some(broken), repaired).unwrap();
    assert_eq!(config.terminal.font_size, 19.0);
    assert_eq!(fs::read_to_string(&path).unwrap(), repaired);
    assert!(access.save_raw(&path, Some(repaired), broken).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), repaired);
}

#[test]
fn raw_save_cannot_overwrite_a_changed_or_newer_file() {
    let dir = ConfigDir::new("raw-conflict");
    let path = dir.file();
    let old = "version = 1\n";
    let new = "version = 1\n[appearance]\nopacity = 0.6";
    fs::write(&path, new).unwrap();
    let access = ConfigAccess::default();
    assert_eq!(access.save_raw(&path, Some(old), old).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read_to_string(&path).unwrap(), new);
    let future = "version = 50\n";
    fs::write(&path, future).unwrap();
    assert_eq!(access.save_raw(&path, Some(future), old).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(fs::read_to_string(&path).unwrap(), future);
}

#[test]
fn atomic_replacement_rechecks_the_staged_source_before_installing_it() {
    let dir = ConfigDir::new("staged-source");
    let path = dir.file();
    fs::write(&path, "version = 42\n").unwrap();
    let rejected = write_text(&path, "version = 1\n", Some(Some("version = 1\n"))).unwrap_err();
    assert_eq!(rejected.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read_to_string(&path).unwrap(), "version = 42\n");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
}

#[test]
fn vault_writes_preserve_the_raw_document_around_the_seal() {
    let dir = ConfigDir::new("raw-vault");
    let path = dir.file();
    let mut access = ConfigAccess::default();
    for original in [
        "version = 1\n# retained\ncustom = 17\n[vault]\nremember-minutes = 30\n",
        "version = 1\n# retained\nvault = { remember-minutes = 30 }\ncustom = 17\n",
        "version = 1\n# retained\nvault.remember-minutes = 30\ncustom = 17\n",
    ] {
        fs::write(&path, original).unwrap();
        access.save_vault(&path, "", "first", None).unwrap();
        access.save_vault(&path, "first", "second", None).unwrap();
        let source = fs::read_to_string(&path).unwrap();
        assert!(source.contains("# retained"));
        assert!(source.contains("custom = 17"));
        assert!(source.starts_with("version = 1\n"));
        let cfg = access.load(&path).unwrap();
        assert_eq!(cfg.vault.sealed, "second");
        assert_eq!(cfg.vault.remember_minutes, 30);
    }
}

#[test]
fn disk_diagnostics_include_location_without_echoing_the_config_line() {
    let dir = ConfigDir::new("diagnostic");
    let path = dir.file();
    fs::write(&path, "[terminal]\nfont-size = ] # private value\n").unwrap();
    let message = ConfigAccess::default().load(&path).unwrap_err().to_string();
    assert!(message.contains("Line 2, column 13"), "{message}");
    assert!(!message.contains("private value"));
}

#[test]
fn showing_defaults_refreshes_a_separate_file_and_preserves_the_active_config() {
    let dir = ConfigDir::new("defaults");
    let path = dir.file();
    let original = "[terminal]\nfont-size = 23";
    fs::write(&path, original).unwrap();
    let defaults = dir.join("defaults.toml");
    fs::write(&defaults, "old").unwrap();
    assert_eq!(write_defaults(&dir).unwrap(), defaults);
    assert_eq!(fs::read_to_string(&defaults).unwrap(), Config::defaults_text());
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    fs::remove_file(defaults).unwrap();
}

#[test]
fn encrypted_config_round_trips_rekeys_and_returns_to_toml() {
    let dir = ConfigDir::new("encrypted");
    let path = dir.file();
    let sealed = aster_vault::Vault::default().seal("old");
    let mut config = Config::default();
    config.terminal.open_on_start = false;
    let mut access = ConfigAccess::default();
    access.save_settings(&path, &mut config, &sealed, None).unwrap();
    access.set_encryption(&path, &sealed, "old", true).unwrap();
    let encrypted = fs::read_to_string(&path).unwrap();
    assert!(aster_vault::config::is_encrypted(&encrypted));
    assert!(!encrypted.contains("open-on-start"));
    let envelope: serde_json::Value = serde_json::from_str(&encrypted).unwrap();
    let encrypted = format!(" \r\n{}", serde_json::to_string_pretty(&envelope).unwrap().replace('\n', "\r\n"));
    fs::write(&path, &encrypted).unwrap();
    let mut reopened = ConfigAccess::default();
    assert!(reopened.unlock(&path, "wrong").is_err());
    assert!(reopened.save_settings(&path, &mut Config::default(), "", None).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), encrypted);
    let mut loaded = reopened.unlock(&path, "old").unwrap();
    assert!(!loaded.terminal.open_on_start);
    loaded.vault.remember_minutes = 9;
    reopened.save_settings(&path, &mut loaded, &sealed, None).unwrap();
    assert!(aster_vault::config::is_encrypted(&fs::read_to_string(&path).unwrap()));
    let next = aster_vault::Vault::default().seal("new");
    reopened.save_vault(&path, &sealed, &next, Some("new")).unwrap();
    let mut restarted = ConfigAccess::default();
    assert!(restarted.unlock(&path, "old").is_err());
    let config = restarted.unlock(&path, "new").unwrap();
    assert_eq!(config.vault.remember_minutes, 9);
    assert_eq!(config.vault.sealed, next);
    restarted.set_encryption(&path, &next, "new", false).unwrap();
    let clear = fs::read_to_string(&path).unwrap();
    assert!(!aster_vault::config::is_encrypted(&clear));
    assert_eq!(Config::parse(&clear).unwrap().vault.remember_minutes, 9);
}

#[test]
fn raw_editor_loads_plaintext_only_after_unlock_and_saves_ciphertext() {
    let dir = ConfigDir::new("raw-encrypted");
    let path = dir.file();
    let sealed = Vault::default().seal("master");
    let mut access = ConfigAccess::default();
    access.save_settings(&path, &mut Config::default(), &sealed, None).unwrap();
    access.set_encryption(&path, &sealed, "master", true).unwrap();

    let mut reopened = ConfigAccess::default();
    assert_eq!(reopened.load_document(&path).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    reopened.unlock(&path, "master").unwrap();
    let (original, config) = reopened.load_document(&path).unwrap();
    assert!(config.unwrap().vault.encrypt_config);
    let edited = format!("# retained\n{original}\n[terminal]\nfont-size = 19\n");
    let config = reopened.save_raw(&path, Some(&original), &edited).unwrap();
    assert_eq!(config.terminal.font_size, 19.0);
    let encrypted = fs::read_to_string(&path).unwrap();
    assert!(is_encrypted(&encrypted));
    assert!(!encrypted.contains("retained"));
    let (current, _) = reopened.load_document(&path).unwrap();
    assert_eq!(current, edited);
    assert_eq!(reopened.save_raw(&path, Some(&original), &edited).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    let without_vault = "version = 1\n";
    assert_eq!(reopened.save_raw(&path, Some(&edited), without_vault).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(fs::read_to_string(&path).unwrap(), encrypted);
}

#[test]
fn encrypted_future_config_cannot_be_overwritten_or_unprotected() {
    let dir = ConfigDir::new("future-encrypted");
    let path = dir.file();
    let sealed = Vault::default().seal("master");
    let cipher = ConfigCipher::new("master");
    let original = format!("version = 50\n[vault]\nsealed = '{sealed}'\n");
    let encrypted = cipher.encrypt(&original);
    fs::write(&path, &encrypted).unwrap();
    let mut access = ConfigAccess::default();
    assert!(access.unlock(&path, "master").unwrap().read_only());
    assert_eq!(access.save_raw(&path, Some(&original), "version = 1\n").unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(access.save_vault(&path, &sealed, "", None).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(access.save_settings(&path, &mut Config::default(), &sealed, None).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert!(access.set_encryption(&path, &sealed, "master", false).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), encrypted);
}

#[test]
fn cancelled_startup_keeps_the_encrypted_file_byte_for_byte() {
    let dir = ConfigDir::new("skip-encrypted");
    let path = dir.file();
    let sealed = aster_vault::Vault::default().seal("master");
    let mut access = ConfigAccess::default();
    access.save_settings(&path, &mut Config::default(), &sealed, None).unwrap();
    access.set_encryption(&path, &sealed, "master", true).unwrap();
    let encrypted = fs::read_to_string(&path).unwrap();
    let mut startup = ConfigAccess::default();
    startup.unlock(&path, "master").unwrap();
    startup.skip();
    assert!(startup.save_settings(&path, &mut Config::default(), "", None).is_err());
    assert!(startup.save_vault(&path, &sealed, "", None).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), encrypted);
}

#[test]
fn concurrent_settings_save_cannot_overwrite_a_new_encrypted_config() {
    let dir = ConfigDir::new("lock");
    let path = dir.file();
    let sealed = Vault::default().seal("master");
    let access = ConfigAccess::default();
    access.save_settings(&path, &mut Config::default(), &sealed, None).unwrap();
    let lock = lock_config(&path).unwrap();
    let (started, start) = std::sync::mpsc::channel();
    let (finished, finish) = std::sync::mpsc::channel();
    let other_path = path.clone();
    let other = std::thread::spawn(move || {
        started.send(()).unwrap();
        let result = ConfigAccess::default().save_settings(&other_path, &mut Config::default(), "", None);
        finished.send(result).unwrap();
    });
    start.recv().unwrap();
    assert!(matches!(finish.recv_timeout(std::time::Duration::from_millis(100)), Err(std::sync::mpsc::RecvTimeoutError::Timeout)));
    let mut config = access.load(&path).unwrap();
    config.vault.encrypt_config = true;
    let cipher = ConfigCipher::new("master");
    let current = fs::read_to_string(&path).unwrap();
    write_config(&path, &config, Some(&cipher), Some(&current), None).unwrap();
    drop(lock);
    assert!(finish.recv_timeout(std::time::Duration::from_secs(5)).unwrap().is_err());
    other.join().unwrap();
    assert!(is_encrypted(&fs::read_to_string(path).unwrap()));
}

#[test]
fn included_files_are_read_next_to_the_config_and_change_the_stamp() {
    let dir = ConfigDir::new("include");
    let shared = dir.join("shared.toml");
    fs::write(&shared, "[terminal]\nfont-size = 17\n").unwrap();
    let text = "include = [\"shared.toml\"]\n";
    fs::write(dir.file(), text).unwrap();
    let config = parse_at(&dir.file(), text).unwrap();
    assert_eq!(config.terminal.font_size, 17.0);
    assert_eq!(config.included[0].name, "shared.toml");
    let before = config_stamp(&dir.file()).unwrap();
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    fs::File::options().write(true).open(&shared).unwrap().set_modified(later).unwrap();
    assert!(config_stamp(&dir.file()).unwrap() > before);
    fs::remove_file(&shared).unwrap();
    let error = parse_at(&dir.file(), text).unwrap_err();
    assert!(error.starts_with("shared.toml: "), "{error}");
}

#[test]
fn settings_preserve_external_profile_before_first_sync() {
    for encrypted in [false, true] {
        let dir = ConfigDir::new("two-editors");
        let path = dir.file();
        let mut first = ConfigAccess::default();
        let mut second = ConfigAccess::default();
        let sealed = if encrypted { Vault::default().seal("master") } else { String::new() };
        first.save_settings(&path, &mut Config::default(), &sealed, None).unwrap();
        if encrypted {
            first.set_encryption(&path, &sealed, "master", true).unwrap();
            second.unlock(&path, "master").unwrap();
        }
        let base = first.load(&path).unwrap();
        let mut profile = base.clone();
        let mut font = base.clone();
        profile.profiles.push(aster_core::profile::Profile::new("extra", "Extra", "shell", &[]));
        font.terminal.font_size = 27.0;
        if encrypted {
            first.save_settings(&path, &mut font, "", Some(&base)).unwrap();
            second.save_settings(&path, &mut profile, "", Some(&base)).unwrap();
        } else {
            first.save_settings(&path, &mut profile, "", Some(&base)).unwrap();
            second.save_settings(&path, &mut font, "", Some(&base)).unwrap();
        }
        let saved = first.load(&path).unwrap();
        assert_eq!(saved.profiles[0].id, "extra");
        assert_eq!(saved.terminal.font_size, 27.0);
        assert_eq!(saved.vault.sealed, sealed);
        assert_eq!(is_encrypted(&fs::read_to_string(&path).unwrap()), encrypted);
    }
}

#[test]
fn concurrent_setting_edit_reports_conflict() {
    let dir = ConfigDir::new("settings-conflict");
    let path = dir.file();
    let first = ConfigAccess::default();
    let second = ConfigAccess::default();
    first.save_settings(&path, &mut Config::default(), "", None).unwrap();
    let base = first.load(&path).unwrap();
    let mut font = base.clone();
    font.terminal.font_size = 25.0;
    first.save_settings(&path, &mut font, "", Some(&base)).unwrap();
    let bytes = fs::read(&path).unwrap();
    let mut other = base.clone();
    other.terminal.font_size = 31.0;
    assert_eq!(second.save_settings(&path, &mut other, "", Some(&base)).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    second.save_settings(&path, &mut font, "", Some(&base)).unwrap();
    second.save_settings(&path, &mut other, "", Some(&font)).unwrap();
    assert_eq!(first.load(&path).unwrap().terminal.font_size, 31.0);
}

#[test]
fn failed_save_survives_successful_reload() {
    let mut writes = SettingsWrites::default();
    assert!(writes.commit(0, Some("failed".into())));
    assert_eq!(writes.status(), ConfigStatus::Unsaved("failed".into()));
}

#[test]
fn later_commit_clears_only_its_save_error() {
    let mut writes = SettingsWrites::default();
    writes.commit(0, Some("failed".into()));
    writes.revision += 1;
    assert!(!writes.commit(0, None));
    assert_eq!(writes.status(), ConfigStatus::Unsaved("failed".into()));
    assert!(writes.commit(1, None));
    assert!(!writes.commit(0, Some("stale".into())));
    assert_eq!(writes.status(), ConfigStatus::Unchecked);
}

#[test]
fn failed_first_settings_write_keeps_both_edits() {
    for conflict in [false, true] {
        let dir = ConfigDir::new("failed-first");
        let path = dir.file();
        let access = ConfigAccess::default();
        access.save_settings(&path, &mut Config::default(), "", None).unwrap();
        let base = access.load(&path).unwrap();
        let mut writes = SettingsWrites::default();
        let write1 = writes.begin();
        let write2 = writes.begin();
        let mut first = base.clone();
        first.terminal.font_size = 27.0;
        let mut second = first.clone();
        second.vault.remember_minutes = 46;
        let queued = first.clone();
        fs::write(&path, "[").unwrap();
        let access = std::sync::Mutex::new(access);
        assert!(write1.save(&access, &path, &mut first, "", base.clone()).is_err());
        assert!(!writes.commit(1, Some("failed".into())));
        assert!(writes.pending());
        let mut external = base.clone();
        external.profiles.push(aster_core::profile::Profile::new("extra", "Extra", "shell", &[]));
        if conflict { external.terminal.font_size = 29.0; }
        fs::write(&path, external.to_text()).unwrap();
        let result = write2.save(&access, &path, &mut second, "", queued);
        let access = access.into_inner().unwrap();
        if conflict {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(fs::read_to_string(&path).unwrap(), external.to_text());
        } else {
            result.unwrap();
            let saved = access.load(&path).unwrap();
            assert_eq!(saved.terminal.font_size, 27.0);
            assert_eq!(saved.vault.remember_minutes, 46);
            assert_eq!(saved.profiles[0].id, "extra");
        }
    }
}

#[test]
fn independent_profile_insertions_keep_their_neighbors_in_either_order() {
    let profile = |id: &str| aster_core::profile::Profile::new(id, id, "shell", &[]);
    for (encrypted, reversed) in [(false, false), (false, true), (true, false), (true, true)] {
        let dir = ConfigDir::new("profile-order");
        let path = dir.file();
        let mut access = ConfigAccess::default();
        let mut config = Config::default();
        config.profiles.extend([profile("a"), profile("b")]);
        let sealed = if encrypted { Vault::default().seal("master") } else { String::new() };
        access.save_settings(&path, &mut config, &sealed, None).unwrap();
        if encrypted { access.set_encryption(&path, &sealed, "master", true).unwrap(); }
        let base = access.load(&path).unwrap();
        let mut first = base.clone();
        let mut second = base.clone();
        first.profiles.insert(0, profile("p"));
        first.profiles.insert(2, profile("x"));
        second.profiles.push(profile("q"));
        second.profiles.insert(1, profile("y"));
        if reversed { std::mem::swap(&mut first, &mut second); }
        access.save_settings(&path, &mut first, "", Some(&base)).unwrap();
        access.save_settings(&path, &mut second, "", Some(&base)).unwrap();
        let saved = access.load(&path).unwrap();
        assert_eq!(saved.profiles.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["p", "a", "x", "y", "b", "q"]);
        assert_eq!(saved.vault.sealed, sealed);
        let mut edit = saved.clone();
        edit.profiles[1].name = "one".into();
        access.save_settings(&path, &mut edit, "", Some(&saved)).unwrap();
        let mut conflict = saved.clone();
        conflict.profiles[1].name = "two".into();
        assert_eq!(access.save_settings(&path, &mut conflict, "", Some(&saved)).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    }
}

#[test]
fn raw_conflict_after_settings_ack_allows_reload() {
    for failed in [false, true] {
        let mut writes = SettingsWrites::default();
        writes.begin();
        let form = writes.revision;
        let read = writes.read_revision;
        writes.begin_raw();
        assert_ne!(writes.read_revision, read);
        assert!(writes.commit(form, failed.then(|| "failed".into())));
        writes.finish_raw(false);
        assert_eq!(writes.pending(), failed);
        assert_eq!(writes.status(), if failed { ConfigStatus::Unsaved("failed".into()) } else { ConfigStatus::Unchecked });
        writes.begin_raw();
        writes.finish_raw(true);
        assert!(!writes.pending());
        assert!(!writes.commit(form, Some("stale".into())));
        assert_eq!(writes.status(), ConfigStatus::Valid);
    }
}

#[test]
fn include_budget_preserves_order() {
    let dir = ConfigDir::new("include-budget");
    let path = dir.file();
    let text = "include = ['a', 'b', 'a']";
    let mut reads = 0;
    let files = load_includes(&path, text, |file, _| {
        reads += 1;
        Ok(format!("[terminal]\nfont-size = {}\n", if file.ends_with("a") { 17 } else { 18 }))
    }).unwrap();
    let config = Config::parse_with(text, files).unwrap();
    assert_eq!(config.terminal.font_size, 17.0);
    assert_eq!(config.included.len(), 3);
    let source = format!("data = '{}'", "x".repeat((1 << 20) - 9));
    let large = format!("include = [{}]", "'a',".repeat(17));
    let mut bytes = 0;
    let result = load_includes(&path, &large, |_, _| {
        bytes += source.len() * std::mem::size_of::<u8>();
        Ok(source.clone())
    });
    let retained = result.as_ref().map_or(0, |files| files.iter().map(|file| file.table["data"].as_str().unwrap().len()).sum::<usize>());
    eprintln!("include_reads={reads} source_bytes={bytes} returned_string_bytes={retained}");
    assert_eq!(reads, 2);
    assert_eq!(bytes, 1 << 20);
    assert!(result.is_err());
    let many = format!("include = [{}]", "'a',".repeat(1024));
    assert!(load_includes(&path, &many, |_, _| panic!()).is_err());
}

#[test]
fn staged_replace_rechecks_original_on_transient_mount_failure() {
    let dir = ConfigDir::new("mount");
    let path = dir.file();
    for change in [false, true] {
        fs::write(&path, "original").unwrap();
        let mut calls = 0;
        let result = install_document(&path, |file| file.write_all(b"next"), None, Some(Some("original")), |temp, target| {
            calls += 1;
            if calls == 1 {
                if change { fs::write(target, "other")?; }
                return Err(io::ErrorKind::NotFound.into());
            }
            fs::rename(temp, target)
        });
        assert_eq!(result.is_ok(), !change);
        assert_eq!(fs::read_to_string(&path).unwrap(), if change { "other" } else { "next" });
    }
    let reject = install_document(&path, |file| file.write_all(b"lost"), None, None, |_, _| Err(io::ErrorKind::Unsupported.into()));
    assert_eq!(reject.unwrap_err().kind(), io::ErrorKind::Unsupported);
    assert_eq!(fs::read_to_string(&path).unwrap(), "other");
    assert_eq!(fs::read_dir(&*dir).unwrap().count(), 1);
}

#[test]
fn encryption_error_is_a_save_failure() {
    assert_eq!(save_error(()).to_string(), VaultIssue::SaveFailed.message());
}

#[test]
fn a_change_made_over_a_broken_file_is_kept_until_the_file_is_repaired() {
    let dir = ConfigDir::new("config-repair");
    let path = dir.join("config.toml");
    let broken = "version = 2\n[terminal]\nfont-size = \n";
    fs::write(&path, broken).unwrap();
    let access = std::sync::Mutex::new(ConfigAccess::default());
    let mut writes = SettingsWrites::default();
    let base = Config::default();
    let mut edited = base.clone();
    edited.terminal.font_size = 20.0;
    let error = access.lock().unwrap().load_document(&path).unwrap().1.unwrap_err();
    assert!(!writes.read(ConfigStatus::Unreadable(error.clone())));
    assert_eq!(writes.status(), ConfigStatus::Unreadable(error.clone()));

    let batch = writes.begin();
    let failure = batch.save(&access, &path, &mut edited.clone(), "", base.clone()).unwrap_err();
    assert_eq!(fs::read_to_string(&path).unwrap(), broken);
    writes.commit(writes.revision, Some(failure.to_string()));
    assert!(!writes.read(ConfigStatus::Unreadable(error)));
    assert!(matches!(writes.status(), ConfigStatus::Unsaved(_)));

    fs::write(&path, "version = 2\n[terminal]\nscrollback-lines = 1234\n").unwrap();
    assert!(writes.read(ConfigStatus::Valid), "the failed change has to be saved again");
    assert!(!writes.read(ConfigStatus::Valid), "only the repair itself retries");
    let batch = writes.begin();
    batch.save(&access, &path, &mut edited.clone(), "", base).unwrap();
    writes.commit(writes.revision, None);
    assert_eq!(writes.status(), ConfigStatus::Valid);
    let saved = access.lock().unwrap().load(&path).unwrap();
    assert_eq!((saved.terminal.font_size, saved.terminal.scrollback_lines), (20.0, 1234));
}

#[test]
fn giving_up_a_conflicting_change_lets_the_next_ones_through() {
    let dir = ConfigDir::new("give-up");
    let path = dir.file();
    let access = std::sync::Mutex::new(ConfigAccess::default());
    fs::write(&path, "version = 2\n\n[terminal]\nfont-size = 13.0\n").unwrap();
    let base = with_access(&access, |guard| guard.load(&path)).unwrap();
    fs::write(&path, "version = 2\n\n[terminal]\nfont-size = 29.0\n").unwrap();
    let mut writes = SettingsWrites::default();
    let mut mine = base.clone();
    mine.terminal.font_size = 31.0;
    for _ in 0..2 {
        let error = writes.begin().save(&access, &path, &mut mine.clone(), "", base.clone()).unwrap_err();
        assert!(!worth_retrying(&error));
        assert!(writes.commit(writes.revision, Some(error.to_string())));
    }
    let stale = writes.revision;
    writes.discard();
    assert!(!writes.pending() && !writes.commit(stale, Some("late".into())));
    assert_eq!(writes.status(), ConfigStatus::Unchecked);
    let disk = with_access(&access, |guard| guard.load(&path)).unwrap();
    let mut next = disk.clone();
    next.terminal.cursor_blink = !disk.terminal.cursor_blink;
    writes.begin().save(&access, &path, &mut next, "", disk.clone()).unwrap();
    let saved = with_access(&access, |guard| guard.load(&path)).unwrap();
    assert_eq!((saved.terminal.font_size, saved.terminal.cursor_blink), (29.0, !disk.terminal.cursor_blink));
}

#[test]
fn a_failed_write_is_repeated_once_until_the_next_change() {
    let mut writes = SettingsWrites::default();
    let now = std::time::Instant::now();
    let later = now + RETRY_DELAY;
    assert!(worth_retrying(&io::ErrorKind::TimedOut.into()));
    for _ in 0..2 {
        writes.begin();
        writes.commit(writes.revision, Some("busy".into()));
        writes.schedule_retry(now);
        assert_eq!(writes.retry_at(), Some(later));
        assert!(!writes.retry_due(now) && writes.retry_due(later));
        assert!(!writes.retry_due(later) && !writes.repeating());
        writes.begin();
        assert!(writes.repeating());
        writes.commit(writes.revision, Some("busy".into()));
        writes.schedule_retry(later);
        assert_eq!(writes.retry_at(), None);
    }
}

#[test]
fn a_refused_setting_is_written_after_the_file_is_repaired_in_the_editor() {
    for (raw_font, expected) in [("", 20.0), ("font-size = 17.0\n", 17.0)] {
        let dir = ConfigDir::new("raw-repair");
        let path = dir.file();
        let broken = "version = 2\n[terminal\nscrollback-lines = 1234\n";
        fs::write(&path, broken).unwrap();
        let access = std::sync::Mutex::new(ConfigAccess::default());
        let mut writes = SettingsWrites::default();
        writes.read(ConfigStatus::Unreadable("broken".into()));
        let base = Config::default();
        let mut edited = base.clone();
        edited.terminal.font_size = 20.0;
        edited.terminal.cursor_blink = !base.terminal.cursor_blink;
        let failure = writes.begin().save(&access, &path, &mut edited.clone(), "", base).unwrap_err();
        writes.commit(writes.revision, Some(failure.to_string()));

        writes.begin_raw();
        let repaired = format!("version = 2\n[terminal]\nscrollback-lines = 1234\n{raw_font}");
        let raw = access.lock().unwrap().save_raw(&path, Some(broken), &repaired).unwrap();
        let base = writes.finish_raw(true).expect("the refused change is handed back");
        assert_eq!(writes.status(), ConfigStatus::Valid);
        let mut kept = keep_refused_edits(&base, &edited, &raw).unwrap();
        writes.begin().save(&access, &path, &mut kept, "", raw).unwrap();
        let saved = access.lock().unwrap().load(&path).unwrap().terminal;
        assert_eq!((saved.font_size, saved.cursor_blink, saved.scrollback_lines), (expected, edited.terminal.cursor_blink, 1234));
        assert!(writes.finish_raw(true).is_none(), "nothing is left to write");
    }
}

#[test]
fn a_missing_file_is_told_apart_from_one_that_blocks_saving() {
    let dir = ConfigDir::new("missing");
    let path = dir.file();
    let mut access = ConfigAccess::default();
    let mut config = Config::default();
    config.terminal.font_size = 20.0;
    let error = access.load_document(&path).unwrap_err();
    assert_eq!(access.read_failure(&error), ConfigStatus::Missing);
    access.save_settings(&path, &mut config, "", None).unwrap();
    assert_eq!(access.load(&path).unwrap().terminal.font_size, 20.0);

    access.cipher = Some(ConfigCipher::try_new("master").unwrap());
    fs::remove_file(&path).unwrap();
    let error = access.load_document(&path).unwrap_err();
    assert!(matches!(access.read_failure(&error), ConfigStatus::Unreadable(_)));
    assert!(access.save_settings(&path, &mut config, "", None).is_err() && !path.exists());

    let mut writes = SettingsWrites::default();
    writes.read(ConfigStatus::Unreadable("broken".into()));
    writes.commit(0, Some("refused".into()));
    assert!(writes.read(ConfigStatus::Missing), "a refused change can be written once the broken file is gone");
}

#[test]
fn comments_survive_a_save_from_the_window_a_sync_and_encryption() {
    let dir = ConfigDir::new("comments");
    let path = dir.file();
    let sealed = Vault::default().seal("master");
    let source = format!("# mine\nversion = 2\n\n[terminal]\nfont-size = 12.0 # points\n\n[vault]\nsealed = \"{sealed}\"\n");
    fs::write(&path, &source).unwrap();
    let mut access = ConfigAccess::default();
    let base = access.load(&path).unwrap();
    let mut next = base.clone();
    next.terminal.font_size = 20.0;
    access.save_settings(&path, &mut next, "", Some(&base)).unwrap();
    let saved = fs::read_to_string(&path).unwrap();
    assert_eq!(saved, source.replace("12.0", "20.0"));
    let remote = aster_core::sync::extract("[terminal]\nfont-size = 9.0\n", &[aster_core::sync::Part::Terminal]);
    let merged = aster_core::sync::merge(&saved, &remote, &[aster_core::sync::Part::Terminal]).unwrap();
    access.save_sync(&path, &saved, &merged).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), source.replace("12.0", "9.0"));
    access.set_encryption(&path, &sealed, "master", true).unwrap();
    let (text, config) = access.load_document(&path).unwrap();
    assert!(text.starts_with("# mine\n") && text.contains("# points"));
    let base = config.unwrap();
    let mut next = base.clone();
    next.terminal.font_size = 21.0;
    access.save_settings(&path, &mut next, "", Some(&base)).unwrap();
    assert!(access.load_document(&path).unwrap().0.contains("font-size = 21.0 # points"));
}

#[test]
fn a_repaired_file_and_a_refused_change_both_keep_their_snippets() {
    let base = Config::default();
    let mut edited = base.clone();
    edited.snippets.insert("mine".into(), aster_core::config::Snippet { text: "a".into(), tags: Vec::new() });
    let raw = Config::parse("[snippets.disk]\ntext = 'b'\n").unwrap();
    let kept = keep_refused_edits(&base, &edited, &raw).unwrap();
    assert_eq!(kept.snippets.keys().collect::<Vec<_>>(), ["disk", "mine"]);
}

#[test]
fn a_change_given_up_before_its_turn_is_not_written() {
    let dir = ConfigDir::new("give-up-queued");
    let path = dir.file();
    let access = std::sync::Mutex::new(ConfigAccess::default());
    let source = "version = 2\n\n[terminal]\nfont-size = 13.0\n";
    fs::write(&path, source).unwrap();
    let base = with_access(&access, |guard| guard.load(&path)).unwrap();
    let mut mine = base.clone();
    mine.terminal.font_size = 31.0;
    let mut writes = SettingsWrites::default();
    let (first, second) = (writes.begin(), writes.begin());
    writes.discard();
    for queued in [first, second] { assert!(queued.save(&access, &path, &mut mine.clone(), "", base.clone()).is_err()); }
    assert_eq!(fs::read_to_string(&path).unwrap(), source);
    writes.begin().save(&access, &path, &mut mine, "", base).unwrap();
    assert_eq!(with_access(&access, |guard| guard.load(&path)).unwrap().terminal.font_size, 31.0);
}

#[test]
fn a_change_given_up_while_it_waits_for_the_file_is_not_written() {
    let dir = ConfigDir::new("give-up-waiting");
    let path = dir.file();
    let access = std::sync::Mutex::new(ConfigAccess::default());
    let source = "version = 2\n\n[terminal]\nfont-size = 13.0\n";
    fs::write(&path, source).unwrap();
    let base = with_access(&access, |guard| guard.load(&path)).unwrap();
    for busy_file in [false, true] {
        let mut writes = SettingsWrites::default();
        let queued = writes.begin();
        let guard = (!busy_file).then(|| access.lock().unwrap());
        let lock = busy_file.then(|| lock_config(&path).unwrap());
        std::thread::scope(|scope| {
            let save = scope.spawn(|| {
                let mut mine = base.clone();
                mine.terminal.font_size = 31.0;
                queued.save(&access, &path, &mut mine, "", base.clone())
            });
            std::thread::sleep(std::time::Duration::from_millis(150));
            writes.discard();
            drop((guard, lock));
            assert_eq!(save.join().unwrap().unwrap_err().kind(), io::ErrorKind::Interrupted);
        });
        assert_eq!(fs::read_to_string(&path).unwrap(), source, "file lock {busy_file}");
    }
}

#[test]
fn a_saved_document_does_not_wait_for_a_change_that_waits_for_the_file() {
    let dir = ConfigDir::new("raw-while-waiting");
    let path = dir.file();
    let access = std::sync::Mutex::new(ConfigAccess::default());
    let source = "version = 2\n\n[terminal]\nfont-size = 13.0\n";
    fs::write(&path, source).unwrap();
    let base = with_access(&access, |guard| guard.load(&path)).unwrap();
    let mut edited = base.clone();
    edited.terminal.font_size = 31.0;
    for discarded in [false, true] {
        fs::write(&path, "[").unwrap();
        let mut writes = SettingsWrites::default();
        let failure = writes.begin().save(&access, &path, &mut edited.clone(), "", base.clone()).unwrap_err();
        writes.commit(writes.revision, Some(failure.to_string()));
        fs::write(&path, source).unwrap();
        let queued = writes.begin();
        let guard = access.lock().unwrap();
        std::thread::scope(|scope| {
            let save = scope.spawn(|| queued.save(&access, &path, &mut edited.clone(), "", edited.clone()));
            std::thread::sleep(std::time::Duration::from_millis(150));
            if discarded { writes.discard(); } else { assert_eq!(writes.finish_raw(true).as_deref(), Some(&base)); }
            assert!(!save.is_finished());
            drop(guard);
            assert_eq!(save.join().unwrap().is_ok(), !discarded);
        });
        let saved = with_access(&access, |guard| guard.load(&path)).unwrap().terminal.font_size;
        assert_eq!(saved, if discarded { 13.0 } else { 31.0 });
    }
}

#[test]
fn a_file_without_comments_keeps_its_order() {
    let dir = ConfigDir::new("order");
    let path = dir.file();
    let source = "[terminal]\nscrollback-lines = 1234\nfont-size = 13.0\n\n[mouse]\nwheel-lines = 7\n\n[appearance]\nopacity = 0.5\n";
    for version in ["version = 2\n\n", ""] {
        let source = format!("{version}{source}");
        fs::write(&path, &source).unwrap();
        let access = ConfigAccess::default();
        let base = access.load(&path).unwrap();
        let mut next = base.clone();
        next.terminal.font_size = 20.0;
        access.save_settings(&path, &mut next, "", Some(&base)).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert_eq!(saved.trim_start_matches("version = 2\n").trim_start(), source.trim_start_matches("version = 2\n").trim_start().replace("13.0", "20.0"));
    }
}
