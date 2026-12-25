use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub mod blocks;
pub mod local;
pub mod seed;
pub mod template;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Starter {
    pub id: String,
    pub name: String,
    pub description: String,
    pub owner: String,
    #[serde(default)]
    pub owner_uuid: String,
    pub visibility: Visibility,
    pub version: String,
    pub downloads: u64,
    pub stars: u64,
    pub updated_at: DateTime<Utc>,
    pub tags: Vec<String>,
    pub yaml: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    #[default]
    Public,
    Private,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Version {
    pub version: String,
    pub commit: String,
    pub notes: String,
    pub published_at: DateTime<Utc>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Discussion {
    pub id: String,
    pub starter_id: String,
    pub parent_id: Option<String>,
    pub author: String,
    #[serde(default)]
    pub author_uuid: String,
    pub body: String,
    pub created_at: DateTime<Utc>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct CreateStarter {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub visibility: Visibility,
    pub yaml: String,
    #[serde(default)]
    pub tags: Vec<String>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct CreateDiscussion {
    pub body: String,
    pub parent_id: Option<String>,
}

pub fn valid_id(id: &str) -> bool {
    id.strip_prefix("s:").is_some_and(valid_name)
        || id.strip_prefix("s.").is_some_and(valid_slug)
        || id.len() <= 128
            && id.split_once('.').is_some_and(|(handle, name)| {
                !handle.is_empty()
                    && handle
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                    && valid_slug(name)
            })
}

/// `s:name`, as `.silicon` files write it. `s.name` and creator-qualified IDs remain aliases.
pub fn canonical_starter_id(id: &str) -> Result<String, String> {
    if !valid_id(id) {
        return Err("starter id must be s:<name>".into());
    }
    let name = id
        .strip_prefix("s:")
        .unwrap_or_else(|| id.split_once('.').unwrap().1);
    Ok(format!("s:{name}"))
}

/// The canonical ID for a new starter, which never takes a creator-qualified alias.
pub fn new_starter_id(id: &str) -> Result<String, String> {
    if !(id.starts_with("s:") || id.starts_with("s.")) || !valid_id(id) {
        return Err(
            "starter id must be s:<name>, using lowercase letters, digits or hyphens".into(),
        );
    }
    canonical_starter_id(id)
}

/// A registry name: `cat`, or `ring.cat` for the app ring's `cat`. Names never hold a dot,
/// so a dot always means an app.
pub fn valid_name(name: &str) -> bool {
    valid_slug(name)
        || name
            .split_once('.')
            .is_some_and(|(app, slug)| valid_app(app) && valid_slug(slug))
}

/// App ids as Silicon Accounts and Silicon Apps issue them: never a dot.
pub fn valid_app(app: &str) -> bool {
    (2..=40).contains(&app.len())
        && app
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// The app that owns a canonical id (`ring` for `i:ring.cat` or `s:ring.desk`), if any.
pub fn app_of(id: &str) -> Option<&str> {
    Some(id.split_once(':')?.1.split_once('.')?.0)
}

/// The starter's main file: `classic.silicon` for `s:classic`, `desk.silicon` for `s:ring.desk`.
pub fn main_file_name(id: &str) -> Result<String, String> {
    let id = canonical_starter_id(id)?;
    Ok(format!(
        "{}.silicon",
        id.rsplit(['.', ':']).next().unwrap_or_default()
    ))
}

pub fn valid_slug(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Parse the public `Y.X` release notation and return numeric components.
pub fn release_version(value: &str) -> Result<(u64, u64), String> {
    let (major, minor) = value
        .split_once('.')
        .ok_or_else(|| "version must use Y.X notation".to_string())?;
    if major.is_empty()
        || minor.is_empty()
        || !major.bytes().all(|b| b.is_ascii_digit())
        || !minor.bytes().all(|b| b.is_ascii_digit())
    {
        return Err("version must use Y.X notation with numeric components".into());
    }
    Ok((
        major
            .parse()
            .map_err(|_| "version component is too large")?,
        minor
            .parse()
            .map_err(|_| "version component is too large")?,
    ))
}
pub fn validate_silicon_yaml(text: &str) -> Result<(), String> {
    let value: serde_yaml::Value =
        serde_yaml::from_str(text).map_err(|e| format!("silicon.yaml is invalid YAML: {e}"))?;
    let map = value
        .as_mapping()
        .ok_or("silicon.yaml must contain a mapping at its root")?;
    for key in ["silicon", "isi", "access", "flow"] {
        if !map.contains_key(serde_yaml::Value::String(key.into())) {
            return Err(format!(
                "silicon.yaml is missing required top-level key `{key}`"
            ));
        }
    }
    if !map[&serde_yaml::Value::String("silicon".into())].is_mapping() {
        return Err("silicon must be a mapping".into());
    }
    if !map[&serde_yaml::Value::String("isi".into())].is_mapping() {
        return Err("isi must be a mapping".into());
    }
    Ok(())
}
/// A starter's main file is `.silicon` text with at least one isi. Starters made before the
/// `.silicon` language have a `silicon.yaml`, recognised by its top-level `silicon:` key.
pub fn validate_main(text: &str) -> Result<(), String> {
    if text.lines().any(|line| line.starts_with("silicon:")) {
        return validate_silicon_yaml(text);
    }
    blocks::declares(
        text.as_bytes(),
        "the starter's main .silicon file",
        "isi",
        "at least one isi",
    )
}

/// `<name>.silicon` (`classic.silicon` for `s:classic`), then a legacy `silicon.yaml`, then the
/// only `.silicon` file at the root.
pub fn main_file(dir: &Path, id: Option<&str>) -> Result<PathBuf, String> {
    let name = id.map(main_file_name).transpose()?;
    if let Some(name) = &name {
        let named = dir.join(name);
        if named.exists() {
            return Ok(named);
        }
    }
    let legacy = dir.join("silicon.yaml");
    if legacy.exists() {
        return Ok(legacy);
    }
    let mut found = fs::read_dir(dir)
        .map_err(|e| format!("cannot read {}: {e}", dir.display()))?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "silicon"));
    match (found.next(), found.next()) {
        (Some(only), None) => Ok(only),
        (Some(_), Some(_)) => Err(format!(
            "{} has several .silicon files; name the starter's main file after it, like {}",
            dir.display(),
            name.as_deref().unwrap_or("classic.silicon")
        )),
        (None, _) => Err(format!(
            "missing the starter's main .silicon file in {}",
            dir.display()
        )),
    }
}

pub fn validate_directory(path: &Path) -> Result<(), String> {
    let main = main_file(path, None)?;
    validate_main(
        &fs::read_to_string(&main).map_err(|e| format!("cannot read {}: {e}", main.display()))?,
    )
}

/// What `starter new` writes: a silicon that answers every DM. Build on top of it.
pub fn seed_silicon(name: &str) -> String {
    format!(
        "# {name}: answers every DM it gets. Build on top of this.\n#\n#   silicon run {name}.silicon\n\nid   = \"si:{name}\"\napps = [dm]\n\nisi helper:\n    model = fast\n\non ting.dm.new:\n    send(isi.helper, ting, session=ting.conversation)\n"
    )
}

#[cfg(test)]
mod namespace_tests {
    use super::*;

    #[test]
    fn canonical_starters_and_legacy_references() {
        for id in ["s:udd", "s.udd", "alice.udd"] {
            assert_eq!(canonical_starter_id(id).unwrap(), "s:udd");
        }
        assert_eq!(new_starter_id("s.udd").unwrap(), "s:udd");
        assert_eq!(new_starter_id("s:ring.desk").unwrap(), "s:ring.desk");
        assert_eq!(app_of("s:ring.desk"), Some("ring"));
        assert_eq!(app_of("alice.udd"), None);
        assert_eq!(main_file_name("s:ring.desk").unwrap(), "desk.silicon");
        assert_eq!(main_file_name("s.udd").unwrap(), "udd.silicon");
        assert!(new_starter_id("alice.udd").is_err());
        for invalid in ["s.", "s:", "s.Upper", "s:a.b", "s.a.b", "s.a/b", "udd"] {
            assert!(!valid_id(invalid), "{invalid}");
        }
    }

    #[test]
    fn main_files_are_silicon_or_legacy_yaml() {
        validate_main(&seed_silicon("demo")).unwrap();
        validate_main("silicon:\n  id: si:x\nisi:\n  a: {}\naccess: {}\nflow: []\n").unwrap();
        assert!(
            validate_main("silicon:\n  id: si:x\n")
                .unwrap_err()
                .contains("missing")
        );
        assert!(
            validate_main("id = \"si:x\"\n")
                .unwrap_err()
                .contains("at least one isi")
        );

        let dir = std::env::temp_dir().join(format!("starter-main-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        assert!(main_file(&dir, Some("s:classic")).is_err());
        fs::write(dir.join("helper.silicon"), seed_silicon("helper")).unwrap();
        assert!(main_file(&dir, None).unwrap().ends_with("helper.silicon"));
        fs::write(dir.join("map.silicon"), "").unwrap();
        assert!(
            main_file(&dir, Some("s:classic"))
                .unwrap_err()
                .contains("classic.silicon")
        );
        fs::write(dir.join("classic.silicon"), "").unwrap();
        assert!(
            main_file(&dir, Some("s.classic"))
                .unwrap()
                .ends_with("classic.silicon")
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
