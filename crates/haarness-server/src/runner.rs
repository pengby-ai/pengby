//! Pengby Model Runner on this computer, as `/v1/runner/*` and `pengby
//! runner` use it: whether its program is there and runs, starting and
//! stopping it, and its models, downloads, engines and paired computers.
//!
//! The runner has a management API of its own on its own port, behind a token
//! only this computer's files hold. Clients never get that token: they ask
//! this server, which asks the runner and says what it answers in the shapes
//! of `haarness_protocol`.

mod routes;
mod wire;

use haarness_core::CoreError;
use haarness_protocol::{
    RUNNER_NAME, RUNNER_PROGRAM, RunnerAddress, RunnerCatalogResponse, RunnerClusterSummary,
    RunnerDownload, RunnerDownloadsResponse, RunnerEngine, RunnerModelsResponse, RunnerStatus,
    runner_install_command,
};
use parking_lot::Mutex;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    ffi::OsString,
    fmt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{process::Command, sync::watch};

pub(crate) use routes::{RunnerApi, routes};

/// How long the runner may take to say it is there.
const HEALTH_WAIT: Duration = Duration::from_secs(2);
/// How long a read may take. The catalog can be on its way from the hub.
const READ_WAIT: Duration = Duration::from_secs(15);
/// How long a change may take: a download is looked up on the hub before the
/// answer, and unloading waits for a reply being written.
const CHANGE_WAIT: Duration = Duration::from_secs(60);
/// How long the runner may take to start, or to finish what it does and stop.
const START_WAIT: Duration = Duration::from_secs(30);
const STOP_WAIT: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(150);
/// The most of an answer that is read.
const ANSWER_LIMIT: usize = 16 * 1024 * 1024;
/// How much of what the runner printed says why it did not start.
const REASON_LIMIT: usize = 600;

/// Why the runner did not do something, in words for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunnerError {
    pub kind: RunnerErrorKind,
    message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunnerErrorKind {
    NotInstalled,
    NotRunning,
    NotFound,
    /// It cannot be done as things are, such as a model already there.
    Conflict,
    Invalid,
    /// The runner failed, or answered what cannot be read.
    Failed,
}

impl RunnerError {
    fn new(kind: RunnerErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    fn not_installed() -> Self {
        Self::new(
            RunnerErrorKind::NotInstalled,
            format!(
                "{RUNNER_NAME} isn't installed on this computer. Install it with `pengby runner install`."
            ),
        )
    }

    fn not_running() -> Self {
        Self::new(
            RunnerErrorKind::NotRunning,
            format!("{RUNNER_NAME} isn't running. Start it with `pengby runner start`."),
        )
    }
}

impl fmt::Display for RunnerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for RunnerError {}

impl From<RunnerError> for CoreError {
    fn from(error: RunnerError) -> Self {
        let message = error.message;
        match error.kind {
            RunnerErrorKind::NotRunning => Self::ProviderUnavailable(message),
            RunnerErrorKind::NotFound => Self::NotFound(message),
            RunnerErrorKind::Conflict => Self::Conflict(message),
            RunnerErrorKind::NotInstalled | RunnerErrorKind::Invalid => Self::Invalid(message),
            RunnerErrorKind::Failed => Self::Provider(message),
        }
    }
}

pub type RunnerResult<T> = Result<T, RunnerError>;

/// Finds the runner's program. Asked each time, since a person installs it
/// while this server runs.
type FindProgram = Box<dyn Fn() -> Option<PathBuf> + Send + Sync>;

/// The runner this process started.
struct Started {
    pid: u32,
    /// Holds `true` once it has ended.
    ended: watch::Receiver<bool>,
}

pub struct RunnerHub {
    address: RunnerAddress,
    program: FindProgram,
    /// What the runner prints as it starts, to say why it did not.
    log: PathBuf,
    client: reqwest::Client,
    started: Mutex<Option<Started>>,
    /// Starting and stopping happen one at a time.
    switching: tokio::sync::Mutex<()>,
    /// The downloads whose end is waited for.
    watched: Mutex<HashSet<String>>,
}

impl RunnerHub {
    /// The runner this computer's environment names, with what it prints as
    /// it starts kept in the folder `data`.
    #[must_use]
    pub fn from_env(data: &Path) -> Arc<Self> {
        Self::new(RunnerAddress::from_env(), Box::new(program_here), data)
    }

