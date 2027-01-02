//! Agents of the person's own whose file names the engine they work on.
//!
//! The file only chooses. Whether that engine may work, its program, its
//! account and whether it takes work unasked are the person's settings, read
//! here on every use, so an agent a project brings opens nothing. What cannot
//! be done is refused in words: such an agent never works anywhere else.

use std::{borrow::Cow, sync::Arc};

use haarness_protocol::{CreateThreadRequest, EngineRef, Thread, ThreadId};
use serde_json::{Value, json};

use super::{
    AgentRuntime, RunnerTask, agent_effort,
    engine_threads::{agents_are_native, engine_of},
    external::{Delegation, Seat, engine_model, model_or_own, tell_fit},
    validate_custom_agent_mode,
};
use crate::{
    CoreError, CoreResult, CustomAgent, DELEGATE_TOOL, EngineChoice, ExternalEngine,
    ExternalEnginePort, Wish, wish_for_agent, wish_for_engine, words_of_the_person,
};

/// What an agent's engine is asked to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    /// A chat the person writes in.
    Chat,
    /// Work another chat hands out.
    Work,
}

/// Who asked for a `task` call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Asker {
    /// The model, or a skill it loaded.
    Agent,
    /// The person, with a command that names the agent.
    Person,
}

impl Seat {
    /// The engine `agent` is pinned to, ready for `place`; none for an agent
    /// of Pengby's own engine.
    pub fn for_agent(
        port: Option<&Arc<dyn ExternalEnginePort>>,
        agent: &CustomAgent,
        place: Place,
    ) -> CoreResult<Option<Self>> {
        let Some(pin) = agent.external_engine() else {
            return Ok(None);
        };
        let id = &agent.id;
        let refused =
            |why: String| CoreError::ProviderUnavailable(format!("Agent \"{id}\" runs on {why}"));
        let Some((port, engine)) = port.and_then(|port| Some((port, port.named(pin)?))) else {
            return Err(refused(format!(
                "{pin}, which is not available on this server. Set it up in Settings → Engines, or change the agent's engine."
            )));
        };
        let name = &engine.name;
        // Whether it is here comes first: one that is not installed is off
        // too, and turning it on would not help.
        if !engine.available {
            return Err(refused(format!(
                "{name}, which was not found on this computer. Install it, or change the agent's engine."
            )));
        }
        if !engine.enabled {
            return Err(refused(format!(
                "{name}, which is switched off. Turn it on in Settings → Engines."
            )));
        }
        match place {
            Place::Chat if !engine.direct => {
                return Err(refused(format!(
                    "{name}, which is not set to run chats. Allow that in Settings → Engines."
                )));
            }
            Place::Work if !engine.delegate => {
                return Err(refused(format!(
                    "{name}, which is not set to take work from other chats. Allow that in Settings → Engines."
                )));
            }
            Place::Chat | Place::Work => {}
        }
        if agent.read_only() && !engine.plans {
            return Err(CoreError::Invalid(format!(
                "Agent \"{id}\" may not change files, and {name} has no mode that would hold it to that. Give the agent another engine, or let it edit."
            )));
        }
        Ok(Some(Self {
            port: Arc::clone(port),
            engine,
        }))
    }
}

/// The model an agent's file asks for: one of its engine's own, as that
/// engine names it.
pub(super) fn model_of(agent: &CustomAgent) -> Option<String> {
    agent
        .model
        .as_deref()
        .filter(|model| !model.trim().eq_ignore_ascii_case("inherit"))
        .and_then(engine_model)
}

/// The model and effort an agent's file asks its engine for.
pub(super) fn choice_of(agent: &CustomAgent) -> EngineChoice {
    EngineChoice::new(model_of(agent).as_deref(), agent_effort(Some(agent)))
}

/// Whether `agent` is one of the person's own that works on another engine.
fn pinned(agent: &CustomAgent) -> bool {
    agent.external_engine().is_some()
}

