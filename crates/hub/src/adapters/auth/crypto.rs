//! argon2id password hashes, base62 random tokens, SHA-256 digests.

use argon2::password_hash::rand_core::{OsRng, RngCore};
use argon2::password_hash::{PasswordHash, SaltString};
use argon2::{Argon2, PasswordHasher as _, PasswordVerifier as _};
use sha2::{Digest, Sha256};

use crate::application::auth::{PasswordHasher, TokenService};
use crate::application::errors::ProxyError;

/// argon2id with the crate's default parameters.
#[derive(Default)]
pub struct Argon2Hasher;

impl PasswordHasher for Argon2Hasher {
    fn hash(&self, password: &str) -> Result<String, ProxyError> {
        let salt = SaltString::generate(&mut OsRng);
        Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map(|h| h.to_string())
            .map_err(|e| ProxyError::BadRequest(format!("cannot hash password: {e}")))
    }

    fn verify(&self, password: &str, hash: &str) -> bool {
        PasswordHash::new(hash)
            .map(|parsed| {
                Argon2::default()
                    .verify_password(password.as_bytes(), &parsed)
                    .is_ok()
            })
            .unwrap_or(false)
    }
}

/// Tokens from the OS random source.
pub struct RandomTokens;

const API_KEY_PREFIX: &str = "sk-hub-";
const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
/// Base62 digits needed for 32 bytes: ceil(256 / log2(62)).
const WIDTH: usize = 43;

/// Base62 of a 32-byte big-endian number, left-padded to 43 digits.
fn base62_fixed(bytes: &[u8; 32]) -> String {
    let mut n = bytes.to_vec();
    let mut digits = Vec::with_capacity(WIDTH);
    for _ in 0..WIDTH {
        let mut rem = 0u32;
        for b in n.iter_mut() {
            let cur = (rem << 8) | u32::from(*b);
            *b = (cur / 62) as u8;
            rem = cur % 62;
        }
        digits.push(ALPHABET[rem as usize]);
    }
    digits.reverse();
    String::from_utf8(digits).expect("ascii alphabet")
}

fn random_32() -> [u8; 32] {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    bytes
}

impl TokenService for RandomTokens {
    fn new_api_key(&self) -> String {
        format!("{API_KEY_PREFIX}{}", base62_fixed(&random_32()))
    }

    fn new_session_token(&self) -> String {
        base62_fixed(&random_32())
    }

    fn digest(&self, token: &str) -> String {
        Sha256::digest(token.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::auth::{PasswordHasher, TokenService};

    #[test]
    fn api_key_has_prefix_and_43_base62_chars() {
        let key = RandomTokens.new_api_key();
        let body = key.strip_prefix("sk-hub-").expect("prefix");
        assert_eq!(body.len(), 43, "{key}");
        assert!(body.chars().all(|c| c.is_ascii_alphanumeric()));
        assert_ne!(key, RandomTokens.new_api_key());
        let token = RandomTokens.new_session_token();
        assert_eq!(token.len(), 43);
    }

    #[test]
    fn hash_verify_round_trip_and_wrong_password_fails() {
        let h = Argon2Hasher::default();
        let hash = h.hash("hunter2").unwrap();
        assert!(hash.starts_with("$argon2id$"), "{hash}");
        assert!(h.verify("hunter2", &hash));
        assert!(!h.verify("hunter3", &hash));
        assert!(!h.verify("hunter2", "not a hash"));
    }

    #[test]
    fn digest_is_stable_sha256_hex() {
        assert_eq!(
            RandomTokens.digest("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn base62_encodes_leading_zero_bytes_at_fixed_width() {
        assert_eq!(base62_fixed(&[0u8; 32]), "0".repeat(43));
    }
}
