#![cfg(feature = "pg-tests")]
//! `PgCollectedUsage` against a real Postgres (`mise run test:pg`): the same
//! contract the in-memory adapter passes.

use hub::adapters::storage::memory_collected_usage::contract;
use hub::adapters::storage::pg::collected_usage::PgCollectedUsage;
use hub::application::ports::CollectedUsagePort;
use sqlx::PgPool;

async fn repo(pool: &PgPool) -> PgCollectedUsage {
    for (id, name) in [(1_i64, "one"), (2, "two")] {
        sqlx::query("INSERT INTO users (id, username, password_hash) VALUES ($1, $2, 'x')")
            .bind(id)
            .bind(name)
            .execute(pool)
            .await
            .unwrap();
    }
    PgCollectedUsage::new(pool.clone(), "UTC".to_string())
}

#[sqlx::test(migrations = "./migrations")]
async fn ingesting_the_same_identity_twice_keeps_one_row(pool: PgPool) {
    contract::same_identity_twice_keeps_one_row(&repo(&pool).await).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn summary_groups_by_day_model_and_machine(pool: PgPool) {
    contract::summary_groups_by_day_model_and_machine(&repo(&pool).await).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn summary_falls_back_to_the_source_cost(pool: PgPool) {
    contract::summary_falls_back_to_the_source_cost(&repo(&pool).await).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn summary_scopes_to_one_user(pool: PgPool) {
    contract::summary_scopes_to_one_user(&repo(&pool).await).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn another_user_cannot_take_over_a_row(pool: PgPool) {
    contract::another_user_cannot_take_over_a_row(&repo(&pool).await).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_batch_repeating_an_identity_is_accepted(pool: PgPool) {
    let s = repo(&pool).await;
    let rows = [
        contract::row("dup", contract::DAY1, "opus", Some(1.0)),
        contract::row("dup", contract::DAY1, "opus", Some(3.0)),
    ];
    s.upsert(Some(1), &rows).await.unwrap();
    let sum = s.summarize(0, i64::MAX, None).await.unwrap();
    assert_eq!(sum.daily[0].messages, 1);
    assert!((sum.daily[0].cost_usd - 3.0).abs() < 1e-9);
}
