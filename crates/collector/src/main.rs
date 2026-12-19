//! llm-hub-collector: one run sends new OpenCode, Claude Code and Codex usage
//! to the hub, then exits. Run it by hand or from a scheduler.

use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;
use std::sync::Arc;

use collector::adapters::gateways::claudecode::{ClaudeCodeUsageSource, default_projects_root};
use collector::adapters::gateways::codex::{CodexUsageSource, default_sessions_root};
use collector::adapters::gateways::http::HttpIngestClient;
use collector::adapters::gateways::sqlite::OpenCodeUsageSource;
use collector::adapters::gateways::state_file::{FileWatermarks, default_state_path};
use collector::application::ports::UsageSource;
use collector::application::use_cases::SyncUsage;
use collector::config::{Config, default_config_path};
use collector::errors::FrameworkError;
use shared::adapters::gateways::sqlite::connection::default_db_path;

fn main() {
    match run() {
        Ok(true) => {}
        Ok(false) => std::process::exit(1),
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::exit(1);
        }
    }
}

/// `Ok(false)` when a source failed.
fn run() -> Result<bool, FrameworkError> {
    let path = default_config_path();
    let cfg = match Config::load(&path)? {
        Some(cfg) => cfg,
        None if std::io::stdin().is_terminal() => {
            let cfg = ask(&path)?;
            cfg.save(&path)?;
            println!("Saved {}", path.display());
            cfg
        }
        None => {
            return Err(FrameworkError::Config(format!(
                "{} does not exist; run llm-hub-collector once in a terminal, or write it:\n\n\
                 server_url = \"https://hub.example.com\"\n\
                 api_key = \"sk-hub-...\"   # a key with usage.ingest\n\
                 machine_name = \"laptop\"",
                path.display()
            )));
        }
    };

    let sources: Vec<Arc<dyn UsageSource>> = vec![
        Arc::new(OpenCodeUsageSource::new(
            cfg.opencode_db.clone().unwrap_or_else(default_db_path),
        )),
        Arc::new(ClaudeCodeUsageSource::new(
            cfg.claude_projects
                .clone()
                .unwrap_or_else(default_projects_root),
        )),
        Arc::new(CodexUsageSource::new(
            cfg.codex_sessions
                .clone()
                .unwrap_or_else(default_sessions_root),
        )),
    ];
    let mut marks = FileWatermarks::load(&default_state_path())?;
    let sync = SyncUsage::new(
        Arc::new(HttpIngestClient::new(&cfg.server_url, &cfg.api_key)),
        cfg.machine_name.clone(),
    );

    let mut ok = true;
    for r in sync.run(&sources, &mut marks) {
        match r.error {
            None => println!("{:<12} {} rows sent", r.kind.as_str(), r.sent),
            Some(e) => {
                ok = false;
                println!(
                    "{:<12} {} rows sent, then stopped: {e}",
                    r.kind.as_str(),
                    r.sent
                );
            }
        }
    }
    Ok(ok)
}

fn prompt(label: &str, default: Option<&str>) -> Result<String, FrameworkError> {
    let mut out = std::io::stdout();
    match default {
        Some(d) => write!(out, "{label} [{d}]: ")?,
        None => write!(out, "{label}: ")?,
    }
    out.flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    let v = line.trim();
    Ok(match (v.is_empty(), default) {
        (true, Some(d)) => d.to_string(),
        _ => v.to_string(),
    })
}

fn hostname() -> Option<String> {
    let out = std::process::Command::new("hostname").output().ok()?;
    let name = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!name.is_empty()).then_some(name)
}

/// First run in a terminal: asks for the three settings.
fn ask(path: &Path) -> Result<Config, FrameworkError> {
    println!(
        "No collector config at {}. Let's create it.",
        path.display()
    );
    println!("Create a key with only the usage.ingest permission in the hub's web UI (Keys).");
    let server_url = prompt("Hub URL (https://…)", None)?;
    let api_key = prompt("Virtual key (sk-hub-…)", None)?;
    let machine_name = prompt("Machine name", hostname().as_deref())?;
    let cfg = Config {
        server_url,
        api_key,
        machine_name,
        opencode_db: None,
        claude_projects: None,
        codex_sessions: None,
    };
    // Validate through the same rules as a loaded file.
    let probe = std::env::temp_dir().join(format!("collector-probe-{}.toml", std::process::id()));
    cfg.save(&probe)?;
    let checked = Config::load(&probe);
    let _ = std::fs::remove_file(&probe);
    checked?;
    Ok(cfg)
}
