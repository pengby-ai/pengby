//! Turns that run on another vendor's coding agent.
//!
//! Everything around such a turn is Pengby's: who may start it, its stored
//! messages, its events, the queue, its checkpoints for undo, the cards for
//! approvals and questions, and how it ends. Only the loop in the middle is
//! the engine's, reached through [`ExternalEnginePort`]. What the engine
//! reports is stored in the items a chat on Pengby's own agent has, so a
//! client draws both alike.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use haarness_protocol::{
    ApprovalMode, EngineRef, Item, ItemData, ItemId, PermissionOptionInfo, PermissionOptionKind,
    PermissionReply, PermissionReplyDecision, Thread, ThreadId, TurnId,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::{
    ActiveTurn, AnsweredBy, AskPlan, HookAnswer, PendingPermission, PendingQuestion,
    PermissionResolution, ReviewStage, RunnerTask, STOP_HOOK_FEEDBACK, TurnToolInvoker, ask_plans,
    brief, clip_hook_text, delegates,
    engine_agents::Asker,
    engine_threads::{engine_of, role_of},
    hook_block,
    host_calls::HostCalls,
    is_resource_tool, permission_hook_answer, publish_requested, refusal_message, refusal_metadata,
    unconsumed_queued, user_facing_error,
};
use crate::{
    CoreError, CoreResult, CustomAgent, DELEGATE_TOOL, EngineChoice, EngineFit, ExternalApproval,
    ExternalApprovalAnswer, ExternalEngine, ExternalEnginePort, ExternalEvent, ExternalInput,
    ExternalQuestion, ExternalQuestions, ExternalResume, ExternalSessionRecord,
    ExternalSessionSetup, ExternalStop, ExternalTurnControl, ExternalTurnHost, ExternalUsage,
    HostCall, PermissionDecision, ToolDefinition, ToolOutput,
};

/// How long before an engine gives up on a call the agent at work for it goes
/// on in the background: time for the engine to hear so.
const GIVE_UP_MARGIN: Duration = Duration::from_secs(30);
/// How often an agent that started only after that is looked for.
const GIVE_UP_LOOK: Duration = Duration::from_secs(1);

/// The model of a chat that leaves the choice to its engine.
pub(super) const ENGINE_DEFAULT_MODEL: &str = "default";
/// How long a turn goes on listening to an engine it has told to stop. The
/// engine's driver ends it well before.
const STOP_WAIT: Duration = Duration::from_secs(15);
/// The engine turns remembered of a session, for undo.
const TURNS_KEPT: usize = 500;
/// The most of a call's output that is stored.
const OUTPUT_CHARS: usize = 48_000;
/// The most of a running call's output that clients are told.
const PROGRESS_CHARS: usize = 4_000;
/// The most of a call's input a card carries.
const CARD_INPUT_BYTES: usize = 32 * 1024;
/// The most characters of what happened behind an engine's back it is told.
const MEANWHILE_CHARS: usize = 12_000;

/// What runs a chat's turns.
pub(super) enum TurnExecutor {
    /// Pengby's own agent (`RunnerTask::run_inner`).
    Native,
    External(Box<Seat>),
}

/// An engine that can take a turn now.
#[derive(Clone)]
pub(super) struct Seat {
    pub port: Arc<dyn ExternalEnginePort>,
    pub engine: ExternalEngine,
}

impl Seat {
    /// The engine `instance_id`, or in words for the person why it cannot
    /// work now.
    pub fn take(port: Option<&Arc<dyn ExternalEnginePort>>, instance_id: &str) -> CoreResult<Self> {
        let Some(port) = port else {
            return Err(CoreError::ProviderUnavailable(format!(
                "This chat runs on the engine \"{instance_id}\", and this server runs only Pengby's own agent. Hand the chat over to Pengby to go on here."
            )));
        };
        let Some(engine) = port.engine(instance_id) else {
            return Err(CoreError::ProviderUnavailable(format!(
                "The engine \"{instance_id}\" is not in your settings any more. Add it back, or hand the chat over to another engine."
            )));
        };
        let name = &engine.name;
        if !engine.available {
            return Err(CoreError::ProviderUnavailable(format!(
                "{name} was not found on this computer. Install it, or hand the chat over to another engine."
            )));
        }
        if !engine.enabled {
            return Err(CoreError::ProviderUnavailable(format!(
                "{name} is switched off. Turn it on in Settings → Engines, or hand the chat over to another engine."
            )));
        }
        Ok(Self {
            port: Arc::clone(port),
            engine,
        })
    }

    /// See [`ExternalEnginePort::settle`].
    pub fn settle(&self, asked: &[EngineChoice]) -> CoreResult<EngineFit> {
        self.port.settle(&self.engine.instance_id, asked)
    }

    /// Whether the engine can hold itself, or be held, to `mode`.
    pub fn works_in(&self, mode: ApprovalMode) -> CoreResult<()> {
        let modes = &self.engine.capabilities.approval_modes;
        if modes.is_empty() || modes.contains(&mode) {
            return Ok(());
        }
        let offered = modes
            .iter()
            .map(|mode| mode_name(*mode))
            .collect::<Vec<_>>()
            .join(" or ");
        Err(CoreError::Invalid(format!(
            "{} cannot work in {}. Switch this chat to {offered} to use it.",
            self.engine.name,
            mode_name(mode)
        )))
    }
}

const fn mode_name(mode: ApprovalMode) -> &'static str {
    match mode {
        ApprovalMode::Review => "Review",
        ApprovalMode::Auto => "Auto",
        ApprovalMode::Yolo => "Yolo",
    }
}

/// What a turn on an engine tells the rest of Pengby about itself: its
/// failure's wording, the delegating call's progress, and its result.
#[derive(Debug, Clone, Default)]
pub(super) struct EngineProgress {
    pub engine_id: Option<String>,
    pub engine_name: Option<String>,
    pub session_id: Option<String>,
    /// What the engine is doing now.
    pub step: Option<String>,
    /// When the limit the engine ran into ends.
    pub reset_at: Option<DateTime<Utc>>,
    /// Requests refused because nobody could answer them.
    pub refused: u32,
    /// The calls it made.
    pub steps: u64,
    /// The chat the work is done in, once there is one.
    pub child: Option<ThreadId>,
    /// What handed out work runs with, settled before it was asked about.
    pub fit: Option<EngineFit>,
    /// The model and effort the engine says it runs with.
    pub runs: (Option<String>, Option<String>),
}

impl EngineProgress {
    /// Adds what a delegating call shows of its engine to `payload`; nothing
    /// for one of Pengby's own agents.
    pub fn tell(&self, payload: &mut Value, started_at: DateTime<Utc>) {
        let Some(id) = &self.engine_id else {
            return;
        };
        payload["engineId"] = json!(id);
        payload["engineName"] = json!(self.engine_name);
        payload["externalSessionId"] = json!(self.session_id);
        payload["steps"] = json!(self.steps);
        payload["currentStep"] = json!(self.step);
        payload["durationMs"] = json!((Utc::now() - started_at).num_milliseconds().max(0));
        if let Some(fit) = &self.fit {
            tell_fit(fit, payload);
        }
    }

