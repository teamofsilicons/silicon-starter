use super::{
    former::{self, *},
    old::{AUTH_FILE, DATABASE, FEATURES_FILE, OWNERS},
    *,
};
use crate::objects::Kind as Place;
use serde_json::Value;
use std::{collections::BTreeMap, fs};
use uuid::Uuid;

impl World {
    async fn go(&self) -> Result<Vec<String>, String> {
        self.go_with(&self.settings()).await
    }
    async fn go_with(&self, settings: &Settings) -> Result<Vec<String>, String> {
        move_all(settings, &self.sealer, &self.objects, &self.new).await
    }
    async fn one<T>(&self, sql: &str) -> T
    where
        T: Send + Unpin + for<'r> sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres>,
    {
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .fetch_one(&self.new)
            .await
            .unwrap()
    }
    /// It must fail with these words, change nothing and give nothing private away.
    async fn refuses(&self, settings: &Settings, words: &str) {
        let before = dump(&self.new).await;
        let error = self.go_with(settings).await.unwrap_err();
        assert!(error.contains(words), "{error}");
        discreet(&error);
        assert_eq!(before, dump(&self.new).await, "{words}");
    }
}
/// Every row of every table except the counter of migrations.
async fn dump(pool: &PgPool) -> BTreeMap<String, String> {
    let tables: Vec<String> =
        sqlx::query_scalar("SELECT tablename::text FROM pg_tables WHERE schemaname='public'")
            .fetch_all(pool)
            .await
            .unwrap();
    let mut all = BTreeMap::new();
    for table in tables {
        let rows = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT coalesce(string_agg(concat(t.ctid,t.xmin,t::text),E'\n' ORDER BY t::text),'') FROM {table} t"
        )))
        .fetch_one(pool)
        .await
        .unwrap();
        all.insert(table, rows);
    }
    all
}
/// The same without what is new in every run: the nonces of the encryption and the time of the move.
async fn content(world: &World) -> Vec<(String, String)> {
    let mut all = Vec::new();
    for table in tables::TABLES {
        let hidden = match table {
            "account_events" => "ARRAY['seen_at']",
            "auth_groups" | "auth_attempts" => "ARRAY['created_at']",
            "auth_sessions" | "auth_logins" | "auth_states" => "ARRAY['sealed']",
            _ => "ARRAY[]::text[]",
        };
        let sql = format!(
            "SELECT coalesce(string_agg((to_jsonb(t)-{hidden})::text,E'\n' ORDER BY to_jsonb(t)::text),'') FROM {table} t"
        );
        all.push((table.to_owned(), world.one(&sql).await));
    }
    all
}
fn files(world: &World) -> BTreeMap<String, (std::time::SystemTime, Vec<u8>)> {
    fs::read_dir(&world.folder)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (
                entry.file_name().into_string().unwrap(),
                (
                    entry.metadata().unwrap().modified().unwrap(),
                    fs::read(entry.path()).unwrap(),
                ),
            )
        })
        .collect()
}
fn discreet(said: &str) {
    for secret in [
        ALICE, BOB, COOKIE, CLI, GROUP, "sat_", "sar_", "c:alice", "🌱", "evt_",
    ] {
        assert!(!said.contains(secret), "{said}");
    }
    assert!(!said.contains(&hash(COOKIE)) && !said.contains(&hash(GROUP)));
}