    /// The runner at `address`, started with the program `program` finds.
    #[must_use]
    pub fn new(address: RunnerAddress, program: FindProgram, data: &Path) -> Arc<Self> {
        // Its answers come from `address` alone: the token goes nowhere a
        // redirect names, nor through a proxy on the way to this computer.
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .redirect(reqwest::redirect::Policy::none());
        let client = if address.is_local() {
            client.no_proxy()
        } else {
            client
        };
        Arc::new(Self {
            address,
            program,
            log: data.join("pengby-runner-start.log"),
            client: client.build().unwrap_or_default(),
            started: Mutex::default(),
            switching: tokio::sync::Mutex::default(),
            watched: Mutex::default(),
        })
    }

    #[must_use]
    pub fn dashboard_url(&self) -> String {
        self.address.dashboard_url()
    }

    /// Whether a runner answers at the address.
    pub async fn running(&self) -> bool {
        self.client
            .get(format!("{}/healthz", self.address.url))
            .timeout(HEALTH_WAIT)
            .send()
            .await
            .is_ok_and(|response| response.status().is_success())
    }

    /// Asks the runner's management API for `path`.
    async fn ask(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        wait: Duration,
    ) -> RunnerResult<Value> {
        let mut request = self
            .client
            .request(method, format!("{}/api/v1/{path}", self.address.url))
            .timeout(wait);
        if let Some(token) = self.address.token() {
            request = request.bearer_auth(token);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let mut response = request.send().await.map_err(|error| {
            if error.is_connect() {
                RunnerError::not_running()
            } else if error.is_timeout() {
                RunnerError::new(
                    RunnerErrorKind::Failed,
                    format!("{RUNNER_NAME} didn't answer in time. Try again."),
                )
            } else {
                RunnerError::new(
                    RunnerErrorKind::Failed,
                    format!("{RUNNER_NAME} couldn't be reached: {}", error.without_url()),
                )
            }
        })?;
        let status = response.status();
        let mut answer = Vec::new();
        while let Ok(Some(chunk)) = response.chunk().await {
            if answer.len() + chunk.len() > ANSWER_LIMIT {
                return Err(RunnerError::new(
                    RunnerErrorKind::Failed,
                    format!("{RUNNER_NAME} answered with more than can be read."),
                ));
            }
            answer.extend_from_slice(&chunk);
        }
        if status.is_success() {
            // Some changes answer with nothing.
            return if answer.iter().all(u8::is_ascii_whitespace) {
                Ok(Value::Null)
            } else {
                serde_json::from_slice(&answer).map_err(|_| {
                    RunnerError::new(
                        RunnerErrorKind::Failed,
                        format!(
                            "What answers at {} isn't {RUNNER_NAME}, or is a version Pengby can't read.",
                            self.address.url
                        ),
                    )
                })
            };
        }
        Err(refusal(status, &answer))
    }

    async fn read(&self, path: &str) -> RunnerResult<Value> {
        self.ask(Method::GET, path, None, READ_WAIT).await
    }

    /// Everything a client shows of the runner at a glance. It never fails:
    /// what is wrong is in `message`.
    pub async fn status(&self) -> RunnerStatus {
        let installed = (self.program)().is_some();
        let running = self.running().await;
        let mut status = RunnerStatus {
            // One that runs elsewhere, or was started by hand, is there.
            installed: installed || running,
            running,
            local: self.address.is_local(),
            url: self.address.url.clone(),
            dashboard_url: self.address.dashboard_url(),
            ..RunnerStatus::default()
        };
        if !running {
            status.message = Some(self.absent(installed));
            status.install_command =
                (!installed && status.local).then(|| runner_install_command().to_owned());
            return status;
        }
        let (state, hardware, models, cluster) = tokio::join!(
            self.read("status"),
            self.read("hardware"),
            self.read("models"),
            self.read("cluster/state"),
        );
        match state {
            Ok(state) => wire::add_state(&mut status, &state),
            Err(error) => status.message = Some(error.to_string()),
        }
        status.hardware = hardware.ok().as_ref().and_then(wire::hardware);
        status.installed_models = models
            .map(|models| wire::list(&models, "models").len())
            .ok()
            .and_then(|count| u32::try_from(count).ok())
            .unwrap_or_default();
        status.cluster_peers = cluster
            .map(|cluster| wire::cluster(&cluster).peers.len())
            .ok()
            .and_then(|count| u32::try_from(count).ok())
            .unwrap_or_default();
        status
    }

    /// What to say of a runner that does not answer.
    fn absent(&self, installed: bool) -> String {
        if !self.address.is_local() {
            format!(
                "Nothing answers at {}. Start {RUNNER_NAME} on that computer.",
                self.address.url
            )
        } else if installed {
            RunnerError::not_running().to_string()
        } else {
            RunnerError::not_installed().to_string()
        }
    }

    fn absent_now(&self) -> String {
        self.absent((self.program)().is_some())
    }

    /// Starts the runner and waits until it answers. One that runs already
    /// is left alone.
    pub async fn start(&self) -> RunnerResult<RunnerStatus> {
        self.ensure_running().await?;
        Ok(self.status().await)
    }

    async fn ensure_running(&self) -> RunnerResult<()> {
        let _one = self.switching.lock().await;
        if self.running().await {
            return Ok(());
        }
        if !self.address.is_local() {
            return Err(RunnerError::new(
                RunnerErrorKind::Invalid,
                self.absent_now(),
            ));
        }
        let program = (self.program)().ok_or_else(RunnerError::not_installed)?;
        let mut ended = self.launch(&program)?;
        let begun = Instant::now();
        while begun.elapsed() < START_WAIT {
            if self.running().await {
                return Ok(());
            }
            if *ended.borrow_and_update() {
                // Another start may have won the port in the meantime.
                if self.running().await {
                    return Ok(());
                }
                return Err(RunnerError::new(
                    RunnerErrorKind::Failed,
                    match self.last_words() {
                        Some(words) => format!("{RUNNER_NAME} didn't start: {words}"),
                        None => format!("{RUNNER_NAME} ended as soon as it started."),
                    },
                ));
            }
            tokio::time::sleep(POLL).await;
        }
        Err(RunnerError::new(
            RunnerErrorKind::Failed,
            format!(
                "{RUNNER_NAME} started but didn't answer at {} within {} seconds.",
                self.address.url,
                START_WAIT.as_secs()
            ),
        ))
    }

    /// The runner's program with `args`, told the address and folder this
    /// server knows it by, and apart from what only Pengby may know.
    fn command(&self, program: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        command.args(args).stdin(Stdio::null());
        // Not the project's folder: the runner outlives this server.
        if let Some(home) = haarness_protocol::home_dir().filter(|home| home.is_dir()) {
            command.current_dir(home);
        }
        for name in haarness_core::private_env_names() {
            command.env_remove(name);
        }
        if let Ok(url) = url::Url::parse(&self.address.url) {
            if let Some(port) = url.port_or_known_default() {
                command.env("PENGBY_RUNNER_PORT", port.to_string());
            }
            // One told to listen on every address goes on doing so.
            if std::env::var_os("PENGBY_RUNNER_HOST").is_none_or(|host| host.is_empty())
                && let Some(host) = url.host_str()
            {
                let host = host.trim_start_matches('[').trim_end_matches(']');
                command.env("PENGBY_RUNNER_HOST", host);
            }
        }
        if let Some(home) = &self.address.home {
            command.env("PENGBY_RUNNER_HOME", home);
        }
        command
    }

    /// Starts the runner on its own: it goes on when this process ends, and
    /// when the terminal it was started from closes.
    fn launch(&self, program: &Path) -> RunnerResult<watch::Receiver<bool>> {
        let failed = |error: std::io::Error| {
            RunnerError::new(
                RunnerErrorKind::Failed,
                format!("{RUNNER_NAME} couldn't be started: {error}"),
            )
        };
        let mut command = self.command(program, &["serve", "--idle-exit", "0"]);
        // A folder that cannot be written costs only the reason for a
        // failed start.
        let (out, err) =
            match private_file(&self.log).and_then(|file| Ok((file.try_clone()?, file))) {
                Ok((out, err)) => (Stdio::from(out), Stdio::from(err)),
                Err(error) => {
                    tracing::warn!(%error, "what the model runner prints as it starts is not kept");
                    (Stdio::null(), Stdio::null())
                }
            };
        command.stdout(out).stderr(err).kill_on_drop(false);
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(windows)]
        {
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
        }
        let mut child = command.spawn().map_err(failed)?;
        let (over, ended) = watch::channel(false);
        if let Some(pid) = child.id() {
            tracing::info!(pid, "started the model runner");
            *self.started.lock() = Some(Started {
                pid,
                ended: ended.clone(),
            });
        }
        tokio::spawn(async move {
            let status = child.wait().await;
            tracing::info!(?status, "the model runner ended");
            let _ = over.send(true);
        });
        Ok(ended)
    }