    /// The model and effort the work ran with, as facts for the agent that
    /// handed it out.
    fn facts(&self) -> Vec<String> {
        let (model, effort) = &self.runs;
        let fact = |what: &str, chosen: Option<&String>, own: &Option<String>| match (chosen, own) {
            (Some(chosen), _) => Some(format!("{what}: {chosen}")),
            (None, Some(own)) => Some(format!("{what}: {own} (the engine's default)")),
            (None, None) => None,
        };
        let fit = self.fit.as_ref();
        [
            fact("model", fit.and_then(|fit| fit.model.as_ref()), model),
            fact("effort", fit.and_then(|fit| fit.effort.as_ref()), effort),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// Adds what was chosen of `fit`, and the model's name to show, to what a
/// card reads. What is left to the engine is left out.
pub(super) fn tell_fit(fit: &EngineFit, payload: &mut Value) {
    for (key, value) in [
        ("model", &fit.model),
        ("modelName", &fit.model_name),
        ("effort", &fit.effort),
    ] {
        match (value, payload.as_object_mut()) {
            (Some(value), _) => payload[key] = json!(value),
            (None, Some(payload)) => drop(payload.remove(key)),
            (None, None) => {}
        }
    }
}

/// Work for an engine that Pengby's own agent hands out.
pub(super) struct Delegation {
    pub seat: Seat,
    /// Filled in while the engine works.
    pub report: Arc<Mutex<EngineProgress>>,
    /// The agent of the person's own that does the work; none when it goes
    /// to the engine as itself.
    pub agent: Option<CustomAgent>,
    /// What the chat that hands the work out should know about it.
    pub note: Option<String>,
}

impl Delegation {
    pub fn new(seat: Seat, fit: EngineFit) -> Self {
        Self {
            // Named from the start: a call that does not wait for the work
            // answers before the engine has said anything.
            report: Arc::new(Mutex::new(EngineProgress {
                engine_id: Some(seat.engine.instance_id.clone()),
                engine_name: Some(seat.engine.name.clone()),
                fit: Some(fit),
                ..EngineProgress::default()
            })),
            seat,
            agent: None,
            note: None,
        }
    }

    /// What the chat that hands this work out is told of it, now and when
    /// work that went on in the background ends.
    pub fn handed_out(&self) -> HandedOut {
        HandedOut {
            engine: self.seat.engine.name.clone(),
            report: Arc::clone(&self.report),
            agent: self.agent.as_ref().map(|agent| agent.id.clone()),
            note: self.note.clone(),
        }
    }

    /// Whose models the work runs on, and which.
    pub fn model(&self) -> (String, String) {
        let fit = self.report.lock().fit.clone().unwrap_or_default();
        (self.seat.engine.instance_id.clone(), model_or_own(&fit))
    }

    /// The effort asked for with this work, to go on with later.
    pub fn effort(&self) -> Option<String> {
        let report = self.report.lock();
        let fit = report.fit.as_ref().filter(|fit| !fit.effort_yields)?;
        fit.effort.clone()
    }
}

/// Work another engine does for a chat, in the words that chat reads of it:
/// the same whether its call waited or the result came later.
#[derive(Clone)]
pub(super) struct HandedOut {
    engine: String,
    /// Filled in while the engine works.
    report: Arc<Mutex<EngineProgress>>,
    /// The person's own agent that does the work, by its id.
    agent: Option<String>,
    note: Option<String>,
}

impl HandedOut {
    /// How the work stands, one fact a line, and then `text`.
    fn told(&self, state: &str, text: &str) -> String {
        let report = self.report.lock().clone();
        let mut facts = vec![
            format!("engine: {}", self.engine),
            format!(
                "childThreadId: {}",
                report.child.map(|id| id.to_string()).unwrap_or_default()
            ),
        ];
        if let Some(agent) = &self.agent {
            facts.insert(0, format!("agent: {agent}"));
        }
        facts.extend(report.facts());
        facts.extend(self.note.clone());
        if let Some(session) = &report.session_id {
            facts.push(format!("externalSessionId: {session}"));
        }
        facts.push(format!("state: {state}"));
        facts.push(format!("steps: {}", report.steps));
        if report.refused > 0 {
            facts.push(format!(
                "refusedApprovals: {} (nobody could answer them, so what they were for was not done)",
                report.refused
            ));
        }
        format!("{}\n\n{text}", facts.join("\n"))
    }

    /// Why the work failed, and how a later call goes on with it.
    fn failed(&self, words: &str) -> Option<String> {
        let child = self.report.lock().child?;
        // What a later call names to go on with this work.
        let handle = if self.agent.is_some() {
            "task_id"
        } else {
            "session_id"
        };
        Some(format!(
            "{words}\n\n{} kept its work so far: a call with {handle} {child} goes on from there.",
            self.engine
        ))
    }

    /// The result of work that went on in the background and ended in
    /// `state`, as a call that waited for it would have answered.
    pub fn delivered(&self, state: &str, text: &str) -> String {
        if state == "error" {
            let text = self.failed(text);
            return self.told("failed", text.as_deref().unwrap_or_default());
        }
        self.told(state, text)
    }
}

/// What Pengby remembers of a session beside its id, in
/// [`ExternalSessionRecord::metadata`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct SessionNotes {
    /// The chat's last item when the engine last worked here.
    pub seen: u64,
    /// Messages from before then that never reached it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub owed: Vec<ItemId>,
    /// The engine's turns in order, each with the chat's turn it was for.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub turns: Vec<EngineTurn>,
    /// The session is another chat's, to be copied before it is used.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fork: Option<PendingFork>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    /// The agent of the person's own it last worked as.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// What the engine ran with here before anything else was named.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own_effort: Option<String>,
    /// A model, or an effort, was named in this session once.
    #[serde(skip_serializing_if = "is_false")]
    pub named_model: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub named_effort: bool,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // as serde calls it
fn is_false(flag: &bool) -> bool {
    !flag
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct EngineTurn {
    pub turn: TurnId,
    /// What [`SessionNotes::seen`] was before it: 0 for the turn that began
    /// the session.
    #[serde(default)]
    pub since: u64,
    /// The engine's id for it; none when it gave none or never finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PendingFork {
    pub parent: ThreadId,
    /// How many turns the parent's session had. More by the time the copy is
    /// made, and a copy of its end would hold what the fork never saw.
    pub turns: usize,
    /// The last turn to copy, for an engine that can copy up to one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_turn: Option<String>,
}

impl SessionNotes {
    pub fn of(record: &ExternalSessionRecord) -> Self {
        record
            .metadata
            .as_ref()
            .and_then(|notes| serde_json::from_value(notes.clone()).ok())
            .unwrap_or_default()
    }

    pub fn write_to(&self, record: &mut ExternalSessionRecord) {
        record.metadata = serde_json::to_value(self).ok();
        record.external_cursor = self.turns.iter().rev().find_map(|turn| turn.id.clone());
        record.updated_at = Utc::now();
    }

    /// How to take the session up again.
    pub fn resume(&self, session_id: &str) -> ExternalResume {
        ExternalResume {
            session_id: session_id.to_owned(),
            fork: self.fork.is_some(),
            fork_after_turn: self.fork.as_ref().and_then(|fork| fork.after_turn.clone()),
        }
    }

    /// `fit` with the engine's own model and effort by name where nothing
    /// asks for others any more. Left out, a session taken up again would go
    /// on with those it last ran.
    pub fn back_to_own(
        &self,
        port: &dyn ExternalEnginePort,
        engine: &ExternalEngine,
        mut fit: EngineFit,
    ) -> EngineFit {
        let model_left = self.named_model && fit.model.is_none();
        if model_left {
            // The engine may have dropped the model it ran here since.
            let known = |own: &String| {
                let asked = [EngineChoice::new(Some(own), None)];
                port.settle(&engine.instance_id, &asked).ok()?.model
            };
            let own = self.own_model.as_ref().and_then(known);
            fit.model = own.or_else(|| engine.own_model.clone());
        }
        if fit.effort.is_none() && (self.named_effort || model_left) {
            let runs = engine
                .models
                .iter()
                .find(|model| fit.model.as_ref() == Some(&model.id));
            let takes = |effort: &&String| {
                runs.is_none_or(|model| {
                    model.reasoning_efforts.is_empty() || model.reasoning_efforts.contains(effort)
                })
            };
            let usual = runs.and_then(|model| model.default_reasoning_effort.as_ref());
            fit.effort = [self.own_effort.as_ref(), usual]
                .into_iter()
                .flatten()
                .find(takes)
                .cloned();
            fit.effort_yields = fit.effort.is_some();
        }
        fit
    }

    /// Notes what the engine runs with while that is still its own choice.
    fn runs_with(&mut self, model: Option<&String>, effort: Option<&String>) {
        if self.named_model {
            return;
        }
        self.own_model = model.or(self.own_model.as_ref()).cloned();
        if !self.named_effort {
            self.own_effort = effort.cloned();
        }
    }
}

/// What an engine's request brings to its card that a call of Pengby's own
/// agent has not.
#[derive(Debug, Clone)]
pub(super) struct EngineAsk {
    pub engine_name: String,
    pub override_reason: Option<String>,
    pub options: Vec<PermissionOptionInfo>,
    pub subagent_title: Option<String>,
}

impl EngineAsk {
    /// Whether the engine can be told Always.
    pub fn offers_always(&self) -> bool {
        self.options
            .iter()
            .any(|option| option.kind == PermissionOptionKind::AllowAlways)
    }

    /// What `reply` means to the engine. The option a client names counts as
    /// its kind says; `decision` speaks for an option that is neither a yes
    /// nor a no, and for clients that name none.
    pub fn resolution(&self, reply: PermissionReply) -> PermissionResolution {
        let chosen = reply
            .option_id
            .as_deref()
            .and_then(|id| self.options.iter().find(|option| option.id == id));
        let refused = matches!(reply.decision, PermissionReplyDecision::Refuse);
        let decided = !refused && !matches!(reply.decision, PermissionReplyDecision::Reject);
        let always = !matches!(reply.decision, PermissionReplyDecision::Once);
        let (allowed, always) = match chosen.map(|option| option.kind) {
            Some(PermissionOptionKind::AllowOnce) => (true, false),
            Some(PermissionOptionKind::AllowAlways) => (true, true),
            Some(PermissionOptionKind::RejectOnce | PermissionOptionKind::RejectAlways) => {
                (false, false)
            }
            Some(PermissionOptionKind::Other) => (decided, false),
            None => (decided, decided && always && self.offers_always()),
        };
        PermissionResolution {
            allowed,
            feedback: reply.feedback,
            review: None,
            answered_by: if refused {
                AnsweredBy::Nobody
            } else {
                AnsweredBy::Person
            },
            once: allowed && !always,
            always,
            choice: chosen.map(|option| option.id.clone()),
        }
    }
}

/// A message on its way to the engine.
#[derive(Debug, Clone, Default)]
struct Message {
    input: ExternalInput,
    /// The queued messages it is made of.
    queued: Vec<ItemId>,
}

struct OpenCall {
    tool: String,
    /// The engine's own name for the tool.
    raw_tool: String,
    started: Instant,
}

/// What a live line says of a call, in the engine's words. A title that is
/// only the tool's name says nothing a client cannot say better.
fn step_title(title: &str, raw_tool: &str) -> Option<String> {
    (title != raw_tool).then(|| title.to_owned())
}

/// One turn of a chat on its engine.
struct EngineRun {
    task: Arc<RunnerTask>,
    seat: Seat,
    host: Arc<TurnHost>,
    session: Option<ExternalSessionRecord>,
    notes: SessionNotes,
    /// The turn's own message reached the engine.
    delivered: bool,
    text: String,
    reasoning: String,
    thought_from: Instant,
    /// Whether the engine said anything since its last message.
    spoke: bool,
    calls: HashMap<String, OpenCall>,
    /// Subagents shown as calls of their own, since none started them.
    agents: HashSet<String>,
    usage: Option<ExternalUsage>,
    problem: Option<String>,
    limit: Option<(String, Option<DateTime<Utc>>)>,
}

impl RunnerTask {
    /// Who runs this turn.
    pub(super) fn executor(&self) -> CoreResult<TurnExecutor> {
        let Some(EngineRef::External { instance_id, .. }) = self.thread.engine.as_deref() else {
            return Ok(TurnExecutor::Native);
        };
        let seat = Seat::take(self.engines.as_ref(), instance_id)?;
        let delegated = self.thread.is_subagent;
        if !(seat.engine.direct || delegated && seat.engine.delegate) {
            return Err(CoreError::ProviderUnavailable(format!(
                "{} is not set to run chats. Allow that in Settings → Engines, or hand the chat over to another engine.",
                seat.engine.name
            )));
        }
        Ok(TurnExecutor::External(Box::new(seat)))
    }

    /// The turn's place in its chat, which takes its queued messages.
    pub(super) fn active_turn(&self) -> CoreResult<Arc<ActiveTurn>> {
        self.active
            .get(&self.thread.id)
            .map(|entry| Arc::clone(entry.value()))
            .ok_or_else(|| CoreError::Conflict("turn lost its active queue state".into()))
    }

    pub(super) fn runs_on_engine(&self) -> bool {
        matches!(
            self.thread.engine.as_deref(),
            Some(EngineRef::External { .. })
        )
    }

    /// The turn's loop on an engine, in place of `run_inner`.
    pub(super) async fn run_external(self: Arc<Self>, seat: Seat) -> CoreResult<()> {
        {
            let mut progress = self.engine_progress.lock();
            progress.engine_id = Some(seat.engine.instance_id.clone());
            progress.engine_name = Some(seat.engine.name.clone());
        }
        let mut run = EngineRun::open(self, seat).await?;
        let outcome = run.work().await;
        if outcome.is_err() {
            // What it said before it failed stays in the chat.
            let _ = run.flush().await;
            run.keep_session().await;
        }
        outcome
    }

    /// Whether `who` may have another engine do work from this turn: in a
    /// chat of a person's, in a mode that may change files. What an agent may
    /// not do itself it does not have done by another, and work that was
    /// handed out is never handed on.
    pub(super) fn hands_work_out(
        &self,
        who: Asker,
        agent: &str,
        rules: &crate::PermissionEngine,
    ) -> bool {
        let asks_here = match who {
            Asker::Agent => !self.runs_on_engine(),
            // Nobody is there to see what an engine on a schedule sets going.
            Asker::Engine => {
                self.runs_on_engine()
                    && !self.unattended
                    && !self
                        .agent
                        .custom
                        .as_ref()
                        .is_some_and(CustomAgent::read_only)
            }
            // The command is the person's own, wherever the chat runs.
            Asker::Person => true,
        };
        asks_here
            && self.depth == 0
            && !self.thread.is_subagent
            && !self.workflow_agent
            && self.engines.is_some()
            && agent != "plan"
            && !rules.disables_tool("edit")
    }

    /// The earlier delegation a call goes on with, by its `session_id`: one
    /// this chat handed to the same engine.
    pub(super) async fn delegated_child(
        &self,
        engine: &ExternalEngine,
        arguments: &Value,
    ) -> CoreResult<Option<Thread>> {
        let Some(named) = arguments["session_id"]
            .as_str()
            .map(str::trim)
            .filter(|named| !named.is_empty())
        else {
            return Ok(None);
        };
        // A guess would start the work over and pay for it twice, so an
        // unknown id is an error.
        let unknown = || {
            CoreError::Invalid(format!(
                "session_id \"{named}\" names no work this chat handed out. Use the childThreadId of an earlier result, or leave session_id out to start anew."
            ))
        };
        let id = named.parse::<uuid::Uuid>().map_err(|_| unknown())?;
        let child = match self.repository.get_thread(ThreadId(id)).await {
            Ok(child) => child,
            Err(CoreError::NotFound(_)) => return Err(unknown()),
            Err(error) => return Err(error),
        };
        if child.parent_id != Some(self.thread.id) || !child.is_subagent {
            return Err(unknown());
        }
        if engine_of(&child) != Some(engine.instance_id.as_str()) {
            return Err(CoreError::Invalid(format!(
                "session_id \"{named}\" is not work of {}. Name the engine that did it, or leave session_id out.",
                engine.name
            )));
        }
        Ok(Some(child))
    }

    /// What work on `seat`'s engine runs with, when `asked` ask for it and it
    /// goes on with `before`. Asked before the person is, so a model the
    /// engine does not have is answered at once, and the card tells what
    /// will run.
    pub(super) async fn fit_work(
        &self,
        seat: &Seat,
        mut asked: Vec<EngineChoice>,
        before: Option<&Thread>,
    ) -> CoreResult<EngineFit> {
        let id = &seat.engine.instance_id;
        if asked.iter().any(|choice| !choice.is_open()) {
            seat.port.learn(id, false).await;
        }
        if let Some(child) = before {
            // As it last worked.
            let last = self.repository.last_turn(child.id).await?;
            let model = last.as_ref().map_or(&child.model, |turn| &turn.model);
            let effort = self.runtime_handle().chat_reasoning_effort(child.id).await;
            asked.push(EngineChoice::kept(
                engine_model(model).as_deref(),
                effort.as_deref(),
            ));
        }
        match seat.settle(&asked) {
            // It may have been given new models since it was asked.
            Err(CoreError::Invalid(_)) => {
                seat.port.learn(id, true).await;
                seat.settle(&asked)
            }
            settled => settled,
        }
    }

    /// The delegation a `delegate_harness` call asks for, whose engine the
    /// tool has checked. `arguments` take on the engine's own words for what
    /// was asked.
    pub(super) async fn delegation(&self, arguments: &mut Value) -> CoreResult<Delegation> {
        let instance_id = arguments["engine"].as_str().unwrap_or_default();
        let seat = Seat::take(self.engines.as_ref(), instance_id)?;
        if engine_of(&self.thread) == Some(instance_id) {
            return Err(seat.engine.works_here_already());
        }
        if !seat.engine.delegate {
            return Err(CoreError::PermissionDenied(format!(
                "{} is not set to take work from other chats. The person can allow that in Settings → Engines.",
                seat.engine.name
            )));
        }
        let before = self.delegated_child(&seat.engine, arguments).await?;
        let asked = EngineChoice::new(arguments["model"].as_str(), arguments["effort"].as_str());
        let fit = self.fit_work(&seat, vec![asked], before.as_ref()).await?;
        tell_fit(&fit, arguments);
        Ok(Delegation::new(seat, fit))
    }

    /// Has another engine do the work `arguments` describe, and waits for it
    /// unless it goes on in the background.
    pub(super) async fn run_delegation(
        &self,
        call_id: &str,
        arguments: &Value,
        delegation: Delegation,
    ) -> CoreResult<ToolOutput> {
        let started_at = Utc::now();
        let ended = self.run_child(call_id, arguments, Some(&delegation)).await;
        let own = delegation.handed_out();
        let (state, text, work, started_at) = match ended {
            // Words for work already under way are told as that work stands.
            Ok(child) => match &child.task.handed_out {
                Some(work) if !Arc::ptr_eq(&work.report, &own.report) => {
                    let since = child.info.started_at;
                    (child.state, child.text, work.clone(), since)
                }
                _ => (child.state, child.text, own, started_at),
            },
            Err(CoreError::Cancelled) => return Err(CoreError::Cancelled),
            Err(error) => {
                let words = match &error {
                    CoreError::Tool(words) => words.clone(),
                    other => user_facing_error(other),
                };
                return Err(own.failed(&words).map_or(error, CoreError::Tool));
            }
        };
        let report = work.report.lock().clone();
        let mut metadata = json!({
            "childThreadId": report.child,
            "refusedApprovals": report.refused,
        });
        if let Some(agent) = &work.agent {
            metadata["agent"] = json!(agent);
        }
        report.tell(&mut metadata, started_at);
        metadata["state"] = json!(state);
        metadata["stopped"] = json!(state == "cancelled");
        if state == "running" {
            metadata["background"] = json!(true);
        }
        Ok(ToolOutput {
            text: work.told(state, &text),
            metadata,
        })
    }

    /// A failure on an engine in its own words: it names the engine already,
    /// and what a provider's failure advises (another model, a key) is not
    /// what helps here.
    pub(super) fn engine_failure(&self, error: &CoreError) -> Option<String> {
        if !self.runs_on_engine() {
            return None;
        }
        match error {
            CoreError::Provider(words)
            | CoreError::ProviderUnavailable(words)
            | CoreError::Invalid(words)
            | CoreError::Conflict(words)
            | CoreError::Tool(words) => Some(words.clone()),
            CoreError::Cancelled => None,
            other => Some(user_facing_error(other)),
        }
    }

    /// Names an untitled chat after its first message. An engine's chat
    /// needs no provider, so none is asked for a title.
    async fn name_engine_chat(&self) {
        if self.depth > 0
            || self.request.synthetic
            || self.thread.is_subagent
            || !haarness_protocol::is_untitled_chat_title(&self.thread.title)
        {
            return;
        }
        let Some(line) = crate::wish::opening_line(&self.request.text) else {
            return;
        };
        match self
            .repository
            .update_generated_title(
                self.thread.id,
                haarness_protocol::UNTITLED_CHAT_TITLE,
                &super::shorten_title(&line, 50),
            )
            .await
        {
            Ok(Some(thread)) => {
                let thread = self.runtime_handle().described(thread);
                self.events
                    .publish("thread.updated", Some(thread.id), None, None, json!(thread));
            }
            Ok(None) => {}
            Err(error) => tracing::debug!(%error, "could not name an engine's chat"),
        }
    }
}

impl EngineRun {
    async fn open(task: Arc<RunnerTask>, seat: Seat) -> CoreResult<Self> {
        let host = Arc::new(TurnHost {
            task: Arc::clone(&task),
            engine: seat.engine.clone(),
            calls: HostCalls::new(),
        });
        let mut run = Self {
            session: task.repository.get_external_session(task.thread.id).await?,
            task,
            seat,
            host,
            notes: SessionNotes::default(),
            delivered: false,
            text: String::new(),
            reasoning: String::new(),
            thought_from: Instant::now(),
            spoke: false,
            calls: HashMap::new(),
            agents: HashSet::new(),
            usage: None,
            problem: None,
            limit: None,
        };
        let Some(record) = &run.session else {
            return Ok(run);
        };
        run.notes = SessionNotes::of(record);
        let ours = record.continuation_group == run.seat.engine.continuation_group;
        if !ours || !run.fork_is_current().await? {
            run.drop_session().await;
        } else {
            run.task.engine_progress.lock().session_id = Some(record.external_session_id.clone());
        }
        Ok(run)
    }

    /// Whether a session still to be copied from the parent chat holds what
    /// this fork holds and no more.
    async fn fork_is_current(&self) -> CoreResult<bool> {
        let (Some(fork), Some(record)) = (&self.notes.fork, &self.session) else {
            return Ok(true);
        };
        if fork.after_turn.is_some() {
            return Ok(true);
        }
        if self.task.active.contains_key(&fork.parent) {
            return Ok(false);
        }
        Ok(self
            .task
            .repository
            .get_external_session(fork.parent)
            .await?
            .is_some_and(|parent| {
                parent.external_session_id == record.external_session_id
                    && SessionNotes::of(&parent).turns.len() == fork.turns
            }))
    }

    /// Forgets the session: the engine starts a new one, and is told of the
    /// chat so far.
    async fn drop_session(&mut self) {
        self.session = None;
        self.notes = SessionNotes::default();
        self.task.engine_progress.lock().session_id = None;
        if let Err(error) = self
            .task
            .repository
            .delete_external_session(self.task.thread.id)
            .await
        {
            tracing::warn!(%error, thread = %self.task.thread.id, "could not forget an engine session");
        }
    }

    async fn work(&mut self) -> CoreResult<()> {
        let task = Arc::clone(&self.task);
        task.set_status("thinking", None);
        let opening = self.opening().await?;
        task.name_engine_chat().await;
        // An engine changes files without asking Pengby first, so every turn
        // starts from a checkpoint.
        task.capture_snapshot().await?;
        let mut message = match opening {
            Some(message) => message,
            // The command's agent has answered. This engine is told of it
            // with the next message, like all that happens without it.
            None => {
                let active = task.active_turn()?;
                let accepting = active.accepting.lock().await;
                match self.waiting().await? {
                    Some(next) => next,
                    None => return task.complete_turn(&active, accepting).await,
                }
            }
        };
        let mut continuations = 0_u32;
        loop {
            self.exchange(&message).await?;
            let active = task.active_turn()?;
            let mut accepting = active.accepting.lock().await;
            if let Some(next) = self.waiting().await? {
                drop(accepting);
                message = next;
                continuations = 0;
                continue;
            }
            if task.depth == 0
                && let Some(hooks) = &task.hooks
            {
                // The gate is open while the hooks run: a message sent
                // meanwhile is answered before what they object to.
                drop(accepting);
                task.set_status("done", None);
                let call = task.hook_call(None);
                let feedback = tokio::select! {
                    biased;
                    () = task.cancel.cancelled() => return Err(CoreError::Cancelled),
                    feedback = hooks.stop(&call, continuations > 0) => feedback,
                };
                accepting = active.accepting.lock().await;
                if let Some(next) = self.waiting().await? {
                    drop(accepting);
                    message = next;
                    continuations = 0;
                    continue;
                }
                if let Some(feedback) = feedback {
                    match task.stop_feedback_held_back(false, continuations).await? {
                        Some(reason) => {
                            tracing::info!(thread = %task.thread.id, %reason, "Stop hook feedback not sent to the engine");
                        }
                        None => {
                            task.add_stop_hook_message(&feedback).await?;
                            continuations += 1;
                            drop(accepting);
                            message = Message {
                                input: ExternalInput {
                                    text: format!(
                                        "{STOP_HOOK_FEEDBACK}{}",
                                        hook_block("hook-feedback", &clip_hook_text(&feedback))
                                    ),
                                    images: Vec::new(),
                                },
                                queued: Vec::new(),
                            };
                            continue;
                        }
                    }
                }
            }
            self.keep_session().await;
            return task.complete_turn(&active, accepting).await;
        }
    }

    /// The person's message as the engine gets it: hooks may stop it or add
    /// to it, and a command is expanded. None when it was a command for an
    /// agent of another engine, which has done it.
    async fn opening(&self) -> CoreResult<Option<Message>> {
        let task = &self.task;
        let agent = self.agent();
        let mut text = task.request.text.clone();
        let mut context = String::new();
        if task.depth == 0
            && let Some(hooks) = &task.hooks
        {
            let call = task.hook_call(Some(agent));
            let decision = tokio::select! {
                biased;
                () = task.cancel.cancelled() => return Err(CoreError::Cancelled),
                decision = hooks.user_prompt_submit(&call, &text) => decision,
            };
            if let Some(reason) = decision.block {
                return Err(CoreError::Invalid(format!(
                    "{}{reason}",
                    super::PROMPT_BLOCKED
                )));
            }
            context.extend(decision.context);
        }
        if let Some(command) = &task.command
            && !task.command_started.swap(true, Ordering::SeqCst)
        {
            let invoker = TurnToolInvoker {
                runner: Arc::clone(task),
                agent: agent.into(),
                parent_call_id: format!("command-{}", task.turn.id),
                sequence: std::sync::atomic::AtomicUsize::new(0),
                snippets_ask: true,
            };
            text = crate::definitions::prepare(
                &command.template,
                &task.request.text,
                &command.execution,
                &task.thread.id.to_string(),
                &invoker,
            )
            .await?;
            let updated = task
                .repository
                .prepare_command_input(task.thread.id, task.turn.id, text.clone())
                .await?;
            task.events.publish_scoped(
                "item.updated",
                Some(task.thread.id),
                Some(task.root_thread_id),
                Some(task.turn.id),
                Some(updated.id),
                json!(updated),
            );
            let elsewhere = command.execution.fork
                && command
                    .agent
                    .as_deref()
                    .and_then(|agent| task.live_agent(agent))
                    .is_some_and(|agent| agent.external_engine().is_some());
            if elsewhere {
                task.run_forked_command(agent, command, text).await?;
                return Ok(None);
            }
        }
        let mut input = input_of(text, task.request.attachments.clone()).await;
        if !context.is_empty() {
            input
                .text
                .push_str(&hook_block("hook-context", &clip_hook_text(&context)));
        }
        Ok(Some(Message {
            input,
            queued: Vec::new(),
        }))
    }

    fn agent(&self) -> &str {
        self.task
            .request
            .agent
            .as_deref()
            .unwrap_or(&self.task.thread.agent)
    }

    /// The queued messages the engine has not read, as one to send now.
    /// Callers hold the turn's `accepting` gate, so what a person does with
    /// them is done before this reads them, or refused.
    async fn waiting(&self) -> CoreResult<Option<Message>> {
        let task = &self.task;
        let items = task.repository.list_items(task.thread.id, None).await?;
        let waiting = unconsumed_queued(&items, task.turn.id);
        if !task.active_turn()?.claim_steers(waiting.clone()) {
            return Ok(None);
        }
        let mut message = Message::default();
        for item in items.iter().filter(|item| waiting.contains(&item.id)) {
            if let Some(input) = queued_input(item).await {
                if !message.input.text.is_empty() {
                    message.input.text.push_str("\n\n");
                }
                message.input.text.push_str(&input.text);
                message.input.images.extend(input.images);
            }
            message.queued.push(item.id);
        }
        Ok(Some(message))
    }

    async fn setup(&self) -> CoreResult<ExternalSessionSetup> {
        let task = &self.task;
        let approval_mode = if task.request.auto_approve {
            ApprovalMode::Yolo
        } else {
            task.approval_modes.mode(task.thread.id).await
        };
        self.seat.works_in(approval_mode)?;
        let role = task.engine_role();
        let fit = match task.engine_progress.lock().fit.clone() {
            Some(fit) => fit,
            None => self.seat.settle(&self.asked())?,
        };
        let fit = self
            .notes
            .back_to_own(&*self.seat.port, &self.seat.engine, fit);
        let folder = task.workspace.to_string_lossy();
        let instructions: Vec<String> = role
            .and_then(|agent| role_of(agent, task.thread.id, &folder))
            .into_iter()
            .chain(task.request.instructions.clone())
            .collect();
        Ok(ExternalSessionSetup {
            thread_id: task.thread.id,
            instance_id: self.seat.engine.instance_id.clone(),
            folder: task.workspace.clone(),
            resume: self
                .session
                .as_ref()
                .map(|session| self.notes.resume(&session.external_session_id)),
            model: fit.model,
            effort: fit.effort,
            effort_yields: fit.effort_yields,
            plan: self.agent() == "plan" || role.is_some_and(CustomAgent::read_only),
            approval_mode,
            instructions: (!instructions.is_empty()).then(|| instructions.join("\n\n")),
        })
    }

    /// Who asks for a model or an effort in this chat: the message, then the
    /// chat's agent.
    fn asked(&self) -> Vec<EngineChoice> {
        let task = &self.task;
        let chats = task.thread.model.as_str();
        let model = task.request.model.as_deref().unwrap_or(chats);
        // Ultracode is a way of working of Pengby's own agent.
        let effort = task
            .request
            .reasoning_effort
            .as_deref()
            .filter(|effort| *effort != "ultracode");
        let mut asked = vec![EngineChoice {
            kept: model == chats,
            ..EngineChoice::new(Some(model), effort)
        }];
        if task.request.synthetic {
            // It repeats the effort of an earlier message, whose model the
            // chat may have left since.
            let effort = asked[0].effort.take();
            asked.push(EngineChoice::new(None, effort.as_deref()));
        }
        asked.push(EngineChoice::new(
            None,
            super::agent_effort(task.engine_role()),
        ));
        asked
    }

    /// `message` with what the engine has to know first: the whole chat in
    /// short when it starts a session here, or what went on since it last
    /// worked in it.
    async fn told(&self, message: &Message) -> CoreResult<ExternalInput> {
        let mut input = message.input.clone();
        if self.delivered {
            return Ok(input);
        }
        let task = &self.task;
        let items = task.repository.list_items(task.thread.id, None).await?;
        let before: Vec<Item> = items
            .into_iter()
            .filter(|item| item.turn_id != Some(task.turn.id))
            .collect();
        let mut lead = Vec::new();
        if self.session.is_none() {
            let handoff = before.iter().rev().find_map(|item| match &item.data {
                ItemData::Handoff {
                    to_engine,
                    from_name,
                    instructions,
                    ..
                } if to_engine.instance_id() == Some(self.seat.engine.instance_id.as_str()) => {
                    Some((from_name.clone(), instructions.clone()))
                }
                _ => None,
            });
            if let Some(account) = brief::account(&before, brief::ACCOUNT_CHARS) {
                lead.push(brief::taking_over(
                    &account,
                    handoff.as_ref().map(|(from, _)| from.as_str()),
                    self.seat.engine.capabilities.host_mcp_bridge,
                ));
            }
            if let Some(instructions) = handoff.and_then(|(_, instructions)| instructions) {
                lead.push(format!(
                    "What the person wants you to know about taking over: {instructions}"
                ));
            }
        } else {
            let unseen: Vec<Item> = before
                .into_iter()
                .filter(|item| {
                    self.notes.owed.contains(&item.id)
                        || item.sequence > self.notes.seen
                            && !self
                                .notes
                                .turns
                                .iter()
                                .any(|turn| Some(turn.turn) == item.turn_id)
                })
                .collect();
            if let Some(account) = brief::account(&unseen, MEANWHILE_CHARS) {
                lead.push(brief::meanwhile(&account));
            }
            // What it was told as another agent may still stand in its
            // conversation.
            let now = task.engine_role().map(|agent| agent.id.as_str());
            if let Some(before) = self.notes.agent.as_deref()
                && now != Some(before)
            {
                lead.push(format!(
                    "The person no longer talks to you as the agent \"{before}\": the instructions you had as that agent do not apply any more."
                ));
            }
        }
        if !lead.is_empty() {
            lead.push(std::mem::take(&mut input.text));
            input.text = lead.join("\n\n");
        }
        Ok(input)
    }

    /// Gives the engine `message` and stores what it does with it, until it
    /// is done.
    async fn exchange(&mut self, message: &Message) -> CoreResult<()> {
        let task = Arc::clone(&self.task);
        let host: Arc<dyn ExternalTurnHost> = self.host.clone();
        let mut turn = loop {
            let setup = self.setup().await?;
            let resumed = setup.resume.is_some();
            self.names(&setup).await;
            let input = self.told(message).await?;
            let started = tokio::select! {
                biased;
                () = task.cancel.cancelled() => return Err(CoreError::Cancelled),
                started = self.seat.port.start_turn(setup, input, Arc::clone(&host)) => started,
            };
            match started {
                // Gone, or what was to be copied is not there to copy.
                Err(error)
                    if resumed
                        && !matches!(error, CoreError::Cancelled)
                        && (matches!(error, CoreError::NotFound(_))
                            || self.notes.fork.is_some()) =>
                {
                    tracing::info!(
                        thread = %task.thread.id,
                        engine = %self.seat.engine.instance_id,
                        %error,
                        "the engine cannot take up this chat's session; starting another"
                    );
                    self.drop_session().await;
                    self.delivered = false;
                }
                started => break started?,
            }
        };
        self.delivered = true;
        self.notes.agent = task.engine_role().map(|agent| agent.id.clone());
        self.notes.owed.clear();
        self.notes.turns.push(EngineTurn {
            turn: task.turn.id,
            since: self.notes.seen,
            id: None,
        });
        for item_id in &message.queued {
            task.publish_item(ItemData::QueueConsumed { item_id: *item_id })
                .await?;
        }
        self.thought_from = Instant::now();
        self.spoke = false;
        self.problem = None;
        let active = task
            .active
            .get(&task.thread.id)
            .map(|entry| Arc::clone(entry.value()));
        let steers = self.seat.engine.capabilities.steer;
        let mut stopping = None;
        let ended = loop {
            let give_up = async {
                match stopping {
                    Some(since) => tokio::time::sleep_until(since).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                () = task.cancel.cancelled(), if stopping.is_none() => {
                    stopping = Some(tokio::time::Instant::now() + STOP_WAIT);
                    let control = Arc::clone(&turn.control);
                    tokio::spawn(async move { control.interrupt().await });
                }
                () = give_up => break Err(CoreError::Cancelled),
                event = turn.events.recv() => match event {
                    Some(event) => {
                        match self.take(event).await {
                            Ok(None) => {}
                            Ok(Some(stop)) => break Ok(stop),
                            Err(error) => {
                                turn.control.interrupt().await;
                                break Err(error);
                            }
                        }
                    }
                    None => break Err(CoreError::Provider(format!(
                        "{} stopped working without saying why.",
                        self.seat.engine.name
                    ))),
                },
                () = steer_arrives(active.as_deref()), if steers && stopping.is_none() => {
                    self.offer_steers(turn.control.as_ref()).await?;
                }
            }
        };
        self.flush().await?;
        self.record_usage().await?;
        self.outcome(ended?)
    }

    /// Hands the engine the messages that arrived while it works. One it
    /// does not take waits for its next turn.
    async fn offer_steers(&mut self, control: &dyn ExternalTurnControl) -> CoreResult<()> {
        let task = Arc::clone(&self.task);
        let active = task.active_turn()?;
        // Noted as handed over before any is sent, and read under the same
        // gate a person's change to one passes: the engine gets each as it
        // was left, and nobody is told one was taken back that it got.
        let handed: Vec<Item> = {
            let _accepting = active.accepting.lock().await;
            let items = task.repository.list_items(task.thread.id, None).await?;
            let unread = unconsumed_queued(&items, task.turn.id);
            let mut offered = active.offered_steers.lock();
            items
                .into_iter()
                .filter(|item| unread.contains(&item.id) && offered.insert(item.id))
                .collect()
        };
        for item in handed {
            let id = item.id;
            let Some(input) = queued_input(&item).await else {
                continue;
            };
            if let Err(error) = control.steer(&id.to_string(), input).await {
                tracing::debug!(%error, thread = %task.thread.id, "the engine takes this message when it is done");
            }
        }
        Ok(())
    }

    fn outcome(&mut self, stop: ExternalStop) -> CoreResult<()> {
        let name = &self.seat.engine.name;
        match stop {
            _ if self.task.cancel.is_cancelled() => Err(CoreError::Cancelled),
            ExternalStop::Completed => Ok(()),
            ExternalStop::Cancelled => Err(CoreError::Provider(format!(
                "{name} broke off before it was done. Send a message to have it go on."
            ))),
            ExternalStop::Limit => Err(CoreError::Provider(format!(
                "{name} reached its limit for one turn. Send a message to have it go on."
            ))),
            ExternalStop::Refused => Err(CoreError::Provider(format!(
                "{name}'s model declined to answer this."
            ))),
            ExternalStop::Failed => {
                let problem = self.problem.take();
                let limit = self.limit.take();
                self.task.engine_progress.lock().reset_at =
                    limit.as_ref().and_then(|(_, reset_at)| *reset_at);
                Err(CoreError::Provider(
                    problem
                        .or(limit.map(|(message, _)| message))
                        .unwrap_or_else(|| format!("{name} could not finish this turn.")),
                ))
            }
        }
    }

    /// Stores and tells one event; how the turn ended when it was the last.
    #[allow(clippy::too_many_lines)] // one arm per kind of event
    async fn take(&mut self, event: ExternalEvent) -> CoreResult<Option<ExternalStop>> {
        let task = Arc::clone(&self.task);
        match event {
            ExternalEvent::Session { id, model, effort } => {
                self.runs_with(model, effort).await;
                self.session_opened(id).await;
            }
            ExternalEvent::Text(delta) => {
                self.flush_reasoning().await?;
                self.thought_from = Instant::now();
                self.spoke |= !delta.trim().is_empty();
                self.text.push_str(&delta);
                task.set_status("responding", None);
                self.publish("turn.text_delta", json!({ "delta": delta }));
            }
            ExternalEvent::Reasoning(delta) => {
                self.flush_text().await?;
                self.reasoning.push_str(&delta);
                task.set_status("thinking", None);
                self.publish("turn.reasoning_delta", json!({ "delta": delta }));
            }
            ExternalEvent::CallStarted {
                call_id,
                tool,
                raw_tool,
                title,
                input,
                locations,
                parent_call_id,
            } => {
                self.flush().await?;
                self.spoke = false;
                if tool != raw_tool && self.host.offers(&tool) {
                    self.host.calls.announce(&call_id, &tool, &input);
                }
                let mut about = json!({
                    "engine": self.seat.engine.instance_id,
                    "title": title,
                    "rawTool": raw_tool,
                });
                if !locations.is_empty() {
                    about["locations"] = json!(locations);
                }
                if let Some(parent) = parent_call_id {
                    about["parentCallId"] = json!(parent);
                }
                self.start_call(&call_id, &tool, &title, input, about)
                    .await?;
            }
            ExternalEvent::CallProgress {
                call_id,
                title,
                output,
            } => {
                if let Some(title) = &title {
                    let raw_tool = self.calls.get(&call_id).map(|call| call.raw_tool.as_str());
                    task.engine_progress.lock().step =
                        step_title(title, raw_tool.unwrap_or_default());
                    task.publish_task_update("running");
                }
                self.publish(
                    "tool.progress",
                    json!({
                        "callId": call_id,
                        "title": title,
                        "output": output.as_deref().map(|output| tail(output, PROGRESS_CHARS)),
                    }),
                );
            }
            ExternalEvent::CallEnded {
                call_id,
                tool,
                title,
                output,
                error,
                diffs,
                metadata,
            } => {
                let noted = self.host.calls.end(&call_id);
                let mut about = json!({
                    "engine": self.seat.engine.instance_id,
                    "title": title,
                });
                if !diffs.is_empty() {
                    about["diffs"] = json!(diffs);
                    about["diffsTruncated"] = json!(false);
                }
                if !metadata.is_null() {
                    about["details"] = metadata;
                }
                // What Pengby's own tool says of its work goes before what
                // the engine saw of it.
                if let Value::Object(noted) = noted {
                    if let Some(delegated) = noted.get("engineId") {
                        about["engine"] = delegated.clone();
                    }
                    for (key, value) in noted {
                        about[key] = value;
                    }
                }
                let is_error = error.is_some();
                let output = match error {
                    Some(error) if output.trim().is_empty() => error,
                    Some(error) if !output.contains(&error) => format!("{output}\n\n{error}"),
                    _ => output,
                };
                self.end_call(&call_id, &tool, output, is_error, about)
                    .await?;
            }
            ExternalEvent::Plan(items) => {
                task.publish_item(ItemData::Todo {
                    items: items.clone(),
                })
                .await?;
                self.publish(
                    "todo.updated",
                    json!({ "threadId": task.thread.id, "todos": items }),
                );
            }
            ExternalEvent::AgentStarted {
                id,
                title,
                description,
            } => {
                // Most engines start a subagent with a call, which stands
                // for it already.
                if !self.calls.contains_key(&id) {
                    self.flush().await?;
                    self.agents.insert(id.clone());
                    self.start_call(
                        &id,
                        "task",
                        &title,
                        json!({ "description": title, "prompt": description }),
                        json!({ "engine": self.seat.engine.instance_id, "title": title }),
                    )
                    .await?;
                }
            }
            ExternalEvent::AgentProgress { id, text } => {
                self.publish(
                    "tool.progress",
                    json!({
                        "callId": id,
                        "title": Value::Null,
                        "output": tail(&text, PROGRESS_CHARS),
                    }),
                );
            }
            ExternalEvent::AgentEnded {
                id,
                summary,
                failed,
            } => {
                if self.agents.remove(&id) {
                    self.end_call(
                        &id,
                        "task",
                        summary,
                        failed,
                        json!({ "engine": self.seat.engine.instance_id }),
                    )
                    .await?;
                }
            }
            ExternalEvent::SteerTaken { message_id } => {
                let taken = task.active_turn().ok().and_then(|active| {
                    active
                        .offered_steers
                        .lock()
                        .iter()
                        .copied()
                        .find(|id| id.to_string() == message_id)
                });
                if let Some(item_id) = taken {
                    self.flush().await?;
                    task.publish_item(ItemData::QueueConsumed { item_id })
                        .await?;
                }
            }
            ExternalEvent::Usage(usage) => self.usage = Some(usage),
            ExternalEvent::Limit {
                message,
                reset_at,
                window,
            } => {
                self.publish(
                    "engine.limit",
                    json!({
                        "engineId": self.seat.engine.instance_id,
                        "engineName": self.seat.engine.name,
                        "message": message,
                        "resetAt": reset_at,
                        "window": window,
                    }),
                );
                self.limit = Some((message, reset_at));
            }
            ExternalEvent::Problem {
                message,
                retrying,
                sign_in,
            } => {
                if retrying {
                    task.set_status("retrying", None);
                } else if sign_in {
                    self.problem = Some(format!(
                        "{message} Run `pengby engines login {}` to sign in.",
                        self.seat.engine.instance_id
                    ));
                } else {
                    self.problem = Some(message);
                }
            }
            ExternalEvent::Done {
                text,
                session_id,
                turn_id,
                usage,
                stop,
            } => {
                if let Some(id) = session_id {
                    self.session_opened(id).await;
                }
                // An engine that does not stream sends its reply here.
                if !self.spoke && !text.trim().is_empty() && self.text.trim().is_empty() {
                    self.flush_reasoning().await?;
                    self.publish("turn.text_delta", json!({ "delta": text }));
                    self.text = text;
                }
                if let Some(turn) = self.notes.turns.last_mut() {
                    turn.id = turn_id;
                }
                if usage.is_some() {
                    self.usage = usage;
                }
                return Ok(Some(stop));
            }
        }
        Ok(None)
    }

    async fn start_call(
        &mut self,
        call_id: &str,
        tool: &str,
        title: &str,
        arguments: Value,
        provider_metadata: Value,
    ) -> CoreResult<()> {
        let raw_tool = provider_metadata["rawTool"].as_str().unwrap_or(tool);
        self.calls.insert(
            call_id.to_owned(),
            OpenCall {
                tool: tool.to_owned(),
                raw_tool: raw_tool.to_owned(),
                started: Instant::now(),
            },
        );
        {
            let mut progress = self.task.engine_progress.lock();
            progress.step = step_title(title, raw_tool);
            progress.steps += 1;
        }
        self.task
            .publish_item(ItemData::ToolCall {
                call_id: call_id.to_owned(),
                name: tool.to_owned(),
                arguments,
                provider_metadata,
            })
            .await?;
        self.task.note_call_start(call_id, true);
        self.task.set_status("tool", Some((tool, call_id)));
        Ok(())
    }

    async fn end_call(
        &mut self,
        call_id: &str,
        tool: &str,
        output: String,
        is_error: bool,
        mut metadata: Value,
    ) -> CoreResult<()> {
        let mut name = tool.to_owned();
        if let Some(call) = self.calls.remove(call_id) {
            // The result answers the call under the name it was stored with.
            name = call.tool;
            if metadata["durationMs"].is_null() {
                metadata["durationMs"] = json!(millis(call.started.elapsed()));
            }
        }
        let delegated = delegates(&name);
        self.task
            .publish_item(ItemData::ToolResult {
                call_id: call_id.to_owned(),
                name,
                output: brief::middle_cut(&output, OUTPUT_CHARS),
                is_error,
                metadata,
            })
            .await?;
        if delegated {
            self.task.release_task_delivery(call_id);
        }
        self.thought_from = Instant::now();
        if self.calls.is_empty() {
            self.task.set_status("thinking", None);
        }
        Ok(())
    }

    fn publish(&self, event: &str, payload: Value) {
        self.task.events.publish_scoped(
            event,
            Some(self.task.thread.id),
            Some(self.task.root_thread_id),
            Some(self.task.turn.id),
            None,
            payload,
        );
    }

    async fn flush_text(&mut self) -> CoreResult<()> {
        self.task
            .flush_assistant_segment(&mut self.text, &mut String::new())
            .await
    }

    async fn flush_reasoning(&mut self) -> CoreResult<()> {
        self.task
            .flush_reasoning_segment(&mut self.reasoning, self.thought_from)
            .await
    }

    async fn flush(&mut self) -> CoreResult<()> {
        self.flush_reasoning().await?;
        self.flush_text().await
    }

    /// Notes that the session is told what to run with, before it is: it goes
    /// on with that even if Pengby stops during the turn.
    async fn names(&mut self, setup: &ExternalSessionSetup) {
        let model = self.notes.named_model || setup.model.is_some();
        let effort = self.notes.named_effort || setup.effort.is_some();
        if (model, effort) != (self.notes.named_model, self.notes.named_effort) {
            self.notes.named_model = model;
            self.notes.named_effort = effort;
            self.store_session().await;
        }
    }

    /// Notes the model and effort the engine says it runs with.
    async fn runs_with(&mut self, model: Option<String>, effort: Option<String>) {
        self.notes.runs_with(model.as_ref(), effort.as_ref());
        let task = Arc::clone(&self.task);
        let chats = &task.thread.model;
        // A name the chat was given before the engine told its models.
        let named = model.as_ref().filter(|model| {
            engine_model(chats).is_some()
                && *model != chats
                && task
                    .request
                    .model
                    .as_ref()
                    .is_none_or(|asked| asked == chats)
        });
        if let Some(model) = named {
            let update = haarness_protocol::UpdateThreadRequest {
                model: Some(model.clone()),
                ..haarness_protocol::UpdateThreadRequest::default()
            };
            match task.repository.update_thread(task.thread.id, update).await {
                Ok(thread) => {
                    let thread = task.runtime_handle().described(thread);
                    self.publish("thread.updated", json!(thread));
                }
                Err(error) => {
                    tracing::debug!(%error, "could not note the model an engine's chat runs on");
                }
            }
        }
        let mut progress = task.engine_progress.lock();
        if let Some(fit) = &mut progress.fit
            && fit.effort_yields
        {
            // The engine's own took its place.
            fit.effort = fit.effort.take().filter(|own| effort.as_ref() == Some(own));
        }
        progress.runs = (model, effort);
    }

    /// Remembers the session at once: should Pengby stop during the turn,
    /// the chat goes on with it.
    async fn session_opened(&mut self, id: String) {
        let engine = &self.seat.engine;
        let known = self.notes.fork.is_none()
            && self.session.as_ref().is_some_and(|session| {
                session.external_session_id == id && session.instance_id == engine.instance_id
            });
        if known {
            return;
        }
        self.notes.fork = None;
        self.session = Some(ExternalSessionRecord {
            thread_id: self.task.thread.id,
            instance_id: engine.instance_id.clone(),
            driver_id: engine.driver_id.clone(),
            external_session_id: id.clone(),
            continuation_group: engine.continuation_group.clone(),
            external_cursor: None,
            metadata: None,
            updated_at: Utc::now(),
        });
        self.task.engine_progress.lock().session_id = Some(id);
        self.task.publish_task_update("running");
        self.store_session().await;
    }

    async fn store_session(&mut self) {
        let Some(record) = &mut self.session else {
            return;
        };
        self.notes.write_to(record);
        if let Err(error) = self
            .task
            .repository
            .upsert_external_session(record.clone())
            .await
        {
            tracing::warn!(%error, thread = %self.task.thread.id, "could not remember an engine session");
        }
    }

    /// Notes how far the session has got as the turn ends.
    async fn keep_session(&mut self) {
        let task = Arc::clone(&self.task);
        let Ok(items) = task.repository.list_items(task.thread.id, None).await else {
            return;
        };
        self.notes.seen = items.last().map_or(0, |item| item.sequence);
        let mut owed = unconsumed_queued(&items, task.turn.id);
        if !self.delivered {
            owed.extend(items.iter().find_map(|item| {
                (item.turn_id == Some(task.turn.id)
                    && matches!(item.data, ItemData::UserMessage { queued: false, .. }))
                .then_some(item.id)
            }));
        }
        self.notes.owed.extend(owed);
        let extra = self.notes.turns.len().saturating_sub(TURNS_KEPT);
        self.notes.turns.drain(..extra);
        self.store_session().await;
    }

    async fn record_usage(&mut self) -> CoreResult<()> {
        let Some(usage) = self.usage.take() else {
            return Ok(());
        };
        if usage.context_tokens.is_some() {
            self.notes.context_tokens = usage.context_tokens;
        }
        if usage.context_window.is_some() {
            self.notes.context_window = usage.context_window;
        }
        if usage.input_tokens == 0 && usage.output_tokens == 0 && usage.cost_usd.is_none() {
            return Ok(());
        }
        self.task
            .publish_item(ItemData::Usage {
                prompt: None,
                input_tokens: usage.input_tokens,
                output_tokens: usage.output_tokens,
                cache_read_tokens: usage.cache_read_tokens,
                cache_write_tokens: usage.cache_write_tokens,
                cost_usd: usage.cost_usd,
                estimated: false,
                first_token_ms: None,
                stream_ms: None,
                stream_tokens: None,
                billing_kind: Some(usage.billing_kind),
                stop_reason: None,
            })
            .await?;
        Ok(())
    }
}

/// Resolves when a message arrives for the running turn.
async fn steer_arrives(active: Option<&ActiveTurn>) {
    match active {
        Some(active) => active.steered.notified().await,
        None => std::future::pending().await,
    }
}

pub(super) fn engine_model(model: &str) -> Option<String> {
    let model = model.trim();
    (!model.is_empty() && model != ENGINE_DEFAULT_MODEL).then(|| model.to_owned())
}

/// What a chat notes as its model.
pub(super) fn model_or_own(fit: &EngineFit) -> String {
    fit.model
        .clone()
        .unwrap_or_else(|| ENGINE_DEFAULT_MODEL.into())
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// The end of `text`, which for a running command is what is new.
fn tail(text: &str, limit: usize) -> &str {
    text.char_indices()
        .rev()
        .nth(limit.saturating_sub(1))
        .map_or(text, |(at, _)| &text[at..])
}

async fn queued_input(item: &Item) -> Option<ExternalInput> {
    match &item.data {
        ItemData::UserMessage {
            text, attachments, ..
        } => Some(input_of(text.clone(), attachments.clone()).await),
        _ => None,
    }
}

/// A message as an engine takes it: text files are part of the text, images
/// go along, and any other file is named for the engine to open.
async fn input_of(text: String, attachments: Vec<String>) -> ExternalInput {
    use std::fmt::Write as _;

    if attachments.is_empty() {
        return ExternalInput {
            text,
            images: Vec::new(),
        };
    }
    let read = tokio::task::spawn_blocking(move || {
        let nothing_omitted: HashSet<String> = HashSet::new();
        let (mut text, media) = crate::attachments::for_model(text, attachments, &nothing_omitted);
        let mut images = Vec::new();
        for source in media {
            if let Some(image) = crate::attachments::inline_image(&source) {
                images.push(image);
            } else if let Some(path) = crate::attachments::file_path(&source) {
                let _ = write!(text, "\n[Attached file: {}]", path.display());
            } else {
                let _ = write!(
                    text,
                    "\n[Attachment {} left out: this engine takes only images and files]",
                    crate::attachments::display_name(&source)
                );
            }
        }
        ExternalInput { text, images }
    });
    read.await.unwrap_or_default()
}

/// The chat a turn runs in, as its engine reaches it.
pub(super) struct TurnHost {
    task: Arc<RunnerTask>,
    engine: ExternalEngine,
    /// The engine's open calls to Pengby's own tools.
    calls: HostCalls,
}

/// A call the engine waits for. When it no longer does (it took the call back,
/// or went away), the agent the call started has nobody to report to.
struct AwaitedCall<'a> {
    task: &'a RunnerTask,
    call_id: &'a str,
    name: &'a str,
}

impl Drop for AwaitedCall<'_> {
    fn drop(&mut self) {
        self.task
            .stop_unawaited_agents(&[(self.call_id.to_owned(), self.name.to_owned())]);
    }
}

/// A card for an engine's request. It goes when the request does.
struct Card<'a> {
    task: &'a RunnerTask,
    id: String,
}

impl Drop for Card<'_> {
    fn drop(&mut self) {
        let Some((_, pending)) = self.task.permissions.remove(&self.id) else {
            return;
        };
        self.task.events.publish_scoped(
            "permission.resolved",
            Some(pending.thread_id),
            Some(pending.root_thread_id),
            pending.turn_id,
            None,
            json!({
                "permissionId": self.id,
                "allowed": false,
                "operation": pending.operation,
                "status": "cancelled",
            }),
        );
    }
}

/// A question of an engine's, likewise.
struct QuestionCard<'a> {
    task: &'a RunnerTask,
    id: String,
}

impl Drop for QuestionCard<'_> {
    fn drop(&mut self) {
        let _order = self.task.question_events.lock();
        if let Some((_, pending)) = self.task.questions.remove(&self.id) {
            pending.publish_resolved(&self.task.events, &self.id, "cancelled");
        }
    }
}

