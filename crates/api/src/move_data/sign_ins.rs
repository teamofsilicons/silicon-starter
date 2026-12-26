//! The former sign-in file and the SQLite file of unfinished publications.
use super::{
    catalogue::{File, stored},
    shape::{self, Field::*, *},
};
use crate::{objects, seal};
use rusqlite::{Connection, types::ValueRef};
use serde_json::{Map, Value, json};

const MAGIC: &[u8] = b"STARTER-ACCT\0";
const PLACE: &[u8] = b"starter-accounts-session-store";
/// These bytes go to the bucket, because they are as large as what somebody publishes.
pub const BYTES: &str = "publication-bytes";

const STORE: [&str; 5] = ["sessions", "groups", "logins", "states", "attempts"];
const TOKENS: Fields = &[
    ("access_token", Text),
    ("refresh_token", Text),
    ("access_expires_at", Seconds),
    ("expires_at", Seconds),
    ("actor", Any),
    ("context_id", Text),
];
const SESSION: Fields = &[
    ("secret", Text),
    ("tokens", Record(TOKENS)),
    ("group", MaybeText),
    ("refresh_started", Flag),
    ("accounts", MaybeText),
];
const LOGIN: Fields = &[
    ("binding", Text),
    ("expires_at", Seconds),
    ("session", Text),
    ("completed", Bool),
];
const ATTEMPT: Fields = &[
    ("attempt_id", Text),
    ("identity_kind", Text),
    ("return_to", Text),
    ("popup", Bool),
    ("challenge", Text),
];
const STATE: Fields = &[
    ("group", Text),
    ("expires_at", Seconds),
    ("verifier", Text),
    ("attempt", Record(ATTEMPT)),
    ("receipt", MaybeText),
    ("accounts", MaybeText),
];

/// Expired entries are moved too; the server removes them when it always did. `accounts` is written
/// into the entries that do not say which Accounts they belong to.
pub fn read(
    bytes: &[u8],
    sealer: &seal::Sealer,
    accounts: Option<&str>,
    shape: &mut Shape,
) -> Result<(), String> {
    let sealed = bytes
        .strip_prefix(MAGIC)
        .ok_or("The old sign-in file is not one of the former server's")?;
    let clear = sealer
        .open(PLACE, sealed)
        .map_err(|_| "The old sign-in file does not open with STARTER_AUTH_ENCRYPTION_KEY")?;
    let store: Value =
        serde_json::from_slice(&clear).map_err(|_| "The old sign-in file is not readable")?;
    let store = store
        .as_object()
        .ok_or("The old sign-in file is not readable")?;
    if let Some(name) = unknown(store, STORE.into_iter()) {
        return Err(format!(
            "The old sign-in file has the field `{name}`, which the new tables have no place for"
        ));
    }
    for (kind, name, fields) in [
        (&SESSIONS, "sessions", SESSION),
        (&LOGINS, "logins", LOGIN),
        (&STATES, "states", STATE),
    ] {
        for (key, value) in part(store, name)? {
            let mut entry = shape::read(kind, key, value, fields)?;
            if let Some(ours) = accounts
                && let Some(unsaid) = entry.get_mut("accounts").filter(|value| value.is_null())
            {
                *unsaid = json!(ours);
            }
            shape.add(kind, key, entry)?;
        }
    }
    for group in store
        .get("groups")
        .and_then(Value::as_array)
        .ok_or("The old sign-in file has no usable `groups`")?
    {
        let group = group.as_str().ok_or("browser groups: one is not a text")?;
        shape.add(&GROUPS, group, Value::Null)?;
    }
    for (binding, login) in part(store, "attempts")? {
        if !login.is_string() {
            return Err(ATTEMPTS.error(binding, "is not a text"));
        }
        shape.add(&ATTEMPTS, attempt_key(binding), login.clone())?;
    }
    Ok(())
}
/// The former file was encrypted as a whole. A binding holds the key a CLI chose for its sign-in, so
/// the shared table keeps only its hash, like every other key there.
fn attempt_key(binding: &str) -> String {
    shape::hash(binding.as_bytes())
}
/// The former server always wrote all five parts, and did not start without one.
fn part<'a>(store: &'a Map<String, Value>, name: &str) -> Result<&'a Map<String, Value>, String> {
    store
        .get(name)
        .and_then(Value::as_object)
        .ok_or_else(|| format!("The old sign-in file has no usable `{name}`"))
}

/// The key of a publication record in the shape: its three parts, without a way to mix them up.
pub fn feature_id(namespace: &str, kind: &str, id: &str) -> String {
    json!([namespace, kind, id]).to_string()
}
/// `db` is a private copy, see `old.rs`.
pub fn read_features(
    db: &Connection,
    sealer: &seal::Sealer,
    shape: &mut Shape,
    files: &mut Vec<File>,
) -> Result<(), String> {
    let failed = |_| "The old publication file could not be read";
    let healthy: String = db
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(failed)?;
    if healthy != "ok" {
        return Err("The old publication file is damaged, or its copy is".into());
    }
    let columns: Vec<String> = db
        .prepare(
            "SELECT m.name || '.' || c.name FROM sqlite_master m JOIN pragma_table_info(m.name) c \
             WHERE m.type='table' ORDER BY 1",
        )
        .and_then(|mut all| all.query_map([], |row| row.get(0))?.collect())
        .map_err(failed)?;
    let known = [
        "feature_items.id",
        "feature_items.kind",
        "feature_items.namespace",
        "feature_items.value",
        "feature_locks.expires_at",
        "feature_locks.namespace",
        "feature_locks.owner",
    ];
    if let Some(name) = columns.iter().find(|name| !known.contains(&name.as_str())) {
        return Err(format!(
            "The old publication file has the field `{name}`, which the new tables have no place for"
        ));
    }
    if columns.len() != known.len() {
        return Err("The old publication file misses a table or a field".into());
    }
    let running: i64 = db
        .query_row(
            "SELECT count(*) FROM feature_locks WHERE expires_at>=?1",
            [chrono::Utc::now().timestamp()],
            |row| row.get(0),
        )
        .map_err(failed)?;
    if running > 0 {
        return Err(format!(
            "{running} publication(s) are still running. Stop the old server, wait two minutes and start again"
        ));
    }
    let mut all = db
        .prepare("SELECT namespace,kind,id,value FROM feature_items")
        .map_err(failed)?;
    let mut rows = all.query([]).map_err(failed)?;
    while let Some(row) = rows.next().map_err(failed)? {
        let text = |index| row.get::<_, String>(index).map_err(failed);
        let (namespace, kind, id) = (text(0)?, text(1)?, text(2)?);
        let key = feature_id(&namespace, &kind, &id);
        let sealed = match row.get_ref(3).map_err(failed)? {
            ValueRef::Blob(sealed) => sealed.to_vec(),
            _ => return Err(FEATURES.error(&key, "has no usable value")),
        };
        sealer
            .open(&seal::feature_binding(&namespace, &kind, &id), &sealed)
            .map_err(|_| FEATURES.error(&key, "does not open with STARTER_AUTH_ENCRYPTION_KEY"))?;
        if kind == BYTES {
            shape.add(&FEATURES, &key, stored(&sealed))?;
            files.push(File {
                place: objects::Kind::Publication,
                kind: &FEATURES,
                id: key,
                bytes: sealed,
            });
        } else {
            shape.add(&FEATURES, key, json!({"value": hex::encode(sealed)}))?;
        }
    }
    Ok(())
}
