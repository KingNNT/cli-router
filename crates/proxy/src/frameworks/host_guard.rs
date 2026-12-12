//! DNS-rebinding guard: only loopback `Host` headers may reach guarded routes.

use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

/// True when the hostname part of a `Host` header value is `127.0.0.1`,
/// `localhost` or `[::1]` (any port, case-insensitive).
pub fn is_loopback_host(host: &str) -> bool {
    let name = if let Some(rest) = host.strip_prefix('[') {
        match rest.split_once(']') {
            Some((inner, tail)) if tail.is_empty() || is_port(tail.strip_prefix(':')) => {
                return inner == "::1";
            }
            _ => return false,
        }
    } else {
        match host.split_once(':') {
            Some((name, port)) if is_port(Some(port)) => name,
            Some(_) => return false,
            None => host,
        }
    };
    name.eq_ignore_ascii_case("localhost") || name == "127.0.0.1"
}

fn is_port(p: Option<&str>) -> bool {
    matches!(p, Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

pub async fn loopback_host_guard(req: Request, next: Next) -> Response {
    let mut hosts = req.headers().get_all(header::HOST).iter();
    let host_ok = match (hosts.next(), hosts.next()) {
        (Some(h), None) => h.to_str().is_ok_and(is_loopback_host),
        _ => false,
    };
    let authority_ok = req
        .uri()
        .authority()
        .is_none_or(|a| is_loopback_host(a.as_str()));
    if host_ok && authority_ok {
        next.run(req).await
    } else {
        (StatusCode::FORBIDDEN, "forbidden host").into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::is_loopback_host;

    #[test]
    fn accepts_loopback() {
        for h in [
            "127.0.0.1",
            "127.0.0.1:8787",
            "localhost",
            "localhost:9000",
            "[::1]",
            "[::1]:8787",
            "LOCALHOST:8787",
        ] {
            assert!(is_loopback_host(h), "{h}");
        }
    }

    #[test]
    fn rejects_others() {
        for h in [
            "127.0.0.1.evil.com",
            "localhost.evil.com",
            "evil.com",
            "example.com:8787",
            "",
            "[::2]:8787",
            "::1",
            "localhost:",
            "[::1]x",
        ] {
            assert!(!is_loopback_host(h), "{h}");
        }
    }
}
