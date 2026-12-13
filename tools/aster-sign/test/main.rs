use super::*;

#[test]
fn signed_description_preserves_archives_and_binds_the_delivery_fields() {
    let key = SigningKey::from_bytes(&[7; 32]);
    let platform = aster_core::update::WINDOWS;
    let assets = [(platform, "file:///test.zip".into(), "QUJD".into())];
    let description = signed_manifest(&key, "2", "notes", "date", &assets).unwrap();
    let canonical = render_manifest("2", "notes", "date", &assets);
    let release = aster_core::update::parse_manifest_since(&description, platform, "1", true).unwrap();
    assert_eq!(release.signature, "QUJD");
    assert!(description.contains(&base64_encode(&key.sign(canonical.as_bytes()).to_bytes())));
    let ticket = format!("aster-update:1\n2\n{platform}\nfile:///test.zip\nQUJD");
    assert!(description.contains(&format!("{}.{}", base64_encode(ticket.as_bytes()), base64_encode(&key.sign(ticket.as_bytes()).to_bytes()))));
    assert!(signed_manifest(&key, "2", "", "", &[assets[0].clone(), assets[0].clone()]).is_err());
}
