//! `SecretBox` — AES-256-GCM encryption for credential secrets at rest.
//!
//! The key is 32 bytes, base64 in `LLM_HUB_MASTER_KEY`. Each sealed value is
//! `nonce (12 bytes) || ciphertext + tag`, with a fresh random nonce per value.

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SecretError {
    #[error("invalid master key: {0}")]
    BadKey(String),
    #[error("cannot decrypt secret (wrong master key or corrupted value)")]
    Decrypt,
}

use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::Engine;

const NONCE_LEN: usize = 12;

pub struct SecretBox {
    cipher: Aes256Gcm,
}

impl SecretBox {
    /// Build from a base64 key that decodes to exactly 32 bytes.
    pub fn from_base64(key_b64: &str) -> Result<Self, SecretError> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(key_b64.trim())
            .map_err(|e| SecretError::BadKey(format!("not base64: {e}")))?;
        if bytes.len() != 32 {
            return Err(SecretError::BadKey(format!(
                "expected 32 bytes, got {}",
                bytes.len()
            )));
        }
        let key = Key::<Aes256Gcm>::from_slice(&bytes);
        Ok(Self {
            cipher: Aes256Gcm::new(key),
        })
    }

    /// Build from `LLM_HUB_MASTER_KEY`.
    pub fn from_env() -> Result<Self, SecretError> {
        match std::env::var("LLM_HUB_MASTER_KEY") {
            Ok(v) if !v.trim().is_empty() => Self::from_base64(&v),
            _ => Err(SecretError::BadKey(
                "LLM_HUB_MASTER_KEY is not set (generate one with `openssl rand -base64 32`)"
                    .into(),
            )),
        }
    }

    /// Encrypt `plaintext` as `nonce || ciphertext+tag`.
    pub fn seal(&self, plaintext: &str) -> Vec<u8> {
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let ct = self
            .cipher
            .encrypt(&nonce, plaintext.as_bytes())
            .expect("AES-GCM encryption of an in-memory buffer cannot fail");
        let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        out
    }

    /// Decrypt a value produced by [`SecretBox::seal`].
    pub fn open(&self, sealed: &[u8]) -> Result<String, SecretError> {
        if sealed.len() <= NONCE_LEN {
            return Err(SecretError::Decrypt);
        }
        let (nonce, ct) = sealed.split_at(NONCE_LEN);
        let pt = self
            .cipher
            .decrypt(Nonce::from_slice(nonce), ct)
            .map_err(|_| SecretError::Decrypt)?;
        String::from_utf8(pt).map_err(|_| SecretError::Decrypt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    fn key(byte: u8, len: usize) -> String {
        base64::engine::general_purpose::STANDARD.encode(vec![byte; len])
    }

    fn sb(byte: u8) -> SecretBox {
        SecretBox::from_base64(&key(byte, 32)).unwrap()
    }

    #[test]
    fn seal_then_open_round_trips() {
        let b = sb(7);
        assert_eq!(b.open(&b.seal("sk-ant-x")).unwrap(), "sk-ant-x");
    }

    #[test]
    fn same_plaintext_seals_differently() {
        let b = sb(7);
        assert_ne!(b.seal("same"), b.seal("same"));
    }

    #[test]
    fn open_with_other_key_fails() {
        let sealed = sb(1).seal("secret");
        assert_eq!(sb(2).open(&sealed), Err(SecretError::Decrypt));
    }

    #[test]
    fn tampered_ciphertext_fails() {
        let b = sb(3);
        let mut sealed = b.seal("secret");
        let last = sealed.len() - 1;
        sealed[last] ^= 0x01;
        assert_eq!(b.open(&sealed), Err(SecretError::Decrypt));
    }

    #[test]
    fn short_key_is_rejected() {
        assert!(matches!(
            SecretBox::from_base64(&key(1, 16)),
            Err(SecretError::BadKey(_))
        ));
    }

    #[test]
    fn non_base64_key_is_rejected() {
        assert!(matches!(
            SecretBox::from_base64("not base64!!"),
            Err(SecretError::BadKey(_))
        ));
    }

    #[test]
    fn truncated_input_fails() {
        assert_eq!(sb(4).open(&[1, 2, 3]), Err(SecretError::Decrypt));
    }
}
