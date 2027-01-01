//! First-party account sessions shared by the terminal, Desktop and Cloud CLI.
//! No project configuration or remote runtime is allowed to choose the issuer.
pub mod billing;
pub mod cloud;
pub mod credentials;
pub mod loopback;
pub mod pkce;
pub mod renewals;
pub mod routers;
pub mod websocket;

use chrono::{DateTime, Utc};
pub use credentials::Credentials;
use haarness_protocol::brand;
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use url::{Host, Url};

pub const SCOPE: &str = "account workspaces billing keys offline_access";
pub const CLIENT_ID: &str = "haarness-cli";
/// Production Pengby Cloud. `https://haarness.ai` is the same service under its
/// former name, and every comparison here takes the two for one.
pub const PRODUCTION_API_URL: &str = brand::CLOUD_URL;
/// How files name the production service, whichever of its addresses is in use:
/// as they always have. A sign-in saved before the rename goes on working, and
/// an earlier version that shares these files still finds its own.
const PRODUCTION_SERVICE: &str = "https://haarness.ai/";
/// The generation of the last completed sign-in (`login-generation` is the
/// one under way, which a newer sign-in or a sign-out replaces).
const SIGNED_IN_GENERATION: &str = "signed-in-generation";
/// The local Cloud stack that `haarness-cloud/scripts/dev-up.sh` starts. Building with
/// `PENGBY_CLOUD_DEV_API_URL` (and `PENGBY_CLOUD_DEV_WEB_ORIGIN` for a separate web dev
/// server) bakes in another local stack.
pub const LOCAL_API_URL: &str = match option_env!("HAARNESS_CLOUD_DEV_API_URL") {
    Some(url) => url,
    None => "http://127.0.0.1:18080",
};
const LOCAL_WEB_ORIGIN: Option<&str> = option_env!("HAARNESS_CLOUD_DEV_WEB_ORIGIN");
/// Where a build signs in unless `PENGBY_CLOUD_API_URL` says otherwise. Development builds
/// use the local stack, so trying a change never touches production accounts or billing;
/// release builds use production.
pub const DEFAULT_API_URL: &str = if cfg!(debug_assertions) {
    LOCAL_API_URL
} else {
    PRODUCTION_API_URL
};
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Sign in to Pengby to continue. Run `pengby login`.")]
    NotLoggedIn,
    #[error("{0}")]
    Config(String),
    #[error("{0}")]
    Other(String),
    #[error("{message}")]
    Api { status: u16, message: String },
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Json(#[from] serde_json::Error),
    #[error("Could not reach Pengby Cloud. Check your connection and retry: {0}")]
    Http(#[from] reqwest::Error),
}

impl Error {
    /// Whether trying again later may succeed: Cloud or the network on the
    /// way was unreachable or overloaded (408, 429, 5xx), or something other
    /// than Cloud answered (a proxy's or captive portal's page, which is not
    /// Cloud's JSON). A refused sign-in, a rejected key, a request Cloud
    /// turned down and local file problems are not.
    #[must_use]
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Http(_) | Self::Json(_) => true,
            Self::Api { status, .. } => matches!(*status, 408 | 429 | 500..),
            Self::NotLoggedIn | Self::Config(_) | Self::Other(_) | Self::Io(_) => false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub api_url: Url,
    pub config_dir: PathBuf,
    pub client_id: String,
    api_key: Option<ConfiguredApiKey>,
}
#[derive(Clone)]
struct ConfiguredApiKey(String);
impl std::fmt::Debug for ConfiguredApiKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted API key]")
    }
}
impl Config {
    pub fn from_env() -> Result<Self> {
        let api_url = safe_url(
            &haarness_protocol::brand::env("PENGBY_CLOUD_API_URL")
                .unwrap_or_else(|_| DEFAULT_API_URL.into()),
        )?;
        let dir = haarness_protocol::brand::env_os("PENGBY_CLOUD_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| {
                haarness_protocol::brand::env_os("PENGBY_DATA_DIR")
                    .map(|p| PathBuf::from(p).join("config/account"))
            })
            .unwrap_or_else(|| {
                let home = haarness_protocol::brand::env_os("PENGBY_HOME")
                    .map(PathBuf::from)
                    .filter(|home| home.is_absolute());
                default_config_dir(&api_url, home.as_deref())
            });
        let mut config = Self::new(
            api_url.as_str(),
            dir,
            &haarness_protocol::brand::env("PENGBY_CLOUD_CLIENT_ID")
                .unwrap_or_else(|_| CLIENT_ID.into()),
        )?;
        if let Ok(key) = haarness_protocol::brand::env("PENGBY_API_KEY") {
            config = config.with_api_key(key)?;
        }
        Ok(config)
    }
    pub fn new(api: &str, config_dir: PathBuf, client_id: &str) -> Result<Self> {
        let api_url = safe_url(api)?;
        Ok(Self {
            api_url,
            config_dir,
            client_id: client_id.into(),
            api_key: None,
        })
    }
    pub fn path(&self) -> PathBuf {
        self.config_dir.join("credentials.json")
    }
    pub fn signed_in(&self) -> bool {
        self.api_key.is_some() || self.path().is_file()
    }
    /// Explicit environment/API credentials never replace a stored browser login.
    pub fn with_api_key(mut self, key: String) -> Result<Self> {
        if !(key.starts_with("hck_") || key.starts_with("hcr_"))
            || key.bytes().any(|b| b.is_ascii_whitespace())
        {
            return Err(Error::Config(
                "PENGBY_API_KEY must be a Pengby API key".into(),
            ));
        }
        self.api_key = Some(ConfiguredApiKey(key));
        Ok(self)
    }
    pub fn api_key(&self) -> Option<&str> {
        self.api_key.as_ref().map(|key| key.0.as_str())
    }
    /// The official Pengby Cloud, where a person's new account starts with
    /// free credits. Another Cloud service may give none.
    pub fn official(&self) -> bool {
        brand::is_production_cloud(&self.api_url)
    }
    /// The name of the configured Cloud service in the files that belong to
    /// one: its address, or for production the one those files have always had.
    pub fn service(&self) -> &str {
        if self.official() {
            PRODUCTION_SERVICE
        } else {
            self.api_url.as_str()
        }
    }
    /// Whether a file that names the Cloud service `saved` is of the
    /// configured one. Production is one service at both its addresses.
    pub fn serves(&self, saved: Option<&str>) -> bool {
        saved.is_some_and(|saved| {
            saved == self.api_url.as_str()
                || safe_url(saved).is_ok_and(|saved| brand::same_cloud(&saved, &self.api_url))
        })
    }
    /// Names the current sign-in without revealing anything about it: it
    /// changes when a sign-in completes (perhaps as someone else) or another
    /// API key is set, never when the tokens are renewed or a sign-in is
    /// opened and abandoned. `salt` (the install's id) makes the name differ
    /// from one computer to the next, so it never tells which key was used.
    /// `None` signed out.
    pub fn sign_in_id(&self, salt: &str) -> Option<String> {
        use sha2::{Digest as _, Sha256};
        if !self.signed_in() {
            return None;
        }
        let which = match self.api_key() {
            Some(key) => format!("key {key}"),
            None => format!(
                "login {}",
                fs::read_to_string(self.config_dir.join(SIGNED_IN_GENERATION)).unwrap_or_default()
            ),
        };
        let digest = Sha256::digest(format!("{salt}\n{}\n{which}", self.service()));
        Some(
            digest[..8]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        )
    }
    pub fn selected_account(&self) -> Option<String> {
        if self.api_key.is_some() {
            return None;
        }
        fs::read_to_string(self.config_dir.join("account.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .filter(|v| self.serves(v["apiUrl"].as_str()))
            .and_then(|v| v["accountId"].as_str().map(str::to_owned))
    }
    pub async fn lock(&self) -> Result<fs::File> {
        credential_lock(&self.path()).await
    }
    /// A page Cloud hands out for the browser to pay or manage a plan on:
    /// Stripe's Checkout or customer portal, or one at the Cloud service's own
    /// address. Stripe's other hosts show pages anybody can make, such as
    /// payment links. Unlike [`safe_url`] it keeps the query and the fragment,
    /// which Stripe Checkout cannot open its session without. Plain HTTP is
    /// for a local stack only.
    pub fn payment_page(&self, value: &str) -> Result<Url> {
        let loopback = |host: &str| matches!(host, "localhost" | "127.0.0.1" | "[::1]");
        let trusted = |url: &Url| {
            let (Some(host), Some(cloud)) = (url.host_str(), self.api_url.host_str()) else {
                return false;
            };
            let stripe = matches!(host, "checkout.stripe.com" | "billing.stripe.com");
            // Only a domain has hosts of its own under it; an IP address is one.
            let under = matches!(self.api_url.host(), Some(Host::Domain(_)))
                && host
                    .strip_suffix(cloud)
                    .is_some_and(|rest| rest.ends_with('.'));
            url.username().is_empty()
                && url.password().is_none()
                && match url.scheme() {
                    "https" => stripe || host == cloud || under,
                    "http" => loopback(host) && loopback(cloud),
                    _ => false,
                }
        };
        Url::parse(value).ok().filter(trusted).ok_or_else(|| {
            Error::Other("Pengby Cloud returned a payment page this app does not trust.".into())
        })
    }
    /// Where the Cloud web app lives. Production and the local stack serve it
    /// from the API origin; a separate web dev server is named in the
    /// environment, or baked into a development build next to its API.
    pub fn web_origin(&self) -> Result<Url> {
        if let Ok(url) = haarness_protocol::brand::env("PENGBY_CLOUD_WEB_ORIGIN") {
            return safe_url(&url);
        }
        match LOCAL_WEB_ORIGIN {
            Some(origin) if self.api_url == safe_url(LOCAL_API_URL)? => safe_url(origin),
            _ => Ok(self.api_url.clone()),
        }
    }
}

/// `~/.config/pengby-cloud` for production (the `haarness-cloud` an earlier
/// install signed in to stays in use), or `config/account` inside a
/// `PENGBY_HOME` install, which shares nothing with the user's own. Any
/// other Cloud service keeps its sign-in in a folder of its own, so signing
/// in to a local stack never signs a production install out, and switching
/// back needs no new sign-in.
fn default_config_dir(api_url: &Url, haarness_home: Option<&Path>) -> PathBuf {
    let base = match haarness_home {
        Some(home) => home.join("config").join("account"),
        None => brand::kept_folder(
            &std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| user_home().join(".config")),
            "pengby-cloud",
            "haarness-cloud",
        ),
    };
    if brand::is_production_cloud(api_url) {
        return base;
    }
    base.join("services").join(service_folder(api_url))
}
/// The user's home folder. Windows sets USERPROFILE, not HOME; with neither,
/// an empty path would put sign-in files inside whatever folder the process
/// started in (Desktop starts the CLI in the project).
fn user_home() -> PathBuf {
    haarness_protocol::home_dir()
        .or_else(|| directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf()))
        .unwrap_or_else(std::env::temp_dir)
}
/// `127.0.0.1-18080`, `staging.haarness.ai`: the host and any explicit port,
/// reduced to characters every file system accepts.
fn service_folder(api_url: &Url) -> String {
    let host = api_url
        .host_str()
        .unwrap_or("cloud")
        .trim_matches(['[', ']']);
    let name = match api_url.port() {
        Some(port) => format!("{host}-{port}"),
        None => host.to_owned(),
    };
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Cloud's JSON, or the message it refused the request with.
fn answer(status: StatusCode, bytes: &[u8]) -> Result<Value> {
    let value: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(bytes)?
    };
    if status.is_success() {
        return Ok(value);
    }
    Err(Error::Api {
        status: status.as_u16(),
        message: value
            .pointer("/error/message")
            .and_then(Value::as_str)
            .or_else(|| value.get("message").and_then(Value::as_str))
            .unwrap_or("Cloud request failed. Retry.")
            .into(),
    })
}

