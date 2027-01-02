//! Codex over its app server's JSON-RPC (`codex app-server --stdio`).

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use haarness_protocol::{
    ApprovalMode, EngineAuthInfo, EngineAuthStatus, EngineModelOption, EngineProtocol,
    EngineQuotaWindow, FileDiff, FileDiffStatus, PermissionOptionInfo, PermissionOptionKind,
    ThreadCapabilities, UsageBillingKind,
};
use parking_lot::Mutex;
use serde_json::{Map, Value, json};

use super::{
    ApprovalDecision, ApprovalOutcome, ApprovalRequest, CurrentTurn, HarnessDriver, HarnessHost,
    HarnessSession, OpenAsks, Probed, Question, QuestionOption, QuestionReply, QuestionRequest,
    SessionOptions, TurnEvents, TurnInput, UsageSum, elicitation, override_reason,
    permission_option, stop_turn,
};
use crate::{
    choice::Offer,
    diff,
    error::{HarnessError, HarnessResult},
    instance::EngineInstance,
    normalize::{
        ErrorKind, HOST_MCP_NAME, HarnessEvent, HarnessUsage, PlanStep, PlanStepStatus, StopReason,
        canonical_tool, content_text, host_tool, tool_title, unix_time,
    },
    rpc::{Incoming, Peer},
    supervisor::{ProcessObserver, Supervised},
    turn::Turn,
};

const START_LIMIT: Duration = Duration::from_secs(60);
const CALL_LIMIT: Duration = Duration::from_secs(20);
/// How long facts that are nice to have may hold up a session's start.
const EXTRA_LIMIT: Duration = Duration::from_secs(5);
/// How much of a running command's output an update shows, and how much is
/// kept for its end.
const OUTPUT_SHOWN: usize = 16 * 1024;
const OUTPUT_KEPT: usize = 1024 * 1024;

/// How long Codex waits for one of Pengby's own tools; its default is a minute.
const HOST_TOOL_SECONDS: u64 = 60 * 60;

pub struct CodexAppServerDriver;

/// What one of the catalog's modes means to Codex. The policy is never
/// `never`: with it, Codex also declines what MCP servers ask people.
struct Rules {
    approvals: Value,
    reviewer: &'static str,
    sandbox: &'static str,
}

fn rules(mode: &str) -> Option<Rules> {
    let (approvals, reviewer, sandbox) = match mode {
        "approval-required" => (json!("untrusted"), "user", "workspace-write"),
        "auto-accept-edits" => (json!("on-request"), "user", "workspace-write"),
        "auto" => (json!("on-request"), "auto_review", "workspace-write"),
        "plan" => (json!("on-request"), "user", "read-only"),
        "full-access" => (
            json!({"granular": {
                "mcp_elicitations": true,
                "request_permissions": false,
                "rules": false,
                "sandbox_approval": false,
                "skill_approval": false,
            }}),
            "user",
            "danger-full-access",
        ),
        _ => return None,
    };
    Some(Rules {
        approvals,
        reviewer,
        sandbox,
    })
}