impl TurnHost {
    /// Waits for `work`, a call the engine gives up on after `limit`. An agent
    /// it started goes on in the background shortly before: the engine hears
    /// that now, and the chat its result when there is one.
    async fn within(
        &self,
        limit: Duration,
        call_id: &str,
        work: impl Future<Output = CoreResult<ToolOutput>>,
    ) -> CoreResult<ToolOutput> {
        let first = tokio::time::Instant::now() + limit.saturating_sub(GIVE_UP_MARGIN);
        let mut looks = tokio::time::interval_at(first, GIVE_UP_LOOK);
        tokio::pin!(work);
        loop {
            tokio::select! {
                biased;
                result = &mut work => return result,
                _ = looks.tick() => self.task.move_to_background(call_id),
            }
        }
    }

    fn offers(&self, tool: &str) -> bool {
        self.task.tools.get(tool).is_some() || tool.starts_with("pengby_")
    }

    fn agent(&self) -> &str {
        self.task
            .request
            .agent
            .as_deref()
            .unwrap_or(&self.task.thread.agent)
    }

    /// What the engine's own subagent works on, or else what this whole chat
    /// was handed.
    fn working_on(&self, own: Option<String>) -> Option<String> {
        own.or_else(|| {
            self.task
                .thread
                .is_subagent
                .then(|| self.task.thread.title.clone())
        })
    }

