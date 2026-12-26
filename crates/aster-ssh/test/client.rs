use super::*;
use crate::console::Input;
use crate::test_server::*;

#[test]
fn ssh_fixtures_use_unique_system_temp_directories_and_clean_up() {
    let paths = std::thread::spawn(|| {
        let paths = [temp_ssh_dir(), temp_ssh_dir()];
        assert_ne!(paths[0], paths[1]);
        for path in &paths {
            assert_eq!(path.parent().unwrap(), std::env::temp_dir());
            std::fs::write(path.join("fixture"), b"data").unwrap();
        }
        paths
    }).join().unwrap();
    assert!(paths.iter().all(|p| !p.exists()));
}

#[tokio::test]
async fn handshake_cancellation_releases_a_stalled_stream() {
    use tokio::io::AsyncReadExt;
    let (stream, _peer) = tokio::io::duplex(64);
    let (ready, pending) = tokio::sync::oneshot::channel();
    let mut guarded = HandshakeStream { stream: Some(stream), pending: Some(pending) };
    drop(ready);
    assert_eq!(guarded.read_u8().await.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
}

#[tokio::test]
async fn completed_handshake_keeps_the_transport_readable() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (stream, mut peer) = tokio::io::duplex(64);
    let (ready, pending) = tokio::sync::oneshot::channel();
    let mut guarded = HandshakeStream { stream: Some(stream), pending: Some(pending) };
    ready.send(()).unwrap();
    peer.write_u8(42).await.unwrap();
    assert_eq!(guarded.read_u8().await.unwrap(), 42);
}

#[tokio::test]
async fn cancelled_handshake_releases_the_unanswered_host_key_prompt() {
    use russh::client::Handler;
    let dir = temp_ssh_dir();
    let req = request("ann@host".into(), dir.clone());
    let (out, messages) = crossbeam_channel::unbounded();
    let (_input, rx) = tokio::sync::mpsc::unbounded_channel();
    let console = Arc::new(Mutex::new(Console::new(out, rx, (80, 24))));
    let dest = context_destination(&req.destination, &req, &req.profile, &console).await.unwrap();
    let (ready, pending) = tokio::sync::oneshot::channel();
    let mut handler = Client::new(&dest, &req, console.clone(), pending).await;
    let key = PublicKey::from_openssh(CLIENT_PUB).unwrap().into();
    let check = handler.check_server_key(&key);
    tokio::pin!(check);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            tokio::select! {
                _ = &mut check => panic!("the new key requires confirmation"),
                _ = tokio::task::yield_now() => {}
            }
            if messages.try_iter().any(|b| b.starts_with(b"Are you sure")) { break; }
        }
    }).await.unwrap();
    drop(ready);
    assert!(matches!(check.await, Err(russh::Error::ConnectionTimeout)));
    assert!(console.try_lock().is_ok());
    assert!(!dir.join("known_hosts").exists());
}

#[test]
fn remote_session_names_are_stable_shell_safe_and_distinguish_profile_ids() {
    use aster_proto::ssh::remote_session_command;
    assert_eq!(remote_session_command("office-2"),"tmux -CC new-session -A -s aster-office-2");
    assert_ne!(remote_session_command("a:b"),remote_session_command("a_3ab"));
    let cmd = remote_session_command("custom:Б'dev");
    assert!(cmd.split_ascii_whitespace().last().unwrap().bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'_'|b'-')));
}

#[test]
fn remembered_cwd_is_a_single_shell_argument() {
    assert_eq!(login_shell_in(Some("/src/it's $(odd)")), Some(r#"cd '/src/it'\''s $(odd)' && exec "$SHELL" -l"#.into()));
    assert_eq!(login_shell_in(Some("/tmp\0/other")), None);
    assert_eq!(login_shell_in(Some("-")), None);
    assert_eq!(login_shell_in(None), None);
}

#[test]
fn session_info_uses_an_independent_channel_and_keeps_the_shell_live() {
    let (port, _server_port) = serve();
    let mut pane = connect_to(port, temp_ssh_dir());
    pane.wait_for("(yes/no)? ");
    pane.send("yes\r");
    pane.wait_for("password: ");
    pane.send("secret\r");
    pane.wait_for("welcome");
    pane.conn.input.send(Input::RemoteShell(aster_proto::remote_shell::Command::SessionInfo)).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let SshEvent::RemoteShell(result) = pane.conn.events.recv_deadline(deadline).unwrap() {
            assert_eq!(result, aster_proto::remote_shell::Report::SessionInfo("system information\n".into()));
            break;
        }
    }
    pane.send("still live\r");
    pane.wait_for("got:still live");
    assert!(!pane.seen.contains("system information"));
    pane.send("exit\r");
    assert_eq!(pane.exit(), 7);
}

#[tokio::test]
async fn missing_login_is_prompted_in_the_pane_before_pool_lookup() {
    let (out, shown) = crossbeam_channel::unbounded();
    let (send, input) = tokio::sync::mpsc::unbounded_channel();
    let console = Arc::new(Mutex::new(Console::new(out, input, (90, 25))));
    let req = request("example".into(), temp_ssh_dir());
    send.send(Input::Data(b"\r".to_vec())).unwrap();
    send.send(Input::Data(b"alice\r".to_vec())).unwrap();
    let destination = context_destination(&req.destination, &req, &req.profile, &console).await.unwrap();
    assert_eq!(destination.user, "alice");
    let shown: Vec<u8> = shown.try_iter().flatten().collect();
    assert_eq!(String::from_utf8(shown).unwrap().matches("Login as: ").count(), 2);
    send.send(Input::Close).unwrap();
    assert!(context_destination(&req.destination, &req, &req.profile, &console).await.is_err());
}

#[test]
fn a_new_host_is_confirmed_then_a_password_opens_a_shell_that_follows_the_pane() {
    let (port, seen) = serve();
    let dir = temp_ssh_dir();
    let mut pane = connect_to(port, dir.clone());
    pane.wait_for("continue connecting (yes/no)? ");
    assert!(pane.seen.contains("SHA256:"));
    pane.send("yes\r");
    pane.wait_for("ann@127.0.0.1's password: ");
    pane.send("secret\r");
    pane.wait_for("welcome");
    assert!(pane.seen.contains("\x1b[H\x1b[2Jwelcome"));
    assert!(!pane.seen.contains("secret"), "the password is never echoed");
    pane.send("hi\r");
    pane.wait_for("got:hi");
    pane.conn.input.send(Input::Resize(120, 40)).unwrap();
    pane.send("exit\r");
    assert_eq!(pane.exit(), 7);
    assert_eq!(seen.sizes.lock().unwrap().as_slice(), [(90, 25), (120, 40)]);
    let known = std::fs::read_to_string(dir.join("known_hosts")).unwrap();
    assert!(known.contains(&format!("[127.0.0.1]:{port}")));

    let mut again = connect_to(port, dir);
    again.wait_for("password: ");
    assert!(!again.seen.contains("authenticity"), "a known host is not asked about again");
    for _ in 0..3 {
        again.send("wrong\r");
    }
    again.wait_for("permission denied");
    assert_eq!(again.exit(), FAILED);
}

#[test]
fn answers_to_the_client_are_not_input_of_the_shell() {
    let (port, _server_port) = serve();
    let mut pane = connect_to(port, temp_ssh_dir());
    let reached = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = || reached.load(std::sync::atomic::Ordering::SeqCst);
    let send = |pane: &Pane, text: &str| {
        let reached = reached.clone();
        let typed = crate::console::Typed::new(move || { reached.fetch_add(1, std::sync::atomic::Ordering::SeqCst); });
        pane.conn.input.send(Input::Typed(typed)).unwrap();
        pane.send(text);
    };
    pane.wait_for("(yes/no)? ");
    send(&pane, "yes\r");
    pane.wait_for("password: ");
    send(&pane, "wrong\r");
    pane.wait_for("try again");
    assert!(!pane.conn.shell_open.load(std::sync::atomic::Ordering::SeqCst));
    send(&pane, "secret\r");
    pane.wait_for("welcome");
    assert!(pane.conn.shell_open.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(count(), 0);
    send(&pane, "hi\r");
    pane.wait_for("got:hi");
    assert_eq!(count(), 1);
}

#[test]
fn keys_typed_ahead_of_the_shell_are_its_input() {
    let (port, _server_port) = serve();
    let mut pane = connect_to(port, temp_ssh_dir());
    pane.wait_for("(yes/no)? ");
    pane.send("yes\r");
    pane.wait_for("password: ");
    pane.send("secret\r");
    let (tx, reached) = crossbeam_channel::unbounded();
    pane.conn.input.send(Input::Typed(crate::console::Typed::new(move || tx.send(()).unwrap()))).unwrap();
    pane.send("early\r");
    pane.wait_for("got:early");
    assert_eq!(reached.len(), 1);
}

#[test]
fn an_encrypted_key_from_the_config_logs_in_after_its_passphrase() {
    let (port, _server_port) = serve();
    let dir = temp_ssh_dir();
    let key = dir.join("work_key");
    std::fs::write(&key, CLIENT_KEY).unwrap();
    std::fs::write(dir.join("config"), format!("Host work\n  HostName 127.0.0.1\n  Port {port}\n  User ann\n  IdentityFile {}\n", key.display())).unwrap();
    let mut pane = Pane { conn: start(request("work".into(), dir)), seen: String::new() };
    pane.wait_for("(yes/no)? ");
    pane.send("yes\r");
    pane.wait_for("Enter passphrase for key");
    pane.send("nope\r");
    pane.wait_for("Bad passphrase");
    pane.send("pw\r");
    pane.wait_for("welcome");
    assert!(!pane.seen.contains("password:"));
    pane.send("exit\r");
    assert_eq!(pane.exit(), 7);
}

#[test]
fn a_private_key_from_the_vault_logs_in_without_a_key_file() {
    let (port, _server_port) = serve();
    let dir = temp_ssh_dir();
    let store = Arc::new(crate::secrets::Memory::default());
    crate::secrets::Secrets::set(store.as_ref(), "vault:test-key", CLIENT_KEY);
    let mut req = request(format!("ann@127.0.0.1:{port}"), dir);
    req.profile.identity_files = Some(vec!["vault:test-key".into()]);
    req.profile.auth = Some(SshAuth::Key);
    req.secrets = Some(store);
    let mut pane = Pane { conn: start(req), seen: String::new() };
    pane.wait_for("(yes/no)? ");
    pane.send("yes\r");
    pane.wait_for("Enter passphrase for key");
    pane.send("pw\r");
    pane.wait_for("welcome");
    assert!(!pane.seen.contains("password:"));
}

#[test]
fn a_changed_host_key_is_refused_with_a_warning() {
    let (port, _server_port) = serve();
    let dir = temp_ssh_dir();
    std::fs::write(dir.join("known_hosts"), format!("[127.0.0.1]:{port} {}\n", CLIENT_PUB.trim())).unwrap();
    let mut req = request(format!("ann@127.0.0.1:{port}"), dir);
    req.profile.remote_session = Some(true);
    let mut pane = Pane { conn: start(req), seen: String::new() };
    pane.wait_for("has changed");
    assert_eq!(pane.exit(), FAILED);
    assert!(!pane.seen.contains("password"));
}

#[test]
fn a_revoked_host_key_is_refused_without_a_question() {
    let (port, _server_port) = serve();
    for panel in [false, true] {
        let dir = temp_ssh_dir();
        let host_key = include_str!("keys/host.pub").trim();
        let stored = format!("[127.0.0.1]:{port} {host_key}\n@revoked * {host_key}\n");
        std::fs::write(dir.join("known_hosts"), &stored).unwrap();
        let mut req = request(format!("ann@127.0.0.1:{port}"), dir.clone());
        req.interactive_panel = panel;
        let mut pane = Pane { conn: start(req), seen: String::new() };
        pane.wait_for("is marked as revoked on line 2");
        assert_eq!(pane.exit(), FAILED);
        assert!(!pane.seen.contains("password") && !pane.seen.contains("(yes/no)"));
        assert!(!pane.conn.events.try_iter().any(|event| matches!(event, SshEvent::HostKey(_))));
        assert_eq!(std::fs::read_to_string(dir.join("known_hosts")).unwrap(), stored);
    }
}

fn changed_key_pane(port: u16) -> (Pane, PathBuf, String) {
    let dir = temp_ssh_dir();
    let stored = format!("# comment\nother.example {}\n[127.0.0.1]:{port} {}\n", CLIENT_PUB.trim(), CLIENT_PUB.trim());
    std::fs::write(dir.join("known_hosts"), &stored).unwrap();
    let mut req = request(format!("ann@127.0.0.1:{port}"), dir.clone());
    req.interactive_panel = true;
    (Pane { conn: start(req), seen: String::new() }, dir, stored)
}

#[test]
fn a_changed_host_key_offers_the_panel_and_cancel_keeps_the_stored_key() {
    let (port, _server_port) = serve();
    let (pane, dir, stored) = changed_key_pane(port);
    let prompt = pane.answer_host_key(crate::console::HostKeyDecision::Cancel);
    assert_eq!(prompt.changed_line, Some(3));
    assert_eq!(pane.exit(), FAILED);
    assert_eq!(std::fs::read_to_string(dir.join("known_hosts")).unwrap(), stored);
}

#[test]
fn agent_keys_follow_the_identity_files() {
    let key = |text: &str| PublicKey::from_openssh(text.trim()).unwrap();
    let (listed, other) = (key(CLIENT_PUB), key(include_str!("keys/host.pub")));
    let agent = || vec![other.clone(), listed.clone()];
    assert_eq!(agent_order(agent(), std::slice::from_ref(&listed), false), [listed.clone(), other.clone()]);
    assert_eq!(agent_order(agent(), std::slice::from_ref(&listed), true), std::slice::from_ref(&listed));
    assert_eq!(agent_order(agent(), &[], false), agent());
    assert!(agent_order(agent(), &[], true).is_empty());
    let dir = temp_ssh_dir();
    std::fs::write(dir.join("work"), CLIENT_KEY).unwrap();
    assert_eq!(public_identity(&dir.join("work")).unwrap().key_data(), listed.key_data());
    std::fs::write(dir.join("broken"), "not a key").unwrap();
    for name in ["broken", "missing"] { assert!(public_identity(&dir.join(name)).is_none()); }
    std::fs::write(dir.join("work.pub"), CLIENT_PUB).unwrap();
    for name in ["work", "work.pub"] { assert_eq!(public_identity(&dir.join(name)).unwrap().key_data(), listed.key_data()); }
}

fn agent_holding(keys: Vec<russh::keys::PrivateKey>) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    async fn answer(mut stream: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin, keys: Arc<Vec<russh::keys::PrivateKey>>) -> std::io::Result<()> {
        use russh::keys::{signature::Signer, ssh_encoding::Encode};
        fn string(out: &mut Vec<u8>, bytes: &[u8]) {
            out.extend((bytes.len() as u32).to_be_bytes());
            out.extend(bytes);
        }
        loop {
            let mut request = vec![0; stream.read_u32().await? as usize];
            stream.read_exact(&mut request).await?;
            let mut reply = Vec::new();
            if request[0] == 11 {
                reply.push(12);
                reply.extend((keys.len() as u32).to_be_bytes());
                for key in keys.iter() {
                    string(&mut reply, &key.public_key().to_bytes().unwrap());
                    string(&mut reply, b"test");
                }
            } else {
                let take = |at: usize| {
                    let end = at + 4 + u32::from_be_bytes(request[at..at + 4].try_into().unwrap()) as usize;
                    (&request[at + 4..end], end)
                };
                let (public, next) = take(1);
                let key = keys.iter().find(|key| key.public_key().to_bytes().unwrap() == public).unwrap();
                let signature: russh::keys::ssh_key::Signature = key.try_sign(take(next).0).unwrap();
                reply.push(14);
                string(&mut reply, &signature.encode_vec().unwrap());
            }
            stream.write_u32(reply.len() as u32).await?;
            stream.write_all(&reply).await?;
            stream.flush().await?;
        }
    }
    let keys = Arc::new(keys);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async move {
            #[cfg(windows)]
            {
                let path = format!(r"\\.\pipe\{}", temp_ssh_dir().file_name().unwrap().to_string_lossy());
                let mut server = tokio::net::windows::named_pipe::ServerOptions::new().first_pipe_instance(true).create(&path).unwrap();
                tx.send(path.clone()).unwrap();
                loop {
                    server.connect().await.unwrap();
                    let next = tokio::net::windows::named_pipe::ServerOptions::new().create(&path).unwrap();
                    let _ = answer(std::mem::replace(&mut server, next), keys.clone()).await;
                }
            }
            #[cfg(not(windows))]
            {
                let path = temp_ssh_dir().join("agent.sock").display().to_string();
                let listener = tokio::net::UnixListener::bind(&path).unwrap();
                tx.send(path).unwrap();
                loop { let _ = answer(listener.accept().await.unwrap().0, keys.clone()).await; }
            }
        });
    });
    rx.recv().unwrap()
}

