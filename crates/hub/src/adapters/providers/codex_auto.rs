//! Tokens the proxy refreshed itself for `CodexAuto` credentials.
//!
//! A `CodexAuto` credential stores no tokens in config: the builder reads
//! `~/.codex/auth.json`. When that file's tokens have expired, the background
//! refresh gets new ones and keeps them here, keyed by credential name, so
//! every provider rebuild uses them while the config keeps saying `CodexAuto`.
//! (Writing them into the config as `OpenAiOAuth` would let the next config
//! save turn the credential into a plain OAuth one for good.)

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Refresh this long before expiry, matching the other OAuth refreshes.
pub(crate) const REFRESH_MARGIN_MS: u64 = 300_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CachedTokens {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at_ms: u64,
}

fn cache() -> &'static Mutex<HashMap<String, CachedTokens>> {
    static CACHE: OnceLock<Mutex<HashMap<String, CachedTokens>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

pub(crate) fn store(name: &str, tokens: CachedTokens) {
    if let Ok(mut map) = cache().lock() {
        map.insert(name.to_string(), tokens);
    }
}

/// The cached tokens for `name`, if they are still outside the refresh margin.
pub(crate) fn fresh(name: &str, now_ms: u64) -> Option<CachedTokens> {
    let map = cache().lock().ok()?;
    map.get(name)
        .filter(|t| t.expires_at_ms > now_ms + REFRESH_MARGIN_MS)
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(expires_at_ms: u64) -> CachedTokens {
        CachedTokens {
            access_token: "a".into(),
            refresh_token: "r".into(),
            expires_at_ms,
        }
    }

    #[test]
    fn fresh_returns_tokens_outside_the_margin_only() {
        store("codex-auto-cache-test", tokens(1_000_000));
        assert!(fresh("codex-auto-cache-test", 0).is_some());
        assert!(fresh("codex-auto-cache-test", 1_000_000 - REFRESH_MARGIN_MS).is_none());
        assert!(fresh("codex-auto-cache-missing", 0).is_none());
    }
}
