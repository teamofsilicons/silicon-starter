//! Made-up data, written the way the former server wrote it. The structures and the encryption are
//! copies of its code, so that these tests stay true after that code is gone.
use crate::{db, objects::Objects, seal::Sealer};
use aes_gcm::{
    Aes256Gcm, KeyInit,
    aead::{Aead, AeadCore, OsRng, Payload},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use rusqlite::{Connection, params};
use serde::Serialize;
use serde_json::{Value, json};
use silicon_starter_core::{
    Discussion, Starter, Version, Visibility,
    blocks::{Block, BlockKind, BlockVersion, content_hash},
};
use sqlx::PgPool;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub const KEY: [u8; 32] = [42; 32];
pub const ALICE: &str = "0b8f3f0e-51a5-4d0e-9d5c-0d8a7f1f3a01";
pub const BOB: &str = "7d1f3a0e-9d5c-4d0e-51a5-0b8f3f0e8a02";
/// The secrets of two sign-ins, as they are in a cookie and in a CLI's own file.
pub const COOKIE: &str = "c00c1ec00c1ec00c1ec00c1ec00c1ec00c1ec00c1ec00c1ec00c1ec00c1ec00c";
pub const CLI: &str = "c11c11c11c11c11c11c11c11c11c11c11c11c11c11c11c11c11c11c11c11c11c";
pub const GROUP: &str = "6e006e006e006e006e006e006e006e006e006e006e006e006e006e006e006e00";

#[derive(Serialize)]
struct StoredBlock {
    block: Block,
    versions: Vec<StoredVersion>,
}
#[derive(Serialize)]
struct StoredVersion {
    #[serde(flatten)]
    version: BlockVersion,
    content_base64: String,
    search_text: String,
    embedding: Option<Vec<f32>>,
    briefcase_entry: Option<Uuid>,
}
#[derive(Clone, Serialize)]
pub struct SessionTokens {
    pub access_token: String,
    pub refresh_token: String,
    pub access_expires_at: i64,
    pub expires_at: i64,
    pub actor: Value,
    pub context_id: String,
}
#[derive(Clone, Serialize)]
pub struct Session {
    pub secret: String,
    pub tokens: SessionTokens,
    pub group: Option<String>,
    pub refresh_started: bool,
    pub accounts: Option<String>,
}
#[derive(Serialize)]
pub struct LoginReceipt {
    pub binding: String,
    pub expires_at: i64,
    pub session: String,
    pub completed: bool,
}
#[derive(Serialize)]
pub struct LoginState {
    pub group: String,
    pub expires_at: i64,
    pub verifier: String,
    pub attempt: BrowserAttempt,
    pub receipt: Option<String>,
    pub accounts: Option<String>,
}
#[derive(Serialize)]
pub struct BrowserAttempt {
    pub attempt_id: String,
    pub identity_kind: String,
    pub return_to: String,
    pub popup: bool,
    pub challenge: String,
}
#[derive(Default, Serialize)]
pub struct Store {
    pub sessions: HashMap<String, Session>,
    pub groups: HashSet<String>,
    pub logins: HashMap<String, LoginReceipt>,
    pub states: HashMap<String, LoginState>,
    pub attempts: HashMap<String, String>,
}
pub fn hash(value: &str) -> String {
    super::shape::hash(value.as_bytes())
}
pub fn encrypt(place: &[u8], clear: &[u8]) -> Vec<u8> {
    let cipher = Aes256Gcm::new_from_slice(&KEY).unwrap();
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let sealed = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: clear,
                aad: place,
            },
        )
        .unwrap();
    [nonce.to_vec(), sealed].concat()
}

