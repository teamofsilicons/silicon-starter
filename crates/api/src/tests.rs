//! The routes, mostly on two servers that share only the database and the bucket.
use crate::{
    testing::{ALICE, BOB, another_copy, body, copies, downloads, headers, sql, state},
    *,
};
use chrono::DateTime;
use std::time::Duration;
use tokio::task::JoinSet;

type Refusal = (StatusCode, Json<serde_json::Value>);

fn id(id: &str) -> Path<String> {
    Path(id.into())
}
fn on(s: &AppState) -> State<AppState> {
    State(s.clone())
}
fn nothing() -> Query<HashMap<String, String>> {
    Query(HashMap::new())
}
async fn made(s: &AppState, name: &str, visibility: Visibility) -> Result<Starter, Refusal> {
    let input = CreateStarter {
        id: name.into(),
        name: "Grüße 🌱".into(),
        description: "made here".into(),
        visibility,
        yaml: silicon_starter_core::SEED_YAML.into(),
        tags: vec!["one".into(), "two".into()],
    };
    let (status, Json(starter)) = create(on(s), headers(ALICE), Json(input)).await?;
    assert_eq!(status, StatusCode::CREATED);
    Ok(starter)
}
fn bundle(bytes: &[u8]) -> Json<PushRequest> {
    Json(PushRequest {
        commit: "a".repeat(40),
        bundle_base64: BASE64.encode(bytes),
        yaml: silicon_starter_core::SEED_YAML.into(),
        message: String::new(),
    })
}
/// A starter of Alice with a pushed bundle.
pub(crate) async fn pushed(s: &AppState, name: &str, visibility: Visibility, bytes: &[u8]) {
    made(s, name, visibility).await.unwrap();
    let _ = push(on(s), headers(ALICE), id(name), bundle(bytes))
        .await
        .unwrap();
}
async fn released(s: &AppState, version: &str, notes: &str) -> authority::Result<Version> {
    let input = PublishRequest {
        selector: "a".repeat(40),
        version: version.into(),
        commit: None,
        notes: notes.into(),
    };
    publish(on(s), headers(ALICE), id("s.udd"), Json(input))
        .await
        .map(|Json(version)| version)
}
async fn gene(
    s: &AppState,
    account: &str,
    name: &str,
    text: &str,
) -> Result<silicon_starter_core::blocks::Block, Refusal> {
    let input = serde_json::from_value(json!({"id":name,"text":text})).unwrap();
    let (status, Json(block)) = blocks::publish(on(s), headers(account), Json(input)).await?;
    assert_eq!(status, StatusCode::CREATED);
    Ok(block)
}

