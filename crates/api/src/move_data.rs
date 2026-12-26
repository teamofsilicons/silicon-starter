//! Copies everything the former server kept into the shared database and the files bucket.
//!
//! The old places are only read, never changed. The new tables are made exactly equal to the old
//! data, so the command can run as often as wanted until a server has started on the new tables.
//! Nothing becomes valid before every record and every file was read back and compared.
mod catalogue;
#[cfg(test)]
pub(crate) mod former;
mod old;
mod shape;
mod sign_ins;
mod tables;
#[cfg(test)]
mod tests;

use crate::{
    db,
    objects::{Objects, Stored},
    seal::Sealer,
};
use catalogue::File;
#[cfg(test)]
pub(crate) use old::ACCOUNTS;
use old::{Old, Settings};
use serde_json::json;
use shape::{Line, Records};
use sqlx::PgPool;
use std::collections::HashSet;
use tables::Tx;

pub async fn run() -> Result<(), String> {
    let settings = Settings::from_env()?;
    let sealer = Sealer::from_env()?;
    let objects = Objects::from_env().await?;
    let pool = db::connect_from_env().await?;
    for line in move_all(&settings, &sealer, &objects, &pool).await? {
        println!("{line}");
    }
    Ok(())
}

/// Everything happens in one transaction, from the first look to the end. This is the only place that
/// holds a connection while it waits for the bucket: nothing else runs in this program.
pub(crate) async fn move_all(
    settings: &Settings,
    sealer: &Sealer,
    objects: &Objects,
    pool: &PgPool,
) -> Result<Vec<String>, String> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|_| "The new database does not answer")?;
    match prepare(&mut tx, settings, sealer, objects).await {
        Ok(said) => {
            tx.commit().await.map_err(|_| {
                "The answer to the last step was lost. Run the command again to be sure".to_owned()
            })?;
            Ok(said)
        }
        Err(error) => {
            // Without an answer Postgres rolls back by itself, as soon as the connection ends.
            let _ = tx.rollback().await;
            Err(error)
        }
    }
}
async fn prepare(
    tx: &mut Tx,
    settings: &Settings,
    sealer: &Sealer,
    objects: &Objects,
) -> Result<Vec<String>, String> {
    claim(tx, settings).await?;
    let old = old::read(settings, sealer).await?;
    // The files first, so that no record can ever name a file that is not there.
    save_files(objects, &old.files).await?;
    tables::empty(tx).await?;
    tables::fill(tx, &old.shape, sealer).await?;
    let lines = compare(tx, objects, &old, sealer).await?;
    old.unchanged(settings).await?;
    sqlx::query("UPDATE data_move SET moved_at=now(),summary=$1 WHERE id")
        .bind(json!({"sources": old.sources, "records": lines}))
        .execute(&mut **tx)
        .await
        .map_err(|_| "The summary could not be saved")?;
    let mut said = old.sources;
    said.extend(
        lines
            .iter()
            .map(|line| format!("{}: {} {}", line.kind, line.count, line.sha256)),
    );
    said.push(
        "For the final run the old server has to be stopped before this command starts, and must not start again."
            .into(),
    );
    said.push("moved and compared".into());
    Ok(said)
}

/// Its row lock keeps out a second run, whose older data could otherwise win, and a server that
/// starts in the middle.
async fn claim(tx: &mut Tx, settings: &Settings) -> Result<(), String> {
    let failed = |_| "The new database does not answer";
    let there: bool = sqlx::query_scalar("SELECT to_regclass('data_move') IS NOT NULL")
        .fetch_one(&mut **tx)
        .await
        .map_err(failed)?;
    if !there {
        return Err("The new tables are missing: run `migrate` first".into());
    }
    let served: Option<bool> = sqlx::query_scalar(
        "SELECT served_since IS NOT NULL FROM data_move WHERE id FOR UPDATE NOWAIT",
    )
    .fetch_optional(&mut **tx)
    .await
    .map_err(|_| "Another move-data runs, or a server is just starting: nothing was changed")?;
    match served {
        Some(false) => {}
        Some(true) => return Err(
            "A server already works with the new tables. Moving again would undo what people did since: nothing was changed"
                .into(),
        ),
        None => return Err("The new tables are not complete: run `migrate` first".into()),
    }
    if settings.database.is_none() {
        for (table, _) in old::TABLES {
            let there: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
                .bind(table)
                .fetch_one(&mut **tx)
                .await
                .map_err(failed)?;
            if there {
                return Err(format!(
                    "{} says there is no old database, but the new one holds the old table {table}",
                    old::DATABASE
                ));
            }
        }
    }
    Ok(())
}
/// Copies of a starter share their file, so each one is sent only once.
async fn save_files(objects: &Objects, files: &[File]) -> Result<(), String> {
    let mut saved = HashSet::new();
    for file in files {
        let named = Stored::of(&file.bytes);
        if !saved.insert((format!("{:?}", file.place), named.sha256.clone())) {
            continue;
        }
        let stored = objects
            .put(file.place, file.bytes.clone())
            .await
            .map_err(|_| {
                file.kind
                    .error(&file.id, "has a file that could not be saved")
            })?;
        if stored != named {
            return Err(file
                .kind
                .error(&file.id, "has a file that was saved wrongly"));
        }
    }
    Ok(())
}
/// Reads everything back from the new places and holds it against the old data.
async fn compare(
    tx: &mut Tx,
    objects: &Objects,
    old: &Old,
    sealer: &Sealer,
) -> Result<Vec<Line>, String> {
    let mut lines = old.shape.compare(&tables::read(tx, sealer).await?)?;
    let mut read = HashSet::new();
    let mut names = Records::new();
    for file in &old.files {
        let named = Stored::of(&file.bytes);
        let name = format!("{:?} {}", file.place, named.sha256);
        if read.insert(name.clone()) {
            let bytes = objects.get(file.place, &named).await.map_err(|_| {
                file.kind
                    .error(&file.id, "has a file that is not right in the bucket")
            })?;
            if bytes != file.bytes {
                return Err(file.kind.error(&file.id, "has another file in the bucket"));
            }
            names.insert(name, json!(named.size));
        }
    }
    lines.push(Line::of("files in the bucket", &names));
    Ok(lines)
}
