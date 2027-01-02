//! `pengby engines`: the other coding agents on this computer that Pengby
//! can run chats on or hand work to.

use std::{collections::BTreeMap, sync::Arc};

use anyhow::{Context as _, Result, bail};
use clap::{Args, Subcommand};
use haarness_core::CustomAgent;
use haarness_protocol::{
    CreateEngineRequest, EngineAuthStatus, EngineInfo, EngineInstanceConfig, EngineModelOption,
    EngineProtocol, EngineRef, InstallRegistryEngineRequest, UpdateEngineRequest,
};
use haarness_server::engines::EngineHub;

use crate::{Paths, engine_settings};

#[derive(Subcommand)]
pub enum EnginesCommand {
    /// List the engines and whether each is found, on and signed in.
    List {
        /// Print the details as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Start an engine briefly to read its version, sign-in, models and limits.
    Probe {
        /// The engine's id or name, such as claude-code or codex.
        // Not `engine`: that is the `--engine` every command has.
        #[arg(value_name = "ENGINE")]
        chosen: String,
        /// Print the details as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Turn an engine on, for chats on it and for work you ask Pengby to give it.
    Enable {
        /// The engine's id or name.
        #[arg(value_name = "ENGINE")]
        chosen: String,
        /// Whether Pengby's own agent may also give it work you did not ask
        /// it to hand over. Starts as false.
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        auto_delegate: Option<bool>,
    },
    /// Turn an engine off. Its settings stay.
    Disable {
        /// The engine's id or name.
        #[arg(value_name = "ENGINE")]
        chosen: String,
    },
    /// Choose the model and effort an engine works with unless a chat, an
    /// agent or a message names others.
    Set(SetArgs),
    /// Add an engine: another account of one Pengby knows, or any program that speaks ACP.
    Add(AddArgs),
    /// Take out an engine you added.
    Remove {
        /// The engine's id or name.
        #[arg(value_name = "ENGINE")]
        chosen: String,
    },
    /// Sign in to an engine with its own command, in this terminal.
    Login {
        /// The engine's id or name.
        #[arg(value_name = "ENGINE")]
        chosen: String,
    },
    /// Show the engines of the public ACP registry.
    Registry {
        /// Download the list again.
        #[arg(long)]
        refresh: bool,
        /// Print the details as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Install an engine of the public ACP registry. It starts switched off.
    Install {
        /// Its id in the registry.
        id: String,
        /// Install it although the registry has no checksum to check it with.
        #[arg(long)]
        allow_unverified: bool,
    },
}

#[derive(Args)]
#[group(required = true, multiple = true)]
pub struct Defaults {
    /// Its default model, by id or name (gemini-4-neon, "Gemini Neon", neon).
    #[arg(long, conflicts_with = "clear_model")]
    model: Option<String>,
    /// Its default effort, one the model has (low, high).
    #[arg(
        long,
        visible_alias = "reasoning-effort",
        conflicts_with = "clear_effort"
    )]
    effort: Option<String>,
    /// Leave the model to the engine again.
    #[arg(long)]
    clear_model: bool,
    /// Leave the effort to the engine again.
    #[arg(long)]
    clear_effort: bool,
}

#[derive(Args)]
pub struct SetArgs {
    /// The engine's id or name.
    #[arg(value_name = "ENGINE")]
    chosen: String,
    #[command(flatten)]
    defaults: Defaults,
}

impl Defaults {
    fn request(self) -> UpdateEngineRequest {
        // An empty text takes a setting away.
        let change = |clear: bool, value: Option<String>| clear.then(String::new).or(value);
        UpdateEngineRequest {
            model: change(self.clear_model, self.model),
            effort: change(self.clear_effort, self.effort),
            ..UpdateEngineRequest::default()
        }
    }
}

#[derive(Args)]
pub struct AddArgs {
    /// A new id: lowercase letters, digits and dashes (claude-work).
    id: String,
    /// The engine this is another account of (claude-code).
    #[arg(long, value_name = "ENGINE", required_unless_present = "command")]
    driver: Option<String>,
    /// The program to run, for an engine Pengby does not know.
    #[arg(long, value_name = "PROGRAM", conflicts_with = "driver")]
    command: Option<String>,
    /// An argument for the program (repeatable).
    #[arg(long = "arg", value_name = "ARG", allow_hyphen_values = true)]
    args: Vec<String>,
    /// The folder that holds this account's sign-in and settings.
    #[arg(long, value_name = "FOLDER")]
    config_dir: Option<String>,
    /// A variable to start it with (repeatable).
    #[arg(long = "env", value_name = "NAME=VALUE")]
    env: Vec<String>,
    /// The name to show.
    #[arg(long)]
    name: Option<String>,
    /// The model it uses unless a chat chooses another.
    #[arg(long)]
    model: Option<String>,
    /// The effort it uses unless a chat chooses another.
    #[arg(long, visible_alias = "reasoning-effort")]
    effort: Option<String>,
    /// Turn it on right away.
    #[arg(long)]
    enable: bool,
}

impl AddArgs {
    fn request(self) -> Result<CreateEngineRequest> {
        let env = self
            .env
            .iter()
            .map(|pair| {
                pair.split_once('=')
                    .filter(|(name, _)| !name.trim().is_empty())
                    .map(|(name, value)| (name.trim().to_owned(), value.to_owned()))
                    .with_context(|| format!("--env takes NAME=VALUE, not \"{pair}\""))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        Ok(CreateEngineRequest {
            id: self.id,
            config: EngineInstanceConfig {
                enabled: Some(self.enable),
                driver: self.driver,
                protocol: self.command.is_some().then_some(EngineProtocol::Acp),
                command: self.command,
                args: (!self.args.is_empty()).then_some(self.args),
                env: (!env.is_empty()).then_some(env),
                config_dir: self.config_dir,
                name: self.name,
                model: self.model,
                effort: self.effort,
                ..EngineInstanceConfig::default()
            },
        })
    }
}

impl EnginesCommand {
    /// Whether it changes what runs on this computer, which is for a person.
    fn is_for_a_person(&self) -> bool {
        !matches!(
            self,
            Self::List { .. } | Self::Probe { .. } | Self::Registry { .. }
        )
    }
}

/// The engines as the settings files have them, which it reads and writes
/// alone; a running server sees a change by itself.
fn hub(paths: &Paths) -> Result<Arc<EngineHub>> {
    Ok(EngineHub::new(
        Arc::new(engine_settings::GlobalEngineSettings::new(
            paths.config_dir(),
        )),
        Arc::new(haarness_store::SqliteStore::in_memory()?),
        haarness_core::EventBus::new(16),
        &paths.data,
    ))
}

pub async fn run(paths: &Paths, command: EnginesCommand) -> Result<()> {
    if !engine_settings::available_here() {
        bail!("Pengby Cloud workspaces run Pengby's own agent only.");
    }
    if command.is_for_a_person() && haarness_core::process_tree::this_process_for_agent() {
        bail!(
            "Only you can change which engines Pengby runs, and this command runs for an agent. Run it yourself in a terminal."
        );
    }
    let hub = hub(paths)?;
    match command {
        EnginesCommand::List { json } => {
            let engines = hub.list_with_versions().await;
            if json {
                println!("{}", serde_json::to_string_pretty(&engines)?);
                return Ok(());
            }
            for engine in &engines {
                println!("{}", line(engine));
            }
            if engines
                .iter()
                .all(|engine| !engine.enabled || !engine.available)
                && let Some(found) = engines.iter().find(|engine| engine.available)
            {
                println!("\nTurn one on with: pengby engines enable {}", found.id);
            } else if let Some(engine) = engines.iter().find(|engine| engine.auto_enabled) {
                println!(
                    "\nInstalled and signed in, so on (auto). Turn one off with: pengby engines disable {}",
                    engine.id
                );
            }
        }
        EnginesCommand::Probe { chosen, json } => {
            let engine = hub.probe(&hub.resolve(&chosen)?, true).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&engine)?);
            } else {
                println!("{}", details(&engine));
            }
        }
        EnginesCommand::Enable {
            chosen,
            auto_delegate,
        } => {
            let change = UpdateEngineRequest {
                enabled: Some(true),
                auto_delegate,
                ..UpdateEngineRequest::default()
            };
            let engine = hub.update(&hub.resolve(&chosen)?, change).await?;
            println!("{} is on.", engine.name);
            if !engine.available
                && let Some(error) = &engine.error
            {
                println!("{error}");
            }
            if engine.auth_status == EngineAuthStatus::SignedOut {
                println!("Sign in with: pengby engines login {}", engine.id);
            }
        }
        EnginesCommand::Disable { chosen } => {
            let change = UpdateEngineRequest {
                enabled: Some(false),
                ..UpdateEngineRequest::default()
            };
            let engine = hub.update(&hub.resolve(&chosen)?, change).await?;
            println!("{} is off.", engine.name);
        }
        EnginesCommand::Set(SetArgs { chosen, defaults }) => {
            let id = hub.resolve(&chosen)?;
            let before = hub.list().into_iter().find(|engine| engine.id == id);
            let kept_effort = defaults.effort.is_none() && !defaults.clear_effort;
            let engine = hub.update(&id, defaults.request()).await?;
            println!("{}", defaults_of(&engine));
            if kept_effort
                && engine.effort.is_none()
                && let Some(effort) = before.and_then(|engine| engine.effort)
            {
                println!("This model has no {effort} effort, so that default is gone.");
            }
        }
        EnginesCommand::Add(args) => {
            let engine = hub.create(args.request()?).await?;
            println!("Added {}.", engine.name);
            if !engine.enabled {
                println!("Turn it on with: pengby engines enable {}", engine.id);
            }
        }
        EnginesCommand::Remove { chosen } => {
            // As written: a name could mean an engine that comes with Pengby.
            hub.delete(&chosen).await?;
            println!("Removed {chosen}.");
        }
        EnginesCommand::Login { chosen } => {
            let id = hub.resolve(&chosen)?;
            let mut command = hub.sign_in(&id)?;
            let status = tokio::task::spawn_blocking(move || command.status())
                .await?
                .context("the engine's sign-in did not start")?;
            if !status.success() {
                bail!("The engine's sign-in ended with {status}.");
            }
        }
        EnginesCommand::Registry { refresh, json } => {
            let registry = hub.browse(refresh).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&registry)?);
                return Ok(());
            }
            for entry in &registry.entries {
                let state = match &entry.installed_version {
                    Some(version) => format!("installed {version}"),
                    None if entry.distributions.is_empty() => "not for this computer".into(),
                    None => String::new(),
                };
                println!(
                    "{:<24} {:<12} {}{}",
                    entry.id,
                    entry.version,
                    entry.description.lines().next().unwrap_or_default(),
                    if state.is_empty() {
                        state
                    } else {
                        format!(" ({state})")
                    }
                );
            }
            if registry.stale {
                println!(
                    "\nThe registry could not be reached. This list is from {}.",
                    registry.fetched_at.format("%Y-%m-%d")
                );
            }
        }
        EnginesCommand::Install {
            id,
            allow_unverified,
        } => {
            let request = InstallRegistryEngineRequest {
                allow_unverified,
                ..InstallRegistryEngineRequest::default()
            };
            let installed = hub.install(&id, &request).await?;
            println!("Installed {} {}.", installed.id, installed.version);
            if installed.config.enabled != Some(true) {
                println!("Turn it on with: pengby engines enable {}", installed.id);
            }
        }
    }
    Ok(())
}

