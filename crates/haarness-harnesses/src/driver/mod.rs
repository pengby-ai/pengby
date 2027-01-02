//! Sessions with engines, one driver for each protocol.

mod acp;
mod claude;
mod codex;
mod elicitation;
mod pi;

use std::{
    collections::{BTreeMap, HashMap},
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use haarness_core::EngineFit;
use haarness_protocol::{
    ApprovalMode, EngineProtocol, FileDiff, PermissionOptionInfo, PermissionOptionKind,
    ThreadCapabilities,
};
use parking_lot::Mutex;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub use acp::{AcpClientDriver, parse_antigravity_usage};
pub use claude::ClaudeStreamDriver;
pub use codex::CodexAppServerDriver;
pub use pi::PiRpcDriver;

pub(crate) use acp::probe as probe_acp;
pub(crate) use claude::probe as probe_claude;
pub(crate) use codex::probe as probe_codex;
pub(crate) use pi::probe as probe_pi;

use crate::{
    choice::{self, Asked, Offer},
    detect::{self, Detector},
    error::{HarnessError, HarnessResult},
    instance::EngineInstance,
    normalize::{ErrorKind, HarnessEvent, HarnessUsage, StopReason},
    policy::BoundaryPolicy,
    supervisor::{INTERRUPT_GRACE, ProcessObserver, Supervised, Warm},
    turn::Turn,
};

/// How long an engine that can be told waits for one of Pengby's own tools,
/// which may need a person, or another engine, to finish. Codex waits a minute
/// by itself, Claude Code five while it hears nothing.
const HOST_TOOL_LIMIT: Duration = Duration::from_secs(60 * 60);

/// The events of one turn, ending with [`HarnessEvent::Done`].
pub type TurnEvents = mpsc::UnboundedReceiver<HarnessEvent>;

/// What a session needs from Pengby. The future of a question an engine
/// withdraws is dropped, so an implementation takes its card down there.
#[async_trait]
pub trait HarnessHost: ProcessObserver + 'static {
    async fn approve(&self, request: ApprovalRequest) -> ApprovalDecision;
    async fn ask(&self, request: QuestionRequest) -> QuestionReply;
}

