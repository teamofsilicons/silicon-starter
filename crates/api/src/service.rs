//! How one copy of the server starts, tells how it is, and stops without losing a request.
use crate::{AppState, app_id, auth, db, endpoints, objects::Objects, router, seal::Sealer};
use axum::{
    Json,
    extract::{MatchedPath, Request, State},
    http::StatusCode,
    middleware::Next,
    response::Response,
};
use serde_json::json;
use std::{
    collections::HashMap,
    future::Future,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::net::TcpListener;

/// After the signal, the load balancer needs a moment to send its requests to other copies.
const NOTICE: Duration = Duration::from_secs(3);
/// The program ends within 25 seconds of the signal, also when a request hangs.
const LAST_MOMENT: Duration = Duration::from_secs(24);

pub(crate) struct HealthMetrics {
    started: Instant,
    requests_total: AtomicU64,
    requests_by_endpoint: Mutex<HashMap<String, u64>>,
}

impl HealthMetrics {
    pub(crate) fn new() -> Self {
        Self {
            started: Instant::now(),
            requests_total: AtomicU64::new(0),
            requests_by_endpoint: Mutex::new(HashMap::new()),
        }
    }
    pub(crate) fn record(&self, endpoint: &str) {
        self.requests_total.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut counts) = self.requests_by_endpoint.lock() {
            *counts.entry(endpoint.to_owned()).or_default() += 1;
        }
    }
    pub(crate) fn snapshot(&self) -> serde_json::Value {
        let memory_used = proc_kb("VmRSS");
        let memory_total = proc_kb_from("/proc/meminfo", "MemTotal");
        let (storage_used, storage_total) = std::process::Command::new("df")
            .args(["-Pk", "."])
            .output()
            .ok()
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .and_then(|text| text.lines().last().map(str::to_owned))
            .and_then(|line| {
                let fields: Vec<_> = line.split_whitespace().collect();
                Some((
                    fields.get(2)?.parse::<u64>().ok()? * 1024,
                    fields.get(1)?.parse::<u64>().ok()? * 1024,
                ))
            })
            .map(|(used, total)| (Some(used), Some(total)))
            .unwrap_or((None, None));
        let requests_by_endpoint = self
            .requests_by_endpoint
            .lock()
            .map(|counts| counts.clone())
            .unwrap_or_default();
        json!({"status":"ok", "service":"silicon-starter", "uptime_seconds":self.started.elapsed().as_secs(),
            "memory":{"used_bytes":memory_used.map(|value| value * 1024),"total_bytes":memory_total.map(|value| value * 1024)},
            "storage":{"used_bytes":storage_used,"total_bytes":storage_total},
            "requests_total":self.requests_total.load(Ordering::Relaxed), "requests_by_endpoint":requests_by_endpoint,
            "process":{"pid":std::process::id()}})
    }
}

fn proc_kb(key: &str) -> Option<u64> {
    proc_kb_from("/proc/self/status", key)
}
fn proc_kb_from(path: &str, key: &str) -> Option<u64> {
    std::fs::read_to_string(path)
        .ok()?
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name == key)
                .then(|| value.split_whitespace().next()?.parse::<u64>().ok())
                .flatten()
        })
}

/// One JSON line per message on standard output. Libraries report only problems: what they say in
/// more detail can hold addresses and contents.
pub fn start_log() {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter("warn,silicon_starter_api=info")
        .init();
    // Only the place in the program: the message of a panic can repeat contents.
    std::panic::set_hook(Box::new(|panic| {
        let place = panic.location().map(ToString::to_string);
        tracing::error!(place, "the program made a mistake");
    }));
}

