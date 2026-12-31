//! Pengby Model Runner: the program that runs open models on the person's own
//! computers. These are the shapes a Pengby server answers `/v1/runner/*`
//! with, and where a client on this computer finds the runner.
//!
//! The runner has a management API of its own. A server reads that API and
//! says here what clients show, so a change there never reaches a client.
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    path::{Path, PathBuf},
    str::FromStr,
};
use utoipa::ToSchema;

/// Servers advertising this answer `/v1/runner/*`.
pub const RUNNER_CAPABILITY: &str = "runner.v1";
/// The provider id of the runner's models (`pengby-runner/qwen3:4b`).
pub const RUNNER_PROVIDER: &str = "pengby-runner";
pub const RUNNER_NAME: &str = "Pengby Model Runner";
/// The runner's program.
pub const RUNNER_PROGRAM: &str = "pengby-runner";
/// Where the runner listens unless told otherwise.
pub const RUNNER_URL: &str = "http://127.0.0.1:11440";
/// The command that installs the runner on macOS and Linux.
pub const RUNNER_INSTALL: &str = "curl -fsSL https://pengby.com/install-runner.sh | sh";
/// The PowerShell command that installs it on Windows.
pub const RUNNER_INSTALL_WINDOWS: &str = "irm https://pengby.com/install-runner.ps1 | iex";

/// The command that installs the runner on this computer.
#[must_use]
pub const fn runner_install_command() -> &'static str {
    if cfg!(windows) {
        RUNNER_INSTALL_WINDOWS
    } else {
        RUNNER_INSTALL
    }
}

/// Which engine runs the models. `auto` leaves it to the runner, which picks
/// by the model's files and the computer's hardware.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum RunnerEngine {
    #[default]
    Auto,
    /// Apple silicon, for models in MLX files.
    Mlx,
    /// GGUF models, on a GPU, the CPU or both.
    Ggml,
    /// Linux servers with several GPUs.
    Rack,
}

impl RunnerEngine {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Mlx, Self::Ggml, Self::Rack];

    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Mlx => "mlx",
            Self::Ggml => "ggml",
            Self::Rack => "rack",
        }
    }

    /// The name people see.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Mlx => "MLX",
            Self::Ggml => "GGML",
            Self::Rack => "Rack",
        }
    }
}

impl fmt::Display for RunnerEngine {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.id())
    }
}

impl FromStr for RunnerEngine {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|engine| engine.id().eq_ignore_ascii_case(name.trim()))
            .ok_or_else(|| format!("There is no engine \"{name}\". Use auto, mlx, ggml or rack."))
    }
}

/// How a model would run on this computer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RunnerFit {
    /// All of it on the GPU, in memory that is free now.
    FitsFast,
    /// It fits once other apps give some memory back, or on the CPU.
    FitsTight,
    /// Part of it on the GPU and the rest in ordinary memory.
    HybridOffload,
    /// Read from the disk as it runs.
    SsdStream,
    /// Only together with the paired computers.
    ClusterSplit,
    TooLarge,
    /// The runner did not say, or a newer one said something else.
    #[default]
    #[serde(other)]
    Unknown,
}

impl RunnerFit {
    /// The words on a model's badge; none when nothing is known.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::FitsFast => "Fits fast",
            Self::FitsTight => "Fits tight",
            Self::HybridOffload => "Partly on GPU",
            Self::SsdStream => "From disk",
            Self::ClusterSplit => "Cluster",
            Self::TooLarge => "Too large",
            Self::Unknown => "",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[allow(clippy::struct_excessive_bools)] // independent abilities of one model
pub struct RunnerCapabilities {
    pub tools: bool,
    pub reasoning: bool,
    pub vision: bool,
    pub embeddings: bool,
}

impl RunnerCapabilities {
    /// The names of what the model can do.
    #[must_use]
    pub fn labels(self) -> Vec<&'static str> {
        [
            (self.tools, "Tools"),
            (self.reasoning, "Reasoning"),
            (self.vision, "Vision"),
            (self.embeddings, "Embeddings"),
        ]
        .into_iter()
        .filter_map(|(able, name)| able.then_some(name))
        .collect()
    }
}