#[test]
fn identities_only_still_offers_the_agent_key_of_a_listed_identity() {
    let (port, _server_port) = serve();
    let decode = |text: &str, pass| russh::keys::decode_secret_key(text, pass).unwrap();
    let agent = agent_holding(vec![decode(HOST_KEY, None), decode(CLIENT_KEY, Some("pw"))]);
    let vault = |unlocked: bool| {
        let store = Arc::new(crate::secrets::Memory::default());
        if unlocked { crate::secrets::Secrets::set(store.as_ref(), "vault:test-key", CLIENT_KEY); }
        store
    };
    let skipped = "Skipped 1 agent keys";
    let all = "offering every agent key";
    for (identity, unlocked, note) in [("%d/%r_127.0.0.1_key", false, skipped), ("vault:test-key", true, skipped), ("vault:test-key", false, all), ("%d/unreadable", false, all)] {
        for auth in [SshAuth::Agent, SshAuth::Auto] {
            let dir = temp_ssh_dir();
            std::fs::write(dir.join("ann_127.0.0.1_key"), CLIENT_KEY).unwrap();
            std::fs::write(dir.join("unreadable"), "not a key").unwrap();
            std::fs::write(dir.join("config"), format!("Host work\n  HostName 127.0.0.1\n  Port {port}\n  User ann\n  IdentityAgent {agent}\n  IdentitiesOnly yes\n  IdentityFile {identity}\n")).unwrap();
            let mut req = request("work".into(), dir);
            req.verify_host_keys = false;
            req.use_agent = true;
            req.profile.auth = Some(auth);
            req.secrets = Some(vault(unlocked));
            let mut pane = Pane { conn: start(req), seen: String::new() };
            pane.wait_for("welcome");
            assert!(pane.seen.contains(note), "{identity}: {}", pane.seen);
            assert!(!pane.seen.contains("passphrase"), "{identity}: {}", pane.seen);
        }
    }
}

fn foreign_keys() -> Vec<russh::keys::PrivateKey> {
    (1..=11).map(|seed| russh::keys::ssh_key::private::Ed25519Keypair::from_seed(&[seed; 32]).into()).collect()
}

fn login_with_identities(port: u16, agent: &str, auth: SshAuth, dir: std::path::PathBuf, names: &[&str]) -> Pane {
    let files: String = names.iter().map(|name| format!("  IdentityFile %d/{name}\n")).collect();
    std::fs::write(dir.join("config"), format!("Host work\n  HostName 127.0.0.1\n  Port {port}\n  User ann\n  IdentityAgent {agent}\n  IdentitiesOnly yes\n{files}")).unwrap();
    let mut req = request("work".into(), dir);
    req.verify_host_keys = false;
    req.use_agent = true;
    req.profile.auth = Some(auth);
    Pane { conn: start(req), seen: String::new() }
}

#[test]
fn a_missing_identity_file_does_not_open_the_agent() {
    let (port, _server_port) = serve();
    let mut keys = foreign_keys();
    keys.push(russh::keys::decode_secret_key(CLIENT_KEY, Some("pw")).unwrap());
    let agent = agent_holding(keys);
    let dir = temp_ssh_dir();
    std::fs::write(dir.join("work"), CLIENT_KEY).unwrap();
    let mut pane = login_with_identities(port, &agent, SshAuth::Auto, dir, &["deleted", "work"]);
    pane.wait_for("welcome");
    assert!(pane.seen.contains("Skipped 11 agent keys"), "{}", pane.seen);
    assert!(!pane.seen.contains("rejected"), "{}", pane.seen);
    let mut pane = login_with_identities(port, &agent, SshAuth::Agent, temp_ssh_dir(), &["deleted"]);
    assert_eq!(pane.exit(), FAILED);
    while let Ok(bytes) = pane.conn.output.try_recv() { pane.seen.push_str(&String::from_utf8_lossy(&bytes)); }
    assert!(pane.seen.contains("Skipped 12 agent keys") && pane.seen.contains("Not found: ") && pane.seen.contains("deleted"), "{}", pane.seen);
    assert!(!pane.seen.contains("Trying agent key"), "{}", pane.seen);
}

#[test]
fn listed_files_are_tried_before_the_other_agent_keys() {
    let (port, _server_port) = serve();
    let client = russh::keys::decode_secret_key(CLIENT_KEY, Some("pw")).unwrap();
    let mut pem = Vec::new();
    russh::keys::encode_pkcs8_pem_encrypted(&client, b"pw", 10, &mut pem).unwrap();
    for in_agent in [false, true] {
        let agent = agent_holding(if in_agent { vec![client.clone()] } else { foreign_keys() });
        let dir = temp_ssh_dir();
        std::fs::write(dir.join("work.pem"), &pem).unwrap();
        let mut pane = login_with_identities(port, &agent, SshAuth::Auto, dir, &["work.pem"]);
        pane.wait_for("Enter passphrase");
        assert!(pane.seen.contains("without the public key of") && pane.seen.contains("work.pem"), "{}", pane.seen);
        assert!(!pane.seen.contains("Trying agent key"), "{}", pane.seen);
        pane.send(if in_agent { "\r" } else { "pw\r" });
        pane.wait_for("welcome");
        assert_eq!(pane.seen.contains("Trying agent key"), in_agent, "{}", pane.seen);
    }
}

#[test]
fn a_declined_vault_key_is_asked_for_once_per_login() {
    #[derive(Default)]
    struct Declined(std::sync::atomic::AtomicUsize);
    impl crate::secrets::Secrets for Declined {
        fn get(&self, _: &str) -> Option<String> { None }
        fn set(&self, _: &str, _: &str) -> bool { false }
        fn delete(&self, _: &str) {}
        fn private_key(&self, _: &str) -> Option<String> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            None
        }
    }
    let (port, _server_port) = serve();
    let agent = agent_holding(vec![russh::keys::decode_secret_key(HOST_KEY, None).unwrap()]);
    for (only, asked) in [("yes", 1), ("no", 1)] {
        let dir = temp_ssh_dir();
        std::fs::write(dir.join("config"), format!("Host work\n  HostName 127.0.0.1\n  Port {port}\n  User ann\n  IdentityAgent {agent}\n  IdentitiesOnly {only}\n  IdentityFile vault:test-key\n")).unwrap();
        let store = Arc::new(Declined::default());
        let mut req = request("work".into(), dir);
        req.verify_host_keys = false;
        req.use_agent = true;
        req.secrets = Some(store.clone());
        let mut pane = Pane { conn: start(req), seen: String::new() };
        pane.wait_for("password: ");
        assert!(pane.seen.contains("Agent identities: 1."));
        assert_eq!(store.0.load(std::sync::atomic::Ordering::SeqCst), asked);
    }
}

#[test]
fn the_host_key_question_outlives_the_ready_timeout() {
    let (port, _server_port) = serve();
    for panel in [true, false] {
        let mut req = request(format!("ann@127.0.0.1:{port}"), temp_ssh_dir());
        req.interactive_panel = panel;
        req.profile.ready_timeout_ms = Some(400);
        let mut pane = Pane { conn: start(req), seen: String::new() };
        if !panel { pane.wait_for("(yes/no)? "); }
        std::thread::sleep(Duration::from_millis(900));
        if panel { pane.answer_host_key(crate::console::HostKeyDecision::Once); } else { pane.send("yes\r"); }
        pane.wait_for("password: ");
        assert!(!pane.seen.contains("timed out"));
    }
}

#[test]
fn a_zero_ready_timeout_means_no_deadline() {
    let (port, _server_port) = serve();
    for from_file in [true, false] {
        let dir = temp_ssh_dir();
        std::fs::write(dir.join("config"), if from_file { "ConnectTimeout 0\n" } else { "" }).unwrap();
        let mut req = request(format!("ann@127.0.0.1:{port}"), dir);
        req.verify_host_keys = false;
        if !from_file { req.profile.ready_timeout_ms = Some(0); }
        let mut pane = Pane { conn: start(req), seen: String::new() };
        pane.wait_for("password: ");
        pane.send("secret\r");
        pane.wait_for("welcome");
    }
}

#[tokio::test]
async fn the_handshake_deadline_counts_only_the_time_without_a_question() {
    let asking = tokio::sync::watch::Sender::new(false);
    let started = tokio::time::Instant::now();
    let deadline = tokio::spawn(handshake_deadline(Some(Duration::from_millis(300)), asking.subscribe()));
    tokio::time::sleep(Duration::from_millis(100)).await;
    asking.send_replace(true);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!deadline.is_finished());
    asking.send_replace(false);
    deadline.await.unwrap();
    assert!(started.elapsed() >= Duration::from_millis(800), "{:?}", started.elapsed());
}

#[test]
fn a_key_of_another_type_for_a_known_host_is_named_in_the_question() {
    let ecdsa = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBFXqgAz6EtrTW3O/ArVNpC45Nwe2CJqi8wa4pUj112bJTXsg53Fre5cbbyPKJK2HlljyOyoUWQ1PTeahF3lkwC8=";
    for panel in [true, false] {
        let (port, _server_port) = serve();
        let dir = temp_ssh_dir();
        let stored = format!("# note\n[127.0.0.1]:{port} {ecdsa}\n");
        std::fs::write(dir.join("known_hosts"), &stored).unwrap();
        let mut req = request(format!("ann@127.0.0.1:{port}"), dir.clone());
        req.interactive_panel = panel;
        let mut pane = Pane { conn: start(req), seen: String::new() };
        if panel {
            let prompt = pane.answer_host_key(crate::console::HostKeyDecision::Cancel);
            assert_eq!(prompt.changed_line, None);
            assert_eq!(prompt.other_key, Some(crate::console::StoredHostKey { algorithm: "ecdsa-sha2-nistp256".into(), line: 2 }));
        } else {
            pane.wait_for("has a ecdsa-sha2-nistp256 key for this host");
            pane.wait_for("(yes/no)?");
            pane.send("no\r");
        }
        assert_eq!(pane.exit(), FAILED);
        assert_eq!(std::fs::read_to_string(dir.join("known_hosts")).unwrap(), stored);
    }
}

#[test]
fn replacing_a_changed_host_key_rewrites_only_its_line() {
    let (port, _server_port) = serve();
    let (mut pane, dir, _) = changed_key_pane(port);
    pane.answer_host_key(crate::console::HostKeyDecision::Trust);
    pane.wait_for("Replaced the stored host key");
    let known = std::fs::read_to_string(dir.join("known_hosts")).unwrap();
    let lines: Vec<&str> = known.lines().collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0], "# comment");
    assert_eq!(lines[1], format!("other.example {}", CLIENT_PUB.trim()));
    assert!(lines[2].starts_with(&format!("[127.0.0.1]:{port} ssh-ed25519 ")));
    assert!(!lines[2].contains(CLIENT_PUB.split_whitespace().nth(1).unwrap()));
}

#[test]
fn disabling_host_key_checks_does_not_write_a_known_hosts_entry() {
    let (port, _server_port) = serve();
    let dir = temp_ssh_dir();
    let mut req = request(format!("ann@127.0.0.1:{port}"), dir.clone());
    req.verify_host_keys = false;
    let mut pane = Pane { conn: start(req), seen: String::new() };
    pane.wait_for("password: ");
    assert!(!pane.seen.contains("(yes/no)?"));
    pane.send("secret\r");
    pane.wait_for("welcome");
    assert!(!dir.join("known_hosts").exists());
}

fn saved_login(prompts: &[&'static str], saved: &str) -> (Pane, crate::test_server::Fixture, Arc<crate::secrets::Memory>, String) {
    use crate::secrets::Secrets;
    let (port, server) = serve_interactive();
    server.prompts.lock().unwrap().extend(prompts);
    let store = Arc::new(crate::secrets::Memory::default());
    let key = crate::secrets::password_key("ann", "127.0.0.1", port);
    store.set(&key, saved);
    let mut req = request(format!("ann@127.0.0.1:{port}"), temp_ssh_dir());
    req.verify_host_keys = false;
    req.interactive_panel = true;
    req.secrets = Some(store.clone());
    (Pane { conn: start(req), seen: String::new() }, server, store, key)
}

fn answer_challenge(pane: &Pane, answer: &str) -> String {
    let event = pane.conn.events.recv_timeout(Duration::from_secs(10)).unwrap();
    let SshEvent::Challenge(challenge) = event else { panic!("{event:?}") };
    pane.conn.input.send(Input::Interactive(crate::console::InteractiveAnswer { id: challenge.id, answers: Some(vec![answer.into()]), remember: false })).unwrap();
    challenge.prompts[0].label.clone()
}

#[test]
fn a_saved_password_answers_a_single_hidden_password_prompt() {
    use crate::secrets::Secrets;
    let (mut pane, server, store, key) = saved_login(&["(ann@127.0.0.1) Password: "], "secret");
    pane.wait_for("welcome");
    assert!(!pane.conn.events.try_iter().any(|event| matches!(event, SshEvent::Challenge(_))));
    assert_eq!(*server.answers.lock().unwrap(), ["secret"]);
    assert_eq!(store.get(&key).as_deref(), Some("secret"));
}

#[test]
fn a_rejected_saved_password_is_forgotten_and_asked_for_once() {
    use crate::secrets::Secrets;
    let (mut pane, server, store, key) = saved_login(&["Password: "], "old");
    answer_challenge(&pane, "secret");
    pane.wait_for("welcome");
    assert!(pane.seen.contains("The saved password was not accepted."));
    assert_eq!(*server.answers.lock().unwrap(), ["old", "secret"]);
    assert_eq!(store.get(&key), None);
}

#[test]
fn a_saved_password_is_never_sent_to_a_code_prompt() {
    use crate::secrets::Secrets;
    for (prompts, saved) in [(&["One-time password: "][..], "old"), (&["Verification code: "], "old"), (&["Password: ", "Password: "], "secret")] {
        let (mut pane, server, store, key) = saved_login(prompts, saved);
        assert_eq!(answer_challenge(&pane, "secret"), prompts[prompts.len() - 1]);
        pane.wait_for("welcome");
        assert_eq!(*server.answers.lock().unwrap(), vec!["secret"; prompts.len()]);
        assert_eq!(store.get(&key).as_deref(), Some(saved));
    }
}

#[test]
fn interactive_login_stores_only_the_password_after_both_steps_succeed() {
    use crate::console::InteractiveAnswer;
    use crate::secrets::Secrets;
    let (port, _server_port) = serve_interactive();
    let store = Arc::new(crate::secrets::Memory::default());
    let mut req = request(format!("ann@127.0.0.1:{port}"), temp_ssh_dir());
    req.verify_host_keys = false;
    req.profile.auth = Some(SshAuth::Interactive);
    req.interactive_panel = true;
    req.remember = true;
    req.secrets = Some(store.clone());
    let mut pane = Pane { conn: start(req), seen: String::new() };
    let next = |pane: &Pane| pane.conn.events.recv_timeout(Duration::from_secs(10)).unwrap();
    let SshEvent::Challenge(first) = next(&pane) else { panic!("first authentication step") };
    assert_eq!(first.remember, Some(1));
    pane.conn.input.send(Input::Interactive(InteractiveAnswer { id: first.id, answers: Some(vec!["office".into(), "secret".into()]), remember: true })).unwrap();
    let SshEvent::Challenge(second) = next(&pane) else { panic!("second authentication step") };
    assert_ne!(second.id, first.id);
    assert_eq!(second.remember, None);
    let key = crate::secrets::password_key("ann", "127.0.0.1", port);
    assert!(store.get(&key).is_none());
    pane.conn.input.send(Input::Interactive(InteractiveAnswer { id: second.id, answers: Some(vec!["123456".into()]), remember: false })).unwrap();
    assert_eq!(next(&pane), SshEvent::Finished);
    pane.wait_for("welcome");
    assert_eq!(store.get(&key).as_deref(), Some("secret"));
    assert!(!pane.seen.contains("123456"));
}

#[cfg(windows)]
#[test]
#[ignore = "requires the Windows application and an explicit capture path"]
fn captures_the_interactive_panel_with_a_local_server() {
    let exe = std::env::var_os("ASTER_SSH_CAPTURE_EXE").expect("application path");
    let png = PathBuf::from(std::env::var_os("ASTER_CAPTURE").expect("capture path"));
    let (port, _server_port) = serve_interactive();
    let appdata = temp_ssh_dir();
    std::fs::create_dir(appdata.join("Aster")).unwrap();
    let config = format!("[terminal]\nprofile = \"custom:capture\"\n[appearance]\nlanguage = \"en\"\n[ssh]\nverify-host-keys = false\nwarn-on-close = false\n[[profiles]]\nid = \"custom:capture\"\nname = \"SSH Capture\"\nssh = \"ann@127.0.0.1:{port}\"\n[profiles.ssh-options]\nauth = \"interactive\"\nreuse-session = false\n[[profiles.ssh-options.forwards]]\nkind = \"dynamic\"\nlisten = \"127.0.0.1:0\"\ndescription = \"Local proxy\"\n");
    std::fs::write(appdata.join("Aster/config.toml"), config).unwrap();
    let capture = |path: &std::path::Path, keys: &str, ms: &str| {
        let exit = std::process::Command::new(&exe).env("APPDATA", &appdata).env("ASTER_CAPTURE", path)
            .env("ASTER_CAPTURE_SIZE", "1100,700").env("ASTER_CAPTURE_MS", ms).env("ASTER_CAPTURE_KEYS", keys).status().unwrap();
        assert!(exit.success() && path.is_file());
    };
    capture(&png, "Wait;Wait;'office;Tab;'secret;Tab;Space", "7000");
    if let Some(path) = std::env::var_os("ASTER_SSH_CAPTURE_PORTS") {
        capture(&PathBuf::from(path), "Wait;Wait;'office;Tab;'secret;Enter;Wait;'123456;Enter;Wait;Click@1045,50", "10500");
    }
    if let Some(path) = std::env::var_os("ASTER_SSH_CAPTURE_FORWARD_FORM") {
        capture(&PathBuf::from(path), "Wait;Wait;'office;Tab;'secret;Enter;Wait;'123456;Enter;Wait;Click@1045,50;Enter;'8080", "10500");
    }
    if let Some(path) = std::env::var_os("ASTER_SSH_CAPTURE_RECONNECT") {
        capture(&PathBuf::from(path), "Wait;Wait;'office;Tab;'secret;Enter;Wait;'123456;Enter;Wait;Click@900,50;Wait", "10500");
    }
}

#[test]
fn declining_the_host_or_closing_the_pane_ends_the_session() {
    let (port, _server_port) = serve();
    let mut pane = connect_to(port, temp_ssh_dir());
    pane.wait_for("(yes/no)? ");
    pane.send("no\r");
    assert_eq!(pane.exit(), FAILED);
    let mut closed = connect_to(port, temp_ssh_dir());
    closed.wait_for("(yes/no)? ");
    closed.conn.input.send(Input::Close).unwrap();
    assert_eq!(closed.exit(), FAILED);
}

#[test]
fn an_unreachable_host_reports_the_reason() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let mut pane = connect_to(port, temp_ssh_dir());
    pane.wait_for("cannot connect to 127.0.0.1");
    assert_eq!(pane.exit(), FAILED);
}

