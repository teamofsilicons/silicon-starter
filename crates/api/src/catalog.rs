//! The shared records of starters: every copy of the server reads and writes them here, so nothing
//! has to be kept in memory. Nothing in this file asks another service while it holds a connection.
use crate::{authority, objects::Stored};
use axum::{Json, http::StatusCode};
use chrono::{DateTime, Utc};
use silicon_starter_core::{Discussion, Starter, Version, Visibility, release_version};
use sqlx::{FromRow, PgConnection, PgPool};
use uuid::Uuid;

pub(crate) type Result<T> = std::result::Result<T, Failed>;

/// Why the database did not do it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failed {
    /// Nothing was changed; the same request can be sent again.
    Unavailable,
    /// The text contains a zero character, which Postgres never stores. Trying again cannot help.
    NotText,
}
impl Failed {
    pub(crate) fn status(self) -> StatusCode {
        match self {
            Self::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            Self::NotText => StatusCode::BAD_REQUEST,
        }
    }
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Unavailable => {
                "Starter catalog persistence failed; retry the original publication"
            }
            Self::NotText => "text must not contain a zero character",
        }
    }
    pub(crate) fn unreadable(what: &str) -> Self {
        tracing::error!(what, "a saved record cannot be read");
        Self::Unavailable
    }
}
impl From<sqlx::Error> for Failed {
    fn from(error: sqlx::Error) -> Self {
        // Only the kind of error: its text can repeat what somebody sent.
        let reason = match &error {
            sqlx::Error::Database(error) => {
                let code = error.code().unwrap_or_default();
                if matches!(code.as_ref(), "22021" | "22P05") {
                    return Self::NotText;
                }
                code.into_owned()
            }
            sqlx::Error::PoolTimedOut => "no connection was free in time".into(),
            sqlx::Error::Io(_) => "the connection broke".into(),
            _ => "unexpected answer".into(),
        };
        tracing::error!(reason, "the database did not answer a request");
        Self::Unavailable
    }
}
impl From<Failed> for StatusCode {
    fn from(failed: Failed) -> Self {
        failed.status()
    }
}
impl From<Failed> for (StatusCode, Json<serde_json::Value>) {
    fn from(failed: Failed) -> Self {
        (
            failed.status(),
            Json(serde_json::json!({"error":failed.message()})),
        )
    }
}
impl From<Failed> for authority::Error {
    fn from(failed: Failed) -> Self {
        match failed {
            Failed::Unavailable => Self::unavailable(failed.message()),
            Failed::NotText => Self::new(failed.status(), "invalid_text", failed.message()),
        }
    }
}

/// Exactly what the API serves: up to nine digits, while a Postgres time keeps six.
pub(crate) fn time_text(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true)
}
pub(crate) fn time(text: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text)
        .map(|time| time.with_timezone(&Utc))
        .map_err(|_| Failed::unreadable("time"))
}
pub(crate) fn visibility_text(visibility: &Visibility) -> &'static str {
    match visibility {
        Visibility::Public => "public",
        Visibility::Private => "private",
    }
}
pub(crate) fn visibility(text: &str) -> Result<Visibility> {
    match text {
        "public" => Ok(Visibility::Public),
        "private" => Ok(Visibility::Private),
        _ => Err(Failed::unreadable("visibility")),
    }
}
pub(crate) fn count(saved: i64) -> Result<u64> {
    saved.try_into().map_err(|_| Failed::unreadable("count"))
}
pub(crate) fn stored(sha256: Option<String>, size: Option<i64>) -> Option<Stored> {
    Some(Stored {
        sha256: sha256?,
        size: size?,
    })
}

const STARTER: &str = "id, name, description, owner, owner_uuid, visibility, version, downloads, stars, updated_at, tags, yaml";
#[derive(FromRow)]
struct StarterRow {
    id: String,
    name: String,
    description: String,
    owner: String,
    owner_uuid: String,
    visibility: String,
    version: String,
    downloads: i64,
    stars: i64,
    updated_at: String,
    tags: sqlx::types::Json<Vec<String>>,
    yaml: String,
}
impl TryFrom<StarterRow> for Starter {
    type Error = Failed;
    fn try_from(row: StarterRow) -> Result<Self> {
        Ok(Self {
            id: row.id,
            name: row.name,
            description: row.description,
            owner: row.owner,
            owner_uuid: row.owner_uuid,
            visibility: visibility(&row.visibility)?,
            version: row.version,
            downloads: count(row.downloads)?,
            stars: count(row.stars)?,
            updated_at: time(&row.updated_at)?,
            tags: row.tags.0,
            yaml: row.yaml,
        })
    }
}

