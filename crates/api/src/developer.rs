//! Apps publish their isis, genes, functions and starters (`i:ring.cat`, `s:ring.desk`) from
//! developers.teamofsilicons.com. The developer site sends its own sign-in
//! (`Authorization: Developer <token>`): Silicon Accounts says who it is, and Silicon Apps says
//! whether they may publish for the app. An app's items are shown only while people can use the
//! app: published, public and not deleted on Silicon Apps.
use super::*;
use blocks::{PublishBlock, Publisher};
use silicon_starter_core::{app_of, blocks::canonical_id, valid_app};
use std::time::{Duration, Instant};

type ApiError = (StatusCode, Json<serde_json::Value>);
fn error(status: StatusCode, message: impl Into<String>) -> ApiError {
    (status, Json(json!({"error":message.into()})))
}
const LIVE_FOR: Duration = Duration::from_secs(300);

pub struct Platform {
    http: reqwest::Client,
    accounts_url: String,
    apps_url: String,
    live: RwLock<HashMap<String, (bool, Instant)>>,
}
impl Default for Platform {
    fn default() -> Self {
        let var = |names: &[&str], fallback: &str| {
            names
                .iter()
                .find_map(|name| std::env::var(name).ok())
                .unwrap_or_else(|| fallback.into())
        };
        Self::new(
            &var(&["ACCOUNTS_URL"], "https://accounts.teamofsilicons.com"),
            &var(
                &["STARTER_APPS_URL", "APPS_API_URL"],
                "https://apps.teamofsilicons.com",
            ),
        )
    }
}
impl Platform {
    pub fn new(accounts_url: &str, apps_url: &str) -> Self {
        Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap_or_default(),
            accounts_url: accounts_url.trim_end_matches('/').into(),
            apps_url: apps_url.trim_end_matches('/').into(),
            live: Default::default(),
        }
    }

    /// Whether people can use the app. An answer is kept five minutes, and the last one is kept
    /// while Silicon Apps cannot be reached.
    pub async fn live(&self, app: &str) -> bool {
        let known = self.live.read().await.get(app).copied();
        if let Some((live, at)) = known
            && at.elapsed() < LIVE_FOR
        {
            return live;
        }
        let response = self
            .http
            .get(format!("{}/v1/apps/{app}", self.apps_url))
            .send()
            .await;
        let live = match response {
            Ok(r) if r.status() == StatusCode::NOT_FOUND => false,
            Ok(r) if r.status().is_success() => {
                r.json::<serde_json::Value>().await.is_ok_and(|v| {
                    v["published"] == true
                        && v["visibility"] == "public"
                        && v["deleted_at"].is_null()
                })
            }
            _ => return known.is_some_and(|(live, _)| live),
        };
        self.live
            .write()
            .await
            .insert(app.into(), (live, Instant::now()));
        live
    }

    /// The Carbon signed in to the developer site, when Silicon Apps lets them publish for `app`.
    async fn developer(&self, headers: &HeaderMap, app: &str) -> Result<Developer, ApiError> {
        let token = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Developer "))
            .filter(|t| !t.is_empty() && t.len() <= 16_384)
            .ok_or_else(|| {
                error(
                    StatusCode::UNAUTHORIZED,
                    "sign in on developers.teamofsilicons.com",
                )
            })?;
        let get = |url: String| self.http.get(url).bearer_auth(token).send();
        let info: serde_json::Value = match get(format!("{}/v1/userinfo", self.accounts_url)).await
        {
            Ok(r) if r.status().is_success() => r.json().await.unwrap_or_default(),
            Ok(r) if r.status() == StatusCode::UNAUTHORIZED => {
                return Err(error(StatusCode::UNAUTHORIZED, "sign in again"));
            }
            _ => {
                return Err(error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Silicon Accounts could not check the sign-in",
                ));
            }
        };
        let uuid = info["sub"].as_str().unwrap_or_default();
        let id = info["id"].as_str().unwrap_or_default();
        if uuid.is_empty()
            || !valid_account_id(id)
            || info["membership_id"].as_str() != Some(&format!("developer:{uuid}"))
        {
            return Err(error(
                StatusCode::UNAUTHORIZED,
                "the sign-in must come from developers.teamofsilicons.com",
            ));
        }
        let view: serde_json::Value = match get(format!("{}/v1/apps/{app}", self.apps_url)).await {
            Ok(r) if r.status().is_success() => r.json().await.unwrap_or_default(),
            Ok(r) if r.status() == StatusCode::NOT_FOUND => {
                return Err(error(
                    StatusCode::NOT_FOUND,
                    format!("Silicon Apps has no app {app}"),
                ));
            }
            _ => {
                return Err(error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Silicon Apps could not check who may publish for this app",
                ));
            }
        };
        if view["permissions"]["publish"] != true {
            return Err(error(
                StatusCode::FORBIDDEN,
                format!("you cannot publish for {app}; ask its admin for publishing access"),
            ));
        }
        Ok(Developer {
            id: id.into(),
            uuid: uuid.into(),
        })
    }
}

