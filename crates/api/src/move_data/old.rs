//! Where the former server kept its data. Everything here only reads: the old database in a
//! read-only transaction, the old files without ever opening them for writing.
use super::{
    catalogue::{self, File, Owners},
    shape::Shape,
    sign_ins,
};
use crate::{db, seal::Sealer};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub const DATABASE: &str = "STARTER_OLD_DATABASE_URL";
pub const AUTH_FILE: &str = "STARTER_OLD_AUTH_FILE";
/// Only needed when the publication file is not beside the sign-in file, or was never made.
pub const FEATURES_FILE: &str = "STARTER_OLD_FEATURES_FILE";
pub const OWNERS: &str = "STARTER_OWNER_MIGRATION";
pub const ACCOUNTS: &str = "STARTER_OLD_ACCOUNTS_URL";
const NONE: &str = "none";
const TIME: &str = "'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'";

/// The former tables in the order in which the former server looked into them.
pub const TABLES: [(&str, &str); 3] = [
    (
        "starter_accounts_state",
        "FROM starter_accounts_state WHERE id=1",
    ),
    (
        "starter_world_state",
        "FROM starter_world_state WHERE world_fingerprint::jsonb->>'id'='production' \
         AND world_fingerprint::jsonb->>'environment_id' IS NULL ORDER BY updated_at DESC LIMIT 1",
    ),
    ("starter_state", "FROM starter_state WHERE id=1"),
];

/// `None` means that somebody said there is no such source; see `Settings::read`.
pub struct Settings {
    pub database: Option<String>,
    pub auth: Option<PathBuf>,
    pub features: Option<PathBuf>,
    pub owners: Owners,
    /// Only if the former server used another Accounts than ours: its sign-ins count only there.
    pub accounts: Option<String>,
}
impl Settings {
    pub fn from_env() -> Result<Self, String> {
        Self::read(|name| std::env::var(name).ok())
    }
    /// A forgotten setting must never look like "there is nothing to move".
    pub fn read(setting: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let setting = |name: &str| setting(name).filter(|value| !value.trim().is_empty());
        let source = |name: &str| {
            setting(name)
                .map(|value| (value != NONE).then_some(value))
                .ok_or_else(|| format!("Set {name}, or set it to `{NONE}` if there is none"))
        };
        let auth = source(AUTH_FILE)?.map(PathBuf::from);
        let features = match (setting(FEATURES_FILE), &auth) {
            (None, Some(auth)) => {
                Some(PathBuf::from(format!("{}.features.sqlite", auth.display())))
            }
            _ => source(FEATURES_FILE)?.map(PathBuf::from),
        };
        if features.is_none()
            && let Some(auth) = &auth
            && Path::new(&format!("{}.features.sqlite", auth.display())).exists()
        {
            return Err(format!(
                "{FEATURES_FILE} says `{NONE}`, but there is a publication file beside the sign-in file"
            ));
        }
        Ok(Self {
            database: source(DATABASE)?,
            auth,
            features,
            owners: Owners::parse(&setting(OWNERS).unwrap_or_else(|| "{}".into()))
                .map_err(|error| format!("{OWNERS}: {error}"))?,
            accounts: setting(ACCOUNTS)
                .map(|value| {
                    let value = value.trim().trim_end_matches('/');
                    crate::endpoints::validate_url(value)
                        .map(|()| value.to_owned())
                        .map_err(|error| format!("{ACCOUNTS}: {error}"))
                })
                .transpose()?,
        })
    }
}

/// Everything that is to be moved, and the marks that tell whether a source changed since.
pub struct Old {
    pub shape: Shape,
    pub files: Vec<File>,
    pub sources: Vec<String>,
    marks: Marks,
}
#[derive(PartialEq, Eq)]
struct Marks {
    catalogue: Option<(String, String)>,
    files: Vec<(PathBuf, Option<String>)>,
}