/// A former server with its three places, and the new ones beside it.
pub struct World {
    pub folder: PathBuf,
    pub old: PgPool,
    pub old_url: String,
    pub new: PgPool,
    pub objects: Objects,
    pub sealer: Sealer,
    pub catalogue: Value,
    pub sign_ins: Value,
    /// Open, as in a server that was killed: so the newest records are only in the `-wal` file.
    pub features: Connection,
}
impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}
impl World {
    pub async fn new() -> Self {
        let folder = std::env::temp_dir().join(format!("starter-former-{}", Uuid::new_v4()));
        std::fs::create_dir(&folder).unwrap();
        let old = db::test_pool().await;
        let world = Self {
            old_url: url_of(&old).await,
            features: features(&folder.join("auth.enc.features.sqlite")),
            folder,
            old,
            new: db::test_pool().await,
            objects: Objects::memory(),
            sealer: Sealer::new(KEY),
            catalogue: catalogue(),
            sign_ins: json!(sign_ins()),
        };
        sqlx::query("CREATE TABLE IF NOT EXISTS starter_accounts_state (id SMALLINT PRIMARY KEY CHECK(id=1),payload JSONB NOT NULL,updated_at TIMESTAMPTZ NOT NULL DEFAULT now())")
            .execute(&world.old)
            .await
            .unwrap();
        world.save().await;
        world
    }
    pub fn auth_file(&self) -> PathBuf {
        self.folder.join("auth.enc")
    }
    pub fn features_file(&self) -> PathBuf {
        self.folder.join("auth.enc.features.sqlite")
    }
    /// Writes the catalogue and the sign-ins to their old places.
    pub async fn save(&self) {
        sqlx::query("INSERT INTO starter_accounts_state(id,payload,updated_at) VALUES(1,$1,now()) ON CONFLICT(id) DO UPDATE SET payload=EXCLUDED.payload,updated_at=now()")
            .bind(&self.catalogue)
            .execute(&self.old)
            .await
            .unwrap();
        self.save_sign_ins(&self.sign_ins);
    }
    pub fn save_sign_ins(&self, store: &Value) {
        let sealed = encrypt(
            b"starter-accounts-session-store",
            &serde_json::to_vec(store).unwrap(),
        );
        std::fs::write(
            self.auth_file(),
            [b"STARTER-ACCT\0".to_vec(), sealed].concat(),
        )
        .unwrap();
    }
    pub fn settings(&self) -> super::old::Settings {
        self.settings_with(&[])
    }
    pub fn settings_with(&self, changes: &[(&str, &str)]) -> super::old::Settings {
        self.try_settings(changes).unwrap()
    }
    pub fn try_settings(&self, changes: &[(&str, &str)]) -> Result<super::old::Settings, String> {
        let mut all = BTreeMap::from([
            (super::old::DATABASE, self.old_url.clone()),
            (
                super::old::AUTH_FILE,
                self.auth_file().display().to_string(),
            ),
            (
                super::old::OWNERS,
                json!({"carol":{"uuid":BOB,"id":"si:carol_2"}}).to_string(),
            ),
        ]);
        for (name, value) in changes {
            all.insert(name, (*value).into());
        }
        super::old::Settings::read(|name| all.get(name).cloned())
    }
}
/// The address of a test database, which has the name of the pool's own one.
pub async fn url_of(pool: &PgPool) -> String {
    let name: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(pool)
        .await
        .unwrap();
    let mut url = url::Url::parse(&std::env::var(db::TEST_URL_SETTING).unwrap()).unwrap();
    url.set_path(&name);
    url.into()
}