fn signed_in(engine: &EngineInfo) -> &'static str {
    match engine.auth_status {
        EngineAuthStatus::Authenticated => "signed in",
        EngineAuthStatus::SignedOut => "signed out",
        EngineAuthStatus::Error | EngineAuthStatus::Unknown => "",
    }
}

fn line(engine: &EngineInfo) -> String {
    let state = match (engine.available, engine.enabled, engine.auto_enabled) {
        (false, ..) => "not found",
        (true, true, true) => "on (auto)",
        (true, true, false) => "on",
        (true, false, _) => "off",
    };
    let mut facts = vec![engine.name.clone()];
    facts.extend(engine.version.clone());
    if engine.available {
        facts.push(signed_in(engine).to_owned());
    }
    if engine.enabled && engine.auto_delegate {
        facts.push("takes work unasked".into());
    }
    facts.extend(engine.model.as_ref().map(|model| format!("model {model}")));
    facts.extend(
        engine
            .effort
            .as_ref()
            .map(|effort| format!("{effort} effort")),
    );
    facts.retain(|fact| !fact.is_empty());
    format!("{:<16} {state:<10} {}", engine.id, facts.join(", "))
}

/// What an engine works with when nobody says, in one sentence.
fn defaults_of(engine: &EngineInfo) -> String {
    let name = &engine.name;
    match (&engine.model, &engine.effort) {
        (Some(model), Some(effort)) => {
            format!("{name} uses {model} at {effort} effort by default.")
        }
        (Some(model), None) => format!("{name} uses {model} by default."),
        (None, Some(effort)) => format!("{name} uses {effort} effort by default."),
        (None, None) => format!("{name} chooses its model and effort itself."),
    }
}

