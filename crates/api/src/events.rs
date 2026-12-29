//! What Silicon Accounts tells: an account has a new public id. It pushes its events over one
//! connection that this server opens, and keeps what was not confirmed. The webhook brings the same
//! events and stays until every app setting has moved.
//!
//! Sign-outs are not here: the token checker in accounts.rs hears them by itself.
use crate::{AppState, app_id, auth, catalog};
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
};
use chrono::{DateTime, Utc};
use serde_json::Value;
use silicon_accounts_client::{EventFeed, EventReceiver, Received};
use std::time::Duration;
use uuid::Uuid;

/// All copies share the database, so they share this name: each event is needed once.
const RECEIVER: &str = "starter";
/// Until somebody has set up the event stream for Starter, Accounts refuses. The webhook still works.
const REFUSED_PAUSE: Duration = Duration::from_secs(300);

/// Never ends. An event that is being saved when the server stops comes again.
pub(crate) async fn receive(s: AppState) {
    let accounts = match s.auth.accounts().await {
        Ok(accounts) => accounts,
        Err(error) => return tracing::warn!(error, "account events are off"),
    };
    let receiver = EventReceiver::new(
        accounts.client.clone(),
        &accounts.app_id,
        accounts.secret(),
        EventFeed::AccountEvents,
        RECEIVER,
    );
    loop {
        let refused = receiver
            .run(|received| async {
                let saved = match received {
                    Received::Event(event) => save(&s, &event.data).await,
                    Received::Reset => read_names(&s).await,
                    _ => Ok(()),
                };
                if saved.is_err() {
                    tracing::warn!("an account event was not saved; it comes again");
                }
                saved
            })
            .await;
        tracing::warn!(
            code = refused.code(),
            "Silicon Accounts does not send events here; the webhook still does"
        );
        tokio::time::sleep(REFUSED_PAUSE).await;
    }
}
/// An error means: send it again. An event that cannot be read would never become better.
async fn save(s: &AppState, event: &Value) -> Result<(), StatusCode> {
    match handle(s, event).await {
        Err(status) if status.is_client_error() => {
            tracing::error!("Silicon Accounts sent an event that cannot be read");
            Ok(())
        }
        done => done.map(|_| ()),
    }
}
/// Events may be missing, so the public ids of all who own something are read once.
async fn read_names(s: &AppState) -> Result<(), StatusCode> {
    let failed = |_| StatusCode::SERVICE_UNAVAILABLE;
    let accounts = s.auth.accounts().await.map_err(failed)?;
    for account_uuid in catalog::owners(&s.db).await? {
        let asked = Utc::now();
        let id = match accounts.app().user(&account_uuid).await {
            Ok(user) => user.id,
            // Gone, or no longer Starter's business: what is shown stays as it is.
            Err(error) if matches!(error.status(), Some(403 | 404 | 410)) => continue,
            Err(_) => return Err(StatusCode::SERVICE_UNAVAILABLE),
        };
        if let Some(id) = id.filter(|id| auth::valid_account_id(id)) {
            let mut tx = s.db.begin().await.map_err(catalog::Failed::from)?;
            catalog::rename_account(&mut tx, &account_uuid, &id, asked).await?;
            tx.commit().await.map_err(catalog::Failed::from)?;
        }
    }
    Ok(())
}