/// The agents a chat may start with `task`: one whose engine cannot take
/// work now is left out, and the model reads of the others where they run and
/// whether it may start them by its own choice.
pub(super) fn startable<'a>(
    port: Option<&Arc<dyn ExternalEnginePort>>,
    agents: &'a [CustomAgent],
) -> Cow<'a, [CustomAgent]> {
    if !agents.iter().any(pinned) {
        return Cow::Borrowed(agents);
    }
    let offered = agents.iter().filter_map(|agent| {
        if !pinned(agent) {
            return Some(agent.clone());
        }
        let seat = Seat::for_agent(port, agent, Place::Work).ok()??;
        let when = if seat.engine.auto_delegate {
            ""
        } else {
            ", only when the person asks for it by name"
        };
        Some(CustomAgent {
            description: format!("(on {}{when}) {}", seat.engine.name, agent.description),
            ..agent.clone()
        })
    });
    Cow::Owned(offered.collect())
}

impl AgentRuntime {
    /// Puts a new chat whose agent is pinned to an engine there; whether it
    /// did. An agent and an engine that do not go together are refused.
    pub(super) fn place_with_agent(&self, request: &mut CreateThreadRequest) -> CoreResult<bool> {
        let config = Arc::clone(&self.components().config);
        let named = request.agent.is_some();
        let custom = request
            .agent
            .as_deref()
            .or(config.default_agent.as_deref())
            .and_then(|agent| self.custom_agent(agent))
            .filter(pinned);
        let Some(custom) = custom else {
            return Ok(false);
        };
        let chosen = request.engine.as_deref();
        if !named && chosen.is_some() {
            // The person's choice of engine leaves the default agent out.
            request.agent = Some("build".into());
            return Ok(false);
        }
        let id = &custom.id;
        if request.parent_id.is_some() {
            return Err(CoreError::PermissionDenied(format!(
                "Agent \"{id}\" runs on another engine, and only a chat of the person's own can have it work. Use an agent of Pengby's here."
            )));
        }
        let Some(seat) = Seat::for_agent(self.engines.as_ref(), &custom, Place::Chat)? else {
            return Ok(false);
        };
        let engine = &seat.engine;
        if let Some(chosen) = chosen
            && chosen.instance_id() != Some(engine.instance_id.as_str())
        {
            return Err(CoreError::Invalid(format!(
                "Agent \"{id}\" runs on {}, not on {}. Leave the engine out, or choose another agent.",
                engine.name,
                self.engine_name(chosen.instance_id())
            )));
        }
        // Nobody chose it, and it is a project's: the same as work handed
        // out unasked.
        if !named && custom.project && !engine.auto_delegate {
            return Err(CoreError::PermissionDenied(format!(
                "This project's default agent \"{id}\" runs on {}. Choose that agent yourself to start a chat with it, or choose another one.",
                engine.name
            )));
        }
        if let Some(provider) = &request.provider
            && *provider != engine.instance_id
        {
            return Err(CoreError::Invalid(format!(
                "Agent \"{id}\" runs on {}, which brings its own models: leave the provider out.",
                engine.name
            )));
        }
        // Asking for "default" leaves the model to the engine, not the agent.
        let asked = EngineChoice::new(request.model.as_deref(), None);
        let fit = seat.settle(&[asked, choice_of(&custom)])?;
        request.model = Some(model_or_own(&fit));
        request.provider = Some(engine.instance_id.clone());
        request.engine = Some(Box::new(engine.reference()));
        request.ultracode = Some(false);
        request.agent = Some(custom.id.clone());
        Ok(true)
    }