    /// The person's rules for what the engine asks, where Pengby knows what
    /// kind of thing it is.
    fn plans(&self, request: &ExternalApproval) -> Vec<AskPlan> {
        let folder = &self.task.workspace;
        let each_file = |tool: &str| {
            request
                .locations
                .iter()
                .flat_map(|path| ask_plans(tool, &json!({ "path": path }), folder))
                .collect()
        };
        match request.tool.as_str() {
            "bash" => command_of(&request.input).map_or_else(Vec::new, |command| {
                let mut arguments = json!({ "command": command });
                if let Some(cwd) = ["cwd", "workdir", "Cwd"]
                    .iter()
                    .find_map(|key| request.input[*key].as_str())
                {
                    arguments["workdir"] = json!(cwd);
                }
                ask_plans("bash", &arguments, folder)
            }),
            tool @ ("read" | "list") => each_file(tool),
            "edit" | "write" | "apply_patch" => each_file("write"),
            "webfetch" => request.input["url"].as_str().map_or_else(Vec::new, |url| {
                ask_plans("webfetch", &json!({ "url": url }), folder)
            }),
            _ => Vec::new(),
        }
    }

    /// Whether `request` is, or may be, about where Pengby keeps sign-ins:
    /// one of its files, whatever the engine calls the tool, or what the
    /// rules judged so. A person answers it in every mode.
    fn about_sign_ins(&self, request: &ExternalApproval) -> bool {
        request.locations.iter().any(|path| {
            crate::permissions::is_credential_store_path(&crate::resolve_permission_path(
                &self.task.workspace,
                path,
            ))
        })
    }

