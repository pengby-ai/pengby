//! Chats on other vendors' engines, between their turns: which engine a chat
//! may be on, moving it to another, undo, forks and compaction that keep the
//! engine's own conversation honest, and making delegated work a chat.

use std::{path::Path, sync::Arc};

use haarness_protocol::{
    CreateThreadRequest, EngineRef, HandoffMode, HandoffThreadRequest, Item, ItemData,
    PromoteThreadRequest, StartTurnRequest, Thread, ThreadCapabilities, ThreadId, TurnId,
    UpdateThreadRequest,
};
use serde_json::{Value, json};

use super::{
    AgentRuntime, CompactionStop, ContextUsage, FolderAccess, already_compacting, brief,
    catalog_default_model,
    engine_agents::choice_of,
    external::{ENGINE_DEFAULT_MODEL, PendingFork, Seat, SessionNotes, model_or_own},
    resolve_definition_model, turn_admission_lock,
};
use crate::{
    CoreError, CoreResult, CustomAgent, EngineChoice, ExternalApproval, ExternalApprovalAnswer,
    ExternalEngine, ExternalEvent, ExternalQuestions, ExternalSessionRecord, ExternalSessionSetup,
    ExternalStop, ExternalTurnHost, HostCall, ToolDefinition, ToolOutput,
};

/// How much of the account a handoff's divider previews.
const PREVIEW_CHARS: usize = 1_500;
/// How long a stopped compaction may take to end.
const COMPACTION_STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(15);
/// The name of Pengby's own agent beside an engine's.
const NATIVE_NAME: &str = "Pengby";

/// The engine `thread` runs on, unless it is Pengby's own agent.
pub(super) fn engine_of(thread: &Thread) -> Option<&str> {
    thread.engine.as_deref().and_then(EngineRef::instance_id)
}

/// Where a chat goes on after a handoff.
struct Destination {
    engine: EngineRef,
    name: String,
    /// The agent the chat goes on with.
    agent: String,
    provider: String,
    model: String,
    thread_read: bool,
}

impl AgentRuntime {
    /// The engines chats here may run on, when this server runs any.
    #[must_use]
    pub fn engine_port(&self) -> Option<&Arc<dyn crate::ExternalEnginePort>> {
        self.engines.as_ref()
    }

    /// The engine `instance_id`, when a person's own chats may run on it.
    fn chat_engine(&self, instance_id: &str) -> CoreResult<Seat> {
        let seat = Seat::take(self.engines.as_ref(), instance_id)?;
        if seat.engine.direct {
            return Ok(seat);
        }
        Err(CoreError::ProviderUnavailable(format!(
            "{} is not set to run chats. Allow that in Settings → Engines.",
            seat.engine.name
        )))
    }

    /// Whether a message sent during a turn of `thread` can join it.
    pub(super) fn takes_steers(&self, thread: &Thread) -> bool {
        let Some(instance_id) = engine_of(thread) else {
            return true;
        };
        thread.is_subagent
            || self
                .engines
                .as_ref()
                .and_then(|port| port.engine(instance_id))
                .is_some_and(|engine| engine.capabilities.steer)
    }

    /// `thread` with what its engine can do, for a client. Left out where no
    /// engine can be used, as by servers that know of none.
    pub(super) fn described(&self, mut thread: Thread) -> Thread {
        let Some(port) = &self.engines else {
            return thread;
        };
        let capabilities = match engine_of(&thread) {
            None => ThreadCapabilities::native(),
            Some(instance_id) => {
                let engine = port.engine(instance_id);
                let direct = engine.as_ref().is_some_and(|engine| engine.direct);
                let mut capabilities =
                    engine.map_or_else(ThreadCapabilities::default, |engine| engine.capabilities);
                capabilities.promote_to_thread = thread.is_subagent && direct;
                capabilities
            }
        };
        thread.capabilities = Some(Box::new(capabilities));
        thread
    }