    /// Whether `agent` may answer in `thread`, whose engine never changes
    /// unsaid. `chosen` just now, an agent of another engine asks for the
    /// chat to be handed over; as the chat's own it says what is wrong.
    pub(super) fn settle_agent(
        &self,
        thread: &Thread,
        agent: Option<&CustomAgent>,
        chosen: bool,
    ) -> CoreResult<()> {
        let Some(agent) = agent else {
            return Ok(());
        };
        let current = engine_of(thread);
        if !pinned(agent) {
            // The chat's own is left as it is: a built-in agent the person
            // gave another prompt is every engine chat's agent.
            return match current {
                Some(current) if chosen => Err(agents_are_native(
                    &self.engine_name(Some(current)),
                    &agent.id,
                )),
                _ => Ok(()),
            };
        }
        let place = if thread.is_subagent {
            Place::Work
        } else {
            Place::Chat
        };
        let Some(seat) = Seat::for_agent(self.engines.as_ref(), agent, place)? else {
            return Ok(());
        };
        let engine = &seat.engine;
        if current == Some(engine.instance_id.as_str()) {
            return Ok(());
        }
        if chosen {
            return Err(self.needs_handoff(current, Some(&engine.instance_id)));
        }
        // The person moved the chat to another account of the same engine.
        let shared = current
            .and_then(|current| seat.port.engine(current))
            .is_some_and(|here| here.continuation_group == engine.continuation_group);
        if shared {
            return Ok(());
        }
        Err(CoreError::Invalid(format!(
            "Agent \"{}\" runs on {}, and this chat on {}. Hand the chat over to go on with that agent, or choose another one.",
            agent.id,
            engine.name,
            self.engine_name(current)
        )))
    }

    /// The agent a chat goes on with after it is handed to `engine` (none
    /// for Pengby's own): the one asked for, else its own where that one
    /// works there, else Pengby's usual one.
    pub(super) fn agent_after_handoff(
        &self,
        asked: Option<&str>,
        before: &str,
        engine: Option<&ExternalEngine>,
    ) -> CoreResult<String> {
        let fits = |agent: &CustomAgent| -> CoreResult<bool> {
            let seat = Seat::for_agent(self.engines.as_ref(), agent, Place::Chat)?;
            Ok(seat.map(|seat| seat.engine.instance_id)
                == engine.map(|engine| engine.instance_id.clone()))
        };
        let Some(asked) = asked.map(str::trim).filter(|asked| !asked.is_empty()) else {
            let stays = match self.custom_agent(before) {
                None => true,
                Some(agent) => {
                    fits(&agent).unwrap_or(false)
                        && validate_custom_agent_mode(&agent, false).is_ok()
                }
            };
            return Ok(if stays { before } else { "build" }.to_owned());
        };
        let disabled = &self.components().config.disabled_agents;
        if disabled.iter().any(|name| name == asked) {
            return Err(CoreError::Invalid(format!("Agent is disabled: {asked}")));
        }
        let Some(agent) = self.custom_agent(asked) else {
            return if crate::builtin_profiles().iter().any(|p| p.id == asked) {
                Ok(asked.to_owned())
            } else {
                Err(CoreError::Invalid(format!("Unknown agent: {asked}")))
            };
        };
        validate_custom_agent_mode(&agent, false)?;
        if fits(&agent)? {
            return Ok(agent.id);
        }
        let name = engine.map(|engine| engine.name.clone());
        if !pinned(&agent) {
            return Err(agents_are_native(&name.unwrap_or_default(), &agent.id));
        }
        Err(CoreError::Invalid(format!(
            "Agent \"{}\" does not run on {}. Hand the chat over to its own engine, or choose another agent.",
            agent.id,
            name.unwrap_or_else(|| self.engine_name(None))
        )))
    }

    /// The engine the agent `id` runs on, as clients name it: the engine's
    /// id, `native` for an agent that asks for Pengby's, the file's own word
    /// when this server has no such engine, and none when the file has none.
    pub(super) fn engine_label(&self, agent: &CustomAgent) -> Option<String> {
        if agent.wants_native() {
            return Some("native".into());
        }
        let pin = agent.external_engine()?;
        Some(
            self.engines
                .as_ref()
                .and_then(|port| port.named(pin))
                .map_or_else(|| pin.to_owned(), |engine| engine.instance_id),
        )
    }

