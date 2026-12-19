//! Port trait for config persistence.

use crate::config::ConfigError;
use async_trait::async_trait;

/// Read/write the full application configuration.
///
/// Clean architecture port — use cases depend on this trait, not on any
/// specific storage mechanism. Writers must hold the [`ConfigGate`] across
/// their read → `save` → reload sequence.
///
/// [`ConfigGate`]: crate::application::config_gate::ConfigGate
#[async_trait]
pub trait ConfigRepository: Send + Sync {
    /// Load the full config from the persistent store.
    async fn load(&self) -> Result<crate::config::Config, ConfigError>;

    /// Save the full config to the persistent store.
    async fn save(&self, config: &crate::config::Config) -> Result<(), ConfigError>;
}
