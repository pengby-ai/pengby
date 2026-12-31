//! `pengby runner`: Pengby Model Runner on this computer, its models and
//! what runs them.

use std::{
    fmt::Write as _,
    io::{IsTerminal as _, Write as _},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context as _, Result, bail};
use clap::Subcommand;
use haarness_protocol::{
    RUNNER_NAME, RUNNER_PROGRAM, RUNNER_PROVIDER, RunnerCatalogEntry, RunnerClusterSummary,
    RunnerDownload, RunnerDownloadState, RunnerEngine, RunnerInstalledModel, RunnerPeerHealth,
    RunnerStatus, disk_size, memory_size, runner_install_command, wait_length,
};
use haarness_server::runner::RunnerHub;

use crate::{Paths, engine_settings, open_browser};

/// How often a download under way is asked about.
const POLL: Duration = Duration::from_millis(500);
/// How many answers in a row may lack the download before it counts as lost.
const PATIENCE: u32 = 20;
const BAR: usize = 28;

#[derive(Subcommand)]
pub enum RunnerCommand {
    /// Show whether the runner is installed and running, and what it runs on.
    Status {
        /// Print the details as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Start the runner. It goes on running when this command ends.
    Start,
    /// Stop the runner once it has finished the replies it is writing.
    Stop,
    /// List the models of the Pengby Model Hub and how each would run here.
    Catalog {
        /// Print the details as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Download a model, starting the runner first if it is stopped.
    Pull {
        /// The model's id in the catalog, such as qwen3:4b.
        #[arg(value_name = "MODEL")]
        name: String,
        /// Download its files in this format: gguf or mlx.
        #[arg(long)]
        format: Option<String>,
    },
    /// List the models on this computer.
    #[command(alias = "list")]
    Ls {
        /// Print the details as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Delete a model's files.
    #[command(alias = "remove")]
    Rm {
        /// The model's id.
        #[arg(value_name = "MODEL")]
        name: String,
        /// Delete its files in this format and keep the others: gguf or mlx.
        #[arg(long)]
        format: Option<String>,
    },
    /// Take a model out of memory. Its files stay.
    Unload {
        /// The model's id.
        #[arg(value_name = "MODEL")]
        name: String,
    },
    /// Show the engine that runs the models, or choose one.
    Engine {
        /// auto, mlx, ggml or rack.
        #[arg(value_name = "ENGINE")]
        chosen: Option<RunnerEngine>,
    },
    /// Show the computers paired to run models together.
    Cluster {
        /// Print the details as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Open the runner's dashboard in the browser.
    Open {
        /// Print its address instead.
        #[arg(long)]
        print: bool,
    },
    /// Show the command that installs the runner, and run it once you agree.
    Install {
        /// Run it without asking.
        #[arg(long, short = 'y')]
        yes: bool,
    },
}

impl RunnerCommand {
    /// Whether it changes what is on this computer or runs on it, which is
    /// for a person.
    const fn is_for_a_person(&self) -> bool {
        matches!(
            self,
            Self::Start
                | Self::Stop
                | Self::Pull { .. }
                | Self::Rm { .. }
                | Self::Unload { .. }
                | Self::Engine { chosen: Some(_) }
                | Self::Install { .. }
        )
    }
}

pub async fn run(paths: &Paths, command: RunnerCommand) -> Result<()> {
    if !engine_settings::available_here() {
        bail!("Models can't run in a Pengby Cloud workspace.");
    }
    if command.is_for_a_person() && haarness_core::process_tree::this_process_for_agent() {
        bail!(
            "Only you can change {RUNNER_NAME} and its models, and this command runs for an agent. Run it yourself in a terminal."
        );
    }
    let hub = RunnerHub::from_env(&paths.data);
    // On Windows a runner started here would hold this command's output open,
    // and `pengby runner start | more` would wait until the runner ends.
    haarness_opentui::keep_standard_handles_from_children();
    match command {
        RunnerCommand::Status { json } => {
            let status = hub.status().await;
            if json {
                return print_json(&status);
            }
            println!("{}", status_text(&status));
        }
        RunnerCommand::Start => {
            let was_running = hub.running().await;
            let status = hub.start().await?;
            let state = if was_running {
                "already runs"
            } else {
                "runs now"
            };
            println!("{RUNNER_NAME} {state} at {}.", status.url);
            if status.installed_models == 0 {
                println!("Choose a model with: pengby runner catalog");
            }
        }
        RunnerCommand::Stop => {
            if hub.running().await {
                hub.stop().await?;
                println!("{RUNNER_NAME} stopped.");
            } else {
                println!("{RUNNER_NAME} isn't running.");
            }
        }
        RunnerCommand::Catalog { json } => {
            let catalog = hub.catalog().await?;
            if json {
                return print_json(&catalog);
            }
            if let Some(message) = catalog.message {
                bail!("{message}");
            }
            println!("{}", catalog_table(&catalog.models));
            println!("\nDownload one with: pengby runner pull <model>");
        }
        RunnerCommand::Pull { name, format } => pull(&hub, &name, format.as_deref()).await?,
        RunnerCommand::Ls { json } => {
            let models = hub.models().await?;
            if json {
                return print_json(&models);
            }
            if let Some(message) = models.message {
                bail!("{message}");
            }
            if models.models.is_empty() {
                println!("No models yet. Choose one with: pengby runner catalog");
            } else {
                println!("{}", models_table(&models.models));
            }
        }
        RunnerCommand::Rm { name, format } => {
            hub.remove(&name, format.as_deref()).await?;
            match format {
                Some(format) => println!("Deleted the {} files of {name}.", format.to_uppercase()),
                None => println!("Deleted {name}."),
            }
        }
        RunnerCommand::Unload { name } => {
            hub.unload(&name).await?;
            println!("{name} is no longer in memory. It loads again when a chat uses it.");
        }
        RunnerCommand::Engine { chosen } => {
            let status = match chosen {
                Some(engine) => hub.set_engine(engine).await?,
                None => hub.status().await,
            };
            if !status.running {
                bail!("{}", status.message.unwrap_or_default());
            }
            println!("{}", engines_text(&status));
        }
        RunnerCommand::Cluster { json } => {
            let cluster = hub.cluster().await?;
            if json {
                return print_json(&cluster);
            }
            println!("{}", cluster_text(&cluster));
        }
        RunnerCommand::Open { print } => {
            let url = hub.dashboard_url();
            if print {
                println!("{url}");
                return Ok(());
            }
            let status = hub.status().await;
            if !status.running {
                bail!("{}", status.message.unwrap_or_default());
            }
            open_browser(&url).with_context(|| format!("Open {url} yourself"))?;
            println!("Opened {url}");
        }
        RunnerCommand::Install { yes } => install(&hub, yes).await?,
    }
    Ok(())
}

fn print_json(value: &impl serde::Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

/// Runs the install command, which is shown first and needs a yes.
async fn install(hub: &RunnerHub, yes: bool) -> Result<()> {
    println!("{}", runner_install_command());
    if !yes {
        if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
            return Ok(());
        }
        print!("\nRun it now? [y/N] ");
        std::io::stdout().flush()?;
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
            return Ok(());
        }
    }
    let (shell, options) = install_shell(cfg!(windows));
    let status = tokio::process::Command::new(shell)
        .args(options)
        .arg(runner_install_command())
        // The person may have set another product for Pengby's own installer.
        .envs(haarness_protocol::brand::env_pairs(
            "PENGBY_PRODUCT",
            "runner",
        ))
        // PowerShell 7 names its own modules there, which the PowerShell that
        // comes with Windows cannot load. Without it, that one finds its own.
        .env_remove("PSModulePath")
        .status()
        .await
        .with_context(|| format!("{shell} did not start, so nothing was installed"))?;
    if !status.success() {
        bail!("The installer ended with {status}.");
    }
    // A shell ends well too when the installer could not be downloaded.
    if !hub.status().await.installed {
        bail!(
            "The installer ended, but {RUNNER_PROGRAM} isn't where Pengby looks for it. If it was installed, set PENGBY_RUNNER_BIN to its path."
        );
    }
    println!("\nStart it with: pengby runner start");
    Ok(())
}

/// The shell that runs the install command, given after these options.
const fn install_shell(windows: bool) -> (&'static str, &'static [&'static str]) {
    if windows {
        let options = &["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command"];
        ("powershell", options)
    } else {
        ("sh", &["-c"])
    }
}

/// Downloads `name`, in `format` if one is named, and shows how far it is
/// until it is here. The runner does the work, so it goes on if this command
/// is interrupted.
async fn pull(hub: &Arc<RunnerHub>, name: &str, format: Option<&str>) -> Result<()> {
    if !hub.running().await && hub.status().await.installed {
        eprintln!("Starting {RUNNER_NAME}…");
    }
    let mut download = hub.pull(name, format).await?;
    let live = std::io::stderr().is_terminal();
    let mut said = None;
    let mut missed = 0;
    loop {
        if live {
            eprint!("\r\x1b[2K{}", progress(&download));
        } else if said != Some(download.state) {
            // A log gets a line for each step, not for each look.
            eprintln!("{}: {}", download.model, state_words(download.state));
        }
        said = Some(download.state);
        if download.state.is_over() {
            break;
        }
        tokio::time::sleep(POLL).await;
        let list = hub.downloads().await?;
        if !list.running {
            end_line(live);
            bail!("{RUNNER_NAME} stopped before {} was here.", download.model);
        }
        let now = list.downloads.into_iter().find(|other| {
            if download.id.is_empty() {
                other.model == download.model
            } else {
                other.id == download.id
            }
        });
        if let Some(now) = now {
            download = now;
            missed = 0;
            continue;
        }
        // The runner may forget a download as soon as it is over.
        let here = hub.models().await?;
        if is_here(&download.model, format, &here.models) {
            download.state = RunnerDownloadState::Completed;
            continue;
        }
        missed += 1;
        if missed >= PATIENCE {
            end_line(live);
            bail!(
                "{RUNNER_NAME} no longer knows this download of {}.",
                download.model
            );
        }
    }
    end_line(live);
    match download.state {
        RunnerDownloadState::Completed => {
            let here = hub.models().await.unwrap_or_default();
            println!("{}", ready_text(&download.model, &here.models));
            Ok(())
        }
        RunnerDownloadState::Cancelled => bail!("The download was cancelled."),
        _ => bail!(
            "{} couldn't be downloaded: {}",
            download.model,
            download
                .error
                .as_deref()
                .unwrap_or("the runner didn't say why")
        ),
    }
}

/// Whether `model` is among the models `here`, in `format` if one is named:
/// its files in another format are not the ones that were asked for.
fn is_here(model: &str, format: Option<&str>, here: &[RunnerInstalledModel]) -> bool {
    here.iter().any(|known| {
        known.id == model
            && format.is_none_or(|format| known.format.eq_ignore_ascii_case(format.trim()))
    })
}

/// What to say of `model` once it is among the models `here`. One that only
/// makes embeddings has nothing to say in a chat.
fn ready_text(model: &str, here: &[RunnerInstalledModel]) -> String {
    let chats = !here
        .iter()
        .any(|known| known.id == model && known.capabilities.embeddings);
    if chats {
        format!("{model} is ready. Try it with: pengby run -m {RUNNER_PROVIDER}/{model} \"Hello\"")
    } else {
        format!("{model} is ready. It makes embeddings, so chats can't use it.")
    }
}

fn end_line(live: bool) {
    if live {
        eprintln!();
    }
}

const fn state_words(state: RunnerDownloadState) -> &'static str {
    match state {
        RunnerDownloadState::Queued => "waiting",
        RunnerDownloadState::Verifying => "checking",
        RunnerDownloadState::Completed => "done",
        RunnerDownloadState::Cancelled => "cancelled",
        RunnerDownloadState::Failed => "failed",
        RunnerDownloadState::Downloading | RunnerDownloadState::Unknown => "downloading",
    }
}

/// One line that says how far a download is.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)] // a bar of a few characters
fn progress(download: &RunnerDownload) -> String {
    let Some(share) = download.fraction() else {
        return format!("{}  {}…", download.model, state_words(download.state));
    };
    let full = ((share * BAR as f64) as usize).min(BAR);
    let mut line = format!(
        "{}  {}{}  {:>3.0}%  {} of {}",
        download.model,
        "█".repeat(full),
        "░".repeat(BAR - full),
        (share * 100.0).floor(),
        disk_size(download.downloaded_bytes),
        disk_size(download.total_bytes),
    );
    if download.state == RunnerDownloadState::Downloading && download.bytes_per_second >= 1.0 {
        let _ = write!(line, "  {}/s", disk_size(download.bytes_per_second as u64));
        if let Some(seconds) = download.seconds_left() {
            let _ = write!(line, "  {} left", wait_length(seconds));
        }
    } else if download.state != RunnerDownloadState::Downloading {
        let _ = write!(line, "  {}", state_words(download.state));
    }
    line
}

/// `rows` in columns as wide as their widest cell, under `heads`.
fn table<const N: usize>(heads: [&str; N], rows: &[[String; N]]) -> String {
    let mut widths = heads.map(|head| head.chars().count());
    for row in rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let line = |cells: [&str; N]| {
        cells
            .iter()
            .zip(widths)
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect::<Vec<_>>()
            .join("  ")
            .trim_end()
            .to_owned()
    };
    std::iter::once(line(heads))
        .chain(
            rows.iter()
                .map(|row| line(row.each_ref().map(String::as_str))),
        )
        .collect::<Vec<_>>()
        .join("\n")
}

fn files(format: &str, quantization: &str) -> String {
    [format.to_uppercase(), quantization.to_owned()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn catalog_table(models: &[RunnerCatalogEntry]) -> String {
    let rows: Vec<_> = models
        .iter()
        .map(|model| {
            let fit = match (model.installed, model.fit.label()) {
                (true, "") => "installed".to_owned(),
                (true, fit) => format!("{fit} · installed"),
                (false, fit) => fit.to_owned(),
            };
            [
                model.id.clone(),
                if model.size_bytes > 0 {
                    disk_size(model.size_bytes)
                } else {
                    String::new()
                },
                files(&model.format, &model.quantization),
                model.capabilities.labels().join(", "),
                fit,
            ]
        })
        .collect();
    table(["MODEL", "SIZE", "FILES", "CAN DO", "RUNS HERE"], &rows)
}

fn models_table(models: &[RunnerInstalledModel]) -> String {
    let rows: Vec<_> = models
        .iter()
        .map(|model| {
            [
                model.id.clone(),
                disk_size(model.size_bytes),
                files(&model.format, &model.quantization),
                model
                    .engine
                    .map(|engine| engine.label().to_owned())
                    .unwrap_or_default(),
                if model.loaded { "in memory" } else { "" }.to_owned(),
            ]
        })
        .collect();
    table(["MODEL", "SIZE", "FILES", "ENGINE", "STATE"], &rows)
}

fn status_text(status: &RunnerStatus) -> String {
    let state = match (status.running, status.installed) {
        (true, _) => "running",
        (false, true) => "stopped",
        (false, false) => "not installed",
    };
    let version = status
        .version
        .as_ref()
        .map(|version| format!(" {version}"))
        .unwrap_or_default();
    let mut lines = vec![format!("{RUNNER_NAME}{version}: {state}")];
    if status.running {
        lines.push(format!("  address:   {}", status.url));
        lines.push(format!("  dashboard: {}", status.dashboard_url));
        if let Some(hardware) = &status.hardware {
            let mut parts = vec![hardware.chip.clone()];
            parts.extend(
                hardware
                    .gpus
                    .iter()
                    .filter(|gpu| **gpu != hardware.chip)
                    .cloned(),
            );
            parts.push(format!("{} memory", memory_size(hardware.memory_bytes)));
            parts.retain(|part| !part.is_empty());
            lines.push(format!("  computer:  {}", parts.join(" · ")));
        }
        if let Some(engine) = status.engine {
            lines.push(format!("  engine:    {}", engine.label()));
        }
        let loaded = if status.loaded_models.is_empty() {
            String::new()
        } else {
            format!(" (in memory: {})", status.loaded_models.join(", "))
        };
        lines.push(format!("  models:    {}{loaded}", status.installed_models));
        if status.cluster_peers > 0 {
            lines.push(format!("  paired:    {}", status.cluster_peers));
        }
    }
    if let Some(message) = &status.message {
        lines.push(message.clone());
    }
    lines.join("\n")
}

fn engines_text(status: &RunnerStatus) -> String {
    let chosen = status.engine.unwrap_or_default();
    let mut lines = vec![format!("Engine: {}", chosen.label())];
    for engine in &status.engines {
        let state = if engine.available {
            "can run here"
        } else {
            "can't run here"
        };
        let detail = if engine.detail.is_empty() {
            String::new()
        } else {
            format!(": {}", engine.detail)
        };
        lines.push(format!("  {:<5} {state}{detail}", engine.engine.label()));
    }
    lines.join("\n")
}

fn cluster_text(cluster: &RunnerClusterSummary) -> String {
    if !cluster.running {
        return format!("{RUNNER_NAME} isn't running. Start it with: pengby runner start");
    }
    if !cluster.enabled {
        return "Cluster mode is off. Turn it on in the dashboard: pengby runner open".into();
    }
    if cluster.peers.is_empty() {
        return format!(
            "Cluster mode is on, and no computer is paired with {} yet. Pair one in the dashboard: pengby runner open",
            if cluster.node_name.is_empty() {
                "this one"
            } else {
                &cluster.node_name
            }
        );
    }
    let rows: Vec<_> = cluster
        .peers
        .iter()
        .map(|peer| {
            let health = match peer.health {
                RunnerPeerHealth::Online => "online",
                RunnerPeerHealth::Degraded => "slow",
                RunnerPeerHealth::Offline => "offline",
            };
            [
                peer.name.clone(),
                health.to_owned(),
                format!(
                    "{} of {} free",
                    memory_size(peer.free_memory_bytes),
                    memory_size(peer.total_memory_bytes)
                ),
                peer.loaded_models.join(", "),
            ]
        })
        .collect();
    table(["COMPUTER", "STATE", "MEMORY", "MODELS IN MEMORY"], &rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use haarness_protocol::{RunnerCapabilities, RunnerFit, RunnerHardwareSummary, RunnerPeer};

    #[test]
    fn the_catalog_lines_up_whatever_a_model_leaves_out() {
        let table = catalog_table(&[
            RunnerCatalogEntry {
                id: "qwen3:4b".into(),
                size_bytes: 2_280_000_000,
                format: "mlx".into(),
                quantization: "4bit".into(),
                capabilities: RunnerCapabilities {
                    tools: true,
                    reasoning: true,
                    ..RunnerCapabilities::default()
                },
                fit: RunnerFit::FitsFast,
                installed: true,
                ..RunnerCatalogEntry::default()
            },
            RunnerCatalogEntry {
                id: "llama3.3:70b".into(),
                fit: RunnerFit::TooLarge,
                ..RunnerCatalogEntry::default()
            },
        ]);
        assert_eq!(
            table,
            "MODEL         SIZE    FILES     CAN DO            RUNS HERE\n\
             qwen3:4b      2.3 GB  MLX 4bit  Tools, Reasoning  Fits fast · installed\n\
             llama3.3:70b                                      Too large"
        );
    }

    #[test]
    fn a_download_shows_its_share_speed_and_time() {
        let mut download = RunnerDownload {
            model: "qwen3:4b".into(),
            state: RunnerDownloadState::Downloading,
            total_bytes: 2_000_000_000,
            downloaded_bytes: 500_000_000,
            bytes_per_second: 20_000_000.0,
            ..RunnerDownload::default()
        };
        assert_eq!(
            progress(&download),
            format!(
                "qwen3:4b  {}{}   25%  500 MB of 2.0 GB  20 MB/s  1m 15s left",
                "█".repeat(7),
                "░".repeat(21)
            )
        );
        // More than its size (a file grew) is all of it.
        download.downloaded_bytes = 3_000_000_000;
        download.state = RunnerDownloadState::Verifying;
        assert!(progress(&download).contains("100%"));
        assert!(progress(&download).ends_with("checking"));
        download.total_bytes = 0;
        assert_eq!(progress(&download), "qwen3:4b  checking…");
    }

    #[test]
    fn a_download_takes_the_format_it_is_told() {
        use clap::Parser as _;
        for (options, wanted) in [
            (&[][..], None),
            (&["--format", "gguf"][..], Some("gguf")),
            (&["--format", "mlx"][..], Some("mlx")),
        ] {
            let words = ["pengby", "runner", "pull", "qwen3:4b"];
            let cli = crate::Cli::try_parse_from(words.iter().chain(options)).unwrap();
            let Some(crate::Command::Runner {
                command: RunnerCommand::Pull { name, format },
            }) = cli.command
            else {
                panic!("{options:?} is no download");
            };
            assert_eq!((name.as_str(), format.as_deref()), ("qwen3:4b", wanted));
        }
    }

    #[test]
    fn a_model_in_another_format_is_not_the_one_asked_for() {
        let here = [RunnerInstalledModel {
            id: "qwen3:4b".into(),
            format: "mlx".into(),
            ..RunnerInstalledModel::default()
        }];
        assert!(is_here("qwen3:4b", None, &here));
        assert!(is_here("qwen3:4b", Some(" MLX "), &here));
        assert!(!is_here("qwen3:4b", Some("gguf"), &here));
        assert!(!is_here("qwen3:8b", None, &here));
    }

    #[test]
    fn a_model_that_cannot_chat_is_not_suggested_for_one() {
        let here = |id: &str, embeddings| RunnerInstalledModel {
            id: id.into(),
            capabilities: RunnerCapabilities {
                embeddings,
                ..RunnerCapabilities::default()
            },
            ..RunnerInstalledModel::default()
        };
        let here = [here("qwen3:4b", false), here("embed:300m", true)];
        assert!(ready_text("qwen3:4b", &here).contains("-m pengby-runner/qwen3:4b"));
        assert!(!ready_text("embed:300m", &here).contains("pengby run"));
    }

    #[test]
    fn the_status_says_what_to_do_next() {
        let text = status_text(&RunnerStatus {
            message: Some("Install it.".into()),
            ..RunnerStatus::default()
        });
        assert_eq!(text, "Pengby Model Runner: not installed\nInstall it.");
        let text = status_text(&RunnerStatus {
            installed: true,
            running: true,
            engine: Some(RunnerEngine::Mlx),
            hardware: Some(RunnerHardwareSummary {
                chip: "Apple M5 Max".into(),
                gpus: vec!["Apple M5 Max".into()],
                memory_bytes: 128 << 30,
                ..RunnerHardwareSummary::default()
            }),
            installed_models: 2,
            loaded_models: vec!["qwen3:4b".into()],
            ..RunnerStatus::default()
        });
        assert!(
            text.contains("computer:  Apple M5 Max · 128 GB memory"),
            "{text}"
        );
        assert!(
            text.contains("models:    2 (in memory: qwen3:4b)"),
            "{text}"
        );
    }

    #[test]
    fn a_cluster_lists_its_computers() {
        assert!(cluster_text(&RunnerClusterSummary::default()).contains("isn't running"));
        let mut cluster = RunnerClusterSummary {
            running: true,
            ..RunnerClusterSummary::default()
        };
        assert!(cluster_text(&cluster).contains("off"));
        cluster.enabled = true;
        assert!(cluster_text(&cluster).contains("no computer is paired"));
        cluster.peers = vec![RunnerPeer {
            name: "laptop".into(),
            health: RunnerPeerHealth::Online,
            free_memory_bytes: 8 << 30,
            total_memory_bytes: 16 << 30,
            ..RunnerPeer::default()
        }];
        assert!(cluster_text(&cluster).contains("laptop    online  8 GB of 16 GB free"));
    }

    #[test]
    fn each_system_installs_with_its_own_shell() {
        assert_eq!(
            install_shell(true),
            (
                "powershell",
                &["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command"][..]
            )
        );
        assert_eq!(install_shell(false), ("sh", &["-c"][..]));
    }

    #[test]
    fn looking_is_for_anyone_and_changing_for_a_person() {
        assert!(!RunnerCommand::Ls { json: false }.is_for_a_person());
        assert!(!RunnerCommand::Engine { chosen: None }.is_for_a_person());
        assert!(!RunnerCommand::Open { print: false }.is_for_a_person());
        assert!(RunnerCommand::Install { yes: true }.is_for_a_person());
        assert!(
            RunnerCommand::Engine {
                chosen: Some(RunnerEngine::Mlx)
            }
            .is_for_a_person()
        );
    }
}
