//! `/v1/runner/*`.

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{delete, get, post},
};
use haarness_core::{AgentRuntime, CoreError};
use haarness_protocol::{
    RUNNER_PROVIDER, RunnerCatalogResponse, RunnerClusterSummary, RunnerDownload,
    RunnerDownloadState, RunnerDownloadsResponse, RunnerEngineRequest, RunnerModelsResponse,
    RunnerPullRequest, RunnerStatus,
};
use serde::Deserialize;
use serde_json::json;
use std::{sync::Arc, time::Duration};
use utoipa::OpenApi;

use super::{RunnerError, RunnerHub};
use crate::{
    api::{ApiFailure, ApiResult, ServerState, guard},
    request_origin::{Connection, sender},
};

/// What an agent that changes the runner through this server is told.
const REFUSAL: &str = "Only you can start, stop or change Pengby Model Runner and its models. This request came from a program Pengby started, such as an agent's command.";
/// How often a download under way is looked at for its end.
const WATCH: Duration = Duration::from_secs(1);
/// How many looks in a row may fail before the runner counts as gone.
const PATIENCE: u32 = 30;

#[derive(OpenApi)]
#[openapi(paths(
    runner_status,
    start_runner,
    stop_runner,
    runner_catalog,
    runner_models,
    pull_runner_model,
    remove_runner_model,
    unload_runner_model,
    runner_downloads,
    cancel_runner_download,
    set_runner_engine,
    runner_cluster
))]
pub(crate) struct RunnerApi;

/// A model's id is one segment of the path, so one with a slash in it is
/// written with `%2F`.
pub(crate) fn routes() -> Router<ServerState> {
    Router::new()
        .route("/runner/status", get(runner_status))
        .route("/runner/start", post(start_runner))
        .route("/runner/stop", post(stop_runner))
        .route("/runner/catalog", get(runner_catalog))
        .route("/runner/models", get(runner_models))
        .route("/runner/models/pull", post(pull_runner_model))
        .route("/runner/models/{id}", delete(remove_runner_model))
        .route("/runner/models/{id}/unload", post(unload_runner_model))
        .route("/runner/downloads", get(runner_downloads))
        .route("/runner/downloads/{id}", delete(cancel_runner_download))
        .route("/runner/engine", post(set_runner_engine))
        .route("/runner/cluster", get(runner_cluster))
}

fn hub(state: &ServerState) -> Result<&Arc<RunnerHub>, ApiFailure> {
    state.runner.as_ref().ok_or_else(|| {
        CoreError::Invalid("Models can't run on this server's computer.".into()).into()
    })
}

impl From<RunnerError> for ApiFailure {
    fn from(error: RunnerError) -> Self {
        let words = error.to_string();
        Self::said(error.into(), words)
    }
}

/// Tells clients to read the provider's models again, once the server has.
async fn models_changed(runtime: &AgentRuntime) {
    if let Some(provider) = runtime.providers().get(RUNNER_PROVIDER) {
        provider.models_changed().await;
    }
    runtime.events().publish(
        "assets.updated",
        None,
        None,
        None,
        json!({"resource": "provider", "action": "models"}),
    );
}

/// Waits for `download` to end, whoever asks about it meanwhile, so the model
/// is on offer in every client as soon as it is here.
fn watch(hub: &Arc<RunnerHub>, runtime: &Arc<AgentRuntime>, download: &RunnerDownload) {
    let id = download.id.clone();
    if id.is_empty() || !hub.watched.lock().insert(id.clone()) {
        return;
    }
    let (hub, runtime) = (Arc::clone(hub), Arc::downgrade(runtime));
    tokio::spawn(async move {
        let mut missed = 0;
        let state = loop {
            tokio::time::sleep(WATCH).await;
            if runtime.strong_count() == 0 {
                break None;
            }
            let found = hub
                .downloads()
                .await
                .ok()
                .and_then(|list| list.downloads.into_iter().find(|other| other.id == id));
            match found {
                Some(download) if download.state.is_over() => break Some(download.state),
                Some(_) => missed = 0,
                None => missed += 1,
            }
            if missed >= PATIENCE {
                break None;
            }
        };
        hub.watched.lock().remove(&id);
        if state == Some(RunnerDownloadState::Completed)
            && let Some(runtime) = runtime.upgrade()
        {
            models_changed(&runtime).await;
        }
    });
}

#[utoipa::path(get, path = "/v1/runner/status",
    responses((status = 200, body = RunnerStatus), (status = 400, body = haarness_protocol::ApiError)))]
/// Whether Pengby Model Runner is installed and running on the server's
/// computer, and what it runs on.
async fn runner_status(State(state): State<ServerState>) -> ApiResult<Json<RunnerStatus>> {
    Ok(Json(hub(&state)?.status().await))
}

#[utoipa::path(post, path = "/v1/runner/start",
    responses((status = 200, body = RunnerStatus), (status = 400, body = haarness_protocol::ApiError)))]
/// Start the runner and wait until it answers. It goes on running when this
/// server stops.
async fn start_runner(
    State(state): State<ServerState>,
    headers: HeaderMap,
    connection: Connection,
) -> ApiResult<Json<RunnerStatus>> {
    guard(sender(&connection, &headers).await, REFUSAL)?;
    Ok(Json(hub(&state)?.start().await?))
}

