//! The engines Pengby knows, and what it knows about each.
//!
//! An entry is about the program, not about a machine: whether it is
//! installed and signed in is [`crate::detect`]'s to find out, and a session
//! narrows the capabilities to what the running version says it can do.

use std::time::Duration;

use haarness_protocol::{
    ApprovalMode, EngineAuthMethod, EngineAuthMethodKind, EngineModeOption, EngineProtocol,
    PolicyEnforcement, ThreadCapabilities,
};

/// The driver id of an engine a person described in their settings.
pub const CUSTOM_DRIVER_ID: &str = "custom";

/// A permission mode of an engine.
#[derive(Debug, Clone, Copy)]
pub struct Mode {
    /// The engine's own id for it.
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    /// The approval mode a chat has when this mode runs it.
    pub approval_mode: Option<ApprovalMode>,
    /// Arguments that switch it on, for a mode only a start can choose.
    pub launch_args: &'static [&'static str],
}

impl Mode {
    pub fn option(&self) -> EngineModeOption {
        EngineModeOption {
            id: self.id.into(),
            name: self.name.into(),
            description: Some(self.description.into()),
            approval_mode: self.approval_mode,
        }
    }
}

/// How an engine is told to keep an account's files in another folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigDir {
    /// The environment variable that names the folder.
    Variable(&'static str),
    /// The argument that names it, relative to the folder `inside` the home.
    Argument {
        flag: &'static str,
        inside: &'static str,
    },
    /// Not known. Such an engine can still be given variables of its own.
    Unknown,
}

/// A file that is there once someone has signed in. Only whether it is there
/// (or has `key` in it) is looked at, never what it says.
#[derive(Debug, Clone, Copy)]
pub struct SignInMark {
    /// From the home folder.
    pub usual: &'static str,
    /// From the folder the settings choose for the account.
    pub in_config_dir: &'static str,
    pub key: Option<&'static str>,
}

/// One engine Pengby knows.
#[derive(Debug, Clone, Copy)]
pub struct CatalogEntry {
    pub driver_id: &'static str,
    pub display_name: &'static str,
    pub description: &'static str,
    pub protocol: EngineProtocol,
    /// Names its program goes by, best first.
    pub binary_candidates: &'static [&'static str],
    /// A candidate other programs use too, with a word the real path of the
    /// right one holds.
    pub shared_name: Option<(&'static str, &'static str)>,
    /// The environment variable that names the program outright.
    pub env_override: &'static str,
    pub default_args: &'static [&'static str],
    /// Variables it is started with unless they are set already.
    pub default_env: &'static [(&'static str, &'static str)],
    pub install_hint: &'static str,
    pub sandbox_description: &'static str,
    pub default_modes: &'static [Mode],
    /// The mode for planning without changing anything.
    pub plan_mode: Option<&'static str>,
    pub capabilities: fn() -> ThreadCapabilities,
    /// The command that signs in, run in a terminal.
    pub auth_command: &'static str,
    /// Variables that choose an account. An engine entry with an account of
    /// its own does not inherit them.
    pub account_env: &'static [&'static str],
    pub config_dir: ConfigDir,
    pub sign_in_marks: &'static [SignInMark],
    /// What people call it.
    pub aliases: &'static [&'static str],
    /// How long it waits for a tool of an MCP server, where nothing it can be
    /// told makes it wait longer.
    pub tool_call_limit: Option<Duration>,
}

impl CatalogEntry {
    /// The mode that holds a chat to `approval`.
    pub fn mode_for(&self, approval: ApprovalMode) -> Option<&'static Mode> {
        self.default_modes
            .iter()
            .find(|mode| mode.approval_mode == Some(approval))
    }

    pub fn mode(&self, id: &str) -> Option<&'static Mode> {
        self.default_modes.iter().find(|mode| mode.id == id)
    }

    pub fn auth_methods(&self) -> Vec<EngineAuthMethod> {
        vec![EngineAuthMethod {
            id: "terminal".into(),
            kind: EngineAuthMethodKind::Terminal,
            label: format!("Sign in to {}", self.display_name),
            description: Some("Opens the engine's own sign-in in a terminal.".into()),
            command: Some(self.auth_command.into()),
            env_name: None,
        }]
    }
}

/// The engine people mean by `name`: its id, its name, or what it is
/// commonly called, however it is capitalized or hyphenated.
pub fn find(name: &str) -> Option<&'static CatalogEntry> {
    let plain = |text: &str| {
        text.split(|character: char| character.is_whitespace() || matches!(character, '-' | '_'))
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect::<Vec<_>>()
            .join(" ")
    };
    let wanted = plain(name);
    CATALOG.iter().find(|entry| {
        [entry.driver_id, entry.display_name]
            .iter()
            .chain(entry.aliases)
            .any(|known| plain(known) == wanted)
    })
}