    fn refused_unattended(&self) -> ExternalApprovalAnswer {
        self.task.engine_progress.lock().refused += 1;
        ExternalApprovalAnswer::Reject {
            message: Some(refusal_message(None)),
        }
    }

    fn detail(&self, request: &ExternalApproval) -> Value {
        let mut detail = json!({
            "engine": self.engine.name,
            "tool": request.raw_tool,
            "description": request.title,
        });
        if let Some(command) = command_of(&request.input).filter(|_| request.tool == "bash") {
            detail["command"] = json!(command);
        }
        if let Some(path) = request.locations.first() {
            detail["path"] = json!(path);
        }
        if request.locations.len() > 1 {
            detail["paths"] = json!(request.locations);
        }
        if let Some(url) = request.input["url"].as_str() {
            detail["url"] = json!(url);
        }
        if let Some(reason) = &request.reason {
            detail["reason"] = json!(reason);
        }
        if !request.diffs.is_empty() {
            detail["diffs"] = json!(request.diffs);
        }
        if !request.input.is_null() && request.input.to_string().len() <= CARD_INPUT_BYTES {
            detail["input"] = request.input.clone();
        }
        detail
    }

    async fn card(
        &self,
        request: ExternalApproval,
        plan: AskPlan,
        detail: Value,
        judged: Judged,
    ) -> ExternalApprovalAnswer {
        let task = &self.task;
        let operation = format!(
            "{}:{}",
            plan.permission,
            plan.patterns.first().map_or("*", String::as_str)
        );
        let call_id = request.call_id.clone().unwrap_or_default();
        let id = uuid::Uuid::now_v7().to_string();
        let (sender, receiver) = oneshot::channel();
        let stored = task
            .publish_item(ItemData::PermissionRequest {
                permission_id: id.clone(),
                operation: operation.clone(),
                detail: detail.clone(),
                permission: plan.permission.clone(),
                patterns: plan.patterns.clone(),
                always_patterns: Vec::new(),
                review: None,
            })
            .await;
        if let Err(error) = stored {
            tracing::warn!(%error, thread = %task.thread.id, "could not store an engine's request");
            return ExternalApprovalAnswer::Reject { message: None };
        }
        // Ordered with a change of the chat's mode: either Yolo shows here,
        // or the change finds the request waiting and releases it.
        let gate = task.approval_modes.gate.lock().await;
        // What the engine leaves to a person, and a change of Pengby's own
        // configuration, always ask outside Yolo.
        let forced = request.override_reason.is_some() || judged.protected;
        let yolo_answers = !(judged.sign_ins
            || (forced && crate::shared_chats::contains(task.thread.id, task.root_thread_id)));
        if yolo_answers && task.approval_modes.mode(task.thread.id).await == ApprovalMode::Yolo {
            return ExternalApprovalAnswer::AllowOnce;
        }
        task.permissions.insert(
            id.clone(),
            PendingPermission {
                repository_scope: None,
                forced,
                explicit_operations: Vec::new(),
                operation: operation.clone(),
                permission: plan.permission,
                patterns: plan.patterns,
                globbed: HashMap::new(),
                always_rules: Vec::new(),
                exact_rules: Vec::new(),
                detail,
                script: None,
                thread_id: task.thread.id,
                root_thread_id: task.root_thread_id,
                turn_id: Some(task.turn.id),
                call_id: request.call_id,
                agent: Some(task.thread.agent.clone()),
                created_at: Utc::now(),
                sender,
                announced: true,
                stage: ReviewStage::Unreviewed,
                review: None,
                reviewer: None,
                review_abort: None,
                own_call: false,
                yolo_answers,
                hook_asked: false,
                hook_reason: None,
                engine: Some(EngineAsk {
                    engine_name: self.engine.name.clone(),
                    override_reason: request.override_reason,
                    options: request.options,
                    subagent_title: self.working_on(request.subagent_title),
                }),
            },
        );
        let card = Card {
            task,
            id: id.clone(),
        };
        drop(gate);
        if let Some(pending) = task.permissions.get(&id) {
            publish_requested(&task.events, &id, &pending);
        }
        task.set_status("waiting_permission", Some((&request.tool, &call_id)));
        task.publish_task_update("waiting_permission");
        if let Some(hooks) = &task.hooks {
            let hooks = Arc::clone(hooks);
            let call = task.hook_call(None);
            let message = format!("{} asks: {operation}", self.engine.name);
            tokio::spawn(async move {
                hooks
                    .notification(&call, "permission_prompt", &message)
                    .await;
            });
        }
        let resolution = tokio::select! {
            biased;
            () = task.cancel.cancelled() => None,
            resolution = receiver => resolution.ok(),
        };
        drop(card);
        task.publish_task_update("running");
        let Some(resolution) = resolution else {
            return ExternalApprovalAnswer::Stop;
        };
        task.set_status("tool", Some((&request.tool, &call_id)));
        answer_of(resolution)
    }