    /// Settles a new chat's engine, and its provider and model, which are
    /// the engine's; whether it runs on one.
    pub(super) fn place_new_thread(&self, request: &mut CreateThreadRequest) -> CoreResult<bool> {
        if self.place_with_agent(request)? {
            return Ok(true);
        }
        let Some(instance_id) = request.engine.as_deref().and_then(EngineRef::instance_id) else {
            request.engine = None;
            return Ok(false);
        };
        let seat = self.chat_engine(instance_id)?;
        let engine = &seat.engine;
        if let Some(provider) = &request.provider
            && *provider != engine.instance_id
        {
            return Err(CoreError::Invalid(format!(
                "{} brings its own models: leave the provider out.",
                engine.name
            )));
        }
        match request.agent.as_deref() {
            Some(agent) if self.custom_agent(agent).is_some() => {
                return Err(agents_are_native(&engine.name, agent));
            }
            Some(_) => {}
            // The configured default may be an agent of the person's own.
            None => {
                request.agent = self
                    .components()
                    .config
                    .default_agent
                    .clone()
                    .filter(|agent| self.custom_agent(agent).is_none());
            }
        }
        let asked = EngineChoice::new(request.model.as_deref(), None);
        request.model = Some(model_or_own(&seat.settle(&[asked])?));
        request.provider = Some(engine.instance_id.clone());
        request.engine = Some(Box::new(engine.reference()));
        request.ultracode = Some(false);
        Ok(true)
    }

    /// Refuses a change of `thread` that would move it to another engine
    /// unsaid, and settles one between accounts that share their sessions.
    pub(super) fn settle_update(
        &self,
        thread: &Thread,
        request: &mut UpdateThreadRequest,
    ) -> CoreResult<()> {
        let current = engine_of(thread);
        let named = match request.engine.take().as_deref() {
            Some(EngineRef::External { instance_id, .. }) => Some(Some(instance_id.clone())),
            Some(EngineRef::Native) => Some(None),
            // A provider that is an engine names it too.
            None => request.provider.clone().and_then(|provider| {
                if current.is_some() {
                    return Some(Some(provider));
                }
                let engine = self.engines.as_ref()?.engine(&provider)?;
                (self.components().providers.get(&provider).is_none())
                    .then_some(Some(engine.instance_id))
            }),
        };
        let target = named.unwrap_or_else(|| current.map(str::to_owned));
        let Some(current) = current else {
            return match target {
                None => self.settle_new_agent(thread, request.agent.as_deref()),
                Some(other) => Err(self.needs_handoff(None, Some(&other))),
            };
        };
        let Some(target) = target else {
            return Err(self.needs_handoff(Some(current), None));
        };
        if request.ultracode == Some(true) {
            return Err(CoreError::Invalid(
                "Ultracode is how Pengby's own agent works, so it cannot be turned on for a chat on another engine.".into(),
            ));
        }
        let port = self.engines.as_ref();
        let engine = port.and_then(|port| port.engine(&target));
        if target != current {
            let shared = port
                .and_then(|port| port.engine(current))
                .zip(engine.as_ref())
                .is_some_and(|(from, to)| from.continuation_group == to.continuation_group);
            if !shared {
                return Err(self.needs_handoff(Some(current), Some(&target)));
            }
            let engine = self.chat_engine(&target)?.engine;
            if self.active.contains_key(&thread.id) {
                return Err(CoreError::Conflict(
                    "Wait for the reply to end before you switch accounts.".into(),
                ));
            }
            request.engine = Some(Box::new(engine.reference()));
        }
        self.settle_new_agent(thread, request.agent.as_deref())?;
        request.provider = (target != current).then_some(target);
        if let Some(model) = request.model.take() {
            let on = engine
                .as_ref()
                .map_or(current, |engine| &engine.instance_id);
            let asked = EngineChoice {
                kept: model == thread.model,
                ..EngineChoice::new(Some(&model), None)
            };
            request.model = Some(match port {
                Some(port) => model_or_own(&port.settle(on, &[asked])?),
                None => model,
            });
        }
        Ok(())
    }

    /// Refuses a message that names another engine or provider than its
    /// chat's, or whose engine cannot take turns now, before a turn is stored.
    pub(super) fn settle_turn(
        &self,
        thread: &Thread,
        request: &mut StartTurnRequest,
    ) -> CoreResult<()> {
        let Some(current) = engine_of(thread) else {
            return Ok(());
        };
        if let Some(provider) = request.provider.take()
            && provider != current
        {
            return Err(self.needs_handoff(Some(current), Some(&provider)));
        }
        let seat = Seat::take(self.engines.as_ref(), current)?;
        if !(seat.engine.direct || thread.is_subagent && seat.engine.delegate) {
            return Err(CoreError::ProviderUnavailable(format!(
                "{} is not set to run chats. Allow that in Settings → Engines, or hand the chat over to another engine.",
                seat.engine.name
            )));
        }
        Ok(())
    }