#[tokio::test]
async fn what_one_copy_saves_the_other_has_at_once() {
    let (here, there) = copies().await;
    let first = made(&here, "s.udd", Visibility::Public).await.unwrap();
    let same = made(&there, "s.udd", Visibility::Public).await;
    let (status, Json(error)) = same.unwrap_err();
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(error["error"], "this starter name is already taken");
    made(&there, "s.a", Visibility::Private).await.unwrap();

    let Json(seen) = show(on(&there), HeaderMap::new(), id("s.udd"))
        .await
        .unwrap();
    assert_eq!(json!(seen), json!(first));
    let ids = |Json(list): Json<Vec<Starter>>| list.into_iter().map(|x| x.id).collect::<Vec<_>>();
    let query = || {
        Query(ListQuery {
            q: None,
            owner: None,
            visibility: None,
        })
    };
    let mine = list(on(&here), headers(ALICE), query()).await.unwrap();
    assert_eq!(ids(mine), ["s.a", "s.udd"]);
    let public = list(on(&here), headers(BOB), query()).await.unwrap();
    assert_eq!(ids(public), ["s.udd"]);

    for (s, who, stars) in [(&there, BOB, 1), (&here, BOB, 1), (&here, ALICE, 2)] {
        let Json(starred) = star(on(s), headers(who), id("s.udd")).await.unwrap();
        assert_eq!(starred.stars, stars);
    }
    let refused = push(on(&there), headers(BOB), id("s.udd"), bundle(b"other")).await;
    assert_eq!(refused.unwrap_err().0, StatusCode::FORBIDDEN);
    let _ = push(on(&here), headers(ALICE), id("s.udd"), bundle(b"\0bundle"))
        .await
        .unwrap();
    let (status, Json(copy)) = fork(on(&there), headers(BOB), id("s.udd")).await.unwrap();
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!((copy.stars, copy.owner.as_str()), (0, "c:bob"));
    for name in ["s.udd", &copy.id] {
        let answer = archive(on(&here), HeaderMap::new(), id(name), nothing())
            .await
            .unwrap();
        let got = body(answer).await;
        assert_eq!(got["bundle_base64"], BASE64.encode(b"\0bundle"));
        assert_eq!(got["commit"], "a".repeat(40));
        assert_eq!(downloads(&there, name).await, 1);
    }

    for (s, body) in [(&here, "first"), (&there, "second")] {
        let input = CreateDiscussion {
            body: body.into(),
            parent_id: None,
        };
        let _ = add_discussion(on(s), headers(BOB), id("s.udd"), Json(input))
            .await
            .unwrap();
    }
    let Json(thread) = discussions(on(&here), HeaderMap::new(), id("s.udd"))
        .await
        .unwrap();
    let bodies: Vec<_> = thread.iter().map(|d| d.body.as_str()).collect();
    assert_eq!(bodies, ["first", "second"]);
    let Json(none) = discussions(on(&here), HeaderMap::new(), id("s.gone"))
        .await
        .unwrap();
    assert!(none.is_empty());
}

#[tokio::test]
async fn a_version_is_published_once() {
    let (here, there) = copies().await;
    pushed(&here, "s.udd", Visibility::Private, b"bundle").await;
    let mut tries = JoinSet::new();
    for n in 0..12 {
        let s = if n % 2 == 0 { &here } else { &there }.clone();
        tries.spawn(async move { released(&s, "1.0", &format!("try {n}")).await });
    }
    let results = tries.join_all().await;
    let won: Vec<_> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
    assert_eq!(won.len(), 1);
    for lost in results.iter().filter_map(|r| r.as_ref().err()) {
        assert_eq!(lost.status, StatusCode::CONFLICT);
        assert_eq!(
            lost.value()["error"]["message"],
            "This release version is already published or superseded"
        );
    }
    // The same release again is the same release.
    let again = released(&there, "1.0", &won[0].notes).await.unwrap();
    assert_eq!(again.published_at, won[0].published_at);
    released(&here, "1.10", "").await.unwrap();
    assert!(released(&there, "1.9", "").await.is_err());
    let Json(versions) = versions(on(&there), headers(ALICE), id("s.udd"))
        .await
        .unwrap();
    let names: Vec<_> = versions.iter().map(|v| v.version.as_str()).collect();
    assert_eq!(names, ["1.0", "1.10"]);
}

#[tokio::test]
async fn many_requests_at_once_need_few_connections_and_all_count() {
    // Two connections per copy; see testing::copies.
    let (here, there) = copies().await;
    pushed(&here, "s.udd", Visibility::Public, &[7; 100_000]).await;
    gene(&here, ALICE, "g.docker", "# Docker").await.unwrap();
    let mut requests = JoinSet::new();
    for n in 0..60 {
        let s = if n % 2 == 0 { &here } else { &there }.clone();
        requests.spawn(async move {
            let _ = star(on(&s), headers(BOB), id("s.udd")).await.unwrap();
            let _ = archive(on(&s), headers(BOB), id("s.udd"), nothing())
                .await
                .unwrap();
            let _ = blocks::download(on(&s), headers(BOB), id("g.docker"), nothing())
                .await
                .unwrap();
            if n % 10 == 0 {
                let _ = push(on(&s), headers(ALICE), id("s.udd"), bundle(&[n; 1000]))
                    .await
                    .unwrap();
                gene(&s, ALICE, "g.docker", &format!("# Docker {n}"))
                    .await
                    .unwrap();
                let _ = fork(on(&s), headers(BOB), id("s.udd")).await.unwrap();
            }
        });
    }
    tokio::time::timeout(Duration::from_secs(60), requests.join_all())
        .await
        .expect("requests waited for each other");
    let Json(starter) = show(on(&here), HeaderMap::new(), id("s.udd"))
        .await
        .unwrap();
    // Sixty downloads, but one account.
    assert_eq!((starter.stars, starter.downloads), (1, 60));
    let block = block_records::find(&there.db, "g.docker").await.unwrap();
    assert_eq!(block.unwrap().downloads, 60);
    let versions = block_records::versions(&there.db, "g.docker")
        .await
        .unwrap();
    assert_eq!(versions.len(), 7);
}

