//! Auth middleware: virtual keys on `/v1/*`.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::HeaderMap;
use axum::http::header::AUTHORIZATION;
use axum::middleware::Next;
use axum::response::Response;

use crate::application::auth::{Authenticator, Principal};
use crate::application::errors::ProxyError;

/// The bearer token of an `Authorization` header, if any.
pub fn bearer(headers: &HeaderMap) -> Option<String> {
    let v = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = v.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| token.trim().to_string())
}

/// Authenticates the virtual key (`x-api-key`, else `Authorization:
/// Bearer`), removes both headers so the key never reaches an upstream,
/// and stores the `Principal` in the request extensions.
pub async fn require_api_key(
    State(auth): State<Arc<dyn Authenticator>>,
    mut req: Request,
    next: Next,
) -> Result<Response, ProxyError> {
    let headers = req.headers_mut();
    let raw = headers
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or_else(|| bearer(headers));
    headers.remove("x-api-key");
    headers.remove(AUTHORIZATION);
    let principal = auth.by_api_key(raw.as_deref()).await?;
    req.extensions_mut().insert(principal);
    Ok(next.run(req).await)
}

/// The `Principal` an auth middleware stored for this request.
pub fn principal(req: &Request) -> Result<Principal, ProxyError> {
    req.extensions()
        .get::<Principal>()
        .cloned()
        .ok_or_else(|| ProxyError::Unauthorized("not authenticated".into()))
}