    /// Puts the model and effort a person's message asks for in the words of
    /// its chat's engine, or refuses them as far as the engine has told what
    /// it has.
    pub(super) fn settle_turn_choice(
        &self,
        thread: &Thread,
        request: &mut StartTurnRequest,
    ) -> CoreResult<()> {
        let effort = request.reasoning_effort.as_deref();
        let effort = effort.filter(|effort| *effort != "ultracode");
        let named = request.model.as_deref().filter(|m| *m != thread.model);
        let (Some(current), Some(port)) = (engine_of(thread), &self.engines) else {
            return Ok(());
        };
        if request.synthetic || (named.is_none() && effort.is_none()) {
            return Ok(());
        }
        let asked = EngineChoice {
            kept: named.is_none(),
            ..EngineChoice::new(Some(named.unwrap_or(&thread.model)), effort)
        };
        let fit = port.settle(current, &[asked])?;
        if named.is_some() {
            request.model = Some(model_or_own(&fit));
        }
        // Left to the engine, or its settings' own: not this message's.
        if let Some(effort) = fit.effort.filter(|_| !fit.effort_yields) {
            request.reasoning_effort = Some(effort);
        }
        Ok(())
    }

    /// Refuses to have `thread` go on as an agent that works elsewhere.
    fn settle_new_agent(&self, thread: &Thread, agent: Option<&str>) -> CoreResult<()> {
        let Some(agent) = agent.filter(|agent| *agent != thread.agent) else {
            return Ok(());
        };
        let custom = self.custom_agent(agent);
        if let Some(custom) = custom.as_ref().filter(|_| engine_of(thread).is_some()) {
            super::validate_custom_agent_mode(custom, thread.is_subagent)?;
        }
        self.settle_agent(thread, custom.as_ref(), true)
    }

    pub(super) fn needs_handoff(&self, from: Option<&str>, to: Option<&str>) -> CoreError {
        CoreError::Conflict(format!(
            "This chat runs on {}. To go on with {}, hand it over (POST /v1/threads/{{id}}/handoff).",
            self.engine_name(from),
            self.engine_name(to)
        ))
    }

    pub(super) fn engine_name(&self, instance_id: Option<&str>) -> String {
        let Some(instance_id) = instance_id else {
            return NATIVE_NAME.into();
        };
        self.engines
            .as_ref()
            .and_then(|port| port.engine(instance_id))
            .map_or_else(|| instance_id.to_owned(), |engine| engine.name)
    }

    /// Refuses `what`, a feature of Pengby's own agent, in a chat on another
    /// engine.
    pub(super) fn native_only(&self, thread: &Thread, what: &str) -> CoreResult<()> {
        match engine_of(thread) {
            None => Ok(()),
            current => Err(CoreError::Invalid(format!(
                "{what} on Pengby's own agent only, and this chat runs on {}.",
                self.engine_name(current)
            ))),
        }
    }

    /// The context of a chat on an engine, as the engine last told it.
    pub(super) async fn engine_context(
        &self,
        thread: &Thread,
        mut measured: ContextUsage,
    ) -> CoreResult<ContextUsage> {
        let notes = self
            .repository
            .get_external_session(thread.id)
            .await?
            .map(|record| SessionNotes::of(&record))
            .unwrap_or_default();
        if let Some(tokens) = notes.context_tokens {
            measured.estimate.tokens = tokens;
        }
        measured.window = notes.context_window;
        // The engine decides by itself when it shortens its conversation.
        measured.compact_at = notes.context_window.unwrap_or(u64::MAX);
        Ok(measured)
    }

    /// Drops the engine session of chat `id`: its next turn starts one that
    /// is told of the chat as it is then.
    async fn forget_engine_session(&self, id: ThreadId) -> CoreResult<()> {
        self.repository.delete_external_session(id).await?;
        if let Some(port) = &self.engines {
            port.release(id).await;
        }
        Ok(())
    }

    /// Redo brings back turns the engine's conversation no longer holds.
    pub(super) async fn forget_after_redo(&self, thread: &Thread) {
        if engine_of(thread).is_some()
            && let Err(error) = self.forget_engine_session(thread.id).await
        {
            tracing::warn!(%error, thread = %thread.id, "could not forget an engine session after a redo");
        }
    }

