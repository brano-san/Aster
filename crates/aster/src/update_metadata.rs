use aster_core::update::{base64_decode, error_manifest, error_signature, is_local, newer, parse_manifest_since, platform_of_asset, Release, CURRENT, MANIFEST_URL, PLATFORM};
use crate::update::verify;

pub const MAX_DESCRIPTION: u64 = 8 * 1024 * 1024;
pub const MAX_ARCHIVE: u64 = 256 * 1024 * 1024;

fn valid_source(url: &str, platform: &str, local: bool) -> bool {
    if url.chars().any(char::is_control) { return false; }
    if local && is_local(url) { return true; }
    let Some((origin, _)) = MANIFEST_URL.split_once("/latest/") else { return false };
    let Some(asset) = url.strip_prefix(origin).and_then(|s| s.strip_prefix("/download/")) else { return false };
    let Some((tag, name)) = asset.split_once('/') else { return false };
    let simple = |part: &str| !matches!(part, "" | "." | "..") && part.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_+".contains(&b));
    simple(tag) && simple(name) && platform_of_asset(name) == Some(platform)
}

pub fn authenticate(token: &str, key: &str, expected: Option<&Release>) -> Result<String, String> {
    let (encoded, signature) = token.split_once('.').ok_or_else(error_signature)?;
    let bytes = base64_decode(encoded).ok_or_else(error_signature)?;
    verify(&bytes, signature, key)?;
    let payload = std::str::from_utf8(&bytes).map_err(|_| error_signature())?;
    let fields = payload.split('\n').collect::<Vec<_>>();
    let ["aster-update:1", version, platform, url, archive] = fields.as_slice() else { return Err(error_signature()) };
    if *platform != PLATFORM || !newer(version, CURRENT) || !valid_source(url, platform, true)
        || expected.is_some_and(|r| r.url != *url || r.version != *version) {
        return Err(error_signature());
    }
    Ok((*archive).to_owned())
}

pub fn decide(manifest: &[u8], platform: &str, current: &str, local: bool, key: &str) -> Result<Option<Release>, String> {
    if manifest.len() as u64 > MAX_DESCRIPTION { return Err(error_manifest()); }
    let mut doc: serde_json::Value = serde_json::from_slice(manifest).map_err(|_| error_manifest())?;
    let fields = doc.as_object_mut().ok_or_else(error_manifest)?;
    let proofs = fields.remove("proofs").ok_or_else(error_signature)?;
    let signature = fields.remove("manifest_signature").ok_or_else(error_signature)?;
    let history = fields.remove("history");
    let canonical = serde_json::to_string_pretty(&doc).map_err(|_| error_manifest())? + "\n";
    verify(canonical.as_bytes(), signature.as_str().ok_or_else(error_signature)?, key)?;
    if let Some(history) = history { doc["history"] = history; }
    let mut release = parse_manifest_since(&doc.to_string(), platform, current, local)?;
    if !valid_source(&release.url, platform, local) { return Err(error_manifest()); }
    let proof = proofs[platform].as_str().ok_or_else(error_signature)?;
    let (encoded, signature) = proof.split_once('.').ok_or_else(error_signature)?;
    let payload = aster_proto::update::delivery_payload(&release.version, platform, &release.url, &release.signature);
    if base64_decode(encoded).as_deref() != Some(payload.as_bytes()) { return Err(error_signature()); }
    verify(payload.as_bytes(), signature, key)?;
    release.signature = proof.to_owned();
    Ok(newer(&release.version, current).then_some(release))
}