/// The computer the runner is on, in short.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct RunnerHardwareSummary {
    pub os: String,
    pub arch: String,
    /// The processor's name (`Apple M5 Max`).
    pub chip: String,
    /// The graphics cards, by name. Empty when there is none.
    pub gpus: Vec<String>,
    pub memory_bytes: u64,
    pub available_memory_bytes: u64,
    /// What the GPUs may use together.
    pub gpu_memory_bytes: u64,
    /// CPU and GPU share one memory.
    pub unified_memory: bool,
}

/// Whether one engine can run on this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunnerEngineInfo {
    pub engine: RunnerEngine,
    pub available: bool,
    /// What it runs on, or why it cannot run.
    #[serde(default)]
    pub detail: String,
}

/// `GET /v1/runner/status`. Everything after `dashboard_url` is known only
/// while the runner runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunnerStatus {
    /// The runner's program is on the server's computer.
    pub installed: bool,
    pub running: bool,
    /// The runner's address is on the server's computer, so the server can
    /// start and stop it.
    pub local: bool,
    pub url: String,
    pub dashboard_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The engine chosen; the runner may still use another for a model it
    /// cannot run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<RunnerEngine>,
    #[serde(default)]
    pub engines: Vec<RunnerEngineInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware: Option<RunnerHardwareSummary>,
    #[serde(default)]
    pub installed_models: u32,
    #[serde(default)]
    pub loaded_models: Vec<String>,
    #[serde(default)]
    pub cluster_peers: u32,
    /// What to tell a person: how to install or start the runner, or what
    /// kept it from answering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The command that installs the runner, while it is not installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_command: Option<String>,
}

/// A model of the Pengby Model Hub, as it would run on this computer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunnerCatalogEntry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub family: String,
    /// The hub's shelf: `fast`, `balanced`, `strong` or `embedding`.
    #[serde(default)]
    pub tier: String,
    #[serde(default)]
    pub capabilities: RunnerCapabilities,
    #[serde(default)]
    pub parameters: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_length: Option<u64>,
    #[serde(default)]
    pub license: String,
    /// The files this computer would download: `mlx` or `gguf`.
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub quantization: String,
    /// The size of that download.
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default)]
    pub fit: RunnerFit,
    /// The runner's reason for `fit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit_detail: Option<String>,
    #[serde(default)]
    pub installed: bool,
}

/// `GET /v1/runner/catalog`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunnerCatalogResponse {
    pub running: bool,
    /// Why there are no models, while the runner is not running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub models: Vec<RunnerCatalogEntry>,
}

/// A model on the runner's disk.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunnerInstalledModel {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub quantization: String,
    /// The engine that runs it, or would.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<RunnerEngine>,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_length: Option<u64>,
    #[serde(default)]
    pub capabilities: RunnerCapabilities,
    /// In memory now, so its next answer starts at once.
    #[serde(default)]
    pub loaded: bool,
    /// The memory it takes while loaded.
    #[serde(default)]
    pub memory_bytes: u64,
}

/// `GET /v1/runner/models`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunnerModelsResponse {
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub models: Vec<RunnerInstalledModel>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RunnerDownloadState {
    Queued,
    Downloading,
    /// All of it is here and is checked against its checksums.
    Verifying,
    Completed,
    Cancelled,
    Failed,
    #[default]
    #[serde(other)]
    Unknown,
}

impl RunnerDownloadState {
    /// Nothing more happens to it.
    #[must_use]
    pub const fn is_over(self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled | Self::Failed)
    }
}

