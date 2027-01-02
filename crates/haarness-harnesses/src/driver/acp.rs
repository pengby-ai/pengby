//! Any agent that speaks the Agent Client Protocol on its standard input and
//! output. Requests are built with the protocol's published types; what
//! comes back is read leniently, since agents add fields of their own and
//! lag behind the specification.

use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Weak},
    time::Duration,
};

use agent_client_protocol::schema::{
    ProtocolVersion,
    v1::{
        AuthenticateRequest, CancelNotification, ClientCapabilities, CloseSessionRequest,
        ContentBlock, HttpHeader, ImageContent, Implementation, InitializeRequest,
        LoadSessionRequest, McpServer, McpServerHttp, NewSessionRequest, PromptRequest,
        RequestPermissionOutcome, RequestPermissionResponse, ResumeSessionRequest,
        SelectedPermissionOutcome, SessionConfigOptionValue, SessionId,
        SetSessionConfigOptionRequest, SetSessionModeRequest, TextContent,
    },
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use haarness_protocol::{
    ApprovalMode, EngineAuthInfo, EngineAuthMethod, EngineAuthMethodKind, EngineAuthStatus,
    EngineModeOption, EngineModelOption, EngineProtocol, EngineQuotaWindow, FileDiff,
    PermissionOptionInfo, PermissionOptionKind, ThreadCapabilities, UsageBillingKind,
};
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::{
    ApprovalDecision, ApprovalOutcome, ApprovalRequest, CurrentTurn, HarnessDriver, HarnessHost,
    HarnessSession, OpenAsks, Probed, SessionOptions, TurnEvents, TurnInput, UsageSum,
    override_reason, stop_turn,
};
use crate::{
    choice::{Asked, Offer, fit, no_effort, resolve_effort},
    diff,
    error::{HarnessError, HarnessResult},
    instance::EngineInstance,
    normalize::{
        ErrorKind, HOST_MCP_NAME, HarnessEvent, HarnessUsage, PlanStep, PlanStepStatus, StopReason,
        canonical_tool, content_text, host_tool, input_locations, tool_title,
    },
    policy::Verdict,
    probe_sessions::{ProbeSession, ProbeSessions},
    rpc::{Incoming, Peer},
    supervisor::{ProcessObserver, Supervised},
    turn::Turn,
};

const START_LIMIT: Duration = Duration::from_secs(60);
const CALL_LIMIT: Duration = Duration::from_secs(20);
/// The error code for a request that needs a sign-in first.
const AUTH_REQUIRED: i64 = -32000;

pub struct AcpClientDriver;

/// What an agent said about itself.
#[derive(Debug, Clone, Default)]
#[allow(clippy::struct_excessive_bools)]
struct Agent {
    version: Option<String>,
    load: bool,
    resume: bool,
    fork: bool,
    close: bool,
    http_mcp: bool,
    images: bool,
    /// Takes instructions of the client's as an addition to its own.
    appends_instructions: bool,
    auth: Vec<Value>,
}

impl Agent {
    fn read(hello: &Value) -> Self {
        let can = &hello["agentCapabilities"];
        let session = |key: &str| {
            let offered = &can["sessionCapabilities"][key];
            offered.is_object() || *offered == true
        };
        let text = |value: &Value| value.as_str().map(ToOwned::to_owned);
        Self {
            version: text(&hello["agentInfo"]["version"]),
            load: can["loadSession"] == true,
            resume: session("resume"),
            fork: session("fork"),
            close: session("close"),
            http_mcp: can["mcpCapabilities"]["http"] == true,
            images: can["promptCapabilities"]["image"] == true,
            appends_instructions: can["_meta"]["antigravity"]["systemPrompt"]["append"] == true,
            auth: hello["authMethods"].as_array().cloned().unwrap_or_default(),
        }
    }

    fn auth_methods(&self) -> Vec<EngineAuthMethod> {
        let text = |value: &Value| value.as_str().map(ToOwned::to_owned);
        let methods = self.auth.iter().filter_map(|method| {
            let id = text(&method["id"])?;
            Some(EngineAuthMethod {
                label: text(&method["name"]).unwrap_or_else(|| id.clone()),
                id,
                kind: match method["type"].as_str() {
                    Some("env_var") => EngineAuthMethodKind::Environment,
                    Some("terminal") => EngineAuthMethodKind::Terminal,
                    _ => EngineAuthMethodKind::Engine,
                },
                description: text(&method["description"]),
                command: None,
                env_name: text(&method["vars"][0]["name"]),
            })
        });
        methods.collect()
    }

    /// The method to sign in with when a session needs it: a key the engine
    /// has been given (`is_set` tells), or the only one the agent sees to
    /// itself. Between several, a person has to choose.
    fn sign_in_with(&self, is_set: impl Fn(&str) -> bool) -> Option<&str> {
        let keyed = |method: &&Value| {
            let needed = method["vars"].as_array().filter(|vars| !vars.is_empty());
            method["type"] == "env_var"
                && needed.is_some_and(|vars| {
                    vars.iter().all(|var| {
                        var["optional"] == true || var["name"].as_str().is_some_and(&is_set)
                    })
                })
        };
        let method = self.auth.iter().find(keyed).or_else(|| {
            let own = |method: &&Value| method["type"].is_null() || method["type"] == "agent";
            let mut own = self.auth.iter().filter(own);
            own.next().filter(|_| own.next().is_none())
        })?;
        method["id"].as_str()
    }
}

/// Whether `instance` is Antigravity, whose ACP has a few ways of its own.
fn is_antigravity(instance: &EngineInstance) -> bool {
    instance.driver_id() == "antigravity"
}

/// Whether `version` is at least `least`, compared number by number.
fn at_least(version: &str, least: [u64; 3]) -> bool {
    let mut numbers = version
        .split(|character: char| !character.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .map(|part| part.parse().unwrap_or(0));
    let version = [(); 3].map(|()| numbers.next().unwrap_or(0));
    version >= least
}

fn wire(engine: &str, request: impl Serialize) -> HarnessResult<Value> {
    serde_json::to_value(request).map_err(|error| HarnessError::Protocol {
        engine: engine.to_owned(),
        detail: error.to_string(),
    })
}

async fn initialize(peer: &Peer, limit: Duration) -> HarnessResult<Agent> {
    // No file or terminal access through Pengby: agents have their own, and
    // a write asked for that way would come without a permission request.
    let hello = InitializeRequest::new(ProtocolVersion::V1)
        .client_capabilities(ClientCapabilities::new())
        .client_info(
            Implementation::new("pengby", env!("CARGO_PKG_VERSION")).title("Pengby".to_owned()),
        );
    let engine = peer.process.engine();
    let answer = peer
        .call_within(limit, "initialize", wire(engine, hello)?)
        .await?;
    if answer["protocolVersion"]
        .as_u64()
        .is_some_and(|version| version != 1)
    {
        return Err(HarnessError::Protocol {
            engine: engine.to_owned(),
            detail: "it speaks another version of ACP".into(),
        });
    }
    Ok(Agent::read(&answer))
}

#[async_trait]
impl HarnessDriver for AcpClientDriver {
    fn protocol(&self) -> EngineProtocol {
        EngineProtocol::Acp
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
        let launch_args: Vec<_> = mode
            .as_ref()
            .and_then(|mode| mode.known)
            .map_or(&[][..], |mode| mode.launch_args)
            .iter()
            .map(|arg| (*arg).to_owned())
            .collect();
        let launch = instance.launch(program.to_path_buf(), &options.cwd, launch_args.clone())?;
        let observer: Arc<dyn ProcessObserver> = host.clone();
        let (process, messages) = Supervised::spawn(&launch, observer)?;
        let peer = Peer::new(process, true);
        let session = Arc::new_cyclic(|me| Session {
            me: me.clone(),
            engine: instance.name.clone(),
            peer: peer.clone(),
            host,
            turn: CurrentTurn::default(),
            asks: OpenAsks::default(),
            state: Mutex::new(State {
                approval: options.approval_mode,
                // A mode chosen at the start is not one it can be set to.
                mode: mode.map(|mode| mode.id).filter(|_| launch_args.is_empty()),
                launch_args,
                model: options.model.clone(),
                effort: options.effort.clone(),
                effort_yields: options.effort_yields,
                ..State::default()
            }),
            instance: instance.clone(),
            options,
        });
        peer.listen(messages, &session);
        if let Err(error) = session.connect().await {
            peer.process.terminate().await;
            return Err(error);
        }
        Ok(session)
    }
}

struct Session {
    /// Itself, for the tasks that wait on its behalf.
    me: Weak<Session>,
    engine: String,
    peer: Arc<Peer>,
    host: Arc<dyn HarnessHost>,
    turn: CurrentTurn,
    asks: OpenAsks,
    state: Mutex<State>,
    instance: EngineInstance,
    options: SessionOptions,
}

#[derive(Default)]
#[allow(clippy::struct_excessive_bools)] // independent facts about one session
struct State {
    session: String,
    agent: Agent,
    approval: ApprovalMode,
    model: Option<String>,
    effort: Option<String>,
    effort_yields: bool,
    mode: Option<String>,
    launch_args: Vec<String>,
    /// Settings the agent offers, as it last described them.
    settings: Vec<Value>,
    /// Models and modes in the older form some agents still use.
    legacy: Value,
    /// The past being replayed is not news.
    replaying: bool,
    /// Prompts of this turn that have not been answered.
    prompts: usize,
    /// How the last answered prompt ended.
    ending: Option<StopReason>,
    usage: UsageSum,
    /// Tokens the conversation takes up, and the room there is.
    context: (Option<u64>, Option<u64>),
    /// The session's cost before this turn, and now.
    cost: (Option<f64>, Option<f64>),
    calls: HashMap<String, Call>,
    /// The kind of the last piece of a message.
    speaking: bool,
    /// The agent was told [`SessionOptions::instructions`].
    briefed: bool,
}

/// What is known of a call so far: updates carry only what changed.
#[derive(Debug, Clone, Default)]
struct Call {
    raw_tool: String,
    title: String,
    input: Value,
    locations: Vec<String>,
    diffs: Vec<FileDiff>,
    output: String,
}

impl Session {
    async fn connect(&self) -> HarnessResult<()> {
        let agent = initialize(&self.peer, START_LIMIT).await?;
        self.state.lock().agent = agent.clone();
        let mut opened = self.open_session(&agent).await;
        let refused = matches!(
            opened,
            Err(HarnessError::Refused {
                code: AUTH_REQUIRED,
                ..
            })
        );
        if refused && self.sign_in(&agent).await {
            opened = self.open_session(&agent).await;
        }
        let opened = match opened {
            Err(HarnessError::Refused {
                code: AUTH_REQUIRED,
                ..
            }) => {
                return Err(self.needs_sign_in());
            }
            opened => opened?,
        };
        {
            let mut state = self.state.lock();
            state.replaying = false;
            if let Some(id) = opened["sessionId"].as_str() {
                id.clone_into(&mut state.session);
            }
            if state.session.is_empty() {
                return Err(HarnessError::Protocol {
                    engine: self.engine.clone(),
                    detail: "a session without an id".into(),
                });
            }
            state.settings = opened["configOptions"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            state.legacy = json!({"models": opened["models"], "modes": opened["modes"]});
        }
        self.apply_settings().await
    }

    /// Has the agent sign in, where that takes no choice. Many only pick up
    /// the sign-in they have already.
    async fn sign_in(&self, agent: &Agent) -> bool {
        let own = self.instance.config.env.as_ref();
        let method = agent.sign_in_with(|name| {
            own.is_some_and(|env| env.contains_key(name)) || std::env::var_os(name).is_some()
        });
        let Some(method) = method else { return false };
        let request = AuthenticateRequest::new(method.to_owned());
        let Ok(params) = wire(&self.engine, request) else {
            return false;
        };
        let answer = self.peer.call_within(START_LIMIT, "authenticate", params);
        answer.await.is_ok()
    }

    fn needs_sign_in(&self) -> HarnessError {
        let hint = match self.instance.entry {
            Some(entry) => format!("Run: {}", entry.auth_command),
            None => "Start it in a terminal and sign in there.".to_owned(),
        };
        HarnessError::SignIn {
            engine: self.engine.clone(),
            hint,
        }
    }

    async fn open_session(&self, agent: &Agent) -> HarnessResult<Value> {
        let cwd = &self.options.cwd;
        let mcp = self.mcp_servers(agent);
        let meta = self.meta(agent, !mcp.is_empty());
        let Some(resume) = &self.options.resume else {
            let request = NewSessionRequest::new(cwd).mcp_servers(mcp).meta(meta);
            let params = wire(&self.engine, request)?;
            return self
                .peer
                .call_within(START_LIMIT, "session/new", params)
                .await;
        };
        let id = SessionId::new(resume.session_id.as_str());
        if resume.fork {
            if !agent.fork || resume.fork_after_turn.is_some() {
                return Err(HarnessError::Unsupported {
                    engine: self.engine.clone(),
                    what: "its sessions cannot be forked like this",
                });
            }
            let params = json!({
                "sessionId": id,
                "cwd": cwd,
                "mcpServers": mcp,
                "_meta": meta,
            });
            return self
                .peer
                .call_within(START_LIMIT, "session/fork", params)
                .await;
        }
        self.state.lock().session.clone_from(&resume.session_id);
        if agent.resume {
            let request = ResumeSessionRequest::new(id, cwd)
                .mcp_servers(mcp)
                .meta(meta);
            let params = wire(&self.engine, request)?;
            self.peer
                .call_within(START_LIMIT, "session/resume", params)
                .await
        } else if agent.load {
            // It tells the whole conversation again before it answers.
            self.state.lock().replaying = true;
            let request = LoadSessionRequest::new(id, cwd).mcp_servers(mcp).meta(meta);
            let params = wire(&self.engine, request)?;
            self.peer
                .call_within(START_LIMIT, "session/load", params)
                .await
        } else {
            Err(HarnessError::Unsupported {
                engine: self.engine.clone(),
                what: "it cannot go on with an earlier session",
            })
        }
    }

    fn mcp_servers(&self, agent: &Agent) -> Vec<McpServer> {
        self.options
            .host_mcp
            .as_ref()
            .filter(|_| agent.http_mcp && self.instance.config.offers_host_tools())
            .map(|server| {
                let bearer = HttpHeader::new("Authorization", format!("Bearer {}", server.token));
                McpServer::Http(
                    McpServerHttp::new(HOST_MCP_NAME, server.url.as_str()).headers(vec![bearer]),
                )
            })
            .into_iter()
            .collect()
    }

    fn meta(&self, agent: &Agent, has_mcp: bool) -> Option<Map<String, Value>> {
        if !is_antigravity(&self.instance) {
            return None;
        }
        let mut own = Map::new();
        if has_mcp {
            // Otherwise the tools are only found by searching for them.
            own.insert("eagerMcpServers".into(), json!([HOST_MCP_NAME]));
        }
        if let Some(text) = self
            .options
            .instructions
            .as_ref()
            .filter(|_| agent.appends_instructions)
        {
            own.insert("systemPrompt".into(), json!({"append": text}));
        }
        (!own.is_empty()).then(|| Map::from_iter([("antigravity".to_owned(), Value::Object(own))]))
    }

    /// Sets the model, then the effort, then the mode: a new model brings
    /// levels of its own and resets the effort to one of them.
    async fn apply_settings(&self) -> HarnessResult<()> {
        let (fit, mode) = {
            let state = self.state.lock();
            let offered = models(&state.settings, &state.legacy);
            // The levels told are those of the model that is set.
            let now = find_setting(&state.settings, "model")
                .and_then(|setting| setting["currentValue"].as_str());
            let offer = Offer {
                engine: &self.engine,
                models: &offered,
                default_model: now,
                levels_guessed: true,
                takes_unlisted: false,
            };
            let asked = Asked {
                model: state.model.as_deref(),
                effort: state.effort.as_deref(),
                effort_yields: state.effort_yields,
                ..Asked::default()
            };
            (fit(offer, asked)?, state.mode.clone())
        };
        if let Some(model) = &fit.model {
            self.set("model", model).await?;
        }
        if let Some(effort) = &fit.effort {
            let (levels, _) = levels(&self.state.lock().settings);
            match resolve_effort(&levels, effort) {
                Some(level) => self.set("thought_level", level).await?,
                None if fit.effort_yields => {}
                None => {
                    let name = self.current_model().map(|(_, name)| name);
                    return Err(no_effort(&self.engine, name.as_deref(), &levels, effort));
                }
            }
        }
        if let Some(mode) = &mode {
            self.set("mode", mode).await?;
        }
        Ok(())
    }

    /// The id and name of the model the agent says is set.
    fn current_model(&self) -> Option<(String, String)> {
        let state = self.state.lock();
        let setting = find_setting(&state.settings, "model")?;
        let current = setting["currentValue"].as_str()?;
        let (id, name, _) = choices(setting)
            .into_iter()
            .find(|(id, ..)| id == current)?;
        Some((id, name))
    }

    async fn set(&self, category: &str, value: &str) -> HarnessResult<()> {
        let setting = {
            let state = self.state.lock();
            find_setting(&state.settings, category).cloned()
        };
        let Some(setting) = setting else {
            return self.set_the_old_way(category, value).await;
        };
        if !choices(&setting).iter().any(|(id, ..)| id == value) {
            return Err(HarnessError::Settings(format!(
                "{} has no {category} \"{value}\".",
                self.engine
            )));
        }
        // Antigravity takes a model as chosen only once it has been sent.
        let resend = category == "model" && is_antigravity(&self.instance);
        if setting["currentValue"] == value && !resend {
            return Ok(());
        }
        let request = SetSessionConfigOptionRequest::new(
            self.session_id(),
            setting["id"].as_str().unwrap_or(category).to_owned(),
            SessionConfigOptionValue::value_id(value.to_owned()),
        );
        let answer = self
            .peer
            .call_within(
                CALL_LIMIT,
                "session/set_config_option",
                wire(&self.engine, request)?,
            )
            .await?;
        if let Some(settings) = answer["configOptions"].as_array() {
            self.state.lock().settings.clone_from(settings);
        }
        Ok(())
    }

    /// For agents that list models and modes apart from other settings.
    async fn set_the_old_way(&self, category: &str, value: &str) -> HarnessResult<()> {
        let legacy = self.state.lock().legacy.clone();
        let (listed, current, method, params) = match category {
            "mode" => (
                &legacy["modes"]["availableModes"],
                &legacy["modes"]["currentModeId"],
                "session/set_mode",
                wire(
                    &self.engine,
                    SetSessionModeRequest::new(self.session_id(), value.to_owned()),
                )?,
            ),
            "model" => (
                &legacy["models"]["availableModels"],
                &legacy["models"]["currentModelId"],
                "session/set_model",
                json!({"sessionId": self.session_id(), "modelId": value}),
            ),
            _ => return Ok(()),
        };
        let known = listed.as_array().is_some_and(|all| {
            all.iter()
                .any(|entry| entry["id"] == value || entry["modelId"] == value)
        });
        if !known {
            // An engine whose modes Pengby does not know was never promised
            // one, so only what the person chose is a mistake.
            return Err(HarnessError::Settings(format!(
                "{} has no {category} \"{value}\".",
                self.engine
            )));
        }
        if *current == value {
            return Ok(());
        }
        self.peer
            .call_within(CALL_LIMIT, method, params)
            .await
            .map(drop)
    }

    fn session_id(&self) -> SessionId {
        SessionId::new(self.state.lock().session.as_str())
    }

    fn begin(&self) -> HarnessResult<(Arc<Turn>, TurnEvents)> {
        let (session, offered, modes) = {
            let state = self.state.lock();
            (
                state.session.clone(),
                models(&state.settings, &state.legacy),
                modes(&self.instance, &state.settings, &state.legacy),
            )
        };
        let (turn, events) = self.turn.begin(&self.engine, Some(session.clone()))?;
        {
            let mut state = self.state.lock();
            state.prompts = 0;
            state.ending = None;
            state.usage.reset();
            state.calls.clear();
            state.speaking = false;
            state.cost.0 = state.cost.1.or(state.cost.0);
        }
        let (_, effort) = levels(&self.state.lock().settings);
        turn.emit(HarnessEvent::SessionReady {
            external_session_id: session,
            models: offered,
            modes,
            model: self.current_model().map(|(id, _)| id),
            effort,
        });
        Ok((turn, events))
    }

    /// `text` with the session's instructions before it, the first time in
    /// this process, for an agent that takes them no other way. Told again to
    /// a session taken up later, they hold there too. A command of the
    /// agent's own (`/review`) has to begin its message, so it goes as it is.
    fn briefing(&self, text: &str) -> Option<String> {
        let instructions = self.options.instructions.as_deref()?;
        let state = self.state.lock();
        let taken = is_antigravity(&self.instance) && state.agent.appends_instructions;
        if taken || state.briefed || text.trim_start().starts_with('/') {
            return None;
        }
        Some(format!(
            "<instructions>\n{}\n</instructions>\n\nFollow these instructions for this whole conversation. The message:\n\n{text}",
            instructions.trim()
        ))
    }

    /// Sends one prompt of `turn`. The turn ends when every prompt it sent
    /// has been answered: an agent that takes a second one in answers the
    /// first at once and goes on under the second.
    fn send_prompt(&self, turn: Arc<Turn>, input: &TurnInput) -> HarnessResult<()> {
        let images = self.state.lock().agent.images;
        if !input.images.is_empty() && !images {
            return Err(HarnessError::Unsupported {
                engine: self.engine.clone(),
                what: "it does not take images",
            });
        }
        let blocks = input
            .images
            .iter()
            .map(|image| {
                ContentBlock::Image(ImageContent::new(
                    image.data.as_str(),
                    image.media_type.as_str(),
                ))
            })
            .chain([ContentBlock::Text(TextContent::new(input.text.as_str()))])
            .collect();
        let request = PromptRequest::new(self.session_id(), blocks);
        // Counted before it is sent, so an answer to an earlier prompt does
        // not end the turn in between.
        self.state.lock().prompts += 1;
        let answer = wire(&self.engine, request)
            .and_then(|params| self.peer.begin("session/prompt", params));
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) => {
                self.state.lock().prompts -= 1;
                return Err(error);
            }
        };
        let me = self.me.clone();
        tokio::spawn(async move {
            let answer = answer.await;
            if let Some(session) = me.upgrade() {
                let answer = answer.unwrap_or_else(|_| Err(session.peer.process.exited_error()));
                session.prompt_answered(&turn, answer);
            }
        });
        Ok(())
    }

    fn prompt_answered(&self, turn: &Arc<Turn>, answer: HarnessResult<Value>) {
        if turn.has_ended() {
            return;
        }
        let answer = match answer {
            Ok(answer) => answer,
            Err(HarnessError::Refused {
                code: AUTH_REQUIRED,
                ..
            }) => {
                turn.fail(self.needs_sign_in().to_string(), ErrorKind::Auth);
                return;
            }
            Err(error) => {
                let kind = match &error {
                    HarnessError::Exited { .. } => ErrorKind::Exited,
                    error => ErrorKind::from_text(&error.to_string()),
                };
                turn.fail(error.to_string(), kind);
                return;
            }
        };
        let ending = match answer["stopReason"].as_str() {
            Some("cancelled") => StopReason::Cancelled,
            Some("refusal") => StopReason::Refused,
            Some("max_tokens" | "max_turn_requests") => StopReason::Limit,
            _ => StopReason::Completed,
        };
        let mut state = self.state.lock();
        let usage = turn_usage(&answer["usage"], &state);
        let usage = usage.map(|usage| state.usage.add(&usage));
        state.prompts = state.prompts.saturating_sub(1);
        state.ending = Some(ending);
        let over = state.prompts == 0;
        drop(state);
        if let Some(usage) = usage {
            turn.emit(HarnessEvent::Usage(usage));
        }
        if over {
            turn.finish(ending, None);
        }
    }

    fn update(&self, update: &Value) {
        let kind = update["sessionUpdate"].as_str().unwrap_or_default();
        let text = || content_text(&update["content"]);
        let was_speaking = {
            let mut state = self.state.lock();
            match kind {
                "config_option_update" => {
                    if let Some(settings) = update["configOptions"].as_array() {
                        state.settings.clone_from(settings);
                    }
                    return;
                }
                "current_mode_update" => {
                    state.legacy["modes"]["currentModeId"] = update["currentModeId"].clone();
                    return;
                }
                _ if state.replaying => return,
                _ => {}
            }
            std::mem::replace(&mut state.speaking, kind == "agent_message_chunk")
        };
        match kind {
            "agent_message_chunk" => {
                if let Some(turn) = self.turn.get() {
                    if !was_speaking {
                        turn.start_message();
                    }
                    turn.emit(HarnessEvent::TextDelta(text()));
                }
            }
            "agent_thought_chunk" => self.turn.emit(HarnessEvent::ReasoningDelta(text())),
            "tool_call" | "tool_call_update" => self.call_update(update),
            "plan" => {
                let entries = update["entries"].as_array().into_iter().flatten();
                self.turn.emit(HarnessEvent::PlanUpdate(
                    entries
                        .filter_map(|entry| {
                            Some(PlanStep {
                                content: entry["content"].as_str()?.to_owned(),
                                status: PlanStepStatus::from_wire(
                                    entry["status"].as_str().unwrap_or_default(),
                                ),
                            })
                        })
                        .collect(),
                ));
            }
            "usage_update" => {
                let mut state = self.state.lock();
                state.context = (
                    update["used"].as_u64().or(state.context.0),
                    update["size"].as_u64().or(state.context.1),
                );
                if update["cost"]["currency"] == "USD" {
                    state.cost.1 = update["cost"]["amount"].as_f64().or(state.cost.1);
                }
            }
            _ => {}
        }
    }

    /// Takes in what `update` says about its call and returns the whole.
    fn merge_call(&self, update: &Value) -> Call {
        let id = update["toolCallId"].as_str().unwrap_or_default();
        let mut state = self.state.lock();
        let call = state.calls.entry(id.to_owned()).or_default();
        // The specification has only a kind; some agents name the tool too.
        let named = [&update["name"], &update["_meta"]["claudeCode"]["toolName"]]
            .into_iter()
            .find_map(Value::as_str)
            .or_else(|| update["kind"].as_str().map(tool_of_kind));
        if let Some(name) = named
            && (call.raw_tool.is_empty() || call.raw_tool == "other")
        {
            name.clone_into(&mut call.raw_tool);
        }
        for input in [&update["rawInput"], &update["args"]] {
            if input.as_object().is_some_and(|input| !input.is_empty()) {
                call.input = input.clone();
                break;
            }
        }
        if let Some(locations) = update["locations"].as_array() {
            call.locations = locations
                .iter()
                .filter_map(|location| location["path"].as_str())
                .map(ToOwned::to_owned)
                .collect();
        }
        if call.locations.is_empty() {
            call.locations = input_locations(&call.input);
        }
        if let Some(content) = update["content"].as_array() {
            call.diffs = content
                .iter()
                .filter(|block| block["type"] == "diff")
                .filter_map(|block| {
                    let file = diff::shown_path(&self.options.cwd, block["path"].as_str()?);
                    let before = block["oldText"].as_str();
                    Some(diff::from_texts(&file, before, block["newText"].as_str()))
                })
                .collect();
            call.output = content_text(&update["content"]);
        }
        if call.output.is_empty() {
            call.output = raw_output(&update["rawOutput"]);
        }
        if let Some(title) = update["title"].as_str().filter(|title| !title.is_empty()) {
            call.title = shown_title(title, call);
        } else if call.title.is_empty() {
            call.title = tool_title(&call.raw_tool, &call.input);
        }
        if !call.title.is_empty() {
            call.title = diff::shown_path(&self.options.cwd, &call.title);
        }
        call.clone()
    }

    fn call_update(&self, update: &Value) {
        let Some(id) = update["toolCallId"].as_str() else {
            return;
        };
        let Some(turn) = self.turn.get() else { return };
        let started = turn.open_call(id).is_some();
        // A call that has ended stays ended, whatever is still said of it.
        if !started
            && update["sessionUpdate"] != "tool_call"
            && self.state.lock().calls.contains_key(id)
        {
            return;
        }
        let call = self.merge_call(update);
        let canonical = canonical_tool(&call.raw_tool);
        if !started {
            turn.emit(HarnessEvent::ToolStart {
                call_id: id.to_owned(),
                canonical_tool: canonical.clone(),
                raw_tool: call.raw_tool.clone(),
                title: call.title.clone(),
                input: call.input.clone(),
                locations: call.locations.clone(),
                parent_call_id: None,
            });
        }
        match update["status"].as_str() {
            Some(status @ ("completed" | "failed")) => {
                let error = (status == "failed").then(|| {
                    let first = call.output.lines().find(|line| !line.trim().is_empty());
                    first.unwrap_or("The tool failed").to_owned()
                });
                turn.emit(HarnessEvent::ToolEnd {
                    call_id: id.to_owned(),
                    canonical_tool: canonical,
                    title: call.title,
                    output: call.output,
                    diffs: if error.is_none() {
                        call.diffs
                    } else {
                        Vec::new()
                    },
                    error,
                    metadata: Value::Null,
                });
            }
            _ if started => turn.emit(HarnessEvent::ToolUpdate {
                call_id: id.to_owned(),
                title: Some(call.title),
                output: (!call.output.is_empty()).then_some(call.output),
                metadata: Value::Null,
            }),
            _ => {}
        }
    }

    fn permission(self: Arc<Self>, id: Value, params: &Value) {
        let call = self.merge_call(&params["toolCall"]);
        let options: Vec<_> = params["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(permission_option)
            .collect();
        let canonical = canonical_tool(&call.raw_tool);
        let boundary = self.options.boundary.as_ref();
        let verdict = boundary.map(|policy| policy.decide(&canonical, &call.locations));
        if verdict == Some(Verdict::Allow)
            && let Some(once) = option_of(&options, PermissionOptionKind::AllowOnce)
        {
            self.peer.reply(&id, selected(once));
            return;
        }
        let review = &params["_meta"]["antigravity"]["autoReview"];
        let reason = ["reason", "rationale", "explanation"]
            .iter()
            .find_map(|key| review[key].as_str())
            .map(ToOwned::to_owned);
        let why = reason.clone().or_else(|| match verdict {
            Some(Verdict::Ask(why)) => Some(why.to_owned()),
            _ => None,
        });
        let approval = self.state.lock().approval;
        let request = ApprovalRequest {
            id: id
                .as_str()
                .map_or_else(|| id.to_string(), ToOwned::to_owned),
            call_id: params["toolCall"]["toolCallId"]
                .as_str()
                .map(ToOwned::to_owned),
            engine_name: self.engine.clone(),
            canonical_tool: canonical,
            host_tool: host_tool(&call.raw_tool).is_some(),
            raw_tool: call.raw_tool,
            title: call.title,
            input: call.input,
            locations: call.locations,
            diffs: call.diffs,
            // Only an engine working in a mode of its own for this has let
            // things pass by itself; any other asks for all it asks for.
            override_reason: self
                .instance
                .entry
                .and_then(|entry| entry.mode_for(approval))
                .and_then(|_| override_reason(&self.engine, approval, why.as_deref())),
            reason,
            options: options.clone(),
            subagent_title: None,
        };
        tokio::spawn(async move {
            let key = request.id.clone();
            let decision = self.asks.wait(&key, self.host.approve(request)).await;
            let answer = permission_answer(decision.as_ref(), &options);
            self.peer.reply(&id, answer);
            // ACP has no answer that refuses and stops, so both are said.
            if decision.is_some_and(|decision| decision.outcome == ApprovalOutcome::Cancel) {
                let _ = self.interrupt().await;
            }
        });
    }
}

impl Incoming for Session {
    fn notification(self: Arc<Self>, method: &str, params: Value) {
        if method != "session/update" {
            return;
        }
        let ours = {
            let state = self.state.lock();
            state.session.is_empty() || params["sessionId"] == state.session.as_str()
        };
        if ours {
            self.update(&params["update"]);
        }
    }

    fn request(self: Arc<Self>, id: Value, method: &str, params: Value) {
        match method {
            "session/request_permission" => self.permission(id, &params),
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
        Some(self.state.lock().session.clone())
    }

    fn capabilities(&self) -> ThreadCapabilities {
        let state = self.state.lock();
        let mut can = self.instance.capabilities();
        let agent = &state.agent;
        can.fork_native = agent.fork;
        can.promote_to_thread = agent.load || agent.resume;
        can.host_mcp_bridge &= agent.http_mcp;
        can.steer &= agent
            .version
            .as_deref()
            .is_some_and(|version| at_least(version, [1, 5, 0]));
        can
    }

    fn pid(&self) -> u32 {
        self.peer.process.pid()
    }

    fn is_usable(&self) -> bool {
        self.peer.process.is_running()
    }

    async fn prompt(&self, mut input: TurnInput) -> HarnessResult<TurnEvents> {
        let (turn, events) = self.begin()?;
        let briefing = self.briefing(&input.text);
        let briefs = briefing.is_some();
        if let Some(text) = briefing {
            input.text = text;
        }
        if let Err(error) = self.send_prompt(turn.clone(), &input) {
            turn.finish(StopReason::Failed, None);
            return Err(error);
        }
        if briefs {
            self.state.lock().briefed = true;
        }
        Ok(events)
    }

    async fn steer(&self, message_id: &str, input: TurnInput) -> HarnessResult<()> {
        if !self.capabilities().steer {
            return Err(HarnessError::Unsupported {
                engine: self.engine.clone(),
                what: "it does not take messages while it works",
            });
        }
        let turn = self.turn.require(&self.engine)?;
        if turn.is_stopping() {
            return Err(HarnessError::Idle {
                engine: self.engine.clone(),
            });
        }
        self.send_prompt(turn.clone(), &input)?;
        turn.emit(HarnessEvent::SteerAck {
            message_id: message_id.to_owned(),
        });
        Ok(())
    }

    async fn interrupt(&self) -> HarnessResult<()> {
        let turn = self.turn.require(&self.engine)?;
        let cancel = wire(&self.engine, CancelNotification::new(self.session_id()))?;
        stop_turn(&turn, &self.asks, &self.peer.process, async {
            self.peer.notify("session/cancel", cancel)
        })
        .await;
        Ok(())
    }

    async fn compact(&self) -> HarnessResult<TurnEvents> {
        if !self.capabilities().compact {
            return Err(HarnessError::Unsupported {
                engine: self.engine.clone(),
                what: "it does not shorten conversations on request",
            });
        }
        self.prompt("/compact".into()).await
    }

    async fn rollback(&self, _first: &str, _turns: u32) -> HarnessResult<()> {
        Err(HarnessError::Unsupported {
            engine: self.engine.clone(),
            what: "its conversation cannot be rolled back",
        })
    }

    async fn adopt(&self, options: &SessionOptions) -> HarnessResult<bool> {
        let config = &self.instance.config;
        let mode = self.instance.mode(
            options.mode.as_deref().or(config.mode.as_deref()),
            options.plan,
            options.approval_mode,
        )?;
        let launch_args = mode
            .as_ref()
            .and_then(|mode| mode.known)
            .map_or(&[][..], |mode| mode.launch_args);
        {
            let mut state = self.state.lock();
            if state.launch_args != launch_args
                || options.instructions != self.options.instructions
                || options.cwd != self.options.cwd
                || options.host_mcp != self.options.host_mcp
                // Only a session opened anew goes back to the agent's own.
                || (options.effort.is_none() && state.effort.is_some())
                || (options.model.is_none() && state.model.is_some())
            {
                return Ok(false);
            }
            state.approval = options.approval_mode;
            state.mode = mode.map(|mode| mode.id).filter(|_| launch_args.is_empty());
            state.model.clone_from(&options.model);
            state.effort.clone_from(&options.effort);
            state.effort_yields = options.effort_yields;
        }
        self.apply_settings().await.map(|()| true)
    }

    async fn shutdown(&self) {
        self.asks.withdraw_all();
        if self.is_usable() && self.state.lock().agent.close {
            let close = CloseSessionRequest::new(self.session_id());
            if let Ok(params) = wire(&self.engine, close) {
                let limit = Duration::from_millis(500);
                let _ = self.peer.call_within(limit, "session/close", params).await;
            }
        }
        self.peer.process.shutdown().await;
    }
}

/// The name of the tool an ACP kind stands for, when nothing better is said.
fn tool_of_kind(kind: &str) -> &'static str {
    match kind {
        "read" => "read",
        "edit" | "delete" | "move" => "edit",
        "search" => "grep",
        "execute" => "execute",
        "fetch" => "web_fetch",
        _ => "other",
    }
}

/// An agent's title for a call, unless what the call is given says it better:
/// some write paths from odd places (`../../../tmp/x`).
fn shown_title(title: &str, call: &Call) -> String {
    if title.contains("../") {
        let better = tool_title("", &call.input);
        if !better.is_empty() {
            return better;
        }
    }
    haarness_core::redact::clip(title.lines().next().unwrap_or(title), 200)
}

/// What a tool returned, for agents that put it only here.
fn raw_output(output: &Value) -> String {
    match output {
        Value::String(text) => text.clone(),
        Value::Object(fields) if !fields.is_empty() => {
            let text = ["output", "stdout", "text", "result", "content"]
                .iter()
                .map(|key| content_text(&output[key]))
                .find(|text| !text.is_empty());
            text.unwrap_or_else(|| output.to_string())
        }
        _ => String::new(),
    }
}

fn permission_option(option: &Value) -> Option<PermissionOptionInfo> {
    let id = option["optionId"].as_str()?;
    Some(PermissionOptionInfo {
        id: id.to_owned(),
        label: option["name"].as_str().unwrap_or(id).to_owned(),
        kind: match option["kind"].as_str() {
            Some("allow_once") => PermissionOptionKind::AllowOnce,
            Some("allow_always") => PermissionOptionKind::AllowAlways,
            Some("reject_once") => PermissionOptionKind::RejectOnce,
            Some("reject_always") => PermissionOptionKind::RejectAlways,
            _ => PermissionOptionKind::Other,
        },
        description: None,
    })
}

fn option_of(options: &[PermissionOptionInfo], kind: PermissionOptionKind) -> Option<&str> {
    options
        .iter()
        .find(|option| option.kind == kind)
        .map(|option| option.id.as_str())
}

fn selected(id: &str) -> Value {
    let outcome = SelectedPermissionOutcome::new(id.to_owned());
    let answer = RequestPermissionResponse::new(RequestPermissionOutcome::Selected(outcome));
    serde_json::to_value(answer).unwrap_or_default()
}

/// The answer for a decision; `None` is a request that was withdrawn. What
/// the agent did not offer is never sent, and an allowance it has no answer
/// for is refused.
fn permission_answer(
    decision: Option<&ApprovalDecision>,
    options: &[PermissionOptionInfo],
) -> Value {
    use PermissionOptionKind::{AllowAlways, AllowOnce, RejectAlways, RejectOnce};
    let first =
        |kinds: &[PermissionOptionKind]| kinds.iter().find_map(|kind| option_of(options, *kind));
    let refuse = || first(&[RejectOnce, RejectAlways]);
    let chosen = match decision.map(|decision| &decision.outcome) {
        Some(ApprovalOutcome::AllowOnce) => first(&[AllowOnce]).or_else(refuse),
        Some(ApprovalOutcome::AllowAlways) => first(&[AllowAlways, AllowOnce]).or_else(refuse),
        Some(ApprovalOutcome::Reject) => refuse(),
        Some(ApprovalOutcome::Choice(id)) => options
            .iter()
            .find(|option| option.id == *id)
            .map(|option| option.id.as_str())
            .or_else(refuse),
        Some(ApprovalOutcome::Cancel) | None => None,
    };
    match chosen {
        Some(id) => selected(id),
        None => serde_json::to_value(RequestPermissionResponse::new(
            RequestPermissionOutcome::Cancelled,
        ))
        .unwrap_or_default(),
    }
}

/// The setting for `category`, which agents mark by category or by id.
fn find_setting<'a>(settings: &'a [Value], category: &str) -> Option<&'a Value> {
    let by = |key: &str| settings.iter().find(|setting| setting[key] == category);
    by("category").or_else(|| by("id"))
}

