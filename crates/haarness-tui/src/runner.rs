//! `/local-models`: Pengby Model Runner and its models, as the server at the
//! other end has them (`/v1/runner/*`). One list holds what is on its way,
//! what is on the computer and what the Pengby Model Hub offers; Enter does
//! the likely thing with a row and → shows the rest.
//!
//! Every request runs on a task of its own, so the dialog keeps painting
//! while the runner starts or the hub is slow. While the dialog is open the
//! server is asked again: each second as a download runs, seldom otherwise.

use std::time::{Duration, Instant};

use anyhow::Result;
use haarness_protocol::{
    RUNNER_CAPABILITY, RUNNER_NAME, RUNNER_PROVIDER, RunnerCatalogEntry, RunnerCatalogResponse,
    RunnerClusterSummary, RunnerDownload, RunnerDownloadState, RunnerEngine, RunnerFit,
    RunnerInstalledModel, RunnerStatus, disk_size, memory_size, wait_length,
};
use tokio::sync::oneshot;

use crate::api::ApiClient;
use crate::escapes::spelled_out;
use crate::locale::Language;
use crate::state::{App, OptionEntry, OptionsKind, Overlay, ToastVariant};

/// How often the open dialog asks about a download under way.
const BUSY_REFRESH: Duration = Duration::from_secs(1);
/// How often it asks about everything.
const REFRESH: Duration = Duration::from_secs(5);
/// How long a chosen model may take to join the server's models: a runner
/// that has just started is found within a few seconds.
const JOINING: Duration = Duration::from_secs(10);
/// The characters of a download's bar.
const BAR: usize = 10;

/// What a person has the runner do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Change {
    Start,
    Stop,
    Engine(RunnerEngine),
    Download(String),
    Cancel(String),
    Unload(String),
    /// A model's id and the format of the files to delete.
    Remove(String, String),
}

/// What the server said it did.
enum Changed {
    Status(Box<RunnerStatus>),
    Download(RunnerDownload),
    Done,
}

/// Everything but the hub's models, which may take longer.
#[derive(Default)]
struct Snapshot {
    status: RunnerStatus,
    installed: Vec<RunnerInstalledModel>,
    downloads: Vec<RunnerDownload>,
    cluster: RunnerClusterSummary,
}

enum Read {
    Everything(Box<Snapshot>),
    Downloads(Vec<RunnerDownload>),
}

type Answer<T> = oneshot::Receiver<Result<T, String>>;

/// Runs `work` on a task of its own.
fn ask<T: Send + 'static>(work: impl Future<Output = Result<T>> + Send + 'static) -> Answer<T> {
    let (sender, receiver) = oneshot::channel();
    tokio::spawn(async move {
        let _ = sender.send(work.await.map_err(|error| error.to_string()));
    });
    receiver
}

/// The answer in `slot` once it is there. A task that went away without one
/// leaves the slot free for the next.
fn settle<T>(slot: &mut Option<Answer<T>>) -> Option<Result<T, String>> {
    match slot.as_mut()?.try_recv() {
        Ok(answer) => {
            *slot = None;
            Some(answer)
        }
        Err(oneshot::error::TryRecvError::Empty) => None,
        Err(oneshot::error::TryRecvError::Closed) => {
            *slot = None;
            None
        }
    }
}

#[derive(Default)]
pub(crate) struct LocalModels {
    /// The server this is about; another one's runner is another.
    server: String,
    pub(crate) status: Option<RunnerStatus>,
    pub(crate) installed: Vec<RunnerInstalledModel>,
    pub(crate) hub: Option<Vec<RunnerCatalogEntry>>,
    pub(crate) downloads: Vec<RunnerDownload>,
    pub(crate) cluster: RunnerClusterSummary,
    /// What went wrong last, until something works.
    pub(crate) error: Option<String>,
    /// The row whose own page is open.
    page: Option<String>,
    reading: Option<Answer<Read>>,
    reading_hub: Option<Answer<RunnerCatalogResponse>>,
    changing: Option<(Change, Answer<Changed>)>,
    /// What `/local-models` was asked for, until there is a list to search.
    search: String,
    /// The model chosen for the chat before the server offers it, and since
    /// when.
    joining: Option<(String, Instant)>,
    /// When the server was last asked anything, and when for everything.
    read_at: Option<Instant>,
    all_at: Option<Instant>,
}

impl LocalModels {
    pub(crate) fn running(&self) -> bool {
        self.status.as_ref().is_some_and(|status| status.running)
    }

