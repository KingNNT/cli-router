//! The signed-in session the TUI keeps between runs, in
//! `~/.config/llm-hub/tui.toml` (mode 0600).

use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedSession {
    pub server_url: String,
    pub token: String,
}

pub fn path() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join(".config").join("llm-hub").join("tui.toml")
}

pub fn load(path: &Path) -> Option<SavedSession> {
    let text = std::fs::read_to_string(path).ok()?;
    let (mut server_url, mut token) = (None, None);
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = unquote(value.trim())?;
        match key.trim() {
            "server_url" => server_url = Some(value),
            "token" => token = Some(value),
            _ => {}
        }
    }
    Some(SavedSession {
        server_url: server_url.filter(|v| !v.is_empty())?,
        token: token.filter(|v| !v.is_empty())?,
    })
}

pub fn save(path: &Path, s: &SavedSession) -> io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        create_private_dir(dir)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    // An existing file keeps its mode on open; tighten it either way.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    write!(
        file,
        "server_url = {}\ntoken = {}\n",
        quote(&s.server_url),
        quote(&s.token)
    )
}

fn create_private_dir(dir: &Path) -> io::Result<()> {
    if dir.exists() {
        return Ok(());
    }
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

fn quote(v: &str) -> String {
    format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
}

fn unquote(v: &str) -> Option<String> {
    let inner = v.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push(chars.next()?),
            '"' => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

pub fn clear(path: &Path) {
    let _ = std::fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir()
            .join(format!("llm-hub-tui-{}-{nanos}-{name}", std::process::id()))
            .join("tui.toml")
    }

    #[test]
    fn save_then_load_round_trips() {
        let p = temp_path("round");
        let s = SavedSession {
            server_url: "https://hub.example.com".into(),
            token: "abc\"def\\ghi".into(),
        };
        save(&p, &s).unwrap();
        assert_eq!(load(&p), Some(s));
        clear(&p);
        assert_eq!(load(&p), None);
    }

    #[cfg(unix)]
    #[test]
    fn saved_file_is_0600() {
        use std::os::unix::fs::PermissionsExt;
        let p = temp_path("mode");
        save(
            &p,
            &SavedSession {
                server_url: "http://127.0.0.1:8787".into(),
                token: "t".into(),
            },
        )
        .unwrap();
        let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dir = std::fs::metadata(p.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir, 0o700);
    }

    #[test]
    fn load_ignores_garbage() {
        let p = temp_path("garbage");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "not = toml at all\n\u{0}\u{1}").unwrap();
        assert_eq!(load(&p), None);
        std::fs::write(&p, "server_url = \"http://x\"\n").unwrap();
        assert_eq!(load(&p), None, "a file without a token is no session");
    }
}