/// A setting's values: id, name and description. They may come in groups.
fn choices(setting: &Value) -> Vec<(String, String, Option<String>)> {
    let options = setting["options"].as_array().into_iter().flatten();
    options
        .flat_map(|option| match option["options"].as_array() {
            Some(group) => group.iter().collect(),
            None => vec![option],
        })
        .filter_map(|option| {
            let id = option["value"].as_str()?.to_owned();
            Some((
                option["name"].as_str().unwrap_or(&id).to_owned(),
                option["description"].as_str().map(ToOwned::to_owned),
                id,
            ))
        })
        .map(|(name, description, id)| (id, name, description))
        .collect()
}

/// The reasoning levels of the current model, and the one that is set.
fn levels(settings: &[Value]) -> (Vec<String>, Option<String>) {
    let Some(setting) = find_setting(settings, "thought_level") else {
        return (Vec::new(), None);
    };
    (
        choices(setting).into_iter().map(|(id, ..)| id).collect(),
        setting["currentValue"].as_str().map(ToOwned::to_owned),
    )
}

fn models(settings: &[Value], legacy: &Value) -> Vec<EngineModelOption> {
    let text = |value: &Value| value.as_str().map(ToOwned::to_owned);
    if let Some(setting) = find_setting(settings, "model") {
        let (efforts, effort) = levels(settings);
        return choices(setting)
            .into_iter()
            .map(|(id, name, description)| EngineModelOption {
                reasoning_efforts: efforts.clone(),
                default_reasoning_effort: effort
                    .clone()
                    .filter(|_| setting["currentValue"] == id.as_str()),
                id,
                name,
                description,
                ..EngineModelOption::default()
            })
            .collect();
    }
    let listed = legacy["models"]["availableModels"]
        .as_array()
        .into_iter()
        .flatten();
    listed
        .filter_map(|model| {
            let id = text(&model["modelId"])?;
            Some(EngineModelOption {
                name: text(&model["name"]).unwrap_or_else(|| id.clone()),
                id,
                description: text(&model["description"]),
                ..EngineModelOption::default()
            })
        })
        .collect()
}

