//! The shared records of published blocks: genes, ISIs and functions.
use crate::{
    catalog::{Failed, Result, count, stored, time, time_text, visibility, visibility_text},
    objects::Stored,
};
use silicon_starter_core::blocks::{Block, BlockKind, BlockVersion};
use sqlx::{FromRow, PgConnection, PgPool};
use uuid::Uuid;

fn kind_text(kind: BlockKind) -> &'static str {
    match kind {
        BlockKind::Gene => "gene",
        BlockKind::Isi => "isi",
        BlockKind::Function => "function",
    }
}
fn kind(text: &str) -> Result<BlockKind> {
    match text {
        "gene" => Ok(BlockKind::Gene),
        "isi" => Ok(BlockKind::Isi),
        "function" => Ok(BlockKind::Function),
        _ => Err(Failed::unreadable("block kind")),
    }
}

const BLOCK: &str = "b.id, b.kind, b.name, b.description, b.owner, b.owner_uuid, b.visibility, b.version, b.downloads, b.updated_at";
#[derive(FromRow)]
struct BlockRow {
    id: String,
    kind: String,
    name: String,
    description: String,
    owner: String,
    owner_uuid: String,
    visibility: String,
    version: String,
    downloads: i64,
    updated_at: String,
}
impl TryFrom<BlockRow> for Block {
    type Error = Failed;
    fn try_from(row: BlockRow) -> Result<Self> {
        Ok(Self {
            id: row.id,
            kind: kind(&row.kind)?,
            name: row.name,
            description: row.description,
            owner: row.owner,
            owner_uuid: row.owner_uuid,
            visibility: visibility(&row.visibility)?,
            version: row.version,
            downloads: count(row.downloads)?,
            updated_at: time(&row.updated_at)?,
        })
    }
}

