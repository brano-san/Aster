use super::*;
use crate::test_server::{temp_ssh_dir, CLIENT_PUB};

const HOST_PUB: &str = include_str!("keys/host.pub");
const ECDSA_PUB: &str = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBFXqgAz6EtrTW3O/ArVNpC45Nwe2CJqi8wa4pUj112bJTXsg53Fre5cbbyPKJK2HlljyOyoUWQ1PTeahF3lkwC8=";

fn key(text: &str) -> PublicKey {
    PublicKey::from_openssh(text.trim()).unwrap()
}

fn base64(text: &str) -> &str {
    text.split_whitespace().nth(1).unwrap()
}

#[test]
fn changed_lines_count_comments_like_the_file_does() {
    let path = temp_ssh_dir().join("known_hosts");
    std::fs::write(&path, format!("# one\n# two\nbox {}\n", CLIENT_PUB.trim())).unwrap();
    assert_eq!(check("box", 22, &key(HOST_PUB), &path).unwrap(), Known::Changed { line: 3, snapshot: std::fs::read(&path).unwrap() });
    assert_eq!(check("box", 22, &key(CLIENT_PUB), &path).unwrap(), Known::Trusted);
    assert_eq!(check("other", 22, &key(HOST_PUB), &path).unwrap(), Known::Unknown);
}

#[test]
fn any_matching_line_trusts_the_key() {
    let path = temp_ssh_dir().join("known_hosts");
    std::fs::write(&path, format!("[box]:2222 {}\n[box]:2222 {}\n", CLIENT_PUB.trim(), HOST_PUB.trim())).unwrap();
    assert_eq!(check("box", 2222, &key(HOST_PUB), &path).unwrap(), Known::Trusted);
}

#[test]
fn a_missing_file_means_an_unknown_host() {
    let path = temp_ssh_dir().join("known_hosts");
    assert_eq!(check("box", 22, &key(HOST_PUB), &path).unwrap(), Known::Unknown);
}

#[test]
fn replacing_drops_the_stale_lines_and_keeps_the_rest_byte_for_byte() {
    let path = temp_ssh_dir().join("known_hosts");
    std::fs::write(&path, format!("# note\r\nbox {}\r\nkeep {}\r\nbox {}", CLIENT_PUB.trim(), CLIENT_PUB.trim(), CLIENT_PUB.trim())).unwrap();
    replace("box", 22, &key(HOST_PUB), &path, &std::fs::read(&path).unwrap()).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with(&format!("# note\r\nkeep {}\r\n", CLIENT_PUB.trim())));
    assert_eq!(text.lines().count(), 3);
    assert!(text.lines().last().unwrap().starts_with("box ssh-ed25519 "));
    assert!(text.lines().last().unwrap().contains(base64(HOST_PUB)));
    assert!(!text.contains(&format!("box {}", CLIENT_PUB.trim())));
    assert_eq!(check("box", 22, &key(HOST_PUB), &path).unwrap(), Known::Trusted);
    assert!(!path.with_file_name("known_hosts.aster-new").exists());
}

