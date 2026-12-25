use super::*;
use aster_core::update::{base64_encode, render_manifest};
use ed25519_dalek::{Signer, SigningKey};

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn temp(tag: &str) -> Temp {
    let d = std::env::temp_dir().join(format!("aster-update-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    Temp(d)
}

fn keys(seed: u8) -> (SigningKey, String) {
    let key = SigningKey::from_bytes(&[seed; 32]);
    let public = base64_encode(key.verifying_key().as_bytes());
    (key, public)
}

fn sign(key: &SigningKey, bytes: &[u8]) -> String {
    base64_encode(&key.sign(bytes).to_bytes())
}

#[cfg(windows)]
fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
    for (name, bytes) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[cfg(not(windows))]
fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    for (name, bytes) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        tar.append_data(&mut header, format!("./aster-9.0.0-x86_64-linux/{name}"), *bytes).unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

fn full_archive() -> Vec<u8> {
    archive(&[(BINARY, b"new build"), ("LICENSE", b"MIT"), ("THIRD-PARTY-LICENSES.txt", b"notices"), ("README.md", b"readme"), ("conpty.dll", b"api"), ("OpenConsole.exe", b"host")])
}

fn source() -> String {
    let origin = MANIFEST_URL.split_once("/latest/").unwrap().0;
    let suffix = if cfg!(windows) { "windows.zip" } else { "linux.tar.gz" };
    format!("{origin}/download/v9.0.0/aster-9.0.0-x86_64-{suffix}")
}

fn ticket(key: &SigningKey, version: &str, url: &str, archive: &str) -> String {
    let payload = format!("aster-update:1\n{version}\n{PLATFORM}\n{url}\n{archive}");
    format!("{}.{}", base64_encode(payload.as_bytes()), sign(key, payload.as_bytes()))
}

fn proof(key: &SigningKey, bytes: &[u8]) -> String {
    ticket(key, "9.0.0", &source(), &sign(key, bytes))
}

fn release(signature: String) -> Release {
    Release { version: "9.0.0".into(), notes: String::new(), url: source(), signature }
}

fn installed(dir: &Path) -> PathBuf {
    fs::create_dir_all(dir.join("data")).unwrap();
    fs::write(dir.join("data").join("config.toml"), b"[terminal]").unwrap();
    fs::write(dir.join(BINARY), b"old build").unwrap();
    dir.join(BINARY)
}

fn contents(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut all: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap()).filter(|e| e.path().is_file()).map(|e| (e.file_name().to_string_lossy().into_owned(), fs::read(e.path()).unwrap())).collect();
    all.sort();
    all
}

fn names(dir: &Path) -> Vec<String> {
    let mut all: Vec<String> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    all.sort();
    all
}

#[test]
fn signatures_verify_only_the_signed_bytes_with_the_right_key() {
    let (key, public) = keys(7);
    let (_, other) = keys(8);
    let bytes = b"aster release archive".to_vec();
    let signature = sign(&key, &bytes);
    assert_eq!(verify(&bytes, &signature, &public), Ok(()));
    let mut tampered = bytes.clone();
    tampered[0] ^= 1;
    assert!(verify(&tampered, &signature, &public).is_err());
    assert!(verify(&bytes, &signature, &other).is_err(), "another key");
    assert!(verify(&bytes, "not base64!", &public).is_err());
    assert!(verify(&bytes, &signature, "QUJD").is_err());
}

#[test]
fn shipped_public_key_is_a_valid_key() {
    let key: [u8; 32] = base64_decode(PUBLIC_KEY).unwrap().try_into().unwrap();
    assert!(VerifyingKey::from_bytes(&key).is_ok());
}

#[test]
fn check_with_a_fake_description_offers_only_newer_versions() {
    let (key, public) = keys(31);
    let manifest = |v: &str, url: &str| {
        let archive = sign(&key, b"archive");
        let body = render_manifest(v, "notes", "today", &[(PLATFORM, url.to_owned(), archive.clone())]);
        let mut doc: serde_json::Value = serde_json::from_str(&body).unwrap();
        doc["manifest_signature"] = sign(&key, body.as_bytes()).into();
        doc["proofs"][PLATFORM] = ticket(&key, v, url, &archive).into();
        doc.to_string()
    };
    let check = |text: &str| crate::update_metadata::decide(text.as_bytes(), PLATFORM, "0.8.0", false, &public);
    let valid = manifest("0.9.0", &source());
    assert_eq!(check(&valid).unwrap().map(|r| r.version), Some("0.9.0".into()));
    assert_eq!(check(&manifest("0.8.0", &source())).unwrap(), None);
    assert_eq!(check(&manifest("0.7.1", &source())).unwrap(), None);
    assert!(check(&valid.replace("notes\"", "edited\"")).is_err());
    assert!(check(&valid.replace("0.9.0", "1.0.0")).is_err());
    assert!(check(&manifest("9.0.0", "https://example.com/aster-9.0.0-x86_64-windows.zip")).is_err());
    assert!(authenticate(&ticket(&key, CURRENT, &source(), "old"), &public, None).is_err());
    assert!(decide(b"<html>rate limited</html>", PLATFORM, "0.8.0", false).is_err());
}

#[test]
fn the_switch_variable_turns_network_checks_off() {
    std::env::set_var("ASTER_NO_UPDATE", "1");
    assert!(!network_allowed());
    std::env::remove_var("ASTER_NO_UPDATE");
}

#[test]
fn local_archives_are_read_with_progress_and_can_be_cancelled() {
    let t = temp("local");
    let file = t.0.join("aster.zip");
    fs::write(&file, vec![7u8; CHUNK * 2 + 5]).unwrap();
    let mut seen = Vec::new();
    let bytes = read_local(&file, MAX_ARCHIVE, &mut |r, total| {
        seen.push((r, total));
        true
    })
    .unwrap();
    assert_eq!(bytes.len(), CHUNK * 2 + 5);
    assert_eq!(seen.last(), Some(&((CHUNK * 2 + 5) as u64, Some((CHUNK * 2 + 5) as u64))));
    assert_eq!(read_local(&file, MAX_ARCHIVE, &mut |_, _| false).map_err(download_error), Err(error_cancelled()));
}

#[test]
fn install_swaps_the_binary_keeps_settings_and_the_old_copy_until_next_start() {
    let t = temp("swap");
    let exe = installed(&t.0);
    let (key, public) = keys(7);
    let bytes = full_archive();
    let (mut asked, mut installing) = (Vec::new(), 0);
    let r = install(&release(proof(&key, &bytes)), &exe, &public, &mut |url| {
        asked.push(url.to_owned());
        Ok(bytes.clone())
    }, &mut || { installing += 1; Ok(()) }, None);
    assert_eq!(r, Ok(()));
    assert_eq!((asked, installing), (vec![source()], 1));
    assert_eq!(fs::read(&exe).unwrap(), b"new build");
    assert_eq!(fs::read(t.0.join(format!("{BINARY}.old"))).unwrap(), b"old build");
    for name in ["LICENSE", "THIRD-PARTY-LICENSES.txt"] { assert!(!t.0.join(name).exists(), "only the program is replaced"); }
    assert_eq!(fs::read(t.0.join("data").join("config.toml")).unwrap(), b"[terminal]", "portable settings stay");
    remove_old(&exe);
    assert_eq!(names(&t.0), installed_names(false));
}

#[test]
fn bad_signature_wrong_key_or_missing_binary_leave_the_install_untouched() {
    let t = temp("untouched");
    let exe = installed(&t.0);
    let before = contents(&t.0);
    let (key, public) = keys(7);
    let (stranger, _) = keys(9);
    let bytes = full_archive();
    let mut tampered = bytes.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 0xFF;
    let incomplete = archive(&[("README.md", b"y")]);
    let cases = [(tampered, proof(&key, &bytes)), (bytes.clone(), proof(&stranger, &bytes)), (incomplete.clone(), proof(&key, &incomplete))];
    for (served, signature) in cases {
        let r = install(&release(signature), &exe, &public, &mut |_| Ok(served.clone()), &mut || Ok(()), None);
        assert!(matches!(r, Err(Failure::Failed(_))), "{r:?}");
        assert_eq!(contents(&t.0), before);
    }
    let r = install(&release(proof(&key, &incomplete)), &exe, &public, &mut |_| Ok(incomplete.clone()), &mut || Ok(()), None);
    assert_eq!(r, Err(Failure::Failed(error_missing(BINARY))));
    let r = install(&release(proof(&key, &bytes)), &exe, &public, &mut |_| Err("offline".into()), &mut || Ok(()), None);
    assert_eq!(r, Err(Failure::Failed("offline".into())));
    assert_eq!(contents(&t.0), before);
}

#[test]
fn missing_folder_is_reported_as_not_writable() {
    let t = temp("readonly");
    let exe = t.0.join("gone").join(BINARY);
    let r = install(&release(String::new()), &exe, PUBLIC_KEY, &mut |_| panic!("no download into a folder Aster cannot write"), &mut || Ok(()), None);
    assert_eq!(r, Err(Failure::ReadOnly(t.0.join("gone").display().to_string())));
}

#[test]
fn running_exe_keeps_its_own_name() {
    let t = temp("renamed");
    let exe = t.0.join(if cfg!(windows) { "aster-dev.exe" } else { "aster-dev" });
    fs::write(&exe, b"old build").unwrap();
    let (key, public) = keys(7);
    let bytes = full_archive();
    install(&release(proof(&key, &bytes)), &exe, &public, &mut |_| Ok(bytes.clone()), &mut || Ok(()), None).unwrap();
    assert_eq!(fs::read(&exe).unwrap(), b"new build");
    assert!(!t.0.join(BINARY).exists());
}

#[test]
fn failed_swap_rolls_back_what_was_already_replaced() {
    let t = temp("rollback");
    fs::write(t.0.join("a"), b"old a").unwrap();
    fs::write(t.0.join("b"), b"old b").unwrap();
    for k in 0..=OLD_SLOTS {
        let blocked = old_name(&t.0.join("b"), k);
        fs::create_dir(&blocked).unwrap();
        fs::write(blocked.join("busy"), b"").unwrap();
    }
    let r = swap(&t.0, &[("a".into(), b"new a".to_vec()), ("b".into(), b"new b".to_vec())]);
    assert!(r.is_err());
    assert_eq!(fs::read(t.0.join("a")).unwrap(), b"old a");
    assert_eq!(fs::read(t.0.join("b")).unwrap(), b"old b");
    assert!(!t.0.join("a.new").exists() && !t.0.join("b.new").exists() && !t.0.join("a.old").exists());
}

#[test]
fn a_folder_aster_cannot_write_is_updated_through_an_elevated_copy_of_itself() {
    let t = temp("elevated");
    let exe = installed(&t.0);
    let (key, public) = keys(7);
    let bytes = full_archive();
    let signature = proof(&key, &bytes);
    let mut handed = Vec::new();
    let mut elevate = |archive: &[u8], signature: &str| {
        handed.push((archive.to_vec(), signature.to_owned()));
        Ok(true)
    };
    let r = install_into(&release(signature.clone()), &exe, &public, &mut |_| Ok(bytes.clone()), &mut || Ok(()), Some(&mut elevate), false);
    assert_eq!(r, Ok(()));
    assert_eq!(handed, [(bytes.clone(), signature.clone())], "the verified download goes to the elevated copy");
    assert_eq!(fs::read(&exe).unwrap(), b"old build", "this process does not touch the folder itself");
    let archive = t.0.join("download.zip");
    fs::write(&archive, &bytes).unwrap();
    install_elevated(&archive, &signature, &public, &exe, &mut |p| panic!("{} could be removed", p.display())).unwrap();
    assert_eq!(fs::read(&exe).unwrap(), b"new build");
}

#[test]
fn a_declined_prompt_or_a_tampered_download_leaves_the_folder_alone() {
    let t = temp("declined");
    let exe = installed(&t.0);
    let before = contents(&t.0);
    let (key, public) = keys(7);
    let bytes = full_archive();
    let r = install_into(&release(proof(&key, &bytes)), &exe, &public, &mut |_| Ok(bytes.clone()), &mut || Ok(()), Some(&mut |_: &[u8], _: &str| Ok(false)), false);
    assert_eq!(r, Err(Failure::ReadOnly(t.0.display().to_string())), "declining the prompt explains the folder is read-only");
    let r = install_into(&release(proof(&key, &bytes)), &exe, &public, &mut |_| panic!("no download without a way to write"), &mut || Ok(()), None, false);
    assert_eq!(r, Err(Failure::ReadOnly(t.0.display().to_string())));
    let archive = t.0.join("download.zip");
    let mut tampered = bytes.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 0xFF;
    fs::write(&archive, &tampered).unwrap();
    assert!(install_elevated(&archive, &proof(&key, &bytes), &public, &exe, &mut |p| panic!("{} scheduled", p.display())).is_err(), "the elevated copy checks the signature again");
    fs::remove_file(&archive).unwrap();
    assert_eq!(contents(&t.0), before);
}

#[test]
fn a_complete_archive_with_another_program_is_refused_by_its_signature() {
    let t = temp("replaced-archive");
    let exe = installed(&t.0);
    let before = contents(&t.0);
    let (key, public) = keys(7);
    let signature = proof(&key, &full_archive());
    let replaced = archive(&[(BINARY, b"other build"), ("conpty.dll", b"other api"), ("OpenConsole.exe", b"other host")]);
    let r = install(&release(signature), &exe, &public, &mut |_| Ok(replaced.clone()), &mut || panic!("nothing is installed before the signature is trusted"), None);
    assert_eq!(r, Err(Failure::Failed(error_signature())));
    assert_eq!(contents(&t.0), before);
}

#[test]
fn an_elevated_copy_refuses_a_complete_archive_with_another_program_by_its_signature() {
    let t = temp("elevated-replaced");
    let exe = installed(&t.0);
    let (key, public) = keys(7);
    let signature = proof(&key, &full_archive());
    let file = t.0.join("download.zip");
    fs::write(&file, archive(&[(BINARY, b"other build"), ("conpty.dll", b"other api"), ("OpenConsole.exe", b"other host")])).unwrap();
    let before = contents(&t.0);
    let r = install_elevated(&file, &signature, &public, &exe, &mut |p| panic!("{} scheduled", p.display()));
    assert_eq!(r, Err(error_signature()));
    assert_eq!(contents(&t.0), before);
}

#[test]
fn an_elevated_update_removes_old_copies_and_leaves_the_ones_in_use_for_the_next_restart() {
    let t = temp("elevated-old");
    let exe = installed(&t.0);
    let (key, public) = keys(7);
    let bytes = full_archive();
    let in_use = t.0.join(format!("{BINARY}.old"));
    fs::create_dir_all(in_use.join("held")).unwrap();
    let archive = std::env::temp_dir().join(format!("aster-update-elevated-old-{}.zip", std::process::id()));
    fs::write(&archive, &bytes).unwrap();
    let mut scheduled = Vec::new();
    let r = install_elevated(&archive, &proof(&key, &bytes), &public, &exe, &mut |p| scheduled.push(p.to_path_buf()));
    fs::remove_file(&archive).unwrap();
    assert_eq!(r, Ok(()));
    assert_eq!(scheduled, std::slice::from_ref(&in_use), "only what cannot be removed now waits for the restart");
    assert_eq!(fs::read(&exe).unwrap(), b"new build");
    assert_eq!(names(&t.0), installed_names(true));
}

#[test]
fn a_rejected_elevated_update_neither_removes_nor_schedules_anything() {
    let t = temp("elevated-rejected");
    let exe = installed(&t.0);
    let leftover = t.0.join(format!("{BINARY}.old"));
    fs::write(&leftover, b"older build").unwrap();
    let (_, public) = keys(7);
    let (stranger, _) = keys(9);
    let bytes = full_archive();
    let archive = std::env::temp_dir().join(format!("aster-update-elevated-rejected-{}.zip", std::process::id()));
    fs::write(&archive, &bytes).unwrap();
    let mut scheduled = Vec::new();
    let r = install_elevated(&archive, &proof(&stranger, &bytes), &public, &exe, &mut |p| scheduled.push(p.to_path_buf()));
    fs::remove_file(&archive).unwrap();
    assert!(r.is_err());
    assert!(scheduled.is_empty());
    assert_eq!(fs::read(&leftover).unwrap(), b"older build", "nothing is cleaned before the signature is trusted");
    assert_eq!(fs::read(&exe).unwrap(), b"old build");
}

#[cfg(windows)]
#[test]
fn update_replaces_the_console_pair_and_cleans_old_files_with_the_executable() {
    let dir = temp("console");
    let exe = installed(&dir.0);
    for name in ["conpty.dll", "OpenConsole.exe"] { fs::write(dir.0.join(name), b"previous").unwrap(); }
    let package = archive(&[(BINARY, b"new"), ("conpty.dll", b"api"), ("OpenConsole.exe", b"host"), ("other.dll", b"unused")]);
    unpack(&package, &exe).unwrap();
    for (name, value) in [("conpty.dll", b"api".as_slice()), ("OpenConsole.exe", b"host")] {
        assert_eq!(fs::read(dir.0.join(name)).unwrap(), value);
        assert_eq!(fs::read(dir.0.join(format!("{name}.old"))).unwrap(), b"previous");
    }
    remove_old(&exe);
    assert!(!dir.0.join("other.dll").exists());
    assert!(!names(&dir.0).iter().any(|name| name.ends_with(".old")));
    let incomplete = archive(&[(BINARY, b"newer"), ("conpty.dll", b"api2")]);
    assert!(unpack(&incomplete, &exe).is_err());
    assert_eq!(fs::read(exe).unwrap(), b"new");
}

fn installed_names(old: bool) -> Vec<String> {
    let mut files = vec![".aster-update.lock".to_owned(), BINARY.to_owned(), "data".to_owned()];
    if old { files.push(format!("{BINARY}.old")); }
    #[cfg(windows)]
    files.extend(CONSOLE_FILES.map(str::to_owned));
    files.sort();
    files
}

#[test]
fn existing_probe_and_staging_paths_are_never_overwritten() {
    let dir = temp("foreign");
    let probe = dir.0.join(PROBE);
    let staging = dir.0.join("a.new");
    fs::write(&probe, b"private").unwrap();
    fs::write(&staging, b"keep").unwrap();
    let _ = writable(&dir.0);
    assert_eq!(fs::read(probe).unwrap(), b"private");
    swap(&dir.0, &[("a".into(), b"update".to_vec())]).unwrap();
    assert_eq!(fs::read(staging).unwrap(), b"keep");
}

#[test]
fn busy_installation_rejects_another_swap() {
    let dir = temp("busy");
    fs::create_dir(dir.0.join(".aster-update")).unwrap();
    assert!(swap(&dir.0, &[("a".into(), vec![1])]).is_err());
    assert!(!dir.0.join("a").exists());
}

#[test]
fn unsigned_manifest_cannot_relabel_an_archive_or_redirect_downloads() {
    let (key, _) = keys(11);
    for url in ["https://example.com/archive.zip", "https://example.com.evil.invalid/archive.zip"] {
        let manifest = render_manifest("91.0.0", "notes", "today", &[(PLATFORM, url.to_owned(), sign(&key, b"old"))]);
        assert!(decide(manifest.as_bytes(), PLATFORM, CURRENT, false).is_err());
    }
}

#[test]
fn cancel_before_dequeue_survives_worker_start() {
    let (jobs, rx) = unbounded();
    let (tx, events) = unbounded();
    let mut worker = UpdateWorker::new(jobs, events.clone());
    worker.submit(1, UpdateRequest::Install(release(String::new())));
    worker.submit(1, UpdateRequest::Cancel);
    drop(worker);
    run::<crate::Native>(rx, tx, Arc::new(|| {}), Arc::default(), PUBLIC_KEY, running_exe);
    assert!(matches!(events.try_recv(), Ok((Target { owner: 1, .. }, Reply::Ui(UpdateEvent::Failed(e)))) if e == error_cancelled()));
}

#[test]
fn closing_the_application_stops_a_download_after_the_current_block() {
    let t = temp("stopped");
    let exe = installed(&t.0);
    let before = contents(&t.0);
    let (key, public) = keys(7);
    let bytes = vec![7; CHUNK * 8];
    let file = std::env::temp_dir().join(format!("aster-update-stopped-{}.zip", std::process::id()));
    fs::write(&file, &bytes).unwrap();
    let url = format!("file:///{}", file.to_str().unwrap().trim_start_matches('/'));
    let signature = ticket(&key, "9.0.0", &url, &sign(&key, &bytes));
    let (jobs, rx) = unbounded();
    let (tx, events) = unbounded();
    let mut worker = UpdateWorker::new(jobs, events.clone());
    worker.submit(1, UpdateRequest::Install(Release { url, ..release(signature) }));
    drop(worker);
    let publication = Arc::new(Publication::default());
    let closing = publication.clone();
    run::<crate::Native>(rx, tx, Arc::new(move || { closing.close(); }), publication, &public, || Ok(exe.clone()));
    fs::remove_file(&file).unwrap();
    let seen: Vec<_> = events.try_iter().map(|(_, reply)| reply).collect();
    assert!(matches!(seen.as_slice(), [Reply::Ui(UpdateEvent::Progress { received: 0, .. }), Reply::Ui(UpdateEvent::Failed(e))] if *e == error_cancelled()), "{} replies", seen.len());
    assert_eq!(contents(&t.0), before);
}

#[test]
fn cancel_after_the_download_still_stops_the_installation() {
    let publication = Publication::default();
    let cancel = AtomicBool::new(true);
    assert_eq!(publication.admit(&cancel).err(), Some(error_cancelled()));
    assert!(publication.active.lock().unwrap().is_none());
    cancel.store(false, Ordering::Release);
    assert!(publication.admit(&cancel).is_ok());
    publication.close();
    assert_eq!(publication.admit(&cancel).err(), Some(error_cancelled()));
}

#[test]
fn an_installation_finished_after_a_newer_request_still_restarts_the_application() {
    let (jobs, rx) = unbounded();
    let (tx, events) = unbounded();
    let mut worker = UpdateWorker::new(jobs, events);
    for _ in 0..2 { assert!(worker.submit(1, UpdateRequest::Install(release(String::new())))); }
    let (first, _, _) = rx.recv().unwrap();
    let (second, _, _) = rx.recv().unwrap();
    tx.send((first, Reply::Ui(UpdateEvent::Failed("late".into())))).unwrap();
    tx.send((first, Reply::Restart("current".into(), Arc::new(release(String::new()))))).unwrap();
    assert!(matches!(worker.receive(), Some((target, Reply::Restart(..))) if target == first));
    assert!(worker.receive().is_none());
    assert_eq!(worker.installs[&1].0, second.job);
}

#[test]
fn check_in_second_window_does_not_steal_install_result() {
    let (jobs, rx) = unbounded();
    let (tx, events) = unbounded();
    let mut worker = UpdateWorker::new(jobs, events);
    assert!(worker.submit(1, UpdateRequest::Install(release(String::new()))));
    assert!(worker.submit(2, UpdateRequest::Check { manual: true }));
    let (first, _, _) = rx.recv().unwrap();
    let (second, _, _) = rx.recv().unwrap();
    assert_ne!(first.job, second.job);
    tx.send((first, Reply::Ui(UpdateEvent::Installing))).unwrap();
    tx.send((first, Reply::Ui(UpdateEvent::Failed("disk".into())))).unwrap();
    tx.send((second, Reply::Ui(UpdateEvent::Checked { manual: true, found: Ok(None) }))).unwrap();
    assert!(matches!(worker.receive(), Some((Target { owner: 1, .. }, Reply::Ui(UpdateEvent::Installing)))));
    assert!(matches!(worker.receive(), Some((Target { owner: 1, .. }, Reply::Ui(UpdateEvent::Failed(_))))));
    assert!(matches!(worker.receive(), Some((Target { owner: 2, .. }, Reply::Ui(UpdateEvent::Checked { .. })))));
    assert!(worker.installs.is_empty());
}

#[test]
fn cancel_targets_own_queued_install() {
    let (jobs, rx) = unbounded();
    let (tx, events) = unbounded();
    let mut worker = UpdateWorker::new(jobs, events);
    for id in [1, 2] {
        assert!(worker.submit(id, UpdateRequest::Install(release(String::new()))));
    }
    let (a, _, first) = rx.recv().unwrap();
    let (b, _, second) = rx.recv().unwrap();
    worker.submit(1, UpdateRequest::Cancel);
    assert!(first.load(Ordering::Acquire));
    assert!(!second.load(Ordering::Acquire));
    tx.send((a, Reply::Ui(UpdateEvent::Failed(error_cancelled())))).unwrap();
    tx.send((b, Reply::Restart("current".into(), Arc::new(release(String::new()))))).unwrap();
    assert!(matches!(worker.receive(), Some((Target { owner: 1, .. }, Reply::Ui(UpdateEvent::Failed(_))))));
    assert!(matches!(worker.receive(), Some((Target { owner: 2, .. }, Reply::Restart(..)))));
    assert!(worker.installs.is_empty());
}

#[test]
fn download_size_is_checked_before_growing_the_body() {
    let dir = temp("limited");
    let file = dir.0.join("catalog");
    const LIMIT: usize = 1024 * 1024;
    for size in [0, LIMIT, LIMIT + 1] {
        fs::write(&file, vec![1; size]).unwrap();
        let mut body = aster_platform::http::Body::new(LIMIT as u64);
        let result = local_into(&file, &mut body, &mut |_, _| true);
        let bytes = body.into_bytes();
        let (len, cap) = (bytes.len(), bytes.capacity());
        eprintln!("download size={size} body={len} capacity={cap}");
        if size > LIMIT {
            assert_eq!(result.unwrap_err().code, aster_platform::http::TOO_LARGE);
            assert_eq!((len, cap), (0, 0));
        } else {
            result.unwrap();
            assert_eq!(len, size);
            assert!(cap <= LIMIT);
        }
    }
}

#[test]
fn missing_manifest_depends_on_status_instead_of_error_text() {
    assert_eq!(manifest_result(Err(PlatformError::new(404, "absent"))), Ok(None));
    assert!(manifest_result(Err(PlatformError::new(503, "failed after 404 bytes"))).is_err());
    assert!(manifest_result(Err(PlatformError::new(-1, "404"))).is_err());
    assert_eq!(manifest_result(Ok(Vec::new())), Ok(Some(Vec::new())));
}

#[test]
fn failed_update_checkpoint_clears_installing() {
    use aster_core::update::NoticeButton;
    let (jobs, rx) = unbounded();
    let (tx, events) = unbounded();
    let mut worker = UpdateWorker::new(jobs, events);
    let release = release(String::new());
    worker.submit(1, UpdateRequest::Install(release.clone()));
    let (target, _, _) = rx.recv().unwrap();
    tx.send((target, Reply::Restart("installed".into(), Arc::new(release.clone())))).unwrap();
    assert!(matches!(worker.receive(), Some((_, Reply::Restart(..)))));
    for owner in [false, true] {
        let mut app = aster_core::app::App::new(Default::default(), vec![], true, None, Arc::new(|| {}));
        app.on_update(UpdateEvent::Checked { manual: true, found: Ok(Some(release.clone())) });
        app.press_update(NoticeButton::Install);
        app.on_update(UpdateEvent::Installing);
        assert!(app.update_notice().unwrap().busy());
        worker.restart_failed(Restart::Installed(target), if owner { 1 } else { 2 }, &mut app, "save failed");
        let notice = app.update_notice().unwrap();
        assert_eq!(notice.busy(), !owner);
        assert_eq!(notice.buttons().contains(&NoticeButton::Retry), owner);
    }
    let (retry, path) = worker.retry(1, &UpdateRequest::Install(release)).unwrap();
    assert_eq!(retry.owner(), 1);
    assert_eq!(path, PathBuf::from("installed"));
    assert!(rx.try_recv().is_err());
}

#[test]
fn closed_check_owner_cannot_offer_a_release_in_another_window() {
    let (jobs, rx) = unbounded();
    let (tx, events) = unbounded();
    let mut worker = UpdateWorker::new(jobs, events);
    let mut app = aster_core::app::App::new(Default::default(), vec![], true, None, Arc::new(|| {}));
    for owner in [1, 2] {
        assert!(worker.submit(owner, UpdateRequest::Check { manual: true }));
        let (target, _, _) = rx.recv().unwrap();
        let mut found = release(String::new());
        found.version = format!("9.0.{owner}");
        tx.send((target, Reply::Ui(UpdateEvent::Checked { manual: true, found: Ok(Some(found)) }))).unwrap();
    }
    for owner in [1, 2] {
        let (target, Reply::Ui(event)) = worker.receive().unwrap() else { panic!() };
        assert_eq!(owner, target.owner);
        let message = deliver(owner, 2, &mut app, event);
        assert_eq!(message.is_some(), owner == 1);
        if owner == 1 { assert!(app.update_notice().is_none()); }
    }
    assert_eq!(app.update_notice().unwrap().release.version, "9.0.2");
}

#[test]
fn foreign_check_completion_preserves_the_local_check_indicator() {
    let mut config = aster_core::config::Config::default();
    config.appearance.animations = aster_core::config::Animations::Off;
    let mut app = aster_core::app::App::new(config, vec![], true, None, Arc::new(|| {}));
    app.set_viewport(1000, 700, 1.0);
    app.run(aster_core::keymap::Action::CheckForUpdates);
    app.frame(&mut aster_gfx::text::Gfx::new(crate::handler::Font, 1024), false);
    assert!(app.take_effects().iter().any(|e| matches!(e, aster_core::app::Effect::Update(UpdateRequest::Check { manual: true }))));
    assert!(!app.needs_redraw());
    let event = UpdateEvent::Checked { manual: true, found: Ok(None) };
    let notice = deliver(1, 2, &mut app, event).unwrap();
    assert!(notice.body.contains(CURRENT));
    assert!(!app.needs_redraw());
    assert!(app.take_effects().is_empty());
}

#[cfg(windows)]
#[test]
fn nested_package_duplicates_skip_open_errors_but_not_read_errors() {
    let names = [format!("one/{BINARY}"), format!("two\\{BINARY}"), format!("bin/{}", CONSOLE_FILES[0]), format!("bin\\{}", CONSOLE_FILES[1])];
    let bytes = archive(&[(&names[0], b"first"), (&names[1], b"second"), (&names[2], b"api"), (&names[3], b"host")]);
    let expected = [b"first".to_vec(), b"api".to_vec(), b"host".to_vec()];
    assert_eq!(package_files(&bytes).unwrap(), expected);
    let central = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    let mut unsupported = bytes.clone();
    unsupported[central + 8] |= 1;
    assert_eq!(package_files(&unsupported).unwrap()[0], b"second");
    let mut corrupt = bytes;
    corrupt[central + 16] ^= 1;
    assert!(package_files(&corrupt).is_err());
}