/// A block with what its current version says, if that was asked for.
pub(crate) struct Listed {
    pub block: Block,
    pub search_text: String,
    pub embedding: Option<Vec<f32>>,
}
/// Everything this account may see, or everything public for an empty one.
/// The texts are long, so they are read only `with_texts`.
pub(crate) async fn list(db: &PgPool, account_uuid: &str, with_texts: bool) -> Result<Vec<Listed>> {
    #[derive(FromRow)]
    struct Row {
        #[sqlx(flatten)]
        block: BlockRow,
        search_text: Option<String>,
        embedding: Option<Vec<f32>>,
    }
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {BLOCK}, v.search_text, v.embedding
         FROM blocks b LEFT JOIN LATERAL (
             SELECT search_text, embedding FROM block_versions
             WHERE $2 AND block_id = b.id AND version = b.version
             ORDER BY position LIMIT 1) v ON true
         WHERE b.visibility = 'public' OR (b.owner_uuid <> '' AND b.owner_uuid = $1)"
    )))
    .bind(account_uuid)
    .bind(with_texts)
    .fetch_all(db)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok(Listed {
                block: row.block.try_into()?,
                search_text: row.search_text.unwrap_or_default(),
                embedding: row.embedding,
            })
        })
        .collect()
}
pub(crate) async fn find(db: &PgPool, id: &str) -> Result<Option<Block>> {
    sqlx::query_as::<_, BlockRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {BLOCK} FROM blocks b WHERE b.id = $1"
    )))
    .bind(id)
    .fetch_optional(db)
    .await?
    .map(TryInto::try_into)
    .transpose()
}
/// Oldest first.
pub(crate) async fn versions(db: &PgPool, id: &str) -> Result<Vec<BlockVersion>> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT version, published_at FROM block_versions WHERE block_id = $1 ORDER BY position",
    )
    .bind(id)
    .fetch_all(db)
    .await?;
    rows.into_iter()
        .map(|(version, published_at)| {
            Ok(BlockVersion {
                version,
                published_at: time(&published_at)?,
            })
        })
        .collect()
}
/// Where the content of a version lies.
pub(crate) async fn file(db: &PgPool, id: &str, version: &str) -> Result<Option<Stored>> {
    if version.contains('\0') {
        return Ok(None);
    }
    let row: Option<(String, i64)> = sqlx::query_as(
        "SELECT sha256, size FROM block_versions WHERE block_id = $1 AND version = $2
         ORDER BY position LIMIT 1",
    )
    .bind(id)
    .bind(version)
    .fetch_optional(db)
    .await?;
    Ok(row.and_then(|(sha256, size)| stored(Some(sha256), Some(size))))
}
/// For a version that was published while Gemini did not answer.
pub(crate) async fn keep_embedding(
    db: &PgPool,
    id: &str,
    version: &str,
    embedding: &[f32],
) -> Result<()> {
    sqlx::query(
        "UPDATE block_versions SET embedding = $3
         WHERE block_id = $1 AND version = $2 AND embedding IS NULL",
    )
    .bind(id)
    .bind(version)
    .bind(embedding)
    .execute(db)
    .await?;
    Ok(())
}
pub(crate) async fn count_download(db: &PgPool, id: &str) -> Result<()> {
    sqlx::query("UPDATE blocks SET downloads = downloads + 1 WHERE id = $1")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// A version whose file is already in the bucket.
pub(crate) struct NewVersion {
    pub version: BlockVersion,
    pub file: Stored,
    pub search_text: String,
    pub embedding: Option<Vec<f32>>,
    pub briefcase_entry: Option<Uuid>,
}
pub(crate) enum Saved {
    /// With the downloads counted until now.
    Published(u64),
    /// Another account has this name.
    Taken,
    /// A block stays public or private.
    OtherVisibility,
}
/// Publishes a block or its next version. This transaction decides who gets a new name: of two
/// accounts only one adds the row, and the other then finds it here.
pub(crate) async fn save(db: &PgPool, block: &Block, new: Option<NewVersion>) -> Result<Saved> {
    let mut tx = db.begin().await?;
    let added = sqlx::query(
        "INSERT INTO blocks (id, kind, name, description, owner, owner_uuid, visibility, version, downloads, updated_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,0,$9) ON CONFLICT (id) DO NOTHING",
    )
    .bind(&block.id)
    .bind(kind_text(block.kind))
    .bind(&block.name)
    .bind(&block.description)
    .bind(&block.owner)
    .bind(&block.owner_uuid)
    .bind(visibility_text(&block.visibility))
    .bind(&block.version)
    .bind(time_text(block.updated_at))
    .execute(&mut *tx)
    .await?;
    let mut downloads = 0;
    if added.rows_affected() == 0 {
        let previous: Block = sqlx::query_as::<_, BlockRow>(sqlx::AssertSqlSafe(format!(
            "SELECT {BLOCK} FROM blocks b WHERE b.id = $1 FOR UPDATE"
        )))
        .bind(&block.id)
        .fetch_one(&mut *tx)
        .await?
        .try_into()?;
        if previous.owner_uuid.is_empty() || previous.owner_uuid != block.owner_uuid {
            return Ok(Saved::Taken);
        }
        if visibility_text(&previous.visibility) != visibility_text(&block.visibility) {
            return Ok(Saved::OtherVisibility);
        }
        downloads = previous.downloads;
        // The count stays out of this change: others add to it at any time.
        sqlx::query(
            "UPDATE blocks SET name = $2, description = $3, owner = $4, version = $5, updated_at = $6
             WHERE id = $1",
        )
        .bind(&block.id)
        .bind(&block.name)
        .bind(&block.description)
        .bind(&block.owner)
        .bind(&block.version)
        .bind(time_text(block.updated_at))
        .execute(&mut *tx)
        .await?;
    }
    if let Some(new) = new {
        add_version(&mut tx, &block.id, new).await?;
    }
    tx.commit().await?;
    Ok(Saved::Published(downloads))
}
/// Adds nothing when the same content is there already.
async fn add_version(db: &mut PgConnection, block_id: &str, new: NewVersion) -> Result<()> {
    sqlx::query(
        "INSERT INTO block_versions (block_id, version, published_at, sha256, size, search_text, embedding, briefcase_entry)
         SELECT $1,$2,$3,$4,$5,$6,$7,$8
         WHERE NOT EXISTS (SELECT 1 FROM block_versions WHERE block_id = $1 AND version = $2)",
    )
    .bind(block_id)
    .bind(new.version.version)
    .bind(time_text(new.version.published_at))
    .bind(new.file.sha256)
    .bind(new.file.size)
    .bind(new.search_text)
    .bind(new.embedding)
    .bind(new.briefcase_entry)
    .execute(db)
    .await?;
    Ok(())
}
