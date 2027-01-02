//! Claude Code over its two-way JSON stream (`claude -p` with stream-json in
//! and out).
//!
//! One process serves a session's turns one after the other. Claude Code
//! runs a message sent during a turn either inside that turn or, when the
//! turn had nothing left to do, as another right after it; a turn here ends
//! when both the result and every such message are through.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use haarness_protocol::{
    ApprovalMode, EngineAuthInfo, EngineAuthStatus, EngineModelOption, EngineProtocol,
    EngineQuotaWindow, FileDiff, FileDiffStatus, PermissionOptionInfo, PermissionOptionKind,
    ThreadCapabilities, UsageBillingKind,
};
use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::{process::ChildStdout, sync::oneshot};

use super::{
    ApprovalDecision, ApprovalOutcome, ApprovalRequest, CurrentTurn, HOST_TOOL_LIMIT,
    HarnessDriver, HarnessHost, HarnessSession, OpenAsks, Probed, Question, QuestionOption,
    QuestionReply, QuestionRequest, SessionOptions, TurnEvents, TurnInput, UsageSum,
    override_reason, permission_option, stop_turn,
};
use crate::{
    choice::{Miss, Offer, effort_named, is_default, no_model},
    diff,
    error::{HarnessError, HarnessResult},
    instance::EngineInstance,
    normalize::{
        ErrorKind, HOST_MCP_NAME, HarnessEvent, HarnessUsage, PlanStep, PlanStepStatus, StopReason,
        canonical_tool, content_text, host_tool, input_locations, tool_title, unix_time,
    },
    policy,
    supervisor::{Messages, ProcessObserver, Supervised},
};

/// How long it may take to start and answer the first request. Hooks and MCP
/// servers of the person's own settings load in this time.
const START_LIMIT: Duration = Duration::from_secs(60);
const CONTROL_LIMIT: Duration = Duration::from_secs(10);
/// For a question the session can do without.
const ASIDE_LIMIT: Duration = Duration::from_secs(2);

const STREAM_ARGS: &[&str] = &[
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--include-partial-messages",
    "--forward-subagent-text",
    "--replay-user-messages",
    // Both are needed: the first alone refuses whatever would have asked.
    "--permission-prompts",
    "host",
    "--permission-prompt-tool",
    "stdio",
    // Without it thinking arrives as empty text.
    "--thinking-display",
    "summarized",
];

pub struct ClaudeStreamDriver;

#[async_trait]
impl HarnessDriver for ClaudeStreamDriver {
    fn protocol(&self) -> EngineProtocol {
        EngineProtocol::ClaudeStream
    }

    async fn open(
        &self,
        instance: &EngineInstance,
        program: &Path,
        options: SessionOptions,
        host: Arc<dyn HarnessHost>,
    ) -> HarnessResult<Arc<dyn HarnessSession>> {
        let mode = instance.mode(
            options.mode.as_deref().or(instance.config.mode.as_deref()),
            options.plan,
            options.approval_mode,
        )?;
        let mut args: Vec<String> = STREAM_ARGS.iter().map(|arg| (*arg).to_owned()).collect();
        let mut with = |flag: &str, value: &str| args.extend([flag.to_owned(), value.to_owned()]);
        if let Some(resume) = &options.resume {
            with("--resume", &resume.session_id);
        }
        let given = Given {
            model: options.model.clone(),
            effort: options.effort.as_deref().map(effort_named),
        };
        for (flag, value) in [
            ("--model", given.model.as_deref()),
            ("--effort", given.effort.as_deref()),
            (
                "--permission-mode",
                mode.as_ref().map(|mode| mode.id.as_str()),
            ),
            ("--append-system-prompt", options.instructions.as_deref()),
        ] {
            if let Some(value) = value {
                with(flag, value);
            }
        }
        // In a file only this account can read: arguments are visible to
        // every process on the machine.
        let mcp_file = match options
            .host_mcp
            .as_ref()
            .filter(|_| instance.config.offers_host_tools())
        {
            Some(server) => {
                let file = write_mcp_config(&server.url, &server.token).map_err(|error| {
                    HarnessError::Start {
                        engine: instance.name.clone(),
                        detail: error.to_string(),
                    }
                })?;
                with("--mcp-config", &file.path().to_string_lossy());
                Some(file)
            }
            None => None,
        };
        if options.resume.as_ref().is_some_and(|resume| resume.fork) {
            args.push("--fork-session".into());
        }
        let launch = instance.launch(program.to_path_buf(), &options.cwd, args)?;
        let observer: Arc<dyn ProcessObserver> = host.clone();
        let (process, messages) = Supervised::spawn(&launch, observer)?;
        let session = Arc::new(Session {
            engine: instance.name.clone(),
            process,
            host,
            turn: CurrentTurn::default(),
            asks: OpenAsks::default(),
            controls: Mutex::default(),
            next_control: AtomicU64::new(1),
            capabilities: instance.capabilities(),
            state: Mutex::new(State {
                // A fork gets an id of its own with its first message.
                session_id: options
                    .resume
                    .as_ref()
                    .filter(|resume| !resume.fork)
                    .map(|resume| resume.session_id.clone()),
                // What a resumed session had cost before is not told.
                cost_before: options.resume.is_none().then_some(0.0),
                approval: options.approval_mode,
                model: given.model.clone(),
                given,
                mode: mode.map(|mode| mode.id),
                ..State::default()
            }),
            options,
            instance: instance.clone(),
            _mcp_file: mcp_file,
        });
        session.clone().listen(messages);
        let ready = session
            .control(json!({"subtype": "initialize"}), START_LIMIT)
            .await;
        let settled = match ready {
            Ok(ready) => {
                session.initialized(&ready);
                session.settle(&session.options).await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = settled {
            session.process.terminate().await;
            return Err(error);
        }
        Ok(session)
    }
}

fn write_mcp_config(url: &str, token: &str) -> std::io::Result<tempfile::NamedTempFile> {
    use std::io::Write as _;
    let mut file = tempfile::Builder::new()
        .prefix("pengby-mcp-")
        .suffix(".json")
        .tempfile()?;
    let config = json!({"mcpServers": {HOST_MCP_NAME: {
        "type": "http",
        "url": url,
        "headers": {"Authorization": format!("Bearer {token}")},
        "timeout": u64::try_from(HOST_TOOL_LIMIT.as_millis()).unwrap_or(u64::MAX),
    }}});
    file.write_all(config.to_string().as_bytes())?;
    file.flush()?;
    Ok(file)
}

struct Session {
    engine: String,
    process: Arc<Supervised>,
    host: Arc<dyn HarnessHost>,
    turn: CurrentTurn,
    asks: OpenAsks,
    /// Control requests of ours that wait for an answer.
    controls: Mutex<HashMap<String, oneshot::Sender<HarnessResult<Value>>>>,
    next_control: AtomicU64,
    capabilities: ThreadCapabilities,
    state: Mutex<State>,
    options: SessionOptions,
    instance: EngineInstance,
    /// Removed with the session.
    _mcp_file: Option<tempfile::NamedTempFile>,
}

/// The model and effort Claude Code was told to run with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Given {
    model: Option<String>,
    effort: Option<String>,
}

#[derive(Default)]
struct State {
    session_id: Option<String>,
    models: Vec<EngineModelOption>,
    /// The model as Claude Code names it in its reports.
    model: Option<String>,
    given: Given,
    /// The effort it says it runs at.
    effort: Option<String>,
    mode: Option<String>,
    approval: ApprovalMode,
    billing: UsageBillingKind,
    /// The account is one of a Claude plan.
    plan: bool,
    /// The session's cost up to now; none while it is not known.
    cost_before: Option<f64>,
    usage: UsageSum,
    /// The id the turn's own message was sent with.
    prompt: String,
    /// Messages sent during the turn that are not through yet.
    steers: Vec<Steer>,
    /// Replies whose text came as a stream, so it is not taken again.
    streamed: HashSet<String>,
    /// Subagents by the engine's task id: the call that started each, and
    /// what it works on.
    tasks: HashMap<String, (String, String)>,
}

struct Steer {
    /// The id sent to Claude Code, which wants a UUID.
    uuid: String,
    message_id: String,
    acknowledged: bool,
    /// Claude Code reports how the message fares. One too old to do so only
    /// repeats the message when it takes it in.
    tracked: bool,
}

impl Session {
    fn listen(self: Arc<Self>, mut messages: Messages<ChildStdout>) {
        // Not kept alive by its own reader: dropping the session stops the
        // process, which ends the output.
        let session = Arc::downgrade(&self);
        let process = Arc::downgrade(&self.process);
        tokio::spawn(async move {
            while let Some(message) = messages.next().await {
                let Some(session) = session.upgrade() else {
                    return;
                };
                session.message(&message);
            }
            if let Some(process) = process.upgrade() {
                process.terminate().await;
            }
            if let Some(session) = session.upgrade() {
                session.asks.withdraw_all();
                for (_, waiting) in session.controls.lock().drain() {
                    let _ = waiting.send(Err(session.process.exited_error()));
                }
                session.turn.engine_gone(&session.process);
            }
        });
    }

