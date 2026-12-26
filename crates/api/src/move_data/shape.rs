//! The old records by kind and id, as the JSON the former server kept. The same shape is built once
//! from the old data and once from the new tables, and the two must be equal.
use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use uuid::Uuid;

pub struct Kind {
    pub name: &'static str,
    /// Ids that belong to a person or a sign-in never appear in a message, only their hash.
    pub private: bool,
}
const fn open(name: &'static str) -> Kind {
    Kind {
        name,
        private: false,
    }
}
const fn private(name: &'static str) -> Kind {
    Kind {
        name,
        private: true,
    }
}
pub const STARTERS: Kind = open("starters");
pub const ALIASES: Kind = open("starter aliases");
pub const BUNDLES: Kind = open("starter bundles");
pub const COMMITS: Kind = open("bundle commits");
pub const VERSIONS: Kind = open("starter versions");
pub const DISCUSSIONS: Kind = open("comments");
pub const BLOCKS: Kind = open("blocks");
pub const BLOCK_VERSIONS: Kind = open("block versions");
pub const ENTRIES: Kind = open("briefcase entries");
pub const EVENTS: Kind = private("account events");
pub const PROFILES: Kind = private("account profiles");
pub const SESSIONS: Kind = private("sign-ins");
pub const GROUPS: Kind = private("browser groups");
pub const LOGINS: Kind = private("sign-in receipts");
pub const STATES: Kind = private("started sign-ins");
pub const ATTEMPTS: Kind = private("sign-in attempts");
pub const FEATURES: Kind = private("publication records");
pub const KINDS: [&Kind; 17] = [
    &STARTERS,
    &ALIASES,
    &BUNDLES,
    &COMMITS,
    &VERSIONS,
    &DISCUSSIONS,
    &BLOCKS,
    &BLOCK_VERSIONS,
    &ENTRIES,
    &EVENTS,
    &PROFILES,
    &SESSIONS,
    &GROUPS,
    &LOGINS,
    &STATES,
    &ATTEMPTS,
    &FEATURES,
];
impl Kind {
    /// Names the record, never its contents.
    pub fn error(&self, id: &str, problem: &str) -> String {
        let id = if self.private {
            format!("with the id hash {}", &hash(id.as_bytes())[..12])
        } else {
            id.escape_debug().to_string()
        };
        format!("{}: the record {id} {problem}", self.name)
    }
}
pub fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
/// Ids of records in a list: their place in it is part of the id, so a changed order is a difference.
pub fn numbered(owner: &str, index: usize) -> String {
    format!("{owner} #{index:08}")
}

pub type Records = BTreeMap<String, Value>;
#[derive(Default)]
pub struct Shape(BTreeMap<&'static str, Records>);
impl Shape {
    pub fn add(&mut self, kind: &Kind, id: impl Into<String>, record: Value) -> Result<(), String> {
        let id = id.into();
        let records = self.0.entry(kind.name).or_default();
        if records.contains_key(&id) {
            return Err(kind.error(&id, "is there twice"));
        }
        records.insert(id, record);
        Ok(())
    }
    pub fn has(&self, kind: &Kind, id: &str) -> bool {
        self.0
            .get(kind.name)
            .is_some_and(|records| records.contains_key(id))
    }
    pub fn of(&self, kind: &Kind) -> impl Iterator<Item = (&String, &Value)> {
        self.0.get(kind.name).into_iter().flatten()
    }
    /// Every kind with its count and checksum, or the first record that is not the same.
    pub fn compare(&self, new: &Self) -> Result<Vec<Line>, String> {
        let none = Records::new();
        let mut lines = Vec::new();
        for kind in KINDS {
            let old = self.0.get(kind.name).unwrap_or(&none);
            let new = new.0.get(kind.name).unwrap_or(&none);
            for id in old.keys().chain(new.keys()) {
                let problem = match (old.get(id), new.get(id)) {
                    (Some(old), Some(new)) if old == new => continue,
                    (Some(_), Some(_)) => "is not the same in the new tables",
                    (Some(_), None) => "is missing in the new tables",
                    _ => "is only in the new tables",
                };
                return Err(kind.error(id, problem));
            }
            let line = Line::of(kind.name, old);
            if line != Line::of(kind.name, new) {
                return Err(format!("{}: count or checksum differ", kind.name));
            }
            lines.push(line);
        }
        Ok(lines)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Line {
    pub kind: String,
    pub count: usize,
    pub sha256: String,
}
impl Line {
    pub fn of(kind: &str, records: &Records) -> Self {
        let mut sum = Sha256::new();
        for record in records {
            let text = serde_json::to_vec(&record).expect("JSON encodes");
            sum.update((text.len() as u64).to_be_bytes());
            sum.update(text);
        }
        Self {
            kind: kind.into(),
            count: records.len(),
            sha256: hex::encode(sum.finalize()),
        }
    }
}

/// What a field may hold. "Missing" is allowed exactly where the former server allowed it.
pub enum Field {
    Text,
    /// Missing means empty.
    TextOrEmpty,
    /// Missing means null.
    MaybeText,
    MaybeId,
    Count,
    Seconds,
    Time,
    Choice(&'static [&'static str]),
    Texts,
    /// Null, or numbers with the precision the former server kept (f32).
    Vector,
    Bool,
    /// Missing means false.
    Flag,
    Any,
    Record(Fields),
}
pub type Fields = &'static [(&'static str, Field)];