/// Everything this account may see, or everything public for an empty one.
pub(crate) async fn starters(db: &PgPool, account_uuid: &str) -> Result<Vec<Starter>> {
    sqlx::query_as::<_, StarterRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {STARTER} FROM starters
         WHERE visibility = 'public' OR (owner_uuid <> '' AND owner_uuid = $1)
         ORDER BY id COLLATE \"C\""
    )))
    .bind(account_uuid)
    .fetch_all(db)
    .await?
    .into_iter()
    .map(TryInto::try_into)
    .collect()
}
/// What the search compares.
pub(crate) fn search_text(starter: &Starter) -> String {
    format!(
        "{} {} {} {} {}",
        starter.id,
        starter.name,
        starter.description,
        starter.tags.join(" "),
        starter.yaml
    )
}
pub(crate) struct Searched {
    pub starter: Starter,
    pub text: String,
    /// Only one that was made from this very text.
    pub embedding: Option<Vec<f32>>,
}
/// The same starters as `starters`, with their saved embeddings.
pub(crate) async fn searched(db: &PgPool, account_uuid: &str) -> Result<Vec<Searched>> {
    #[derive(FromRow)]
    struct Row {
        #[sqlx(flatten)]
        starter: StarterRow,
        embedding: Option<Vec<f32>>,
        embedding_of: Option<String>,
    }
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {STARTER}, embedding, embedding_of FROM starters
         WHERE visibility = 'public' OR (owner_uuid <> '' AND owner_uuid = $1)
         ORDER BY id COLLATE \"C\""
    )))
    .bind(account_uuid)
    .fetch_all(db)
    .await?;
    rows.into_iter()
        .map(|row| {
            let starter: Starter = row.starter.try_into()?;
            let text = search_text(&starter);
            let current = row.embedding_of == Some(text_hash(&text));
            Ok(Searched {
                starter,
                embedding: row.embedding.filter(|_| current),
                text,
            })
        })
        .collect()
}
fn text_hash(text: &str) -> String {
    Stored::of(text.as_bytes()).sha256
}
/// With the text it was made from: if the starter has changed by now, it does not count.
pub(crate) async fn keep_embedding(
    db: &PgPool,
    id: &str,
    text: &str,
    embedding: &[f32],
) -> Result<()> {
    sqlx::query("UPDATE starters SET embedding = $2, embedding_of = $3 WHERE id = $1")
        .bind(id)
        .bind(embedding)
        .bind(text_hash(text))
        .execute(db)
        .await?;
    Ok(())
}
/// By its id or by an older name.
pub(crate) async fn starter(db: &PgPool, id: &str) -> Result<Option<Starter>> {
    if id.contains('\0') {
        return Ok(None);
    }
    sqlx::query_as::<_, StarterRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {STARTER} FROM starters
         WHERE id = coalesce((SELECT starter_id FROM starter_aliases WHERE alias = $1), $1)"
    )))
    .bind(id)
    .fetch_optional(db)
    .await?
    .map(TryInto::try_into)
    .transpose()
}
/// The older names of a starter.
pub(crate) async fn aliases(db: &PgPool, starter_id: &str) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT alias FROM starter_aliases WHERE starter_id = $1 ORDER BY alias COLLATE \"C\"",
    )
    .bind(starter_id)
    .fetch_all(db)
    .await?)
}
/// False when the name is taken.
async fn insert(db: &mut PgConnection, starter: &Starter) -> Result<bool> {
    let added = sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO starters ({STARTER}) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
         ON CONFLICT (id) DO NOTHING"
    )))
    .bind(&starter.id)
    .bind(&starter.name)
    .bind(&starter.description)
    .bind(&starter.owner)
    .bind(&starter.owner_uuid)
    .bind(visibility_text(&starter.visibility))
    .bind(&starter.version)
    .bind(starter.downloads as i64)
    .bind(starter.stars as i64)
    .bind(time_text(starter.updated_at))
    .bind(sqlx::types::Json(&starter.tags))
    .bind(&starter.yaml)
    .execute(db)
    .await?;
    Ok(added.rows_affected() == 1)
}
pub(crate) async fn create(db: &PgPool, starter: &Starter) -> Result<bool> {
    insert(&mut *db.acquire().await?, starter).await
}
/// An account counts once, however often it says so.
pub(crate) async fn star(db: &PgPool, id: &str, account_uuid: &str) -> Result<Option<Starter>> {
    sqlx::query_as::<_, StarterRow>(sqlx::AssertSqlSafe(format!(
        "WITH new AS (
             INSERT INTO starter_stars (starter_id, account_uuid) VALUES ($1,$2)
             ON CONFLICT DO NOTHING RETURNING 1)
         UPDATE starters SET stars = stars + (SELECT count(*) FROM new)
         WHERE id = $1 RETURNING {STARTER}"
    )))
    .bind(id)
    .bind(account_uuid)
    .fetch_optional(db)
    .await?
    .map(TryInto::try_into)
    .transpose()
}
/// False when the starter is gone.
pub(crate) async fn count_download(db: &PgPool, id: &str) -> Result<bool> {
    let counted = sqlx::query("UPDATE starters SET downloads = downloads + 1 WHERE id = $1")
        .bind(id)
        .execute(db)
        .await?;
    Ok(counted.rows_affected() == 1)
}
/// Copies a starter with what was pushed to it. `named` makes the copy's own fields.
pub(crate) async fn fork(
    db: &PgPool,
    id: &str,
    named: impl FnOnce(Starter) -> Starter,
) -> Result<Option<Starter>> {
    let mut tx = db.begin().await?;
    // The lock keeps a push out until both halves are copied.
    let Some(row) = sqlx::query_as::<_, StarterRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {STARTER} FROM starters WHERE id = $1 FOR SHARE"
    )))
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(None);
    };
    let fork = named(row.try_into()?);
    if !insert(&mut tx, &fork).await? {
        return Err(Failed::unreadable(
            "a random starter id that is already used",
        ));
    }
    sqlx::query(
        "INSERT INTO starter_bundles (starter_id, commit_id, sha256, size)
         SELECT $2, commit_id, sha256, size FROM starter_bundles WHERE starter_id = $1",
    )
    .bind(id)
    .bind(&fork.id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(fork))
}

