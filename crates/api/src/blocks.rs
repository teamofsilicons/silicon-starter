//! Immutable, content-addressed interpreter blocks stored alongside starter metadata.
use super::*;
use block_records::{Listed, NewVersion, Saved};
use serde::{Deserialize, Serialize};
use silicon_starter_core::blocks::{self as core, Block, BlockKind, BlockVersion};

#[derive(Deserialize, Serialize)]
pub struct PublishBlock {
    id: String,
    name: Option<String>,
    description: Option<String>,
    visibility: Option<Visibility>,
    text: Option<String>,
    archive_base64: Option<String>,
}
type ApiError = (StatusCode, Json<serde_json::Value>);
fn error(status: StatusCode, message: impl Into<String>) -> ApiError {
    (status, Json(json!({"error":message.into()})))
}

async fn visible(
    s: &AppState,
    headers: &HeaderMap,
    with_texts: bool,
) -> Result<Vec<Listed>, StatusCode> {
    let account = account_or_none(s, headers).await;
    let mut items = block_records::list(&s.db, &account, with_texts).await?;
    items.sort_by(|a, b| {
        b.block
            .updated_at
            .cmp(&a.block.updated_at)
            .then_with(|| a.block.id.cmp(&b.block.id))
    });
    Ok(items)
}
pub async fn list(
    State(s): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<Block>>, StatusCode> {
    let term = q.q.unwrap_or_default().to_lowercase();
    Ok(Json(
        visible(&s, &headers, !term.is_empty())
            .await?
            .into_iter()
            .filter(|entry| {
                q.owner
                    .as_ref()
                    .is_none_or(|owner| owner == &entry.block.owner)
            })
            .filter(|entry| {
                q.visibility.as_ref().is_none_or(|v| {
                    std::mem::discriminant(v) == std::mem::discriminant(&entry.block.visibility)
                })
            })
            .filter(|entry| term.is_empty() || searchable(entry).to_lowercase().contains(&term))
            .map(|entry| entry.block)
            .collect(),
    ))
}
fn searchable(entry: &Listed) -> String {
    format!(
        "{} {} {} {}",
        entry.block.id, entry.block.name, entry.block.description, entry.search_text
    )
}

pub async fn search_items(s: &AppState, headers: &HeaderMap) -> Result<Vec<Found>, StatusCode> {
    Ok(visible(s, headers, true)
        .await?
        .into_iter()
        .map(|entry| Found {
            item: json!(entry.block),
            text: searchable(&entry),
            embedding: entry.embedding,
            place: semantic::Place::Block {
                id: entry.block.id,
                version: entry.block.version,
            },
        })
        .collect())
}

async fn readable(s: &AppState, headers: &HeaderMap, id: &str) -> Result<Block, StatusCode> {
    let id = core::canonical_id(id).map_err(|_| StatusCode::BAD_REQUEST)?;
    let block = block_records::find(&s.db, &id)
        .await?
        .ok_or(StatusCode::NOT_FOUND)?;
    if matches!(block.visibility, Visibility::Private)
        && !authenticated_session(s, headers)
            .await
            .is_ok_and(|session| require_owner(&session, &block.owner_uuid).is_ok())
    {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(block)
}
pub async fn show(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Block>, StatusCode> {
    Ok(Json(readable(&s, &headers, &id).await?))
}
pub async fn versions(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Vec<BlockVersion>>, StatusCode> {
    let block = readable(&s, &headers, &id).await?;
    let mut versions = block_records::versions(&s.db, &block.id).await?;
    versions.reverse();
    Ok(Json(versions))
}
async fn payload(
    s: &AppState,
    headers: &HeaderMap,
    reference: &str,
    query: &HashMap<String, String>,
) -> Result<(String, serde_json::Value), StatusCode> {
    let (id, suffix) = reference
        .split_once('@')
        .map_or((reference, None), |(id, version)| (id, Some(version)));
    let block = readable(s, headers, id).await?;
    let requested = query
        .get("version")
        .or_else(|| query.get("ref"))
        .map(String::as_str)
        .or(suffix)
        .unwrap_or("latest");
    let version = if requested == "latest" {
        &block.version
    } else {
        requested
    };
    let file = block_records::file(&s.db, &block.id, version)
        .await?
        .ok_or(StatusCode::NOT_FOUND)?;
    let bytes = s.objects.get(Kind::Block, &file).await.map_err(no_file)?;
    let mut value = json!({"id":block.id,"kind":block.kind,"version":version});
    if block.kind == BlockKind::Gene {
        value["text"] =
            json!(String::from_utf8(bytes).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?);
    } else {
        value["archive_base64"] = json!(BASE64.encode(bytes));
    }
    Ok((block.id, value))
}
pub async fn content(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    payload(&s, &headers, &id, &q)
        .await
        .map(|(_, value)| Json(value))
}
pub async fn download(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let (id, value) = payload(&s, &headers, &id, &q).await?;
    block_records::count_download(&s.db, &id).await?;
    Ok(Json(value))
}

fn refused(error: authority::Error) -> ApiError {
    (error.status, Json(error.value()))
}
fn taken() -> ApiError {
    error(
        StatusCode::CONFLICT,
        "this name is already taken; only the owning account can publish it",
    )
}
fn other_visibility() -> ApiError {
    error(
        StatusCode::CONFLICT,
        "block visibility cannot change after publication",
    )
}

pub async fn publish(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<PublishBlock>,
) -> Result<(StatusCode, Json<Block>), ApiError> {
    let session = authenticated_session(&s, &headers)
        .await
        .map_err(|status| error(status, "authentication required"))?;
    let action_key = feature_routes::key(&headers).map_err(refused)?;
    let id = core::canonical_id(&input.id).map_err(|e| error(StatusCode::BAD_REQUEST, e))?;
    let bytes = content_of(&input)?;
    let search_text =
        core::validate_payload(&input.id, &bytes).map_err(|e| error(StatusCode::BAD_REQUEST, e))?;
    // One publication at a time works on a name, on whichever copy. So the second of two accounts
    // hears that a new name is taken before anything of it reaches Briefcase.
    let turn = s
        .publications
        .lease(&json!(["block-name-v1", id]).to_string())
        .await
        .map_err(|e| refused(e.into()))?;
    let published = match briefcase::block_feature(&s, &session).await {
        Ok(feature) => {
            let content = Content { bytes, search_text };
            let published = publish_in_turn(
                &s,
                &session,
                feature.as_ref(),
                action_key,
                id,
                input,
                content,
            )
            .await;
            if let Some(feature) = feature {
                feature.release().await;
            }
            published
        }
        Err(e) => Err(refused(e)),
    };
    turn.release().await;
    published
}
struct Content {
    bytes: Vec<u8>,
    search_text: String,
}
fn content_of(input: &PublishBlock) -> Result<Vec<u8>, ApiError> {
    let (kind, _) = core::parse_id(&input.id).map_err(|e| error(StatusCode::BAD_REQUEST, e))?;
    match (kind, &input.text, &input.archive_base64) {
        (BlockKind::Gene, Some(text), None) => Ok(text.as_bytes().to_vec()),
        (BlockKind::Isi | BlockKind::Function, None, Some(encoded)) => {
            if encoded.len() > core::MAX_ARCHIVE_BYTES.div_ceil(3) * 4 {
                return Err(error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "ZIP exceeds the 8 MiB limit",
                ));
            }
            BASE64
                .decode(encoded)
                .map_err(|_| error(StatusCode::BAD_REQUEST, "invalid archive_base64"))
        }
        _ => Err(error(
            StatusCode::BAD_REQUEST,
            "submit text for genes or archive_base64 for ISIs and functions",
        )),
    }
}
async fn publish_in_turn(
    s: &AppState,
    session: &auth::SessionTokens,
    feature: Option<&authority::Feature>,
    action_key: &str,
    id: String,
    input: PublishBlock,
    Content { bytes, search_text }: Content,
) -> Result<(StatusCode, Json<Block>), ApiError> {
    if let Some(feature) = feature {
        briefcase::retain_block_intent(feature, action_key, &input)
            .await
            .map_err(refused)?;
    }
    let previous = block_records::find(&s.db, &id).await?;
    if previous
        .as_ref()
        .is_some_and(|block| require_owner(session, &block.owner_uuid).is_err())
    {
        return Err(taken());
    }
    if previous
        .as_ref()
        .zip(input.visibility.as_ref())
        .is_some_and(|(block, visibility)| {
            std::mem::discriminant(&block.visibility) != std::mem::discriminant(visibility)
        })
    {
        return Err(other_visibility());
    }
    let (kind, slug) = core::parse_id(&id).map_err(|e| error(StatusCode::BAD_REQUEST, e))?;
    let hash = core::content_hash(&bytes);
    let now = Utc::now();
    let mut block = Block {
        id: id.clone(),
        kind,
        name: input.name.unwrap_or_else(|| {
            previous
                .as_ref()
                .map(|block| block.name.clone())
                .unwrap_or_else(|| slug.into())
        }),
        description: input.description.unwrap_or_else(|| {
            previous
                .as_ref()
                .map(|block| block.description.clone())
                .unwrap_or_default()
        }),
        owner: session.actor_id().into(),
        owner_uuid: session.account_uuid().into(),
        visibility: input.visibility.unwrap_or_else(|| {
            previous
                .as_ref()
                .map(|block| block.visibility.clone())
                .unwrap_or_default()
        }),
        version: hash.clone(),
        downloads: previous.as_ref().map_or(0, |block| block.downloads),
        updated_at: now,
    };
    let known = previous.is_some() && block_records::file(&s.db, &id, &hash).await?.is_some();
    let new = if known {
        None
    } else {
        // Before Briefcase: when the bucket does not answer, nothing has happened yet.
        let file = s
            .objects
            .put(Kind::Block, bytes.clone())
            .await
            .map_err(|e| error(no_file(e), "The block could not be saved; try again"))?;
        let briefcase_entry = match feature {
            Some(feature) => Some(
                briefcase::publish_block(s, feature, &block, &bytes, action_key)
                    .await
                    .map_err(refused)?,
            ),
            // Preserve the existing explicitly unconfigured local registry mode.
            None => None,
        };
        let embedding = match &s.embedder {
            Some(embedder) => {
                let text = format!(
                    "{} {} {} {}",
                    block.id, block.name, block.description, search_text
                );
                embedder.embed(&text, false).await.ok()
            }
            None => None,
        };
        Some(NewVersion {
            version: BlockVersion {
                version: hash,
                published_at: now,
            },
            file,
            search_text,
            embedding,
            briefcase_entry,
        })
    };
    match block_records::save(&s.db, &block, new).await? {
        Saved::Published(downloads) => block.downloads = downloads,
        Saved::Taken => return Err(taken()),
        Saved::OtherVisibility => return Err(other_visibility()),
    }
    Ok((StatusCode::CREATED, Json(block)))
}