/// The record as the former server read it at its start. A field that nothing here knows is an error:
/// the new tables would lose it.
pub fn read(kind: &Kind, id: &str, value: &Value, fields: Fields) -> Result<Value, String> {
    read_fields(value, fields).map_err(|problem| kind.error(id, &problem))
}
fn read_fields(value: &Value, fields: Fields) -> Result<Value, String> {
    let object = value.as_object().ok_or("is not an object")?;
    if let Some(name) = unknown(object, fields.iter().map(|(name, _)| *name)) {
        return Err(format!(
            "has the field `{name}`, which the new tables have no place for"
        ));
    }
    let mut record = Map::new();
    for (name, field) in fields {
        let value = match field {
            Field::Record(fields) => read_fields(object.get(*name).unwrap_or(&Value::Null), fields)
                .map_err(|problem| format!("in `{name}` {problem}"))?,
            _ => field
                .read(object.get(*name))
                .ok_or_else(|| format!("has no usable value in `{name}`"))?,
        };
        record.insert((*name).into(), value);
    }
    Ok(Value::Object(record))
}
pub fn unknown(
    object: &Map<String, Value>,
    known: impl Iterator<Item = &'static str> + Clone,
) -> Option<&String> {
    object
        .keys()
        .find(|name| !known.clone().any(|known| known == name.as_str()))
}
impl Field {
    fn read(&self, value: Option<&Value>) -> Option<Value> {
        let present = value.filter(|value| !value.is_null());
        let text = || present.and_then(Value::as_str);
        Some(match self {
            Self::Text => json!(text()?),
            Self::TextOrEmpty if value.is_none() => json!(""),
            Self::TextOrEmpty => json!(text()?),
            Self::MaybeText | Self::MaybeId | Self::Vector if present.is_none() => Value::Null,
            Self::MaybeText => json!(text()?),
            Self::MaybeId => json!(Uuid::parse_str(text()?).ok()?),
            Self::Count => json!(present?.as_u64().filter(|n| i64::try_from(*n).is_ok())?),
            Self::Seconds => json!(present?.as_i64()?),
            Self::Time => time(text()?)?,
            Self::Choice(allowed) => json!(text().filter(|value| allowed.contains(value))?),
            Self::Texts => {
                let texts = present?.as_array()?;
                texts
                    .iter()
                    .all(Value::is_string)
                    .then(|| json!(texts.clone()))?
            }
            Self::Vector => json!(vector(present?)?),
            Self::Bool => json!(present?.as_bool()?),
            Self::Flag if value.is_none() => json!(false),
            Self::Flag => json!(present?.as_bool()?),
            Self::Any => value?.clone(),
            Self::Record(fields) => read_fields(value?, fields).ok()?,
        })
    }
}
/// Exactly the text the API serves for this time.
pub fn time(text: &str) -> Option<Value> {
    serde_json::from_value::<DateTime<Utc>>(json!(text))
        .ok()
        .map(|time| json!(time))
}
pub fn vector(value: &Value) -> Option<Vec<f32>> {
    value
        .as_array()?
        .iter()
        .map(|number| number.as_f64().map(|n| n as f32).filter(|n| n.is_finite()))
        .collect()
}
