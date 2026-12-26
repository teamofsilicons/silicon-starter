//! Every Team of Silicons address the CLI uses. Nothing else spells one out.
//!
//! Servers answer on `backend.<app>.teamofsilicons.com`; pages people open are on
//! `<app>.teamofsilicons.com`. Each address can change without a new build. The order is
//! command-line flag, environment variable, `starter config`, then the default here.
//! The CLI only calls Starter's own server; the others are links it prints.
use crate::session::{self, Result, normalize_api};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf};

pub struct Address {
    /// The `starter config` name, which is also the command-line flag.
    pub name: &'static str,
    env: &'static str,
    default: &'static str,
}
pub const STARTER_BACKEND: Address = Address {
    name: "starter-backend-url",
    env: "SILICON_STARTER_BACKEND_URL",
    default: "https://backend.starter.teamofsilicons.com",
};
pub const STARTER_PAGES: Address = Address {
    name: "starter-url",
    env: "SILICON_STARTER_URL",
    default: "https://starter.teamofsilicons.com",
};
pub const ACCOUNTS_PAGES: Address = Address {
    name: "accounts-url",
    env: "SILICON_ACCOUNTS_URL",
    default: "https://accounts.teamofsilicons.com",
};
pub const APPS_PAGES: Address = Address {
    name: "apps-url",
    env: "SILICON_APPS_URL",
    default: "https://apps.teamofsilicons.com",
};
const ALL: [&Address; 4] = [
    &STARTER_BACKEND,
    &STARTER_PAGES,
    &ACCOUNTS_PAGES,
    &APPS_PAGES,
];
type Settings = BTreeMap<String, String>;

impl Address {
    pub fn resolve(&self, flag: Option<&str>) -> Result<String> {
        let (value, source) = self.choose(flag, std::env::var(self.env).ok(), &load()?);
        normalize_api(&value).map_err(|error| format!("{source}: {error}").into())
    }
    fn choose(
        &self,
        flag: Option<&str>,
        env: Option<String>,
        saved: &Settings,
    ) -> (String, String) {
        if let Some(value) = flag {
            return (value.into(), format!("--{}", self.name));
        }
        if let Some(value) = env.filter(|value| !value.trim().is_empty()) {
            return (value.trim().into(), self.env.into());
        }
        if let Some(value) = saved.get(self.name) {
            return (value.clone(), format!("starter config {}", self.name));
        }
        (self.default.into(), "default".into())
    }
}
fn path() -> PathBuf {
    silicon_starter_core::local::data_dir().join("settings.json")
}
fn load() -> Result<Settings> {
    let Some(bytes) = session::read_private(&path())? else {
        return Ok(Settings::new());
    };
    serde_json::from_slice(&bytes)
        .map_err(|_| format!("{} is not valid; correct or remove it", path().display()).into())
}
fn named(name: &str) -> Result<&'static Address> {
    ALL.into_iter()
        .find(|address| address.name == name)
        .ok_or_else(|| {
            let names: Vec<_> = ALL.iter().map(|address| address.name).collect();
            format!("unknown setting `{name}`; expected {}", names.join(", ")).into()
        })
}
/// Every address, its value now, and what set it.
pub fn list() -> Result<Value> {
    let saved = load()?;
    Ok(ALL
        .iter()
        .map(|address| {
            let (value, source) = address.choose(None, std::env::var(address.env).ok(), &saved);
            (
                address.name.to_owned(),
                json!({"value":value,"source":source}),
            )
        })
        .collect::<serde_json::Map<_, _>>()
        .into())
}
pub fn set(name: &str, value: &str) -> Result<()> {
    let address = named(name)?;
    let value = normalize_api(value).map_err(|error| format!("{name}: {error}"))?;
    let mut saved = load()?;
    saved.insert(address.name.into(), value);
    session::private_write(&path(), &saved)
}
pub fn unset(name: &str) -> Result<()> {
    let address = named(name)?;
    let mut saved = load()?;
    saved.remove(address.name);
    if saved.is_empty() {
        session::remove(&path())
    } else {
        session::private_write(&path(), &saved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flag_then_environment_then_saved_setting_then_default() {
        let saved = Settings::from([(
            "starter-backend-url".to_owned(),
            "https://saved.example".to_owned(),
        )]);
        let env = || Some("https://env.example".to_owned());
        let chosen = |flag, env, saved: &Settings| STARTER_BACKEND.choose(flag, env, saved).0;
        assert_eq!(
            chosen(Some("https://flag.example"), env(), &saved),
            "https://flag.example"
        );
        assert_eq!(chosen(None, env(), &saved), "https://env.example");
        assert_eq!(chosen(None, None, &saved), "https://saved.example");
        assert_eq!(
            chosen(None, Some(" ".into()), &Settings::new()),
            "https://backend.starter.teamofsilicons.com"
        );
    }
}