async fn initialize(peer: &Peer, limit: Duration) -> HarnessResult<Value> {
    let hello = json!({
        "clientInfo": {
            "name": "pengby",
            "title": "Pengby",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "capabilities": {"experimentalApi": true},
    });
    let answer = peer.call_within(limit, "initialize", hello).await?;
    peer.notify("initialized", json!({}))?;
    Ok(answer)
}

#[async_trait]
impl HarnessDriver for CodexAppServerDriver {
    fn protocol(&self) -> EngineProtocol {
        EngineProtocol::CodexAppServer
    }

    async fn open(
        &self,
        instance: &EngineInstance,
        program: &Path,
        options: SessionOptions,
        host: Arc<dyn HarnessHost>,
    ) -> HarnessResult<Arc<dyn HarnessSession>> {
        let mode = instance
            .mode(
                options.mode.as_deref().or(instance.config.mode.as_deref()),
                options.plan,
                options.approval_mode,
            )?
            .map(|mode| mode.id)
            .unwrap_or_default();
        let rules = rules(&mode).ok_or_else(|| {
            HarnessError::Settings(format!("{} has no mode \"{mode}\".", instance.name))
        })?;
        let launch = instance.launch(program.to_path_buf(), &options.cwd, [])?;
        let observer: Arc<dyn ProcessObserver> = host.clone();
        let (process, messages) = Supervised::spawn(&launch, observer)?;
        let peer = Peer::new(process, false);
        let session = Arc::new(Session {
            engine: instance.name.clone(),
            peer: peer.clone(),
            host,
            turn: CurrentTurn::default(),
            asks: OpenAsks::default(),
            capabilities: instance.capabilities(),
            state: Mutex::new(State {
                approval: options.approval_mode,
                ..State::default()
            }),
            instance: instance.clone(),
            options,
            mode,
        });
        peer.listen(messages, &session);
        if let Err(error) = session.connect(&rules).await {
            peer.process.terminate().await;
            return Err(error);
        }
        Ok(session)
    }
}

struct Session {
    engine: String,
    peer: Arc<Peer>,
    host: Arc<dyn HarnessHost>,
    turn: CurrentTurn,
    asks: OpenAsks,
    capabilities: ThreadCapabilities,
    state: Mutex<State>,
    instance: EngineInstance,
    options: SessionOptions,
    mode: String,
}

#[derive(Default)]
struct State {
    thread: String,
    /// What every turn names.
    model: Option<String>,
    /// The model was asked for, and is not just the thread's.
    chosen: bool,
    effort: Option<String>,
    /// What the thread said it runs with when it was opened.
    own: (Option<String>, Option<String>),
    approval: ApprovalMode,
    models: Vec<EngineModelOption>,
    billing: UsageBillingKind,
    usage: UsageSum,
    /// The thread's total at the last count, to tell a repeat from news.
    counted: u64,
    /// What running commands have written.
    outputs: HashMap<String, String>,
    /// The commands of this turn that still run: each call, and the thread
    /// it runs in.
    commands: HashMap<String, String>,
    /// Messages and reasoning that came as a stream.
    streamed: HashSet<String>,
    /// The closing message, when Codex marks one.
    answer: Option<String>,
    /// Threads of subagents, and what each works on.
    agents: HashMap<String, String>,
    /// File changes that wait for approval, by call.
    changes: HashMap<String, Vec<FileDiff>>,
    /// The person was told the plan is running out.
    warned: bool,
}

impl Session {
    async fn connect(&self, rules: &Rules) -> HarnessResult<()> {
        initialize(&self.peer, START_LIMIT).await?;
        let ready = async {
            // Its own names are needed first: it takes any model and effort
            // without a word, and fails at the first message.
            let models = self
                .peer
                .call_within(EXTRA_LIMIT, "model/list", json!({}))
                .await;
            self.state.lock().models = models
                .map(|models| model_options(&models))
                .unwrap_or_default();
            self.settle(&self.options).await?;
            self.open_thread(rules).await
        };
        let (account, thread) = tokio::join!(
            self.peer
                .call_within(EXTRA_LIMIT, "account/read", json!({})),
            ready,
        );
        let account = account.unwrap_or_default();
        if account["account"].is_null() && account["requiresOpenaiAuth"] == true {
            return Err(HarnessError::SignIn {
                engine: self.engine.clone(),
                hint: "Run: codex login".into(),
            });
        }
        let thread = thread?;
        let mut state = self.state.lock();
        state.billing = billing(&account["account"]);
        let id = thread["thread"]["id"].as_str().unwrap_or_default();
        if id.is_empty() {
            return Err(HarnessError::Protocol {
                engine: self.engine.clone(),
                detail: "a thread without an id".into(),
            });
        }
        id.clone_into(&mut state.thread);
        let own = |key: &str| thread[key].as_str().map(ToOwned::to_owned);
        let model = own("model");
        state.model = state.model.take().or_else(|| model.clone());
        state.own = (model, own("reasoningEffort"));
        Ok(())
    }

    /// Settles what the next turns name of what `options` ask for.
    async fn settle(&self, options: &SessionOptions) -> HarnessResult<()> {
        let models = self.state.lock().models.clone();
        let mut offer = Offer {
            engine: &self.engine,
            models: &models,
            default_model: None,
            levels_guessed: false,
            takes_unlisted: false,
        };
        let fit = match options.fit(offer, false) {
            Err(error) => {
                let config = self
                    .peer
                    .call_within(EXTRA_LIMIT, "config/read", json!({}))
                    .await
                    .unwrap_or_default();
                offer.takes_unlisted = has_own_provider(&config)
                    || config["config"]["model"].as_str() == options.model.as_deref();
                if !offer.takes_unlisted {
                    return Err(error);
                }
                options.fit(offer, false)?
            }
            fit => fit?,
        };
        let mut state = self.state.lock();
        state.chosen = fit.model.is_some();
        if fit.model.is_some() {
            state.model = fit.model;
        }
        state.effort = fit.effort;
        Ok(())
    }

    async fn open_thread(&self, rules: &Rules) -> HarnessResult<Value> {
        let mut params = json!({
            "cwd": self.options.cwd,
            "approvalPolicy": rules.approvals,
            "approvalsReviewer": rules.reviewer,
            "sandbox": rules.sandbox,
        });
        if let Some(model) = &self.state.lock().model {
            params["model"] = json!(model);
        }
        if let Some(instructions) = &self.options.instructions {
            params["developerInstructions"] = json!(instructions);
        }
        let server = self.options.host_mcp.as_ref();
        if let Some(server) = server.filter(|_| self.instance.config.offers_host_tools()) {
            // Sent here, not on the command line or in the environment,
            // where other processes could read the token.
            params["config"] = json!({
                format!("mcp_servers.{HOST_MCP_NAME}.url"): server.url,
                format!("mcp_servers.{HOST_MCP_NAME}.http_headers"): {
                    "Authorization": format!("Bearer {}", server.token),
                },
                // A call may wait for the person to approve it.
                format!("mcp_servers.{HOST_MCP_NAME}.tool_timeout_sec"): HOST_TOOL_SECONDS,
            });
        }
        let method = match &self.options.resume {
            None => "thread/start",
            Some(resume) => {
                params["threadId"] = json!(resume.session_id);
                params["excludeTurns"] = json!(true);
                if resume.fork {
                    if let Some(turn) = &resume.fork_after_turn {
                        params["lastTurnId"] = json!(turn);
                    }
                    "thread/fork"
                } else {
                    "thread/resume"
                }
            }
        };
        self.peer.call_within(START_LIMIT, method, params).await
    }

    fn begin(&self) -> HarnessResult<(Arc<Turn>, TurnEvents)> {
        let (thread, models, model, effort) = {
            let state = self.state.lock();
            let model = state.model.clone();
            // Codex's own effort is known for its own model only.
            let own = || state.own.1.clone().filter(|_| model == state.own.0);
            let effort = state.effort.clone().or_else(own);
            (state.thread.clone(), state.models.clone(), model, effort)
        };
        let (turn, events) = self.turn.begin(&self.engine, Some(thread.clone()))?;
        {
            let mut state = self.state.lock();
            state.usage.reset();
            state.outputs.clear();
            state.commands.clear();
            state.streamed.clear();
            state.answer = None;
            state.agents.clear();
            state.changes.clear();
        }
        turn.emit(HarnessEvent::SessionReady {
            external_session_id: thread,
            models,
            modes: self
                .instance
                .entry
                .into_iter()
                .flat_map(|entry| entry.default_modes)
                .map(crate::catalog::Mode::option)
                .collect(),
            model,
            effort,
        });
        Ok((turn, events))
    }

    fn input(input: &TurnInput) -> Value {
        let images = input.images.iter().map(|image| {
            json!({
                "type": "image",
                "url": format!("data:{};base64,{}", image.media_type, image.data),
            })
        });
        let text = json!({"type": "text", "text": input.text});
        Value::Array(images.chain([text]).collect())
    }

    /// The subagent a notification comes from; none for the chat's thread.
    fn agent_of<'a>(&self, params: &'a Value) -> Option<&'a str> {
        let thread = params["threadId"].as_str()?;
        (self.state.lock().thread != thread).then_some(thread)
    }

    /// Notes a command that started or ended, for [`Self::end_commands`].
    fn note_command(&self, params: &Value, runs: bool) {
        let item = &params["item"];
        if item["type"] != "commandExecution" {
            return;
        }
        let (Some(call), Some(thread)) = (item["id"].as_str(), params["threadId"].as_str()) else {
            return;
        };
        let commands = &mut self.state.lock().commands;
        if runs {
            commands.insert(call.to_owned(), thread.to_owned());
        } else {
            commands.remove(call);
        }
    }

    /// Ends the commands a stopped turn left running. Codex starts each in a
    /// session of its own and goes on with it after the turn is interrupted,
    /// so a long test run would outlive the Stop that was meant for it. What
    /// an earlier turn left running, such as a dev server, stays.
    async fn end_commands(&self) {
        let commands = std::mem::take(&mut self.state.lock().commands);
        let threads: HashSet<&String> = commands.values().collect();
        for thread in threads {
            let mut cursor = Value::Null;
            loop {
                let page = json!({"threadId": thread, "cursor": cursor});
                let listed = self
                    .peer
                    .call_within(EXTRA_LIMIT, "thread/backgroundTerminals/list", page)
                    .await;
                // A Codex from before it kept commands has no such list.
                let Ok(listed) = listed else { break };
                for running in listed["data"].as_array().into_iter().flatten() {
                    let ours = running["itemId"]
                        .as_str()
                        .is_some_and(|call| commands.contains_key(call));
                    if !ours {
                        continue;
                    }
                    let end = json!({"threadId": thread, "processId": running["processId"]});
                    let ended = self
                        .peer
                        .call_within(EXTRA_LIMIT, "thread/backgroundTerminals/terminate", end)
                        .await;
                    if let Err(error) = ended {
                        tracing::warn!(%error, "a command of a stopped turn may still run");
                    }
                }
                cursor = listed["nextCursor"].clone();
                if !cursor.is_string() {
                    break;
                }
            }
        }
    }

    fn item_started(&self, item: &Value, agent: Option<&str>) {
        let id = item["id"].as_str().unwrap_or_default().to_owned();
        let Some(call) = Call::of(item, &self.options.cwd) else {
            match item["type"].as_str().unwrap_or_default() {
                "userMessage" => {
                    if let Some(message_id) = item["clientId"].as_str() {
                        self.turn.emit(HarnessEvent::SteerAck {
                            message_id: message_id.to_owned(),
                        });
                    }
                }
                "agentMessage" if agent.is_none() => {
                    if let Some(turn) = self.turn.get() {
                        turn.start_message();
                    }
                }
                "subAgentActivity" => self.agent_activity(item),
                _ => {}
            }
            return;
        };
        if !call.diffs.is_empty() {
            self.state.lock().changes.insert(id.clone(), call.diffs);
        }
        self.turn.emit(HarnessEvent::ToolStart {
            call_id: id,
            canonical_tool: canonical_tool(&call.raw_tool),
            raw_tool: call.raw_tool,
            title: call.title,
            input: call.input,
            locations: call.locations,
            parent_call_id: agent.map(ToOwned::to_owned),
        });
    }

    fn item_completed(&self, item: &Value, agent: Option<&str>) {
        let id = item["id"].as_str().unwrap_or_default();
        match item["type"].as_str().unwrap_or_default() {
            "agentMessage" => self.message_completed(id, item, agent),
            "reasoning" if agent.is_none() && !self.state.lock().streamed.contains(id) => {
                let parts = item["summary"].as_array().into_iter().flatten();
                let text: Vec<_> = parts.filter_map(Value::as_str).collect();
                self.turn
                    .emit(HarnessEvent::ReasoningDelta(text.join("\n\n")));
            }
            "subAgentActivity" => self.agent_activity(item),
            _ => {}
        }
        let Some(call) = Call::of(item, &self.options.cwd) else {
            return;
        };
        // An item can be reported only once it is complete.
        self.item_started(item, agent);
        if item["type"] == "collabAgentToolCall" && item["tool"] == "spawnAgent" {
            let task = item["prompt"].as_str().unwrap_or_default();
            for thread in item["receiverThreadIds"].as_array().into_iter().flatten() {
                if let Some(thread) = thread.as_str() {
                    self.agent_started(thread, task);
                }
            }
        }
        let written = self.state.lock().outputs.remove(id).unwrap_or_default();
        let output = call.output.unwrap_or(written);
        let error = call.error.or_else(|| match item["status"].as_str() {
            Some("failed") => Some(match item["exitCode"].as_i64() {
                Some(code) => format!("Exit code {code}"),
                None => "It failed".to_owned(),
            }),
            Some("declined") => Some("Not allowed".to_owned()),
            _ => None,
        });
        let mut metadata = Map::new();
        for key in ["exitCode", "durationMs"] {
            if !item[key].is_null() {
                metadata.insert(key.to_owned(), item[key].clone());
            }
        }
        self.state.lock().changes.remove(id);
        self.turn.emit(HarnessEvent::ToolEnd {
            call_id: id.to_owned(),
            canonical_tool: canonical_tool(&call.raw_tool),
            title: call.title,
            output,
            diffs: if error.is_none() {
                call.diffs
            } else {
                Vec::new()
            },
            error,
            metadata: if metadata.is_empty() {
                Value::Null
            } else {
                Value::Object(metadata)
            },
        });
    }

    fn message_completed(&self, id: &str, item: &Value, agent: Option<&str>) {
        let text = item["text"].as_str().unwrap_or_default();
        if let Some(agent) = agent {
            self.turn.emit(HarnessEvent::SubagentUpdate {
                id: agent.to_owned(),
                text: text.to_owned(),
            });
            return;
        }
        let streamed = {
            let mut state = self.state.lock();
            if item["phase"] == "final_answer" {
                state.answer = Some(text.to_owned());
            }
            state.streamed.contains(id)
        };
        if !streamed {
            self.turn.emit(HarnessEvent::TextDelta(text.to_owned()));
        }
    }

    fn agent_started(&self, thread: &str, task: &str) {
        let title = haarness_core::redact::clip(task.lines().next().unwrap_or_default(), 120);
        let title = if title.is_empty() {
            "Subagent".to_owned()
        } else {
            title
        };
        self.state
            .lock()
            .agents
            .insert(thread.to_owned(), title.clone());
        self.turn.emit(HarnessEvent::SubagentStart {
            id: thread.to_owned(),
            title,
            description: task.to_owned(),
        });
    }

    fn agent_activity(&self, item: &Value) {
        let Some(thread) = item["agentThreadId"].as_str() else {
            return;
        };
        match item["kind"].as_str() {
            Some("started") => {
                let known = self.state.lock().agents.contains_key(thread);
                if !known {
                    self.agent_started(thread, item["agentPath"].as_str().unwrap_or_default());
                }
            }
            Some(ended @ ("completed" | "interrupted")) => {
                self.turn.emit(HarnessEvent::SubagentEnd {
                    id: thread.to_owned(),
                    summary: String::new(),
                    failed: ended == "interrupted",
                });
            }
            _ => {}
        }
    }

    fn output(&self, params: &Value) {
        let (Some(id), Some(delta)) = (params["itemId"].as_str(), params["delta"].as_str()) else {
            return;
        };
        let shown = {
            let mut state = self.state.lock();
            let output = state.outputs.entry(id.to_owned()).or_default();
            output.push_str(delta);
            if output.len() > OUTPUT_KEPT {
                *output = tail(output, OUTPUT_KEPT / 2).to_owned();
            }
            tail(output, OUTPUT_SHOWN).to_owned()
        };
        self.turn.emit(HarnessEvent::ToolUpdate {
            call_id: id.to_owned(),
            title: None,
            output: Some(shown),
            metadata: Value::Null,
        });
    }

    fn tokens(&self, params: &Value) {
        let usage = &params["tokenUsage"];
        let mut state = self.state.lock();
        let total = usage["total"]["totalTokens"].as_u64().unwrap_or_default();
        if total == state.counted {
            return;
        }
        state.counted = total;
        let last = &usage["last"];
        let count = |key: &str| last[key].as_u64().unwrap_or_default();
        let request = HarnessUsage {
            input_tokens: count("inputTokens"),
            output_tokens: count("outputTokens"),
            cache_read_tokens: count("cachedInputTokens"),
            cache_write_tokens: count("cacheWriteInputTokens"),
            cost_usd: None,
            billing_kind: state.billing,
            model: state.model.clone(),
            context_tokens: last["totalTokens"].as_u64(),
            context_window: usage["modelContextWindow"].as_u64(),
        };
        let sum = state.usage.add(&request);
        drop(state);
        self.turn.emit(HarnessEvent::Usage(sum));
    }

    fn limits(&self, limits: &Value) {
        let reached = !limits["rateLimitReachedType"].is_null();
        let fullest = [&limits["primary"], &limits["secondary"]]
            .into_iter()
            .filter(|window| window["usedPercent"].is_number())
            .max_by(|a, b| {
                let used = |window: &Value| window["usedPercent"].as_f64().unwrap_or_default();
                used(a).total_cmp(&used(b))
            });
        let Some(window) = fullest else { return };
        let used = window["usedPercent"].as_f64().unwrap_or_default();
        if !reached && used < 90.0 {
            self.state.lock().warned = false;
            return;
        }
        if std::mem::replace(&mut self.state.lock().warned, true) && !reached {
            return;
        }
        let name = window["windowDurationMins"].as_u64().map(window_name);
        let limit = name.as_deref().unwrap_or("usage").to_lowercase();
        self.turn.emit(HarnessEvent::RateLimit {
            message: if reached {
                format!("The {limit} limit of this {} plan is used up.", self.engine)
            } else {
                format!(
                    "{used:.0}% of this {} plan's {limit} limit is used.",
                    self.engine
                )
            },
            reset_at: unix_time(&window["resetsAt"]),
            window: name,
        });
    }

    fn turn_completed(&self, completed: &Value) {
        let Some(turn) = self.turn.get() else { return };
        let id = completed["id"].as_str();
        if let (Some(id), Some(ours)) = (id, turn.turn_id())
            && ours != id
        {
            return;
        }
        if let Some(id) = id {
            turn.set_turn_id(id);
        }
        match completed["status"].as_str() {
            Some("failed") => {
                let (message, kind) = failure(&completed["error"]);
                turn.fail(message, kind);
            }
            Some("interrupted") => turn.finish(StopReason::Cancelled, None),
            _ => {
                let answer = self.state.lock().answer.take();
                turn.finish(StopReason::Completed, answer);
            }
        }
    }

    /// Waits for the host's `decision`, then answers `id` with what `answer`
    /// makes of it. A request withdrawn meanwhile gets the answer to a
    /// refusal, which Codex ignores when it withdrew it itself.
    fn approve(
        self: Arc<Self>,
        id: Value,
        request: ApprovalRequest,
        answer: impl Fn(&ApprovalDecision) -> Value + Send + 'static,
    ) {
        tokio::spawn(async move {
            let key = request.id.clone();
            let decision = self.asks.wait(&key, self.host.approve(request)).await;
            let decision = decision.unwrap_or_else(|| ApprovalOutcome::Cancel.into());
            self.peer.reply(&id, answer(&decision));
        });
    }

    /// The parts every request for approval has.
    fn approval_request(&self, id: &Value, params: &Value, raw_tool: &str) -> ApprovalRequest {
        let state = self.state.lock();
        let reason = params["reason"]
            .as_str()
            .map(str::trim)
            .filter(|reason| !reason.is_empty())
            .map(ToOwned::to_owned);
        ApprovalRequest {
            id: request_key(id),
            call_id: params["itemId"].as_str().map(ToOwned::to_owned),
            engine_name: self.engine.clone(),
            canonical_tool: canonical_tool(raw_tool),
            raw_tool: raw_tool.to_owned(),
            title: String::new(),
            input: Value::Null,
            locations: Vec::new(),
            diffs: Vec::new(),
            override_reason: override_reason(&self.engine, state.approval, reason.as_deref()),
            reason,
            options: Vec::new(),
            subagent_title: params["threadId"]
                .as_str()
                .and_then(|thread| state.agents.get(thread).cloned()),
            host_tool: host_tool(raw_tool).is_some(),
        }
    }

    fn command_approval(self: Arc<Self>, id: Value, params: &Value) {
        let mut request = self.approval_request(&id, params, "shell");
        let command = plain_command(params["command"].as_str().unwrap_or_default());
        request.title = tool_title("shell", &json!({"command": command}));
        request.input = json!({"command": command, "cwd": params["cwd"]});
        let network = &params["networkApprovalContext"];
        if let Some(target) = network["host"].as_str() {
            request.title = format!("Connect to {target}");
        }
        let offered = match params["availableDecisions"].as_array() {
            Some(offered) if !offered.is_empty() => offered.clone(),
            _ => ["accept", "acceptForSession", "decline"]
                .map(Value::from)
                .into(),
        };
        let choices = command_choices(&offered);
        request.options = choices.iter().map(|(option, _)| option.clone()).collect();
        self.approve(
            id,
            request,
            move |decision| json!({"decision": chosen_decision(decision, &choices)}),
        );
    }

    fn file_approval(self: Arc<Self>, id: Value, params: &Value) {
        let mut request = self.approval_request(&id, params, "apply_patch");
        let changes = params["itemId"]
            .as_str()
            .and_then(|call| self.state.lock().changes.get(call).cloned())
            .unwrap_or_default();
        request.locations = changes.iter().map(|change| change.file.clone()).collect();
        request.title = match request.locations.as_slice() {
            [] => "Change files".to_owned(),
            [file] => file.clone(),
            [first, rest @ ..] => format!("{first} and {} more", rest.len()),
        };
        if let Some(root) = params["grantRoot"].as_str() {
            request.title = format!("Write anywhere in {root}");
            request.locations.push(root.to_owned());
        }
        request.diffs = changes;
        let choices = command_choices(&["accept", "acceptForSession", "decline"].map(Value::from));
        request.options = choices.iter().map(|(option, _)| option.clone()).collect();
        self.approve(
            id,
            request,
            move |decision| json!({"decision": chosen_decision(decision, &choices)}),
        );
    }

    fn permissions_approval(self: Arc<Self>, id: Value, params: &Value) {
        let mut request = self.approval_request(&id, params, "request_permissions");
        let wanted = params["permissions"].clone();
        let list = |key: &str| {
            let paths = wanted["fileSystem"][key].as_array().into_iter().flatten();
            paths
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect::<Vec<_>>()
        };
        request.locations = [list("read"), list("write")].concat();
        request.title = if wanted["network"]["enabled"] == true {
            "Use the network".to_owned()
        } else {
            "Go beyond the sandbox".to_owned()
        };
        request.input = wanted.clone();
        request.options = vec![
            permission_option(
                "turn",
                "Allow for this turn",
                PermissionOptionKind::AllowOnce,
            ),
            permission_option(
                "session",
                "Allow for this session",
                PermissionOptionKind::AllowAlways,
            ),
            permission_option("deny", "Deny", PermissionOptionKind::RejectOnce),
        ];
        self.approve(id, request, move |decision| {
            let scope = match &decision.outcome {
                ApprovalOutcome::AllowOnce => Some("turn"),
                ApprovalOutcome::AllowAlways => Some("session"),
                ApprovalOutcome::Choice(choice) => ["turn", "session"]
                    .into_iter()
                    .find(|scope| scope == choice),
                ApprovalOutcome::Reject | ApprovalOutcome::Cancel => None,
            };
            match scope {
                Some(scope) => json!({"permissions": wanted, "scope": scope}),
                None => json!({"permissions": {}, "scope": "turn"}),
            }
        });
    }

    /// An MCP server's tool needs approval.
    fn mcp_approval(self: Arc<Self>, id: Value, params: &Value) {
        let meta = &params["_meta"];
        let server = params["serverName"].as_str().unwrap_or_default();
        let raw = mcp_tool(server, meta["tool_name"].as_str().unwrap_or_default());
        let mut request = self.approval_request(&id, params, &raw);
        request.input = meta["tool_params"].clone();
        params["message"]
            .as_str()
            .unwrap_or(&raw)
            .clone_into(&mut request.title);
        let persists = |scope: &str| match &meta["persist"] {
            Value::Array(scopes) => scopes.iter().any(|known| known == scope),
            known => known == scope,
        };
        request.options = vec![permission_option(
            "once",
            "Allow once",
            PermissionOptionKind::AllowOnce,
        )];
        for (scope, label) in [
            ("session", "Allow this tool for this session"),
            ("always", "Allow this tool from now on"),
        ] {
            if persists(scope) {
                request.options.push(permission_option(
                    scope,
                    label,
                    PermissionOptionKind::AllowAlways,
                ));
            }
        }
        request.options.push(permission_option(
            "deny",
            "Deny",
            PermissionOptionKind::RejectOnce,
        ));
        let lasting = request
            .options
            .iter()
            .find(|option| option.kind == PermissionOptionKind::AllowAlways)
            .map(|option| option.id.clone());
        let offered: Vec<_> = request
            .options
            .iter()
            .map(|option| option.id.clone())
            .collect();
        self.approve(id, request, move |decision| {
            let accept = |persist: Option<&str>| {
                let mut answer = json!({"action": "accept", "content": {}});
                if let Some(persist) = persist {
                    answer["_meta"] = json!({"persist": persist});
                }
                answer
            };
            match &decision.outcome {
                ApprovalOutcome::AllowOnce => accept(None),
                ApprovalOutcome::AllowAlways => accept(lasting.as_deref()),
                ApprovalOutcome::Choice(choice) if !offered.contains(choice) => {
                    json!({"action": "decline"})
                }
                ApprovalOutcome::Choice(choice) => match choice.as_str() {
                    "once" => accept(None),
                    "deny" => json!({"action": "decline"}),
                    scope => accept(Some(scope)),
                },
                ApprovalOutcome::Reject => json!({"action": "decline"}),
                ApprovalOutcome::Cancel => json!({"action": "cancel"}),
            }
        });
    }

    /// An MCP server asks the person something.
    fn elicitation(self: Arc<Self>, id: Value, params: &Value) {
        let schema = params["requestedSchema"].clone();
        let url = params["url"].as_str().map(ToOwned::to_owned);
        let questions = match &url {
            Some(url) => vec![Question {
                id: "opened".into(),
                header: params["serverName"].as_str().unwrap_or("MCP").to_owned(),
                text: format!("Open {url} and finish there, then come back."),
                options: vec![QuestionOption {
                    label: "Done".into(),
                    description: String::new(),
                }],
                ..Question::default()
            }],
            None => elicitation::questions(&schema),
        };
        let request = QuestionRequest {
            id: request_key(&id),
            call_id: None,
            engine_name: self.engine.clone(),
            message: params["message"].as_str().map(ToOwned::to_owned),
            questions,
        };
        tokio::spawn(async move {
            let key = request.id.clone();
            let reply = self.asks.wait(&key, self.host.ask(request)).await;
            let answer = match reply {
                Some(QuestionReply::Answered(answers)) if url.is_none() => {
                    match elicitation::content(&schema, &answers) {
                        Some(content) => json!({"action": "accept", "content": content}),
                        None => json!({"action": "decline"}),
                    }
                }
                Some(QuestionReply::Answered(_)) => json!({"action": "accept", "content": {}}),
                Some(QuestionReply::Dismissed) => json!({"action": "decline"}),
                None => json!({"action": "cancel"}),
            };
            self.peer.reply(&id, answer);
        });
    }

    fn user_input(self: Arc<Self>, id: Value, params: &Value) {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let questions = params["questions"].as_array().into_iter().flatten();
        let request = QuestionRequest {
            id: request_key(&id),
            call_id: params["itemId"].as_str().map(ToOwned::to_owned),
            engine_name: self.engine.clone(),
            message: None,
            questions: questions
                .map(|question| {
                    let options: Vec<_> = question["options"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|option| QuestionOption {
                            label: text(&option["label"]),
                            description: text(&option["description"]),
                        })
                        .collect();
                    Question {
                        id: text(&question["id"]),
                        header: text(&question["header"]),
                        text: text(&question["question"]),
                        multiple: false,
                        free_text: options.is_empty() || question["isOther"] == true,
                        options,
                        secret: question["isSecret"] == true,
                    }
                })
                .collect(),
        };
        tokio::spawn(async move {
            let key = request.id.clone();
            let reply = self.asks.wait(&key, self.host.ask(request)).await;
            let answers: Map<_, _> = match reply {
                Some(QuestionReply::Answered(answers)) => answers
                    .into_iter()
                    .map(|(question, answers)| (question, json!({"answers": answers})))
                    .collect(),
                Some(QuestionReply::Dismissed) | None => Map::new(),
            };
            self.peer.reply(&id, json!({"answers": answers}));
        });
    }
}

