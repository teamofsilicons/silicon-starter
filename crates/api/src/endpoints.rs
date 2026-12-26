//! Every Team of Silicons address this server uses. Nothing else spells one out.
//!
//! Servers answer on `backend.<app>.teamofsilicons.com`. Pages people open are on
//! `<app>.teamofsilicons.com`; this server serves none and never fetches from there.
//! Each address comes from the environment, so one build works for any company.

/// Also where sign-ins saved before they recorded their Accounts server came from.
pub const ACCOUNTS_BACKEND: &str = "https://backend.accounts.teamofsilicons.com";
const BRIEFCASE_BACKEND: &str = "https://backend.briefcase.teamofsilicons.com";
const STARTER_PAGES: &str = "https://starter.teamofsilicons.com";

/// Silicon Accounts' server. Its sign-in page comes from its discovery document.
pub fn accounts_backend() -> Result<String, String> {
    let name = "SILICON_ACCOUNTS_BACKEND_URL";
    // Whoever set only the former name wants another Accounts than ours. Going on would
    // send their people's sign-ins to the wrong one.
    if std::env::var_os("ACCOUNTS_URL").is_some() && std::env::var_os(name).is_none() {
        return Err(format!("ACCOUNTS_URL has a new name: {name}"));
    }
    address(name, ACCOUNTS_BACKEND)
}
/// Silicon Briefcase's server.
pub fn briefcase_backend() -> Result<String, String> {
    address("SILICON_BRIEFCASE_BACKEND_URL", BRIEFCASE_BACKEND)
}
/// Starter's own pages: the only origin whose browser code may call this server, and
/// where people return after signing in.
pub fn starter_pages() -> Result<String, String> {
    let pages = address("SILICON_STARTER_URL", STARTER_PAGES)?;
    let origin = url::Url::parse(&pages)
        .map_err(|_| "Invalid service URL")?
        .origin()
        .ascii_serialization();
    if origin == pages {
        Ok(pages)
    } else {
        Err("SILICON_STARTER_URL must be an address without a path".into())
    }
}

fn address(name: &str, default: &str) -> Result<String, String> {
    choose(name, std::env::var(name).ok(), default)
}
fn choose(name: &str, value: Option<String>, default: &str) -> Result<String, String> {
    let value = value.unwrap_or_default();
    let value = value.trim().trim_end_matches('/');
    if value.is_empty() {
        return Ok(default.into());
    }
    validate_url(value).map_err(|error| format!("{name}: {error}"))?;
    Ok(value.into())
}
/// HTTPS only, except on this machine.
pub fn validate_url(value: &str) -> Result<(), String> {
    let url = url::Url::parse(value).map_err(|_| "Invalid service URL")?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if (url.scheme() != "https" && !(url.scheme() == "http" && local))
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("Service URLs require HTTPS, or HTTP on loopback".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chosen(value: Option<&str>) -> Result<String, String> {
        choose("NAME", value.map(Into::into), "https://default.example")
    }

    #[test]
    fn the_environment_wins_over_the_default() {
        assert_eq!(
            chosen(Some("https://set.example/")).unwrap(),
            "https://set.example"
        );
        assert_eq!(chosen(None).unwrap(), "https://default.example");
        // An empty line in the environment file is not an address.
        assert_eq!(chosen(Some(" ")).unwrap(), "https://default.example");
    }

    #[test]
    fn plain_http_is_only_for_this_machine() {
        assert_eq!(
            chosen(Some("http://127.0.0.1:4000")).unwrap(),
            "http://127.0.0.1:4000"
        );
        for refused in [
            "http://accounts.example",
            "https://user:pass@accounts.example",
            "https://accounts.example/?next=1",
            "accounts.example",
        ] {
            let error = chosen(Some(refused)).unwrap_err();
            assert!(error.starts_with("NAME: "), "{refused}: {error}");
        }
    }
}