    async fn session_setup(
        &self,
        thread: &Thread,
        engine: &ExternalEngine,
        record: &ExternalSessionRecord,
        notes: &SessionNotes,
    ) -> CoreResult<ExternalSessionSetup> {
        let folder = self.thread_workspace(thread, FolderAccess::Read).await?;
        let agent = self
            .custom_agent(&thread.agent)
            .filter(|agent| agent.external_engine().is_some());
        // As the chat's last turn ran, so the session kept open for it does.
        let effort = self.chat_reasoning_effort(thread.id).await;
        let fit = self.engines.as_ref().map(|port| {
            port.settle(
                &engine.instance_id,
                &[
                    EngineChoice::kept(Some(&thread.model), None),
                    EngineChoice::new(None, effort.as_deref().filter(|e| *e != "ultracode")),
                    EngineChoice::new(None, super::agent_effort(agent.as_ref())),
                ],
            )
        });
        let mut fit = fit.transpose()?.unwrap_or_default();
        if let Some(port) = &self.engines {
            fit = notes.back_to_own(&**port, engine, fit);
        }
        Ok(ExternalSessionSetup {
            thread_id: thread.id,
            instance_id: engine.instance_id.clone(),
            resume: Some(notes.resume(&record.external_session_id)),
            model: fit.model,
            effort: fit.effort,
            effort_yields: fit.effort_yields,
            plan: thread.agent == "plan" || agent.as_ref().is_some_and(CustomAgent::read_only),
            approval_mode: self.approval_modes.mode(thread.id).await,
            instructions: agent
                .and_then(|agent| role_of(&agent, thread.id, &folder.to_string_lossy())),
            folder,
        })
    }

    /// Takes the turns an undo to `boundary` takes back out of the engine's
    /// conversation too, before any file changes. Where the engine cannot,
    /// or does not hold just those turns, its session is dropped instead, so
    /// it never goes on from work the person undid.
    pub(super) async fn rewind_engine(
        &self,
        thread: &Thread,
        items: &[Item],
        boundary: u64,
        until: Option<u64>,
    ) -> CoreResult<()> {
        let Some(instance_id) = engine_of(thread) else {
            return Ok(());
        };
        let Some(mut record) = self.repository.get_external_session(thread.id).await? else {
            return Ok(());
        };
        let mut notes = SessionNotes::of(&record);
        let undone = |turn: TurnId| {
            items.iter().any(|item| {
                item.turn_id == Some(turn)
                    && item.sequence > boundary
                    && until.is_none_or(|until| item.sequence <= until)
            })
        };
        let first = notes.turns.iter().position(|turn| undone(turn.turn));
        // Nothing the engine was told is taken back.
        if first.is_none() && notes.seen <= boundary {
            return Ok(());
        }
        let engine = self
            .engines
            .as_ref()
            .and_then(|port| Some((port, port.engine(instance_id)?)))
            .filter(|(_, engine)| {
                engine.enabled
                    && engine.available
                    && engine.capabilities.rollback_conversation
                    && engine.continuation_group == record.continuation_group
            });
        let taken_back = first.and_then(|first| {
            let (kept, last) = notes.turns.split_at(first);
            let start = &last[0];
            let whole = last
                .iter()
                .all(|turn| turn.id.is_some() && undone(turn.turn));
            // A session that began with the undone work would be left empty,
            // and one told of undone work before then would still know it.
            let clean = start.since > 0 && start.since <= boundary && notes.fork.is_none();
            (whole && clean).then(|| {
                (
                    kept.to_vec(),
                    start.id.clone().unwrap_or_default(),
                    u32::try_from(last.len()).unwrap_or(u32::MAX),
                    start.since,
                )
            })
        });
        let Some(((port, engine), (kept, start, count, since))) = engine.zip(taken_back) else {
            return self.forget_engine_session(thread.id).await;
        };
        let setup = self.session_setup(thread, &engine, &record, &notes).await?;
        port.rollback(setup, &start, count).await.map_err(|error| {
            let why = match error {
                CoreError::Provider(why)
                | CoreError::ProviderUnavailable(why)
                | CoreError::NotFound(why)
                | CoreError::Conflict(why)
                | CoreError::Invalid(why) => why,
                other => other.to_string(),
            };
            CoreError::Conflict(format!(
                "Nothing was undone: {} could not take those turns out of its conversation ({why}).",
                engine.name
            ))
        })?;
        notes.turns = kept;
        notes.seen = since;
        notes.owed.clear();
        notes.context_tokens = None;
        notes.write_to(&mut record);
        if let Err(error) = self.repository.upsert_external_session(record).await {
            // What is stored names turns the engine no longer has.
            self.forget_engine_session(thread.id).await?;
            tracing::warn!(%error, thread = %thread.id, "dropped an engine session whose undo could not be noted");
        }
        Ok(())
    }

