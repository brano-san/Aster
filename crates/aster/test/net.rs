use super::*;
use aster_core::profile::{effective, Newlines, Profile};
use std::io::Read;
use std::net::TcpListener;
use std::time::Duration;

#[test]
fn profile_processed_input_reaches_socket_once() {
    let mut config = aster_core::config::Config::default();
    config.profile_defaults.entry("socket".into()).or_default().stream = Some(Stream { newlines_out: Some(Newlines::Keep), ..Default::default() });
    let mut profile = Profile::new("socket:test", "Test", "", &[]);
    profile.socket = Some("localhost".into());
    let inherited = effective(&profile, &config).stream.unwrap();
    let hex = Stream { input: Some(InputMode::LineHex), ..Default::default() };
    let lf = Stream { newlines_out: Some(Newlines::Lf), ..Default::default() };
    let wait = Duration::from_secs(5);
    std::thread::scope(|scope| {
        for scheme in ["tcp", "telnet"] {
            for (stream, keys, expected) in [
                (Some(&hex), b"41 0A 42 0D FF\r".as_slice(), b"A\nB\r\xff".as_slice()),
                (Some(&inherited), b"k\n", b"k\n"),
                (Some(&lf), b"end\r", b"end\n"),
                (None, b"key\r", b"key\r\n"),
            ] {
                scope.spawn(move || {
                    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
                    let spec = format!("{scheme}://{}", listener.local_addr().unwrap());
                    let prepared = crate::stream::Prepared::new(stream).unwrap();
                    let (ready, connected) = crossbeam_channel::bounded(1);
                    let mut spawned = prepared.wrap(connect(&spec, 80, 24, None, stream, move || ready.send(()).unwrap()));
                    connected.recv_timeout(wait).unwrap();
                    let (mut peer, _) = listener.accept().unwrap();
                    peer.set_read_timeout(Some(wait)).unwrap();
                    spawned.writer.write_all(keys).unwrap();
                    let mut wire = expected.to_vec();
                    if let Some(send) = spawned.pty.key_sender() {
                        send(keys.to_vec()).unwrap();
                        wire.extend_from_slice(expected);
                    }
                    spawned.raw.as_mut().unwrap().write_all(b"\n\xff!").unwrap();
                    wire.extend_from_slice(b"\n\xff!");
                    if scheme == "telnet" { wire = aster_proto::telnet::Telnet::escape_outgoing(&wire); }
                    let mut actual = vec![0; wire.len()];
                    peer.read_exact(&mut actual).unwrap();
                    assert_eq!(actual, wire, "{scheme} {stream:?}");
                    spawned.pty.kill();
                    spawned.reader.read_to_end(&mut Vec::new()).unwrap();
                    (spawned.wait)();
                });
            }
        }
    });
}

#[test]
fn a_refused_connection_is_reported_in_red() {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut spawned = connect(&format!("telnet://127.0.0.1:{port}"), 80, 24, None, None, || {});
    let mut text = String::new();
    spawned.reader.read_to_string(&mut text).unwrap();
    assert!(text.starts_with(&format!("\x1b[31mCannot connect to 127.0.0.1:{port}: ")) && text.ends_with("\x1b[0m\r\n"), "{text:?}");
}