    /// Whether a message to `thread` that names `agent`, or the command
    /// `command`, has another engine do work.
    #[must_use]
    pub fn starts_engine_work(&self, agent: Option<&str>, command: Option<&str>) -> bool {
        let on_engine = |agent: &str| self.custom_agent(agent).as_ref().is_some_and(pinned);
        if agent.is_some_and(on_engine) {
            return true;
        }
        command.is_some_and(|name| {
            self.live_commands
                .read()
                .iter()
                .find(|command| command.name.eq_ignore_ascii_case(name))
                .and_then(|command| command.agent.as_deref())
                .is_some_and(on_engine)
        })
    }

    /// Whether a new chat that names `agent`, or takes the default one,
    /// starts on another engine.
    #[must_use]
    pub fn new_chat_on_engine(&self, agent: Option<&str>, engine: Option<&EngineRef>) -> bool {
        match engine {
            Some(engine) => !engine.is_native(),
            None => {
                let config = Arc::clone(&self.components().config);
                self.starts_engine_work(agent.or(config.default_agent.as_deref()), None)
            }
        }
    }
}

/// The agent a `task` call is for, when it works on another engine, and its
/// earlier work the call goes on with.
pub(super) struct EngineTask {
    agent: CustomAgent,
    child: Option<Thread>,
}

impl RunnerTask {
    /// The rules and role of the chat's agent come from its file only where
    /// that file pins the engine the chat is on.
    pub(super) fn engine_role(&self) -> Option<&CustomAgent> {
        self.agent.custom.as_ref().filter(|agent| pinned(agent))
    }

    /// Whether `arguments` of a `task` call are for an agent of another
    /// engine: the one it names, or the one whose work `task_id` is.
    pub(super) async fn engine_task(&self, arguments: &Value) -> CoreResult<Option<EngineTask>> {
        let word = |keys: [&str; 2]| {
            keys.into_iter()
                .find_map(|key| arguments[key].as_str())
                .map(str::trim)
                .filter(|word| !word.is_empty())
        };
        // As for Pengby's own agents, an id that names no chat is no id.
        let child = match word(["task_id", "taskId"]).and_then(|id| id.parse().ok()) {
            Some(id) => match self.repository.get_thread(ThreadId(id)).await {
                Ok(child) => Some(child),
                Err(CoreError::NotFound(_)) => None,
                Err(error) => return Err(error),
            },
            None => None,
        };
        let own =
            child.filter(|child| child.is_subagent && child.parent_id == Some(self.thread.id));
        let named = word(["agent", "subagent_type"])
            .or_else(|| own.as_ref().map(|child| child.agent.as_str()));
        let Some(agent) = named.and_then(|id| self.live_agent(id)).filter(pinned) else {
            return Ok(None);
        };
        Ok(Some(EngineTask { agent, child: own }))
    }

