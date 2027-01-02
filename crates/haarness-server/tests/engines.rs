//! Chats on other coding agents, and work handed to them, with an engine
//! port that does what the last line of a message tells it to.

use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use futures::stream;
use haarness_core::{
    AgentRuntime, CoreError, CoreResult, EngineChoice, EngineFit, EventBus, ExternalApproval,
    ExternalEngine, ExternalEnginePort, ExternalEvent, ExternalInput, ExternalSessionSetup,
    ExternalStop, ExternalTurn, ExternalTurnControl, ExternalTurnHost, ExternalUsage, HostCall,
    ModelProvider, PermissionDecision, PermissionRule, ProviderEvent, ProviderMessage,
    ProviderRequest, ProviderStream, RuntimeConfig, StaticProviderRegistry, ThreadRepository,
};
use haarness_harnesses::choice;
use haarness_protocol::{
    ApprovalMode, ApprovalModeSetting, CompactRequest, CreateThreadRequest, EngineModelOption,
    EngineRef, FileDiff, FileDiffStatus, HandoffMode, HandoffThreadRequest, InputDelivery, Item,
    ItemData, ModelInfo, PendingPermissionInfo, PermissionOptionInfo, PermissionOptionKind,
    PermissionReply, PermissionReplyDecision, PromoteThreadRequest, ProviderInfo,
    QueueInputRequest, ScheduleOrigin, SetApprovalModeRequest, StartTurnRequest, Thread,
    ThreadCapabilities, ThreadId, TurnStatus, UpdateThreadRequest, UsageBillingKind,
};
use haarness_server::{NativeToolRegistry, engines::DelegateTool};
use haarness_store::{SqliteSnapshotStore, SqliteStore};
use serde_json::{Value, json};
use tokio::sync::{Barrier, Semaphore, mpsc};
use tokio_util::sync::CancellationToken;

/// Agents whose files name an engine.
#[path = "cases/engine_agents.rs"]
mod engine_agents;

/// Work that goes on in the background, by choice or for a person's message.
#[path = "cases/engine_background.rs"]
mod engine_background;

/// The model and effort an engine runs with.
#[path = "cases/engine_choice.rs"]
mod engine_choice;

/// Work a chat on one engine hands to another.
#[path = "cases/engine_peers.rs"]
mod engine_peers;

// ------------------------------------------------------------- the engines

/// What an engine was sent.
#[derive(Clone)]
struct Sent {
    setup: ExternalSessionSetup,
    text: String,
}

struct Port {
    engines: Mutex<Vec<ExternalEngine>>,
    sent: Mutex<Vec<Sent>>,
    /// Undo, closing and answers, in order.
    log: Arc<Mutex<Vec<String>>>,
    /// Which engines' models were waited for, in order.
    learned: Mutex<Vec<String>>,
    /// Why the engine refuses to undo.
    stubborn: Mutex<Option<String>>,
    /// Two turns that wait for each other.
    together: Arc<Barrier>,
    /// What engines do with Pengby's tools, for each `[use]` in turn.
    uses: Arc<Mutex<VecDeque<Vec<HostCall>>>>,
    /// A place for each `[hold]` that may go on.
    released: Arc<Semaphore>,
}

struct Control {
    steered: mpsc::UnboundedSender<Option<(String, String)>>,
}

#[async_trait]
impl ExternalTurnControl for Control {
    async fn steer(&self, message_id: &str, input: ExternalInput) -> CoreResult<()> {
        self.steered
            .send(Some((message_id.to_owned(), input.text)))
            .map_err(|_| CoreError::Conflict("The turn is over.".into()))
    }

    async fn interrupt(&self) {
        let _ = self.steered.send(None);
    }
}

fn engine(
    id: &str,
    name: &str,
    names: &[&str],
    capabilities: ThreadCapabilities,
) -> ExternalEngine {
    ExternalEngine {
        instance_id: id.into(),
        driver_id: id.into(),
        name: name.into(),
        names: std::iter::once(id)
            .chain(names.iter().copied())
            .map(str::to_owned)
            .collect(),
        description: "Writes and reviews code.".into(),
        sandbox: "Its own sandbox.".into(),
        capabilities,
        continuation_group: format!("{id}:home"),
        default_model: None,
        default_effort: None,
        own_model: Some("gem-4-neon".into()),
        models: models(),
        enabled: true,
        available: true,
        direct: true,
        delegate: true,
        auto_delegate: false,
        plans: true,
        tool_call_limit: None,
    }
}

/// Every engine here has the same ones.
fn models() -> Arc<[EngineModelOption]> {
    let model = |id: &str, name: &str, efforts: &[&str]| EngineModelOption {
        id: id.into(),
        name: name.into(),
        reasoning_efforts: efforts.iter().map(ToString::to_string).collect(),
        ..EngineModelOption::default()
    };
    Arc::new([
        model("gem-4-neon", "Gem Neon", &["low", "high", "xhigh"]),
        model("gem-4-carbon", "Gem Carbon", &["low", "high"]),
        model("opus", "Opus 5.6", &["low", "high", "xhigh"]),
        model("gpt-5.5", "GPT-5.5", &["low", "high"]),
        model("gpt-5.5-codex", "GPT-5.5 Codex", &["low", "high"]),
        model("echo-1", "Echo", &[]),
    ])
}

impl Port {
    fn new() -> Arc<Self> {
        let modes = vec![ApprovalMode::Review, ApprovalMode::Auto, ApprovalMode::Yolo];
        let able = ThreadCapabilities {
            steer: true,
            compact: true,
            rollback_conversation: true,
            fork_native: true,
            fork_at_item: true,
            approval_modes: modes.clone(),
            host_mcp_bridge: true,
            promote_to_thread: true,
            ..ThreadCapabilities::default()
        };
        let plain = ThreadCapabilities {
            approval_modes: modes,
            promote_to_thread: true,
            ..ThreadCapabilities::default()
        };
        let mut second = engine("codex-work", "Codex (work)", &[], able.clone());
        second.continuation_group = "codex:home".into();
        let mut eager = engine("opencode", "OpenCode", &["open code"], able.clone());
        eager.auto_delegate = true;
        let mut off = engine("kilo", "Kilo", &[], plain.clone());
        off.enabled = false;
        Arc::new(Self {
            engines: Mutex::new(vec![
                engine("codex", "Codex", &[], able.clone()),
                second,
                engine(
                    "claude-code",
                    "Claude Code",
                    &["claude", "claude code"],
                    able,
                ),
                engine("antigravity", "Antigravity", &["agy"], plain),
                eager,
                off,
            ]),
            sent: Mutex::default(),
            log: Arc::default(),
            learned: Mutex::default(),
            stubborn: Mutex::default(),
            together: Arc::new(Barrier::new(2)),
            uses: Arc::default(),
            released: Arc::new(Semaphore::new(0)),
        })
    }

    fn sent(&self) -> Vec<Sent> {
        self.sent.lock().unwrap().clone()
    }

