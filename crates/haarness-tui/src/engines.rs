//! The other coding agents a server can run ("external engines"), as this
//! client knows them: what the server lists (`GET /v1/engines`), what each
//! chat can do (`Thread.capabilities`), and the dialogs that pick one, hand a
//! chat over and set one up. No rule here, or anywhere in this crate, asks
//! for an engine by name: one the server learns tomorrow behaves as its own
//! description says. A server without `engines.v1` (an older one, a Cloud
//! Workspace) lists none, and then nothing of this shows.

use std::collections::HashMap;

use anyhow::{Context as _, Result, ensure};
use chrono::{DateTime, Utc};
use haarness_protocol::{
    ApprovalMode, CreateEngineRequest, ENGINES_CAPABILITY, EngineAuthMethod, EngineAuthMethodKind,
    EngineAuthStatus, EngineInfo, EngineInstanceConfig, EngineProtocol, EngineQuotaWindow,
    EngineRef, EventEnvelope, HandoffMode, HandoffThreadRequest, ManagementEntry, ManagementField,
    ManagementView, PtyCreateRequest, PtyId, Thread, ThreadCapabilities, ThreadId,
    UpdateEngineRequest, UpdateThreadRequest,
};
use serde_json::{Value, json};

use crate::api::ApiClient;
use crate::escapes::spelled_out;
use crate::locale::Language;
use crate::state::{App, OptionEntry, OptionsKind, Overlay};

/// The model a chat names while its engine picks one itself.
pub(crate) const ENGINE_CHOICE: &str = "default";
/// The management resource behind `/engines`.
pub(crate) const RESOURCE: &str = "engines";
/// The one agent besides `build` an engine can stand in for, when it has a
/// mode of that name.
const PLAN: &str = "plan";
const BUILD: &str = "build";
/// Starts a model picker's value for an engine's model, apart from
/// `provider/model`.
const PICK: &str = "engine:";
/// Starts the `@` list's row for an engine.
pub(crate) const MENTION: &str = "engine://";

/// What the TUI keeps of external engines.
#[derive(Default)]
pub struct Engines {
    pub list: Vec<EngineInfo>,
    /// The allowance each chat ran into last.
    limits: HashMap<ThreadId, EngineLimit>,
    /// Where answers read off the event loop go; none in tests, which read
    /// them in place.
    pub(crate) sender: Option<tokio::sync::mpsc::Sender<Update>>,
    /// The terminal a sign-in runs in, and the engine it is for.
    signing_in: Option<(PtyId, String)>,
    /// The engine asked again because its sign-in ended.
    checking: Option<String>,
    /// The change of engine waiting for the person to choose how.
    switch: Option<Switch>,
}

/// What came back from the server off the event loop.
pub(crate) enum Update {
    Listed(Vec<EngineInfo>),
    Asked(Box<EngineInfo>),
    Failed { id: String, error: String },
}

/// A limit an engine reported in a chat, in its own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineLimit {
    engine_id: String,
    engine_name: String,
    message: String,
    reset_at: Option<DateTime<Utc>>,
}

/// A chat about to change engines.
#[derive(Debug, Clone)]
struct Switch {
    thread: ThreadId,
    target: EngineRef,
    name: String,
    provider: Option<String>,
    model: Option<String>,
    /// The agent to go on with there; none leaves it to the server.
    agent: Option<String>,
}

/// The external engine `thread` runs on, by id; none for Pengby itself.
#[must_use]
pub fn engine_of(thread: &Thread) -> Option<&str> {
    thread.engine.as_deref().and_then(EngineRef::instance_id)
}

/// Whether something can answer in `thread`: its engine, which signs in by
/// itself and says so in the chat when it must, or a provider with a key.
pub(crate) fn can_answer(thread: &Thread, providers: &[haarness_protocol::ProviderInfo]) -> bool {
    engine_of(thread).is_some()
        || providers
            .iter()
            .any(|provider| provider.id == thread.provider && provider.authenticated)
}

fn engine_ref(engine: &EngineInfo) -> EngineRef {
    EngineRef::External {
        instance_id: engine.id.clone(),
        driver_id: engine.driver_id.clone(),
    }
}

/// An engine's model as a value of the model picker.
pub(crate) fn pick_value(engine: &str, model: &str) -> String {
    format!("{PICK}{engine}/{model}")
}

/// The engine and model a value of the model picker names.
pub(crate) fn parse_pick(value: &str) -> Option<(&str, &str)> {
    value
        .strip_prefix(PICK)?
        .split_once('/')
        .filter(|(engine, model)| !engine.is_empty() && !model.is_empty())
}

const fn usable(engine: &EngineInfo) -> bool {
    engine.enabled && engine.available
}

/// Whether Pengby's agent `id` can stand for something in a chat on `engine`.
/// An engine without Pengby's agents is one agent of its own, which can also
/// plan when it has a mode for that.
pub(crate) fn takes_agent(engine: &EngineInfo, id: &str) -> bool {
    engine.capabilities.custom_agents
        || (matches!(id, BUILD | PLAN) && engine.modes.iter().any(|mode| mode.id == PLAN))
}

/// The model of `engine` a chat on `model` runs, as far as it is known: which
/// one the engine picks itself is not told once the person set another for
/// new chats.
fn model_run<'a>(engine: &'a EngineInfo, model: &'a str) -> Option<&'a str> {
    match (model, &engine.model) {
        ("" | ENGINE_CHOICE, None) => engine.default_model.as_deref(),
        ("" | ENGINE_CHOICE, Some(_)) => Some(ENGINE_CHOICE),
        (model, _) => Some(model),
    }
}

/// The efforts `engine` takes with `model`; with none named, every one that
/// any of its models takes, in the order they are listed.
fn efforts_of<'a>(engine: &'a EngineInfo, model: Option<&str>) -> Vec<&'a str> {
    let mut efforts: Vec<&str> = Vec::new();
    for option in &engine.models {
        if model.is_none_or(|model| option.id == model) {
            for effort in &option.reasoning_efforts {
                if !efforts.contains(&effort.as_str()) {
                    efforts.push(effort);
                }
            }
        }
    }
    efforts
}

/// The allowance closest to its end.
fn tightest_quota(engine: &EngineInfo) -> Option<&EngineQuotaWindow> {
    engine
        .quotas
        .iter()
        .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent))
}

fn quota_words(quota: &EngineQuotaWindow, language: Language) -> String {
    let percent = quota.used_percent.clamp(0.0, 100.0).round();
    let used = language.format("{percent}% used", &[("percent", &format!("{percent:.0}"))]);
    format!("{} {used}", spelled_out(&quota.label))
}

/// What an engine's sign-in, program and allowance amount to, in a few
/// words: a problem first, and nothing where nothing is known.
fn state_words(engine: &EngineInfo, language: Language) -> Vec<String> {
    let mut words = Vec::new();
    if engine.auth_status == EngineAuthStatus::SignedOut {
        words.push(language.text("Sign in needed").to_owned());
    } else if engine.error.is_some() || engine.auth_status == EngineAuthStatus::Error {
        words.push(language.text("Does not respond").to_owned());
    } else if engine.auth_status == EngineAuthStatus::Authenticated {
        words.push(language.text("Signed in").to_owned());
    }
    if let Some(version) = version_words(engine) {
        words.push(version);
    }
    if let Some(quota) = tightest_quota(engine) {
        words.push(quota_words(quota, language));
    }
    words
}

fn version_words(engine: &EngineInfo) -> Option<String> {
    let version = engine.version.as_deref()?.trim();
    let bare = version.strip_prefix('v').unwrap_or(version);
    bare.starts_with(|first: char| first.is_ascii_digit())
        .then(|| format!("v{}", spelled_out(bare)))
}

/// The command an install hint gives after its colon ("Install it with:
/// …"), or the page it points to; its words when it has neither.
fn install_step(hint: &str) -> &str {
    if let Some((_, command)) = hint.split_once(": ")
        && !command.trim().is_empty()
    {
        return command.trim();
    }
    hint.find("https://")
        .or_else(|| hint.find("http://"))
        .and_then(|at| hint[at..].split_whitespace().next())
        .map_or(hint, |url| url.trim_end_matches(['.', ',', ';', ')']))
}

/// Ids the server keeps for itself.
const RESERVED: [&str; 4] = ["native", "pengby", "custom", "registry"];

/// An id for a program the person names: its words in lower case, joined by
/// dashes, and not one already taken.
fn id_for(name: &str, taken: &[EngineInfo]) -> String {
    let mut base = String::new();
    for character in name.to_lowercase().chars() {
        if character.is_ascii_alphanumeric() {
            base.push(character);
        } else if !base.is_empty() && !base.ends_with('-') {
            base.push('-');
        }
    }
    base.truncate(56);
    let base = match base.trim_end_matches('-') {
        "" => "engine",
        base => base,
    };
    let free = |id: &str| !RESERVED.contains(&id) && !taken.iter().any(|engine| engine.id == id);
    if free(base) {
        return base.to_owned();
    }
    // One of these is free: there are more than there are ids to avoid.
    (2..=taken.len() + RESERVED.len() + 2)
        .map(|number| format!("{base}-{number}"))
        .find(|id| free(id))
        .unwrap_or_default()
}