/// What was pushed last. An old record may have only one of the two.
#[derive(Default)]
pub(crate) struct Bundle {
    pub commit: Option<String>,
    pub file: Option<Stored>,
}
pub(crate) async fn bundle(db: &PgPool, starter_id: &str) -> Result<Bundle> {
    let row: Option<(Option<String>, Option<String>, Option<i64>)> =
        sqlx::query_as("SELECT commit_id, sha256, size FROM starter_bundles WHERE starter_id = $1")
            .bind(starter_id)
            .fetch_optional(db)
            .await?;
    Ok(row
        .map(|(commit, sha256, size)| Bundle {
            commit,
            file: stored(sha256, size),
        })
        .unwrap_or_default())
}
/// False when the starter is gone. The file must already be in the bucket.
pub(crate) async fn push(
    db: &PgPool,
    id: &str,
    yaml: &str,
    commit: &str,
    file: &Stored,
) -> Result<bool> {
    let mut tx = db.begin().await?;
    let version: String = commit.chars().take(8).collect();
    // The starter's row comes first in every change, so two pushes cannot mix.
    let updated =
        sqlx::query("UPDATE starters SET yaml = $2, updated_at = $3, version = $4 WHERE id = $1")
            .bind(id)
            .bind(yaml)
            .bind(time_text(Utc::now()))
            .bind(version)
            .execute(&mut *tx)
            .await?;
    if updated.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query(
        "INSERT INTO starter_bundles (starter_id, commit_id, sha256, size) VALUES ($1,$2,$3,$4)
         ON CONFLICT (starter_id) DO UPDATE
         SET commit_id = excluded.commit_id, sha256 = excluded.sha256, size = excluded.size",
    )
    .bind(id)
    .bind(commit)
    .bind(&file.sha256)
    .bind(file.size)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

async fn versions_in(db: &mut PgConnection, starter_id: &str) -> Result<Vec<Version>> {
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT version, commit_id, notes, published_at FROM starter_versions
         WHERE starter_id = $1 ORDER BY position",
    )
    .bind(starter_id)
    .fetch_all(db)
    .await?;
    rows.into_iter()
        .map(|(version, commit, notes, published_at)| {
            Ok(Version {
                version,
                commit,
                notes,
                published_at: time(&published_at)?,
            })
        })
        .collect()
}
pub(crate) async fn versions(db: &PgPool, starter_id: &str) -> Result<Vec<Version>> {
    versions_in(&mut *db.acquire().await?, starter_id).await
}
async fn add_version(db: &mut PgConnection, starter_id: &str, version: &Version) -> Result<()> {
    sqlx::query(
        "INSERT INTO starter_versions (starter_id, version, commit_id, notes, published_at)
         VALUES ($1,$2,$3,$4,$5)",
    )
    .bind(starter_id)
    .bind(&version.version)
    .bind(&version.commit)
    .bind(&version.notes)
    .bind(time_text(version.published_at))
    .execute(db)
    .await?;
    Ok(())
}
/// Holds the starter until the transaction ends: one copy at a time compares and adds versions.
async fn hold(db: &mut PgConnection, starter_id: &str) -> Result<bool> {
    let held: Option<i32> = sqlx::query_scalar("SELECT 1 FROM starters WHERE id = $1 FOR UPDATE")
        .bind(starter_id)
        .fetch_optional(db)
        .await?;
    Ok(held.is_some())
}
pub(crate) fn superseded(versions: &[Version], candidate: (u64, u64)) -> bool {
    versions
        .iter()
        .filter_map(|v| release_version(&v.version).ok())
        .any(|v| v >= candidate)
}
pub(crate) enum Release {
    Published(Version),
    Superseded,
    NoStarter,
}
/// A release that stays in this registry. The same release again gives the first one back.
pub(crate) async fn release(
    db: &PgPool,
    starter_id: &str,
    candidate: (u64, u64),
    mut version: Version,
) -> Result<Release> {
    let mut tx = db.begin().await?;
    if !hold(&mut tx, starter_id).await? {
        return Ok(Release::NoStarter);
    }
    let versions = versions_in(&mut tx, starter_id).await?;
    if let Some(existing) = versions.iter().find(|v| {
        v.version == version.version && v.commit == version.commit && v.notes == version.notes
    }) {
        return Ok(Release::Published(existing.clone()));
    }
    if superseded(&versions, candidate) {
        return Ok(Release::Superseded);
    }
    version.published_at = Utc::now();
    add_version(&mut tx, starter_id, &version).await?;
    tx.commit().await?;
    Ok(Release::Published(version))
}
/// A release that Briefcase has already made public, in the caller's transaction. False when another
/// release has this version. It is recorded even after a newer one: the public link exists.
pub(crate) async fn record_release(
    db: &mut PgConnection,
    starter_id: &str,
    version: &Version,
    entry: Option<Uuid>,
) -> Result<bool> {
    hold(db, starter_id).await?;
    let versions = versions_in(db, starter_id).await?;
    match versions.iter().find(|v| v.version == version.version) {
        Some(existing) if existing.commit != version.commit || existing.notes != version.notes => {
            return Ok(false);
        }
        Some(_) => {}
        None => add_version(db, starter_id, version).await?,
    }
    if let Some(entry) = entry {
        sqlx::query(
            "INSERT INTO briefcase_entries (key, entry) VALUES ($1,$2)
             ON CONFLICT (key) DO UPDATE SET entry = excluded.entry",
        )
        .bind(format!("{starter_id}:{}", version.commit))
        .bind(entry)
        .execute(db)
        .await?;
    }
    Ok(true)
}

