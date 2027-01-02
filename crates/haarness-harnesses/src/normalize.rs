//! What every driver reports, whatever its engine calls things.

use chrono::{DateTime, Utc};
use haarness_protocol::{EngineModeOption, EngineModelOption, FileDiff, UsageBillingKind};
use serde_json::Value;

/// The name Pengby's own MCP server has inside an engine.
pub const HOST_MCP_NAME: &str = "pengby";

/// One thing that happened during a turn. A turn's events end with
/// [`HarnessEvent::Done`], also when it failed or was stopped.
#[derive(Debug, Clone, PartialEq)]
pub enum HarnessEvent {
    /// The engine's session is open. Sent again when its id changes.
    SessionReady {
        external_session_id: String,
        models: Vec<EngineModelOption>,
        modes: Vec<EngineModeOption>,
        /// The model and effort it runs with, where the engine tells them.
        model: Option<String>,
        effort: Option<String>,
    },
    TextDelta(String),
    ReasoningDelta(String),
    ToolStart {
        call_id: String,
        /// Pengby's name for the tool ([`canonical_tool`]).
        canonical_tool: String,
        /// The engine's name for it.
        raw_tool: String,
        title: String,
        input: Value,
        /// The files it is about, as the engine wrote them.
        locations: Vec<String>,
        /// The call that started the subagent this one belongs to.
        parent_call_id: Option<String>,
    },
    /// Replaces what an earlier update said.
    ToolUpdate {
        call_id: String,
        title: Option<String>,
        output: Option<String>,
        metadata: Value,
    },
    ToolEnd {
        call_id: String,
        canonical_tool: String,
        title: String,
        output: String,
        /// Why it failed, or was not run.
        error: Option<String>,
        diffs: Vec<FileDiff>,
        metadata: Value,
    },
    /// The whole plan, replacing the one before.
    PlanUpdate(Vec<PlanStep>),
    /// `id` is the call that started the subagent where the engine says so;
    /// its own calls name it as their `parent_call_id`.
    SubagentStart {
        id: String,
        title: String,
        description: String,
    },
    SubagentUpdate {
        id: String,
        text: String,
    },
    SubagentEnd {
        id: String,
        summary: String,
        failed: bool,
    },
    /// The engine has taken a steered message into its work.
    SteerAck {
        message_id: String,
    },
    /// The turn's usage so far, replacing the one before.
    Usage(HarnessUsage),
    /// The account is at, or close to, a limit.
    RateLimit {
        message: String,
        reset_at: Option<DateTime<Utc>>,
        window: Option<String>,
    },
    /// With `retryable`, the engine is trying again by itself.
    Error {
        message: String,
        kind: ErrorKind,
        retryable: bool,
    },
    Done {
        /// The engine's closing message.
        text: String,
        external_session_id: Option<String>,
        /// The engine's own id for this turn, where it has one that undo or
        /// a fork can name later.
        external_turn_id: Option<String>,
        usage: Option<HarnessUsage>,
        stop_reason: StopReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    Completed,
    /// Stopped on request.
    Cancelled,
    /// It ran into a length or step limit.
    Limit,
    /// The model declined.
    Refused,
    /// An [`HarnessEvent::Error`] before this says why.
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// Signing in is needed.
    Auth,
    /// The plan or key is used up for now.
    RateLimit,
    /// Payment or credit is needed.
    Billing,
    /// The conversation no longer fits the model.
    ContextTooLong,
    /// The model's service could not be reached or had a fault.
    Service,
    /// The engine's process ended.
    Exited,
    Other,
}

impl ErrorKind {
    /// The kind an engine's words suggest, for the ones that send no code.
    pub fn from_text(text: &str) -> Self {
        let text = text.to_lowercase();
        let any = |words: &[&str]| words.iter().any(|word| text.contains(word));
        if any(&["context window", "context length", "prompt is too long"]) {
            Self::ContextTooLong
        } else if any(&[
            "rate limit",
            "usage limit",
            "quota",
            "too many requests",
            "429",
        ]) {
            Self::RateLimit
        } else if any(&["credit", "billing", "payment"]) {
            Self::Billing
        } else if any(&[
            "log in",
            "login",
            "logged out",
            "sign in",
            "authenticat",
            "unauthorized",
            "api key",
            "401",
        ]) {
            Self::Auth
        } else if any(&[
            "overloaded",
            "unavailable",
            "connection",
            "network",
            "timed out",
            "503",
        ]) {
            Self::Service
        } else {
            Self::Other
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanStep {
    pub content: String,
    pub status: PlanStepStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanStepStatus {
    Pending,
    InProgress,
    Completed,
}

impl PlanStepStatus {
    pub(crate) fn from_wire(status: &str) -> Self {
        match status {
            "completed" => Self::Completed,
            "in_progress" | "inProgress" => Self::InProgress,
            _ => Self::Pending,
        }
    }
}

/// Tokens counted as Pengby counts them: `input_tokens` is everything sent,
/// the cached part included.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HarnessUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    /// What the engine says it cost. On a plan this is what the tokens would
    /// have cost, not what anyone pays.
    pub cost_usd: Option<f64>,
    pub billing_kind: UsageBillingKind,
    pub model: Option<String>,
    /// Tokens the conversation takes up now.
    pub context_tokens: Option<u64>,
    pub context_window: Option<u64>,
}

impl HarnessUsage {
    /// Adds what a later request of the same turn used.
    pub(crate) fn add(&mut self, later: &Self) {
        self.input_tokens += later.input_tokens;
        self.output_tokens += later.output_tokens;
        self.cache_read_tokens += later.cache_read_tokens;
        self.cache_write_tokens += later.cache_write_tokens;
        self.cost_usd = match (self.cost_usd, later.cost_usd) {
            (Some(earlier), Some(later)) => Some(earlier + later),
            (earlier, later) => earlier.or(later),
        };
        self.billing_kind = later.billing_kind;
        for (mine, newer) in [
            (&mut self.context_tokens, later.context_tokens),
            (&mut self.context_window, later.context_window),
        ] {
            *mine = newer.or(*mine);
        }
        if later.model.is_some() {
            self.model.clone_from(&later.model);
        }
    }
}

/// Pengby's name for an engine's tool. Clients draw tools by this name. A
/// tool of Pengby's own MCP server goes by its own name, and one Pengby has
/// no counterpart for keeps the engine's.
pub fn canonical_tool(raw: &str) -> String {
    if let Some(tool) = host_tool(raw) {
        return tool.to_owned();
    }
    let plain: String = raw
        .chars()
        .filter(|character| !matches!(character, '_' | '-' | ' '))
        .flat_map(char::to_lowercase)
        .collect();
    match plain.as_str() {
        "bash" | "shell" | "shellcommand" | "execute" | "runcommand" | "runshellcommand"
        | "runterminalcommand" | "terminal" | "localshell" | "execcommand" => "bash",
        "read" | "readfile" | "viewfile" | "view" => "read",
        "edit"
        | "editfile"
        | "multiedit"
        | "replace"
        | "replacefilecontent"
        | "multireplacefilecontent"
        | "strreplace" => "edit",
        "write" | "writefile" | "writetofile" | "createfile" => "write",
        "applypatch" => "apply_patch",
        "glob" | "findbyname" => "glob",
        "grep" | "grepsearch" | "ripgrep" | "searchfilecontent" => "grep",
        "ls" | "list" | "listdir" | "listdirectory" => "list",
        "webfetch" => "webfetch",
        "websearch" | "googlewebsearch" => "websearch",
        "agent" | "task" | "invokesubagent" => "task",
        _ => return raw.to_owned(),
    }
    .to_owned()
}

/// The tool of Pengby's own MCP server that an engine's tool name stands
/// for, in the spellings engines give MCP tools.
pub fn host_tool(raw: &str) -> Option<&str> {
    [
        "mcp__pengby__",
        "mcp_pengby_",
        "pengby__",
        "pengby/",
        "pengby.",
    ]
    .iter()
    .find_map(|prefix| raw.strip_prefix(prefix))
    .filter(|tool| !tool.is_empty())
}

/// A title for a call, from what it is given: a command or a path says more
/// than the tool's name.
pub(crate) fn tool_title(raw_tool: &str, input: &Value) -> String {
    let title = [
        "command",
        "CommandLine",
        "file_path",
        "path",
        "Path",
        "pattern",
        "query",
        "url",
        "description",
    ]
    .iter()
    .find_map(|key| input[key].as_str())
    .map(str::trim)
    .filter(|title| !title.is_empty())
    .unwrap_or(raw_tool);
    haarness_core::redact::clip(title.lines().next().unwrap_or(raw_tool), 200)
}

/// The files a call names in its input.
pub(crate) fn input_locations(input: &Value) -> Vec<String> {
    ["file_path", "notebook_path", "path", "Path"]
        .iter()
        .filter_map(|key| input[key].as_str())
        .filter(|path| !path.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

/// The text of a tool's result, which engines give as text or as a list of
/// content blocks.
pub(crate) fn content_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| match block["type"].as_str() {
                Some("text") | None => block["text"].as_str().map(ToOwned::to_owned),
                Some("content") => Some(content_text(&block["content"])),
                Some("image") => Some("[image]".to_owned()),
                Some(_) => None,
            })
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(block) if block.contains_key("text") => content_text(&block["text"]),
        _ => String::new(),
    }
}

pub(crate) fn unix_time(seconds: &Value) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp(seconds.as_i64()?, 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn engines_tools_go_by_pengbys_names() {
        for (name, raws) in [
            (
                "bash",
                &[
                    "Bash",
                    "bash",
                    "shell",
                    "shell_command",
                    "execute",
                    "run_command",
                ][..],
            ),
            ("read", &["Read", "read_file", "view_file"]),
            (
                "edit",
                &[
                    "Edit",
                    "replace_file_content",
                    "multi_replace_file_content",
                    "str_replace",
                ],
            ),
            (
                "write",
                &["Write", "write_to_file", "create_file", "write_file"],
            ),
            ("apply_patch", &["ApplyPatch", "apply_patch"]),
            ("glob", &["Glob", "find_by_name"]),
            ("grep", &["Grep", "grep_search", "ripgrep"]),
            ("webfetch", &["WebFetch", "web_fetch"]),
            ("websearch", &["WebSearch", "web_search"]),
            ("task", &["Agent", "Task", "invoke_subagent"]),
        ] {
            for raw in raws {
                assert_eq!(canonical_tool(raw), name, "{raw}");
            }
        }
        // Anything else is not made to look like something it is not.
        assert_eq!(
            canonical_tool("mcp__github__read_file"),
            "mcp__github__read_file"
        );
        assert_eq!(canonical_tool("ExitPlanMode"), "ExitPlanMode");
    }

    #[test]
    fn tools_of_pengbys_own_server_go_by_their_own_names() {
        for raw in [
            "mcp__pengby__browser_open",
            "mcp_pengby_browser_open",
            "pengby/browser_open",
        ] {
            assert_eq!(host_tool(raw), Some("browser_open"));
            assert_eq!(canonical_tool(raw), "browser_open");
        }
        assert_eq!(host_tool("mcp__pengbyish__x"), None);
        assert_eq!(host_tool("mcp__pengby__"), None);
    }

    #[test]
    fn a_turns_usage_adds_up_and_keeps_the_latest_context() {
        let mut usage = HarnessUsage {
            input_tokens: 10,
            cost_usd: Some(0.5),
            context_tokens: Some(100),
            context_window: Some(1_000),
            ..Default::default()
        };
        usage.add(&HarnessUsage {
            input_tokens: 5,
            output_tokens: 2,
            cost_usd: Some(0.25),
            context_tokens: Some(120),
            ..Default::default()
        });
        assert_eq!((usage.input_tokens, usage.output_tokens), (15, 2));
        assert_eq!(usage.cost_usd, Some(0.75));
        assert_eq!(usage.context_tokens, Some(120));
        assert_eq!(usage.context_window, Some(1_000));
    }

    #[test]
    fn a_result_is_read_from_text_and_from_blocks() {
        assert_eq!(content_text(&json!("done")), "done");
        assert_eq!(
            content_text(&json!([
                {"type": "text", "text": "a"},
                {"type": "image", "data": "…"},
                {"type": "content", "content": {"type": "text", "text": "b"}},
                {"type": "diff", "path": "x"}
            ])),
            "a\n[image]\nb"
        );
        assert_eq!(content_text(&Value::Null), "");
    }

    #[test]
    fn words_tell_an_errors_kind() {
        for (text, kind) in [
            ("Please run /login · API key invalid", ErrorKind::Auth),
            ("You've hit your usage limit", ErrorKind::RateLimit),
            ("Prompt is too long", ErrorKind::ContextTooLong),
            ("Credit balance is too low", ErrorKind::Billing),
            ("Service unavailable", ErrorKind::Service),
            ("Something else", ErrorKind::Other),
        ] {
            assert_eq!(ErrorKind::from_text(text), kind, "{text}");
        }
    }
}
