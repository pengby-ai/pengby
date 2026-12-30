//! `/v1/engines`, and a chat's way from one engine to another.

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, patch, post},
};
use haarness_core::{CoreError, CoreResult};
use haarness_protocol::{
    CreateEngineRequest, EngineInfo, EngineRegistryResponse, HandoffThreadRequest,
    HandoffThreadResponse, InstallRegistryEngineRequest, InstallRegistryEngineResponse,
    ProbeEngineRequest, PromoteThreadRequest, PromoteThreadResponse, ThreadId, UpdateEngineRequest,
};
use serde::Deserialize;
use std::sync::Arc;
use utoipa::OpenApi;

use super::EngineHub;
use crate::{
    api::{ApiResult, ServerState, guard},
    request_origin::{Connection, sender},
};

/// What an agent that changes engines through this server is told.
const SETTINGS_REFUSAL: &str = "Only you can change which engines Pengby runs and how. This request came from a program Pengby started, such as an agent's command or another engine.";
const HANDOFF_REFUSAL: &str = "Only you can move a chat to another engine. This request came from a program Pengby started, such as an agent's command or another engine.";

#[derive(OpenApi)]
#[openapi(paths(
    list_engines,
    add_engine,
    update_engine,
    remove_engine,
    probe_engine,
    engine_registry,
    install_engine,
    handoff_thread,
    promote_thread
))]
pub(crate) struct EnginesApi;

pub(crate) fn routes() -> Router<ServerState> {
    Router::new()
        .route("/engines", get(list_engines).post(add_engine))
        .route("/engines/registry", get(engine_registry))
        .route("/engines/registry/{id}/install", post(install_engine))
        .route("/engines/{id}", patch(update_engine).delete(remove_engine))
        .route("/engines/{id}/probe", post(probe_engine))
}

/// Of every server: one without other engines answers why.
pub(crate) fn handoff_routes() -> Router<ServerState> {
    Router::new()
        .route("/threads/{id}/handoff", post(handoff_thread))
        .route("/threads/{id}/promote", post(promote_thread))
}

fn hub(state: &ServerState) -> CoreResult<&Arc<EngineHub>> {
    state
        .engines
        .as_ref()
        .ok_or_else(|| CoreError::Invalid("This server runs Pengby's own agent only.".into()))
}

#[derive(Deserialize)]
struct EngineListQuery {
    #[serde(default)]
    versions: bool,
}

#[utoipa::path(get, path = "/v1/engines",
    params(("versions" = Option<bool>, Query, description = "Also run each program found once to read its version. Without it nothing is started, and only versions read before are there")),
    responses((status = 200, body = Vec<EngineInfo>), (status = 400, body = haarness_protocol::ApiError)))]
/// Every engine Pengby knows or was given, found on this computer or not.
async fn list_engines(
    State(state): State<ServerState>,
    Query(query): Query<EngineListQuery>,
) -> ApiResult<Json<Vec<EngineInfo>>> {
    let hub = hub(&state)?;
    Ok(Json(if query.versions {
        hub.list_with_versions().await
    } else {
        hub.list()
    }))
}

#[utoipa::path(post, path = "/v1/engines", request_body = CreateEngineRequest,
    responses((status = 201, body = EngineInfo), (status = 409, body = haarness_protocol::ApiError)))]
/// Add an engine: a program that speaks ACP, or another account of one
/// Pengby knows.
async fn add_engine(
    State(state): State<ServerState>,
    headers: HeaderMap,
    connection: Connection,
    Json(request): Json<CreateEngineRequest>,
) -> ApiResult<(StatusCode, Json<EngineInfo>)> {
    guard(sender(&connection, &headers).await, SETTINGS_REFUSAL)?;
    let engine = hub(&state)?.create(request).await?;
    Ok((StatusCode::CREATED, Json(engine)))
}

#[utoipa::path(patch, path = "/v1/engines/{id}",
    params(("id" = String, Path, description = "Engine id")), request_body = UpdateEngineRequest,
    responses((status = 200, body = EngineInfo), (status = 404, body = haarness_protocol::ApiError)))]
/// Change an engine's settings, such as whether it is on.
async fn update_engine(
    State(state): State<ServerState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    connection: Connection,
    Json(request): Json<UpdateEngineRequest>,
) -> ApiResult<Json<EngineInfo>> {
    guard(sender(&connection, &headers).await, SETTINGS_REFUSAL)?;
    Ok(Json(hub(&state)?.update(&id, request).await?))
}

