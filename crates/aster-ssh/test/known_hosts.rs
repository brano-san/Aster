use super::*;
use crate::test_server::{temp_ssh_dir, CLIENT_PUB};

const HOST_PUB: &str = include_str!("keys/host.pub");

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
