//! `ConfigGate` — serializes every config writer.
//!
//! The live config sits in a `std::sync::RwLock` that request handlers read
//! synchronously, so its guard can never be held across the async
//! `ConfigRepository::save`. Writers (admin edits, OAuth completes, the
//! background token refresh) instead hold this gate for their whole
//! read → modify → save → reload → install sequence, and take the `RwLock`
//! only briefly to read the current config and to install the new one.

use tokio::sync::{Mutex, MutexGuard};

#[derive(Default)]
pub struct ConfigGate(Mutex<()>);

impl ConfigGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Wait until no other writer holds the gate.
    pub async fn lock(&self) -> MutexGuard<'_, ()> {
        self.0.lock().await
    }
}
