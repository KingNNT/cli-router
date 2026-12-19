use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use hub::adapters::import_sqlite::import_sqlite;
use hub::adapters::oauth::OAuthSessionStore;
use hub::adapters::oauth::muse::{MuseEndpoints, MuseSessionStore};
use hub::adapters::oauth::openai::OAuthSessionStore as OpenAiOAuthSessionStore;
use hub::adapters::pricing::{PricingSnapshot, PricingStore, run_pricing_sync};
use hub::adapters::providers::{LiveProvider, build_from_config};
use hub::adapters::quota::InMemoryQuota;
use hub::adapters::storage::AsyncRequestLog;
use hub::adapters::storage::pg::{
    self, config::PgConfigRepository, pricing::PgPricingStore, request_log::PgRequestLog,
};
use hub::adapters::storage::secrets::SecretBox;
use hub::application::ports::{
    ConfigRepository, Provider, QuotaPort, RequestLogPort, RequestLogReadPort, RequestLogWriter,
};
use hub::application::use_cases::{
    CompleteAnthropicOAuth, CompleteMuseLogin, CompleteOpenAiOAuth, GetConfig, GetCredentialKinds,
    GetQuotaStatus, GetRecentRequests, GetStatus, GetUsageSummary, HandleMessages, PatchConfig,
    StartAnthropicOAuth, StartMuseLogin, StartOpenAiOAuth, TestCredential, UpdateConfig,
};
use hub::frameworks::AdminState;
use hub::frameworks::listen::{resolve_listen_addr, running_in_container};
use shared::adapters::clock::SystemClock;
use shared::adapters::gateways::CompositePricingRepository;
use shared::adapters::gateways::http::LiteLlmPricingSource;
use shared::application::ports::{Clock, PricingRepository, PricingSource};
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(
    name = "llm-hub",
    about = "llm-hub server",
    long_about = "llm-hub server. Needs DATABASE_URL (Postgres) and LLM_HUB_MASTER_KEY \
                  (base64 of 32 bytes; generate with `openssl rand -base64 32`)."
)]
struct Args {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the server (the default).
    Serve,
    /// Copy a cli-router proxy.db (schema 18) and pricing.db into an empty
    /// database, then exit. The SQLite files are only read.
    ImportSqlite {
        /// The cli-router proxy.db to import.
        #[arg(long)]
        proxy_db: PathBuf,
        /// The cli-router pricing.db to import (optional: the server syncs
        /// pricing on its own).
        #[arg(long)]
        pricing_db: Option<PathBuf>,
    },
}

