//! Silicon Accounts' documented OAuth and User verification endpoints.
use reqwest::Client;
use serde_json::{Value, json};
use silicon_accounts_client::{AccountsClient, AppClient, TokenChecker};
use std::time::Duration;

#[derive(Clone)]
pub struct Accounts {
    http: Client,
    pub app_id: String,
    /// Names the Accounts that issued a sign-in; its tokens go to no other.
    pub base_url: String,
    secret: String,
    /// The same Accounts through its own library, for what listens to it.
    pub client: AccountsClient,
    checker: TokenChecker,
}
#[derive(Debug)]
pub struct Error {
    pub code: String,
    pub message: String,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}
impl From<Error> for String {
    fn from(value: Error) -> Self {
        value.message
    }
}
impl Accounts {
    pub async fn from_env() -> Result<Self, String> {
        let base_url = crate::endpoints::accounts_backend()?;
        let app_id = crate::app_id();
        crate::auth::validate_app_id(&app_id)?;
        let secret = std::env::var("STARTER_ACCOUNTS_APP_SECRET")
            .map_err(|_| "STARTER_ACCOUNTS_APP_SECRET is not configured")?;
        if secret.is_empty() {
            return Err("STARTER_ACCOUNTS_APP_SECRET is empty".into());
        }
        Self::new(base_url, app_id, secret)
    }
    fn new(base_url: String, app_id: String, secret: String) -> Result<Self, String> {
        let agent = concat!("silicon-starter/", env!("CARGO_PKG_VERSION"));
        let client = AccountsClient::builder()
            .base_url(&base_url)
            .user_agent(agent)
            .timeout(Duration::from_secs(10))
            .max_retries(1)
            .build()
            .map_err(|error| error.message())?;
        Ok(Self {
            http: Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(35))
                .user_agent(agent)
                .build()
                .map_err(|_| "Cannot initialize Silicon Accounts")?,
            checker: TokenChecker::new(client.clone(), &app_id, &secret),
            client,
            app_id,
            base_url,
            secret,
        })
    }
    #[cfg(test)]
    pub fn for_test(base_url: &str) -> Self {
        Self::new(base_url.into(), "starter".into(), "test".into()).unwrap()
    }
    pub fn secret(&self) -> &str {
        &self.secret
    }
    pub fn app(&self) -> AppClient<'_> {
        self.client.as_app(&self.app_id, &self.secret)
    }
    /// The page where people sign in. Accounts names it, so whoever runs their own
    /// Accounts only sets its backend address.
    pub async fn sign_in_page(&self) -> Result<url::Url, String> {
        let unavailable = "Silicon Accounts did not name its sign-in page";
        let configuration: Value = self
            .http
            .get(format!(
                "{}/.well-known/openid-configuration",
                self.base_url
            ))
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|_| "Silicon Accounts could not be reached")?
            .error_for_status()
            .map_err(|_| unavailable)?
            .json()
            .await
            .map_err(|_| unavailable)?;
        let page = configuration["authorization_endpoint"]
            .as_str()
            .ok_or(unavailable)?;
        crate::endpoints::validate_url(page)?;
        url::Url::parse(page).map_err(|_| unavailable.into())
    }
    async fn post(&self, path: &str, body: &Value, key: Option<&str>) -> Result<Value, Error> {
        let mut request = self
            .http
            .post(format!("{}{path}", self.base_url))
            .basic_auth(&self.app_id, Some(&self.secret))
            .json(body);
        if let Some(key) = key {
            request = request.header("idempotency-key", key);
        }
        let response = request.send().await.map_err(|e| Error {
            code: if e.is_connect() {
                "accounts_connection_failed"
            } else {
                "accounts_unavailable"
            }
            .into(),
            message: "Silicon Accounts could not be reached".into(),
        })?;
        let status = response.status();
        let value: Value = response.json().await.map_err(|_| Error {
            code: "accounts_unavailable".into(),
            message: "Silicon Accounts returned an unreadable response".into(),
        })?;
        if !status.is_success() {
            return Err(Error {
                code: value["error"]
                    .as_str()
                    .or_else(|| value["error"]["code"].as_str())
                    .unwrap_or("accounts_unavailable")
                    .into(),
                message: value["error_description"]
                    .as_str()
                    .or_else(|| value["error"]["message"].as_str())
                    .unwrap_or("Silicon Accounts could not complete this request")
                    .into(),
            });
        }
        Ok(value)
    }
    pub async fn exchange_slt(&self, slt: &str) -> Result<Value, Error> {
        self.post(
            "/v1/oauth/token",
            &json!({"grant_type":"urn:silicon:params:oauth:grant-type:slt","slt":slt}),
            None,
        )
        .await
    }
    pub async fn exchange_code(
        &self,
        code: &str,
        redirect_uri: &str,
        verifier: &str,
    ) -> Result<Value, Error> {
        self.post("/v1/oauth/token", &json!({"grant_type":"authorization_code","code":code,"redirect_uri":redirect_uri,"code_verifier":verifier}), None).await
    }
    pub async fn device_start(&self) -> Result<Value, Error> {
        self.post(
            "/v1/device/authorize",
            &json!({"client_id":self.app_id,"client_label":"Silicon Starter CLI"}),
            None,
        )
        .await
    }
    pub async fn device_complete(&self, code: &str) -> Result<Value, Error> {
        self.post("/v1/oauth/token", &json!({"grant_type":"urn:ietf:params:oauth:grant-type:device_code","device_code":code}), None).await
    }
    pub async fn refresh(&self, token: &str) -> Result<Value, Error> {
        self.post(
            "/v1/oauth/token",
            &json!({"grant_type":"refresh_token","refresh_token":token}),
            None,
        )
        .await
    }
    /// Whether an access token still counts. The answer is remembered until Accounts says that the
    /// sign-in ended; `live` asks in any case. An error never means that the token is bad.
    pub async fn look(&self, token: &str, live: bool) -> Result<Value, Error> {
        let mut seen = if live {
            self.checker.check_live(token).await
        } else {
            self.checker.check(token).await
        };
        // "No" ends a saved sign-in for good. The checker also says it when it only cannot verify the
        // token here, for example with a wrong clock, so Accounts has the last word.
        if seen.as_ref().is_ok_and(|seen| !seen.active) {
            seen = self.app().introspect(token).await;
        }
        let unavailable = |message| Error {
            code: "accounts_unavailable".into(),
            message,
        };
        let seen = seen.map_err(|error| unavailable(error.message()))?;
        serde_json::to_value(seen).map_err(|error| unavailable(error.to_string()))
    }
    pub async fn revoke(&self, token: &str) -> Result<(), Error> {
        self.post("/v1/oauth/revoke", &json!({"token":token}), None)
            .await
            .map(|_| ())
    }
    pub async fn user_proof(&self, subject: &str, scope: &str) -> Result<Value, Error> {
        self.post("/v1/proofs/user-verification", &json!({"subject_token":subject,"receiving_app":"briefcase","scopes":[scope],"access_ttl_seconds":120}), Some(&uuid::Uuid::new_v4().to_string())).await
    }
}
