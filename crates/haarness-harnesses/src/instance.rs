//! The engines a person has: the ones Pengby knows, further accounts of
//! them, and programs the person described.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use haarness_protocol::{
    ApprovalMode, EngineAuthStatus, EngineInstanceConfig, EngineProtocol, EngineRef, EngineSwitch,
    ThreadCapabilities,
};

use crate::{
    catalog::{self, CATALOG, CUSTOM_DRIVER_ID, CatalogEntry, Mode},
    env::{self, Account},
    error::{HarnessError, HarnessResult},
    supervisor::Launch,
};

/// One engine as it is set up.
#[derive(Debug, Clone)]
pub struct EngineInstance {
    pub id: String,
    pub name: String,
    pub protocol: EngineProtocol,
    /// What Pengby knows about it; none for a program the person described.
    pub entry: Option<&'static CatalogEntry>,
    pub config: EngineInstanceConfig,
}

impl EngineInstance {
    /// Every engine: all the known ones, set up or not, then the other
    /// entries of `settings`. One that is set up wrong comes with the reason.
    ///
    /// `settings` must come from the person's own global settings file. A
    /// project's settings choose no engines and no commands.
    pub fn all(
        settings: &BTreeMap<String, EngineInstanceConfig>,
    ) -> Vec<(String, HarnessResult<Self>)> {
        let known = CATALOG.iter().map(|entry| {
            let config = settings.get(entry.driver_id).cloned().unwrap_or_default();
            (entry.driver_id.to_owned(), config)
        });
        let others = settings
            .iter()
            .filter(|(id, _)| catalog::by_id(id).is_none())
            .map(|(id, config)| (id.clone(), config.clone()));
        known
            .chain(others)
            .map(|(id, config)| {
                let instance = Self::new(&id, config);
                (id, instance)
            })
            .collect()
    }