    async fn control(&self, request: Value, limit: Duration) -> HarnessResult<Value> {
        let id = format!(
            "pengby-{}",
            self.next_control.fetch_add(1, Ordering::Relaxed)
        );
        let (answer, receiver) = oneshot::channel();
        self.controls.lock().insert(id.clone(), answer);
        let sent = self
            .process
            .send(&json!({"type": "control_request", "request_id": id, "request": request}));
        let answer = match sent {
            Ok(()) => tokio::time::timeout(limit, receiver).await,
            Err(error) => {
                self.controls.lock().remove(&id);
                return Err(error);
            }
        };
        self.controls.lock().remove(&id);
        match answer {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err(self.process.exited_error()),
            Err(_) => Err(HarnessError::Timeout {
                engine: self.engine.clone(),
                waiting_for: "a control request",
            }),
        }
    }

    fn initialized(&self, ready: &Value) {
        let account = &ready["account"];
        let mut state = self.state.lock();
        state.models = models(&ready["models"]);
        state.plan = account["subscriptionType"].as_str().is_some()
            && account["apiProvider"]
                .as_str()
                .is_none_or(|provider| provider == "firstParty");
        state.billing = UsageBillingKind::Unknown;
    }

    /// Has Claude Code run with what `options` ask for, which it knows by
    /// its own list only once it runs. It passes over an effort it does not
    /// take without a word, so it is asked what it made of it.
    async fn settle(&self, options: &SessionOptions) -> HarnessResult<()> {
        let (models, given) = {
            let state = self.state.lock();
            (state.models.clone(), state.given.clone())
        };
        let offer = Offer {
            engine: &self.engine,
            models: &models,
            default_model: models.first().map(|model| model.id.as_str()),
            levels_guessed: false,
            takes_unlisted: true,
        };
        let fit = options.fit(offer, true)?;
        // A model it does not list may be one all the same.
        let unlisted = fit.model.is_some() && fit.model_name.is_none() && !models.is_empty();
        // Its own choice has a name too, for a session that ran another.
        let own = options
            .model
            .as_ref()
            .filter(|model| is_default(model) && given.model.is_some());
        if let Some(model) = fit.model.as_ref().or(own)
            && (unlisted || given.model.as_ref() != Some(model))
        {
            let set = json!({"subtype": "set_model", "model": model});
            match self.control(set, CONTROL_LIMIT).await {
                Err(HarnessError::Refused { .. }) => {
                    return Err(no_model(offer, model, &Miss::Unknown));
                }
                answer => answer?,
            };
            self.state.lock().model = Some(model.clone());
        }
        if fit.effort != given.effort {
            let set = json!({
                "subtype": "apply_flag_settings",
                "settings": {"effortLevel": fit.effort},
            });
            match self.control(set, CONTROL_LIMIT).await {
                // One too old to be told so has the effort it started with.
                Err(HarnessError::Refused { .. }) if fit.effort.is_none() => {}
                answer => drop(answer?),
            }
        }
        let now = self
            .control(json!({"subtype": "get_settings"}), ASIDE_LIMIT)
            .await
            .unwrap_or_default();
        // One too old to tell is taken at its word.
        let runs = match &now["applied"] {
            Value::Object(applied) => applied
                .get("effort")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            _ => fit.effort.clone(),
        };
        if let Some(effort) = &fit.effort
            && !fit.effort_yields
            && runs.as_ref() != Some(effort)
        {
            return Err(HarnessError::Settings(format!(
                "{} did not take the reasoning effort \"{effort}\"{}. Name another one, or leave \
                 it out.",
                self.engine,
                runs.map(|runs| format!(" and would run at \"{runs}\""))
                    .unwrap_or_default()
            )));
        }
        let mut state = self.state.lock();
        state.given = Given {
            model: fit.model,
            effort: fit.effort,
        };
        state.effort = runs;
        Ok(())
    }