#[utoipa::path(delete, path = "/v1/engines/{id}",
    params(("id" = String, Path, description = "Engine id")),
    responses((status = 204), (status = 409, body = haarness_protocol::ApiError)))]
/// Take an added engine out of the settings. Its program stays.
async fn remove_engine(
    State(state): State<ServerState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    connection: Connection,
) -> ApiResult<StatusCode> {
    guard(sender(&connection, &headers).await, SETTINGS_REFUSAL)?;
    hub(&state)?.delete(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(post, path = "/v1/engines/{id}/probe",
    params(("id" = String, Path, description = "Engine id")), request_body = Option<ProbeEngineRequest>,
    responses((status = 200, body = EngineInfo), (status = 404, body = haarness_protocol::ApiError)))]
/// Start the engine for a moment to read its version, sign-in, models, modes
/// and limits. What went wrong is in `error`.
async fn probe_engine(
    State(state): State<ServerState>,
    Path(id): Path<String>,
    request: Option<Json<ProbeEngineRequest>>,
) -> ApiResult<Json<EngineInfo>> {
    let refresh = request.is_some_and(|Json(request)| request.refresh);
    Ok(Json(hub(&state)?.probe(&id, refresh).await?))
}

#[derive(Deserialize)]
struct EngineRegistryQuery {
    #[serde(default)]
    refresh: bool,
}

#[utoipa::path(get, path = "/v1/engines/registry",
    params(("refresh" = Option<bool>, Query, description = "Download the list again")),
    responses((status = 200, body = EngineRegistryResponse)))]
/// The engines of the public ACP registry.
async fn engine_registry(
    State(state): State<ServerState>,
    Query(query): Query<EngineRegistryQuery>,
) -> ApiResult<Json<EngineRegistryResponse>> {
    Ok(Json(hub(&state)?.browse(query.refresh).await?))
}

#[utoipa::path(post, path = "/v1/engines/registry/{id}/install",
    params(("id" = String, Path, description = "Registry id")),
    request_body = Option<InstallRegistryEngineRequest>,
    responses((status = 200, body = InstallRegistryEngineResponse), (status = 400, body = haarness_protocol::ApiError)))]
/// Install an engine of the registry and add it to the settings, switched
/// off.
async fn install_engine(
    State(state): State<ServerState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    connection: Connection,
    request: Option<Json<InstallRegistryEngineRequest>>,
) -> ApiResult<Json<InstallRegistryEngineResponse>> {
    guard(sender(&connection, &headers).await, SETTINGS_REFUSAL)?;
    let request = request.map(|Json(request)| request).unwrap_or_default();
    Ok(Json(hub(&state)?.install(&id, &request).await?))
}

#[utoipa::path(post, path = "/v1/threads/{id}/handoff",
    params(("id" = ThreadId, Path, description = "Chat id")), request_body = HandoffThreadRequest,
    responses((status = 200, body = HandoffThreadResponse), (status = 409, body = haarness_protocol::ApiError)))]
/// Go on with a chat on another engine, in place or in a copy.
async fn handoff_thread(
    State(state): State<ServerState>,
    Path(id): Path<ThreadId>,
    headers: HeaderMap,
    connection: Connection,
    Json(request): Json<HandoffThreadRequest>,
) -> ApiResult<Json<HandoffThreadResponse>> {
    guard(sender(&connection, &headers).await, HANDOFF_REFUSAL)?;
    let thread = state.runtime.handoff_thread(id, request).await?;
    Ok(Json(HandoffThreadResponse { thread }))
}

#[utoipa::path(post, path = "/v1/threads/{id}/promote",
    params(("id" = ThreadId, Path, description = "Chat id")), request_body = Option<PromoteThreadRequest>,
    responses((status = 200, body = PromoteThreadResponse), (status = 409, body = haarness_protocol::ApiError)))]
/// Make work handed to an engine a chat of its own.
async fn promote_thread(
    State(state): State<ServerState>,
    Path(id): Path<ThreadId>,
    headers: HeaderMap,
    connection: Connection,
    request: Option<Json<PromoteThreadRequest>>,
) -> ApiResult<Json<PromoteThreadResponse>> {
    guard(sender(&connection, &headers).await, HANDOFF_REFUSAL)?;
    let request = request.map(|Json(request)| request).unwrap_or_default();
    let thread = state.runtime.promote_thread(id, request).await?;
    Ok(Json(PromoteThreadResponse { thread }))
}
