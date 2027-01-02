//! Pi over its JSON-line commands and events (`pi --mode rpc`).

use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use haarness_protocol::{
    EngineAuthInfo, EngineAuthStatus, EngineModelOption, EngineProtocol, FileDiff, FileDiffStatus,
    PermissionOptionKind, ThreadCapabilities, UsageBillingKind,
};
use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::{process::ChildStdout, sync::oneshot};

use super::{
    ApprovalOutcome, ApprovalRequest, CurrentTurn, HarnessDriver, HarnessHost, HarnessSession,
    OpenAsks, Probed, Question, QuestionOption, QuestionReply, QuestionRequest, SessionOptions,
    TurnEvents, TurnInput, UsageSum, permission_option, stop_turn,
};
use crate::{
    choice::{Offer, no_effort},
    diff,
    error::{HarnessError, HarnessResult},
    instance::EngineInstance,
    normalize::{
        ErrorKind, HarnessEvent, HarnessUsage, StopReason, canonical_tool, content_text,
        input_locations, tool_title,
    },
    supervisor::{Messages, ProcessObserver, Supervised},
};

const START_LIMIT: Duration = Duration::from_secs(60);
const CALL_LIMIT: Duration = Duration::from_secs(20);

pub struct PiRpcDriver;

#[async_trait]
impl HarnessDriver for PiRpcDriver {
    fn protocol(&self) -> EngineProtocol {
        EngineProtocol::PiRpc
    }

    async fn open(
        &self,
        instance: &EngineInstance,
        program: &Path,
        options: SessionOptions,
        host: Arc<dyn HarnessHost>,
    ) -> HarnessResult<Arc<dyn HarnessSession>> {
        let args = options
            .instructions
            .iter()
            .flat_map(|text| ["--append-system-prompt".to_owned(), text.clone()]);
        let launch = instance.launch(program.to_path_buf(), &options.cwd, args)?;
        let observer: Arc<dyn ProcessObserver> = host.clone();
        let (process, messages) = Supervised::spawn(&launch, observer)?;
        let session = Arc::new(Session {
            engine: instance.name.clone(),
            link: Link::new(process),
            host,
            turn: CurrentTurn::default(),
            asks: OpenAsks::default(),
            state: Mutex::default(),
            instance: instance.clone(),
            options,
        });
        listen(messages, &session);
        if let Err(error) = session.connect().await {
            session.link.process.terminate().await;
            return Err(error);
        }
        Ok(session)
    }
}

/// Commands to Pi and the answers that belong to them.
struct Link {
    process: Arc<Supervised>,
    waiting: Mutex<HashMap<String, oneshot::Sender<HarnessResult<Value>>>>,
    next_id: AtomicU64,
}

impl Link {
    fn new(process: Arc<Supervised>) -> Self {
        Self {
            process,
            waiting: Mutex::default(),
            next_id: AtomicU64::new(1),
        }
    }

    async fn call(&self, mut command: Value, limit: Duration) -> HarnessResult<Value> {
        let id = format!("pengby-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        command["id"] = json!(id);
        let (answer, receiver) = oneshot::channel();
        self.waiting.lock().insert(id.clone(), answer);
        let answer = match self.process.send(&command) {
            Ok(()) => tokio::time::timeout(limit, receiver).await,
            Err(error) => {
                self.waiting.lock().remove(&id);
                return Err(error);
            }
        };
        self.waiting.lock().remove(&id);
        match answer {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err(self.process.exited_error()),
            Err(_) => Err(HarnessError::Timeout {
                engine: self.process.engine().to_owned(),
                waiting_for: "a command",
            }),
        }
    }

    fn answered(&self, response: &Value) {
        let waiting = response["id"]
            .as_str()
            .and_then(|id| self.waiting.lock().remove(id));
        if let Some(waiting) = waiting {
            let _ = waiting.send(if response["success"] == true {
                Ok(response["data"].clone())
            } else {
                let error = response["error"].as_str().unwrap_or("The command failed");
                Err(HarnessError::Refused {
                    code: 0,
                    message: haarness_core::redact::text(error),
                })
            });
        }
    }

    fn closed(&self) {
        for (_, waiting) in self.waiting.lock().drain() {
            let _ = waiting.send(Err(self.process.exited_error()));
        }
    }
}

fn listen(mut messages: Messages<ChildStdout>, session: &Arc<Session>) {
    let process = Arc::downgrade(&session.link.process);
    let session = Arc::downgrade(session);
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
            session.link.closed();
            session.turn.engine_gone(&session.link.process);
        }
    });
}

