//! Postgres storage: connection pool and schema migrations.

pub mod auth;
pub mod collected_usage;
pub mod config;
pub mod pricing;
pub mod request_log;

use std::borrow::Cow;

use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

/// Postgres `text` cannot hold NUL. Text from outside (upstream error bodies,
/// a client's model name, old SQLite rows) gets each NUL replaced by U+FFFD
/// so the row is still written.
pub fn pg_text(s: &str) -> Cow<'_, str> {
    if s.contains('\0') {
        Cow::Owned(s.replace('\0', "\u{FFFD}"))
    } else {
        Cow::Borrowed(s)
    }
}

/// [`pg_text`] for an optional value.
pub fn pg_text_opt(s: Option<&str>) -> Option<Cow<'_, str>> {
    s.map(pg_text)
}

/// IANA zone used for day bucketing in SQL: the `TZ` environment variable,
/// or `UTC` when it is unset or empty.
pub fn configured_time_zone() -> String {
    std::env::var("TZ")
        .ok()
        .filter(|tz| !tz.trim().is_empty())
        .unwrap_or_else(|| "UTC".to_string())
}

/// Open the pool. Every connection runs in [`configured_time_zone`].
pub async fn connect(url: &str) -> Result<PgPool, sqlx::Error> {
    let tz = configured_time_zone();
    PgPoolOptions::new()
        .max_connections(10)
        .after_connect(move |conn, _meta| {
            let tz = tz.clone();
            Box::pin(async move {
                sqlx::query("SELECT set_config('TimeZone', $1, false)")
                    .bind(tz)
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect(url)
        .await
}

/// Apply every pending migration in `crates/hub/migrations/`.
pub async fn migrate(pool: &PgPool) -> Result<(), sqlx::migrate::MigrateError> {
    sqlx::migrate!("./migrations").run(pool).await
}