/// The modes to offer: the catalog's where Pengby knows the engine, else
/// what the agent lists.
fn modes(instance: &EngineInstance, settings: &[Value], legacy: &Value) -> Vec<EngineModeOption> {
    let known = instance.entry.map_or(&[][..], |entry| entry.default_modes);
    if !known.is_empty() {
        return known.iter().map(crate::catalog::Mode::option).collect();
    }
    let option = |(id, name, description)| EngineModeOption {
        id,
        name,
        description,
        approval_mode: None,
    };
    if let Some(setting) = find_setting(settings, "mode") {
        return choices(setting).into_iter().map(option).collect();
    }
    let listed = legacy["modes"]["availableModes"]
        .as_array()
        .into_iter()
        .flatten();
    listed
        .filter_map(|mode| {
            let id = mode["id"].as_str()?.to_owned();
            let name = mode["name"].as_str().unwrap_or(&id).to_owned();
            let description = mode["description"].as_str().map(ToOwned::to_owned);
            Some(option((id, name, description)))
        })
        .collect()
}

fn turn_usage(usage: &Value, state: &State) -> Option<HarnessUsage> {
    let (context_tokens, context_window) = state.context;
    let cost_usd = match state.cost {
        (before, Some(now)) => Some((now - before.unwrap_or_default()).max(0.0)),
        _ => None,
    };
    if !usage.is_object() && context_tokens.is_none() && cost_usd.is_none() {
        return None;
    }
    let count = |key: &str| usage[key].as_u64().unwrap_or_default();
    let (read, write) = (count("cachedReadTokens"), count("cachedWriteTokens"));
    Some(HarnessUsage {
        input_tokens: count("inputTokens") + read + write,
        output_tokens: count("outputTokens"),
        cache_read_tokens: read,
        cache_write_tokens: write,
        cost_usd,
        billing_kind: UsageBillingKind::Unknown,
        model: find_setting(&state.settings, "model")
            .and_then(|setting| setting["currentValue"].as_str())
            .map(ToOwned::to_owned),
        context_tokens,
        context_window,
    })
}