pub(crate) async fn discussions(db: &PgPool, starter_id: &str) -> Result<Vec<Discussion>> {
    #[derive(FromRow)]
    struct Row {
        id: String,
        starter_id: String,
        parent_id: Option<String>,
        author: String,
        author_uuid: String,
        body: String,
        created_at: String,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, starter_id, parent_id, author, author_uuid, body, created_at FROM discussions
         WHERE starter_id = $1 ORDER BY position",
    )
    .bind(starter_id)
    .fetch_all(db)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok(Discussion {
                id: row.id,
                starter_id: row.starter_id,
                parent_id: row.parent_id,
                author: row.author,
                author_uuid: row.author_uuid,
                body: row.body,
                created_at: time(&row.created_at)?,
            })
        })
        .collect()
}
pub(crate) async fn add_discussion(db: &PgPool, discussion: &Discussion) -> Result<()> {
    sqlx::query(
        "INSERT INTO discussions (starter_id, id, parent_id, author, author_uuid, body, created_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7)",
    )
    .bind(&discussion.starter_id)
    .bind(&discussion.id)
    .bind(&discussion.parent_id)
    .bind(&discussion.author)
    .bind(&discussion.author_uuid)
    .bind(&discussion.body)
    .bind(time_text(discussion.created_at))
    .execute(db)
    .await?;
    Ok(())
}