    fn user_message(uuid: &str, input: &TurnInput) -> Value {
        let content = if input.images.is_empty() {
            json!(input.text)
        } else {
            let images = input.images.iter().map(|image| {
                json!({"type": "image", "source": {
                    "type": "base64",
                    "media_type": image.media_type,
                    "data": image.data,
                }})
            });
            let text = json!({"type": "text", "text": input.text});
            Value::Array(images.chain([text]).collect())
        };
        json!({
            "type": "user",
            "uuid": uuid,
            "message": {"role": "user", "content": content},
            "parent_tool_use_id": null,
            "session_id": "",
        })
    }

    fn begin(&self, input: &TurnInput) -> HarnessResult<TurnEvents> {
        let known = self.state.lock().session_id.clone();
        let (turn, events) = self.turn.begin(&self.engine, known)?;
        let uuid = uuid::Uuid::new_v4().to_string();
        {
            let mut state = self.state.lock();
            state.prompt.clone_from(&uuid);
            state.steers.clear();
            state.streamed.clear();
            state.tasks.clear();
            state.usage.reset();
        }
        if let Err(error) = self.process.send(&Self::user_message(&uuid, input)) {
            turn.finish(StopReason::Failed, None);
            return Err(error);
        }
        Ok(events)
    }

    /// One message, in the order Claude Code wrote them.
    fn message(self: &Arc<Self>, message: &Value) {
        match message["type"].as_str().unwrap_or_default() {
            "control_response" => self.control_answered(&message["response"]),
            "control_request" => self.asked(message),
            "control_cancel_request" => {
                if let Some(id) = message["request_id"].as_str() {
                    self.asks.withdraw(id);
                }
            }
            "system" => self.system(message),
            "stream_event" => self.streamed(message),
            "assistant" => self.assistant(message),
            "user" => self.user(message),
            "command_lifecycle" => self.steer_progress(message),
            "rate_limit_event" => self.rate_limit(&message["rate_limit_info"]),
            "result" => self.result(message),
            _ => {}
        }
    }

    fn control_answered(&self, response: &Value) {
        // With replay on, our own answers come back too; they have no one
        // waiting for them.
        let waiting = response["request_id"]
            .as_str()
            .and_then(|id| self.controls.lock().remove(id));
        if let Some(waiting) = waiting {
            let answer = if response["subtype"] == "error" {
                Err(HarnessError::Refused {
                    code: 0,
                    message: response["error"]
                        .as_str()
                        .unwrap_or("The request failed")
                        .to_owned(),
                })
            } else {
                Ok(response["response"].clone())
            };
            let _ = waiting.send(answer);
        }
    }

    fn system(&self, message: &Value) {
        match message["subtype"].as_str().unwrap_or_default() {
            "init" => {
                let mut state = self.state.lock();
                if let Some(model) = message["model"].as_str() {
                    state.model = Some(model.to_owned());
                }
                state.billing = match message["apiKeySource"].as_str() {
                    Some("none") if state.plan => UsageBillingKind::Subscription,
                    Some("none") | None => UsageBillingKind::Unknown,
                    Some(_) => UsageBillingKind::ApiMetered,
                };
                let Some(id) = message["session_id"].as_str() else {
                    return;
                };
                state.session_id = Some(id.to_owned());
                let models = state.models.clone();
                let model = state.given.model.clone().or_else(|| state.model.clone());
                let effort = state.effort.clone();
                drop(state);
                self.turn.emit(HarnessEvent::SessionReady {
                    external_session_id: id.to_owned(),
                    models,
                    modes: modes(),
                    model,
                    effort,
                });
            }
            // Commands that run on are tasks as well; only agents are
            // subagents.
            "task_started" if message["subagent_type"].is_string() => {
                let text = |key: &str| message[key].as_str().unwrap_or_default().to_owned();
                let id = message["tool_use_id"]
                    .as_str()
                    .map_or_else(|| text("task_id"), Into::into);
                self.state
                    .lock()
                    .tasks
                    .insert(text("task_id"), (id.clone(), text("description")));
                self.turn.emit(HarnessEvent::SubagentStart {
                    id,
                    title: text("description"),
                    description: text("prompt"),
                });
            }
            "task_progress" => {
                if let (Some(id), Some(text)) =
                    (self.task_call(message), message["description"].as_str())
                {
                    self.turn.emit(HarnessEvent::SubagentUpdate {
                        id,
                        text: text.to_owned(),
                    });
                }
            }
            "task_notification" => {
                if let Some(id) = self.task_call(message) {
                    self.turn.emit(HarnessEvent::SubagentEnd {
                        id,
                        summary: message["summary"].as_str().unwrap_or_default().to_owned(),
                        failed: message["status"] != "completed",
                    });
                }
            }
            "api_retry" => {
                let error = message["error"].as_str().unwrap_or_default();
                self.turn.emit(HarnessEvent::Error {
                    message: format!(
                        "{} could not reach the model and is trying again.",
                        self.engine
                    ),
                    kind: match message["error_status"].as_u64() {
                        Some(429) => ErrorKind::RateLimit,
                        _ if error == "rate_limit" => ErrorKind::RateLimit,
                        _ => ErrorKind::Service,
                    },
                    retryable: true,
                });
            }
            _ => {}
        }
    }

    fn task_call(&self, message: &Value) -> Option<String> {
        let state = self.state.lock();
        let (call, _) = state.tasks.get(message["task_id"].as_str()?)?;
        Some(call.clone())
    }

