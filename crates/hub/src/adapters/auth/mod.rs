//! Auth adapters: password hashing, token minting, a fixed authenticator.

pub mod crypto;
pub mod fixed;

pub use crypto::{Argon2Hasher, RandomTokens};
pub use fixed::FixedAuthenticator;