pub async fn read(settings: &Settings, sealer: &Sealer) -> Result<Old, String> {
    let (mut shape, mut files, mut sources) = (Shape::default(), Vec::new(), Vec::new());
    let mut marks = Marks {
        catalogue: None,
        files: Vec::new(),
    };
    match &settings.database {
        Some(url) => {
            let (mut tx, table, tail, mark) = open_catalogue(url).await?;
            let (payload, saved): (serde_json::Value, Option<String>) =
                sqlx::query_as(sqlx::AssertSqlSafe(format!(
                    "SELECT payload,to_char(updated_at AT TIME ZONE 'UTC',{TIME}) {tail}"
                )))
                .fetch_one(&mut *tx)
                .await
                .map_err(|_| "The old catalogue could not be read")?;
            tx.rollback()
                .await
                .map_err(|_| "The old database went away")?;
            catalogue::read(payload, &settings.owners, &mut shape, &mut files)?;
            sources.push(format!(
                "catalogue from the table {table}, saved at {}",
                saved.as_deref().unwrap_or("an unknown time")
            ));
            marks.catalogue = Some((table.into(), mark));
        }
        None => sources.push("no old catalogue, as the settings say".into()),
    }
    match &settings.auth {
        Some(path) => {
            let bytes = std::fs::read(path).map_err(|_| {
                format!("The file named by {AUTH_FILE} is not there, or this user may not read it")
            })?;
            marks
                .files
                .push((path.clone(), Some(super::shape::hash(&bytes))));
            sign_ins::read(&bytes, sealer, settings.accounts.as_deref(), &mut shape)?;
            sources.push(format!(
                "sign-ins from the old file{}",
                written(path).unwrap_or_default()
            ));
        }
        None => sources.push("no old sign-ins, as the settings say".into()),
    }
    match &settings.features {
        Some(path) => {
            let copy = Copy::of(path)?;
            sign_ins::read_features(&copy.open()?, sealer, &mut shape, &mut files)?;
            let from = copy.marks.iter().filter(|(_, mark)| mark.is_some());
            let time = from.filter_map(|(path, _)| written(path)).max();
            sources.push(format!(
                "publications from the old SQLite file{}, {}",
                time.unwrap_or_default(),
                if copy.log {
                    "with its -wal file"
                } else {
                    "alone. That is right for a copy made with `.backup`; if the file itself was \
                     copied, bring its -wal file along, or the newest records are missing"
                }
            ));
            marks.files.extend(copy.marks.iter().cloned());
        }
        None => sources.push("no old publications, as the settings say".into()),
    }
    Ok(Old {
        shape,
        files,
        sources,
        marks,
    })
}
impl Old {
    /// Reads every source again, just before the new records become valid. If one changed, the old
    /// server still runs, and what was read from the three places may not belong together.
    pub async fn unchanged(&self, settings: &Settings) -> Result<(), String> {
        let mut now = Marks {
            catalogue: None,
            files: Vec::new(),
        };
        if let Some(url) = &settings.database {
            let (tx, table, _, mark) = open_catalogue(url).await?;
            drop(tx);
            now.catalogue = Some((table.into(), mark));
        }
        for (path, _) in &self.marks.files {
            now.files.push((path.clone(), mark(path)?));
        }
        if now == self.marks {
            Ok(())
        } else {
            Err("The old data changed while it was moved: the old server still runs. Stop it and start again".into())
        }
    }
}

type Catalogue = (
    Transaction<'static, Postgres>,
    &'static str,
    &'static str,
    String,
);
/// The table the former server would read, and a checksum of its document.
async fn open_catalogue(url: &str) -> Result<Catalogue, String> {
    let failed = |_| "The old catalogue could not be read";
    let pool: PgPool = db::connect(url, 1)
        .await
        .map_err(|_| "The old database does not answer")?;
    let mut tx = pool
        .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .await
        .map_err(failed)?;
    for (table, tail) in TABLES {
        let there: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
            .bind(table)
            .fetch_one(&mut *tx)
            .await
            .map_err(failed)?;
        if !there {
            continue;
        }
        let mark: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT encode(sha256(convert_to(payload::text,'UTF8')),'hex') {tail}"
        )))
        .fetch_optional(&mut *tx)
        .await
        .map_err(failed)?;
        if let Some(mark) = mark {
            return Ok((tx, table, tail, mark));
        }
    }
    Err(format!(
        "The old database holds no catalogue. If there is really none, set {DATABASE} to `{NONE}`"
    ))
}