/// A command as typed on one line, in its words: split at spaces, with
/// quotes keeping a phrase whole and a backslash the next character.
fn split_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut characters = line.chars().peekable();
    while let Some(character) = characters.next() {
        match quote {
            Some(open) if character == open => quote = None,
            Some('"')
                if character == '\\'
                    && characters
                        .peek()
                        .is_some_and(|next| matches!(next, '"' | '\\')) =>
            {
                word.get_or_insert_default().extend(characters.next());
            }
            None if matches!(character, '\'' | '"') => {
                quote = Some(character);
                word.get_or_insert_default();
            }
            None if character == '\\' && characters.peek().is_some() => {
                word.get_or_insert_default().extend(characters.next());
            }
            None if character.is_whitespace() => words.extend(word.take()),
            _ => word.get_or_insert_default().push(character),
        }
    }
    words.extend(word);
    words
}

/// The sign-in an engine runs in a terminal, if it has one.
fn terminal_sign_in(engine: &EngineInfo) -> Option<&EngineAuthMethod> {
    engine
        .auth_methods
        .iter()
        .find(|method| method.kind == EngineAuthMethodKind::Terminal && method.command.is_some())
}

/// What to start for an engine's sign-in. The engine's own command signs in
/// the account its program finds by itself, and it is started from where
/// Pengby found it, which a shell may not know. An entry with a folder of its
/// own is another account: `pengby` knows how to point the engine at it.
fn sign_in_command(
    engine: &EngineInfo,
    method: &EngineAuthMethod,
    pengby: String,
) -> (String, Vec<String>) {
    if engine.config_dir.is_some() {
        let args = ["engines", "login", engine.id.as_str()];
        return (pengby, args.map(str::to_owned).to_vec());
    }
    let mut words = split_words(method.command.as_deref().unwrap_or_default());
    let program = if words.is_empty() {
        String::new()
    } else {
        words.remove(0)
    };
    (engine.binary.clone().unwrap_or(program), words)
}

/// `engine` as the server lists it now, with what it last said of itself
/// while it waits to be asked again: a changed setting makes the server
/// forget its models, account and allowances, and lists that empty and fill
/// again only flicker. Another program or account starts with nothing.
fn keep_answers(before: Option<&EngineInfo>, mut engine: EngineInfo) -> EngineInfo {
    let Some(before) = before.filter(|before| {
        engine.models.is_empty()
            && !before.models.is_empty()
            && engine.available
            && before.driver_id == engine.driver_id
            && before.binary == engine.binary
            && before.config_dir == engine.config_dir
    }) else {
        return engine;
    };
    engine.models.clone_from(&before.models);
    engine.modes.clone_from(&before.modes);
    engine.quotas.clone_from(&before.quotas);
    engine.auth_status = before.auth_status;
    engine.auth_methods.clone_from(&before.auth_methods);
    engine.version = engine.version.or_else(|| before.version.clone());
    engine
}

pub(crate) const fn mode_name(mode: ApprovalMode) -> &'static str {
    match mode {
        ApprovalMode::Review => "Review",
        ApprovalMode::Auto => "Auto",
        ApprovalMode::Yolo => "Yolo",
    }
}

/// When a limit is over, on this computer's clock: the time today, or the
/// day too when it is another one.
fn reset_words(at: DateTime<Utc>, language: Language) -> String {
    let local = at.with_timezone(&chrono::Local);
    let time = if local.date_naive() == chrono::Local::now().date_naive() {
        local.format("%H:%M").to_string()
    } else {
        local.format("%b %-d %H:%M").to_string()
    };
    language.format("resets {time}", &[("time", &time)])
}

impl EngineLimit {
    fn read(payload: &Value) -> Option<Self> {
        let text = |key: &str| {
            payload[key]
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        let engine_id = text("engineId")?;
        Some(Self {
            engine_name: text("engineName").unwrap_or_else(|| engine_id.clone()),
            message: text("message")?,
            reset_at: payload["resetAt"]
                .as_str()
                .and_then(|value| value.parse().ok()),
            engine_id,
        })
    }

    pub(crate) fn engine(&self) -> String {
        spelled_out(&self.engine_name)
    }

    /// What the engine said, in one line.
    pub(crate) fn said(&self) -> String {
        spelled_out(
            &self
                .message
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
        )
    }

    /// When it is over, if the engine said.
    pub(crate) fn resets(&self, language: Language) -> Option<String> {
        self.reset_at.map(|at| reset_words(at, language))
    }
}

fn entry(
    label: impl Into<String>,
    description: impl Into<String>,
    request: Value,
) -> ManagementEntry {
    ManagementEntry {
        label: label.into(),
        description: description.into(),
        request,
        confirm: None,
        icon: None,
    }
}

fn field(key: &str, label: &str, value: &str) -> ManagementField {
    ManagementField {
        key: key.into(),
        label: label.into(),
        value: value.into(),
        required: true,
        secret: false,
        choices: Vec::new(),
    }
}

/// What the open chat runs on and can do.
impl App {
    /// Whether the server can run external engines at all.
    fn serves_engines(&self) -> bool {
        self.server_info.as_ref().is_some_and(|info| {
            info.capabilities
                .iter()
                .any(|capability| capability == ENGINES_CAPABILITY)
        })
    }

    pub(crate) fn engine(&self, id: &str) -> Option<&EngineInfo> {
        self.engines.list.iter().find(|engine| engine.id == id)
    }

    /// The listed engine the open chat runs on. A chat can outlive its
    /// engine's entry.
    fn chat_engine(&self) -> Option<&EngineInfo> {
        self.engine(engine_of(&self.thread)?)
    }

    /// The name of the engine `thread` runs on; none for Pengby itself.
    pub(crate) fn engine_name_of(&self, thread: &Thread) -> Option<String> {
        let id = engine_of(thread)?;
        Some(spelled_out(
            self.engine(id).map_or(id, |engine| &engine.name),
        ))
    }

    /// The name of the engine the open chat runs on; none for Pengby itself.
    pub(crate) fn chat_engine_name(&self) -> Option<String> {
        self.engine_name_of(&self.thread)
    }

    /// What the open chat can do: its own word, else its engine's, else all
    /// that Pengby's own chats can.
    pub(crate) fn capabilities(&self) -> ThreadCapabilities {
        let mut able = match (&self.thread.capabilities, engine_of(&self.thread)) {
            (Some(able), _) => able.as_ref().clone(),
            (None, None) => ThreadCapabilities::native(),
            (None, Some(_)) => self
                .chat_engine()
                .map(|engine| engine.capabilities.clone())
                .unwrap_or_default(),
        };
        // A chat always has a mode, and Review is the one that promises
        // nothing.
        if able.approval_modes.is_empty() {
            able.approval_modes.push(ApprovalMode::Review);
        }
        able
    }

    /// Whether agent `id` can answer in the open chat.
    pub(crate) fn agent_answers_here(&self, id: &str) -> bool {
        let here = engine_of(&self.thread);
        if let Some(theirs) = self.agent_engine(id) {
            // The chat's own agent stays when the chat moves to another
            // account of its engine.
            return here == Some(theirs)
                || self.thread.agent == id
                    && self.engine(theirs).zip(self.chat_engine()).is_some_and(
                        |(theirs, here)| theirs.continuation_group == here.continuation_group,
                    );
        }
        here.is_none()
            || self.capabilities().custom_agents
            || self
                .chat_engine()
                .is_some_and(|engine| takes_agent(engine, id))
    }

    /// The external engine agent `id` is set to run on, by id; none for an
    /// agent of Pengby's own.
    pub(crate) fn agent_engine(&self, id: &str) -> Option<&str> {
        self.agents
            .iter()
            .find(|agent| agent.id == id)?
            .external_engine()
    }

    /// Whether agent `id` can be chosen in the open chat: it answers here, or
    /// brings the chat to the engine it runs on.
    pub(crate) fn offers_agent(&self, id: &str) -> bool {
        self.agent_answers_here(id) || self.agent_engine(id).is_some()
    }

    /// The name of the engine agent `id` runs on, and why no chat can run
    /// there now, in a word or two.
    pub(crate) fn agent_engine_label(&self, id: &str) -> Option<String> {
        let id = self.agent_engine(id)?;
        let Some(engine) = self.engine(id) else {
            let engine = spelled_out(id);
            return Some(
                self.language
                    .format("{engine} (not available)", &[("engine", &engine)]),
            );
        };
        let name = spelled_out(&engine.name);
        // One that is not installed is off too, and turning it on would not
        // help.
        Some(if !engine.available {
            self.language
                .format("{engine} (not found)", &[("engine", &name)])
        } else if !engine.enabled {
            self.language.format("{engine} (off)", &[("engine", &name)])
        } else {
            name
        })
    }