    fn streamed(&self, message: &Value) {
        let event = &message["event"];
        if message["parent_tool_use_id"].is_string() {
            return;
        }
        match event["type"].as_str().unwrap_or_default() {
            "message_start" => {
                if let Some(id) = event["message"]["id"].as_str() {
                    self.state.lock().streamed.insert(id.to_owned());
                }
            }
            "content_block_start" if event["content_block"]["type"] == "text" => {
                if let Some(turn) = self.turn.get() {
                    turn.start_message();
                }
            }
            "content_block_delta" => {
                let delta = &event["delta"];
                if let Some(text) = delta["text"].as_str() {
                    self.turn.emit(HarnessEvent::TextDelta(text.to_owned()));
                } else if let Some(text) = delta["thinking"].as_str() {
                    self.turn
                        .emit(HarnessEvent::ReasoningDelta(text.to_owned()));
                }
            }
            _ => {}
        }
    }

    fn assistant(&self, message: &Value) {
        let reply = &message["message"];
        let parent = message["parent_tool_use_id"].as_str();
        let streamed = reply["id"]
            .as_str()
            .is_some_and(|id| self.state.lock().streamed.contains(id));
        // Its error text comes again with the result, which ends the turn.
        let failed = message["error"].is_string();
        for block in reply["content"].as_array().into_iter().flatten() {
            match (block["type"].as_str().unwrap_or_default(), parent) {
                ("text", Some(id)) => self.turn.emit(HarnessEvent::SubagentUpdate {
                    id: id.to_owned(),
                    text: block["text"].as_str().unwrap_or_default().to_owned(),
                }),
                ("text", None) if !streamed && !failed => {
                    if let Some(text) = block["text"].as_str() {
                        self.turn.emit(HarnessEvent::TextDelta(text.to_owned()));
                    }
                }
                ("tool_use", _) => self.tool_started(block, parent),
                _ => {}
            }
        }
    }

    fn tool_started(&self, block: &Value, parent: Option<&str>) {
        let raw = block["name"].as_str().unwrap_or_default();
        let input = &block["input"];
        if raw == "TodoWrite" {
            if let Some(plan) = plan_steps(&input["todos"]) {
                self.turn.emit(HarnessEvent::PlanUpdate(plan));
            }
        }
        self.turn.emit(HarnessEvent::ToolStart {
            call_id: block["id"].as_str().unwrap_or_default().to_owned(),
            canonical_tool: canonical_tool(raw),
            raw_tool: raw.to_owned(),
            title: diff::shown_path(&self.options.cwd, &tool_title(raw, input)),
            input: input.clone(),
            locations: input_locations(input),
            parent_call_id: parent.map(ToOwned::to_owned),
        });
    }

    fn user(&self, message: &Value) {
        if message["isReplay"] == true {
            if let Some(uuid) = message["uuid"].as_str() {
                self.steer_taken_in(uuid);
            }
            return;
        }
        let details = &message["tool_use_result"];
        for block in message["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if block["type"] != "tool_result" {
                continue;
            }
            let Some(call_id) = block["tool_use_id"].as_str() else {
                continue;
            };
            let Some((tool, title)) = self.turn.get().and_then(|turn| turn.open_call(call_id))
            else {
                continue;
            };
            let output = content_text(&block["content"]);
            let error = (block["is_error"] == true).then(|| {
                let first = output.lines().find(|line| !line.trim().is_empty());
                first.unwrap_or("The tool failed").to_owned()
            });
            let diffs = if error.is_none() {
                file_change(&self.options.cwd, details)
                    .into_iter()
                    .collect()
            } else {
                Vec::new()
            };
            self.turn.emit(HarnessEvent::ToolEnd {
                call_id: call_id.to_owned(),
                canonical_tool: tool,
                title,
                output,
                error,
                diffs,
                metadata: result_metadata(details),
            });
        }
    }

    fn steer_taken_in(&self, uuid: &str) {
        let mut state = self.state.lock();
        let Some(index) = state.steers.iter().position(|steer| steer.uuid == uuid) else {
            return;
        };
        let steer = &mut state.steers[index];
        let first = !std::mem::replace(&mut steer.acknowledged, true);
        let message_id = steer.message_id.clone();
        if !steer.tracked {
            state.steers.remove(index);
        }
        drop(state);
        if first {
            self.turn.emit(HarnessEvent::SteerAck { message_id });
        }
    }

    fn steer_progress(&self, message: &Value) {
        let Some(uuid) = message["command_uuid"].as_str() else {
            return;
        };
        if let Some(steer) = self
            .state
            .lock()
            .steers
            .iter_mut()
            .find(|steer| steer.uuid == uuid)
        {
            steer.tracked = true;
        }
        match message["state"].as_str() {
            Some("started") => self.steer_taken_in(uuid),
            Some("completed") => {
                self.steer_taken_in(uuid);
                self.state.lock().steers.retain(|steer| steer.uuid != uuid);
            }
            Some("cancelled") => self.state.lock().steers.retain(|steer| steer.uuid != uuid),
            _ => {}
        }
    }

    fn rate_limit(&self, info: &Value) {
        let status = info["status"].as_str().unwrap_or("allowed");
        if status == "allowed" {
            return;
        }
        let window = info["rateLimitType"].as_str().map(window_name);
        let limit = window.as_deref().unwrap_or("usage").to_lowercase();
        self.turn.emit(HarnessEvent::RateLimit {
            message: if status == "rejected" {
                format!("The {limit} limit of this {} plan is used up.", self.engine)
            } else {
                format!(
                    "The {limit} limit of this {} plan is nearly used up.",
                    self.engine
                )
            },
            reset_at: unix_time(&info["resetsAt"]),
            window,
        });
    }

