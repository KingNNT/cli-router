//! Postgres storage: connection pool and schema migrations.

pub mod config;
pub mod pricing;
pub mod request_log;

use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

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
