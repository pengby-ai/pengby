//! Agent teams over HTTP: the teams of the project, one of them with its
//! members, tasks and board, and the person's word in it.
//!
//! The runtime runs teams (`haarness_core::team`); this shows them, and lets
//! only the person write or stop: a program an agent started would otherwise
//! speak with the person's voice, which goes before the coordinator's.

mod tools;
mod worktrees;

pub use tools::team_tools;
pub use worktrees::ManagedTeamWorktrees;

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use haarness_core::CoreError;
use haarness_protocol::{
    Team, TeamId, TeamMessage, TeamPostRequest, TeamSnapshot, TeamStopRequest, TeamStopResponse,
    ThreadId,
};
use serde::Deserialize;

use crate::api::{ApiResult, ServerState, guard};

const DEFAULT_TEAMS: usize = 50;
const MAX_TEAMS: usize = 200;

pub fn routes() -> Router<ServerState> {
    Router::new()
        .route("/teams", get(list_teams))
        .route("/teams/{id}", get(get_team))
        .route("/teams/{id}/messages", post(post_team_message))
        .route("/teams/{id}/stop", post(stop_team))
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TeamsQuery {
    /// Only the team this chat leads or works for.
    #[serde(default)]
    thread_id: Option<ThreadId>,
    #[serde(default)]
    limit: Option<usize>,
}

/// The teams, the newest first.
async fn list_teams(
    State(state): State<ServerState>,
    Query(query): Query<TeamsQuery>,
) -> ApiResult<Json<Vec<Team>>> {
    let limit = query.limit.unwrap_or(DEFAULT_TEAMS).clamp(1, MAX_TEAMS);
    Ok(Json(state.runtime.teams(query.thread_id, limit).await?))
}

async fn get_team(
    State(state): State<ServerState>,
    Path(id): Path<TeamId>,
) -> ApiResult<Json<TeamSnapshot>> {
    Ok(Json(state.runtime.team(id).await?))
}

/// The person writes on the board. Members it names wake with it; with no
/// name in it the coordinator does.
async fn post_team_message(
    State(state): State<ServerState>,
    Path(id): Path<TeamId>,
    headers: HeaderMap,
    connection: crate::request_origin::Connection,
    Json(request): Json<TeamPostRequest>,
) -> ApiResult<(StatusCode, Json<TeamMessage>)> {
    guard(
        crate::request_origin::sender(&connection, &headers).await,
        haarness_core::TEAM_POST_REFUSAL,
    )?;
    // Carried through when the client leaves meanwhile: a message that is
    // stored must also reach whom it names.
    let message =
        carried(async move { state.runtime.post_to_team(id, &request.body).await }).await?;
    Ok((StatusCode::CREATED, Json(message)))
}

/// Stops one member, or the team with everything that runs in it.
async fn stop_team(
    State(state): State<ServerState>,
    Path(id): Path<TeamId>,
    headers: HeaderMap,
    connection: crate::request_origin::Connection,
    Json(request): Json<TeamStopRequest>,
) -> ApiResult<Json<TeamStopResponse>> {
    guard(
        crate::request_origin::sender(&connection, &headers).await,
        haarness_core::TEAM_STOP_REFUSAL,
    )?;
    let stopped = carried(async move { state.runtime.stop_team(id, request).await }).await?;
    Ok(Json(stopped))
}

/// `work` to its end, whether or not the client still waits for it.
async fn carried<T: Send + 'static>(
    work: impl Future<Output = haarness_core::CoreResult<T>> + Send + 'static,
) -> Result<T, CoreError> {
    tokio::spawn(work)
        .await
        .map_err(|error| CoreError::Storage(format!("The team's change broke off: {error}")))?
}