/// Reads what `agy usage` prints: a line for each limit with the models it
/// is for, its name, what is left, and when it is full again.
pub fn parse_antigravity_usage(printed: &str) -> Vec<EngineQuotaWindow> {
    printed
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t').map(str::trim);
            let (models, limit) = (fields.next()?, fields.next()?);
            let left: f64 = fields.next()?.strip_suffix('%')?.trim().parse().ok()?;
            let name = limit.strip_suffix("Remaining").unwrap_or(limit).trim();
            let lower = name.to_lowercase();
            Some(EngineQuotaWindow {
                id: format!("{models} {name}")
                    .to_lowercase()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join("-"),
                label: format!("{models}: {name}"),
                used_percent: (100.0 - left).clamp(0.0, 100.0),
                window_minutes: if lower.contains("weekly") {
                    Some(7 * 24 * 60)
                } else if lower.contains("five hour") {
                    Some(5 * 60)
                } else {
                    None
                },
                resets_at: fields
                    .next()
                    .and_then(|time| time.parse::<DateTime<Utc>>().ok()),
            })
        })
        .collect()
}

/// Whether what a session answered with names models, modes or any setting.
fn tells_settings(opened: &Value) -> bool {
    let some = |list: &Value| list.as_array().is_some_and(|list| !list.is_empty());
    some(&opened["configOptions"])
        || some(&opened["models"]["availableModels"])
        || some(&opened["modes"]["availableModes"])
}

