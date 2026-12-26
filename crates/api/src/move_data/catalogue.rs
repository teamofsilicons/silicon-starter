//! The former catalogue: one JSON document with everything that was published.
use super::shape::{self, Field::*, *};
use crate::{namespaces, objects};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde_json::{Map, Value, json};
use uuid::Uuid;

const PARTS: [&str; 10] = [
    "blocks",
    "starters",
    "starter_aliases",
    "versions",
    "discussions",
    "bundles",
    "bundle_commits",
    "account_event_ids",
    "account_profile_updated_at",
    "briefcase_entries",
];
const VISIBILITY: Field = Choice(&["public", "private"]);
const STARTER: Fields = &[
    ("id", Text),
    ("name", Text),
    ("description", Text),
    ("owner", Text),
    ("owner_uuid", TextOrEmpty),
    ("visibility", VISIBILITY),
    ("version", Text),
    ("downloads", Count),
    ("stars", Count),
    ("updated_at", Time),
    ("tags", Texts),
    ("yaml", Text),
];
const VERSION: Fields = &[
    ("version", Text),
    ("commit", Text),
    ("notes", Text),
    ("published_at", Time),
];
const DISCUSSION: Fields = &[
    ("id", Text),
    ("starter_id", Text),
    ("parent_id", MaybeText),
    ("author", Text),
    ("author_uuid", TextOrEmpty),
    ("body", Text),
    ("created_at", Time),
];
const BLOCK: Fields = &[
    ("id", Text),
    ("kind", Choice(&["gene", "isi", "function"])),
    ("name", Text),
    ("description", Text),
    ("owner", Text),
    ("owner_uuid", TextOrEmpty),
    ("visibility", VISIBILITY),
    ("version", Text),
    ("downloads", Count),
    ("updated_at", Time),
];
const BLOCK_ENTRY: Fields = &[("block", Record(BLOCK)), ("versions", Any)];
const BLOCK_VERSION: Fields = &[
    ("version", Text),
    ("published_at", Time),
    ("content_base64", Text),
    ("search_text", Text),
    ("embedding", Vector),
    ("briefcase_entry", MaybeId),
];

/// One file for the bucket, with the record it belongs to.
pub struct File {
    pub place: objects::Kind,
    pub kind: &'static Kind,
    pub id: String,
    pub bytes: Vec<u8>,
}
/// How a record names its file.
pub fn stored(bytes: &[u8]) -> Value {
    let stored = objects::Stored::of(bytes);
    json!({"sha256": stored.sha256, "size": stored.size})
}

