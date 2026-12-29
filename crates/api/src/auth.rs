//! Account sessions in the shared database. Access tokens rotate while the sign-in's absolute
//! expiry and immutable account UUID stay fixed across browser and CLI restarts.
//!
//! Two copies of the server may handle the same person at the same moment. So whatever Accounts
//! accepts only once is claimed in the database before it is sent, and only one copy wins the
//! claim; the others wait for its result. No connection is held while Accounts is asked.
use crate::{
    accounts::{Accounts, Error},
    seal::{Sealer, auth_binding},
};
use base64::Engine;
use chrono::Utc;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::{future::Future, sync::Arc, time::Duration};
use tokio::{
    sync::{OnceCell, RwLock},
    time::{Instant, sleep},
};
use uuid::Uuid;
type HmacSha256 = Hmac<Sha256>;

/// Longer than a request to Accounts can take (35 seconds) and its answer needs to be saved.
const CLAIM_SECONDS: i64 = 60;
/// How long a request waits for the result of another one before it gives up.
const PATIENCE: Duration = Duration::from_secs(15);
const PAUSE: Duration = Duration::from_millis(100);
/// How long a finished sign-in can be asked for again with the same browser or key.
const RECEIPT_SECONDS: i64 = 3600;
/// Accounts was not reached, so the same secret can be sent again.
const UNSENT: &str = "Silicon Accounts could not be reached";
const LOST: &str =
    "The session refresh response was lost. Sign in again to avoid reusing a consumed token";