pub fn save_feature(db: &Connection, namespace: &str, kind: &str, id: &str, clear: &[u8]) {
    let place = serde_json::to_vec(&("starter-feature-v1", namespace, kind, id)).unwrap();
    db.execute("INSERT INTO feature_items(namespace,kind,id,value) VALUES(?1,?2,?3,?4) ON CONFLICT(namespace,kind,id) DO UPDATE SET value=excluded.value",params![namespace,kind,id,encrypt(&place, clear)]).unwrap();
}
pub fn namespace(account: &str) -> String {
    json!(["accounts-v1", "starter", account]).to_string()
}
fn features(path: &Path) -> Connection {
    let db = Connection::open(path).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; CREATE TABLE IF NOT EXISTS feature_items(namespace TEXT NOT NULL,kind TEXT NOT NULL,id TEXT NOT NULL,value BLOB NOT NULL,PRIMARY KEY(namespace,kind,id)); CREATE TABLE IF NOT EXISTS feature_locks(namespace TEXT PRIMARY KEY,owner TEXT NOT NULL,expires_at INTEGER NOT NULL);").unwrap();
    // An old lease of a server that was killed long ago.
    db.execute(
        "INSERT INTO feature_locks VALUES('x',?1,5)",
        [Uuid::new_v4().to_string()],
    )
    .unwrap();
    let row = Uuid::new_v4();
    let record = json!({"id":row,"context_id":"context","starter":"s.udd","linked":false});
    save_feature(
        &db,
        &namespace(ALICE),
        "publication",
        "a-key",
        record.to_string().as_bytes(),
    );
    // From here on the records are only in the -wal file.
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA wal_autocheckpoint=0;")
        .unwrap();
    save_feature(
        &db,
        &namespace(ALICE),
        "publication-bytes",
        &row.to_string(),
        &noise(3_000_000, 1),
    );
    save_feature(
        &db,
        &namespace(BOB),
        "publication-bytes",
        &Uuid::new_v4().to_string(),
        b"",
    );
    save_feature(&db, &namespace(BOB), "block-action", "käse 🧀", b"\"hash\"");
    db
}
/// Bytes that no compression makes smaller, like a real ZIP or Git pack.
pub fn noise(size: usize, seed: u8) -> Vec<u8> {
    let mut block = hash(&seed.to_string());
    let mut bytes = Vec::with_capacity(size + 32);
    while bytes.len() < size {
        block = hash(&block);
        bytes.extend(hex::decode(&block).unwrap());
    }
    bytes.truncate(size);
    bytes
}