    fn last(&self) -> Sent {
        self.sent().pop().expect("nothing was sent to an engine")
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

#[async_trait]
impl ExternalEnginePort for Port {
    fn engines(&self) -> Vec<ExternalEngine> {
        self.engines.lock().unwrap().clone()
    }

    fn settle(&self, instance_id: &str, asked: &[EngineChoice]) -> CoreResult<EngineFit> {
        let engine = self.engine(instance_id).unwrap();
        let offer = choice::Offer {
            engine: &engine.name,
            models: &engine.models,
            default_model: Some("gem-4-neon"),
            levels_guessed: false,
            takes_unlisted: false,
        };
        let set = EngineChoice::new(
            engine.default_model.as_deref(),
            engine.default_effort.as_deref(),
        );
        choice::settle(offer, asked, &set).map_err(|error| CoreError::Invalid(error.to_string()))
    }

    async fn learn(&self, instance_id: &str, again: bool) {
        let what = if again { "learn again" } else { "learn" };
        self.learned
            .lock()
            .unwrap()
            .push(format!("{what} {instance_id}"));
    }

    async fn start_turn(
        &self,
        setup: ExternalSessionSetup,
        input: ExternalInput,
        host: Arc<dyn ExternalTurnHost>,
    ) -> CoreResult<ExternalTurn> {
        let number = {
            let mut sent = self.sent.lock().unwrap();
            sent.push(Sent {
                setup: setup.clone(),
                text: input.text.clone(),
            });
            sent.len()
        };
        let session = setup
            .resume
            .as_ref()
            .filter(|resume| !resume.fork)
            .map_or_else(
                || format!("session-{number}"),
                |resume| resume.session_id.clone(),
            );
        let (events, receiver) = mpsc::unbounded_channel();
        let (steered, steers) = mpsc::unbounded_channel();
        let act = Act {
            number,
            session,
            folder: setup.folder,
            runs: (
                setup.model.or_else(|| Some("gem-4-neon".into())),
                setup.effort.or_else(|| Some("high".into())),
            ),
            host,
            events,
            steers,
            log: Arc::clone(&self.log),
            together: Arc::clone(&self.together),
            uses: Arc::clone(&self.uses),
            released: Arc::clone(&self.released),
        };
        let told = input.text.lines().last().unwrap_or_default().to_owned();
        tokio::spawn(act.play(told));
        Ok(ExternalTurn {
            control: Arc::new(Control { steered }),
            events: receiver,
        })
    }

    async fn compact(
        &self,
        setup: ExternalSessionSetup,
        _host: Arc<dyn ExternalTurnHost>,
    ) -> CoreResult<ExternalTurn> {
        self.log.lock().unwrap().push(format!(
            "compact {}",
            setup
                .resume
                .map(|resume| resume.session_id)
                .unwrap_or_default()
        ));
        let (events, receiver) = mpsc::unbounded_channel();
        let _ = events.send(done("", None, None, ExternalStop::Completed));
        Ok(ExternalTurn {
            control: Arc::new(Control {
                steered: mpsc::unbounded_channel().0,
            }),
            events: receiver,
        })
    }

    async fn rollback(
        &self,
        _setup: ExternalSessionSetup,
        first: &str,
        turns: u32,
    ) -> CoreResult<()> {
        if let Some(why) = self.stubborn.lock().unwrap().clone() {
            return Err(CoreError::Provider(why));
        }
        self.log
            .lock()
            .unwrap()
            .push(format!("rollback {first} x{turns}"));
        Ok(())
    }

    async fn release(&self, _thread: ThreadId) {
        self.log.lock().unwrap().push("release".into());
    }

    async fn shutdown(&self) {}
}

fn done(
    text: &str,
    session: Option<&str>,
    turn: Option<String>,
    stop: ExternalStop,
) -> ExternalEvent {
    ExternalEvent::Done {
        text: text.into(),
        session_id: session.map(str::to_owned),
        turn_id: turn,
        usage: Some(ExternalUsage {
            input_tokens: 100,
            output_tokens: 7,
            cache_read_tokens: 60,
            billing_kind: UsageBillingKind::Subscription,
            context_tokens: Some(107),
            context_window: Some(1000),
            ..ExternalUsage::default()
        }),
        stop,
    }
}

/// One turn of an engine.
struct Act {
    number: usize,
    session: String,
    folder: PathBuf,
    runs: (Option<String>, Option<String>),
    host: Arc<dyn ExternalTurnHost>,
    events: mpsc::UnboundedSender<ExternalEvent>,
    steers: mpsc::UnboundedReceiver<Option<(String, String)>>,
    log: Arc<Mutex<Vec<String>>>,
    together: Arc<Barrier>,
    uses: Arc<Mutex<VecDeque<Vec<HostCall>>>>,
    released: Arc<Semaphore>,
}

impl Act {
    fn tell(&self, event: ExternalEvent) {
        let _ = self.events.send(event);
    }

    async fn play(mut self, told: String) {
        self.tell(ExternalEvent::Session {
            id: self.session.clone(),
            model: self.runs.0.clone(),
            effort: self.runs.1.clone(),
        });
        let mut stop = ExternalStop::Completed;
        let mut reply = "All done.".to_owned();
        if let Some(request) = asks_about(&told, &self.folder) {
            let answer = self.host.approve(request).await;
            self.log.lock().unwrap().push(format!("{answer:?}"));
            reply = "Heard you.".into();
        }
        if told.contains("[edit]") {
            self.edit().await;
        }
        if told.contains("[both]") {
            tokio::time::timeout(Duration::from_secs(20), self.together.wait())
                .await
                .expect("the two agents did not work at the same time");
        }
        if told.contains("[tools]") {
            let mut tools: Vec<_> = self
                .host
                .tools()
                .into_iter()
                .map(|tool| tool.name)
                .collect();
            tools.sort();
            reply = tools.join(" ");
        }
        if told.contains("[use]") {
            let calls = self.uses.lock().unwrap().pop_front().unwrap();
            let using = Self::use_tools(&self.host, &self.events, &calls);
            tokio::select! {
                replies = using => reply = replies,
                // Told to stop, it takes its calls back.
                () = Self::told_to_stop(&mut self.steers, &self.events) => {
                    stop = ExternalStop::Cancelled;
                }
            }
        }
        if told.contains("[hold]") {
            tokio::select! {
                place = self.released.acquire() => place.unwrap().forget(),
                () = Self::told_to_stop(&mut self.steers, &self.events) => {
                    stop = ExternalStop::Cancelled;
                }
            }
        }
        if told.contains("[take back]") {
            let calls = self.uses.lock().unwrap().pop_front().unwrap();
            let using = Self::use_tools(&self.host, &self.events, &calls);
            let _ = tokio::time::timeout(Duration::from_millis(500), using).await;
        }
        if told.contains("[wait]") {
            match self.steers.recv().await {
                Some(Some((id, text))) => {
                    self.tell(ExternalEvent::SteerTaken { message_id: id });
                    reply = format!("Noted: {text}");
                }
                _ => stop = ExternalStop::Cancelled,
            }
        }
        // Takes the first message without a word of it until a second comes.
        if told.contains("[quiet]") {
            let mut heard = Vec::new();
            while let Some(Some((id, text))) = self.steers.recv().await {
                self.log.lock().unwrap().push(format!("heard {text}"));
                heard.push((id, text));
                if heard.len() == 2 {
                    break;
                }
            }
            let texts: Vec<_> = heard.iter().map(|(_, text)| text.as_str()).collect();
            reply = format!("Noted: {}", texts.join(", "));
            for (message_id, _) in heard {
                self.tell(ExternalEvent::SteerTaken { message_id });
            }
        }
        if told.contains("[limit]") {
            self.tell(ExternalEvent::Limit {
                message: "The five hours are used up.".into(),
                reset_at: "2027-01-03T01:36:41Z".parse().ok(),
                window: Some("5h".into()),
            });
            stop = ExternalStop::Failed;
        }
        if stop == ExternalStop::Completed {
            let (first, second) = reply.split_at(3);
            self.tell(ExternalEvent::Text(first.into()));
            self.tell(ExternalEvent::Text(second.into()));
        }
        let turn = (stop == ExternalStop::Completed).then(|| format!("turn-{}", self.number));
        self.tell(done(&reply, Some(&self.session), turn, stop));
    }

    /// Takes in what it is told meanwhile, until it is told to stop.
    async fn told_to_stop(
        steers: &mut mpsc::UnboundedReceiver<Option<(String, String)>>,
        events: &mpsc::UnboundedSender<ExternalEvent>,
    ) {
        while let Some(Some((message_id, _))) = steers.recv().await {
            let _ = events.send(ExternalEvent::SteerTaken { message_id });
        }
    }

    /// Uses Pengby's tools, all at the same time, and tells of each call as
    /// an engine does.
    async fn use_tools(
        host: &Arc<dyn ExternalTurnHost>,
        events: &mpsc::UnboundedSender<ExternalEvent>,
        calls: &[HostCall],
    ) -> String {
        for (index, call) in calls.iter().enumerate() {
            let mut input = call.arguments.clone();
            input["toolSummary"] = json!("What the engine adds");
            let _ = events.send(ExternalEvent::CallStarted {
                call_id: format!("use-{index}"),
                tool: call.tool.clone(),
                raw_tool: format!("mcp__pengby__{}", call.tool),
                title: call.tool.clone(),
                input,
                locations: Vec::new(),
                parent_call_id: None,
            });
        }
        // The last one's request arrives first.
        let results = (0..calls.len()).rev().map(async |index| {
            let call = &calls[index];
            let wait = Duration::from_millis(20) * u32::try_from(calls.len() - index).unwrap();
            tokio::time::sleep(wait).await;
            let result = host
                .call_tool(call, &call.tool, call.arguments.clone())
                .await;
            let (output, error) = match result {
                Ok(output) => (output.text, None),
                Err(error) => (String::new(), Some(error.to_string())),
            };
            let reply = error.clone().unwrap_or_else(|| output.clone());
            let _ = events.send(ExternalEvent::CallEnded {
                call_id: format!("use-{index}"),
                tool: call.tool.clone(),
                title: call.tool.clone(),
                output,
                error,
                diffs: Vec::new(),
                metadata: json!({"seen": "by the engine"}),
            });
            reply
        });
        futures::future::join_all(results).await.join("\n")
    }

    async fn edit(&self) {
        tokio::fs::write(self.folder.join("made.txt"), "by an engine\n")
            .await
            .unwrap();
        self.tell(ExternalEvent::Reasoning("A file is missing.".into()));
        self.tell(ExternalEvent::CallStarted {
            call_id: "edit-1".into(),
            tool: "write".into(),
            raw_tool: "Write".into(),
            title: "made.txt".into(),
            input: json!({"path": "made.txt", "content": "by an engine\n"}),
            locations: vec!["made.txt".into()],
            parent_call_id: None,
        });
        self.tell(ExternalEvent::CallEnded {
            call_id: "edit-1".into(),
            tool: "write".into(),
            title: "made.txt".into(),
            output: "Wrote it.".into(),
            error: None,
            diffs: vec![FileDiff {
                file: "made.txt".into(),
                status: FileDiffStatus::Added,
                additions: 1,
                deletions: 0,
                patch: Some("@@ -0,0 +1 @@\n+by an engine\n".into()),
                before: None,
                after: None,
                binary: false,
                truncated: false,
            }],
            metadata: Value::Null,
        });
    }
}

fn asked() -> ExternalApproval {
    let option = |id: &str, label: &str, kind| PermissionOptionInfo {
        id: id.into(),
        label: label.into(),
        description: None,
        kind,
    };
    ExternalApproval {
        call_id: None,
        tool: "bash".into(),
        raw_tool: "Bash".into(),
        title: "deploy the site".into(),
        input: json!({"command": "deploy the site"}),
        locations: Vec::new(),
        diffs: Vec::new(),
        reason: None,
        override_reason: None,
        options: vec![
            option("yes", "Go ahead", PermissionOptionKind::AllowOnce),
            option("chat", "Yes, all day", PermissionOptionKind::AllowAlways),
            option("staging", "Only staging", PermissionOptionKind::Other),
            option("no", "No", PermissionOptionKind::RejectOnce),
        ],
        subagent_title: None,
        host_tool: false,
        routine: false,
    }
}

/// What the engine asks where its message says `[ask]`, or `[ask:<what>]`.
fn asks_about(told: &str, folder: &std::path::Path) -> Option<ExternalApproval> {
    let run = |command: &str| ExternalApproval {
        title: command.into(),
        input: json!({"command": command}),
        ..asked()
    };
    let edit = |file: &str| {
        let path = folder.join(file).display().to_string();
        ExternalApproval {
            tool: "write".into(),
            raw_tool: "Write".into(),
            title: file.into(),
            input: json!({"path": path, "content": "{}"}),
            locations: vec![path],
            ..asked()
        }
    };
    let (_, what) = told.split_once("[ask")?;
    Some(match what.split_once(']')?.0 {
        "" => asked(),
        // It leaves this to a person whatever its mode is.
        ":insists" => ExternalApproval {
            override_reason: Some("It leaves its sandbox.".into()),
            ..asked()
        },
        ":denied" => run("rm -rf site"),
        ":config" => edit(".haarness/haarness.json"),
        ":keys" => edit("engine-keys.json"),
        // A tool Pengby has no rules for, about the same file.
        ":own-tool" => ExternalApproval {
            tool: "notebook".into(),
            raw_tool: "Notebook".into(),
            ..edit("engine-keys.json")
        },
        other => panic!("no request for {other}"),
    })
}

// ------------------------------------------------------ Pengby's own agent

type Calls = Vec<(&'static str, Value)>;

/// Makes the calls it is given, a batch for each request, then says it is
/// done. In a chat that opens with `[ponder]` it waits for a place first.
struct Native {
    calls: Mutex<VecDeque<Calls>>,
    requests: Mutex<Vec<ProviderRequest>>,
    released: Semaphore,
}

impl Default for Native {
    fn default() -> Self {
        Self {
            calls: Mutex::default(),
            requests: Mutex::default(),
            released: Semaphore::new(0),
        }
    }
}

/// Whether the chat `request` is for opens with a task that says `[ponder]`.
fn ponders(request: &ProviderRequest) -> bool {
    request
        .messages
        .iter()
        .find_map(|message| match message {
            ProviderMessage::Text { role, content } if role == "user" => Some(content),
            _ => None,
        })
        .is_some_and(|content| content.contains("[ponder]"))
}

#[async_trait]
impl ModelProvider for Native {
    fn id(&self) -> &'static str {
        "echo"
    }

    fn info(&self) -> ProviderInfo {
        ProviderInfo {
            id: "echo".into(),
            name: "Echo".into(),
            authenticated: true,
            models: vec![ModelInfo {
                id: "echo-1".into(),
                display_name: "Echo".into(),
                reasoning: false,
                reasoning_efforts: Vec::new(),
                images: false,
                video: false,
                tools: true,
                context_window: None,
                max_output_tokens: None,
                pricing: None,
                ..ModelInfo::default()
            }],
        }
    }

    async fn stream(
        &self,
        request: ProviderRequest,
        cancel: CancellationToken,
    ) -> CoreResult<ProviderStream> {
        let mut events = Vec::new();
        if request.system == haarness_core::system_prompt_for("title") {
            events.push(ProviderEvent::TextDelta("A chat".into()));
        } else if ponders(&request) {
            tokio::select! {
                place = self.released.acquire() => place.unwrap().forget(),
                () = cancel.cancelled() => return Err(CoreError::Cancelled),
            }
            events.push(ProviderEvent::TextDelta("The lexer is fine.".into()));
        } else {
            self.requests.lock().unwrap().push(request);
            match self.calls.lock().unwrap().pop_front() {
                Some(calls) => {
                    for (index, (name, arguments)) in calls.into_iter().enumerate() {
                        events.push(ProviderEvent::ToolCall {
                            call_id: format!("call-{}-{index}", uuid::Uuid::now_v7()),
                            name: name.into(),
                            arguments,
                            provider_metadata: Value::Null,
                        });
                    }
                }
                None => events.push(ProviderEvent::TextDelta("Pengby is done.".into())),
            }
        }
        events.push(ProviderEvent::Finished {
            reason: "completed".into(),
        });
        Ok(Box::pin(stream::iter(events.into_iter().map(Ok))))
    }
}

// --------------------------------------------------------------- the stage

struct Stage {
    runtime: AgentRuntime,
    store: Arc<SqliteStore>,
    port: Arc<Port>,
    native: Arc<Native>,
    folder: PathBuf,
    _root: tempfile::TempDir,
}

fn stage(mode: ApprovalMode) -> Stage {
    stage_with(mode, RuntimeConfig::default())
}

fn stage_with(mode: ApprovalMode, config: RuntimeConfig) -> Stage {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("work");
    std::fs::create_dir(&folder).unwrap();
    let folder = dunce::canonicalize(folder).unwrap();
    let database = root.path().join("db.sqlite");
    let store = Arc::new(SqliteStore::open(&database).unwrap());
    let snapshots = SqliteSnapshotStore::open(&database, folder.clone()).unwrap();
    let port = Port::new();
    let native = Arc::new(Native::default());
    let mut config = RuntimeConfig {
        approval_mode: mode,
        ..config
    };
    if mode == ApprovalMode::Review {
        config.base_rules.push(PermissionRule {
            pattern: "bash:*".into(),
            decision: PermissionDecision::Ask,
        });
    }
    let runtime = runtime_on(&store, &native, Some(&port), &folder, config)
        .with_snapshots(Arc::new(snapshots));
    Stage {
        runtime,
        store,
        port,
        native,
        folder,
        _root: root,
    }
}

/// A server's runtime over `store`; without a `port` one that runs no
/// engines, as in Pengby Cloud.
fn runtime_on(
    store: &Arc<SqliteStore>,
    native: &Arc<Native>,
    port: Option<&Arc<Port>>,
    folder: &std::path::Path,
    config: RuntimeConfig,
) -> AgentRuntime {
    let mut tools = NativeToolRegistry::new(folder.to_path_buf());
    if let Some(port) = port {
        tools = tools.with_tools(vec![Arc::new(DelegateTool::new(
            port.clone(),
            store.clone(),
            folder.to_path_buf(),
        ))]);
    }
    let runtime = AgentRuntime::with_config(
        store.clone(),
        Arc::new(StaticProviderRegistry::new(vec![
            native.clone() as Arc<dyn ModelProvider>
        ])),
        Arc::new(tools),
        EventBus::new(1024),
        folder.to_path_buf(),
        String::new(),
        config,
    );
    match port {
        Some(port) => runtime.with_engines(port.clone()),
        None => runtime,
    }
}

fn message(text: &str) -> StartTurnRequest {
    serde_json::from_value(json!({"requestId": uuid::Uuid::now_v7(), "text": text})).unwrap()
}

fn queued(text: &str, delivery: InputDelivery) -> QueueInputRequest {
    let mut request: QueueInputRequest =
        serde_json::from_value(json!({"requestId": uuid::Uuid::now_v7(), "text": text})).unwrap();
    request.delivery = delivery;
    request
}

fn shorten() -> CompactRequest {
    serde_json::from_value(json!({})).unwrap()
}

fn external(id: &str) -> EngineRef {
    EngineRef::External {
        instance_id: id.into(),
        driver_id: id.into(),
    }
}

fn handoff(to: EngineRef, mode: HandoffMode) -> HandoffThreadRequest {
    HandoffThreadRequest {
        target_engine: to,
        target_model: None,
        target_provider: None,
        target_agent: None,
        mode,
        title: None,
        instructions: None,
    }
}

impl Stage {
    async fn chat(&self, engine: Option<&str>) -> Thread {
        let mut request = CreateThreadRequest {
            title: Some("A chat".into()),
            ..CreateThreadRequest::default()
        };
        match engine {
            Some(id) => request.engine = Some(Box::new(external(id))),
            None => {
                request.provider = Some("echo".into());
                request.model = Some("echo-1".into());
            }
        }
        self.runtime.create_thread(request).await.unwrap()
    }

    /// Sends `text` and waits for the turn to end.
    async fn say(&self, chat: ThreadId, text: &str) -> TurnStatus {
        let turn = self.runtime.start_turn(chat, message(text)).await.unwrap();
        self.ended(turn.id).await
    }

    async fn ended(&self, turn: haarness_protocol::TurnId) -> TurnStatus {
        for _ in 0..1000 {
            let turn = self.runtime.turn(turn).await.unwrap();
            if !matches!(turn.status, TurnStatus::Queued | TurnStatus::Running)
                && self
                    .runtime
                    .active_turn(turn.thread_id)
                    .await
                    .unwrap()
                    .is_none()
            {
                return turn.status;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the turn did not end");
    }

    async fn items(&self, chat: ThreadId) -> Vec<Item> {
        self.runtime.items(chat, None).await.unwrap()
    }

    async fn asks(&self, count: usize) -> Vec<PendingPermissionInfo> {
        for _ in 0..1000 {
            let pending = self.runtime.pending_permissions();
            if pending.len() >= count {
                return pending;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("nothing asked");
    }

    async fn reply(
        &self,
        request: &PendingPermissionInfo,
        decision: PermissionReplyDecision,
        option: Option<&str>,
    ) {
        let reply = PermissionReply {
            decision,
            feedback: None,
            option_id: option.map(str::to_owned),
        };
        self.runtime
            .reply_permission(&request.permission_id, reply)
            .await
            .unwrap();
    }

    /// The results of the calls of `delegate_harness`.
    async fn results(&self, chat: ThreadId) -> Vec<(String, bool, Value)> {
        self.results_of(chat, "delegate_harness").await
    }

    async fn results_of(&self, chat: ThreadId, tool: &str) -> Vec<(String, bool, Value)> {
        self.items(chat)
            .await
            .into_iter()
            .filter_map(|item| match item.data {
                ItemData::ToolResult {
                    name,
                    output,
                    is_error,
                    metadata,
                    ..
                } if name == tool => Some((output, is_error, metadata)),
                _ => None,
            })
            .collect()
    }

    fn plan(&self, calls: Calls) {
        self.native.calls.lock().unwrap().push_back(calls);
    }

    /// The tools Pengby's own agent had in its last request.
    fn offered(&self) -> Vec<String> {
        let requests = self.native.requests.lock().unwrap();
        let last = requests.last().unwrap();
        last.tools.iter().map(|tool| tool.name.clone()).collect()
    }
}

fn hand(engine: &str, prompt: &str) -> (&'static str, Value) {
    (
        "delegate_harness",
        json!({"engine": engine, "prompt": prompt}),
    )
}

fn child(metadata: &Value) -> ThreadId {
    serde_json::from_value(metadata["childThreadId"].clone()).unwrap()
}

fn replies(items: &[Item]) -> Vec<&str> {
    items
        .iter()
        .filter_map(|item| match &item.data {
            ItemData::AssistantMessage { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

// ---------------------------------------------------------- chats on engines

#[tokio::test]
async fn a_chat_on_an_engine_keeps_what_the_engine_did() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(Some("codex")).await;
    assert_eq!(chat.engine.as_deref(), Some(&external("codex")));
    let capabilities = chat.capabilities.as_deref().unwrap();
    assert!(capabilities.steer && capabilities.rollback_conversation);

    assert_eq!(
        stage.say(chat.id, "Add the file [edit]").await,
        TurnStatus::Completed
    );
    let sent = stage.port.last();
    assert_eq!(sent.text, "Add the file [edit]");
    assert_eq!(sent.setup.resume, None);
    assert_eq!(sent.setup.folder, stage.folder);
    assert_eq!(sent.setup.approval_mode, ApprovalMode::Yolo);

    let items = stage.items(chat.id).await;
    assert_eq!(replies(&items), ["All done."]);
    assert!(items.iter().any(
        |item| matches!(&item.data, ItemData::Reasoning { text, .. } if text == "A file is missing.")
    ));
    let result = items.iter().find_map(|item| match &item.data {
        ItemData::ToolResult { metadata, .. } => Some(metadata),
        _ => None,
    });
    assert_eq!(result.unwrap()["diffs"][0]["file"], "made.txt");
    let usage = items.iter().find_map(|item| match &item.data {
        ItemData::Usage {
            input_tokens,
            billing_kind,
            ..
        } => Some((*input_tokens, billing_kind.unwrap_or_default())),
        _ => None,
    });
    assert_eq!(usage, Some((100, UsageBillingKind::Subscription)));

    // The next message goes to the same session, and only that message.
    stage.say(chat.id, "Thanks").await;
    let sent = stage.port.last();
    assert_eq!(sent.text, "Thanks");
    assert_eq!(sent.setup.resume.unwrap().session_id, "session-1");
    let kept = stage.store.get_external_session(chat.id).await.unwrap();
    assert_eq!(kept.unwrap().external_session_id, "session-1");
    let context = stage.runtime.context_usage(chat.id).await.unwrap();
    assert_eq!((context.estimate.tokens, context.window), (107, Some(1000)));
    assert!(stage.native.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_engine_at_its_limit_says_when_it_ends() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(Some("claude-code")).await;
    assert_eq!(stage.say(chat.id, "[limit]").await, TurnStatus::Failed);
    let items = stage.items(chat.id).await;
    let error = items.iter().find_map(|item| match &item.data {
        ItemData::Error {
            message, reset_at, ..
        } => Some((message.as_str(), *reset_at)),
        _ => None,
    });
    let (message, reset_at) = error.unwrap();
    assert!(message.contains("The five hours are used up."), "{message}");
    assert_eq!(reset_at, "2027-01-03T01:36:41Z".parse().ok());
}

#[tokio::test]
async fn the_answer_picked_on_a_card_is_the_one_the_engine_gets() {
    use PermissionReplyDecision::{Always, Once, Reject};

    let stage = stage(ApprovalMode::Review);
    let chat = stage.chat(Some("codex")).await;
    for (decision, option, expected) in [
        (
            Once,
            Some("staging"),
            "Choice { id: \"staging\", message: None }",
        ),
        // The option counts, whatever the decision beside it says.
        (Once, Some("chat"), "Choice { id: \"chat\", message: None }"),
        (Always, Some("yes"), "Choice { id: \"yes\", message: None }"),
        // Clients that know no options.
        (Once, None, "AllowOnce"),
        (Always, None, "AllowAlways"),
        (Reject, None, "Reject { message: None }"),
        (Once, Some("made up"), "AllowOnce"),
    ] {
        let turn = stage
            .runtime
            .start_turn(chat.id, message("[ask]"))
            .await
            .unwrap();
        let asks = stage.asks(1).await;
        let ask = &asks[0];
        assert_eq!(ask.engine_name.as_deref(), Some("Codex"));
        let ids: Vec<_> = ask
            .options
            .iter()
            .map(|option| option.id.as_str())
            .collect();
        assert_eq!(ids, ["yes", "chat", "staging", "no"]);
        assert_eq!(ask.thread_id, chat.id);
        stage.reply(ask, decision, option).await;
        stage.ended(turn.id).await;
        assert_eq!(stage.port.log().last().unwrap(), expected);
    }
}

/// A stage whose rules refuse `rm`, with a file Pengby keeps sign-ins in.
fn guarded(mode: ApprovalMode) -> Stage {
    let mut config = RuntimeConfig::default();
    config.base_rules.push(PermissionRule {
        pattern: "bash:rm *".into(),
        decision: PermissionDecision::Deny,
    });
    let stage = stage_with(mode, config);
    haarness_core::record_credential_store(stage.folder.join("engine-keys.json"), false);
    stage
}

async fn switch(stage: &Stage, chat: ThreadId, mode: ApprovalModeSetting) {
    let request = SetApprovalModeRequest {
        mode,
        revision: None,
    };
    stage
        .runtime
        .set_approval_mode(chat, request)
        .await
        .unwrap();
}

/// Yolo answers an engine as it does Pengby's own agent: also what the
/// engine leaves to a person and an edit of Pengby's configuration, never
/// what a rule denies nor the files Pengby keeps sign-ins in.
#[tokio::test]
async fn yolo_answers_an_engine_except_for_denied_calls_and_sign_ins() {
    let stage = guarded(ApprovalMode::Yolo);
    let in_yolo = stage.chat(Some("codex")).await;
    let in_review = stage.chat(Some("codex")).await;
    switch(&stage, in_review.id, ApprovalModeSetting::Review).await;
    // A chat in Yolo, and a `--yolo` turn of one that is not.
    for (chat, yolo) in [(in_yolo.id, false), (in_review.id, true)] {
        let send = async |text: &str| {
            let mut request = message(text);
            request.auto_approve = yolo;
            stage.runtime.start_turn(chat, request).await.unwrap()
        };
        for what in ["[ask]", "[ask:insists]", "[ask:config]"] {
            let turn = send(what).await;
            assert_eq!(stage.ended(turn.id).await, TurnStatus::Completed);
            assert_eq!(stage.port.log().last().unwrap(), "AllowOnce", "{what}");
        }
        let turn = send("[ask:denied]").await;
        stage.ended(turn.id).await;
        let answer = stage.port.log().last().unwrap().clone();
        assert!(
            answer.starts_with("Reject") && answer.contains("bash:rm *"),
            "{answer}"
        );
        for what in ["[ask:keys]", "[ask:own-tool]"] {
            let turn = send(what).await;
            let ask = stage.asks(1).await.remove(0);
            assert_eq!(ask.yolo_answers, Some(false), "{what}");
            switch(&stage, in_yolo.id, ApprovalModeSetting::Yolo).await;
            assert_eq!(stage.runtime.pending_permissions().len(), 1, "{what}");
            stage
                .reply(&ask, PermissionReplyDecision::Reject, None)
                .await;
            stage.ended(turn.id).await;
            assert_eq!(
                stage.port.log().last().unwrap(),
                "Reject { message: None }",
                "{what}"
            );
        }
    }
    assert!(stage.runtime.pending_permissions().is_empty());
}

/// What an engine leaves to a person waits for one in Review and in Auto,
/// until Yolo comes on.
#[tokio::test]
async fn an_engines_waiting_request_goes_ahead_when_yolo_comes_on() {
    let stage = guarded(ApprovalMode::Review);
    let chat = stage.chat(Some("codex")).await;
    for what in ["[ask:insists]", "[ask:config]"] {
        switch(&stage, chat.id, ApprovalModeSetting::Review).await;
        let turn = stage
            .runtime
            .start_turn(chat.id, message(what))
            .await
            .unwrap();
        let ask = stage.asks(1).await.remove(0);
        assert_eq!(ask.yolo_answers, Some(true), "{what}");
        switch(&stage, chat.id, ApprovalModeSetting::Auto).await;
        assert_eq!(
            stage.runtime.pending_permissions()[0].permission_id,
            ask.permission_id,
            "{what} is a person's in Auto"
        );
        switch(&stage, chat.id, ApprovalModeSetting::Yolo).await;
        assert_eq!(stage.ended(turn.id).await, TurnStatus::Completed);
        assert_eq!(stage.port.log().last().unwrap(), "AllowOnce", "{what}");
    }
    // In Auto from the start they ask just the same.
    switch(&stage, chat.id, ApprovalModeSetting::Auto).await;
    for what in ["[ask:insists]", "[ask:config]"] {
        let turn = stage
            .runtime
            .start_turn(chat.id, message(what))
            .await
            .unwrap();
        let ask = stage.asks(1).await.remove(0);
        stage.reply(&ask, PermissionReplyDecision::Once, None).await;
        stage.ended(turn.id).await;
    }
}

/// A schedule's own approval covers an engine's ordinary requests and no
/// more; a chat a person set to Yolo covers the rest.
#[tokio::test]
async fn a_scheduled_engine_goes_past_ordinary_requests_only_in_yolo() {
    let stage = guarded(ApprovalMode::Review);
    for (mode, expected) in [
        (ApprovalModeSetting::Review, "Reject"),
        (ApprovalModeSetting::Yolo, "AllowOnce"),
    ] {
        for (what, expected) in [
            ("[ask]", "AllowOnce"),
            ("[ask:insists]", expected),
            ("[ask:config]", expected),
            // Nobody is there to ask about these.
            ("[ask:keys]", "Reject"),
        ] {
            // Each run has a chat of its own; later turns there are a
            // person's.
            let chat = stage
                .runtime
                .create_thread(CreateThreadRequest {
                    title: Some("Nightly".into()),
                    engine: Some(Box::new(external("codex"))),
                    schedule: Some(ScheduleOrigin {
                        id: uuid::Uuid::now_v7(),
                        name: "Nightly".into(),
                    }),
                    ..CreateThreadRequest::default()
                })
                .await
                .unwrap();
            switch(&stage, chat.id, mode).await;
            let mut request = message(what);
            request.auto_approve = true;
            let turn = stage.runtime.start_turn(chat.id, request).await.unwrap();
            stage.ended(turn.id).await;
            let answer = stage.port.log().last().unwrap().clone();
            assert!(answer.starts_with(expected), "{mode:?} {what}: {answer}");
        }
    }
    assert!(stage.runtime.pending_permissions().is_empty());
}

/// In a published chat what an engine leaves to a person is its owner's, in
/// Yolo too.
#[tokio::test]
async fn in_a_published_chat_an_engines_special_requests_stay_its_owners() {
    let stage = guarded(ApprovalMode::Yolo);
    let chat = stage.chat(Some("codex")).await;
    haarness_core::shared_chats::mark(chat.id);
    for what in ["[ask:insists]", "[ask:config]"] {
        let turn = stage
            .runtime
            .start_turn(chat.id, message(what))
            .await
            .unwrap();
        let ask = stage.asks(1).await.remove(0);
        assert_eq!(ask.yolo_answers, Some(false), "{what}");
        stage
            .reply(&ask, PermissionReplyDecision::Reject, None)
            .await;
        stage.ended(turn.id).await;
    }
}

#[tokio::test]
async fn a_message_joins_the_turn_where_the_engine_can_and_waits_where_not() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(Some("codex")).await;
    let turn = stage
        .runtime
        .start_turn(chat.id, message("[wait]"))
        .await
        .unwrap();
    stage
        .runtime
        .queue_input(chat.id, queued("Use tabs", InputDelivery::Steer))
        .await
        .unwrap();
    assert_eq!(stage.ended(turn.id).await, TurnStatus::Completed);
    assert_eq!(replies(&stage.items(chat.id).await), ["Noted: Use tabs"]);
    assert_eq!(stage.port.sent().len(), 1);
    assert!(
        stage
            .runtime
            .input_queue(chat.id)
            .await
            .unwrap()
            .items
            .is_empty()
    );

    // One that takes nothing in while it works gets it as its next turn.
    let chat = stage.chat(Some("antigravity")).await;
    let turn = stage
        .runtime
        .start_turn(chat.id, message("[ask] first"))
        .await
        .unwrap();
    stage
        .runtime
        .queue_input(chat.id, queued("Use tabs", InputDelivery::Steer))
        .await
        .unwrap();
    assert_eq!(stage.ended(turn.id).await, TurnStatus::Completed);
    for _ in 0..500 {
        if stage.port.last().text == "Use tabs" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(stage.port.last().text, "Use tabs");
    assert_eq!(stage.port.sent().len(), 3);
}

/// An engine given a message may act on it before it says so: from then on
/// nobody is told the message was changed, taken back or queued instead.
#[tokio::test]
async fn a_message_an_engine_was_handed_can_no_longer_be_taken_back() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(Some("codex")).await;
    let turn = stage
        .runtime
        .start_turn(chat.id, message("[quiet]"))
        .await
        .unwrap();
    let item = stage
        .runtime
        .queue_input(chat.id, queued("Use tabs", InputDelivery::Steer))
        .await
        .unwrap()
        .item
        .unwrap()
        .id;
    let heard = |what: &str| {
        stage
            .port
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|line| line == what)
    };
    for _ in 0..1000 {
        if heard("heard Use tabs") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(heard("heard Use tabs"));
    // Handed over, and the engine has not said it took it.
    assert!(
        !stage
            .items(chat.id)
            .await
            .iter()
            .any(|item| matches!(item.data, ItemData::QueueConsumed { .. }))
    );
    let words = haarness_protocol::EditSteeredInputRequest {
        text: "Use spaces".into(),
        attachments: None,
    };
    let refusals = [
        stage
            .runtime
            .edit_steered_input(chat.id, item, words)
            .await
            .unwrap_err(),
        stage
            .runtime
            .remove_steered_input(chat.id, item)
            .await
            .unwrap_err(),
        stage
            .runtime
            .defer_steered_input(chat.id, item, None)
            .await
            .unwrap_err(),
    ];
    for refusal in refusals {
        assert!(
            matches!(&refusal, CoreError::Conflict(reason) if reason == haarness_core::STEER_HANDED_OVER),
            "{refusal:?}"
        );
    }
    assert!(
        stage
            .runtime
            .input_queue(chat.id)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    stage
        .runtime
        .queue_input(chat.id, queued("and wrap at 80", InputDelivery::Steer))
        .await
        .unwrap();
    assert_eq!(stage.ended(turn.id).await, TurnStatus::Completed);
    let items = stage.items(chat.id).await;
    assert_eq!(replies(&items), ["Noted: Use tabs, and wrap at 80"]);
    let read = items
        .iter()
        .filter(|item| matches!(item.data, ItemData::QueueConsumed { .. }))
        .count();
    assert_eq!(read, 2);
}

#[tokio::test]
async fn an_engine_is_stopped_with_its_turn() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(Some("codex")).await;
    let turn = stage
        .runtime
        .start_turn(chat.id, message("[wait]"))
        .await
        .unwrap();
    while stage.port.sent().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    stage.runtime.interrupt(turn.id).await.unwrap();
    assert_eq!(stage.ended(turn.id).await, TurnStatus::Interrupted);
}

#[tokio::test]
async fn an_engine_shortens_its_own_conversation_if_it_can() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(Some("codex")).await;
    stage.say(chat.id, "Hello").await;
    let item = stage.runtime.compact(chat.id, shorten()).await.unwrap();
    assert!(matches!(item.data, ItemData::Compaction { .. }));
    assert_eq!(stage.port.log(), ["compact session-1"]);
    // The chat's own history stays as it was, and the session goes on.
    stage.say(chat.id, "Go on").await;
    assert_eq!(stage.port.last().text, "Go on");

    let chat = stage.chat(Some("antigravity")).await;
    stage.say(chat.id, "Hello").await;
    let error = stage.runtime.compact(chat.id, shorten()).await.unwrap_err();
    assert!(matches!(error, CoreError::Invalid(_)), "{error:?}");
    assert!(error.to_string().contains("Antigravity"), "{error}");
}

// -------------------------------------------------------------------- undo

#[tokio::test]
async fn undo_takes_a_turn_out_of_the_engine_before_it_touches_files() {
    let stage = stage(ApprovalMode::Yolo);
    let made = stage.folder.join("made.txt");
    let chat = stage.chat(Some("codex")).await;
    stage.say(chat.id, "Hello").await;
    stage.say(chat.id, "Add it [edit]").await;
    assert!(made.exists());

    // An engine that refuses keeps the files too.
    *stage.port.stubborn.lock().unwrap() = Some("it is busy".into());
    let error = stage.runtime.revert(chat.id, None).await.unwrap_err();
    assert!(matches!(error, CoreError::Conflict(_)), "{error:?}");
    assert!(error.to_string().contains("it is busy"), "{error}");
    assert!(made.exists());
    assert!(
        stage
            .runtime
            .get_thread(chat.id)
            .await
            .unwrap()
            .revert
            .is_none()
    );

    *stage.port.stubborn.lock().unwrap() = None;
    stage.runtime.revert(chat.id, None).await.unwrap();
    assert!(!made.exists());
    assert_eq!(stage.port.log(), ["rollback turn-2 x1"]);

    // The same session goes on, without the undone turn.
    stage.say(chat.id, "Something else").await;
    let sent = stage.port.last();
    assert_eq!(sent.text, "Something else");
    assert_eq!(sent.setup.resume.unwrap().session_id, "session-1");
}

#[tokio::test]
async fn undo_starts_a_new_session_where_the_engine_cannot_forget() {
    let stage = stage(ApprovalMode::Yolo);
    let made = stage.folder.join("made.txt");
    let chat = stage.chat(Some("antigravity")).await;
    stage.say(chat.id, "Remember the harbour").await;
    stage.say(chat.id, "Add the lighthouse [edit]").await;
    assert!(made.exists());

    stage.runtime.revert(chat.id, None).await.unwrap();
    assert!(!made.exists());
    assert_eq!(stage.port.log(), ["release"]);
    assert_eq!(
        stage.store.get_external_session(chat.id).await.unwrap(),
        None
    );

    stage.say(chat.id, "Go on").await;
    let sent = stage.port.last();
    assert_eq!(sent.setup.resume, None);
    assert!(sent.text.contains("Remember the harbour"), "{}", sent.text);
    assert!(!sent.text.contains("lighthouse"), "{}", sent.text);
    assert!(sent.text.ends_with("Go on"), "{}", sent.text);
}

#[tokio::test]
async fn undo_waits_for_other_work_in_the_same_folder() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(Some("codex")).await;
    stage.say(chat.id, "Add it [edit]").await;
    let other = stage.chat(Some("claude-code")).await;
    let turn = stage
        .runtime
        .start_turn(other.id, message("[wait]"))
        .await
        .unwrap();
    let error = stage.runtime.revert(chat.id, None).await.unwrap_err();
    assert!(matches!(error, CoreError::Conflict(_)), "{error:?}");
    assert!(stage.folder.join("made.txt").exists());
    stage.runtime.interrupt(turn.id).await.unwrap();
    stage.ended(turn.id).await;
    stage.runtime.revert(chat.id, None).await.unwrap();
    assert!(!stage.folder.join("made.txt").exists());
}

// -------------------------------------------------------- forks and handoff

#[tokio::test]
async fn a_fork_copies_the_session_or_is_told_of_the_chat() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(Some("codex")).await;
    stage.say(chat.id, "One").await;
    stage.say(chat.id, "Two").await;
    let fork = stage
        .runtime
        .fork_thread(chat.id, None, None)
        .await
        .unwrap();
    stage.say(fork.id, "Three").await;
    let sent = stage.port.last();
    let resume = sent.setup.resume.unwrap();
    assert!(resume.fork);
    assert_eq!(resume.session_id, "session-1");
    assert_eq!(sent.text, "Three");
    // The copy is a session of its own from then on.
    stage.say(fork.id, "Four").await;
    assert!(!stage.port.last().setup.resume.unwrap().fork);

    let chat = stage.chat(Some("antigravity")).await;
    stage.say(chat.id, "One").await;
    let fork = stage
        .runtime
        .fork_thread(chat.id, None, None)
        .await
        .unwrap();
    stage.say(fork.id, "Two").await;
    let sent = stage.port.last();
    assert_eq!(sent.setup.resume, None);
    assert!(sent.text.contains("The person: One"), "{}", sent.text);
}

#[tokio::test]
async fn a_chat_changes_engines_only_when_it_is_handed_over() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(Some("claude-code")).await;
    stage.say(chat.id, "Remember the harbour").await;

    let to = |provider: &str, model: Option<&str>| {
        let body = json!({"provider": provider, "model": model});
        serde_json::from_value::<UpdateThreadRequest>(body).unwrap()
    };
    let error = stage
        .runtime
        .update_thread(chat.id, to("codex", None))
        .await
        .unwrap_err();
    assert!(matches!(error, CoreError::Conflict(_)), "{error:?}");
    assert!(error.to_string().contains("/handoff"), "{error}");
    let error = stage
        .runtime
        .update_thread(chat.id, to("echo", Some("echo-1")))
        .await
        .unwrap_err();
    assert!(matches!(error, CoreError::Conflict(_)), "{error:?}");
    // Another model of the same engine is no handoff.
    let model = serde_json::from_value(json!({"model": "opus"})).unwrap();
    let changed = stage.runtime.update_thread(chat.id, model).await.unwrap();
    assert_eq!(changed.model, "opus");

    let mut request = handoff(external("codex"), HandoffMode::InPlace);
    request.instructions = Some("Mind the tests.".into());
    let handed = stage
        .runtime
        .handoff_thread(chat.id, request)
        .await
        .unwrap();
    assert_eq!(handed.id, chat.id);
    assert_eq!(handed.engine.as_deref(), Some(&external("codex")));
    let items = stage.items(chat.id).await;
    let Some(ItemData::Handoff {
        from_name,
        to_name,
        summary,
        thread_read_available,
        ..
    }) = items.last().map(|item| &item.data)
    else {
        panic!("no divider: {items:#?}");
    };
    assert_eq!(
        (from_name.as_str(), to_name.as_str()),
        ("Claude Code", "Codex")
    );
    assert!(summary.contains("harbour"), "{summary}");
    assert!(*thread_read_available);
    assert_eq!(
        stage.store.get_external_session(chat.id).await.unwrap(),
        None
    );

    stage.say(chat.id, "Go on").await;
    let sent = stage.port.last();
    assert_eq!(sent.setup.instance_id, "codex");
    assert_eq!(sent.setup.resume, None);
    for part in [
        "harbour",
        "Claude Code",
        "pengby_thread_read",
        "Mind the tests.",
    ] {
        assert!(sent.text.contains(part), "{part}: {}", sent.text);
    }

    // The other account of the same engine sees the same sessions.
    let same: UpdateThreadRequest =
        serde_json::from_value(json!({"provider": "codex-work"})).unwrap();
    let changed = stage.runtime.update_thread(chat.id, same).await.unwrap();
    assert_eq!(
        changed.engine.as_deref().and_then(EngineRef::instance_id),
        Some("codex-work")
    );
    stage.say(chat.id, "And now?").await;
    let sent = stage.port.last();
    assert_eq!(sent.setup.instance_id, "codex-work");
    assert!(sent.setup.resume.is_some());
}

#[tokio::test]
async fn a_chat_goes_back_to_pengby_with_its_history() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(Some("codex")).await;
    stage.say(chat.id, "Add the lighthouse [edit]").await;
    let fork = stage
        .runtime
        .handoff_thread(chat.id, handoff(EngineRef::Native, HandoffMode::Fork))
        .await
        .unwrap();
    assert_ne!(fork.id, chat.id);
    assert_eq!(fork.engine, None);
    // The chat it came from is as it was.
    let source = stage.runtime.get_thread(chat.id).await.unwrap();
    assert_eq!(source.engine.as_deref(), Some(&external("codex")));

    assert_eq!(
        stage.say(fork.id, "What is new?").await,
        TurnStatus::Completed
    );
    let requests = stage.native.requests.lock().unwrap();
    let told = format!("{:?}", requests.last().unwrap().messages);
    assert!(told.contains("Add the lighthouse"), "{told}");
    assert!(told.contains("made.txt"), "{told}");
    // No call of another agent stands there as one of its own.
    assert!(
        !requests
            .last()
            .unwrap()
            .messages
            .iter()
            .any(|message| matches!(
                message,
                ProviderMessage::ToolCall { .. } | ProviderMessage::ToolResult { .. }
            )),
        "{told}"
    );
}

// -------------------------------------------------------------- delegation

#[tokio::test]
async fn work_goes_to_the_engine_the_person_named() {
    for (text, engine) in [
        ("@claude check the parser", "claude-code"),
        ("Have Claude Code check the parser", "claude-code"),
        ("ask codex to check the parser", "codex"),
        ("Use antigravity on the parser", "antigravity"),
    ] {
        let stage = stage(ApprovalMode::Yolo);
        let chat = stage.chat(None).await;
        stage.plan(vec![hand(engine, "Check the parser. [edit]")]);
        assert_eq!(stage.say(chat.id, text).await, TurnStatus::Completed);
        assert!(
            stage
                .offered()
                .iter()
                .any(|name| name == "delegate_harness")
        );
        let results = stage.results(chat.id).await;
        let (output, is_error, metadata) = &results[0];
        assert!(!is_error, "{text}: {output}");
        assert!(output.contains("All done."), "{output}");
        assert_eq!(metadata["engineId"], engine);
        assert_eq!(metadata["steps"], 1);
        assert_eq!(metadata["state"], "completed");
        assert!(metadata["externalSessionId"].is_string(), "{metadata}");

        let work = stage.runtime.get_thread(child(metadata)).await.unwrap();
        assert!(work.is_subagent);
        assert_eq!(work.parent_id, Some(chat.id));
        assert_eq!(work.engine.as_deref(), Some(&external(engine)));
        let sent = stage.port.last();
        assert_eq!(sent.setup.thread_id, work.id);
        assert!(
            sent.text.ends_with("Check the parser. [edit]"),
            "{}",
            sent.text
        );
        // The engine is told of the task alone.
        assert!(!sent.text.contains(text), "{}", sent.text);
    }
}

#[tokio::test]
async fn work_nobody_asked_an_engine_for_stays_with_pengby() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(None).await;
    for text in [
        "Check the parser",
        "Do not use codex, check the parser yourself",
        "Fix this:\n```\nask codex to check\n```",
    ] {
        stage.plan(vec![hand("codex", "Check the parser.")]);
        assert_eq!(stage.say(chat.id, text).await, TurnStatus::Completed);
        let results = stage.results(chat.id).await;
        let (output, is_error, _) = results.last().unwrap();
        assert!(is_error, "{text}: {output}");
        assert!(output.contains("yourself"), "{output}");
    }
    // What the person named in an earlier turn does not count for this one.
    stage.say(chat.id, "@codex hello").await;
    stage.plan(vec![hand("codex", "Check the parser.")]);
    stage.say(chat.id, "Check the parser").await;
    assert!(stage.results(chat.id).await.last().unwrap().1);
    assert!(stage.port.sent().is_empty());

    // An engine the person lets Pengby call on needs no name.
    stage.plan(vec![hand("opencode", "Check the parser.")]);
    stage.say(chat.id, "Check the parser").await;
    let (output, is_error, metadata) = stage.results(chat.id).await.pop().unwrap();
    assert!(!is_error, "{output}");
    assert_eq!(metadata["engineId"], "opencode");
    // One that is off gets nothing, named or not.
    stage.plan(vec![hand("kilo", "Check the parser.")]);
    stage.say(chat.id, "@kilo check the parser").await;
    assert!(stage.results(chat.id).await.last().unwrap().1);
    assert_eq!(stage.port.sent().len(), 1);
}

#[tokio::test]
async fn two_agents_work_at_the_same_time() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(None).await;
    // Neither ends before the other has begun.
    stage.plan(vec![
        hand("claude-code", "Write it. [both]"),
        hand("codex", "Review it. [both]"),
    ]);
    stage
        .say(chat.id, "have @claude-code write it and @codex review it")
        .await;
    let results = stage.results(chat.id).await;
    assert_eq!(results.len(), 2);
    assert!(
        results.iter().all(|(_, is_error, _)| !is_error),
        "{results:#?}"
    );
}

#[tokio::test]
async fn handing_work_out_asks_first_and_the_engines_questions_come_through() {
    let stage = stage(ApprovalMode::Review);
    let chat = stage.chat(None).await;
    stage.plan(vec![(
        "delegate_harness",
        json!({"engine": "codex", "prompt": "Ship it. [ask]", "description": "Ship the site"}),
    )]);
    let turn = stage
        .runtime
        .start_turn(chat.id, message("@codex ship it"))
        .await
        .unwrap();
    let ask = stage.asks(1).await.remove(0);
    assert_eq!(ask.permission, "delegate_harness");
    assert_eq!(ask.thread_id, chat.id);
    assert_eq!(ask.patterns, ["codex"]);
    for (key, expected) in [
        ("engineName", "Codex"),
        ("sandbox", "Its own sandbox."),
        ("prompt", "Ship it. [ask]"),
    ] {
        assert!(
            ask.detail.to_string().contains(expected),
            "{key}: {}",
            ask.detail
        );
    }
    assert!(stage.port.sent().is_empty());
    stage.reply(&ask, PermissionReplyDecision::Once, None).await;

    let ask = stage.asks(1).await.remove(0);
    assert_eq!(ask.engine_name.as_deref(), Some("Codex"));
    assert_eq!(ask.subagent_title.as_deref(), Some("Ship the site"));
    assert_eq!(ask.root_thread_id, Some(chat.id));
    assert_ne!(ask.thread_id, chat.id);
    stage
        .reply(&ask, PermissionReplyDecision::Reject, Some("no"))
        .await;
    stage.ended(turn.id).await;
    assert_eq!(stage.port.log(), ["Choice { id: \"no\", message: None }"]);
    assert!(!stage.results(chat.id).await[0].1);
}

#[tokio::test]
async fn work_goes_on_in_its_session_and_can_become_a_chat() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(None).await;
    stage.plan(vec![hand("codex", "Check the parser.")]);
    stage.say(chat.id, "@codex check the parser").await;
    let work = child(&stage.results(chat.id).await[0].2);

    let again = |engine: &str, session: String| {
        let call = json!({"engine": engine, "prompt": "And the lexer.", "session_id": session});
        vec![("delegate_harness", call)]
    };
    stage.plan(again("codex", work.to_string()));
    stage.say(chat.id, "@codex the lexer too").await;
    let results = stage.results(chat.id).await;
    assert_eq!(child(&results[1].2), work);
    assert_eq!(
        stage.port.last().setup.resume.unwrap().session_id,
        "session-1"
    );
    // Nobody else's work: not another engine's, not another chat's.
    stage.plan(again("claude-code", work.to_string()));
    stage.say(chat.id, "@claude the lexer too").await;
    assert!(stage.results(chat.id).await[2].1);
    let stranger = stage.chat(None).await;
    stage.plan(again("codex", work.to_string()));
    stage.say(stranger.id, "@codex the lexer too").await;
    assert!(stage.results(stranger.id).await[0].1);
    assert_eq!(stage.port.sent().len(), 2);

    let request = PromoteThreadRequest {
        title: Some("The parser".into()),
    };
    let promoted = stage.runtime.promote_thread(work, request).await.unwrap();
    assert!(!promoted.is_subagent);
    assert_eq!(promoted.title, "The parser");
    assert_eq!(promoted.engine.as_deref(), Some(&external("codex")));
    stage.say(work, "Now the docs").await;
    let sent = stage.port.last();
    assert_eq!(sent.text, "Now the docs");
    assert_eq!(sent.setup.resume.unwrap().session_id, "session-1");
    // Once is enough.
    assert!(
        stage
            .runtime
            .promote_thread(work, PromoteThreadRequest::default())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_plan_only_agent_hands_nothing_out() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(None).await;
    let mut request = message("@codex check the parser");
    request.agent = Some("plan".into());
    let turn = stage.runtime.start_turn(chat.id, request).await.unwrap();
    stage.ended(turn.id).await;
    assert!(
        !stage
            .offered()
            .iter()
            .any(|name| name == "delegate_harness")
    );

    // Nor does any chat, once no engine takes work.
    let chat = stage.chat(None).await;
    for engine in stage.port.engines.lock().unwrap().iter_mut() {
        engine.enabled = false;
    }
    stage.say(chat.id, "@codex check the parser").await;
    assert!(
        !stage
            .offered()
            .iter()
            .any(|name| name == "delegate_harness")
    );
}