#[test]
fn a_jump_host_tunnels_to_the_target_and_each_hop_authenticates() {
    let (jump_port, jump_seen) = serve();
    let (target_port, _server_target_port) = serve();
    let dir = temp_ssh_dir();
    std::fs::write(dir.join("config"), format!("Host inner\n  HostName 127.0.0.1\n  Port {target_port}\n  User ann\n  ProxyJump ann@127.0.0.1:{jump_port}\n")).unwrap();
    let mut pane = Pane { conn: start(request("inner".into(), dir)), seen: String::new() };
    pane.wait_for(&format!("'[127.0.0.1]:{jump_port}'"));
    pane.send("yes\r");
    pane.wait_for("password: ");
    pane.send("secret\r");
    pane.wait_for(&format!("'[127.0.0.1]:{target_port}'"));
    pane.send("yes\r");
    pane.wait_for("Permanently added");
    pane.seen.clear();
    pane.wait_for("password: ");
    pane.send("secret\r");
    pane.wait_for("welcome");
    assert_eq!(jump_seen.tunnels.lock().unwrap().as_slice(), [format!("127.0.0.1:{target_port}")]);
    pane.send("exit\r");
    assert_eq!(pane.exit(), 7);
}

#[test]
fn nested_jump_profiles_use_their_own_destinations_and_authentication() {
    use aster_proto::ssh::{SshAuth, SshOptions, SshProxy};
    let (outer_port, outer_seen) = serve();
    let (inner_port, inner_seen) = serve();
    let (target_port, _server_target_port) = serve();
    let dir = temp_ssh_dir();
    let mut req = request(format!("ann@127.0.0.1:{target_port}"), dir);
    req.profile = SshOptions { proxy: Some(SshProxy::Jump { profile: "inner".into() }), auth: Some(SshAuth::Password), ..Default::default() };
    req.jump_profiles = Arc::new([
        ("inner".into(), (format!("127.0.0.1:{inner_port}"), SshOptions {
            user: Some("ann".into()), auth: Some(SshAuth::Password), proxy: Some(SshProxy::Jump { profile: "outer".into() }), ..Default::default()
        })),
        ("outer".into(), (format!("127.0.0.1:{outer_port}"), SshOptions {
            user: Some("ann".into()), auth: Some(SshAuth::Password), ..Default::default()
        })),
    ].into());
    let mut pane = Pane { conn: start(req), seen: String::new() };
    for port in [outer_port, inner_port, target_port] {
        pane.wait_for(&format!("'[127.0.0.1]:{port}'"));
        pane.send("yes\r");
        pane.seen.clear();
        pane.wait_for("password: ");
        assert!(!pane.seen.contains("Keyboard-interactive"));
        pane.send("secret\r");
        pane.seen.clear();
    }
    pane.wait_for("welcome");
    assert_eq!(*outer_seen.tunnels.lock().unwrap(), [format!("127.0.0.1:{inner_port}")]);
    assert_eq!(*inner_seen.tunnels.lock().unwrap(), [format!("127.0.0.1:{target_port}")]);
    pane.send("exit\r");
    assert_eq!(pane.exit(), 7);
}

fn shared(port: u16, dir: PathBuf) -> Pane {
    let mut req = request(format!("ann@127.0.0.1:{port}"), dir);
    req.share = true;
    Pane { conn: start(req), seen: String::new() }
}

#[test]
fn tabs_to_the_same_host_share_one_login_until_the_last_one_closes() {
    let (port, seen) = serve();
    let dir = temp_ssh_dir();
    let mut first = shared(port, dir.clone());
    first.wait_for("(yes/no)? ");
    first.send("yes\r");
    first.wait_for("password: ");
    first.send("secret\r");
    first.wait_for("welcome");

    let mut req = request(format!("ann@127.0.0.1:{port}"), dir.clone());
    req.share = true;
    req.profile.term = Some("vt100".into());
    req.profile.remember_cwd = Some(false);
    req.cwd = Some("/remote folder".into());
    req.clear_after_connect = false;
    let mut second = Pane { conn: start(req), seen: String::new() };
    second.wait_for("cd '/remote folder' && exec \"$SHELL\" -l");
    assert_eq!(seen.terms.lock().unwrap().as_slice(), ["xterm-256color", "vt100"]);
    assert!(!second.seen.contains("\x1b[2J"));
    assert!(!second.seen.contains("password"), "the second tab reuses the login: {:?}", second.seen);

    first.send("exit\r");
    assert_eq!(first.exit(), 7);
    second.send("still\r");
    second.wait_for("got:still");
    let (ended, connection_ended) = crossbeam_channel::bounded(1);
    *seen.ended.lock().unwrap() = Some(ended);
    second.conn.input.send(Input::Close).unwrap();
    assert_eq!(second.exit(), 0);

    connection_ended.recv_timeout(Duration::from_secs(10)).unwrap();
    let mut third = shared(port, dir);
    third.wait_for("password: ");
}

#[test]
fn unshared_tabs_each_log_in() {
    let (port, _server_port) = serve();
    let dir = temp_ssh_dir();
    let mut req = request(format!("ann@127.0.0.1:{port}"), dir.clone());
    req.profile.x11 = Some(true);
    req.x11_display = "localhost:12.3".into();
    let mut first = Pane { conn: start(req), seen: String::new() };
    first.wait_for("(yes/no)? ");
    first.send("yes\r");
    first.wait_for("password: ");
    first.send("secret\r");
    first.wait_for("welcome");
    assert!(first.seen.contains("X11 forwarding enabled."));
    let mut second = connect_to(port, dir);
    second.wait_for("password: ");
}

#[test]
fn reuse_session_profile_option_overrides_the_global_value() {
    let (port, _server_port) = serve();
    let dir = temp_ssh_dir();
    let mut req = request(format!("ann@127.0.0.1:{port}"), dir);
    req.share = false;
    req.profile.reuse_session = Some(true);
    let mut first = Pane { conn: start(req.clone()), seen: String::new() };
    first.wait_for("(yes/no)? ");
    first.send("yes\r");
    first.wait_for("password: ");
    first.send("secret\r");
    first.wait_for("welcome");

    let mut another = Pane { conn: start(req.clone()), seen: String::new() };
    another.wait_for("welcome");
    assert!(!another.seen.contains("password"));

    req.share = true;
    req.profile.reuse_session = Some(false);
    let mut dedicated = Pane { conn: start(req), seen: String::new() };
    dedicated.wait_for("password: ");
}

fn remembering(port: u16, dir: PathBuf, secrets: Arc<crate::secrets::Memory>) -> Pane {
    let mut req = request(format!("ann@127.0.0.1:{port}"), dir);
    req.secrets = Some(secrets);
    req.remember = true;
    Pane { conn: start(req), seen: String::new() }
}

#[test]
fn a_typed_password_can_be_saved_and_is_then_used_without_asking() {
    use crate::secrets::Secrets;
    let (port, _server_port) = serve();
    let dir = temp_ssh_dir();
    let secrets = Arc::new(crate::secrets::Memory::default());
    let mut first = remembering(port, dir.clone(), secrets.clone());
    first.wait_for("(yes/no)? ");
    first.send("yes\r");
    first.wait_for("password: ");
    first.send("secret\r");
    first.wait_for("for future connections (yes/no)? ");
    first.send("yes\r");
    first.wait_for("welcome");
    let key = crate::secrets::password_key("ann", "127.0.0.1", port);
    assert_eq!(secrets.get(&key).as_deref(), Some("secret"));

    let mut second = remembering(port, dir.clone(), secrets.clone());
    second.wait_for("welcome");
    assert!(!second.seen.contains("password"), "{:?}", second.seen);

    secrets.set(&key, "outdated");
    let mut third = remembering(port, dir, secrets.clone());
    third.wait_for("The saved password was not accepted");
    third.wait_for("password: ");
    assert_eq!(secrets.get(&key), None, "a rejected password is forgotten");
}

#[test]
fn declining_keeps_nothing_and_a_saved_passphrase_unlocks_the_key() {
    use crate::secrets::Secrets;
    let (port, _server_port) = serve();
    let dir = temp_ssh_dir();
    let key = dir.join("work_key");
    std::fs::write(&key, CLIENT_KEY).unwrap();
    std::fs::write(dir.join("config"), format!("Host work\n  HostName 127.0.0.1\n  Port {port}\n  User ann\n  IdentityFile {}\n", key.display())).unwrap();
    let secrets = Arc::new(crate::secrets::Memory::default());
    let open = |secrets: Arc<crate::secrets::Memory>| {
        let mut req = request("work".into(), dir.clone());
        req.secrets = Some(secrets);
        req.remember = true;
        Pane { conn: start(req), seen: String::new() }
    };
    let mut first = open(secrets.clone());
    first.wait_for("(yes/no)? ");
    first.send("yes\r");
    first.wait_for("Enter passphrase");
    first.send("pw\r");
    first.wait_for("for future connections (yes/no)? ");
    first.send("no\r");
    first.wait_for("welcome");
    assert_eq!(secrets.get(&crate::secrets::passphrase_key(&key)), None);
    secrets.set(&crate::secrets::passphrase_key(&key), "pw");
    let mut second = open(secrets);
    second.wait_for("welcome");
    assert!(!second.seen.contains("passphrase"));
}

fn fake_agent() -> String {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            #[cfg(windows)]
            let (path, mut stream) = {
                let path = format!(r"\\.\pipe\{}", temp_ssh_dir().file_name().unwrap().to_string_lossy());
                let server = tokio::net::windows::named_pipe::ServerOptions::new().first_pipe_instance(true).create(&path).unwrap();
                tx.send(path.clone()).unwrap();
                server.connect().await.unwrap();
                (path, server)
            };
            #[cfg(not(windows))]
            let (path, mut stream) = {
                let path = temp_ssh_dir().join("agent.sock").display().to_string();
                let listener = tokio::net::UnixListener::bind(&path).unwrap();
                tx.send(path.clone()).unwrap();
                (path.clone(), listener.accept().await.unwrap().0)
            };
            let _ = path;
            let mut buf = [0u8; 4];
            stream.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"ping");
            stream.write_all(b"pong").await.unwrap();
            stream.flush().await.unwrap();
            let _ = stream.read(&mut buf).await;
        });
    });
    rx.recv().unwrap()
}

#[test]
fn a_forwarded_agent_channel_reaches_the_local_agent_only_when_asked() {
    let (port, _server_port) = serve();
    let dir = temp_ssh_dir();
    let agent = fake_agent();
    std::fs::write(dir.join("config"), format!("Host fwd\n  HostName 127.0.0.1\n  Port {port}\n  User ann\n  ForwardAgent yes\n  IdentityAgent {agent}\n")).unwrap();
    let mut pane = Pane { conn: start(request("fwd".into(), dir.clone())), seen: String::new() };
    pane.wait_for("(yes/no)? ");
    pane.send("yes\r");
    pane.wait_for("password: ");
    pane.send("secret\r");
    pane.wait_for("agent said pong");

    std::fs::write(dir.join("config"), format!("Host plain\n  HostName 127.0.0.1\n  Port {port}\n  User ann\n")).unwrap();
    let mut plain = Pane { conn: start(request("plain".into(), dir)), seen: String::new() };
    plain.wait_for("password: ");
    plain.send("secret\r");
    plain.wait_for("welcome");
    plain.send("hi\r");
    plain.wait_for("got:hi");
    assert!(!plain.seen.contains("agent said"), "no agent channel without ForwardAgent");
}

#[test]
fn echo_server_releases_idle_clients_and_the_listener_on_drop() {
    use std::io::Read;
    let idle = echo_server();
    let idle_port = idle.port;
    drop(idle);
    let _listener = std::net::TcpListener::bind(("127.0.0.1", idle_port)).unwrap();
    for _ in 0..8 {
        let server = echo_server();
        let port = server.port;
        let mut client = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        assert_eq!(round_trip(&mut client, b"ready"), b"ready");
        drop(server);
        match client.read(&mut [0]) {
            Ok(n) => assert_eq!(n, 0),
            Err(error) => assert!(matches!(error.kind(), std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted)),
        }
    }
}

struct EchoServer {
    port: u16,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for EchoServer {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() { let _ = stop.send(()); }
        if let Some(thread) = self.worker.take() { let _ = thread.join(); }
    }
}