#[tokio::test]
async fn everything_arrives_and_the_old_places_stay_as_they_were() {
    let world = World::new().await;
    assert!(
        fs::metadata(world.folder.join("auth.enc.features.sqlite-wal"))
            .unwrap()
            .len()
            > 0
    );
    let (old, old_files) = (dump(&world.old).await, files(&world));

    let said = world.go().await.unwrap();
    assert_eq!(said.last().unwrap(), "moved and compared");
    said.iter().for_each(|line| discreet(line));
    let text = said.join("\n");
    for line in [
        "catalogue from the table starter_accounts_state, saved at 20",
        "sign-ins from the old file, written at 20",
        "publications from the old SQLite file, written at 20",
        "Z, with its -wal file",
        "starters: 5 ",
        "starter aliases: 3 ",
        "starter bundles: 4 ",
        "bundle commits: 4 ",
        "starter versions: 4 ",
        "comments: 4 ",
        "blocks: 3 ",
        "block versions: 3 ",
        "briefcase entries: 2 ",
        "account events: 300 ",
        "account profiles: 2 ",
        "sign-ins: 4 ",
        "browser groups: 2 ",
        "sign-in receipts: 2 ",
        "started sign-ins: 3 ",
        "sign-in attempts: 1 ",
        "publication records: 4 ",
        "files in the bucket: 8 ",
        "old server has to be stopped",
    ] {
        assert!(text.contains(line), "{line} in {text}");
    }
    let first = content(&world).await;
    let summary: Value = world
        .one("SELECT summary FROM data_move WHERE moved_at IS NOT NULL")
        .await;
    assert_eq!(summary["records"][0]["count"], 5);

    // A second run doubles nothing and even numbers the records the same way.
    world.go().await.unwrap();
    assert_eq!(first, content(&world).await);
    // `ctid` and `xmin` show that no old row was even written again unchanged.
    assert_eq!(old, dump(&world.old).await);
    assert_eq!(old_files, files(&world));
}

#[tokio::test]
async fn odd_records_are_exactly_what_the_former_server_showed() {
    let world = World::new().await;
    world.go().await.unwrap();
    for (id, time) in [
        ("s.udd", "2026-01-02T03:04:05Z"),
        ("s.secret", "2026-01-02T03:04:05.120Z"),
        ("s.tool", "2026-01-02T03:04:05.000001Z"),
        (
            "s.fork-0123456789abcdef0123456789abcdef",
            "2026-01-02T03:04:05.123456789Z",
        ),
        ("s.commit-only", "1999-12-31T23:59:59.999999999Z"),
    ] {
        let saved: String = world
            .one(&format!("SELECT updated_at FROM starters WHERE id='{id}'"))
            .await;
        assert_eq!(saved, time);
    }
    let long = world.catalogue["starters"]["alice.udd"]["yaml"]
        .as_str()
        .unwrap();
    let (yaml, tags, downloads): (String, Value, i64) =
        sqlx::query_as("SELECT yaml,tags,downloads FROM starters WHERE id='s.udd' AND name='s.udd' AND description=yaml")
            .fetch_one(&world.new)
            .await
            .unwrap();
    assert_eq!((yaml.as_str(), downloads), (long, 4_294_967_296));
    assert_eq!(tags, json!(["ünï 🎉", "", "a", "a"]));
    // Owners: only the operator's mapping gives an account to an old record.
    for (table, id, owner, uuid) in [
        ("starters", "s.tool", "si:carol_2", BOB),
        ("starters", "s.commit-only", "nobody", ""),
        ("starters", "s.secret", "si:bob", BOB),
        ("blocks", "i.zip", "si:carol_2", BOB),
        ("blocks", "g.docker", "carol", ALICE),
    ] {
        let sql = format!("SELECT owner||'|'||owner_uuid FROM {table} WHERE id='{id}'");
        assert_eq!(world.one::<String>(&sql).await, format!("{owner}|{uuid}"));
    }
    let versions: Vec<(String, String)> = sqlx::query_as(
        "SELECT version,published_at FROM starter_versions WHERE starter_id='s.udd' ORDER BY position",
    )
    .fetch_all(&world.new)
    .await
    .unwrap();
    assert_eq!(
        versions,
        [
            ("0.2", "2026-01-01T00:00:00Z"),
            ("0.10", "2026-01-01T00:00:00.500Z"),
            ("0.3", "2026-01-01T00:00:00.000000001Z")
        ]
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
    );
    let orphans: Vec<String> = sqlx::query_scalar(
        "SELECT starter_id FROM starter_versions WHERE notes='orphan' UNION ALL SELECT starter_id FROM discussions WHERE body='orphan'",
    )
    .fetch_all(&world.new)
    .await
    .unwrap();
    assert_eq!(orphans, ["s.gone", "dave.gone"]);

    let (numbers, sha256, size): (Vec<f32>, String, i64) = sqlx::query_as(
        "SELECT embedding,sha256,size FROM block_versions WHERE block_id='g.docker' ORDER BY position DESC LIMIT 1",
    )
    .fetch_one(&world.new)
    .await
    .unwrap();
    assert_eq!(bits(&numbers), bits(&NUMBERS));
    let gene = world
        .objects
        .get(Place::Block, &Stored { sha256, size })
        .await
        .unwrap();
    assert_eq!(gene, long.as_bytes());

    let halves: Vec<(String, Option<String>, Option<i64>)> =
        sqlx::query_as("SELECT starter_id,commit_id,size FROM starter_bundles ORDER BY starter_id")
            .fetch_all(&world.new)
            .await
            .unwrap();
    let commit = Some("a".repeat(40));
    assert_eq!(
        halves,
        [
            ("s.commit-only", commit.clone(), None),
            (
                "s.fork-0123456789abcdef0123456789abcdef",
                commit.clone(),
                Some(700_016)
            ),
            ("s.secret", Some(String::new()), Some(0)),
            ("s.tool", None, Some(1001)),
            ("s.udd", commit, Some(700_016)),
        ]
        .map(|(id, commit, size)| (id.to_owned(), commit, size))
    );
    // The sealed bytes of a publication are the old ones, not encrypted again.
    let old: Vec<Vec<u8>> = world
        .features
        .prepare("SELECT value FROM feature_items WHERE kind<>'publication-bytes' ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let new: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT value FROM feature_items WHERE value IS NOT NULL ORDER BY id COLLATE \"C\"",
    )
    .fetch_all(&world.new)
    .await
    .unwrap();
    assert_eq!(old, new);
}
fn bits(numbers: &[f32]) -> Vec<u32> {
    numbers.iter().map(|number| number.to_bits()).collect()
}

