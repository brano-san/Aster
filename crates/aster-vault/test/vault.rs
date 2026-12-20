use super::*;

fn sample() -> Vault {
    let mut vault = Vault::default();
    vault.set(SecretKind::SshPassword, "root@example.com", "hunter2");
    vault.set(SecretKind::KeyPassphrase, "id_ed25519", "p\u{e4}ss \"quoted\"");
    vault
}

#[test]
fn seal_open_roundtrip() {
    let vault = sample();
    let sealed = vault.seal("master");
    assert!(sealed.starts_with("aster-vault:1:"));
    assert!(sealed.is_ascii());
    assert!(!sealed.contains('\n'));
    assert_eq!(Vault::open(&sealed, "master").unwrap(), vault);
}

#[test]
fn empty_vault_roundtrip() {
    let sealed = Vault::default().seal("");
    assert_eq!(Vault::open(&sealed, "").unwrap(), Vault::default());
}

#[test]
fn wrong_passphrase_is_rejected() {
    let sealed = sample().seal("master");
    assert_eq!(
        Vault::open(&sealed, "other"),
        Err(VaultError::WrongPassphrase)
    );
}

#[test]
fn tampered_ciphertext_is_rejected() {
    let sealed = sample().seal("master");
    let mut blob = STANDARD.decode(&sealed["aster-vault:1:".len()..]).unwrap();
    let last = blob.len() - 1;
    blob[last] ^= 1;
    let tampered = format!("aster-vault:1:{}", STANDARD.encode(blob));
    assert_eq!(
        Vault::open(&tampered, "master"),
        Err(VaultError::WrongPassphrase)
    );
}

#[test]
fn corrupted_strings_are_rejected() {
    assert!(matches!(
        Vault::open("garbage", "master"),
        Err(VaultError::Corrupted(_))
    ));
    assert!(matches!(
        Vault::open("aster-vault:1:!!!not-base64!!!", "master"),
        Err(VaultError::Corrupted(_))
    ));
    assert!(matches!(
        Vault::open("aster-vault:1:AAAA", "master"),
        Err(VaultError::Corrupted(_))
    ));
    assert!(matches!(
        Vault::open("aster-vault:1:", "master"),
        Err(VaultError::Corrupted(_))
    ));
}

#[test]
fn foreign_version_is_unsupported() {
    let sealed = sample().seal("master");
    let other = sealed.replacen("aster-vault:1:", "aster-vault:2:", 1);
    assert!(matches!(
        Vault::open(&other, "master"),
        Err(VaultError::Unsupported(_))
    ));
}

#[test]
fn set_get_remove() {
    let mut vault = Vault::default();
    assert_eq!(vault.get(SecretKind::Other, "b"), None);
    vault.set(SecretKind::Other, "b", "1");
    vault.set(SecretKind::Other, "c", "2");
    assert_eq!(vault.get(SecretKind::Other, "b"), Some("1"));
    vault.set(SecretKind::Other, "b", "3");
    assert_eq!(vault.get(SecretKind::Other, "b"), Some("3"));
    assert_eq!(vault.secrets.len(), 2);
    assert_eq!(vault.get(SecretKind::KeyFile, "b"), None);
    assert!(vault.remove(SecretKind::Other, "b"));
    assert!(!vault.remove(SecretKind::Other, "b"));
    assert_eq!(vault.get(SecretKind::Other, "b"), None);
    assert_eq!(vault.get(SecretKind::Other, "c"), Some("2"));
}

#[test]
fn seal_uses_fresh_salt_and_nonce() {
    let vault = sample();
    let first = vault.seal("master");
    let second = vault.seal("master");
    assert_ne!(first, second);
    assert_eq!(Vault::open(&first, "master").unwrap(), vault);
    assert_eq!(Vault::open(&second, "master").unwrap(), vault);
}