    /// The end of what the runner printed as it started, without its colors.
    fn last_words(&self) -> Option<String> {
        let printed = std::fs::read(&self.log).ok()?;
        let printed = String::from_utf8_lossy(&printed);
        let printed = haarness_protocol::without_escapes(&printed);
        let mut lines: Vec<&str> = printed
            .lines()
            .rev()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .take(3)
            .collect();
        lines.reverse();
        let words = haarness_core::redact::text(&lines.join(" "));
        (!words.is_empty()).then(|| words.chars().take(REASON_LIMIT).collect())
    }

    /// Stops the runner once it has finished what it is answering.
    pub async fn stop(&self) -> RunnerResult<RunnerStatus> {
        let _one = self.switching.lock().await;
        if !self.running().await {
            return Ok(self.status().await);
        }
        if !self.address.is_local() {
            return Err(RunnerError::new(
                RunnerErrorKind::Invalid,
                format!(
                    "{RUNNER_NAME} runs on another computer ({}). Stop it there.",
                    self.address.url
                ),
            ));
        }
        // Asked through its API, it stops the same way on every system,
        // whoever started it.
        let asked = self
            .ask(Method::POST, "shutdown", Some(json!({})), READ_WAIT)
            .await;
        if let Err(error) = asked
            && error.kind != RunnerErrorKind::NotRunning
            && !self.end_own()
        {
            return Err(RunnerError::new(
                RunnerErrorKind::Failed,
                format!("{RUNNER_NAME} couldn't be told to stop. {error}"),
            ));
        }
        let begun = Instant::now();
        while self.running().await {
            if begun.elapsed() > STOP_WAIT {
                return Err(RunnerError::new(
                    RunnerErrorKind::Failed,
                    format!(
                        "{RUNNER_NAME} is still finishing what it does. It stops when that is done."
                    ),
                ));
            }
            tokio::time::sleep(POLL).await;
        }
        // It no longer answers, and may still be saving. A start before that
        // is done would find its folder in use.
        while self.saving() && begun.elapsed() <= STOP_WAIT {
            tokio::time::sleep(POLL).await;
        }
        Ok(self.status().await)
    }

