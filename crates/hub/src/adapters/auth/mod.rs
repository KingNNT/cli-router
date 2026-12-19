//! Auth adapters: password hashing and token minting.

pub mod crypto;

pub use crypto::{Argon2Hasher, RandomTokens};
