//! Snapshot test: the checked-in `apps/web/openapi.json` must match the
//! spec built by `build_openapi_spec()`, so TS types never drift from the DTOs.

use std::path::PathBuf;

use proxy::frameworks::openapi::build_openapi_spec;

fn snapshot_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/web/openapi.json")
}

#[test]
fn openapi_snapshot_matches() {
    let mut actual =
        serde_json::to_string_pretty(&build_openapi_spec()).expect("serialize openapi spec");
    actual.push('\n');
    let path = snapshot_path();

    if std::env::var("UPDATE_OPENAPI_SNAPSHOT").as_deref() == Ok("1") {
        std::fs::write(&path, &actual).expect("write openapi snapshot");
        return;
    }

    let expected = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        expected == actual,
        "apps/web/openapi.json is out of date with build_openapi_spec(). \
         Run `UPDATE_OPENAPI_SNAPSHOT=1 cargo test -p proxy --test openapi_snapshot`, \
         then `bun run gen:api` in apps/web, and commit both files."
    );
}