#[test]
fn legacy_entries_get_typed_labels() {
    let data = br#"{"secrets":[
        {"kind":"password","key":"ssh:me@example.com:22","value":"ssh"},
        {"kind":"password","key":"key:SHA256:abc","value":"phrase"},
        {"kind":"password","key":"key-file:id_ed25519","value":"private"},
        {"kind":"password","key":"sudo:local","value":"other"}
    ]}"#;
    let vault = decode_contents(data).unwrap();
    let entries: Vec<_> = vault.secrets.iter().map(|s| (s.kind.as_str(), s.label.as_str())).collect();
    assert_eq!(entries, [
        ("ssh-password", "me@example.com:22"),
        ("key-passphrase", "SHA256:abc"),
        ("key-file", "id_ed25519"),
        ("other", "sudo:local"),
    ]);
    assert_eq!(vault.key_file("id_ed25519"), Some("private"));
    assert_eq!(Vault::open(&vault.seal("master"), "master").unwrap(), vault);
}

#[test]
fn diagnostics_never_include_credentials() {
    let vault = sample();
    for secret in &vault.secrets {
        assert!(!format!("{secret:?}").contains(&secret.value));
        assert!(!format!("{vault:?}").contains(&secret.value));
    }
}

#[test]
fn wipes_buffers_and_replaces_the_previous_value() {
    let mut bytes = *b"temporary";
    bytes.zeroize();
    assert_eq!(bytes, [0; 9]);
    let mut text = "püss".to_string();
    text.zeroize();
    assert!(text.is_empty());
    let mut vault = sample();
    vault.set(SecretKind::SshPassword, "root@example.com", "changed");
    assert_eq!(vault.secrets[0].value, "changed");
}

#[test]
fn random_failure_preserves_previous_vault_and_config() {
    use crate::config::ConfigCipher;
    let vault = sample();
    let sealed = vault.seal("master");
    let cipher = ConfigCipher::new("master");
    let config = cipher.encrypt("old");
    for skip in [0, 1] {
        FAIL_RANDOM.set(Some(skip));
        assert!(vault.try_seal("master").is_err());
    }
    FAIL_RANDOM.set(Some(0));
    assert!(ConfigCipher::try_new("master").is_err());
    FAIL_RANDOM.set(Some(0));
    assert!(cipher.try_encrypt("next").is_err());
    assert_eq!(Vault::open(&sealed, "master").unwrap(), vault);
    assert_eq!(cipher.decrypt(&config).unwrap(), "old");
    assert_eq!(cipher.decrypt(&cipher.try_encrypt("next").unwrap()).unwrap(), "next");
    assert_eq!(Vault::open(&vault.try_seal("master").unwrap(), "master").unwrap(), vault);
}

#[test]
fn vault_encoding_matches_json_with_escaped_values() {
    let mut vault = sample();
    vault.set(SecretKind::Other, "escaped", &"\0\n\"\\λ".repeat(4096));
    let bytes = vault.encode();
    assert_eq!(bytes.as_slice(), serde_json::to_vec(&vault).unwrap());
    assert_eq!(bytes.len(), bytes.capacity());
}

#[test]
fn unknown_kind_round_trips_through_other() {
    let mut vault = Vault::default();
    let kind = SecretKind::from_stored("future", "ssh:host");
    assert_eq!(kind, SecretKind::Other);
    vault.set(kind, "ssh:host", "value");
    assert_eq!(vault.get(kind, "ssh:host"), Some("value"));
    let encoded = vault.encode();
    assert_eq!(encoded.as_slice(), br#"{"secrets":[{"kind":"other","key":"ssh:host","label":"ssh:host","value":"value"}]}"#);
    let mut decoded = decode_contents(&encoded).unwrap();
    assert!(decoded.remove(kind, "ssh:host"));
    assert!(decoded.secrets.is_empty());
}

#[test]
fn stored_kind_names_are_stable() {
    for kind in [SecretKind::SshPassword, SecretKind::KeyPassphrase, SecretKind::KeyFile, SecretKind::Other] {
        assert_eq!(serde_json::to_value(kind).unwrap(), kind.as_str());
        assert_eq!(SecretKind::from_stored(kind.as_str(), ""), kind);
    }
    assert_eq!(SecretKind::from_stored("ssh:password", ""), SecretKind::SshPassword);
    assert_eq!(SecretKind::from_stored("ssh:key-passphrase", ""), SecretKind::KeyPassphrase);
    assert_eq!(SecretKind::from_stored("private-key", ""), SecretKind::KeyFile);
}
