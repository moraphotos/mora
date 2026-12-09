//! Secrets at rest: AES-256-GCM sealing under a local `0600` master key file.
//! The same primitives back the Mora Vault E2EE backup.

use std::io::Write;
use std::path::{Path, PathBuf};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use mora_core::{MoraError, Result};
use rand::RngCore;

pub fn b64(bytes: &[u8]) -> String {
    B64.encode(bytes)
}

pub fn unb64(s: &str) -> Result<Vec<u8>> {
    B64.decode(s.trim())
        .map_err(|e| MoraError::BadRequest(format!("invalid base64: {e}")))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    rand::thread_rng().fill_bytes(&mut out);
    out
}

/// Last 4 characters, for showing which key is configured without revealing it.
pub fn key_hint(secret: &str) -> String {
    let chars: Vec<char> = secret.trim().chars().collect();
    chars[chars.len().saturating_sub(4)..].iter().collect()
}

pub fn parse_key(b64_key: &str) -> Result<[u8; 32]> {
    unb64(b64_key)?
        .try_into()
        .map_err(|_| MoraError::BadRequest("key must be 32 bytes (base64)".into()))
}

pub fn read_key_file(path: &Path) -> Result<Option<[u8; 32]>> {
    match std::fs::read_to_string(path) {
        Ok(s) => parse_key(&s).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(MoraError::BadRequest(format!(
            "cannot read {}: {e}",
            path.display()
        ))),
    }
}

/// Write a base64 key file readable only by this user. Never clobbers an existing key.
pub fn write_key_file(path: &Path, key: &[u8; 32]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| MoraError::BadRequest(format!("cannot create {}: {e}", dir.display())))?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut f = opts
        .open(path)
        .map_err(|e| MoraError::Conflict(format!("cannot create {}: {e}", path.display())))?;
    writeln!(f, "{}", b64(key))
        .map_err(|e| MoraError::BadRequest(format!("cannot write {}: {e}", path.display())))
}

pub fn seal_with(key: &[u8; 32], plaintext: &[u8]) -> Result<String> {
    let nonce = random_bytes::<12>();
    let ct = Aes256Gcm::new(key.into())
        .encrypt(Nonce::from_slice(&nonce), plaintext)
        .map_err(|_| MoraError::BadRequest("encryption failed".into()))?;
    Ok(b64(&[nonce.as_slice(), &ct].concat()))
}

pub fn open_with(key: &[u8; 32], sealed: &str) -> Result<Vec<u8>> {
    let raw = unb64(sealed)?;
    if raw.len() < 12 + 16 {
        return Err(MoraError::BadRequest("sealed secret is truncated".into()));
    }
    let (nonce, ct) = raw.split_at(12);
    Aes256Gcm::new(key.into())
        .decrypt(Nonce::from_slice(nonce), ct)
        .map_err(|_| MoraError::BadRequest("cannot decrypt secret (wrong master key?)".into()))
}

/// Seals BYOK / cloud / S3 secrets with `<db_dir>/.mora-master.key` (created on first use).
#[derive(Clone)]
pub struct Secrets {
    pub path: PathBuf,
}

impl Secrets {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            path: data_dir.join(".mora-master.key"),
        }
    }

    fn key(&self) -> Result<[u8; 32]> {
        if let Some(k) = read_key_file(&self.path)? {
            return Ok(k);
        }
        let key = random_bytes::<32>();
        match write_key_file(&self.path, &key) {
            Ok(()) => Ok(key),
            // Lost a creation race: use the winner's key.
            Err(_) => read_key_file(&self.path)?
                .ok_or_else(|| MoraError::BadRequest("master key unavailable".into())),
        }
    }

    pub fn seal(&self, plaintext: &str) -> Result<String> {
        seal_with(&self.key()?, plaintext.as_bytes())
    }

    pub fn open(&self, sealed: &str) -> Result<String> {
        String::from_utf8(open_with(&self.key()?, sealed)?)
            .map_err(|_| MoraError::BadRequest("sealed secret is not UTF-8".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_roundtrip_and_key_file_is_private() {
        let dir = std::env::temp_dir().join(format!("mora-secrets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let s = Secrets::new(&dir);
        let sealed = s.seal("sk-live-abcd1234").unwrap();
        assert!(!sealed.contains("abcd1234"));
        assert_eq!(s.open(&sealed).unwrap(), "sk-live-abcd1234");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&s.path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_eq!(key_hint("sk-live-abcd1234"), "1234");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
