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
        for (name, v) in [
            ("server_url", &cfg.server_url),
            ("api_key", &cfg.api_key),
            ("machine_name", &cfg.machine_name),
        ] {
            if v.trim().is_empty() {
                return Err(bad(path, format!("{name} is empty")));
            }
        }
        if !(cfg.server_url.starts_with("https://") || cfg.server_url.starts_with("http://")) {
            return Err(bad(path, "server_url must start with https:// or http://"));
        }
        Ok(Some(cfg))
    }

    /// Writes the file readable by the owner only (it holds the key).
    pub fn save(&self, path: &Path) -> Result<(), FrameworkError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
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
}