/// A model on its way to the runner's disk.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunnerDownload {
    pub id: String,
    pub model: String,
    pub state: RunnerDownloadState,
    #[serde(default)]
    pub total_bytes: u64,
    #[serde(default)]
    pub downloaded_bytes: u64,
    #[serde(default)]
    pub bytes_per_second: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl RunnerDownload {
    /// How much of it is here, from 0 to 1; none while its size is unknown.
    #[must_use]
    #[allow(clippy::cast_precision_loss)] // a share of a bar
    pub fn fraction(&self) -> Option<f64> {
        if self.state == RunnerDownloadState::Completed {
            return Some(1.0);
        }
        (self.total_bytes > 0)
            .then(|| (self.downloaded_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0))
    }

    /// The seconds left at the present speed; none when that says nothing.
    #[must_use]
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    pub fn seconds_left(&self) -> Option<u64> {
        let left = self.total_bytes.checked_sub(self.downloaded_bytes)?;
        (left > 0 && self.bytes_per_second.is_finite() && self.bytes_per_second >= 1.0)
            .then(|| (left as f64 / self.bytes_per_second).ceil() as u64)
    }
}

/// `GET /v1/runner/downloads`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunnerDownloadsResponse {
    pub running: bool,
    pub downloads: Vec<RunnerDownload>,
}

/// `POST /v1/runner/models/pull`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunnerPullRequest {
    /// A model of the hub (`qwen3:4b`), or one the runner knows how to find.
    pub model: String,
    /// Only download this format, gguf or mlx; the runner chooses for this computer when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
}

/// `POST /v1/runner/engine`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunnerEngineRequest {
    pub engine: RunnerEngine,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum RunnerPeerHealth {
    Online,
    Degraded,
    #[default]
    #[serde(other)]
    Offline,
}

/// Another computer paired with this one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunnerPeer {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub address: String,
    pub health: RunnerPeerHealth,
    #[serde(default)]
    pub free_memory_bytes: u64,
    #[serde(default)]
    pub total_memory_bytes: u64,
    #[serde(default)]
    pub loaded_models: Vec<String>,
    #[serde(default)]
    pub active_requests: u32,
}

/// `GET /v1/runner/cluster`. A pairing PIN is never passed on: it is for
/// whoever sits at the runner's own dashboard.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunnerClusterSummary {
    pub running: bool,
    /// Cluster mode is on.
    pub enabled: bool,
    #[serde(default)]
    pub node_name: String,
    #[serde(default)]
    pub peers: Vec<RunnerPeer>,
    /// Runners seen on the network that are not paired.
    #[serde(default)]
    pub nearby: u32,
}

/// A size as disks and downloads are sold: 1 GB is a thousand million bytes.
#[must_use]
#[allow(clippy::cast_precision_loss)] // one decimal is shown
pub fn disk_size(bytes: u64) -> String {
    let bytes = bytes as f64;
    match bytes {
        _ if bytes >= 1e9 => format!("{:.1} GB", bytes / 1e9),
        _ if bytes >= 1e6 => format!("{:.0} MB", bytes / 1e6),
        _ => format!("{:.0} kB", bytes / 1e3),
    }
}

/// Memory as computers are sold: 1 GB is 2^30 bytes.
#[must_use]
pub fn memory_size(bytes: u64) -> String {
    format!("{} GB", bytes.saturating_add(1 << 29) >> 30)
}

/// A wait in its two largest units (`1m 15s`).
#[must_use]
pub fn wait_length(seconds: u64) -> String {
    match seconds {
        0..=59 => format!("{seconds}s"),
        60..=3_599 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3_600, seconds % 3_600 / 60),
    }
}

/// Where the runner is and how to reach it, for programs on this computer.
#[derive(Clone, PartialEq, Eq)]
pub struct RunnerAddress {
    /// The root of its API, with no slash at the end.
    pub url: String,
    /// The folder with its token and models.
    pub home: Option<PathBuf>,
}

/// Without the home folder, whose path names the person.
impl fmt::Debug for RunnerAddress {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RunnerAddress")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

impl RunnerAddress {
    /// As `PENGBY_RUNNER_URL`, or `PENGBY_RUNNER_HOST` and
    /// `PENGBY_RUNNER_PORT`, and `PENGBY_RUNNER_HOME` say, else where the
    /// runner is by default.
    #[must_use]
    pub fn from_env() -> Self {
        Self::from_vars(
            |name| std::env::var(name).ok(),
            crate::home_dir().as_deref(),
        )
    }