#[derive(Clone, Serialize, Deserialize)]
pub struct SessionTokens {
    pub access_token: String,
    pub refresh_token: String,
    pub access_expires_at: i64,
    pub expires_at: i64,
    pub actor: Value,
    pub context_id: String,
}
impl SessionTokens {
    pub fn account_uuid(&self) -> &str {
        self.actor["uuid"].as_str().unwrap_or_default()
    }
    pub fn actor_id(&self) -> &str {
        self.actor["id"].as_str().unwrap_or_default()
    }
    fn valid(&self) -> bool {
        Uuid::parse_str(self.account_uuid()).is_ok_and(|id| !id.is_nil())
            && valid_actor_id(
                self.actor["kind"].as_str().unwrap_or_default(),
                self.actor_id(),
            )
            && !self.context_id.is_empty()
            && !self.access_token.is_empty()
            && self.refresh_token.starts_with("sar_")
            && self.expires_at > Utc::now().timestamp()
    }
    fn status(&self) -> Value {
        json!({"authenticated":true,"context_id":self.context_id,"actor":self.actor,
            "expires_at":self.expires_at,"access_expires_at":self.access_expires_at})
    }
}
/// The sealed part of `auth_sessions`. The group is also in a column to search by it; this one counts.
#[derive(Clone, Serialize, Deserialize)]
struct Session {
    secret: String,
    tokens: SessionTokens,
    group: Option<String>,
    /// The Accounts server that issued these tokens. They are never sent to another.
    #[serde(default)]
    accounts: Option<String>,
}
impl Session {
    fn issued_by(&self, accounts: &Accounts) -> bool {
        same_accounts(self.accounts.as_deref(), accounts)
    }
}
/// A session as it is in the database, and whether somebody is about to change its tokens.
struct Saved {
    session: Session,
    sealed: Vec<u8>,
    refresh: Refresh,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Refresh {
    No,
    Running,
    /// The refresh token was sent, and its answer never came. It must not be sent again.
    Lost,
}
#[derive(Clone, Serialize, Deserialize)]
struct LoginReceipt {
    binding: String,
    expires_at: i64,
    session: String,
    completed: bool,
    /// The exchange ended without a session, so nobody needs to wait for one.
    #[serde(default)]
    failed: bool,
}
#[derive(Clone, Serialize, Deserialize)]
struct LoginState {
    group: String,
    expires_at: i64,
    verifier: String,
    attempt: BrowserAttempt,
    receipt: Option<String>,
    /// The Accounts server this sign-in began at; only it can finish it.
    #[serde(default)]
    accounts: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct BrowserAttempt {
    pub attempt_id: String,
    pub identity_kind: String,
    pub return_to: String,
    pub popup: bool,
    pub challenge: String,
}
/// What Accounts accepts only once.
enum Secret {
    Code {
        code: String,
        verifier: String,
        /// The key of the browser's login state.
        state: String,
    },
    Slt(String),
    Device(String),
}
/// One exchange of such a secret for a session.
struct Exchange {
    secret: Secret,
    key: String,
    binding: String,
    group: Option<String>,
    accounts: Accounts,
}
#[derive(Clone)]
pub struct AuthState {
    db: PgPool,
    sealer: Sealer,
    accounts: Arc<OnceCell<Accounts>>,
    /// Read-locked by each step that must not be cut off; see `settled`.
    steps: Arc<RwLock<()>>,
}
pub const UPLOAD_SECONDS: i64 = 120;
impl AuthState {
    pub fn new(db: PgPool, sealer: Sealer) -> Self {
        Self {
            db,
            sealer,
            accounts: Default::default(),
            steps: Default::default(),
        }
    }
    pub async fn accounts(&self) -> Result<Accounts, String> {
        Ok(self
            .accounts
            .get_or_try_init(Accounts::from_env)
            .await?
            .clone())
    }
    pub async fn load(&self) -> Result<(), String> {
        if std::env::var_os("STARTER_ACCOUNTS_APP_SECRET").is_some() {
            self.accounts().await?;
        }
        // On purpose for a practice copy: with another key nobody is signed in, but the records stay.
        let newest: Vec<(String, Vec<u8>)> = sqlx::query_as(
            "SELECT key,sealed FROM auth_sessions ORDER BY expires_at DESC LIMIT 100",
        )
        .fetch_all(&self.db)
        .await
        .map_err(unavailable)?;
        let closed = newest
            .iter()
            .filter(|(key, sealed)| self.open::<Session>("auth_sessions", key, sealed).is_none())
            .count();
        if closed > 0 {
            tracing::warn!(
                closed,
                checked = newest.len(),
                "saved sign-ins do not open with this encryption key; these people are signed out"
            );
        }
        Ok(())
    }
    /// Waits for the steps that go on after their client has left. A copy that stops calls it at the
    /// very end, so that new tokens are saved and nobody has to sign in again.
    pub async fn settled(&self) {
        let _ = self.steps.write().await;
    }
    /// Runs a step to its end, even if the client hangs up in the middle.
    async fn step<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
    ) -> Result<T, String> {
        let running = self.steps.clone().read_owned().await;
        tokio::spawn(async move {
            let _running = running;
            work.await
        })
        .await
        .map_err(|_| "The sign-in could not be finished; try again".into())
    }
    fn seal(&self, table: &str, key: &str, record: &impl Serialize) -> Result<Vec<u8>, String> {
        let clear = serde_json::to_vec(record).map_err(|_| "A sign-in could not be encoded")?;
        self.sealer.seal(&auth_binding(table, key), &clear)
    }
    /// `None` for a record sealed with another key: for this server it is not there.
    fn open<T: DeserializeOwned>(&self, table: &str, key: &str, sealed: &[u8]) -> Option<T> {
        let clear = self.sealer.open(&auth_binding(table, key), sealed).ok()?;
        serde_json::from_slice(&clear).ok()
    }
    fn receipt_key(&self, operation: &str, secret: &str) -> String {
        let mut mac = <HmacSha256 as Mac>::new_from_slice(self.sealer.key()).expect("HMAC key");
        mac.update(operation.as_bytes());
        mac.update(&[0]);
        mac.update(secret.as_bytes());
        let digest = mac.finalize().into_bytes();
        Uuid::from_bytes(digest[..16].try_into().expect("16 bytes")).to_string()
    }
    async fn group_exists(&self, group: &str) -> Result<bool, String> {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM auth_groups WHERE key=$1)")
            .bind(hash(group))
            .fetch_one(&self.db)
            .await
            .map_err(unavailable)
    }
    pub async fn browser_group(
        &self,
        existing: Option<&str>,
        login_key: Option<&str>,
    ) -> Result<String, String> {
        if let Some(group) = existing
            && self.group_exists(group).await?
        {
            return Ok(group.into());
        }
        let group = login_key
            .map(|key| self.receipt_key("browser-group", key))
            .unwrap_or_else(random_secret);
        sqlx::query("INSERT INTO auth_groups(key) VALUES($1) ON CONFLICT DO NOTHING")
            .bind(hash(&group))
            .execute(&self.db)
            .await
            .map_err(unavailable)?;
        Ok(group)
    }
    pub async fn begin_browser_login(
        &self,
        existing: Option<&str>,
        identity_kind: &str,
        return_to: String,
        popup: bool,
    ) -> Result<(String, String), String> {
        if identity_kind != "carbon" {
            return Err("Silicons sign in with an SLT from Silicon Accounts".into());
        }
        let accounts = self.accounts().await?;
        let group = self.browser_group(existing, None).await?;
        let nonce = random_secret();
        let verifier = random_secret();
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(Sha256::digest(verifier.as_bytes()));
        let now = Utc::now().timestamp();
        // A receipt keeps its one-use secret from being sent again, so an expired one goes only here,
        // as it always did, and not already when the next receipt is added.
        for clean in [
            "DELETE FROM auth_states WHERE expires_at<=$1",
            "DELETE FROM auth_logins WHERE expires_at<=$1",
        ] {
            sqlx::query(clean)
                .bind(now)
                .execute(&self.db)
                .await
                .map_err(unavailable)?;
        }
        let state = LoginState {
            group: hash(&group),
            expires_at: now + 3600,
            verifier,
            receipt: None,
            attempt: BrowserAttempt {
                attempt_id: Uuid::new_v4().to_string(),
                identity_kind: identity_kind.into(),
                return_to,
                popup,
                challenge,
            },
            accounts: Some(accounts.base_url),
        };
        let key = hash(&nonce);
        sqlx::query("INSERT INTO auth_states(key,expires_at,sealed) VALUES($1,$2,$3)")
            .bind(&key)
            .bind(state.expires_at)
            .bind(self.seal("auth_states", &key, &state)?)
            .execute(&self.db)
            .await
            .map_err(unavailable)?;
        Ok((nonce, group))
    }
    async fn login_state(&self, nonce: &str, group: &str) -> Result<LoginState, String> {
        let key = hash(nonce);
        let sealed: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT sealed FROM auth_states WHERE key=$1")
                .bind(&key)
                .fetch_optional(&self.db)
                .await
                .map_err(unavailable)?;
        sealed
            .and_then(|sealed| self.open::<LoginState>("auth_states", &key, &sealed))
            .filter(|s| s.group == hash(group) && s.expires_at > Utc::now().timestamp())
            .ok_or("Login state expired or belongs to another browser".into())
    }
    pub async fn browser_attempt(
        &self,
        nonce: &str,
        group: &str,
    ) -> Result<BrowserAttempt, String> {
        Ok(self.login_state(nonce, group).await?.attempt)
    }
    pub async fn browser_login(
        &self,
        code: Option<&str>,
        nonce: &str,
        group: &str,
    ) -> Result<String, String> {
        let accounts = self.accounts().await?;
        let binding = format!("browser:{}:{}", hash(group), hash(nonce));
        let mut taken = false;
        loop {
            let state = self.login_state(nonce, group).await?;
            if !same_accounts(state.accounts.as_deref(), &accounts) {
                return Err(
                    "This sign-in began at another Silicon Accounts; begin a new one".into(),
                );
            }
            if let Some(key) = &state.receipt {
                if let Some(code) = code
                    && self.receipt_key("code", code) != *key
                {
                    return Err("This login state belongs to another code".into());
                }
                return self
                    .receipt_session(key, &binding)
                    .await?
                    .ok_or(UNSENT.into());
            }
            let code = code
                .filter(|s| s.starts_with("sac_"))
                .ok_or("The authorization code is missing; begin a new sign-in")?;
            let key = self.receipt_key("code", code);
            if taken {
                return self
                    .receipt_session(&key, &binding)
                    .await?
                    .ok_or(UNSENT.into());
            }
            let exchange = Exchange {
                secret: Secret::Code {
                    code: code.into(),
                    verifier: state.verifier,
                    state: hash(nonce),
                },
                key,
                binding: binding.clone(),
                group: Some(hash(group)),
                accounts: accounts.clone(),
            };
            match self.step(self.clone().exchange(exchange)).await?? {
                Some(session) => return Ok(session),
                // Another request was faster. The state now says with which code.
                None => taken = true,
            }
        }
    }
    /// Claims a one-use secret, sends it, and saves the session. `None` if it was claimed before.
    async fn exchange(self, exchange: Exchange) -> Result<Option<String>, Error> {
        let mut receipt = LoginReceipt {
            binding: exchange.binding.clone(),
            expires_at: Utc::now().timestamp() + RECEIPT_SECONDS,
            session: random_secret(),
            completed: false,
            failed: false,
        };
        // One-use secrets: record the attempt before sending, and never resend an uncertain
        // exchange (reusing a code revokes its winning session).
        if !self.claim(&exchange, &receipt).await.map_err(failure)? {
            return Ok(None);
        }
        let accounts = &exchange.accounts;
        let answer = match &exchange.secret {
            Secret::Code { code, verifier, .. } => {
                let back = format!("{}/auth/callback", crate::frontend_url());
                accounts.exchange_code(code, &back, verifier).await
            }
            Secret::Slt(slt) => accounts.exchange_slt(slt).await,
            Secret::Device(code) => accounts.device_complete(code).await,
        };
        let tokens = answer.and_then(|pair| {
            let tokens = tokens_of(pair).map_err(failure)?;
            if matches!(exchange.secret, Secret::Code { .. }) && tokens.actor["kind"] != "carbon" {
                return Err(failure("Hosted sign-in requires a Carbon account".into()));
            }
            Ok(tokens)
        });
        match tokens {
            Ok(tokens) => {
                receipt.completed = true;
                let session = Session {
                    secret: receipt.session.clone(),
                    tokens,
                    group: exchange.group.clone(),
                    accounts: Some(accounts.base_url.clone()),
                };
                insist(|| self.finish(&exchange.key, &receipt, &session))
                    .await
                    .map_err(failure)?;
                Ok(Some(receipt.session))
            }
            Err(error) => {
                let waiting = matches!(exchange.secret, Secret::Device(_))
                    && matches!(error.code.as_str(), "authorization_pending" | "slow_down");
                if waiting || error.code == "accounts_connection_failed" {
                    // Accounts did not use it up, so it may be sent again.
                    insist(|| self.release(&exchange, &receipt))
                        .await
                        .map_err(failure)?;
                } else {
                    receipt.failed = true;
                    // Only spares others the waiting; the claim itself stays in any case.
                    let _ = self.save_receipt(&exchange.key, &receipt).await;
                }
                Err(error)
            }
        }
    }
    async fn claim(&self, exchange: &Exchange, receipt: &LoginReceipt) -> Result<bool, String> {
        let mut tx = self.db.begin().await.map_err(unavailable)?;
        let mut state = None;
        match &exchange.secret {
            Secret::Code { state: key, .. } => {
                let sealed: Option<Vec<u8>> =
                    sqlx::query_scalar("SELECT sealed FROM auth_states WHERE key=$1 FOR UPDATE")
                        .bind(key)
                        .fetch_optional(&mut *tx)
                        .await
                        .map_err(unavailable)?;
                let mut saved: LoginState = sealed
                    .and_then(|sealed| self.open("auth_states", key, &sealed))
                    .ok_or("Login state expired or belongs to another browser")?;
                if saved.receipt.is_some() {
                    return Ok(false);
                }
                saved.receipt = Some(exchange.key.clone());
                state = Some((key, saved));
            }
            Secret::Slt(_) | Secret::Device(_) => {
                // One attempt of a CLI belongs to one token. The update changes nothing, it only makes
                // Postgres return the earlier record.
                let earlier: String = sqlx::query_scalar(
                    "INSERT INTO auth_attempts(binding,login_key) VALUES($1,$2) \
                     ON CONFLICT(binding) DO UPDATE SET binding=excluded.binding RETURNING login_key",
                )
                .bind(hash(&exchange.binding))
                .bind(&exchange.key)
                .fetch_one(&mut *tx)
                .await
                .map_err(unavailable)?;
                if earlier != exchange.key {
                    return Err(match exchange.secret {
                        Secret::Device(_) => "Begin a new device login attempt",
                        _ => "Begin a new login attempt for a different token",
                    }
                    .into());
                }
            }
        }
        let won = sqlx::query(
            "INSERT INTO auth_logins(key,expires_at,sealed) VALUES($1,$2,$3) ON CONFLICT DO NOTHING",
        )
        .bind(&exchange.key)
        .bind(receipt.expires_at)
        .bind(self.seal("auth_logins", &exchange.key, receipt)?)
        .execute(&mut *tx)
        .await
        .map_err(unavailable)?
        .rows_affected()
            == 1;
        if !won {
            return Ok(false);
        }
        if let Some((key, state)) = state {
            sqlx::query("UPDATE auth_states SET sealed=$2 WHERE key=$1")
                .bind(key)
                .bind(self.seal("auth_states", key, &state)?)
                .execute(&mut *tx)
                .await
                .map_err(unavailable)?;
        }
        tx.commit().await.map_err(unavailable)?;
        Ok(true)
    }
    /// Takes this claim back, in the same order of tables as `claim`. Another request may have made its
    /// own claim since, and that one stays.
    async fn release(&self, exchange: &Exchange, receipt: &LoginReceipt) -> Result<(), String> {
        let mut tx = self.db.begin().await.map_err(unavailable)?;
        let mut state = None;
        if let Secret::Code { state: key, .. } = &exchange.secret {
            let sealed: Option<Vec<u8>> =
                sqlx::query_scalar("SELECT sealed FROM auth_states WHERE key=$1 FOR UPDATE")
                    .bind(key)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(unavailable)?;
            state = sealed
                .and_then(|sealed| self.open::<LoginState>("auth_states", key, &sealed))
                .map(|state| (key, state));
        }
        let sealed: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT sealed FROM auth_logins WHERE key=$1 FOR UPDATE")
                .bind(&exchange.key)
                .fetch_optional(&mut *tx)
                .await
                .map_err(unavailable)?;
        let ours = sealed
            .and_then(|sealed| self.open::<LoginReceipt>("auth_logins", &exchange.key, &sealed))
            .is_some_and(|saved| saved.session == receipt.session);
        if !ours {
            return Ok(());
        }
        if let Some((key, mut state)) = state {
            state.receipt = None;
            sqlx::query("UPDATE auth_states SET sealed=$2 WHERE key=$1")
                .bind(key)
                .bind(self.seal("auth_states", key, &state)?)
                .execute(&mut *tx)
                .await
                .map_err(unavailable)?;
        }
        sqlx::query("DELETE FROM auth_logins WHERE key=$1")
            .bind(&exchange.key)
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)
    }
    async fn finish(
        &self,
        key: &str,
        receipt: &LoginReceipt,
        session: &Session,
    ) -> Result<(), String> {
        let id = hash(&session.secret);
        let mut tx = self.db.begin().await.map_err(unavailable)?;
        // It can only be there already if the answer to an earlier try got lost.
        sqlx::query(
            "INSERT INTO auth_sessions(key,group_key,expires_at,sealed) VALUES($1,$2,$3,$4) \
             ON CONFLICT DO NOTHING",
        )
        .bind(&id)
        .bind(&session.group)
        .bind(session.tokens.expires_at)
        .bind(self.seal("auth_sessions", &id, session)?)
        .execute(&mut *tx)
        .await
        .map_err(unavailable)?;
        sqlx::query("UPDATE auth_logins SET sealed=$2 WHERE key=$1")
            .bind(key)
            .bind(self.seal("auth_logins", key, receipt)?)
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)
    }
    async fn save_receipt(&self, key: &str, receipt: &LoginReceipt) -> Result<(), String> {
        sqlx::query("UPDATE auth_logins SET sealed=$2 WHERE key=$1")
            .bind(key)
            .bind(self.seal("auth_logins", key, receipt)?)
            .execute(&self.db)
            .await
            .map(|_| ())
            .map_err(unavailable)
    }
    /// The session of an earlier exchange, only for the browser or key that made it. `None` if the
    /// claim was taken back, because Accounts did not use up the secret.
    async fn receipt_session(&self, key: &str, binding: &str) -> Result<Option<String>, String> {
        let patience = Instant::now() + PATIENCE;
        loop {
            let sealed: Option<Vec<u8>> =
                sqlx::query_scalar("SELECT sealed FROM auth_logins WHERE key=$1")
                    .bind(key)
                    .fetch_optional(&self.db)
                    .await
                    .map_err(unavailable)?;
            let Some(sealed) = sealed else {
                return Ok(None);
            };
            let receipt: LoginReceipt = self
                .open("auth_logins", key, &sealed)
                .ok_or("Login attempt is unavailable")?;
            if receipt.binding != binding {
                return Err("The login belongs to another attempt".into());
            }
            if receipt.completed {
                return self
                    .session(&hash(&receipt.session))
                    .await?
                    .filter(|saved| saved.session.tokens.valid())
                    .map(|_| Some(receipt.session))
                    .ok_or("This sign-in ended; sign in again".into());
            }
            let begun = receipt.expires_at - RECEIPT_SECONDS;
            if receipt.failed
                || Utc::now().timestamp() > begun + CLAIM_SECONDS
                || Instant::now() > patience
            {
                return Err("This one-use exchange is incomplete. Begin a new sign-in; retrying its token can revoke the session".into());
            }
            sleep(PAUSE).await;
        }
    }
    pub async fn login(
        &self,
        slt: &str,
        cli_key: Option<&str>,
        group: Option<&str>,
    ) -> Result<String, String> {
        if !slt.starts_with("slt_") || slt.len() > 1024 {
            return Err("Use a short-lived token from silicon-accounts login --app starter".into());
        }
        let cli_key = cli_key
            .filter(|k| Uuid::parse_str(k).is_ok())
            .ok_or("Login requires a UUID Idempotency-Key")?;
        let accounts = self.accounts().await?;
        if let Some(group) = group
            && !self.group_exists(group).await?
        {
            return Err("Browser group expired".into());
        }
        let binding = format!("cli:{cli_key}:{}", group.map(hash).unwrap_or_default());
        let key = self.receipt_key("slt", slt);
        let exchange = Exchange {
            secret: Secret::Slt(slt.into()),
            key: key.clone(),
            binding: binding.clone(),
            group: group.map(hash),
            accounts,
        };
        match self.step(self.clone().exchange(exchange)).await?? {
            Some(session) => Ok(session),
            None => self
                .receipt_session(&key, &binding)
                .await?
                .ok_or(UNSENT.into()),
        }
    }
    pub async fn device_complete(&self, code: &str, key: &str) -> Result<String, Error> {
        if !code.starts_with("sad_") || code.len() > 1024 || Uuid::parse_str(key).is_err() {
            return Err(failure(
                "A device code and UUID Idempotency-Key are required".into(),
            ));
        }
        let accounts = self.accounts().await.map_err(failure)?;
        let binding = format!("device:{key}");
        let receipt = self.receipt_key("device", code);
        let exchange = Exchange {
            secret: Secret::Device(code.into()),
            key: receipt.clone(),
            binding: binding.clone(),
            group: None,
            accounts,
        };
        let step = self.step(self.clone().exchange(exchange)).await;
        match step.map_err(failure)?? {
            Some(session) => Ok(session),
            None => self
                .receipt_session(&receipt, &binding)
                .await
                .map_err(failure)?
                // The same question was asked twice at once, and the answer was "not yet".
                .ok_or_else(|| Error {
                    code: "authorization_pending".into(),
                    message: "This sign-in is not approved yet".into(),
                }),
        }
    }
    async fn session(&self, key: &str) -> Result<Option<Saved>, String> {
        // The database's clock, so that two copies agree when a claim has run out.
        let row: Option<(Vec<u8>, bool, bool)> = sqlx::query_as(
            "SELECT sealed,refresh_started,refresh_until>extract(epoch FROM now())::bigint \
             FROM auth_sessions WHERE key=$1",
        )
        .bind(key)
        .fetch_optional(&self.db)
        .await
        .map_err(unavailable)?;
        Ok(row.and_then(|(sealed, started, running)| {
            Some(Saved {
                session: self.open("auth_sessions", key, &sealed)?,
                sealed,
                refresh: match (started, running) {
                    (false, _) => Refresh::No,
                    (true, true) => Refresh::Running,
                    (true, false) => Refresh::Lost,
                },
            })
        }))
    }
    /// Who is signed in with this. Accounts is asked once per access token, and tells when it ended.
    pub async fn get(&self, id: &str) -> Result<Option<SessionTokens>, String> {
        self.look_up(id, false).await
    }
    /// The same, but Accounts is always asked: for everything that changes something.
    pub async fn get_live(&self, id: &str) -> Result<Option<SessionTokens>, String> {
        self.look_up(id, true).await
    }
    async fn look_up(&self, id: &str, live: bool) -> Result<Option<SessionTokens>, String> {
        let accounts = self.accounts().await?;
        let key = hash(id);
        let patience = Instant::now() + PATIENCE;
        let mut renewed = false;
        loop {
            let Some(saved) = self.session(&key).await? else {
                return Ok(None);
            };
            if !saved.session.tokens.valid() {
                sqlx::query("DELETE FROM auth_sessions WHERE key=$1 AND sealed=$2")
                    .bind(&key)
                    .bind(&saved.sealed)
                    .execute(&self.db)
                    .await
                    .map_err(unavailable)?;
                return Ok(None);
            }
            // Kept, not removed: it works again if this server returns to that Accounts.
            if !saved.session.issued_by(&accounts) {
                return Ok(None);
            }
            match saved.refresh {
                Refresh::Lost => return Err(LOST.into()),
                Refresh::Running => {
                    wait(patience).await?;
                    continue;
                }
                Refresh::No => {}
            }
            if !renewed && saved.session.tokens.access_expires_at <= Utc::now().timestamp() + 30 {
                renewed = self
                    .step(self.clone().renew(accounts.clone(), key.clone(), saved))
                    .await??;
                continue;
            }
            let mut tokens = saved.session.tokens.clone();
            let seen = accounts.look(&tokens.access_token, live).await?;
            if seen["active"] != true {
                // This answer is about the tokens of a moment ago. If another request has renewed them
                // since, or is doing it now, the session lives on with the new ones.
                let ended = sqlx::query(
                    "DELETE FROM auth_sessions WHERE key=$1 AND sealed=$2 AND NOT refresh_started",
                )
                .bind(&key)
                .bind(&saved.sealed)
                .execute(&self.db)
                .await
                .map_err(unavailable)?
                .rows_affected()
                    == 1;
                if ended {
                    return Ok(None);
                }
                wait(patience).await?;
                continue;
            }
            let valid = seen["sub"].as_str() == Some(tokens.account_uuid())
                && seen["aud"] == accounts.app_id
                && seen["client_id"] == accounts.app_id
                && seen["kind"] == tokens.actor["kind"]
                && seen["token_type"] == "access_token"
                && seen["exp"]
                    .as_i64()
                    .is_some_and(|t| t > Utc::now().timestamp())
                && valid_actor_id(
                    seen["kind"].as_str().unwrap_or_default(),
                    seen["id"].as_str().unwrap_or_default(),
                );
            if !valid {
                return Err("Silicon Accounts returned a mismatched session identity".into());
            }
            let expires_at = seen["exp"].as_i64().expect("validated expiry");
            // This runs on every request, so it writes only what is new. A remembered answer may have an
            // older name than the one another copy has saved.
            let renamed = live && tokens.actor["id"] != seen["id"];
            if renamed || tokens.access_expires_at != expires_at {
                if renamed {
                    tokens.actor["id"] = seen["id"].clone();
                }
                tokens.access_expires_at = expires_at;
                let session = Session {
                    tokens: tokens.clone(),
                    ..saved.session
                };
                // Never over tokens that another request has just renewed.
                sqlx::query(
                    "UPDATE auth_sessions SET sealed=$3 \
                     WHERE key=$1 AND sealed=$2 AND NOT refresh_started",
                )
                .bind(&key)
                .bind(&saved.sealed)
                .bind(self.seal("auth_sessions", &key, &session)?)
                .execute(&self.db)
                .await
                .map_err(unavailable)?;
            }
            return Ok(Some(tokens));
        }
    }
    /// Uses the refresh token, which works only once: claimed first, sent once, and the new tokens
    /// saved whatever the client does. `false` if somebody else has the claim.
    async fn renew(self, accounts: Accounts, key: String, saved: Saved) -> Result<bool, String> {
        let mut session = saved.session;
        let Some(claim) = self.claim_session(&key, &saved.sealed).await? else {
            return Ok(false);
        };
        let pair = match accounts.refresh(&session.tokens.refresh_token).await {
            Ok(pair) => pair,
            Err(error) if error.code == "invalid_grant" => {
                self.delete_session(&key).await?;
                return Ok(true);
            }
            Err(error) => {
                // Only when nothing was sent may the same token be used again.
                let unsent = error.code == "accounts_connection_failed";
                self.end_claim(&key, claim, !unsent).await?;
                return Err(error.into());
            }
        };
        let next = tokens_of(pair).and_then(|next| {
            if next.account_uuid() != session.tokens.account_uuid()
                || next.expires_at > session.tokens.expires_at
            {
                return Err(
                    "Silicon Accounts changed the session's immutable account or expiry".into(),
                );
            }
            Ok(next)
        });
        let next = match next {
            Ok(next) => next,
            Err(error) => {
                self.end_claim(&key, claim, true).await?;
                return Err(error);
            }
        };
        session.tokens = SessionTokens {
            context_id: session.tokens.context_id,
            ..next
        };
        let sealed = self.seal("auth_sessions", &key, &session)?;
        insist(|| async {
            sqlx::query(
                "UPDATE auth_sessions SET sealed=$2,expires_at=$3,refresh_started=false,\
                 refresh_until=0 WHERE key=$1 AND refresh_until=$4",
            )
            .bind(&key)
            .bind(&sealed)
            .bind(session.tokens.expires_at)
            .bind(claim)
            .execute(&self.db)
            .await
            .map(|_| ())
            .map_err(unavailable)
        })
        .await?;
        Ok(true)
    }
    /// Only one copy gets it, and only while the tokens are still these. A claim that ran out without
    /// a result is not free again: its token may be used up. The number is the claim's own end; a
    /// change that is saved a second time, because its answer was lost, cannot touch a later claim.
    async fn claim_session(&self, key: &str, sealed: &[u8]) -> Result<Option<i64>, String> {
        sqlx::query_scalar(
            "UPDATE auth_sessions SET refresh_started=true,\
             refresh_until=extract(epoch FROM now())::bigint+$3 \
             WHERE key=$1 AND sealed=$2 AND NOT refresh_started RETURNING refresh_until",
        )
        .bind(key)
        .bind(sealed)
        .bind(CLAIM_SECONDS)
        .fetch_optional(&self.db)
        .await
        .map_err(unavailable)
    }
    async fn end_claim(&self, key: &str, claim: i64, lost: bool) -> Result<(), String> {
        insist(|| async {
            sqlx::query(
                "UPDATE auth_sessions SET refresh_started=$2,refresh_until=0 \
                 WHERE key=$1 AND refresh_until=$3",
            )
            .bind(key)
            .bind(lost)
            .bind(claim)
            .execute(&self.db)
            .await
            .map(|_| ())
            .map_err(unavailable)
        })
        .await
    }
    async fn delete_session(&self, key: &str) -> Result<(), String> {
        insist(|| async {
            sqlx::query("DELETE FROM auth_sessions WHERE key=$1")
                .bind(key)
                .execute(&self.db)
                .await
                .map(|_| ())
                .map_err(unavailable)
        })
        .await
    }
    /// If this cannot be saved, the permission is worth nothing and the browser asks for another.
    pub async fn permit_upload(&self, session: &str) -> String {
        let permission = random_secret();
        let key = hash(&permission);
        let now = Utc::now().timestamp();
        let saved = async {
            sqlx::query("DELETE FROM auth_uploads WHERE expires_at<=$1")
                .bind(now)
                .execute(&self.db)
                .await
                .map_err(unavailable)?;
            sqlx::query("INSERT INTO auth_uploads(key,expires_at,sealed) VALUES($1,$2,$3)")
                .bind(&key)
                .bind(now + UPLOAD_SECONDS)
                .bind(self.seal("auth_uploads", &key, &session)?)
                .execute(&self.db)
                .await
                .map_err(unavailable)
        };
        // `unavailable` has already written why.
        let _: Result<_, String> = saved.await;
        permission
    }
    /// The session that may make this one upload. Deleting it is spending it: only one can.
    pub async fn spend_upload(&self, permission: &str) -> Option<String> {
        let key = hash(permission);
        let (expires_at, sealed): (i64, Vec<u8>) =
            sqlx::query_as("DELETE FROM auth_uploads WHERE key=$1 RETURNING expires_at,sealed")
                .bind(&key)
                .fetch_optional(&self.db)
                .await
                .map_err(unavailable)
                .ok()??;
        (expires_at > Utc::now().timestamp())
            .then(|| self.open("auth_uploads", &key, &sealed))
            .flatten()
    }
    pub async fn status(&self, id: Option<&str>) -> Result<Value, String> {
        Ok(match id {
            Some(id) => self
                .get(id)
                .await?
                .map(|t| t.status())
                .unwrap_or(json!({"authenticated":false})),
            None => json!({"authenticated":false}),
        })
    }
    /// Every session of one browser.
    async fn in_group(&self, group: &str) -> Result<Vec<Session>, String> {
        let group = hash(group);
        let rows: Vec<(String, Vec<u8>)> =
            sqlx::query_as("SELECT key,sealed FROM auth_sessions WHERE group_key=$1 ORDER BY key")
                .bind(&group)
                .fetch_all(&self.db)
                .await
                .map_err(unavailable)?;
        Ok(rows
            .iter()
            .filter_map(|(key, sealed)| self.open::<Session>("auth_sessions", key, sealed))
            // The sealed group counts: a changed column must not hand a session to another browser.
            .filter(|session| session.group.as_ref() == Some(&group))
            .collect())
    }
    pub async fn contexts(
        &self,
        group: Option<&str>,
        selected: Option<&str>,
    ) -> Result<Value, String> {
        let Some(group) = group else {
            return Ok(json!({"contexts":[]}));
        };
        let accounts = self.accounts().await?;
        let mut rows: Vec<Value> = self
            .in_group(group)
            .await?
            .iter()
            .filter(|s| s.tokens.valid() && s.issued_by(&accounts))
            .map(|s| {
                let mut row = s.tokens.status();
                row["selected"] = json!(selected.is_some_and(|id| id == s.secret));
                row
            })
            .collect();
        rows.sort_by(|a, b| a["context_id"].as_str().cmp(&b["context_id"].as_str()));
        Ok(json!({"contexts":rows}))
    }
    pub async fn select(&self, group: Option<&str>, context: &str) -> Result<String, String> {
        let saved = match group {
            Some(group) => self.in_group(group).await?,
            None => Vec::new(),
        };
        let secret = saved
            .into_iter()
            .find(|s| s.tokens.context_id == context)
            .map(|s| s.secret)
            .ok_or("Account is not saved in this browser")?;
        self.get(&secret)
            .await?
            .ok_or("Saved account needs a new sign-in")?;
        Ok(secret)
    }
    pub async fn remove(&self, id: &str) -> Result<bool, String> {
        let key = hash(id);
        let patience = Instant::now() + PATIENCE;
        loop {
            let Some(saved) = self.session(&key).await? else {
                return Ok(false);
            };
            // Accounts would get a token that is just being replaced, and the new one would live on.
            if saved.refresh != Refresh::Running {
                let accounts = self.accounts().await?;
                let end = self.clone().end(accounts, key.clone(), saved);
                if self.step(end).await?? {
                    return Ok(true);
                }
            }
            wait(patience).await?;
        }
    }
    /// The claim of a refresh also keeps one out while the token is revoked. `false` if the session
    /// has changed since it was read.
    async fn end(self, accounts: Accounts, key: String, saved: Saved) -> Result<bool, String> {
        let mut claim = None;
        if saved.refresh != Refresh::Lost {
            claim = self.claim_session(&key, &saved.sealed).await?;
            if claim.is_none() {
                return Ok(false);
            }
        }
        if saved.session.issued_by(&accounts)
            && let Err(error) = accounts.revoke(&saved.session.tokens.refresh_token).await
        {
            if let Some(claim) = claim {
                self.end_claim(&key, claim, false).await?;
            }
            return Err(error.into());
        }
        self.delete_session(&key).await?;
        Ok(true)
    }
}
async fn wait(patience: Instant) -> Result<(), String> {
    if Instant::now() > patience {
        return Err("This sign-in is being renewed; try again in a moment".into());
    }
    sleep(PAUSE).await;
    Ok(())
}
/// For results that exist only here until they are saved, such as new tokens: a short trouble of the
/// database must not lose them.
async fn insist<F: Future<Output = Result<(), String>>>(
    save: impl Fn() -> F,
) -> Result<(), String> {
    for pause in [100, 400, 1500, 3000] {
        if save().await.is_ok() {
            return Ok(());
        }
        sleep(Duration::from_millis(pause)).await;
    }
    save().await
}
fn unavailable(error: sqlx::Error) -> String {
    tracing::error!(%error, "sign-ins cannot be read or saved");
    "Sign-ins are not available at the moment; try again".into()
}
fn failure(message: String) -> Error {
    Error {
        code: "login_unavailable".into(),
        message,
    }
}
fn same_accounts(saved: Option<&str>, accounts: &Accounts) -> bool {
    saved.unwrap_or(crate::endpoints::ACCOUNTS_BACKEND) == accounts.base_url
}
fn tokens_of(pair: Value) -> Result<SessionTokens, String> {
    let text = |field: &str| {
        pair[field]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("Silicon Accounts omitted {field}"))
    };
    let expires_at = chrono::DateTime::parse_from_rfc3339(&text("refresh_token_expires_at")?)
        .map_err(|_| "Silicon Accounts returned an invalid session expiry")?
        .timestamp();
    let expires_in = pair["expires_in"]
        .as_i64()
        .filter(|n| *n > 0)
        .ok_or("Silicon Accounts omitted the access-token expiry")?;
    let tokens = SessionTokens {
        access_token: text("access_token")?,
        refresh_token: text("refresh_token")?,
        access_expires_at: (Utc::now().timestamp() + expires_in).min(expires_at),
        expires_at,
        actor: pair["account"].clone(),
        context_id: Uuid::new_v4().to_string(),
    };
    if pair["token_type"] != "Bearer" || !tokens.valid() {
        return Err("Silicon Accounts did not return a valid Carbon or Silicon session".into());
    }
    Ok(tokens)
}
fn random_secret() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}
fn hash(value: &str) -> String {
    hex::encode(Sha256::digest(value.as_bytes()))
}
pub fn valid_login_state(expected: Option<&str>, supplied: Option<&str>) -> bool {
    matches!((expected,supplied),(Some(a),Some(b)) if a.len()==64&&a==b)
}
pub(crate) fn validate_app_id(id: &str) -> Result<(), String> {
    if (2..=40).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        Ok(())
    } else {
        Err("Application ID must be a Silicon Apps handle".into())
    }
}
pub(crate) fn valid_actor_id(kind: &str, id: &str) -> bool {
    let prefix = match kind {
        "carbon" => "c:",
        "silicon" => "si:",
        _ => return false,
    };
    id.starts_with(prefix) && valid_account_id(id)
}
/// `c:alice` and `si:scout`, or `c:alice.acme` for the account that a person has in an organization.
/// Accounts decides which ids exist; this only keeps out what cannot be one. Nothing else in Starter
/// may have a rule of its own for ids.
pub(crate) fn valid_account_id(id: &str) -> bool {
    let part = |text: &str| {
        (1..=50).contains(&text.len())
            && text
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
    };
    id.strip_prefix("c:")
        .or_else(|| id.strip_prefix("si:"))
        .is_some_and(|handle| match handle.split_once('.') {
            Some((handle, organization)) => part(handle) && part(organization),
            None => part(handle),
        })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{db::test_pool, testing::ALICE};
    use axum::{
        Form, Json, Router,
        body::Body,
        extract::{Path, Query, State},
        http::StatusCode,
        routing::{get, post},
    };
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use ed25519_dalek::{Signer, SigningKey};
    use sqlx::postgres::PgPoolOptions;
    use std::{
        collections::{HashMap, HashSet},
        sync::Mutex,
    };

    const KEY: [u8; 32] = [7; 32];

    /// Silicon Accounts for these tests. It accepts every one-use secret once, and an access token
    /// only until its refresh token was used.
    #[derive(Clone)]
    pub(crate) struct Fake {
        url: String,
        says: Arc<Mutex<Says>>,
    }
    #[derive(Default)]
    pub(crate) struct Says {
        /// How often each one-use secret came.
        sent: HashMap<String, usize>,
        /// The names of the access tokens that count.
        active: HashSet<String>,
        /// How often it was asked about an access token.
        asked: usize,
        /// The public id of the account today.
        pub(crate) name: String,
        /// It answers nothing at all.
        pub(crate) down: bool,
        /// It ends every event stream and opens none.
        pub(crate) deaf: bool,
        /// The feed and the text of each event; its number is its place, from 1 on.
        events: Vec<(String, Value)>,
        /// Per feed and receiver: the last event it has confirmed.
        confirmed: HashMap<(String, String), usize>,
        streams: Vec<String>,
        /// Seconds that a new access token works.
        lasts: i64,
        /// Before the answer with new tokens, and before the one about an access token.
        delay: Duration,
        look: Duration,
        /// Answers that come before the usual ones.
        first: Vec<(StatusCode, Value)>,
    }
    impl Fake {
        pub(crate) async fn start() -> Self {
            let says = Arc::new(Mutex::new(Says {
                lasts: 600,
                name: "c:alice".into(),
                ..Default::default()
            }));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let discovery = json!({
                "issuer":ISSUER,"authorization_endpoint":format!("{url}/authorize"),
                "token_endpoint":format!("{url}/v1/oauth/token"),
                "jwks_uri":format!("{url}/.well-known/jwks.json"),
            });
            let x = URL_SAFE_NO_PAD.encode(signer().verifying_key().to_bytes());
            let keys = json!({"keys":[{"kty":"OKP","crv":"Ed25519","alg":"EdDSA","use":"sig","kid":"k1","x":x}]});
            let router = Router::new()
                .route(
                    "/.well-known/openid-configuration",
                    get(|| async { Json(discovery) }),
                )
                .route("/.well-known/jwks.json", get(|| async { Json(keys) }))
                .route("/v1/apps/starter/users/{uuid}", get(user))
                .route("/v1/events/stream", get(stream))
                .route("/v1/events/ack", post(confirm))
                .route("/v1/oauth/token", post(token))
                .route("/v1/oauth/introspect", post(introspect))
                .route("/v1/oauth/revoke", post(revoke))
                .layer(axum::middleware::from_fn_with_state(
                    says.clone(),
                    reachable,
                ))
                .with_state(says.clone());
            tokio::spawn(async move { axum::serve(listener, router).await });
            Self { url, says }
        }
        /// Something happened. Who listens hears it, and who does not hears it later.
        pub(crate) fn tell(&self, feed: &str, event: Value) {
            self.change(|says| says.events.push((feed.into(), event)));
        }
        /// The account signs out everywhere.
        pub(crate) fn sign_out(&self) {
            self.change(|says| says.active.clear());
            self.tell("sign_outs", json!({"account_uuid":ALICE}));
        }
        pub(crate) fn asked(&self) -> usize {
            self.says.lock().unwrap().asked
        }
        pub(crate) fn streams(&self, feed: &str) -> usize {
            let says = self.says.lock().unwrap();
            says.streams.iter().filter(|open| *open == feed).count()
        }
        /// How many account events this receiver has not confirmed.
        pub(crate) fn waiting(&self, receiver: &str) -> usize {
            let says = self.says.lock().unwrap();
            let done = says.confirmed[&("account_events".into(), receiver.into())];
            let feed = says.events.iter().skip(done);
            feed.filter(|(feed, _)| feed == "account_events").count()
        }
        pub(crate) fn change(&self, change: impl FnOnce(&mut Says)) {
            change(&mut self.says.lock().unwrap());
        }
        /// Every secret that came more than once.
        fn repeated(&self) -> Vec<String> {
            let says = self.says.lock().unwrap();
            let twice = says.sent.iter().filter(|(_, count)| **count > 1);
            twice.map(|(secret, _)| secret.clone()).collect()
        }
        fn count(&self, prefix: &str) -> usize {
            let says = self.says.lock().unwrap();
            let sent = says
                .sent
                .iter()
                .filter(|(secret, _)| secret.starts_with(prefix));
            sent.map(|(_, count)| count).sum()
        }
        /// A copy of the server with two connections: holding one while waiting for another would show.
        pub(crate) fn copy(&self, db: &PgPool) -> AuthState {
            let db = PgPoolOptions::new()
                .max_connections(2)
                .acquire_timeout(Duration::from_secs(5))
                .connect_lazy_with((*db.connect_options()).clone());
            let auth = AuthState::new(db, Sealer::new(KEY));
            let _ = auth.accounts.set(Accounts::for_test(&self.url));
            auth
        }
        async fn copies(&self) -> (AuthState, AuthState) {
            let db = test_pool().await;
            (self.copy(&db), self.copy(&db))
        }
    }
    const ISSUER: &str = "https://accounts.example";
    fn signer() -> SigningKey {
        SigningKey::from_bytes(&[7; 32])
    }
    /// An access token as Accounts makes them.
    fn access_token(name: &str) -> String {
        let part = |value: Value| URL_SAFE_NO_PAD.encode(value.to_string());
        let claims = json!({
            "iss":ISSUER,"aud":"starter","sub":ALICE,"mid":format!("starter:{ALICE}"),"fid":"f",
            "jti":name,"exp":Utc::now().timestamp() + 1800,
        });
        let signed = format!(
            "{}.{}",
            part(json!({"alg":"EdDSA","kid":"k1"})),
            part(claims)
        );
        let signature = signer().sign(signed.as_bytes()).to_bytes();
        format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature))
    }
    fn name_of(token: &str) -> String {
        if let Some(name) = token.strip_prefix("sar_") {
            return name.into();
        }
        let claims = token.split('.').nth(1).unwrap();
        let claims = URL_SAFE_NO_PAD.decode(claims).unwrap();
        let claims: Value = serde_json::from_slice(&claims).unwrap();
        claims["jti"].as_str().unwrap().into()
    }
    type Shared = State<Arc<Mutex<Says>>>;
    async fn reachable(
        State(says): Shared,
        request: axum::extract::Request,
        next: axum::middleware::Next,
    ) -> axum::response::Response {
        use axum::response::IntoResponse;
        if says.lock().unwrap().down {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        next.run(request).await
    }
    async fn user(
        State(says): Shared,
        Path(uuid): Path<String>,
    ) -> Result<Json<Value>, StatusCode> {
        if uuid != ALICE {
            return Err(StatusCode::NOT_FOUND);
        }
        let name = says.lock().unwrap().name.clone();
        Ok(Json(json!({
            "uuid":uuid,"membership_id":format!("starter:{uuid}"),"id":name,"kind":"carbon","display_name":"Alice",
        })))
    }
    /// Everything that was not confirmed, `ready`, and then what happens.
    async fn stream(
        State(says): Shared,
        Query(asked): Query<HashMap<String, String>>,
    ) -> Result<Body, StatusCode> {
        struct Open {
            says: Arc<Mutex<Says>>,
            feed: String,
            sent: usize,
            ready: bool,
        }
        impl Drop for Open {
            fn drop(&mut self) {
                let mut says = self.says.lock().unwrap();
                let place = says.streams.iter().position(|open| *open == self.feed);
                says.streams.remove(place.unwrap());
            }
        }
        let feed = asked["feed"].clone();
        let mut first = ": connected\n\n".to_owned();
        let sent = {
            let mut says = says.lock().unwrap();
            if says.deaf {
                return Err(StatusCode::SERVICE_UNAVAILABLE);
            }
            says.streams.push(feed.clone());
            let now = says.events.len();
            let receiver = (feed.clone(), asked["receiver"].clone());
            *says.confirmed.entry(receiver).or_insert_with(|| {
                first += &format!("event: reset\ndata: {{}}\nid: {now}\n\n");
                now
            })
        };
        let open = Open {
            says,
            feed,
            sent,
            ready: false,
        };
        let events =
            futures_util::stream::unfold((open, first), |(mut open, mut text)| async move {
                loop {
                    {
                        let says = open.says.lock().unwrap();
                        if says.deaf || says.down {
                            return None;
                        }
                        for (place, (feed, event)) in says.events.iter().enumerate().skip(open.sent)
                        {
                            if *feed == open.feed {
                                let kind = event["type"].as_str().unwrap_or("signed_out");
                                text +=
                                    &format!("event: {kind}\ndata: {event}\nid: {}\n\n", place + 1);
                            }
                        }
                        open.sent = says.events.len();
                    }
                    if !open.ready {
                        open.ready = true;
                        text += "event: ready\ndata: {}\n\n";
                    }
                    if !text.is_empty() {
                        return Some((Ok::<_, std::io::Error>(text), (open, String::new())));
                    }
                    sleep(Duration::from_millis(20)).await;
                }
            });
        Ok(Body::from_stream(events))
    }
    async fn confirm(State(says): Shared, Json(body): Json<Value>) -> StatusCode {
        let text = |name: &str| body[name].as_str().unwrap().to_owned();
        let id = body["id"].as_u64().unwrap() as usize;
        let receiver = (text("feed"), text("receiver"));
        says.lock().unwrap().confirmed.insert(receiver, id);
        StatusCode::NO_CONTENT
    }
    type Answer = (StatusCode, Json<Value>);
    async fn token(State(says): State<Arc<Mutex<Says>>>, Json(body): Json<Value>) -> Answer {
        let secret = ["code", "slt", "device_code", "refresh_token"]
            .iter()
            .find_map(|name| body[name].as_str())
            .unwrap()
            .to_owned();
        let (delay, first) = {
            let mut says = says.lock().unwrap();
            *says.sent.entry(secret.clone()).or_default() += 1;
            // From here on the old access token is worth nothing, although the answer is still on its way.
            if secret.starts_with("sar_") {
                says.active.remove(&name_of(&secret));
            }
            (says.delay, says.first.pop())
        };
        sleep(delay).await;
        if let Some((status, body)) = first {
            return (status, Json(body));
        }
        let mut says = says.lock().unwrap();
        let name = Uuid::new_v4().simple().to_string();
        says.active.insert(name.clone());
        let end = Utc::now() + chrono::Duration::days(30);
        (
            StatusCode::OK,
            Json(json!({
                "token_type":"Bearer","access_token":access_token(&name),
                "refresh_token":format!("sar_{name}"),"expires_in":says.lasts,
                // A refresh never makes a sign-in longer.
                "refresh_token_expires_at":if secret.starts_with("sar_") {
                    (Utc::now() + chrono::Duration::days(1)).to_rfc3339()
                } else {
                    end.to_rfc3339()
                },
                "account":{"uuid":ALICE,"id":"c:alice","kind":"carbon"},
            })),
        )
    }
    async fn introspect(
        State(says): State<Arc<Mutex<Says>>>,
        Form(body): Form<HashMap<String, String>>,
    ) -> Json<Value> {
        let token = &body["token"];
        let look = {
            let mut says = says.lock().unwrap();
            says.asked += 1;
            says.look
        };
        sleep(look).await;
        let active = says.lock().unwrap().active.contains(&name_of(token));
        Json(
            json!({"active":active,"sub":ALICE,"id":"c:alice","kind":"carbon","aud":"starter",
            "client_id":"starter","token_type":"access_token","exp":9_000_000_000i64}),
        )
    }
    async fn revoke(State(says): State<Arc<Mutex<Says>>>, Json(body): Json<Value>) -> Json<Value> {
        let token = body["token"].as_str().unwrap().to_owned();
        let mut says = says.lock().unwrap();
        says.active.remove(&name_of(&token));
        *says.sent.entry(format!("revoked {token}")).or_default() += 1;
        Json(json!({}))
    }
    pub(crate) fn key() -> String {
        Uuid::new_v4().to_string()
    }
    /// Makes the access token look old, so that the next request renews it.
    async fn age(auth: &AuthState, id: &str) {
        let key = hash(id);
        let mut saved = auth.session(&key).await.unwrap().unwrap();
        saved.session.tokens.access_expires_at = Utc::now().timestamp() - 5;
        sqlx::query("UPDATE auth_sessions SET sealed=$2 WHERE key=$1")
            .bind(&key)
            .bind(auth.seal("auth_sessions", &key, &saved.session).unwrap())
            .execute(&auth.db)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_sign_in_on_one_copy_works_on_the_other() {
        let fake = Fake::start().await;
        let (one, two) = fake.copies().await;
        let group = one.browser_group(None, None).await.unwrap();
        let id = one
            .login("slt_a", Some(&key()), Some(&group))
            .await
            .unwrap();
        let tokens = two.get(&id).await.unwrap().unwrap();
        assert_eq!(tokens.actor_id(), "c:alice");
        let contexts = two.contexts(Some(&group), Some(&id)).await.unwrap();
        assert_eq!(contexts["contexts"][0]["selected"], true);
        assert_eq!(
            two.select(Some(&group), &tokens.context_id).await.unwrap(),
            id
        );
        assert!(
            two.select(Some("another"), &tokens.context_id)
                .await
                .is_err()
        );
        // Reading a second time changes nothing in the database.
        let row = "SELECT xmin::text||ctid::text FROM auth_sessions";
        let before: String = sqlx::query_scalar(row).fetch_one(&one.db).await.unwrap();
        one.get(&id).await.unwrap().unwrap();
        two.get(&id).await.unwrap().unwrap();
        let after: String = sqlx::query_scalar(row).fetch_one(&one.db).await.unwrap();
        assert_eq!(before, after);

        assert!(two.remove(&id).await.unwrap());
        assert_eq!(
            one.status(Some(&id)).await.unwrap(),
            json!({"authenticated":false})
        );
        assert!(!one.remove(&id).await.unwrap());
        assert_eq!(fake.count("revoked"), 1);
    }

    #[tokio::test]
    async fn twenty_requests_at_once_refresh_once() {
        let fake = Fake::start().await;
        let (one, two) = fake.copies().await;
        let id = one.login("slt_a", Some(&key()), None).await.unwrap();
        let context = one.get(&id).await.unwrap().unwrap().context_id;
        age(&one, &id).await;
        fake.change(|says| says.delay = Duration::from_millis(700));
        let requests: Vec<_> = (0..20)
            .map(|n| {
                let (auth, id) = (if n % 2 == 0 { &one } else { &two }.clone(), id.clone());
                tokio::spawn(async move { auth.get(&id).await })
            })
            .collect();
        let mut seen = HashSet::new();
        for request in requests {
            let tokens = request.await.unwrap().unwrap().unwrap();
            assert_eq!(tokens.context_id, context);
            seen.insert(tokens.access_token);
        }
        assert_eq!((seen.len(), fake.count("sar_")), (1, 1));
    }

    #[tokio::test]
    async fn an_answer_about_old_tokens_does_not_end_a_renewed_session() {
        let fake = Fake::start().await;
        let (one, two) = fake.copies().await;
        let id = one.login("slt_a", Some(&key()), None).await.unwrap();
        let old = one.session(&hash(&id)).await.unwrap().unwrap();
        fake.change(|says| {
            says.delay = Duration::from_millis(900);
            says.look = Duration::from_millis(400);
        });
        // One copy asks about the access token. While Accounts looks, the other copy renews it, and
        // so the answer is "not active" although the person is still signed in.
        let asking = tokio::spawn({
            let (two, id) = (two.clone(), id.clone());
            async move { two.get(&id).await }
        });
        sleep(Duration::from_millis(150)).await;
        let accounts = one.accounts().await.unwrap();
        assert!(one.clone().renew(accounts, hash(&id), old).await.unwrap());
        assert!(asking.await.unwrap().unwrap().is_some());
        // But a session that really ended is gone.
        fake.change(|says| says.active.clear());
        assert!(two.get_live(&id).await.unwrap().is_none());
        assert!(one.session(&hash(&id)).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_client_that_hangs_up_does_not_lose_the_new_tokens() {
        let fake = Fake::start().await;
        let (one, two) = fake.copies().await;
        let id = one.login("slt_a", Some(&key()), None).await.unwrap();
        age(&one, &id).await;
        fake.change(|says| says.delay = Duration::from_millis(600));
        let gone = tokio::time::timeout(Duration::from_millis(200), one.get(&id)).await;
        assert!(gone.is_err());
        // The same for a sign-in: the CLI asks again with the same key.
        let cli = key();
        let gone = tokio::time::timeout(
            Duration::from_millis(200),
            one.login("slt_b", Some(&cli), None),
        )
        .await;
        assert!(gone.is_err());
        one.settled().await;
        assert!(two.get(&id).await.unwrap().is_some());
        let again = two.login("slt_b", Some(&cli), None).await.unwrap();
        assert!(two.get(&again).await.unwrap().is_some());
        assert_eq!(fake.repeated(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_one_use_secret_used_on_both_copies_at_once_is_sent_once() {
        let fake = Fake::start().await;
        let (one, two) = fake.copies().await;
        fake.change(|says| says.delay = Duration::from_millis(400));

        let (nonce, group) = one
            .begin_browser_login(None, "carbon", "https://starter.example/".into(), false)
            .await
            .unwrap();
        assert!(two.browser_attempt(&nonce, "another").await.is_err());
        assert_eq!(
            two.browser_attempt(&nonce, &group)
                .await
                .unwrap()
                .identity_kind,
            "carbon"
        );
        let (a, b, stranger) = tokio::join!(
            one.browser_login(Some("sac_a"), &nonce, &group),
            two.browser_login(Some("sac_a"), &nonce, &group),
            two.browser_login(Some("sac_a"), &nonce, "another"),
        );
        assert_eq!(a.unwrap(), b.unwrap());
        assert!(stranger.is_err());
        // The same browser may ask again, with or without the code, but not with another one.
        assert!(one.browser_login(None, &nonce, &group).await.is_ok());
        let error = one
            .browser_login(Some("sac_b"), &nonce, &group)
            .await
            .unwrap_err();
        assert!(error.contains("another code"), "{error}");

        let cli = key();
        let (a, b) = tokio::join!(
            one.login("slt_a", Some(&cli), None),
            two.login("slt_a", Some(&cli), None),
        );
        assert_eq!(a.unwrap(), b.unwrap());
        let error = two.login("slt_a", Some(&key()), None).await.unwrap_err();
        assert!(error.contains("another attempt"), "{error}");
        let error = two.login("slt_c", Some(&cli), None).await.unwrap_err();
        assert!(error.contains("a different token"), "{error}");

        // Two states and one code: the code is sent for one of them only.
        let (x, group_x) = one
            .begin_browser_login(None, "carbon", "/".into(), false)
            .await
            .unwrap();
        let (y, group_y) = two
            .begin_browser_login(None, "carbon", "/".into(), true)
            .await
            .unwrap();
        let (a, b) = tokio::join!(
            one.browser_login(Some("sac_c"), &x, &group_x),
            two.browser_login(Some("sac_c"), &y, &group_y),
        );
        assert!(a.is_ok() != b.is_ok());
        assert_eq!(fake.repeated(), Vec::<String>::new());
        assert_eq!((fake.count("sac_"), fake.count("slt_")), (2, 1));
    }

    #[tokio::test]
    async fn a_device_is_asked_for_until_it_is_approved_and_then_never_again() {
        let fake = Fake::start().await;
        let (one, two) = fake.copies().await;
        let no = |code: &str| (StatusCode::BAD_REQUEST, json!({"error":code}));
        let cli = key();
        for code in ["authorization_pending", "slow_down"] {
            fake.change(|says| says.first.push(no(code)));
            assert_eq!(
                one.device_complete("sad_a", &cli).await.unwrap_err().code,
                code
            );
        }
        // Two at once: one asks, and both hear "not yet".
        fake.change(|says| {
            says.first.push(no("authorization_pending"));
            says.delay = Duration::from_millis(300);
        });
        let (a, b) = tokio::join!(
            one.device_complete("sad_a", &cli),
            two.device_complete("sad_a", &cli),
        );
        assert_eq!(a.unwrap_err().code, "authorization_pending");
        assert_eq!(b.unwrap_err().code, "authorization_pending");
        assert_eq!(fake.count("sad_"), 3);

        let (a, b) = tokio::join!(
            one.device_complete("sad_a", &cli),
            two.device_complete("sad_a", &cli),
        );
        let id = a.unwrap();
        assert_eq!(id, b.unwrap());
        assert_eq!(one.device_complete("sad_a", &cli).await.unwrap(), id);
        assert_eq!(fake.count("sad_"), 4);
        assert_eq!(
            two.device_complete("sad_a", &key()).await.unwrap_err().code,
            "login_unavailable"
        );
        // A final no is not asked again either, and nobody waits for it.
        fake.change(|says| says.first.push(no("access_denied")));
        assert_eq!(
            one.device_complete("sad_b", &cli).await.unwrap_err().code,
            "login_unavailable"
        );
        let cli = key();
        assert_eq!(
            one.device_complete("sad_b", &cli).await.unwrap_err().code,
            "access_denied"
        );
        let asked = Instant::now();
        let error = two.device_complete("sad_b", &cli).await.unwrap_err();
        assert!(error.message.contains("incomplete"), "{error}");
        assert!(asked.elapsed() < Duration::from_secs(2));
        assert_eq!(fake.count("sad_b"), 1);
    }

    #[tokio::test]
    async fn an_unreached_accounts_costs_nothing_but_an_unclear_answer_does() {
        let fake = Fake::start().await;
        let (one, two) = fake.copies().await;
        let id = one.login("slt_a", Some(&key()), None).await.unwrap();
        // Nobody listens there, so nothing was sent.
        let deaf = AuthState {
            accounts: Default::default(),
            ..one.clone()
        };
        let _ = deaf.accounts.set(Accounts::for_test("http://127.0.0.1:1"));
        let accounts = deaf.accounts().await.unwrap();
        let saved = one.session(&hash(&id)).await.unwrap().unwrap();
        assert!(one.clone().renew(accounts, hash(&id), saved).await.is_err());
        assert!(two.get(&id).await.unwrap().is_some());
        // There the person stays signed in, but this session is not for that Accounts.
        assert!(deaf.get(&id).await.unwrap().is_none());
        let cli = key();
        assert!(deaf.login("slt_b", Some(&cli), None).await.is_err());
        let error = deaf.login("slt_b", Some(&cli), None).await.unwrap_err();
        assert!(error.contains("could not be reached"), "{error}");
        assert!(one.login("slt_b", Some(&cli), None).await.is_ok());

        // An error in the middle: the token may be used up. It is never sent a second time.
        age(&one, &id).await;
        fake.change(|says| {
            says.first.push((StatusCode::BAD_GATEWAY, json!({})));
        });
        assert!(one.get(&id).await.is_err());
        assert_eq!(two.get(&id).await.err().unwrap(), LOST);
        assert_eq!(fake.repeated(), Vec::<String>::new());
        // Signing out still works.
        assert!(two.remove(&id).await.unwrap());
        assert!(one.get(&id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn only_a_claim_that_ran_out_is_a_lost_answer() {
        let fake = Fake::start().await;
        let (one, two) = fake.copies().await;
        let id = one.login("slt_a", Some(&key()), None).await.unwrap();
        // Another copy has just begun, and finishes a moment later.
        let saved = one.session(&hash(&id)).await.unwrap().unwrap();
        let claim = one.claim_session(&hash(&id), &saved.sealed).await;
        let claim = claim.unwrap().unwrap();
        let second = two.claim_session(&hash(&id), &saved.sealed).await;
        assert!(second.unwrap().is_none());
        let (waited, _) = tokio::join!(two.get(&id), async {
            sleep(Duration::from_millis(500)).await;
            one.end_claim(&hash(&id), claim, false).await.unwrap();
        });
        assert!(waited.unwrap().is_some());
        // Another copy died after it had sent the token.
        sqlx::query("UPDATE auth_sessions SET refresh_started=true,refresh_until=1")
            .execute(&one.db)
            .await
            .unwrap();
        assert_eq!(two.get(&id).await.err().unwrap(), LOST);
    }

    #[tokio::test]
    async fn signing_out_waits_for_a_running_refresh() {
        let fake = Fake::start().await;
        let (one, two) = fake.copies().await;
        let id = one.login("slt_a", Some(&key()), None).await.unwrap();
        age(&one, &id).await;
        fake.change(|says| says.delay = Duration::from_millis(400));
        let (seen, removed) = tokio::join!(one.get(&id), async {
            sleep(Duration::from_millis(150)).await;
            two.remove(&id).await
        });
        assert!(removed.unwrap());
        // The request itself may still have been answered, or not.
        let _ = seen;
        assert!(one.get(&id).await.unwrap().is_none());
        // The newest token was revoked, so nothing of this sign-in lives on.
        assert!(fake.says.lock().unwrap().active.is_empty());
    }

    #[tokio::test]
    async fn an_upload_permission_works_once_and_not_for_long() {
        let fake = Fake::start().await;
        let (one, two) = fake.copies().await;
        let permission = one.permit_upload("session").await;
        assert_eq!(two.spend_upload("other").await, None);
        let (a, b) = tokio::join!(one.spend_upload(&permission), two.spend_upload(&permission));
        assert_eq!(a.or(b).as_deref(), Some("session"));
        assert_eq!(two.spend_upload(&permission).await, None);

        let permission = one.permit_upload("session").await;
        let both = tokio::join!(one.spend_upload(&permission), two.spend_upload(&permission));
        assert!(both.0.is_some() != both.1.is_some());

        let late = one.permit_upload("session").await;
        sqlx::query("UPDATE auth_uploads SET expires_at=1")
            .execute(&one.db)
            .await
            .unwrap();
        // The next permission clears the old ones away.
        let next = one.permit_upload("session").await;
        assert_eq!(two.spend_upload(&late).await, None);
        let left: i64 = sqlx::query_scalar("SELECT expires_at FROM auth_uploads")
            .fetch_one(&one.db)
            .await
            .unwrap();
        assert!((118..=121).contains(&(left - Utc::now().timestamp())));
        sqlx::query("UPDATE auth_uploads SET expires_at=1")
            .execute(&one.db)
            .await
            .unwrap();
        assert_eq!(two.spend_upload(&next).await, None);
    }

    #[tokio::test]
    async fn expired_sign_ins_go_when_a_new_one_begins() {
        let fake = Fake::start().await;
        let (one, two) = fake.copies().await;
        let begin = || one.begin_browser_login(None, "carbon", "/".into(), false);
        let (nonce, group) = begin().await.unwrap();
        two.login("slt_a", Some(&key()), None).await.unwrap();
        for table in ["auth_states", "auth_logins"] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE {table} SET expires_at=1"
            )))
            .execute(&one.db)
            .await
            .unwrap();
        }
        begin().await.unwrap();
        assert!(two.browser_attempt(&nonce, &group).await.is_err());
        for (table, count) in [("auth_states", 1), ("auth_logins", 0), ("auth_sessions", 1)] {
            let left: i64 =
                sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
                    .fetch_one(&one.db)
                    .await
                    .unwrap();
            assert_eq!(left, count, "{table}");
        }
    }

    #[tokio::test]
    async fn with_another_key_everybody_is_signed_out_and_nothing_breaks() {
        let fake = Fake::start().await;
        let (real, other) = fake.copies().await;
        let practice = AuthState {
            sealer: Sealer::new([9; 32]),
            ..other
        };
        let (nonce, group) = real
            .begin_browser_login(None, "carbon", "/".into(), false)
            .await
            .unwrap();
        let cookie = real
            .login("slt_a", Some(&key()), Some(&group))
            .await
            .unwrap();
        fake.change(|says| says.sent.clear());
        practice.load().await.unwrap();
        assert_eq!(
            practice.status(Some(&cookie)).await.unwrap(),
            json!({"authenticated":false})
        );
        assert!(!practice.remove(&cookie).await.unwrap());
        let contexts = practice.contexts(Some(&group), Some(&cookie)).await;
        assert_eq!(contexts.unwrap(), json!({"contexts":[]}));
        let context = real.get(&cookie).await.unwrap().unwrap().context_id;
        assert!(practice.select(Some(&group), &context).await.is_err());
        assert!(practice.browser_attempt(&nonce, &group).await.is_err());
        let login = practice.browser_login(Some("sac_a"), &nonce, &group);
        assert!(login.await.is_err());
        // Nobody's token was sent anywhere, and the records wait for the right key.
        assert!(fake.says.lock().unwrap().sent.is_empty());
        // A new sign-in works there.
        let id = practice.login("slt_new", Some(&key()), None).await.unwrap();
        assert!(practice.get(&id).await.unwrap().is_some());
        assert!(real.get(&cookie).await.unwrap().is_some());
    }

    #[test]
    fn people_can_sign_in_with_the_account_of_their_organization() {
        for (kind, id, fine) in [
            ("carbon", "c:alice", true),
            ("carbon", "c:dora.acme-c56d03", true),
            ("silicon", "si:scout_2.acme", true),
            ("carbon", "si:scout.acme", false),
            ("silicon", "c:dora.acme", false),
            ("other", "c:dora", false),
            ("carbon", "c:", false),
            ("carbon", "c:.acme", false),
            ("carbon", "c:dora.", false),
            ("carbon", "c:dora.acme.more", false),
            ("carbon", "c:Dora.acme", false),
            ("carbon", "c:dora acme", false),
            ("carbon", "dora.acme", false),
        ] {
            assert_eq!(valid_actor_id(kind, id), fine, "{kind} {id}");
            let pair = json!({
                "token_type":"Bearer","access_token":"sat_a","refresh_token":"sar_a","expires_in":600,
                "refresh_token_expires_at":(Utc::now() + chrono::Duration::days(1)).to_rfc3339(),
                "account":{"uuid":ALICE,"id":id,"kind":kind},
            });
            assert_eq!(tokens_of(pair).is_ok(), fine, "{kind} {id}");
        }
    }

    #[test]
    fn sign_ins_saved_before_the_address_change_are_still_ours() {
        let old: Session = serde_json::from_value(json!({
            "secret":"s","group":null,
            "tokens":{"access_token":"a","refresh_token":"sar_r","access_expires_at":1,"expires_at":2,"actor":{},"context_id":"c"}
        }))
        .unwrap();
        for (backend, ours) in [
            ("https://backend.accounts.teamofsilicons.com", true),
            ("https://backend.accounts.example", false),
        ] {
            let accounts = Accounts::for_test(backend);
            assert_eq!(old.issued_by(&accounts), ours, "{backend}");
        }
    }
}