/// The same steps as the former server's start: owners, then names, then the records.
pub fn read(
    mut payload: Value,
    owners: &Owners,
    shape: &mut Shape,
    files: &mut Vec<File>,
) -> Result<(), String> {
    check_parts(&payload)?;
    owners.apply(&mut payload);
    let payload = namespaces::migrate(payload)?;
    let parts = payload.as_object().ok_or("invalid starter snapshot")?;

    for (id, value) in part(parts, "starters")? {
        shape.add(&STARTERS, id, shape::read(&STARTERS, id, value, STARTER)?)?;
    }
    for (alias, id) in part(parts, "starter_aliases")? {
        shape.add(&ALIASES, alias, text(&ALIASES, alias, id)?)?;
    }
    for (id, value) in part(parts, "bundles")? {
        let bytes = decode(&BUNDLES, id, value)?;
        shape.add(&BUNDLES, id, stored(&bytes))?;
        files.push(File {
            place: objects::Kind::Bundle,
            kind: &BUNDLES,
            id: id.clone(),
            bytes,
        });
    }
    for (id, commit) in part(parts, "bundle_commits")? {
        shape.add(&COMMITS, id, text(&COMMITS, id, commit)?)?;
    }
    // An empty list means "nothing", exactly like a starter that is not in the list at all: the API
    // answers `[]` for both. So neither leaves a trace in the new tables.
    for (id, value) in part(parts, "versions")? {
        for (index, value) in list(&VERSIONS, id, value)?.iter().enumerate() {
            let place = numbered(id, index);
            let mut record = shape::read(&VERSIONS, &place, value, VERSION)?;
            record["starter_id"] = json!(id);
            shape.add(&VERSIONS, place, record)?;
        }
    }
    for (id, value) in part(parts, "discussions")? {
        for (index, value) in list(&DISCUSSIONS, id, value)?.iter().enumerate() {
            let place = numbered(id, index);
            let record = shape::read(&DISCUSSIONS, &place, value, DISCUSSION)?;
            if record["starter_id"] != json!(id) {
                return Err(DISCUSSIONS.error(&place, "names another starter"));
            }
            shape.add(&DISCUSSIONS, place, record)?;
        }
    }
    for (id, value) in part(parts, "blocks")? {
        let entry = shape::read(&BLOCKS, id, value, BLOCK_ENTRY)?;
        shape.add(&BLOCKS, id, entry["block"].clone())?;
        for (index, value) in list(&BLOCKS, id, &entry["versions"])?.iter().enumerate() {
            let place = numbered(id, index);
            let mut record = shape::read(&BLOCK_VERSIONS, &place, value, BLOCK_VERSION)?;
            let content = record
                .as_object_mut()
                .and_then(|record| record.remove("content_base64"))
                .unwrap_or_default();
            let bytes = decode(&BLOCK_VERSIONS, &place, &content)?;
            record["content"] = stored(&bytes);
            record["block_id"] = json!(id);
            shape.add(&BLOCK_VERSIONS, &place, record)?;
            files.push(File {
                place: objects::Kind::Block,
                kind: &BLOCK_VERSIONS,
                id: place,
                bytes,
            });
        }
    }
    for (key, entry) in part(parts, "briefcase_entries")? {
        let entry = entry
            .as_str()
            .and_then(|entry| Uuid::parse_str(entry).ok())
            .ok_or_else(|| ENTRIES.error(key, "is not a UUID"))?;
        shape.add(&ENTRIES, key, json!(entry))?;
    }
    if let Some(events) = parts.get("account_event_ids") {
        for event in list(&EVENTS, "", events)? {
            let id = event.as_str().ok_or("account events: one is not a text")?;
            // The former server kept a set, so a repeated id was one id.
            if !shape.has(&EVENTS, id) {
                shape.add(&EVENTS, id, Value::Null)?;
            }
        }
    }
    for (account, updated) in part(parts, "account_profile_updated_at")? {
        let time = updated
            .as_str()
            .and_then(shape::time)
            .ok_or_else(|| PROFILES.error(account, "is not a time"))?;
        shape.add(&PROFILES, account, time)?;
    }
    Ok(())
}
/// Before `namespaces::migrate`, which expects records to be objects.
fn check_parts(payload: &Value) -> Result<(), String> {
    let parts = payload.as_object().ok_or("invalid starter snapshot")?;
    if let Some(name) = unknown(parts, PARTS.into_iter()) {
        return Err(format!(
            "The old catalogue has the field `{name}`, which the new tables have no place for"
        ));
    }
    for (kind, name) in [(&STARTERS, "starters"), (&BLOCKS, "blocks")] {
        for (id, record) in part(parts, name)? {
            let record = if name == "blocks" {
                record.get("block").unwrap_or(&Value::Null)
            } else {
                record
            };
            if !record.is_object() {
                return Err(kind.error(id, "is not an object"));
            }
        }
    }
    for (id, comments) in part(parts, "discussions")? {
        if !list(&DISCUSSIONS, id, comments)?
            .iter()
            .all(Value::is_object)
        {
            return Err(DISCUSSIONS.error(id, "has a comment that is not an object"));
        }
    }
    Ok(())
}
/// A part that is not there was written before the server had it, and is empty.
fn part<'a>(
    parts: &'a Map<String, Value>,
    name: &str,
) -> Result<impl Iterator<Item = (&'a String, &'a Value)>, String> {
    let part = match parts.get(name) {
        None => None,
        Some(Value::Object(part)) => Some(part),
        Some(_) => return Err(format!("The old catalogue has no usable `{name}`")),
    };
    Ok(part.into_iter().flatten())
}
fn list<'a>(kind: &Kind, id: &str, value: &'a Value) -> Result<&'a Vec<Value>, String> {
    value
        .as_array()
        .ok_or_else(|| kind.error(id, "is not a list"))
}
fn text(kind: &Kind, id: &str, value: &Value) -> Result<Value, String> {
    if value.is_string() {
        Ok(value.clone())
    } else {
        Err(kind.error(id, "is not a text"))
    }
}
fn decode(kind: &Kind, id: &str, value: &Value) -> Result<Vec<u8>, String> {
    let text = value.as_str().unwrap_or("?");
    BASE64
        .decode(text)
        .ok()
        // The API serves the file as Base64 again, so it must become the same text.
        .filter(|bytes| BASE64.encode(bytes) == text)
        .ok_or_else(|| kind.error(id, "has a file that is not valid Base64"))
}

/// Explicit operator mapping only: never infer ownership from a mutable account handle.
#[derive(Default)]
pub struct Owners(Vec<(String, String, String)>);
impl Owners {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mapping: std::collections::BTreeMap<String, Value> =
            serde_json::from_str(text).map_err(|_| "The owner mapping is not a JSON object")?;
        mapping
            .into_iter()
            .map(|(old, account)| {
                let uuid = account["uuid"]
                    .as_str()
                    .ok_or("owner mapping requires uuid")?;
                if !Uuid::parse_str(uuid)
                    .is_ok_and(|parsed| !parsed.is_nil() && parsed.to_string() == uuid)
                {
                    return Err(
                        "owner mapping requires a canonical nonempty account UUID".to_owned()
                    );
                }
                let id = account["id"]
                    .as_str()
                    .filter(|id| valid_account_id(id))
                    .ok_or("owner mapping requires a canonical Carbon or Silicon id")?;
                Ok((old, uuid.to_owned(), id.to_owned()))
            })
            .collect::<Result<_, _>>()
            .map(Self)
    }
    fn apply(&self, payload: &mut Value) {
        for (old, uuid, id) in &self.0 {
            for part in ["starters", "blocks"] {
                let Some(entries) = payload.get_mut(part).and_then(Value::as_object_mut) else {
                    continue;
                };
                for entry in entries.values_mut() {
                    let item = if part == "blocks" {
                        &mut entry["block"]
                    } else {
                        entry
                    };
                    if item["owner"] == *old
                        && item["owner_uuid"].as_str().is_none_or(str::is_empty)
                    {
                        item["owner_uuid"] = json!(uuid);
                        item["owner"] = json!(id);
                    }
                }
            }
        }
    }
}
fn valid_account_id(id: &str) -> bool {
    id.strip_prefix("c:")
        .or_else(|| id.strip_prefix("si:"))
        .is_some_and(|handle| {
            (3..=30).contains(&handle.len())
                && handle
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
        })
}