#[tokio::test]
async fn a_change_in_the_old_data_is_taken_over_in_the_next_run() {
    let mut world = World::new().await;
    world.go().await.unwrap();
    // A download, a new name for a comment's author, a removed event, and a release.
    world.catalogue["starters"]["alice.udd"]["downloads"] = json!(4_294_967_297u64);
    world.catalogue["discussions"]["alice.udd"][1]["author"] = json!("c:alice2");
    world.catalogue["account_event_ids"]
        .as_array_mut()
        .unwrap()
        .pop();
    let released = world.catalogue["versions"]["s.gone"][0].clone();
    world.catalogue["versions"]["alice.udd"]
        .as_array_mut()
        .unwrap()
        .push(released);
    // One person signed out, another sign-in was renewed.
    let sessions = world.sign_ins["sessions"].as_object_mut().unwrap();
    sessions.remove(&hash(COOKIE)).unwrap();
    sessions[&hash(CLI)]["tokens"]["access_expires_at"] = json!(4);
    world.save().await;
    world
        .features
        .execute("DELETE FROM feature_items WHERE kind='block-action'", [])
        .unwrap();

    world.go().await.unwrap();
    assert_eq!(
        world
            .one::<i64>("SELECT downloads FROM starters WHERE id='s.udd'")
            .await,
        4_294_967_297
    );
    assert_eq!(
        world
            .one::<i64>("SELECT count(*) FROM discussions WHERE author='c:alice2'")
            .await,
        1
    );
    assert_eq!(
        world
            .one::<i64>("SELECT count(*) FROM account_events")
            .await,
        299
    );
    assert_eq!(
        world
            .one::<i64>("SELECT count(*) FROM starter_versions")
            .await,
        5
    );
    assert_eq!(
        world.one::<i64>("SELECT count(*) FROM auth_sessions").await,
        3
    );
    assert_eq!(
        world.one::<i64>("SELECT count(*) FROM feature_items").await,
        3
    );
    let left: i64 = world
        .one(&format!(
            "SELECT count(*) FROM auth_sessions WHERE key='{}'",
            hash(COOKIE)
        ))
        .await;
    assert_eq!(left, 0);
}

#[tokio::test]
async fn a_damaged_file_in_the_bucket_stops_it() {
    let world = World::new().await;
    let settings = world.settings();
    let old = old::read(&settings, &world.sealer).await.unwrap();
    for file in &old.files {
        save_files(&world.objects, &old.files).await.unwrap();
        let name = Stored::of(&file.bytes).sha256;
        let mut other = file.bytes.clone();
        other.push(0);
        world.objects.damage(file.place, &name, other);
        let before = dump(&world.new).await;
        let mut tx = world.new.begin().await.unwrap();
        tables::empty(&mut tx).await.unwrap();
        tables::fill(&mut tx, &old.shape, &world.sealer)
            .await
            .unwrap();
        let error = compare(&mut tx, &world.objects, &old, &world.sealer)
            .await
            .unwrap_err();
        assert!(error.contains("not right in the bucket"), "{error}");
        discreet(&error);
        tx.rollback().await.unwrap();
        assert_eq!(before, dump(&world.new).await);
    }
}