impl Incoming for Session {
    fn notification(self: Arc<Self>, method: &str, params: Value) {
        let agent = self.agent_of(&params);
        match method {
            "item/started" => {
                self.note_command(&params, true);
                self.item_started(&params["item"], agent);
            }
            "item/completed" => {
                self.note_command(&params, false);
                self.item_completed(&params["item"], agent);
            }
            "item/agentMessage/delta" if agent.is_none() => {
                if let (Some(id), Some(delta)) =
                    (params["itemId"].as_str(), params["delta"].as_str())
                {
                    self.state.lock().streamed.insert(id.to_owned());
                    self.turn.emit(HarnessEvent::TextDelta(delta.to_owned()));
                }
            }
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" if agent.is_none() => {
                if let (Some(id), Some(delta)) =
                    (params["itemId"].as_str(), params["delta"].as_str())
                {
                    self.state.lock().streamed.insert(id.to_owned());
                    self.turn
                        .emit(HarnessEvent::ReasoningDelta(delta.to_owned()));
                }
            }
            "item/reasoning/summaryPartAdded"
                if agent.is_none() && params["summaryIndex"].as_u64().unwrap_or_default() > 0 =>
            {
                self.turn
                    .emit(HarnessEvent::ReasoningDelta("\n\n".to_owned()));
            }
            "item/commandExecution/outputDelta" => self.output(&params),
            "turn/started" if agent.is_none() => {
                if let (Some(turn), Some(id)) = (self.turn.get(), params["turn"]["id"].as_str())
                    && turn.turn_id().is_none()
                {
                    turn.set_turn_id(id);
                }
            }
            "turn/completed" => match agent {
                None => self.turn_completed(&params["turn"]),
                Some(agent) => self.turn.emit(HarnessEvent::SubagentEnd {
                    id: agent.to_owned(),
                    summary: String::new(),
                    failed: params["turn"]["status"] != "completed",
                }),
            },
            "turn/plan/updated" if agent.is_none() => {
                let steps = params["plan"].as_array().into_iter().flatten();
                self.turn.emit(HarnessEvent::PlanUpdate(
                    steps
                        .filter_map(|step| {
                            Some(PlanStep {
                                content: step["step"].as_str()?.to_owned(),
                                status: PlanStepStatus::from_wire(
                                    step["status"].as_str().unwrap_or_default(),
                                ),
                            })
                        })
                        .collect(),
                ));
            }
            "thread/tokenUsage/updated" if agent.is_none() => self.tokens(&params),
            "account/rateLimits/updated" => self.limits(&params["rateLimits"]),
            "serverRequest/resolved" => self.asks.withdraw(&request_key(&params["requestId"])),
            // One that ends the turn comes again with the turn's end.
            "error" if params["willRetry"] == true && agent.is_none() => {
                let (message, kind) = failure(&params["error"]);
                self.turn.emit(HarnessEvent::Error {
                    message,
                    kind,
                    retryable: true,
                });
            }
            _ => {}
        }
    }

    fn request(self: Arc<Self>, id: Value, method: &str, params: Value) {
        match method {
            "item/commandExecution/requestApproval" => self.command_approval(id, &params),
            "item/fileChange/requestApproval" => self.file_approval(id, &params),
            "item/permissions/requestApproval" => self.permissions_approval(id, &params),
            "item/tool/requestUserInput" => self.user_input(id, &params),
            "mcpServer/elicitation/request"
                if params["_meta"]["codex_approval_kind"] == "mcp_tool_call" =>
            {
                self.mcp_approval(id, &params);
            }
            "mcpServer/elicitation/request" => self.elicitation(id, &params),
            _ => self
                .peer
                .refuse(&id, -32601, "Pengby does not support this request"),
        }
    }

    fn closed(self: Arc<Self>) {
        self.asks.withdraw_all();
        self.turn.engine_gone(&self.peer.process);
    }
}