    /// [`Self::from_env`] for other variables and another person's home.
    pub fn from_vars(read: impl Fn(&str) -> Option<String>, home: Option<&Path>) -> Self {
        let read = |name: &str| {
            read(name)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        let url = read("PENGBY_RUNNER_URL")
            .and_then(|url| root_of(&url))
            .or_else(|| {
                let (host, port) = (read("PENGBY_RUNNER_HOST"), read("PENGBY_RUNNER_PORT"));
                (host.is_some() || port.is_some())
                    .then(|| listener(host.as_deref(), port.as_deref()))
                    .flatten()
            })
            .unwrap_or_else(|| RUNNER_URL.to_owned());
        let folder = match read("PENGBY_RUNNER_HOME") {
            Some(folder) => Some(below_home(&folder, home)),
            None => default_runner_home(cfg!(windows), read, home),
        };
        Self { url, home: folder }
    }

    /// The runner's own web page.
    #[must_use]
    pub fn dashboard_url(&self) -> String {
        format!("{}/ui", self.url)
    }

    /// Whether the address is on this computer.
    #[must_use]
    pub fn is_local(&self) -> bool {
        url::Url::parse(&self.url).is_ok_and(|url| match url.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
            None => false,
        })
    }

    /// The key the runner asks its clients for, which it keeps in its home
    /// folder. Read each time: the runner writes it when it first starts.
    #[must_use]
    pub fn token(&self) -> Option<String> {
        let token = std::fs::read_to_string(self.home.as_ref()?.join("token")).ok()?;
        let token = token.trim();
        // One that cannot be sent in a header is no token.
        (!token.is_empty() && token.bytes().all(|byte| byte.is_ascii_graphic()))
            .then(|| token.to_owned())
    }
}

/// The folder the runner keeps its token and models in unless told otherwise:
/// on Windows in the person's local app data, elsewhere below `home`. Only
/// the runner for Windows looks at `LOCALAPPDATA`, which a Linux shell opened
/// from Windows may have as well.
fn default_runner_home(
    windows: bool,
    read: impl Fn(&str) -> Option<String>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    windows
        .then(|| read("LOCALAPPDATA"))
        .flatten()
        .map(|data| PathBuf::from(data).join("pengby").join("runner"))
        .or_else(|| home.map(|home| home.join(".local/share/pengby/runner")))
}

/// `~/x` below `home`, on Windows `~\x` too; any other path as it is.
fn below_home(path: &str, home: Option<&Path>) -> PathBuf {
    let below = path
        .strip_prefix("~/")
        .or_else(|| path.strip_prefix("~\\").filter(|_| cfg!(windows)));
    match (below, home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}

/// The API's root in an address a person wrote: without a scheme it is
/// `http`, and the API's or the dashboard's own path at the end is left out,
/// as is anything that signs in.
fn root_of(address: &str) -> Option<String> {
    let address = if address.contains("://") {
        address.to_owned()
    } else {
        format!("http://{address}")
    };
    let mut url = url::Url::parse(&address).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return None;
    }
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_query(None);
    url.set_fragment(None);
    reachable(&mut url);
    let root = url.as_str().trim_end_matches('/');
    let root = root
        .strip_suffix("/v1")
        .or_else(|| root.strip_suffix("/ui"))
        .unwrap_or(root);
    Some(root.trim_end_matches('/').to_owned())
}

/// The address of a runner told to listen on `host` and `port`.
fn listener(host: Option<&str>, port: Option<&str>) -> Option<String> {
    let host = host.unwrap_or("127.0.0.1");
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let port: u16 = port.map_or(Some(11440), |port| port.parse().ok())?;
    root_of(&format!("http://{host}:{port}"))
}

/// A runner that listens on every address is reached on this computer, and
/// `localhost` as `127.0.0.1`, where the runner listens for it.
fn reachable(url: &mut url::Url) {
    let host = match url.host() {
        Some(url::Host::Ipv4(ip)) if ip.is_unspecified() => "127.0.0.1",
        Some(url::Host::Ipv6(ip)) if ip.is_unspecified() => "[::1]",
        Some(url::Host::Domain(name)) if name.eq_ignore_ascii_case("localhost") => "127.0.0.1",
        _ => return,
    };
    let _ = url.set_host(Some(host));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn address(vars: &[(&str, &str)]) -> RunnerAddress {
        RunnerAddress::from_vars(
            |name| {
                vars.iter()
                    .find(|(known, _)| *known == name)
                    .map(|(_, value)| (*value).to_owned())
            },
            Some(Path::new("/home/sam")),
        )
    }

    #[test]
    fn the_runner_is_found_where_the_person_put_it() {
        let usual = address(&[]);
        assert_eq!(usual.url, "http://127.0.0.1:11440");
        assert_eq!(usual.dashboard_url(), "http://127.0.0.1:11440/ui");
        assert_eq!(
            usual.home.as_deref(),
            Some(Path::new("/home/sam/.local/share/pengby/runner"))
        );
        for (vars, url) in [
            (
                vec![("PENGBY_RUNNER_URL", "http://studio.local:9000/")],
                "http://studio.local:9000",
            ),
            (
                vec![("PENGBY_RUNNER_URL", "studio.local:9000/v1")],
                "http://studio.local:9000",
            ),
            (
                vec![(
                    "PENGBY_RUNNER_URL",
                    "https://sam:pw@models.example/run/ui?x=1#y",
                )],
                "https://models.example/run",
            ),
            // The address wins over the parts of one.
            (
                vec![
                    ("PENGBY_RUNNER_URL", "http://10.0.0.5:1"),
                    ("PENGBY_RUNNER_PORT", "2"),
                ],
                "http://10.0.0.5:1",
            ),
            (
                vec![("PENGBY_RUNNER_PORT", "12000")],
                "http://127.0.0.1:12000",
            ),
            (
                vec![
                    ("PENGBY_RUNNER_HOST", "0.0.0.0"),
                    ("PENGBY_RUNNER_PORT", "12000"),
                ],
                "http://127.0.0.1:12000",
            ),
            (vec![("PENGBY_RUNNER_HOST", "::")], "http://[::1]:11440"),
            (
                vec![("PENGBY_RUNNER_HOST", "localhost")],
                "http://127.0.0.1:11440",
            ),
            // What cannot be an address counts for nothing.
            (vec![("PENGBY_RUNNER_URL", "file:///etc")], RUNNER_URL),
            (vec![("PENGBY_RUNNER_URL", "  ")], RUNNER_URL),
            (vec![("PENGBY_RUNNER_PORT", "many")], RUNNER_URL),
        ] {
            assert_eq!(address(&vars).url, url, "{vars:?}");
        }
        assert_eq!(
            address(&[("PENGBY_RUNNER_HOME", "~/models")])
                .home
                .as_deref(),
            Some(Path::new("/home/sam/models"))
        );
    }

    #[test]
    fn the_runners_folder_is_where_its_system_keeps_app_data() {
        let home = Path::new("/home/sam");
        let below_home = home.join(".local/share/pengby/runner");
        let folder = |windows, data: Option<&str>, home| {
            let read = |name: &str| (name == "LOCALAPPDATA").then(|| data.map(str::to_owned));
            default_runner_home(windows, |name| read(name).flatten(), home)
        };
        let data = r"C:\Users\sam\AppData\Local";
        let local = Path::new(data).join("pengby").join("runner");
        assert_eq!(folder(true, Some(data), Some(home)), Some(local.clone()));
        // It needs no home folder, and does without the variable.
        assert_eq!(folder(true, Some(data), None), Some(local));
        assert_eq!(folder(true, None, Some(home)), Some(below_home.clone()));
        assert_eq!(folder(true, None, None), None);
        // Elsewhere the variable is another system's.
        assert_eq!(folder(false, Some(data), Some(home)), Some(below_home));

        // As this system has it, an empty variable is an unset one, and the
        // folder the person chose comes first.
        let vars = [("LOCALAPPDATA", data)];
        assert_eq!(
            address(&vars).home,
            folder(cfg!(windows), Some(data), Some(home))
        );
        assert_eq!(address(&[("LOCALAPPDATA", " ")]).home, address(&[]).home);
        assert_eq!(
            address(&[vars[0], ("PENGBY_RUNNER_HOME", "/models")]).home,
            Some(PathBuf::from("/models"))
        );
    }

    #[test]
    fn the_install_command_is_for_this_system() {
        assert_eq!(
            runner_install_command(),
            if cfg!(windows) {
                "irm https://pengby.com/install-runner.ps1 | iex"
            } else {
                "curl -fsSL https://pengby.com/install-runner.sh | sh"
            }
        );
    }

    #[test]
    fn only_an_address_on_this_computer_is_local() {
        for (url, local) in [
            ("http://127.0.0.1:11440", true),
            ("http://localhost:11440", true),
            ("http://[::1]:11440", true),
            ("http://127.0.0.1.example.com", false),
            ("http://192.168.1.4:11440", false),
        ] {
            assert_eq!(
                address(&[("PENGBY_RUNNER_URL", url)]).is_local(),
                local,
                "{url}"
            );
        }
    }

    #[test]
    fn a_token_is_read_only_when_it_can_be_sent() {
        let home = crate::test_folder().join(format!("runner-token-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&home).unwrap();
        let runner = RunnerAddress {
            url: RUNNER_URL.into(),
            home: Some(home.clone()),
        };
        assert_eq!(runner.token(), None);
        for (text, token) in [
            ("abc123\n", Some("abc123")),
            ("  \n", None),
            ("two\nlines", None),
        ] {
            std::fs::write(home.join("token"), text).unwrap();
            assert_eq!(runner.token().as_deref(), token, "{text:?}");
        }
        std::fs::remove_dir_all(&home).unwrap();
        assert!(!format!("{runner:?}").contains("runner-token"));
    }

    #[test]
    fn engines_go_by_their_names() {
        for engine in RunnerEngine::ALL {
            assert_eq!(engine.id().parse(), Ok(engine));
            assert_eq!(serde_json::to_value(engine).unwrap(), json!(engine.id()));
        }
        assert_eq!(" MLX ".parse(), Ok(RunnerEngine::Mlx));
        assert!("gpu".parse::<RunnerEngine>().unwrap_err().contains("auto"));
        assert!(serde_json::from_value::<RunnerEngineRequest>(json!({"engine": "gpu"})).is_err());
    }

    #[test]
    fn a_download_names_a_format_only_when_one_is_wanted() {
        for (format, body) in [
            (None, json!({"model": "qwen3:4b"})),
            (
                Some("mlx".to_owned()),
                json!({"model": "qwen3:4b", "format": "mlx"}),
            ),
        ] {
            let request = RunnerPullRequest {
                model: "qwen3:4b".into(),
                format,
            };
            assert_eq!(serde_json::to_value(&request).unwrap(), body);
            assert_eq!(
                serde_json::from_value::<RunnerPullRequest>(body).unwrap(),
                request
            );
        }
    }

    #[test]
    fn words_a_newer_runner_uses_are_not_errors() {
        assert_eq!(
            serde_json::from_value::<RunnerFit>(json!("on_the_moon")).unwrap(),
            RunnerFit::Unknown
        );
        assert_eq!(
            serde_json::from_value::<RunnerDownloadState>(json!("paused")).unwrap(),
            RunnerDownloadState::Unknown
        );
        assert!(!RunnerDownloadState::Unknown.is_over());
        assert_eq!(
            serde_json::to_value(RunnerFit::ClusterSplit).unwrap(),
            json!("cluster_split")
        );
    }

    #[test]
    fn a_download_says_how_far_it_is() {
        let mut download = RunnerDownload {
            total_bytes: 1_000,
            downloaded_bytes: 250,
            bytes_per_second: 100.0,
            state: RunnerDownloadState::Downloading,
            ..RunnerDownload::default()
        };
        assert_eq!(download.fraction(), Some(0.25));
        assert_eq!(download.seconds_left(), Some(8));
        download.bytes_per_second = 0.0;
        assert_eq!(download.seconds_left(), None);
        download.total_bytes = 0;
        assert_eq!((download.fraction(), download.seconds_left()), (None, None));
        download.state = RunnerDownloadState::Completed;
        assert_eq!(download.fraction(), Some(1.0));
    }
}