    /// What a list says beside an agent: its engine, then what it is for.
    pub(crate) fn agent_detail(&self, agent: &haarness_protocol::AgentProfile) -> String {
        match self.agent_engine_label(&agent.id) {
            Some(engine) if agent.description.trim().is_empty() => engine,
            Some(engine) => format!("{engine} · {}", agent.description),
            None => agent.description.clone(),
        }
    }

    /// Whether the open chat can hand work to agent `id` with `@`: an agent
    /// on another engine only where that engine takes work.
    pub(crate) fn delegates_to_agent(&self, id: &str) -> bool {
        match self.agent_engine(id) {
            Some(engine) => self.delegate_engines().any(|able| able.id == engine),
            None => true,
        }
    }

    /// Take the open chat to the engine agent `id` runs on, as that agent: a
    /// new chat starts over there, and one with messages is handed over once
    /// the person says how.
    pub(crate) async fn go_to_agent(&mut self, id: &str, client: &ApiClient) -> Result<()> {
        let Some(theirs) = self.agent_engine(id).map(str::to_owned) else {
            return Ok(());
        };
        let known = self.engine(&theirs).cloned();
        let name = known.as_ref().map_or(&theirs, |engine| &engine.name);
        let name = spelled_out(name);
        let about = [("agent", id), ("engine", name.as_str())];
        let refusal = match &known {
            None => {
                Some("Agent \"{agent}\" runs on {engine}, which is not available on this server.")
            }
            Some(engine) if !engine.available => {
                Some("Agent \"{agent}\" runs on {engine}, which was not found on this computer.")
            }
            Some(engine) if !engine.enabled => Some(
                "Agent \"{agent}\" runs on {engine}, which is switched off. Turn it on in /engines.",
            ),
            Some(engine) if !engine.direct_enabled => Some(
                "Agent \"{agent}\" runs on {engine}, which is not set to run chats. Allow that in /engines.",
            ),
            Some(_) => None,
        };
        if let Some(refusal) = refusal {
            self.notice = self.language.format(refusal, &about);
            return Ok(());
        }
        let Some(engine) = known else { return Ok(()) };
        let switch = Switch {
            thread: self.thread.id,
            target: engine_ref(&engine),
            name,
            provider: None,
            model: None,
            agent: Some(id.to_owned()),
        };
        self.change_engine(switch, client).await
    }

    /// Said where Pengby's agents are asked for and the engine has none.
    pub(crate) fn no_agents_here(&self) -> String {
        self.language.format(
            "{engine} works as one agent of its own · Pengby's agents are not available here",
            &[("engine", &self.chat_engine_name().unwrap_or_default())],
        )
    }

    /// Whether the commands offer `name` in the open chat: nothing its
    /// engine cannot do, and nothing of engines where there are none.
    pub(crate) fn offers_command(&self, name: &str) -> bool {
        match name {
            "engines" | "handoff" | "promote" => self.serves_engines(),
            "local-models" => self.offers_local_models(),
            "btw" => self.capabilities().btw,
            "compact" => self.capabilities().compact,
            "agents" => self.chooses_agents(),
            "plan" | "review" | "build" | "explore" => self.agent_answers_here(name),
            _ => true,
        }
    }

    /// The open chat's model as `/usage` names it.
    pub(crate) fn usage_model(&self) -> String {
        if engine_of(&self.thread).is_some() {
            self.thread_model_label(&self.thread)
        } else {
            format!("{}/{}", self.thread.provider, self.thread.model)
        }
    }

    /// Whether there is an agent to choose in the open chat.
    pub(crate) fn chooses_agents(&self) -> bool {
        engine_of(&self.thread).is_none()
            || self
                .agents
                .iter()
                .any(|agent| agent.selectable() && self.offers_agent(&agent.id))
    }

    /// The approval mode after `mode` that the open chat's engine works
    /// with; none when it has no other.
    pub(crate) fn next_approval_mode(&self, mode: ApprovalMode) -> Option<ApprovalMode> {
        let modes = self.capabilities().approval_modes;
        let mut next = mode;
        for _ in 0..3 {
            next = next.next(self.approval_server && self.approval_yolo);
            if next != mode && modes.contains(&next) {
                return Some(next);
            }
        }
        None
    }

    /// Why the open chat cannot go to `mode`; none when it can.
    pub(crate) fn approval_mode_refusal(&self, mode: ApprovalMode) -> Option<String> {
        let modes = self.capabilities().approval_modes;
        let engine = self.chat_engine_name()?;
        if modes.contains(&mode) {
            return None;
        }
        Some(self.only_modes(&engine, &modes))
    }

    fn only_modes(&self, engine: &str, modes: &[ApprovalMode]) -> String {
        let names: Vec<_> = modes
            .iter()
            .map(|mode| self.language.text(mode_name(*mode)))
            .collect();
        self.language.format(
            "{engine} runs only with approvals on {modes}",
            &[("engine", engine), ("modes", &names.join(", "))],
        )
    }

    /// What a mode means in a chat on an engine, once it is set.
    pub(crate) fn engine_mode_notice(&self, mode: ApprovalMode) -> Option<String> {
        let engine = self.chat_engine_name()?;
        Some(self.language.format(
            match mode {
                ApprovalMode::Review => {
                    "Review: what {engine} asks before doing waits for your answer."
                }
                ApprovalMode::Auto => {
                    "Auto: routine requests from {engine} are answered for you, and the rest ask you."
                }
                ApprovalMode::Yolo => {
                    "Yolo: every request {engine} makes is approved once without asking. Deny rules still hold."
                }
            },
            &[("engine", &engine)],
        ))
    }

    /// Said when there is no other mode to go to.
    pub(crate) fn no_other_mode(&self) -> String {
        let modes = self.capabilities().approval_modes;
        let engine = self
            .chat_engine_name()
            .unwrap_or_else(|| self.language.text("Pengby").to_owned());
        self.only_modes(&engine, &modes)
    }

    /// Why `/btw` has nothing to ask in the open chat.
    pub(crate) fn side_chat_refusal(&self) -> Option<String> {
        let engine = self.chat_engine_name()?;
        (!self.capabilities().btw).then(|| {
            self.language.format(
                "Side questions are not available in {engine} chats.",
                &[("engine", &engine)],
            )
        })
    }

    /// Why the open chat cannot be compacted.
    pub(crate) fn compaction_refusal(&self) -> Option<String> {
        let engine = self.chat_engine_name()?;
        (!self.capabilities().compact).then(|| {
            self.language.format(
                "{engine} manages its own context, so this chat cannot be compacted.",
                &[("engine", &engine)],
            )
        })
    }

    /// Whether what is sent while the open chat works has to wait for the
    /// end of its turn, whatever the project's input mode is.
    pub(crate) fn only_queues(&self) -> bool {
        engine_of(&self.thread).is_some() && !self.capabilities().steer
    }

    /// What an undo leaves for the person to know: the files are back, and
    /// whether the engine will still remember the undone turn.
    pub(crate) fn undo_consequence(&self) -> Option<String> {
        let engine = self.chat_engine_name()?;
        (!self.capabilities().rollback_conversation).then(|| {
            self.language.format(
                "Files restored · {engine} starts a fresh session with your next message",
                &[("engine", &engine)],
            )
        })
    }

    /// Whether the open chat is a delegated one that can become a chat of
    /// its own.
    pub(crate) fn can_promote(&self) -> bool {
        self.thread.is_subagent && self.capabilities().promote_to_thread
    }

    /// Whether the delegated chat `id` can become one of its own.
    pub(crate) fn can_promote_child(&self, id: ThreadId) -> bool {
        self.threads.iter().any(|thread| {
            thread.id == id
                && thread
                    .capabilities
                    .as_ref()
                    .is_some_and(|able| able.promote_to_thread)
        })
    }

    /// The context window of the open chat's model, where its engine says.
    pub(crate) fn engine_context_window(&self) -> Option<u64> {
        let engine = self.chat_engine()?;
        let model = model_run(engine, &self.thread.model)?;
        engine
            .models
            .iter()
            .find(|option| option.id == model)?
            .context_window
    }

    /// The reasoning levels the open chat's engine offers for its model.
    pub(crate) fn engine_reasoning(&self) -> &[String] {
        let Some(engine) = self.chat_engine() else {
            return &[];
        };
        model_run(engine, &self.thread.model)
            .and_then(|model| engine.models.iter().find(|option| option.id == model))
            .map_or(&[], |option| option.reasoning_efforts.as_slice())
    }

    /// The effort the open chat's engine is set to, where its model takes
    /// it: what a message that names none runs at.
    pub(crate) fn engine_effort(&self) -> Option<&str> {
        let engine = self.chat_engine()?;
        let effort = engine.effort.as_deref()?;
        let levels = self.engine_reasoning();
        (levels.is_empty() && engine.models.is_empty() || levels.iter().any(|own| own == effort))
            .then_some(effort)
    }
}

/// Reading what the server says of its engines.
impl App {
    /// Read the list again. Off the event loop where there is one: the
    /// server looks for every program first.
    pub(crate) async fn refresh_engines(&mut self, client: &ApiClient) {
        if !self.serves_engines() {
            self.engines.list.clear();
            return;
        }
        if let Some(sender) = self.engines.sender.clone() {
            let client = client.clone();
            tokio::spawn(async move {
                match client.engines().await {
                    Ok(list) => {
                        let _ = sender.send(Update::Listed(list)).await;
                    }
                    Err(error) => tracing::debug!(%error, "could not list external engines"),
                }
            });
        } else if let Ok(list) = client.engines().await {
            self.engines_answered(Update::Listed(list));
        }
    }