#[tokio::test]
async fn a_change_in_any_field_of_any_table_is_found() {
    let world = World::new().await;
    let settings = world.settings();
    let old = old::read(&settings, &world.sealer).await.unwrap();
    save_files(&world.objects, &old.files).await.unwrap();
    let mut tx = world.new.begin().await.unwrap();
    tables::empty(&mut tx).await.unwrap();
    tables::fill(&mut tx, &old.shape, &world.sealer)
        .await
        .unwrap();
    compare(&mut tx, &world.objects, &old, &world.sealer)
        .await
        .unwrap();

    let columns: Vec<(String, String, String, bool)> = sqlx::query_as(
        "SELECT table_name::text,column_name::text,data_type::text,is_nullable='YES' \
         FROM information_schema.columns WHERE table_schema='public' ORDER BY 1,2",
    )
    .fetch_all(&mut *tx)
    .await
    .unwrap();
    let mut changes = Vec::new();
    for (table, column, kind, nullable) in columns {
        if !tables::TABLES.contains(&table.as_str()) || kind == "timestamp with time zone" {
            continue;
        }
        // The former server did not keep them for starters; the first searches make them.
        if table == "starters" && column.starts_with("embedding") {
            continue;
        }
        let value = match (column.as_str(), kind.as_str()) {
            // To the end of the list, as if it had been added last.
            ("position", _) => "DEFAULT".into(),
            ("visibility", _) => {
                "CASE visibility WHEN 'public' THEN 'private' ELSE 'public' END".into()
            }
            (_, "text") => format!("{column}||'x'"),
            (_, "bigint") => format!("{column}+1"),
            (_, "boolean") => format!("NOT {column}"),
            (_, "bytea") => format!("{column}||'\\x00'"),
            (_, "jsonb") => format!("{column}||'[\"x\"]'"),
            (_, "ARRAY") => format!("array_append({column},0::real)"),
            (_, "uuid") => "gen_random_uuid()".into(),
            other => panic!("{other:?}"),
        };
        // An order can only change where a later record of the same list follows.
        let which = if column == "position" {
            let list = if table == "block_versions" {
                "block_id"
            } else {
                "starter_id"
            };
            format!(
                "EXISTS(SELECT 1 FROM {table} o WHERE o.{list}=t.{list} AND o.position>t.position)"
            )
        } else {
            format!("{column} IS NOT NULL")
        };
        let first = format!("SELECT ctid FROM {table} t WHERE {which} ORDER BY ctid LIMIT 1");
        changes.push((
            table.clone(),
            format!("UPDATE {table} SET {column}={value} WHERE ctid=({first})"),
        ));
        if nullable && column != "sha256" && column != "size" && column != "value" {
            changes.push((
                table.clone(),
                format!("UPDATE {table} SET {column}=NULL WHERE ctid=({first})"),
            ));
        }
    }
    for table in tables::TABLES {
        changes.push((
            table.into(),
            format!("DELETE FROM {table} WHERE ctid=(SELECT ctid FROM {table} LIMIT 1)"),
        ));
    }
    changes.push((
        "block_versions".into(),
        "UPDATE block_versions SET embedding[1]=embedding[1]*1.0000001 WHERE embedding IS NOT NULL"
            .into(),
    ));
    changes.push(("starters".into(), "UPDATE starters SET updated_at='2026-01-02T03:04:05.123457Z' WHERE updated_at LIKE '%.123456789Z'".into()));
    changes.push((
        "account_events".into(),
        "INSERT INTO account_events VALUES('more')".into(),
    ));
    changes.push((
        "starter_bundles".into(),
        "INSERT INTO starter_bundles VALUES('s.more')".into(),
    ));
    assert!(changes.len() > 100, "{}", changes.len());
    for (table, change) in changes {
        // The old server had nothing for these two, so they are empty.
        if ["auth_uploads", "feature_locks"].contains(&table.as_str()) {
            continue;
        }
        sqlx::query("SAVEPOINT before")
            .execute(&mut *tx)
            .await
            .unwrap();
        let rows = sqlx::query(sqlx::AssertSqlSafe(change.as_str()))
            .execute(&mut *tx)
            .await
            .expect(&change)
            .rows_affected();
        assert!(rows > 0, "{change}");
        let error = compare(&mut tx, &world.objects, &old, &world.sealer)
            .await
            .expect_err(&change);
        discreet(&error);
        sqlx::query("ROLLBACK TO SAVEPOINT before")
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    compare(&mut tx, &world.objects, &old, &world.sealer)
        .await
        .unwrap();
}

#[tokio::test]
async fn an_unknown_field_or_an_odd_value_stops_it_with_its_name() {
    let mut world = World::new().await;
    world.go().await.unwrap();
    let whole = (world.catalogue.clone(), world.sign_ins.clone());
    for (path, name) in [
        ("", "world"),
        ("/starters/alice.udd", "homepage"),
        ("/versions/alice.udd/1", "signed_by"),
        ("/discussions/alice.udd/0", "likes"),
        ("/blocks/gene:docker", "stars"),
        ("/blocks/gene:docker/block", "stars"),
        ("/blocks/gene:docker/versions/0", "license"),
    ] {
        world.catalogue.pointer_mut(path).unwrap()[name] = json!("🌱");
        world.save().await;
        world.refuses(&world.settings(), &format!("`{name}`")).await;
        world.catalogue = whole.0.clone();
    }
    let session = format!("/sessions/{}", hash(COOKIE));
    for (path, name) in [
        ("", "devices"),
        (session.as_str(), "ip"),
        (&format!("{session}/tokens"), "id_token"),
        ("/logins/done", "tries"),
        (&format!("/states/{}", hash("nonce")), "locale"),
        (&format!("/states/{}/attempt", hash("nonce")), "locale"),
    ] {
        world.sign_ins.pointer_mut(path).unwrap()[name] = json!("🌱");
        world.save().await;
        world.refuses(&world.settings(), &format!("`{name}`")).await;
        world.sign_ins = whole.1.clone();
    }
    for (path, value, words) in [
        ("/starters", json!(null), "`starters`"),
        ("/starters/alice.udd", json!("🌱"), "not an object"),
        (
            "/starters/alice.udd/updated_at",
            json!("🌱"),
            "`updated_at`",
        ),
        ("/starters/alice.udd/downloads", json!(-1), "`downloads`"),
        (
            "/starters/alice.udd/downloads",
            json!(u64::MAX),
            "`downloads`",
        ),
        (
            "/starters/alice.udd/visibility",
            json!("friends"),
            "`visibility`",
        ),
        ("/starters/alice.udd/tags/0", json!(1), "`tags`"),
        ("/bundles/alice.udd", json!("🌱"), "Base64"),
        ("/bundles/alice.udd", json!("YR=="), "Base64"),
        (
            "/blocks/gene:docker/versions/0/embedding",
            json!([1e300]),
            "`embedding`",
        ),
        (
            "/blocks/gene:docker/versions/0/briefcase_entry",
            json!("🌱"),
            "`briefcase_entry`",
        ),
        (
            "/blocks/gene:docker",
            json!({"versions":[]}),
            "not an object",
        ),
        ("/discussions/alice.udd/0", json!("🌱"), "not an object"),
        ("/account_event_ids/0", json!(1), "account events"),
    ] {
        *world.catalogue.pointer_mut(path).unwrap() = value;
        world.save().await;
        world.refuses(&world.settings(), words).await;
        world.catalogue = whole.0.clone();
    }
    world.save().await;
    world
        .features
        .execute_batch("ALTER TABLE feature_items ADD COLUMN note TEXT")
        .unwrap();
    world
        .refuses(&world.settings(), "`feature_items.note`")
        .await;
}

#[tokio::test]
async fn it_refuses_once_a_server_works_with_the_new_tables() {
    let world = World::new().await;
    world.go().await.unwrap();
    // As the first thing a server does.
    sqlx::query("UPDATE data_move SET served_since = now() WHERE served_since IS NULL")
        .execute(&world.new)
        .await
        .unwrap();
    sqlx::query("UPDATE starters SET stars=stars+1")
        .execute(&world.new)
        .await
        .unwrap();
    world
        .refuses(&world.settings(), "A server already works")
        .await;
}

#[tokio::test]
async fn only_one_runs_at_a_time() {
    let world = World::new().await;
    let mut first = world.new.begin().await.unwrap();
    claim(&mut first, &world.settings()).await.unwrap();
    world
        .refuses(&world.settings(), "Another move-data runs")
        .await;
    first.rollback().await.unwrap();
    world.go().await.unwrap();
}

#[tokio::test]
async fn a_server_that_still_writes_is_noticed() {
    let mut world = World::new().await;
    let settings = world.settings();
    let old = old::read(&settings, &world.sealer).await.unwrap();
    old.unchanged(&settings).await.unwrap();
    // The same sign-ins, only written again.
    world.save_sign_ins(&world.sign_ins);
    assert!(
        old.unchanged(&settings)
            .await
            .unwrap_err()
            .contains("still runs")
    );

    let old = old::read(&settings, &world.sealer).await.unwrap();
    save_feature(&world.features, "n", "publication", "new", b"{}");
    assert!(old.unchanged(&settings).await.is_err());

    let old = old::read(&settings, &world.sealer).await.unwrap();
    world.catalogue["starters"]["alice.udd"]["stars"] = json!(8);
    sqlx::query("UPDATE starter_accounts_state SET payload=$1")
        .bind(&world.catalogue)
        .execute(&world.old)
        .await
        .unwrap();
    assert!(old.unchanged(&settings).await.is_err());

    world
        .features
        .execute(
            "INSERT INTO feature_locks VALUES('now',?1,?2)",
            rusqlite::params![
                Uuid::new_v4().to_string(),
                chrono::Utc::now().timestamp() + 60
            ],
        )
        .unwrap();
    world.refuses(&settings, "still running").await;
}

/// What the command `.backup` of the `sqlite3` program does.
fn backup(from: &rusqlite::Connection, to: &std::path::Path) {
    use rusqlite::ffi;
    let to = rusqlite::Connection::open(to).unwrap();
    // SAFETY: both connections are open and used by nobody else until the copy is finished.
    unsafe {
        let copy = ffi::sqlite3_backup_init(
            to.handle(),
            c"main".as_ptr(),
            from.handle(),
            c"main".as_ptr(),
        );
        assert!(!copy.is_null());
        assert_eq!(ffi::sqlite3_backup_step(copy, -1), ffi::SQLITE_DONE);
        assert_eq!(ffi::sqlite3_backup_finish(copy), ffi::SQLITE_OK);
    }
}
#[tokio::test]
async fn a_backup_made_while_the_old_server_runs_is_one_file_and_enough() {
    let world = World::new().await;
    // A publication runs while the backup is made: its lease comes along.
    let lease = |seconds: i64| {
        world
            .features
            .execute(
                "INSERT INTO feature_locks VALUES('now','owner',?1) \
                 ON CONFLICT(namespace) DO UPDATE SET expires_at=excluded.expires_at",
                [chrono::Utc::now().timestamp() + seconds],
            )
            .unwrap();
    };
    let folder = world.folder.join("backup");
    fs::create_dir(&folder).unwrap();
    let file = folder.join("features.sqlite");
    let path = file.display().to_string();
    let settings = world.settings_with(&[(FEATURES_FILE, &path)]);
    lease(120);
    backup(&world.features, &file);
    world.refuses(&settings, "still running").await;
    // Two minutes later the same backup is good.
    fs::remove_file(&file).unwrap();
    lease(-1);
    backup(&world.features, &file);
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);

    let said = world.go_with(&settings).await.unwrap().join("\n");
    assert!(
        said.contains("right for a copy made with `.backup`"),
        "{said}"
    );
    assert!(said.contains("publication records: 4 "), "{said}");
    let alone = content(&world).await;
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    // The same records as from the original with its -wal file.
    world.go().await.unwrap();
    assert_eq!(alone, content(&world).await);
}