/// False when a message from Silicon Accounts was handled before. While another copy still handles
/// the same one, this waits for the outcome.
pub(crate) async fn remember_event(db: &mut PgConnection, event_id: &str) -> Result<bool> {
    let added =
        sqlx::query("INSERT INTO account_events (event_id) VALUES ($1) ON CONFLICT DO NOTHING")
            .bind(event_id)
            .execute(&mut *db)
            .await?;
    if added.rows_affected() == 0 {
        return Ok(false);
    }
    // A signature is only good for minutes, so old ids are not needed. Skipping rows that another
    // copy removes right now keeps two of these from waiting for each other.
    sqlx::query(
        "DELETE FROM account_events WHERE event_id IN (
             SELECT event_id FROM account_events WHERE seen_at < now() - interval '90 days'
             LIMIT 100 FOR UPDATE SKIP LOCKED)",
    )
    .execute(db)
    .await?;
    Ok(true)
}
/// Every account whose public id is shown somewhere.
pub(crate) async fn owners(db: &PgPool) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT owner_uuid FROM starters WHERE owner_uuid <> ''
         UNION SELECT owner_uuid FROM blocks WHERE owner_uuid <> ''
         UNION SELECT author_uuid FROM discussions WHERE author_uuid <> ''",
    )
    .fetch_all(db)
    .await?)
}
/// Shows the account's new public id on all it owns, unless a newer change was already applied.
pub(crate) async fn rename_account(
    db: &mut PgConnection,
    account_uuid: &str,
    public_id: &str,
    occurred_at: DateTime<Utc>,
) -> Result<()> {
    let first = sqlx::query(
        "INSERT INTO account_profiles (account_uuid, updated_at) VALUES ($1,$2) ON CONFLICT DO NOTHING",
    )
    .bind(account_uuid)
    .bind(time_text(occurred_at))
    .execute(&mut *db)
    .await?;
    if first.rows_affected() == 0 {
        let last: String = sqlx::query_scalar(
            "SELECT updated_at FROM account_profiles WHERE account_uuid = $1 FOR UPDATE",
        )
        .bind(account_uuid)
        .fetch_one(&mut *db)
        .await?;
        if occurred_at <= time(&last)? {
            return Ok(());
        }
        sqlx::query("UPDATE account_profiles SET updated_at = $2 WHERE account_uuid = $1")
            .bind(account_uuid)
            .bind(time_text(occurred_at))
            .execute(&mut *db)
            .await?;
    }
    for change in [
        "UPDATE starters SET owner = $2 WHERE owner_uuid = $1",
        "UPDATE blocks SET owner = $2 WHERE owner_uuid = $1",
        "UPDATE discussions SET author = $2 WHERE author_uuid = $1",
    ] {
        sqlx::query(change)
            .bind(account_uuid)
            .bind(public_id)
            .execute(&mut *db)
            .await?;
    }
    Ok(())
}
