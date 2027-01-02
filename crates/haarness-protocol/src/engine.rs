//! Engines: the coding agents a chat can run on. Pengby's own agent is the
//! native engine; every other one is a program on this machine that Pengby
//! starts and talks to over the program's published protocol.
//!
//! Clients decide what to show from [`ThreadCapabilities`] and the labels sent
//! here. They never branch on an engine's id or driver.
use crate::{ApprovalMode, Thread};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt};
use utoipa::ToSchema;

/// Servers advertising this list engines at `/v1/engines`, accept
/// [`CreateThreadRequest::engine`](crate::CreateThreadRequest::engine), and
/// answer the handoff and promote routes.
pub const ENGINES_CAPABILITY: &str = "engines.v1";

/// How Pengby talks to an engine's program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum EngineProtocol {
    /// Claude Code's two-way JSON stream on standard input and output.
    ClaudeStream,
    /// The Codex app server's JSON-RPC on standard input and output.
    CodexAppServer,
    /// The Agent Client Protocol on standard input and output.
    Acp,
    /// Pi's JSON-line commands and events on standard input and output.
    PiRpc,
}

/// The engine a chat or turn runs on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum EngineRef {
    /// Pengby's own agent and providers.
    #[default]
    Native,
    /// A program on this machine.
    External {
        /// The configured engine (`claude-work`). It is the driver's id for
        /// an engine used as it comes.
        // Named one by one: the OpenAPI schema leaves out `rename_all_fields`.
        #[serde(rename = "instanceId")]
        instance_id: String,
        /// The catalog entry that drives it (`claude-code`).
        #[serde(rename = "driverId")]
        driver_id: String,
    },
}

impl EngineRef {
    /// Whether this is Pengby's own agent.
    #[must_use]
    pub const fn is_native(&self) -> bool {
        matches!(self, Self::Native)
    }

    /// The configured engine's id; none for Pengby's own agent.
    #[must_use]
    pub fn instance_id(&self) -> Option<&str> {
        match self {
            Self::Native => None,
            Self::External { instance_id, .. } => Some(instance_id),
        }
    }
}

/// Why a model's response ended, the same words whatever provider sent it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    /// The model had said what it wanted to.
    EndTurn,
    /// It asked for tools and waits for what they return.
    ToolCalls,
    /// It reached the most it may write in one response and was cut off.
    OutputLimit,
    /// A newer server sent another reason.
    #[serde(other)]
    Other,
}

/// Who pays for a turn, so usage covered by a flat plan is never added to
/// what API keys spent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UsageBillingKind {
    /// Charged per token to an API key or a Pengby balance.
    #[default]
    ApiMetered,
    /// Covered by a plan the engine's own account pays for.
    Subscription,
    /// The engine does not say, or a newer server sent another kind.
    #[serde(other)]
    Unknown,
}

impl UsageBillingKind {
    /// What a turn on `engine` counts as until the engine reports its plan.
    #[must_use]
    pub const fn assumed_for(engine: &EngineRef) -> Self {
        match engine {
            EngineRef::Native => Self::ApiMetered,
            EngineRef::External { .. } => Self::Unknown,
        }
    }

    /// Whether a cost in dollars belongs in API spending totals.
    #[must_use]
    pub const fn counts_as_spend(self) -> bool {
        matches!(self, Self::ApiMetered)
    }
}

/// Who holds an engine to a chat's approval mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum PolicyEnforcement {
    /// The engine itself, with its own permission rules or sandbox.
    Native,
    /// Pengby, at the requests the engine sends it. What the engine does
    /// without asking is not held back.
    #[default]
    #[serde(other)]
    ClientBoundary,
}