struct Session {
    engine: String,
    link: Link,
    host: Arc<dyn HarnessHost>,
    turn: CurrentTurn,
    asks: OpenAsks,
    state: Mutex<State>,
    instance: EngineInstance,
    options: SessionOptions,
}

#[derive(Default)]
struct State {
    /// The file Pi keeps the session in, which is how it is opened again.
    session: Option<String>,
    models: Vec<EngineModelOption>,
    model: Option<String>,
    /// The effort it was told to run at, and the one it says it does.
    effort: Option<String>,
    runs_at: Option<String>,
    context_window: Option<u64>,
    usage: UsageSum,
    /// The error of the last reply, unless a later one worked.
    failed: Option<String>,
    limit_hit: bool,
    /// What running calls were given: their end does not say it again.
    calls: HashMap<String, Call>,
    /// Steered messages Pi has not taken in, by their text.
    steers: Vec<(String, String)>,
}

#[derive(Default)]
struct Call {
    input: Value,
    /// The file it names was there before.
    replaces: bool,
}

/// What a finished call changed: the hunks Pi reports, else what the call
/// was given.
fn changes(cwd: &Path, tool: &str, call: &Call, details: &Value) -> Vec<FileDiff> {
    let input = &call.input;
    let Some(path) = input_locations(input).into_iter().next() else {
        return Vec::new();
    };
    let file = diff::shown_path(cwd, &path);
    match (tool, input["content"].as_str(), details["patch"].as_str()) {
        ("write", Some(content), _) => {
            let mut change = diff::from_texts(&file, None, Some(content));
            if call.replaces {
                change.status = FileDiffStatus::Modified;
            }
            vec![change]
        }
        ("edit", _, Some(hunks)) if hunks.contains("@@") => {
            vec![diff::from_hunks(&file, FileDiffStatus::Modified, hunks)]
        }
        ("edit", ..) => input["edits"]
            .as_array()
            .map_or(std::slice::from_ref(input), Vec::as_slice)
            .iter()
            .filter_map(|edit| Some((edit["oldText"].as_str()?, edit["newText"].as_str()?)))
            .map(|(old, new)| diff::from_texts(&file, Some(old), Some(new)))
            .collect(),
        _ => Vec::new(),
    }
}

impl Session {
    async fn connect(&self) -> HarnessResult<()> {
        if let Some(resume) = &self.options.resume {
            if resume.fork_after_turn.is_some() {
                return Err(HarnessError::Unsupported {
                    engine: self.engine.clone(),
                    what: "its sessions cannot be forked from an earlier turn",
                });
            }
            let open = json!({"type": "switch_session", "sessionPath": resume.session_id});
            let opened = self.link.call(open, START_LIMIT).await?;
            if opened["cancelled"] == true {
                return Err(HarnessError::Refused {
                    code: 0,
                    message: format!("{} did not open the earlier session.", self.engine),
                });
            }
            if resume.fork {
                self.link
                    .call(json!({"type": "clone"}), START_LIMIT)
                    .await?;
            }
        }
        let models = self
            .link
            .call(json!({"type": "get_available_models"}), START_LIMIT)
            .await?;
        self.state.lock().models = model_options(&models);
        self.apply(&self.options).await
    }