pub struct Developer {
    pub id: String,
    pub uuid: String,
}

/// Drops the items of apps no one can use.
pub(crate) async fn usable<T>(s: &AppState, items: Vec<T>, id: impl Fn(&T) -> &str) -> Vec<T> {
    let mut shown = Vec::with_capacity(items.len());
    for item in items {
        if !hidden(s, id(&item)).await {
            shown.push(item);
        }
    }
    shown
}
pub(crate) async fn hidden(s: &AppState, id: &str) -> bool {
    match app_of(id) {
        Some(app) => !s.platform.live(app).await,
        None => false,
    }
}

fn app_path(app: &str) -> Result<(), ApiError> {
    if valid_app(app) {
        Ok(())
    } else {
        Err(error(StatusCode::BAD_REQUEST, "not an app id"))
    }
}
fn belongs(id: &str, app: &str) -> Result<(), ApiError> {
    if app_of(id) == Some(app) {
        Ok(())
    } else {
        Err(error(
            StatusCode::BAD_REQUEST,
            format!("{app} publishes under its own name, like i:{app}.cat"),
        ))
    }
}

/// Everything the app has published, shown or not, and whether people can see it.
pub async fn items(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(app): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    app_path(&app)?;
    s.platform.developer(&headers, &app).await?;
    let mine = |id: &str| app_of(id) == Some(app.as_str());
    let blocks: Vec<_> = s
        .blocks
        .read()
        .await
        .values()
        .filter(|entry| mine(&entry.block.id))
        .map(|entry| entry.block.clone())
        .collect();
    let starters: Vec<_> = s
        .starters
        .read()
        .await
        .values()
        .filter(|x| mine(&x.id))
        .cloned()
        .collect();
    Ok(Json(
        json!({"app":app,"live":s.platform.live(&app).await,"blocks":blocks,"starters":starters}),
    ))
}

pub async fn publish_block(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(app): Path<String>,
    Json(mut input): Json<PublishBlock>,
) -> Result<(StatusCode, Json<silicon_starter_core::blocks::Block>), ApiError> {
    app_path(&app)?;
    belongs(
        &canonical_id(&input.id).map_err(|e| error(StatusCode::BAD_REQUEST, e))?,
        &app,
    )?;
    let developer = s.platform.developer(&headers, &app).await?;
    // An app's items are for anyone who uses the app.
    input.visibility = Some(Visibility::Public);
    blocks::store(&s, input, Publisher::Developer(&developer)).await
}