/// What a chat's engine can do, as the server found it. A client shows an
/// action only when its field allows it. A field an older server leaves out
/// reads as "cannot".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[allow(clippy::struct_excessive_bools)]
pub struct ThreadCapabilities {
    /// A message sent during a turn can join that turn.
    pub steer: bool,
    /// Messages can wait for the running turn to end. Pengby keeps the queue,
    /// so every engine has it.
    pub queue: bool,
    /// The conversation can be shortened on request.
    pub compact: bool,
    /// Side questions (`/btw`) work without touching the conversation.
    pub btw: bool,
    /// Undo also rewinds the engine's own conversation. When false, undo puts
    /// files back and the next message starts a fresh engine session.
    pub rollback_conversation: bool,
    /// A fork keeps the engine's own memory of the conversation.
    pub fork_native: bool,
    /// A fork can start from an earlier message, not only the latest.
    pub fork_at_item: bool,
    /// The approval modes that hold for this chat.
    pub approval_modes: Vec<ApprovalMode>,
    pub policy_enforcement: PolicyEnforcement,
    /// Pengby's own tools can be offered to the engine over MCP.
    pub host_mcp_bridge: bool,
    /// Pengby's agent profiles apply.
    pub custom_agents: bool,
    /// Approval requests from the engine's subagents reach the person.
    pub subagent_approvals: bool,
    /// A delegated chat on this engine can become a chat of its own.
    pub promote_to_thread: bool,
}

impl Default for ThreadCapabilities {
    fn default() -> Self {
        Self {
            steer: false,
            queue: true,
            compact: false,
            btw: false,
            rollback_conversation: false,
            fork_native: false,
            fork_at_item: false,
            approval_modes: vec![ApprovalMode::Review],
            policy_enforcement: PolicyEnforcement::ClientBoundary,
            host_mcp_bridge: false,
            custom_agents: false,
            subagent_approvals: false,
            promote_to_thread: false,
        }
    }
}

impl ThreadCapabilities {
    /// What a chat on Pengby's own agent can do.
    #[must_use]
    pub fn native() -> Self {
        Self {
            steer: true,
            queue: true,
            compact: true,
            btw: true,
            rollback_conversation: true,
            fork_native: true,
            fork_at_item: true,
            approval_modes: vec![ApprovalMode::Review, ApprovalMode::Auto, ApprovalMode::Yolo],
            policy_enforcement: PolicyEnforcement::Native,
            // Its tools are Pengby's already; nothing has to be bridged.
            host_mcp_bridge: false,
            custom_agents: true,
            subagent_approvals: true,
            promote_to_thread: true,
        }
    }
}

/// Whether an engine's own account is signed in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EngineAuthStatus {
    Authenticated,
    SignedOut,
    /// Checking failed.
    Error,
    /// Not checked, or the engine gives no way to tell.
    #[default]
    #[serde(other)]
    Unknown,
}

/// How a sign-in method works.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EngineAuthMethodKind {
    /// Run `command` in a terminal and follow what it says.
    Terminal,
    /// Set the environment variable `envName` for the engine.
    Environment,
    /// The engine signs in by itself when asked over its protocol.
    #[default]
    #[serde(other)]
    Engine,
}

/// One way to sign in to an engine.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineAuthMethod {
    pub id: String,
    pub kind: EngineAuthMethodKind,
    /// The name to show.
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_name: Option<String>,
}

/// An engine's sign-in, without anything that identifies the person.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineAuthInfo {
    pub status: EngineAuthStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub methods: Vec<EngineAuthMethod>,
    /// The plan the account is on, in the engine's words (`max`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// Who pays for turns on this account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billing_kind: Option<UsageBillingKind>,
}

/// One value of an [`EngineTraitDescriptor`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineTraitOption {
    pub value: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// A setting a model offers besides its name (thinking level, speed), with
/// the engine's own words for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineTraitDescriptor {
    /// The id to send back when changing it.
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub options: Vec<EngineTraitOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_value: Option<String>,
}

/// A model an engine can run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineModelOption {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    /// Reasoning levels it accepts, weakest first; empty when it has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasoning_efforts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub traits: Vec<EngineTraitDescriptor>,
}

/// A permission mode an engine offers under its own name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineModeOption {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The approval mode it stands for; none for a mode without a match,
    /// such as planning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_mode: Option<ApprovalMode>,
}

/// How much of a plan's allowance is used.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineQuotaWindow {
    pub id: String,
    /// The name to show (`Weekly`).
    pub label: String,
    /// From 0 to 100.
    pub used_percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_minutes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<DateTime<Utc>>,
}

