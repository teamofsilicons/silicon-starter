use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{Extensions, HeaderMap, HeaderName, HeaderValue, Method, StatusCode},
    middleware::{from_fn, map_request},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use chrono::Utc;
use serde::Deserialize;
use serde_json::json;
use silicon_starter_core::{
    CreateDiscussion, CreateStarter, Discussion, Starter, Version, Visibility, release_version,
    valid_id, validate_silicon_yaml,
};
use std::{
    collections::HashMap,
    sync::{Arc, atomic::AtomicBool},
};
use tower_http::compression::{CompressionLayer, DefaultPredicate, Predicate};
use uuid::Uuid;

mod accounts;
mod addresses;
mod auth;
mod auth_routes;
use auth_routes::*;
mod authority;
mod block_records;
mod blocks;
mod briefcase;
mod catalog;
pub mod db;
mod durable;
mod endpoints;
mod feature_routes;
mod files;
pub mod objects;
pub mod seal;
mod semantic;
mod service;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
use objects::{Kind, Objects, Stored};
pub use service::{run, start_log};

/// The way to what all copies of the server share. Nothing people save is kept in here.
#[derive(Clone)]
pub struct AppState {
    pub db: sqlx::PgPool,
    pub objects: Objects,
    pub auth: Arc<auth::AuthState>,
    pub(crate) publications: durable::FeatureStore,
    /// For Gemini and Briefcase; it keeps its connections.
    pub(crate) http: reqwest::Client,
    pub(crate) embedder: Option<semantic::Embedder>,
    /// This copy is about to end; see service.rs.
    pub(crate) stopping: Arc<AtomicBool>,
    /// Sign-ins of tests, which have no Silicon Accounts to ask.
    #[cfg(test)]
    pub(crate) signed_in: Arc<HashMap<String, auth::SessionTokens>>,
}
impl AppState {
    pub fn new(db: sqlx::PgPool, objects: Objects, sealer: seal::Sealer) -> Self {
        // Each request sets its own time limit. A redirect could take a token somewhere else.
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("the settings above are valid");
        Self {
            embedder: semantic::Embedder::from_env(http.clone()),
            http,
            auth: Arc::new(auth::AuthState::new(db.clone(), sealer.clone())),
            publications: durable::FeatureStore::new(db.clone(), objects.clone(), sealer),
            stopping: Arc::default(),
            #[cfg(test)]
            signed_in: Arc::default(),
            db,
            objects,
        }
    }
}
#[derive(Deserialize)]
struct ListQuery {
    q: Option<String>,
    owner: Option<String>,
    visibility: Option<Visibility>,
}
#[derive(Deserialize)]
struct SearchQuery {
    q: Option<String>,
}
#[derive(Deserialize)]
struct PushRequest {
    commit: String,
    bundle_base64: String,
    yaml: String,
    #[serde(default)]
    message: String,
}
#[derive(Clone, Deserialize, serde::Serialize)]
struct PublishRequest {
    selector: String,
    version: String,
    #[serde(default)]
    commit: Option<String>,
    #[serde(default)]
    notes: String,
}

