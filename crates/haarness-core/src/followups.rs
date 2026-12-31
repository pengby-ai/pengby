//! What a project keeps for later: the store behind its follow-ups.

use async_trait::async_trait;
use haarness_protocol::{FollowUp, FollowUpCreateRequest, FollowUpStatus, FollowUpUpdateRequest};

use crate::CoreResult;

/// Keeps follow-ups, apart by `workspace` (a project folder). What it is
/// given was checked and tidied by [`crate::AgentRuntime::add_follow_up`] and
/// its siblings.
#[async_trait]
pub trait FollowUpRepository: Send + Sync {
    /// The open ones in the order they were noted, then the others, the
    /// latest change first. Only those of `status` when it is given.
    async fn list_follow_ups(
        &self,
        workspace: &str,
        status: Option<FollowUpStatus>,
    ) -> CoreResult<Vec<FollowUp>>;
    /// Stores one under the project's next number.
    async fn add_follow_up(
        &self,
        workspace: &str,
        request: FollowUpCreateRequest,
    ) -> CoreResult<FollowUp>;
    /// `reference` is an id or a key.
    async fn update_follow_up(
        &self,
        workspace: &str,
        reference: &str,
        request: FollowUpUpdateRequest,
    ) -> CoreResult<FollowUp>;
    /// Removes it and returns what it was.
    async fn remove_follow_up(&self, workspace: &str, reference: &str) -> CoreResult<FollowUp>;
}