#[test]
fn replacing_a_shared_host_preserves_aliases_and_unrelated_files() {
    let path = temp_ssh_dir().join("known_hosts");
    let other = path.with_file_name("known_hosts.aster-new");
    std::fs::write(&other, "keep").unwrap();
    let before = format!("alias,box,third {}\r\n", CLIENT_PUB.trim());
    std::fs::write(&path, &before).unwrap();
    replace("box", 22, &key(HOST_PUB), &path, &std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(std::fs::read_to_string(other).unwrap(), "keep");
    assert_eq!(check("alias", 22, &key(CLIENT_PUB), &path).unwrap(), Known::Trusted);
    assert_eq!(check("third", 22, &key(CLIENT_PUB), &path).unwrap(), Known::Trusted);
    assert_eq!(check("box", 22, &key(HOST_PUB), &path).unwrap(), Known::Trusted);
}

#[test]
fn changed_file_during_the_prompt_is_not_replaced() {
    let path = temp_ssh_dir().join("known_hosts");
    let before = format!("box {}\n", CLIENT_PUB.trim());
    let after = format!("{before}alias {}\n", CLIENT_PUB.trim());
    std::fs::write(&path, &after).unwrap();
    assert!(replace("box", 22, &key(HOST_PUB), &path, before.as_bytes()).is_err());
    assert_eq!(std::fs::read_to_string(path).unwrap(), after);
}

#[test]
fn trust_separates_only_an_unterminated_previous_line() {
    for previous in [None, Some(""), Some("# note"), Some("# note\n")] {
        let path = temp_ssh_dir().join("known_hosts");
        if let Some(text) = previous { std::fs::write(&path, text).unwrap(); }
        learn("box", 2222, &key(HOST_PUB), &path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let prefix = if previous.unwrap_or_default().is_empty() { "" } else { "# note\n" };
        assert!(text.starts_with(&format!("{prefix}[box]:2222 ssh-ed25519 ")));
        assert_eq!(check("box", 2222, &key(HOST_PUB), &path).unwrap(), Known::Trusted);
    }
}

fn known_hosts(text: &str) -> std::path::PathBuf {
    let path = temp_ssh_dir().join("known_hosts");
    std::fs::write(&path, text).unwrap();
    path
}

fn verdict(names: &str, host: &str, port: u16) -> Known {
    check(host, port, &key(HOST_PUB), &known_hosts(&format!("{names} {}\n", HOST_PUB.trim()))).unwrap()
}

#[test]
fn a_revoked_key_wins_over_every_other_entry() {
    let revoked = |names: &str| format!("@revoked {names} {}\n", HOST_PUB.trim());
    let trusted = format!("box {}\n", HOST_PUB.trim());
    let changed = format!("box {}\n", CLIENT_PUB.trim());
    let hashed = "|1|O33ESRMWPVkMYIwJ1Uw+n877jTo=|nuuC5vEqXlEZ/8BXQR7m619W6Ak=";
    let cases = [
        (revoked("box"), "box", 22, 1),
        (format!("{trusted}{}", revoked("box")), "box", 22, 2),
        (format!("{}{trusted}", revoked("*")), "box", 22, 1),
        (format!("{changed}# note\n\n{}", revoked("other,box")), "box", 22, 4),
        (revoked("[box]:2222"), "box", 2222, 1),
        (revoked("*"), "box", 2222, 1),
        (revoked(hashed), "example.com", 22, 1),
        (revoked("BOX").replace(' ', " \t"), "box", 22, 1),
        (format!("  {}", revoked("box").replace('\n', "\r\n")), "Box", 22, 1),
    ];
    for (text, host, port, line) in cases {
        let path = known_hosts(&text);
        assert_eq!(check(host, port, &key(HOST_PUB), &path).unwrap(), Known::Revoked { line }, "{text}");
        assert!(learn(host, port, &key(HOST_PUB), &path).is_err());
        assert!(replace(host, port, &key(HOST_PUB), &path, text.as_bytes()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }
}

#[test]
fn revocation_covers_only_its_key_and_its_hosts() {
    let path = known_hosts(&format!("@revoked box {}\nbox {}\n", CLIENT_PUB.trim(), HOST_PUB.trim()));
    assert_eq!(check("box", 22, &key(HOST_PUB), &path).unwrap(), Known::Trusted);
    assert_eq!(check("other", 22, &key(CLIENT_PUB), &path).unwrap(), Known::Unknown);
    let path = known_hosts(&format!("@revoked box {}\n", CLIENT_PUB.trim()));
    assert_eq!(check("box", 22, &key(HOST_PUB), &path).unwrap(), Known::Unknown);
}

#[test]
fn host_names_follow_the_file_format() {
    let hashed = "|1|O33ESRMWPVkMYIwJ1Uw+n877jTo=|nuuC5vEqXlEZ/8BXQR7m619W6Ak=";
    for (names, host, port) in [
        ("*.lan", "box.lan", 22), ("box?", "box1", 22), ("[*.lan]:2222", "box.lan", 2222), ("*", "box", 2222), ("other,BOX", "box", 22),
        ("*.lan,!old.lan", "box.lan", 22), ("::1", "::1", 22), ("[::1]:2222", "::1", 2222), (hashed, "example.com", 22), (hashed, "Example.com", 22),
    ] {
        assert_eq!(verdict(names, host, port), Known::Trusted, "{names} {host} {port}");
    }
    for (names, host, port) in [
        ("*.lan", "lan", 22), ("box", "box", 2222), ("[box]:2222", "box", 22), ("[box]:2222", "box", 2223), ("*.lan,!old.lan", "old.lan", 22),
        ("!old.lan,*.lan", "old.lan", 22), ("!box", "other", 22), (hashed, "example.com", 2222), ("#box", "box", 22), ("@unknown box", "box", 22),
    ] {
        assert_eq!(verdict(names, host, port), Known::Unknown, "{names} {host} {port}");
    }
}

#[test]
fn separators_may_be_tabs_or_repeated_spaces() {
    let tabbed = known_hosts(&format!("box\t{}\n", HOST_PUB.trim().replace(' ', "\t")));
    assert_eq!(check("box", 22, &key(HOST_PUB), &tabbed).unwrap(), Known::Trusted);
    let spaced = known_hosts(&format!(" \tbox   {}", HOST_PUB.trim().replace(' ', "  ")));
    assert_eq!(check("box", 22, &key(HOST_PUB), &spaced).unwrap(), Known::Trusted);
}

#[test]
fn certificate_authorities_neither_trust_nor_change_plain_keys() {
    let text = format!("@cert-authority * {}\n@cert-authority box {}\n", HOST_PUB.trim(), CLIENT_PUB.trim());
    let path = known_hosts(&text);
    assert_eq!(check("box", 22, &key(HOST_PUB), &path).unwrap(), Known::Unknown);
    learn("box", 22, &key(HOST_PUB), &path).unwrap();
    assert!(std::fs::read_to_string(&path).unwrap().starts_with(&text));
}

#[test]
fn a_changed_key_under_a_pattern_is_reported_and_the_pattern_line_survives() {
    for names in ["*.lan", "box.lan,*.lan", "BOX.lan,box.l?n"] {
        let text = format!("{names} {}\n", CLIENT_PUB.trim());
        let path = known_hosts(&text);
        assert_eq!(check("box.lan", 22, &key(HOST_PUB), &path).unwrap(), Known::Changed { line: 1, snapshot: text.clone().into_bytes() });
        assert!(replace("box.lan", 22, &key(HOST_PUB), &path, text.as_bytes()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }
}

#[test]
fn replacing_keeps_marked_lines_and_the_layout_of_shared_ones() {
    let marked = format!("@cert-authority box {}\n@revoked box {}\n", CLIENT_PUB.trim(), CLIENT_PUB.trim());
    let path = known_hosts(&format!("{marked}  alias,Box\t{}\n", CLIENT_PUB.trim()));
    replace("box", 22, &key(HOST_PUB), &path, &std::fs::read(&path).unwrap()).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with(&format!("{marked}  alias\t{}\nbox ", CLIENT_PUB.trim())), "{text}");
    assert_eq!(check("box", 22, &key(HOST_PUB), &path).unwrap(), Known::Trusted);
}

#[test]
fn an_unreadable_list_is_an_error_and_not_an_unknown_host() {
    assert!(check("box", 22, &key(HOST_PUB), &temp_ssh_dir()).is_err());
    let path = temp_ssh_dir().join("known_hosts");
    std::fs::write(&path, b"\xff\xfeb\0o\0x\0").unwrap();
    assert!(check("box", 22, &key(HOST_PUB), &path).is_err());
}

#[test]
fn an_abandoned_temporary_file_does_not_block_saving() {
    let path = known_hosts("");
    let abandoned = path.with_file_name("known_hosts.aster-write");
    std::fs::write(&abandoned, "partial").unwrap();
    for number in 0..64 {
        std::fs::write(path.with_file_name(format!("known_hosts.aster-write-{}-{number}", std::process::id())), "partial").unwrap();
    }
    learn("box", 22, &key(HOST_PUB), &path).unwrap();
    assert_eq!(check("box", 22, &key(HOST_PUB), &path).unwrap(), Known::Trusted);
    assert_eq!(std::fs::read_to_string(abandoned).unwrap(), "partial");
    assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 66);
}

#[test]
fn a_byte_order_mark_does_not_hide_the_first_line() {
    let path = known_hosts(&format!("\u{feff}@revoked * {}\nbox {}\n", HOST_PUB.trim(), HOST_PUB.trim()));
    assert_eq!(check("box", 22, &key(HOST_PUB), &path).unwrap(), Known::Revoked { line: 1 });
    let path = known_hosts(&format!("\u{feff}box {}\nkeep {}\n", CLIENT_PUB.trim(), CLIENT_PUB.trim()));
    replace("box", 22, &key(HOST_PUB), &path, &std::fs::read(&path).unwrap()).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with(&format!("\u{feff}keep {}\nbox ", CLIENT_PUB.trim())), "{text}");
    assert_eq!(check("box", 22, &key(HOST_PUB), &path).unwrap(), Known::Trusted);
}

#[test]
fn an_unreadable_revocation_refuses_the_connection() {
    let trusted = format!("box {}\n", HOST_PUB.trim());
    for line in ["@revoked", "@revoked box", "@revoked box ssh-ed25519", "@revoked box ssh-ed25519 AAAA", "@revoked |1|broken ssh-ed25519 AAAA", "@revoked other,|1|a|b ssh-ed25519 AAAA"] {
        for text in [format!("{line}\n{trusted}"), format!("{trusted}{line}\n")] {
            let path = known_hosts(&text);
            assert!(check("box", 22, &key(HOST_PUB), &path).is_err(), "{text}");
            assert!(learn("box", 22, &key(HOST_PUB), &path).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
    }
    let path = known_hosts(&format!("@revoked other\n|1|broken ssh-ed25519 AAAA\n{trusted}"));
    assert_eq!(check("box", 22, &key(HOST_PUB), &path).unwrap(), Known::Trusted);
}

#[test]
fn a_known_host_with_a_key_of_another_type_is_not_an_unknown_host() {
    let text = format!("# note\nbox {ECDSA_PUB}\n");
    let path = known_hosts(&text);
    assert_eq!(check("box", 22, &key(HOST_PUB), &path).unwrap(), Known::OtherType { line: 2, algorithm: "ecdsa-sha2-nistp256".into() });
    assert_eq!(check("other", 22, &key(HOST_PUB), &path).unwrap(), Known::Unknown);
    learn("box", 22, &key(HOST_PUB), &path).unwrap();
    assert!(std::fs::read_to_string(&path).unwrap().starts_with(&text));
    for text in [HOST_PUB, ECDSA_PUB] { assert_eq!(check("box", 22, &key(text), &path).unwrap(), Known::Trusted); }
    let path = known_hosts(&format!("box {ECDSA_PUB}\nbox {}\n", CLIENT_PUB.trim()));
    assert!(matches!(check("box", 22, &key(HOST_PUB), &path).unwrap(), Known::Changed { line: 2, .. }));
    let path = known_hosts(&format!("@revoked box {ECDSA_PUB}\n@cert-authority box {ECDSA_PUB}\n"));
    assert_eq!(check("box", 22, &key(HOST_PUB), &path).unwrap(), Known::Unknown);
}