/// Only explicit local development uses HTTP. Never follow token-bearing redirects.
pub fn safe_url(value: &str) -> Result<Url> {
    let mut url = Url::parse(value).map_err(|_| Error::Config("Invalid Cloud URL".into()))?;
    if url.username() != ""
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !(url.scheme() == "https"
            || (url.scheme() == "http"
                && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))))
    {
        return Err(Error::Config(
            "Cloud requires HTTPS or a local development address".into(),
        ));
    }
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    Ok(url)
}

/// The descriptor stays alive through load, remote rotation and atomic save.
/// `spawn_blocking` prevents a contended OS lock from blocking the async executor.
pub async fn credential_lock(path: &Path) -> Result<fs::File> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let dir = path
            .parent()
            .ok_or_else(|| Error::Config("Missing credential directory".into()))?;
        if !dir.exists() {
            fs::create_dir_all(dir)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
            }
        }
        let mut options = fs::OpenOptions::new();
        options.create(true).read(true).write(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(path.with_extension("lock"))?;
        fs2::FileExt::lock_exclusive(&file)?;
        Ok(file)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

#[derive(Clone)]
pub struct Client {
    pub config: Config,
    http: reqwest::Client,
}
#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    expires_in: i64,
    refresh_token: Option<String>,
}
impl Client {
    pub fn new(config: Config) -> Result<Self> {
        Ok(Self {
            config,
            http: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(30))
                .user_agent("haarness-account/0.1")
                .build()?,
        })
    }
    fn endpoint(&self, path: &str) -> Result<Url> {
        self.config
            .api_url
            .join(path.trim_start_matches('/'))
            .map_err(|e| Error::Config(e.to_string()))
    }
    fn validate(&self, c: &Credentials) -> Result<()> {
        if !self.config.serves(Some(&c.api_url)) {
            return Err(Error::Config(
                "Saved account belongs to another Cloud service. Sign in again.".into(),
            ));
        }
        Ok(())
    }
    async fn token(&self, form: &[(&str, &str)]) -> Result<Tokens> {
        let response = self
            .http
            .post(self.endpoint("oauth/token")?)
            .form(form)
            .send()
            .await?;
        let status = response.status();
        // While Cloud restarts or is overloaded a load balancer or proxy may
        // answer with its own page: keep the status, so a passing outage is
        // not taken for a refused sign-in.
        let unavailable = || Error::Api {
            status: status.as_u16(),
            message: format!(
                "Pengby Cloud could not renew the sign-in right now (HTTP {}). Retry shortly.",
                status.as_u16()
            ),
        };
        let bytes = response.bytes().await?;
        let value: Value = match serde_json::from_slice(&bytes) {
            Ok(value) => value,
            Err(_) if !status.is_success() => return Err(unavailable()),
            Err(error) => return Err(error.into()),
        };
        if !status.is_success() {
            if value["error"] == "invalid_grant" {
                return Err(Error::NotLoggedIn);
            }
            if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS {
                return Err(unavailable());
            }
            return Err(Error::Other(
                value["error"].as_str().unwrap_or("Sign-in failed").into(),
            ));
        }
        Ok(serde_json::from_value(value)?)
    }
    fn pair(&self, t: Tokens) -> Result<Credentials> {
        Ok(Credentials {
            api_url: self.config.service().to_owned(),
            access_token: t.access_token,
            access_expires_at: Utc::now() + chrono::Duration::seconds(t.expires_in),
            refresh_token: t
                .refresh_token
                .ok_or_else(|| Error::Other("Missing refresh token".into()))?,
        })
    }
    pub async fn bearer(&self, rejected: Option<&str>) -> Result<String> {
        Ok(self
            .bearer_until(rejected, chrono::Duration::seconds(30))
            .await?
            .0)
    }

    /// The access token with its expiry, renewed first unless it stays valid
    /// for `headroom` more (or when `rejected` names it). For a client that
    /// keeps a token a while, such as Desktop holding relayed connections
    /// open. An API key has no expiry.
    pub async fn bearer_until(
        &self,
        rejected: Option<&str>,
        headroom: chrono::Duration,
    ) -> Result<(String, Option<DateTime<Utc>>)> {
        if let Some(key) = self.config.api_key() {
            return if rejected.is_some() {
                Err(Error::Api {
                    status: 401,
                    message: "API key invalid, expired or revoked. Update PENGBY_API_KEY.".into(),
                })
            } else {
                Ok((key.into(), None))
            };
        }
        // Cloud spends a refresh token the moment it answers, and revokes the
        // whole sign-in when a spent one comes back. A caller that gives up
        // mid-refresh (a Stop, a timeout) must not drop the new pair before it
        // is saved, so the renewal runs on its own task (see [`renewals`]):
        // the caller returns at once, and the task still saves what Cloud
        // sent. Its requests time out after 30 s, which bounds it.
        let client = self.clone();
        let rejected = rejected.map(str::to_owned);
        renewals::spawn(async move { client.current_bearer(rejected.as_deref(), headroom).await })
            .await
            .map_err(|_| {
                Error::Other("Renewing the Pengby Cloud sign-in stopped unexpectedly".into())
            })?
    }

    /// [`Self::bearer_until`]'s work under the credential lock: the saved
    /// access token, renewed first when it expires within `headroom` or
    /// `rejected` names it. A renewal asked for early that Cloud cannot
    /// answer (an outage, the network) leaves the saved token in use while
    /// it lasts; a revoked sign-in still signs out.
    async fn current_bearer(
        &self,
        rejected: Option<&str>,
        headroom: chrono::Duration,
    ) -> Result<(String, Option<DateTime<Utc>>)> {
        let _lock = self.config.lock().await?;
        let mut c = credentials::load(&self.config.path())?.ok_or(Error::NotLoggedIn)?;
        self.validate(&c)?;
        let refused = rejected == Some(c.access_token.as_str());
        if c.access_expired(Utc::now(), headroom) || refused {
            let result = self
                .token(&[
                    ("grant_type", "refresh_token"),
                    ("client_id", &self.config.client_id),
                    ("refresh_token", &c.refresh_token),
                ])
                .await;
            match result {
                Ok(t) => {
                    c = self.pair(t)?;
                    credentials::save(&self.config.path(), &c)?;
                }
                Err(Error::NotLoggedIn) => {
                    credentials::delete(&self.config.path())?;
                    return Err(Error::NotLoggedIn);
                }
                // Cloud still takes a token it has not refused until it
                // expires, so the caller gets the rest of its life.
                Err(e)
                    if e.is_transient()
                        && !refused
                        && !c.access_expired(Utc::now(), chrono::Duration::zero()) => {}
                Err(e) => return Err(e),
            }
        }
        Ok((c.access_token, Some(c.access_expires_at)))
    }
    pub async fn request(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        let url = self.endpoint(path)?;
        let id = uuid::Uuid::now_v7().to_string();
        let mut bearer = self.bearer(None).await?;
        for attempt in 0..2 {
            let mut req = self
                .http
                .request(method.clone(), url.clone())
                .bearer_auth(&bearer);
            if let Some(body) = &body {
                req = req.json(body).header("Idempotency-Key", &id);
            }
            let response = req.send().await?;
            if response.status() == StatusCode::UNAUTHORIZED && attempt == 0 {
                bearer = self.bearer(Some(&bearer)).await?;
                continue;
            }
            let status = response.status();
            let bytes = response.bytes().await?;
            if status == StatusCode::UNAUTHORIZED {
                return Err(Error::NotLoggedIn);
            }
            return answer(status, &bytes);
        }
        Err(Error::NotLoggedIn)
    }
    /// Reads what Cloud shows to anybody, such as the plans on sale: no
    /// sign-in is needed, and none is sent.
    pub async fn public(&self, path: &str) -> Result<Value> {
        let response = self.http.get(self.endpoint(path)?).send().await?;
        let status = response.status();
        answer(status, &response.bytes().await?)
    }
    /// Signed in or not, it names the Cloud service (`apiUrl`) and whether it
    /// is the official one (`officialCloud`, `Config::official`).
    pub async fn status(&self) -> Result<Value> {
        let signed_out = || json!({"loggedIn":false,"apiUrl":self.config.api_url,"officialCloud":self.config.official()});
        if !self.config.signed_in() {
            return Ok(signed_out());
        }
        if self.config.api_key().is_some() {
            let context = self.request(Method::GET, "api/v1/key", None).await?;
            let key = &context["key"];
            return Ok(
                json!({"loggedIn":true,"authKind":"api_key","apiUrl":self.config.api_url,"officialCloud":self.config.official(),
                "user":{"id":key["id"],"displayName":key["label"],"email":""},
                "accounts":[{"id":key["accountId"],"name":context["accountName"],"role":"api_key"}],
                "defaultAccountId":key["accountId"],"selectedAccountId":key["accountId"],"scopes":key["scopes"],"selectedRouterId":self.config.selected_router()?}),
            );
        }
        match self.request(Method::GET, "api/v1/me", None).await {
            Ok(mut me) => {
                me["loggedIn"] = json!(true);
                me["apiUrl"] = json!(self.config.api_url);
                me["officialCloud"] = json!(self.config.official());
                me["selectedRouterId"] = json!(self.config.selected_router()?);
                me["selectedAccountId"] =
                    json!(self.config.selected_account().unwrap_or_else(|| {
                        me["defaultAccountId"].as_str().unwrap_or_default().into()
                    }));
                Ok(me)
            }
            Err(Error::NotLoggedIn) => Ok(signed_out()),
            Err(e) => Err(e),
        }
    }
    pub async fn select_account(&self, id: &str) -> Result<()> {
        if self.config.api_key().is_some() {
            return if self.status().await?["selectedAccountId"] == id {
                Ok(())
            } else {
                Err(Error::Other(
                    "API keys are bound to one account. Use a key for the other account.".into(),
                ))
            };
        }
        let me = self.request(Method::GET, "api/v1/me", None).await?;
        if !me["accounts"]
            .as_array()
            .is_some_and(|a| a.iter().any(|a| a["id"] == id))
        {
            return Err(Error::Other("Account unavailable".into()));
        }
        let _lock = self.config.lock().await?;
        fs::write(
            self.config.config_dir.join("account.json"),
            serde_json::to_vec(&json!({"apiUrl":self.config.service(),"accountId":id}))?,
        )?;
        Ok(())
    }
    pub async fn logout(&self) -> Result<()> {
        if self.config.api_key().is_some() {
            return Err(Error::Other("Unset PENGBY_API_KEY to stop using this key. Revoke it in Cloud to disable all uses.".into()));
        }
        let _lock = self.config.lock().await?;
        let _ = fs::remove_file(self.config.config_dir.join("login-generation"));
        let _ = fs::remove_file(self.config.config_dir.join(SIGNED_IN_GENERATION));
        let stored = credentials::load(&self.config.path())?;
        credentials::delete(&self.config.path())?;
        let _ = fs::remove_file(self.config.config_dir.join("account.json"));
        if let Some(c) = stored {
            self.validate(&c)?;
            let result = self
                .http
                .post(self.endpoint("oauth/revoke")?)
                .form(&[("token", c.refresh_token)])
                .send()
                .await;
            if !matches!(result, Ok(ref r) if r.status().is_success()) {
                return Err(Error::Other("Signed out on this device. Cloud was unreachable; revoke this session from your account’s Security page when online.".into()));
            }
        }
        Ok(())
    }
    pub async fn begin_login(&self, device: bool) -> Result<Login> {
        // Snapshot under the same lock: a logout or another completed login wins over a late callback.
        let _lock = self.config.lock().await?;
        let generation = pkce::random_urlsafe(16);
        fs::write(self.config.config_dir.join("login-generation"), &generation)?;
        let device_label = device_label(
            haarness_protocol::brand::env(LOGIN_APP_ENV).is_ok_and(|app| app == "desktop"),
            &computer_name(),
        );
        if device {
            let response = self
                .http
                .post(self.endpoint("oauth/device_authorization")?)
                .form(&[
                    ("client_id", self.config.client_id.as_str()),
                    ("scope", SCOPE),
                ])
                .send()
                .await?
                .error_for_status()?;
            let value: Device = response.json().await?;
            // The link is printed and opened in a browser: one that is not
            // http or https (a local file, an app's own scheme) stops here,
            // and the parsed address is used, so no control character in it
            // or in the code reaches a terminal.
            let url = Url::parse(&value.verification_uri_complete)
                .ok()
                .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
                .ok_or_else(|| {
                    Error::Other(
                        "The sign-in server sent a link that is not http or https, so sign-in stopped."
                            .into(),
                    )
                })?;
            if value.user_code.contains(char::is_control) {
                return Err(Error::Other(
                    "The sign-in server sent a code with control characters, so sign-in stopped."
                        .into(),
                ));
            }
            return Ok(Login {
                url: url.to_string(),
                code: Some(value.user_code.clone()),
                generation,
                device_label,
                flow: Flow::Device(value),
                client: self.clone(),
            });
        }
        let callback = loopback::Loopback::bind().await?;
        let redirect = callback.redirect_uri();
        let pkce = pkce::Pkce::generate();
        let state = pkce::random_urlsafe(32);
        let mut url = self.endpoint("oauth/authorize")?;
        url.query_pairs_mut().extend_pairs([
            ("response_type", "code"),
            ("client_id", self.config.client_id.as_str()),
            ("redirect_uri", &redirect),
            ("scope", SCOPE),
            ("state", &state),
            ("code_challenge", &pkce.challenge),
            ("code_challenge_method", pkce::CHALLENGE_METHOD),
        ]);
        Ok(Login {
            url: url.to_string(),
            code: None,
            generation,
            device_label,
            flow: Flow::Browser {
                callback,
                redirect,
                verifier: pkce.verifier,
                state,
            },
            client: self.clone(),
        })
    }
    pub async fn router_session(&self) -> Result<RouterSession> {
        let router_id = self.config.selected_router()?;
        if let Some(key) = self.config.api_key() {
            let context = self.request(Method::GET, "api/v1/key", None).await?;
            let selected = if let Some(id) = &router_id {
                self.request(Method::GET, &format!("api/v1/routers/{id}"), None)
                    .await?
            } else {
                context.clone()
            };
            let router_url = selected["routerUrl"]
                .as_str()
                .ok_or_else(|| Error::Other("Cloud did not return a model endpoint".into()))?;
            safe_url(router_url)?;
            let expires = context["key"]["expiresAt"]
                .as_str()
                .and_then(|value| value.parse::<DateTime<Utc>>().ok())
                .unwrap_or_else(|| Utc::now() + chrono::Duration::minutes(5));
            return Ok(RouterSession {
                token: key.into(),
                router_url: router_url.into(),
                expires_at: expires.min(Utc::now() + chrono::Duration::minutes(5)),
            });
        }
        Ok(serde_json::from_value(
            self.request(
                Method::POST,
                "api/v1/account/router-session",
                Some(json!({"accountId":self.config.selected_account(),"routerId":router_id})),
            )
            .await?,
        )?)
    }
}