#[async_trait]
impl HarnessSession for Session {
    fn external_session_id(&self) -> Option<String> {
        Some(self.state.lock().thread.clone())
    }

    fn capabilities(&self) -> ThreadCapabilities {
        self.capabilities.clone()
    }

    fn pid(&self) -> u32 {
        self.peer.process.pid()
    }

    fn is_usable(&self) -> bool {
        self.peer.process.is_running()
    }

    async fn prompt(&self, input: TurnInput) -> HarnessResult<TurnEvents> {
        let (turn, events) = self.begin()?;
        let mut params = {
            let state = self.state.lock();
            let mut params = json!({"threadId": state.thread, "input": Self::input(&input)});
            for (key, value) in [("model", &state.model), ("effort", &state.effort)] {
                if let Some(value) = value {
                    params[key] = json!(value);
                }
            }
            params
        };
        let started = self
            .peer
            .call_within(START_LIMIT, "turn/start", params.take())
            .await;
        match started {
            Ok(started) => {
                if let Some(id) = started["turn"]["id"].as_str() {
                    turn.set_turn_id(id);
                }
                Ok(events)
            }
            Err(error) => {
                turn.finish(StopReason::Failed, None);
                Err(error)
            }
        }
    }

    async fn steer(&self, message_id: &str, input: TurnInput) -> HarnessResult<()> {
        let turn = self.turn.require(&self.engine)?;
        let idle = || HarnessError::Idle {
            engine: self.engine.clone(),
        };
        let running = turn.turn_id().ok_or_else(idle)?;
        let params = json!({
            "threadId": self.state.lock().thread,
            "expectedTurnId": running,
            "clientUserMessageId": message_id,
            "input": Self::input(&input),
        });
        let steered = self
            .peer
            .call_within(CALL_LIMIT, "turn/steer", params)
            .await;
        match steered {
            Ok(_) => Ok(()),
            // The turn ended on the way there.
            Err(HarnessError::Refused { .. }) if turn.has_ended() => Err(idle()),
            Err(error) => Err(error),
        }
    }