    fn result(self: &Arc<Self>, message: &Value) {
        let Some(turn) = self.turn.get() else { return };
        let mut state = self.state.lock();
        let answered: Vec<_> = message["user_message_uuids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let ours = |state: &State, id: &str| {
            state.prompt == id || state.steers.iter().any(|steer| steer.uuid == id)
        };
        if !answered.is_empty() && !answered.iter().any(|id| ours(&state, id)) {
            // The end of something an earlier turn left behind.
            return;
        }
        state
            .steers
            .retain(|steer| !answered.contains(&steer.uuid.as_str()));
        let usage = turn_usage(message, &mut state);
        let usage = state.usage.add(&usage);
        // A message that came too late for this reply runs next, by itself.
        let waiting: Vec<_> = state
            .steers
            .iter()
            .map(|steer| steer.uuid.clone())
            .collect();
        drop(state);
        turn.emit(HarnessEvent::Usage(usage));
        let text = message["result"].as_str().map(ToOwned::to_owned);
        let failed = message["is_error"] == true
            || message["subtype"]
                .as_str()
                .is_some_and(|subtype| subtype != "success");
        if failed && !turn.is_stopping() {
            self.forget_waiting(waiting);
            if message["subtype"] == "error_max_turns" {
                turn.finish(StopReason::Limit, text);
                return;
            }
            let said = text
                .filter(|text| !text.trim().is_empty())
                .or_else(|| {
                    // Some of these are notes for its own developers.
                    message["errors"]
                        .as_array()?
                        .iter()
                        .filter_map(Value::as_str)
                        .find(|error| !error.starts_with('['))
                        .map(ToOwned::to_owned)
                })
                .unwrap_or_else(|| format!("{} could not finish this turn.", self.engine));
            let kind = match message["api_error_status"].as_u64() {
                Some(401 | 403) => ErrorKind::Auth,
                Some(429) => ErrorKind::RateLimit,
                Some(500..) => ErrorKind::Service,
                _ => ErrorKind::from_text(&said),
            };
            turn.fail(haarness_core::redact::text(&said), kind);
            return;
        }
        if !waiting.is_empty() && !turn.is_stopping() {
            return;
        }
        turn.finish(
            match message["stop_reason"].as_str() {
                Some("max_tokens") => StopReason::Limit,
                Some("refusal") => StopReason::Refused,
                _ => StopReason::Completed,
            },
            text,
        );
    }

    /// Takes back messages that would otherwise run after the turn is over.
    fn forget_waiting(self: &Arc<Self>, waiting: Vec<String>) {
        self.state.lock().steers.clear();
        if waiting.is_empty() {
            return;
        }
        let session = self.clone();
        tokio::spawn(async move { session.cancel_messages(waiting).await });
    }

    async fn cancel_messages(&self, uuids: Vec<String>) {
        for uuid in uuids {
            let cancel = json!({"subtype": "cancel_async_message", "message_uuid": uuid});
            let _ = self.control(cancel, CONTROL_LIMIT).await;
        }
    }

    /// Claude Code wants leave for a call, or has questions.
    fn asked(self: &Arc<Self>, message: &Value) {
        let Some(id) = message["request_id"].as_str().map(ToOwned::to_owned) else {
            return;
        };
        let request = message["request"].clone();
        if request["subtype"] != "can_use_tool" {
            let _ = self
                .process
                .send(&json!({"type": "control_response", "response": {
                    "subtype": "error",
                    "request_id": id,
                    "error": "Pengby does not support this request",
                }}));
            return;
        }
        let session = self.clone();
        tokio::spawn(async move {
            let answer = if request["tool_name"] == "AskUserQuestion" {
                session.question(&id, &request).await
            } else {
                session.permission(&id, &request).await
            };
            let stopping = || session.turn.get().is_some_and(|turn| turn.is_stopping());
            let answer = match answer {
                Some(answer) => answer,
                // Withdrawn because the turn is being stopped: Claude Code
                // still waits for this answer.
                None if stopping() => {
                    json!({"behavior": "deny", "message": "Stopped by the user", "interrupt": true})
                }
                // Withdrawn by Claude Code itself.
                None => return,
            };
            let _ = session
                .process
                .send(&json!({"type": "control_response", "response": {
                    "subtype": "success",
                    "request_id": id,
                    "response": answer,
                }}));
        });
    }

    async fn permission(&self, id: &str, request: &Value) -> Option<Value> {
        let raw = request["tool_name"].as_str().unwrap_or_default();
        let input = &request["input"];
        let text = |key: &str| {
            request[key]
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(ToOwned::to_owned)
        };
        let suggestions = &request["permission_suggestions"];
        let (approval, subagent_title) = {
            let state = self.state.lock();
            let task = request["agent_id"]
                .as_str()
                .and_then(|agent| state.tasks.get(agent));
            (state.approval, task.map(|(_, title)| title.clone()))
        };
        let reason = text("decision_reason").or_else(|| {
            // It names the path a call needs leave for, wherever that is, so
            // only one that lies elsewhere is said to.
            let path =
                text("blocked_path").filter(|path| policy::outside(&self.options.cwd, path))?;
            Some(format!(
                "It reaches {path}, outside the folders it may use."
            ))
        });
        let host_tool = host_tool(raw).is_some();
        let request = ApprovalRequest {
            id: id.to_owned(),
            call_id: text("tool_use_id"),
            engine_name: self.engine.clone(),
            canonical_tool: canonical_tool(raw),
            raw_tool: raw.to_owned(),
            title: text("title")
                .unwrap_or_else(|| diff::shown_path(&self.options.cwd, &tool_title(raw, input))),
            input: input.clone(),
            locations: input_locations(input),
            diffs: proposed_change(&self.options.cwd, raw, input),
            override_reason: override_reason(&self.engine, approval, reason.as_deref()),
            reason,
            options: permission_options(suggestions),
            subagent_title,
            host_tool,
        };
        let decision = self.asks.wait(id, self.host.approve(request)).await?;
        Some(permission_answer(&decision, input, suggestions))
    }

    async fn question(&self, id: &str, request: &Value) -> Option<Value> {
        let input = &request["input"];
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let questions: Vec<_> = input["questions"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|question| Question {
                // Answers are matched by the question's own words.
                id: text(&question["question"]),
                header: text(&question["header"]),
                text: text(&question["question"]),
                options: question["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|option| QuestionOption {
                        label: text(&option["label"]),
                        description: text(&option["description"]),
                    })
                    .collect(),
                multiple: question["multiSelect"] == true,
                free_text: true,
                secret: false,
            })
            .collect();
        let request = QuestionRequest {
            id: id.to_owned(),
            call_id: request["tool_use_id"].as_str().map(ToOwned::to_owned),
            engine_name: self.engine.clone(),
            message: None,
            questions,
        };
        Some(match self.asks.wait(id, self.host.ask(request)).await? {
            QuestionReply::Answered(answers) => {
                let answers: serde_json::Map<_, _> = answers
                    .into_iter()
                    .map(|(question, answer)| (question, json!(answer.join(", "))))
                    .collect();
                let mut input = input.clone();
                input["answers"] = Value::Object(answers);
                json!({"behavior": "allow", "updatedInput": input})
            }
            QuestionReply::Dismissed => json!({
                "behavior": "deny",
                "message": "The user dismissed the questions without answering.",
            }),
        })
    }
}