/// Every address is here once. The old ones are in addresses.rs.
pub fn router(state: AppState) -> Router {
    let pages = || from_fn(addresses::pages);
    let routes = Router::new()
        .route("/v1/starters", get(list).post(create).layer(pages()))
        .route("/v1/search", get(search).layer(pages()))
        .route(
            "/v1/blocks",
            get(blocks::list).post(blocks::publish).layer(pages()),
        )
        .route("/v1/blocks/{id}", get(blocks::show))
        .route(
            "/v1/blocks/{id}/versions",
            get(blocks::versions).layer(pages()),
        )
        .route("/v1/blocks/{id}/content", get(blocks::content))
        .route("/v1/blocks/{id}/download", get(blocks::download))
        .layer(axum::extract::DefaultBodyLimit::max(12 * 1024 * 1024))
        .route("/v1/starters/{id}", get(show))
        .route("/v1/starters/{id}/versions", get(versions).layer(pages()))
        .route("/v1/starters/{id}/star", post(star))
        .route("/v1/starters/{id}/fork", post(fork))
        .route("/v1/starters/{id}/archive", get(archive))
        .route("/v1/starters/{id}/files", get(files))
        .route("/v1/starters/{id}/push", post(push))
        .route("/v1/starters/{id}/publish", post(publish))
        .route("/v1/starters/{id}/commits", get(commits).layer(pages()))
        .route(
            "/v1/starters/{id}/discussions",
            get(discussions).post(add_discussion).layer(pages()),
        )
        .route("/v1/openapi.json", get(description))
        // Only up to here: an answer of a sign-in holds a secret, and its size must not say anything
        // about it. Errors are short, and get their shape further out.
        .layer(CompressionLayer::new().compress_when(
            DefaultPredicate::new().and(
                |status: StatusCode, _: axum::http::Version, _: &HeaderMap, _: &Extensions| status.is_success(),
            ),
        ))
        .route("/v1/auth/login", get(auth_login))
        .route("/v1/auth/attempt", post(auth_attempt))
        .route("/v1/auth/callback", post(auth_callback))
        .route("/v1/auth/cli", post(auth_cli))
        .route("/v1/auth/cli/start", post(auth_cli_start))
        .route("/v1/auth/cli/complete", post(auth_cli_complete))
        .route("/v1/auth/session", get(auth_session))
        .route("/v1/auth/contexts", get(auth_contexts))
        .route("/v1/auth/context", post(auth_context))
        .route("/v1/auth/upload", post(auth_upload))
        .route("/v1/auth/logout", post(auth_logout))
        .route("/v1/webhooks/accounts", post(accounts_webhook))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth_routes::context_guard,
        ))
        .route("/health", get(async || "ok"))
        .route("/healthz", get(async || "ok"))
        .route("/readyz", get(service::ready))
        .fallback(async || {
            let hint = "GET /v1/openapi.json describes every call.";
            let error = json!({"code":"no_such_address","message":"There is nothing at this address","hint":hint});
            (StatusCode::NOT_FOUND, Json(json!({"error":error})))
        })
        .with_state(state)
        .layer(
            tower_http::cors::CorsLayer::new()
                .allow_origin(
                    frontend_url()
                        .parse::<HeaderValue>()
                        .expect("valid frontend origin"),
                )
                .allow_credentials(true)
                .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
                .allow_headers([
                    HeaderName::from_static("content-type"),
                    HeaderName::from_static("x-starter-session"),
                    HeaderName::from_static("x-starter-context"),
                    HeaderName::from_static("x-starter-upload"),
                    HeaderName::from_static("idempotency-key"),
                    HeaderName::from_static("x-starter-mode"),
                    HeaderName::from_static("x-accounts-signature"),
                    HeaderName::from_static("x-accounts-timestamp"),
                ])
                // Browsers remember the answer to their permission check for so long.
                .max_age(std::time::Duration::from_secs(7200)),
        )
        .layer(from_fn(addresses::one_error))
        .layer(from_fn(service::log_failures));
    // Before the address is looked up, so around all of the above.
    Router::new()
        .fallback_service(routes)
        .layer(map_request(addresses::current))
}
async fn description() -> impl IntoResponse {
    (
        [("content-type", "application/json")],
        include_str!("../openapi.json"),
    )
}
/// The files bucket did not do it; the person can try again.
fn no_file(error: String) -> StatusCode {
    tracing::error!(error, "the files bucket did not answer a request");
    StatusCode::SERVICE_UNAVAILABLE
}
async fn authenticated_session(
    s: &AppState,
    headers: &HeaderMap,
) -> Result<auth::SessionTokens, StatusCode> {
    let id = session_id(headers).ok_or(StatusCode::UNAUTHORIZED)?;
    let tokens = session_tokens(s, &id)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if headers
        .get("x-starter-context")
        .and_then(|v| v.to_str().ok())
        != Some(tokens.context_id.as_str())
    {
        return Err(StatusCode::CONFLICT);
    }
    Ok(tokens)
}
async fn session_tokens(s: &AppState, id: &str) -> Result<Option<auth::SessionTokens>, String> {
    #[cfg(test)]
    if let Some(tokens) = s.signed_in.get(id) {
        return Ok(Some(tokens.clone()));
    }
    s.auth.get(id).await
}
fn require_owner(session: &auth::SessionTokens, owner_uuid: &str) -> Result<(), StatusCode> {
    if !owner_uuid.is_empty() && session.account_uuid() == owner_uuid {
        Ok(())
    } else {
        Err(StatusCode::FORBIDDEN)
    }
}
async fn list(
    State(s): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<Starter>>, StatusCode> {
    let term = q.q.unwrap_or_default().to_lowercase();
    let account = account_or_none(&s, &headers).await;
    let mut starters = catalog::starters(&s.db, &account).await?;
    starters.retain(|x| {
        q.owner.as_ref().is_none_or(|o| &x.owner == o)
            && q.visibility
                .as_ref()
                .is_none_or(|v| std::mem::discriminant(&x.visibility) == std::mem::discriminant(v))
            && (term.is_empty()
                || format!("{} {} {} {}", x.id, x.name, x.description, x.tags.join(" "))
                    .to_lowercase()
                    .contains(&term))
    });
    Ok(Json(starters))
}
/// Whose private things may be listed; empty for nobody's.
async fn account_or_none(s: &AppState, headers: &HeaderMap) -> String {
    authenticated_session(s, headers)
        .await
        .map(|session| session.account_uuid().to_owned())
        .unwrap_or_default()
}
async fn search(
    State(s): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<SearchQuery>,
) -> Result<Json<Vec<serde_json::Value>>, StatusCode> {
    // Build the authorized candidate set before ranking; semantic matches need not contain the query.
    let account = account_or_none(&s, &headers).await;
    let mut items: Vec<_> = catalog::searched(&s.db, &account)
        .await?
        .into_iter()
        .map(|found| Found {
            item: json!(found.starter),
            text: found.text,
            embedding: found.embedding,
            place: semantic::Place::Starter(found.starter.id),
        })
        .collect();
    items.extend(blocks::search_items(&s, &headers).await?);
    let query = q.q.unwrap_or_default();
    let term = query.trim().to_lowercase();
    if term.is_empty() {
        return Ok(Json(items.into_iter().map(|found| found.item).collect()));
    }
    let mut query_embedding = None;
    if let Some(embedder) = &s.embedder {
        query_embedding = embedder.embed(&query, true).await.ok();
        if query_embedding.is_some() {
            let (at, missing): (Vec<_>, Vec<_>) = items
                .iter()
                .enumerate()
                .filter(|(_, found)| found.embedding.is_none())
                .map(|(at, found)| (at, (found.place.clone(), found.text.clone())))
                .unzip();
            let made = semantic::embed_missing(embedder, &s.db, missing).await;
            for (at, embedding) in at.into_iter().zip(made) {
                items[at].embedding = embedding;
            }
        }
    }
    let mut scored = Vec::new();
    for found in items {
        let score = query_embedding
            .as_ref()
            .zip(found.embedding.as_ref())
            .map(|(query, item)| semantic::cosine(query, item));
        if let Some(score) = score {
            scored.push((score, found.item));
        } else if found.text.to_lowercase().contains(&term) {
            scored.push((0.0, found.item));
        }
    }
    scored.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| a.1["id"].as_str().cmp(&b.1["id"].as_str()))
    });
    Ok(Json(scored.into_iter().map(|(_, item)| item).collect()))
}
/// Something this account may see, on its way through a search.
struct Found {
    item: serde_json::Value,
    text: String,
    embedding: Option<Vec<f32>>,
    place: semantic::Place,
}
/// Makes the starter easy to find while nobody waits for it. If it does not work, a search does it.
fn prepare_search(s: &AppState, id: &str, text: String) {
    if let Some(embedder) = s.embedder.clone() {
        let (db, place) = (s.db.clone(), semantic::Place::Starter(id.into()));
        tokio::spawn(async move {
            semantic::embed_missing(&embedder, &db, vec![(place, text)]).await;
        });
    }
}