    pub fn new(id: &str, config: EngineInstanceConfig) -> HarnessResult<Self> {
        let invalid = |reason: String| Err(HarnessError::Settings(reason));
        let plain = |character: char| {
            character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || matches!(character, '-' | '_' | '.')
        };
        if id.is_empty()
            || id.len() > 64
            || !id.chars().all(plain)
            || !id.starts_with(|first: char| first.is_ascii_alphanumeric())
        {
            return invalid(format!(
                "\"{id}\" cannot be an engine's id. Use lowercase letters, digits, dots and hyphens."
            ));
        }
        if ["native", "pengby", CUSTOM_DRIVER_ID, "registry"].contains(&id) {
            return invalid(format!("\"{id}\" is reserved. Give the engine another id."));
        }
        let entry = match (catalog::by_id(id), config.driver.as_deref()) {
            (Some(entry), None) => Some(entry),
            (Some(entry), Some(driver)) if driver == entry.driver_id => Some(entry),
            (Some(entry), Some(driver)) => {
                return invalid(format!(
                    "\"{id}\" is {}'s own entry and cannot use the driver \"{driver}\".",
                    entry.display_name
                ));
            }
            (None, Some(driver)) => match catalog::by_id(driver) {
                Some(entry) => Some(entry),
                None => {
                    return invalid(format!(
                        "\"{id}\" names the driver \"{driver}\", which Pengby does not have."
                    ));
                }
            },
            (None, None) => None,
        };
        if entry.is_none()
            && config
                .command
                .as_deref()
                .is_none_or(|command| command.trim().is_empty())
        {
            return invalid(format!(
                "\"{id}\" needs a command to run, or a driver to be another account of."
            ));
        }
        let own_name = config
            .name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty());
        let name = match (own_name, entry) {
            (Some(name), _) => name.to_owned(),
            (None, Some(entry)) if entry.driver_id == id => entry.display_name.to_owned(),
            (None, Some(entry)) => format!("{} ({id})", entry.display_name),
            (None, None) => id.to_owned(),
        };
        Ok(Self {
            id: id.to_owned(),
            name,
            protocol: entry.map_or(config.protocol.unwrap_or(EngineProtocol::Acp), |entry| {
                entry.protocol
            }),
            entry,
            config,
        })
    }

    pub fn driver_id(&self) -> &'static str {
        self.entry.map_or(CUSTOM_DRIVER_ID, |entry| entry.driver_id)
    }

    /// What a person can call it: its id and, for an engine used as it comes,
    /// the names it is known by. Another account answers to its own id alone,
    /// so "claude" never reaches it by accident.
    pub fn names(&self) -> Vec<String> {
        let known = self
            .entry
            .filter(|entry| entry.driver_id == self.id)
            .map_or(&[][..], |entry| entry.aliases);
        let mut names = vec![self.id.clone()];
        for name in known
            .iter()
            .map(|name| (*name).to_owned())
            .chain([self.name.to_lowercase()])
        {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }

    /// Whether the settings alone make it exist: a person's own engine, or a
    /// further account. One Pengby knows can only be switched off.
    pub fn removable(&self) -> bool {
        self.entry.is_none_or(|entry| entry.driver_id != self.id)
    }

    /// Whether it is on, given what was found of it. What the person set
    /// always holds. Where they set nothing, an engine that comes with Pengby
    /// is on while its program is here and signed in; a further account, a
    /// program of their own and one from the registry wait to be turned on.
    ///
    /// The one rule for this: ask [`crate::detect::Detector::switch`], which
    /// knows what was found, rather than the settings.
    pub(crate) fn switch(&self, available: bool, auth: EngineAuthStatus) -> EngineSwitch {
        let comes_with_pengby = self.entry.is_some() && !self.removable();
        self.config
            .switch(comes_with_pengby && available && auth == EngineAuthStatus::Authenticated)
    }

    pub fn engine_ref(&self) -> EngineRef {
        EngineRef::External {
            instance_id: self.id.clone(),
            driver_id: self.driver_id().to_owned(),
        }
    }

    /// What can continue whose sessions: engines of one driver on one
    /// account. A key names an account too, but never appears here.
    pub fn continuation_group(&self) -> String {
        match (self.entry, self.config.config_dir.as_deref()) {
            (None, _) => format!("{CUSTOM_DRIVER_ID}:{}", self.id),
            (Some(entry), Some(folder)) => {
                let folder = env::expand_home(folder, haarness_protocol::home_dir().as_deref());
                format!("{}:{}", entry.driver_id, folder.display())
            }
            (Some(entry), None) => entry.driver_id.to_owned(),
        }
    }

    pub fn capabilities(&self) -> ThreadCapabilities {
        let mut can = self.entry.map_or_else(
            || catalog::capabilities_of(self.protocol),
            |entry| (entry.capabilities)(),
        );
        can.host_mcp_bridge &= self.config.offers_host_tools();
        can
    }

    /// Whether a session that asks to plan only reads and plans: the engine
    /// has such a mode, and the person's settings choose no other for it.
    #[must_use]
    pub fn plans(&self) -> bool {
        let plan = self
            .entry
            .and_then(|entry| entry.plan_mode.filter(|id| entry.mode(id).is_some()));
        plan.is_some_and(|plan| self.config.mode.as_deref().is_none_or(|mode| mode == plan))
    }

    /// See [`CatalogEntry::tool_call_limit`].
    #[must_use]
    pub fn tool_call_limit(&self) -> Option<std::time::Duration> {
        self.entry.and_then(|entry| entry.tool_call_limit)
    }

    /// The engine's mode for a session: the one asked for, the plan mode, or
    /// the one that holds to `approval`.
    pub(crate) fn mode(
        &self,
        asked: Option<&str>,
        plan: bool,
        approval: ApprovalMode,
    ) -> HarnessResult<Option<ChosenMode>> {
        let Some(entry) = self.entry.filter(|entry| !entry.default_modes.is_empty()) else {
            return Ok(asked.map(|id| ChosenMode {
                id: id.to_owned(),
                known: None,
            }));
        };
        let known = if let Some(id) = asked {
            // An engine may have modes from a newer version than Pengby knows.
            return Ok(Some(ChosenMode {
                id: id.to_owned(),
                known: entry.mode(id),
            }));
        } else if plan {
            entry.plan_mode.and_then(|id| entry.mode(id))
        } else {
            entry.mode_for(approval)
        };
        known
            .map(|mode| {
                Some(ChosenMode {
                    id: mode.id.to_owned(),
                    known: Some(mode),
                })
            })
            .ok_or_else(|| HarnessError::Unsupported {
                engine: self.name.clone(),
                what: "it has no mode for this",
            })
    }

    /// How to start `program` in `cwd`, with `args` before the person's own.
    pub fn launch(
        &self,
        program: PathBuf,
        cwd: &Path,
        args: impl IntoIterator<Item = String>,
    ) -> HarnessResult<Launch> {
        self.launch_from(std::env::vars_os(), program, cwd, args)
    }

    /// The engine's own sign-in on this entry's account, for the person's
    /// terminal.
    pub fn sign_in(&self) -> HarnessResult<std::process::Command> {
        let words = self
            .entry
            .map(|entry| entry.auth_command)
            .filter(|command| !command.is_empty())
            .ok_or_else(|| HarnessError::Unsupported {
                engine: self.name.clone(),
                what: "Pengby does not know how to sign in to it",
            })?;
        let program = crate::detect::require_program(self)?;
        let none = BTreeMap::new();
        let (plan, account_args) = env::plan(
            std::env::vars_os(),
            Account {
                entry: self.entry,
                config_dir: self.config.config_dir.as_deref(),
                env: self.config.env.as_ref().unwrap_or(&none),
            },
            &program,
            haarness_protocol::home_dir().as_deref(),
        )?;
        let mut command = std::process::Command::new(program);
        command
            .args(account_args)
            .args(words.split_whitespace().skip(1))
            .envs(&plan.set);
        for name in &plan.remove {
            command.env_remove(name);
        }
        Ok(command)
    }

    fn launch_from(
        &self,
        ambient: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
        program: PathBuf,
        cwd: &Path,
        args: impl IntoIterator<Item = String>,
    ) -> HarnessResult<Launch> {
        let none = BTreeMap::new();
        let (plan, account_args) = env::plan(
            ambient,
            Account {
                entry: self.entry,
                config_dir: self.config.config_dir.as_deref(),
                env: self.config.env.as_ref().unwrap_or(&none),
            },
            &program,
            haarness_protocol::home_dir().as_deref(),
        )?;
        let default_args = self.entry.map_or(&[][..], |entry| entry.default_args);
        Ok(Launch {
            engine: self.name.clone(),
            program,
            args: default_args
                .iter()
                .map(|arg| (*arg).to_owned())
                .chain(account_args)
                .chain(args)
                .chain(self.config.args.iter().flatten().cloned())
                .collect(),
            cwd: cwd.to_path_buf(),
            env: plan,
        })
    }
}