/// An engine as Settings and the model picker show it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::struct_excessive_bools)]
pub struct EngineInfo {
    /// The configured engine's id: `instanceId` of an [`EngineRef`].
    pub id: String,
    pub driver_id: String,
    pub name: String,
    pub description: String,
    pub protocol: EngineProtocol,
    /// Pengby knows this engine; false for one a person described themselves.
    pub builtin: bool,
    /// Its program was found on this machine.
    pub available: bool,
    pub enabled: bool,
    /// It is on because it was found ready to use, not because anyone turned
    /// it on.
    #[serde(default)]
    pub auto_enabled: bool,
    /// Pengby's agent may hand it work without being told to.
    pub auto_delegate: bool,
    /// Chats can run on it directly.
    pub direct_enabled: bool,
    /// Pengby's agent can hand it work when a person asks for that.
    #[serde(default)]
    pub delegate_enabled: bool,
    /// Pengby offers it its own tools (browser, previews, project memory).
    #[serde(default)]
    pub host_mcp: bool,
    /// The names a person can call it by after `@`, its id first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// The folder of the account it uses, when the settings name one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dir: Option<String>,
    /// It exists only in the settings, so it can be removed there.
    #[serde(default)]
    pub removable: bool,
    /// The program found, or the one looked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_hint: Option<String>,
    /// What stands between the engine and this machine, in one sentence.
    pub sandbox_description: String,
    /// Engines sharing this value can continue each other's sessions (two
    /// entries on one account).
    pub continuation_group: String,
    #[serde(default)]
    pub auth_status: EngineAuthStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auth_methods: Vec<EngineAuthMethod>,
    #[serde(default)]
    pub capabilities: ThreadCapabilities,
    #[serde(default)]
    pub models: Vec<EngineModelOption>,
    /// The model the person set for it; absent leaves the engine's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The reasoning effort the person set for it; absent leaves the
    /// engine's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The model it runs when a chat names none: `model`, or the engine's own
    /// where it told one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(default)]
    pub modes: Vec<EngineModeOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quotas: Vec<EngineQuotaWindow>,
    /// Why it cannot be used right now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The part of [`EngineInfo`] that changes while Pengby runs, cheap enough to
/// ask for at startup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineStatus {
    pub id: String,
    pub available: bool,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default)]
    pub auth: EngineAuthInfo,
    pub checked_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// One engine's settings, under its id in the person's own `pengby.json`.
///
/// Pengby reads these from the global settings file only. A project's
/// settings must never supply one: `command`, `args` and `env` choose a
/// program that runs on this machine, and a cloned repository has no say in
/// that.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineInstanceConfig {
    /// Left out, an engine that comes with Pengby is on while it is installed
    /// and signed in, and any other is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Chats can run on it. On when the engine is enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct: Option<bool>,
    /// Pengby's agent can hand it work when asked to. On when the engine is
    /// enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegate: Option<bool>,
    /// Pengby's agent may hand it work by its own choice. Off unless set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_delegate: Option<bool>,
    /// The known engine this is another account of: `claude-work` with
    /// `"driver": "claude-code"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// How to talk to a program Pengby does not know; `acp` unless set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<EngineProtocol>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// For an engine Pengby knows, arguments added to the ones it passes
    /// anyway; for any other, all the arguments there are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, String>>,
    /// The folder the engine keeps this account's sign-in and settings in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dir: Option<String>,
    /// The model chats and handed out work run on when they name none. Left
    /// out, the engine chooses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The reasoning effort to go with it, where the model takes it. Left
    /// out, the engine chooses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Offer Pengby's own tools to the engine. On unless set to false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_mcp: Option<bool>,
}

/// Whether an engine is on, and who had it so.
///
/// Settings alone cannot tell, so [`EngineInstanceConfig`] has no such
/// question to ask: it takes the answer, which the server works out in one
/// place from the settings and what it finds on the machine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EngineSwitch {
    pub enabled: bool,
    /// On without the person having said so.
    pub auto_enabled: bool,
}

impl EngineInstanceConfig {
    /// The person's own word, or, where there is none, whether the engine is
    /// `ready` to be used without one.
    #[must_use]
    pub fn switch(&self, ready: bool) -> EngineSwitch {
        EngineSwitch {
            enabled: self.enabled.unwrap_or(ready),
            auto_enabled: self.enabled.is_none() && ready,
        }
    }

    #[must_use]
    pub fn runs_chats(&self, switch: EngineSwitch) -> bool {
        switch.enabled && self.direct.unwrap_or(true)
    }

    #[must_use]
    pub fn takes_delegated_work(&self, switch: EngineSwitch) -> bool {
        switch.enabled && self.delegate.unwrap_or(true)
    }