#[async_trait]
impl HarnessSession for Session {
    fn external_session_id(&self) -> Option<String> {
        self.state.lock().session_id.clone()
    }

    fn capabilities(&self) -> ThreadCapabilities {
        self.capabilities.clone()
    }

    fn pid(&self) -> u32 {
        self.process.pid()
    }

    fn is_usable(&self) -> bool {
        self.process.is_running()
    }

    async fn prompt(&self, input: TurnInput) -> HarnessResult<TurnEvents> {
        self.begin(&input)
    }

    async fn steer(&self, message_id: &str, input: TurnInput) -> HarnessResult<()> {
        let turn = self.turn.require(&self.engine)?;
        let uuid = uuid::Uuid::new_v4().to_string();
        // Noted before it is sent, so a result read in between waits for it.
        self.state.lock().steers.push(Steer {
            uuid: uuid.clone(),
            message_id: message_id.to_owned(),
            acknowledged: false,
            tracked: false,
        });
        let sent = if turn.has_ended() || turn.is_stopping() {
            Err(HarnessError::Idle {
                engine: self.engine.clone(),
            })
        } else {
            self.process.send(&Self::user_message(&uuid, &input))
        };
        if sent.is_err() {
            self.state.lock().steers.retain(|steer| steer.uuid != uuid);
        }
        sent
    }

    async fn interrupt(&self) -> HarnessResult<()> {
        let turn = self.turn.require(&self.engine)?;
        // Messages still waiting would run after the interrupted reply.
        let waiting: Vec<_> = self
            .state
            .lock()
            .steers
            .iter()
            .map(|steer| steer.uuid.clone())
            .collect();
        stop_turn(&turn, &self.asks, &self.process, async {
            self.cancel_messages(waiting).await;
            self.control(json!({"subtype": "interrupt"}), CONTROL_LIMIT)
                .await
                .map(drop)
        })
        .await;
        Ok(())
    }

    async fn compact(&self) -> HarnessResult<TurnEvents> {
        self.begin(&"/compact".into())
    }

    async fn rollback(&self, _first: &str, _turns: u32) -> HarnessResult<()> {
        Err(HarnessError::Unsupported {
            engine: self.engine.clone(),
            what: "its conversation cannot be rolled back",
        })
    }

    async fn adopt(&self, options: &SessionOptions) -> HarnessResult<bool> {
        let given = self.state.lock().given.clone();
        // Only a session opened anew goes back to Claude Code's own model.
        if (options.model.is_none() && given.model.is_some())
            || options.instructions != self.options.instructions
            || options.cwd != self.options.cwd
            || options.host_mcp != self.options.host_mcp
        {
            return Ok(false);
        }
        let config = &self.instance.config;
        let mode = self.instance.mode(
            options.mode.as_deref().or(config.mode.as_deref()),
            options.plan,
            options.approval_mode,
        )?;
        let current_mode = self.state.lock().mode.clone();
        if let Some(mode) = mode.filter(|mode| current_mode.as_ref() != Some(&mode.id)) {
            // Refused for full access when the session did not start with it.
            let set = json!({"subtype": "set_permission_mode", "mode": mode.id});
            if self.control(set, CONTROL_LIMIT).await.is_err() {
                return Ok(false);
            }
            self.state.lock().mode = Some(mode.id);
        }
        self.state.lock().approval = options.approval_mode;
        match self.settle(options).await {
            Err(HarnessError::Settings(wrong)) => Err(HarnessError::Settings(wrong)),
            // A new session may be told what this one cannot.
            settled => Ok(settled.is_ok()),
        }
    }

    async fn shutdown(&self) {
        self.asks.withdraw_all();
        self.process.shutdown().await;
    }
}

fn modes() -> Vec<haarness_protocol::EngineModeOption> {
    crate::catalog::by_id("claude-code")
        .into_iter()
        .flat_map(|entry| entry.default_modes)
        .map(crate::catalog::Mode::option)
        .collect()
}

fn models(listed: &Value) -> Vec<EngineModelOption> {
    let text = |value: &Value| value.as_str().map(ToOwned::to_owned);
    listed
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| {
            let id = text(&model["value"])?;
            Some(EngineModelOption {
                name: text(&model["displayName"]).unwrap_or_else(|| id.clone()),
                id,
                description: text(&model["description"]),
                reasoning_efforts: model["supportedEffortLevels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(text)
                    .collect(),
                ..EngineModelOption::default()
            })
        })
        .collect()
}

/// The answers to offer: once, no, and each lasting permission Claude Code
/// proposes, in words that say what it covers.
fn permission_options(suggestions: &Value) -> Vec<PermissionOptionInfo> {
    let mut options = vec![permission_option(
        "allow",
        "Allow once",
        PermissionOptionKind::AllowOnce,
    )];
    for (index, suggestion) in suggestions.as_array().into_iter().flatten().enumerate() {
        let rules: Vec<_> = suggestion["rules"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|rule| {
                let tool = rule["toolName"].as_str()?;
                Some(match rule["ruleContent"].as_str() {
                    Some(content) if !content.is_empty() => format!("{tool}({content})"),
                    _ => tool.to_owned(),
                })
            })
            .collect();
        let covers = match suggestion["type"].as_str() {
            Some("addRules") if !rules.is_empty() => rules.join(", "),
            Some("addDirectories") => suggestion["directories"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", "),
            Some("setMode") => match suggestion["mode"].as_str() {
                Some("acceptEdits") => "all edits in this project".to_owned(),
                _ => continue,
            },
            _ => continue,
        };
        if covers.is_empty() {
            continue;
        }
        let lasts = match suggestion["destination"].as_str() {
            Some("session") | None => "for this session",
            _ => "from now on",
        };
        options.push(permission_option(
            format!("suggestion-{index}"),
            format!("Allow {covers} {lasts}"),
            PermissionOptionKind::AllowAlways,
        ));
    }
    options.push(permission_option(
        "deny",
        "Deny",
        PermissionOptionKind::RejectOnce,
    ));
    options
}

