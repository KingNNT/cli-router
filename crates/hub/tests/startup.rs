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
