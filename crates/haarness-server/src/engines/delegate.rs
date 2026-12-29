//! `delegate_harness`: how Pengby's own agent hands work to another engine.
//!
//! It works for the person's words, not the model's idea: unless an engine is
//! set to take work unasked, the message that started the turn has to name it.
//! The runtime runs the call (`delegate_to_engine`); this describes the tool
//! and decides whether the person asked for it.

use std::{fmt::Write as _, path::PathBuf, sync::Arc};

use async_trait::async_trait;
use haarness_core::{
    CoreError, CoreResult, DELEGATE_TOOL, ExternalEngine, ExternalEnginePort, ThreadRepository,
    Tool, ToolContext, ToolDefinition, ToolOutput, is_session_message, is_turn_reminder,
};
use haarness_protocol::{ItemData, ThreadId};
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

    /// The engines work can go to now.
    fn takers(&self) -> Vec<ExternalEngine> {
        let mut engines = self.engines.engines();
        engines.retain(ExternalEngine::takes_work);
        engines
    }

    /// The engine a call means by `name`.
    fn meant(&self, name: &str) -> CoreResult<ExternalEngine> {
        let engines = self.takers();
        let name = name.trim().trim_start_matches('@').to_lowercase();
        if let Some(engine) = engines.iter().find(|engine| engine.instance_id == name) {
            return Ok(engine.clone());
        }
        let mut named = engines.iter().filter(|engine| engine.names.contains(&name));
        match (named.next(), named.next()) {
            (Some(engine), None) => Ok(engine.clone()),
            _ => Err(CoreError::Invalid(format!(
                "No engine \"{name}\" can take work now. These can: {}.",
                engines
                    .iter()
                    .map(|engine| engine.instance_id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        }
    }

    /// What the person wrote in the turn that runs in `thread`: not what
    /// Pengby, a hook or another agent put there.
    async fn words_of_the_person(&self, thread: ThreadId) -> CoreResult<Vec<String>> {
        let Some(turn) = self.repository.last_turn(thread).await? else {
            return Ok(Vec::new());
        };
        let items = self.repository.list_items(thread, None).await?;
        Ok(items
            .into_iter()
            .filter(|item| item.turn_id == Some(turn.id))
            .filter_map(|item| match item.data {
                // A command's prompt is its author's; the person typed its line.
                ItemData::UserMessage {
                    text,
                    synthetic: false,
                    hook: None,
                    command_line,
                    ..
                } => Some(command_line.unwrap_or(text)),
                _ => None,
            })
            .filter(|text| !is_session_message(text) && !is_turn_reminder(text))
            .collect())
    }
}

#[async_trait]
impl Tool for DelegateTool {
    fn definition(&self) -> ToolDefinition {
        let engines = self.takers();
        let mut description = String::from(
            "Hand a piece of work to another coding agent on this computer and get its answer \
             back. It works in this chat's folder on its own account, with its own model and \
             tools, and sees nothing of this conversation: put everything it has to know into \
             `prompt`.\n\n\
             Call it when the person wants one of these agents for something, by name (\"let \
             codex check this\") or with @. Do the work yourself otherwise. For several agents \
             at once, make the calls together; give each its own files to change.\n\nAgents:",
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
            if engine.auto_delegate {
                description
                    .push_str(" The person also lets you call on it when you judge it useful.");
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
        let engine = self.meant(arguments["engine"].as_str().unwrap_or_default())?;
        if arguments["prompt"]
            .as_str()
            .is_none_or(|prompt| prompt.trim().is_empty())
        {
            return Err(CoreError::Invalid(
                "`prompt` is empty. Say what the agent has to do.".into(),
            ));
        }
        let chat = self.repository.get_thread(thread).await?;
        if chat.is_subagent {
            return Err(CoreError::PermissionDenied(
                "Only the chat the person writes in can hand work to another engine.".into(),
            ));
        }
        let words = self.words_of_the_person(thread).await?;
        let wish = words
            .iter()
            .map(|text| wish(text, &engine.names))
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
            "session_id": {
                "type": "string",
                "description": "The childThreadId an earlier call returned, to go on with that agent where it stopped.",
            },
        },
        "required": ["engine", "prompt"],
        "additionalProperties": false,
    })
}

/// What a person's message says about an engine; a later one here counts for
/// more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Wish {
    Unsaid,
    Unwanted,
    Wanted,
}

/// Names that mean other things in talk about software: a text cursor, the
/// number, a JavaScript engine, another vendor's API. Alone they count only
/// after `@`, or where the sentence asks someone for something.
const EVERYDAY: &[&str] = &[
    "copilot", "cursor", "fx", "gemini", "grok", "hermes", "kiro", "muse", "pi",
];
/// Who comes next is asked to do something.
const ASKS: &[&str] = &["ask", "asking", "have", "let", "get", "tell", "want"];
/// What comes next is used, if the sentence then goes on without a noun
/// ("use cursor pagination").
const USES: &[&str] = &["use", "using", "try", "call", "via"];
/// Words between a verb and the one it is about.
const LINKS: &[&str] = &[
    "to", "with", "by", "from", "through", "on", "and", "or", "also", "then", "both",
];
/// Verbs that hand work over, before a link.
const HANDS: &[&str] = &[
    "hand",
    "give",
    "send",
    "pass",
    "delegate",
    "assign",
    "run",
    "review",
    "reviewed",
    "check",
    "checked",
    "implement",
    "implemented",
    "do",
    "done",
    "work",
];
const AFTER_USE: &[&str] = &[
    "to", "for", "on", "and", "or", "as", "instead", "please", "here", "now", "this", "that",
    "too", "again",
];
const NEGATIONS: &[&str] = &[
    "don't",
    "dont",
    "not",
    "never",
    "without",
    "no",
    "avoid",
    "except",
    "skip",
    "stop",
    "instead",
    "rather",
    "than",
    "doesn't",
    "shouldn't",
    "won't",
    "can't",
    "cannot",
    "isn't",
];

/// What `text` says about the engine called `names`.
fn wish(text: &str, names: &[String]) -> Wish {
    let text = own_words(text).to_lowercase().replace('’', "'");
    names
        .iter()
        .flat_map(|name| {
            text.match_indices(name.as_str())
                .filter_map(|(at, _)| said(&text, at, name))
                .collect::<Vec<_>>()
        })
        .max()
        .unwrap_or(Wish::Unsaid)
}

/// `text` without what a person pastes: fenced code and quoted lines.
fn own_words(text: &str) -> String {
    let mut fenced = false;
    text.lines()
        .filter(|line| {
            let line = line.trim_start();
            if line.starts_with("```") || line.starts_with("~~~") {
                fenced = !fenced;
                return false;
            }
            !fenced && !line.starts_with('>')
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether `name`, found at `at`, stands there as a word, and what the clause
/// around it wants of it.
fn said(text: &str, at: usize, name: &str) -> Option<Wish> {
    // `CLAUDE.md`, `~/.codex`, `claude-work` and `src/pi` name other things.
    let joins = |character: char| {
        character.is_alphanumeric() || matches!(character, '-' | '_' | '/' | '\\' | '.')
    };
    let (before, after) = (&text[..at], &text[at + name.len()..]);
    let mention = before.strip_suffix('@');
    if mention
        .unwrap_or(before)
        .chars()
        .next_back()
        .is_some_and(joins)
    {
        return None;
    }
    let mut follows = after.chars();
    match follows.next() {
        Some('.') if !follows.next().is_some_and(char::is_alphanumeric) => {}
        // So does the address `claude@example.com`.
        Some(character) if joins(character) || character == '@' => return None,
        _ => {}
    }
    let clause_end =
        |character: char| matches!(character, ',' | ';' | ':' | '.' | '!' | '?' | '\n');
    let words = |text: &str| -> Vec<String> {
        text.split(|character: char| !character.is_alphanumeric() && character != '\'')
            .filter(|word| !word.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let clause = words(before.rsplit(clause_end).next().unwrap_or_default());
    let among = |word: Option<&String>, list: &[&str]| {
        word.is_some_and(|word| list.contains(&word.as_str()))
    };
    let near = &clause[clause.len().saturating_sub(4)..];
    let negated = near.iter().enumerate().any(|(index, word)| {
        NEGATIONS.contains(&word.as_str())
            // "Why not ask codex?" and "not only codex" want it.
            && !(word == "not"
                && (index > 0 && near[index - 1] == "why"
                    || near.get(index + 1).is_some_and(|next| next == "only")))
    });
    if negated {
        return Some(Wish::Unwanted);
    }
    if mention.is_some() || !EVERYDAY.contains(&name) {
        return Some(Wish::Wanted);
    }
    let last = clause.last();
    let next = words(after.split(clause_end).next().unwrap_or_default())
        .into_iter()
        .next();
    let sentence = words(
        before
            .rsplit(['.', ';', '!', '?', '\n'])
            .next()
            .unwrap_or_default(),
    );
    let recent = &sentence[sentence.len().saturating_sub(8)..];
    let asked = among(last, ASKS)
        || among(last, USES) && (next.is_none() || among(next.as_ref(), AFTER_USE))
        || (last.is_none() || among(last, LINKS))
            && recent.iter().any(|word| {
                [ASKS, USES, HANDS]
                    .iter()
                    .any(|verbs| verbs.contains(&word.as_str()))
            });
    asked.then_some(Wish::Wanted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn a_person_who_names_an_engine_wants_it() {
        let claude = names(&["claude-code", "claude", "claude code"]);
        let codex = names(&["codex", "openai codex"]);
        for text in [
            "@claude fix the tests",
            "@claude-code fix the tests",
            "Have Claude Code review this.",
            "ask CLAUDE to look at it",
            "What would claude say?",
            "please (claude) do it",
            "Why not ask claude?",
        ] {
            assert_eq!(wish(text, &claude), Wish::Wanted, "{text}");
        }
        let both = "have @claude-code implement X and @codex review Y";
        assert_eq!(wish(both, &claude), Wish::Wanted);
        assert_eq!(wish(both, &codex), Wish::Wanted);
        assert_eq!(wish("Don’t use claude, ask codex", &claude), Wish::Unwanted);
        assert_eq!(wish("Don't use claude, ask codex", &codex), Wish::Wanted);
    }

    #[test]
    fn files_pastes_and_refusals_do_not_ask_for_an_engine() {
        let claude = names(&["claude-code", "claude", "claude code"]);
        for text in [
            "Fix the login bug",
            "Update CLAUDE.md",
            "look into ~/.claude/settings.json",
            "why does src/claude/mod.rs fail",
            "the claude-work entry is wrong",
            "write to claude@example.com about claudette",
            "Fix this:\n```\nclaude exited with 1\n```",
            "> ask claude\nWhat does that mean",
        ] {
            assert_ne!(wish(text, &claude), Wish::Wanted, "{text}");
        }
        for text in [
            "do it without claude",
            "do not hand this to claude",
            "no @claude please",
        ] {
            assert_eq!(wish(text, &claude), Wish::Unwanted, "{text}");
        }
    }

    #[test]
    fn a_name_that_is_a_word_needs_a_sentence_that_asks() {
        let cursor = names(&["cursor", "cursor agent"]);
        for text in [
            "@cursor fix it",
            "ask cursor to fix it",
            "have cursor review the diff",
            "use cursor for this",
            "hand this to cursor",
            "ask codex and cursor to review it",
            "let the cursor agent do it",
        ] {
            assert_eq!(wish(text, &cursor), Wish::Wanted, "{text}");
        }
        for text in [
            "move the cursor to the end",
            "use cursor pagination in the API",
            "the cursor blinks",
        ] {
            assert_eq!(wish(text, &cursor), Wish::Unsaid, "{text}");
        }
        assert_eq!(wish("round pi to 3 digits", &names(&["pi"])), Wish::Unsaid);
    }
}