/// The entry with exactly this id.
pub fn by_id(driver_id: &str) -> Option<&'static CatalogEntry> {
    CATALOG.iter().find(|entry| entry.driver_id == driver_id)
}

/// What an engine without a catalog entry can do, going by its protocol.
pub fn capabilities_of(protocol: EngineProtocol) -> ThreadCapabilities {
    match protocol {
        EngineProtocol::ClaudeStream => claude_code(),
        EngineProtocol::CodexAppServer => codex(),
        EngineProtocol::Acp => acp(),
        EngineProtocol::PiRpc => pi(),
    }
}

fn all_modes() -> Vec<ApprovalMode> {
    vec![ApprovalMode::Review, ApprovalMode::Auto, ApprovalMode::Yolo]
}

fn claude_code() -> ThreadCapabilities {
    ThreadCapabilities {
        steer: true,
        compact: true,
        fork_native: true,
        approval_modes: all_modes(),
        policy_enforcement: PolicyEnforcement::Native,
        host_mcp_bridge: true,
        subagent_approvals: true,
        promote_to_thread: true,
        ..ThreadCapabilities::default()
    }
}

fn codex() -> ThreadCapabilities {
    ThreadCapabilities {
        steer: true,
        compact: true,
        rollback_conversation: true,
        fork_native: true,
        fork_at_item: true,
        approval_modes: all_modes(),
        policy_enforcement: PolicyEnforcement::Native,
        host_mcp_bridge: true,
        promote_to_thread: true,
        ..ThreadCapabilities::default()
    }
}

fn antigravity() -> ThreadCapabilities {
    ThreadCapabilities {
        steer: true,
        compact: true,
        fork_native: true,
        approval_modes: all_modes(),
        policy_enforcement: PolicyEnforcement::Native,
        host_mcp_bridge: true,
        promote_to_thread: true,
        ..ThreadCapabilities::default()
    }
}

/// Any agent that speaks ACP. Pengby decides at the requests it sends, and a
/// session says what more it can do once it is open.
fn acp() -> ThreadCapabilities {
    ThreadCapabilities {
        approval_modes: all_modes(),
        policy_enforcement: PolicyEnforcement::ClientBoundary,
        host_mcp_bridge: true,
        promote_to_thread: true,
        ..ThreadCapabilities::default()
    }
}

/// Pi never asks before it runs a tool, so no stricter mode can be promised.
fn pi() -> ThreadCapabilities {
    ThreadCapabilities {
        steer: true,
        compact: true,
        fork_native: true,
        approval_modes: vec![ApprovalMode::Yolo],
        policy_enforcement: PolicyEnforcement::ClientBoundary,
        promote_to_thread: true,
        ..ThreadCapabilities::default()
    }
}

pub(crate) const ASKS_PENGBY: &str = "Runs with your user account. Pengby decides when it asks; what it does without asking is up to its own settings.";

const CLAUDE_MODES: &[Mode] = &[
    Mode {
        id: "default",
        name: "Ask first",
        description: "Asks before it edits files or runs commands your rules do not cover.",
        approval_mode: Some(ApprovalMode::Review),
        launch_args: &[],
    },
    Mode {
        id: "acceptEdits",
        name: "Accept edits",
        description: "Edits files in the project without asking and asks about the rest.",
        approval_mode: None,
        launch_args: &[],
    },
    Mode {
        id: "auto",
        name: "Auto",
        description: "Its own reviewer approves safe actions and asks about risky ones.",
        approval_mode: Some(ApprovalMode::Auto),
        launch_args: &[],
    },
    Mode {
        id: "plan",
        name: "Plan",
        description: "Reads and plans without changing anything.",
        approval_mode: None,
        launch_args: &[],
    },
    Mode {
        id: "bypassPermissions",
        name: "Full access",
        description: "Does everything without asking.",
        approval_mode: Some(ApprovalMode::Yolo),
        launch_args: &[],
    },
];

