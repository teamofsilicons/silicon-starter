//! `serve` runs the server, `migrate` prepares the database, `move-data` copies the former data into it.
use silicon_starter_api::{db, move_data, run, start_log};

const THREADS_SETTING: &str = "STARTER_THREADS";

fn main() {
    start_log();
    let result = threads().and_then(|threads| {
        // Without a number, there would be one thread per core of the whole machine.
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(threads)
            .max_blocking_threads(16)
            .enable_all()
            .build()
            .map_err(|_| "Cannot start any threads".to_owned())
            .map(|runtime| (runtime.block_on(command()), runtime))
    });
    // Leaving at once: a request that was cut off may still hold a thread.
    std::process::exit(match result {
        Ok((Ok(()), _)) => 0,
        Ok((Err(error), _)) | Err(error) => {
            tracing::error!(error, "failed");
            1
        }
    });
}
fn threads() -> Result<usize, String> {
    match std::env::var(THREADS_SETTING) {
        Ok(value) => value
            .parse()
            .ok()
            .filter(|n| (1..=64).contains(n))
            .ok_or_else(|| format!("{THREADS_SETTING} must be a number from 1 to 64")),
        Err(_) => Ok(2),
    }
}
async fn command() -> Result<(), String> {
    match std::env::args().nth(1).as_deref() {
        // Without a word it serves, as the program always did.
        None | Some("serve") => {
            let bind = std::env::var("STARTER_BIND").unwrap_or_else(|_| "0.0.0.0:8080".into());
            run(&bind).await
        }
        Some("migrate") => db::migrate(&db::connect_from_env().await?).await,
        Some("move-data") => move_data::run().await,
        Some(_) => Err("Use serve, migrate or move-data".into()),
    }
}
