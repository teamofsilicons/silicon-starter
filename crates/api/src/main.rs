//! `serve` runs the server, `migrate` prepares the database, `move-data` copies the former data into it.
use silicon_starter_api::{db, move_data, run};

#[tokio::main]
async fn main() {
    let command = std::env::args().nth(1);
    let result = match command.as_deref() {
        // Without a word it serves, as the program always did.
        None | Some("serve") => {
            let bind = std::env::var("STARTER_BIND").unwrap_or_else(|_| "0.0.0.0:8080".into());
            run(&bind).await.map_err(|error| error.to_string())
        }
        Some("migrate") => migrate().await,
        Some("move-data") => move_data::run().await,
        Some(_) => Err("Use serve, migrate or move-data".into()),
    };
    if let Err(error) = result {
        eprintln!("starter stopped: {error}");
        std::process::exit(1);
    }
}
async fn migrate() -> Result<(), String> {
    db::migrate(&db::connect_from_env().await?).await
}
