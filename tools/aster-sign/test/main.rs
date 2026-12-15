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
fn signing_bytes_match_both_platforms_and_bind_the_url() {
    use aster_core::update as reader;
    let key = SigningKey::from_bytes(&[9; 32]);
    let assets = [(reader::WINDOWS, "https://example.invalid/один.zip".to_owned(), "QQ==".to_owned()),
        (reader::LINUX, "https://example.invalid/два.tar.gz".to_owned(), "QUI=".to_owned())];
    let notes = "Пример\n\"two\"";
    let canonical = reader::render_manifest("2", notes, "date", &assets);
    assert_eq!(render_manifest("2", notes, "date", &assets), canonical);
    let summary = signed_manifest(&key, "2", notes, "date", &assets).unwrap();
    for (platform, url, archive) in assets {
        let expected = format!("aster-update:1\n2\n{platform}\n{url}\n{archive}");
        assert_eq!(delivery_payload("2", platform, &url, &archive), expected);
        let sig = key.sign(expected.as_bytes());
        assert!(summary.contains(&format!("{}.{}", reader::base64_encode(expected.as_bytes()), reader::base64_encode(&sig.to_bytes()))));
        assert!(key.verifying_key().verify(delivery_payload("2", platform, "https://example.invalid/other", &archive).as_bytes(), &sig).is_err());
    }
    for name in ["aster-2-x86_64-windows.zip", "aster-2-x86_64-linux.tar.gz", "aster-wrong", "other-x86_64-windows.zip"] {
        assert_eq!(platform_of_asset(name), reader::platform_of_asset(name));
    }
}

#[test]
fn update_codecs_match_the_reader_on_valid_and_invalid_inputs() {
    use aster_core::update as reader;
    use aster_proto::update as writer;
    assert_eq!((writer::WINDOWS, writer::LINUX), (reader::WINDOWS, reader::LINUX));
    let bytes: Vec<_> = (0..=255).cycle().take(513).collect();
    for size in 0..=bytes.len() {
        let encoded = writer::base64_encode(&bytes[..size]);
        assert_eq!(encoded, reader::base64_encode(&bytes[..size]));
        for text in [encoded.clone(), encoded.trim_end_matches('=').to_owned(), format!(" \t{encoded}===\n"), format!("{encoded}!")] {
            assert_eq!(writer::base64_decode(&text), reader::base64_decode(&text));
        }
    }
    for a in 0u8..128 {
        for b in 0u8..128 {
            let text = format!("{}{}", char::from(a), char::from(b));
            assert_eq!(writer::base64_decode(&text), reader::base64_decode(&text));
        }
    }
    for text in ["A", "A===", "A=B=", "AA/=", "AA$", "AA A", "AA—", "\u{2002}YQ==\u{2002}"] {
        assert_eq!(writer::base64_decode(text), reader::base64_decode(text));
    }
}
