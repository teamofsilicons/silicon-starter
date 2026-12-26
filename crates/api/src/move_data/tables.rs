//! The new tables: filled from the old shape, and read back into it.
use super::{
    shape::{self, *},
    sign_ins::{BYTES, feature_id},
};
use crate::seal::{Sealer, auth_binding, feature_binding};
use serde_json::{Value, json};
use sqlx::{Postgres, Transaction};
use std::collections::HashMap;
use uuid::Uuid;

pub type Tx = Transaction<'static, Postgres>;

/// Our own tables from the migration, and nothing else: only these are ever emptied.
pub const TABLES: [&str; 18] = [
    "starters",
    "starter_aliases",
    "starter_bundles",
    "starter_versions",
    "discussions",
    "blocks",
    "block_versions",
    "briefcase_entries",
    "account_events",
    "account_profiles",
    "auth_sessions",
    "auth_groups",
    "auth_logins",
    "auth_states",
    "auth_attempts",
    "auth_uploads",
    "feature_items",
    "feature_locks",
];
pub async fn empty(tx: &mut Tx) -> Result<(), String> {
    // Without CASCADE, so that Postgres refuses instead of emptying a table that is not named here.
    sqlx::query(sqlx::AssertSqlSafe(format!("TRUNCATE {} RESTART IDENTITY", TABLES.join(", "))))
        .execute(&mut **tx)
        .await
        .map(|_| ())
        .map_err(|error| refused("The new tables could not be emptied", error))
}
/// Postgres repeats values in its messages, so only the code of the problem goes on.
fn refused(what: &str, error: sqlx::Error) -> String {
    let code = error
        .as_database_error()
        .and_then(|error| error.code())
        .map_or("no answer".into(), |code| format!("Postgres code {code}"));
    format!("{what} ({code})")
}

