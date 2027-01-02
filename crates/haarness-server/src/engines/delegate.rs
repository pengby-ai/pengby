//! `delegate_harness`: how a chat hands work to another engine, whether it runs
//! on Pengby's own agent or on an engine itself.
//!
//! It works for the person's words, not the model's idea: unless an engine is
//! set to take work unasked, the message that started the turn has to name it.
//! The runtime runs the call (`delegate_to_engine`); this describes the tool
//! and decides whether the person asked for it.

use std::{fmt::Write as _, path::PathBuf, sync::Arc};

use async_trait::async_trait;
use haarness_core::{
    CoreError, CoreResult, DELEGATE_TOOL, ExternalEngine, ExternalEnginePort, ThreadRepository,
    Tool, ToolContext, ToolDefinition, ToolOutput, Wish, wish_for_engine, words_of_the_person,
};
use haarness_harnesses::choice;
use haarness_protocol::{EngineRef, ThreadId};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

pub struct DelegateTool {
    engines: Arc<dyn ExternalEnginePort>,
    repository: Arc<dyn ThreadRepository>,
    /// Where chats without a folder of their own work.
    workspace: PathBuf,
}

impl DelegateTool {
    pub fn new(
        engines: Arc<dyn ExternalEnginePort>,
        repository: Arc<dyn ThreadRepository>,
        workspace: PathBuf,
    ) -> Self {
        Self {
            engines,
            repository,
            workspace,
        }
    }

    /// The engines work can go to now from a chat on `here`, which is not one
    /// of them: what an engine hands itself it may as well do.
    fn takers(&self, here: Option<&str>) -> Vec<ExternalEngine> {
        let mut engines = self.engines.engines();
        engines.retain(|engine| engine.takes_work() && Some(engine.instance_id.as_str()) != here);
        engines
    }

    /// The engine a call from a chat on `here` means by `name`.
    fn meant(&self, name: &str, here: Option<&str>) -> CoreResult<ExternalEngine> {
        let named = self.engines.named(name);
        if let Some(own) = named
            .as_ref()
            .filter(|engine| Some(engine.instance_id.as_str()) == here)
        {
            return Err(own.works_here_already());
        }
        named.filter(ExternalEngine::takes_work).ok_or_else(|| {
            let able: Vec<String> = self
                .takers(here)
                .into_iter()
                .map(|engine| engine.instance_id)
                .collect();
            let able = if able.is_empty() {
                "No other can either.".to_owned()
            } else {
                format!("These can: {}.", able.join(", "))
            };
            CoreError::Invalid(format!(
                "No engine \"{}\" can take work now. {able}",
                name.trim()
            ))
        })
    }

    /// What the person wrote in the turn that runs in `thread`.
    async fn asked(&self, thread: ThreadId) -> CoreResult<Vec<String>> {
        let Some(turn) = self.repository.last_turn(thread).await? else {
            return Ok(Vec::new());
        };
        let items = self.repository.list_items(thread, None).await?;
        Ok(words_of_the_person(&items, turn.id))
    }
}

fn describe(engines: Vec<ExternalEngine>) -> ToolDefinition {
    let mut description = String::from(
        "Hand a piece of work to another coding agent on this computer and get its answer \
             back. It works in this chat's folder on its own account, with its own model and \
             tools, and sees nothing of this conversation: put everything it has to know into \
             `prompt`.\n\n\
             Call it when the person wants one of these agents for something, by name (\"let \
             codex check this\") or with @. Do the work yourself otherwise. For several agents \
             at once, make the calls together; give each its own files to change.\n\n\
             A call waits for the agent's answer. With `background` true it returns at once: the \
             agent works beside you and its answer is delivered to you when it is done, so do not \
             poll or repeat its work. Calls made together already run at the same time, so set it \
             only when you have other work to do meanwhile or the person wants you free to talk.\n\n\
             When the person also names a model or an effort (\"claude with opus xhigh\"), pass \
             them as `model` and `effort`, in their words or as listed here.\n\nAgents:",
    );
    for engine in &engines {
        let others: Vec<String> = engine
            .names
            .iter()
            .filter(|name| **name != engine.instance_id)
            .map(|name| format!("\"{name}\""))
            .collect();
        let _ = write!(description, "\n- {}: {}", engine.instance_id, engine.name);
        if !others.is_empty() {
            let _ = write!(description, " (also {})", others.join(", "));
        }
        let _ = write!(description, ". {}", engine.description);
        if !engine.models.is_empty() {
            let models = choice::summary(&engine.models);
            let _ = write!(description, " Models [efforts]: {models}.");
        }
        if engine.auto_delegate {
            description.push_str(" The person also lets you call on it when you judge it useful.");
        }
    }
    ToolDefinition {
        name: DELEGATE_TOOL.into(),
        description,
        input_schema: schema(Some(
            engines
                .into_iter()
                .map(|engine| engine.instance_id)
                .collect(),
        )),
    }
}