fn echo_server() -> EchoServer {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, mut shutdown) = tokio::sync::oneshot::channel();
    let worker = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_io().build().unwrap();
        runtime.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            let mut clients = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    biased;
                    _ = &mut shutdown => break,
                    Some(_) = clients.join_next(), if !clients.is_empty() => {}
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { break };
                        clients.spawn(async move {
                            let (mut reader, mut writer) = stream.split();
                            let _ = tokio::io::copy(&mut reader, &mut writer).await;
                        });
                    }
                }
            }
            clients.shutdown().await;
        });
    });
    EchoServer { port, stop: Some(stop), worker: Some(worker) }
}

fn port_after(text: &str, marker: &str) -> u16 {
    let at = text.find(marker).unwrap_or_else(|| panic!("{marker:?} not in {text:?}")) + marker.len();
    text[at..].chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap()
}

fn round_trip(stream: &mut std::net::TcpStream, payload: &[u8]) -> Vec<u8> {
    exchange(stream, payload, payload.len())
}

fn exchange(stream: &mut std::net::TcpStream, payload: &[u8], answer: usize) -> Vec<u8> {
    use std::io::{Read, Write};
    stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
    stream.write_all(payload).unwrap();
    let mut got = vec![0u8; answer];
    stream.read_exact(&mut got).unwrap();
    got
}

#[test]
fn forwards_from_the_config_start_with_the_connection_and_carry_data() {
    let (port, _server_port) = serve();
    let server = echo_server();
    let echo = server.port;
    let dir = temp_ssh_dir();
    std::fs::write(dir.join("config"), format!("Host fw\n  HostName 127.0.0.1\n  Port {port}\n  User ann\n  LocalForward 0 127.0.0.1:{echo}\n  DynamicForward 0\n  RemoteForward 0 127.0.0.1:{echo}\n  LocalForward nonsense\n")).unwrap();
    let mut pane = Pane { conn: start(request("fw".into(), dir)), seen: String::new() };
    pane.wait_for("(yes/no)? ");
    pane.send("yes\r");
    pane.wait_for("password: ");
    pane.send("secret\r");
    pane.wait_for("welcome");
    assert!(pane.seen.contains("Ignored local forward"), "{:?}", pane.seen);

    let local = port_after(&pane.seen, "Forwarding 127.0.0.1:");
    let mut s = std::net::TcpStream::connect(("127.0.0.1", local)).unwrap();
    assert_eq!(round_trip(&mut s, b"through the tunnel"), b"through the tunnel");

    let socks = port_after(&pane.seen, "SOCKS proxy on 127.0.0.1:");
    let mut s = std::net::TcpStream::connect(("127.0.0.1", socks)).unwrap();
    assert_eq!(exchange(&mut s, &[5, 1, 0], 2), [5, 0]);
    let mut connect = vec![5, 1, 0, 1, 127, 0, 0, 1];
    connect.extend(echo.to_be_bytes());
    assert_eq!(round_trip(&mut s, &connect)[1], 0, "the proxy connects");
    assert_eq!(round_trip(&mut s, b"socks"), b"socks");

    let remote = port_after(&pane.seen, "The server listens on 127.0.0.1:");
    let mut s = std::net::TcpStream::connect(("127.0.0.1", remote)).unwrap();
    assert_eq!(round_trip(&mut s, b"from the server side"), b"from the server side");
}

#[test]
fn a_profile_forward_uses_the_shell_connection_and_carries_data() {
    use aster_proto::ssh_forward::{ForwardKind, ForwardRule};
    let (port, seen) = serve();
    let server = echo_server();
    let echo = server.port;
    let dir = temp_ssh_dir();
    std::fs::write(dir.join("config"), "Host *\n  LocalForward nonsense\n").unwrap();
    let mut req = request(format!("ann@127.0.0.1:{port}"), dir);
    req.interactive_panel = true;
    req.profile.forwards = Some(vec![ForwardRule {
        kind: ForwardKind::Local, listen: "127.0.0.1:0".into(), destination: Some(format!("127.0.0.1:{echo}")), description: "Local test".into(),
    }]);
    let mut pane = Pane { conn: start(req), seen: String::new() };
    pane.trust_host_key();
    pane.wait_for("password: ");
    pane.send("secret\r");
    pane.wait_for("welcome");
    assert!(!pane.seen.contains("Ignored local forward"));
    let local = port_after(&pane.seen, "Forwarding 127.0.0.1:");
    let mut events = pane.conn.events.try_iter();
    assert!(events.any(|event| matches!(event, SshEvent::Forwards(forwards) if forwards.len() == 1 && forwards[0].bound == Ok(u32::from(local)))));
    let mut s = std::net::TcpStream::connect(("127.0.0.1", local)).unwrap();
    assert_eq!(round_trip(&mut s, b"profile forward"), b"profile forward");
    assert_eq!(*seen.tunnels.lock().unwrap(), [format!("127.0.0.1:{echo}")]);
}

#[test]
fn live_forward_commands_reach_a_shared_connection_through_a_jump_host() {
    use aster_proto::ssh_forward::{Command, Forward, ForwardStatus};
    let (jump, _server_jump) = serve();
    let (target, _server_target) = serve();
    let server = echo_server();
    let echo = server.port;
    let dir = temp_ssh_dir();
    std::fs::write(dir.join("config"), format!("Host target\n  HostName 127.0.0.1\n  Port {target}\n  User ann\n  ProxyJump ann@127.0.0.1:{jump}\n")).unwrap();
    let mut req = request("target".into(), dir);
    req.share = true;
    req.interactive_panel = true;
    let mut first = Pane { conn: start(req.clone()), seen: String::new() };
    for _ in 0..2 {
        first.trust_host_key();
        first.wait_for("password: ");
        first.send("secret\r");
        first.seen.clear();
    }
    first.wait_for("welcome");
    let mut second = Pane { conn: start(req), seen: String::new() };
    second.wait_for("welcome");
    let wait = |pane: &Pane, matches: &dyn Fn(&[ForwardStatus]) -> bool| {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if let SshEvent::Forwards(rows) = pane.conn.events.recv_deadline(deadline).unwrap() {
                if matches(&rows) { return rows; }
            }
        }
    };
    let add = |forward| first.conn.input.send(Input::Forward(Command::AddForward(forward))).unwrap();
    let bind = "127.0.0.1".to_owned();
    add(Forward::Local { bind: bind.clone(), port: 0, host: bind.clone(), host_port: echo });
    add(Forward::Remote { bind: bind.clone(), port: 0, host: bind.clone(), host_port: echo });
    add(Forward::Dynamic { bind: bind.clone(), port: 0 });
    let rows = wait(&first, &|rows| rows.len() == 3);
    assert_eq!(wait(&second, &|status| status.len() == 3), rows);
    for row in &rows[..2] {
        let mut socket = std::net::TcpStream::connect((bind.as_str(), row.bound.clone().unwrap() as u16)).unwrap();
        assert_eq!(round_trip(&mut socket, b"live forwarding"), b"live forwarding");
    }
    let dynamic = rows[2].bound.clone().unwrap() as u16;
    let mut socket = std::net::TcpStream::connect((bind.as_str(), dynamic)).unwrap();
    assert_eq!(exchange(&mut socket, &[5, 1, 0], 2), [5, 0]);
    add(Forward::Dynamic { bind: bind.clone(), port: dynamic });
    let with_error = wait(&first, &|rows| rows.len() == 4);
    assert!(with_error[3].bound.is_err());
    for row in &with_error {
        second.conn.input.send(Input::Forward(Command::StopForward(row.index))).unwrap();
    }
    assert!(wait(&first, &|rows| rows.is_empty()).is_empty());
    assert!(wait(&second, &|rows| rows.is_empty()).is_empty());
    for row in rows {
        assert!(std::net::TcpStream::connect((bind.as_str(), row.bound.unwrap() as u16)).is_err());
    }
    first.send("still connected\r");
    first.wait_for("still connected");
}

#[test]
fn typed_host_key_answers_map_to_decisions() {
    use crate::console::HostKeyDecision;
    assert_eq!(typed_host_key_decision(Some(" YES ")), Some(HostKeyDecision::Trust));
    assert_eq!(typed_host_key_decision(Some("no")), Some(HostKeyDecision::Cancel));
    assert_eq!(typed_host_key_decision(None), Some(HostKeyDecision::Cancel));
    assert_eq!(typed_host_key_decision(Some("maybe")), None);
    assert!(HostKeyDecision::Once.accepts() && !HostKeyDecision::Once.remembers());
    assert!(HostKeyDecision::Trust.accepts() && HostKeyDecision::Trust.remembers());
    assert!(!HostKeyDecision::Cancel.accepts());
}

async fn panel_host_key(decision: crate::console::HostKeyDecision) -> (Result<bool, russh::Error>, bool, crate::console::HostKeyPrompt) {
    use russh::client::Handler;
    let dir = temp_ssh_dir();
    let req = request("ann@host".into(), dir.clone());
    let (out, _messages) = crossbeam_channel::unbounded();
    let (input, rx) = tokio::sync::mpsc::unbounded_channel();
    let (events_tx, events) = crossbeam_channel::unbounded();
    let mut console = Console::new(out, rx, (80, 24));
    console.interactive = Some(events_tx);
    let console = Arc::new(Mutex::new(console));
    let dest = context_destination(&req.destination, &req, &req.profile, &console).await.unwrap();
    let (ready, pending) = tokio::sync::oneshot::channel();
    ready.send(()).unwrap();
    let mut handler = Client::new(&dest, &req, console.clone(), pending).await;
    let key = PublicKey::from_openssh(CLIENT_PUB).unwrap().into();
    let check = handler.check_server_key(&key);
    tokio::pin!(check);
    let prompt = loop {
        tokio::select! {
            biased;
            _ = &mut check => panic!("the new key requires confirmation"),
            _ = tokio::task::yield_now() => {}
        }
        if let Ok(SshEvent::HostKey(prompt)) = events.try_recv() { break prompt; }
    };
    input.send(Input::HostKey(crate::console::HostKeyAnswer { id: prompt.id + 1000, decision: crate::console::HostKeyDecision::Trust })).unwrap();
    input.send(Input::HostKey(crate::console::HostKeyAnswer { id: prompt.id, decision })).unwrap();
    let result = check.await;
    (result, dir.join("known_hosts").exists(), prompt)
}

#[tokio::test]
async fn the_host_key_panel_connects_once_without_remembering_the_key() {
    let (result, written, prompt) = panel_host_key(crate::console::HostKeyDecision::Once).await;
    assert!(matches!(result, Ok(true)));
    assert!(!written);
    assert!(prompt.fingerprint.starts_with("SHA256:"));
    assert_eq!(prompt.changed_line, None);
    assert!(prompt.known_hosts.ends_with("known_hosts"));
}

#[tokio::test]
async fn the_host_key_panel_can_trust_or_cancel() {
    let (result, written, _) = panel_host_key(crate::console::HostKeyDecision::Trust).await;
    assert!(matches!(result, Ok(true)));
    assert!(written);
    let (result, written, _) = panel_host_key(crate::console::HostKeyDecision::Cancel).await;
    assert!(matches!(result, Ok(false)));
    assert!(!written);
}

#[test]
fn persistent_reconnects_require_an_explicit_remote_exit_status() {
    let dir = temp_ssh_dir();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut req = request(format!("ann@{}", listener.local_addr().unwrap()), dir);
    req.profile.remote_session = Some(true);
    drop(listener);
    for _ in 0..2 {
        let connection = start(req.clone());
        assert_eq!(connection.exit.recv_timeout(Duration::from_secs(10)).unwrap(), None);
    }
    let (port, _server_port) = serve();
    req.destination = format!("ann@127.0.0.1:{port}");
    for (input, expected) in [("close without status\r", None), ("clean exit\r", Some(0))] {
        let mut pane = Pane { conn: start(req.clone()), seen: String::new() };
        if !req.ssh_dir.join("known_hosts").exists() {
            pane.wait_for("(yes/no)? ");
            pane.send("yes\r");
        }
        pane.wait_for("password: ");
        pane.send("secret\r");
        pane.wait_for("new-session");
        pane.send(input);
        assert_eq!(pane.conn.exit.recv_timeout(Duration::from_secs(10)).unwrap(), expected);
    }
}

#[test]
fn persistent_failures_distinguish_permanent_decisions_from_transport() {
    use russh::Error;
    use std::io::ErrorKind;
    for error in [Error::UnknownKey, Error::KeyChanged { line: 1 }, Error::RequestDenied, Error::UnknownAlgo, Error::InvalidConfig(String::new())] {
        assert_eq!(SessionError::from(error).exit(true), Some(FAILED));
    }
    for reason in [Diagnostic::Denied("test".into()), Diagnostic::Cancelled, Diagnostic::NoAlgorithms("cipher"), Diagnostic::Jumps] {
        assert_eq!(SessionError::from(reason.english()).exit(true), Some(FAILED));
    }
    for kind in [ErrorKind::ConnectionRefused, ErrorKind::TimedOut, ErrorKind::WouldBlock, ErrorKind::NetworkUnreachable] {
        let failure = SessionError::from(Error::IO(kind.into()));
        assert_eq!(failure.exit(true), None);
        assert_eq!(failure.exit(false), Some(FAILED));
    }
    assert_eq!(SessionError::from(Error::IO(ErrorKind::NotFound.into())).exit(true), Some(FAILED));
    assert_eq!(SessionError::from(Error::Disconnect).exit(true), None);
}

#[test]
fn persistent_server_rejection_and_cancel_end_the_connection() {
    let (port, _server_port) = serve();
    let mut req = request(format!("ann@127.0.0.1:{port}"), temp_ssh_dir());
    req.profile.remote_session = Some(true);
    for trust in [false, true] {
        let mut pane = Pane { conn: start(req.clone()), seen: String::new() };
        pane.wait_for("(yes/no)? ");
        if trust {
            pane.send("yes\r");
            for _ in 0..3 {
                pane.wait_for("password: ");
                pane.seen.clear();
                pane.send("wrong\r");
            }
        } else { pane.send("no\r"); }
        assert_eq!(pane.conn.exit.recv_timeout(Duration::from_secs(8)).unwrap(), Some(FAILED));
    }
}

#[test]
fn persistent_dns_and_invalid_algorithms_reach_the_correct_exit_path() {
    let mut req = request("ann@host".into(), temp_ssh_dir());
    req.profile.remote_session = Some(true);
    req.resolve = |_, _| Err(std::io::ErrorKind::WouldBlock.into());
    assert_eq!(start(req.clone()).exit.recv_timeout(Duration::from_secs(5)).unwrap(), None);
    req.resolve = |_, _| Err(std::io::ErrorKind::NotFound.into());
    assert_eq!(start(req.clone()).exit.recv_timeout(Duration::from_secs(5)).unwrap(), Some(FAILED));
    req.resolve = |_, _| panic!("invalid algorithms must be rejected before connecting");
    req.profile.algorithms.get_or_insert_with(Default::default).kex = Some(vec!["invalid".into()]);
    assert_eq!(start(req).exit.recv_timeout(Duration::from_secs(5)).unwrap(), Some(FAILED));
}

#[test]
fn persistent_prompt_cancellation_and_jump_cycles_end_without_retry() {
    let (port, _server_port) = serve();
    let mut req = request(format!("127.0.0.1:{port}"), temp_ssh_dir());
    req.profile.remote_session = Some(true);
    req.verify_host_keys = false;
    for prompt in ["Login as: ", "password: "] {
        let mut pane = Pane { conn: start(req.clone()), seen: String::new() };
        pane.wait_for(prompt);
        pane.send("\x03");
        pane.wait_for("SSH connection cancelled");
        assert_eq!(pane.exit(), FAILED);
        req.profile.user = Some("ann".into());
    }
    req.profile.proxy = Some(SshProxy::Jump { profile: "cycle".into() });
    req.jump_profiles = Arc::new([("cycle".into(), (req.destination.clone(), req.profile.clone()))].into());
    let mut pane = Pane { conn: start(req), seen: String::new() };
    pane.wait_for("too many jump hosts");
    assert_eq!(pane.exit(), FAILED);
}