    /// The downloads that are not over.
    fn under_way(&self) -> impl Iterator<Item = &RunnerDownload> {
        self.downloads
            .iter()
            .filter(|download| !download.state.is_over())
    }

    fn is_here(&self, model: &str) -> bool {
        self.installed.iter().any(|known| known.id == model)
    }

    /// What a row calls `model`: its id, and its format where the model is
    /// here in more than one. An id has no space in it.
    fn copy_name(&self, model: &RunnerInstalledModel) -> String {
        let copies = self.installed.iter().filter(|known| known.id == model.id);
        if copies.count() > 1 {
            format!("{} {}", model.id, model.format)
        } else {
            model.id.clone()
        }
    }

    /// The model a row calls `name`. The id alone is the copy in memory,
    /// else the first, which is the one a chat gets.
    fn copy(&self, name: &str) -> Option<&RunnerInstalledModel> {
        let (id, format) = name
            .split_once(' ')
            .map_or((name, None), |(id, format)| (id, Some(format)));
        let copies = || {
            self.installed.iter().filter(move |known| {
                known.id == id && format.is_none_or(|format| known.format == format)
            })
        };
        copies()
            .find(|known| known.loaded)
            .or_else(|| copies().next())
    }

    /// Nothing is in flight.
    #[cfg(test)]
    pub(crate) fn idle(&self) -> bool {
        self.reading.is_none() && self.reading_hub.is_none() && self.changing.is_none()
    }

    /// The next answers are asked for at once (tests).
    #[cfg(test)]
    pub(crate) fn hurry(&mut self) {
        self.read_at = None;
        self.all_at = None;
    }
}

/// A row's value: what it is, and which one.
fn value(kind: &str, name: &str) -> String {
    format!("{kind}:{name}")
}

/// The id of the model a row calls `name`, without the format.
fn model_of(name: &str) -> &str {
    name.split_once(' ').map_or(name, |(id, _)| id)
}

fn row(
    label: impl Into<String>,
    description: impl Into<String>,
    value: impl Into<String>,
) -> OptionEntry {
    OptionEntry {
        label: label.into(),
        description: description.into(),
        value: value.into(),
    }
}