#[async_trait]
impl Tool for DelegateTool {
    fn definition(&self) -> ToolDefinition {
        describe(self.takers(None))
    }

    fn definition_on(&self, engine: &str) -> Option<ToolDefinition> {
        let engines = self.takers(Some(engine));
        (!engines.is_empty()).then(|| describe(engines))
    }

    /// Also takes the other names of an engine.
    fn validation_schema(&self) -> Value {
        schema(None)
    }

    fn side_effectful(&self) -> bool {
        true
    }

    fn offered(&self) -> bool {
        self.engines
            .engines()
            .iter()
            .any(ExternalEngine::takes_work)
    }

    async fn prepare_arguments_in(
        &self,
        mut arguments: Value,
        thread: ThreadId,
        _root: ThreadId,
        _cancel: CancellationToken,
    ) -> CoreResult<Value> {
        let chat = self.repository.get_thread(thread).await?;
        if chat.is_subagent {
            return Err(CoreError::PermissionDenied(
                "Only the chat the person writes in can hand work to another engine.".into(),
            ));
        }
        let here = chat.engine.as_deref().and_then(EngineRef::instance_id);
        let engine = self.meant(arguments["engine"].as_str().unwrap_or_default(), here)?;
        if arguments["prompt"]
            .as_str()
            .is_none_or(|prompt| prompt.trim().is_empty())
        {
            return Err(CoreError::Invalid(
                "`prompt` is empty. Say what the agent has to do.".into(),
            ));
        }
        let words = self.asked(thread).await?;
        let wish = words
            .iter()
            .map(|text| wish_for_engine(text, &engine.names))
            .max()
            .unwrap_or(Wish::Unsaid);
        match wish {
            Wish::Wanted => {}
            Wish::Unsaid if engine.auto_delegate => {}
            Wish::Unsaid => {
                return Err(CoreError::PermissionDenied(format!(
                    "The person's message does not ask for {}, and it is not set to take work \
                     unasked. Do this yourself. If {0} would help, tell the person they can ask \
                     for it with @{}.",
                    engine.name, engine.instance_id
                )));
            }
            Wish::Unwanted => {
                return Err(CoreError::PermissionDenied(format!(
                    "The person does not want {} for this. Do it yourself.",
                    engine.name
                )));
            }
        }
        // The runtime reads the first; the rest is for the person's card.
        arguments["engine"] = json!(engine.instance_id);
        arguments["engineName"] = json!(engine.name);
        arguments["sandbox"] = json!(engine.sandbox);
        arguments["folder"] = json!(
            chat.directory
                .unwrap_or_else(|| self.workspace.display().to_string())
        );
        Ok(arguments)
    }

    async fn execute(&self, _arguments: Value, _context: ToolContext) -> CoreResult<ToolOutput> {
        Err(CoreError::Invalid(
            "Work can go to another engine only from a chat's own turn.".into(),
        ))
    }
}

fn schema(engines: Option<Vec<String>>) -> Value {
    let mut engine = json!({"type": "string", "description": "The agent to hand the work to."});
    if let Some(engines) = engines {
        engine["enum"] = json!(engines);
    }
    json!({
        "type": "object",
        "properties": {
            "engine": engine,
            "prompt": {
                "type": "string",
                "description": "The whole task: the goal, the files and facts that matter, and what to report back.",
            },
            "description": {
                "type": "string",
                "description": "The task in three to six words, for the person's list.",
            },
            "model": {
                "type": "string",
                "description": "One of the agent's own models, only when the person named it.",
            },
            "effort": {
                "type": "string",
                "description": "Optional reasoning/thinking effort level for that engine/model (e.g. low, medium, high, xhigh), only when the person named it.",
            },
            "session_id": {
                "type": "string",
                "description": "The childThreadId an earlier call returned, to go on with that agent where it stopped.",
            },
            "background": {
                "type": "boolean",
                "default": false,
                "description": "Return at once and have the answer delivered when the agent is done. False waits for it.",
            },
        },
        "required": ["engine", "prompt"],
        "additionalProperties": false,
    })
}
