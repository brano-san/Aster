pub mod config;

use argon2::{Algorithm, Argon2, Params, Version};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

const PREFIX: &str = "aster-vault:1:";
const FAMILY_PREFIX: &str = "aster-vault:";
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 24;
const KEY_LEN: usize = 32;
const TAG_LEN: usize = 16;
const MEMORY_KIB: u32 = 19456;
const ITERATIONS: u32 = 2;
const LANES: u32 = 1;

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Secret {
    pub kind: String,
    pub key: String,
    pub label: String,
    pub value: String,
}

fn wipe(bytes: &mut [u8]) {
    bytes.fill(0);
    std::hint::black_box(bytes);
}

pub fn erase(value: &mut String) {
    let mut bytes = std::mem::take(value).into_bytes();
    bytes.resize(bytes.capacity(), 0);
    wipe(&mut bytes);
}

impl Secret {
    pub fn replace_value(&mut self, value: String) {
        erase(&mut self.value);
        self.value = value;
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Secret").finish_non_exhaustive()
    }
}

impl Drop for Secret {
    fn drop(&mut self) { erase(&mut self.value); }
}

struct Plaintext(Vec<u8>);

impl Drop for Plaintext {
    fn drop(&mut self) { wipe(&mut self.0); }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Vault {
    #[serde(deserialize_with = "deserialize_secrets")]
    pub secrets: Vec<Secret>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum VaultError {
    WrongPassphrase,
    Corrupted(String),
    Unsupported(String),
}

impl std::fmt::Display for VaultError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VaultError::WrongPassphrase => f.write_str("wrong passphrase"),
            VaultError::Corrupted(reason) => write!(f, "corrupted vault: {reason}"),
            VaultError::Unsupported(reason) => write!(f, "unsupported vault: {reason}"),
        }
    }
}

impl std::error::Error for VaultError {}

#[cfg(test)]
thread_local! {
    static FAIL_RANDOM: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

fn fill(bytes: &mut [u8]) -> Result<(), getrandom::Error> {
    #[cfg(test)]
    if let Some(remaining) = FAIL_RANDOM.get() {
        FAIL_RANDOM.set(remaining.checked_sub(1));
        if remaining == 0 { return Err(getrandom::Error::UNSUPPORTED); }
    }
    getrandom::fill(bytes)
}

fn random_bytes<const N: usize>() -> Result<[u8; N], getrandom::Error> {
    let mut bytes = [0u8; N];
    fill(&mut bytes)?;
    Ok(bytes)
}

fn derive_cipher(passphrase: &str, salt: &[u8]) -> XChaCha20Poly1305 {
    let params = Params::new(MEMORY_KIB, ITERATIONS, LANES, Some(KEY_LEN))
        .expect("argon2 parameters are constant and valid");
    let mut key = [0u8; KEY_LEN];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), salt, &mut key)
        .expect("argon2 inputs are within limits");
    let cipher = XChaCha20Poly1305::new((&key).into());
    wipe(&mut key);
    cipher
}

pub fn kind_for_key(key: &str) -> &'static str {
    if key.starts_with("ssh:") {
        "ssh-password"
    } else if key.starts_with("key:") {
        "key-passphrase"
    } else if key.starts_with("key-file:") {
        "key-file"
    } else {
        "other"
    }
}

fn canonical_kind<'a>(kind: &'a str, key: &str) -> &'a str {
    match kind {
        "password" | "" => kind_for_key(key),
        "ssh:password" => "ssh-password",
        "ssh:key-passphrase" => "key-passphrase",
        "ssh:key-file" | "private-key" => "key-file",
        _ => kind,
    }
}

fn label_for(kind: &str, key: &str) -> String {
    match kind {
        "ssh-password" => key.strip_prefix("ssh:"),
        "key-passphrase" => key.strip_prefix("key:"),
        "key-file" => key.strip_prefix("key-file:"),
        _ => None,
    }.unwrap_or(key).to_owned()
}

fn deserialize_secrets<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<Secret>, D::Error> {
    #[derive(serde::Deserialize)]
    struct Entry {
        #[serde(default)]
        kind: String,
        key: String,
        label: Option<String>,
        value: String,
    }

    let entries: Vec<Entry> = serde::Deserialize::deserialize(deserializer)?;
    Ok(entries.into_iter().map(|entry| {
        let kind = canonical_kind(&entry.kind, &entry.key);
        let kind = match kind {
            "ssh-password" | "key-passphrase" | "key-file" | "other" => kind,
            _ => "other",
        };
        let label = entry.label.unwrap_or_else(|| label_for(kind, &entry.key));
        Secret { kind: kind.to_owned(), key: entry.key, label, value: entry.value }
    }).collect())
}