/// Opens the session a probe reads: the one the last probe opened, where the
/// agent can go back to it, and a new one only when there is none. An agent
/// without that session any more (a person deleted it) refuses it, and gets
/// a new one in its place.
async fn open_to_look(
    peer: &Peer,
    instance: &EngineInstance,
    agent: &Agent,
    cwd: &Path,
    sessions: &ProbeSessions,
) -> HarnessResult<Value> {
    let returns = agent.resume || agent.load;
    if let Some(last) = sessions.get(instance).filter(|_| returns) {
        let id = SessionId::new(last.session.as_str());
        let (method, request) = if agent.resume {
            let request = ResumeSessionRequest::new(id, cwd);
            ("session/resume", wire(&instance.name, request)?)
        } else {
            let request = LoadSessionRequest::new(id, cwd);
            ("session/load", wire(&instance.name, request)?)
        };
        match peer.call(method, request).await {
            Ok(mut opened) if tells_settings(&opened) || !last.told_settings => {
                opened["sessionId"] = json!(last.session);
                return Ok(opened);
            }
            Ok(_) => {}
            Err(HarnessError::Refused { code, message }) if code != AUTH_REQUIRED => {
                tracing::debug!(engine = instance.id, message, "its probe session is gone");
            }
            // Signed out, or not answering: another session would not help.
            Err(error) => return Err(error),
        }
    }
    let request = wire(&instance.name, NewSessionRequest::new(cwd))?;
    let opened = peer.call("session/new", request).await?;
    if let Some(id) = opened["sessionId"].as_str().filter(|_| returns) {
        let session = ProbeSession {
            session: id.to_owned(),
            told_settings: tells_settings(&opened),
        };
        sessions.set(instance, session);
    }
    Ok(opened)
}

