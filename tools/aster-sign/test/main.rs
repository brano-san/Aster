use super::*;

#[test]
fn signed_description_preserves_archives_and_binds_the_delivery_fields() {
    let key = SigningKey::from_bytes(&[7; 32]);
    let platform = aster_core::update::WINDOWS;
    let assets = [(platform, "file:///test.zip".into(), "QUJD".into())];
    let description = signed_manifest(&key, "2", "notes", "date", &assets).unwrap();
    let canonical = aster_core::update::render_manifest("2", "notes", "date", &assets);
    let release = aster_core::update::parse_manifest_since(&description, platform, "1", true).unwrap();
    assert_eq!(release.signature, "QUJD");
    assert!(description.contains(&base64_encode(&key.sign(canonical.as_bytes()).to_bytes())));
    let ticket = format!("aster-update:1\n2\n{platform}\nfile:///test.zip\nQUJD");
    assert!(description.contains(&format!("{}.{}", base64_encode(ticket.as_bytes()), base64_encode(&key.sign(ticket.as_bytes()).to_bytes()))));
    assert!(signed_manifest(&key, "2", "", "", &[assets[0].clone(), assets[0].clone()]).is_err());
}

#[test]
fn canonical_manifest_golden_bytes() {
    let key = SigningKey::from_bytes(&[9; 32]);
    let assets = [("windows-x86_64", "https://example.invalid/один.zip".to_owned(), "QQ==".to_owned()),
        ("linux-x86_64", "https://example.invalid/два.tar.gz".to_owned(), "QUI=".to_owned())];
    let notes = "Пример\n\"two\"";
    let canonical = r#"{
  "notes": "Пример\n\"two\"",
  "platforms": {
    "linux-x86_64": {
      "signature": "QUI=",
      "url": "https://example.invalid/два.tar.gz"
    },
    "windows-x86_64": {
      "signature": "QQ==",
      "url": "https://example.invalid/один.zip"
    }
  },
  "pub_date": "date",
  "version": "2"
}
"#;
    assert_eq!(render_manifest("2", notes, "date", &assets).as_bytes(), canonical.as_bytes());
    let summary = signed_manifest(&key, "2", notes, "date", &assets).unwrap();
    assert!(summary.contains(&base64_encode(&key.sign(canonical.as_bytes()).to_bytes())));
    for (platform, url, archive) in assets {
        let expected = format!("aster-update:1\n2\n{platform}\n{url}\n{archive}");
        assert_eq!(delivery_payload("2", platform, &url, &archive), expected);
        let sig = key.sign(expected.as_bytes());
        assert!(summary.contains(&format!("{}.{}", base64_encode(expected.as_bytes()), base64_encode(&sig.to_bytes()))));
        assert!(key.verifying_key().verify(delivery_payload("2", platform, "https://example.invalid/other", &archive).as_bytes(), &sig).is_err());
    }
}

#[test]
fn archive_names_and_signature_bytes_match_the_release_format() {
    assert_eq!(platform_of_asset("aster-2-x86_64-windows.zip"), Some("windows-x86_64"));
    assert_eq!(platform_of_asset("aster-2-x86_64-linux.tar.gz"), Some("linux-x86_64"));
    assert_eq!(platform_of_asset("aster-wrong"), None);
    assert_eq!(platform_of_asset("other-x86_64-windows.zip"), None);
    let bytes: Vec<_> = (0..=255).cycle().take(513).collect();
    for size in 0..=bytes.len() {
        let encoded = base64_encode(&bytes[..size]);
        assert_eq!(base64_decode(&encoded).as_deref(), Some(&bytes[..size]));
        assert_eq!(base64_decode(encoded.trim_end_matches('=')).as_deref(), Some(&bytes[..size]));
        assert_eq!(base64_decode(&format!("{encoded}!")), None);
    }
}