fn details(engine: &EngineInfo) -> String {
    let mut lines = vec![line(engine)];
    if let Some(binary) = &engine.binary {
        lines.push(format!("  program: {binary}"));
    }
    lines.push(format!("  protection: {}", engine.sandbox_description));
    if !engine.models.is_empty() {
        lines.push("  models:".into());
        let wide = |text: fn(&EngineModelOption) -> &str| {
            let widths = engine
                .models
                .iter()
                .map(|model| text(model).chars().count());
            widths.max().unwrap_or_default()
        };
        let (ids, names) = (wide(|model| &model.id), wide(|model| &model.name));
        for model in &engine.models {
            let row = format!(
                "    {:<ids$}  {:<names$}  {}",
                model.id,
                model.name,
                model.reasoning_efforts.join(", ")
            );
            lines.push(row.trim_end().to_owned());
        }
    }
    for quota in &engine.quotas {
        lines.push(format!(
            "  {}: {:.0}% used",
            quota.label, quota.used_percent
        ));
    }
    if let Some(error) = &engine.error {
        lines.push(format!("  problem: {error}"));
    }
    lines.join("\n")
}

/// What a new chat the command line opens is for.
#[derive(Debug, Clone, Copy, Default)]
pub struct NewChat<'a> {
    /// `--engine`.
    pub engine: Option<&'a str>,
    /// `--agent`.
    pub agent: Option<&'a str>,
}