fn decode_contents(plaintext: &[u8]) -> Result<Vault, VaultError> {
    serde_json::from_slice(plaintext)
        .map_err(|_| VaultError::Corrupted("invalid contents".to_owned()))
}

impl Vault {
    pub fn key_file(&self, fingerprint_or_label: &str) -> Option<&str> {
        let key = format!("key-file:{fingerprint_or_label}");
        self.get("key-file", &key).or_else(|| {
            self.secrets.iter()
                .find(|secret| secret.kind == "key-file" && (secret.key == fingerprint_or_label || secret.label == fingerprint_or_label))
                .map(|secret| secret.value.as_str())
        })
    }

    pub fn get(&self, kind: &str, key: &str) -> Option<&str> {
        let kind = canonical_kind(kind, key);
        self.secrets
            .iter()
            .find(|secret| secret.kind == kind && secret.key == key)
            .map(|secret| secret.value.as_str())
    }

    pub fn set(&mut self, kind: &str, key: &str, value: &str) {
        let kind = canonical_kind(kind, key);
        let kind = match kind {
            "ssh-password" | "key-passphrase" | "key-file" | "other" => kind,
            _ => "other",
        };
        match self
            .secrets
            .iter_mut()
            .find(|secret| secret.kind == kind && secret.key == key)
        {
            Some(secret) => secret.replace_value(value.to_owned()),
            None => self.secrets.push(Secret {
                kind: kind.to_owned(),
                key: key.to_owned(),
                label: label_for(kind, key),
                value: value.to_owned(),
            }),
        }
    }

    pub fn remove(&mut self, kind: &str, key: &str) -> bool {
        let kind = canonical_kind(kind, key);
        let before = self.secrets.len();
        self.secrets
            .retain(|secret| !(secret.kind == kind && secret.key == key));
        self.secrets.len() != before
    }

    pub fn seal(&self, passphrase: &str) -> String {
        self.try_seal(passphrase).expect("operating system random source is unavailable")
    }

    pub fn try_seal(&self, passphrase: &str) -> Result<String, getrandom::Error> {
        let salt = random_bytes::<SALT_LEN>()?;
        let nonce = random_bytes::<NONCE_LEN>()?;
        let cipher = derive_cipher(passphrase, &salt);
        let plaintext = Plaintext(serde_json::to_vec(self).expect("vault serializes to JSON"));
        let ciphertext = cipher
            .encrypt(&XNonce::from(nonce), plaintext.0.as_slice())
            .expect("encryption of an in-memory buffer cannot fail");
        let mut blob = Vec::with_capacity(SALT_LEN + NONCE_LEN + ciphertext.len());
        blob.extend_from_slice(&salt);
        blob.extend_from_slice(&nonce);
        blob.extend_from_slice(&ciphertext);
        Ok(format!("{PREFIX}{}", STANDARD.encode(blob)))
    }

    pub fn open(sealed: &str, passphrase: &str) -> Result<Vault, VaultError> {
        let encoded = match sealed.strip_prefix(PREFIX) {
            Some(encoded) => encoded,
            None => {
                return Err(match sealed.strip_prefix(FAMILY_PREFIX) {
                    Some(rest) => {
                        let version = rest.split(':').next().unwrap_or_default();
                        VaultError::Unsupported(format!("format version {version}"))
                    }
                    None => VaultError::Corrupted("missing aster-vault prefix".to_owned()),
                })
            }
        };
        let blob = STANDARD
            .decode(encoded)
            .map_err(|error| VaultError::Corrupted(format!("invalid base64: {error}")))?;
        if blob.len() < SALT_LEN + NONCE_LEN + TAG_LEN {
            return Err(VaultError::Corrupted("payload is too short".to_owned()));
        }
        let (salt, rest) = blob.split_at(SALT_LEN);
        let (nonce, ciphertext) = rest.split_at(NONCE_LEN);
        let cipher = derive_cipher(passphrase, salt);
        let plaintext = cipher
            .decrypt(
                &XNonce::try_from(nonce).expect("nonce length is fixed by split"),
                ciphertext,
            )
            .map_err(|_| VaultError::WrongPassphrase)?;
        let plaintext = Plaintext(plaintext);
        decode_contents(&plaintext.0)
    }
}

#[cfg(test)]
#[path = "../test/vault.rs"]
mod tests;