    async fn interrupt(&self) -> HarnessResult<()> {
        let turn = self.turn.require(&self.engine)?;
        let thread = self.state.lock().thread.clone();
        let running = turn.turn_id();
        stop_turn(&turn, &self.asks, &self.peer.process, async {
            let params = json!({"threadId": thread, "turnId": running});
            self.peer.call("turn/interrupt", params).await.map(drop)
        })
        .await;
        self.end_commands().await;
        Ok(())
    }

    async fn compact(&self) -> HarnessResult<TurnEvents> {
        let (turn, events) = self.begin()?;
        let params = json!({"threadId": self.state.lock().thread});
        let started = self
            .peer
            .call_within(CALL_LIMIT, "thread/compact/start", params)
            .await;
        if let Err(error) = started {
            turn.finish(StopReason::Failed, None);
            return Err(error);
        }
        Ok(events)
    }

    async fn rollback(&self, first: &str, turns: u32) -> HarnessResult<()> {
        if self.turn.get().is_some() {
            return Err(HarnessError::Busy {
                engine: self.engine.clone(),
            });
        }
        let thread = self.state.lock().thread.clone();
        let params = json!({"threadId": thread, "beforeTurnId": first});
        let reverted = self
            .peer
            .call_within(CALL_LIMIT, "thread/revert", params)
            .await;
        match reverted {
            // A Codex from before it could name the turn counts instead.
            Err(HarnessError::Refused { code, message })
                if code == -32601 || message.contains("unknown variant") =>
            {
                let params = json!({"threadId": thread, "numTurns": turns});
                self.peer
                    .call_within(CALL_LIMIT, "thread/rollback", params)
                    .await
                    .map(drop)
            }
            reverted => reverted.map(drop),
        }
    }