pub(crate) async fn webhook(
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
    let Ok(event) = serde_json::from_slice::<Value>(&body) else {
        return StatusCode::BAD_REQUEST;
    };
    handle(&s, &event).await.unwrap_or_else(|status| status)
}
/// Everything one message changes is saved together with its id, or nothing is.
pub(crate) async fn handle(s: &AppState, event: &Value) -> Result<StatusCode, StatusCode> {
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
    // The end of a sign-in is not taken from here: a late message could end a newer one.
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
            .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Visibility,
        auth::tests::{Fake, key},
        testing::{ALICE, sql, state},
        tests::pushed,
    };
    use serde_json::json;

    async fn soon(what: &str, mut done: impl AsyncFnMut() -> bool) {
        for _ in 0..200 {
            if done().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{what} did not happen");
    }
    fn renamed(id: &str) -> Value {
        json!({
            "app_id":"starter","event_id":Uuid::new_v4(),"type":"account.id_changed",
            "occurred_at":Utc::now(),"data":{"uuid":ALICE,"new_id":id},
        })
    }

    #[tokio::test]
    async fn a_new_name_arrives_also_when_the_server_was_away() {
        let fake = Fake::start().await;
        let mut s = state().await;
        s.auth = std::sync::Arc::new(fake.copy(&s.db));
        pushed(&s, "s.udd", Visibility::Public, b"x").await;
        let owner = async || {
            let starter = catalog::starter(&s.db, "s.udd").await.unwrap();
            starter.unwrap().owner
        };
        // Accounts knows nothing about this receiver, so the names are read once.
        fake.change(|says| says.name = "c:alice-before".into());
        let server = tokio::spawn(receive(s.clone()));
        soon("the first look", async || owner().await == "c:alice-before").await;
        fake.tell("account_events", renamed("c:alice-two"));
        soon("a new name", async || owner().await == "c:alice-two").await;
        soon("a confirmation", async || fake.waiting(RECEIVER) == 0).await;

        // The server is away, and Accounts keeps what happens.
        server.abort();
        let _ = server.await;
        fake.tell("account_events", json!({"app_id":"starter","type":"new"}));
        fake.tell("account_events", renamed("c:alice-three"));
        assert_eq!(owner().await, "c:alice-two");
        let server = tokio::spawn(receive(s.clone()));
        soon("the missed name", async || owner().await == "c:alice-three").await;
        soon("a confirmation", async || fake.waiting(RECEIVER) == 0).await;

        // The database does not answer: nothing is confirmed, and it comes again.
        sql(&s, "ALTER TABLE account_events RENAME TO away").await;
        fake.tell("account_events", renamed("c:alice-four"));
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(fake.waiting(RECEIVER), 1);
        sql(&s, "ALTER TABLE away RENAME TO account_events").await;
        soon("the saved name", async || owner().await == "c:alice-four").await;
        server.abort();
    }

    #[tokio::test]
    async fn a_sign_out_arrives_also_when_the_server_was_away() {
        let fake = Fake::start().await;
        let db = crate::db::test_pool().await;
        let (one, two) = (fake.copy(&db), fake.copy(&db));
        let id = one.login("slt_a", Some(&key()), None).await.unwrap();
        for auth in [&one, &two] {
            assert!(auth.get(&id).await.unwrap().is_some());
        }
        soon("both listen", async || fake.streams("sign_outs") == 2).await;
        // From the answer after that on, nobody asks again.
        for auth in [&one, &two] {
            auth.get_live(&id).await.unwrap();
        }
        let asked = fake.asked();
        for _ in 0..50 {
            assert!(one.get(&id).await.unwrap().is_some());
            assert!(two.get(&id).await.unwrap().is_some());
        }
        assert_eq!(fake.asked(), asked);

        // The connection breaks. The person signs out meanwhile, and is still known for a while.
        fake.change(|says| says.deaf = true);
        soon("the break", async || fake.streams("sign_outs") == 0).await;
        fake.sign_out();
        assert!(two.get(&id).await.unwrap().is_some());
        // But nothing can be changed any more, and it is over as soon as the connection is back.
        fake.change(|says| says.deaf = false);
        soon("the missed sign-out", async || {
            two.get(&id).await.unwrap().is_none()
        })
        .await;
        assert!(one.get(&id).await.unwrap().is_none());

        // The same while no copy runs at all.
        let id = one.login("slt_b", Some(&key()), None).await.unwrap();
        assert!(one.get(&id).await.unwrap().is_some());
        drop((one, two));
        fake.sign_out();
        let later = fake.copy(&db);
        assert!(later.get(&id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn without_accounts_nobody_is_signed_out_and_nothing_is_changed() {
        let fake = Fake::start().await;
        let db = crate::db::test_pool().await;
        let (known, new) = (fake.copy(&db), fake.copy(&db));
        let id = known.login("slt_a", Some(&key()), None).await.unwrap();
        assert!(known.get(&id).await.unwrap().is_some());
        fake.change(|says| says.down = true);
        // Who is known here goes on reading. Nobody else is told to sign in again.
        assert!(known.get(&id).await.unwrap().is_some());
        assert!(known.get_live(&id).await.is_err());
        assert!(new.get(&id).await.is_err());
        fake.change(|says| says.down = false);
        // Unknown signing keys are asked for again after three seconds.
        soon("Accounts is back", async || {
            new.get(&id).await.is_ok_and(|tokens| tokens.is_some())
        })
        .await;
    }
}