    /// Refuses to put files back in `folder` while another chat works there,
    /// when an engine is involved: it writes whenever it likes, and what it
    /// is in the middle of cannot be told from what is undone.
    pub(super) async fn folder_is_free(&self, thread: &Thread, folder: &Path) -> CoreResult<()> {
        let busy: Vec<ThreadId> = self
            .active
            .iter()
            .map(|entry| *entry.key())
            .filter(|id| *id != thread.id)
            .collect();
        for id in busy {
            let other = match self.repository.get_thread(id).await {
                Ok(other) => other,
                Err(CoreError::NotFound(_)) => continue,
                Err(error) => return Err(error),
            };
            if engine_of(thread).is_none() && engine_of(&other).is_none() {
                continue;
            }
            let there = self.thread_workspace(&other, FolderAccess::Read).await;
            if there.is_ok_and(|there| there == folder) {
                return Err(CoreError::Conflict(format!(
                    "Another chat (\"{}\") is working in this folder. Undo or redo once it is done, so its files are not mixed up with these.",
                    other.title
                )));
            }
        }
        Ok(())
    }

    /// Has a fork go on in a copy of its source's engine session, when that
    /// session holds just what the fork holds. Any other fork starts a new
    /// session, told of the chat so far.
    pub(super) async fn copy_engine_session(
        &self,
        source: &Thread,
        fork: &Thread,
        limit: Option<u64>,
    ) -> CoreResult<()> {
        let Some(instance_id) = engine_of(source) else {
            return Ok(());
        };
        let Some(engine) = self
            .engines
            .as_ref()
            .and_then(|port| port.engine(instance_id))
        else {
            return Ok(());
        };
        let Some(mut record) = self.repository.get_external_session(source.id).await? else {
            return Ok(());
        };
        let mut notes = SessionNotes::of(&record);
        if !engine.capabilities.fork_native
            || notes.fork.is_some()
            || !notes.owed.is_empty()
            || source.revert.is_some()
            || self.active.contains_key(&source.id)
            || record.continuation_group != engine.continuation_group
        {
            return Ok(());
        }
        let items = self.repository.list_items(source.id, None).await?;
        let cut = limit.filter(|limit| items.last().is_some_and(|item| item.sequence > *limit));
        let after_turn = match cut {
            None => None,
            Some(cut) => {
                let split = notes.turns.iter().any(|turn| {
                    let mut of_turn = items.iter().filter(|item| item.turn_id == Some(turn.turn));
                    of_turn.clone().any(|item| item.sequence <= cut)
                        && of_turn.any(|item| item.sequence > cut)
                });
                let last = notes.turns.iter().rev().find(|turn| {
                    items
                        .iter()
                        .any(|item| item.turn_id == Some(turn.turn) && item.sequence <= cut)
                });
                match last.and_then(|turn| turn.id.clone()) {
                    Some(id) if !split && engine.capabilities.fork_at_item => Some(id),
                    _ => return Ok(()),
                }
            }
        };
        notes.fork = Some(PendingFork {
            parent: source.id,
            turns: notes.turns.len(),
            after_turn,
        });
        notes.turns.clear();
        notes.seen = cut.map_or(notes.seen, |cut| notes.seen.min(cut));
        record.thread_id = fork.id;
        notes.write_to(&mut record);
        self.repository.upsert_external_session(record).await
    }

