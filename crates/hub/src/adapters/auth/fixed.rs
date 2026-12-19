//! `FixedAuthenticator` — accepts any credential as one fixed principal.
//!
//! For tests and harnesses that are not about auth. Never wired by `main`.

use async_trait::async_trait;

use crate::application::auth::{Authenticator, CATALOGUE, PermissionSet, Principal};
use crate::application::errors::ProxyError;

pub struct FixedAuthenticator(pub Principal);

impl FixedAuthenticator {
    /// User 1, `admin`, holding every catalogue permission (`llm.invoke:*`
    /// included).
    pub fn allow_all() -> Self {
        Self(Principal {
            user_id: 1,
            username: "admin".into(),
            api_key_id: None,
            permissions: PermissionSet::from_names(CATALOGUE.iter().map(|s| s.to_string())),
        })
    }
}

#[async_trait]
impl Authenticator for FixedAuthenticator {
    async fn by_api_key(&self, _: Option<&str>) -> Result<Principal, ProxyError> {
        Ok(self.0.clone())
    }

    async fn by_session(&self, _: Option<&str>) -> Result<Principal, ProxyError> {
        Ok(self.0.clone())
    }
}