    /// Ask engine `id` for its account, models and allowances, which starts
    /// its program: off the event loop, and the answer comes later.
    fn ask_engine(&self, id: &str, refresh: bool, client: &ApiClient) {
        let Some(sender) = self.engines.sender.clone() else {
            return;
        };
        let (client, id) = (client.clone(), id.to_owned());
        tokio::spawn(async move {
            let update = match client.probe_engine(&id, refresh).await {
                Ok(engine) => Update::Asked(Box::new(engine)),
                Err(error) => Update::Failed {
                    id,
                    error: error.to_string(),
                },
            };
            let _ = sender.send(update).await;
        });
    }

    /// Models, sign-in and allowances are what an engine tells only when it
    /// is asked, and one just turned on was not yet.
    pub(crate) fn ask_silent_engines(&self, client: &ApiClient) {
        for engine in self.engines.list.iter().filter(|engine| usable(engine)) {
            if engine.models.is_empty() && engine.error.is_none() {
                self.ask_engine(&engine.id, false, client);
            }
        }
    }

    pub(crate) fn engines_answered(&mut self, update: Update) {
        // A list that changes under a picker keeps the row it was on.
        let picked = matches!(self.overlay, Overlay::Models)
            .then(|| self.filtered_models().get(self.selection).cloned())
            .flatten();
        match update {
            Update::Listed(list) => {
                let before = std::mem::take(&mut self.engines.list);
                self.engines.list = list
                    .into_iter()
                    .map(|engine| {
                        keep_answers(before.iter().find(|known| known.id == engine.id), engine)
                    })
                    .collect();
            }
            Update::Asked(engine) => {
                if self.engines.checking.as_ref() == Some(&engine.id) {
                    self.engines.checking = None;
                    let name = spelled_out(&engine.name);
                    self.notice = if engine.auth_status == EngineAuthStatus::SignedOut {
                        self.language
                            .format("{engine} still needs a sign-in", &[("engine", &name)])
                    } else {
                        self.language
                            .format("{engine} is ready", &[("engine", &name)])
                    };
                }
                self.adopt_engine(*engine);
            }
            Update::Failed { id, error } => {
                self.engines.checking.take_if(|checking| *checking == id);
                let name = self.engine(&id).map_or(id, |engine| engine.name.clone());
                self.notice = format!("{}: {error}", spelled_out(&name));
            }
        }
        if let Some(picked) = picked {
            let rows = self.filtered_models();
            self.selection = rows
                .iter()
                .position(|row| *row == picked)
                .unwrap_or_else(|| self.selection.min(rows.len().saturating_sub(1)));
        }
        self.redraw_engine_page();
    }

    fn adopt_engine(&mut self, engine: EngineInfo) {
        match self
            .engines
            .list
            .iter_mut()
            .find(|known| known.id == engine.id)
        {
            Some(known) => *known = keep_answers(Some(known), engine),
            None => self.engines.list.push(engine),
        }
    }

    /// Keep a limit an engine reported in any chat, for when that chat shows.
    pub(crate) fn engine_limit_reported(&mut self, event: &EventEnvelope) {
        if let (Some(thread), Some(limit)) = (event.thread_id, EngineLimit::read(&event.payload)) {
            self.engines.limits.insert(thread, limit);
        }
    }

    /// A new turn tries the engine again: what it said before is old.
    pub(crate) fn engine_limit_over(&mut self, thread: ThreadId) {
        self.engines.limits.remove(&thread);
    }

    /// The limit that still holds in the open chat: not once the chat moved
    /// to another engine or the allowance started over.
    pub(crate) fn engine_limit(&self) -> Option<&EngineLimit> {
        self.engines.limits.get(&self.thread.id).filter(|limit| {
            engine_of(&self.thread) == Some(&limit.engine_id)
                && limit.reset_at.is_none_or(|at| at > Utc::now())
        })
    }
}

/// Picking an engine.
impl App {
    /// Engines a chat may run on.
    pub(crate) fn direct_engines(&self) -> impl Iterator<Item = &EngineInfo> {
        self.engines
            .list
            .iter()
            .filter(|engine| usable(engine) && engine.direct_enabled)
    }

    /// Starts the empty chat on screen on an engine, for when no provider can
    /// answer it. False where no engine can either.
    pub(crate) async fn start_on_engine(&mut self, client: &ApiClient) -> Result<bool> {
        if !self.serves_engines() {
            return Ok(false);
        }
        // Waited for, unlike `refresh_engines`: what shows first depends on it.
        self.engines_answered(Update::Listed(client.engines().await?));
        let Some(engine) = self.first_engine().map(engine_ref) else {
            return Ok(false);
        };
        self.open_chat_on(engine, None, None, None, client).await?;
        Ok(true)
    }

    /// The engine a chat starts on while nothing else can answer it: one known
    /// to be signed in, else the first that does not say it is signed out.
    fn first_engine(&self) -> Option<&EngineInfo> {
        let status = |engine: &&EngineInfo| engine.auth_status;
        self.direct_engines()
            .find(|engine| status(engine) == EngineAuthStatus::Authenticated)
            .or_else(|| {
                self.direct_engines()
                    .find(|engine| status(engine) != EngineAuthStatus::SignedOut)
            })
    }

    /// Engines a message in the open chat may hand work to by `@name`: from
    /// Pengby's own chats, and never while it only plans.
    pub(crate) fn delegate_engines(&self) -> impl Iterator<Item = &EngineInfo> {
        let offered =
            engine_of(&self.thread).is_none() && !self.thread.is_subagent && self.agent() != PLAN;
        self.engines
            .list
            .iter()
            .filter(move |engine| offered && usable(engine) && engine.delegate_enabled)
    }

    /// The `@` rows of the engines `query` names, each with whether one of
    /// its names starts that way.
    pub(crate) fn engine_mentions(&self, query: &str) -> Vec<(bool, String)> {
        let wanted = query.to_lowercase();
        self.delegate_engines()
            .filter_map(|engine| {
                let names: Vec<String> = std::iter::once(&engine.id)
                    .chain([&engine.name])
                    .chain(&engine.aliases)
                    .map(|name| name.to_lowercase())
                    .collect();
                names.iter().any(|name| name.contains(&wanted)).then(|| {
                    let starts = names.iter().any(|name| name.starts_with(&wanted));
                    (starts, format!("{MENTION}{}", engine.id))
                })
            })
            .collect()
    }

    /// An engine's row in the `@` list: what is typed for it, and whose it is.
    pub(crate) fn engine_mention_row(&self, id: &str) -> (String, String) {
        let name = self.engine(id).map_or(id, |engine| &engine.name);
        (
            format!("@{id}"),
            format!("{} · {}", self.language.text("engine"), spelled_out(name)),
        )
    }

    /// The open chat's model as the picker's value for it.
    pub(crate) fn current_model_value(&self) -> String {
        match engine_of(&self.thread) {
            Some(engine) if self.thread.model.is_empty() => pick_value(engine, ENGINE_CHOICE),
            Some(engine) => pick_value(engine, &self.thread.model),
            None => format!("{}/{}", self.thread.provider, self.thread.model),
        }
    }

    /// The picker's rows for external engines: for each, the choice left to
    /// the engine, then its models. `words` is what is searched for.
    pub(crate) fn engine_model_rows(&self, words: &[&str]) -> Vec<String> {
        self.direct_engines()
            .flat_map(|engine| {
                std::iter::once(ENGINE_CHOICE)
                    .chain(
                        engine
                            .models
                            .iter()
                            .map(|model| model.id.as_str())
                            .filter(|id| *id != ENGINE_CHOICE),
                    )
                    .map(move |model| (engine, pick_value(&engine.id, model)))
            })
            .filter(|(engine, value)| {
                let haystack = format!(
                    "{} {} {} {value}",
                    engine.name,
                    engine.aliases.join(" "),
                    self.engine_model_label(value).unwrap_or_default(),
                )
                .to_lowercase();
                words.iter().all(|word| haystack.contains(word))
            })
            .map(|(_, value)| value)
            .collect()
    }

    /// A picker value's engine and model by name; none for a provider's.
    pub(crate) fn engine_model_label(&self, value: &str) -> Option<String> {
        let (id, model) = parse_pick(value)?;
        let engine = self.engine(id);
        let name = spelled_out(engine.map_or(id, |engine| &engine.name));
        if model == ENGINE_CHOICE {
            return Some(
                self.language
                    .format("{engine} default", &[("engine", &name)]),
            );
        }
        let model = engine
            .and_then(|engine| engine.models.iter().find(|option| option.id == model))
            .map_or(model, |option| &option.name);
        Some(format!("{name} · {}", spelled_out(model)))
    }