/// The mode a session runs in.
#[derive(Debug, Clone)]
pub(crate) struct ChosenMode {
    pub id: String,
    pub known: Option<&'static Mode>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(json: &str) -> EngineInstanceConfig {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn settings_make_accounts_and_custom_engines() {
        let settings = BTreeMap::from([
            ("codex".to_owned(), config(r#"{"enabled": true}"#)),
            (
                "claude-work".to_owned(),
                config(r#"{"driver": "claude-code", "configDir": "/srv/claude-work"}"#),
            ),
            (
                "mine".to_owned(),
                config(r#"{"command": "mine", "args": ["serve"]}"#),
            ),
            ("broken".to_owned(), config("{}")),
        ]);
        let all: BTreeMap<_, _> = EngineInstance::all(&settings).into_iter().collect();
        assert_eq!(all.len(), CATALOG.len() + 3);
        // Found signed in, each is on or not by who set it up and how.
        let found = |id: &str| {
            let engine = all[id].as_ref().unwrap();
            engine.switch(true, EngineAuthStatus::Authenticated)
        };
        let (on, by_itself) = (true, true);
        for (id, enabled, auto_enabled) in [
            ("codex", on, !by_itself),
            ("claude-code", on, by_itself),
            ("claude-work", !on, !by_itself),
            ("mine", !on, !by_itself),
        ] {
            let switch = EngineSwitch {
                enabled,
                auto_enabled,
            };
            assert_eq!(found(id), switch, "{id}");
        }

        let work = all["claude-work"].as_ref().unwrap();
        assert_eq!(work.driver_id(), "claude-code");
        assert_eq!(work.name, "Claude Code (claude-work)");
        assert_eq!(work.continuation_group(), "claude-code:/srv/claude-work");
        assert_eq!(
            all["claude-code"].as_ref().unwrap().continuation_group(),
            "claude-code"
        );

        let mine = all["mine"].as_ref().unwrap();
        assert_eq!(
            (mine.driver_id(), mine.protocol),
            ("custom", EngineProtocol::Acp)
        );
        assert_eq!(
            mine.capabilities().policy_enforcement,
            haarness_protocol::PolicyEnforcement::ClientBoundary
        );
        assert!(
            all["broken"]
                .as_ref()
                .unwrap_err()
                .to_string()
                .contains("command")
        );
    }

    #[test]
    fn ids_and_drivers_that_cannot_work_are_refused() {
        for (id, json) in [
            ("", "{}"),
            ("../x", r#"{"command": "x"}"#),
            ("My Agent", r#"{"command": "x"}"#),
            ("native", r#"{"command": "x"}"#),
            ("codex", r#"{"driver": "claude-code"}"#),
            ("x", r#"{"driver": "nothing"}"#),
            ("x", r#"{"command": "  "}"#),
        ] {
            assert!(
                EngineInstance::new(id, config(json)).is_err(),
                "{id} {json}"
            );
        }
    }

    #[test]
    fn a_persons_arguments_follow_the_engines_own() {
        let codex = EngineInstance::new("codex", config(r#"{"args": ["-c", "x=1"]}"#)).unwrap();
        let launch = codex
            .launch_from(
                [],
                "/bin/codex".into(),
                Path::new("/"),
                ["--mine".to_owned()],
            )
            .unwrap();
        assert_eq!(
            launch.args,
            ["app-server", "--stdio", "--mine", "-c", "x=1"]
        );
        let custom =
            EngineInstance::new("mine", config(r#"{"command": "mine", "args": ["serve"]}"#))
                .unwrap();
        let launch = custom
            .launch_from([], "/bin/mine".into(), Path::new("/"), [])
            .unwrap();
        assert_eq!(launch.args, ["serve"]);
    }

    #[test]
    fn a_session_runs_in_the_mode_that_holds_to_its_approvals() {
        let codex = EngineInstance::new("codex", config("{}")).unwrap();
        let mode = |asked, plan, approval| codex.mode(asked, plan, approval).unwrap().unwrap().id;
        assert_eq!(mode(None, false, ApprovalMode::Review), "approval-required");
        assert_eq!(mode(None, false, ApprovalMode::Yolo), "full-access");
        assert_eq!(mode(None, true, ApprovalMode::Yolo), "plan");
        assert_eq!(
            mode(Some("auto-accept-edits"), false, ApprovalMode::Yolo),
            "auto-accept-edits"
        );
        // An engine without known modes is left in its own.
        let kiro = EngineInstance::new("kiro", config("{}")).unwrap();
        assert!(
            kiro.mode(None, false, ApprovalMode::Auto)
                .unwrap()
                .is_none()
        );
    }
}
