//! Env-driven listen address resolution and container-mode detection.
//!
//! Pure helpers in the frameworks ring: `main.rs` (the composition root) is
//! the only place that reads the environment and passes the raw values in.

use std::net::SocketAddr;

use thiserror::Error;

/// Failure to turn env-driven bind/port settings into a listen address.
#[derive(Debug, Error)]
pub enum ListenError {
    #[error("invalid bind address: {0}")]
    InvalidBind(String),
    #[error("invalid port: {0}")]
    InvalidPort(String),
}

/// Resolve the address the proxy should listen on.
///
/// - `bind` defaults to `127.0.0.1` when absent or empty.
/// - `port` overrides `db_port` when present and non-empty.
pub fn resolve_listen_addr(
    bind: Option<&str>,
    port: Option<&str>,
    db_port: u16,
) -> Result<SocketAddr, ListenError> {
    let bind = bind.filter(|s| !s.is_empty()).unwrap_or("127.0.0.1");
    let port = match port.filter(|s| !s.is_empty()) {
        Some(p) => p
            .parse::<u16>()
            .map_err(|_| ListenError::InvalidPort(p.to_string()))?,
        None => db_port,
    };
    format!("{bind}:{port}")
        .parse()
        .map_err(|_| ListenError::InvalidBind(bind.to_string()))
}

/// `CLI_ROUTER_CONTAINER` is true only for the literal value `"1"`.
pub fn running_in_container(flag: Option<&str>) -> bool {
    flag == Some("1")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_loopback_and_db_port() {
        let addr = resolve_listen_addr(None, None, 8787).unwrap();
        assert_eq!(addr, "127.0.0.1:8787".parse().unwrap());
    }

    #[test]
    fn bind_and_port_env_override() {
        let addr = resolve_listen_addr(Some("0.0.0.0"), Some("8787"), 8788).unwrap();
        assert_eq!(addr, "0.0.0.0:8787".parse().unwrap());
    }

    #[test]
    fn empty_values_fall_back() {
        let addr = resolve_listen_addr(Some(""), Some(""), 9000).unwrap();
        assert_eq!(addr, "127.0.0.1:9000".parse().unwrap());
    }

    #[test]
    fn rejects_bad_bind() {
        assert!(matches!(
            resolve_listen_addr(Some("not-an-ip"), None, 8787),
            Err(ListenError::InvalidBind(_))
        ));
    }

    #[test]
    fn rejects_bad_port() {
        assert!(matches!(
            resolve_listen_addr(None, Some("99999"), 8787),
            Err(ListenError::InvalidPort(_))
        ));
        assert!(matches!(
            resolve_listen_addr(None, Some("abc"), 8787),
            Err(ListenError::InvalidPort(_))
        ));
    }

    #[test]
    fn container_flag() {
        assert!(running_in_container(Some("1")));
        assert!(!running_in_container(None));
        assert!(!running_in_container(Some("0")));
        assert!(!running_in_container(Some("true")));
    }
}