fn permission_answer(decision: &ApprovalDecision, input: &Value, suggestions: &Value) -> Value {
    let allow = |updates: Vec<Value>| {
        let mut answer = json!({"behavior": "allow", "updatedInput": input});
        if !updates.is_empty() {
            answer["updatedPermissions"] = Value::Array(updates);
        }
        answer
    };
    let deny = |interrupt: bool| {
        let message = decision
            .message
            .as_deref()
            .filter(|message| !message.trim().is_empty())
            .unwrap_or("The user declined this");
        json!({"behavior": "deny", "message": message, "interrupt": interrupt})
    };
    let all = || suggestions.as_array().cloned().unwrap_or_default();
    match &decision.outcome {
        ApprovalOutcome::AllowOnce => allow(Vec::new()),
        ApprovalOutcome::AllowAlways => allow(all()),
        ApprovalOutcome::Reject => deny(false),
        ApprovalOutcome::Cancel => deny(true),
        ApprovalOutcome::Choice(id) if id == "allow" => allow(Vec::new()),
        ApprovalOutcome::Choice(id) => id
            .strip_prefix("suggestion-")
            .and_then(|index| index.parse::<usize>().ok())
            .and_then(|index| all().into_iter().nth(index))
            .map_or_else(|| deny(false), |update| allow(vec![update])),
    }
}

fn plan_steps(todos: &Value) -> Option<Vec<PlanStep>> {
    let todos = todos.as_array()?;
    Some(
        todos
            .iter()
            .filter_map(|todo| {
                Some(PlanStep {
                    content: todo["content"].as_str()?.to_owned(),
                    status: PlanStepStatus::from_wire(todo["status"].as_str().unwrap_or_default()),
                })
            })
            .collect(),
    )
}

/// The change an edit or write made, from its structured result.
fn file_change(cwd: &Path, result: &Value) -> Option<FileDiff> {
    let file = diff::shown_path(cwd, result["filePath"].as_str()?);
    let before = result["originalFile"].as_str();
    if let Some(content) = result["content"].as_str() {
        if result["type"] == "create" || before.is_some() {
            let before = before.filter(|_| result["type"] != "create");
            return Some(diff::from_texts(&file, before, Some(content)));
        }
    }
    if let Some(hunks) = diff::structured_hunks(&result["structuredPatch"]) {
        return Some(diff::from_hunks(&file, FileDiffStatus::Modified, &hunks));
    }
    let (old, new) = (result["oldString"].as_str()?, result["newString"].as_str()?);
    Some(diff::from_texts(&file, Some(old), Some(new)))
}

/// The change a call would make, for the person who is asked about it.
fn proposed_change(cwd: &Path, raw: &str, input: &Value) -> Vec<FileDiff> {
    let Some(path) = input["file_path"].as_str() else {
        return Vec::new();
    };
    let file = diff::shown_path(cwd, path);
    match canonical_tool(raw).as_str() {
        "edit" => input["old_string"]
            .as_str()
            .zip(input["new_string"].as_str())
            .map(|(old, new)| diff::from_texts(&file, Some(old), Some(new)))
            .into_iter()
            .collect(),
        "write" => {
            let before = std::fs::metadata(path)
                .ok()
                .filter(|file| file.is_file() && file.len() <= 1024 * 1024)
                .and_then(|_| std::fs::read_to_string(path).ok());
            input["content"]
                .as_str()
                .map(|content| diff::from_texts(&file, before.as_deref(), Some(content)))
                .into_iter()
                .collect()
        }
        _ => Vec::new(),
    }
}

/// What of a structured result is worth keeping beside its text.
fn result_metadata(result: &Value) -> Value {
    let mut kept = serde_json::Map::new();
    for key in [
        "interrupted",
        "exitCode",
        "agentId",
        "totalTokens",
        "totalToolUseCount",
    ] {
        if let Some(value) = result.get(key).filter(|value| !value.is_null()) {
            kept.insert(key.to_owned(), value.clone());
        }
    }
    if kept.is_empty() {
        Value::Null
    } else {
        Value::Object(kept)
    }
}

fn turn_usage(result: &Value, state: &mut State) -> HarnessUsage {
    let usage = &result["usage"];
    let count = |key: &str| usage[key].as_u64().unwrap_or_default();
    let (read, write) = (
        count("cache_read_input_tokens"),
        count("cache_creation_input_tokens"),
    );
    // The total is the session's; the turn cost what it grew by.
    let total = result["total_cost_usd"].as_f64();
    let cost_usd = total
        .zip(state.cost_before)
        .map(|(total, before)| (total - before).max(0.0));
    state.cost_before = total.or(state.cost_before);
    let context_window = result["modelUsage"].as_object().and_then(|models| {
        let own = state.model.as_ref().and_then(|model| models.get(model));
        own.or_else(|| models.values().next())?["contextWindow"].as_u64()
    });
    // The last request's prompt and reply are what the conversation holds.
    let last = usage["iterations"].as_array().and_then(|all| all.last());
    let context_tokens = last.map(|last| {
        [
            "input_tokens",
            "cache_read_input_tokens",
            "cache_creation_input_tokens",
            "output_tokens",
        ]
        .iter()
        .filter_map(|key| last[*key].as_u64())
        .sum()
    });
    HarnessUsage {
        input_tokens: count("input_tokens") + read + write,
        output_tokens: count("output_tokens"),
        cache_read_tokens: read,
        cache_write_tokens: write,
        cost_usd,
        billing_kind: state.billing,
        model: state.model.clone(),
        context_tokens,
        context_window,
    }
}

/// A limit's name as people know it, from the engine's word for it.
fn window_name(kind: &str) -> String {
    match kind {
        "five_hour" => "Five-hour".to_owned(),
        "seven_day" => "Weekly".to_owned(),
        "seven_day_opus" => "Weekly Opus".to_owned(),
        "seven_day_sonnet" => "Weekly Sonnet".to_owned(),
        "overage" => "Extra usage".to_owned(),
        other => {
            let mut words = other.replace('_', " ");
            if let Some(first) = words.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            words
        }
    }
}