    /// Puts one question to the person; none when they did not answer it.
    async fn question(
        &self,
        question: &ExternalQuestion,
        about: Option<&str>,
        call_id: &str,
    ) -> Option<Vec<String>> {
        let task = &self.task;
        let prompt = match about.map(str::trim).filter(|about| !about.is_empty()) {
            Some(about) if about != question.text.trim() => {
                format!("{about}\n\n{}", question.text)
            }
            _ => question.text.clone(),
        };
        let choices: Vec<String> = question
            .choices
            .iter()
            .map(|(label, _)| label.clone())
            .collect();
        // With nothing to choose and nothing to type nobody could answer.
        let custom = question.free_text || choices.is_empty();
        let id = uuid::Uuid::now_v7().to_string();
        let (sender, receiver) = oneshot::channel();
        task.publish_item(ItemData::Question {
            question_id: id.clone(),
            prompt: prompt.clone(),
            choices: choices.clone(),
            multiple: question.multiple,
            custom,
        })
        .await
        .ok()?;
        let card = {
            let _order = task.question_events.lock();
            let pending = PendingQuestion {
                prompt,
                choices: choices.clone(),
                multiple: question.multiple,
                custom,
                thread_id: task.thread.id,
                root_thread_id: task.root_thread_id,
                turn_id: task.turn.id,
                call_id: call_id.to_owned(),
                created_at: Utc::now(),
                sender,
                engine_name: Some(self.engine.name.clone()),
                subagent_title: self.working_on(None),
            };
            pending.publish_requested(&task.events, &id);
            task.questions.insert(id.clone(), pending);
            QuestionCard { task, id }
        };
        task.set_status("waiting_question", Some(("question", call_id)));
        let answer = tokio::select! {
            biased;
            () = task.cancel.cancelled() => None,
            answer = receiver => answer.ok(),
        };
        drop(card);
        task.set_status("thinking", None);
        answer.map(|answer| chosen(&answer, &choices, question.multiple))
    }
}