#[test]
fn files_only_and_refused_shell_sessions_list_files_until_closed() {
    for explicit in [true, false] {
        let root = temp_ssh_dir();
        std::fs::write(root.join("found.txt"), b"file").unwrap();
        let (port, seen) = serve_files(Some(root));
        seen.refuse_shell.store(!explicit, std::sync::atomic::Ordering::Relaxed);
        let mut req = request(format!("ann@127.0.0.1:{port}"), temp_ssh_dir());
        req.profile.files_only = Some(explicit);
        let mut pane = Pane { conn: start(req), seen: String::new() };
        pane.wait_for("(yes/no)? ");
        pane.send("yes\r");
        pane.wait_for("password: ");
        pane.send("secret\r");
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        loop {
            if let SshEvent::FilesOnly(_) = pane.conn.events.recv_deadline(deadline).unwrap() { break; }
        }
        assert_eq!(seen.terms.lock().unwrap().is_empty(), explicit);
        assert!(pane.conn.exit.is_empty());
        pane.conn.input.send(Input::Sftp(crate::sftp::Request::List { id: 2, paths: vec![String::new()] })).unwrap();
        let response = pane.conn.files.recv_deadline(deadline).unwrap();
        assert!(matches!(response, crate::sftp::Reply::Listing { id: 2, entries, .. } if entries.iter().any(|e| e.name == "found.txt")));
        pane.conn.input.send(Input::Close).unwrap();
        assert_eq!(pane.exit(), 0);
    }
}

#[test]
fn files_only_notice_ignores_shell_output_after_the_greeting() {
    assert!(files_only_notice(b"\r\nOnly SFTP connections are allowed.\n", false));
    assert!(!files_only_notice(b"welcome\nSFTP only\n", false));
    assert!(!files_only_notice(b"notes on an SFTP-only account", false));
}

#[test]
fn files_only_notice_accepts_a_banner_before_the_explicit_refusal() {
    assert!(files_only_notice(b"This service allows sftp connections only.\r\n", true));
    assert!(files_only_notice(b"Welcome\r\nThis service allows sftp connections only.\r\n", false));
    assert!(!files_only_notice(b"Welcome\r\n$ echo This service allows sftp connections only.\r\n", false));
}

#[test]
fn accepted_key_stops_key_attempts_when_only_password_remains() {
    let (port, seen) = serve();
    seen.key_then_password.store(true, std::sync::atomic::Ordering::Relaxed);
    let dir = temp_ssh_dir();
    std::fs::write(dir.join("one"), CLIENT_KEY).unwrap();
    std::fs::write(dir.join("unused"), "unused").unwrap();
    let mut req = request(format!("ann@127.0.0.1:{port}"), dir.clone());
    req.profile.identity_files = Some(vec![dir.join("one").display().to_string(), dir.join("unused").display().to_string()]);
    req.verify_host_keys = false;
    req.use_agent = false;
    let mut pane = Pane { conn: start(req), seen: String::new() };
    pane.wait_for("Enter passphrase for key");
    pane.send("pw\r");
    pane.wait_for("password: ");
    assert!(!pane.seen.contains("unused"));
    pane.send("secret\r");
    pane.wait_for("welcome");
    pane.send("exit\r");
    assert_eq!(pane.exit(), 7);
}

#[test]
fn password_partial_success_continues_with_the_next_factor() {
    let (port, seen) = serve();
    seen.password_then_interactive.store(true, std::sync::atomic::Ordering::Relaxed);
    let mut req = request(format!("ann@127.0.0.1:{port}"), temp_ssh_dir());
    req.verify_host_keys = false;
    req.use_agent = false;
    let mut pane = Pane { conn: start(req), seen: String::new() };
    pane.wait_for("password: ");
    pane.send("secret\r");
    pane.wait_for("Account label");
    assert_eq!(pane.seen.matches("password: ").count(), 1);
    pane.conn.input.send(Input::Close).unwrap();
    pane.exit();
}

#[test]
fn close_interrupts_unanswered_handshake() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let pane = connect_to(listener.local_addr().unwrap().port(), temp_ssh_dir());
    let (_peer, _) = listener.accept().unwrap();
    pane.conn.input.send(Input::Close).unwrap();
    assert_eq!(pane.conn.exit.recv_timeout(Duration::from_secs(2)), Ok(Some(0)));
}

#[test]
fn unanswered_channel_does_not_block_another_tab() {
    let (port, seen) = serve();
    let dir = temp_ssh_dir();
    let mut first = shared(port, dir.clone());
    first.wait_for("(yes/no)? ");
    first.send("yes\r");
    first.wait_for("password: ");
    first.send("secret\r");
    first.wait_for("welcome");
    let (tx, rx) = crossbeam_channel::bounded(1);
    *seen.hold_open.lock().unwrap() = Some(tx);
    let stalled = shared(port, dir.clone());
    let _reply = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let mut third = shared(port, dir);
    third.wait_for("welcome");
    stalled.conn.input.send(Input::Close).unwrap();
    assert_eq!(stalled.conn.exit.recv_timeout(Duration::from_secs(2)), Ok(Some(0)));
}

#[test]
fn vault_waits_do_not_starve_ssh_or_block_close() {
    struct Locked(crossbeam_channel::Sender<()>, crossbeam_channel::Receiver<()>);
    impl crate::secrets::Secrets for Locked {
        fn get(&self, _: &str) -> Option<String> {
            self.0.send(()).unwrap();
            let _ = self.1.recv();
            None
        }
        fn set(&self, _: &str, _: &str) -> bool { false }
        fn delete(&self, _: &str) {}
    }
    let (port, _server_port) = serve();
    let mut peer = connect_to(port, temp_ssh_dir());
    peer.wait_for("(yes/no)? ");
    peer.send("yes\r");
    peer.wait_for("password: ");
    peer.send("secret\r");
    peer.wait_for("welcome");
    let (entered, waiting) = crossbeam_channel::unbounded();
    let (release, locked) = crossbeam_channel::bounded(0);
    let mut pending = Vec::new();
    for _ in 0..2 {
        let mut req = request(format!("ann@127.0.0.1:{port}"), temp_ssh_dir());
        req.verify_host_keys = false;
        req.profile.auth = Some(SshAuth::Password);
        req.secrets = Some(Arc::new(Locked(entered.clone(), locked.clone())));
        pending.push(start(req));
        waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    }
    peer.send("ping\r");
    pending[0].input.send(Input::Close).unwrap();
    pending[0].exit.recv_timeout(Duration::from_secs(3)).unwrap();
    peer.wait_for("got:ping");
    pending[1].input.send(Input::Close).unwrap();
    drop(release);
}

#[tokio::test]
async fn initial_forwards_publish_one_complete_snapshot() {
    use crate::forward::Forward;
    let (forwards, mut worker) = ForwardWorker::new();
    let conn = Arc::new(Conn { handle: None, jump: None, incoming: Incoming::default(), forwards, transfers: crate::sftp::transfer_slots(), timeout: Duration::from_secs(2) });
    let (out, messages) = crossbeam_channel::unbounded();
    let console = Arc::new(Mutex::new(Console::new(out, tokio::sync::mpsc::unbounded_channel().1, (80, 24))));
    let base = std::path::Path::new(".");
    let mut dest = destination::resolve("ann@host", &destination::Context {
        config: "", ssh_dir: base, home: base, read: &|_| None, default_user: "ann", default_term: "term",
    });
    start_forwards(&conn, &mut worker, &dest, &console).await;
    assert_eq!(worker.publications, 0);
    let local = Forward::Dynamic { bind: "127.0.0.1".into(), port: 0 };
    let remote = Forward::Remote { bind: "127.0.0.1".into(), port: 0, host: "localhost".into(), host_port: 80 };
    dest.forwards = vec![local.clone(), remote.clone(), local];
    start_forwards(&conn, &mut worker, &dest, &console).await;
    assert_eq!(worker.publications, 1);
    let rows = conn.forwards.statuses.borrow().clone();
    assert_eq!(rows.len(), 3);
    for (index, row) in rows.iter().enumerate() {
        assert_eq!(row.index, index);
        assert_eq!(row.forward, dest.forwards[index]);
        assert_eq!(row.bound.is_err(), index == 1);
    }
    assert_eq!(messages.len(), 3);
    let next = worker.add(&conn, remote).await;
    assert_eq!(next.index, 3);
    assert_eq!(worker.publications, 2);
    assert_eq!(conn.forwards.statuses.borrow()[3], next);
}

#[tokio::test]
async fn forward_accept_failure_updates_shared_status() {
    use crate::forward::Forward;
    use aster_proto::ssh_forward::Command;
    let (forwards, mut worker) = ForwardWorker::new();
    let conn = Arc::new(Conn { handle: None, jump: None, incoming: Incoming::default(), forwards, transfers: crate::sftp::transfer_slots(), timeout: Duration::from_secs(2) });
    let mut first = conn.forwards.statuses.clone();
    let mut second = first.clone();
    let forward = Forward::Dynamic { bind: "127.0.0.1".into(), port: 0 };
    let failure = worker.failure.clone();
    let status = worker.add(&conn, forward).await;
    assert!(status.bound.is_ok());
    first.borrow_and_update();
    second.borrow_and_update();
    let task = tokio::spawn(worker.run(Arc::downgrade(&conn)));
    failure.send((status.index, "accept failed".into())).unwrap();
    for receiver in [&mut first, &mut second] {
        tokio::time::timeout(Duration::from_secs(3), receiver.changed()).await.unwrap().unwrap();
        assert_eq!(receiver.borrow()[0].bound, Err("accept failed".into()));
    }
    conn.forwards.commands.send(Command::StopForward(status.index)).unwrap();
    tokio::time::timeout(Duration::from_secs(3), first.changed()).await.unwrap().unwrap();
    assert!(first.borrow().is_empty());
    drop(conn);
    task.await.unwrap();
}

#[test]
fn shell_stays_interactive_while_sftp_waits_for_its_channel() {
    let (port, seen) = serve_files(Some(temp_ssh_dir()));
    let mut pane = connect_to(port, temp_ssh_dir());
    pane.wait_for("(yes/no)? ");
    pane.send("yes\r");
    pane.wait_for("password: ");
    pane.send("secret\r");
    pane.wait_for("welcome");
    let (tx, rx) = crossbeam_channel::bounded(1);
    *seen.hold_open.lock().unwrap() = Some(tx);
    pane.conn.input.send(Input::Sftp(crate::sftp::Request::List { id: 1, paths: vec!["/".into()] })).unwrap();
    let reply = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    for i in 0..8 { pane.send(&format!("marker{i}\r")); }
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let mut output = String::new();
    while let Ok(bytes) = pane.conn.output.recv_deadline(deadline) {
        output.push_str(&String::from_utf8_lossy(&bytes));
        if output.contains("got:marker7") { break; }
    }
    let delivered = (0..8).filter(|i| output.contains(&format!("got:marker{i}"))).count();
    assert_eq!(delivered, 8);
    pane.conn.input.send(Input::Close).unwrap();
    assert_eq!(pane.conn.exit.recv_timeout(Duration::from_secs(2)), Ok(Some(0)));
    drop(reply);
}

#[tokio::test]
async fn paused_output_bounds_bytes_and_resumes_in_order() {
    for drain in [None, Some(OutputDrain::default())] {
        tokio::time::timeout(Duration::from_secs(10), paused_output(drain)).await.unwrap();
    }
}

async fn paused_output(drain: Option<OutputDrain>) {
    let flow = drain.as_ref().map(|d| d.0.as_ref());
    let (sender, output) = crossbeam_channel::unbounded();
    let (_tx, input) = tokio::sync::mpsc::unbounded_channel();
    let console = Console::new(sender, input, (80, 24));
    let sink = console.sink();
    let block = 32 * 1024;
    let mut writing = std::pin::pin!(async {
        for i in 0..2048 {
            assert!(deliver(&sink, &vec![i as u8; block], flow).await);
        }
    });
    tokio::select! {
        biased;
        _ = &mut writing => {}
        _ = std::future::ready(()) => {}
    }
    assert_eq!(output.len() * block, 2 * 1024 * 1024);
    let reading = async {
        for i in 0..2048 {
            let bytes = loop {
                assert!(output.len() <= 64);
                if let Ok(bytes) = output.try_recv() {
                    if let Some(drain) = &drain { drain.dequeued(); }
                    break bytes;
                }
                tokio::task::yield_now().await;
            };
            assert_eq!(bytes.len(), block);
            assert!(bytes.iter().all(|&b| b == i as u8));
        }
    };
    tokio::join!(writing, reading);
    assert!(output.is_empty());
    assert!(deliver(&sink, &vec![3; block * 2 + 1], flow).await);
    for expected in [block, block, 1] {
        assert_eq!(output.try_recv().unwrap().len(), expected);
        if let Some(drain) = &drain { drain.dequeued(); }
    }
    assert!(output.is_empty());
    drop(output);
    assert!(!deliver(&sink, &[1], flow).await);
}

