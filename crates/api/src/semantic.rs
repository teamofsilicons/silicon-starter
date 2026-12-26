//! Gemini Embedding 2 integration and local similarity helpers.
//!
//! Embeddings 2 does not accept the `task_type` request field.  Retrieval
//! instructions are included in the text prompt as recommended by Google's
//! API documentation, so callers only need to indicate whether the input is
//! a search query or an indexed document.

use crate::{block_records, catalog};
use serde::Deserialize;
use sqlx::PgPool;
use tokio::task::JoinSet;

const EMBED_ENDPOINT: &str =
    "https://generativelanguage.googleapis.com/v1beta/models/gemini-embedding-2:embedContent";
/// Missing embeddings are made this many side by side.
const SIDE_BY_SIDE: usize = 4;
const OUTPUT_DIMENSIONALITY: u16 = 768;

#[derive(Deserialize)]
struct EmbedResponse {
    #[serde(default)]
    embedding: Option<EmbeddingValues>,
    // The SDK calls this field `embeddings`; accepting it also keeps this
    // client tolerant of API gateways that return the batch-shaped response.
    #[serde(default)]
    embeddings: Vec<EmbeddingValues>,
}

#[derive(Deserialize)]
struct EmbeddingValues {
    values: Vec<f32>,
}

/// The way to Gemini. Without a key, searching compares words only.
#[derive(Clone)]
pub struct Embedder {
    http: reqwest::Client,
    key: String,
    endpoint: String,
}
impl Embedder {
    pub fn from_env(http: reqwest::Client) -> Option<Self> {
        let key = std::env::var("GEMINI_API_KEY").ok()?;
        (!key.trim().is_empty()).then(|| Self::new(http, key, EMBED_ENDPOINT.into()))
    }
    pub fn new(http: reqwest::Client, key: String, endpoint: String) -> Self {
        Self {
            http,
            key,
            endpoint,
        }
    }
}

/// Where the embedding of a text is kept.
#[derive(Clone)]
pub enum Place {
    Starter(String),
    Block { id: String, version: String },
}
/// Makes the embeddings of these texts and saves them, so that the next search finds them. The
/// answer has the same order. What fails is compared by words; after a few failures no other is begun.
pub async fn embed_missing(
    embedder: &Embedder,
    db: &PgPool,
    texts: Vec<(Place, String)>,
) -> Vec<Option<Vec<f32>>> {
    let mut made = vec![None; texts.len()];
    let mut waiting = texts.into_iter().enumerate();
    let mut running = JoinSet::new();
    let mut failed = 0;
    loop {
        while failed < SIDE_BY_SIDE
            && running.len() < SIDE_BY_SIDE
            && let Some((index, (place, text))) = waiting.next()
        {
            let (embedder, db) = (embedder.clone(), db.clone());
            running.spawn(async move {
                let embedding = embedder.embed(&text, false).await.ok()?;
                // Not saved is not lost: the next search makes it again.
                let _ = match place {
                    Place::Starter(id) => {
                        catalog::keep_embedding(&db, &id, &text, &embedding).await
                    }
                    Place::Block { id, version } => {
                        block_records::keep_embedding(&db, &id, &version, &embedding).await
                    }
                };
                Some((index, embedding))
            });
        }
        match running.join_next().await {
            Some(Ok(Some((index, embedding)))) => made[index] = Some(embedding),
            Some(_) => failed += 1,
            None => return made,
        }
    }
}

impl Embedder {
    /// Generate an embedding for a retrieval query or an indexed document.
    ///
    /// `is_query` selects the asymmetric retrieval prompt recommended for
    /// `gemini-embedding-2`: queries use a search task prefix, while documents
    /// use the title/text structure.
    pub async fn embed(&self, text: &str, is_query: bool) -> Result<Vec<f32>, String> {
        let formatted = if is_query {
            format!("task: search result | query: {text}")
        } else {
            format!("title: none | text: {text}")
        };
        let body = serde_json::json!({
            "model": "models/gemini-embedding-2",
            "content": { "parts": [{ "text": formatted }] },
            "output_dimensionality": OUTPUT_DIMENSIONALITY,
        });

        let response = self
            .http
            .post(&self.endpoint)
            .timeout(std::time::Duration::from_secs(20))
            .header("x-goog-api-key", &self.key)
            .json(&body)
            .send()
            .await
            .map_err(|error| format!("Gemini embedding request failed: {error}"))?;
        let status = response.status();
        let payload = response
            .text()
            .await
            .map_err(|error| format!("failed reading Gemini embedding response: {error}"))?;
        if !status.is_success() {
            return Err(format!("Gemini embedding API returned {status}: {payload}"));
        }

        let parsed: EmbedResponse = serde_json::from_str(&payload)
            .map_err(|error| format!("invalid Gemini embedding response: {error}"))?;
        parsed
            .embedding
            .or_else(|| parsed.embeddings.into_iter().next())
            .map(|embedding| embedding.values)
            .filter(|values| !values.is_empty())
            .ok_or_else(|| "Gemini embedding response contained no values".to_string())
    }
}