pub async fn run(bind: &str) -> Result<(), String> {
    // Everything that can be wrong with the settings comes before the first word to the database.
    endpoints::starter_pages()?;
    endpoints::accounts_backend()?;
    endpoints::briefcase_backend()?;
    auth::validate_app_id(&app_id())?;
    if let Ok(id) = std::env::var("BRIEFCASE_APP_ID") {
        auth::validate_app_id(&id)?;
    }
    let sealer = Sealer::from_env()?;
    let objects = Objects::from_env().await?;
    let listener = TcpListener::bind(bind)
        .await
        .map_err(|error| format!("Cannot listen on {bind}: {error}"))?;
    let db = db::connect_from_env().await?;
    start_serving(&db).await?;
    let state = AppState::new(db, objects, sealer);
    state.auth.load().await?;
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "started");
    serve(listener, state, stop_signal()?, NOTICE, LAST_MOMENT).await
}
/// Checks the tables, which only `migrate` makes, and tells `move-data` that its time is over.
async fn start_serving(db: &sqlx::PgPool) -> Result<(), String> {
    let silent = |_| "The database does not answer".to_owned();
    let known: Option<String> = sqlx::query_scalar("SELECT to_regclass('_sqlx_migrations')::text")
        .fetch_one(db)
        .await
        .map_err(silent)?;
    let mut done: Vec<i64> = Vec::new();
    if known.is_some() {
        done = sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success")
            .fetch_all(db)
            .await
            .map_err(silent)?;
    }
    // More than this version knows is fine: during an update the tables change first.
    if db::MIGRATIONS
        .iter()
        .any(|needed| !done.contains(&needed.version))
    {
        return Err("The database has no tables for this version; run `migrate` first".into());
    }
    sqlx::query("UPDATE data_move SET served_since = now() WHERE served_since IS NULL")
        .execute(db)
        .await
        .map_err(silent)?;
    Ok(())
}

/// Ends at the first SIGTERM or Ctrl-C.
fn stop_signal() -> Result<impl Future<Output = ()> + Send + 'static, String> {
    #[cfg(unix)]
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|_| "Cannot listen for SIGTERM")?;
    Ok(async move {
        #[cfg(unix)]
        tokio::select! {
            _ = terminate.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
        #[cfg(not(unix))]
        let _ = tokio::signal::ctrl_c().await;
    })
}
/// Serves until `stop`. From then on `/readyz` says no. Requests are still taken during `notice`,
/// then only the running ones are finished, and at `last_moment` it ends in any case.
pub(crate) async fn serve(
    listener: TcpListener,
    state: AppState,
    stop: impl Future<Output = ()> + Send + 'static,
    notice: Duration,
    last_moment: Duration,
) -> Result<(), String> {
    let (stopping, auth) = (state.stopping.clone(), state.auth.clone());
    let (told, mut heard) = tokio::sync::watch::channel(false);
    let server = axum::serve(listener, router(state)).with_graceful_shutdown(async move {
        stop.await;
        stopping.store(true, Ordering::Relaxed);
        tracing::info!("stopping");
        let _ = told.send(true);
        tokio::time::sleep(notice).await;
    });
    let finished = async move {
        server.await?;
        // A sign-in can go on after its client has left, and its new tokens must be saved.
        auth.settled().await;
        Ok::<_, std::io::Error>(())
    };
    let too_late = async move {
        // An error means that the server ended by itself, and then the other side has the answer.
        if heard.wait_for(|told| *told).await.is_err() {
            std::future::pending::<()>().await;
        }
        tokio::time::sleep(last_moment).await;
    };
    tokio::select! {
        ended = finished => ended.map_err(|error| error.to_string())?,
        () = too_late => tracing::warn!("some requests were cut off"),
    }
    tracing::info!("stopped");
    Ok(())
}

/// Can this copy work? It asks only its own database: a slow neighbour must not stop every copy.
pub(crate) async fn ready(State(s): State<AppState>) -> (StatusCode, Json<serde_json::Value>) {
    let answers = tokio::time::timeout(
        Duration::from_secs(2),
        sqlx::query("SELECT 1").execute(&s.db),
    );
    let status = if s.stopping.load(Ordering::Relaxed) {
        "stopping"
    } else if !matches!(answers.await, Ok(Ok(_))) {
        "database unavailable"
    } else {
        "ready"
    };
    let code = if status == "ready" {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (code, Json(json!({"status":status})))
}

/// One line per request that failed. The route's pattern, never the address itself: that can hold
/// names and secrets.
pub(crate) async fn log_failures(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let method = request.method().clone();
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map_or("none", |path| path.as_str())
        .to_owned();
    let started = Instant::now();
    let request_path = request.uri().path().to_owned();
    let response = next.run(request).await;
    if !matches!(
        request_path.as_str(),
        "/health" | "/healthz" | "/readyz" | "/health/live" | "/health/ready"
    ) {
        state.health.record(&route);
    }
    let status = response.status().as_u16();
    let milliseconds = started.elapsed().as_millis() as u64;
    if status >= 500 {
        tracing::error!(%method, route, status, milliseconds, "request failed");
    } else if status >= 400 {
        tracing::info!(%method, route, status, milliseconds, "request refused");
    }
    response
}