    async fn adopt(&self, options: &SessionOptions) -> HarnessResult<bool> {
        let config = &self.instance.config;
        let mode = self.instance.mode(
            options.mode.as_deref().or(config.mode.as_deref()),
            options.plan,
            options.approval_mode,
        )?;
        if mode.is_none_or(|mode| mode.id != self.mode)
            || options.instructions != self.options.instructions
            || options.cwd != self.options.cwd
            || options.host_mcp != self.options.host_mcp
        {
            return Ok(false);
        }
        // Left out, a thread keeps the model and effort it had, so going back
        // to Codex's own needs a new session.
        let back = {
            let state = self.state.lock();
            (options.effort.is_none() && state.effort.is_some())
                || (options.model.is_none() && state.chosen)
        };
        if back {
            return Ok(false);
        }
        self.settle(options).await?;
        self.state.lock().approval = options.approval_mode;
        Ok(true)
    }

    async fn shutdown(&self) {
        self.asks.withdraw_all();
        self.peer.process.shutdown().await;
    }
}

/// An item that is a call of a tool.
struct Call {
    raw_tool: String,
    title: String,
    input: Value,
    locations: Vec<String>,
    diffs: Vec<FileDiff>,
    /// What it returned, where the item itself says so.
    output: Option<String>,
    error: Option<String>,
}

impl Call {
    fn of(item: &Value, cwd: &Path) -> Option<Self> {
        let text = |key: &str| item[key].as_str().unwrap_or_default().to_owned();
        let mut call = Self {
            raw_tool: String::new(),
            title: String::new(),
            input: Value::Null,
            locations: Vec::new(),
            diffs: Vec::new(),
            output: None,
            error: None,
        };
        match item["type"].as_str()? {
            "commandExecution" => {
                call.raw_tool = "shell".into();
                let command = plain_command(&text("command"));
                call.input = json!({"command": command, "cwd": item["cwd"]});
                call.output = item["aggregatedOutput"].as_str().map(ToOwned::to_owned);
            }
            "fileChange" => {
                call.raw_tool = "apply_patch".into();
                call.diffs = item["changes"]
                    .as_array()?
                    .iter()
                    .filter_map(|change| file_change(cwd, change))
                    .collect();
                call.locations = call.diffs.iter().map(|diff| diff.file.clone()).collect();
                call.title = call.locations.join(", ");
                call.input = json!({"files": call.locations});
            }
            "mcpToolCall" => {
                call.raw_tool = mcp_tool(&text("server"), &text("tool"));
                call.input = item["arguments"].clone();
                call.output = Some(content_text(&item["result"]["content"]));
                call.error = item["error"]["message"].as_str().map(ToOwned::to_owned);
            }
            "dynamicToolCall" => {
                call.raw_tool = text("tool");
                call.input = item["arguments"].clone();
                call.output = Some(content_text(&item["contentItems"]));
            }
            "webSearch" => {
                call.raw_tool = "web_search".into();
                call.input = json!({"query": item["query"]});
            }
            "imageView" => {
                call.raw_tool = "view_file".into();
                call.input = json!({"path": item["path"]});
                call.locations = vec![text("path")];
            }
            "collabAgentToolCall" => {
                call.raw_tool = if item["tool"] == "spawnAgent" {
                    "task".to_owned()
                } else {
                    text("tool")
                };
                call.input = json!({"prompt": item["prompt"]});
                call.title = tool_title("Subagent", &json!({"description": item["prompt"]}));
            }
            _ => return None,
        }
        if call.title.is_empty() {
            call.title = tool_title(&call.raw_tool, &call.input);
        }
        Some(call)
    }
}

fn mcp_tool(server: &str, tool: &str) -> String {
    format!("mcp__{server}__{tool}")
}

/// The key an open request is kept under; ids are numbers or text.
fn request_key(id: &Value) -> String {
    id.as_str()
        .map_or_else(|| id.to_string(), ToOwned::to_owned)
}

