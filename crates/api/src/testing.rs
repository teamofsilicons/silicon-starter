//! What tests share: servers on a database of their own, made-up people, and old records.
use crate::{
    AppState,
    auth::SessionTokens,
    block_records::{self, NewVersion},
    catalog,
    db::test_pool,
    namespaces,
    objects::{Kind, Objects, Stored},
    seal::Sealer,
};
use axum::http::HeaderMap;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde::Deserialize;
use serde_json::{Value, json};
use silicon_starter_core::{
    Discussion, Starter, Version,
    blocks::{Block, BlockVersion},
};
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::{collections::HashMap, sync::Arc};

pub(crate) const ALICE: &str = "11111111-1111-4111-8111-111111111111";
pub(crate) const BOB: &str = "22222222-2222-4222-8222-222222222222";

/// The same database, as another copy of the server sees it.
pub(crate) fn another_copy(db: &PgPool, connections: u32) -> PgPool {
    PgPoolOptions::new()
        .max_connections(connections)
        .connect_lazy_with((*db.connect_options()).clone())
}
/// A signed-in account. The made-up Accounts reads the uuid from the token.
pub(crate) fn person(uuid: &str) -> SessionTokens {
    let id = if uuid == ALICE { "c:alice" } else { "c:bob" };
    SessionTokens {
        access_token: uuid.into(),
        refresh_token: "sar_test".into(),
        access_expires_at: i64::MAX,
        expires_at: i64::MAX,
        actor: json!({"uuid":uuid,"id":id,"kind":"carbon"}),
        context_id: format!("context-{uuid}"),
    }
}
/// What this account's requests carry.
pub(crate) fn headers(uuid: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    let context = format!("context-{uuid}");
    let key = uuid::Uuid::new_v4().to_string();
    for (name, value) in [
        ("x-starter-session", uuid),
        ("x-starter-context", &context),
        ("idempotency-key", &key),
    ] {
        headers.insert(name, value.parse().unwrap());
    }
    headers
}
fn on(db: PgPool, objects: Objects) -> AppState {
    let mut state = AppState::new(db, objects, Sealer::new([7; 32]));
    let people = [ALICE, BOB].map(|uuid| (uuid.to_owned(), person(uuid)));
    state.signed_in = Arc::new(HashMap::from(people));
    state
}
pub(crate) async fn state() -> AppState {
    on(test_pool().await, Objects::memory())
}
/// Two servers that share nothing but the database and the bucket. Each has two connections, so a
/// request that holds one while it waits for another would show.
pub(crate) async fn copies() -> (AppState, AppState) {
    let (db, objects) = (test_pool().await, Objects::memory());
    (
        on(another_copy(&db, 2), objects.clone()),
        on(another_copy(&db, 2), objects),
    )
}
pub(crate) async fn body(answer: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(answer.into_body(), usize::MAX);
    serde_json::from_slice(&bytes.await.unwrap()).unwrap()
}
pub(crate) async fn sql(s: &AppState, statement: &'static str) {
    sqlx::query(statement).execute(&s.db).await.unwrap();
}
pub(crate) async fn downloads(s: &AppState, id: &str) -> u64 {
    catalog::starter(&s.db, id)
        .await
        .unwrap()
        .unwrap()
        .downloads
}

/// Saves a snapshot of the former server, as `move-data` would.
pub(crate) async fn keep(s: &AppState, snapshot: Value) {
    fn part<T: for<'a> Deserialize<'a>>(snapshot: &Value, name: &str) -> HashMap<String, T> {
        serde_json::from_value(snapshot.get(name).cloned().unwrap_or(json!({}))).unwrap()
    }
    #[derive(Deserialize)]
    struct OldBlock {
        block: Block,
        versions: Vec<OldVersion>,
    }
    #[derive(Deserialize)]
    struct OldVersion {
        #[serde(flatten)]
        version: BlockVersion,
        content_base64: String,
        search_text: String,
    }
    let snapshot = namespaces::migrate(snapshot).unwrap();
    for starter in part::<Starter>(&snapshot, "starters").values() {
        assert!(catalog::create(&s.db, starter).await.unwrap());
    }
    for (alias, id) in part::<String>(&snapshot, "starter_aliases") {
        sqlx::query("INSERT INTO starter_aliases VALUES ($1,$2)")
            .bind(alias)
            .bind(id)
            .execute(&s.db)
            .await
            .unwrap();
    }
    for (id, versions) in part::<Vec<Version>>(&snapshot, "versions") {
        let mut db = s.db.acquire().await.unwrap();
        for version in versions {
            assert!(
                catalog::record_release(&mut db, &id, &version, None)
                    .await
                    .unwrap()
            );
        }
    }
    for (id, commit) in part::<String>(&snapshot, "bundle_commits") {
        sqlx::query("INSERT INTO starter_bundles (starter_id, commit_id) VALUES ($1,$2)")
            .bind(id)
            .bind(commit)
            .execute(&s.db)
            .await
            .unwrap();
    }
    for (id, bundle) in part::<String>(&snapshot, "bundles") {
        let Stored { sha256, size } = s
            .objects
            .put(Kind::Bundle, BASE64.decode(bundle).unwrap())
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO starter_bundles (starter_id, sha256, size) VALUES ($1,$2,$3)
             ON CONFLICT (starter_id) DO UPDATE SET sha256 = $2, size = $3",
        )
        .bind(id)
        .bind(sha256)
        .bind(size)
        .execute(&s.db)
        .await
        .unwrap();
    }
    for discussions in part::<Vec<Discussion>>(&snapshot, "discussions").values() {
        for discussion in discussions {
            catalog::add_discussion(&s.db, discussion).await.unwrap();
        }
    }
    for (id, old) in part::<OldBlock>(&snapshot, "blocks") {
        for old_version in old.versions {
            let bytes = BASE64.decode(old_version.content_base64).unwrap();
            let new = NewVersion {
                version: old_version.version,
                file: s.objects.put(Kind::Block, bytes).await.unwrap(),
                search_text: old_version.search_text,
                embedding: None,
                briefcase_entry: None,
            };
            block_records::save(&s.db, &old.block, Some(new))
                .await
                .unwrap();
        }
        sqlx::query("UPDATE blocks SET downloads = $2 WHERE id = $1")
            .bind(id)
            .bind(old.block.downloads as i64)
            .execute(&s.db)
            .await
            .unwrap();
    }
}