    /// Sets the model and the effort `options` ask for, and reads what came
    /// of it: Pi takes any effort and runs at the nearest its model has.
    async fn apply(&self, options: &SessionOptions) -> HarnessResult<()> {
        let (models, current) = {
            let state = self.state.lock();
            (state.models.clone(), state.model.clone())
        };
        let offer = Offer {
            engine: &self.engine,
            models: &models,
            default_model: None,
            levels_guessed: false,
            takes_unlisted: false,
        };
        let fit = options.fit(offer, false)?;
        if let Some(model) = fit
            .model
            .as_ref()
            .filter(|model| current != Some((*model).clone()))
        {
            let Some((provider, id)) = model.split_once('/') else {
                return Err(HarnessError::Settings(format!(
                    "A model for {} is written as provider/model, not \"{model}\".",
                    self.engine
                )));
            };
            let set = json!({"type": "set_model", "provider": provider, "modelId": id});
            self.link.call(set, CALL_LIMIT).await?;
        }
        if let Some(effort) = &fit.effort {
            let set = json!({"type": "set_thinking_level", "level": effort});
            self.link.call(set, CALL_LIMIT).await?;
        }
        self.read_state().await?;
        let mut state = self.state.lock();
        if let (Some(effort), Some(runs)) = (&fit.effort, &state.runs_at)
            && effort != runs
            && !fit.effort_yields
        {
            return Err(no_effort(
                &self.engine,
                fit.model_name.as_deref().or(state.model.as_deref()),
                std::slice::from_ref(runs),
                effort,
            ));
        }
        state.effort = fit.effort;
        Ok(())
    }

    async fn read_state(&self) -> HarnessResult<()> {
        let now = self
            .link
            .call(json!({"type": "get_state"}), CALL_LIMIT)
            .await?;
        let mut state = self.state.lock();
        state.session = [&now["sessionFile"], &now["sessionId"]]
            .into_iter()
            .find_map(Value::as_str)
            .map(ToOwned::to_owned);
        state.context_window = now["model"]["contextWindow"].as_u64();
        if let Some(model) = model_id(&now["model"]) {
            state.model = Some(model);
        }
        state.runs_at = now["thinkingLevel"].as_str().map(ToOwned::to_owned);
        Ok(())
    }

    fn begin(&self) -> HarnessResult<TurnEvents> {
        let (session, models, model, effort) = {
            let state = self.state.lock();
            (
                state.session.clone(),
                state.models.clone(),
                state.model.clone(),
                state.runs_at.clone().or_else(|| state.effort.clone()),
            )
        };
        let (turn, events) = self.turn.begin(&self.engine, session.clone())?;
        {
            let mut state = self.state.lock();
            state.usage.reset();
            state.failed = None;
            state.limit_hit = false;
            state.steers.clear();
            state.calls.clear();
        }
        if let Some(session) = session {
            turn.emit(HarnessEvent::SessionReady {
                external_session_id: session,
                models,
                modes: Vec::new(),
                model,
                effort,
            });
        }
        Ok(events)
    }

    fn command(kind: &str, input: &TurnInput) -> Value {
        let mut command = json!({"type": kind, "message": input.text});
        if !input.images.is_empty() {
            let images = input.images.iter().map(
                |image| json!({"type": "image", "data": image.data, "mimeType": image.media_type}),
            );
            command["images"] = Value::Array(images.collect());
        }
        command
    }