pub async fn fill(tx: &mut Tx, old: &Shape, sealer: &Sealer) -> Result<(), String> {
    macro_rules! add {
        ($kind:expr, $id:expr, $sql:literal, $($value:expr),+) => {
            sqlx::query($sql)$(.bind($value))+
                .execute(&mut **tx)
                .await
                .map_err(|error| refused(&$kind.error($id, "could not be saved"), error))?
        };
    }
    for (id, x) in old.of(&STARTERS) {
        add!(
            STARTERS,
            id,
            "INSERT INTO starters(id,name,description,owner,owner_uuid,visibility,version,\
             downloads,stars,updated_at,tags,yaml) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)",
            id,
            x["name"].as_str(),
            x["description"].as_str(),
            x["owner"].as_str(),
            x["owner_uuid"].as_str(),
            x["visibility"].as_str(),
            x["version"].as_str(),
            x["downloads"].as_i64(),
            x["stars"].as_i64(),
            x["updated_at"].as_str(),
            &x["tags"],
            x["yaml"].as_str()
        );
    }
    for (alias, id) in old.of(&ALIASES) {
        add!(
            ALIASES,
            alias,
            "INSERT INTO starter_aliases(alias,starter_id) VALUES($1,$2)",
            alias,
            id.as_str()
        );
    }
    for (id, commit) in old.of(&COMMITS) {
        add!(
            COMMITS,
            id,
            "INSERT INTO starter_bundles(starter_id,commit_id) VALUES($1,$2)",
            id,
            commit.as_str()
        );
    }
    for (id, file) in old.of(&BUNDLES) {
        add!(
            BUNDLES,
            id,
            "INSERT INTO starter_bundles(starter_id,sha256,size) VALUES($1,$2,$3) \
             ON CONFLICT(starter_id) DO UPDATE SET sha256=excluded.sha256,size=excluded.size",
            id,
            file["sha256"].as_str(),
            file["size"].as_i64()
        );
    }
    // One by one and in the old order: "position" counts them.
    for (id, x) in old.of(&VERSIONS) {
        add!(
            VERSIONS,
            id,
            "INSERT INTO starter_versions(starter_id,version,commit_id,notes,published_at) \
             VALUES($1,$2,$3,$4,$5)",
            x["starter_id"].as_str(),
            x["version"].as_str(),
            x["commit"].as_str(),
            x["notes"].as_str(),
            x["published_at"].as_str()
        );
    }
    for (id, x) in old.of(&DISCUSSIONS) {
        add!(
            DISCUSSIONS,
            id,
            "INSERT INTO discussions(starter_id,id,parent_id,author,author_uuid,body,created_at) \
             VALUES($1,$2,$3,$4,$5,$6,$7)",
            x["starter_id"].as_str(),
            x["id"].as_str(),
            x["parent_id"].as_str(),
            x["author"].as_str(),
            x["author_uuid"].as_str(),
            x["body"].as_str(),
            x["created_at"].as_str()
        );
    }
    for (id, x) in old.of(&BLOCKS) {
        add!(
            BLOCKS,
            id,
            "INSERT INTO blocks(id,kind,name,description,owner,owner_uuid,visibility,version,\
             downloads,updated_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
            id,
            x["kind"].as_str(),
            x["name"].as_str(),
            x["description"].as_str(),
            x["owner"].as_str(),
            x["owner_uuid"].as_str(),
            x["visibility"].as_str(),
            x["version"].as_str(),
            x["downloads"].as_i64(),
            x["updated_at"].as_str()
        );
    }
    for (id, x) in old.of(&BLOCK_VERSIONS) {
        add!(
            BLOCK_VERSIONS,
            id,
            "INSERT INTO block_versions(block_id,version,published_at,sha256,size,search_text,\
             embedding,briefcase_entry) VALUES($1,$2,$3,$4,$5,$6,$7,$8)",
            x["block_id"].as_str(),
            x["version"].as_str(),
            x["published_at"].as_str(),
            x["content"]["sha256"].as_str(),
            x["content"]["size"].as_i64(),
            x["search_text"].as_str(),
            shape::vector(&x["embedding"]),
            uuid(&x["briefcase_entry"])
        );
    }
    for (key, entry) in old.of(&ENTRIES) {
        add!(
            ENTRIES,
            key,
            "INSERT INTO briefcase_entries(key,entry) VALUES($1,$2)",
            key,
            uuid(entry)
        );
    }
    for (id, _) in old.of(&EVENTS) {
        // The old data has no time for them, so their 90 days begin now.
        add!(
            EVENTS,
            id,
            "INSERT INTO account_events(event_id) VALUES($1)",
            id
        );
    }
    for (account, updated) in old.of(&PROFILES) {
        add!(
            PROFILES,
            account,
            "INSERT INTO account_profiles(account_uuid,updated_at) VALUES($1,$2)",
            account,
            updated.as_str()
        );
    }
    for (key, x) in old.of(&SESSIONS) {
        let mut rest = x.clone();
        let started = rest
            .as_object_mut()
            .and_then(|rest| rest.remove("refresh_started"));
        add!(
            SESSIONS,
            key,
            "INSERT INTO auth_sessions(key,group_key,expires_at,refresh_started,sealed) \
             VALUES($1,$2,$3,$4,$5)",
            key,
            x["group"].as_str(),
            x["tokens"]["expires_at"].as_i64(),
            started.and_then(|started| started.as_bool()),
            seal(sealer, "auth_sessions", key, &rest)?
        );
    }
    for (key, _) in old.of(&GROUPS) {
        add!(GROUPS, key, "INSERT INTO auth_groups(key) VALUES($1)", key);
    }
    for (key, x) in old.of(&LOGINS) {
        add!(
            LOGINS,
            key,
            "INSERT INTO auth_logins(key,expires_at,sealed) VALUES($1,$2,$3)",
            key,
            x["expires_at"].as_i64(),
            seal(sealer, "auth_logins", key, x)?
        );
    }
    for (key, x) in old.of(&STATES) {
        add!(
            STATES,
            key,
            "INSERT INTO auth_states(key,expires_at,sealed) VALUES($1,$2,$3)",
            key,
            x["expires_at"].as_i64(),
            seal(sealer, "auth_states", key, x)?
        );
    }
    for (binding, login) in old.of(&ATTEMPTS) {
        add!(
            ATTEMPTS,
            binding,
            "INSERT INTO auth_attempts(binding,login_key) VALUES($1,$2)",
            binding,
            login.as_str()
        );
    }
    for (key, x) in old.of(&FEATURES) {
        let (namespace, kind, id): (String, String, String) =
            serde_json::from_str(key).map_err(|_| FEATURES.error(key, "has no usable id"))?;
        let value = x["value"]
            .as_str()
            .and_then(|value| hex::decode(value).ok());
        add!(
            FEATURES,
            key,
            "INSERT INTO feature_items(namespace,kind,id,value,sha256,size) \
             VALUES($1,$2,$3,$4,$5,$6)",
            namespace,
            kind,
            id,
            value,
            x["sha256"].as_str(),
            x["size"].as_i64()
        );
    }
    Ok(())
}
fn uuid(value: &Value) -> Option<Uuid> {
    value.as_str().and_then(|text| Uuid::parse_str(text).ok())
}
fn seal(sealer: &Sealer, table: &str, key: &str, record: &Value) -> Result<Vec<u8>, String> {
    let clear = serde_json::to_vec(record).map_err(|_| "A sign-in could not be encoded")?;
    sealer.seal(&auth_binding(table, key), &clear)
}