fn file_change(cwd: &Path, change: &Value) -> Option<FileDiff> {
    let file = diff::shown_path(cwd, change["path"].as_str()?);
    let text = change["diff"].as_str().unwrap_or_default();
    Some(match change["kind"]["type"].as_str() {
        // A whole file comes as it is, not as a diff.
        Some("add") if !text.starts_with("@@") => diff::from_texts(&file, None, Some(text)),
        Some("delete") if !text.starts_with("@@") => diff::from_texts(&file, Some(text), None),
        Some("add") => diff::from_hunks(&file, FileDiffStatus::Added, text),
        Some("delete") => diff::from_hunks(&file, FileDiffStatus::Deleted, text),
        _ => {
            let moved = change["kind"]["move_path"].as_str();
            let file = moved.map_or(file, |path| diff::shown_path(cwd, path));
            diff::from_hunks(&file, FileDiffStatus::Modified, text)
        }
    })
}

/// The command inside the shell call Codex wraps it in
/// (`/bin/zsh -lc 'make test'`). Codex quotes that call word by word, so a
/// command with quotes of its own comes in pieces of both kinds.
fn plain_command(command: &str) -> String {
    let shell_call = |words: &[String]| match words {
        [shell, flag, script]
            if ["sh", "bash", "zsh"].contains(&shell.rsplit('/').next().unwrap_or_default())
                && ["-lc", "-c"].contains(&flag.as_str()) =>
        {
            Some(script.clone())
        }
        _ => None,
    };
    shell_words::split(command)
        .ok()
        .and_then(|words| shell_call(&words))
        .unwrap_or_else(|| command.to_owned())
}

fn tail(text: &str, most: usize) -> &str {
    let mut start = text.len().saturating_sub(most);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// Codex's decisions as answers to offer, each with what to send for it.
fn command_choices(offered: &[Value]) -> Vec<(PermissionOptionInfo, Value)> {
    let words = |value: &Value| {
        let words = value.as_array().into_iter().flatten();
        words
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" ")
    };
    offered
        .iter()
        .filter_map(|decision| {
            let (id, label, kind) = match decision.as_str() {
                Some("accept") => (
                    "accept",
                    "Allow once".to_owned(),
                    PermissionOptionKind::AllowOnce,
                ),
                Some("acceptForSession") => (
                    "accept-session",
                    "Allow for this session".to_owned(),
                    PermissionOptionKind::AllowAlways,
                ),
                Some("decline") => (
                    "decline",
                    "Deny".to_owned(),
                    PermissionOptionKind::RejectOnce,
                ),
                Some("cancel") => (
                    "cancel",
                    "Deny and stop".to_owned(),
                    PermissionOptionKind::RejectOnce,
                ),
                Some(_) => return None,
                None => {
                    let rule = &decision["acceptWithExecpolicyAmendment"]["execpolicy_amendment"];
                    let network =
                        &decision["applyNetworkPolicyAmendment"]["network_policy_amendment"];
                    if rule.is_array() {
                        (
                            "accept-rule",
                            format!(
                                "Allow commands that start with `{}` from now on",
                                words(rule)
                            ),
                            PermissionOptionKind::AllowAlways,
                        )
                    } else if let Some(host) = network["host"].as_str() {
                        if network["action"] == "deny" {
                            (
                                "deny-host",
                                format!("Block {host} from now on"),
                                PermissionOptionKind::RejectAlways,
                            )
                        } else {
                            (
                                "allow-host",
                                format!("Allow {host} from now on"),
                                PermissionOptionKind::AllowAlways,
                            )
                        }
                    } else {
                        return None;
                    }
                }
            };
            Some((permission_option(id, label, kind), decision.clone()))
        })
        .collect()
}

fn chosen_decision(
    decision: &ApprovalDecision,
    choices: &[(PermissionOptionInfo, Value)],
) -> Value {
    match &decision.outcome {
        ApprovalOutcome::AllowOnce => json!("accept"),
        // The narrowest lasting permission on offer; without one, this once.
        ApprovalOutcome::AllowAlways => choices
            .iter()
            .find(|(option, _)| option.kind == PermissionOptionKind::AllowAlways)
            .map_or_else(|| json!("accept"), |(_, decision)| decision.clone()),
        ApprovalOutcome::Reject => json!("decline"),
        ApprovalOutcome::Cancel => json!("cancel"),
        ApprovalOutcome::Choice(id) => choices
            .iter()
            .find(|(option, _)| option.id == *id)
            .map_or_else(|| json!("decline"), |(_, decision)| decision.clone()),
    }
}

fn failure(error: &Value) -> (String, ErrorKind) {
    let info = &error["codexErrorInfo"];
    let message = error["message"]
        .as_str()
        .filter(|message| !message.trim().is_empty())
        .unwrap_or("The turn failed");
    let kind = match info.as_str().unwrap_or_default() {
        "contextWindowExceeded" => ErrorKind::ContextTooLong,
        "usageLimitExceeded" | "rateLimitExceeded" => ErrorKind::RateLimit,
        "sessionBudgetExceeded"
        | "apiKeySpendLimitExceeded"
        | "projectSpendLimitExceeded"
        | "organizationSpendLimitExceeded" => ErrorKind::Billing,
        "unauthorized" => ErrorKind::Auth,
        "serverOverloaded" | "internalServerError" | "flexUnavailable" => ErrorKind::Service,
        "" if info.is_object() => ErrorKind::Service,
        _ => ErrorKind::from_text(message),
    };
    (haarness_core::redact::text(message), kind)
}

fn billing(account: &Value) -> UsageBillingKind {
    match account["type"].as_str() {
        Some("chatgpt") => UsageBillingKind::Subscription,
        Some("apiKey") => UsageBillingKind::ApiMetered,
        _ => UsageBillingKind::Unknown,
    }
}

fn model_options(listed: &Value) -> Vec<EngineModelOption> {
    let text = |value: &Value| value.as_str().map(ToOwned::to_owned);
    let models = listed["data"].as_array().into_iter().flatten();
    models
        .filter(|model| model["hidden"] != true)
        .filter_map(|model| {
            let id = text(&model["model"]).or_else(|| text(&model["id"]))?;
            let efforts = model["supportedReasoningEfforts"]
                .as_array()
                .into_iter()
                .flatten();
            Some(EngineModelOption {
                name: text(&model["displayName"]).unwrap_or_else(|| id.clone()),
                id,
                description: text(&model["description"]),
                reasoning_efforts: efforts
                    .filter_map(|effort| text(&effort["reasoningEffort"]))
                    .collect(),
                default_reasoning_effort: text(&model["defaultReasoningEffort"]),
                ..EngineModelOption::default()
            })
        })
        .collect()
}

/// Whether Codex gets its models from somewhere of the person's own, whose
/// names it does not list.
fn has_own_provider(config: &Value) -> bool {
    config["config"]["model_provider"]
        .as_str()
        .is_some_and(|provider| provider != "openai")
}

fn window_name(minutes: u64) -> String {
    match minutes {
        300 => "Five-hour".to_owned(),
        1_440 => "Daily".to_owned(),
        10_080 => "Weekly".to_owned(),
        minutes if minutes % 1_440 == 0 => format!("{}-day", minutes / 1_440),
        minutes if minutes % 60 == 0 => format!("{}-hour", minutes / 60),
        minutes => format!("{minutes}-minute"),
    }
}

fn quotas(limits: &Value) -> Vec<EngineQuotaWindow> {
    ["primary", "secondary"]
        .into_iter()
        .filter_map(|id| {
            let window = &limits[id];
            let minutes = window["windowDurationMins"].as_u64();
            Some(EngineQuotaWindow {
                id: id.to_owned(),
                label: minutes.map_or_else(|| "Usage".to_owned(), window_name),
                used_percent: window["usedPercent"].as_f64()?,
                window_minutes: minutes,
                resets_at: unix_time(&window["resetsAt"]),
            })
        })
        .collect()
}