#[tokio::test]
async fn a_download_without_its_file_is_not_counted() {
    let s = state().await;
    pushed(&s, "s.udd", Visibility::Public, b"bundle").await;
    gene(&s, ALICE, "g.docker", "# Docker").await.unwrap();
    sql(&s, "UPDATE starter_bundles SET sha256 = repeat('0', 64)").await;
    sql(&s, "UPDATE block_versions SET size = size + 1").await;
    let failed = archive(on(&s), HeaderMap::new(), id("s.udd"), nothing()).await;
    assert_eq!(failed.unwrap_err(), StatusCode::SERVICE_UNAVAILABLE);
    let failed = blocks::download(on(&s), HeaderMap::new(), id("g.docker"), nothing()).await;
    assert_eq!(failed.unwrap_err(), StatusCode::SERVICE_UNAVAILABLE);
    let failed = files(on(&s), HeaderMap::new(), id("s.udd")).await;
    assert_eq!(failed.err().unwrap().0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(downloads(&s, "s.udd").await, 0);
    let block = block_records::find(&s.db, "g.docker").await.unwrap();
    assert_eq!(block.unwrap().downloads, 0);
    // An empty bundle is no bundle.
    let _ = push(on(&s), headers(ALICE), id("s.udd"), bundle(b""))
        .await
        .unwrap();
    let failed = archive(on(&s), HeaderMap::new(), id("s.udd"), nothing()).await;
    assert_eq!(failed.unwrap_err(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_unchanged_starter_is_not_sent_again() {
    let s = state().await;
    pushed(&s, "s.udd", Visibility::Private, b"bundle").await;
    let ask = async |account: &str, known: Option<&str>, reference: Option<&str>| {
        let mut headers = headers(account);
        if let Some(known) = known {
            headers.insert("if-none-match", known.parse().unwrap());
        }
        let query = reference.map(|r| ("ref".to_owned(), r.to_owned()));
        archive(
            on(&s),
            headers,
            id("s.udd"),
            Query(query.into_iter().collect()),
        )
        .await
    };
    let full = ask(ALICE, None, None).await.unwrap();
    assert_eq!(full.status(), StatusCode::OK);
    let tag = full.headers()["etag"].to_str().unwrap().to_owned();
    assert_eq!(tag, format!("\"{}\"", "a".repeat(40)));
    assert_eq!(full.headers()["cache-control"], "no-store");
    // From now on the file is not needed: the bucket is not even asked.
    sql(&s, "UPDATE starter_bundles SET sha256 = repeat('0', 64)").await;
    for known in [tag.clone(), format!("\"other\", W/{tag}"), "*".into()] {
        let same = ask(ALICE, Some(&known), None).await.unwrap();
        assert_eq!(same.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(same.headers()["etag"], tag.as_str());
        let bytes = axum::body::to_bytes(same.into_body(), 9).await.unwrap();
        assert!(bytes.is_empty());
    }
    assert_eq!(downloads(&s, "s.udd").await, 1);
    // The permission comes first, and another version is another answer.
    let hidden = ask(BOB, Some(&tag), None).await;
    assert_eq!(hidden.unwrap_err(), StatusCode::NOT_FOUND);
    let gone = ask(ALICE, Some("*"), Some("9.9")).await;
    assert_eq!(gone.unwrap_err(), StatusCode::NOT_FOUND);
    let other = ask(ALICE, Some(&tag), Some(&"b".repeat(40))).await;
    assert_eq!(other.unwrap_err(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn times_come_back_with_all_their_digits() {
    let s = state().await;
    let mut starter = made(&s, "s.first", Visibility::Public).await.unwrap();
    for (n, text) in [
        "2026-12-26T01:02:03.123456789Z",
        "2026-12-26T01:02:03.120000001Z",
        "2026-12-26T01:02:03.120Z",
        "2026-12-26T01:02:03Z",
    ]
    .into_iter()
    .enumerate()
    {
        let time: DateTime<Utc> = text.parse().unwrap();
        // The text is the one the API serves.
        assert_eq!(json!(catalog::time_text(time)), json!(time));
        assert_eq!(catalog::time_text(time), text);
        starter.id = format!("s.time-{n}");
        starter.updated_at = time;
        assert!(catalog::create(&s.db, &starter).await.unwrap());
        let version = Version {
            version: "1.0".into(),
            commit: "a".repeat(40),
            notes: "🌱".into(),
            published_at: time,
        };
        let mut db = s.db.acquire().await.unwrap();
        catalog::record_release(&mut db, &starter.id, &version, None)
            .await
            .unwrap();
        drop(db);
        let Json(back) = show(on(&s), HeaderMap::new(), id(&starter.id))
            .await
            .unwrap();
        assert_eq!(json!(back), json!(starter));
        let Json(back) = versions(on(&s), HeaderMap::new(), id(&starter.id))
            .await
            .unwrap();
        assert_eq!(json!(back), json!([version]));
        assert_eq!(json!(back)[0]["published_at"], text);
    }
}

#[tokio::test]
async fn of_two_accounts_one_gets_a_new_block_name() {
    let (here, there) = copies().await;
    for n in 0..5 {
        let name = format!("g.name-{n}");
        let (one, two) = tokio::join!(
            gene(&here, ALICE, &name, "# Alice"),
            gene(&there, BOB, &name, "# Bob")
        );
        let (won, lost) = match (one, two) {
            (Ok(won), Err(lost)) | (Err(lost), Ok(won)) => (won, lost),
            (one, two) => panic!("{one:?} and {two:?}"),
        };
        assert_eq!(lost.0, StatusCode::CONFLICT);
        assert_eq!(
            lost.1.0["error"],
            "this name is already taken; only the owning account can publish it"
        );
        let saved = block_records::find(&here.db, &name).await.unwrap().unwrap();
        assert_eq!(json!(saved), json!(won));
        let versions = block_records::versions(&here.db, &name).await.unwrap();
        assert_eq!(versions.len(), 1);
        assert_eq!(versions[0].version, won.version);
    }
}

#[tokio::test]
async fn the_database_decides_about_a_block_name_even_without_a_lease() {
    let (here, there) = copies().await;
    let mut template = gene(&here, ALICE, "g.template", "# A").await.unwrap();
    template.visibility = Visibility::Private;
    for n in 0..5 {
        let mut tries = JoinSet::new();
        for (s, account) in [(&here, ALICE), (&there, BOB), (&here, BOB), (&there, ALICE)] {
            let (s, mut block) = (s.clone(), template.clone());
            block.id = format!("g.name-{n}");
            block.owner_uuid = account.into();
            tries.spawn(async move {
                let bytes = account.as_bytes().to_vec();
                let new = block_records::NewVersion {
                    version: silicon_starter_core::blocks::BlockVersion {
                        version: account.into(),
                        published_at: Utc::now(),
                    },
                    file: s.objects.put(Kind::Block, bytes).await.unwrap(),
                    search_text: account.into(),
                    embedding: Some(vec![0.5, -1.25]),
                    briefcase_entry: None,
                };
                let saved = block_records::save(&s.db, &block, Some(new)).await.unwrap();
                (account, matches!(saved, block_records::Saved::Published(_)))
            });
        }
        let results = tries.join_all().await;
        let name = format!("g.name-{n}");
        let owner = block_records::find(&here.db, &name)
            .await
            .unwrap()
            .unwrap()
            .owner_uuid;
        for (account, won) in results {
            assert_eq!(won, account == owner);
        }
        let versions = block_records::versions(&here.db, &name).await.unwrap();
        assert_eq!(versions.len(), 1);
        assert_eq!(versions[0].version, owner);
    }
}

#[tokio::test]
async fn blocks_keep_their_owner_visibility_and_history() {
    let (here, there) = copies().await;
    let first = gene(&here, ALICE, "g.docker", "# One").await.unwrap();
    let second = gene(&there, ALICE, "g.docker", "# Two").await.unwrap();
    // Going back to older content adds no version.
    let back = gene(&here, ALICE, "gene:docker", "# One").await.unwrap();
    assert_eq!(back.version, first.version);
    let Json(versions) = blocks::versions(on(&there), HeaderMap::new(), id("g.docker"))
        .await
        .unwrap();
    let versions: Vec<_> = versions.into_iter().map(|v| v.version).collect();
    assert_eq!(versions, [second.version, first.version]);
    assert!(gene(&there, BOB, "g.docker", "# Bob").await.is_err());
    let input = json!({"id":"g.docker","text":"# One","visibility":"private"});
    let input = Json(serde_json::from_value(input).unwrap());
    let refused = blocks::publish(on(&there), headers(ALICE), input).await;
    let (status, Json(error)) = refused.unwrap_err();
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        error["error"],
        "block visibility cannot change after publication"
    );

    pushed(&here, "s.docker", Visibility::Public, b"bundle").await;
    let query = || {
        Query(SearchQuery {
            q: Some("ONE".into()),
        })
    };
    let Json(found) = search(on(&there), HeaderMap::new(), query()).await.unwrap();
    let ids: Vec<_> = found.iter().map(|x| x["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["g.docker", "s.docker"], "by its text, by its tag");
}

fn renamed(event: &str, name: &str, at: &str) -> serde_json::Value {
    json!({"app_id":app_id(),"event_id":event,"type":"account.id_changed","occurred_at":at,
        "data":{"uuid":ALICE,"new_id":name}})
}
#[tokio::test]
async fn a_message_from_accounts_counts_once_and_an_older_one_never_wins() {
    let (here, there) = copies().await;
    made(&here, "s.udd", Visibility::Public).await.unwrap();
    gene(&here, ALICE, "g.docker", "# Docker").await.unwrap();
    let input = CreateDiscussion {
        body: "hello".into(),
        parent_id: None,
    };
    let _ = add_discussion(on(&here), headers(ALICE), id("s.udd"), Json(input))
        .await
        .unwrap();
    let names = async || {
        let Json(starter) = show(on(&there), HeaderMap::new(), id("s.udd"))
            .await
            .unwrap();
        let block = block_records::find(&there.db, "g.docker").await.unwrap();
        let thread = catalog::discussions(&there.db, "s.udd").await.unwrap();
        [
            starter.owner,
            block.unwrap().owner,
            thread[0].author.clone(),
        ]
    };
    let done = Ok(StatusCode::NO_CONTENT);
    let newest = "2026-12-26T01:02:03.000000009Z";
    // Both copies get the same message at the same time.
    let event = renamed("1", "c:alice-new", newest);
    let (one, two) = tokio::join!(
        events::handle(&here, &event),
        events::handle(&there, &event)
    );
    assert_eq!((one, two), (done, done));
    assert_eq!(names().await, ["c:alice-new"; 3]);
    // The same id again changes nothing, whatever it says.
    let repeat = renamed("1", "c:somebody", "2027-01-01T00:00:00Z");
    assert_eq!(events::handle(&there, &repeat).await, done);
    // An older change arrives late, then one a billionth of a second newer.
    let late = renamed("2", "c:alice-old", "2026-12-26T01:02:03.000000008Z");
    assert_eq!(events::handle(&there, &late).await, done);
    assert_eq!(names().await, ["c:alice-new"; 3]);
    let next = renamed("3", "c:alice-next", "2026-12-26T01:02:03.000000010Z");
    assert_eq!(events::handle(&here, &next).await, done);
    assert_eq!(names().await, ["c:alice-next"; 3]);
    // A message that cannot be read is not remembered, so a corrected one still counts.
    let mut broken = renamed("4", "c:alice-last", "yesterday");
    assert_eq!(
        events::handle(&here, &broken).await,
        Err(StatusCode::BAD_REQUEST)
    );
    broken["occurred_at"] = json!("2026-12-27T00:00:00Z");
    assert_eq!(events::handle(&here, &broken).await, done);
    assert_eq!(names().await, ["c:alice-last"; 3]);
    let mut foreign = renamed("5", "c:alice-foreign", "2026-12-28T00:00:00Z");
    foreign["app_id"] = json!("another");
    assert_eq!(
        events::handle(&here, &foreign).await,
        Err(StatusCode::FORBIDDEN)
    );
}

#[tokio::test]
async fn old_message_ids_are_forgotten_only_after_their_time() {
    let s = state().await;
    sql(&s, "INSERT INTO account_events VALUES ('old', now() - interval '91 days'), ('young', now() - interval '89 days')").await;
    events::handle(&s, &renamed("new", "c:alice", "2026-12-26T00:00:00Z"))
        .await
        .unwrap();
    let left: Vec<String> =
        sqlx::query_scalar("SELECT event_id FROM account_events ORDER BY event_id")
            .fetch_all(&s.db)
            .await
            .unwrap();
    assert_eq!(left, ["new", "young"]);
}

#[tokio::test]
async fn text_that_postgres_cannot_hold_is_refused_and_not_retried() {
    let s = state().await;
    let seen = show(on(&s), HeaderMap::new(), id("s.\0")).await;
    assert_eq!(seen.unwrap_err(), StatusCode::NOT_FOUND);
    made(&s, "s.udd", Visibility::Private).await.unwrap();
    let refused = released(&s, "1.0", "a\0b").await.unwrap_err();
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let input = CreateDiscussion {
        body: "a\0b".into(),
        parent_id: None,
    };
    let refused = add_discussion(on(&s), headers(ALICE), id("s.udd"), Json(input)).await;
    assert_eq!(refused.unwrap_err(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_server_without_its_database_says_so() {
    let mut s = state().await;
    let (status, _) = service::ready(on(&s)).await;
    assert_eq!(status, StatusCode::OK);
    made(&s, "s.udd", Visibility::Public).await.unwrap();
    s.db = another_copy(&s.db, 1);
    s.db.close().await;
    let (status, _) = service::ready(on(&s)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    // Saving did not work, and nobody is told that it did.
    let failed = made(&s, "s.other", Visibility::Public).await;
    assert_eq!(failed.unwrap_err().0, StatusCode::SERVICE_UNAVAILABLE);
    let failed = discussions(on(&s), HeaderMap::new(), id("s.udd")).await;
    assert_eq!(failed.err().unwrap(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn a_server_stops_without_losing_a_request() {
    let s = state().await;
    pushed(&s, "s.udd", Visibility::Public, b"bundle").await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(service::serve(
        listener,
        s.clone(),
        async { drop(stopped.await) },
        Duration::from_secs(1),
        Duration::from_secs(20),
    ));
    let ask = async |path: &str| {
        // A new connection each time, like a health check.
        let answer = reqwest::get(format!("{address}{path}")).await?;
        Ok::<_, reqwest::Error>(answer.status().as_u16())
    };
    assert_eq!(ask("/readyz").await.unwrap(), 200);
    // A download that has to wait for its record.
    let mut other = s.db.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM starters FOR UPDATE")
        .execute(&mut *other)
        .await
        .unwrap();
    let running = format!("{address}/api/v1/starters/s.udd/download");
    let running = tokio::spawn(reqwest::Client::new().get(running).send());
    tokio::time::sleep(Duration::from_millis(300)).await;
    stop.send(()).unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(ask("/readyz").await.unwrap(), 503);
    assert_eq!(ask("/healthz").await.unwrap(), 200);
    assert_eq!(ask("/api/v1/starters/s.udd").await.unwrap(), 200);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(ask("/healthz").await.is_err());
    assert!(!running.is_finished() && !server.is_finished());
    other.rollback().await.unwrap();
    assert_eq!(running.await.unwrap().unwrap().status().as_u16(), 200);
    server.await.unwrap().unwrap();
    assert_eq!(downloads(&s, "s.udd").await, 1);
}

#[tokio::test]
async fn a_request_that_hangs_does_not_keep_the_server() {
    let s = state().await;
    pushed(&s, "s.udd", Visibility::Public, b"bundle").await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let mut other = s.db.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM starters FOR UPDATE")
        .execute(&mut *other)
        .await
        .unwrap();
    let hanging = tokio::spawn(reqwest::get(format!(
        "{address}/api/v1/starters/s.udd/download"
    )));
    service::serve(
        listener,
        s.clone(),
        tokio::time::sleep(Duration::from_millis(300)),
        Duration::from_millis(100),
        Duration::from_secs(1),
    )
    .await
    .unwrap();
    assert!(!hanging.is_finished());
}

#[tokio::test]
async fn long_answers_are_compressed_for_those_who_can_read_them() {
    let s = state().await;
    pushed(&s, "s.udd", Visibility::Public, b"bundle").await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let app = router(s.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let get = async |path: &str, accepts: &str| {
        let request = s.http.get(format!("{address}{path}"));
        request
            .header("accept-encoding", accepts)
            .send()
            .await
            .unwrap()
    };
    for (path, accepts, packed) in [
        ("/v1/starters", "gzip, br", true),
        ("/v1/starters", "identity", false),
        ("/v1/starters/s.udd/archive", "gzip", true),
        ("/v1/auth/session", "gzip", false),
    ] {
        let answer = get(path, accepts).await;
        assert_eq!(answer.status(), 200, "{path}");
        let encoding = answer.headers().get("content-encoding");
        assert_eq!(encoding.is_some_and(|e| e == "gzip"), packed, "{path}");
    }
}

#[tokio::test]
async fn legacy_starter_routes_keep_content_history_and_privacy() {
    let state = state().await;
    let now = Utc::now();
    let old = "alice.udd";
    let starter = Starter {
        id: "s.udd".into(),
        name: "s.udd".into(),
        description: "fixture".into(),
        owner: "c:alice".into(),
        owner_uuid: Uuid::new_v4().to_string(),
        visibility: Visibility::Public,
        version: "1.0".into(),
        downloads: 7,
        stars: 3,
        updated_at: now,
        tags: vec![],
        yaml: silicon_starter_core::SEED_YAML.into(),
    };
    let commit = "a".repeat(40);
    crate::testing::keep(&state, json!({
        "starters":{"s.udd":starter},
        "starter_aliases":{old:"s.udd"},
        "versions":{"s.udd":[{"version":"1.0","commit":commit,"notes":"release","published_at":now}]},
        "bundles":{"s.udd":BASE64.encode(b"original bundle")},
        "bundle_commits":{"s.udd":commit},
        "discussions":{"s.udd":[{"id":"discussion","starter_id":"s.udd","parent_id":null,"author":"c:alice","body":"hello","created_at":now}]}
    })).await;
    for id in [old, "s.udd"] {
        assert_eq!(
            archive(
                State(state.clone()),
                HeaderMap::new(),
                Path(id.into()),
                Query(HashMap::from([("ref".into(), "missing-release".into())]))
            )
            .await
            .unwrap_err(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(downloads(&state, "s.udd").await, 7);
    }
    // Only the commit is left, as in some old records.
    let bundle = catalog::bundle(&state.db, "s.udd").await.unwrap();
    sql(
        &state,
        "UPDATE starter_bundles SET sha256 = NULL, size = NULL",
    )
    .await;
    for id in [old, "s.udd"] {
        assert_eq!(
            archive(
                State(state.clone()),
                HeaderMap::new(),
                Path(id.into()),
                Query(HashMap::new())
            )
            .await
            .unwrap_err(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(downloads(&state, "s.udd").await, 7);
    }
    let file = bundle.file.unwrap();
    sqlx::query("UPDATE starter_bundles SET sha256 = $1, size = $2")
        .bind(file.sha256)
        .bind(file.size)
        .execute(&state.db)
        .await
        .unwrap();
    for id in [old, "s.udd"] {
        let Json(starter) = show(State(state.clone()), HeaderMap::new(), Path(id.into()))
            .await
            .unwrap();
        assert_eq!(starter.id, "s.udd");
        assert_eq!(starter.stars, 3);
        let Json(history) = versions(State(state.clone()), HeaderMap::new(), Path(id.into()))
            .await
            .unwrap();
        assert_eq!(history[0].notes, "release");
        let Json(threads) = discussions(State(state.clone()), HeaderMap::new(), Path(id.into()))
            .await
            .unwrap();
        assert_eq!(threads[0].starter_id, "s.udd");
        let answer = archive(
            State(state.clone()),
            HeaderMap::new(),
            Path(id.into()),
            Query(HashMap::new()),
        )
        .await
        .unwrap();
        let download = body(answer).await;
        assert_eq!(download["id"], "s.udd");
        assert_eq!(download["bundle_base64"], BASE64.encode(b"original bundle"));
    }
    assert_eq!(downloads(&state, "s.udd").await, 9);
    sql(&state, "UPDATE starters SET visibility = 'private'").await;
    for id in [old, "s.udd"] {
        assert_eq!(
            show(State(state.clone()), HeaderMap::new(), Path(id.into()))
                .await
                .unwrap_err(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            archive(
                State(state.clone()),
                HeaderMap::new(),
                Path(id.into()),
                Query(HashMap::new())
            )
            .await
            .unwrap_err(),
            StatusCode::NOT_FOUND
        );
        let Json(threads) = discussions(State(state.clone()), HeaderMap::new(), Path(id.into()))
            .await
            .unwrap();
        assert!(threads.is_empty());
    }
    assert_eq!(downloads(&state, "s.udd").await, 9);
}

#[tokio::test]
async fn legacy_block_routes_share_payload_downloads_and_privacy() {
    let state = state().await;
    let now = Utc::now();
    let text = "# Original gene";
    let version = silicon_starter_core::blocks::content_hash(text.as_bytes());
    crate::testing::keep(&state, json!({"blocks":{"g.docker":{
        "block":{"id":"g.docker","kind":"gene","name":"Docker","description":"fixture","owner":"c:alice","owner_uuid":Uuid::new_v4(),"visibility":"public","version":version,"downloads":4,"updated_at":now},
        "versions":[{"version":version,"published_at":now,"content_base64":BASE64.encode(text),"search_text":text,"embedding":null,"briefcase_entry":null}]
    }}})).await;
    for id in ["gene:docker", "g.docker"] {
        let Json(block) = blocks::show(State(state.clone()), HeaderMap::new(), Path(id.into()))
            .await
            .unwrap();
        assert_eq!(block.id, "g.docker");
        let Json(download) = blocks::download(
            State(state.clone()),
            HeaderMap::new(),
            Path(format!("{id}@{version}")),
            Query(HashMap::new()),
        )
        .await
        .unwrap();
        assert_eq!(download["id"], "g.docker");
        assert_eq!(download["text"], text);
    }
    let block = block_records::find(&state.db, "g.docker").await.unwrap();
    assert_eq!(block.unwrap().downloads, 6);
    sql(&state, "UPDATE blocks SET visibility = 'private'").await;
    for id in ["gene:docker", "g.docker"] {
        assert_eq!(
            blocks::show(State(state.clone()), HeaderMap::new(), Path(id.into()))
                .await
                .unwrap_err(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            blocks::download(
                State(state.clone()),
                HeaderMap::new(),
                Path(id.into()),
                Query(HashMap::new())
            )
            .await
            .unwrap_err(),
            StatusCode::NOT_FOUND
        );
    }
}