    fn message(self: &Arc<Self>, message: &Value) {
        let call_id = || {
            message["toolCallId"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        };
        match message["type"].as_str().unwrap_or_default() {
            "response" => self.link.answered(message),
            "message_start" => self.message_started(&message["message"]),
            "message_update" => {
                let update = &message["assistantMessageEvent"];
                let delta = update["delta"].as_str().unwrap_or_default().to_owned();
                match update["type"].as_str() {
                    Some("text_start") => {
                        if let Some(turn) = self.turn.get() {
                            turn.start_message();
                        }
                    }
                    Some("text_delta") => self.turn.emit(HarnessEvent::TextDelta(delta)),
                    Some("thinking_delta") => self.turn.emit(HarnessEvent::ReasoningDelta(delta)),
                    _ => {}
                }
            }
            "message_end" => self.message_ended(&message["message"]),
            "tool_execution_start" => {
                let raw = message["toolName"].as_str().unwrap_or_default();
                let input = &message["args"];
                let call = Call {
                    replaces: input_locations(input)
                        .first()
                        .is_some_and(|path| self.options.cwd.join(path).exists()),
                    input: input.clone(),
                };
                self.state.lock().calls.insert(call_id(), call);
                self.turn.emit(HarnessEvent::ToolStart {
                    call_id: call_id(),
                    canonical_tool: canonical_tool(raw),
                    raw_tool: raw.to_owned(),
                    title: diff::shown_path(&self.options.cwd, &tool_title(raw, input)),
                    input: input.clone(),
                    locations: input_locations(input),
                    parent_call_id: None,
                });
            }
            "tool_execution_update" => self.turn.emit(HarnessEvent::ToolUpdate {
                call_id: call_id(),
                title: None,
                output: Some(content_text(&message["partialResult"]["content"])),
                metadata: Value::Null,
            }),
            "tool_execution_end" => self.call_ended(&call_id(), message),
            "auto_retry_start" => self.turn.emit(HarnessEvent::Error {
                message: format!(
                    "{} could not reach the model and is trying again.",
                    self.engine
                ),
                kind: ErrorKind::from_text(message["errorMessage"].as_str().unwrap_or_default()),
                retryable: true,
            }),
            "agent_settled" => self.settled(message["aborted"] == true),
            "extension_ui_request" => self.extension_asks(message),
            _ => {}
        }
    }

    fn message_started(&self, message: &Value) {
        if message["role"] != "user" {
            return;
        }
        let text = content_text(&message["content"]);
        let taken = {
            let mut state = self.state.lock();
            let index = state.steers.iter().position(|(_, steer)| *steer == text);
            index.map(|index| state.steers.remove(index).0)
        };
        if let Some(message_id) = taken {
            self.turn.emit(HarnessEvent::SteerAck { message_id });
        }
    }

    fn message_ended(&self, message: &Value) {
        if message["role"] != "assistant" {
            return;
        }
        let usage = &message["usage"];
        let count = |key: &str| usage[key].as_u64().unwrap_or_default();
        let (read, write) = (count("cacheRead"), count("cacheWrite"));
        let input = count("input") + read + write;
        let mut state = self.state.lock();
        state.limit_hit = message["stopReason"] == "length";
        state.failed = (message["stopReason"] == "error").then(|| {
            let error = message["errorMessage"].as_str();
            error.unwrap_or("The model's reply failed").to_owned()
        });
        let request = HarnessUsage {
            input_tokens: input,
            output_tokens: count("output"),
            cache_read_tokens: read,
            cache_write_tokens: write,
            cost_usd: usage["cost"]["total"].as_f64(),
            billing_kind: UsageBillingKind::Unknown,
            model: state.model.clone(),
            context_tokens: Some(input + count("output")),
            context_window: state.context_window,
        };
        let sum = state.usage.add(&request);
        drop(state);
        self.turn.emit(HarnessEvent::Usage(sum));
    }

    fn call_ended(&self, id: &str, message: &Value) {
        let Some((tool, title)) = self.turn.get().and_then(|turn| turn.open_call(id)) else {
            return;
        };
        let result = &message["result"];
        let output = content_text(&result["content"]);
        let failed = message["isError"] == true;
        let call = self.state.lock().calls.remove(id).unwrap_or_default();
        let diffs = if failed {
            Vec::new()
        } else {
            changes(&self.options.cwd, &tool, &call, &result["details"])
        };
        let first = output.lines().find(|line| !line.trim().is_empty());
        self.turn.emit(HarnessEvent::ToolEnd {
            call_id: id.to_owned(),
            canonical_tool: tool,
            title,
            error: failed.then(|| first.unwrap_or("The tool failed").to_owned()),
            output,
            diffs,
            metadata: match message["durationMs"].as_u64() {
                Some(duration) => json!({"durationMs": duration}),
                None => Value::Null,
            },
        });
    }

    /// Pi has nothing more to do: retries, compaction and queued messages
    /// are all through.
    fn settled(&self, aborted: bool) {
        let Some(turn) = self.turn.get() else { return };
        let (failed, limit) = {
            let mut state = self.state.lock();
            (state.failed.take(), state.limit_hit)
        };
        match failed {
            _ if aborted => turn.finish(StopReason::Cancelled, None),
            Some(error) => {
                turn.fail(
                    haarness_core::redact::text(&error),
                    ErrorKind::from_text(&error),
                );
            }
            None if limit => turn.finish(StopReason::Limit, None),
            None => turn.finish(StopReason::Completed, None),
        }
    }

    /// An extension wants something from the person. Requests that only show
    /// something get no answer.
    fn extension_asks(self: &Arc<Self>, request: &Value) {
        let method = request["method"].as_str().unwrap_or_default().to_owned();
        if !["select", "confirm", "input", "editor"].contains(&method.as_str()) {
            return;
        }
        let Some(id) = request["id"].as_str().map(ToOwned::to_owned) else {
            return;
        };
        let session = self.clone();
        let request = request.clone();
        tokio::spawn(async move {
            let answer = match method.as_str() {
                "confirm" => session.confirm(&id, &request).await,
                _ => session.question(&id, &method, &request).await,
            };
            let mut answer = answer.unwrap_or_else(|| json!({"cancelled": true}));
            answer["type"] = json!("extension_ui_response");
            answer["id"] = json!(id);
            let _ = session.link.process.send(&answer);
        });
    }

    async fn confirm(&self, id: &str, request: &Value) -> Option<Value> {
        let title = request["title"].as_str().unwrap_or("Confirm");
        let message = request["message"].as_str().map(ToOwned::to_owned);
        let ask = ApprovalRequest {
            id: id.to_owned(),
            call_id: None,
            engine_name: self.engine.clone(),
            canonical_tool: "confirm".into(),
            raw_tool: "confirm".into(),
            title: title.to_owned(),
            input: json!({"message": message}),
            locations: Vec::new(),
            diffs: Vec::new(),
            override_reason: Some(format!(
                "An extension of {} asks for this itself.",
                self.engine
            )),
            reason: message,
            options: vec![
                permission_option("yes", "Yes", PermissionOptionKind::AllowOnce),
                permission_option("no", "No", PermissionOptionKind::RejectOnce),
            ],
            subagent_title: None,
            host_tool: false,
        };
        let decision = self.asks.wait(id, self.host.approve(ask)).await?;
        let confirmed = match &decision.outcome {
            ApprovalOutcome::AllowOnce | ApprovalOutcome::AllowAlways => true,
            ApprovalOutcome::Choice(choice) => choice == "yes",
            ApprovalOutcome::Reject | ApprovalOutcome::Cancel => false,
        };
        Some(json!({"confirmed": confirmed}))
    }

    async fn question(&self, id: &str, method: &str, request: &Value) -> Option<Value> {
        let text = |key: &str| request[key].as_str().unwrap_or_default().to_owned();
        let options = request["options"].as_array().into_iter().flatten();
        let hint = if method == "editor" {
            text("prefill")
        } else {
            text("placeholder")
        };
        let ask = QuestionRequest {
            id: id.to_owned(),
            call_id: None,
            engine_name: self.engine.clone(),
            message: Some(hint).filter(|hint| !hint.is_empty()),
            questions: vec![Question {
                id: "answer".into(),
                header: self.engine.clone(),
                text: text("title"),
                options: options
                    .filter_map(Value::as_str)
                    .map(|label| QuestionOption {
                        label: label.to_owned(),
                        description: String::new(),
                    })
                    .collect(),
                multiple: false,
                // Only one of the options is an answer Pi knows.
                free_text: method != "select",
                secret: false,
            }],
        };
        match self.asks.wait(id, self.host.ask(ask)).await? {
            QuestionReply::Answered(answers) => answers
                .get("answer")
                .and_then(|answer| answer.first())
                .map(|answer| json!({"value": answer})),
            QuestionReply::Dismissed => None,
        }
    }
}

#[async_trait]
impl HarnessSession for Session {
    fn external_session_id(&self) -> Option<String> {
        self.state.lock().session.clone()
    }

