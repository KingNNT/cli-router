//! Embedded web UI served at `/ui`. The SPA is built into `apps/web/dist`
//! and baked into the binary; when it has not been built, a placeholder
//! page explains how to build it.

use axum::Router;
use axum::http::{StatusCode, header};
use axum::middleware::from_fn;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use rust_embed::RustEmbed;
use std::borrow::Cow;

use crate::frameworks::host_guard::loopback_host_guard;

#[derive(RustEmbed)]
#[folder = "$CARGO_MANIFEST_DIR/../../apps/web/dist"]
#[allow_missing = true]
struct WebAssets;

struct Asset {
    bytes: Cow<'static, [u8]>,
    mime: String,
}

const IMMUTABLE: &str = "public, max-age=31536000, immutable";
const PLACEHOLDER: &str = "<!doctype html><html><head><meta charset=\"utf-8\"><title>cli-router</title></head>\
<body><h1>Web UI not built</h1><p>Run <code>mise run web:build</code> and rebuild the proxy.</p></body></html>";

fn embedded(path: &str) -> Option<Asset> {
    let file = WebAssets::get(path)?;
    Some(Asset {
        bytes: file.data,
        mime: file.metadata.mimetype().to_string(),
    })
}

fn resolve(path: &str, lookup: impl Fn(&str) -> Option<Asset>) -> Response {
    let path = path.trim_start_matches('/');
    let is_asset_path = path.rsplit('/').next().is_some_and(|s| s.contains('.'));
    if !path.is_empty()
        && let Some(asset) = lookup(path)
    {
        let cache = if path.starts_with("assets/") {
            IMMUTABLE
        } else {
            "no-cache"
        };
        return respond(asset.bytes, &asset.mime, cache);
    }
    if is_asset_path {
        return StatusCode::NOT_FOUND.into_response();
    }
    match lookup("index.html") {
        Some(index) => respond(index.bytes, "text/html; charset=utf-8", "no-cache"),
        None => respond(
            Cow::Borrowed(PLACEHOLDER.as_bytes()),
            "text/html; charset=utf-8",
            "no-cache",
        ),
    }
}

fn respond(bytes: Cow<'static, [u8]>, mime: &str, cache: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, mime.to_string()),
            (header::CACHE_CONTROL, cache.to_string()),
        ],
        bytes.into_owned(),
    )
        .into_response()
}

async fn index() -> Response {
    resolve("", embedded)
}

async fn asset(axum::extract::Path(path): axum::extract::Path<String>) -> Response {
    resolve(&path, embedded)
}

pub fn build_web_ui_router() -> Router {
    Router::new()
        .route("/ui", get(index))
        .route("/ui/", get(index))
        .route("/ui/*path", get(asset))
        .layer(from_fn(loopback_host_guard))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake(path: &str) -> Option<Asset> {
        match path {
            "assets/app-abc.js" => Some(Asset {
                bytes: Cow::Borrowed(b"console.log(1)"),
                mime: "text/javascript".into(),
            }),
            "favicon.ico" => Some(Asset {
                bytes: Cow::Borrowed(b"ico"),
                mime: "image/x-icon".into(),
            }),
            "index.html" => Some(Asset {
                bytes: Cow::Borrowed(b"<html>spa</html>"),
                mime: "text/html".into(),
            }),
            _ => None,
        }
    }

    async fn body(r: Response) -> String {
        let b = axum::body::to_bytes(r.into_body(), usize::MAX)
            .await
            .unwrap();
        String::from_utf8(b.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn serves_asset_with_mime_and_immutable_cache() {
        let r = resolve("assets/app-abc.js", fake);
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()["content-type"], "text/javascript");
        assert_eq!(r.headers()["cache-control"], IMMUTABLE);
    }

    #[tokio::test]
    async fn spa_route_falls_back_to_index() {
        let r = resolve("providers/edit", fake);
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()["content-type"], "text/html; charset=utf-8");
        assert_eq!(r.headers()["cache-control"], "no-cache");
        assert_eq!(body(r).await, "<html>spa</html>");
    }

    #[tokio::test]
    async fn direct_index_html_is_no_cache() {
        let r = resolve("index.html", fake);
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()["cache-control"], "no-cache");
    }

    #[tokio::test]
    async fn unhashed_root_file_is_no_cache() {
        let r = resolve("favicon.ico", fake);
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()["cache-control"], "no-cache");
    }

    #[tokio::test]
    async fn missing_asset_is_404() {
        let r = resolve("assets/nope.js", fake);
        assert_eq!(r.status(), 404);
    }

    #[tokio::test]
    async fn placeholder_when_unbuilt() {
        let r = resolve("", |_| None);
        assert_eq!(r.status(), 200);
        assert!(
            r.headers()["content-type"]
                .to_str()
                .unwrap()
                .contains("text/html")
        );
        assert!(body(r).await.contains("mise run web:build"));
    }
}