pub async fn create_starter(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(app): Path<String>,
    Json(mut input): Json<CreateStarter>,
) -> Result<(StatusCode, Json<Starter>), ApiError> {
    app_path(&app)?;
    let id = new_starter_id(&input.id).map_err(|e| error(StatusCode::BAD_REQUEST, e))?;
    belongs(&id, &app)?;
    let developer = s.platform.developer(&headers, &app).await?;
    input.visibility = Visibility::Public;
    insert_starter(&s, id, input, &developer.id, &developer.uuid).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;

    /// Stand-ins for Silicon Accounts and Silicon Apps. `ring` is live; `draft` is not published,
    /// so only its authors see it; on `other` the developer may not publish.
    async fn platform() -> String {
        let fake = Router::new()
            .route(
                "/v1/userinfo",
                get(|h: HeaderMap| async move {
                    let aud = match h.get("authorization").and_then(|v| v.to_str().ok()) {
                        Some("Bearer dev") => "developer",
                        _ => "starter",
                    };
                    Json(json!({"sub":"u1","id":"c:alice","membership_id":format!("{aud}:u1")}))
                }),
            )
            .route(
                "/v1/apps/{app}",
                get(|h: HeaderMap, Path(app): Path<String>| async move {
                    let author = h.contains_key("authorization");
                    match (app.as_str(), author) {
                        ("ring", _) | ("draft" | "other", true) => Json(json!({
                            "published": app == "ring", "visibility": "public", "deleted_at": null,
                            "permissions": {"publish": author && app != "other"},
                        }))
                        .into_response(),
                        _ => StatusCode::NOT_FOUND.into_response(),
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, fake).await.unwrap() });
        url
    }
    fn signed_in(token: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            "authorization",
            format!("Developer {token}").parse().unwrap(),
        );
        headers
    }
    fn block(id: &str, text: &str) -> PublishBlock {
        serde_json::from_value(json!({"id":id,"text":text})).unwrap()
    }

    #[tokio::test]
    async fn apps_publish_from_the_developer_site_and_show_while_usable() {
        let url = platform().await;
        let state = AppState {
            platform: Arc::new(Platform::new(&url, &url)),
            ..Default::default()
        };
        let publish = |app: &str, id: &str, token: &str| {
            publish_block(
                State(state.clone()),
                signed_in(token),
                Path(app.into()),
                Json(block(id, "isi cat:\n    model = fast\n")),
            )
        };
        // One .silicon file is packaged as isi.silicon.
        let (status, Json(cat)) = publish("ring", "i:ring.cat", "dev").await.unwrap();
        assert_eq!(
            (status, cat.owner.as_str()),
            (StatusCode::CREATED, "c:alice")
        );
        assert_eq!(
            publish("draft", "i:draft.cat", "dev").await.unwrap().0,
            StatusCode::CREATED
        );
        for (app, id, token, status) in [
            ("other", "i:other.cat", "dev", StatusCode::FORBIDDEN),
            ("ring", "i:ring.cat", "app-token", StatusCode::UNAUTHORIZED),
            ("ring", "i:cat", "dev", StatusCode::BAD_REQUEST),
            ("ring", "i:draft.cat", "dev", StatusCode::BAD_REQUEST),
            ("nobody", "i:nobody.cat", "dev", StatusCode::NOT_FOUND),
        ] {
            assert_eq!(publish(app, id, token).await.unwrap_err().0, status, "{id}");
        }
        let starter: CreateStarter = serde_json::from_value(json!({
            "id":"s:draft.desk","name":"Desk","yaml":"id = \"si:desk\"\n\nisi helper:\n    model = fast\n"
        }))
        .unwrap();
        let created = create_starter(
            State(state.clone()),
            signed_in("dev"),
            Path("draft".into()),
            Json(starter),
        );
        assert_eq!(created.await.unwrap().0, StatusCode::CREATED);

        // Everyone sees ring's cat; the draft app's items wait until people can use it.
        let Json(listed) = blocks::list(
            State(state.clone()),
            HeaderMap::new(),
            Query(ListQuery {
                q: None,
                owner: None,
                visibility: None,
            }),
        )
        .await;
        assert_eq!(
            listed.iter().map(|b| b.id.as_str()).collect::<Vec<_>>(),
            ["i:ring.cat"]
        );
        let hidden = blocks::show(
            State(state.clone()),
            HeaderMap::new(),
            Path("i:draft.cat".into()),
        );
        assert_eq!(hidden.await.err(), Some(StatusCode::NOT_FOUND));
        let desk = show(
            State(state.clone()),
            HeaderMap::new(),
            Path("s:draft.desk".into()),
        );
        assert_eq!(desk.await.err(), Some(StatusCode::NOT_FOUND));
        let Json(mine) = items(State(state.clone()), signed_in("dev"), Path("draft".into()))
            .await
            .unwrap();
        assert_eq!(mine["live"], false);
        assert_eq!(mine["blocks"][0]["id"], "i:draft.cat");
        assert_eq!(mine["starters"][0]["id"], "s:draft.desk");
    }
}