fn starter(id: &str, owner: &str, uuid: &str, time: &str) -> Starter {
    Starter {
        id: id.into(),
        name: id.into(),
        description: String::new(),
        owner: owner.into(),
        owner_uuid: uuid.into(),
        visibility: Visibility::Public,
        version: "0.1".into(),
        downloads: 0,
        stars: 0,
        updated_at: time.parse().unwrap(),
        tags: vec![],
        yaml: "silicon: {}\n".into(),
    }
}
fn version(version: &str, commit: &str, notes: &str, time: &str) -> Version {
    Version {
        version: version.into(),
        commit: commit.into(),
        notes: notes.into(),
        published_at: time.parse().unwrap(),
    }
}
fn comment(starter: &str, id: u8, parent: Option<u8>, body: &str, time: &str) -> Discussion {
    Discussion {
        id: format!("comment-{id}"),
        starter_id: starter.into(),
        parent_id: parent.map(|id| format!("comment-{id}")),
        author: "c:alice".into(),
        author_uuid: if id.is_multiple_of(2) {
            ALICE.into()
        } else {
            String::new()
        },
        body: body.into(),
        created_at: time.parse().unwrap(),
    }
}
pub const NUMBERS: [f32; 8] = [
    0.1,
    -0.33333334,
    0.0,
    1.0,
    16_777_216.0,
    f32::MAX,
    f32::MIN_POSITIVE,
    1e-45,
];
fn block(id: &str, kind: BlockKind, contents: &[Vec<u8>], embedded: bool) -> StoredBlock {
    let versions: Vec<_> = contents
        .iter()
        .map(|bytes| StoredVersion {
            version: BlockVersion {
                version: content_hash(bytes),
                published_at: "2026-02-03T04:05:06.000007Z".parse().unwrap(),
            },
            content_base64: BASE64.encode(bytes),
            search_text: "Zoë e\u{301} ".repeat(3),
            embedding: embedded.then(|| NUMBERS.to_vec()),
            briefcase_entry: embedded.then(Uuid::new_v4),
        })
        .collect();
    StoredBlock {
        block: Block {
            id: id.into(),
            kind,
            name: "Docker 🐳".into(),
            description: "a\tb\r\n\"c\" \\ \u{1f9d1}\u{200d}\u{1f680}".into(),
            owner: "carol".into(),
            owner_uuid: if embedded {
                ALICE.into()
            } else {
                String::new()
            },
            visibility: if embedded {
                Visibility::Public
            } else {
                Visibility::Private
            },
            version: versions
                .last()
                .map(|v| v.version.version.clone())
                .unwrap_or_default(),
            downloads: 12,
            updated_at: "2026-02-03T04:05:06.789Z".parse().unwrap(),
        },
        versions,
    }
}
fn catalogue() -> Value {
    let long = "grüße 🌱 e\u{301} 漢字\n".repeat(9_000);
    assert!(long.len() > 200_000);
    let commit = "a".repeat(40);
    let bundle = [b"# v2 git bundle\n".to_vec(), noise(700_000, 2)].concat();
    let fork = "s.fork-0123456789abcdef0123456789abcdef";
    let mut starters = [
        Starter {
            description: long.clone(),
            yaml: long.clone(),
            tags: vec!["ünï 🎉".into(), String::new(), "a".into(), "a".into()],
            downloads: 4_294_967_296,
            stars: 7,
            ..starter("alice.udd", "c:alice", ALICE, "2026-01-02T03:04:05Z")
        },
        Starter {
            visibility: Visibility::Private,
            ..starter("s.secret", "si:bob", BOB, "2026-01-02T03:04:05.120Z")
        },
        // It has no account yet: the owner mapping gives it one.
        starter("carol.tool", "carol", "", "2026-01-02T03:04:05.000001Z"),
        Starter {
            name: "alice.udd (fork)".into(),
            ..starter(fork, "si:bob", BOB, "2026-01-02T03:04:05.123456789Z")
        },
        starter(
            "s.commit-only",
            "nobody",
            "",
            "1999-12-31T23:59:59.999999999Z",
        ),
    ]
    .map(|starter| (starter.id.clone(), json!(starter)));
    // Older than the field.
    starters[4].1.as_object_mut().unwrap().remove("owner_uuid");
    json!({
        "starters": BTreeMap::from(starters),
        "starter_aliases": {"alice.earlier": "alice.udd"},
        "versions": {
            "alice.udd": [
                version("0.2", &commit, "", "2026-01-01T00:00:00Z"),
                version("0.10", &commit, &long, "2026-01-01T00:00:00.5Z"),
                version("0.3", "short", "x", "2026-01-01T00:00:00.000000001Z"),
            ],
            "s.secret": [],
            "s.gone": [version("1.0", &commit, "orphan", "2026-01-01T00:00:00.000100Z")],
        },
        "discussions": {
            "alice.udd": [
                comment("alice.udd", 1, None, "erste 👋🏽", "2026-01-01T00:00:00Z"),
                comment("alice.udd", 2, Some(1), &long, "2025-01-01T00:00:00.123456Z"),
                comment("alice.udd", 3, Some(99), "", "2026-01-01T00:00:00.1Z"),
            ],
            "dave.gone": [comment("dave.gone", 4, None, "orphan", "2026-01-01T00:00:00Z")],
            "s.secret": [],
        },
        "bundles": {
            "alice.udd": BASE64.encode(&bundle),
            fork: BASE64.encode(&bundle),
            "carol.tool": BASE64.encode(noise(1001, 3)),
            "s.secret": "",
        },
        "bundle_commits": {"alice.udd": commit, fork: commit, "s.commit-only": commit, "s.secret": ""},
        "blocks": {
            "gene:docker": block("gene:docker", BlockKind::Gene,
                &["# Gen für 🐳".into(), long.into_bytes()], true),
            "i.zip": block("i.zip", BlockKind::Isi, &[[b"PK\x03\x04".to_vec(), noise(5_000_000, 4)].concat()], false),
            "f.empty": block("f.empty", BlockKind::Function, &[], false),
        },
        "account_event_ids": (0..300).map(|n| format!("evt_{n}")).collect::<HashSet<_>>(),
        "account_profile_updated_at": {ALICE: "2026-01-01T00:00:00.12Z", BOB: "2026-01-01T00:00:00Z"},
        "briefcase_entries": {format!("alice.udd:{commit}"): Uuid::new_v4(), "s.gone:x": Uuid::new_v4()},
    })
}
pub fn session(secret: &str, uuid: &str, id: &str, group: Option<&str>) -> Session {
    let now = chrono::Utc::now().timestamp();
    Session {
        secret: secret.into(),
        tokens: SessionTokens {
            access_token: format!("sat_{}", hash(secret)),
            refresh_token: format!("sar_{}", hash(secret)),
            access_expires_at: now + 600,
            expires_at: now + 90 * 86400,
            actor: json!({"uuid":uuid,"id":id,"kind":if id.starts_with("c:") {"carbon"} else {"silicon"},"display_name":"Älice 🌸"}),
            context_id: Uuid::new_v4().to_string(),
        },
        group: group.map(hash),
        refresh_started: false,
        accounts: Some("https://backend.accounts.teamofsilicons.com".into()),
    }
}
fn sign_ins() -> Value {
    let now = chrono::Utc::now().timestamp();
    let mut store = Store::default();
    for session in [
        session(COOKIE, ALICE, "c:alice", Some(GROUP)),
        session(CLI, BOB, "si:bob", None),
        Session {
            refresh_started: true,
            ..session("lost", BOB, "si:bob", None)
        },
    ] {
        store.sessions.insert(hash(&session.secret), session);
    }
    let mut expired = session("expired", ALICE, "c:alice", Some(GROUP));
    expired.tokens.expires_at = 100;
    store.sessions.insert(hash("expired"), expired);
    store.groups.extend([hash(GROUP), hash("another browser")]);
    for (key, binding, completed) in [
        (
            "done",
            format!("browser:{}:{}", hash(GROUP), hash("nonce")),
            true,
        ),
        (
            "half",
            "cli:0b8f3f0e-51a5-4d0e-9d5c-0d8a7f1f3a09:".into(),
            false,
        ),
    ] {
        store.logins.insert(
            key.into(),
            LoginReceipt {
                binding,
                expires_at: now + 60,
                session: COOKIE.into(),
                completed,
            },
        );
    }
    store.attempts.insert(
        "cli:0b8f3f0e-51a5-4d0e-9d5c-0d8a7f1f3a09:".into(),
        "half".into(),
    );
    for (nonce, receipt, expires_at) in [
        ("nonce", Some("done".to_owned()), now + 3600),
        ("started", None, now + 3600),
        ("late", None, 7),
    ] {
        store.states.insert(
            hash(nonce),
            LoginState {
                group: hash(GROUP),
                expires_at,
                verifier: hash("verifier"),
                attempt: BrowserAttempt {
                    attempt_id: Uuid::new_v4().to_string(),
                    identity_kind: "carbon".into(),
                    return_to: "https://starter.example/a?b=ü".into(),
                    popup: receipt.is_none(),
                    challenge: "challenge".into(),
                },
                receipt,
                accounts: Some("https://backend.accounts.teamofsilicons.com".into()),
            },
        );
    }
    // Written before these fields existed.
    let mut store = json!(store);
    let old = store["sessions"][hash(CLI)].as_object_mut().unwrap();
    old.remove("refresh_started");
    old.remove("accounts");
    store["states"][hash("started")]
        .as_object_mut()
        .unwrap()
        .remove("accounts");
    store
}