    /// Whether Pengby's agent may pick this engine unprompted. Never so by
    /// itself, however the engine came to be on.
    #[must_use]
    pub fn takes_work_unasked(&self, switch: EngineSwitch) -> bool {
        self.takes_delegated_work(switch) && self.auto_delegate.unwrap_or(false)
    }

    #[must_use]
    pub fn offers_host_tools(&self) -> bool {
        self.host_mcp.unwrap_or(true)
    }
}

/// Leaves out the values in `env` and `args`, which often hold keys.
impl fmt::Debug for EngineInstanceConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EngineInstanceConfig")
            .field("enabled", &self.enabled)
            .field("direct", &self.direct)
            .field("delegate", &self.delegate)
            .field("auto_delegate", &self.auto_delegate)
            .field("driver", &self.driver)
            .field("name", &self.name)
            .field("protocol", &self.protocol)
            .field("command", &self.command)
            .field("args", &self.args.as_ref().map(Vec::len))
            .field(
                "env",
                &self.env.as_ref().map(|env| env.keys().collect::<Vec<_>>()),
            )
            .field("config_dir", &self.config_dir)
            .field("model", &self.model)
            .field("effort", &self.effort)
            .field("mode", &self.mode)
            .field("host_mcp", &self.host_mcp)
            .finish()
    }
}

/// What choosing a [`PermissionOptionInfo`] does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PermissionOptionKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
    /// Neither a plain yes nor a plain no; show the label and let the person
    /// decide.
    #[serde(other)]
    Other,
}

/// An answer the engine itself offers to a request, in its own words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PermissionOptionInfo {
    pub id: String,
    /// The words to show. A client never shows `id` or `kind` instead.
    pub label: String,
    pub kind: PermissionOptionKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Answer of `GET /v1/engines`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineListResponse {
    pub engines: Vec<EngineInfo>,
}

/// Body of `POST /v1/engines`: add an engine of the person's own, or another
/// account of one Pengby knows (`driver` and `configDir` in `config`). It is
/// written to the person's global settings, never a project's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateEngineRequest {
    /// The new engine's id, not in use yet: only a-z, 0-9 and `-`.
    pub id: String,
    pub config: EngineInstanceConfig,
}

/// Body of `PATCH /v1/engines/{id}`: the settings to change; what is left out
/// stays as it is. An empty text clears a setting. The server writes it to
/// the person's global settings, never a project's.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateEngineRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegate: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_delegate: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_mcp: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// By id or name. One the engine does not have is refused, where it has
    /// told its models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Refused where `model` does not take it. A new `model` clears one it
    /// does not take.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// The program to run instead of the one found on this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Replaces every argument the engine has; `[]` leaves none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dir: Option<String>,
    /// Variables to set, or to remove with `null`. The others stay, since a
    /// client is never shown their values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, Option<String>>>,
}

impl UpdateEngineRequest {
    /// `config` with these changes made.
    #[must_use]
    pub fn applied_to(&self, mut config: EngineInstanceConfig) -> EngineInstanceConfig {
        fn text(change: Option<&String>, setting: &mut Option<String>) {
            if let Some(change) = change {
                let change = change.trim();
                *setting = (!change.is_empty()).then(|| change.to_owned());
            }
        }
        for (change, setting) in [
            (self.enabled, &mut config.enabled),
            (self.direct, &mut config.direct),
            (self.delegate, &mut config.delegate),
            (self.auto_delegate, &mut config.auto_delegate),
            (self.host_mcp, &mut config.host_mcp),
        ] {
            if change.is_some() {
                *setting = change;
            }
        }
        text(self.name.as_ref(), &mut config.name);
        text(self.model.as_ref(), &mut config.model);
        text(self.effort.as_ref(), &mut config.effort);
        text(self.mode.as_ref(), &mut config.mode);
        text(self.command.as_ref(), &mut config.command);
        text(self.config_dir.as_ref(), &mut config.config_dir);
        if let Some(args) = &self.args {
            config.args = (!args.is_empty()).then(|| args.clone());
        }
        if let Some(changes) = &self.env {
            let mut env = config.env.take().unwrap_or_default();
            for (name, value) in changes {
                match value {
                    Some(value) => env.insert(name.clone(), value.clone()),
                    None => env.remove(name),
                };
            }
            config.env = (!env.is_empty()).then_some(env);
        }
        config
    }
}