/// An engine asks whether it may do something.
#[derive(Debug, Clone, PartialEq)]
pub struct ApprovalRequest {
    pub id: String,
    /// The call it is about, as in [`HarnessEvent::ToolStart`].
    pub call_id: Option<String>,
    pub engine_name: String,
    pub canonical_tool: String,
    pub raw_tool: String,
    pub title: String,
    pub input: Value,
    pub locations: Vec<String>,
    pub diffs: Vec<FileDiff>,
    /// The engine's own explanation.
    pub reason: Option<String>,
    /// Why the engine leaves this to a person although the chat is in Auto;
    /// Yolo approves it all the same.
    pub override_reason: Option<String>,
    /// The answers the engine offers.
    pub options: Vec<PermissionOptionInfo>,
    /// What the subagent that asks is working on.
    pub subagent_title: Option<String>,
    /// It is a tool of Pengby's own MCP server, which asks for itself.
    pub host_tool: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalDecision {
    pub outcome: ApprovalOutcome,
    /// What to tell the engine with a refusal.
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalOutcome {
    AllowOnce,
    /// Allow it, and what the engine takes to be like it, from now on.
    AllowAlways,
    Reject,
    /// The engine's own answer with this id.
    Choice(String),
    /// Refuse and stop working.
    Cancel,
}

impl From<ApprovalOutcome> for ApprovalDecision {
    fn from(outcome: ApprovalOutcome) -> Self {
        Self {
            outcome,
            message: None,
        }
    }
}

/// An engine has questions for the person.
#[derive(Debug, Clone, PartialEq)]
pub struct QuestionRequest {
    pub id: String,
    pub call_id: Option<String>,
    pub engine_name: String,
    /// What the questions are about, when there is more to say than they do.
    pub message: Option<String>,
    pub questions: Vec<Question>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Question {
    /// The key of its answer.
    pub id: String,
    /// A word or two for a tab.
    pub header: String,
    pub text: String,
    pub options: Vec<QuestionOption>,
    pub multiple: bool,
    /// An answer in the person's own words is accepted.
    pub free_text: bool,
    /// The answer is a secret and must not be shown or kept.
    pub secret: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuestionOption {
    pub label: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuestionReply {
    /// Answers by [`Question::id`]: the chosen labels, or the words given.
    Answered(BTreeMap<String, Vec<String>>),
    Dismissed,
}

/// Pengby's own tools, offered to the engine over MCP.
#[derive(Clone, PartialEq, Eq)]
pub struct HostMcp {
    pub url: String,
    /// Must open this one session's tools and nothing else, and stop working
    /// when the session closes. The engine's commands may get to read it,
    /// and an engine may keep it: Antigravity writes it to disk with the
    /// conversation.
    pub token: String,
}

impl fmt::Debug for HostMcp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostMcp")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

/// An earlier session to go on from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resume {
    pub session_id: String,
    /// Go on in a copy, leaving the original as it is.
    pub fork: bool,
    /// Copy only up to and including this turn (`external_turn_id`).
    pub fork_after_turn: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct SessionOptions {
    pub cwd: PathBuf,
    pub resume: Option<Resume>,
    /// None leaves the engine's own, whatever its settings in Pengby say.
    pub model: Option<String>,
    pub effort: Option<String>,
    /// The engine's own effort will do where the model does not take
    /// `effort`; otherwise that is an error.
    pub effort_yields: bool,
    /// One of the engine's own modes. Omitted, `plan` and `approval_mode`
    /// choose it.
    pub mode: Option<String>,
    pub plan: bool,
    pub approval_mode: ApprovalMode,
    /// Added to the engine's own instructions.
    pub instructions: Option<String>,
    pub host_mcp: Option<HostMcp>,
    /// Requests over ACP that Pengby may answer without asking.
    pub boundary: Option<BoundaryPolicy>,
}

impl SessionOptions {
    /// The model and effort asked for, as the engine with this `offer` knows
    /// them.
    fn fit(&self, offer: Offer<'_>, unlisted: bool) -> HarnessResult<EngineFit> {
        choice::fit(
            offer,
            Asked {
                model: self.model.as_deref(),
                unlisted,
                effort: self.effort.as_deref(),
                effort_yields: self.effort_yields,
            },
        )
    }
}

#[derive(Debug, Clone, Default)]
pub struct TurnInput {
    pub text: String,
    pub images: Vec<ImageInput>,
}

impl From<&str> for TurnInput {
    fn from(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            images: Vec::new(),
        }
    }
}

#[derive(Clone)]
pub struct ImageInput {
    pub media_type: String,
    /// The image's bytes in base64.
    pub data: String,
}

impl fmt::Debug for ImageInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ImageInput({}, {})", self.media_type, self.data.len())
    }
}

/// An open session with an engine. It runs one turn at a time.
#[async_trait]
pub trait HarnessSession: Send + Sync + 'static {
    /// The engine's id for it, once it has one.
    fn external_session_id(&self) -> Option<String>;
    /// What this session can do, now that the engine has said so itself.
    fn capabilities(&self) -> ThreadCapabilities;
    fn pid(&self) -> u32;
    /// Whether it can take another turn.
    fn is_usable(&self) -> bool;
    async fn prompt(&self, input: TurnInput) -> HarnessResult<TurnEvents>;
    /// Adds a message to the running turn. [`HarnessEvent::SteerAck`] with
    /// `message_id` follows once the engine has taken it in.
    async fn steer(&self, message_id: &str, input: TurnInput) -> HarnessResult<()>;
    /// Stops the running turn: the engine is asked to, and stopped itself if
    /// it does not. Returns once the turn has ended.
    async fn interrupt(&self) -> HarnessResult<()>;
    /// Has the engine shorten the conversation, as a turn of its own.
    async fn compact(&self) -> HarnessResult<TurnEvents>;
    /// Drops the turn `first` and all after it, `turns` in total, from the
    /// engine's conversation.
    async fn rollback(&self, first: &str, turns: u32) -> HarnessResult<()>;
    /// Takes over `options` for the next turn. False when only a new session
    /// can, which then resumes this one.
    async fn adopt(&self, options: &SessionOptions) -> HarnessResult<bool>;
    /// Ends the session and its process.
    async fn shutdown(&self);
}

#[async_trait]
impl Warm for dyn HarnessSession {
    fn is_usable(&self) -> bool {
        HarnessSession::is_usable(self)
    }
    async fn close(&self) {
        self.shutdown().await;
    }
}

/// Opens sessions over one protocol.
#[async_trait]
pub trait HarnessDriver: Send + Sync {
    fn protocol(&self) -> EngineProtocol;
    /// Starts `program` as `instance` and opens a session with it.
    async fn open(
        &self,
        instance: &EngineInstance,
        program: &Path,
        options: SessionOptions,
        host: Arc<dyn HarnessHost>,
    ) -> HarnessResult<Arc<dyn HarnessSession>>;
}

pub fn driver_for(protocol: EngineProtocol) -> &'static dyn HarnessDriver {
    match protocol {
        EngineProtocol::ClaudeStream => &ClaudeStreamDriver,
        EngineProtocol::CodexAppServer => &CodexAppServerDriver,
        EngineProtocol::Acp => &AcpClientDriver,
        EngineProtocol::PiRpc => &PiRpcDriver,
    }
}

/// Finds `instance`'s program and opens a session with it. An engine that is
/// not on, as `detector` has it, is never started this way.
pub async fn open_session(
    detector: &Detector,
    instance: &EngineInstance,
    options: SessionOptions,
    host: Arc<dyn HarnessHost>,
) -> HarnessResult<Arc<dyn HarnessSession>> {
    if !detector.switch(instance).enabled {
        return Err(HarnessError::Settings(format!(
            "{} is switched off. Turn it on under Settings → Engines first.",
            instance.name
        )));
    }
    let program = detect::require_program(instance)?;
    driver_for(instance.protocol)
        .open(instance, &program, options, host)
        .await
}

/// The turn a session is working on.
#[derive(Default)]
pub(crate) struct CurrentTurn(Mutex<Option<Arc<Turn>>>);