#[tokio::test]
async fn the_former_tables_are_read_in_the_former_order() {
    let world = World::new().await;
    let small = |name: &str| json!({"starters":{name:{"id":name,"name":"n","description":"","owner":"o","visibility":"public","version":"0.1","downloads":1,"stars":0,"updated_at":"2026-01-01T00:00:00Z","tags":[],"yaml":""}}});
    for sql in [
        "DELETE FROM starter_accounts_state",
        "CREATE TABLE starter_state (id SMALLINT PRIMARY KEY, payload JSONB NOT NULL, updated_at TIMESTAMPTZ NOT NULL DEFAULT now())",
    ] {
        sqlx::query(sql).execute(&world.old).await.unwrap();
    }
    // Tables without a catalogue are not the same as "there is nothing to move".
    world.refuses(&world.settings(), "holds no catalogue").await;
    sqlx::query("INSERT INTO starter_state VALUES(1,$1)")
        .bind(small("alice.first"))
        .execute(&world.old)
        .await
        .unwrap();
    let said = world.go().await.unwrap();
    assert!(
        said[0].contains("the table starter_state, saved"),
        "{}",
        said[0]
    );

    sqlx::query("CREATE TABLE starter_world_state (world_fingerprint TEXT, payload JSONB NOT NULL, updated_at TIMESTAMPTZ NOT NULL)")
        .execute(&world.old)
        .await
        .unwrap();
    for (world_name, name, time) in [
        (json!({"id":"production"}), "alice.older", "2026-01-01"),
        (
            json!({"id":"production"}),
            "alice.second",
            "2026-01-02 00:00Z",
        ),
        (
            json!({"id":"production","environment_id":"x"}),
            "alice.wrong",
            "2026-01-03",
        ),
        (json!({"id":"test"}), "alice.wrong", "2026-01-04"),
    ] {
        sqlx::query("INSERT INTO starter_world_state VALUES($1,$2,$3::timestamptz)")
            .bind(world_name.to_string())
            .bind(small(name))
            .bind(time)
            .execute(&world.old)
            .await
            .unwrap();
    }
    let said = world.go().await.unwrap();
    assert!(
        said[0].contains("the table starter_world_state, saved at 2026-01-02T00:00:00Z"),
        "{}",
        said[0]
    );
    assert_eq!(
        world.one::<String>("SELECT id FROM starters").await,
        "s.second"
    );

    world.save().await;
    let said = world.go().await.unwrap();
    assert!(
        said[0].contains("the table starter_accounts_state, saved"),
        "{}",
        said[0]
    );
    assert_eq!(world.one::<i64>("SELECT count(*) FROM starters").await, 5);
}

