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

/// Name of the login-session cookie.
pub const SESSION_COOKIE: &str = "llm_hub_session";

/// The value of cookie `name` in a `Cookie` header, if any.
pub fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
}

/// The session token: the `llm_hub_session` cookie, else a bearer token.
pub fn session_token(headers: &HeaderMap) -> Option<String> {
    cookie(headers, SESSION_COOKIE).or_else(|| bearer(headers))
}

/// Authenticates the login session and stores the `Principal`.
pub async fn require_session(
    State(auth): State<Arc<dyn Authenticator>>,
    mut req: Request,
    next: Next,
) -> Result<Response, ProxyError> {
    let token = session_token(req.headers());
    let principal = auth.by_session(token.as_deref()).await?;
    req.extensions_mut().insert(principal);
    Ok(next.run(req).await)
}

/// `Forbidden` unless the request's principal holds every permission.
pub async fn require_permissions(
    permissions: &'static [&'static str],
    req: Request,
    next: Next,
) -> Result<Response, ProxyError> {
    let caller = principal(&req)?;
    if let Some(missing) = permissions.iter().find(|p| !caller.permissions.has(p)) {
        return Err(ProxyError::Forbidden(format!(
            "this needs the '{missing}' permission"
        )));
    }
    Ok(next.run(req).await)
}

/// Guards every route of `router` with `require_permissions(permissions)`.
/// Must sit inside a session (or key) layer that stores the principal.
pub fn with_permissions<S: Clone + Send + Sync + 'static>(
    router: axum::Router<S>,
    permissions: &'static [&'static str],
) -> axum::Router<S> {
    router.route_layer(axum::middleware::from_fn(
        move |req: Request, next: Next| require_permissions(permissions, req, next),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn session_token_prefers_the_cookie_over_bearer() {
        let mut h = HeaderMap::new();
        h.insert(AUTHORIZATION, HeaderValue::from_static("Bearer b"));
        assert_eq!(session_token(&h).as_deref(), Some("b"));
        h.insert(
            axum::http::header::COOKIE,
            HeaderValue::from_static("theme=dark; llm_hub_session=c; x=y"),
        );
        assert_eq!(session_token(&h).as_deref(), Some("c"));
    }

    #[test]
    fn bearer_needs_the_bearer_scheme() {
        let mut h = HeaderMap::new();
        h.insert(AUTHORIZATION, HeaderValue::from_static("Basic abc"));
        assert_eq!(bearer(&h), None);
        h.insert(AUTHORIZATION, HeaderValue::from_static("bearer  tok "));
        assert_eq!(bearer(&h).as_deref(), Some("tok"));
    }
}