    fn capabilities(&self) -> ThreadCapabilities {
        let mut can = self.instance.capabilities();
        // Pi has no MCP of its own.
        can.host_mcp_bridge = false;
        can
    }

    fn pid(&self) -> u32 {
        self.link.process.pid()
    }

    fn is_usable(&self) -> bool {
        self.link.process.is_running()
    }

    async fn prompt(&self, input: TurnInput) -> HarnessResult<TurnEvents> {
        let events = self.begin()?;
        let turn = self.turn.require(&self.engine)?;
        let accepted = self
            .link
            .call(Self::command("prompt", &input), START_LIMIT)
            .await;
        match accepted {
            // A command of an extension ran, and no reply follows.
            Ok(accepted) if accepted["disposition"] == "handled" => {
                turn.finish(StopReason::Completed, None);
                Ok(events)
            }
            Ok(_) => Ok(events),
            Err(error) => {
                turn.finish(StopReason::Failed, None);
                Err(error)
            }
        }
    }

    async fn steer(&self, message_id: &str, input: TurnInput) -> HarnessResult<()> {
        self.turn.require(&self.engine)?;
        let steer = (message_id.to_owned(), input.text.clone());
        self.state.lock().steers.push(steer);
        let sent = self
            .link
            .call(Self::command("steer", &input), CALL_LIMIT)
            .await;
        if sent.is_err() {
            self.state.lock().steers.retain(|(id, _)| id != message_id);
        }
        sent.map(drop)
    }