    /// What the picker says beside an engine's model. The engine's first row
    /// says what state the engine itself is in.
    pub(crate) fn engine_model_detail(&self, value: &str, status: &str) -> String {
        let Some((engine, model)) =
            parse_pick(value).and_then(|(id, model)| Some((self.engine(id)?, model)))
        else {
            return status.to_owned();
        };
        let mut parts = Vec::new();
        let listed = |id: &str| engine.models.iter().find(|option| option.id == id);
        if model == ENGINE_CHOICE {
            if let Some(option) = engine
                .default_model
                .as_deref()
                .filter(|id| *id != ENGINE_CHOICE)
                .and_then(listed)
            {
                parts.push(spelled_out(&option.name));
            }
        } else if let Some(option) = listed(model) {
            if option.name != option.id {
                parts.push(spelled_out(&option.id));
            }
            if let Some(window) = option.context_window {
                parts.push(crate::view::menu::context_words(window));
            }
        }
        if !status.is_empty() {
            parts.push(status.to_owned());
        }
        if model == ENGINE_CHOICE {
            parts.extend(state_words(engine, self.language));
        }
        parts.join(" · ")
    }

    /// The open chat's model by name, without its engine's.
    pub(crate) fn engine_model_name(&self) -> Option<String> {
        let engine = self.chat_engine();
        let model = Some(self.thread.model.as_str())
            .filter(|model| !matches!(*model, "" | ENGINE_CHOICE))
            // One that only calls its choice the default has not named a model.
            .or_else(|| model_run(engine?, ENGINE_CHOICE).filter(|own| *own != ENGINE_CHOICE))?;
        Some(spelled_out(
            engine
                .and_then(|engine| engine.models.iter().find(|option| option.id == model))
                .map_or(model, |option| &option.name),
        ))
    }

    /// The model of `thread` by name, after its engine's where it has one.
    pub(crate) fn thread_model_label(&self, thread: &Thread) -> String {
        let Some(name) = self.engine_name_of(thread) else {
            return self.model_label(&format!("{}/{}", thread.provider, thread.model));
        };
        match (engine_of(thread), thread.model.as_str()) {
            (None, _) | (_, "" | ENGINE_CHOICE) => name,
            (Some(id), model) => self
                .engine_model_label(&pick_value(id, model))
                .unwrap_or(name),
        }
    }

    /// The engine a person means by `name`: its id, name or alias, alone.
    fn engine_named(&self, name: &str) -> Option<&EngineInfo> {
        let wanted = name.trim().trim_start_matches('@').to_lowercase();
        self.engine(&wanted).or_else(|| {
            let mut named = self.engines.list.iter().filter(|engine| {
                engine.name.to_lowercase() == wanted
                    || engine
                        .aliases
                        .iter()
                        .any(|alias| alias.to_lowercase() == wanted)
            });
            named.next().filter(|_| named.next().is_none())
        })
    }

    /// The engine and model `/models <text>` names, when it names an engine
    /// a chat can run on and no provider.
    pub(crate) fn typed_engine_model(&self, text: &str) -> Option<(String, String)> {
        if let Some((engine, model)) = parse_pick(text) {
            return Some((engine.to_owned(), model.to_owned()));
        }
        let (name, model) = text.split_once('/').unwrap_or((text, ENGINE_CHOICE));
        if self.providers.iter().any(|provider| provider.id == name) {
            return None;
        }
        let engine = self.engine_named(name)?;
        self.direct_engines()
            .any(|direct| direct.id == engine.id)
            .then(|| (engine.id.clone(), model.to_owned()))
    }

    /// Put the open chat on engine `id`'s `model`. A new chat starts over
    /// there. One with messages stays what it is until the person says how
    /// to go on, unless the engine can take up the same session.
    pub(crate) async fn pick_engine_model(
        &mut self,
        id: &str,
        model: &str,
        client: &ApiClient,
    ) -> Result<()> {
        let Some(engine) = self
            .direct_engines()
            .find(|engine| engine.id == id)
            .cloned()
        else {
            self.notice = self
                .language
                .text("This engine is no longer available.")
                .into();
            return Ok(());
        };
        let from = engine_of(&self.thread).map(str::to_owned);
        let same_session = from.as_deref() == Some(id)
            || from
                .as_deref()
                .and_then(|from| self.engine(from))
                .is_some_and(|from| {
                    !from.continuation_group.is_empty()
                        && from.continuation_group == engine.continuation_group
                });
        if same_session {
            // What a new chat would start on.
            let model = match &engine.model {
                Some(set) if model == ENGINE_CHOICE => set,
                _ => model,
            };
            self.thread = client
                .update_thread(
                    self.thread.id,
                    UpdateThreadRequest {
                        title: None,
                        archived: None,
                        agent: None,
                        provider: None,
                        model: Some(model.into()),
                        ultracode: None,
                        engine: Some(Box::new(engine_ref(&engine))),
                        pinned: None,
                    },
                )
                .await?;
            self.normalize_reasoning();
            self.say_model();
            return Ok(());
        }
        let switch = Switch {
            thread: self.thread.id,
            target: engine_ref(&engine),
            name: spelled_out(&engine.name),
            provider: None,
            model: (model != ENGINE_CHOICE).then(|| model.to_owned()),
            agent: None,
        };
        self.change_engine(switch, client).await
    }

    /// Put a chat that runs on an engine back on Pengby's own agent, on
    /// `provider`'s `model`.
    pub(crate) async fn pick_native_model(
        &mut self,
        provider: &str,
        model: &str,
        client: &ApiClient,
    ) -> Result<()> {
        let switch = Switch {
            thread: self.thread.id,
            target: EngineRef::Native,
            name: self.language.text("Pengby").to_owned(),
            provider: Some(provider.to_owned()),
            model: Some(model.to_owned()),
            agent: None,
        };
        self.change_engine(switch, client).await
    }

    fn say_model(&mut self) {
        let model = self.thread_model_label(&self.thread);
        self.notice = self.language.format("Model: {model}", &[("model", &model)]);
    }

    async fn change_engine(&mut self, switch: Switch, client: &ApiClient) -> Result<()> {
        if self.is_new_chat() {
            self.open_chat_on(
                switch.target,
                switch.provider,
                switch.model,
                switch.agent,
                client,
            )
            .await?;
            self.say_model();
            return Ok(());
        }
        if self.active_turn.is_some() {
            self.close_overlay();
            self.notice = self
                .language
                .text("Wait for the reply to end, or stop it, first.")
                .into();
            return Ok(());
        }
        let language = self.language;
        let name = [("engine", switch.name.as_str())];
        let entries = vec![
            OptionEntry {
                label: language.text("Hand off this chat").into(),
                description: language
                    .text("The chat goes on below a line marking the change.")
                    .into(),
                value: "in_place".into(),
            },
            OptionEntry {
                label: language.format("Fork into {engine}", &name),
                description: language.text("A fork leaves this chat as it is.").into(),
                value: "fork".into(),
            },
            OptionEntry {
                label: language.text("Cancel").into(),
                description: String::new(),
                value: "cancel".into(),
            },
        ];
        let title = language.format("Switch to {engine}", &name);
        self.engines.switch = Some(switch);
        self.open_overlay(Overlay::Options {
            title,
            kind: OptionsKind::EngineSwitch,
            entries,
        });
        Ok(())
    }

    /// What the next engine will know of the chat, said above the choice.
    pub(crate) fn switch_preface(&self) -> Vec<String> {
        let Some(switch) = &self.engines.switch else {
            return Vec::new();
        };
        let language = self.language;
        let Some(id) = switch.target.instance_id() else {
            return vec![
                language
                    .text("Goes on with Pengby's own agent, which reads the messages of this chat itself.")
                    .into(),
            ];
        };
        let reads = self
            .engine(id)
            .is_some_and(|engine| engine.host_mcp && engine.capabilities.host_mcp_bridge);
        vec![
            language.format(
                "Starts a new {engine} session with a summary of recent messages.",
                &[("engine", &switch.name)],
            ),
            language
                .text(if reads {
                    "Earlier messages stay readable through Pengby's transcript tool."
                } else {
                    "It cannot look up earlier messages, since Pengby's tools are not shared with it."
                })
                .into(),
        ]
    }

    pub(crate) async fn choose_switch(&mut self, how: &str, client: &ApiClient) -> Result<()> {
        let mode = match how {
            "in_place" => HandoffMode::InPlace,
            "fork" => HandoffMode::Fork,
            _ => {
                self.engines.switch = None;
                self.close_overlay();
                return Ok(());
            }
        };
        self.close_overlay();
        // The choice was about the chat it was asked in.
        let Some(switch) = self
            .engines
            .switch
            .take()
            .filter(|switch| switch.thread == self.thread.id)
        else {
            return Ok(());
        };
        let request = HandoffThreadRequest {
            target_engine: switch.target,
            target_model: switch.model,
            target_provider: switch.provider,
            target_agent: switch.agent,
            mode,
            title: None,
            instructions: None,
        };
        let thread = client.handoff_thread(self.thread.id, &request).await?;
        let name = [("engine", switch.name.as_str())];
        if mode == HandoffMode::Fork {
            self.refresh_threads(client).await?;
            self.switch_thread(thread, client).await?;
            self.notice = self
                .language
                .format("Forked into {engine} · type to go on", &name);
            return Ok(());
        }
        self.engine_limit_over(thread.id);
        self.show_thread(thread);
        // The divider also comes as an event; whichever is first draws it.
        if let Ok(items) = client.items(self.thread.id).await {
            self.items = items;
            self.hydrate_child_links();
        }
        self.normalize_reasoning();
        self.refresh_approval_mode(client).await;
        self.notice = self
            .language
            .format("Handed off to {engine} · type to go on", &name);
        Ok(())
    }