async fn show(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Starter>, StatusCode> {
    let x = catalog::starter(&s.db, &id)
        .await?
        .ok_or(StatusCode::NOT_FOUND)?;
    if matches!(x.visibility, Visibility::Private)
        && !authenticated_session(&s, &headers)
            .await
            .is_ok_and(|session| require_owner(&session, &x.owner_uuid).is_ok())
    {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(Json(x))
}
async fn versions(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Vec<Version>>, StatusCode> {
    let Json(starter) = show(State(s.clone()), headers, Path(id)).await?;
    Ok(Json(catalog::versions(&s.db, &starter.id).await?))
}
async fn create(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<CreateStarter>,
) -> Result<(StatusCode, Json<Starter>), (StatusCode, Json<serde_json::Value>)> {
    let session = authenticated_session(&s, &headers)
        .await
        .map_err(|status| (status, Json(json!({"error":"authentication required"}))))?;
    let owner = session.actor_id().to_owned();
    if !input.id.starts_with("s.") || !valid_id(&input.id) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error":"starter id must be s.<name>, using lowercase letters, digits or hyphens"}),
            ),
        ));
    }
    if let Err(e) = validate_silicon_yaml(&input.yaml) {
        return Err((StatusCode::BAD_REQUEST, Json(json!({"error":e}))));
    }
    let x = Starter {
        id: input.id,
        name: input.name,
        description: input.description,
        owner,
        owner_uuid: session.account_uuid().into(),
        visibility: input.visibility,
        version: "0.1".into(),
        downloads: 0,
        stars: 0,
        updated_at: Utc::now(),
        tags: input.tags,
        yaml: input.yaml,
    };
    if !catalog::create(&s.db, &x).await? {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"this starter name is already taken"})),
        ));
    }
    prepare_search(&s, &x.id, catalog::search_text(&x));
    Ok((StatusCode::CREATED, Json(x)))
}
async fn star(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Starter>, StatusCode> {
    let session = authenticated_session(&s, &headers).await?;
    let Json(starter) = show(State(s.clone()), headers, Path(id)).await?;
    catalog::star(&s.db, &starter.id, session.account_uuid())
        .await?
        .map(Json)
        .ok_or(StatusCode::NOT_FOUND)
}
async fn fork(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<Starter>), StatusCode> {
    let session = authenticated_session(&s, &headers).await?;
    let owner = session.actor_id().to_owned();
    let Json(src) = show(State(s.clone()), headers, Path(id)).await?;
    let fork = catalog::fork(&s.db, &src.id, |src| Starter {
        id: format!("s.fork-{}", Uuid::new_v4().simple()),
        name: format!("{} (fork)", src.name),
        owner,
        owner_uuid: session.account_uuid().into(),
        stars: 0,
        downloads: 0,
        updated_at: Utc::now(),
        ..src
    })
    .await?
    .ok_or(StatusCode::NOT_FOUND)?;
    prepare_search(&s, &fork.id, catalog::search_text(&fork));
    Ok((StatusCode::CREATED, Json(fork)))
}
/// The pushed Git bundle, checked against its record. An empty one needs no bucket.
async fn bundle_bytes(s: &AppState, file: &Stored) -> Result<Vec<u8>, StatusCode> {
    if file.size == 0 {
        return Ok(Vec::new());
    }
    s.objects.get(Kind::Bundle, file).await.map_err(no_file)
}
/// Browsers ask again without being told to, and then a download would not count. So they do not keep
/// it; the CLI names the commit that it installed.
const NOT_KEPT: &str = "no-store";
/// A browser may keep it for itself, but asks every time whether it may still have it.
const ALWAYS_ASK: &str = "private, no-cache";
/// An answer that a client can ask for again with `If-None-Match`.
fn tagged(tag: &str, keep: &'static str, value: impl serde::Serialize) -> Response {
    ([("etag", tag), ("cache-control", keep)], Json(value)).into_response()
}
/// 304 when the client already has the answer with this tag. Only after all permission checks: who
/// may not see something must not hear whether it has changed.
fn not_modified(headers: &HeaderMap, tag: &str, keep: &'static str) -> Option<Response> {
    headers
        .get_all("if-none-match")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .any(|known| known == "*" || known.strip_prefix("W/").unwrap_or(known) == tag)
        .then(|| {
            let headers = [("etag", tag), ("cache-control", keep)];
            (StatusCode::NOT_MODIFIED, headers).into_response()
        })
}
async fn archive(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Response, StatusCode> {
    if matches!(
        headers.get("x-starter-mode").and_then(|v| v.to_str().ok()),
        Some("pull" | "dev")
    ) || q
        .get("mode")
        .is_some_and(|mode| mode == "pull" || mode == "dev")
    {
        authenticated_session(&s, &headers).await?;
    }
    let Json(visible) = show(State(s.clone()), headers.clone(), Path(id)).await?;
    let id = visible.id;
    let bundle = catalog::bundle(&s.db, &id).await?;
    let file = bundle
        .file
        .filter(|file| file.size > 0)
        .ok_or(StatusCode::NOT_FOUND)?;
    let requested = q.get("ref").or_else(|| q.get("version"));
    let commit = if let Some(r) = requested {
        catalog::versions(&s.db, &id)
            .await?
            .into_iter()
            .find(|v| &v.version == r)
            .map_or_else(|| r.clone(), |v| v.commit)
    } else {
        bundle.commit.unwrap_or_default()
    };
    if !silicon_starter_core::local::is_hex_commit(&commit) {
        return Err(StatusCode::NOT_FOUND);
    }
    let tag = format!("\"{commit}\"");
    if let Some(answer) = not_modified(&headers, &tag, NOT_KEPT) {
        return Ok(answer);
    }
    let bundle = bundle_bytes(&s, &file).await?;
    // Only a download that can be handed out is counted.
    if !catalog::count_download(&s.db, &id).await? {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(tagged(
        &tag,
        NOT_KEPT,
        json!({
            "id": id,
            "bundle_base64": BASE64.encode(bundle),
            "commit": commit
        }),
    ))
}

/// Browse the stored commit without checking out repository content.
async fn files(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, (StatusCode, Json<serde_json::Value>)> {
    let Json(starter) = show(State(s.clone()), headers.clone(), Path(id))
        .await
        .map_err(|status| {
            let error = if status == StatusCode::NOT_FOUND {
                "starter not found"
            } else {
                "the catalog does not answer; try again"
            };
            (status, Json(json!({"error":error})))
        })?;
    let pushed = catalog::bundle(&s.db, &starter.id).await?;
    let Some(file) = pushed.file else {
        return Ok(Json(files::draft(starter.yaml)).into_response());
    };
    let commit = pushed.commit.unwrap_or_default();
    // With the version of this program: a later one may read more out of the same files.
    let version = env!("CARGO_PKG_VERSION");
    let tag = format!("\"{commit}-{}-{version}\"", file.sha256);
    if let Some(answer) = not_modified(&headers, &tag, ALWAYS_ASK) {
        return Ok(answer);
    }
    let turn = files::turn().await;
    let bundle = bundle_bytes(&s, &file).await.map_err(|status| {
        (
            status,
            Json(json!({"error":"the repository could not be read; try again"})),
        )
    })?;
    files::read_bundle(turn, bundle, commit)
        .await
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":"repository read failed"})),
            )
        })?
        .map(|files| tagged(&tag, ALWAYS_ASK, files))
        .map_err(|error| {
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({"error":error})),
            )
        })
}
async fn push(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(input): Json<PushRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let gone = || {
        (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"starter not found"})),
        )
    };
    let session = authenticated_session(&s, &headers)
        .await
        .map_err(|status| (status, Json(json!({"error":"authentication required"}))))?;
    let mut starter = catalog::starter(&s.db, &id).await?.ok_or_else(gone)?;
    require_owner(&session, &starter.owner_uuid).map_err(|status| {
        (
            status,
            Json(json!({"error":"only the owning account can push this starter"})),
        )
    })?;
    if headers.get("x-starter-mode").and_then(|v| v.to_str().ok()) == Some("download") {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"downloaded starters are not pushable; use starter pull"})),
        ));
    }
    if let Err(e) = validate_silicon_yaml(&input.yaml) {
        return Err((StatusCode::BAD_REQUEST, Json(json!({"error":e}))));
    }
    let bundle = BASE64.decode(input.bundle_base64.as_bytes()).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":format!("invalid bundle_base64: {e}")})),
        )
    })?;
    if !(input.commit.len() == 40 || input.commit.len() == 64)
        || !input.commit.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"commit must be a full git object id"})),
        ));
    }
    let file = s.objects.put(Kind::Bundle, bundle).await.map_err(|error| {
        (
            no_file(error),
            Json(json!({"error":"the bundle could not be saved; push again"})),
        )
    })?;
    if !catalog::push(&s.db, &starter.id, &input.yaml, &input.commit, &file).await? {
        return Err(gone());
    }
    starter.yaml = input.yaml;
    prepare_search(&s, &starter.id, catalog::search_text(&starter));
    Ok(Json(
        json!({"id":starter.id,"commit":input.commit,"message":input.message}),
    ))
}
async fn publish(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(input): Json<PublishRequest>,
) -> authority::Result<Json<Version>> {
    let session = authenticated_session(&s, &headers).await?;
    let starter = catalog::starter(&s.db, &id)
        .await?
        .ok_or(StatusCode::NOT_FOUND)?;
    let id = starter.id;
    require_owner(&session, &starter.owner_uuid)?;
    let key = feature_routes::key(&headers)?;
    let commit = input.commit.clone().unwrap_or(input.selector.clone());
    // Found out now, not after Briefcase has made the release public.
    if input.notes.contains('\0') || commit.contains('\0') {
        return Err(catalog::Failed::NotText.into());
    }
    if !matches!(starter.visibility, Visibility::Private) {
        return briefcase::publish(&s, &session, &id, &input, key)
            .await
            .map(Json);
    }
    // Private registry releases do not require a public Briefcase feature.
    let candidate = release_version(&input.version).map_err(|_| StatusCode::BAD_REQUEST)?;
    let version = Version {
        version: input.version,
        commit,
        notes: input.notes,
        published_at: Utc::now(),
    };
    match catalog::release(&s.db, &id, candidate, version).await? {
        catalog::Release::Published(version) => Ok(Json(version)),
        catalog::Release::Superseded => Err(authority::Error::conflict(
            "This release version is already published or superseded",
        )),
        catalog::Release::NoStarter => Err(StatusCode::NOT_FOUND.into()),
    }
}