/// Gives every record in a list its place again, from the order of "position".
#[derive(Default)]
struct Places(HashMap<String, usize>);
impl Places {
    fn next(&mut self, owner: &str) -> String {
        let count = self.0.entry(owner.into()).or_default();
        *count += 1;
        numbered(owner, *count - 1)
    }
}
/// The old shape again, only from what the new tables hold.
pub async fn read(tx: &mut Tx, sealer: &Sealer) -> Result<Shape, String> {
    let mut shape = Shape::default();
    macro_rules! rows {
        ($kind:expr, $sql:literal) => {
            sqlx::query_as($sql)
                .fetch_all(&mut **tx)
                .await
                .map_err(|error| refused($kind.name, error))?
        };
    }
    type Starter = (
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        i64,
        i64,
        String,
        Value,
        String,
    );
    let rows: Vec<Starter> = rows!(
        STARTERS,
        "SELECT id,name,description,owner,owner_uuid,visibility,version,downloads,stars,\
         updated_at,tags,yaml FROM starters"
    );
    for (
        id,
        name,
        description,
        owner,
        owner_uuid,
        visibility,
        version,
        downloads,
        stars,
        updated_at,
        tags,
        yaml,
    ) in rows
    {
        let record = json!({"id":id,"name":name,"description":description,"owner":owner,
            "owner_uuid":owner_uuid,"visibility":visibility,"version":version,"downloads":downloads,
            "stars":stars,"updated_at":updated_at,"tags":tags,"yaml":yaml});
        shape.add(&STARTERS, id, record)?;
    }
    let rows: Vec<(String, String)> =
        rows!(ALIASES, "SELECT alias,starter_id FROM starter_aliases");
    for (alias, id) in rows {
        shape.add(&ALIASES, alias, json!(id))?;
    }
    type Bundle = (String, Option<String>, Option<String>, Option<i64>);
    let rows: Vec<Bundle> = rows!(
        BUNDLES,
        "SELECT starter_id,commit_id,sha256,size FROM starter_bundles"
    );
    for (id, commit, sha256, size) in rows {
        if commit.is_none() && sha256.is_none() {
            return Err(BUNDLES.error(&id, "is empty in the new tables"));
        }
        if let Some(commit) = commit {
            shape.add(&COMMITS, &id, json!(commit))?;
        }
        if let Some(sha256) = sha256 {
            shape.add(&BUNDLES, id, json!({"sha256":sha256,"size":size}))?;
        }
    }
    let mut places = Places::default();
    let rows: Vec<(String, String, String, String, String)> = rows!(
        VERSIONS,
        "SELECT starter_id,version,commit_id,notes,published_at FROM starter_versions \
         ORDER BY position"
    );
    for (starter, version, commit, notes, published_at) in rows {
        let record = json!({"starter_id":starter,"version":version,"commit":commit,"notes":notes,
            "published_at":published_at});
        shape.add(&VERSIONS, places.next(&starter), record)?;
    }
    let mut places = Places::default();
    type Comment = (
        String,
        String,
        Option<String>,
        String,
        String,
        String,
        String,
    );
    let rows: Vec<Comment> = rows!(
        DISCUSSIONS,
        "SELECT starter_id,id,parent_id,author,author_uuid,body,created_at FROM discussions \
         ORDER BY position"
    );
    for (starter, id, parent, author, author_uuid, body, created_at) in rows {
        let record = json!({"starter_id":starter,"id":id,"parent_id":parent,"author":author,
            "author_uuid":author_uuid,"body":body,"created_at":created_at});
        shape.add(&DISCUSSIONS, places.next(&starter), record)?;
    }
    type Block = (
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        i64,
        String,
    );
    let rows: Vec<Block> = rows!(
        BLOCKS,
        "SELECT id,kind,name,description,owner,owner_uuid,visibility,version,downloads,updated_at \
         FROM blocks"
    );
    for (
        id,
        kind,
        name,
        description,
        owner,
        owner_uuid,
        visibility,
        version,
        downloads,
        updated_at,
    ) in rows
    {
        let record = json!({"id":id,"kind":kind,"name":name,"description":description,"owner":owner,
            "owner_uuid":owner_uuid,"visibility":visibility,"version":version,
            "downloads":downloads,"updated_at":updated_at});
        shape.add(&BLOCKS, id, record)?;
    }
    let mut places = Places::default();
    type BlockVersion = (
        String,
        String,
        String,
        String,
        i64,
        String,
        Option<Vec<f32>>,
        Option<Uuid>,
    );
    let rows: Vec<BlockVersion> = rows!(
        BLOCK_VERSIONS,
        "SELECT block_id,version,published_at,sha256,size,search_text,embedding,briefcase_entry \
         FROM block_versions ORDER BY position"
    );
    for (block, version, published_at, sha256, size, search_text, embedding, entry) in rows {
        let record = json!({"block_id":block,"version":version,"published_at":published_at,
            "content":{"sha256":sha256,"size":size},"search_text":search_text,
            "embedding":embedding,"briefcase_entry":entry});
        shape.add(&BLOCK_VERSIONS, places.next(&block), record)?;
    }
    let rows: Vec<(String, Uuid)> = rows!(ENTRIES, "SELECT key,entry FROM briefcase_entries");
    for (key, entry) in rows {
        shape.add(&ENTRIES, key, json!(entry))?;
    }
    let rows: Vec<(String,)> = rows!(EVENTS, "SELECT event_id FROM account_events");
    for (id,) in rows {
        shape.add(&EVENTS, id, Value::Null)?;
    }
    let rows: Vec<(String, String)> = rows!(
        PROFILES,
        "SELECT account_uuid,updated_at FROM account_profiles"
    );
    for (account, updated_at) in rows {
        shape.add(&PROFILES, account, json!(updated_at))?;
    }
    read_sign_ins(tx, sealer, &mut shape).await?;
    type Feature = (
        String,
        String,
        String,
        Option<Vec<u8>>,
        Option<String>,
        Option<i64>,
    );
    let rows: Vec<Feature> = rows!(
        FEATURES,
        "SELECT namespace,kind,id,value,sha256,size FROM feature_items"
    );
    for (namespace, kind, id, value, sha256, size) in rows {
        let key = feature_id(&namespace, &kind, &id);
        let record = match value {
            Some(value) if kind != BYTES => {
                sealer
                    .open(&feature_binding(&namespace, &kind, &id), &value)
                    .map_err(|_| FEATURES.error(&key, "does not open in the new tables"))?;
                json!({"value":hex::encode(value)})
            }
            None => json!({"sha256":sha256,"size":size}),
            Some(_) => return Err(FEATURES.error(&key, "is in the wrong place")),
        };
        shape.add(&FEATURES, key, record)?;
    }
    Ok(shape)
}
async fn read_sign_ins(tx: &mut Tx, sealer: &Sealer, shape: &mut Shape) -> Result<(), String> {
    let open = |kind: &Kind, table: &str, key: &str, sealed: &[u8]| {
        sealer
            .open(&auth_binding(table, key), sealed)
            .ok()
            .and_then(|clear| serde_json::from_slice::<Value>(&clear).ok())
            .ok_or_else(|| kind.error(key, "does not open in the new tables"))
    };
    type Session = (String, Option<String>, i64, bool, i64, Vec<u8>);
    let rows: Vec<Session> = sqlx::query_as(
        "SELECT key,group_key,expires_at,refresh_started,refresh_until,sealed FROM auth_sessions",
    )
    .fetch_all(&mut **tx)
    .await
    .map_err(|error| refused(SESSIONS.name, error))?;
    for (key, group, expires_at, started, until, sealed) in rows {
        let mut record = open(&SESSIONS, "auth_sessions", &key, &sealed)?;
        if record["group"] != json!(group)
            || record["tokens"]["expires_at"] != json!(expires_at)
            || until != 0
        {
            return Err(SESSIONS.error(&key, "is not the same in the new tables"));
        }
        record["refresh_started"] = json!(started);
        shape.add(&SESSIONS, key, record)?;
    }
    for (kind, table) in [(&LOGINS, "auth_logins"), (&STATES, "auth_states")] {
        let rows: Vec<(String, i64, Vec<u8>)> =
            sqlx::query_as(sqlx::AssertSqlSafe(format!("SELECT key,expires_at,sealed FROM {table}")))
                .fetch_all(&mut **tx)
                .await
                .map_err(|error| refused(kind.name, error))?;
        for (key, expires_at, sealed) in rows {
            let record = open(kind, table, &key, &sealed)?;
            if record["expires_at"] != json!(expires_at) {
                return Err(kind.error(&key, "is not the same in the new tables"));
            }
            shape.add(kind, key, record)?;
        }
    }
    let rows: Vec<(String,)> = sqlx::query_as("SELECT key FROM auth_groups")
        .fetch_all(&mut **tx)
        .await
        .map_err(|error| refused(GROUPS.name, error))?;
    for (key,) in rows {
        shape.add(&GROUPS, key, Value::Null)?;
    }
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT binding,login_key FROM auth_attempts")
        .fetch_all(&mut **tx)
        .await
        .map_err(|error| refused(ATTEMPTS.name, error))?;
    for (binding, login) in rows {
        shape.add(&ATTEMPTS, binding, json!(login))?;
    }
    Ok(())
}
