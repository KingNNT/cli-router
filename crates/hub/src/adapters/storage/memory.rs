//! In-memory storage adapters. They keep `cargo test --workspace` free of a
//! database and back tests of everything above the storage ports.

use crate::application::ports::ConfigRepository;
use crate::config::{Config, ConfigError};
use async_trait::async_trait;
use std::sync::Mutex;

/// `ConfigRepository` holding one config in memory.
pub struct InMemoryConfigRepository {
    current: Mutex<Config>,
    saved: Mutex<Option<Config>>,
}

impl InMemoryConfigRepository {
    pub fn new(initial: Config) -> Self {
        Self {
            current: Mutex::new(initial),
            saved: Mutex::new(None),
        }
    }

    /// The last config passed to `save`, if any.
    pub fn saved(&self) -> Option<Config> {
        self.saved.lock().expect("config mutex poisoned").clone()
    }
}

#[async_trait]
impl ConfigRepository for InMemoryConfigRepository {
    async fn load(&self) -> Result<Config, ConfigError> {
        Ok(self.current.lock().expect("config mutex poisoned").clone())
    }

    async fn save(&self, config: &Config) -> Result<(), ConfigError> {
        *self.current.lock().expect("config mutex poisoned") = config.clone();
        *self.saved.lock().expect("config mutex poisoned") = Some(config.clone());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn in_memory_config_round_trips() {
        let mut cfg = Config::default();
        let repo = InMemoryConfigRepository::new(cfg.clone());
        assert!(repo.saved().is_none());
        cfg.port = 9999;
        repo.save(&cfg).await.unwrap();
        assert_eq!(repo.load().await.unwrap().port, 9999);
        assert_eq!(repo.saved().unwrap().port, 9999);
    }
}