    /// `/handoff [engine]`: choose who goes on with this chat.
    pub(crate) async fn open_handoff(&mut self, name: &str, client: &ApiClient) -> Result<()> {
        if !self.serves_engines() {
            let said = self
                .language
                .text("This server runs Pengby's own agent only.");
            self.refuse_command(said.to_owned());
            return Ok(());
        }
        if name.is_empty() {
            let entries = self.handoff_targets();
            if entries.is_empty() {
                self.notice = self
                    .language
                    .text("No engine is ready to take this chat · /engines")
                    .into();
                return Ok(());
            }
            self.open_overlay(Overlay::Options {
                title: self.language.text("Hand off this chat").into(),
                kind: OptionsKind::HandoffTarget,
                entries,
            });
            return Ok(());
        }
        let native = name.trim_start_matches('@').to_lowercase();
        if RESERVED[..2].contains(&native.as_str()) {
            return self.hand_off_to("", client).await;
        }
        let known = self.engine_named(name).map(|engine| engine.id.clone());
        match known {
            Some(id) => self.hand_off_to(&id, client).await,
            None => {
                let said = self
                    .language
                    .format("No engine is called {name} · /engines", &[("name", name)]);
                self.refuse_command(said);
                Ok(())
            }
        }
    }

    /// Everyone who could go on with the open chat, by engine id; Pengby
    /// itself is "".
    fn handoff_targets(&self) -> Vec<OptionEntry> {
        let from = engine_of(&self.thread);
        let native = from.map(|_| OptionEntry {
            label: self.language.text("Pengby").into(),
            description: self
                .language
                .text("Pengby's own agent, on its default model")
                .into(),
            value: String::new(),
        });
        native
            .into_iter()
            .chain(
                self.direct_engines()
                    .filter(|engine| Some(engine.id.as_str()) != from)
                    .map(|engine| OptionEntry {
                        label: spelled_out(&engine.name),
                        description: state_words(engine, self.language).join(" · "),
                        value: engine.id.clone(),
                    }),
            )
            .collect()
    }

    /// Hand the open chat to engine `id`, or back to Pengby itself (""), on
    /// the model it would choose.
    pub(crate) async fn hand_off_to(&mut self, id: &str, client: &ApiClient) -> Result<()> {
        if engine_of(&self.thread).unwrap_or_default() == id {
            self.close_overlay();
            let name = self
                .chat_engine_name()
                .unwrap_or_else(|| self.language.text("Pengby").to_owned());
            self.notice = self
                .language
                .format("This chat already runs on {engine}", &[("engine", &name)]);
            return Ok(());
        }
        if !id.is_empty() {
            return self.pick_engine_model(id, ENGINE_CHOICE, client).await;
        }
        let switch = Switch {
            thread: self.thread.id,
            target: EngineRef::Native,
            name: self.language.text("Pengby").to_owned(),
            provider: None,
            model: None,
            agent: None,
        };
        self.change_engine(switch, client).await
    }

    /// `/promote`: make a delegated task a chat of its own. In the task's own
    /// view that is the one meant; in its parent, the only one, or the one
    /// picked.
    pub(crate) async fn open_promote(&mut self, client: &ApiClient) -> Result<()> {
        if self.can_promote() {
            return self.promote(self.thread.id, client).await;
        }
        // A task's chat learns that it can stand alone once it has run.
        if !self.children.is_empty() {
            self.refresh_threads(client).await?;
        }
        let mut tasks: Vec<_> = self.children.iter().collect();
        tasks.sort_by_key(|(row, task)| task.sibling_order(row));
        let mut entries: Vec<OptionEntry> = Vec::new();
        for (row, task) in tasks {
            let id = task.child_thread_id.to_string();
            let promotes = self
                .threads
                .iter()
                .find(|thread| thread.id == task.child_thread_id)
                .and_then(|thread| thread.capabilities.as_deref())
                .is_some_and(|able| able.promote_to_thread);
            if !promotes || task.is_active() || entries.iter().any(|entry| entry.value == id) {
                continue;
            }
            let (label, description) = self.child_task_identity(row, task);
            entries.push(OptionEntry {
                label,
                description,
                value: id,
            });
        }
        match entries.as_slice() {
            [] => {
                self.notice = self
                    .language
                    .text("No finished engine task here to make a chat of")
                    .into();
                Ok(())
            }
            [only] => {
                let id = only.value.clone();
                self.promote_choice(&id, client).await
            }
            _ => {
                self.open_overlay(Overlay::Options {
                    title: self.language.text("Make a task its own chat").into(),
                    kind: OptionsKind::PromoteTask,
                    entries,
                });
                Ok(())
            }
        }
    }

    pub(crate) async fn promote_choice(&mut self, id: &str, client: &ApiClient) -> Result<()> {
        let id = ThreadId(id.parse().context("Task no longer exists")?);
        self.promote(id, client).await
    }

    /// Make delegated chat `id` one of the person's own and open it.
    pub(crate) async fn promote(&mut self, id: ThreadId, client: &ApiClient) -> Result<()> {
        self.close_overlay();
        if self.live_threads.contains_key(&id) {
            self.notice = self
                .language
                .text("Wait for the reply to end, or stop it, first.")
                .into();
            return Ok(());
        }
        let thread = client.promote_thread(id).await?;
        self.refresh_threads(client).await?;
        self.parent_stack.clear();
        self.switch_thread(thread, client).await?;
        let name = self.chat_engine_name().unwrap_or_default();
        self.notice = self.language.format(
            "This task is a chat of its own now · {engine} goes on here",
            &[("engine", &name)],
        );
        Ok(())
    }
}

/// `/engines`: the engines on the server's computer, and their settings.
impl App {
    pub(crate) async fn engines_view(
        &mut self,
        input: &Value,
        client: &ApiClient,
    ) -> Result<ManagementView> {
        let language = self.language;
        ensure!(
            self.serves_engines(),
            "{}",
            language.text("This server runs Pengby's own agent only.")
        );
        let id = input["id"].as_str().unwrap_or_default().to_owned();
        match input["action"].as_str().unwrap_or("view") {
            "form" => return Ok(self.engine_form("", "")),
            "add" => return self.add_engine(input, client).await,
            "set" => {
                let engine = client
                    .update_engine(
                        &id,
                        &serde_json::from_value::<UpdateEngineRequest>(input["change"].clone())?,
                    )
                    .await?;
                let on = engine.enabled && engine.available;
                self.adopt_engine(engine);
                if on {
                    self.ask_engine(&id, false, client);
                }
            }
            "ask" => {
                if self.engines.sender.is_some() {
                    self.ask_engine(&id, true, client);
                    let name = self.engine(&id).map_or("", |engine| &engine.name);
                    self.notice =
                        language.format("Asking {engine}…", &[("engine", &spelled_out(name))]);
                } else {
                    let engine = client.probe_engine(&id, true).await?;
                    self.adopt_engine(engine);
                }
            }
            "sign_in" => self.sign_in_to_engine(&id, client).await?,
            "copy" => {
                let hint = self
                    .engine(&id)
                    .and_then(|engine| engine.install_hint.as_deref())
                    .map(install_step)
                    .unwrap_or_default();
                crate::terminal::copy_to_clipboard(hint);
                self.notice = language.text("Copied").into();
            }
            "remove" => {
                client.remove_engine(&id).await?;
                self.engines.list.retain(|engine| engine.id != id);
                return Ok(self.engine_list_page());
            }
            "refresh" => {
                self.notice = language.text("Asking every engine that is on…").into();
                for engine in self.engines.list.iter().filter(|engine| usable(engine)) {
                    self.ask_engine(&engine.id, true, client);
                }
                return Ok(self.engine_list_page());
            }
            "models" | "efforts" => {
                let page = input["action"].as_str().unwrap_or_default();
                if let Some(page) = self.engine_choices(&id, page) {
                    return Ok(page);
                }
            }
            "inspect" => {
                // What it said when it was asked last goes stale.
                if self.engine(&id).is_some_and(usable) {
                    self.ask_engine(&id, false, client);
                }
            }
            _ => {
                let list = client.engines_with_versions().await?;
                self.engines_answered(Update::Listed(list));
                self.ask_silent_engines(client);
                return Ok(self.engine_list_page());
            }
        }
        self.engine_page(&id).with_context(|| {
            language
                .text("This engine is no longer available.")
                .to_owned()
        })
    }