    async fn interrupt(&self) -> HarnessResult<()> {
        let turn = self.turn.require(&self.engine)?;
        stop_turn(&turn, &self.asks, &self.link.process, async {
            // Queued messages would run on after the stop.
            let clear = json!({"type": "clear_queue"});
            let _ = self.link.call(clear, CALL_LIMIT).await;
            self.link
                .call(json!({"type": "abort"}), CALL_LIMIT)
                .await
                .map(drop)
        })
        .await;
        Ok(())
    }

    async fn compact(&self) -> HarnessResult<TurnEvents> {
        let events = self.begin()?;
        let turn = self.turn.require(&self.engine)?;
        let compact = json!({"type": "compact"});
        // Its answer comes when the summary is written.
        match self.link.call(compact, Duration::from_secs(600)).await {
            Ok(_) => turn.finish(StopReason::Completed, None),
            Err(error) => {
                let message = error.to_string();
                let kind = ErrorKind::from_text(&message);
                turn.fail(message, kind);
            }
        }
        Ok(events)
    }

    async fn rollback(&self, _first: &str, _turns: u32) -> HarnessResult<()> {
        Err(HarnessError::Unsupported {
            engine: self.engine.clone(),
            what: "its conversation cannot be rolled back",
        })
    }

    async fn adopt(&self, options: &SessionOptions) -> HarnessResult<bool> {
        let current_effort = self.state.lock().effort.clone();
        if options.instructions != self.options.instructions
            || options.cwd != self.options.cwd
            || (options.effort.is_none() && current_effort.is_some())
        {
            return Ok(false);
        }
        self.apply(options).await?;
        Ok(true)
    }

    async fn shutdown(&self) {
        self.asks.withdraw_all();
        self.link.process.shutdown().await;
    }
}

fn model_id(model: &Value) -> Option<String> {
    Some(format!(
        "{}/{}",
        model["provider"].as_str()?,
        model["id"].as_str()?
    ))
}

fn model_options(listed: &Value) -> Vec<EngineModelOption> {
    let models = listed["models"].as_array().into_iter().flatten();
    models
        .filter_map(|model| {
            let id = model_id(model)?;
            Some(EngineModelOption {
                name: model["name"].as_str().unwrap_or(&id).to_owned(),
                id,
                context_window: model["contextWindow"].as_u64(),
                ..EngineModelOption::default()
            })
        })
        .collect()
}

/// Reads the models Pi has keys for. No session file is made.
pub(crate) async fn probe(
    instance: &EngineInstance,
    program: &Path,
    cwd: &Path,
    observer: Arc<dyn ProcessObserver>,
) -> HarnessResult<Probed> {
    let launch = instance.launch(program.to_path_buf(), cwd, ["--no-session".to_owned()])?;
    let (process, mut messages) = Supervised::spawn(&launch, observer)?;
    let link = Arc::new(Link::new(process));
    let answers = Arc::downgrade(&link);
    tokio::spawn(async move {
        while let Some(message) = messages.next().await {
            let Some(link) = answers.upgrade() else {
                return;
            };
            if message["type"] == "response" {
                link.answered(&message);
            }
        }
        if let Some(link) = answers.upgrade() {
            link.process.terminate().await;
            link.closed();
        }
    });
    let models = link
        .call(json!({"type": "get_available_models"}), START_LIMIT)
        .await?;
    let state = link.call(json!({"type": "get_state"}), CALL_LIMIT).await?;
    link.process.shutdown().await;
    let models = model_options(&models);
    Ok(Probed {
        auth: EngineAuthInfo {
            // It lists only models it has a key or a sign-in for.
            status: if models.is_empty() {
                EngineAuthStatus::SignedOut
            } else {
                EngineAuthStatus::Authenticated
            },
            ..EngineAuthInfo::default()
        },
        models,
        default_model: model_id(&state["model"]),
        capabilities: Some(instance.capabilities()),
        ..Probed::default()
    })
}