const CODEX_MODES: &[Mode] = &[
    Mode {
        id: "approval-required",
        name: "Ask first",
        description: "Asks before it edits files or runs anything but simple reads.",
        approval_mode: Some(ApprovalMode::Review),
        launch_args: &[],
    },
    Mode {
        id: "auto-accept-edits",
        name: "Accept edits",
        description: "Works freely in the project and asks to go beyond its sandbox.",
        approval_mode: None,
        launch_args: &[],
    },
    Mode {
        id: "auto",
        name: "Auto",
        description: "Works in the project, and its own reviewer decides what may go beyond the sandbox.",
        approval_mode: Some(ApprovalMode::Auto),
        launch_args: &[],
    },
    Mode {
        id: "plan",
        name: "Plan",
        description: "Reads and plans in a sandbox that cannot write.",
        approval_mode: None,
        launch_args: &[],
    },
    Mode {
        id: "full-access",
        name: "Full access",
        description: "Runs without a sandbox and without asking.",
        approval_mode: Some(ApprovalMode::Yolo),
        launch_args: &[],
    },
];

const ANTIGRAVITY_MODES: &[Mode] = &[
    Mode {
        id: "default",
        name: "Ask first",
        description: "Asks before edits and commands, except for what your Antigravity permission settings allow.",
        approval_mode: Some(ApprovalMode::Review),
        launch_args: &[],
    },
    Mode {
        id: "accept-edits",
        name: "Accept edits",
        description: "Edits files in the project without asking and asks about the rest.",
        approval_mode: None,
        launch_args: &[],
    },
    Mode {
        id: "auto",
        name: "Auto",
        description: "Its own reviewer approves edits and safe commands and asks about the rest.",
        approval_mode: Some(ApprovalMode::Auto),
        launch_args: &[],
    },
    Mode {
        id: "plan",
        name: "Plan",
        description: "Plans before it changes anything.",
        approval_mode: None,
        launch_args: &[],
    },
    Mode {
        id: "full-access",
        name: "Full access",
        description: "Does everything without asking.",
        approval_mode: Some(ApprovalMode::Yolo),
        launch_args: &["--dangerously-skip-permissions"],
    },
];

/// What the ACP agents without an entry of their own detail share.
const ACP_AGENT: CatalogEntry = CatalogEntry {
    driver_id: "",
    display_name: "",
    description: "",
    protocol: EngineProtocol::Acp,
    binary_candidates: &[],
    shared_name: None,
    env_override: "",
    default_args: &["acp"],
    default_env: &[],
    install_hint: "",
    sandbox_description: ASKS_PENGBY,
    default_modes: &[],
    plan_mode: None,
    capabilities: acp,
    auth_command: "",
    account_env: &[],
    config_dir: ConfigDir::Unknown,
    sign_in_marks: &[],
    aliases: &[],
    tool_call_limit: None,
};