impl NewChat<'_> {
    /// Whether the command line asks for a new chat at all.
    pub const fn is_asked(&self) -> bool {
        self.engine.is_some() || self.agent.is_some()
    }
}

/// A new chat on the engine `--engine` names, with the agent `--agent` does.
pub async fn new_chat(
    client: &haarness_tui::api::ApiClient,
    asked: NewChat<'_>,
) -> Result<uuid::Uuid> {
    let engine = match asked.engine {
        Some(name) => Some(chosen(client, name).await?),
        None => None,
    };
    let elsewhere = match &engine {
        Some(engine) => !engine.is_native(),
        None => agent_engine(client, asked.agent).await?.is_some(),
    };
    // An engine brings its own models.
    let (provider, model) = if elsewhere {
        (None, None)
    } else {
        crate::default_run_model_client(client).await?.unzip()
    };
    let chat = client
        .create_thread(haarness_protocol::CreateThreadRequest {
            engine: engine.map(Box::new),
            agent: asked.agent.map(str::to_owned),
            provider,
            model,
            ..haarness_protocol::CreateThreadRequest::default()
        })
        .await?;
    Ok(chat.id.0)
}

/// The other engine a new chat with `agent` (the default one when none is
/// named) runs on. The server decides whether it can.
pub async fn agent_engine(
    client: &haarness_tui::api::ApiClient,
    agent: Option<&str>,
) -> Result<Option<String>> {
    let agent = match agent {
        Some(agent) => Some(agent.to_owned()),
        None => client.info().await?.default_agent,
    };
    let Some(agent) = agent else {
        return Ok(None);
    };
    Ok(client
        .agents()
        .await?
        .iter()
        .find(|profile| profile.id == agent)
        .and_then(|profile| profile.external_engine())
        .map(str::to_owned))
}

/// Why `engine` cannot run now, and what would change that. Whether it is
/// here comes first: one that is not installed is off too, and turning it on
/// would not help.
fn out_of_reach(engine: &EngineInfo) -> Option<String> {
    if !engine.available {
        let missing = || format!("{} was not found on this computer.", engine.name);
        return Some(engine.error.clone().unwrap_or_else(missing));
    }
    (!engine.enabled).then(|| {
        format!(
            "{} is off. Turn it on with: pengby engines enable {}",
            engine.name, engine.id
        )
    })
}

/// What keeps each of `agents` from the engine its file names, for `pengby
/// doctor`: a chat with such an agent is refused, never run elsewhere.
pub fn agents_without_engine(paths: &Paths, agents: &[CustomAgent]) -> Result<Vec<String>> {
    let pinned: Vec<(&str, &str)> = agents
        .iter()
        .filter_map(|agent| Some((agent.id.as_str(), agent.external_engine()?)))
        .collect();
    if pinned.is_empty() {
        return Ok(Vec::new());
    }
    let hub = hub(paths)?;
    let engines = hub.list();
    let kept = pinned.into_iter().filter_map(|(agent, pin)| {
        let known = hub.resolve(pin).ok();
        let engine = known.and_then(|id| engines.iter().find(|engine| engine.id == id));
        let why = match engine {
            Some(engine) => out_of_reach(engine)?,
            None => format!(
                "There is no engine \"{pin}\" here. `pengby engines list` shows those there are."
            ),
        };
        Some(format!("agent \"{agent}\" cannot run: {why}"))
    });
    Ok(kept.collect())
}