    fn engine_list_page(&self) -> ManagementView {
        let language = self.language;
        let (here, missing): (Vec<_>, Vec<_>) = self
            .engines
            .list
            .iter()
            .partition(|engine| engine.available);
        let heading = language.text("Installed on this computer");
        let mut entries: Vec<_> = here
            .iter()
            .map(|engine| {
                let mut words = state_words(engine, language);
                if !engine.enabled {
                    words.insert(0, language.text("Off").to_owned());
                }
                entry(
                    spelled_out(&engine.name),
                    words.join(" · "),
                    json!({"action":"inspect","id":engine.id,"shelf":heading,"checked":engine.enabled}),
                )
            })
            .collect();
        let heading = language.format(
            "More engines ({count})",
            &[("count", &missing.len().to_string())],
        );
        entries.extend(missing.iter().map(|engine| {
            entry(
                spelled_out(&engine.name),
                engine.install_hint.as_deref().map_or_else(
                    || language.text("not installed").to_owned(),
                    |hint| spelled_out(install_step(hint)),
                ),
                json!({"action":"inspect","id":engine.id,"shelf":heading}),
            )
        }));
        let heading = language.text("Manage");
        entries.push(entry(
            language.text("Add engine"),
            language.text("Any program on the computer that speaks the Agent Client Protocol."),
            json!({"action":"form","shelf":heading}),
        ));
        if here.iter().any(|engine| engine.enabled) {
            entries.push(entry(
                language.text("Refresh models & status"),
                language.text("Asks every engine that is on"),
                json!({"action":"refresh","shelf":heading}),
            ));
        }
        ManagementView {
            title: language.text("Engines").into(),
            data: Some(json!({"page":"list"})),
            lines: if here.is_empty() {
                vec![
                    language
                        .text("None found yet. Install one from the list below, then come back.")
                        .into(),
                ]
            } else {
                vec![
                    language
                        .text("Run a chat on another coding agent, or hand it part of the work. Each keeps its own sign-in and models.")
                        .into(),
                ]
            },
            entries,
            ..ManagementView::default()
        }
    }

    fn engine_page(&self, id: &str) -> Option<ManagementView> {
        let engine = self.engine(id)?;
        let language = self.language;
        let name = spelled_out(&engine.name);
        let named = [("name", name.as_str())];
        let mut view = ManagementView {
            title: name.clone(),
            data: Some(json!({"page":"engine","id":id})),
            ..ManagementView::default()
        };
        // Label and value apart by two spaces, as every panel's rows are.
        let pair = |label: &str, value: &str| format!("{}  {value}", language.text(label));
        if engine.available {
            self.engine_controls(engine, &mut view);
            let mut status = state_words(engine, language);
            status.truncate(status.len() - usize::from(!engine.quotas.is_empty()));
            if !engine.enabled {
                status.insert(0, language.text("Off").to_owned());
            }
            if status.is_empty() {
                status.push(language.text("Not asked yet").to_owned());
            }
            view.lines.push(pair("Status", &status.join(" · ")));
            if let Some(error) = &engine.error {
                let said: Vec<_> = error.split_whitespace().collect();
                view.lines
                    .push(format!("\u{26a0}  {}", spelled_out(&said.join(" "))));
            }
            if !engine.quotas.is_empty() {
                let quotas: Vec<_> = engine
                    .quotas
                    .iter()
                    .map(|quota| {
                        let used = quota_words(quota, language);
                        match quota.resets_at {
                            Some(at) => format!("{used} ({})", reset_words(at, language)),
                            None => used,
                        }
                    })
                    .collect();
                view.lines
                    .push(pair("Usage allowances", &quotas.join(" · ")));
            }
            if let Some(binary) = &engine.binary {
                view.lines.push(pair("Program", &spelled_out(binary)));
            }
        } else {
            view.lines
                .push(pair("Status", language.text("not installed")));
            if let Some(hint) = &engine.install_hint {
                view.lines.push(spelled_out(hint));
                view.entries.push(entry(
                    language.format("Copy how to install {name}", &named),
                    spelled_out(install_step(hint)),
                    json!({"action":"copy","id":id}),
                ));
            }
            view.entries.push(entry(
                language.text("Look again"),
                language.text("Once it is installed"),
                json!({"action":"ask","id":id,"key":"ask"}),
            ));
        }
        if engine.removable {
            view.entries.push(ManagementEntry {
                confirm: Some(language.format("Remove {name}?", &named)),
                ..entry(
                    language.text("Remove"),
                    language.text("Chats on it keep their history and cannot go on until you hand them to another engine. The program and its sign-in stay on the computer."),
                    json!({"action":"remove","id":id}),
                )
            });
        }
        Some(view)
    }

    /// The switches and actions of an installed engine.
    fn engine_controls(&self, engine: &EngineInfo, view: &mut ManagementView) {
        let language = self.language;
        let id = engine.id.as_str();
        let sign_in = terminal_sign_in(engine).map(|method| {
            entry(
                language.text("Sign in from the terminal"),
                method
                    .description
                    .as_deref()
                    .map_or_else(|| spelled_out(&method.label), spelled_out),
                json!({"action":"sign_in","id":id,"key":"sign_in"}),
            )
        });
        let needed = engine.auth_status == EngineAuthStatus::SignedOut;
        let (first, later) = if needed {
            (sign_in, None)
        } else {
            (None, sign_in)
        };
        view.entries.extend(first);
        view.entries.push(entry(
            language.text(if engine.enabled {
                "Turn off"
            } else {
                "Turn on"
            }),
            if engine.enabled {
                String::new()
            } else {
                spelled_out(&engine.description)
            },
            json!({"action":"set","id":id,"key":"enabled","change":{"enabled":!engine.enabled}}),
        ));
        if engine.enabled {
            for (key, label, about, on) in [
                (
                    "direct",
                    "Use in chats",
                    "its models are in the model picker",
                    engine.direct_enabled,
                ),
                (
                    "delegate",
                    "Take work by name",
                    "when your message says @{engine}",
                    engine.delegate_enabled,
                ),
                (
                    "autoDelegate",
                    "Take work unasked",
                    "whenever Pengby thinks it fits",
                    engine.auto_delegate,
                ),
                (
                    "hostMcp",
                    "Share Pengby's tools",
                    "browser, screen, previews, skills, MCPs, memory, engines",
                    engine.host_mcp,
                ),
            ] {
                let state = language.text(if on { "On" } else { "Off" });
                view.entries.push(entry(
                    language.text(label),
                    format!("{state} · {}", language.format(about, &[("engine", id)])),
                    json!({
                        "action":"set","id":id,"key":key,"checked":on,"change":{key:!on},
                    }),
                ));
            }
        }
        if engine.enabled {
            let own = language.text("Engine default");
            let model = engine.model.as_deref().map(|id| {
                let listed = engine.models.iter().find(|model| model.id == id);
                spelled_out(listed.map_or(id, |model| &model.name))
            });
            view.entries.push(entry(
                language.text("Default model"),
                model.unwrap_or_else(|| own.to_owned()),
                json!({"action":"models","id":id,"key":"model"}),
            ));
            // Nothing to choose where its models have no levels.
            if engine.effort.is_some() || !efforts_of(engine, engine.model.as_deref()).is_empty() {
                view.entries.push(entry(
                    language.text("Default effort"),
                    engine
                        .effort
                        .as_deref()
                        .map_or_else(|| own.to_owned(), spelled_out),
                    json!({"action":"efforts","id":id,"key":"effort"}),
                ));
            }
        }
        view.entries.push(entry(
            language.text("Refresh models & status"),
            language.text("Starts the program for a moment to ask it"),
            json!({"action":"ask","id":id,"key":"ask"}),
        ));
        view.entries.extend(later);
    }

    /// The page that picks engine `id`'s default model (`models`) or effort
    /// (`efforts`).
    fn engine_choices(&self, id: &str, page: &str) -> Option<ManagementView> {
        let engine = self.engine(id)?;
        let language = self.language;
        let (title, key, set) = match page {
            "models" => ("Default model", "model", &engine.model),
            _ => ("Default effort", "effort", &engine.effort),
        };
        let mut rows: Vec<(String, String, &str)> = match page {
            "models" => engine
                .models
                .iter()
                .filter(|model| model.id != ENGINE_CHOICE)
                .map(|model| {
                    let about = (model.name != model.id).then(|| spelled_out(&model.id));
                    (
                        spelled_out(&model.name),
                        about.unwrap_or_default(),
                        model.id.as_str(),
                    )
                })
                .collect(),
            _ => efforts_of(engine, engine.model.as_deref())
                .into_iter()
                .map(|effort| (spelled_out(effort), String::new(), effort))
                .collect(),
        };
        // One the engine does not list, written in the settings by hand.
        if let Some(set) = set
            .as_deref()
            .filter(|set| rows.iter().all(|row| row.2 != *set))
        {
            rows.insert(0, (spelled_out(set), String::new(), set));
        }
        let own = language.text("Engine default").to_owned();
        rows.insert(0, (own, String::new(), ""));
        Some(ManagementView {
            title: format!("{} · {}", spelled_out(&engine.name), language.text(title)),
            data: Some(json!({"page":page,"id":id})),
            entries: rows
                .into_iter()
                .map(|(label, about, value)| {
                    let checked = set.as_deref().unwrap_or_default() == value;
                    entry(
                        label,
                        about,
                        json!({
                            "action":"set","id":id,"key":key,"checked":checked,
                            "value":value,"change":{key:value},
                        }),
                    )
                })
                .collect(),
            ..ManagementView::default()
        })
    }