/// Return cosine similarity in the range [-1, 1]. Mismatched or zero-length
/// vectors have no meaningful similarity and return 0.
pub fn cosine(left: &[f32], right: &[f32]) -> f32 {
    if left.is_empty() || left.len() != right.len() {
        return 0.0;
    }
    let (dot, left_norm, right_norm) = left.iter().zip(right).fold(
        (0.0_f32, 0.0_f32, 0.0_f32),
        |(dot, left_norm, right_norm), (&a, &b)| {
            (dot + a * b, left_norm + a * a, right_norm + b * b)
        },
    );
    let denominator = left_norm.sqrt() * right_norm.sqrt();
    if denominator == 0.0 {
        0.0
    } else {
        (dot / denominator).clamp(-1.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AppState, SearchQuery, Visibility, search,
        testing::{ALICE, BOB, copies, headers, sql},
        tests::pushed,
    };
    use axum::{
        Json, Router,
        extract::{Query, State},
        http::{HeaderMap, StatusCode},
        routing::post,
    };
    use serde_json::{Value, json};
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        },
        time::Duration,
    };

    #[derive(Clone, Default)]
    struct Gemini {
        asked: Arc<AtomicUsize>,
        at_once: Arc<AtomicUsize>,
        most_at_once: Arc<AtomicUsize>,
        broken: Arc<AtomicBool>,
    }
    async fn answer(
        State(gemini): State<Gemini>,
        Json(body): Json<Value>,
    ) -> Result<Json<Value>, StatusCode> {
        gemini.asked.fetch_add(1, SeqCst);
        let now = gemini.at_once.fetch_add(1, SeqCst) + 1;
        gemini.most_at_once.fetch_max(now, SeqCst);
        tokio::time::sleep(Duration::from_millis(30)).await;
        gemini.at_once.fetch_sub(1, SeqCst);
        if gemini.broken.load(SeqCst) {
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
        let text = body["content"]["parts"][0]["text"].as_str().unwrap();
        if text.contains("s.other-0") {
            return Err(StatusCode::BAD_REQUEST);
        }
        // Two meanings: about cats, or not.
        let cats = text.contains("cat") || text.contains("feline");
        let values = if cats { [1.0, 0.1] } else { [0.1, 1.0] };
        Ok(Json(json!({"embedding":{"values":values}})))
    }
    async fn with_gemini() -> (Gemini, AppState, AppState) {
        let gemini = Gemini::default();
        let app = Router::new()
            .route("/", post(answer))
            .with_state(gemini.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let (mut here, mut there) = copies().await;
        // Added while Gemini was not there yet.
        for n in 1..10 {
            pushed(&here, &format!("s.other-{n}"), Visibility::Public, b"x").await;
        }
        pushed(&here, "s.cat", Visibility::Public, b"x").await;
        pushed(&here, "s.secret-cat", Visibility::Private, b"x").await;
        for s in [&mut here, &mut there] {
            let embedder = Embedder::new(s.http.clone(), "key".into(), address.clone());
            s.embedder = Some(embedder);
        }
        (gemini, here, there)
    }
    async fn find(s: &AppState, headers: HeaderMap, q: &str) -> Vec<String> {
        let query = Query(SearchQuery { q: Some(q.into()) });
        let Json(found) = search(State(s.clone()), headers, query).await.unwrap();
        found
            .iter()
            .map(|item| item["id"].as_str().unwrap().to_owned())
            .collect()
    }

    #[tokio::test]
    async fn a_search_asks_once_when_all_embeddings_are_saved() {
        let (gemini, here, there) = with_gemini().await;
        let asked = || gemini.asked.swap(0, SeqCst);
        let first = find(&here, headers(BOB), "feline").await;
        assert_eq!((first[0].as_str(), first.len()), ("s.cat", 10));
        assert_eq!(asked(), 1 + 10, "the query and all that Bob may see");
        assert!(gemini.most_at_once.load(SeqCst) <= SIDE_BY_SIDE);
        // The other copy finds them saved, in the same order.
        assert_eq!(find(&there, headers(BOB), "feline").await, first);
        assert_eq!(asked(), 1);
        // What is private is found, and embedded, only for its owner.
        let mine = find(&there, headers(ALICE), "feline").await;
        assert_eq!(mine[..2], ["s.cat", "s.secret-cat"]);
        assert_eq!(asked(), 1 + 1);
        assert_eq!(find(&here, headers(BOB), "feline").await, first);
        assert_eq!(asked(), 1);
        // Another text needs another embedding.
        sql(
            &here,
            "UPDATE starters SET description = 'cat' WHERE id = 's.other-3'",
        )
        .await;
        let changed = find(&there, headers(BOB), "feline").await;
        assert_eq!(changed[..2], ["s.cat", "s.other-3"]);
        assert_eq!(asked(), 1 + 1);
    }

    #[tokio::test]
    async fn a_text_that_gemini_refuses_does_not_keep_the_others_out() {
        let (gemini, mut here, there) = with_gemini().await;
        // It comes first, and by its words it is no result.
        here.embedder = None;
        pushed(&here, "s.other-0", Visibility::Public, b"x").await;
        assert_eq!(find(&there, headers(BOB), "feline").await.len(), 10);
        gemini.asked.store(0, SeqCst);
        assert_eq!(find(&there, headers(BOB), "OTHER-0").await.len(), 11);
        assert_eq!(gemini.asked.load(SeqCst), 1 + 1);
    }

    #[tokio::test]
    async fn a_search_works_without_gemini_and_a_push_prepares_the_next_one() {
        let (gemini, here, there) = with_gemini().await;
        gemini.broken.store(true, SeqCst);
        assert_eq!(find(&here, headers(BOB), "OTHER-3").await, ["s.other-3"]);
        assert_eq!(gemini.asked.swap(0, SeqCst), 1);
        gemini.broken.store(false, SeqCst);
        pushed(&here, "s.new-cat", Visibility::Public, b"x").await;
        // The embedding of the push is made after its answer.
        for _ in 0..100 {
            let saved: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM starters WHERE id = 's.new-cat' AND embedding IS NOT NULL",
            )
            .fetch_one(&there.db)
            .await
            .unwrap();
            if saved == 1 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the push did not save an embedding");
    }
}