/// The engine `--engine` names on the server `client` talks to, ready to run
/// a new chat.
pub async fn chosen(client: &haarness_tui::api::ApiClient, name: &str) -> Result<EngineRef> {
    let wanted = name.trim().trim_start_matches('@').to_lowercase();
    if ["pengby", "native"].contains(&wanted.as_str()) {
        return Ok(EngineRef::Native);
    }
    if !client
        .info()
        .await?
        .capabilities
        .iter()
        .any(|capability| capability == haarness_protocol::ENGINES_CAPABILITY)
    {
        bail!("This Pengby server runs its own agent only, so --engine does not work with it.");
    }
    let engines = client.engines().await?;
    let engine = engines
        .iter()
        .find(|engine| engine.id == wanted)
        .or_else(|| {
            let mut named = engines
                .iter()
                .filter(|engine| engine.aliases.contains(&wanted));
            named.next().filter(|_| named.next().is_none())
        })
        .with_context(|| {
            format!("There is no engine \"{name}\". `pengby engines list` shows them.")
        })?;
    if let Some(why) = out_of_reach(engine) {
        bail!("{why}");
    }
    Ok(EngineRef::External {
        instance_id: engine.id.clone(),
        driver_id: engine.driver_id.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::{EngineInfo, EnginesCommand, defaults_of, details, line};
    use clap::Parser;
    use haarness_protocol::UpdateEngineRequest;

    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        command: EnginesCommand,
    }

    fn change(words: &[&str]) -> Result<UpdateEngineRequest, clap::error::ErrorKind> {
        let command = Cli::try_parse_from(["engines", "set", "birch"].iter().chain(words))
            .map_err(|error| error.kind())?
            .command;
        let EnginesCommand::Set(args) = command else {
            panic!("`engines set` is another command");
        };
        assert_eq!(args.chosen, "birch");
        Ok(args.defaults.request())
    }

    #[test]
    fn set_changes_what_it_names_and_clears_what_it_is_told_to() {
        for effort in ["--effort", "--reasoning-effort"] {
            assert_eq!(
                change(&["--model", "neon", effort, "xhigh"]).unwrap(),
                UpdateEngineRequest {
                    model: Some("neon".into()),
                    effort: Some("xhigh".into()),
                    ..UpdateEngineRequest::default()
                }
            );
        }
        assert_eq!(
            change(&["--model", "carbon"]).unwrap(),
            UpdateEngineRequest {
                model: Some("carbon".into()),
                ..UpdateEngineRequest::default()
            }
        );
        // An empty text takes a setting away.
        assert_eq!(
            change(&["--clear-model", "--clear-effort"]).unwrap(),
            UpdateEngineRequest {
                model: Some(String::new()),
                effort: Some(String::new()),
                ..UpdateEngineRequest::default()
            }
        );
        assert!(change(&["--clear-effort", "--model", "carbon"]).is_ok());
        for wrong in [
            &[][..],
            &["--model", "neon", "--clear-model"],
            &["--effort", "high", "--clear-effort"],
        ] {
            assert!(change(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn an_engines_line_names_its_defaults_only_where_they_are_set() {
        let mut engine: EngineInfo = serde_json::from_value(serde_json::json!({
            "id": "birch", "driverId": "birch", "name": "Birch Agent", "description": "",
            "protocol": "acp", "builtin": true, "available": true, "enabled": true,
            "autoDelegate": false, "directEnabled": true, "delegateEnabled": true, "hostMcp": true,
            "aliases": ["birch"], "version": "1.4.2", "sandboxDescription": "",
            "continuationGroup": "birch", "authStatus": "authenticated",
            "models": [
                {"id": "birch-large", "name": "Birch Large", "reasoningEfforts": ["low", "high"]},
                {"id": "birch-s", "name": "Birch S"},
            ],
        }))
        .unwrap();
        let unset = line(&engine);
        assert!(!unset.contains("model"), "{unset}");
        assert!(!unset.contains("effort"), "{unset}");
        assert_eq!(
            defaults_of(&engine),
            "Birch Agent chooses its model and effort itself."
        );
        assert!(
            details(&engine).contains(
                "\n  models:\n    birch-large  Birch Large  low, high\n    birch-s      Birch S"
            ),
            "{}",
            details(&engine)
        );

        engine.model = Some("birch-large".into());
        engine.effort = Some("high".into());
        let set = line(&engine);
        assert!(set.ends_with("model birch-large, high effort"), "{set}");
        assert_eq!(
            defaults_of(&engine),
            "Birch Agent uses birch-large at high effort by default."
        );
    }
}