/// What there is of `parts`, apart as every row keeps them.
fn joined(parts: impl IntoIterator<Item = String>) -> String {
    parts
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

fn files(format: &str, quantization: &str) -> String {
    format!("{} {}", format.to_uppercase(), spelled_out(quantization))
        .trim()
        .to_owned()
}

/// How far a download is, on one line.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)] // a bar of ten characters
pub(crate) fn progress(download: &RunnerDownload, language: Language) -> String {
    let state = match download.state {
        RunnerDownloadState::Queued => language.text("Waiting"),
        RunnerDownloadState::Verifying => language.text("Checking"),
        _ => "",
    }
    .to_owned();
    let Some(share) = download.fraction() else {
        return state;
    };
    let full = ((share * BAR as f64) as usize).min(BAR);
    let moving = download.state == RunnerDownloadState::Downloading;
    joined([
        format!(
            "{}{} {:.0}%",
            "█".repeat(full),
            "░".repeat(BAR - full),
            (share * 100.0).floor()
        ),
        state,
        language.format(
            "{size} of {total}",
            &[
                ("size", &disk_size(download.downloaded_bytes)),
                ("total", &disk_size(download.total_bytes)),
            ],
        ),
        if moving && download.bytes_per_second >= 1.0 {
            format!("{}/s", disk_size(download.bytes_per_second as u64))
        } else {
            String::new()
        },
        download
            .seconds_left()
            .filter(|_| moving)
            .map(|seconds| language.format("{time} left", &[("time", &wait_length(seconds))]))
            .unwrap_or_default(),
    ])
}

/// What a model can do and how it would run here.
fn hub_words(model: &RunnerCatalogEntry, language: Language) -> String {
    joined([
        language.text(model.fit.label()).to_owned(),
        if model.size_bytes > 0 {
            disk_size(model.size_bytes)
        } else {
            String::new()
        },
        files(&model.format, &model.quantization),
        model
            .capabilities
            .labels()
            .into_iter()
            .map(|name| language.text(name))
            .collect::<Vec<_>>()
            .join(", "),
    ])
}

impl App {
    fn serves_local_models(&self) -> bool {
        self.server_info.as_ref().is_some_and(|info| {
            info.capabilities
                .iter()
                .any(|capability| capability == RUNNER_CAPABILITY)
        })
    }

    /// Whether the commands offer `/local-models`: a server that has not
    /// said what it can do yet may still have it.
    pub(crate) fn offers_local_models(&self) -> bool {
        self.server_info.is_none() || self.serves_local_models()
    }

    /// `/local-models [search]`.
    pub(crate) fn local_models_command(&mut self, search: &str, client: &ApiClient) {
        if !self.serves_local_models() {
            self.language
                .text("This server can't run local models")
                .clone_into(&mut self.notice);
            return;
        }
        let server = client.server_url();
        if self.local_models.server != server {
            self.local_models = LocalModels {
                server,
                ..LocalModels::default()
            };
        }
        self.local_models.error = None;
        self.read_local_models(client);
        self.show_local_models(None);
        search.trim().clone_into(&mut self.overlay_filter);
        self.local_models.search.clone_from(&self.overlay_filter);
    }

    fn read_local_models(&mut self, client: &ApiClient) {
        let state = &mut self.local_models;
        state.read_at = Some(Instant::now());
        state.all_at = state.read_at;
        if state.reading.is_none() {
            let client = client.clone();
            state.reading = Some(ask(async move {
                let status = client.runner_status().await?;
                if !status.running {
                    return Ok(Read::Everything(Box::new(Snapshot {
                        status,
                        ..Snapshot::default()
                    })));
                }
                let (installed, downloads, cluster) = tokio::join!(
                    client.runner_models(),
                    client.runner_downloads(),
                    client.runner_cluster(),
                );
                Ok(Read::Everything(Box::new(Snapshot {
                    status,
                    installed: installed?.models,
                    downloads: downloads?.downloads,
                    // The rest is worth showing without the cluster.
                    cluster: cluster.unwrap_or_default(),
                })))
            }));
        }
        // A runner that is stopped has no list to give.
        if state.hub.is_none() && state.status.as_ref().is_none_or(|status| status.running) {
            self.read_local_models_hub(client);
        }
    }

    fn shows_local_models(&self) -> bool {
        matches!(
            self.overlay,
            Overlay::Options {
                kind: OptionsKind::LocalModels | OptionsKind::LocalModelActions,
                ..
            }
        )
    }

    /// Takes the answers that came, and asks again when it is time. Called
    /// on every tick, since what a person had the runner do ends whether or
    /// not they still look.
    pub(crate) fn poll_local_models(&mut self, client: &ApiClient) {
        let open = self.shows_local_models();
        let mut news = false;
        if let Some(read) = settle(&mut self.local_models.reading) {
            news = true;
            match read {
                Ok(read) => self.local_models_arrived(read, client),
                Err(error) => self.local_models.error = Some(error),
            }
        }
        if let Some(hub) = settle(&mut self.local_models.reading_hub) {
            news = true;
            match hub {
                // Without the runner there is no list yet: ask once it runs.
                Ok(hub) => self.local_models.hub = hub.running.then_some(hub.models),
                Err(error) => {
                    // Kept empty until the dialog opens again, so a hub out
                    // of reach is not asked every few seconds.
                    self.local_models.hub = Some(Vec::new());
                    self.local_models.error = Some(error);
                }
            }
        }
        if let Some((change, mut answer)) = self.local_models.changing.take() {
            match answer.try_recv() {
                Err(oneshot::error::TryRecvError::Empty) => {
                    self.local_models.changing = Some((change, answer));
                }
                Err(oneshot::error::TryRecvError::Closed) => news = true,
                Ok(done) => {
                    news = true;
                    self.local_models_changed(&change, done, open);
                    self.read_local_models(client);
                }
            }
        }
        if !open {
            return;
        }
        let state = &mut self.local_models;
        let due = |at: Option<Instant>, every| at.is_none_or(|at| at.elapsed() >= every);
        if state.reading.is_none() {
            if due(state.all_at, REFRESH) {
                self.read_local_models(client);
            } else if state.under_way().next().is_some() && due(state.read_at, BUSY_REFRESH) {
                state.read_at = Some(Instant::now());
                let client = client.clone();
                state.reading = Some(ask(async move {
                    Ok(Read::Downloads(client.runner_downloads().await?.downloads))
                }));
            }
        }
        if news {
            self.lay_out_local_models();
        }
    }

    fn local_models_arrived(&mut self, read: Read, client: &ApiClient) {
        let before: Vec<String> = self
            .local_models
            .under_way()
            .map(|download| download.model.clone())
            .collect();
        let state = &mut self.local_models;
        let all = matches!(read, Read::Everything(_));
        match read {
            Read::Everything(snapshot) => {
                let started = snapshot.status.running && !state.running();
                state.status = Some(snapshot.status);
                state.installed = snapshot.installed;
                state.downloads = snapshot.downloads;
                state.cluster = snapshot.cluster;
                if started {
                    state.hub = None;
                }
            }
            Read::Downloads(downloads) => state.downloads = downloads,
        }
        let ended: Vec<String> = before
            .into_iter()
            .filter(|model| !state.under_way().any(|download| download.model == *model))
            .collect();
        for model in &ended {
            let last = state
                .downloads
                .iter()
                .rev()
                .find(|download| download.model == *model);
            match last.map(|download| (download.state, download.error.clone())) {
                Some((RunnerDownloadState::Failed, why)) => {
                    state.error = Some(why.unwrap_or_else(|| {
                        self.language
                            .format("{model} couldn't be downloaded", &[("model", model)])
                    }));
                }
                Some((RunnerDownloadState::Cancelled, _)) => {}
                // One the runner no longer lists is here, or was cancelled.
                None if !all || !state.is_here(model) => {}
                _ => {
                    let message = self
                        .language
                        .format("{model} is ready", &[("model", &spelled_out(model))]);
                    self.show_toast(None, message, ToastVariant::Success, Duration::from_secs(5));
                    break;
                }
            }
        }
        if !ended.is_empty() && !all {
            self.read_local_models(client);
        } else if all && self.local_models.running() && self.local_models.hub.is_none() {
            self.read_local_models_hub(client);
        }
    }

    fn read_local_models_hub(&mut self, client: &ApiClient) {
        if self.local_models.reading_hub.is_none() {
            let client = client.clone();
            self.local_models.reading_hub = Some(ask(async move { client.runner_catalog().await }));
        }
    }

    fn local_models_changed(&mut self, change: &Change, done: Result<Changed, String>, open: bool) {
        let state = &mut self.local_models;
        match done {
            Ok(changed) => {
                state.error = None;
                // An answer already on its way is from before the change.
                state.reading = None;
                match changed {
                    Changed::Status(status) => state.status = Some(*status),
                    Changed::Download(download) => {
                        state.downloads.retain(|known| known.id != download.id);
                        state.downloads.push(download);
                    }
                    Changed::Done => match change {
                        Change::Cancel(id) => state.downloads.retain(|known| known.id != *id),
                        Change::Remove(model, format) => state
                            .installed
                            .retain(|known| known.id != *model || known.format != *format),
                        Change::Unload(model) => {
                            for known in &mut state.installed {
                                known.loaded &= known.id != *model;
                            }
                        }
                        _ => {}
                    },
                }
            }
            Err(error) => {
                if !open {
                    self.notice.clone_from(&error);
                }
                state.error = Some(error);
            }
        }
    }

    fn change_local_models(&mut self, change: Change, client: &ApiClient) {
        if self.local_models.changing.is_some() {
            // The dialog says what it waits for.
            return;
        }
        let (client, asked) = (client.clone(), change.clone());
        let answer = ask(async move {
            Ok(match asked {
                Change::Start => Changed::Status(Box::new(client.start_runner().await?)),
                Change::Stop => Changed::Status(Box::new(client.stop_runner().await?)),
                Change::Engine(engine) => {
                    Changed::Status(Box::new(client.set_runner_engine(engine).await?))
                }
                Change::Download(model) => {
                    Changed::Download(client.pull_runner_model(&model).await?)
                }
                Change::Cancel(id) => {
                    client.cancel_runner_download(&id).await?;
                    Changed::Done
                }
                Change::Unload(model) => {
                    client.unload_runner_model(&model).await?;
                    Changed::Done
                }
                Change::Remove(model, format) => {
                    client.remove_runner_model(&model, &format).await?;
                    Changed::Done
                }
            })
        });
        self.local_models.error = None;
        self.local_models.changing = Some((change, answer));
    }

    /// The list, open on the row `value` or else on the chat's own model.
    fn show_local_models(&mut self, value: Option<&str>) {
        self.local_models.page = None;
        let entries = self.local_model_rows();
        self.open_overlay(Overlay::Options {
            title: "Local models".into(),
            kind: OptionsKind::LocalModels,
            entries,
        });
        let wanted = value.map_or_else(|| self.chat_local_model(), |value| Some(value.to_owned()));
        self.select_local_model(wanted.as_deref());
    }

    /// The row of the model the open chat runs on.
    fn chat_local_model(&self) -> Option<String> {
        (crate::engines::engine_of(&self.thread).is_none()
            && self.thread.provider == RUNNER_PROVIDER)
            .then(|| {
                let state = &self.local_models;
                let name = state
                    .copy(&self.thread.model)
                    .map_or_else(|| self.thread.model.clone(), |model| state.copy_name(model));
                value("model", &name)
            })
    }

    pub(crate) fn is_chat_local_model(&self, value: &str) -> bool {
        self.chat_local_model().as_deref() == Some(value)
    }

    fn select_local_model(&mut self, value: Option<&str>) {
        let Overlay::Options { entries, .. } = &self.overlay else {
            return;
        };
        let rows = self.filtered_options(entries);
        self.selection = value
            .and_then(|value| rows.iter().position(|row| row.value == value))
            .unwrap_or_else(|| self.selection.min(rows.len().saturating_sub(1)));
    }

    /// Draws the open list anew, with what is typed and chosen left alone.
    fn lay_out_local_models(&mut self) {
        let Overlay::Options {
            kind: OptionsKind::LocalModels,
            entries,
            ..
        } = &self.overlay
        else {
            return;
        };
        let shown = self.filtered_options(entries);
        let chosen = shown
            .get(self.selection)
            .map(|row| row.value.clone())
            .or_else(|| self.chat_local_model());
        let startable = |rows: &[OptionEntry]| rows.iter().any(|row| row.value == "start");
        let could_start = startable(entries);
        let rows = self.local_model_rows();
        // Once it is installed, starting it is what comes next, whichever
        // row led there.
        let chosen = if startable(&rows) && !could_start {
            Some("start".to_owned())
        } else {
            chosen
        };
        if let Overlay::Options { entries, .. } = &mut self.overlay {
            *entries = rows;
        }
        // A model that began or ended its download is the same row.
        let moved = chosen.as_deref().and_then(|chosen| {
            let (_, name) = chosen.split_once(':')?;
            let Overlay::Options { entries, .. } = &self.overlay else {
                return None;
            };
            let same = |value: &str| {
                value
                    .split_once(':')
                    .is_some_and(|(_, other)| other == name)
            };
            (!entries.iter().any(|row| row.value == chosen))
                .then(|| entries.iter().find(|row| same(&row.value)))
                .flatten()
                .map(|row| row.value.clone())
        });
        self.select_local_model(moved.or(chosen).as_deref());
    }

    /// The lines above the list: the runner, the computer and its cluster.
    pub(crate) fn local_models_preface(&self) -> Vec<String> {
        let language = self.language;
        let state = &self.local_models;
        if let Some(page) = &state.page {
            return self.local_model_page_lines(page);
        }
        let Some(status) = &state.status else {
            return vec![match &state.error {
                Some(error) => spelled_out(error),
                None => language.text("Checking…").to_owned(),
            }];
        };
        let (marker, word) = match (status.running, status.installed) {
            (true, _) => ("●", "Running"),
            (false, true) => ("○", "Stopped"),
            (false, false) => ("○", "Not installed"),
        };
        let line = |label: &str, words: String| format!("{label}  {words}");
        let mut lines = vec![format!(
            "{marker}  {}",
            line(
                RUNNER_NAME,
                joined([
                    language.text(word).to_owned(),
                    status
                        .version
                        .as_deref()
                        .map(|version| format!("v{}", spelled_out(version)))
                        .unwrap_or_default(),
                    status
                        .engine
                        .filter(|_| status.running)
                        .map(|engine| engine.label().to_owned())
                        .unwrap_or_default(),
                ])
            )
        )];
        if let Some(hardware) = &status.hardware {
            let gpus = hardware.gpus.iter().filter(|gpu| **gpu != hardware.chip);
            lines.push(line(
                language.text("Computer"),
                joined(
                    std::iter::once(spelled_out(&hardware.chip))
                        .chain(gpus.map(|gpu| spelled_out(gpu)))
                        .chain([language.format(
                            "{size} memory",
                            &[("size", &memory_size(hardware.memory_bytes))],
                        )]),
                ),
            ));
        }
        if state.cluster.enabled {
            let names: Vec<_> = state
                .cluster
                .peers
                .iter()
                .map(|peer| spelled_out(&peer.name))
                .collect();
            let paired = language.count(
                names.len() as u64,
                "1 paired computer",
                "{count} paired computers",
            );
            lines.push(line(
                language.text("Cluster"),
                joined([paired, names.join(", ")]),
            ));
        }
        let busy = state.changing.as_ref().map(|(change, _)| match change {
            Change::Start => language.text("Starting…").to_owned(),
            Change::Stop => language.text("Stopping…").to_owned(),
            Change::Download(model) if !status.running => language.format(
                "Starting the runner to download {model}…",
                &[("model", &spelled_out(model))],
            ),
            _ => language.text("Working…").to_owned(),
        });
        let busy = busy.or_else(|| {
            let joining = state.joining.as_ref();
            joining.map(|_| language.text("Working…").to_owned())
        });
        lines.extend(
            busy.or_else(|| state.error.as_deref().map(spelled_out))
                .or_else(|| status.message.as_deref().map(spelled_out)),
        );
        lines
    }

    fn local_model_rows(&self) -> Vec<OptionEntry> {
        let language = self.language;
        let text = |words: &'static str| language.text(words).to_owned();
        let state = &self.local_models;
        let Some(status) = &state.status else {
            return Vec::new();
        };
        if !status.running {
            let mut rows = Vec::new();
            if status.installed && status.local {
                rows.push(row(text("Start"), RUNNER_NAME, "start"));
            } else if let Some(command) = &status.install_command {
                rows.push(row(text("Copy command"), command.clone(), "install"));
            }
            rows.push(row(text("Check again"), "", "again"));
            return rows;
        }
        let mut rows: Vec<_> = state
            .under_way()
            .map(|download| {
                row(
                    spelled_out(&download.model),
                    progress(download, language),
                    value("download", &download.model),
                )
            })
            .collect();
        rows.extend(state.installed.iter().map(|model| {
            row(
                spelled_out(&model.id),
                joined([
                    if model.loaded {
                        text("In memory")
                    } else {
                        String::new()
                    },
                    disk_size(model.size_bytes),
                    files(&model.format, &model.quantization),
                    model
                        .engine
                        .map(|engine| engine.label().to_owned())
                        .unwrap_or_default(),
                ]),
                value("model", &state.copy_name(model)),
            )
        }));
        rows.extend(
            state
                .hub
                .iter()
                .flatten()
                .filter(|model| {
                    !state.is_here(&model.id)
                        && !state.under_way().any(|download| download.model == model.id)
                })
                .map(|model| {
                    row(
                        spelled_out(&model.id),
                        hub_words(model, language),
                        value("hub", &model.id),
                    )
                }),
        );
        rows.push(row(
            text("Engine"),
            status.engine.unwrap_or_default().label(),
            "engine",
        ));
        rows.push(row(
            text("Open dashboard"),
            spelled_out(&status.dashboard_url),
            "dashboard",
        ));
        if status.local {
            rows.push(row(text("Stop"), RUNNER_NAME, "stop"));
        }
        rows
    }

    /// The shelf a row of the list is on.
    pub(crate) fn local_model_shelf(&self, value: &str) -> Option<&'static str> {
        if !self.local_models.running() {
            return None;
        }
        Some(
            match value.split_once(':').map_or(value, |(kind, _)| kind) {
                "download" => "Downloading",
                "model" => "Models on this computer",
                "hub" => "Pengby Model Hub",
                _ => RUNNER_NAME,
            },
        )
    }

    /// What a row's own page says above its choices.
    fn local_model_page_lines(&self, page: &str) -> Vec<String> {
        let language = self.language;
        let state = &self.local_models;
        let Some((kind, name)) = page.split_once(':') else {
            return Vec::new();
        };
        let mut lines = match kind {
            "download" => state
                .under_way()
                .find(|download| download.model == name)
                .map(|download| progress(download, language))
                .into_iter()
                .collect(),
            // The question names the files it is about.
            "model" | "delete" => state
                .copy(name)
                .map(|model| {
                    joined([
                        disk_size(model.size_bytes),
                        files(&model.format, &model.quantization),
                        model
                            .context_length
                            .map(crate::view::menu::context_words)
                            .unwrap_or_default(),
                    ])
                })
                .into_iter()
                .collect(),
            "hub" => state
                .hub
                .iter()
                .flatten()
                .find(|model| model.id == name)
                .map(|model| {
                    vec![
                        joined([
                            spelled_out(&model.name),
                            model
                                .context_length
                                .map(crate::view::menu::context_words)
                                .unwrap_or_default(),
                            spelled_out(&model.license),
                        ]),
                        hub_words(model, language),
                        model
                            .fit_detail
                            .as_deref()
                            .map(spelled_out)
                            .unwrap_or_default(),
                    ]
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        lines.retain(|line| !line.is_empty());
        lines
    }

    /// Everything that can be done with the row `value`.
    fn open_local_model_page(&mut self, about: &str) {
        let language = self.language;
        let text = |words: &'static str| language.text(words).to_owned();
        let state = &self.local_models;
        let (kind, name) = about.split_once(':').unwrap_or((about, ""));
        let (title, mut entries) = match kind {
            "download" => (
                spelled_out(name),
                vec![row(text("Cancel download"), "", value("cancel", name))],
            ),
            "model" => {
                let Some(model) = state.copy(name) else {
                    return;
                };
                let mut entries = vec![row(text("Use in this chat"), "", value("use", name))];
                if model.loaded {
                    entries.push(row(
                        text("Unload"),
                        text("Frees its memory and keeps its files"),
                        value("unload", name),
                    ));
                }
                entries.push(row(
                    text("Delete"),
                    disk_size(model.size_bytes),
                    value("delete", name),
                ));
                (spelled_out(&model.id), entries)
            }
            // Cancel comes first: these files took a while to get here.
            "delete" => (
                language.format(
                    "Delete {model}?",
                    &[("model", &spelled_out(model_of(name)))],
                ),
                vec![
                    row(text("Cancel"), "", "back"),
                    row(
                        text("Delete"),
                        text("You can download it again later"),
                        value("delete-now", name),
                    ),
                ],
            ),
            "hub" => {
                let too_large = state
                    .hub
                    .iter()
                    .flatten()
                    .any(|model| model.id == name && model.fit == RunnerFit::TooLarge);
                (
                    spelled_out(name),
                    vec![row(
                        text(if too_large {
                            "Download anyway"
                        } else {
                            "Download"
                        }),
                        "",
                        value("pull", name),
                    )],
                )
            }
            "engine" => {
                let known = state
                    .status
                    .as_ref()
                    .map(|status| status.engines.as_slice())
                    .unwrap_or_default();
                let entries = RunnerEngine::ALL
                    .into_iter()
                    .map(|engine| {
                        let detail = match known.iter().find(|info| info.engine == engine) {
                            Some(info) => spelled_out(&info.detail),
                            None if engine == RunnerEngine::Auto => {
                                text("Picks the best engine for each model")
                            }
                            None => String::new(),
                        };
                        row(engine.label(), detail, value("engine", engine.id()))
                    })
                    .collect();
                (text("Engine"), entries)
            }
            _ => return,
        };
        if kind != "delete" {
            entries.push(row(text("Back"), "", "back"));
        }
        self.open_overlay(Overlay::Options {
            title,
            kind: OptionsKind::LocalModelActions,
            entries,
        });
        if kind == "engine" {
            let engine = self
                .local_models
                .status
                .as_ref()
                .and_then(|status| status.engine)
                .unwrap_or_default();
            self.select_local_model(Some(&value("engine", engine.id())));
        }
        self.local_models.page = Some(about.to_owned());
    }

    /// →: the page of the chosen row, where it has one.
    pub(crate) fn open_chosen_local_model(&mut self) {
        if let Some(crate::state::OverlayChoice::Option(_, value)) = self.selected_overlay_choice()
        {
            self.open_local_model_page(&value);
        }
    }

    /// Esc on a row's page: back to the list, on that row.
    pub(crate) fn return_to_local_models(&mut self) {
        let page = self.local_models.page.take();
        // The question whether to delete a model is about its row.
        let page = page.map(|page| match page.strip_prefix("delete:") {
            Some(name) => value("model", name),
            None => page,
        });
        self.show_local_models(page.as_deref());
    }

    /// Enter on a row of the list.
    pub(crate) async fn choose_local_model(
        &mut self,
        chosen: &str,
        client: &ApiClient,
    ) -> Result<()> {
        let (kind, name) = chosen.split_once(':').unwrap_or((chosen, ""));
        match kind {
            "model" => return self.use_local_model(name, client).await,
            "start" => self.change_local_models(Change::Start, client),
            "stop" => self.change_local_models(Change::Stop, client),
            "again" => {
                self.local_models.hub = None;
                self.local_models.error = None;
                self.read_local_models(client);
            }
            "install" => {
                let command = self
                    .local_models
                    .status
                    .as_ref()
                    .and_then(|status| status.install_command.clone());
                if let Some(command) = command {
                    crate::terminal::copy_to_clipboard(&command);
                    self.notice = "Command copied".into();
                }
            }
            "dashboard" => {
                let url = self
                    .local_models
                    .status
                    .as_ref()
                    .map(|status| status.dashboard_url.clone())
                    .unwrap_or_default();
                self.open_runner_dashboard(&url);
            }
            // One that will hardly run says so first.
            "hub"
                if !self
                    .local_models
                    .hub
                    .iter()
                    .flatten()
                    .any(|model| model.id == name && model.fit == RunnerFit::TooLarge) =>
            {
                self.change_local_models(Change::Download(name.to_owned()), client);
            }
            _ => {
                self.open_local_model_page(chosen);
                return Ok(());
            }
        }
        self.show_local_models(Some(chosen));
        // What was searched for is found once the runner has its list.
        match kind {
            "start" => self.overlay_filter = std::mem::take(&mut self.local_models.search),
            "again" => self.overlay_filter.clone_from(&self.local_models.search),
            _ => {}
        }
        Ok(())
    }

    /// Enter on a row's page.
    pub(crate) async fn act_on_local_model(
        &mut self,
        chosen: &str,
        client: &ApiClient,
    ) -> Result<()> {
        let (kind, name) = chosen.split_once(':').unwrap_or((chosen, ""));
        let change = match kind {
            "use" => return self.use_local_model(name, client).await,
            "delete" => {
                self.open_local_model_page(chosen);
                return Ok(());
            }
            "pull" => Some(Change::Download(name.to_owned())),
            "cancel" => self
                .local_models
                .under_way()
                .find(|download| download.model == name)
                .map(|download| Change::Cancel(download.id.clone())),
            "unload" => Some(Change::Unload(model_of(name).to_owned())),
            "delete-now" => self
                .local_models
                .copy(name)
                .map(|model| Change::Remove(model.id.clone(), model.format.clone())),
            "engine" => name.parse().ok().map(Change::Engine),
            _ => None,
        };
        if let Some(change) = change {
            self.change_local_models(change, client);
        }
        self.return_to_local_models();
        Ok(())
    }

    /// Moves the open chat to the runner's model a row calls `name`.
    async fn use_local_model(&mut self, name: &str, client: &ApiClient) -> Result<()> {
        let id = model_of(name);
        let talks = self
            .local_models
            .copy(name)
            .is_none_or(|model| !model.capabilities.embeddings);
        if !talks {
            self.language
                .text("This model makes embeddings and can't chat")
                .clone_into(&mut self.notice);
            return Ok(());
        }
        let listed = |app: &Self| {
            app.providers.iter().any(|provider| {
                provider.id == RUNNER_PROVIDER && provider.models.iter().any(|model| model.id == id)
            })
        };
        // The runner or the model may be newer than this list.
        if !listed(self)
            && let Ok(providers) = client.refresh_providers().await
        {
            self.providers = providers;
        }
        if !listed(self) {
            // The server says when it has it, and the chat moves then.
            self.local_models.joining = Some((id.to_owned(), Instant::now()));
            self.show_local_models(Some(&value("model", name)));
            return Ok(());
        }
        self.local_models.joining = None;
        self.set_model(&format!("{RUNNER_PROVIDER}/{id}"), client)
            .await
    }

    /// Moves the chat to the model chosen before the server offered it, now
    /// that it does. Closing the list takes the choice back.
    pub(crate) async fn join_local_model(&mut self, client: &ApiClient) -> Result<()> {
        let Some((id, since)) = self.local_models.joining.take() else {
            return Ok(());
        };
        if !self.shows_local_models() {
            return Ok(());
        }
        let offered = self.providers.iter().any(|provider| {
            provider.id == RUNNER_PROVIDER && provider.models.iter().any(|model| model.id == id)
        });
        if offered {
            self.close_overlay();
            return self
                .set_model(&format!("{RUNNER_PROVIDER}/{id}"), client)
                .await;
        }
        if since.elapsed() < JOINING {
            self.local_models.joining = Some((id, since));
        } else {
            self.notice = self.language.format(
                "Pengby is still adding {model}. Try again in a moment.",
                &[("model", &spelled_out(&id))],
            );
        }
        Ok(())
    }

    /// The runner's page is on the server's computer, so its address works
    /// in a browser only there.
    fn open_runner_dashboard(&mut self, url: &str) {
        let local = self
            .local_models
            .status
            .as_ref()
            .is_some_and(|status| status.local);
        self.notice = if local && !self.files_local {
            self.language.format(
                "Open {url} on the server's computer",
                &[("url", &spelled_out(url))],
            )
        } else if crate::terminal::open_browser(url) {
            self.language.text("Opened the dashboard").to_owned()
        } else {
            self.language
                .text("Could not open a browser here")
                .to_owned()
        };
    }
}