#[utoipa::path(post, path = "/v1/runner/stop",
    responses((status = 200, body = RunnerStatus), (status = 502, body = haarness_protocol::ApiError)))]
/// Stop the runner once it has finished the replies it is writing.
async fn stop_runner(
    State(state): State<ServerState>,
    headers: HeaderMap,
    connection: Connection,
) -> ApiResult<Json<RunnerStatus>> {
    guard(sender(&connection, &headers).await, REFUSAL)?;
    Ok(Json(hub(&state)?.stop().await?))
}

#[utoipa::path(get, path = "/v1/runner/catalog",
    responses((status = 200, body = RunnerCatalogResponse), (status = 502, body = haarness_protocol::ApiError)))]
/// The models of the Pengby Model Hub and how each would run on the server's
/// computer.
async fn runner_catalog(
    State(state): State<ServerState>,
) -> ApiResult<Json<RunnerCatalogResponse>> {
    Ok(Json(hub(&state)?.catalog().await?))
}

#[utoipa::path(get, path = "/v1/runner/models",
    responses((status = 200, body = RunnerModelsResponse), (status = 502, body = haarness_protocol::ApiError)))]
/// The models on the runner's disk.
async fn runner_models(State(state): State<ServerState>) -> ApiResult<Json<RunnerModelsResponse>> {
    Ok(Json(hub(&state)?.models().await?))
}

#[utoipa::path(post, path = "/v1/runner/models/pull", request_body = RunnerPullRequest,
    responses((status = 200, body = RunnerDownload), (status = 409, body = haarness_protocol::ApiError)))]
/// Download a model, starting the runner first if it is stopped. The answer
/// comes as the download begins; `/v1/runner/downloads` says how far it is.
async fn pull_runner_model(
    State(state): State<ServerState>,
    headers: HeaderMap,
    connection: Connection,
    Json(request): Json<RunnerPullRequest>,
) -> ApiResult<Json<RunnerDownload>> {
    guard(sender(&connection, &headers).await, REFUSAL)?;
    let hub = hub(&state)?;
    let download = hub.pull(&request.model, request.format.as_deref()).await?;
    watch(hub, &state.runtime, &download);
    Ok(Json(download))
}

#[derive(Deserialize)]
struct RunnerRemoveQuery {
    format: Option<String>,
}

#[utoipa::path(delete, path = "/v1/runner/models/{id}",
    params(("id" = String, Path, description = "Model id, with any slash written %2F"),
        ("format" = Option<String>, Query, description = "Only its files in this format, gguf or mlx; all of them otherwise")),
    responses((status = 204), (status = 404, body = haarness_protocol::ApiError)))]
/// Delete a model's files.
async fn remove_runner_model(
    State(state): State<ServerState>,
    Path(id): Path<String>,
    Query(which): Query<RunnerRemoveQuery>,
    headers: HeaderMap,
    connection: Connection,
) -> ApiResult<StatusCode> {
    guard(sender(&connection, &headers).await, REFUSAL)?;
    hub(&state)?.remove(&id, which.format.as_deref()).await?;
    models_changed(&state.runtime).await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(post, path = "/v1/runner/models/{id}/unload",
    params(("id" = String, Path, description = "Model id, with any slash written %2F")),
    responses((status = 204), (status = 404, body = haarness_protocol::ApiError)))]
/// Take a model out of memory. It stays on the disk.
async fn unload_runner_model(
    State(state): State<ServerState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    connection: Connection,
) -> ApiResult<StatusCode> {
    guard(sender(&connection, &headers).await, REFUSAL)?;
    hub(&state)?.unload(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(get, path = "/v1/runner/downloads",
    responses((status = 200, body = RunnerDownloadsResponse), (status = 502, body = haarness_protocol::ApiError)))]
/// The downloads under way and those that ended lately.
async fn runner_downloads(
    State(state): State<ServerState>,
) -> ApiResult<Json<RunnerDownloadsResponse>> {
    Ok(Json(hub(&state)?.downloads().await?))
}

#[utoipa::path(delete, path = "/v1/runner/downloads/{id}",
    params(("id" = String, Path, description = "Download id")),
    responses((status = 204), (status = 404, body = haarness_protocol::ApiError)))]
/// Cancel a download.
async fn cancel_runner_download(
    State(state): State<ServerState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    connection: Connection,
) -> ApiResult<StatusCode> {
    guard(sender(&connection, &headers).await, REFUSAL)?;
    hub(&state)?.cancel_download(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(post, path = "/v1/runner/engine", request_body = RunnerEngineRequest,
    responses((status = 200, body = RunnerStatus), (status = 400, body = haarness_protocol::ApiError)))]
/// Choose the engine that runs the models.
async fn set_runner_engine(
    State(state): State<ServerState>,
    headers: HeaderMap,
    connection: Connection,
    Json(request): Json<RunnerEngineRequest>,
) -> ApiResult<Json<RunnerStatus>> {
    guard(sender(&connection, &headers).await, REFUSAL)?;
    Ok(Json(hub(&state)?.set_engine(request.engine).await?))
}

#[utoipa::path(get, path = "/v1/runner/cluster",
    responses((status = 200, body = RunnerClusterSummary), (status = 502, body = haarness_protocol::ApiError)))]
/// The computers paired with the server's to run models together.
async fn runner_cluster(State(state): State<ServerState>) -> ApiResult<Json<RunnerClusterSummary>> {
    Ok(Json(hub(&state)?.cluster().await?))
}