pub static CATALOG: &[CatalogEntry] = &[
    CatalogEntry {
        driver_id: "claude-code",
        display_name: "Claude Code",
        description: "Anthropic's coding agent, on your Claude plan or API key.",
        protocol: EngineProtocol::ClaudeStream,
        binary_candidates: &["claude"],
        env_override: "PENGBY_CLAUDE_CODE_PATH",
        // The driver writes them all: they depend on the session.
        default_args: &[],
        // Work it would go on with after its turn has ended could not be
        // shown or stopped from the chat.
        default_env: &[("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS", "1")],
        install_hint: "Install it with: curl -fsSL https://claude.ai/install.sh | bash",
        sandbox_description: "Runs with your user account, held to its own permission rules and the sandbox in its settings.",
        default_modes: CLAUDE_MODES,
        plan_mode: Some("plan"),
        capabilities: claude_code,
        auth_command: "claude auth login",
        account_env: &[
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_BASE_URL",
            "CLAUDE_CODE_OAUTH_TOKEN",
        ],
        config_dir: ConfigDir::Variable("CLAUDE_CONFIG_DIR"),
        sign_in_marks: &[
            SignInMark {
                usual: ".claude/.credentials.json",
                in_config_dir: ".credentials.json",
                key: None,
            },
            // Where the secret itself is in the system's keychain.
            SignInMark {
                usual: ".claude.json",
                in_config_dir: ".claude.json",
                key: Some("oauthAccount"),
            },
        ],
        aliases: &["claude", "claude code"],
        ..ACP_AGENT
    },
    CatalogEntry {
        driver_id: "codex",
        display_name: "Codex",
        description: "OpenAI's coding agent, on your ChatGPT plan or API key.",
        protocol: EngineProtocol::CodexAppServer,
        binary_candidates: &["codex"],
        env_override: "PENGBY_CODEX_PATH",
        default_args: &["app-server", "--stdio"],
        install_hint: "Install it with: npm install -g @openai/codex",
        sandbox_description: "Runs commands in its own sandbox, which can write to the project only. Full access turns the sandbox off.",
        default_modes: CODEX_MODES,
        plan_mode: Some("plan"),
        capabilities: codex,
        auth_command: "codex login",
        account_env: &["OPENAI_API_KEY", "OPENAI_BASE_URL", "CODEX_API_KEY"],
        config_dir: ConfigDir::Variable("CODEX_HOME"),
        sign_in_marks: &[SignInMark {
            usual: ".codex/auth.json",
            in_config_dir: "auth.json",
            key: None,
        }],
        aliases: &["codex", "openai codex"],
        ..ACP_AGENT
    },
    CatalogEntry {
        driver_id: "antigravity",
        display_name: "Antigravity",
        description: "Google's coding agent, on your Google account.",
        binary_candidates: &["agy"],
        env_override: "PENGBY_ANTIGRAVITY_PATH",
        default_args: &["acp", "--stdio"],
        install_hint: "Get it from https://antigravity.google",
        sandbox_description: "Runs with your user account, held to its own permission settings.",
        default_modes: ANTIGRAVITY_MODES,
        plan_mode: Some("plan"),
        capabilities: antigravity,
        auth_command: "agy login",
        account_env: &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
        config_dir: ConfigDir::Argument {
            flag: "--app-data-dir",
            inside: ".gemini",
        },
        sign_in_marks: &[SignInMark {
            usual: ".gemini/antigravity-cli/antigravity-oauth-token",
            in_config_dir: "antigravity-oauth-token",
            key: None,
        }],
        aliases: &["antigravity", "agy", "google antigravity"],
        tool_call_limit: Some(Duration::from_secs(180)),
        ..ACP_AGENT
    },
    CatalogEntry {
        driver_id: "opencode",
        display_name: "OpenCode",
        description: "An open-source coding agent that works with many providers.",
        binary_candidates: &["opencode"],
        env_override: "PENGBY_OPENCODE_PATH",
        install_hint: "Install it with: curl -fsSL https://opencode.ai/install | bash",
        auth_command: "opencode auth login",
        aliases: &["opencode", "open code"],
        ..ACP_AGENT
    },
    CatalogEntry {
        driver_id: "copilot",
        display_name: "GitHub Copilot",
        description: "GitHub's coding agent, on your Copilot plan.",
        binary_candidates: &["copilot", "github-copilot-cli"],
        env_override: "PENGBY_COPILOT_PATH",
        default_args: &["--acp"],
        install_hint: "Install it with: npm install -g @github/copilot",
        auth_command: "copilot login",
        account_env: &["COPILOT_GITHUB_TOKEN", "GH_TOKEN", "GITHUB_TOKEN"],
        aliases: &["copilot", "github copilot", "copilot cli"],
        ..ACP_AGENT
    },
    CatalogEntry {
        driver_id: "cursor",
        display_name: "Cursor Agent",
        description: "Cursor's coding agent, on your Cursor plan.",
        binary_candidates: &["cursor-agent", "agent"],
        shared_name: Some(("agent", "cursor")),
        env_override: "PENGBY_CURSOR_PATH",
        install_hint: "Install it with: curl https://cursor.com/install -fsS | bash",
        auth_command: "cursor-agent login",
        account_env: &["CURSOR_API_KEY"],
        aliases: &["cursor", "cursor agent", "cursor cli"],
        ..ACP_AGENT
    },
    CatalogEntry {
        driver_id: "gemini",
        display_name: "Gemini CLI",
        description: "Google's open-source coding agent for Gemini models.",
        binary_candidates: &["gemini"],
        env_override: "PENGBY_GEMINI_CLI_PATH",
        // `--experimental-acp` is its former name for the same.
        default_args: &["--acp"],
        install_hint: "Install it with: npm install -g @google/gemini-cli",
        auth_command: "gemini",
        account_env: &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
        aliases: &["gemini", "gemini cli"],
        ..ACP_AGENT
    },
    CatalogEntry {
        driver_id: "kiro",
        display_name: "Kiro",
        description: "The Kiro coding agent, on your Kiro plan.",
        binary_candidates: &["kiro-cli", "kiro"],
        env_override: "PENGBY_KIRO_PATH",
        install_hint: "See https://kiro.dev/docs/cli to install it.",
        auth_command: "kiro-cli login",
        account_env: &["KIRO_API_KEY"],
        aliases: &["kiro", "kiro cli"],
        ..ACP_AGENT
    },
    CatalogEntry {
        driver_id: "pi",
        display_name: "Pi",
        description: "A small open-source coding agent made to be extended.",
        protocol: EngineProtocol::PiRpc,
        binary_candidates: &["pi"],
        env_override: "PENGBY_PI_PATH",
        default_args: &["--mode", "rpc"],
        install_hint: "See https://github.com/earendil-works/pi to install it.",
        sandbox_description: "Runs with your user account and never asks before it uses a tool, unless an extension you installed does.",
        capabilities: pi,
        auth_command: "pi",
        aliases: &["pi", "pi agent"],
        ..ACP_AGENT
    },
    CatalogEntry {
        driver_id: "muse",
        display_name: "Muse Code",
        description: "Meta's coding agent for Muse models.",
        binary_candidates: &["muse"],
        env_override: "PENGBY_MUSE_PATH",
        // It answers over ACP only with this set.
        default_env: &[("MUSE_EXPERIMENTAL_ACP", "on")],
        install_hint: "See https://dev.meta.ai/docs/muse-code to install it.",
        auth_command: "muse",
        aliases: &["muse", "muse code"],
        ..ACP_AGENT
    },
    CatalogEntry {
        driver_id: "fx",
        display_name: "fx",
        description: "The fx coding agent.",
        binary_candidates: &["fx"],
        env_override: "PENGBY_FX_PATH",
        install_hint: "Install fx and make sure `fx acp` runs in a terminal.",
        auth_command: "fx",
        aliases: &["fx"],
        ..ACP_AGENT
    },
    CatalogEntry {
        driver_id: "hermes",
        display_name: "Hermes Agent",
        description: "Nous Research's open-source agent.",
        binary_candidates: &["hermes"],
        env_override: "PENGBY_HERMES_PATH",
        install_hint: "Install Hermes Agent and make sure `hermes acp` runs in a terminal.",
        auth_command: "hermes",
        aliases: &["hermes", "hermes agent"],
        ..ACP_AGENT
    },
    CatalogEntry {
        driver_id: "grok",
        display_name: "Grok Build",
        description: "xAI's coding agent.",
        binary_candidates: &["grok"],
        env_override: "PENGBY_GROK_PATH",
        default_args: &["agent", "stdio"],
        install_hint: "Install it with: npm install -g @xai-official/grok",
        auth_command: "grok",
        account_env: &["XAI_API_KEY"],
        aliases: &["grok", "grok build", "grok cli"],
        ..ACP_AGENT
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_entry_is_complete_and_no_name_means_two_engines() {
        let mut names = HashSet::new();
        for entry in CATALOG {
            let id = entry.driver_id;
            assert!(
                !entry.display_name.is_empty() && !entry.description.is_empty(),
                "{id}"
            );
            assert!(!entry.binary_candidates.is_empty(), "{id}");
            assert!(
                !entry.install_hint.is_empty() && !entry.auth_command.is_empty(),
                "{id}"
            );
            assert!(entry.env_override.starts_with("PENGBY_"), "{id}");
            assert_ne!(id, CUSTOM_DRIVER_ID);
            assert!((entry.capabilities)().queue, "{id}");
            for alias in entry.aliases {
                assert!(names.insert(alias.to_lowercase()), "{alias} is used twice");
            }
            if let Some(plan) = entry.plan_mode {
                assert!(entry.mode(plan).is_some(), "{id}");
            }
            // A mode an engine is said to hold to is one it has.
            if !entry.default_modes.is_empty() {
                for approval in (entry.capabilities)().approval_modes {
                    assert!(entry.mode_for(approval).is_some(), "{id} {approval:?}");
                }
            }
        }
        assert_eq!(CATALOG.len(), 13);
    }

    #[test]
    fn engines_are_found_by_what_people_call_them() {
        for (said, id) in [
            ("claude", "claude-code"),
            ("Claude Code", "claude-code"),
            ("claude-code", "claude-code"),
            ("codex", "codex"),
            ("agy", "antigravity"),
            ("Antigravity", "antigravity"),
            ("OpenCode", "opencode"),
            ("github copilot", "copilot"),
            ("GitHub-Copilot", "copilot"),
            ("cursor", "cursor"),
            ("grok build", "grok"),
            ("gemini cli", "gemini"),
            ("kiro", "kiro"),
            ("pi", "pi"),
            ("Muse  Code", "muse"),
            ("fx", "fx"),
            ("hermes agent", "hermes"),
        ] {
            assert_eq!(find(said).map(|entry| entry.driver_id), Some(id), "{said}");
        }
        assert!(find("an engine").is_none());
        assert!(find("").is_none());
    }
}