#[derive(Deserialize)]
pub struct RouterSession {
    pub token: String,
    #[serde(rename = "routerUrl")]
    pub router_url: String,
    #[serde(rename = "expiresAt")]
    pub expires_at: DateTime<Utc>,
}
#[derive(Deserialize)]
struct Device {
    device_code: String,
    user_code: String,
    verification_uri_complete: String,
    expires_in: u64,
    interval: u64,
}
enum Flow {
    Browser {
        callback: loopback::Loopback,
        redirect: String,
        verifier: String,
        state: String,
    },
    Device(Device),
}
/// Set to `desktop` by Desktop when it runs `pengby login`, so the sign-in
/// is named after Desktop rather than the CLI.
pub const LOGIN_APP_ENV: &str = "PENGBY_LOGIN_APP";
/// The most Cloud keeps of a sign-in's name (`cloud_domain::push::MAX_DEVICE_LABEL`).
const MAX_DEVICE_LABEL: usize = 100;

/// How Settings → Devices in Cloud names a sign-in from this computer:
/// `Pengby CLI on Studio`, or `Pengby Desktop on Studio` when Desktop signs
/// in through the CLI.
pub fn device_label(desktop: bool, computer: &str) -> String {
    let app = if desktop {
        "Pengby Desktop"
    } else {
        "Pengby CLI"
    };
    format!("{app} on {}", computer.trim())
        .chars()
        .take(MAX_DEVICE_LABEL)
        .collect()
}

