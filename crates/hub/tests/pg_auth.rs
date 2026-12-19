#![cfg(feature = "pg-tests")]

use hub::adapters::storage::memory_auth::contract::repo_contract;
use hub::adapters::storage::pg::auth::PgAuthRepository;

#[sqlx::test(migrations = "./migrations")]
async fn pg_repository_meets_the_contract(pool: sqlx::PgPool) {
    let repo = PgAuthRepository::new(pool);
    repo_contract(&repo, &repo).await;
}