    /// Whether a runner that no longer answers still has its folder: the note
    /// of where it answers goes last.
    fn saving(&self) -> bool {
        let home = self.address.home.as_ref();
        home.is_some_and(|home| home.join("runner.json").exists())
    }

    /// Ends the runner this process started, if it still runs.
    fn end_own(&self) -> bool {
        let started = self.started.lock();
        let Some(own) = started.as_ref().filter(|own| !*own.ended.borrow()) else {
            return false;
        };
        #[cfg(unix)]
        {
            i32::try_from(own.pid).is_ok_and(|pid| {
                nix::sys::signal::kill(
                    nix::unistd::Pid::from_raw(pid),
                    nix::sys::signal::Signal::SIGTERM,
                )
                .is_ok()
            })
        }
        #[cfg(not(unix))]
        {
            // Without a console there is no gentler word for it here.
            std::process::Command::new("taskkill")
                .args(["/PID", &own.pid.to_string(), "/T", "/F"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        }
    }

    /// The hub's models with how each would run on this computer.
    pub async fn catalog(&self) -> RunnerResult<RunnerCatalogResponse> {
        let (catalog, installed) = tokio::join!(self.read("catalog"), self.read("models"));
        let catalog = match catalog {
            Err(error) if error.kind == RunnerErrorKind::NotRunning => {
                return Ok(RunnerCatalogResponse {
                    message: Some(self.absent_now()),
                    ..RunnerCatalogResponse::default()
                });
            }
            catalog => catalog?,
        };
        let installed: HashSet<String> = installed
            .map(|installed| {
                wire::list(&installed, "models")
                    .iter()
                    .filter_map(|model| model["id"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        Ok(RunnerCatalogResponse {
            running: true,
            message: None,
            models: wire::list(&catalog, "models")
                .iter()
                .filter_map(|entry| wire::catalog_entry(entry, &installed))
                .collect(),
        })
    }

    /// The models on the runner's disk, and which are in memory.
    pub async fn models(&self) -> RunnerResult<RunnerModelsResponse> {
        let (models, state) = tokio::join!(self.read("models"), self.read("status"));
        let models = match models {
            Err(error) if error.kind == RunnerErrorKind::NotRunning => {
                return Ok(RunnerModelsResponse {
                    message: Some(self.absent_now()),
                    ..RunnerModelsResponse::default()
                });
            }
            models => models?,
        };
        let state = state.unwrap_or_default();
        Ok(RunnerModelsResponse {
            running: true,
            message: None,
            models: wire::list(&models, "models")
                .iter()
                .filter_map(|entry| wire::installed_model(entry, &state))
                .collect(),
        })
    }

    /// Starts downloading `model`, after starting the runner if it is
    /// installed and stopped: its files in `format`, or in the one the runner
    /// picks. One already on its way is returned as it is.
    pub async fn pull(&self, model: &str, format: Option<&str>) -> RunnerResult<RunnerDownload> {
        let model = model_id(model)?;
        // Left out unless it is named: a runner may refuse a null.
        let wanted = match format {
            Some(format) => json!({"model": model, "format": file_format(format)?}),
            None => json!({"model": model}),
        };
        self.ensure_running().await?;
        let answer = self
            .ask(Method::POST, "models/pull", Some(wanted), CHANGE_WAIT)
            .await;
        let answer = match answer {
            Err(error) if error.kind == RunnerErrorKind::Conflict => {
                return match self.download_of(model).await {
                    Some(running) => Ok(running),
                    None => Err(error),
                };
            }
            answer => answer?,
        };
        if let Some(download) = wire::download(answer.get("download").unwrap_or(&answer)) {
            return Ok(download);
        }
        // It says only that it began.
        Ok(self
            .download_of(model)
            .await
            .unwrap_or_else(|| RunnerDownload {
                id: answer["id"].as_str().unwrap_or_default().to_owned(),
                model: model.to_owned(),
                ..RunnerDownload::default()
            }))
    }

    /// The download of `model` that is not over.
    async fn download_of(&self, model: &str) -> Option<RunnerDownload> {
        self.downloads()
            .await
            .ok()?
            .downloads
            .into_iter()
            .rev()
            .find(|download| download.model == model && !download.state.is_over())
    }

    pub async fn downloads(&self) -> RunnerResult<RunnerDownloadsResponse> {
        match self.read("downloads").await {
            Err(error) if error.kind == RunnerErrorKind::NotRunning => {
                Ok(RunnerDownloadsResponse::default())
            }
            downloads => Ok(RunnerDownloadsResponse {
                running: true,
                downloads: wire::list(&downloads?, "downloads")
                    .iter()
                    .filter_map(wire::download)
                    .collect(),
            }),
        }
    }

    pub async fn cancel_download(&self, id: &str) -> RunnerResult<()> {
        let id = path_segment(id).ok_or_else(|| {
            RunnerError::new(RunnerErrorKind::NotFound, "There is no such download.")
        })?;
        self.change(Method::DELETE, &format!("downloads/{id}"), None)
            .await
    }

    /// Takes `model` off the runner's disk: its files in `format`, or in
    /// every format it is there in.
    pub async fn remove(&self, model: &str, format: Option<&str>) -> RunnerResult<()> {
        let mut path = format!("models/{}", model_path(model)?);
        if let Some(format) = format {
            // One that names nothing must not come to mean all of them.
            let format = path_segment(format.trim()).ok_or_else(|| {
                RunnerError::new(
                    RunnerErrorKind::Invalid,
                    "Name one format, such as gguf or mlx.",
                )
            })?;
            path = format!("{path}?format={format}");
        }
        self.change(Method::DELETE, &path, None).await
    }

    /// Takes `model` out of memory; it stays on the disk.
    pub async fn unload(&self, model: &str) -> RunnerResult<()> {
        let id = model_path(model)?;
        self.change(Method::POST, &format!("models/{id}/unload"), None)
            .await
    }

    pub async fn set_engine(&self, engine: RunnerEngine) -> RunnerResult<RunnerStatus> {
        self.change(
            Method::POST,
            "engines",
            Some(json!({"engine": engine.id()})),
        )
        .await?;
        Ok(self.status().await)
    }

    async fn change(&self, method: Method, path: &str, body: Option<Value>) -> RunnerResult<()> {
        self.ask(method, path, body, CHANGE_WAIT).await.map(drop)
    }

    /// The computers paired with this one.
    pub async fn cluster(&self) -> RunnerResult<RunnerClusterSummary> {
        match self.read("cluster/state").await {
            Err(error) if error.kind == RunnerErrorKind::NotRunning => {
                Ok(RunnerClusterSummary::default())
            }
            // A runner built without clusters.
            Err(error) if error.kind == RunnerErrorKind::NotFound => Ok(RunnerClusterSummary {
                running: true,
                ..RunnerClusterSummary::default()
            }),
            state => Ok(wire::cluster(&state?)),
        }
    }
}

/// What the runner said when it refused, or words of our own when it said
/// nothing that can be read.
fn refusal(status: StatusCode, answer: &[u8]) -> RunnerError {
    if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        return RunnerError::new(
            RunnerErrorKind::Failed,
            format!(
                "{RUNNER_NAME} didn't accept this computer's token. Set PENGBY_RUNNER_HOME to the folder it runs with."
            ),
        );
    }
    let said = serde_json::from_slice::<Value>(answer)
        .ok()
        .and_then(|body| {
            [&body["error"]["message"], &body["error"], &body["message"]]
                .into_iter()
                .find_map(|words| words.as_str().map(str::trim).map(str::to_owned))
        })
        .filter(|words| !words.is_empty())
        .map(|words| {
            haarness_protocol::without_escapes(&words)
                .chars()
                .take(REASON_LIMIT)
                .collect::<String>()
        });
    let (kind, otherwise) = match status {
        StatusCode::NOT_FOUND => (
            RunnerErrorKind::NotFound,
            format!("{RUNNER_NAME} doesn't have that."),
        ),
        StatusCode::CONFLICT => (
            RunnerErrorKind::Conflict,
            format!("{RUNNER_NAME} can't do that now."),
        ),
        StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY => (
            RunnerErrorKind::Invalid,
            format!("{RUNNER_NAME} can't do that."),
        ),
        _ => (
            RunnerErrorKind::Failed,
            format!("{RUNNER_NAME} failed (HTTP {}).", status.as_u16()),
        ),
    };
    RunnerError::new(kind, said.unwrap_or(otherwise))
}

/// A model's id as a person gives it: with or without the provider in front.
fn model_id(model: &str) -> RunnerResult<&str> {
    let model = model.trim();
    let model = model
        .strip_prefix(haarness_protocol::RUNNER_PROVIDER)
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(model);
    let valid = !model.is_empty()
        && model.len() <= 256
        && !model
            .chars()
            .any(|character| character.is_control() || character.is_whitespace());
    if valid {
        Ok(model)
    } else {
        Err(RunnerError::new(
            RunnerErrorKind::Invalid,
            "Name one model, such as qwen3:4b.",
        ))
    }
}

/// A format that a model's files come in, as the runner writes it.
fn file_format(format: &str) -> RunnerResult<String> {
    let format = format.trim().to_lowercase();
    if matches!(format.as_str(), "gguf" | "mlx" | "safetensors") {
        Ok(format)
    } else {
        Err(RunnerError::new(
            RunnerErrorKind::Invalid,
            "Name one format, such as gguf or mlx.",
        ))
    }
}

/// A model's id as one segment of a path.
fn model_path(model: &str) -> RunnerResult<String> {
    path_segment(model_id(model)?).ok_or_else(|| {
        RunnerError::new(
            RunnerErrorKind::Invalid,
            "Name one model, such as qwen3:4b.",
        )
    })
}

/// `text` as one segment of a path, whatever is in it. `.` and `..` cannot
/// be: a URL takes them, written in any way, as steps to another path.
fn path_segment(text: &str) -> Option<String> {
    use std::fmt::Write as _;
    if matches!(text, "" | "." | "..") {
        return None;
    }
    let mut segment = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            segment.push(char::from(byte));
        } else {
            let _ = write!(segment, "%{byte:02X}");
        }
    }
    Some(segment)
}

/// `path` new and empty, for this person's eyes only.
fn private_file(path: &Path) -> std::io::Result<std::fs::File> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

/// The runner's program on this computer: what `PENGBY_RUNNER_BIN` names,
/// else the one on `PATH` or where its installer puts it.
fn program_here() -> Option<PathBuf> {
    let app_data = std::env::var_os("LOCALAPPDATA").filter(|_| cfg!(windows));
    find_program(
        std::env::var_os("PENGBY_RUNNER_BIN"),
        std::env::var_os("PATH"),
        haarness_protocol::home_dir().as_deref(),
        app_data.map(PathBuf::from).as_deref(),
    )
}

/// [`program_here`] for another environment. A server runs in a project's
/// folder, so only full paths count: a program the project brings along is
/// never taken for the runner. `app_data` is where Windows keeps a person's
/// programs, and none elsewhere.
fn find_program(
    chosen: Option<OsString>,
    path: Option<OsString>,
    home: Option<&Path>,
    app_data: Option<&Path>,
) -> Option<PathBuf> {
    let chosen = chosen
        .filter(|chosen| !chosen.is_empty())
        .map(PathBuf::from);
    if let Some(chosen) = &chosen {
        let full = match (chosen.strip_prefix("~"), home) {
            (Ok(rest), Some(home)) => home.join(rest),
            _ => chosen.clone(),
        };
        if full.is_absolute() {
            return runnable(&full).then_some(full);
        }
        if full.components().count() != 1 {
            return None;
        }
    }
    let name = chosen.unwrap_or_else(|| PathBuf::from(RUNNER_PROGRAM));
    let name = if cfg!(windows) && name.extension().is_none() {
        name.with_extension("exe")
    } else {
        name
    };
    let mut folders: Vec<PathBuf> = path
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    // The installer for Windows adds its folder to the `PATH` of programs
    // started from then on, and this one may have been running already. An
    // install from before Pengby had its name keeps the folder it is in.
    folders.extend(app_data.into_iter().flat_map(|app_data| {
        ["Pengby", "Haarness"].map(|product| app_data.join(product).join("bin"))
    }));
    folders.extend(home.map(|home| home.join(".local/bin")));
    if cfg!(not(windows)) {
        // An app opened from the desktop has a `PATH` without them.
        folders.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
    folders
        .into_iter()
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(&name))
        .find(|program| runnable(program))
}

fn runnable(program: &Path) -> bool {
    let Ok(about) = program.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        about.is_file() && about.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        about.is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_id_is_one_segment_whatever_is_in_it() {
        for (id, segment) in [
            ("qwen3:0.6b", "qwen3%3A0.6b"),
            ("pengby-runner/qwen3:0.6b", "qwen3%3A0.6b"),
            ("acme/tiny-model", "acme%2Ftiny-model"),
            ("a/../b", "a%2F..%2Fb"),
            ("50%", "50%25"),
        ] {
            assert_eq!(model_path(id).unwrap(), segment);
            let url = url::Url::parse(&format!("http://h/api/v1/models/{segment}")).unwrap();
            assert_eq!(url.path(), format!("/api/v1/models/{segment}"));
        }
        for id in ["", " ", ".", "..", "two models", "a\nb", "pengby-runner/"] {
            assert_eq!(
                model_path(id).unwrap_err().kind,
                RunnerErrorKind::Invalid,
                "{id:?}"
            );
        }
    }

    #[test]
    fn a_refusal_is_said_in_the_runners_words_or_ours() {
        let said = refusal(
            StatusCode::CONFLICT,
            br#"{"error": {"message": "qwen3:4b is already installed"}}"#,
        );
        assert_eq!(said.kind, RunnerErrorKind::Conflict);
        assert_eq!(said.to_string(), "qwen3:4b is already installed");
        assert_eq!(
            refusal(StatusCode::NOT_FOUND, br#"{"error": "no such model"}"#).to_string(),
            "no such model"
        );
        let silent = refusal(StatusCode::INTERNAL_SERVER_ERROR, b"<html>");
        assert_eq!(silent.kind, RunnerErrorKind::Failed);
        assert!(silent.to_string().contains("HTTP 500"));
        // What it says of a token is never passed on.
        let token = refusal(StatusCode::UNAUTHORIZED, br#"{"error": "bad token abc"}"#);
        assert!(!token.to_string().contains("abc"));
    }

    #[cfg(unix)]
    #[test]
    fn the_program_is_found_by_full_paths_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = tempfile::tempdir().unwrap();
        let program = |folder: &str, mode: u32| {
            let folder = root.path().join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            let program = folder.join("pengby-runner");
            std::fs::write(&program, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(mode)).unwrap();
            program
        };
        let home = root.path().join("home");
        let installed = program("home/.local/bin", 0o755);
        let on_path = program("bin", 0o755);
        let plain = program("plain", 0o644);
        let path = |folders: &[&Path]| Some(std::env::join_paths(folders).unwrap());
        let find = |chosen: Option<&Path>, path: Option<OsString>| {
            find_program(chosen.map(Into::into), path, Some(&home), None)
        };
        // On PATH first, then where the installer puts it.
        assert_eq!(
            find(None, path(&[on_path.parent().unwrap()])),
            Some(on_path.clone())
        );
        assert_eq!(find(None, None), Some(installed.clone()));
        // A file that cannot run, and folders of the project, are passed by.
        assert_eq!(
            find(
                None,
                path(&[plain.parent().unwrap(), Path::new("bin"), Path::new(".")])
            ),
            Some(installed.clone())
        );
        // The one chosen, and no other in its place.
        assert_eq!(find(Some(&on_path), None), Some(on_path));
        assert_eq!(find(Some(&plain), None), None);
        assert_eq!(
            find(Some(Path::new("~/.local/bin/pengby-runner")), None),
            Some(installed.clone())
        );
        assert_eq!(
            find(Some(Path::new("pengby-runner")), None),
            Some(installed)
        );
        assert_eq!(find(Some(Path::new("./bin/pengby-runner")), None), None);
    }

    /// Its installer for Windows, on every system.
    #[test]
    fn the_program_is_found_where_windows_keeps_it() {
        let root = tempfile::tempdir().unwrap();
        let (home, app_data) = (root.path().join("home"), root.path().join("Local"));
        let install = |folder: PathBuf| {
            std::fs::create_dir_all(&folder).unwrap();
            let program = folder.join(format!("pengby-runner{}", std::env::consts::EXE_SUFFIX));
            std::fs::write(&program, "").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let mode = std::fs::Permissions::from_mode(0o755);
                std::fs::set_permissions(&program, mode).unwrap();
            }
            program
        };
        let find = |path: Option<&Path>, app_data: Option<&Path>| {
            let path = path.map(|program| program.parent().unwrap().into());
            find_program(None, path, Some(&home), app_data)
        };
        let below_home = install(home.join(".local/bin"));
        assert_eq!(find(None, Some(&app_data)), Some(below_home.clone()));
        // An install from before the new name, then one under it.
        let former = install(app_data.join("Haarness").join("bin"));
        assert_eq!(find(None, Some(&app_data)), Some(former));
        let installed = install(app_data.join("Pengby").join("bin"));
        assert_eq!(find(None, Some(&app_data)), Some(installed));
        // `PATH` still comes first, and other systems have no such folder.
        let on_path = install(root.path().join("bin"));
        assert_eq!(find(Some(&on_path), Some(&app_data)), Some(on_path));
        assert_eq!(find(None, None), Some(below_home));
    }
}