/// Reads the account, models and limits. No thread is started.
pub(crate) async fn probe(
    instance: &EngineInstance,
    program: &Path,
    cwd: &Path,
    observer: Arc<dyn ProcessObserver>,
) -> HarnessResult<Probed> {
    struct Quiet(Arc<Peer>);
    impl Incoming for Quiet {
        fn notification(self: Arc<Self>, _method: &str, _params: Value) {}
        fn request(self: Arc<Self>, id: Value, _method: &str, _params: Value) {
            self.0.refuse(&id, -32601, "Pengby is only looking");
        }
        fn closed(self: Arc<Self>) {}
    }
    let launch = instance.launch(program.to_path_buf(), cwd, [])?;
    let (process, messages) = Supervised::spawn(&launch, observer)?;
    let peer = Peer::new(process, false);
    let quiet = Arc::new(Quiet(peer.clone()));
    peer.listen(messages, &quiet);
    initialize(&peer, START_LIMIT).await?;
    let (account, models, limits, config) = tokio::join!(
        peer.call("account/read", json!({})),
        peer.call("model/list", json!({})),
        peer.call("account/rateLimits/read", json!({})),
        peer.call("config/read", json!({})),
    );
    peer.process.shutdown().await;
    let account = account?;
    let models = models?;
    let known = &account["account"];
    let mut options = model_options(&models);
    // The person's own choice comes before Codex's.
    let effort = config
        .as_ref()
        .ok()
        .and_then(|config| config["config"]["model_reasoning_effort"].as_str());
    if let Some(effort) = effort {
        for model in &mut options {
            if model.reasoning_efforts.iter().any(|level| level == effort) {
                model.default_reasoning_effort = Some(effort.to_owned());
            }
        }
    }
    Ok(Probed {
        version: None,
        auth: EngineAuthInfo {
            status: if !known.is_null() || account["requiresOpenaiAuth"] == false {
                EngineAuthStatus::Authenticated
            } else {
                EngineAuthStatus::SignedOut
            },
            plan: known["planType"].as_str().map(ToOwned::to_owned),
            billing_kind: Some(billing(known)),
            ..EngineAuthInfo::default()
        },
        levels_guessed: false,
        takes_unlisted: config.as_ref().is_ok_and(has_own_provider),
        default_model: config
            .ok()
            .and_then(|config| config["config"]["model"].as_str().map(ToOwned::to_owned))
            .or_else(|| {
                let mut listed = models["data"].as_array()?.iter();
                let usual = listed.find(|model| model["isDefault"] == true)?;
                usual["model"].as_str().map(ToOwned::to_owned)
            }),
        models: options,
        modes: instance
            .entry
            .into_iter()
            .flat_map(|entry| entry.default_modes)
            .map(crate::catalog::Mode::option)
            .collect(),
        default_mode: Some("approval-required".into()),
        // Only a plan has them.
        quotas: limits
            .map(|limits| quotas(&limits["rateLimits"]))
            .unwrap_or_default(),
        capabilities: Some(instance.capabilities()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::by_id;

    #[test]
    fn every_mode_has_rules_and_none_silences_mcp_questions() {
        for mode in by_id("codex").unwrap().default_modes {
            let rules = rules(mode.id).unwrap();
            assert_ne!(rules.approvals, "never", "{}", mode.id);
        }
        let full = rules("full-access").unwrap();
        assert_eq!(full.approvals["granular"]["mcp_elicitations"], true);
        assert_eq!(full.sandbox, "danger-full-access");
        assert_eq!(rules("plan").unwrap().sandbox, "read-only");
        assert!(rules("never").is_none());
    }

    #[test]
    fn commands_are_shown_without_the_shell_around_them() {
        for (wrapped, plain) in [
            ("/bin/zsh -lc 'touch made.txt'", "touch made.txt"),
            ("bash -lc \"ls | wc\"", "ls | wc"),
            ("/bin/sh -c ls", "ls"),
            (r"/bin/zsh -lc 'echo '\''hi'\'''", "echo 'hi'"),
            ("make test", "make test"),
            (r#"bash -lc "echo \"x\"""#, r#"echo "x""#),
            // Quotes of both kinds, and more lines than one.
            (
                r#"/bin/zsh -lc 'for d in a b; do cat "$d/x"; done
 rg -n '"'two words' src\"\$1\"""#,
                "for d in a b; do cat \"$d/x\"; done\n rg -n 'two words' src\"$1\"",
            ),
            // More than a shell and its script, or quotes that do not end, so
            // shown as it is.
            ("bash -lc 'a' 'b'", "bash -lc 'a' 'b'"),
            ("bash -lc 'a", "bash -lc 'a"),
        ] {
            assert_eq!(plain_command(wrapped), plain);
        }
    }

    #[test]
    fn decisions_are_offered_in_words_and_sent_back_as_they_came() {
        let rule =
            json!({"acceptWithExecpolicyAmendment": {"execpolicy_amendment": ["git", "push"]}});
        let choices =
            command_choices(&[json!("accept"), rule.clone(), json!("cancel"), json!("new")]);
        let labels: Vec<_> = choices
            .iter()
            .map(|(option, _)| option.label.as_str())
            .collect();
        assert_eq!(
            labels,
            [
                "Allow once",
                "Allow commands that start with `git push` from now on",
                "Deny and stop"
            ]
        );
        let send = |outcome: ApprovalOutcome| chosen_decision(&outcome.into(), &choices);
        assert_eq!(send(ApprovalOutcome::AllowOnce), "accept");
        assert_eq!(send(ApprovalOutcome::AllowAlways), rule);
        assert_eq!(send(ApprovalOutcome::Reject), "decline");
        assert_eq!(send(ApprovalOutcome::Choice("accept-rule".into())), rule);
        assert_eq!(send(ApprovalOutcome::Choice("made-up".into())), "decline");
    }

    #[test]
    fn file_changes_come_whole_or_as_hunks() {
        let cwd = Path::new("/work");
        let change = |kind: Value, diff: &str| {
            file_change(
                cwd,
                &json!({"path": "/work/a.txt", "kind": kind, "diff": diff}),
            )
            .unwrap()
        };
        let added = change(json!({"type": "add"}), "hi\n");
        assert_eq!(
            (added.status, added.after.as_deref()),
            (FileDiffStatus::Added, Some("hi\n"))
        );
        let updated = change(
            json!({"type": "update", "move_path": null}),
            "@@ -1 +1 @@\n-a\n+b\n",
        );
        assert_eq!((updated.additions, updated.deletions), (1, 1));
        let moved = change(json!({"type": "update", "move_path": "/work/b.txt"}), "");
        assert_eq!(moved.file, "b.txt");
        assert_eq!(
            change(json!({"type": "delete"}), "bye\n").status,
            FileDiffStatus::Deleted
        );
    }

    #[test]
    fn a_failure_keeps_the_reason_codex_gave() {
        let kind = |info: Value| failure(&json!({"message": "x", "codexErrorInfo": info})).1;
        assert_eq!(kind(json!("usageLimitExceeded")), ErrorKind::RateLimit);
        assert_eq!(kind(json!("unauthorized")), ErrorKind::Auth);
        assert_eq!(
            kind(json!({"responseStreamDisconnected": {"httpStatusCode": null}})),
            ErrorKind::Service
        );
        assert_eq!(kind(Value::Null), ErrorKind::Other);
        assert_eq!(tail("añb", 2), "b");
    }
}