/// The name Cloud shows for this computer, next to its sign-ins and its
/// shared chats: the macOS computer name, else the host name.
pub fn computer_name() -> String {
    #[cfg(target_os = "macos")]
    if let Ok(output) = std::process::Command::new("scutil")
        .args(["--get", "ComputerName"])
        .output()
    {
        let name = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if output.status.success() && !name.is_empty() {
            return name.chars().take(MAX_DEVICE_LABEL).collect();
        }
    }
    ["COMPUTERNAME", "HOSTNAME"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .chain(fs::read_to_string("/etc/hostname").ok())
        .map(|name| name.trim().to_owned())
        .find(|name| !name.is_empty())
        .map_or_else(
            || "My computer".into(),
            |name| name.chars().take(MAX_DEVICE_LABEL).collect(),
        )
}

pub struct Login {
    pub url: String,
    pub code: Option<String>,
    generation: String,
    device_label: String,
    flow: Flow,
    client: Client,
}
impl Login {
    pub async fn finish(self) -> Result<()> {
        let client = &self.client;
        let tokens = match self.flow {
            Flow::Browser {
                callback,
                redirect,
                verifier,
                state,
            } => {
                let result = callback.wait_for_callback(&state).await?;
                client
                    .token(&[
                        ("grant_type", "authorization_code"),
                        ("client_id", &client.config.client_id),
                        ("code", &result.code),
                        ("redirect_uri", &redirect),
                        ("code_verifier", &verifier),
                        ("device_label", &self.device_label),
                    ])
                    .await?
            }
            Flow::Device(device) => {
                let deadline = tokio::time::Instant::now() + Duration::from_secs(device.expires_in);
                let mut interval = device.interval.max(1);
                loop {
                    if tokio::time::Instant::now() >= deadline {
                        return Err(Error::Other("Sign-in expired. Try again.".into()));
                    }
                    tokio::time::sleep(Duration::from_secs(interval)).await;
                    match client
                        .token(&[
                            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                            ("client_id", &client.config.client_id),
                            ("device_code", &device.device_code),
                            ("device_label", &self.device_label),
                        ])
                        .await
                    {
                        Ok(t) => break t,
                        Err(Error::Other(e)) if e == "authorization_pending" => {}
                        Err(Error::Other(e)) if e == "slow_down" => interval += 5,
                        Err(e) => return Err(e),
                    }
                }
            }
        };
        let c = client.pair(tokens)?;
        let _lock = client.config.lock().await?;
        if fs::read_to_string(client.config.config_dir.join("login-generation"))
            .ok()
            .as_deref()
            != Some(&self.generation)
        {
            let _ = client
                .http
                .post(client.endpoint("oauth/revoke")?)
                .form(&[("token", &c.refresh_token)])
                .send()
                .await;
            return Err(Error::Other("Sign-in cancelled or replaced".into()));
        }
        credentials::save(&client.config.path(), &c)?;
        let _ = fs::remove_file(client.config.config_dir.join("account.json"));
        // Names this sign-in (`Config::sign_in_id`) now that it is complete;
        // it only names it for usage statistics, so a failure is not the
        // sign-in's.
        let _ = fs::write(
            client.config.config_dir.join(SIGNED_IN_GENERATION),
            &self.generation,
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn development_builds_sign_in_to_the_local_stack() {
        // Tests build with debug assertions, like `cargo build`.
        assert_eq!(DEFAULT_API_URL, LOCAL_API_URL);
        assert!(safe_url(LOCAL_API_URL).is_ok());
        assert!(safe_url(PRODUCTION_API_URL).is_ok());
    }

    #[test]
    fn only_the_official_cloud_is_taken_to_give_new_accounts_free_credits() {
        let config = |url: &str| Config::new(url, std::env::temp_dir(), CLIENT_ID).unwrap();
        assert!(config(PRODUCTION_API_URL).official());
        assert!(config("https://pengby.com/").official());
        assert!(config("https://haarness.ai/").official());
        assert!(!config("http://127.0.0.1:18080").official());
        assert!(!config("https://cloud.example.com").official());
    }

    /// Stripe's pages and the Cloud service's own open, whole: a Checkout
    /// session is named in the fragment. Nothing else a reply names does.
    #[test]
    fn a_payment_page_is_stripes_or_the_clouds_own() {
        let config = |url: &str| Config::new(url, std::env::temp_dir(), CLIENT_ID).unwrap();
        let (cloud, local) = (config("https://pengby.com"), config(LOCAL_API_URL));
        for page in [
            "https://checkout.stripe.com/c/pay/cs_test_a1#fidkdWxOYHwnPyd1blpxYHZxWjA0",
            "https://billing.stripe.com/p/session/test_1?flow=plan",
            "https://pay.pengby.com/c/pay/cs_live_a1#fid",
            "https://pengby.com/pay/1",
        ] {
            assert_eq!(cloud.payment_page(page).unwrap().as_str(), page);
        }
        let fixture = "http://127.0.0.1:18084/checkout/cs_1#fid";
        assert_eq!(local.payment_page(fixture).unwrap().as_str(), fixture);
        assert!(
            local
                .payment_page("https://checkout.stripe.com/c/1")
                .is_ok()
        );
        for page in [
            fixture,
            "http://checkout.stripe.com/c/pay/cs_1",
            "https://checkout.stripe.com.example.com/c/pay/cs_1",
            "https://notstripe.com/c/pay/cs_1",
            "https://stripe.com/pay/cs_1",
            "https://buy.stripe.com/test_1",
            "https://pay.checkout.stripe.com/c/pay/cs_1",
            "https://notpengby.com/pay/1",
            "https://someone@checkout.stripe.com/c/pay/cs_1",
            "https://example.com/?next=https://checkout.stripe.com",
            "file:///etc/hosts",
            "javascript:alert(1)",
            "",
        ] {
            assert!(cloud.payment_page(page).is_err(), "{page}");
        }
        assert!(local.payment_page("http://192.168.1.4/checkout").is_err());
        // A Cloud at an IP address has that host and no other.
        let numbered = config("https://10.0.0.5");
        assert!(numbered.payment_page("https://10.0.0.5/pay/1").is_ok());
        for page in [
            "https://110.0.0.5/pay/1",
            "https://pay.10.0.0.5/pay/1",
            "https://10.0.0.5.example.com/pay/1",
        ] {
            assert!(numbered.payment_page(page).is_err(), "{page}");
        }
    }

    /// Someone signed in before the rename stays signed in after it, and an
    /// earlier version on the same computer keeps reading the same files.
    #[tokio::test]
    async fn a_sign_in_saved_under_either_name_of_production_is_the_same_one() {
        let directory =
            std::env::temp_dir().join(format!("haarness-both-names-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&directory).unwrap();
        let at = |url: &str| Config::new(url, directory.clone(), CLIENT_ID).unwrap();
        let (new, former) = (at("https://pengby.com"), at("https://haarness.ai"));
        for saved in ["https://haarness.ai/", "https://pengby.com/"] {
            credentials::save(
                &new.path(),
                &Credentials {
                    api_url: saved.into(),
                    access_token: "token".into(),
                    access_expires_at: Utc::now() + chrono::Duration::hours(1),
                    refresh_token: "refresh".into(),
                },
            )
            .unwrap();
            fs::write(
                directory.join("account.json"),
                json!({"apiUrl": saved, "accountId": "a"}).to_string(),
            )
            .unwrap();
            for config in [&new, &former] {
                let client = Client::new(config.clone()).unwrap();
                assert_eq!(client.bearer(None).await.unwrap(), "token", "{saved}");
                assert_eq!(config.selected_account().as_deref(), Some("a"), "{saved}");
            }
        }
        // What this version writes, an earlier one accepts: it compares text.
        let tokens = Tokens {
            access_token: "t".into(),
            expires_in: 60,
            refresh_token: Some("r".into()),
        };
        let written = Client::new(new.clone()).unwrap().pair(tokens).unwrap();
        assert_eq!(written.api_url, "https://haarness.ai/");
        assert_eq!(new.sign_in_id("i"), former.sign_in_id("i"));
        // Another service's sign-in never goes to production, nor the reverse.
        let other = at("https://staging.pengby.com");
        assert!(!other.serves(Some("https://pengby.com/")));
        assert!(!new.serves(Some("https://staging.pengby.com/")) && !new.serves(None));
        assert!(matches!(
            Client::new(other).unwrap().bearer(None).await,
            Err(Error::Config(_))
        ));
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_sign_in_is_named_apart_from_the_next_one_and_from_its_renewals() {
        let directory =
            std::env::temp_dir().join(format!("haarness-sign-in-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&directory).unwrap();
        let config = Config::new("http://127.0.0.1:18080", directory.clone(), CLIENT_ID).unwrap();
        let id = |config: &Config| config.sign_in_id("install-1");
        assert_eq!(id(&config), None, "signed out");
        fs::write(directory.join("credentials.json"), "{}").unwrap();
        fs::write(directory.join(SIGNED_IN_GENERATION), "first").unwrap();
        let first = id(&config).unwrap();
        assert_eq!(first.len(), 16);
        // Renewed tokens are the same sign-in, and so is one only begun.
        fs::write(directory.join("credentials.json"), "{\"renewed\":true}").unwrap();
        fs::write(directory.join("login-generation"), "begun").unwrap();
        assert_eq!(id(&config).as_ref(), Some(&first));
        // Signing in again, perhaps as someone else, is another.
        fs::write(directory.join(SIGNED_IN_GENERATION), "second").unwrap();
        let second = id(&config).unwrap();
        assert_ne!(second, first);
        assert!(!second.contains("second"));
        let key = config.clone().with_api_key("hck_example".into()).unwrap();
        assert_ne!(id(&key).as_ref(), Some(&second));
        assert!(!id(&key).unwrap().contains("example"));
        // Another computer names the same key otherwise.
        assert_ne!(key.sign_in_id("install-2"), id(&key));
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn sign_ins_are_named_after_the_app_and_the_computer() {
        assert_eq!(device_label(false, "Studio"), "Pengby CLI on Studio");
        assert_eq!(device_label(true, " Studio\n"), "Pengby Desktop on Studio");
        // Cloud keeps 100 characters; the label never runs past them.
        let long = device_label(true, &"é".repeat(120));
        assert_eq!(long.chars().count(), MAX_DEVICE_LABEL);
        assert!(long.starts_with("Pengby Desktop on éé"), "{long}");
        let computer = computer_name();
        assert!(!computer.trim().is_empty());
        assert!(computer.chars().count() <= MAX_DEVICE_LABEL);
    }

    #[test]
    fn each_cloud_service_keeps_its_own_sign_in() {
        let production = default_config_dir(&safe_url(PRODUCTION_API_URL).unwrap(), None);
        // `haarness-cloud` where the person running the tests has one.
        assert!(
            production.ends_with("pengby-cloud") || production.ends_with("haarness-cloud"),
            "{production:?}"
        );
        let former = default_config_dir(&safe_url("https://haarness.ai").unwrap(), None);
        assert_eq!(former, production, "one service, one folder");
        let local = default_config_dir(&safe_url("http://127.0.0.1:18080").unwrap(), None);
        assert_eq!(local, production.join("services/127.0.0.1-18080"));
        // An isolated PENGBY_HOME install never reads the user's own sign-in.
        let home = Path::new("/tmp/isolated");
        assert_eq!(
            default_config_dir(&safe_url(PRODUCTION_API_URL).unwrap(), Some(home)),
            home.join("config/account")
        );
        assert_eq!(
            default_config_dir(&safe_url("http://127.0.0.1:29080").unwrap(), Some(home)),
            home.join("config/account/services/127.0.0.1-29080")
        );
        assert_eq!(
            service_folder(&safe_url("https://staging.haarness.ai").unwrap()),
            "staging.haarness.ai"
        );
        assert_eq!(
            service_folder(&safe_url("http://[::1]:29080").unwrap()),
            "__1-29080"
        );
    }
}
