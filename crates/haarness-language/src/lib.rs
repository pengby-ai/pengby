//! Workspace-scoped formatter and Language Server Protocol process host.
//!
//! The host deliberately speaks JSON-RPC directly instead of exposing LSP
//! transport types across the rest of Pengby. Servers are lazy: touching a
//! matching file starts at most one process for that configured server. A
//! missing or broken optional server never makes a successful file edit fail.

mod memory;

use futures::future::join_all;
use memory::{Doing, Tenant};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as SyncMutex, OnceLock, RwLock as SyncRwLock, Weak};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, Notify, RwLock, oneshot};
use tokio_util::sync::{CancellationToken, DropGuard};

const DEFAULT_DIAGNOSTIC_TIMEOUT_MS: u64 = 2_000;
const DEFAULT_REQUEST_TIMEOUT_MS: u64 = 10_000;
const MAX_MESSAGE_BYTES: usize = 16 * 1_024 * 1_024;
const MAX_DIAGNOSTICS: usize = 100;
/// What all running language servers of a workspace may hold together, unless
/// the configuration says otherwise.
pub const DEFAULT_MAX_MEMORY_MB: u64 = 2_048;
/// How long a server may take to read what it is sent before it counts as
/// hung and is stopped.
const WRITE_WITHIN: Duration = Duration::from_secs(10);
/// After a server's process has ended, how long its last words are read: a
/// process it left behind may hold its output open for as long as that runs.
const LAST_WORDS: Duration = Duration::from_millis(200);
/// A call that has waited this long on a server that says nothing waits in
/// vain, unless the server's own timeouts allow it longer.
const STUCK_AFTER: Duration = Duration::from_secs(30);

fn true_value() -> bool {
    true
}

fn default_diagnostic_timeout_ms() -> u64 {
    DEFAULT_DIAGNOSTIC_TIMEOUT_MS
}

fn default_request_timeout_ms() -> u64 {
    DEFAULT_REQUEST_TIMEOUT_MS
}