/// Reads the account and the models without sending a message: none of the
/// person's MCP servers is started and no session is kept.
pub(crate) async fn probe(
    instance: &EngineInstance,
    program: &Path,
    cwd: &Path,
    observer: Arc<dyn ProcessObserver>,
) -> HarnessResult<Probed> {
    let args = STREAM_ARGS
        .iter()
        .chain(&["--no-session-persistence", "--strict-mcp-config"])
        .map(|arg| (*arg).to_owned());
    let launch = instance.launch(program.to_path_buf(), cwd, args)?;
    let (process, mut messages) = Supervised::spawn(&launch, observer)?;
    process.send(&json!({
        "type": "control_request",
        "request_id": "probe",
        "request": {"subtype": "initialize"},
    }))?;
    let ready = loop {
        let Some(message) = messages.next().await else {
            process.terminate().await;
            return Err(process.exited_error());
        };
        if message["type"] == "control_response" {
            break message["response"]["response"].clone();
        }
    };
    process.shutdown().await;
    let account = &ready["account"];
    let plan = account["subscriptionType"].as_str().map(ToOwned::to_owned);
    let key = account["apiKeySource"]
        .as_str()
        .is_some_and(|source| source != "none")
        || account["tokenSource"]
            .as_str()
            .is_some_and(|source| source != "none");
    let signed_in = plan.is_some() || key || account["email"].is_string();
    Ok(Probed {
        version: None,
        auth: EngineAuthInfo {
            status: if signed_in {
                EngineAuthStatus::Authenticated
            } else {
                EngineAuthStatus::SignedOut
            },
            billing_kind: Some(if plan.is_some() {
                UsageBillingKind::Subscription
            } else if key {
                UsageBillingKind::ApiMetered
            } else {
                UsageBillingKind::Unknown
            }),
            plan,
            ..EngineAuthInfo::default()
        },
        default_model: ready["models"][0]["value"].as_str().map(ToOwned::to_owned),
        models: models(&ready["models"]),
        levels_guessed: false,
        // A cloud provider names models in its own way.
        takes_unlisted: account["apiProvider"]
            .as_str()
            .is_some_and(|provider| provider != "firstParty"),
        modes: modes(),
        default_mode: ready["current_permission_mode"]
            .as_str()
            .map(ToOwned::to_owned),
        quotas: Vec::<EngineQuotaWindow>::new(),
        capabilities: Some(instance.capabilities()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_say_what_they_cover_and_turn_into_the_engines_own() {
        let suggestions = json!([
            {"type": "addRules", "behavior": "allow", "destination": "localSettings",
             "rules": [{"toolName": "Bash", "ruleContent": "make:*"}]},
            {"type": "setMode", "mode": "acceptEdits", "destination": "session"},
            {"type": "somethingNew"}
        ]);
        let labels: Vec<_> = permission_options(&suggestions)
            .into_iter()
            .map(|option| (option.id, option.label))
            .collect();
        assert_eq!(
            labels,
            [
                ("allow".to_owned(), "Allow once".to_owned()),
                (
                    "suggestion-0".to_owned(),
                    "Allow Bash(make:*) from now on".to_owned()
                ),
                (
                    "suggestion-1".to_owned(),
                    "Allow all edits in this project for this session".to_owned()
                ),
                ("deny".to_owned(), "Deny".to_owned()),
            ]
        );
        let input = json!({"command": "make"});
        let answer =
            |outcome: ApprovalOutcome| permission_answer(&outcome.into(), &input, &suggestions);
        assert_eq!(
            answer(ApprovalOutcome::AllowOnce),
            json!({"behavior": "allow", "updatedInput": input})
        );
        assert_eq!(
            answer(ApprovalOutcome::Choice("suggestion-1".into()))["updatedPermissions"],
            json!([suggestions[1]])
        );
        assert_eq!(answer(ApprovalOutcome::Reject)["behavior"], "deny");
        assert_eq!(answer(ApprovalOutcome::Cancel)["interrupt"], true);
        // An answer that was never offered allows nothing.
        for id in ["suggestion-9", "bypass", "deny"] {
            assert_eq!(
                answer(ApprovalOutcome::Choice(id.into()))["behavior"],
                "deny"
            );
        }
    }

    #[test]
    fn a_turn_costs_what_the_session_total_grew_by() {
        let mut state = State {
            cost_before: None,
            billing: UsageBillingKind::Subscription,
            ..State::default()
        };
        let result = |total: f64| {
            json!({
                "total_cost_usd": total,
                "usage": {"input_tokens": 3, "cache_read_input_tokens": 100,
                          "cache_creation_input_tokens": 20, "output_tokens": 7},
                "modelUsage": {"m": {"contextWindow": 200_000}}
            })
        };
        let first = turn_usage(&result(0.5), &mut state);
        assert_eq!(
            first.cost_usd, None,
            "a resumed session's past is not this turn's"
        );
        assert_eq!((first.input_tokens, first.output_tokens), (123, 7));
        assert_eq!(first.context_window, Some(200_000));
        assert_eq!(first.billing_kind, UsageBillingKind::Subscription);
        let second = turn_usage(&result(0.75), &mut state);
        assert_eq!(second.cost_usd, Some(0.25));
    }

    #[test]
    fn results_of_edits_and_writes_become_changes() {
        let cwd = Path::new("/work");
        let created = file_change(
            cwd,
            &json!({"type": "create", "filePath": "/work/a.txt", "content": "hi\n",
                    "structuredPatch": [], "originalFile": null}),
        )
        .unwrap();
        assert_eq!(
            (created.file.as_str(), created.status),
            ("a.txt", FileDiffStatus::Added)
        );
        assert_eq!(created.after.as_deref(), Some("hi\n"));
        let edited = file_change(
            cwd,
            &json!({"filePath": "/work/a.txt", "oldString": "hi", "newString": "ho",
                    "originalFile": "hi\n", "structuredPatch": [{"oldStart": 1, "oldLines": 1,
                    "newStart": 1, "newLines": 1, "lines": ["-hi", "+ho"]}]}),
        )
        .unwrap();
        assert_eq!((edited.additions, edited.deletions), (1, 1));
        assert!(file_change(cwd, &json!({"stdout": "x"})).is_none());
        assert!(file_change(cwd, &json!("Error: no such file")).is_none());
    }

    #[test]
    fn limits_have_names_people_know() {
        assert_eq!(window_name("seven_day"), "Weekly");
        assert_eq!(window_name("ninety_minute"), "Ninety minute");
        assert_eq!(window_name(""), "");
    }
}