    /// A `task` call for an agent on another engine as the delegation it is,
    /// once the person's settings and words let it be one: the same gate as
    /// [`DELEGATE_TOOL`], with the agent's name for the engine's.
    pub(super) async fn hand_to_agent(
        &self,
        calling: &str,
        task: EngineTask,
        arguments: &Value,
        who: Asker,
    ) -> CoreResult<(Value, Delegation)> {
        let EngineTask { agent, child } = task;
        let id = agent.id.clone();
        if self.config.disabled_agents.contains(&id) {
            return Err(CoreError::Invalid(format!("Agent is disabled: {id}")));
        }
        validate_custom_agent_mode(&agent, true)?;
        let Some(seat) = Seat::for_agent(self.engines.as_ref(), &agent, Place::Work)? else {
            return Err(CoreError::Invalid(format!("Unknown agent: {id}")));
        };
        let engine = seat.engine.clone();
        let rules = self.permission_engine(calling);
        let may = match who {
            Asker::Agent => self.hands_work_out(calling, &rules),
            // The command is the person's own, so a chat on another engine
            // may run it too.
            Asker::Person => self.may_delegate(calling, &rules),
        };
        if !may || !self.tool_enabled(DELEGATE_TOOL) || rules.disables_tool(DELEGATE_TOOL) {
            return Err(CoreError::PermissionDenied(format!(
                "Agent \"{id}\" runs on {}. Only a chat the person writes in, and that may change files and hand out work, can have it do something. Do this yourself.",
                engine.name
            )));
        }
        if who == Asker::Agent {
            self.person_wants(&agent, &engine).await?;
        }
        if let Some(child) = &child
            && engine_of(child) != Some(engine.instance_id.as_str())
        {
            return Err(CoreError::Invalid(format!(
                "task_id {} was not done on {}, where agent \"{id}\" runs now. Leave task_id out to start anew.",
                child.id, engine.name
            )));
        }
        let asked = arguments["model"]
            .as_str()
            .map(str::trim)
            .filter(|model| !model.is_empty() && !model.eq_ignore_ascii_case("inherit"));
        // A model the person's command names comes before the agent's own.
        // Any other is one of Pengby's, which mean nothing there.
        let ours = |model: &str| {
            model
                .split_once('/')
                .is_some_and(|(provider, _)| self.providers.get(provider).is_some())
        };
        let named = asked.filter(|model| who == Asker::Person && !ours(model));
        let note = asked.filter(|_| named.is_none()).map(|asked| {
            format!("note: {asked} was not used, this agent and its engine choose the model")
        });
        let sources = vec![EngineChoice::new(named, None), choice_of(&agent)];
        let fit = self.fit_work(&seat, sources, child.as_ref()).await?;
        let mut work = json!({
            "agent": id,
            "prompt": arguments["prompt"],
            "description": arguments["description"],
            "engine": engine.instance_id,
            "engineName": engine.name,
            "sandbox": engine.sandbox,
            "folder": self.workspace.display().to_string(),
        });
        tell_fit(&fit, &mut work);
        if let Some(child) = &child {
            work["session_id"] = json!(child.id);
        }
        Ok((
            work,
            Delegation {
                agent: Some(agent),
                note,
                ..Delegation::new(seat, fit)
            },
        ))
    }

    /// Refuses work for `agent` on `engine` that the person did not ask it
    /// to do, unless they let that engine be called on unasked.
    async fn person_wants(&self, agent: &CustomAgent, engine: &ExternalEngine) -> CoreResult<()> {
        let items = self.repository.list_items(self.thread.id, None).await?;
        let words = words_of_the_person(&items, self.turn.id);
        let strongest = |wish: &dyn Fn(&str) -> Wish| {
            words
                .iter()
                .map(|text| wish(text))
                .max()
                .unwrap_or(Wish::Unsaid)
        };
        let id = &agent.id;
        let agent_wish = strongest(&|text| wish_for_agent(text, id, agent.project));
        if agent_wish == Wish::Wanted {
            return Ok(());
        }
        let engine_wish = strongest(&|text| wish_for_engine(text, &engine.names));
        if agent_wish == Wish::Unwanted || engine_wish == Wish::Unwanted {
            return Err(CoreError::PermissionDenied(format!(
                "The person does not want {} for this. Do it yourself.",
                if agent_wish == Wish::Unwanted {
                    format!("agent \"{id}\"")
                } else {
                    engine.name.clone()
                }
            )));
        }
        if engine.auto_delegate {
            return Ok(());
        }
        Err(CoreError::PermissionDenied(format!(
            "Agent \"{id}\" runs on {}, which is not set to take work unasked, and the person's message does not ask for that agent. Do this yourself. If it would help, tell the person they can ask for it with @{id}.",
            engine.name
        )))
    }
}
