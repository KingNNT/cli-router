//! The server binary refuses to start without the secrets it needs.

use std::process::Command;

fn run_server(envs: &[(&str, &str)]) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_llm-hub"));
    cmd.env_remove("LLM_HUB_MASTER_KEY")
        .env_remove("DATABASE_URL")
        .env("CLI_ROUTER_PORT", "0");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().expect("run llm-hub")
}

#[test]
fn refuses_to_start_without_master_key() {
    let out = run_server(&[("DATABASE_URL", "postgres://invalid")]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("LLM_HUB_MASTER_KEY"), "stderr: {stderr}");
}

#[test]
fn refuses_to_start_without_database_url() {
    // 32 zero bytes, base64.
    let key = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
    let out = run_server(&[("LLM_HUB_MASTER_KEY", key)]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("DATABASE_URL"), "stderr: {stderr}");
}

/// The URL of the `#[sqlx::test]` database behind `pool`, built from the
/// `DATABASE_URL` the pg test run uses (same server and credentials).
#[cfg(feature = "pg-tests")]
fn test_db_url(pool: &sqlx::PgPool) -> String {
    let base = std::env::var("DATABASE_URL").expect("DATABASE_URL for pg tests");
    let db = pool.connect_options().get_database().unwrap().to_string();
    let (server, _) = base.rsplit_once('/').unwrap();
    format!("{server}/{db}")
}

#[cfg(feature = "pg-tests")]
#[sqlx::test(migrations = "./migrations")]
async fn refuses_to_start_with_no_users_and_no_admin_env(pool: sqlx::PgPool) {
    let url = test_db_url(&pool);
    let key = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
    let out = tokio::task::spawn_blocking(move || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_llm-hub"));
        cmd.env("LLM_HUB_MASTER_KEY", key)
            .env("DATABASE_URL", url)
            .env_remove("LLM_HUB_ADMIN_USERNAME")
            .env_remove("LLM_HUB_ADMIN_PASSWORD")
            .env("CLI_ROUTER_PORT", "0");
        cmd.output().expect("run llm-hub")
    })
    .await
    .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("LLM_HUB_ADMIN_USERNAME"),
        "stderr: {stderr}"
    );
}
