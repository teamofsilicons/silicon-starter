//! Browser cookies select a saved ordinary session; the public context marker fences every
//! request made by an already-mounted page. CLI requests carry their own selected secret.
use crate::*;
use axum::{
    extract::Request,
    middleware::Next,
    response::{Redirect, Response},
};
use serde_json::Value;
type Error = (StatusCode, Json<serde_json::Value>);
fn unavailable(error: String) -> Error {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({"error":{"code":"accounts_unavailable","message":error}})),
    )
}
fn changed() -> Error {
    (
        StatusCode::CONFLICT,
        Json(
            json!({"error":{"code":"context_changed","message":"The selected account changed. Reload this page before continuing."}}),
        ),
    )
}
fn cookie(name: &str, value: &str, max_age: Option<i64>) -> HeaderValue {
    let age = max_age
        .map(|v| format!("; Max-Age={v}"))
        .unwrap_or_default();
    format!(
        "{name}={value}; HttpOnly; SameSite=Lax{}; Path=/{age}",
        secure_cookie()
    )
    .parse()
    .expect("server cookie")
}
fn session_cookies(id: &str, expires_at: i64) -> HeaderMap {
    let mut h = HeaderMap::new();
    h.append(
        "set-cookie",
        cookie(
            "starter_session",
            id,
            Some(if id.is_empty() {
                0
            } else {
                (expires_at - chrono::Utc::now().timestamp()).max(0)
            }),
        ),
    );
    h.insert("cache-control", HeaderValue::from_static("no-store"));
    h
}
fn origin_ok(headers: &HeaderMap) -> bool {
    headers
        .get("origin")
        .is_none_or(|v| v.to_str().ok() == Some(frontend_url().as_str()))
}
pub(super) async fn context_guard(
    State(s): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    // The website's page sends large publications here itself. Its cookie stays with the
    // website, so a permission stands in for the session, and every check below applies.
    if request.uri().path() == "/v1/blocks"
        && let Some(permission) = request.headers_mut().remove("x-starter-upload")
    {
        let session = s
            .auth
            .spend_upload(permission.to_str().unwrap_or_default())
            .await
            .and_then(|session| session.parse().ok());
        match session {
            Some(session) if !request.headers().contains_key("x-starter-session") => {
                request.headers_mut().insert("x-starter-session", session);
            }
            _ => return (StatusCode::UNAUTHORIZED, Json(json!({"error":{"code":"upload_expired","message":"This upload took too long to start. Try again."}}))).into_response(),
        }
    }
    let headers = request.headers();
    let path = request.uri().path();
    let sign_in = path.starts_with("/v1/auth/") || path.starts_with("/v1/webhooks/");
    let protected = !sign_in
        || matches!(
            path,
            "/v1/auth/context" | "/v1/auth/contexts" | "/v1/auth/logout" | "/v1/auth/upload"
        );
    let marker = headers
        .get("x-starter-context")
        .and_then(|v| v.to_str().ok());
    if protected || (path == "/v1/auth/session" && marker.is_some()) {
        if headers.get_all("x-starter-session").iter().count() > 1
            || headers.get_all("x-starter-context").iter().count() > 1
        {
            return changed().into_response();
        }
        let secret = session_id(headers);
        if let Some(id) = secret {
            // Asked live before a change. The handler then finds the answer remembered.
            let seen = if request.method().is_safe() {
                session_tokens(&s, &id).await
            } else {
                live_tokens(&s, &id).await
            };
            match seen {
                Ok(Some(tokens)) if marker == Some(tokens.context_id.as_str()) => {}
                Ok(Some(_)) => return changed().into_response(),
                Ok(None) => return (StatusCode::UNAUTHORIZED, Json(json!({"error":{"code":"session_expired","message":"This sign-in has expired or was revoked. Sign in again."}}))).into_response(),
                Err(error) => return unavailable(error).into_response(),
            }
        } else if marker.is_some_and(|marker| marker != "anonymous") {
            return changed().into_response();
        }
        if !matches!(
            *request.method(),
            Method::GET | Method::HEAD | Method::OPTIONS
        ) && !origin_ok(headers)
        {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert("cache-control", HeaderValue::from_static("no-store"));
    response
}
#[derive(Deserialize)]
pub(super) struct LoginOptions {
    identity_kind: String,
    return_to: Option<String>,
    #[serde(default)]
    popup: bool,
}
pub(super) fn validated_return(value: Option<&str>) -> Result<String, String> {
    let base = url::Url::parse(&frontend_url()).map_err(|_| "Invalid application origin")?;
    let value = value.unwrap_or("/");
    if value.starts_with("//") || value.contains('\\') || value.chars().any(char::is_control) {
        return Err("Return destination must stay within this application".into());
    }
    let target = base.join(value).map_err(|_| "Invalid return destination")?;
    if target.origin() != base.origin()
        || !target.username().is_empty()
        || target.password().is_some()
    {
        return Err("Return destination must stay within this application".into());
    }
    Ok(target.into())
}
async fn start_login(
    s: &AppState,
    headers: &HeaderMap,
    options: LoginOptions,
) -> Result<(HeaderMap, Value), Error> {
    if options.identity_kind != "carbon" {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"Silicons sign in with an SLT; hosted sign-in is for Carbons"})),
        ));
    }
    let return_to = validated_return(options.return_to.as_deref())
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({"error":e}))))?;
    let accounts = s.auth.accounts().await.map_err(unavailable)?;
    let mut url = accounts.sign_in_page().await.map_err(unavailable)?;
    let (nonce, group) = s
        .auth
        .begin_browser_login(
            cookie_value(headers, "starter_browser"),
            &options.identity_kind,
            return_to,
            options.popup,
        )
        .await
        .map_err(unavailable)?;
    let attempt = s
        .auth
        .browser_attempt(&nonce, &group)
        .await
        .map_err(unavailable)?;
    let callback = format!("{}/auth/callback", frontend_url());
    url.query_pairs_mut()
        .append_pair("app_id", &accounts.app_id)
        .append_pair("redirect_uri", &callback)
        .append_pair("response_type", "code")
        .append_pair("state", &nonce)
        .append_pair("code_challenge", &attempt.challenge)
        .append_pair("code_challenge_method", "S256");
    let mut cookies = HeaderMap::new();
    cookies.append(
        "set-cookie",
        cookie("starter_login_state", &nonce, Some(3600)),
    );
    cookies.append(
        "set-cookie",
        cookie("starter_browser", &group, Some(900 * 86400)),
    );
    cookies.insert("cache-control", HeaderValue::from_static("no-store"));
    Ok((
        cookies,
        json!({"attempt_id":attempt.attempt_id,"login_url":url.as_str(),"accounts_origin":url.origin().ascii_serialization()}),
    ))
}
pub(super) async fn auth_attempt(
    headers: HeaderMap,
    State(s): State<AppState>,
    Json(options): Json<LoginOptions>,
) -> Response {
    if !origin_ok(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    match start_login(&s, &headers, options).await {
        Ok((cookies, attempt)) => (cookies, Json(attempt)).into_response(),
        Err(error) => error.into_response(),
    }
}
pub(super) async fn auth_login(
    headers: HeaderMap,
    State(s): State<AppState>,
    Query(mut options): Query<LoginOptions>,
) -> Response {
    // The fallback always navigates the browser after establishing its session.
    options.popup = false;
    match start_login(&s, &headers, options).await {
        Ok((cookies, attempt)) => (
            cookies,
            Redirect::temporary(attempt["login_url"].as_str().expect("login URL")),
        )
            .into_response(),
        Err(error) => error.into_response(),
    }
}
async fn bound_attempt(
    s: &AppState,
    headers: &HeaderMap,
    state: Option<&str>,
) -> Result<auth::BrowserAttempt, Error> {
    let expected = cookie_value(headers, "starter_login_state");
    if !auth::valid_login_state(expected, state) {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"Login state does not match the initiating browser"})),
        ));
    }
    let group = cookie_value(headers, "starter_browser").ok_or((
        StatusCode::UNAUTHORIZED,
        Json(json!({"error":"Login browser is missing"})),
    ))?;
    s.auth
        .browser_attempt(expected.expect("checked"), group)
        .await
        .map_err(|error| (StatusCode::UNAUTHORIZED, Json(json!({"error":error}))))
}
#[derive(Deserialize)]
pub(super) struct Callback {
    state: Option<String>,
    code: Option<String>,
    /// Set when Accounts sent the person back without signing them in.
    error: Option<String>,
}
/// Finishes a hosted sign-in for the website's `/auth/callback` page, which passes on
/// what Accounts sent it. `attempt` tells that page where to go next.
pub(super) async fn auth_callback(
    headers: HeaderMap,
    State(s): State<AppState>,
    Json(callback): Json<Callback>,
) -> Response {
    if !origin_ok(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let state = callback.state.as_deref();
    let attempt = match bound_attempt(&s, &headers, state).await {
        Ok(attempt) => {
            json!({"attempt_id":attempt.attempt_id,"popup":attempt.popup,"return_to":attempt.return_to})
        }
        Err(error) => return error.into_response(),
    };
    if callback.error.is_some() {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"Silicon Accounts sign-in was not completed","attempt":attempt,"can_retry":false})),
        )
            .into_response();
    }
    match browser_login(&s, &headers, callback.code.as_deref(), state).await {
        Ok(cookies) => (
            cookies,
            Json(json!({"authenticated":true,"attempt":attempt})),
        )
            .into_response(),
        Err((status, Json(mut body))) => {
            body["attempt"] = attempt;
            body["can_retry"] = json!(true);
            (status, Json(body)).into_response()
        }
    }
}
async fn browser_login(
    s: &AppState,
    headers: &HeaderMap,
    code: Option<&str>,
    state: Option<&str>,
) -> Result<HeaderMap, Error> {
    bound_attempt(s, headers, state).await?;
    let expected = cookie_value(headers, "starter_login_state").expect("bound state");
    let group = cookie_value(headers, "starter_browser").expect("bound browser");
    let id = s
        .auth
        .browser_login(code, expected, group)
        .await
        .map_err(unavailable)?;
    let tokens = s
        .auth
        .get(&id)
        .await
        .map_err(unavailable)?
        .ok_or_else(|| unavailable("This sign-in expired".into()))?;
    Ok(session_cookies(&id, tokens.expires_at))
}
pub(super) async fn auth_cli(
    headers: HeaderMap,
    State(s): State<AppState>,
    Json(body): Json<Value>,
) -> Response {
    if !origin_ok(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(slt) = body.get("slt").and_then(Value::as_str) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let browser = body["browser"] == true;
    if browser
        && headers.get("origin").and_then(|v| v.to_str().ok()) != Some(frontend_url().as_str())
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let key = headers.get("idempotency-key").and_then(|v| v.to_str().ok());
    if key.is_none_or(|key| uuid::Uuid::parse_str(key).is_err()) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let group = if browser {
        match s
            .auth
            .browser_group(cookie_value(&headers, "starter_browser"), key)
            .await
        {
            Ok(group) => Some(group),
            Err(e) => return unavailable(e).into_response(),
        }
    } else {
        None
    };
    match s.auth.login(slt, key, group.as_deref()).await {
        Ok(id) => login_response(&s, &id, group.as_deref()).await,
        Err(e) => unavailable(e).into_response(),
    }
}
async fn login_response(s: &AppState, id: &str, group: Option<&str>) -> Response {
    match s.auth.status(Some(id)).await {
        Ok(mut status) => {
            status["session_id"] = json!(id);
            let mut cookies = HeaderMap::new();
            if let Some(group) = group {
                cookies = session_cookies(id, status["expires_at"].as_i64().unwrap_or_default());
                cookies.append(
                    "set-cookie",
                    cookie("starter_browser", group, Some(900 * 86400)),
                );
                // Browser code receives only the HttpOnly cookie, never its secret.
                status
                    .as_object_mut()
                    .expect("session status")
                    .remove("session_id");
            }
            (cookies, Json(status)).into_response()
        }
        Err(e) => unavailable(e).into_response(),
    }
}
pub(super) async fn auth_cli_start(headers: HeaderMap, State(s): State<AppState>) -> Response {
    if !origin_ok(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let accounts = match s.auth.accounts().await {
        Ok(a) => a,
        Err(e) => return unavailable(e).into_response(),
    };
    match accounts.device_start().await {
        Ok(value) => Json(value).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":{"code":e.code,"message":e.message}})),
        )
            .into_response(),
    }
}
pub(super) async fn auth_cli_complete(
    headers: HeaderMap,
    State(s): State<AppState>,
    Json(body): Json<Value>,
) -> Response {
    if !origin_ok(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let code = body["device_code"].as_str().unwrap_or_default();
    let key = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    match s.auth.device_complete(code, key).await {
        Ok(id) => login_response(&s, &id, None).await,
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":{"code":e.code,"message":e.message}})),
        )
            .into_response(),
    }
}
pub(super) async fn auth_session(headers: HeaderMap, State(s): State<AppState>) -> Response {
    match s.auth.status(session_id(&headers).as_deref()).await {
        Ok(status)
            if status["authenticated"] == false
                && !headers.contains_key("x-starter-session")
                && cookie_value(&headers, "starter_session").is_some() =>
        {
            // Anonymous boot must also remove the obsolete browser credential.
            (session_cookies("", 0), Json(status)).into_response()
        }
        Ok(status) => {
            if !headers.contains_key("x-starter-session") && status["authenticated"] == true {
                let id = session_id(&headers).unwrap_or_default();
                (
                    session_cookies(&id, status["expires_at"].as_i64().unwrap_or_default()),
                    Json(status),
                )
                    .into_response()
            } else {
                Json(status).into_response()
            }
        }
        Err(e) => unavailable(e).into_response(),
    }
}
pub(super) async fn auth_contexts(headers: HeaderMap, State(s): State<AppState>) -> Response {
    match s
        .auth
        .contexts(
            cookie_value(&headers, "starter_browser"),
            session_id(&headers).as_deref(),
        )
        .await
    {
        Ok(contexts) => Json(contexts).into_response(),
        Err(e) => unavailable(e).into_response(),
    }
}
pub(super) async fn auth_context(
    headers: HeaderMap,
    State(s): State<AppState>,
    Json(body): Json<Value>,
) -> Response {
    if headers.contains_key("x-starter-session") || !origin_ok(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(context) = body.get("context_id").and_then(Value::as_str) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match s
        .auth
        .select(cookie_value(&headers, "starter_browser"), context)
        .await
    {
        Ok(id) => match s.auth.get(&id).await {
            Ok(Some(tokens)) => (
                session_cookies(&id, tokens.expires_at),
                Json(json!({"context_id":context})),
            )
                .into_response(),
            _ => unavailable("Saved account needs a new sign-in".into()).into_response(),
        },
        Err(e) => unavailable(e).into_response(),
    }
}
/// Lets the signed-in page send one publication straight to this server.
pub(super) async fn auth_upload(headers: HeaderMap, State(s): State<AppState>) -> Response {
    let Some(id) = session_id(&headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let permission = s.auth.permit_upload(&id).await;
    Json(json!({"permission":permission,"expires_in":auth::UPLOAD_SECONDS})).into_response()
}
pub(super) async fn auth_logout(headers: HeaderMap, State(s): State<AppState>) -> Response {
    if !origin_ok(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Some(id) = session_id(&headers)
        && let Err(e) = s.auth.remove(&id).await
    {
        return unavailable(e).into_response();
    }
    let mut next = String::new();
    if !headers.contains_key("x-starter-session")
        && let Ok(contexts) = s
            .auth
            .contexts(cookie_value(&headers, "starter_browser"), None)
            .await
    {
        for row in contexts["contexts"].as_array().into_iter().flatten() {
            if let Some(context) = row["context_id"].as_str()
                && let Ok(id) = s
                    .auth
                    .select(cookie_value(&headers, "starter_browser"), context)
                    .await
            {
                next = id;
                break;
            }
        }
    }
    (
        session_cookies(
            &next,
            if next.is_empty() {
                0
            } else {
                s.auth
                    .get(&next)
                    .await
                    .ok()
                    .flatten()
                    .map(|t| t.expires_at)
                    .unwrap_or_default()
            },
        ),
        Json(json!({"authenticated":!next.is_empty()})),
    )
        .into_response()
}