fn default_formatter_timeout_ms() -> u64 {
    30_000
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct LspConfig {
    pub enabled: bool,
    pub builtins: bool,
    pub diagnostic_timeout_ms: u64,
    pub request_timeout_ms: u64,
    pub servers: BTreeMap<String, LspServerConfig>,
    /// Idle clients are stopped and restarted on demand.
    pub idle_timeout_ms: u64,
    pub max_clients: usize,
    /// The memory, in MiB, all running servers may hold together with what
    /// they started ([`DEFAULT_MAX_MEMORY_MB`] when unset); `0` sets no
    /// limit. Above it the servers unused longest are stopped.
    #[serde(alias = "maxMemoryMb")]
    pub max_memory_mb: Option<u64>,
    /// How often running servers are looked at: whether they fit in the
    /// memory limit and have been idle too long.
    pub watch_interval_ms: u64,
}

impl LspConfig {
    /// The memory limit in effect, in KiB; none when it is turned off.
    fn memory_limit_kib(&self) -> Option<u64> {
        match self.max_memory_mb.unwrap_or(DEFAULT_MAX_MEMORY_MB) {
            0 => None,
            mib => Some(mib.saturating_mul(1_024)),
        }
    }

    fn watch_interval(&self) -> Duration {
        Duration::from_millis(
            self.watch_interval_ms
                .min(self.idle_timeout_ms / 2)
                .clamp(10, 60_000),
        )
    }

    /// How long a call may wait on `server` in silence before the server
    /// counts as stuck: past every timeout that would have ended the wait.
    fn stuck_after(&self, server: &LspServerConfig) -> Duration {
        let request = server.request_timeout_ms.unwrap_or(self.request_timeout_ms);
        let diagnostics = server
            .diagnostic_timeout_ms
            .unwrap_or(self.diagnostic_timeout_ms);
        Duration::from_millis(request.max(diagnostics))
            .saturating_add(Duration::from_secs(5))
            .max(STUCK_AFTER)
    }
}

impl Default for LspConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            builtins: true,
            diagnostic_timeout_ms: default_diagnostic_timeout_ms(),
            request_timeout_ms: default_request_timeout_ms(),
            servers: BTreeMap::new(),
            idle_timeout_ms: 600_000,
            max_clients: 6,
            max_memory_mb: None,
            watch_interval_ms: 30_000,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct LspServerConfig {
    pub initialize_timeout_ms: Option<u64>,
    pub request_timeout_ms: Option<u64>,
    pub diagnostic_timeout_ms: Option<u64>,
    pub enabled: bool,
    pub command: Vec<String>,
    pub extensions: Vec<String>,
    pub filenames: Vec<String>,
    pub language_ids: BTreeMap<String, String>,
    pub environment: BTreeMap<String, String>,
    pub initialization: Value,
}

impl Default for LspServerConfig {
    fn default() -> Self {
        Self {
            initialize_timeout_ms: None,
            request_timeout_ms: None,
            diagnostic_timeout_ms: None,
            enabled: true_value(),
            command: Vec::new(),
            extensions: Vec::new(),
            filenames: Vec::new(),
            language_ids: BTreeMap::new(),
            environment: BTreeMap::new(),
            initialization: Value::Object(serde_json::Map::new()),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct FormatterConfig {
    pub enabled: bool,
    pub builtins: bool,
    pub formatters: BTreeMap<String, FormatterDefinition>,
}

impl Default for FormatterConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            builtins: true,
            formatters: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct FormatterDefinition {
    pub enabled: bool,
    pub command: Vec<String>,
    pub extensions: Vec<String>,
    pub filenames: Vec<String>,
    pub environment: BTreeMap<String, String>,
    pub timeout_ms: u64,
}

impl Default for FormatterDefinition {
    fn default() -> Self {
        Self {
            enabled: true_value(),
            command: Vec::new(),
            extensions: Vec::new(),
            filenames: Vec::new(),
            environment: BTreeMap::new(),
            timeout_ms: default_formatter_timeout_ms(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Position {
    pub line: u32,
    pub character: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnostic {
    pub server: String,
    pub file: String,
    pub range: Range,
    pub severity: Option<u8>,
    pub code: Option<String>,
    pub source: Option<String>,
    pub message: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanguageStatus {
    pub id: String,
    pub status: String,
    pub extensions: Vec<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FormatterStatus {
    pub id: String,
    pub status: String,
    pub extensions: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileReport {
    pub file: PathBuf,
    pub formatted_by: Vec<String>,
    pub diagnostics: Vec<Diagnostic>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug)]
pub enum Operation {
    Definition,
    References,
    Hover,
    DocumentSymbols,
    WorkspaceSymbols,
    Implementation,
    PrepareCallHierarchy,
    IncomingCalls,
    OutgoingCalls,
}

impl Operation {
    fn method(self) -> &'static str {
        match self {
            Self::Definition => "textDocument/definition",
            Self::References => "textDocument/references",
            Self::Hover => "textDocument/hover",
            Self::DocumentSymbols => "textDocument/documentSymbol",
            Self::WorkspaceSymbols => "workspace/symbol",
            Self::Implementation => "textDocument/implementation",
            Self::PrepareCallHierarchy => "textDocument/prepareCallHierarchy",
            Self::IncomingCalls => "callHierarchy/incomingCalls",
            Self::OutgoingCalls => "callHierarchy/outgoingCalls",
        }
    }
}

struct ServerSlot {
    config: LspServerConfig,
    /// One running server per folder it was started for: the project
    /// folder, or a chat's own folder, whose files it then sees alone.
    clients: Mutex<BTreeMap<PathBuf, Arc<Client>>>,
    error: RwLock<Option<String>>,
    retry_after: Mutex<Option<Instant>>,
}

pub struct LanguageService {
    workspace: PathBuf,
    state: SyncRwLock<Arc<LanguageState>>,
}

struct LanguageState {
    lifecycle: Mutex<()>,
    sweeping: AtomicBool,
    closed: AtomicBool,
    lsp: LspConfig,
    formatters: BTreeMap<String, FormatterDefinition>,
    servers: BTreeMap<String, Arc<ServerSlot>>,
}

impl LanguageService {
    #[must_use]
    pub fn new(workspace: PathBuf, lsp: LspConfig, formatter: FormatterConfig) -> Self {
        let mut servers = if lsp.enabled && lsp.builtins {
            builtin_servers()
        } else {
            BTreeMap::new()
        };
        if lsp.enabled {
            for (id, config) in &lsp.servers {
                if config.enabled {
                    servers.insert(id.clone(), config.clone());
                } else {
                    servers.remove(id);
                }
            }
        }
        let mut formatters = if formatter.enabled && formatter.builtins {
            builtin_formatters()
        } else {
            BTreeMap::new()
        };
        if formatter.enabled {
            for (id, config) in formatter.formatters {
                if config.enabled {
                    formatters.insert(id, config);
                } else {
                    formatters.remove(&id);
                }
            }
        }
        let servers = servers
            .into_iter()
            .map(|(id, config)| {
                (
                    id,
                    Arc::new(ServerSlot {
                        config,
                        clients: Mutex::new(BTreeMap::new()),
                        error: RwLock::new(None),
                        retry_after: Mutex::new(None),
                    }),
                )
            })
            .collect();
        Self {
            workspace,
            state: SyncRwLock::new(Arc::new(LanguageState {
                lifecycle: Mutex::new(()),
                sweeping: AtomicBool::new(false),
                closed: AtomicBool::new(false),
                lsp,
                formatters,
                servers,
            })),
        }
    }

    fn state(&self) -> Arc<LanguageState> {
        self.state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Install new formatter/LSP definitions for future calls, then stop any
    /// processes that belonged to the retired generation.
    pub async fn reload(&self, lsp: LspConfig, formatter: FormatterConfig) {
        let previous = self.replace_state(lsp, formatter);
        shutdown_language_state(&previous).await;
    }

    /// Synchronous generation swap for a wider application reload
    /// transaction. Retired processes drain asynchronously after new calls
    /// can already see the replacement definitions.
    pub fn replace_config(&self, lsp: LspConfig, formatter: FormatterConfig) {
        let previous = self.replace_state(lsp, formatter);
        tokio::spawn(async move {
            shutdown_language_state(&previous).await;
        });
    }

    fn replace_state(&self, lsp: LspConfig, formatter: FormatterConfig) -> Arc<LanguageState> {
        let replacement = Self::new(self.workspace.clone(), lsp, formatter).state();
        {
            let mut state = self
                .state
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            std::mem::replace(&mut *state, replacement)
        }
    }

    #[must_use]
    pub fn active(&self) -> bool {
        let state = self.state();
        !state.servers.is_empty() || !state.formatters.is_empty()
    }

    /// Format and diagnose `files` of a call that works in `root` (the
    /// project folder, or a chat's own folder inside it).
    pub async fn process_files(
        self: &Arc<Self>,
        files: Vec<PathBuf>,
        root: &Path,
        cancel: CancellationToken,
    ) -> Vec<FileReport> {
        let reports = self.format_files(files, root, cancel.clone()).await;
        self.diagnose_files(reports, root, cancel).await
    }

    /// The formatting half of [`Self::process_files`], for a caller that
    /// holds the files while they are rewritten but not while language
    /// servers answer.
    pub async fn format_files(
        self: &Arc<Self>,
        files: Vec<PathBuf>,
        root: &Path,
        cancel: CancellationToken,
    ) -> Vec<FileReport> {
        let futures = files.into_iter().map(|file| {
            let service = Arc::clone(self);
            let cancel = cancel.clone();
            let root = root.to_path_buf();
            async move { service.format_file(file, &root, cancel).await }
        });
        join_all(futures).await
    }

    /// The diagnostics half of [`Self::process_files`]: each report gains
    /// what the language servers say about its file.
    pub async fn diagnose_files(
        self: &Arc<Self>,
        reports: Vec<FileReport>,
        root: &Path,
        cancel: CancellationToken,
    ) -> Vec<FileReport> {
        let futures = reports.into_iter().map(|report| {
            let service = Arc::clone(self);
            let cancel = cancel.clone();
            let root = root.to_path_buf();
            async move { service.diagnose_file(report, &root, cancel).await }
        });
        join_all(futures).await
    }

    pub async fn process_file(
        &self,
        file: PathBuf,
        root: &Path,
        cancel: CancellationToken,
    ) -> FileReport {
        let report = self.format_file(file, root, cancel.clone()).await;
        self.diagnose_file(report, root, cancel).await
    }

    async fn format_file(
        &self,
        file: PathBuf,
        root: &Path,
        cancel: CancellationToken,
    ) -> FileReport {
        let state = self.state();
        let mut report = FileReport {
            file: file.clone(),
            ..FileReport::default()
        };
        let Some(root) = self.root(root) else {
            return report;
        };
        if !file.is_file() || !inside(&root, &file) {
            return report;
        }
        for (id, formatter) in &state.formatters {
            if !matches_file(
                formatter.extensions.as_slice(),
                formatter.filenames.as_slice(),
                &file,
            ) {
                continue;
            }
            match self.run_formatter(formatter, &file, &root, &cancel).await {
                Ok(true) => report.formatted_by.push(id.clone()),
                Ok(false) => {}
                Err(error) => report.warnings.push(format!("formatter {id}: {error}")),
            }
        }
        report
    }

    async fn diagnose_file(
        &self,
        mut report: FileReport,
        root: &Path,
        cancel: CancellationToken,
    ) -> FileReport {
        let state = self.state();
        let Some(root) = self.root(root) else {
            return report;
        };
        let file = report.file.clone();
        if !state.lsp.enabled || !file.is_file() || !inside(&root, &file) {
            return report;
        }
        for (id, slot) in Self::matching_servers(&state, &file) {
            match self.client(&state, &id, &slot, &root, &cancel).await {
                Ok(client) => match client
                    .touch(
                        &file,
                        slot.config
                            .diagnostic_timeout_ms
                            .unwrap_or(state.lsp.diagnostic_timeout_ms),
                        &cancel,
                    )
                    .await
                {
                    Ok(mut diagnostics) => report.diagnostics.append(&mut diagnostics),
                    Err(error) => report.warnings.push(format!("LSP {id}: {error}")),
                },
                Err(error) => {
                    tracing::debug!(server = id, %error, "optional LSP unavailable");
                }
            }
        }
        report.diagnostics.truncate(MAX_DIAGNOSTICS);
        report
    }

    pub async fn touch(&self, file: &Path, root: &Path, cancel: &CancellationToken) {
        let state = self.state();
        let Some(root) = self.root(root) else {
            return;
        };
        if !state.lsp.enabled || !file.is_file() || !inside(&root, file) {
            return;
        }
        for (id, slot) in Self::matching_servers(&state, file) {
            if let Ok(client) = self.client(&state, &id, &slot, &root, cancel).await {
                let _ = client.touch(file, 0, cancel).await;
            }
        }
    }

    /// Ask the language servers of `root` (where the call works) about
    /// `file`. A server started for a chat's own folder answers only with
    /// places inside it.
    #[allow(clippy::too_many_arguments)] // one query's position, text and scope
    pub async fn query(
        &self,
        operation: Operation,
        file: &Path,
        root: &Path,
        line: u32,
        character: u32,
        query: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<Value, String> {
        let state = self.state();
        let root = self
            .root(root)
            .ok_or_else(|| "the folder is not inside the project".to_owned())?;
        let project = self.canonical_workspace();
        let chat_folder = project != root;
        let matches = Self::matching_servers(&state, file);
        if matches.is_empty() {
            return Err("no configured language server handles this file".into());
        }
        let mut results = Vec::new();
        let mut errors = Vec::new();
        for (id, slot) in matches {
            let client = match self.client(&state, &id, &slot, &root, cancel).await {
                Ok(client) => client,
                Err(error) => {
                    errors.push(format!("{id}: {error}"));
                    continue;
                }
            };
            if let Err(error) = client.touch(file, 0, cancel).await {
                errors.push(format!("{id}: {error}"));
                continue;
            }
            let uri = file_uri(file)?;
            let params = match operation {
                Operation::WorkspaceSymbols => json!({"query": query.unwrap_or_default()}),
                Operation::References => json!({
                    "textDocument": {"uri": uri},
                    "position": {"line": line, "character": character},
                    "context": {"includeDeclaration": true}
                }),
                Operation::IncomingCalls | Operation::OutgoingCalls => {
                    let prepared = client
                        .request(
                            Operation::PrepareCallHierarchy.method(),
                            json!({
                                "textDocument": {"uri": uri},
                                "position": {"line": line, "character": character}
                            }),
                            slot.config
                                .request_timeout_ms
                                .unwrap_or(state.lsp.request_timeout_ms),
                            cancel,
                        )
                        .await;
                    let item = match prepared {
                        Ok(Value::Array(items)) => items.into_iter().next(),
                        Ok(Value::Null) => None,
                        Ok(item) => Some(item),
                        Err(error) => {
                            errors.push(format!("{id}: {error}"));
                            continue;
                        }
                    };
                    let Some(item) = item else {
                        errors.push(format!("{id}: no call hierarchy item at this position"));
                        continue;
                    };
                    json!({"item": item})
                }
                Operation::DocumentSymbols => json!({"textDocument": {"uri": uri}}),
                _ => json!({
                    "textDocument": {"uri": uri},
                    "position": {"line": line, "character": character}
                }),
            };
            match client
                .request(
                    operation.method(),
                    params,
                    slot.config
                        .request_timeout_ms
                        .unwrap_or(state.lsp.request_timeout_ms),
                    cancel,
                )
                .await
            {
                Ok(mut value) => {
                    if chat_folder {
                        keep_places_of(&mut value, &root, &project);
                    }
                    results.push(json!({"server": id, "result": value}));
                }
                Err(error) => errors.push(format!("{id}: {error}")),
            }
        }
        if results.is_empty() {
            return Err(if errors.is_empty() {
                "no language server returned a result".into()
            } else {
                errors.join("; ")
            });
        }
        Ok(json!({"results": results, "errors": errors}))
    }

    pub async fn status(&self) -> Vec<LanguageStatus> {
        let state = self.state();
        let mut result = Vec::new();
        for (id, slot) in &state.servers {
            let client = slot.clients.lock().await.values().next().cloned();
            // A server that is not installed is missing, whatever launching
            // it anyway reported.
            let missing = client.is_none()
                && !executable_available(
                    &slot.config.command,
                    &slot.config.environment,
                    &self.workspace,
                );
            let status = match &client {
                Some(client) if client.usable() => "running".into(),
                Some(_) => "stopped".into(),
                None if missing => "missing".into(),
                None if slot.error.read().await.is_some() => "error".into(),
                None => "idle".into(),
            };
            result.push(LanguageStatus {
                id: id.clone(),
                status,
                extensions: slot.config.extensions.clone(),
                error: if missing {
                    None
                } else {
                    slot.error.read().await.clone()
                },
            });
        }
        result
    }

    #[must_use]
    pub fn formatter_status(&self) -> Vec<FormatterStatus> {
        self.state()
            .formatters
            .iter()
            .map(|(id, formatter)| FormatterStatus {
                id: id.clone(),
                status: if executable_available(
                    &formatter.command,
                    &formatter.environment,
                    &self.workspace,
                ) {
                    "available".into()
                } else {
                    "missing".into()
                },
                extensions: formatter.extensions.clone(),
            })
            .collect()
    }

    pub async fn shutdown(&self) {
        shutdown_language_state(&self.state()).await;
    }

    fn matching_servers(state: &LanguageState, file: &Path) -> Vec<(String, Arc<ServerSlot>)> {
        state
            .servers
            .iter()
            .filter(|(_, slot)| {
                matches_file(
                    slot.config.extensions.as_slice(),
                    slot.config.filenames.as_slice(),
                    file,
                )
            })
            .map(|(id, slot)| (id.clone(), Arc::clone(slot)))
            .collect()
    }

    async fn client(
        &self,
        state: &Arc<LanguageState>,
        id: &str,
        slot: &Arc<ServerSlot>,
        root: &Path,
        cancel: &CancellationToken,
    ) -> Result<Lease, String> {
        let _lifecycle = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err("language server request cancelled".into()),
            guard = state.lifecycle.lock() => guard,
        };
        if state.closed.load(Ordering::SeqCst) {
            return Err("language service is shutting down".into());
        }
        if !state.sweeping.swap(true, Ordering::SeqCst) {
            tokio::spawn(watch(Arc::downgrade(state), state.lsp.watch_interval()));
        }
        let running = slot.clients.lock().await.get(root).cloned();
        if let Some(client) = running.filter(|client| client.usable()) {
            return Ok(Lease::new(client).await);
        }
        if slot.config.command.is_empty() {
            return Err("server command is empty".into());
        }
        {
            let retry_after = slot.retry_after.lock().await;
            if retry_after.is_some_and(|retry_after| retry_after > Instant::now()) {
                return Err(slot
                    .error
                    .read()
                    .await
                    .clone()
                    .unwrap_or_else(|| "server launch is in retry backoff".into()));
            }
        }
        // Said at once: measuring takes a while and would change nothing.
        if all_at_work(state).await {
            return Err("language server capacity is busy".into());
        }
        let held = measure(state).await;
        let left = reap(state, true, &held).await;
        if left.clients >= state.lsp.max_clients.max(1) {
            return Err("language server capacity is busy".into());
        }
        if let Some(limit) = state.lsp.memory_limit_kib()
            && left.kib > limit
        {
            return Err(format!(
                "the language servers at work hold {} MB, more than their {} MB limit (lsp.max_memory_mb), so no other starts yet",
                left.kib / 1_024,
                limit / 1_024
            ));
        }
        match Client::spawn(
            id.to_owned(),
            slot.config.clone(),
            root.to_path_buf(),
            slot.config
                .initialize_timeout_ms
                .or(slot.config.request_timeout_ms)
                .unwrap_or(state.lsp.request_timeout_ms),
            cancel,
        )
        .await
        {
            Ok(client) => {
                *slot.error.write().await = None;
                *slot.retry_after.lock().await = None;
                slot.clients
                    .lock()
                    .await
                    .insert(root.to_path_buf(), Arc::clone(&client));
                forget_when_gone(state, slot, root, &client);
                Ok(Lease::new(client).await)
            }
            Err(error) => {
                *slot.error.write().await = Some(error.clone());
                *slot.retry_after.lock().await = Some(Instant::now() + Duration::from_secs(30));
                Err(error)
            }
        }
    }

    async fn run_formatter(
        &self,
        formatter: &FormatterDefinition,
        file: &Path,
        root: &Path,
        cancel: &CancellationToken,
    ) -> Result<bool, String> {
        let Some(program) = formatter.command.first() else {
            return Err("command is empty".into());
        };
        let display = file.to_string_lossy();
        let mut used_file = program.contains("$FILE");
        let program = program.replace("$FILE", &display);
        let mut command = Command::new(program);
        haarness_protocol::process::without_window(command.as_std_mut());
        for argument in formatter.command.iter().skip(1) {
            used_file |= argument.contains("$FILE");
            command.arg(argument.replace("$FILE", &display));
        }
        if !used_file {
            command.arg(file);
        }
        // The server's credentials, OpenTelemetry settings and an inherited
        // chat id stay out (`private_env_names`); the configured
        // environment can still set them.
        for name in haarness_core::private_env_names() {
            command.env_remove(name);
        }
        use_lookup_path(&mut command, &formatter.environment);
        command
            .current_dir(dunce::simplified(root))
            .envs(&formatter.environment)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // In a process group of its own, noted as one Pengby started.
        #[cfg(unix)]
        command.process_group(0);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.to_string()),
        };
        let _recorded = haarness_core::process_groups::recorded(child.id());
        let stderr = child.stderr.take().map(|mut stderr| {
            tokio::spawn(async move {
                let mut output = Vec::new();
                let _ = stderr.read_to_end(&mut output).await;
                output
            })
        });
        let timeout = Duration::from_millis(formatter.timeout_ms.max(1));
        let status = tokio::select! {
            () = cancel.cancelled() => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                return Err("cancelled".into());
            }
            result = tokio::time::timeout(timeout, child.wait()) => {
                match result {
                    Ok(result) => result.map_err(|error| error.to_string())?,
                    Err(_) => {
                        let _ = child.start_kill();
                        let _ = child.wait().await;
                        return Err("timed out".into());
                    }
                }
            }
        };
        let stderr = match stderr {
            Some(stderr) => stderr.await.unwrap_or_default(),
            None => Vec::new(),
        };
        if status.success() {
            return Ok(true);
        }
        let stderr = String::from_utf8_lossy(&stderr).trim().to_owned();
        Err(if stderr.is_empty() {
            format!("exited with {status}")
        } else {
            stderr
        })
    }

    fn canonical_workspace(&self) -> PathBuf {
        dunce::canonicalize(&self.workspace).unwrap_or_else(|_| self.workspace.clone())
    }

    /// `root` canonical, when it is the project folder or a folder inside it.
    fn root(&self, root: &Path) -> Option<PathBuf> {
        let root = dunce::canonicalize(root).ok()?;
        root.starts_with(self.canonical_workspace()).then_some(root)
    }
}

fn inside(root: &Path, path: &Path) -> bool {
    dunce::canonicalize(path).is_ok_and(|path| path.starts_with(root))
}

/// Leave out of the answer a language server started for the chat folder
/// `root` gives every place (a location, a link's target, a symbol, a
/// call-hierarchy item) in another part of `project`: another chat's
/// files. Places outside the project (the standard library, a dependency
/// cache) stay.
fn keep_places_of(value: &mut Value, root: &Path, project: &Path) {
    match value {
        Value::Array(items) => {
            items.retain(|item| {
                !item
                    .as_object()
                    .is_some_and(|place| elsewhere(place, root, project))
            });
            for item in items {
                keep_places_of(item, root, project);
            }
        }
        Value::Object(place) if elsewhere(place, root, project) => *value = Value::Null,
        Value::Object(place) => {
            for item in place.values_mut() {
                keep_places_of(item, root, project);
            }
        }
        _ => {}
    }
}

/// Whether `place` names a file of `project` outside `root`.
fn elsewhere(place: &serde_json::Map<String, Value>, root: &Path, project: &Path) -> bool {
    let nested = |key: &str| place.get(key).and_then(|value| value.get("uri"));
    place
        .get("uri")
        .or_else(|| place.get("targetUri"))
        .or_else(|| nested("location"))
        .or_else(|| nested("from"))
        .or_else(|| nested("to"))
        .and_then(Value::as_str)
        .and_then(|uri| url::Url::parse(uri).ok())
        .and_then(|url| url.to_file_path().ok())
        .is_some_and(|path| {
            let path = dunce::canonicalize(&path).unwrap_or(path);
            path.starts_with(project) && !path.starts_with(root)
        })
}

async fn shutdown_language_state(state: &LanguageState) {
    let _lifecycle = state.lifecycle.lock().await;
    state.closed.store(true, Ordering::SeqCst);
    for slot in state.servers.values() {
        let clients = slot
            .clients
            .lock()
            .await
            .values()
            .cloned()
            .collect::<Vec<_>>();
        for client in clients {
            client.shutdown().await;
        }
    }
}

/// Takes a server that ended by itself out of its slot at once, so nothing
/// waits on it or counts it as running, and keeps what to say of it until it
/// is started again. One that was stopped on purpose is out already.
fn forget_when_gone(
    state: &Arc<LanguageState>,
    slot: &Arc<ServerSlot>,
    root: &Path,
    client: &Arc<Client>,
) {
    let state = Arc::downgrade(state);
    let slot = Arc::downgrade(slot);
    let root = root.to_path_buf();
    let gone = client.gone.clone();
    let client = Arc::downgrade(client);
    tokio::spawn(async move {
        gone.cancelled().await;
        let (Some(state), Some(slot), Some(client)) =
            (state.upgrade(), slot.upgrade(), client.upgrade())
        else {
            return;
        };
        if state.closed.load(Ordering::SeqCst) {
            return;
        }
        let mut clients = slot.clients.lock().await;
        if clients
            .get(&root)
            .is_some_and(|current| Arc::ptr_eq(current, &client))
        {
            clients.remove(&root);
            let ended = client.ended_message();
            tracing::warn!(server = client.id, %ended, "language server ended unexpectedly");
            *slot.error.write().await = Some(ended);
        }
    });
}

/// Looks at the running servers every `interval` until the service closes.
async fn watch(state: Weak<LanguageState>, interval: Duration) {
    loop {
        tokio::time::sleep(interval).await;
        let Some(state) = state.upgrade() else {
            break;
        };
        if state.closed.load(Ordering::SeqCst) {
            break;
        }
        // Before the lifecycle lock: a slow process table holds up no call.
        let held = measure(&state).await;
        let _lifecycle = state.lifecycle.lock().await;
        if state.closed.load(Ordering::SeqCst) {
            break;
        }
        reap(&state, false, &held).await;
    }
}

/// Whether as many servers as may run are all answering calls, so that none
/// can make room for another.
async fn all_at_work(state: &LanguageState) -> bool {
    let mut at_work = 0;
    for slot in state.servers.values() {
        let clients = slot.clients.lock().await;
        for client in clients.values().filter(|client| client.usable()) {
            if client.activity.try_write().is_ok()
                || client.silent_for() >= state.lsp.stuck_after(&slot.config)
            {
                return false;
            }
            at_work += 1;
        }
    }
    at_work >= state.lsp.max_clients.max(1)
}

/// The memory, in KiB, each running server holds, by its process id. Empty
/// without a limit, without a server, or when it cannot be measured.
async fn measure(state: &LanguageState) -> HashMap<u32, u64> {
    if state.lsp.memory_limit_kib().is_none() {
        return HashMap::new();
    }
    let mut leaders = Vec::new();
    for slot in state.servers.values() {
        let clients = slot.clients.lock().await;
        leaders.extend(
            clients
                .values()
                .filter(|client| client.usable())
                .map(|client| client.leader),
        );
    }
    memory::held_by(&leaders).await.unwrap_or_else(|| {
        tracing::debug!("could not measure the language servers' memory");
        HashMap::new()
    })
}

/// A lease covers a touch and every request of one operation, including the
/// wait for diagnostics.
struct Lease {
    client: Arc<Client>,
    number: u64,
    _guard: tokio::sync::OwnedRwLockReadGuard<()>,
}
impl Lease {
    async fn new(client: Arc<Client>) -> Self {
        let guard = client.activity.clone().read_owned().await;
        let number = client.next_lease.fetch_add(1, Ordering::SeqCst);
        locked(&client.leases).insert(number, Instant::now());
        Self {
            client,
            number,
            _guard: guard,
        }
    }
}
impl std::ops::Deref for Lease {
    type Target = Client;
    fn deref(&self) -> &Client {
        &self.client
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        locked(&self.client.leases).remove(&self.number);
        *locked(&self.client.used) = Instant::now();
    }
}

fn locked<T>(mutex: &SyncMutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// What a sweep left running.
struct Left {
    clients: usize,
    kib: u64,
}

/// One running server a sweep looks at. While `resting` is held, no call can
/// take the server.
struct Candidate {
    slot: Arc<ServerSlot>,
    root: PathBuf,
    client: Arc<Client>,
    tenant: Tenant,
    resting: Option<tokio::sync::OwnedRwLockWriteGuard<()>>,
}

/// Forgets servers that ended and stops the ones idle too long, then as many
/// of those unused longest as it takes to fit in the memory limit (`held`, by
/// process id) and, when `starting` another, below the most that may run.
///
/// Called under `lifecycle`, so choosing a server to stop and taking a new
/// lease on it cannot race.
async fn reap(state: &LanguageState, starting: bool, held: &HashMap<u32, u64>) -> Left {
    let mut running = Vec::new();
    for slot in state.servers.values() {
        let mut clients = slot.clients.lock().await;
        clients.retain(|_, client| client.usable());
        for (root, client) in clients.iter() {
            let resting = client.activity.clone().try_write_owned().ok();
            let doing = if resting.is_some() {
                Doing::Resting(locked(&client.used).elapsed())
            } else if client.silent_for() >= state.lsp.stuck_after(&slot.config) {
                Doing::Stuck
            } else {
                Doing::Working
            };
            running.push(Candidate {
                slot: Arc::clone(slot),
                root: root.clone(),
                client: Arc::clone(client),
                tenant: Tenant {
                    kib: held.get(&client.leader).copied().unwrap_or(0),
                    doing,
                },
                resting,
            });
        }
    }
    let idle_timeout = Duration::from_millis(state.lsp.idle_timeout_ms.max(1));
    let (mut stopping, mut running): (Vec<_>, Vec<_>) = running.into_iter().partition(|candidate| {
        matches!(candidate.tenant.doing, Doing::Resting(since) if since >= idle_timeout)
    });
    if let Some(limit) = state.lsp.memory_limit_kib() {
        // One used since the last look is likely to be asked again at once,
        // and starting it anew costs more than letting it be for one round.
        let rested = if starting {
            Duration::ZERO
        } else {
            state.lsp.watch_interval()
        };
        let tenants: Vec<Tenant> = running.iter().map(|candidate| candidate.tenant).collect();
        let mut chosen = memory::over_limit(&tenants, limit, rested);
        chosen.sort_unstable();
        for index in chosen.into_iter().rev() {
            let candidate = running.remove(index);
            tracing::info!(
                server = candidate.client.id,
                memory_mb = candidate.tenant.kib / 1_024,
                limit_mb = limit / 1_024,
                stuck = candidate.tenant.doing == Doing::Stuck,
                "stopping a language server to stay within the memory limit"
            );
            stopping.push(candidate);
        }
    }
    if starting {
        while running.len() >= state.lsp.max_clients.max(1) {
            let longest_unused = running
                .iter()
                .enumerate()
                .filter_map(|(index, candidate)| match candidate.tenant.doing {
                    Doing::Resting(since) => Some((since, index)),
                    _ => None,
                })
                .max();
            let Some((_, index)) = longest_unused else {
                break;
            };
            stopping.push(running.remove(index));
        }
    }
    for candidate in &stopping {
        candidate.slot.clients.lock().await.remove(&candidate.root);
    }
    join_all(stopping.iter().map(|candidate| async {
        if candidate.resting.is_some() {
            candidate.client.shutdown().await;
        } else {
            candidate.client.kill().await;
        }
    }))
    .await;
    Left {
        clients: running.len(),
        kib: running.iter().map(|candidate| candidate.tenant.kib).sum(),
    }
}

struct Client {
    activity: Arc<RwLock<()>>,
    used: SyncMutex<Instant>,
    /// When each call now using the server took it, oldest first.
    leases: SyncMutex<BTreeMap<u64, Instant>>,
    next_lease: AtomicU64,
    /// When the server last sent anything.
    heard: SyncMutex<Instant>,
    id: String,
    config: LspServerConfig,
    workspace: PathBuf,
    stdin: Mutex<ChildStdin>,
    /// The server's first process, which leads its process group on Unix.
    leader: u32,
    /// Asks [`supervise`] to stop the process; dropping the client asks too.
    stop: CancellationToken,
    _stop_when_dropped: DropGuard,
    /// The process has ended.
    gone: CancellationToken,
    /// Nothing more will be read from the server.
    silent: CancellationToken,
    ended: Arc<OnceLock<String>>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>,
    diagnostics: RwLock<HashMap<String, Vec<Diagnostic>>>,
    diagnostic_generations: Mutex<HashMap<String, u64>>,
    opened: Mutex<HashMap<String, i32>>,
    diagnostics_changed: Notify,
    next: AtomicU64,
}

/// Owns a server's process: waits for it to end or stops it when asked,
/// then stops whatever it left running and says it is gone. The wait is for
/// the process itself, so one that ended is known at once, though a process
/// it started may still hold its output open.
async fn supervise(
    mut child: Child,
    leader: u32,
    stop: CancellationToken,
    gone: CancellationToken,
    ended: Arc<OnceLock<String>>,
    _recorded: haarness_core::process_groups::Recorded,
) {
    let status = tokio::select! {
        status = child.wait() => status,
        () = stop.cancelled() => {
            #[cfg(unix)]
            stop_tree(leader);
            #[cfg(not(unix))]
            stop_tree(leader).await;
            let _ = child.start_kill();
            child.wait().await
        }
    };
    #[cfg(unix)]
    stop_tree(leader);
    let _ = ended.set(status.map_or_else(|error| error.to_string(), |status| status.to_string()));
    gone.cancel();
}

/// Stops everything in the process group `leader` leads.
#[cfg(unix)]
fn stop_tree(leader: u32) {
    if let Ok(group) = i32::try_from(leader)
        && group > 1
    {
        let _ = nix::sys::signal::killpg(
            nix::unistd::Pid::from_raw(group),
            nix::sys::signal::Signal::SIGKILL,
        );
    }
}

/// Stops `leader` and what it started, while it still runs to name them.
#[cfg(windows)]
async fn stop_tree(leader: u32) {
    let mut command = Command::new("taskkill");
    haarness_protocol::process::without_window(command.as_std_mut());
    command
        .args(["/F", "/T", "/PID", &leader.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let _ = tokio::time::timeout(Duration::from_secs(5), command.status()).await;
}

#[cfg(not(any(unix, windows)))]
async fn stop_tree(_leader: u32) {}

impl Client {
    async fn spawn(
        id: String,
        config: LspServerConfig,
        workspace: PathBuf,
        timeout_ms: u64,
        cancel: &CancellationToken,
    ) -> Result<Arc<Self>, String> {
        let mut command = Command::new(&config.command[0]);
        haarness_protocol::process::without_window(command.as_std_mut());
        // As for a formatter: the configured environment still wins.
        for name in haarness_core::private_env_names() {
            command.env_remove(name);
        }
        use_lookup_path(&mut command, &config.environment);
        command
            .args(config.command.iter().skip(1))
            .current_dir(dunce::simplified(&workspace))
            .envs(&config.environment)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        // In a process group of its own, noted as one Pengby started.
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command.spawn().map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                format!("{} is not installed", config.command[0])
            } else {
                error.to_string()
            }
        })?;
        let recorded = haarness_core::process_groups::recorded(child.id());
        let leader = child.id().ok_or("language server has already exited")?;
        let stdin = child.stdin.take().ok_or("language server has no stdin")?;
        let stdout = child.stdout.take().ok_or("language server has no stdout")?;
        let stop = CancellationToken::new();
        let gone = CancellationToken::new();
        let ended = Arc::new(OnceLock::new());
        tokio::spawn(supervise(
            child,
            leader,
            stop.clone(),
            gone.clone(),
            Arc::clone(&ended),
            recorded,
        ));
        let client = Arc::new(Self {
            activity: Arc::new(RwLock::new(())),
            used: SyncMutex::new(Instant::now()),
            leases: SyncMutex::new(BTreeMap::new()),
            next_lease: AtomicU64::new(1),
            heard: SyncMutex::new(Instant::now()),
            id,
            config,
            workspace,
            stdin: Mutex::new(stdin),
            leader,
            _stop_when_dropped: stop.clone().drop_guard(),
            stop,
            gone,
            silent: CancellationToken::new(),
            ended,
            pending: Mutex::new(HashMap::new()),
            diagnostics: RwLock::new(HashMap::new()),
            diagnostic_generations: Mutex::new(HashMap::new()),
            opened: Mutex::new(HashMap::new()),
            diagnostics_changed: Notify::new(),
            next: AtomicU64::new(1),
        });
        // Weak, so a client nobody holds any more is dropped, which stops it.
        tokio::spawn(read_loop(
            Arc::downgrade(&client),
            stdout,
            client.stop.clone(),
            client.gone.clone(),
            client.silent.clone(),
        ));
        let root_uri = file_uri(&client.workspace)?;
        let process_id = std::process::id();
        if let Err(error) = client
            .request(
                "initialize",
                json!({
                    "processId": process_id,
                    "rootUri": root_uri,
                    "workspaceFolders": [{"uri": root_uri, "name": client.workspace.file_name().and_then(|name| name.to_str()).unwrap_or("workspace")}],
                    "clientInfo": {"name": "haarness", "version": env!("CARGO_PKG_VERSION")},
                    "capabilities": {
                        "workspace": {"configuration": true, "workspaceFolders": true},
                        "textDocument": {
                            "publishDiagnostics": {"relatedInformation": true, "versionSupport": true},
                            "definition": {"linkSupport": true},
                            "implementation": {"linkSupport": true},
                            "documentSymbol": {"hierarchicalDocumentSymbolSupport": true},
                            "callHierarchy": {"dynamicRegistration": false}
                        }
                    },
                    "initializationOptions": client.config.initialization
                }),
                timeout_ms,
                cancel,
            )
            .await
        {
            client.kill().await;
            return Err(error);
        }
        if let Err(error) = client.notify("initialized", json!({})).await {
            client.kill().await;
            return Err(error);
        }
        Ok(client)
    }

    /// Whether the server's process runs and nobody asked it to stop.
    fn usable(&self) -> bool {
        !self.stop.is_cancelled() && !self.gone.is_cancelled()
    }

    /// How long the call that has used the server longest has gone without
    /// hearing anything from it.
    fn silent_for(&self) -> Duration {
        let Some(asked) = locked(&self.leases).values().next().copied() else {
            return Duration::ZERO;
        };
        asked.max(*locked(&self.heard)).elapsed()
    }

    fn ended_message(&self) -> String {
        match self.ended.get() {
            Some(status) => format!("language server stopped ({status})"),
            None => "language server stopped".into(),
        }
    }

    async fn touch(
        &self,
        file: &Path,
        diagnostic_timeout_ms: u64,
        cancel: &CancellationToken,
    ) -> Result<Vec<Diagnostic>, String> {
        let uri = file_uri(file)?;
        let text = tokio::fs::read_to_string(file)
            .await
            .map_err(|error| error.to_string())?;
        let language_id = language_id(&self.config, file);
        let generation = self
            .diagnostic_generations
            .lock()
            .await
            .get(&uri)
            .copied()
            .unwrap_or_default();
        self.diagnostics.write().await.remove(&uri);
        let mut opened = self.opened.lock().await;
        if let Some(version) = opened.get_mut(&uri) {
            *version += 1;
            self.notify(
                "textDocument/didChange",
                json!({
                    "textDocument": {"uri": uri, "version": *version},
                    "contentChanges": [{"text": text}]
                }),
            )
            .await?;
        } else {
            opened.insert(uri.clone(), 1);
            self.notify(
                "textDocument/didOpen",
                json!({
                    "textDocument": {"uri": uri, "languageId": language_id, "version": 1, "text": text}
                }),
            )
            .await?;
        }
        drop(opened);
        self.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": uri}}),
        )
        .await?;
        if diagnostic_timeout_ms > 0 {
            let wait = async {
                loop {
                    let changed = self.diagnostics_changed.notified();
                    if self
                        .diagnostic_generations
                        .lock()
                        .await
                        .get(&uri)
                        .copied()
                        .unwrap_or_default()
                        != generation
                    {
                        break;
                    }
                    changed.await;
                }
            };
            tokio::select! {
                () = cancel.cancelled() => return Err("cancelled".into()),
                () = self.silent.cancelled() => return Err(self.ended_message()),
                _ = tokio::time::timeout(Duration::from_millis(diagnostic_timeout_ms), wait) => {}
            }
        }
        Ok(self
            .diagnostics
            .read()
            .await
            .get(&uri)
            .cloned()
            .unwrap_or_default())
    }

    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout_ms: u64,
        cancel: &CancellationToken,
    ) -> Result<Value, String> {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (sender, receiver) = oneshot::channel();
        self.pending.lock().await.insert(id, sender);
        if let Err(error) = self
            .send(&json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}))
            .await
        {
            self.pending.lock().await.remove(&id);
            return Err(error);
        }
        tokio::select! {
            biased;
            () = cancel.cancelled() => {
                self.pending.lock().await.remove(&id);
                Err("cancelled".into())
            }
            response = tokio::time::timeout(Duration::from_millis(timeout_ms.max(1)), receiver) => {
                match response {
                    Ok(Ok(result)) => result,
                    Ok(Err(_)) => Err("language server response channel closed".into()),
                    Err(_) => {
                        self.pending.lock().await.remove(&id);
                        Err(format!("{method} timed out"))
                    }
                }
            }
            () = self.silent.cancelled() => {
                self.pending.lock().await.remove(&id);
                Err(self.ended_message())
            }
        }
    }

    async fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        self.send(&json!({"jsonrpc":"2.0", "method":method, "params":params}))
            .await
    }

    async fn send(&self, value: &Value) -> Result<(), String> {
        let body = serde_json::to_vec(value).map_err(|error| error.to_string())?;
        let write = async {
            let mut stdin = self.stdin.lock().await;
            let written = tokio::time::timeout(WRITE_WITHIN, async {
                stdin
                    .write_all(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes())
                    .await?;
                stdin.write_all(&body).await?;
                stdin.flush().await
            })
            .await;
            match written {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(_) => {
                    // Half a message is on the way: the stream is no use now.
                    self.stop.cancel();
                    Err("language server stopped reading, so it was stopped".into())
                }
            }
        };
        tokio::select! {
            biased;
            () = self.gone.cancelled() => Err(self.ended_message()),
            written = write => written,
        }
    }

    /// Answers one message from the server, or hands it to who waits for it.
    async fn receive(&self, message: Value) {
        *locked(&self.heard) = Instant::now();
        if let Some(id) = message.get("id").and_then(Value::as_u64)
            && message.get("method").is_none()
        {
            if let Some(sender) = self.pending.lock().await.remove(&id) {
                let result = if let Some(error) = message.get("error") {
                    Err(error.to_string())
                } else {
                    Ok(message.get("result").cloned().unwrap_or(Value::Null))
                };
                let _ = sender.send(result);
            }
            return;
        }
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return;
        };
        if method == "textDocument/publishDiagnostics" {
            self.publish_diagnostics(&message).await;
            return;
        }
        if let Some(id) = message.get("id").cloned() {
            let result = match method {
                "workspace/configuration" => {
                    let count = message["params"]["items"].as_array().map_or(0, Vec::len);
                    Value::Array((0..count).map(|_| Value::Null).collect())
                }
                "workspace/applyEdit" => json!({
                    "applied": false,
                    "failureReason": "Pengby does not accept server-initiated workspace edits"
                }),
                _ => Value::Null,
            };
            let _ = self
                .send(&json!({"jsonrpc":"2.0", "id":id, "result":result}))
                .await;
        }
    }

    async fn publish_diagnostics(&self, message: &Value) {
        let Some(uri) = message["params"]["uri"].as_str() else {
            return;
        };
        let file = url::Url::parse(uri)
            .ok()
            .and_then(|uri| uri.to_file_path().ok())
            .map_or_else(|| uri.to_owned(), |path| path.display().to_string());
        let diagnostics = message["params"]["diagnostics"]
            .as_array()
            .into_iter()
            .flatten()
            .take(MAX_DIAGNOSTICS)
            .filter_map(|item| parse_diagnostic(&self.id, &file, item))
            .collect();
        self.diagnostics
            .write()
            .await
            .insert(uri.to_owned(), diagnostics);
        let mut generations = self.diagnostic_generations.lock().await;
        let generation = generations.entry(uri.to_owned()).or_default();
        *generation = generation.saturating_add(1);
        drop(generations);
        self.diagnostics_changed.notify_waiters();
    }

    /// Asks the server to leave, and stops it when it does not in time.
    async fn shutdown(&self) {
        if self.usable() {
            let _ = tokio::time::timeout(Duration::from_secs(2), async {
                let cancel = CancellationToken::new();
                let _ = self.request("shutdown", Value::Null, 1_000, &cancel).await;
                self.notify("exit", Value::Null).await
            })
            .await;
            let _ = tokio::time::timeout(Duration::from_secs(1), self.gone.cancelled()).await;
        }
        self.kill().await;
    }

    /// Stops the server and everything it started, and waits until it is
    /// gone, though never long: a process stuck in the kernel ends in its
    /// own time.
    async fn kill(&self) {
        self.stop.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(5), self.gone.cancelled()).await;
    }
}

/// Reads the server's messages until its output ends or, once its process is
/// `gone`, for a moment longer; then says it is `silent`. A server whose
/// output ends while it runs is of no more use and is asked to `stop`.
async fn read_loop<R>(
    client: Weak<Client>,
    stdout: R,
    stop: CancellationToken,
    gone: CancellationToken,
    silent: CancellationToken,
) where
    R: AsyncRead + Unpin,
{
    let mut reader = BufReader::new(stdout);
    let over = async {
        gone.cancelled().await;
        tokio::time::sleep(LAST_WORDS).await;
    };
    tokio::pin!(over);
    loop {
        let message = tokio::select! {
            biased;
            () = &mut over => break,
            message = read_message(&mut reader) => message,
        };
        let Some(client) = client.upgrade() else {
            break;
        };
        match message {
            Ok(Some(message)) => client.receive(message).await,
            Ok(None) => {
                // Most often the process is ending: how is worth a moment.
                let _ = tokio::time::timeout(LAST_WORDS, gone.cancelled()).await;
                break;
            }
            Err(error) => {
                tracing::warn!(server = client.id, %error, "language server stream failed");
                break;
            }
        }
    }
    stop.cancel();
    silent.cancel();
}

async fn read_message<R>(reader: &mut BufReader<R>) -> Result<Option<Value>, String>
where
    R: AsyncRead + Unpin,
{
    let mut length = None;
    loop {
        let mut line = String::new();
        let read = reader
            .read_line(&mut line)
            .await
            .map_err(|error| error.to_string())?;
        if read == 0 {
            return Ok(None);
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        if let Some(value) = line
            .split_once(':')
            .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .map(|(_, value)| value.trim())
        {
            length = Some(
                value
                    .parse::<usize>()
                    .map_err(|_| "invalid LSP Content-Length".to_owned())?,
            );
        }
    }
    let length = length.ok_or("missing LSP Content-Length")?;
    if length > MAX_MESSAGE_BYTES {
        return Err("LSP message exceeds 16 MiB".into());
    }
    let mut body = vec![0; length];
    reader
        .read_exact(&mut body)
        .await
        .map_err(|error| error.to_string())?;
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|error| error.to_string())
}

fn parse_diagnostic(server: &str, file: &str, item: &Value) -> Option<Diagnostic> {
    let position = |value: &Value| {
        Some(Position {
            line: u32::try_from(value["line"].as_u64()?).ok()?,
            character: u32::try_from(value["character"].as_u64()?).ok()?,
        })
    };
    Some(Diagnostic {
        server: server.to_owned(),
        file: file.to_owned(),
        range: Range {
            start: position(&item["range"]["start"])?,
            end: position(&item["range"]["end"])?,
        },
        severity: item["severity"]
            .as_u64()
            .and_then(|value| u8::try_from(value).ok()),
        code: item.get("code").and_then(|value| match value {
            Value::String(value) => Some(value.clone()),
            Value::Number(value) => Some(value.to_string()),
            _ => None,
        }),
        source: item["source"].as_str().map(str::to_owned),
        message: item["message"].as_str()?.to_owned(),
    })
}

fn file_uri(path: &Path) -> Result<String, String> {
    url::Url::from_file_path(path)
        .map(|url| url.to_string())
        .map_err(|()| format!("cannot convert {} to a file URI", path.display()))
}

/// Where a language server or formatter without a folder in its name is
/// looked for: the `PATH` its configuration sets, or the server's own with
/// the tool folders Desktop named after it (`PENGBY_TOOL_PATH`), so
/// rust-analyzer in `~/.cargo/bin` is found when Desktop was opened from the
/// Dock.
fn lookup_path(environment: &BTreeMap<String, String>) -> Option<std::ffi::OsString> {
    lookup_path_from(
        environment,
        std::env::var_os("PATH").as_deref(),
        &haarness_ripgrep::tool_folders(),
    )
}

fn lookup_path_from(
    environment: &BTreeMap<String, String>,
    server: Option<&std::ffi::OsStr>,
    tools: &[PathBuf],
) -> Option<std::ffi::OsString> {
    match environment.get("PATH") {
        Some(path) => Some(path.into()),
        None => haarness_ripgrep::with_folders(server, tools),
    }
}

/// Gives `command` the PATH it is looked for on, when the tool folders add
/// to the server's own.
fn use_lookup_path(command: &mut Command, environment: &BTreeMap<String, String>) {
    if environment.contains_key("PATH") || haarness_ripgrep::tool_folders().is_empty() {
        return;
    }
    if let Some(path) = lookup_path(environment) {
        command.env("PATH", path);
    }
}

fn executable_available(
    command: &[String],
    environment: &BTreeMap<String, String>,
    workspace: &Path,
) -> bool {
    let Some(program) = command.first() else {
        return false;
    };
    let program = program.replace("$FILE", "");
    let path = Path::new(&program);
    if path.components().count() > 1 {
        return if path.is_absolute() {
            path.is_file()
        } else {
            workspace.join(path).is_file()
        };
    }
    let search_path = lookup_path(environment);
    // Windows finds `rust-analyzer` as `rust-analyzer.exe`: a name without
    // an extension is also looked for with each one PATHEXT lists.
    let mut names = vec![program.clone()];
    if cfg!(windows) && path.extension().is_none() {
        let extensions = environment
            .get("PATHEXT")
            .cloned()
            .or_else(|| std::env::var("PATHEXT").ok())
            .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".into());
        names.extend(
            extensions
                .split(';')
                .filter(|extension| !extension.is_empty())
                .map(|extension| format!("{program}{extension}")),
        );
    }
    search_path.is_some_and(|search_path| {
        std::env::split_paths(&search_path)
            .any(|directory| names.iter().any(|name| directory.join(name).is_file()))
    })
}

fn normalized_extension(path: &Path) -> String {
    path.extension()
        .and_then(|extension| extension.to_str())
        .map_or_else(String::new, |extension| format!(".{extension}"))
        .to_ascii_lowercase()
}

fn matches_file(extensions: &[String], filenames: &[String], file: &Path) -> bool {
    let extension = normalized_extension(file);
    let name = file
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    filenames.iter().any(|candidate| candidate == name)
        || extensions.iter().any(|candidate| {
            let candidate = candidate.to_ascii_lowercase();
            candidate == extension || format!(".{candidate}") == extension
        })
}

fn language_id(config: &LspServerConfig, file: &Path) -> String {
    let extension = normalized_extension(file);
    let bare = extension.trim_start_matches('.');
    config
        .language_ids
        .get(&extension)
        .or_else(|| config.language_ids.get(bare))
        .cloned()
        .unwrap_or_else(|| match bare {
            "rs" => "rust".into(),
            "ts" => "typescript".into(),
            "tsx" => "typescriptreact".into(),
            "js" | "mjs" | "cjs" => "javascript".into(),
            "jsx" => "javascriptreact".into(),
            "py" | "pyi" => "python".into(),
            "go" => "go".into(),
            "c" | "h" => "c".into(),
            "cc" | "cpp" | "cxx" | "c++" | "hh" | "hpp" | "hxx" | "h++" | "ipp" | "inl"
            | "cppm" | "ccm" | "cxxm" | "c++m" | "ixx" => "cpp".into(),
            "sh" | "bash" => "shellscript".into(),
            "yaml" | "yml" => "yaml".into(),
            "toml" => "toml".into(),
            _ => bare.to_owned(),
        })
}

/// C and C++ sources and headers clangd reads on its own, with no compile
/// database: the compiler driver knows each of these spellings.
const CLANGD_FILES: &[&str] = &[
    ".c", ".h", ".cc", ".cpp", ".cxx", ".c++", ".hh", ".hpp", ".hxx", ".h++",
];

/// What clang-format formats: those, inline and template implementation files,
/// and C++20 module interface units. clangd is left these: without a compile
/// database the driver has no file type for them, or parses `export module`
/// as an error, and its diagnostics would reach the model after every edit.
const CLANG_FORMAT_FILES: &[&str] = &[
    ".c", ".h", ".cc", ".cpp", ".cxx", ".c++", ".hh", ".hpp", ".hxx", ".h++", ".ipp", ".inl",
    ".cppm", ".ccm", ".cxxm", ".c++m", ".ixx",
];

fn server(command: &[&str], extensions: &[&str]) -> LspServerConfig {
    LspServerConfig {
        command: command.iter().map(|value| (*value).into()).collect(),
        extensions: extensions.iter().map(|value| (*value).into()).collect(),
        ..LspServerConfig::default()
    }
}

fn builtin_servers() -> BTreeMap<String, LspServerConfig> {
    BTreeMap::from([
        ("rust".into(), server(&["rust-analyzer"], &[".rs"])),
        (
            "typescript".into(),
            server(
                &["typescript-language-server", "--stdio"],
                &[".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs"],
            ),
        ),
        (
            "pyright".into(),
            server(&["pyright-langserver", "--stdio"], &[".py", ".pyi"]),
        ),
        ("gopls".into(), server(&["gopls"], &[".go"])),
        ("clangd".into(), server(&["clangd"], CLANGD_FILES)),
        (
            "bash".into(),
            server(&["bash-language-server", "start"], &[".sh", ".bash"]),
        ),
        (
            "yaml".into(),
            server(&["yaml-language-server", "--stdio"], &[".yaml", ".yml"]),
        ),
        (
            "taplo".into(),
            server(&["taplo", "lsp", "stdio"], &[".toml"]),
        ),
    ])
}

fn formatter(command: &[&str], extensions: &[&str]) -> FormatterDefinition {
    FormatterDefinition {
        command: command.iter().map(|value| (*value).into()).collect(),
        extensions: extensions.iter().map(|value| (*value).into()).collect(),
        ..FormatterDefinition::default()
    }
}

fn builtin_formatters() -> BTreeMap<String, FormatterDefinition> {
    BTreeMap::from([
        ("rustfmt".into(), formatter(&["rustfmt", "$FILE"], &[".rs"])),
        (
            "gofmt".into(),
            formatter(&["gofmt", "-w", "$FILE"], &[".go"]),
        ),
        (
            "prettier".into(),
            formatter(
                &["prettier", "--write", "$FILE"],
                &[
                    ".js", ".jsx", ".ts", ".tsx", ".json", ".css", ".scss", ".md", ".yaml", ".yml",
                ],
            ),
        ),
        (
            "ruff".into(),
            formatter(&["ruff", "format", "$FILE"], &[".py", ".pyi"]),
        ),
        (
            "clang-format".into(),
            formatter(&["clang-format", "-i", "$FILE"], CLANG_FORMAT_FILES),
        ),
        (
            "shfmt".into(),
            formatter(&["shfmt", "-w", "$FILE"], &[".sh", ".bash"]),
        ),
        ("zig".into(), formatter(&["zig", "fmt", "$FILE"], &[".zig"])),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A language server or formatter is looked for on the server's PATH
    /// and then in the tool folders Desktop named, unless its configuration
    /// sets a PATH of its own.
    #[cfg(unix)]
    #[test]
    fn tool_folders_follow_the_server_s_path_unless_the_configuration_sets_one() {
        let tools = [
            PathBuf::from("/home/me/.cargo/bin"),
            PathBuf::from("/usr/bin"),
        ];
        let none = BTreeMap::new();
        assert_eq!(
            lookup_path_from(&none, Some("/usr/bin:/bin".as_ref()), &tools),
            Some("/usr/bin:/bin:/home/me/.cargo/bin".into())
        );
        assert_eq!(
            lookup_path_from(&none, Some("/usr/bin:/bin".as_ref()), &[]),
            Some("/usr/bin:/bin".into())
        );
        let own = BTreeMap::from([("PATH".to_owned(), "/opt/lsp".to_owned())]);
        assert_eq!(
            lookup_path_from(&own, Some("/usr/bin".as_ref()), &tools),
            Some("/opt/lsp".into())
        );
    }

    #[test]
    fn extension_matching_accepts_dotted_and_bare_configuration() {
        let path = Path::new("src/main.rs");
        assert!(matches_file(&[".rs".into()], &[], path));
        assert!(matches_file(&["rs".into()], &[], path));
        assert!(!matches_file(&[".go".into()], &[], path));
    }

    #[tokio::test]
    async fn cancellation_does_not_wait_for_another_server_lifecycle() {
        let service = LanguageService::new(
            std::env::temp_dir(),
            LspConfig::default(),
            FormatterConfig::default(),
        );
        let state = service.state();
        let _held = state.lifecycle.lock().await;
        let cancel = CancellationToken::new();
        cancel.cancel();
        let result = tokio::time::timeout(
            Duration::from_millis(100),
            service.query(
                Operation::Hover,
                Path::new("cancelled.rs"),
                &std::env::temp_dir(),
                0,
                0,
                None,
                &cancel,
            ),
        )
        .await
        .expect("cancellation must not wait for an unrelated startup or shutdown");
        assert!(result.unwrap_err().contains("cancelled"));
    }

    #[tokio::test]
    async fn a_server_that_is_not_installed_reads_as_missing_after_a_launch_attempt() {
        let workspace = std::env::temp_dir();
        let mut lsp = LspConfig {
            builtins: false,
            ..LspConfig::default()
        };
        lsp.servers.insert(
            "ghost".into(),
            LspServerConfig {
                command: vec!["haarness-test-no-such-langserver".into()],
                extensions: vec![".ghost".into()],
                ..LspServerConfig::default()
            },
        );
        let service = LanguageService::new(workspace.clone(), lsp, FormatterConfig::default());
        let error = service
            .query(
                Operation::Hover,
                &workspace.join("a.ghost"),
                &workspace,
                0,
                0,
                None,
                &CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert!(
            error.contains("haarness-test-no-such-langserver is not installed"),
            "{error}"
        );
        let status = service.status().await;
        let ghost = status.iter().find(|server| server.id == "ghost").unwrap();
        assert_eq!(ghost.status, "missing");
        assert_eq!(ghost.error, None);
    }

    #[test]
    fn the_memory_limit_reads_in_either_spelling_and_zero_turns_it_off() {
        let limit = |text: &str| {
            serde_json::from_str::<LspConfig>(text)
                .unwrap()
                .memory_limit_kib()
        };
        assert_eq!(limit("{}"), Some(2_048 * 1_024));
        assert_eq!(limit(r#"{"maxMemoryMb": 512}"#), Some(512 * 1_024));
        assert_eq!(limit(r#"{"max_memory_mb": 512}"#), Some(512 * 1_024));
        assert_eq!(limit(r#"{"maxMemoryMb": 0}"#), None);
        assert_eq!(
            limit(&format!(r#"{{"maxMemoryMb": {}}}"#, u64::MAX)),
            Some(u64::MAX)
        );
    }

    /// A server that takes a request and never says another word is stopped
    /// though a call still waits on it, once it alone is over the limit and
    /// has been silent past every timeout.
    #[tokio::test]
    async fn a_stuck_server_larger_than_the_limit_is_stopped_under_its_call() {
        let workspace =
            std::env::temp_dir().join(format!("haarness-stuck-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&workspace).unwrap();
        let workspace = dunce::canonicalize(workspace).unwrap();
        let file = workspace.join("a.mock");
        std::fs::write(&file, "hello").unwrap();
        let python = if cfg!(windows) { "python" } else { "python3" };
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock_lsp.py");
        let mut stuck = server(&[python, &fixture.display().to_string()], &[".mock"]);
        stuck.request_timeout_ms = Some(60_000);
        stuck.initialize_timeout_ms = Some(20_000);
        stuck
            .environment
            .insert("HANG_ON".into(), "textDocument/hover".into());
        let service = Arc::new(LanguageService::new(
            workspace.clone(),
            LspConfig {
                builtins: false,
                max_memory_mb: Some(1),
                servers: BTreeMap::from([("stuck".into(), stuck)]),
                ..LspConfig::default()
            },
            FormatterConfig::default(),
        ));
        let call = {
            let (service, workspace) = (Arc::clone(&service), workspace.clone());
            tokio::spawn(async move {
                service
                    .query(
                        Operation::Hover,
                        &file,
                        &workspace,
                        0,
                        0,
                        None,
                        &CancellationToken::new(),
                    )
                    .await
            })
        };
        let state = service.state();
        let slot = Arc::clone(&state.servers["stuck"]);
        let client = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                if let Some(client) = slot.clients.lock().await.values().next().cloned()
                    && !client.pending.lock().await.is_empty()
                {
                    break client;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let held = measure(&state).await;
        assert!(held[&client.leader] > 1_024, "{held:?}");
        // At work, for all the sweep can tell.
        assert_eq!(reap(&state, false, &held).await.clients, 1);
        assert!(client.usable());
        // More than a minute on, nothing has been heard.
        let long_ago = Instant::now()
            .checked_sub(Duration::from_secs(70))
            .expect("this computer has been up that long");
        *locked(&client.heard) = long_ago;
        for asked in locked(&client.leases).values_mut() {
            *asked = long_ago;
        }
        assert_eq!(reap(&state, false, &held).await.clients, 0);
        let error = tokio::time::timeout(Duration::from_secs(20), call)
            .await
            .expect("the call still waits on a stopped server")
            .unwrap()
            .unwrap_err();
        assert!(error.contains("language server stopped"), "{error}");
        service.shutdown().await;
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn a_chat_folder_s_answers_leave_out_other_chats_places_only() {
        let base = std::env::temp_dir().join(format!("haarness-places-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(base.join("home/2026-10-24/a")).unwrap();
        std::fs::create_dir_all(base.join("home/2026-10-24/b")).unwrap();
        let project = dunce::canonicalize(base.join("home")).unwrap();
        let root = project.join("2026-10-24/a");
        let uri = |path: PathBuf| url::Url::from_file_path(path).unwrap().to_string();
        let mine = uri(root.join("a.rs"));
        let sibling = uri(project.join("2026-10-24/b/b.rs"));
        let home_file = uri(project.join("notes.rs"));
        let library = "file:///usr/lib/rustlib/src/core/lib.rs";
        let mut value = json!([
            {"uri": mine, "range": {}},
            {"uri": sibling, "range": {}},
            {"uri": home_file, "range": {}},
            {"uri": library, "range": {}},
            {"targetUri": sibling},
            {"name": "symbol", "location": {"uri": sibling}},
            {"from": {"uri": sibling}, "fromRanges": []},
            {"to": {"uri": library}, "fromRanges": []},
            {"name": "local", "kind": 12},
        ]);
        keep_places_of(&mut value, &root, &project);
        assert_eq!(
            value,
            json!([
                {"uri": mine, "range": {}},
                {"uri": library, "range": {}},
                {"to": {"uri": library}, "fromRanges": []},
                {"name": "local", "kind": 12},
            ])
        );
        let mut single = json!({"uri": sibling, "range": {}});
        keep_places_of(&mut single, &root, &project);
        assert!(single.is_null());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn builtins_cover_the_initial_cross_platform_languages() {
        let servers = builtin_servers();
        assert!(servers.contains_key("rust"));
        assert!(servers.contains_key("typescript"));
        assert!(servers.contains_key("pyright"));
        assert!(servers.contains_key("gopls"));
        let formatters = builtin_formatters();
        assert!(formatters.contains_key("rustfmt"));
        assert!(formatters.contains_key("prettier"));
    }

    #[test]
    fn every_cpp_spelling_is_cpp_and_clangd_gets_only_what_it_can_read() {
        let clangd = &builtin_servers()["clangd"];
        let clang_format = &builtin_formatters()["clang-format"];
        let reads = |config: &LspServerConfig, name: &str| {
            matches_file(&config.extensions, &config.filenames, Path::new(name))
        };
        let formats = |name: &str| {
            matches_file(
                &clang_format.extensions,
                &clang_format.filenames,
                Path::new(name),
            )
        };
        for name in [
            "a.cc", "a.cpp", "a.cxx", "a.c++", "a.hh", "a.hpp", "a.hxx", "a.h++", "A.HXX",
        ] {
            assert_eq!(language_id(clangd, Path::new(name)), "cpp", "{name}");
            assert!(reads(clangd, name), "{name}");
            assert!(formats(name), "{name}");
        }
        // Without a compile database clangd cannot read these, so it is not
        // started for them; they are still C++ and clang-format takes them.
        for name in [
            "a.ipp", "a.inl", "a.cppm", "a.ccm", "a.cxxm", "a.c++m", "a.ixx", "A.IXX",
        ] {
            assert_eq!(language_id(clangd, Path::new(name)), "cpp", "{name}");
            assert!(!reads(clangd, name), "{name}");
            assert!(formats(name), "{name}");
        }
        for name in ["a.c", "a.h"] {
            assert_eq!(language_id(clangd, Path::new(name)), "c", "{name}");
            assert!(reads(clangd, name), "{name}");
        }
        assert!(!reads(clangd, "a.rs"));
    }
}