#[test]
fn ssh_output_backpressure_preserves_close_and_peer() {
    let (port, seen) = serve_files(Some(temp_ssh_dir()));
    let req = request(format!("ann@127.0.0.1:{port}"), temp_ssh_dir());
    let (conn, _reads, _drain) = start_with_notifications(req, str::to_owned, Diagnostic::english, None);
    let mut pane = Pane { conn, seen: String::new() };
    pane.wait_for("(yes/no)? ");
    pane.send("yes\r");
    pane.wait_for("password: ");
    pane.send("secret\r");
    pane.wait_for("welcome");
    let (sent, received) = crossbeam_channel::bounded(1);
    *seen.marker.lock().unwrap() = Some(sent);
    pane.send("pause reader\r");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while pane.conn.output.len() < 64 {
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    pane.send("marker\r");
    assert_eq!(received.recv_timeout(Duration::from_secs(3)), Ok(()));
    let mut peer = connect_to(port, temp_ssh_dir());
    peer.wait_for("(yes/no)? ");
    peer.send("yes\r");
    peer.wait_for("password: ");
    peer.send("secret\r");
    peer.wait_for("welcome");
    peer.send("independent\r");
    peer.wait_for("got:independent");
    assert_eq!(pane.conn.output.len(), 64);
    pane.conn.input.send(Input::Close).unwrap();
    assert_eq!(pane.conn.exit.recv_timeout(Duration::from_secs(2)), Ok(Some(0)));
    peer.send("exit\r");
    assert_eq!(peer.exit(), 7);
}

#[test]
fn proxy_factory_receives_expanded_command_once_and_can_refuse_launch() {
    static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    fn prepare(command: &str) -> std::io::Result<std::process::Command> {
        assert_eq!(command, "proxy example.invalid 2201 ann %");
        CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(std::io::Error::other("factory refused"))
    }
    let mut req = request("ann@example.invalid:2201".into(), temp_ssh_dir());
    req.profile.proxy = Some(SshProxy::Command { command: "proxy %h %p %r %%".into() });
    let mut pane = Pane { conn: start_with_proxy_factory(req, str::to_owned, Diagnostic::english, prepare), seen: String::new() };
    pane.wait_for("factory refused");
    assert_eq!(pane.exit(), FAILED);
    assert_eq!(CALLS.load(std::sync::atomic::Ordering::SeqCst), 1);
}

fn controlled_pane(port: u16) -> (Pane, Arc<crate::console::TestIo>) {
    pane_with_flow(port, None)
}

fn pane_with_flow(port: u16, drain: Option<&OutputDrain>) -> (Pane, Arc<crate::console::TestIo>) {
    let (send, output) = crossbeam_channel::unbounded();
    let (input, commands) = tokio::sync::mpsc::unbounded_channel();
    let (finished, exit) = crossbeam_channel::bounded(1);
    let (reply, files) = crossbeam_channel::unbounded();
    let mut console = Console::new(send, commands, (80, 24));
    console.flow = drain.map(|d| d.0.clone());
    let io = console.io.clone();
    let mut req = request(format!("ann@127.0.0.1:{port}"), temp_ssh_dir());
    req.verify_host_keys = false;
    runtime().unwrap().spawn(async move { let _ = finished.send(run(req, console, reply).await); });
    let mut pane = Pane { conn: Connection { output, input, exit, files, events: crossbeam_channel::never(), shell_open: Default::default() }, seen: String::new() };
    pane.wait_for("password: ");
    pane.send("secret\r");
    pane.wait_for("welcome");
    (pane, io)
}

fn signal(event: &tokio::sync::Notify) {
    runtime().unwrap().block_on(async {
        tokio::time::timeout(Duration::from_secs(8), event.notified()).await.unwrap();
    });
}

#[test]
fn failed_write_drains_accepted_packet_once_or_stops_on_close() {
    for close in [false, true] {
        let (port, _seen) = serve();
        let drain = OutputDrain::default();
        let (pane, io) = pane_with_flow(port, Some(&drain));
        pane.send("pause reader\r");
        signal(&io.full);
        io.stalled.store(true, std::sync::atomic::Ordering::SeqCst);
        pane.send("write\r");
        signal(&io.pause);
        io.resume.notify_one();
        signal(&io.failed);
        if close {
            pane.conn.input.send(Input::Close).unwrap();
            assert_eq!(pane.exit(), 0);
        } else {
            for i in 0..65 {
                let bytes = pane.conn.output.recv_timeout(Duration::from_secs(5)).unwrap();
                drain.dequeued();
                assert_eq!(bytes.len(), 8192);
                assert!(bytes.iter().all(|&b| b == i));
            }
            assert_eq!(pane.exit(), FAILED);
            assert!(pane.conn.output.is_empty());
        }
    }
}

fn factory_session(destination: String, dir: &std::path::Path, factory: Option<ProxyFactory>) -> Pane {
    let mut req = request(destination, dir.into());
    req.share = true;
    req.verify_host_keys = false;
    Pane { conn: start_session(req, str::to_owned, Diagnostic::english, factory), seen: String::new() }
}

fn login(pane: &mut Pane) {
    pane.wait_for("password: ");
    pane.seen.clear();
    pane.send("secret\r");
}

fn no_proxy(_: &str) -> std::io::Result<std::process::Command> { Err(std::io::ErrorKind::Unsupported.into()) }

#[test]
fn factory_pool_reopens_after_channel_refusal() {
    use std::sync::atomic::Ordering;
    let (port, seen) = serve();
    let dir = temp_ssh_dir();
    let connect = || factory_session(format!("ann@127.0.0.1:{port}"), &dir, Some(no_proxy));
    let mut first = connect();
    login(&mut first);
    first.wait_for("welcome");
    seen.refuse_next.store(true, Ordering::SeqCst);
    let mut second = connect();
    login(&mut second);
    second.wait_for("welcome");
    assert_eq!(seen.logins.load(Ordering::SeqCst), 2);
    first.send("alive\r");
    first.wait_for("got:alive");
}

#[test]
fn factory_pool_separates_and_reuses_jump_hosts() {
    use std::sync::atomic::Ordering;
    let (jump, seen) = serve();
    let (target, _server_target) = serve();
    let dir = temp_ssh_dir();
    std::fs::write(dir.join("config"), format!("Host target\n  HostName 127.0.0.1\n  Port {target}\n  User ann\n  ProxyJump ann@127.0.0.1:{jump}\n")).unwrap();
    let mut direct = factory_session(format!("ann@127.0.0.1:{jump}"), &dir, None);
    login(&mut direct);
    direct.wait_for("welcome");
    let mut inner = factory_session("target".into(), &dir, Some(no_proxy));
    login(&mut inner);
    login(&mut inner);
    inner.wait_for("welcome");
    assert_eq!(seen.logins.load(Ordering::SeqCst), 2);
    let mut other = factory_session(format!("ann@127.0.0.1:{jump}"), &dir, Some(no_proxy));
    login(&mut other);
    other.wait_for("welcome");
    let (next_target, _next) = serve();
    std::fs::write(dir.join("config"), format!("Host target\n  HostName 127.0.0.1\n  Port {next_target}\n  User ann\n  ProxyJump ann@127.0.0.1:{jump}\n")).unwrap();
    let mut reused = factory_session("target".into(), &dir, Some(no_proxy));
    login(&mut reused);
    reused.wait_for("welcome");
    assert_eq!(seen.logins.load(Ordering::SeqCst), 3);
}

#[test]
fn read_ids_survive_errors_and_hold_the_preview_budget_until_release() {
    use crate::sftp::{Request as FileRequest, Reply};
    let root = temp_ssh_dir();
    std::fs::write(root.join("note"), b"content").unwrap();
    let (port, _server) = serve_files(Some(root));
    let mut req = request(format!("ann@127.0.0.1:{port}"), temp_ssh_dir());
    req.verify_host_keys = false;
    let (conn, reads) = start_with_reads(req, str::to_owned, Diagnostic::english, None);
    let mut pane = Pane { conn, seen: String::new() };
    login(&mut pane);
    pane.wait_for("welcome");
    let wait = Duration::from_secs(8);
    let preview = |id, path: &str| reads.submit(id, FileRequest::View { remote: path.into(), preview: true, target: None }).unwrap();
    let old = preview(1, "/note").recv_timeout(wait).unwrap();
    assert!(old.lease.is_current());
    assert_eq!(old.id, 1);
    let obsolete = preview(2, "/note");
    assert!(!old.lease.is_current());
    let latest = preview(3, "/missing");
    assert!(matches!(obsolete.recv_timeout(wait), Err(crossbeam_channel::RecvTimeoutError::Disconnected)));
    reads.cancel_preview(2);
    let explicit = reads.submit(4, FileRequest::View { remote: "/note".into(), preview: false, target: Some(31) }).unwrap().recv_timeout(wait).unwrap();
    assert!(matches!(explicit.reply, Reply::Viewed { target: Some(31), result: Ok(ref data), .. } if data == b"content"));
    assert!(latest.is_empty());
    drop(old);
    let error = latest.recv_timeout(wait).unwrap();
    assert_eq!(error.id, 3);
    assert!(matches!(error.reply, Reply::Viewed { result: Err(_), .. }));
    assert!(error.lease.is_current());
    let next = preview(5, "/note");
    reads.cancel_preview(5);
    assert!(matches!(next.recv_timeout(wait), Err(crossbeam_channel::RecvTimeoutError::Disconnected)));
    assert!(!error.lease.is_current());
    drop(error);
    let reply = preview(6, "/note").recv_timeout(wait).unwrap();
    let list = reads.submit(7, FileRequest::List { id: 7, paths: vec!["/".into()] }).unwrap();
    assert!(!reply.lease.is_current());
    assert!(matches!(list.recv_timeout(wait).unwrap().reply, Reply::Listing { id: 7, .. }));
    assert!(explicit.lease.is_current());
    pane.send("exit\r");
    assert_eq!(pane.exit(), 7);
    assert!(!explicit.lease.is_current());
}

#[test]
fn opening_sftp_cancels_once_and_fails_pending_on_channel_exit() {
    use crate::sftp::{Request as FileRequest, Reply};
    for finish in ["close", "reject", "accept"] {
        let root = temp_ssh_dir();
        let (port, seen) = serve_files(Some(root.clone()));
        let (pane, _) = controlled_pane(port);
        let (signal, waiting) = crossbeam_channel::bounded(1);
        *seen.hold_open.lock().unwrap() = Some(signal);
        let local = temp_ssh_dir().join("item");
        std::fs::write(&local, b"body").unwrap();
        let send = |r| pane.conn.input.send(Input::Sftp(r)).unwrap();
        send(FileRequest::Upload { id: 1, local, dir: "/".into(), choice: aster_proto::download::Collision::KeepBoth });
        let channel = waiting.recv_timeout(Duration::from_secs(5)).unwrap();
        send(FileRequest::Cancel { id: 1 });
        send(FileRequest::List { id: 2, paths: vec!["/".into()] });
        let receive = || pane.conn.files.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_eq!(receive(), Reply::Failed { id: Some(1), error: "cancelled".into() });
        match finish {
            "accept" => {
                runtime().unwrap().block_on(channel.accept());
                assert!(matches!(receive(), Reply::Listing { id: 2, .. }));
            }
            "reject" => {
                runtime().unwrap().block_on(channel.reject(russh::ChannelOpenFailure::AdministrativelyProhibited));
                assert!(matches!(receive(), Reply::NavigationFailed { id: 2, .. }));
            }
            _ => {
                pane.send("exit\r");
                assert_eq!(pane.exit(), 7);
                assert!(matches!(receive(), Reply::NavigationFailed { id: 2, .. }));
                drop(channel);
            }
        }
        assert!(!root.join("item").exists());
        assert!(pane.conn.files.is_empty());
    }
}

#[test]
fn stalled_shell_write_allows_sftp_cancel() {
    use crate::sftp::{Request as FileRequest, Reply};
    let root = temp_ssh_dir();
    std::fs::write(root.join("conf"), b"content").unwrap();
    let (port, seen) = serve_files(Some(root));
    let (mut pane, io) = controlled_pane(port);
    let (send, receive_channel) = crossbeam_channel::bounded(1);
    *seen.bulk.lock().unwrap() = Some(send);
    pane.send("bulk output\r");
    let channel = receive_channel.recv_timeout(Duration::from_secs(5)).unwrap();
    pane.conn.input.send(Input::Sftp(FileRequest::Edit { id: 8, remote: "/conf".into(), dir: temp_ssh_dir() })).unwrap();
    let receive = || pane.conn.files.recv_timeout(Duration::from_secs(5)).unwrap();
    loop {
        match receive() {
            Reply::Progress { .. } => {}
            Reply::Editing { id: 8, .. } => break,
            other => panic!("{other:?}"),
        }
    }
    io.stalled.store(true, std::sync::atomic::Ordering::SeqCst);
    pane.send("write\r");
    signal(&io.pause);
    pane.conn.input.send(Input::Resize(90, 30)).unwrap();
    pane.send("next\r");
    runtime().unwrap().block_on(async {
        for i in 0..8 { channel.data_bytes(format!("marker-{i}\r\n").into_bytes()).await.unwrap(); }
    });
    pane.conn.input.send(Input::Sftp(FileRequest::Cancel { id: 8 })).unwrap();
    assert_eq!(receive(), Reply::Failed { id: Some(8), error: "cancelled".into() });
    pane.wait_for("marker-7\r\n");
    for i in 0..8 { assert_eq!(pane.seen.matches(&format!("marker-{i}\r\n")).count(), 1); }
    pane.conn.input.send(Input::Close).unwrap();
    assert_eq!(pane.exit(), 0);
}

#[test]
fn full_open_queue_keeps_shell_interactive() {
    use crate::sftp::{Request as FileRequest, Reply};
    let (port, seen) = serve_files(Some(temp_ssh_dir()));
    let (mut pane, _) = controlled_pane(port);
    let (signal, waiting) = crossbeam_channel::bounded(1);
    *seen.hold_open.lock().unwrap() = Some(signal);
    for id in 0..=4096 {
        pane.conn.input.send(Input::Sftp(FileRequest::PasteImage { id, local: "pending".into() })).unwrap();
    }
    let channel = waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    pane.send("marker-full\r");
    pane.conn.input.send(Input::Sftp(FileRequest::Cancel { id: 4095 })).unwrap();
    let receive = || pane.conn.files.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(matches!(receive(), Reply::Failed { id: Some(4096), .. }));
    assert_eq!(receive(), Reply::Failed { id: Some(4095), error: "cancelled".into() });
    pane.wait_for("got:marker-full");
    pane.conn.input.send(Input::Close).unwrap();
    assert_eq!(pane.exit(), 0);
    assert_eq!(pane.conn.files.try_iter().count(), 4095);
    drop(channel);
}

#[test]
fn shared_connection_limits_transfers_across_panes() {
    use crate::sftp::{Request as FileRequest, Reply};
    let root = temp_ssh_dir();
    std::fs::write(root.join("conf"), vec![1; 32768]).unwrap();
    let (port, seen) = serve_files(Some(root));
    let dir = temp_ssh_dir();
    let mut pane = shared(port, dir.clone());
    pane.wait_for("(yes/no)? ");
    pane.send("yes\r");
    pane.wait_for("password: ");
    pane.send("secret\r");
    pane.wait_for("welcome");
    let conn = pool().lock().unwrap().iter().find(|(k, _)| k.last().unwrap().ssh_dir == dir).unwrap().1.conn.upgrade().unwrap();
    let (send, receive) = crossbeam_channel::unbounded();
    let (ready, copies) = crossbeam_channel::unbounded();
    let resume = Arc::new(tokio::sync::Semaphore::new(0));
    let open = || {
        let mut files = runtime().unwrap().block_on(open_files(&conn, send.clone())).unwrap();
        let slots = files.0.hold_copies(ready.clone(), resume.clone());
        (files, slots)
    };
    let (first, left) = open();
    let (second, right) = open();
    assert_eq!(seen.logins.load(std::sync::atomic::Ordering::SeqCst), 1);
    let _runtime = runtime().unwrap().enter();
    let submit = |id: u64| {
        let files = if id.is_multiple_of(2) { &first } else { &second };
        files.0.handle(FileRequest::Download { id, remote: "/conf".into(), dir: dir.join(id.to_string()), choice: aster_proto::download::Collision::Overwrite });
    };
    let timeout = Duration::from_secs(10);
    let mut bytes = 0;
    for id in 0..8 {
        submit(id);
        bytes += copies.recv_timeout(timeout).unwrap();
    }
    for id in 8..16 { submit(id); }
    assert!(Arc::ptr_eq(&left, &right));
    assert_eq!(bytes, 524288);
    assert_eq!(left.available_permits(), 0);
    assert_eq!(right.available_permits(), 0);
    let next = || loop {
        match receive.recv_timeout(timeout).unwrap() {
            Reply::Progress { .. } => {}
            other => break other,
        }
    };
    second.0.handle(FileRequest::List { id: 20, paths: vec!["/".into()] });
    assert!(matches!(next(), Reply::Listing { id: 20, .. }));
    first.0.handle(FileRequest::Cancel { id: 14 });
    assert_eq!(next(), Reply::Failed { id: Some(14), error: "cancelled".into() });
    assert!(copies.is_empty());
    resume.add_permits(15);
    for _ in 0..15 { assert!(matches!(next(), Reply::Downloaded { .. })); }
    assert_eq!(left.available_permits(), 8);
    pane.conn.input.send(Input::Close).unwrap();
    assert_eq!(pane.exit(), 0);
}

#[test]
fn nine_identity_reads_share_eight_file_permits() {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().max_blocking_threads(1).build().unwrap();
    let dir = temp_ssh_dir();
    let key = dir.join("identity");
    std::fs::write(&key, HOST_KEY).unwrap();
    let req = request("ann@localhost".into(), dir);
    let console = Arc::new(Mutex::new(Console::new(crossbeam_channel::unbounded().0, tokio::sync::mpsc::unbounded_channel().1, (80, 24))));
    let slots = Arc::new(tokio::sync::Semaphore::new(8));
    rt.block_on(crate::file_work::TEST_SLOTS.scope(slots.clone(), async {
        let (ready, waiting) = tokio::sync::oneshot::channel();
        let (release, held) = crossbeam_channel::bounded::<()>(0);
        let work = tokio::task::spawn_blocking(move || {
            ready.send(()).unwrap();
            let _ = held.recv();
        });
        waiting.await.unwrap();
        let mut vaults = vec![VaultKeys::new(); 9];
        let mut reads: Vec<_> = vaults.iter_mut().map(|vault| Box::pin(load_key(&key, vault, &console, &req))).collect();
        for read in &mut reads {
            tokio::select! {
                biased;
                _ = read => panic!(),
                _ = std::future::ready(()) => {}
            }
        }
        let admitted = 8 - slots.available_permits();
        drop(release);
        work.await.unwrap();
        assert_eq!(admitted, 8);
        for read in reads { assert!(read.await.is_some()); }
        assert_eq!(slots.available_permits(), 8);
    }));
}

#[test]
fn shared_output_backpressure_preserves_close_and_peer() {
    check_shared_output(128, false);
}

#[test]
fn shared_transport_resumes_after_saturation() {
    check_shared_output(180, false);
}

#[test]
fn isolated_shell_uses_a_dedicated_jump_under_saturation() {
    check_shared_output(180, true);
}

fn check_shared_output(blocks: usize, isolated: bool) {
    const BLOCK: usize = 32768;
    const COUNT: usize = 2048;
    for close in [true, false] {
        let (port, seen) = serve();
        let dir = temp_ssh_dir();
        let host = format!("ann@127.0.0.1:{port}");
        let mut pane = factory_session(host.clone(), &dir, None);
        login(&mut pane);
        pane.wait_for("welcome");
        let target = isolated.then(serve);
        let mut peer = if let Some((end, _server)) = &target {
            std::fs::write(dir.join("config"), format!("Host target\n  HostName 127.0.0.1\n  Port {end}\n  User ann\n  ProxyJump {host}\n")).unwrap();
            let mut req = request("target".into(), dir);
            req.share = true;
            req.profile.reuse_session = Some(false);
            req.verify_host_keys = false;
            let mut peer = Pane { conn: start(req), seen: String::new() };
            loop {
                let part = peer.conn.output.recv_timeout(Duration::from_secs(8)).unwrap();
                peer.seen.push_str(&String::from_utf8_lossy(&part));
                if peer.seen.contains("welcome") { break; }
                if peer.seen.contains("password: ") {
                    peer.seen.clear();
                    peer.send("secret\r");
                }
            }
            peer
        } else { factory_session(host, &dir, None) };
        peer.wait_for("welcome");
        let logins = seen.logins.load(std::sync::atomic::Ordering::SeqCst);
        let (send, receive) = crossbeam_channel::bounded(1);
        *seen.bulk.lock().unwrap() = Some(send);
        pane.send("bulk output\r");
        let channel = receive.recv_timeout(Duration::from_secs(5)).unwrap();
        let (full, ready) = crossbeam_channel::bounded(1);
        let (resume, next) = tokio::sync::oneshot::channel();
        let sender = runtime().unwrap().spawn(async move {
            for i in 0..blocks {
                channel.data_bytes(vec![i as u8; BLOCK]).await.unwrap();
            }
            full.send(()).unwrap();
            if next.await.is_err() { return; }
            for i in blocks..COUNT {
                if channel.data_bytes(vec![i as u8; BLOCK]).await.is_err() { return; }
            }
            let _ = channel.exit_status(7).await;
            let _ = channel.eof().await;
            let _ = channel.close().await;
        });
        ready.recv_timeout(Duration::from_secs(15)).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while pane.conn.output.len() < 64 {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        for i in 0..8 { peer.send(&format!("peer-{i}\r")); }
        if blocks == 128 || isolated {
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while !peer.seen.contains("got:peer-7") {
                let Ok(part) = peer.conn.output.recv_deadline(deadline) else { break };
                peer.seen.push_str(&String::from_utf8_lossy(&part));
            }
            let delivered = (0..8).filter(|i| peer.seen.contains(&format!("got:peer-{i}"))).count();
            println!("blocks={blocks} close={close} queued={} logins={logins} delivered={delivered}/8", pane.conn.output.len());
            assert_eq!(delivered, 8);
        }
        assert_eq!(logins, if isolated { 2 } else { 1 });
        assert_eq!(pane.conn.output.len(), 64);
        resume.send(()).unwrap();
        if close {
            pane.conn.input.send(Input::Close).unwrap();
            assert_eq!(pane.exit(), 0);
            sender.abort();
        } else {
            let mut offset = 0;
            while let Ok(bytes) = pane.conn.output.recv_timeout(Duration::from_secs(15)) {
                for part in bytes.chunks(BLOCK) {
                    assert!(part.iter().all(|byte| *byte == (offset / BLOCK) as u8));
                    offset += part.len();
                }
            }
            assert_eq!(offset, BLOCK * COUNT);
            assert_eq!(pane.exit(), 7);
        }
        let result = runtime().unwrap().block_on(sender);
        if let Err(error) = result { assert!(close && error.is_cancelled()); }
        peer.wait_for("got:peer-7");
        for i in 0..8 { assert_eq!(peer.seen.matches(&format!("got:peer-{i}")).count(), 1); }
        peer.send("still here\r");
        peer.wait_for("got:still here");
        peer.send("exit\r");
        assert_eq!(peer.exit(), 7);
    }
}

#[test]
fn fixture_shutdown_releases_listener_and_tempdir() {
    let root = temp_ssh_dir();
    std::fs::write(root.join("item"), b"content").unwrap();
    let (port, server) = serve_files(Some(root.clone()));
    drop(server);
    assert!(!root.exists());
    let _listener = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
}

#[test]
fn transfer_receipt_follows_ssh_write_and_skips_cancelled_data() {
    let (port, _server_port) = serve();
    let mut pane = connect_to(port, temp_ssh_dir());
    pane.wait_for("(yes/no)? ");
    pane.send("yes\r");
    pane.wait_for("password: ");
    pane.send("secret\r");
    pane.wait_for("welcome");
    let transfer = aster_proto::transfer_write::Transfer::new(1);
    let mut window = aster_proto::transfer_write::WriteWindow::default();
    let first = window.try_reserve(&transfer, 3).unwrap();
    transfer.cancel();
    pane.conn.input.send(Input::Transfer(b"bad".to_vec(), first)).unwrap();
    let next = window.try_reserve(&aster_proto::transfer_write::Transfer::new(2), 5).unwrap();
    pane.conn.input.send(Input::Transfer(b"good\r".to_vec(), next)).unwrap();
    assert_eq!(window.recv_timeout(Duration::from_secs(5)).unwrap().outcome, Err(std::io::ErrorKind::Interrupted));
    window.recv_timeout(Duration::from_secs(5)).unwrap().outcome.unwrap();
    pane.wait_for("got:good");
    pane.send("exit\r");
    assert_eq!(pane.exit(), 7);
}

#[tokio::test]
async fn interactive_banner_before_result() {
    let (out, messages) = crossbeam_channel::unbounded();
    let (input, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut con = Console::new(out, rx, (80, 24));
    con.interactive = Some(crossbeam_channel::unbounded().0);
    let console = Arc::new(Mutex::new(con));
    let response = panel_response(&console, async {
        console.lock().await.note("banner\x07");
        SshEvent::ConnectedHost("host".into())
    });
    let event = tokio::time::timeout(Duration::from_secs(2), response).await.unwrap();
    assert!(matches!(event, Some(SshEvent::ConnectedHost(_))));
    assert_eq!(messages.try_recv().unwrap(), b"\x1b[2mbanner\x1b[0m\r\n");
    input.send(Input::Resize(120, 40)).unwrap();
    input.send(Input::Data(vec![3])).unwrap();
    assert!(panel_response(&console, std::future::ready(1)).await.is_none());
    let con = console.lock().await;
    assert!(con.closed);
    assert_eq!(con.size, (120, 40));
}

#[test]
fn forward_connect_does_not_block_shell() {
    use aster_proto::ssh_forward::{Command, Forward};
    let (port, _fixture) = serve();
    let dir = temp_ssh_dir();
    let mut pane = shared(port, dir.clone());
    pane.wait_for("(yes/no)? ");
    pane.send("yes\r");
    pane.wait_for("password: ");
    pane.send("secret\r");
    pane.wait_for("welcome");
    let conn = pool().lock().unwrap().iter().find(|(k, _)| k.last().unwrap().ssh_dir == dir).unwrap().1.conn.upgrade().unwrap();
    let (start, started) = crossbeam_channel::bounded(1);
    let (resume, wait) = tokio::sync::oneshot::channel();
    conn.incoming.openings.no_timeout.store(true, std::sync::atomic::Ordering::SeqCst);
    *conn.incoming.gate.lock().unwrap() = Some((start, wait));
    let local = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let host_port = local.local_addr().unwrap().port();
    let rule = Forward::Remote { bind: "127.0.0.1".into(), port: 0, host: "127.0.0.1".into(), host_port };
    pane.conn.input.send(Input::Forward(Command::AddForward(rule))).unwrap();
    let next = |pane: &Pane| loop {
        if let SshEvent::Forwards(rows) = pane.conn.events.recv_timeout(Duration::from_secs(5)).unwrap() { break rows; }
    };
    let row = loop { if let Some(row) = next(&pane).pop() { break row; } };
    let _peer = std::net::TcpStream::connect(("127.0.0.1", row.bound.unwrap() as u16)).unwrap();
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    pane.send("live\r");
    pane.wait_for("got:live");
    assert!(!resume.is_closed());
    pane.conn.input.send(Input::Forward(Command::StopForward(row.index))).unwrap();
    assert!(next(&pane).is_empty());
    runtime().unwrap().block_on(async {
        let mut resume = resume;
        tokio::time::timeout(Duration::from_secs(3), resume.closed()).await.unwrap();
    });
    local.set_nonblocking(true).unwrap();
    assert_eq!(local.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
}

#[test]
fn closing_last_shell_during_session_info_releases_forward() {
    use aster_proto::ssh_forward::{Command, Forward};
    let (port, seen) = serve();
    let dir = temp_ssh_dir();
    let mut first = shared(port, dir.clone());
    first.wait_for("(yes/no)? ");
    first.send("yes\r");
    first.wait_for("password: ");
    first.send("secret\r");
    first.wait_for("welcome");
    let mut second = shared(port, dir.clone());
    second.wait_for("welcome");
    let f = Forward::Dynamic { bind: "127.0.0.1".into(), port: 0 };
    first.conn.input.send(Input::Forward(Command::AddForward(f))).unwrap();
    let bound = loop {
        if let SshEvent::Forwards(rows) = first.conn.events.recv_timeout(Duration::from_secs(5)).unwrap() {
            if let Some(row) = rows.first() { break row.bound.clone().unwrap() as u16; }
        }
    };
    let addr = ("127.0.0.1", bound);
    for (index, pane) in [&mut first, &mut second].into_iter().enumerate() {
        if index == 1 {
            assert!(std::net::TcpListener::bind(addr).is_err());
            pane.send("still live\r");
            pane.wait_for("got:still live");
        }
        let (ready, waiting) = crossbeam_channel::bounded(1);
        *seen.hold_info.lock().unwrap() = Some(ready);
        pane.conn.input.send(Input::RemoteShell(aster_proto::remote_shell::Command::SessionInfo)).unwrap();
        waiting.recv_timeout(Duration::from_secs(5)).unwrap();
        pane.conn.input.send(Input::Close).unwrap();
        assert_eq!(pane.exit(), 0);
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while std::net::TcpListener::bind(addr).is_err() {
        assert!(std::time::Instant::now() < deadline, "listener retained by closed shell");
        std::thread::yield_now();
    }
}

#[tokio::test]
async fn closed_shell_discards_pending_commands() {
    use aster_proto::remote_shell::Command;
    let (forwards, _worker) = ForwardWorker::new();
    let conn = Arc::new(Conn { handle: None, jump: None, incoming: Incoming::default(), forwards, transfers: crate::sftp::transfer_slots(), timeout: Duration::from_secs(2) });
    let (events, rx) = crossbeam_channel::unbounded();
    let worker = crate::remote_shell::worker(conn.clone(), events, Default::default());
    worker.try_send(Command::SessionInfo).unwrap();
    worker.try_send(Command::Apply(7)).unwrap();
    drop(worker);
    tokio::time::timeout(Duration::from_secs(2), async {
        while Arc::strong_count(&conn) != 1 { tokio::task::yield_now().await; }
    }).await.unwrap();
    assert!(rx.is_empty());
}

#[tokio::test]
async fn ssh_delivery_resumes_on_dequeue() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Signals(AtomicUsize);
    impl std::task::Wake for Signals {
        fn wake(self: Arc<Self>) { self.0.fetch_add(1, Ordering::Relaxed); }
    }
    let drain = OutputDrain::default();
    let flow = drain.0.clone();
    let (sender, receiver) = crossbeam_channel::unbounded();
    for _ in 0..64 { sender.send(vec![0; 32768]).unwrap(); }
    let signals = Arc::new(Signals(AtomicUsize::new(0)));
    let waker = std::task::Waker::from(signals.clone());
    let mut cx = TaskContext::from_waker(&waker);
    let mut delivery = std::pin::pin!(deliver(&sender, &[1], Some(&flow)));
    assert!(delivery.as_mut().poll(&mut cx).is_pending());
    receiver.recv().unwrap();
    drain.dequeued();
    let wakes = signals.0.load(Ordering::Relaxed);
    println!("dequeue_wakeups={wakes}");
    assert_eq!(wakes, 1);
    assert_eq!(delivery.as_mut().poll(&mut cx), Poll::Ready(true));
    assert_eq!(receiver.len(), 64);
    let mut next = std::pin::pin!(deliver(&sender, &[2], Some(&flow)));
    assert!(next.as_mut().poll(&mut cx).is_pending());
    drop(drain);
    assert_eq!(next.as_mut().poll(&mut cx), Poll::Ready(false));
    assert_eq!(signals.0.load(Ordering::Relaxed), 2);
}

fn held_shell(files: bool) -> (Pane, Arc<crate::console::TestIo>, Fixture) {
    let (port, seen) = serve_files(Some(temp_ssh_dir()));
    seen.shell_wait.store(files, std::sync::atomic::Ordering::SeqCst);
    let (send, output) = crossbeam_channel::unbounded();
    let (input, commands) = tokio::sync::mpsc::unbounded_channel();
    let (finished, exit) = crossbeam_channel::bounded(1);
    let (reply, files_rx) = crossbeam_channel::unbounded();
    let (tx, events) = crossbeam_channel::unbounded();
    let mut console = Console::new(send, commands, (80, 24));
    console.forwards = Some(tx);
    let io = console.io.clone();
    let mut req = request(format!("ann@127.0.0.1:{port}"), temp_ssh_dir());
    req.verify_host_keys = false;
    runtime().unwrap().spawn(async move { let _ = finished.send(run(req, console, reply).await); });
    let mut pane = Pane { conn: Connection { output, input, exit, files: files_rx, events, shell_open: Default::default() }, seen: String::new() };
    pane.wait_for("password: ");
    pane.send("secret\r");
    if files { signal(&seen.shell_started); } else { pane.wait_for("welcome"); }
    (pane, io, seen)
}

fn check_open_files(pane: &Pane) {
    while !matches!(pane.conn.events.recv_timeout(Duration::from_secs(3)).unwrap(), SshEvent::FilesOnly(_)) {}
    pane.conn.input.send(Input::Sftp(crate::sftp::Request::List { id: 2, paths: vec![String::new()] })).unwrap();
    assert!(matches!(pane.conn.files.recv_timeout(Duration::from_secs(3)).unwrap(), crate::sftp::Reply::Listing { .. }));
}

#[test]
fn shell_refusal_releases_both_receipts_before_files_close() {
    use std::sync::atomic::Ordering;
    let (pane, io, seen) = held_shell(true);
    io.stalled.store(true, Ordering::SeqCst);
    let transfer = aster_proto::transfer_write::Transfer::new(1);
    let mut window = aster_proto::transfer_write::WriteWindow::default();
    let one = window.try_reserve(&transfer, 1).unwrap();
    let two = window.try_reserve(&transfer, 1).unwrap();
    pane.conn.input.send(Input::Transfer(vec![1], one)).unwrap();
    signal(&io.pause);
    pane.conn.input.send(Input::Transfer(vec![2], two)).unwrap();
    signal(&io.queued);
    seen.refuse_shell.store(true, Ordering::SeqCst);
    seen.shell_resume.notify_one();
    check_open_files(&pane);
    for _ in 0..2 {
        assert!(window.try_recv().unwrap().outcome.is_err());
    }
    pane.conn.input.send(Input::Close).unwrap();
    assert_eq!(pane.exit(), 0);
}

#[test]
fn cancelled_transfer_does_not_disable_files_only_fallback() {
    for cancel in [true, false] {
        let (pane, _, seen) = held_shell(true);
        let transfer = aster_proto::transfer_write::Transfer::new(1);
        let mut window = aster_proto::transfer_write::WriteWindow::default();
        let receipt = window.try_reserve(&transfer, 1).unwrap();
        if cancel { transfer.cancel(); }
        pane.conn.input.send(Input::Transfer(vec![1], receipt)).unwrap();
        let written = window.recv_timeout(Duration::from_secs(3)).unwrap().outcome;
        assert_eq!(written.is_err(), cancel);
        seen.shell_resume.notify_one();
        if cancel {
            check_open_files(&pane);
            pane.conn.input.send(Input::Close).unwrap();
            assert_eq!(pane.exit(), 0);
        } else {
            assert_eq!(pane.exit(), 1);
            assert!(!pane.conn.events.try_iter().any(|e| matches!(e, SshEvent::FilesOnly(_))));
        }
    }
}

#[test]
fn close_before_transport_shutdown_discards_queued_apply() {
    use aster_proto::remote_shell::{Command, Report};
    use std::sync::atomic::Ordering;
    let (pane, io, seen) = held_shell(false);
    let send = |command| pane.conn.input.send(Input::RemoteShell(command)).unwrap();
    send(Command::Preview { install: true });
    let token = loop {
        if let SshEvent::RemoteShell(report) = pane.conn.events.recv_timeout(Duration::from_secs(5)).unwrap() {
            if let Report::Preview { token, .. } = report { break token; }
            panic!("{report:?}");
        }
    };
    let (ready, wait) = crossbeam_channel::bounded(1);
    *seen.hold_info.lock().unwrap() = Some(ready);
    send(Command::SessionInfo);
    wait.recv_timeout(Duration::from_secs(3)).unwrap();
    send(Command::Apply(token));
    io.hold_close.store(true, Ordering::SeqCst);
    pane.conn.input.send(Input::Close).unwrap();
    signal(&io.closing);
    let receiver = io.hook_queue.lock().unwrap().take().unwrap();
    assert_eq!(receiver.strong_count(), 0);
    io.resume.notify_one();
    assert_eq!(pane.exit(), 0);
    assert_eq!(seen.applied.load(Ordering::SeqCst), 0);
}

#[test]
fn ssh_receipt_waits_for_last_write() {
    for fail in [false, true] {
        use std::sync::atomic::Ordering;
        let (pane, io, _seen) = held_shell(false);
        io.stalled.store(true, Ordering::SeqCst);
        let mut window = aster_proto::transfer_write::WriteWindow::default();
        let receipt = window.try_reserve(&aster_proto::transfer_write::Transfer::new(1), 1).unwrap();
        pane.conn.input.send(Input::Transfer(vec![1], receipt)).unwrap();
        signal(&io.pause);
        assert!(matches!(window.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
        let queued = aster_proto::transfer_write::Transfer::new(2);
        let remaining = aster_proto::transfer_write::MAX_BYTES - 1;
        let ticket = window.try_reserve(&queued, remaining).unwrap();
        pane.conn.input.send(Input::Transfer(vec![0; remaining], ticket)).unwrap();
        assert_eq!(window.try_reserve(&queued, 1), Err(std::io::ErrorKind::WouldBlock));
        queued.cancel();
        let start = std::time::Instant::now();
        io.stalled.store(fail, Ordering::SeqCst);
        io.resume.notify_one();
        let outcome = window.recv_timeout(Duration::from_secs(3)).unwrap().outcome;
        let discarded = window.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(discarded.id, 2);
        assert!(discarded.outcome.is_err());
        window.try_reserve(&aster_proto::transfer_write::Transfer::new(3), aster_proto::transfer_write::MAX_BYTES).unwrap();
        if fail { assert_eq!(outcome, Err(std::io::ErrorKind::BrokenPipe)); }
        else { assert!(outcome.unwrap() >= start); pane.conn.input.send(Input::Close).unwrap(); }
    }
}

struct BannerSeries(Client, usize, Arc<std::sync::atomic::AtomicBool>);

impl client::Handler for BannerSeries {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &russh::keys::PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        self.0.check_server_key(key).await
    }

    async fn auth_banner(&mut self, text: &str, session: &mut client::Session) -> Result<(), Self::Error> {
        self.2.store(true, std::sync::atomic::Ordering::SeqCst);
        self.0.auth_banner("", session).await?;
        for _ in 0..self.1 { self.0.auth_banner(text, session).await?; }
        Ok(())
    }
}

#[test]
fn interactive_login_accepts_bounded_banners_before_success() {
    use crate::console::InteractiveAnswer;
    for (text, count, skip) in [("\n".repeat(8192), 65, false), ("notice\x07".to_owned(), 1, false), ("hidden".to_owned(), 1, true), ("é".to_owned(), 80, false)] {
        let (port, server) = serve_interactive();
        let mut req = request(format!("ann@127.0.0.1:{port}"), temp_ssh_dir());
        req.verify_host_keys = false;
        req.profile.auth = Some(SshAuth::Interactive);
        req.profile.skip_banner = Some(skip);
        req.interactive_panel = true;
        let (send, output) = crossbeam_channel::unbounded();
        let (event, events) = crossbeam_channel::unbounded();
        let (input, commands) = tokio::sync::mpsc::unbounded_channel();
        let mut console = Console::new(send, commands, (80, 24));
        console.interactive = Some(event.clone());
        console.forwards = Some(event);
        let shared = Arc::new(Mutex::new(console));
        let rt = runtime().unwrap();
        let wait = Duration::from_secs(8);
        let client = rt.block_on(async {
            let dest = context_destination(&req.destination, &req, &req.profile, &shared).await.unwrap();
            Client::new(&dest, &req, shared.clone(), tokio::sync::oneshot::channel().1).await
        });
        let active = shared.clone();
        let worker = rt.spawn(async move { session(&req, &active, crossbeam_channel::unbounded().0).await });
        server.hold_login.store(true, std::sync::atomic::Ordering::SeqCst);
        for answers in [vec!["office".into(), "secret".into()], vec!["123456".into()]] {
            let SshEvent::Challenge(step) = events.recv_timeout(wait).unwrap() else { panic!("challenge") };
            input.send(Input::Interactive(InteractiveAnswer { id: step.id, answers: Some(answers), remember: false })).unwrap();
        }
        signal(&server.login_ready);
        assert!(shared.try_lock().unwrap().input.is_none());
        output.try_iter().for_each(drop);
        *server.banner.lock().unwrap() = Some(text);
        let handled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        rt.block_on(async {
            tokio::time::timeout(wait, async {
                let mut handle = client::connect(Arc::new(client::Config::default()), ("127.0.0.1", port), BannerSeries(client, count, handled.clone())).await.unwrap();
                assert!(handle.authenticate_password("ann", "secret").await.unwrap().success());
            }).await.unwrap();
        });
        assert!(handled.load(std::sync::atomic::Ordering::SeqCst));
        let shown = output.try_iter().collect::<Vec<_>>();
        let bytes = shown.iter().map(Vec::len).sum::<usize>();
        if count == 65 { assert_eq!((shown.len(), bytes), (2, 65533)); }
        if count == 80 { assert_eq!((shown.len(), bytes), (64, 769)); }
        assert!(events.is_empty());
        server.login_resume.notify_one();
        assert_eq!(events.recv_timeout(wait).unwrap(), SshEvent::Finished);
        let deadline = std::time::Instant::now() + wait;
        loop {
            let event = events.recv_deadline(deadline).unwrap();
            if matches!(event, SshEvent::Forwards(_)) { continue; }
            assert_eq!(event, SshEvent::ConnectedHost("127.0.0.1".into()));
            break;
        }
        input.send(Input::Close).unwrap();
        rt.block_on(async { assert!(tokio::time::timeout(wait, worker).await.unwrap().unwrap().is_ok()); });
        if skip { assert!(shown.is_empty()); }
        else if count == 1 { assert_eq!(shown, [b"\x1b[2mnotice\x1b[0m\r\n".to_vec()]); }
        else {
            assert!(bytes <= 65536 && shown.len() <= 64);
            assert!(shown.iter().all(|message| !message.is_empty() && std::str::from_utf8(message).is_ok()));
            assert_eq!(shown.iter().filter(|message| message.as_slice() == "\x1b[2m…\x1b[0m\r\n".as_bytes()).count(), 1);
        }
    }
}

#[test]
fn unreadable_root_config_never_dials_defaults() {
    let dir = temp_ssh_dir();
    let path = dir.join("config");
    let mut req = request("ann@host".into(), dir.clone());
    req.profile.remote_session = Some(true);
    req.resolve = |_, _| Err(std::io::ErrorKind::WouldBlock.into());
    let exit = || start(req.clone()).exit.recv_timeout(Duration::from_secs(8)).unwrap();
    assert_eq!(exit(), None);
    std::fs::write(&path, [0xff]).unwrap();
    assert_eq!(exit(), Some(FAILED));
    std::fs::File::create(&path).unwrap().set_len(16 * 1024 * 1024 + 1).unwrap();
    assert_eq!(exit(), Some(FAILED));
    assert!(crate::config::aliases_file(&dir, &dir).is_err());
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert_eq!(exit(), Some(FAILED));
    #[cfg(unix)]
    {
        std::fs::remove_dir(&path).unwrap();
        std::os::unix::fs::symlink(dir.join("missing"), &path).unwrap();
        assert_eq!(exit(), Some(FAILED));
    }
}

#[test]
fn changed_jump_alias_reopens_route() {
    let dir = temp_ssh_dir();
    let (target, seen) = serve();
    let (first, _one) = serve();
    let (second, two) = serve();
    let connect = |port| {
        std::fs::write(dir.join("config"), format!("Host target\n HostName 127.0.0.1\n Port {target}\n User ann\n ProxyJump jump\nHost jump\n HostName 127.0.0.1\n Port {port}\n User ann\n")).unwrap();
        let mut pane = factory_session("target".into(), &dir, None);
        login(&mut pane);
        login(&mut pane);
        pane.wait_for("welcome");
        pane
    };
    let _first = connect(first);
    let _second = connect(second);
    assert_eq!(seen.logins.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(two.tunnels.lock().unwrap().len(), 1);
}

#[test]
fn unrelated_profile_preserves_pool_hit() {
    let (target, seen) = serve();
    let (jump, _server) = serve();
    let mut req = request(format!("ann@127.0.0.1:{target}"), temp_ssh_dir());
    req.share = true;
    req.verify_host_keys = false;
    req.profile.proxy = Some(SshProxy::Jump { profile: "jump".into() });
    Arc::make_mut(&mut req.jump_profiles).insert("jump".into(), (format!("ann@127.0.0.1:{jump}"), SshOptions::default()));
    let mut first = Pane { conn: start(req.clone()), seen: String::new() };
    login(&mut first);
    login(&mut first);
    first.wait_for("welcome");
    Arc::make_mut(&mut req.jump_profiles).insert("other".into(), ("another".into(), SshOptions::default()));
    let mut second = Pane { conn: start(req), seen: String::new() };
    second.wait_for("welcome");
    assert_eq!(seen.logins.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn file_channel_eof_reopens_without_shell_restart() {
    use crate::sftp::{Request as FileRequest, Reply};
    for only in [false, true] {
        let root = temp_ssh_dir();
        let (port, seen) = serve_files(Some(root));
        let (tx, rx) = crossbeam_channel::unbounded();
        *seen.subsystem.lock().unwrap() = Some(tx);
        let mut req = request(format!("ann@127.0.0.1:{port}"), temp_ssh_dir());
        req.verify_host_keys = false;
        req.profile.files_only = Some(only);
        let (conn, reads) = start_with_reads(req, str::to_owned, Diagnostic::english, None);
        let mut pane = Pane { conn, seen: String::new() };
        login(&mut pane);
        let wait = Duration::from_secs(8);
        let list = |id| {
            let reply = reads.submit(id, FileRequest::List { id, paths: vec!["/".into()] }).unwrap().recv_timeout(wait).unwrap();
            assert!(matches!(reply.reply, Reply::Listing { .. }));
        };
        list(1);
        pane.conn.input.send(Input::Sftp(FileRequest::Mkdir { path: "/once".into() })).unwrap();
        assert!(matches!(pane.conn.files.recv_timeout(wait).unwrap(), Reply::Changed { .. }));
        let (handle, first) = rx.recv_timeout(wait).unwrap();
        runtime().unwrap().block_on(async {
            handle.eof(first).await.unwrap();
            handle.close(first).await.unwrap();
            tokio::time::timeout(wait, reads.0.retired.notified()).await.unwrap();
        });
        if !only {
            pane.send("alive\r");
            pane.wait_for("got:alive");
        }
        list(2);
        let (_, second) = rx.recv_timeout(wait).unwrap();
        assert_ne!(first, second);
        assert!(pane.conn.files.is_empty());
        assert_eq!(seen.logins.load(std::sync::atomic::Ordering::SeqCst), 1);
        pane.conn.input.send(Input::Close).unwrap();
        assert_eq!(pane.exit(), 0);
    }
}

#[tokio::test]
async fn persistent_proxy_transport_failure_retries() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for (code, transient) in [(3, true), (4, true), (5, true), (503, true), (504, true), (2, false), (7, false), (403, false), (407, false), (500, false)] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let proxy = if code < 100 { SshProxy::Socks { address } } else { SshProxy::Http { address } };
        let server = async {
            let (mut peer, _) = listener.accept().await.unwrap();
            if code < 100 {
                peer.read_exact(&mut [0; 3]).await.unwrap();
                peer.write_all(&[5, 0]).await.unwrap();
                peer.read_exact(&mut [0; 11]).await.unwrap();
                peer.write_all(&[5, code as u8, 0, 1]).await.unwrap();
            } else {
                let mut header = Vec::new();
                while !header.ends_with(b"\r\n\r\n") { header.push(peer.read_u8().await.unwrap()); }
                peer.write_all(format!("HTTP/1.1 {code} Error\r\n\r\n").as_bytes()).await.unwrap();
            }
        };
        let client = crate::proxy::connect(&proxy, "host", 22, Request::default().resolve);
        let ((), result) = tokio::join!(server, client);
        let error = result.unwrap_err();
        assert!(error.message().contains(&format!("returned {code}")));
        assert_eq!(error.exit(true), (!transient).then_some(FAILED));
        assert_eq!(error.exit(false), Some(FAILED));
    }
}

#[test]
fn unknown_open_retires_channel_after_other_edits_finish() {
    use crate::sftp::{Request as FileRequest, Reply};
    let root = temp_ssh_dir();
    std::fs::write(root.join("conf"), b"original").unwrap();
    std::fs::write(root.join("other"), b"other").unwrap();
    let (port, seen) = serve_files(Some(root.clone()));
    seen.lose_open.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut req = request(format!("ann@127.0.0.1:{port}"), temp_ssh_dir());
    req.verify_host_keys = false;
    let (conn, reads) = start_with_reads(req, str::to_owned, Diagnostic::english, None);
    let mut pane = Pane { conn, seen: String::new() };
    login(&mut pane);
    let wait = Duration::from_secs(8);
    let next = || loop {
        let reply = pane.conn.files.recv_timeout(wait).unwrap();
        if !matches!(reply, Reply::Progress { .. }) { break reply; }
    };
    let edit = |id, path: &str| {
        pane.conn.input.send(Input::Sftp(FileRequest::Edit { id, remote: path.into(), dir: temp_ssh_dir() })).unwrap();
        let Reply::Editing { local, .. } = next() else { panic!() };
        local
    };
    let local = edit(1, "/conf");
    let other = edit(2, "/other");
    std::fs::write(&local, b"my edit").unwrap();
    assert!(matches!(next(), Reply::SaveFailed { id: 1, .. }));
    assert!(matches!(next(), Reply::Failed { id: Some(1), .. }));
    assert_eq!(std::fs::read(root.join("conf")).unwrap(), b"original");
    assert_eq!(std::fs::read(local).unwrap(), b"my edit");
    assert_eq!(std::fs::read(other).unwrap(), b"other");
    pane.conn.input.send(Input::Sftp(FileRequest::Cancel { id: 2 })).unwrap();
    assert!(matches!(next(), Reply::Failed { id: Some(2), .. }));
    runtime().unwrap().block_on(async {
        tokio::time::timeout(wait, reads.0.retired.notified()).await.unwrap();
    });
    let list = reads.submit(3, FileRequest::List { id: 3, paths: vec!["/".into()] }).unwrap();
    assert!(matches!(list.recv_timeout(wait).unwrap().reply, Reply::Listing { id: 3, .. }));
    assert_eq!(seen.logins.load(std::sync::atomic::Ordering::SeqCst), 1);
}
