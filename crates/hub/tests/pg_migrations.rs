#![cfg(feature = "pg-tests")]

#[sqlx::test(migrations = "./migrations")]
async fn migrations_create_every_table(pool: sqlx::PgPool) {
    let tables: Vec<String> = sqlx::query_scalar(
        "select table_name::text from information_schema.tables \
         where table_schema = 'public' order by 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    for t in [
        "credentials",
        "models",
        "pricing",
        "quota_rules",
        "requests",
        "settings",
    ] {
        assert!(tables.iter().any(|x| x == t), "missing {t}: {tables:?}");
    }
}