    /// Hands chat `id` over to another engine: in place, with a divider
    /// where it changes hands, or as a fork that leaves the chat as it is.
    pub async fn handoff_thread(
        &self,
        id: ThreadId,
        request: HandoffThreadRequest,
    ) -> CoreResult<Thread> {
        let thread = self.repository.get_thread(id).await?;
        if thread.is_subagent {
            return Err(CoreError::Conflict(
                "Another chat handed this work out. Make it a chat of its own first, or hand over the chat it belongs to.".into(),
            ));
        }
        if engine_of(&thread) == request.target_engine.instance_id() {
            return Err(CoreError::Conflict(format!(
                "This chat already runs on {}.",
                self.engine_name(engine_of(&thread))
            )));
        }
        let to = self.destination(&request, &thread)?;
        if let Some(instance_id) = to.engine.instance_id() {
            let mode = self.approval_modes.mode(id).await;
            self.chat_engine(instance_id)?.works_in(mode)?;
        }
        let instructions = request
            .instructions
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty());
        match request.mode {
            HandoffMode::InPlace => self.change_engine(id, to, instructions).await,
            HandoffMode::Fork => {
                let title = request
                    .title
                    .map(|title| haarness_protocol::clean_chat_title(&title))
                    .filter(|title| !title.is_empty());
                let limit = thread.revert.as_ref().map(|state| state.sequence);
                let fork = self.repository.fork_thread(id, title, limit).await?;
                self.publish_created_thread(&fork).await;
                self.change_engine(fork.id, to, instructions).await
            }
        }
    }

    fn destination(
        &self,
        request: &HandoffThreadRequest,
        thread: &Thread,
    ) -> CoreResult<Destination> {
        let asked = request.target_agent.as_deref();
        if let Some(instance_id) = request.target_engine.instance_id() {
            let seat = self.chat_engine(instance_id)?;
            let agent = self.agent_after_handoff(asked, &thread.agent, Some(&seat.engine))?;
            let mut sources = vec![EngineChoice::new(request.target_model.as_deref(), None)];
            sources.extend(
                self.custom_agent(&agent)
                    .filter(|agent| agent.external_engine().is_some())
                    .map(|agent| choice_of(&agent)),
            );
            let fit = seat.settle(&sources)?;
            let engine = seat.engine;
            return Ok(Destination {
                engine: engine.reference(),
                provider: engine.instance_id.clone(),
                model: model_or_own(&fit),
                agent,
                thread_read: engine.capabilities.host_mcp_bridge,
                name: engine.name,
            });
        }
        let components = self.components();
        let providers = components.providers.as_ref();
        let config = &components.config;
        let chosen = match (&request.target_provider, &request.target_model) {
            (None, Some(model)) => {
                resolve_definition_model(providers, config.default_provider.as_deref(), model)?
            }
            (Some(provider), model) => {
                catalog_default_model(providers, Some(provider), model.as_deref())
            }
            (None, None) => match (&config.default_provider, &config.default_model) {
                (Some(provider), Some(model)) => Some((provider.clone(), model.clone())),
                (provider, model) => {
                    catalog_default_model(providers, provider.as_deref(), model.as_deref())
                }
            },
        };
        let (provider, model) = chosen.ok_or_else(|| {
            CoreError::Invalid(
                "Pengby's own agent has no model to use yet. Connect a provider, or name one with its model.".into(),
            )
        })?;
        if providers.get(&provider).is_none() {
            return Err(super::missing_provider(&provider));
        }
        Ok(Destination {
            engine: EngineRef::Native,
            name: NATIVE_NAME.into(),
            agent: self.agent_after_handoff(asked, &thread.agent, None)?,
            provider,
            model,
            // Pengby's own agent reads the chat itself.
            thread_read: false,
        })
    }

    async fn change_engine(
        &self,
        id: ThreadId,
        to: Destination,
        instructions: Option<String>,
    ) -> CoreResult<Thread> {
        let admission_lock = turn_admission_lock(&self.turn_admissions, id);
        let _admission_guard = admission_lock.lock().await;
        if self.active.contains_key(&id) {
            return Err(CoreError::Conflict(
                "Wait for the reply to end, or stop it, before you hand the chat over.".into(),
            ));
        }
        if self.compactions.lock().contains_key(&id) {
            return Err(already_compacting());
        }
        // The next engine is told of the chat as it stands, undone turns out.
        self.confirm_revert_before_compaction(id).await?;
        let before = self.repository.get_thread(id).await?;
        let items = self.repository.list_items(id, None).await?;
        let summary = brief::account(&items, PREVIEW_CHARS)
            .map(|account| brief::middle_cut(&account, PREVIEW_CHARS))
            .unwrap_or_default();
        let from_engine = before.engine.as_deref().cloned().unwrap_or_default();
        self.forget_engine_session(id).await?;
        let agent = (to.agent != before.agent).then(|| to.agent.clone());
        let update = |engine: EngineRef, provider: &str, model: &str, agent: Option<String>| {
            UpdateThreadRequest {
                title: None,
                archived: None,
                agent,
                provider: Some(provider.to_owned()),
                model: Some(model.to_owned()),
                ultracode: (!engine.is_native()).then_some(false),
                engine: Some(Box::new(engine)),
                pinned: None,
            }
        };
        let thread = self
            .repository
            .update_thread(
                id,
                update(to.engine.clone(), &to.provider, &to.model, agent),
            )
            .await?;
        let divider = self
            .repository
            .append_item(
                id,
                None,
                ItemData::Handoff {
                    from_name: self.engine_name(from_engine.instance_id()),
                    from_engine: from_engine.clone(),
                    to_engine: to.engine,
                    to_name: to.name,
                    to_model: (to.model != ENGINE_DEFAULT_MODEL).then_some(to.model),
                    summary,
                    instructions,
                    thread_read_available: to.thread_read,
                },
            )
            .await;
        let divider = match divider {
            Ok(divider) => divider,
            Err(error) => {
                // A chat never changes hands without saying so.
                let undo = UpdateThreadRequest {
                    ultracode: Some(before.ultracode),
                    ..update(
                        from_engine,
                        &before.provider,
                        &before.model,
                        Some(before.agent.clone()),
                    )
                };
                self.repository.update_thread(id, undo).await?;
                return Err(error);
            }
        };
        let root = self.resolve_root(&thread).await;
        let thread = self.described(thread);
        self.events.publish_scoped(
            "item.created",
            Some(id),
            Some(root),
            None,
            Some(divider.id),
            json!(divider),
        );
        self.events.publish_scoped(
            "thread.updated",
            Some(id),
            Some(root),
            None,
            None,
            json!(thread),
        );
        Ok(thread)
    }

    /// Makes delegated work one of the person's own chats, which goes on in
    /// the engine session that did the work.
    pub async fn promote_thread(
        &self,
        id: ThreadId,
        request: PromoteThreadRequest,
    ) -> CoreResult<Thread> {
        let admission_lock = turn_admission_lock(&self.turn_admissions, id);
        let admission_guard = admission_lock.lock().await;
        let thread = self.repository.get_thread(id).await?;
        if !thread.is_subagent {
            return Err(CoreError::Conflict(
                "This is a chat of its own already.".into(),
            ));
        }
        let Some(instance_id) = engine_of(&thread) else {
            return Err(CoreError::Invalid(
                "Only work done by another engine can become a chat of its own.".into(),
            ));
        };
        let owed = self
            .background_tasks
            .get(&id)
            .is_some_and(|task| !task.ended.load(std::sync::atomic::Ordering::SeqCst));
        if self.active.contains_key(&id) || owed {
            return Err(CoreError::Conflict(
                "This work is still going on. Make it a chat once it is done.".into(),
            ));
        }
        let engine = self.chat_engine(instance_id)?.engine;
        // It followed its parent's mode, and goes on in the same.
        let mode = self.approval_modes.mode(id).await;
        let title = request
            .title
            .map(|title| haarness_protocol::clean_chat_title(&title))
            .filter(|title| !title.is_empty());
        let promoted = self
            .repository
            .promote_child_thread(id, engine.reference(), title)
            .await?;
        self.run_stances.started.remove(&id);
        drop(admission_guard);
        self.set_approval_mode(
            id,
            haarness_protocol::SetApprovalModeRequest {
                mode: mode.setting(),
                revision: None,
            },
        )
        .await?;
        let promoted = self.described(promoted);
        self.events
            .publish("thread.updated", Some(id), None, None, json!(promoted));
        Ok(promoted)
    }

    /// Has the engine shorten its own conversation, which leaves the chat's
    /// history as it is.
    pub(super) async fn compact_on_engine(
        &self,
        thread: Thread,
        stop: CompactionStop,
    ) -> CoreResult<Item> {
        let id = thread.id;
        let instance_id = engine_of(&thread).unwrap_or_default();
        let Seat { port, engine } = Seat::take(self.engines.as_ref(), instance_id)?;
        if !engine.capabilities.compact {
            return Err(CoreError::Invalid(format!(
                "{} decides by itself when to shorten its conversation, and cannot be asked to.",
                engine.name
            )));
        }
        let record = self
            .repository
            .get_external_session(id)
            .await?
            .filter(|record| record.continuation_group == engine.continuation_group);
        let Some(mut record) = record else {
            return Err(CoreError::Invalid(format!(
                "{} has no conversation here to shorten yet.",
                engine.name
            )));
        };
        let mut notes = SessionNotes::of(&record);
        let setup = self
            .session_setup(&thread, &engine, &record, &notes)
            .await?;
        let mut turn = tokio::select! {
            biased;
            () = stop.cancel.cancelled() => return Err(stop.ended()),
            turn = port.compact(setup, Arc::new(Unattended)) => turn?,
        };
        let mut problem = None;
        let mut said = String::new();
        let mut usage = None;
        let mut deadline = None;
        let ended = loop {
            let give_up = async {
                match deadline {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                () = stop.cancel.cancelled(), if deadline.is_none() => {
                    deadline = Some(tokio::time::Instant::now() + COMPACTION_STOP_WAIT);
                    let control = Arc::clone(&turn.control);
                    tokio::spawn(async move { control.interrupt().await });
                }
                () = give_up => break None,
                event = turn.events.recv() => match event {
                    None => break None,
                    Some(ExternalEvent::Session { id, .. }) => record.external_session_id = id,
                    Some(ExternalEvent::Text(text)) => said.push_str(&text),
                    Some(ExternalEvent::Usage(used)) => usage = Some(used),
                    Some(ExternalEvent::Limit { message, .. }) => problem = Some(message),
                    Some(ExternalEvent::Problem { message, retrying: false, .. }) => {
                        problem = Some(message);
                    }
                    Some(ExternalEvent::Done { usage: used, stop, session_id, .. }) => {
                        if used.is_some() {
                            usage = used;
                        }
                        if let Some(id) = session_id {
                            record.external_session_id = id;
                        }
                        break Some(stop);
                    }
                    Some(_) => {}
                }
            }
        };
        if deadline.is_some() {
            return Err(stop.ended());
        }
        if ended != Some(ExternalStop::Completed) {
            return Err(CoreError::Provider(problem.unwrap_or_else(|| {
                format!("{} could not shorten its conversation.", engine.name)
            })));
        }
        notes.fork = None;
        // The turns before it are in its summary now, so none of them can be
        // taken back alone.
        for turn in &mut notes.turns {
            turn.id = None;
        }
        notes.context_tokens = usage.as_ref().and_then(|usage| usage.context_tokens);
        if let Some(window) = usage.as_ref().and_then(|usage| usage.context_window) {
            notes.context_window = Some(window);
        }
        notes.write_to(&mut record);
        self.repository.upsert_external_session(record).await?;
        let summary = if said.trim().is_empty() {
            format!(
                "{} shortened its own conversation. The chat's history here is unchanged.",
                engine.name
            )
        } else {
            brief::middle_cut(said.trim(), PREVIEW_CHARS)
        };
        let item = self
            .repository
            .append_item(
                id,
                None,
                ItemData::Compaction {
                    summary,
                    files_touched: Vec::new(),
                    outstanding: Vec::new(),
                    todo_checkpoint: None,
                    tail_start_sequence: Some(haarness_protocol::ENGINE_COMPACTION),
                    kept_sequences: Vec::new(),
                    tool_output_chars: None,
                },
            )
            .await?;
        self.events
            .publish("item.created", Some(id), None, Some(item.id), json!(item));
        self.events.publish(
            "thread.compacted",
            Some(id),
            None,
            Some(item.id),
            json!(item),
        );
        if let Some(hooks) = &self.components().hooks {
            let call = self.hook_call(&thread, None).await;
            hooks.post_compact(&call, "manual", &item).await;
        }
        Ok(item)
    }
}

