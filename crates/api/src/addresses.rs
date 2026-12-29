//! What every request and every answer has in common, whichever handler works on it: the address,
//! the shape of an error, and the pages of a list. Handlers know only the addresses under `/v1`.
use axum::{
    Json,
    body::Body,
    extract::Request,
    http::{StatusCode, Uri, uri::PathAndQuery},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde_json::{Map, Value, json, value::RawValue};

/// Marks a request that came to an old address.
#[derive(Clone, Copy)]
pub(crate) struct Old;

/// The only place that knows the old addresses. `starter` up to 0.5 and the website use them:
/// `/api/v1/...`, `/auth/...` and `/webhooks/accounts`.
pub(crate) async fn current(mut request: Request) -> Request {
    if let Some(path) = renamed(request.uri().path()) {
        let address = match request.uri().query() {
            Some(query) => format!("{path}?{query}"),
            None => path,
        };
        if let Ok(address) = PathAndQuery::try_from(address) {
            let mut parts = request.uri().clone().into_parts();
            parts.path_and_query = Some(address);
            if let Ok(uri) = Uri::from_parts(parts) {
                *request.uri_mut() = uri;
                request.extensions_mut().insert(Old);
            }
        }
    }
    request
}
fn renamed(path: &str) -> Option<String> {
    if path == "/auth/cli/status" {
        return Some("/v1/auth/session".into());
    }
    if path.starts_with("/auth/") || path == "/webhooks/accounts" {
        return Some(format!("/v1{path}"));
    }
    let rest = path.strip_prefix("/api/v1/")?;
    // Only starters: the download of a block is an address of its own.
    let starter = rest
        .strip_prefix("starters/")
        .and_then(|rest| rest.strip_suffix("/download"));
    Some(match starter {
        Some(id) => format!("/v1/starters/{id}/archive"),
        None => format!("/v1/{rest}"),
    })
}

/// Gives every error the same shape: `{"error":{"code","message","hint"}}`. Handlers may answer with
/// a status alone, with a sentence, or with a code and more.
pub(crate) async fn one_error(request: Request, next: Next) -> Response {
    let response = next.run(request).await;
    let status = response.status();
    if !status.is_client_error() && !status.is_server_error() {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let bytes = axum::body::to_bytes(body, 64 * 1024)
        .await
        .unwrap_or_default();
    let mut whole = match serde_json::from_slice(&bytes) {
        Ok(Value::Object(whole)) => whole,
        _ => Map::new(),
    };
    let mut error = match whole.remove("error") {
        Some(Value::Object(error)) => error,
        Some(Value::String(message)) => Map::from_iter([("message".into(), json!(message))]),
        // What axum says about a request that it cannot read.
        _ => match std::str::from_utf8(&bytes) {
            Ok(text) if whole.is_empty() && !text.trim().is_empty() => {
                Map::from_iter([("message".into(), json!(text))])
            }
            _ => Map::new(),
        },
    };
    let (code, message, hint) = usual(status);
    for (field, usual) in [("code", code), ("message", message), ("hint", hint)] {
        error.entry(field).or_insert_with(|| json!(usual));
    }
    whole.insert("error".into(), Value::Object(error));
    parts.headers.remove("content-length");
    parts.headers.remove("content-type");
    (parts, Json(whole)).into_response()
}
fn usual(status: StatusCode) -> (&'static str, &'static str, &'static str) {
    match status.as_u16() {
        400 | 415 | 422 => (
            "invalid_request",
            "The request is not valid",
            "Correct the request. GET /v1/openapi.json describes every call.",
        ),
        401 => (
            "sign_in_required",
            "This needs a sign-in",
            "Sign in on the website or with `starter login`, then try again.",
        ),
        403 => (
            "forbidden",
            "This account may not do that",
            "Use the account that owns it.",
        ),
        404 => (
            "not_found",
            "Nothing here by that name",
            "Check the name. If it is private, sign in as its owner.",
        ),
        405 => (
            "method_not_allowed",
            "This address does not take that method",
            "GET /v1/openapi.json describes every call.",
        ),
        409 => (
            "conflict",
            "This does not fit what is there now",
            "Look at what is there now before you try again.",
        ),
        413 => ("too_large", "This is too large", "Send less at once."),
        500 => (
            "internal",
            "Starter made a mistake",
            "Try again. If it stays, report it at https://github.com/teamofsilicons/silicon-starter/issues.",
        ),
        _ => (
            "unavailable",
            "Starter cannot do this at the moment",
            "Try again in a moment.",
        ),
    }
}

const PAGE: usize = 50;
const LARGEST_PAGE: usize = 100;

/// Turns the complete list of a handler into one page: `{"items":[...],"next":"50"}`. An old address
/// gives the whole list, as it always did.
pub(crate) async fn pages(request: Request, next: Next) -> Response {
    if request.extensions().get::<Old>().is_some() || request.method() != "GET" {
        return next.run(request).await;
    }
    let Some((start, limit)) = wanted(request.uri().query().unwrap_or_default()) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":{
                "code":"invalid_page",
                "message":format!("limit is a number from 1 to {LARGEST_PAGE}, cursor is the `next` of the page before"),
                "hint":"Leave out both for the first page.",
            }})),
        )
            .into_response();
    };
    let response = next.run(request).await;
    if response.status() != StatusCode::OK {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let page = axum::body::to_bytes(body, usize::MAX)
        .await
        .ok()
        .and_then(|bytes| page_of(&bytes, start, limit));
    let Some(page) = page else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    parts.headers.remove("content-length");
    Response::from_parts(parts, Body::from(page))
}
fn wanted(query: &str) -> Option<(usize, usize)> {
    let (mut start, mut limit) = (0, PAGE);
    for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
        match name.as_ref() {
            "cursor" => start = value.parse().ok()?,
            "limit" => limit = value.parse().ok()?,
            _ => {}
        }
    }
    (1..=LARGEST_PAGE)
        .contains(&limit)
        .then_some((start, limit))
}
fn page_of(list: &[u8], start: usize, limit: usize) -> Option<Vec<u8>> {
    let all: Vec<&RawValue> = serde_json::from_slice(list).ok()?;
    let rest = all.get(start..).unwrap_or_default();
    let next = (rest.len() > limit).then(|| (start + limit).to_string());
    #[derive(serde::Serialize)]
    struct Page<'a> {
        items: &'a [&'a RawValue],
        next: Option<String>,
    }
    let items = &rest[..rest.len().min(limit)];
    serde_json::to_vec(&Page { items, next }).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Visibility, router,
        testing::{ALICE, BOB, headers, state},
        tests::pushed,
    };
    use std::collections::BTreeSet;

    const DESCRIPTION: &str = include_str!("../openapi.json");

    struct Site {
        http: reqwest::Client,
        address: String,
    }
    impl Site {
        async fn open(state: crate::AppState) -> Self {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
            let none = reqwest::redirect::Policy::none();
            let http = reqwest::Client::builder().redirect(none).build().unwrap();
            Self { http, address }
        }
        async fn ask(&self, method: &str, path: &str, who: Option<&str>) -> (u16, String) {
            let method = method.to_uppercase().parse().unwrap();
            let mut request = self.http.request(method, format!("{}{path}", self.address));
            if let Some(who) = who {
                request = request.headers(headers(who));
            }
            let answer = request.send().await.unwrap();
            (answer.status().as_u16(), answer.text().await.unwrap())
        }
        async fn get(&self, path: &str) -> Value {
            let (status, text) = self.ask("GET", path, None).await;
            assert_eq!(status, 200, "{path}: {text}");
            serde_json::from_str(&text).unwrap()
        }
    }

    #[test]
    fn an_old_address_leads_to_the_new_one() {
        for (old, new) in [
            ("/api/v1/starters", "/v1/starters"),
            ("/api/v1/starters/s.a", "/v1/starters/s.a"),
            ("/api/v1/starters/s.a/download", "/v1/starters/s.a/archive"),
            ("/api/v1/blocks/g.a/download", "/v1/blocks/g.a/download"),
            ("/auth/cli", "/v1/auth/cli"),
            ("/auth/cli/status", "/v1/auth/session"),
            ("/webhooks/accounts", "/v1/webhooks/accounts"),
        ] {
            assert_eq!(renamed(old).as_deref(), Some(new), "{old}");
        }
        for current in ["/v1/starters", "/healthz", "/api/v2/starters", "/auth"] {
            assert_eq!(renamed(current), None, "{current}");
        }
    }

    #[tokio::test]
    async fn old_and_new_addresses_give_the_same_answers() {
        let s = state().await;
        pushed(&s, "s.udd", Visibility::Public, b"bundle").await;
        pushed(&s, "s.hidden", Visibility::Private, b"bundle").await;
        let site = Site::open(s).await;
        for (old, new) in [
            ("/api/v1/starters/s.udd", "/v1/starters/s.udd"),
            (
                "/api/v1/starters/s.udd/download?ref=1",
                "/v1/starters/s.udd/archive?ref=1",
            ),
            (
                "/api/v1/starters/s.udd/archive?mode=pull",
                "/v1/starters/s.udd/archive?mode=pull",
            ),
            ("/api/v1/starters/s.hidden", "/v1/starters/s.hidden"),
            ("/auth/session", "/v1/auth/session"),
            ("/auth/cli/status", "/v1/auth/session"),
            ("/auth/login", "/v1/auth/login"),
        ] {
            for who in [None, Some(ALICE), Some(BOB)] {
                let answer = site.ask("GET", new, who).await;
                assert_eq!(site.ask("GET", old, who).await, answer, "{old} {who:?}");
            }
        }
        for (list, items) in [("starters", 1), ("search?q=udd", 1), ("blocks", 0)] {
            let old = site.get(&format!("/api/v1/{list}")).await;
            let new = site.get(&format!("/v1/{list}")).await;
            assert_eq!(old.as_array().unwrap().len(), items, "{list}");
            assert_eq!(new, json!({"items":old,"next":null}), "{list}");
        }
        // A private starter is as private as before, whichever way somebody comes.
        for path in ["/v1/starters/s.hidden/archive", "/v1/starters/s.hidden"] {
            assert_eq!(site.ask("GET", path, None).await.0, 404);
            assert_eq!(site.ask("GET", path, Some(BOB)).await.0, 404);
            assert_eq!(site.ask("GET", path, Some(ALICE)).await.0, 200);
        }
    }

    #[tokio::test]
    async fn a_list_has_pages_and_an_old_address_gives_all_of_it() {
        let s = state().await;
        for n in 0..5 {
            pushed(&s, &format!("s.n{n}"), Visibility::Public, b"x").await;
        }
        let site = Site::open(s).await;
        let (mut seen, mut path) = (Vec::new(), "/v1/starters?limit=2".to_owned());
        loop {
            let page = site.get(&path).await;
            let items = page["items"].as_array().unwrap();
            assert!(items.len() <= 2);
            seen.extend(items.iter().map(|x| x["id"].as_str().unwrap().to_owned()));
            match page["next"].as_str() {
                Some(next) => path = format!("/v1/starters?limit=2&cursor={next}"),
                None => break,
            }
        }
        assert_eq!(seen, ["s.n0", "s.n1", "s.n2", "s.n3", "s.n4"]);
        let all = site.get("/api/v1/starters?limit=2").await;
        assert_eq!(all.as_array().unwrap().len(), 5);
        let after = site.get("/v1/starters?cursor=99").await;
        assert_eq!(after, json!({"items":[],"next":null}));
        for wrong in ["limit=0", "limit=101", "limit=x", "cursor=-1"] {
            let (status, text) = site.ask("GET", &format!("/v1/search?{wrong}"), None).await;
            assert_eq!(status, 400, "{wrong}");
            assert!(text.contains("invalid_page"), "{text}");
        }
    }

    #[tokio::test]
    async fn every_error_has_the_same_shape() {
        let site = Site::open(state().await).await;
        for (method, path, who, status, code) in [
            ("GET", "/v1/starters/s.no", None, 404, "not_found"),
            ("GET", "/v1/nothing", None, 404, "no_such_address"),
            ("GET", "/", None, 404, "no_such_address"),
            ("DELETE", "/v1/starters", None, 405, "method_not_allowed"),
            (
                "POST",
                "/v1/starters/s.no/star",
                None,
                401,
                "sign_in_required",
            ),
            ("POST", "/v1/starters", Some(ALICE), 415, "invalid_request"),
            (
                "GET",
                "/v1/starters?visibility=x",
                None,
                400,
                "invalid_request",
            ),
            (
                "POST",
                "/v1/starters/s.no/fork",
                Some(BOB),
                404,
                "not_found",
            ),
            ("GET", "/v1/auth/login", None, 400, "invalid_request"),
            ("POST", "/v1/webhooks/accounts", None, 503, "unavailable"),
        ] {
            let (seen, text) = site.ask(method, path, who).await;
            let error = &serde_json::from_str::<Value>(&text).unwrap()["error"];
            assert_eq!(
                (seen, error["code"].as_str()),
                (status, Some(code)),
                "{path}"
            );
            for field in ["message", "hint"] {
                assert!(
                    error[field].as_str().is_some_and(|x| !x.is_empty()),
                    "{text}"
                );
            }
        }
        for health in ["/health", "/healthz"] {
            assert_eq!(site.ask("GET", health, None).await, (200, "ok".into()));
        }
    }

    #[tokio::test]
    async fn the_description_has_every_address_and_no_other() {
        let api: Value = serde_json::from_str(DESCRIPTION).unwrap();
        assert_eq!(api["info"]["version"], env!("CARGO_PKG_VERSION"));
        let mut described = BTreeSet::new();
        let site = Site::open(state().await).await;
        for (path, methods) in api["paths"].as_object().unwrap() {
            for (method, call) in methods.as_object().unwrap() {
                described.insert((path.clone(), method.clone()));
                assert!(call["summary"].is_string(), "{method} {path}");
                for name in path.split('{').skip(1) {
                    let name = name.split('}').next().unwrap();
                    let mut given = call["parameters"].as_array().unwrap().iter();
                    assert!(given.any(|p| p["name"] == name), "{method} {path}");
                }
                let real = path.replace("{id}", "s.no");
                let (status, text) = site.ask(method, &real, None).await;
                assert!(
                    status != 405 && !text.contains("no_such_address"),
                    "{method} {path}"
                );
                let codes = call["responses"].as_object().unwrap();
                assert!(
                    codes.contains_key(&status.to_string()) || codes.contains_key("default"),
                    "{method} {path}: {status}"
                );
            }
        }
        // The routes as the source names them.
        let source = include_str!("lib.rs");
        let mut routed = BTreeSet::new();
        for route in source.split(".route(").skip(1) {
            let path = route.split('"').nth(1).unwrap();
            let end = route.find("\n        .").unwrap_or(route.len());
            for method in ["get", "post"] {
                if route[..end].contains(&format!("{method}(")) {
                    routed.insert((path.to_owned(), method.to_owned()));
                }
            }
        }
        assert_eq!(described, routed);
    }
}