/// Print `msg` and exit 1: startup failures the operator must fix.
fn fail(msg: impl std::fmt::Display) -> ! {
    eprintln!("error: {msg}");
    std::process::exit(1)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,hub=debug")),
        )
        .init();

    // Env-driven listen address and container mode (read once, passed in).
    let cli_router_bind = std::env::var("CLI_ROUTER_BIND").ok();
    let cli_router_port = std::env::var("CLI_ROUTER_PORT").ok();
    let managed_by_container =
        running_in_container(std::env::var("CLI_ROUTER_CONTAINER").ok().as_deref());

    let secrets = Arc::new(SecretBox::from_env().unwrap_or_else(|e| fail(e)));
    let database_url = std::env::var("DATABASE_URL")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| fail("DATABASE_URL is not set (postgres://user:password@host/db)"));
    let pool = pg::connect(&database_url)
        .await
        .unwrap_or_else(|e| fail(format!("cannot connect to Postgres: {e}")));
    pg::migrate(&pool)
        .await
        .unwrap_or_else(|e| fail(format!("database migration failed: {e}")));

    if let Some(Command::ImportSqlite {
        proxy_db,
        pricing_db,
    }) = args.command
    {
        let summary = import_sqlite(&pool, secrets, &proxy_db, pricing_db.as_deref())
            .await
            .unwrap_or_else(|e| fail(e));
        println!("{summary}");
        return Ok(());
    }

    // The first admin comes from the environment while there are no users.
    let auth_repo = Arc::new(hub::adapters::storage::pg::auth::PgAuthRepository::new(
        pool.clone(),
    ));
    let env_value = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let admin_username = env_value("LLM_HUB_ADMIN_USERNAME");
    let admin_password = env_value("LLM_HUB_ADMIN_PASSWORD");
    let created = hub::application::auth::BootstrapAdmin::new(
        auth_repo.clone(),
        auth_repo.clone(),
        Arc::new(hub::adapters::auth::Argon2Hasher),
    )
    .run(admin_username.as_deref(), admin_password.as_deref())
    .await
    .unwrap_or_else(|e| fail(format!("cannot create the first admin: {e}")));
    if created {
        tracing::info!(
            username = admin_username.as_deref().unwrap_or_default(),
            "created admin user"
        );
    }

    // Config repository — the database is the single source of truth.
    let config_repo: Arc<dyn ConfigRepository> =
        Arc::new(PgConfigRepository::new(pool.clone(), secrets));
    let cfg = config_repo
        .load()
        .await
        .unwrap_or_else(|e| fail(format!("cannot load config: {e}")));
    tracing::info!(?cfg, "starting llm-hub (config from DB)");

    let request_store = Arc::new(PgRequestLog::new(pool.clone(), pg::configured_time_zone()));
    // Hot-path writes go through a bounded queue drained by a single background
    // task, so request handlers never wait on the database. Reads and the
    // stale-row sweeper use the store directly (off the request path). 16k is
    // generous headroom; a full queue drops log events rather than slowing
    // requests.
    let request_writer: Arc<dyn RequestLogWriter> = request_store.clone();
    let (async_log, log_drain) = AsyncRequestLog::spawn(request_writer.clone(), 16_384);
    let request_log: Arc<dyn RequestLogPort> = Arc::new(async_log);
    // Metrics see every request on its way into the log queue.
    let metrics = Arc::new(hub::adapters::metrics::Metrics::new());
    let request_log: Arc<dyn RequestLogPort> = Arc::new(
        hub::adapters::metrics::MetricsRequestLog::new(request_log, metrics.clone()),
    );
    let request_read: Arc<dyn RequestLogReadPort> = request_store;

    let clock: Arc<dyn Clock> = Arc::new(SystemClock);

    // Pricing: served from memory, refreshed from LiteLLM into Postgres.
    let pricing_store = Arc::new(PgPricingStore::new(pool.clone()));
    let pricing_snapshot = Arc::new(PricingSnapshot::new(
        pricing_store.load_all().await.unwrap_or_else(|e| {
            tracing::warn!(error = %e, "cannot load pricing — costs stay NULL until a sync");
            Vec::new()
        }),
    ));
    spawn_pricing_sync(pricing_store, pricing_snapshot.clone(), clock.clone());
    let pricing: Arc<dyn PricingRepository> = Arc::new(CompositePricingRepository::new(
        shared::domain::services::aliases::canonical_pricing(clock.today()),
        pricing_snapshot,
    ));

    let http = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(30))
        // More idle connections per host so bursts from multiple opencode
        // instances don't churn TCP connections.
        .pool_max_idle_per_host(200)
        // Keep connections alive for 5 minutes — long enough to survive
        // typical think-time gaps between LLM requests.
        .pool_idle_timeout(std::time::Duration::from_secs(300))
        .build()?;

    let port = cfg.port;

    // Build quota adapter from config, then seed from historical request log.
    let now_ms_u64 = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;

    let quota_configs = cfg
        .quota
        .iter()
        .map(|r| r.to_domain())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e: hub::config::ConfigError| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, e.to_string())
        })?;

    let quota = Arc::new(InMemoryQuota::new(quota_configs));

    let max_window_ms: u64 = cfg
        .quota
        .iter()
        .filter_map(|r| {
            hub::domain::quota::parse_window(&r.window)
                .ok()
                .map(|w| w.duration_ms())
        })
        .max()
        .unwrap_or(0);

    if max_window_ms > 0 {
        let cutoff_ms = (now_ms_u64 as i64).saturating_sub(max_window_ms as i64);
        let seed_rows = request_read
            .quota_seed(cutoff_ms)
            .await
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        quota.seed(seed_rows);
    }

    // Wire quota into the routing provider so pre-flight checks use leaf provider names.
    let quota_port: Arc<dyn QuotaPort> = quota.clone();
    let initial_router = build_from_config(&cfg, http.clone(), quota_port.clone())?;

    let live = Arc::new(LiveProvider::new(initial_router, quota_port.clone()));
    let provider: Arc<dyn Provider> = live.clone();

    let cfg_lock = Arc::new(RwLock::new(cfg));

    // Built after cfg_lock so the Anthropic adapter can read the live OAuth
    // token (refreshed in place by the background token_refresh task). The
    // registry rebuilds its adapter map when the provider set changes, so
    // providers added at runtime show up in the account tab without a restart.
    let account_usage_registry = Arc::new(
        hub::adapters::providers::builder::LiveAccountUsage::new(cfg_lock.clone()),
    );

    let access = Arc::new(hub::frameworks::access::Access::new(
        auth_repo.clone(),
        auth_repo.clone(),
        Arc::new(hub::adapters::auth::Argon2Hasher),
        Arc::new(hub::adapters::auth::RandomTokens),
        clock.clone(),
    ));

    let use_case = Arc::new(HandleMessages::new(
        provider,
        request_log,
        pricing.clone(),
        clock,
        quota_port.clone(),
    ));

    let oauth_sessions = Arc::new(OAuthSessionStore::new());
    let openai_oauth_sessions = Arc::new(OpenAiOAuthSessionStore::new());

    // Spawn background OAuth token refresh (checks every 60s, persists to DB).
    hub::adapters::providers::token_refresh::spawn(
        cfg_lock.clone(),
        config_repo.clone(),
        http.clone(),
        live.clone(),
    );

    // Spawn background stale-request sweeper.  Runs every 5 minutes and marks
    // any request still in "started" state after 10 minutes as "errored".
    {
        let sweeper_log = request_writer.clone();
        let sweeper_metrics = metrics.clone();
        tokio::spawn(async move {
            let interval = std::time::Duration::from_secs(5 * 60);
            let stale_threshold = std::time::Duration::from_secs(10 * 60);
            let mut tick = tokio::time::interval(interval);
            // First tick completes immediately — skip it so we don't sweep on startup.
            tick.tick().await;
            loop {
                tick.tick().await;
                let cutoff_ms = (std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as i64)
                    .saturating_sub(stale_threshold.as_millis() as i64);
                sweeper_metrics.prune(cutoff_ms);
                match sweeper_log.sweep_stale(cutoff_ms).await {
                    Ok(0) => {}
                    Ok(n) => {
                        tracing::info!(
                            n,
                            n,
                            cutoff_ms,
                            "sweeper: marked stale requests as errored"
                        );
                    }
                    Err(e) => {
                        tracing::error!(error = %e, "sweeper: failed to sweep stale requests");
                    }
                }
            }
        });
    }

    let usage_summary = Arc::new(GetUsageSummary::new(request_read.clone()));
    let quota_status = Arc::new(GetQuotaStatus::new(quota_port.clone()));

    let account_usage = Arc::new(hub::application::use_cases::admin::GetAccountUsage::new(
        account_usage_registry,
        request_read.clone(),
    ));

    let muse_sessions = Arc::new(MuseSessionStore::new());
    let admin = AdminState {
        get_status: Arc::new(GetStatus::new(
            request_read.clone(),
            now_epoch_ms(),
            cfg_lock.clone(),
            managed_by_container,
        )),
        get_config: Arc::new(GetConfig::new(cfg_lock.clone())),
        get_recent: Arc::new(GetRecentRequests::new(request_read)),
        update_config: Arc::new(
            UpdateConfig::new(
                cfg_lock.clone(),
                config_repo.clone(),
                live.clone(),
                http.clone(),
            )
            .container_managed(managed_by_container),
        ),
        get_credential_kinds: Arc::new(GetCredentialKinds::new()),
        patch_config: Arc::new(
            PatchConfig::new(
                cfg_lock.clone(),
                config_repo.clone(),
                live.clone(),
                http.clone(),
            )
            .container_managed(managed_by_container),
        ),
        test_credential: Arc::new(TestCredential::new(cfg_lock.clone(), http.clone())),
        start_oauth: Arc::new(StartAnthropicOAuth::new(oauth_sessions.clone())),
        complete_oauth: Arc::new(CompleteAnthropicOAuth::new(
            oauth_sessions,
            http.clone(),
            cfg_lock.clone(),
            config_repo.clone(),
            live.clone(),
        )),
        start_muse_login: Arc::new(StartMuseLogin::new(
            muse_sessions.clone(),
            MuseEndpoints::default(),
            http.clone(),
        )),
        complete_muse_login: Arc::new(CompleteMuseLogin::new(
            muse_sessions,
            MuseEndpoints::default(),
            http.clone(),
            cfg_lock.clone(),
            config_repo.clone(),
            live.clone(),
        )),
        start_openai_oauth: Arc::new(StartOpenAiOAuth::new(openai_oauth_sessions.clone())),
        complete_openai_oauth: Arc::new(CompleteOpenAiOAuth::new(
            openai_oauth_sessions,
            http,
            cfg_lock,
            config_repo,
            live,
        )),
        usage_summary,
        collected_usage: Arc::new(hub::application::use_cases::CollectedUsage::new(
            Arc::new(
                hub::adapters::storage::pg::collected_usage::PgCollectedUsage::new(
                    pool.clone(),
                    pg::configured_time_zone(),
                ),
            ),
            pricing.clone(),
        )),
        quota_status,
        account_usage,
        metrics,
        authenticator: access.service.clone(),
        access,
    };

    let addr = resolve_listen_addr(cli_router_bind.as_deref(), cli_router_port.as_deref(), port)?;
    tracing::info!(address = %addr, "proxy listening on {addr}");
    let served = hub::serve(addr, use_case, admin).await;
    // Requests finished during graceful shutdown queued their final log
    // events; write them before exiting (inside docker's 10 s stop grace).
    if !log_drain.shutdown(std::time::Duration::from_secs(5)).await {
        tracing::warn!("request-log queue not fully written before shutdown");
    }
    served?;
    Ok(())
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Sync pricing now when it was last synced before today (or never), then
/// every 24 hours. A failed sync is logged and keeps the current prices.
fn spawn_pricing_sync(
    store: Arc<PgPricingStore>,
    snapshot: Arc<PricingSnapshot>,
    clock: Arc<dyn Clock>,
) {
    let source: Arc<dyn PricingSource> = Arc::new(LiteLlmPricingSource::new(clock.clone()));
    tokio::spawn(async move {
        let stale = match store.last_sync().await {
            Ok(last) => last.is_none_or(|d| d < clock.today()),
            Err(e) => {
                tracing::warn!(error = %e, "cannot read pricing sync date");
                true
            }
        };
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(24 * 3600));
        if !stale {
            tick.tick().await; // first tick is immediate; skip it
        }
        loop {
            tick.tick().await;
            match run_pricing_sync(source.clone(), store.clone(), snapshot.clone()).await {
                Ok(n) => tracing::info!(rows = n, "pricing synced from LiteLLM"),
                Err(e) => tracing::warn!(error = %e, "pricing sync failed; keeping old prices"),
            }
        }
    });
}
