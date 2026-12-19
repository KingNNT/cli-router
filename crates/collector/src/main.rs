use std::sync::{Arc, Mutex};

use collector::adapters::gateways::claudecode::{ClaudeCodeUsageRepository, default_projects_root};
use collector::adapters::gateways::codex::{CodexUsageRepository, default_sessions_root};
use collector::adapters::gateways::http::LiteLlmPricingSource;
use collector::adapters::gateways::sqlite::SqliteUsageRepository;
use collector::adapters::gateways::{DataSource, DataSourceCell, DispatchingUsageRepository};
use collector::application::ports::{PricingSource, UsageRepository};
use collector::application::use_cases::{GetDashboard, GetPricing, SyncPricing};
use collector::errors::FrameworkError;
use collector::tui::controllers::TuiController;
use collector::tui::{self, AppState};
use shared::adapters::clock::SystemClock;
use shared::adapters::gateways::sqlite::connection::default_db_path;
use shared::adapters::gateways::sqlite::{
    SqlitePricingRepository, default_pricing_db_path, open_readonly, open_writable,
};
use shared::application::ports::{Clock, PricingRepository};

fn main() {
    if let Err(e) = run() {
        eprintln!("Error: {}", e);
        std::process::exit(1);
    }
}

fn run() -> Result<(), FrameworkError> {
    let usage_conn =
        open_readonly(&default_db_path()).map_err(|e| FrameworkError::Terminal(e.to_string()))?;
    let usage_conn = Arc::new(Mutex::new(usage_conn));
    let opencode_repo: Arc<dyn UsageRepository> = Arc::new(SqliteUsageRepository::new(usage_conn));

    let claudecode_repo: Arc<dyn UsageRepository> =
        Arc::new(ClaudeCodeUsageRepository::new(default_projects_root()));

    let codex_repo: Arc<dyn UsageRepository> =
        Arc::new(CodexUsageRepository::new(default_sessions_root()));

    let data_source = DataSourceCell::new(DataSource::OpenCode);
    let usage_repo: Arc<dyn UsageRepository> = Arc::new(DispatchingUsageRepository::new(
        opencode_repo,
        claudecode_repo,
        codex_repo,
        data_source.clone(),
    ));

    let clock: Arc<dyn Clock> = Arc::new(SystemClock);

    let pricing_conn = open_writable(&default_pricing_db_path())
        .map_err(|e| FrameworkError::Terminal(e.to_string()))?;
    let pricing_conn = Arc::new(Mutex::new(pricing_conn));
    let sqlite_pricing: Arc<dyn PricingRepository> = Arc::new(
        SqlitePricingRepository::new(pricing_conn)
            .map_err(|e| FrameworkError::Terminal(e.to_string()))?,
    );
    let const_pricing = shared::domain::services::aliases::canonical_pricing(clock.today());
    let pricing_repo: Arc<dyn PricingRepository> = Arc::new(
        shared::adapters::gateways::CompositePricingRepository::new(const_pricing, sqlite_pricing),
    );
    let pricing_source: Arc<dyn PricingSource> = Arc::new(LiteLlmPricingSource::new(clock.clone()));

    let get_dashboard = Arc::new(GetDashboard::new(
        usage_repo.clone(),
        pricing_repo.clone(),
        clock.clone(),
    ));
    let get_pricing = Arc::new(GetPricing::new(pricing_repo.clone()));
    let controller_clock = clock.clone();
    let sync_pricing = Arc::new(SyncPricing::new(pricing_source, pricing_repo, clock));

    let controller = TuiController::new(get_dashboard, get_pricing, sync_pricing, controller_clock);
    let mut state = AppState::with_data_source(data_source);

    let mut terminal = tui::enter()?;
    let result = tui::run(&mut terminal, &controller, &mut state);
    let _ = tui::restore(&mut terminal);
    result
}