impl CurrentTurn {
    pub fn begin(
        &self,
        engine: &str,
        session: Option<String>,
    ) -> HarnessResult<(Arc<Turn>, TurnEvents)> {
        let mut current = self.0.lock();
        if current.as_ref().is_some_and(|turn| !turn.has_ended()) {
            return Err(HarnessError::Busy {
                engine: engine.to_owned(),
            });
        }
        let (turn, events) = Turn::start(session);
        *current = Some(turn.clone());
        Ok((turn, events))
    }

    /// The running turn; none between turns.
    pub fn get(&self) -> Option<Arc<Turn>> {
        self.0
            .lock()
            .as_ref()
            .filter(|turn| !turn.has_ended())
            .cloned()
    }

    pub fn require(&self, engine: &str) -> HarnessResult<Arc<Turn>> {
        self.get().ok_or_else(|| HarnessError::Idle {
            engine: engine.to_owned(),
        })
    }

    pub fn emit(&self, event: HarnessEvent) {
        if let Some(turn) = self.get() {
            turn.emit(event);
        }
    }

    /// The engine is gone; a running turn ends with why.
    pub fn engine_gone(&self, process: &Supervised) {
        if let Some(turn) = self.get() {
            turn.fail(process.exited_error().to_string(), ErrorKind::Exited);
        }
    }
}

/// Stops `turn` with the engine's own `interrupt`, and the engine itself if
/// the turn has not ended soon after.
pub(crate) async fn stop_turn(
    turn: &Turn,
    asks: &OpenAsks,
    process: &Supervised,
    interrupt: impl Future<Output = HarnessResult<()>>,
) {
    turn.mark_stopping();
    asks.withdraw_all();
    let asked = tokio::time::timeout(INTERRUPT_GRACE, async {
        if interrupt.await.is_ok() {
            turn.ended().await;
        }
    })
    .await;
    if asked.is_err() || !turn.has_ended() {
        process.terminate().await;
        turn.finish(StopReason::Cancelled, None);
    }
}

/// Requests of an engine that wait for a person.
#[derive(Default)]
pub(crate) struct OpenAsks(Mutex<HashMap<String, CancellationToken>>);

impl OpenAsks {
    /// Waits for `answer`; none when the request is withdrawn first.
    pub async fn wait<T>(&self, id: &str, answer: impl Future<Output = T>) -> Option<T> {
        let withdrawn = CancellationToken::new();
        self.0.lock().insert(id.to_owned(), withdrawn.clone());
        let answer = tokio::select! {
            biased;
            () = withdrawn.cancelled() => None,
            answer = answer => Some(answer),
        };
        self.0.lock().remove(id);
        answer
    }

    /// The engine no longer wants this answered.
    pub fn withdraw(&self, id: &str) {
        if let Some(open) = self.0.lock().remove(id) {
            open.cancel();
        }
    }

    pub fn withdraw_all(&self) {
        for (_, open) in self.0.lock().drain() {
            open.cancel();
        }
    }
}

/// Why a person sees a request in a chat that approves by itself.
pub(crate) fn override_reason(
    engine: &str,
    approval: ApprovalMode,
    reason: Option<&str>,
) -> Option<String> {
    let mode = match approval {
        ApprovalMode::Review => return None,
        ApprovalMode::Auto => "Auto",
        ApprovalMode::Yolo => "Yolo",
    };
    Some(match reason {
        Some(reason) => format!("{engine} asks for this even in {mode}: {reason}"),
        None => format!("{engine} leaves this decision to a person even in {mode}."),
    })
}

pub(crate) fn permission_option(
    id: impl Into<String>,
    label: impl Into<String>,
    kind: PermissionOptionKind,
) -> PermissionOptionInfo {
    PermissionOptionInfo {
        id: id.into(),
        label: label.into(),
        kind,
        description: None,
    }
}

/// What a probe learned about an engine.
#[derive(Debug, Default)]
pub(crate) struct Probed {
    /// Its version as its protocol tells it.
    pub version: Option<String>,
    pub auth: haarness_protocol::EngineAuthInfo,
    pub models: Vec<haarness_protocol::EngineModelOption>,
    pub default_model: Option<String>,
    /// See [`Offer::levels_guessed`].
    pub levels_guessed: bool,
    /// See [`Offer::takes_unlisted`].
    pub takes_unlisted: bool,
    pub modes: Vec<haarness_protocol::EngineModeOption>,
    pub default_mode: Option<String>,
    pub quotas: Vec<haarness_protocol::EngineQuotaWindow>,
    pub capabilities: Option<ThreadCapabilities>,
}

/// The usage of a turn that several requests make up, reported as it grows.
#[derive(Default)]
pub(crate) struct UsageSum(Option<HarnessUsage>);

impl UsageSum {
    pub fn add(&mut self, usage: &HarnessUsage) -> HarnessUsage {
        match &mut self.0 {
            Some(sum) => sum.add(usage),
            None => self.0 = Some(usage.clone()),
        }
        self.0.clone().unwrap_or_default()
    }

    pub fn reset(&mut self) {
        self.0 = None;
    }
}