/// When a file was last written, so that somebody can see which sources belong together. A plain copy
/// of a file has the time of the copy.
fn written(path: &Path) -> Option<String> {
    let time = std::fs::metadata(path).ok()?.modified().ok()?;
    let time = chrono::DateTime::<chrono::Utc>::from(time);
    Some(format!(
        ", written at {}",
        time.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    ))
}

/// The checksum of a file, or `None` if it is not there.
fn mark(path: &Path) -> Result<Option<String>, String> {
    copy(path, None)
}
fn copy(path: &Path, to: Option<&Path>) -> Result<Option<String>, String> {
    let unreadable = |_| "An old file could not be read. May this user read it?".to_owned();
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unreadable(error)),
    };
    let mut target = to
        .map(std::fs::File::create_new)
        .transpose()
        .map_err(|_| "The temporary copy cannot be made")?;
    let (mut sum, mut part) = (Sha256::new(), vec![0; 1 << 20]);
    loop {
        let size = file.read(&mut part).map_err(unreadable)?;
        if size == 0 {
            return Ok(Some(hex::encode(sum.finalize())));
        }
        sum.update(&part[..size]);
        if let Some(target) = &mut target {
            target
                .write_all(&part[..size])
                .map_err(|_| "The temporary copy cannot be written. The folder in TMPDIR needs room for the old publication file twice")?;
        }
    }
}

/// A private copy of the SQLite file. SQLite writes beside a file even to read it, and its mode that
/// does not (`immutable`) leaves out the write-ahead log with the newest records. So it only ever
/// opens this copy, which goes away again.
struct Copy {
    folder: PathBuf,
    log: bool,
    marks: Vec<(PathBuf, Option<String>)>,
}
impl Copy {
    fn of(path: &Path) -> Result<Self, String> {
        let folder = std::env::temp_dir().join(format!("starter-move-{}", uuid::Uuid::new_v4()));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder
            .create(&folder)
            .map_err(|_| "The temporary folder cannot be made. Name a folder for it in TMPDIR")?;
        let mut all = Self {
            folder,
            log: false,
            marks: Vec::new(),
        };
        // `-shm` is only an index of `-wal`; SQLite makes it again. `-journal` undoes a change that
        // was not finished.
        for end in ["", "-wal", "-journal"] {
            let from = PathBuf::from(format!("{}{end}", path.display()));
            let mark = copy(&from, Some(&all.file(end)))?;
            match (end, &mark) {
                ("", None) => {
                    return Err(format!(
                        "There is no old publication file. If the former server never made one, set {FEATURES_FILE} to `{NONE}`"
                    ));
                }
                ("-wal", found) => all.log = found.is_some(),
                _ => {}
            }
            all.marks.push((from, mark));
        }
        // A `.backup` is one file. An index without its log means that somebody left the log behind.
        if !all.log && Path::new(&format!("{}-shm", path.display())).exists() {
            return Err(
                "The old publication file has a -shm but no -wal file. The newest records are in the -wal file, so bring it along"
                    .into(),
            );
        }
        // Read once more: a change in between would leave halves that do not fit.
        for (path, first) in &all.marks {
            if mark(path)? != *first {
                return Err("The old publication file is in use: stop the old server first".into());
            }
        }
        Ok(all)
    }
    fn file(&self, end: &str) -> PathBuf {
        self.folder.join(format!("copy{end}"))
    }
    fn open(&self) -> Result<Connection, String> {
        Connection::open_with_flags(
            self.file(""),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|_| "The copy of the old publication file cannot be opened".into())
    }
}
impl Drop for Copy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}
