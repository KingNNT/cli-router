//! `~/.config/llm-hub/collector.toml`: where to send usage and as whom.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::errors::FrameworkError;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// The hub, e.g. `https://hub.example.com`.
    pub server_url: String,
    /// A virtual key (`sk-hub-…`) holding `usage.ingest`.
    pub api_key: String,
    /// Names this machine on the hub.
    pub machine_name: String,
    /// Overrides `~/.local/share/opencode/opencode.db`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opencode_db: Option<PathBuf>,
    /// Overrides `~/.claude/projects`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_projects: Option<PathBuf>,
    /// Overrides `~/.codex/sessions`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_sessions: Option<PathBuf>,
}

/// `$XDG_CONFIG_HOME/llm-hub/collector.toml`, else
/// `~/.config/llm-hub/collector.toml`.
pub fn default_config_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
            PathBuf::from(home).join(".config")
        });
    base.join("llm-hub").join("collector.toml")
}

fn bad(path: &Path, e: impl std::fmt::Display) -> FrameworkError {
    FrameworkError::Config(format!("{}: {e}", path.display()))
}

impl Config {
    /// `Ok(None)` when the file does not exist.
    pub fn load(path: &Path) -> Result<Option<Config>, FrameworkError> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(bad(path, e)),
        };
        let cfg: Config = toml::from_str(&text).map_err(|e| bad(path, e))?;
        cfg.validate().map_err(|e| bad(path, e))?;
        Ok(Some(cfg))
    }

    /// The rules a loaded file must meet, checked in memory.
    pub fn validate(&self) -> Result<(), FrameworkError> {
        for (name, v) in [
            ("server_url", &self.server_url),
            ("api_key", &self.api_key),
            ("machine_name", &self.machine_name),
        ] {
            if v.trim().is_empty() {
                return Err(FrameworkError::Config(format!("{name} is empty")));
            }
        }
        if !(self.server_url.starts_with("https://") || self.server_url.starts_with("http://")) {
            return Err(FrameworkError::Config(
                "server_url must start with https:// or http://".into(),
            ));
        }
        Ok(())
    }

    /// Set when the key would cross the network in cleartext: `http://` to a
    /// host other than this machine.
    pub fn url_warning(&self) -> Option<String> {
        let rest = self.server_url.strip_prefix("http://")?;
        let host = rest.split(['/', '?']).next().unwrap_or("");
        let host = match host.strip_prefix('[') {
            Some(v6) => v6.split(']').next().unwrap_or(""),
            None => host.rsplit_once(':').map_or(host, |(h, _)| h),
        };
        let local = matches!(host, "localhost" | "::1") || host.starts_with("127.");
        (!local).then(|| {
            format!("server_url uses http:// to {host}: the key travels unencrypted; use https://")
        })
    }

    /// Writes the file readable by the owner only (it holds the key).
    pub fn save(&self, path: &Path) -> Result<(), FrameworkError> {
        if let Some(dir) = path.parent()
            && !dir.exists()
        {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(dir)?;
        }
        let text = toml::to_string(self).map_err(|e| bad(path, e))?;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        use std::io::Write;
        opts.open(path)?.write_all(text.as_bytes())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }
}

/// Set when users other than the owner can read the file (it holds the key).
pub fn file_warning(path: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path).ok()?.permissions().mode();
        if mode & 0o077 != 0 {
            return Some(format!(
                "{} is readable by other users and holds the key; run chmod 600 on it",
                path.display()
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("collector-cfg-{}-{name}", std::process::id()))
    }

    fn sample() -> Config {
        Config {
            server_url: "https://hub.example.com".into(),
            api_key: "sk-hub-abc".into(),
            machine_name: "laptop".into(),
            opencode_db: None,
            claude_projects: Some("/data/claude".into()),
            codex_sessions: None,
        }
    }

    #[test]
    fn missing_config_is_none() {
        assert_eq!(Config::load(&tmp("missing.toml")).unwrap(), None);
    }

    #[test]
    fn config_round_trips_and_is_private() {
        let dir = tmp("dir");
        let path = dir.join("collector.toml");
        sample().save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), Some(sample()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_empty_key_or_a_bad_url_is_refused() {
        let path = tmp("bad.toml");
        std::fs::write(
            &path,
            "server_url = \"https://h\"\napi_key = \"\"\nmachine_name = \"m\"\n",
        )
        .unwrap();
        assert!(
            Config::load(&path)
                .unwrap_err()
                .to_string()
                .contains("api_key")
        );
        std::fs::write(
            &path,
            "server_url = \"h\"\napi_key = \"k\"\nmachine_name = \"m\"\n",
        )
        .unwrap();
        assert!(
            Config::load(&path)
                .unwrap_err()
                .to_string()
                .contains("server_url")
        );
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn validate_checks_without_touching_disk() {
        let mut cfg = sample();
        assert!(cfg.validate().is_ok());
        cfg.api_key = " ".into();
        assert!(cfg.validate().unwrap_err().to_string().contains("api_key"));
    }

    #[test]
    fn warns_about_a_cleartext_remote_url_only() {
        let mut cfg = sample();
        cfg.server_url = "http://hub.example.com".into();
        assert!(cfg.url_warning().unwrap().contains("http://"));
        cfg.server_url = "http://127.0.0.1:8788".into();
        assert_eq!(cfg.url_warning(), None);
        cfg.server_url = "http://localhost:8787".into();
        assert_eq!(cfg.url_warning(), None);
        cfg.server_url = "https://hub.example.com".into();
        assert_eq!(cfg.url_warning(), None);
    }

    #[cfg(unix)]
    #[test]
    fn warns_when_others_can_read_the_file() {
        use std::os::unix::fs::PermissionsExt;
        let path = tmp("open.toml");
        sample().save(&path).unwrap();
        assert_eq!(file_warning(&path), None);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(file_warning(&path).unwrap().contains("chmod 600"));
        std::fs::remove_file(&path).unwrap();
    }
}