/// What the rules found an engine's request to be about, beyond a deny.
#[derive(Debug, Clone, Copy)]
struct Judged {
    /// Pengby's own configuration, a line it could not read whole, or
    /// `sign_ins`: outside Yolo a person answers it.
    protected: bool,
    /// Where Pengby keeps sign-ins: a person answers it in Yolo too.
    sign_ins: bool,
}

/// The command an engine wants to run, as one line of shell.
fn command_of(input: &Value) -> Option<String> {
    ["command", "CommandLine", "cmd"]
        .iter()
        .find_map(|key| match &input[*key] {
            Value::String(command) if !command.trim().is_empty() => Some(command.clone()),
            Value::Array(words) => {
                let words: Vec<&str> = words.iter().filter_map(Value::as_str).collect();
                (!words.is_empty()).then(|| shell_words::join(words))
            }
            _ => None,
        })
}

/// The answers a reply holds: clients join the choices of a question that
/// takes several with ", ".
fn chosen(answer: &str, choices: &[String], multiple: bool) -> Vec<String> {
    let answer = answer.trim();
    if !multiple || choices.iter().any(|choice| choice == answer) {
        return vec![answer.to_owned()];
    }
    // A choice may hold a comma itself, so the longest one that fits is
    // taken each time.
    let mut left = answer;
    let mut found = Vec::new();
    while !left.is_empty() {
        let next = choices
            .iter()
            .filter(|choice| {
                left.strip_prefix(choice.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(','))
            })
            .max_by_key(|choice| choice.len());
        let taken = next.map_or_else(|| left.find(',').unwrap_or(left.len()), String::len);
        let (one, rest) = left.split_at(taken);
        if !one.trim().is_empty() {
            found.push(one.trim().to_owned());
        }
        left = rest.trim_start_matches(',').trim_start();
    }
    found
}

fn answer_of(resolution: PermissionResolution) -> ExternalApprovalAnswer {
    let message = resolution
        .feedback
        .map(|feedback| feedback.trim().to_owned())
        .filter(|feedback| !feedback.is_empty());
    match (resolution.choice, resolution.allowed) {
        (Some(id), _) => ExternalApprovalAnswer::Choice { id, message },
        (None, true) if resolution.always => ExternalApprovalAnswer::AllowAlways,
        // Once, or let through by the chat's new mode.
        (None, true) => ExternalApprovalAnswer::AllowOnce,
        (None, false) => ExternalApprovalAnswer::Reject {
            message: if resolution.answered_by == AnsweredBy::Nobody {
                Some(refusal_message(message.as_deref()))
            } else {
                message
            },
        },
    }
}

