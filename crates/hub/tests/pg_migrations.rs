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

#[sqlx::test(migrations = "./migrations")]
async fn auth_seed_has_catalogue_and_admin_role(pool: sqlx::PgPool) {
    let permissions: i64 = sqlx::query_scalar("SELECT count(*) FROM permissions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(permissions, 11);
    let admin: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM role_has_permissions rp
         JOIN roles r ON r.id = rp.role_id WHERE r.name = 'admin'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(admin, 11);
}