/// Leaves out the values in `env` and `args`, which often hold keys.
impl fmt::Debug for UpdateEngineRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UpdateEngineRequest")
            .field("enabled", &self.enabled)
            .field("direct", &self.direct)
            .field("delegate", &self.delegate)
            .field("auto_delegate", &self.auto_delegate)
            .field("host_mcp", &self.host_mcp)
            .field("name", &self.name)
            .field("model", &self.model)
            .field("effort", &self.effort)
            .field("mode", &self.mode)
            .field("command", &self.command)
            .field("args", &self.args.as_ref().map(Vec::len))
            .field("config_dir", &self.config_dir)
            .field(
                "env",
                &self.env.as_ref().map(|env| env.keys().collect::<Vec<_>>()),
            )
            .finish()
    }
}

/// Body of `POST /v1/engines/{id}/probe`, which starts the engine briefly to
/// read its version, models, modes and remaining allowance.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProbeEngineRequest {
    /// Ask again even when a recent answer is at hand.
    #[serde(default)]
    pub refresh: bool,
}

/// Body of `POST /v1/engines/{id}/sign-in`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineSignInRequest {
    /// The [`EngineAuthMethod::id`] to use.
    pub method_id: String,
}

/// What signing in needs next.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineSignInResponse {
    pub auth: EngineAuthInfo,
    /// The command for the person to run in a terminal, when that is how the
    /// method works.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

/// Where a handoff goes on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum HandoffMode {
    /// In this chat: a divider marks where the engines changed.
    #[default]
    InPlace,
    /// In a copy of the chat; this one stays as it is, on its own engine.
    Fork,
}

/// Body of `POST /v1/threads/{id}/handoff`: go on with this work on another
/// engine. It gets a short account of the chat so far, and reads the rest
/// with `pengby_thread_read` when it needs it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct HandoffThreadRequest {
    pub target_engine: EngineRef,
    /// The engine's model; omitted, its default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_model: Option<String>,
    /// For Pengby's own agent, the provider of `targetModel`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_provider: Option<String>,
    /// The agent the chat goes on as. One whose definition names an engine
    /// fits that engine only, and brings its model unless `targetModel`
    /// names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_agent: Option<String>,
    #[serde(default)]
    pub mode: HandoffMode,
    /// The new chat's title, for a fork.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// What the next engine should know or do first, told to it along with
    /// the account of the chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct HandoffThreadResponse {
    /// The chat that goes on: the same one, or the fork.
    pub thread: Thread,
}

/// Body of `POST /v1/threads/{id}/promote`: make a delegated chat one of the
/// person's own chats, with its history and engine session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PromoteThreadRequest {
    /// Omitted, it keeps the title it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PromoteThreadResponse {
    pub thread: Thread,
}

/// How a registry engine is delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RegistryDistributionKind {
    /// A program downloaded and unpacked by Pengby.
    Binary,
    /// A package `npx` fetches and runs; needs Node.js on this machine.
    Npx,
    /// A package `uvx` fetches and runs; needs uv on this machine.
    Uvx,
}

/// One way to install a registry engine on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RegistryDistributionInfo {
    pub kind: RegistryDistributionKind,
    /// The address of the archive, or the name of the package.
    pub source: String,
    /// The registry lists a checksum the download is held to. Packages have
    /// none; their own tool checks them.
    pub checksum: bool,
    /// The tool it needs is on this machine.
    pub ready: bool,
}

/// An engine the public ACP registry lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RegistryEngineInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub website: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// The ways it installs here; empty when it has none for this machine.
    #[serde(default)]
    pub distributions: Vec<RegistryDistributionInfo>,
    /// The version Pengby installed, if it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_version: Option<String>,
}

/// Answer of `GET /v1/engines/registry`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineRegistryResponse {
    pub entries: Vec<RegistryEngineInfo>,
    /// When this copy of the registry was downloaded.
    pub fetched_at: DateTime<Utc>,
    /// The registry could not be reached, so this is an earlier copy.
    #[serde(default)]
    pub stale: bool,
}

