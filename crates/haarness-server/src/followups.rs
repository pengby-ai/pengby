//! The project's follow-ups over HTTP. A published chat's guests get none of
//! this: the list is of the whole project, not of their chat.

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, patch},
};
use haarness_protocol::{FollowUp, FollowUpCreateRequest, FollowUpStatus, FollowUpUpdateRequest};
use serde::Deserialize;

use crate::api::{ApiResult, ServerState};

pub fn routes() -> Router<ServerState> {
    Router::new()
        .route("/followups", get(list_followups).post(create_followup))
        .route(
            "/followups/{id}",
            patch(update_followup).delete(delete_followup),
        )
}

#[derive(Default, Deserialize)]
struct FollowupsQuery {
    /// Only those that stand so; all of them when it is left out.
    #[serde(default)]
    status: Option<FollowUpStatus>,
}

/// The project's follow-ups: the open ones in the order they were noted,
/// then the others, the latest change first.
async fn list_followups(
    State(state): State<ServerState>,
    Query(query): Query<FollowupsQuery>,
) -> ApiResult<Json<Vec<FollowUp>>> {
    Ok(Json(state.runtime.follow_ups(query.status).await?))
}

/// Notes something for later. It starts nothing.
async fn create_followup(
    State(state): State<ServerState>,
    Json(request): Json<FollowUpCreateRequest>,
) -> ApiResult<(StatusCode, Json<FollowUp>)> {
    let added = state.runtime.add_follow_up(request).await?;
    Ok((StatusCode::CREATED, Json(added)))
}

/// Changes a follow-up; `id` is its id or its key (`FU-3`).
async fn update_followup(
    State(state): State<ServerState>,
    Path(id): Path<String>,
    Json(request): Json<FollowUpUpdateRequest>,
) -> ApiResult<Json<FollowUp>> {
    Ok(Json(state.runtime.update_follow_up(&id, request).await?))
}

/// Removes a follow-up for good; `id` is its id or its key.
async fn delete_followup(
    State(state): State<ServerState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    state.runtime.remove_follow_up(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}