/// The levels of each of `models`. An agent tells those of the current one
/// only, so the session is set to each in turn and back. Without a message,
/// Antigravity keeps nothing of that.
async fn read_levels(
    peer: &Peer,
    instance: &EngineInstance,
    session: &str,
    settings: &[Value],
    mut models: Vec<EngineModelOption>,
) -> HarnessResult<Vec<EngineModelOption>> {
    let Some(setting) = find_setting(settings, "model") else {
        return Ok(models);
    };
    let Some(current) = setting["currentValue"].as_str() else {
        return Ok(models);
    };
    let id = setting["id"].as_str().unwrap_or("model");
    let select = async |model: &str| {
        let request = SetSessionConfigOptionRequest::new(
            SessionId::new(session),
            id.to_owned(),
            SessionConfigOptionValue::value_id(model.to_owned()),
        );
        peer.call("session/set_config_option", wire(&instance.name, request)?)
            .await
    };
    let mut read = Ok(());
    for model in models.iter_mut().filter(|model| model.id != current) {
        match select(&model.id).await {
            Ok(answer) => {
                let told = answer["configOptions"].as_array();
                (model.reasoning_efforts, model.default_reasoning_effort) =
                    levels(told.map_or(&[], Vec::as_slice));
            }
            Err(error) => {
                read = Err(error);
                break;
            }
        }
    }
    select(current).await?;
    read.map(|()| models)
}