/// Body of `POST /v1/engines/registry/{id}/install`, where `id` is the
/// [`RegistryEngineInfo::id`] to install.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct InstallRegistryEngineRequest {
    /// The version the person saw. The install stops if the registry has
    /// moved on since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Omitted, the server takes a program over a package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distribution: Option<RegistryDistributionKind>,
    /// Install a program the registry lists without a checksum. The person
    /// must have agreed to it.
    #[serde(default)]
    pub allow_unverified: bool,
}

/// Answer of `POST /v1/engines/registry/{id}/install`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct InstallRegistryEngineResponse {
    /// The id `config` is under in the settings. It differs from the
    /// registry's where Pengby has an engine of that name itself.
    pub id: String,
    pub version: String,
    /// The settings entry that runs it, switched off until the person turns
    /// it on.
    pub config: EngineInstanceConfig,
    /// The download matched the registry's checksum.
    pub verified: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CreateThreadRequest, ItemData, PendingPermissionInfo, Thread, ThreadId, Turn};
    use serde_json::{Value, json};

    fn thread() -> Value {
        json!({
            "id": uuid::Uuid::now_v7(),
            "title": "Before engines",
            "parentId": null,
            "archived": false,
            "agent": "build",
            "provider": "openai",
            "model": "gpt-5.4",
            "createdAt": "2026-12-01T00:00:00Z",
            "updatedAt": "2026-12-01T00:00:00Z"
        })
    }

    #[test]
    fn protocols_are_spelled_as_settings_write_them() {
        for (protocol, text) in [
            (EngineProtocol::ClaudeStream, "claude-stream"),
            (EngineProtocol::CodexAppServer, "codex-app-server"),
            (EngineProtocol::Acp, "acp"),
            (EngineProtocol::PiRpc, "pi-rpc"),
        ] {
            assert_eq!(serde_json::to_value(protocol).unwrap(), text);
            assert_eq!(
                serde_json::from_value::<EngineProtocol>(json!(text)).unwrap(),
                protocol
            );
        }
    }

    #[test]
    fn an_engine_reference_names_its_instance_and_driver() {
        let work = EngineRef::External {
            instance_id: "claude-work".into(),
            driver_id: "claude-code".into(),
        };
        let written = json!({
            "type": "external",
            "instanceId": "claude-work",
            "driverId": "claude-code"
        });
        assert_eq!(serde_json::to_value(&work).unwrap(), written);
        assert_eq!(serde_json::from_value::<EngineRef>(written).unwrap(), work);
        assert_eq!(work.instance_id(), Some("claude-work"));
        assert_eq!(
            serde_json::to_value(EngineRef::default()).unwrap(),
            json!({"type": "native"})
        );
        assert!(EngineRef::default().is_native());
    }

    #[test]
    fn records_from_before_engines_read_and_write_as_they_did() {
        let old: Thread = serde_json::from_value(thread()).unwrap();
        assert!(old.engine.is_none() && old.capabilities.is_none());
        let written = serde_json::to_value(&old).unwrap();
        assert!(written.get("engine").is_none(), "{written}");
        assert!(written.get("capabilities").is_none(), "{written}");
        assert_eq!(written["provider"], "openai");

        let turn: Turn = serde_json::from_value(json!({
            "id": uuid::Uuid::now_v7(),
            "threadId": old.id,
            "requestId": uuid::Uuid::now_v7(),
            "status": "completed",
            "agent": "build",
            "provider": "openai",
            "model": "gpt-5.4",
            "error": null,
            "createdAt": "2026-12-01T00:00:00Z",
            "updatedAt": "2026-12-01T00:00:00Z"
        }))
        .unwrap();
        assert!(turn.engine.is_none() && turn.billing_kind.is_none());
        let written = serde_json::to_value(&turn).unwrap();
        assert!(written.get("engine").is_none() && written.get("billingKind").is_none());

        let usage = json!({
            "type": "usage",
            "input_tokens": 1,
            "output_tokens": 2,
            "cache_read_tokens": 0,
            "cache_write_tokens": 0,
            "cost_usd": null
        });
        let item: ItemData = serde_json::from_value(usage.clone()).unwrap();
        assert_eq!(serde_json::to_value(&item).unwrap(), usage);

        let request: CreateThreadRequest = serde_json::from_value(json!({})).unwrap();
        assert!(request.engine.is_none());
    }

    #[test]
    fn a_thread_carries_its_engine_and_what_it_can_do() {
        let mut value = thread();
        value["engine"] = json!({"type": "external", "instanceId": "codex", "driverId": "codex"});
        value["capabilities"] = json!({"steer": true, "approvalModes": ["review", "yolo"]});
        let thread: Thread = serde_json::from_value(value).unwrap();
        assert_eq!(
            thread.engine.as_deref().and_then(EngineRef::instance_id),
            Some("codex")
        );
        let can = thread.capabilities.unwrap();
        assert!(can.steer && can.queue);
        // What the server left out is not offered.
        assert!(!can.compact && !can.rollback_conversation && !can.promote_to_thread);
        assert_eq!(
            can.approval_modes,
            [ApprovalMode::Review, ApprovalMode::Yolo]
        );
        assert_eq!(can.policy_enforcement, PolicyEnforcement::ClientBoundary);
    }

    #[test]
    fn plan_usage_never_counts_as_api_spending() {
        assert_eq!(UsageBillingKind::default(), UsageBillingKind::ApiMetered);
        let external = EngineRef::External {
            instance_id: "codex".into(),
            driver_id: "codex".into(),
        };
        let assumed = UsageBillingKind::assumed_for(&external);
        assert_eq!(assumed, UsageBillingKind::Unknown);
        assert!(!assumed.counts_as_spend());
        assert!(!UsageBillingKind::Subscription.counts_as_spend());
        assert!(UsageBillingKind::assumed_for(&EngineRef::Native).counts_as_spend());
        // A kind from a newer server is not mistaken for spending either.
        let newer: UsageBillingKind = serde_json::from_value(json!("credits")).unwrap();
        assert_eq!(newer, UsageBillingKind::Unknown);
    }

    #[test]
    fn settings_default_to_off_and_to_work_only_when_asked() {
        let empty: EngineInstanceConfig = serde_json::from_value(json!({})).unwrap();
        let off = empty.switch(false);
        assert_eq!(off, EngineSwitch::default());
        assert!(!empty.runs_chats(off) && !empty.takes_delegated_work(off));
        assert!(empty.offers_host_tools());
        // Ready to use, it is on by itself, and still waits to be asked.
        let ready = empty.switch(true);
        assert!(ready.enabled && ready.auto_enabled);
        assert!(empty.runs_chats(ready) && empty.takes_delegated_work(ready));
        assert!(!empty.takes_work_unasked(ready));
        assert_eq!(serde_json::to_value(&empty).unwrap(), json!({}));

        let on: EngineInstanceConfig = serde_json::from_value(json!({
            "enabled": true,
            "driver": "claude-code",
            "configDir": "~/.claude-work"
        }))
        .unwrap();
        // The person's word holds whatever is found, and is not Pengby's.
        for found in [true, false] {
            let switch = on.switch(found);
            assert!(switch.enabled && !switch.auto_enabled);
            assert!(on.runs_chats(switch) && on.takes_delegated_work(switch));
            assert!(!on.takes_work_unasked(switch));
            let refused = EngineInstanceConfig {
                enabled: Some(false),
                ..on.clone()
            };
            assert_eq!(refused.switch(found), EngineSwitch::default());
        }
        // Turning delegation off wins over allowing it unprompted.
        let muted = EngineInstanceConfig {
            delegate: Some(false),
            auto_delegate: Some(true),
            ..on
        };
        assert!(!muted.takes_work_unasked(muted.switch(true)));
    }

    #[test]
    fn printing_settings_shows_no_secret_values() {
        let config = EngineInstanceConfig {
            args: Some(vec!["--key=hunter2".into()]),
            env: Some(BTreeMap::from([("API_KEY".into(), "hunter2".into())])),
            ..EngineInstanceConfig::default()
        };
        let change = UpdateEngineRequest {
            args: config.args.clone(),
            env: Some(BTreeMap::from([("API_KEY".into(), Some("hunter2".into()))])),
            ..UpdateEngineRequest::default()
        };
        let printed = format!(
            "{change:?} {:?}",
            CreateEngineRequest {
                id: "mine".into(),
                config
            }
        );
        assert!(printed.contains("API_KEY"), "{printed}");
        assert!(!printed.contains("hunter2"), "{printed}");
    }

    #[test]
    fn a_change_leaves_everything_it_does_not_name() {
        let before = EngineInstanceConfig {
            enabled: Some(true),
            model: Some("opus".into()),
            config_dir: Some("~/.claude-work".into()),
            env: Some(BTreeMap::from([
                ("KEPT".into(), "1".into()),
                ("DROPPED".into(), "2".into()),
            ])),
            ..EngineInstanceConfig::default()
        };
        assert_eq!(
            UpdateEngineRequest::default().applied_to(before.clone()),
            before
        );
        let change: UpdateEngineRequest = serde_json::from_value(json!({
            "autoDelegate": true,
            "model": "",
            "env": {"DROPPED": null, "ADDED": "3"}
        }))
        .unwrap();
        let after = change.applied_to(before);
        assert_eq!(after.auto_delegate, Some(true));
        assert_eq!(after.enabled, Some(true));
        assert_eq!(after.model, None);
        assert_eq!(after.config_dir.as_deref(), Some("~/.claude-work"));
        assert_eq!(
            after.env.unwrap().into_iter().collect::<Vec<_>>(),
            [
                ("ADDED".to_owned(), "3".to_owned()),
                ("KEPT".to_owned(), "1".to_owned())
            ]
        );
    }

    #[test]
    fn a_handoff_goes_on_in_the_same_chat_unless_told_to_fork() {
        let request: HandoffThreadRequest = serde_json::from_value(json!({
            "targetEngine": {"type": "external", "instanceId": "codex", "driverId": "codex"}
        }))
        .unwrap();
        assert_eq!(request.mode, HandoffMode::InPlace);
        assert_eq!(request.target_engine.instance_id(), Some("codex"));
        let fork: HandoffThreadRequest = serde_json::from_value(json!({
            "targetEngine": {"type": "native"}, "mode": "fork"
        }))
        .unwrap();
        assert_eq!(fork.mode, HandoffMode::Fork);
        assert!(fork.target_engine.is_native());
    }

    #[test]
    fn a_handoff_item_reads_as_a_divider_between_two_engines() {
        let item = ItemData::Handoff {
            from_engine: EngineRef::External {
                instance_id: "claude-code".into(),
                driver_id: "claude-code".into(),
            },
            to_engine: EngineRef::Native,
            from_name: "Claude Code".into(),
            to_name: "Pengby".into(),
            to_model: None,
            summary: "Fix the parser".into(),
            instructions: None,
            thread_read_available: true,
        };
        let written = serde_json::to_value(&item).unwrap();
        assert_eq!(
            written,
            json!({
                "type": "handoff",
                "from_engine": {
                    "type": "external",
                    "instanceId": "claude-code",
                    "driverId": "claude-code"
                },
                "to_engine": {"type": "native"},
                "from_name": "Claude Code",
                "to_name": "Pengby",
                "summary": "Fix the parser",
                "thread_read_available": true
            })
        );
        assert!(matches!(
            serde_json::from_value::<ItemData>(written).unwrap(),
            ItemData::Handoff {
                thread_read_available: true,
                ..
            }
        ));
    }

    #[test]
    fn a_request_shows_the_engines_own_answers() {
        let value = json!({
            "permissionId": "p1",
            "operation": "bash:make",
            "threadId": ThreadId::new(),
            "createdAt": "2026-12-01T00:00:00Z"
        });
        let plain: PendingPermissionInfo = serde_json::from_value(value.clone()).unwrap();
        assert!(plain.options.is_empty());
        let written = serde_json::to_value(&plain).unwrap();
        for absent in ["engineName", "overrideReason", "options", "subagentTitle"] {
            assert!(written.get(absent).is_none(), "{absent}: {written}");
        }
        let mut offered = value;
        offered["engineName"] = json!("Codex");
        offered["overrideReason"] = json!("Codex asked although this chat is in Auto.");
        offered["options"] = json!([
            {"id": "accept", "label": "Yes, run it", "kind": "allow_once"},
            {"id": "amend", "label": "Yes, and allow make from now on", "kind": "allow_prefix"}
        ]);
        let offered: PendingPermissionInfo = serde_json::from_value(offered).unwrap();
        assert_eq!(offered.engine_name.as_deref(), Some("Codex"));
        assert_eq!(offered.options[0].kind, PermissionOptionKind::AllowOnce);
        assert_eq!(offered.options[1].kind, PermissionOptionKind::Other);
    }
}
