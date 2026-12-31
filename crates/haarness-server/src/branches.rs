//! The project folder's branches over HTTP: what there is, and putting the
//! folder on another one (see `haarness_workspaces::branches`).

use std::{
    collections::HashMap,
    path::{Path as FilePath, PathBuf},
    process::Stdio,
    sync::LazyLock,
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Query, State},
    routing::{get, post},
};
use haarness_core::CoreError;
use haarness_protocol::{VcsBranchesResponse, VcsCheckoutRequest, VcsCheckoutResponse};
use haarness_workspaces::branches;
use parking_lot::Mutex;
use serde::Deserialize;

use crate::api::{ApiResult, ServerState, workspace_api_error};

/// How long the remotes may take to answer.
const FETCH_TIMEOUT: Duration = Duration::from_secs(120);

/// The fetches this server runs or ran, by repository: one at a time each.
static FETCHES: LazyLock<Mutex<HashMap<String, Fetch>>> = LazyLock::new(Mutex::default);

#[derive(Debug, Clone, Default)]
struct Fetch {
    running: bool,
    error: Option<String>,
}

pub fn routes() -> Router<ServerState> {
    Router::new()
        .route("/vcs/branches", get(vcs_branches))
        .route("/vcs/checkout", post(vcs_checkout))
}

#[derive(Default, Deserialize)]
struct VcsBranchesQuery {
    /// Also ask the remotes for news, without waiting for it.
    #[serde(default)]
    fetch: bool,
}

/// The branches known here, at once. With `fetch` the remotes are asked in
/// the background, and `fetching` says so until they have answered.
async fn vcs_branches(
    State(state): State<ServerState>,
    Query(query): Query<VcsBranchesQuery>,
) -> ApiResult<Json<VcsBranchesResponse>> {
    let folder = state.workspace.clone();
    let (mut listing, repository) = blocking(move || {
        let listing = branches::list(&folder)?;
        let repository = if listing.repository {
            branches::repository(&folder)?
        } else {
            None
        };
        Ok((listing, repository))
    })
    .await?;
    let Some(repository) = repository else {
        return Ok(Json(listing));
    };
    // A folder Git cannot read in time still has its branches listed; the
    // count is left out rather than guessed.
    match crate::vcs::uncommitted(&state.workspace, state.project_trusted).await {
        Ok(counts) => {
            listing.dirty = Some(counts.changed + counts.untracked > 0);
            listing.changed_files = counts.changed;
            listing.untracked_files = counts.untracked;
        }
        Err(error) => tracing::debug!(%error, "the working tree's state was not read"),
    }
    if query.fetch && !state.project_trusted {
        listing.fetch_error = Some(
            "Pengby asks the remotes of a project only once you trust it, as the project's own Git settings choose the commands for it."
                .into(),
        );
        return Ok(Json(listing));
    }
    if query.fetch {
        start_fetch(&state.workspace, &repository);
    }
    if let Some(fetch) = FETCHES.lock().get(&repository) {
        listing.fetching = fetch.running;
        listing.fetch_error.clone_from(&fetch.error);
    }
    Ok(Json(listing))
}

/// Puts the project folder on another branch, unless that would lose work or
/// pull the files away from a chat that is working on them.
async fn vcs_checkout(
    State(state): State<ServerState>,
    Json(request): Json<VcsCheckoutRequest>,
) -> ApiResult<Json<VcsCheckoutResponse>> {
    if !state.project_trusted {
        return Err(CoreError::PermissionDenied(
            "this project is not trusted, and switching its branch can run programs its Git settings name. Trust the project first, or switch in a terminal".into(),
        )
        .into());
    }
    if let Some(title) = working_here(&state).await? {
        return Err(CoreError::Conflict(format!(
            "“{title}” is working in this folder. Wait until it has finished, or stop it, before you switch the branch"
        ))
        .into());
    }
    let folder = state.workspace.clone();
    Ok(Json(
        blocking(move || branches::switch(&folder, &request)).await?,
    ))
}

/// The title of a chat with a running turn in the project folder. One in a
/// folder of its own does not notice the switch.
async fn working_here(state: &ServerState) -> Result<Option<String>, CoreError> {
    for turn in state.runtime.active_turns().await? {
        let thread = state.runtime.get_thread(turn.thread_id).await?;
        let here = thread
            .directory
            .as_deref()
            .is_none_or(|directory| FilePath::new(directory).starts_with(&state.workspace));
        if here {
            return Ok(Some(thread.title));
        }
    }
    Ok(None)
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> haarness_workspaces::Result<T> + Send + 'static,
) -> Result<T, CoreError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| CoreError::Storage(error.to_string()))?
        .map_err(workspace_api_error)
}

/// Asks the remotes of `repository` unless that is under way already.
fn start_fetch(folder: &FilePath, repository: &str) {
    {
        let mut fetches = FETCHES.lock();
        let fetch = fetches.entry(repository.to_owned()).or_default();
        if fetch.running {
            return;
        }
        fetch.running = true;
    }
    let (folder, repository) = (folder.to_path_buf(), repository.to_owned());
    tokio::spawn(async move {
        // Marked as ended however this task ends.
        let mut ended = Ended {
            repository,
            error: Some("the fetch was stopped".into()),
        };
        ended.error = fetch(folder).await.err();
        if let Some(error) = &ended.error {
            tracing::debug!(%error, "a fetch brought nothing");
        }
    });
}

struct Ended {
    repository: String,
    error: Option<String>,
}

impl Drop for Ended {
    fn drop(&mut self) {
        let mut fetches = FETCHES.lock();
        let fetch = fetches.entry(self.repository.clone()).or_default();
        fetch.running = false;
        fetch.error = self.error.take();
    }
}

async fn fetch(folder: PathBuf) -> Result<(), String> {
    let command = tokio::task::spawn_blocking(move || branches::fetch_command(&folder))
        .await
        .map_err(|error| error.to_string())?;
    let mut command = tokio::process::Command::from(command);
    command
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // A group of its own, so what Git started (ssh, a helper) ends with it.
    #[cfg(unix)]
    command.process_group(0);
    let child = command.spawn().map_err(|error| error.to_string())?;
    let leader = child.id();
    let finished = tokio::time::timeout(FETCH_TIMEOUT, child.wait_with_output()).await;
    let Ok(output) = finished else {
        end_group(leader);
        return Err(format!(
            "the remote did not answer within {} seconds",
            FETCH_TIMEOUT.as_secs()
        ));
    };
    let output = output.map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    // A remote's address may carry a password.
    let said = haarness_core::redact::text(&String::from_utf8_lossy(&output.stderr));
    let said = haarness_core::redact::clip(said.trim(), 2_000);
    Err(if said.is_empty() {
        format!("Git ended with {}", output.status)
    } else {
        said
    })
}

#[cfg(unix)]
pub(crate) fn end_group(leader: Option<u32>) {
    if let Some(leader) = leader.and_then(|leader| i32::try_from(leader).ok()) {
        let _ = nix::sys::signal::killpg(
            nix::unistd::Pid::from_raw(leader),
            nix::sys::signal::Signal::SIGKILL,
        );
    }
}

/// `kill_on_drop` ends Git itself.
#[cfg(not(unix))]
pub(crate) fn end_group(_leader: Option<u32>) {}