/// What an engine is told to be: the agent's prompt and the skills it starts
/// with.
pub(super) fn role_of(agent: &CustomAgent, chat: ThreadId, folder: &str) -> Option<String> {
    let role = agent.instructions(&chat.to_string(), folder);
    let role = role.trim();
    (!role.is_empty()).then(|| role.to_owned())
}

/// Nobody answers an engine that only shortens its conversation, which asks
/// for nothing.
struct Unattended;

#[async_trait::async_trait]
impl ExternalTurnHost for Unattended {
    async fn approve(&self, _request: ExternalApproval) -> ExternalApprovalAnswer {
        ExternalApprovalAnswer::Reject { message: None }
    }

    async fn ask(
        &self,
        _request: ExternalQuestions,
    ) -> Option<std::collections::BTreeMap<String, Vec<String>>> {
        None
    }

    fn tools(&self) -> Vec<ToolDefinition> {
        Vec::new()
    }

    async fn call_tool(
        &self,
        _made: &HostCall,
        name: &str,
        _arguments: Value,
    ) -> CoreResult<ToolOutput> {
        Err(CoreError::Invalid(format!("{name} cannot be used now")))
    }
}

/// Why an engine cannot answer as one of Pengby's own agents.
pub(super) fn agents_are_native(engine: &str, agent: &str) -> CoreError {
    CoreError::Invalid(format!(
        "{engine} works as itself and cannot take on your agent \"{agent}\". Use that agent in a chat on Pengby."
    ))
}