/// Reads models, modes and sign-in from a session in an empty folder that is
/// given nothing to do and closed again. Every probe of an engine uses the
/// same one ([`open_to_look`]).
pub(crate) async fn probe(
    instance: &EngineInstance,
    program: &Path,
    cwd: &Path,
    observer: Arc<dyn ProcessObserver>,
    sessions: &ProbeSessions,
) -> HarnessResult<Probed> {
    struct Quiet(Arc<Peer>);
    impl Incoming for Quiet {
        fn notification(self: Arc<Self>, _method: &str, _params: Value) {}
        fn request(self: Arc<Self>, id: Value, _method: &str, _params: Value) {
            self.0.refuse(&id, -32601, "Pengby is only looking");
        }
        fn closed(self: Arc<Self>) {}
    }
    let turn = sessions.turn(instance);
    let _turn = turn.lock().await;
    let launch = instance.launch(program.to_path_buf(), cwd, [])?;
    let (process, messages) = Supervised::spawn(&launch, observer)?;
    let peer = Peer::new(process, true);
    let quiet = Arc::new(Quiet(peer.clone()));
    peer.listen(messages, &quiet);
    let agent = initialize(&peer, START_LIMIT).await?;
    let opened = open_to_look(&peer, instance, &agent, cwd, sessions).await;
    let (status, opened) = match opened {
        Ok(opened) => (EngineAuthStatus::Authenticated, opened),
        Err(HarnessError::Refused {
            code: AUTH_REQUIRED,
            ..
        }) => (EngineAuthStatus::SignedOut, Value::Null),
        Err(error) => {
            peer.process.terminate().await;
            return Err(error);
        }
    };
    let settings = opened["configOptions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut offered = models(&settings, &opened);
    let mut levels_guessed = offered
        .iter()
        .any(|model| !model.reasoning_efforts.is_empty());
    if is_antigravity(instance)
        && let Some(id) = opened["sessionId"].as_str()
        && let Ok(told) = read_levels(&peer, instance, id, &settings, offered.clone()).await
    {
        offered = told;
        levels_guessed = false;
    }
    if let Some(id) = opened["sessionId"].as_str().filter(|_| agent.close) {
        let close = CloseSessionRequest::new(SessionId::new(id));
        let _ = peer
            .call("session/close", wire(&instance.name, close)?)
            .await;
    }
    peer.process.shutdown().await;
    let current = |category: &str| {
        find_setting(&settings, category)
            .and_then(|setting| setting["currentValue"].as_str())
            .map(ToOwned::to_owned)
    };
    let mut can = instance.capabilities();
    can.fork_native = agent.fork;
    can.promote_to_thread = agent.load || agent.resume;
    can.host_mcp_bridge &= agent.http_mcp;
    can.steer &= agent
        .version
        .as_deref()
        .is_some_and(|version| at_least(version, [1, 5, 0]));
    Ok(Probed {
        version: agent.version.clone(),
        auth: EngineAuthInfo {
            status,
            methods: agent.auth_methods(),
            ..EngineAuthInfo::default()
        },
        models: offered,
        levels_guessed,
        takes_unlisted: false,
        default_model: current("model").or_else(|| {
            opened["models"]["currentModelId"]
                .as_str()
                .map(ToOwned::to_owned)
        }),
        modes: modes(instance, &settings, &opened),
        default_mode: current("mode").or_else(|| {
            opened["modes"]["currentModeId"]
                .as_str()
                .map(ToOwned::to_owned)
        }),
        quotas: Vec::new(),
        capabilities: Some(can),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number() {
        for (version, enough) in [
            ("1.5.0", true),
            ("1.10.2", true),
            ("v2.0", true),
            ("1.5.0-beta", true),
            ("1.4.9", false),
            ("0.9", false),
            ("", false),
        ] {
            assert_eq!(at_least(version, [1, 5, 0]), enough, "{version}");
        }
    }

    #[test]
    fn a_decision_becomes_an_answer_the_agent_offered() {
        let options: Vec<_> = [
            json!({"optionId": "a", "name": "Erlauben", "kind": "allow_once"}),
            json!({"optionId": "d", "name": "Ablehnen", "kind": "reject_once"}),
        ]
        .iter()
        .filter_map(permission_option)
        .collect();
        assert_eq!(options[0].label, "Erlauben");
        let answer = |outcome: Option<ApprovalOutcome>| {
            let decision = outcome.map(ApprovalDecision::from);
            permission_answer(decision.as_ref(), &options)["outcome"].clone()
        };
        let chose = |id: &str| json!({"outcome": "selected", "optionId": id});
        assert_eq!(answer(Some(ApprovalOutcome::AllowOnce)), chose("a"));
        // Without a lasting answer on offer, it is allowed this once.
        assert_eq!(answer(Some(ApprovalOutcome::AllowAlways)), chose("a"));
        assert_eq!(answer(Some(ApprovalOutcome::Reject)), chose("d"));
        assert_eq!(
            answer(Some(ApprovalOutcome::Choice("x".into()))),
            chose("d")
        );
        assert_eq!(answer(None), json!({"outcome": "cancelled"}));
        assert_eq!(
            answer(Some(ApprovalOutcome::Cancel)),
            json!({"outcome": "cancelled"})
        );
        // Only "always" on offer is more than was allowed.
        let always: Vec<_> = [json!({"optionId": "w", "name": "Always", "kind": "allow_always"})]
            .iter()
            .filter_map(permission_option)
            .collect();
        let once = ApprovalOutcome::AllowOnce.into();
        assert_eq!(
            permission_answer(Some(&once), &always)["outcome"]["outcome"],
            "cancelled"
        );
    }

    #[test]
    fn antigravity_says_what_is_left_and_this_what_is_used() {
        let quotas = parse_antigravity_usage(
            "Checking…\nGemini Models\tWeekly Limit Remaining\t92%\t2027-01-03T01:36:41Z\n\
             Claude and GPT models\tFive Hour Limit Remaining\t100%\t\nbroken\tline\n",
        );
        assert_eq!(quotas.len(), 2);
        assert_eq!(quotas[0].label, "Gemini Models: Weekly Limit");
        assert_eq!(quotas[0].id, "gemini-models-weekly-limit");
        assert!((quotas[0].used_percent - 8.0).abs() < f64::EPSILON);
        assert_eq!(quotas[0].window_minutes, Some(10_080));
        assert!(quotas[0].resets_at.is_some());
        assert_eq!(quotas[1].window_minutes, Some(300));
        assert!(quotas[1].resets_at.is_none());
    }

    #[test]
    fn a_sign_in_is_only_started_where_there_is_no_choice() {
        let with = |methods: Value| {
            let agent = Agent::read(&json!({"authMethods": methods}));
            let method = agent.sign_in_with(|name| name == "SET_KEY");
            method.map(ToOwned::to_owned)
        };
        let own = json!({"id": "own", "name": "Sign in"});
        let key = |name: &str| {
            json!({"id": name, "name": "Key", "type": "env_var",
                   "vars": [{"name": name}, {"name": "REGION", "optional": true}]})
        };
        assert_eq!(with(json!([own])).as_deref(), Some("own"));
        assert_eq!(with(json!([own, key("OTHER_KEY")])).as_deref(), Some("own"));
        assert_eq!(
            with(json!([own, key("SET_KEY")])).as_deref(),
            Some("SET_KEY")
        );
        assert_eq!(with(json!([own, {"id": "two", "name": "Two"}])), None);
        assert_eq!(with(json!([key("OTHER_KEY")])), None);
        assert_eq!(
            with(json!([{"id": "t", "name": "T", "type": "terminal"}])),
            None
        );
        assert_eq!(with(json!([])), None);
    }

    #[test]
    fn settings_are_read_in_groups_and_in_the_older_form() {
        let grouped = json!({"id": "m", "category": "model", "options": [
            {"name": "Fast", "options": [{"value": "a", "name": "A"}]},
            {"value": "b"}
        ]});
        let read = models(std::slice::from_ref(&grouped), &Value::Null);
        let ids: Vec<_> = read
            .iter()
            .map(|model| (model.id.as_str(), model.name.as_str()))
            .collect();
        assert_eq!(ids, [("a", "A"), ("b", "b")]);
        let legacy = json!({"models": {"availableModels": [{"modelId": "x", "name": "X"}]}});
        assert_eq!(models(&[], &legacy)[0].name, "X");
    }

    /// The hand-read shapes are those of the protocol's own types.
    #[test]
    fn the_shapes_read_here_are_the_published_ones() {
        use agent_client_protocol::schema::v1::{SessionNotification, SessionUpdate};
        let note = json!({"sessionId": "s", "update": {
            "sessionUpdate": "tool_call", "toolCallId": "1", "title": "Edit", "kind": "edit",
            "status": "in_progress", "locations": [{"path": "/w/a"}],
            "content": [{"type": "diff", "path": "/w/a", "oldText": "a", "newText": "b"}]
        }});
        let typed: SessionNotification = serde_json::from_value(note.clone()).unwrap();
        assert!(matches!(typed.update, SessionUpdate::ToolCall(_)));
        let again = serde_json::to_value(typed).unwrap();
        for key in ["toolCallId", "locations", "content"] {
            assert_eq!(again["update"][key], note["update"][key], "{key}");
        }
    }
}