#[tokio::test]
async fn the_old_tables_may_be_in_the_new_database() {
    let world = World::new().await;
    let new = former::url_of(&world.new).await;
    sqlx::query(
        "CREATE TABLE starter_accounts_state (id SMALLINT PRIMARY KEY,payload JSONB NOT NULL,updated_at TIMESTAMPTZ NOT NULL DEFAULT now())",
    )
    .execute(&world.new)
    .await
    .unwrap();
    sqlx::query("INSERT INTO starter_accounts_state VALUES(1,$1)")
        .bind(&world.catalogue)
        .execute(&world.new)
        .await
        .unwrap();
    let before = dump(&world.new).await["starter_accounts_state"].clone();
    let settings = world.settings_with(&[(DATABASE, &new)]);
    world.go_with(&settings).await.unwrap();
    world.go_with(&settings).await.unwrap();
    assert_eq!(before, dump(&world.new).await["starter_accounts_state"]);
    assert_eq!(world.one::<i64>("SELECT count(*) FROM starters").await, 5);
    // Then nobody can say that there is no old database.
    world
        .refuses(
            &world.settings_with(&[(DATABASE, "none")]),
            "holds the old table",
        )
        .await;
}

#[tokio::test]
async fn a_forgotten_or_missing_source_is_never_nothing_to_move() {
    let world = World::new().await;
    for name in [DATABASE, AUTH_FILE] {
        for forgotten in ["", " "] {
            let error = world.try_settings(&[(name, forgotten)]).err().unwrap();
            assert!(error.contains(name), "{error}");
        }
    }
    for (changes, words) in [
        (vec![(AUTH_FILE, "none")], FEATURES_FILE),
        (vec![(FEATURES_FILE, "none")], "there is a publication file"),
        (vec![(OWNERS, "carol")], "not a JSON object"),
        (
            vec![(OWNERS, r#"{"carol":{"id":"c:carol"}}"#)],
            "requires uuid",
        ),
        (
            vec![(
                OWNERS,
                r#"{"carol":{"uuid":"0B8F3F0E-51A5-4D0E-9D5C-0D8A7F1F3A01","id":"c:carol"}}"#,
            )],
            "canonical nonempty",
        ),
        (
            vec![(
                OWNERS,
                r#"{"carol":{"uuid":"0b8f3f0e-51a5-4d0e-9d5c-0d8a7f1f3a01","id":"carol"}}"#,
            )],
            "canonical Carbon",
        ),
    ] {
        let error = world.try_settings(&changes).err().unwrap();
        assert!(error.contains(words), "{error}");
    }
    let gone = world.folder.join("gone").display().to_string();
    let features = world.features_file().display().to_string();
    let elsewhere = world.settings_with(&[(AUTH_FILE, &gone), (FEATURES_FILE, &features)]);
    world.refuses(&elsewhere, AUTH_FILE).await;
    world
        .refuses(
            &world.settings_with(&[(FEATURES_FILE, &gone)]),
            "no old publication file",
        )
        .await;
    let nowhere = "postgres://nobody:secret-word@127.0.0.1:1/none";
    world
        .refuses(
            &world.settings_with(&[(DATABASE, nowhere)]),
            "does not answer",
        )
        .await;

    // Somebody copied the old folder, but not the file with the newest records.
    let copy = world.folder.join("copy");
    fs::copy(world.features_file(), &copy).unwrap();
    fs::write(world.folder.join("copy-shm"), b"").unwrap();
    let copy = copy.display().to_string();
    world
        .refuses(
            &world.settings_with(&[(FEATURES_FILE, &copy)]),
            "no -wal file",
        )
        .await;

    // Everything named as absent: an empty move, and it says so.
    let nothing = world.settings_with(&[
        (DATABASE, "none"),
        (AUTH_FILE, "none"),
        (FEATURES_FILE, "none"),
    ]);
    let said = world.go_with(&nothing).await.unwrap().join("\n");
    assert!(
        said.contains("no old catalogue") && said.contains("starters: 0 "),
        "{said}"
    );
}

#[tokio::test]
async fn an_unsafe_address_of_the_former_accounts_is_refused() {
    let world = World::new().await;
    for (value, stays) in [
        (
            "https://accounts.example/",
            Some("https://accounts.example"),
        ),
        ("", None),
    ] {
        let settings = world.settings_with(&[(ACCOUNTS, value)]);
        assert_eq!(settings.accounts.as_deref(), stays);
    }
    let error = world.try_settings(&[(ACCOUNTS, "http://accounts.example")]);
    assert!(error.err().unwrap().starts_with(ACCOUNTS));
}
#[tokio::test]
async fn another_key_or_another_file_stops_it() {
    let mut world = World::new().await;
    world.sealer = Sealer::new([1; 32]);
    world
        .refuses(
            &world.settings(),
            "does not open with STARTER_AUTH_ENCRYPTION_KEY",
        )
        .await;
    world.sealer = Sealer::new(KEY);
    world
        .features
        .execute(
            "UPDATE feature_items SET value=x'00' WHERE kind='publication'",
            [],
        )
        .unwrap();
    world
        .refuses(&world.settings(), "publication records")
        .await;
    fs::write(world.auth_file(), b"{}").unwrap();
    world
        .refuses(&world.settings(), "not one of the former server's")
        .await;
}

#[tokio::test]
async fn only_our_own_new_tables_are_ever_emptied() {
    let world = World::new().await;
    let mut made: Vec<String> =
        sqlx::query_scalar("SELECT tablename::text FROM pg_tables WHERE schemaname='public'")
            .fetch_all(&world.new)
            .await
            .unwrap();
    made.retain(|name| name != "data_move" && name != "_sqlx_migrations");
    made.sort();
    let mut ours = tables::TABLES.to_vec();
    ours.sort_unstable();
    assert_eq!(made, ours);
    assert!(old::TABLES.iter().all(|(table, _)| !ours.contains(table)));
}
