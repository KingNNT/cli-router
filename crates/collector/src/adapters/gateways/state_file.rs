//! Watermarks in a small JSON file, written atomically (temp file + rename).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use shared::application::errors::ApplicationError;

use crate::application::dto::SourceKind;
use crate::application::ports::WatermarkStore;

/// `$XDG_STATE_HOME/llm-hub/collector-state.json`, else
/// `~/.local/state/llm-hub/collector-state.json`.
pub fn default_state_path() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
            PathBuf::from(home).join(".local").join("state")
        });
    base.join("llm-hub").join("collector-state.json")
}

pub struct FileWatermarks {
    path: PathBuf,
    marks: BTreeMap<String, i64>,
}

fn err(e: impl std::fmt::Display) -> ApplicationError {
    ApplicationError::Repository(e.to_string().into())
}

impl FileWatermarks {
    /// Loads `path`; a missing file means every source starts at 0.
    pub fn load(path: &Path) -> Result<Self, ApplicationError> {
        let marks = match std::fs::read_to_string(path) {
            Ok(s) => {
                serde_json::from_str(&s).map_err(|e| err(format!("{}: {e}", path.display())))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(err(format!("{}: {e}", path.display()))),
        };
        Ok(Self {
            path: path.to_path_buf(),
            marks,
        })
    }

    fn save(&self) -> Result<(), ApplicationError> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(err)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        let body = serde_json::to_string_pretty(&self.marks).map_err(err)?;
        std::fs::write(&tmp, body).map_err(err)?;
        std::fs::rename(&tmp, &self.path).map_err(err)
    }
}

impl WatermarkStore for FileWatermarks {
    fn get(&self, kind: SourceKind) -> i64 {
        self.marks.get(kind.as_str()).copied().unwrap_or(0)
    }

    fn set(&mut self, kind: SourceKind, ms: i64) -> Result<(), ApplicationError> {
        self.marks.insert(kind.as_str().to_string(), ms);
        self.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_survives_a_reload() {
        let dir = std::env::temp_dir().join(format!("collector-state-{}", std::process::id()));
        let path = dir.join("nested").join("state.json");
        let mut marks = FileWatermarks::load(&path).unwrap();
        assert_eq!(marks.get(SourceKind::Codex), 0);
        marks.set(SourceKind::Codex, 42).unwrap();
        marks.set(SourceKind::OpenCode, 7).unwrap();
        let again = FileWatermarks::load(&path).unwrap();
        assert_eq!(again.get(SourceKind::Codex), 42);
        assert_eq!(again.get(SourceKind::OpenCode), 7);
        assert_eq!(again.get(SourceKind::ClaudeCode), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_corrupt_state_file_is_an_error_not_a_reset() {
        let path = std::env::temp_dir().join(format!("collector-bad-{}.json", std::process::id()));
        std::fs::write(&path, "{not json").unwrap();
        assert!(FileWatermarks::load(&path).is_err());
        std::fs::remove_file(&path).unwrap();
    }
}