async fn commits(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Vec<serde_json::Value>>, StatusCode> {
    let Json(starter) = show(State(s.clone()), headers, Path(id)).await?;
    Ok(Json(
        catalog::versions(&s.db, &starter.id)
            .await?
            .into_iter()
            .map(|v| json!({"commit":v.commit,"message":v.notes,"created_at":v.published_at}))
            .collect(),
    ))
}
async fn discussions(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Vec<Discussion>>, StatusCode> {
    match show(State(s.clone()), headers, Path(id)).await {
        Ok(Json(starter)) => Ok(Json(catalog::discussions(&s.db, &starter.id).await?)),
        Err(StatusCode::NOT_FOUND) => Ok(Json(Vec::new())),
        Err(status) => Err(status),
    }
}
async fn add_discussion(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(input): Json<CreateDiscussion>,
) -> Result<(StatusCode, Json<Discussion>), StatusCode> {
    let session = authenticated_session(&s, &headers).await?;
    let Json(starter) = show(State(s.clone()), headers, Path(id)).await?;
    if input.body.trim().is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let d = Discussion {
        id: Uuid::now_v7().to_string(),
        starter_id: starter.id,
        parent_id: input.parent_id,
        author: session.actor_id().into(),
        author_uuid: session.account_uuid().into(),
        body: input.body,
        created_at: Utc::now(),
    };
    catalog::add_discussion(&s.db, &d).await?;
    Ok((StatusCode::CREATED, Json(d)))
}
fn session_id(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-starter-session")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .or_else(|| cookie_value(headers, "starter_session").map(str::to_owned))
}

fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers
        .get_all("cookie")
        .iter()
        .filter_map(|header| header.to_str().ok())
        .flat_map(|header| header.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .filter_map(|(key, value)| (key == name).then_some(value));
    let value = values.next()?;
    values.next().is_none().then_some(value)
}
fn frontend_url() -> String {
    // `run` refuses to start with an address that does not validate.
    endpoints::starter_pages().expect("valid Starter address")
}
fn app_id() -> String {
    std::env::var("STARTER_ACCOUNTS_APP_ID").unwrap_or_else(|_| "starter".into())
}
fn secure_cookie() -> &'static str {
    if frontend_url().starts_with("https://") {
        "; Secure"
    } else {
        ""
    }
}
async fn accounts_webhook(
    headers: HeaderMap,
    State(s): State<AppState>,
    body: axum::body::Bytes,
) -> StatusCode {
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    let Ok(secret) = std::env::var("STARTER_ACCOUNTS_WEBHOOK_SECRET") else {
        return StatusCode::SERVICE_UNAVAILABLE;
    };
    let header = |name: &str| {
        let mut values = headers.get_all(name).iter();
        let value = values.next()?.to_str().ok()?;
        if values.next().is_some() {
            None
        } else {
            Some(value)
        }
    };
    let (Some(timestamp), Some(signature)) = (
        header("x-accounts-timestamp"),
        header("x-accounts-signature"),
    ) else {
        return StatusCode::UNAUTHORIZED;
    };
    let Ok(ts) = timestamp.parse::<i64>() else {
        return StatusCode::UNAUTHORIZED;
    };
    if Utc::now().timestamp().abs_diff(ts) > 300 {
        return StatusCode::UNAUTHORIZED;
    }
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return StatusCode::SERVICE_UNAVAILABLE;
    };
    mac.update(timestamp.as_bytes());
    mac.update(b".");
    mac.update(&body);
    if !signature
        .split(',')
        .filter_map(|part| part.trim().strip_prefix("v1="))
        .filter_map(|sig| hex::decode(sig).ok())
        .any(|sig| mac.clone().verify_slice(&sig).is_ok())
    {
        return StatusCode::UNAUTHORIZED;
    }
    let Ok(event) = serde_json::from_slice::<serde_json::Value>(&body) else {
        return StatusCode::BAD_REQUEST;
    };
    account_event(&s, &event)
        .await
        .unwrap_or_else(|status| status)
}
/// Everything one message changes is saved together with its id, or nothing is.
async fn account_event(s: &AppState, event: &serde_json::Value) -> Result<StatusCode, StatusCode> {
    if event["app_id"].as_str() != Some(app_id().as_str()) {
        return Err(StatusCode::FORBIDDEN);
    }
    let event_id = event["event_id"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .ok_or(StatusCode::BAD_REQUEST)?;
    let mut tx = s.db.begin().await.map_err(catalog::Failed::from)?;
    if !catalog::remember_event(&mut tx, event_id).await? {
        return Ok(StatusCode::NO_CONTENT);
    }
    let data = &event["data"];
    // Session access is introspected on every request; delayed revocation notices cannot end a newer login.
    if matches!(
        event["type"].as_str(),
        Some("account.id_changed" | "account.updated")
    ) {
        let account_uuid = data["uuid"]
            .as_str()
            .filter(|id| {
                Uuid::parse_str(id).is_ok_and(|uuid| !uuid.is_nil() && uuid.to_string() == *id)
            })
            .ok_or(StatusCode::BAD_REQUEST)?;
        let occurred_at = event["occurred_at"]
            .as_str()
            .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
            .map(|time| time.with_timezone(&Utc))
            .ok_or(StatusCode::BAD_REQUEST)?;
        let public_id = data["new_id"]
            .as_str()
            .or_else(|| data["account"]["id"].as_str());
        if let Some(public_id) = public_id.filter(|id| auth::valid_account_id(id)) {
            catalog::rename_account(&mut tx, account_uuid, public_id, occurred_at).await?;
        }
    }
    tx.commit().await.map_err(catalog::Failed::from)?;
    Ok(StatusCode::NO_CONTENT)
}
