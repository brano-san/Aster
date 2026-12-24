use hmac::{Hmac, KeyInit, Mac};
use russh::keys::ssh_key::known_hosts::HostPatterns;
use sha1::Sha1;

pub(crate) fn matches(entry: &str, host: &str) -> Option<bool> {
    let Ok(HostPatterns::HashedName { salt, hash }) = entry.parse() else { return None };
    Some(verify(&salt, host.as_bytes(), &hash))
}

fn verify(key: &[u8], message: &[u8], code: &[u8]) -> bool {
    Hmac::<Sha1>::new_from_slice(key).is_ok_and(|mac| mac.chain_update(message).verify_slice(code).is_ok())
}

#[cfg(test)]
#[path = "../test/host_name_hash.rs"]
mod tests;
