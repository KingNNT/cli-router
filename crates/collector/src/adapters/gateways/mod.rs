pub mod claudecode;
pub mod codex;
pub mod http;
pub mod sqlite;
pub mod state_file;
/// Last-modified time in epoch ms, or `i64::MAX` when unknown (so the file
/// is read). A file not modified since `since_ms` holds no newer rows.
pub(crate) fn modified_ms(path: &std::path::Path) -> i64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(i64::MAX)
}