    fn engine_form(&self, name: &str, command: &str) -> ManagementView {
        let language = self.language;
        ManagementView {
            title: language.text("Add engine").into(),
            data: Some(json!({"page":"form"})),
            lines: vec![
                language
                    .text("Any program on the computer that speaks the Agent Client Protocol.")
                    .into(),
            ],
            fields: vec![
                field("name", language.text("Name"), name),
                field(
                    "command",
                    language.text("Command and its arguments"),
                    command,
                ),
            ],
            submit: Some(json!({"action":"add"})),
            ..ManagementView::default()
        }
    }

    async fn add_engine(&mut self, input: &Value, client: &ApiClient) -> Result<ManagementView> {
        let name = input["name"].as_str().unwrap_or_default().trim();
        let mut words = split_words(input["command"].as_str().unwrap_or_default());
        ensure!(
            !name.is_empty() && !words.is_empty(),
            "{}",
            self.language.text("Give the engine a name and a command")
        );
        let request = CreateEngineRequest {
            id: id_for(name, &self.engines.list),
            config: EngineInstanceConfig {
                name: Some(name.to_owned()),
                protocol: Some(EngineProtocol::Acp),
                command: Some(words.remove(0)),
                args: Some(words),
                enabled: Some(true),
                ..EngineInstanceConfig::default()
            },
        };
        let engine = client.create_engine(&request).await?;
        let id = engine.id.clone();
        self.notice = self
            .language
            .format("{name} was added.", &[("name", &spelled_out(&engine.name))]);
        let usable = usable(&engine);
        self.adopt_engine(engine);
        if usable {
            self.ask_engine(&id, false, client);
        }
        self.engine_page(&id)
            .context("The engine that was added is not listed")
    }

    /// Run an engine's own sign-in in Pengby's terminal, on the server's
    /// computer, so it works the same over SSH.
    async fn sign_in_to_engine(&mut self, id: &str, client: &ApiClient) -> Result<()> {
        let language = self.language;
        let engine = self.engine(id).cloned().with_context(|| {
            language
                .text("This engine is no longer available.")
                .to_owned()
        })?;
        let method = terminal_sign_in(&engine).with_context(|| {
            language.format(
                "{engine} has no sign-in to run in a terminal",
                &[("engine", &spelled_out(&engine.name))],
            )
        })?;
        // On this computer, the program running now; elsewhere, whatever the
        // server's own is called.
        let pengby = self
            .files_local
            .then(|| std::env::current_exe().ok())
            .flatten()
            .map_or_else(|| "pengby".to_owned(), |path| path.display().to_string());
        let (command, args) = sign_in_command(&engine, method, pengby);
        ensure!(
            !command.is_empty(),
            "{}",
            language.text("This engine is no longer available.")
        );
        let info = client
            .create_pty(&PtyCreateRequest {
                title: Some(engine.name.clone()),
                command: Some(command),
                args,
                ..PtyCreateRequest::default()
            })
            .await?;
        client.connect_pty(info.id, 0);
        self.engines.signing_in = Some((info.id, engine.id.clone()));
        self.terminal = Some(crate::pty_view::TerminalWorkspace::new(vec![info]));
        self.notice = language.format(
            "Signing in to {engine} · Ctrl+] returns to chat",
            &[("engine", &spelled_out(&engine.name))],
        );
        Ok(())
    }

    /// A terminal ended or was left. When a sign-in ran in it, the engine is
    /// asked whether it worked.
    pub(crate) fn sign_in_terminal_left(&mut self, terminal: PtyId, client: &ApiClient) {
        let Some((_, id)) = self
            .engines
            .signing_in
            .take_if(|(signing_in, _)| *signing_in == terminal)
        else {
            return;
        };
        self.notice = self.language.format(
            "Asking {engine}…",
            &[(
                "engine",
                &spelled_out(self.engine(&id).map_or(&id, |engine| &engine.name)),
            )],
        );
        self.engines.checking = Some(id.clone());
        self.ask_engine(&id, true, client);
    }

    /// Show the open `/engines` page as the engines are now, with the
    /// person's place in it kept.
    fn redraw_engine_page(&mut self) {
        if self.management.resource != RESOURCE
            || !matches!(
                self.overlay,
                Overlay::Options {
                    kind: OptionsKind::Management,
                    ..
                }
            )
            || self.management.details
        {
            return;
        }
        let Some(data) = self.management.view.data.clone() else {
            return;
        };
        let view = match data["page"].as_str() {
            Some("list") => Some(self.engine_list_page()),
            Some("engine") => self.engine_page(data["id"].as_str().unwrap_or_default()),
            Some(page @ ("models" | "efforts")) => {
                self.engine_choices(data["id"].as_str().unwrap_or_default(), page)
            }
            _ => return,
        };
        let Some(view) = view else {
            return;
        };
        let place = self.management_place();
        let filter = std::mem::take(&mut self.overlay_filter);
        self.management.view = view;
        self.show_management();
        self.overlay_filter = filter;
        self.return_to_place(place);
    }

    /// The entry the cursor of a management page is on, by what it does.
    fn management_place(&self) -> Option<Value> {
        let Overlay::Options { entries, .. } = &self.overlay else {
            return None;
        };
        let rows = self.filtered_options(entries);
        let index = rows.get(self.selection)?.value.strip_prefix("entry:")?;
        let request = &self
            .management
            .view
            .entries
            .get(index.parse::<usize>().ok()?)?
            .request;
        Some(place_of(request))
    }

    /// Put the cursor back on the entry `place` names, wherever it is now.
    fn return_to_place(&mut self, place: Option<Value>) {
        let Some(place) = place else {
            return;
        };
        let Overlay::Options { entries, .. } = &self.overlay else {
            return;
        };
        let row = self.filtered_options(entries).iter().position(|row| {
            row.value
                .strip_prefix("entry:")
                .and_then(|index| index.parse::<usize>().ok())
                .and_then(|index| self.management.view.entries.get(index))
                .is_some_and(|entry| place_of(&entry.request) == place)
        });
        if let Some(row) = row {
            self.selection = row;
        }
    }

    /// After a switch on an engine's page was flipped: the cursor stays on
    /// it.
    pub(crate) fn stay_on_engine_control(&mut self, request: &Value) {
        if self.management.resource != RESOURCE || !request["key"].is_string() {
            return;
        }
        let mut place = request.clone();
        if let Some(place) = place.as_object_mut() {
            place.remove("value");
        }
        self.return_to_place(Some(place_of(&place)));
    }
}

/// What tells one entry of a page from the others: which engine, which of
/// its controls, whatever the control is set to now, and which value of a
/// list of them.
fn place_of(request: &Value) -> Value {
    let what = request.get("key").unwrap_or(&request["action"]);
    json!([request["id"], what, request["value"]])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_command_splits_as_a_shell_reads_it() {
        for (line, words) in [
            ("", vec![]),
            ("  agent  --acp ", vec!["agent", "--acp"]),
            (
                r#"'/opt/my agent/run' --name "two words" a\ b"#,
                vec!["/opt/my agent/run", "--name", "two words", "a b"],
            ),
            (r#""say \"hi\"" '' x"y"z"#, vec![r#"say "hi""#, "", "xyz"]),
            (r"C:\\bin\\agent.exe", vec![r"C:\bin\agent.exe"]),
        ] {
            assert_eq!(split_words(line), words, "{line}");
        }
    }

    #[test]
    fn an_install_hint_gives_its_command_or_its_page() {
        for (hint, step) in [
            ("Install it with: npm i -g thing", "npm i -g thing"),
            (
                "Get it from https://example.com/get, then sign in.",
                "https://example.com/get",
            ),
            ("It comes with your computer", "It comes with your computer"),
        ] {
            assert_eq!(install_step(hint), step);
        }
    }

    #[test]
    fn a_named_program_gets_a_free_id_the_server_takes() {
        let taken = |id: &str| EngineInfo {
            id: id.into(),
            ..serde_json::from_value(json!({
                "id":"","driverId":"acp","name":"","description":"","protocol":"acp",
                "builtin":false,"available":true,"enabled":true,"autoDelegate":false,
                "directEnabled":true,"sandboxDescription":"","continuationGroup":""
            }))
            .unwrap()
        };
        assert_eq!(id_for("My Agent (beta)", &[]), "my-agent-beta");
        assert_eq!(id_for("Pengby", &[]), "pengby-2");
        assert_eq!(id_for("働く", &[]), "engine");
        assert_eq!(
            id_for("Agent", &[taken("agent"), taken("agent-2")]),
            "agent-3"
        );
    }
}
