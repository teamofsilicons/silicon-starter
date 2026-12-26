//! The Postgres database that every copy of the server shares.
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use std::{str::FromStr, time::Duration};

pub const URL_SETTING: &str = "STARTER_DATABASE_URL";
pub const CONNECTIONS_SETTING: &str = "STARTER_DATABASE_CONNECTIONS";
/// Set it for tests that need a real database; deploy/pods/README.md shows how.
#[cfg(test)]
pub const TEST_URL_SETTING: &str = "STARTER_TEST_DATABASE_URL";

/// Changes to the tables, run once before an update by the `migrate` command.
pub static MIGRATIONS: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

pub async fn connect_from_env() -> Result<PgPool, String> {
    let url = std::env::var(URL_SETTING)
        .or_else(|_| std::env::var("DATABASE_URL"))
        .map_err(|_| format!("Set {URL_SETTING} to the address of the Postgres database"))?;
    let connections = match std::env::var(CONNECTIONS_SETTING) {
        Ok(value) => value
            .parse()
            .ok()
            .filter(|n| (1..=100).contains(n))
            .ok_or_else(|| format!("{CONNECTIONS_SETTING} must be a number from 1 to 100"))?,
        Err(_) => 5,
    };
    connect(&url, connections).await
}
/// Errors never repeat the address: it holds the password.
pub async fn connect(url: &str, connections: u32) -> Result<PgPool, String> {
    let options = PgConnectOptions::from_str(url)
        .map_err(|_| "The database address is not valid")?
        .application_name("starter");
    PgPoolOptions::new()
        .max_connections(connections)
        .acquire_timeout(Duration::from_secs(10))
        .connect_with(options)
        .await
        .map_err(|_| "The database does not answer".into())
}
pub async fn migrate(pool: &PgPool) -> Result<(), String> {
    MIGRATIONS
        .run(pool)
        .await
        .map_err(|error| format!("The database change failed: {error}"))
}

/// An empty database of its own for one test, with all tables.
#[cfg(test)]
pub async fn test_pool() -> PgPool {
    let url = std::env::var(TEST_URL_SETTING)
        .unwrap_or_else(|_| panic!("{TEST_URL_SETTING} must name a Postgres for tests"));
    let admin = connect(&url, 1).await.unwrap();
    let name = format!("starter_test_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&admin)
        .await
        .unwrap();
    let options = PgConnectOptions::from_str(&url).unwrap().database(&name);
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await
        .unwrap();
    migrate(&pool).await.unwrap();
    pool
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn the_tables_can_be_made_twice() {
        let pool = super::test_pool().await;
        super::migrate(&pool).await.unwrap();
        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM data_move")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(rows, 1);
    }
}
