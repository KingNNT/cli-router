//! Storage adapters (Postgres; SQLite until the switch-over).

pub mod async_request_log;
pub mod config_columns;
pub mod db_config;
pub mod legacy_migration;
pub mod memory;
pub mod pg;
pub mod schema;
pub mod secrets;
pub mod sqlite_request_log;

pub use async_request_log::AsyncRequestLog;
pub use db_config::DbConfigRepository;
pub use schema::{ensure_current, ensure_version};
pub use sqlite_request_log::SqliteRequestLogRepository;