#[async_trait::async_trait]
impl ExternalTurnHost for TurnHost {
    async fn approve(&self, request: ExternalApproval) -> ExternalApprovalAnswer {
        let task = &self.task;
        if task.cancel.is_cancelled() {
            return ExternalApprovalAnswer::Stop;
        }
        // Pengby's own tools ask when they run, with Pengby's own card.
        if request.host_tool {
            return ExternalApprovalAnswer::AllowOnce;
        }
        let rules = task.permission_engine(self.agent());
        let plans = self.plans(&request);
        let mut allowed = !plans.is_empty();
        // What the person wants to be asked about outside Yolo.
        let mut held = false;
        let mut about = Judged {
            protected: false,
            sign_ins: self.about_sign_ins(&request),
        };
        for plan in &plans {
            for pattern in &plan.patterns {
                let judged = plan.evaluate(&rules, pattern);
                if judged.decision == PermissionDecision::Deny {
                    let rule = judged.matched.unwrap_or_else(|| "policy".into());
                    return ExternalApprovalAnswer::Reject {
                        message: Some(plan.refusal(pattern, &rule)),
                    };
                }
                about.protected |= judged.protected;
                about.sign_ins |= judged.credential_store;
                allowed &= judged.decision == PermissionDecision::Allow && !judged.protected;
                held |= judged.protected
                    || judged.decision == PermissionDecision::Ask
                        && judged.configured
                        && !judged
                            .matched
                            .as_deref()
                            .is_some_and(super::whole_tool_rule);
            }
        }
        about.protected |= about.sign_ins;
        // Yolo approves once whatever no rule denies, what the engine leaves
        // to a person included. Otherwise that goes to one, whatever the
        // rules say, and so does a change of Pengby's configuration. A
        // schedule's own approval covers what is left, and no more.
        let settled = if about.sign_ins {
            false
        } else if task.in_yolo().await {
            true
        } else {
            let approved = allowed || task.request.auto_approve && !about.protected;
            request.routine && !held || request.override_reason.is_none() && approved
        };
        if settled {
            return ExternalApprovalAnswer::AllowOnce;
        }
        let detail = self.detail(&request);
        let plan = card_plan(&request, plans);
        if let Some(hooks) = &task.hooks {
            let call = task.hook_call(Some(self.agent()));
            let answer = tokio::select! {
                biased;
                () = task.cancel.cancelled() => return ExternalApprovalAnswer::Stop,
                answer = permission_hook_answer(hooks.as_ref(), &call, &plan, None, &detail) => answer,
            };
            match answer {
                HookAnswer::Refused(message) => return ExternalApprovalAnswer::Reject { message },
                HookAnswer::Failed(error) => {
                    return ExternalApprovalAnswer::Reject {
                        message: Some(error),
                    };
                }
                HookAnswer::Allowed { .. } if request.override_reason.is_none() => {
                    return ExternalApprovalAnswer::AllowOnce;
                }
                HookAnswer::Allowed { .. } | HookAnswer::Open => {}
            }
        }
        if task.unattended {
            return self.refused_unattended();
        }
        self.card(request, plan, detail, about).await
    }

    async fn ask(&self, request: ExternalQuestions) -> Option<BTreeMap<String, Vec<String>>> {
        // An answer is stored with the chat and shown on every device, which
        // is no place for a password.
        if self.task.unattended
            || request.questions.is_empty()
            || request.questions.iter().any(|question| question.secret)
        {
            return None;
        }
        let call_id = request.call_id.unwrap_or_default();
        let mut answers = BTreeMap::new();
        for (index, question) in request.questions.iter().enumerate() {
            let about = request.message.as_deref().filter(|_| index == 0);
            let answer = self.question(question, about, &call_id).await?;
            answers.insert(question.id.clone(), answer);
        }
        Some(answers)
    }

    fn tools(&self) -> Vec<ToolDefinition> {
        let task = &self.task;
        let rules = task.permission_engine(self.agent());
        let resources = task.reaches_resources(&rules);
        task.tools
            .list_for(task.thread.id)
            .into_iter()
            .filter(|tool| {
                task.tool_enabled(&tool.name)
                    && !rules.hides_tool(&tool.name)
                    && (resources || !is_resource_tool(&tool.name))
            })
            .filter_map(|tool| {
                if tool.name != DELEGATE_TOOL {
                    return Some(tool);
                }
                if !task.hands_work_out(Asker::Engine, self.agent(), &rules) {
                    return None;
                }
                task.tools
                    .get(DELEGATE_TOOL)?
                    .definition_on(&self.engine.instance_id)
            })
            .collect()
    }

    fn tool_server(&self, name: &str) -> Option<String> {
        self.task.tools.tool_server(name)
    }

    async fn call_tool(
        &self,
        made: &HostCall,
        name: &str,
        arguments: Value,
    ) -> CoreResult<ToolOutput> {
        // The card a tool raises, and the agent it starts, point at the
        // engine's call for it.
        let claimed = self.calls.claim(made).await;
        let told = claimed.is_some();
        if let (Some(call_id), Some(cut)) = (&claimed, self.cut_short(name, &arguments)) {
            self.calls.note(call_id, cut);
        }
        let call_id = claimed.unwrap_or_else(|| format!("host-{}", uuid::Uuid::now_v7()));
        let awaited = AwaitedCall {
            task: &self.task,
            call_id: &call_id,
            name,
        };
        let work = self.task.execute_call_for(
            Asker::Engine,
            self.agent(),
            &call_id,
            name,
            arguments,
            false,
            None,
        );
        let result = match self.engine.tool_call_limit {
            Some(limit) if delegates(name) => Box::pin(self.within(limit, &call_id, work)).await,
            _ => work.await,
        };
        drop(awaited);
        match &result {
            Ok(output) => self.calls.note(&call_id, output.metadata.clone()),
            Err(error) => self.calls.note(&call_id, refusal_metadata(error)),
        }
        if !told && delegates(name) {
            // No result of this call will be stored to wait for.
            self.task.release_task_delivery(&call_id);
        }
        result
    }
}

impl TurnHost {
    /// How handed out work reads when the engine's call for it ends before
    /// the work does, as when the person stops the chat; `None` for every
    /// other tool.
    fn cut_short(&self, name: &str, arguments: &Value) -> Option<Value> {
        if !delegates(name) {
            return None;
        }
        let taker = arguments["engine"].as_str().unwrap_or_default();
        let engine = Seat::take(self.task.engines.as_ref(), taker).map(|seat| seat.engine);
        Some(engine.map_or_else(
            |_| json!({"stopped": true}),
            |engine| {
                json!({
                    "stopped": true,
                    "engineId": engine.instance_id,
                    "engineName": engine.name,
                })
            },
        ))
    }
}

/// What a card about `request` names: what the rules were asked, or the
/// engine's own words for a tool Pengby has no rules for.
fn card_plan(request: &ExternalApproval, plans: Vec<AskPlan>) -> AskPlan {
    let mut plans = plans.into_iter().rev();
    if let Some(mut plan) = plans.next() {
        for other in plans.filter(|_| request.tool != "bash") {
            for pattern in other.patterns {
                if !plan.patterns.contains(&pattern) {
                    plan.patterns.push(pattern);
                }
            }
        }
        return plan;
    }
    let permission = match request.tool.as_str() {
        "write" | "apply_patch" => "edit".to_owned(),
        tool => tool.to_owned(),
    };
    let title = brief::one_line(&request.title, 300);
    AskPlan {
        permission,
        patterns: vec![if title.is_empty() {
            request.raw_tool.clone()
        } else {
            title
        }],
        always: Vec::new(),
        external_paths: Vec::new(),
        resolved: Vec::new(),
        shell: None,
        globbed: HashMap::new(),
        own_temp: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn option(id: &str, kind: PermissionOptionKind) -> PermissionOptionInfo {
        PermissionOptionInfo {
            id: id.into(),
            label: id.into(),
            kind,
            description: None,
        }
    }

    fn reply(decision: PermissionReplyDecision, option_id: Option<&str>) -> PermissionReply {
        PermissionReply {
            decision,
            feedback: None,
            option_id: option_id.map(ToOwned::to_owned),
        }
    }

    #[test]
    fn the_answer_a_person_picks_reaches_the_engine_as_it_offered_it() {
        let ask = EngineAsk {
            engine_name: "Codex".into(),
            override_reason: None,
            options: vec![
                option("yes", PermissionOptionKind::AllowOnce),
                option("always", PermissionOptionKind::AllowAlways),
                option("no", PermissionOptionKind::RejectOnce),
                option("sandbox", PermissionOptionKind::Other),
            ],
            subagent_title: None,
        };
        let answer = |decision, id| answer_of(ask.resolution(reply(decision, id)));
        let choice = |id: &str| ExternalApprovalAnswer::Choice {
            id: id.into(),
            message: None,
        };
        // The option decides, even against a decision an old client sends
        // along with it.
        assert_eq!(
            answer(PermissionReplyDecision::Once, Some("no")),
            choice("no")
        );
        assert!(
            !ask.resolution(reply(PermissionReplyDecision::Once, Some("no")))
                .allowed
        );
        assert!(
            ask.resolution(reply(PermissionReplyDecision::Once, Some("sandbox")))
                .allowed
        );
        assert_eq!(
            answer(PermissionReplyDecision::Once, Some("sandbox")),
            choice("sandbox")
        );
        // Without one, or with one the engine never offered, the decision
        // counts.
        assert_eq!(
            answer(PermissionReplyDecision::Once, None),
            ExternalApprovalAnswer::AllowOnce
        );
        assert_eq!(
            answer(PermissionReplyDecision::Always, Some("made-up")),
            ExternalApprovalAnswer::AllowAlways
        );
        assert_eq!(
            answer(PermissionReplyDecision::Reject, None),
            ExternalApprovalAnswer::Reject { message: None }
        );
        assert!(matches!(
            answer(PermissionReplyDecision::Refuse, None),
            ExternalApprovalAnswer::Reject { message: Some(_) }
        ));
        // Always is never read into an engine that does not offer it.
        let once = EngineAsk {
            options: vec![option("yes", PermissionOptionKind::AllowOnce)],
            ..ask
        };
        assert_eq!(
            answer_of(once.resolution(reply(PermissionReplyDecision::Always, None))),
            ExternalApprovalAnswer::AllowOnce
        );
    }

    #[test]
    fn several_choices_are_read_back_from_one_reply() {
        let choices = ["Red".to_owned(), "Blue, dark".to_owned()];
        let read = |answer: &str, multiple| chosen(answer, &choices, multiple);
        assert_eq!(read("Red", false), ["Red"]);
        assert_eq!(read("Blue, dark, Red", true), ["Blue, dark", "Red"]);
        assert_eq!(read("Red, something else", true), ["Red", "something else"]);
        assert_eq!(read("Red, or not", false), ["Red, or not"]);
    }

    #[test]
    fn a_command_is_read_as_text_or_as_words() {
        assert_eq!(
            command_of(&json!({ "command": ["bash", "-lc", "echo hi"] })).as_deref(),
            Some("bash -lc 'echo hi'")
        );
        assert_eq!(
            command_of(&json!({ "CommandLine": "ls" })).as_deref(),
            Some("ls")
        );
        assert_eq!(command_of(&json!({ "command": " " })), None);
    }

    #[test]
    fn the_end_of_a_long_output_is_told() {
        assert_eq!(tail("héllo", 3), "llo");
        assert_eq!(tail("hé", 5), "hé");
    }

    #[test]
    fn a_session_remembers_its_last_named_turn() {
        let turn = TurnId::new();
        let mut record = ExternalSessionRecord {
            thread_id: ThreadId::new(),
            instance_id: "codex".into(),
            driver_id: "codex".into(),
            external_session_id: "s".into(),
            continuation_group: "codex".into(),
            external_cursor: None,
            metadata: None,
            updated_at: Utc::now(),
        };
        let notes = SessionNotes {
            seen: 7,
            turns: vec![
                EngineTurn {
                    turn,
                    since: 0,
                    id: Some("t1".into()),
                },
                EngineTurn {
                    turn,
                    since: 4,
                    id: None,
                },
            ],
            own_model: Some("gpt-5.5".into()),
            named_model: true,
            ..SessionNotes::default()
        };
        notes.write_to(&mut record);
        assert_eq!(record.external_cursor.as_deref(), Some("t1"));
        assert_eq!(SessionNotes::of(&record), notes);
        record.metadata = Some(json!({ "somebody": "else" }));
        assert_eq!(SessionNotes::of(&record), SessionNotes::default());
    }
}
