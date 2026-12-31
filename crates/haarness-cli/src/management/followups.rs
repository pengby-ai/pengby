//! `followup_add`: an agent notes something for later on the project's
//! follow-up list, and goes on with what it was doing.

use super::{core_error, optional_string, required_string};
use anyhow::Result;
use haarness_core::{AgentRuntime, ToolContext};
use haarness_protocol::{FollowUpCreateRequest, FollowUpStatus};
use serde_json::{Value, json};

pub(super) async fn add(
    runtime: &AgentRuntime,
    input: &Value,
    context: &ToolContext,
) -> Result<Value> {
    let title = required_string(input, "title")?;
    let words = |text: &str| {
        text.split_whitespace()
            .map(str::to_lowercase)
            .collect::<Vec<_>>()
    };
    // Several agents come across the same thing, and one does again in its
    // next chat.
    let known = runtime
        .follow_ups(Some(FollowUpStatus::Open))
        .await
        .map_err(core_error)?
        .into_iter()
        .find(|item| words(&item.title) == words(title));
    if let Some(known) = known {
        return Ok(json!({"key": known.key, "title": known.title, "alreadyListed": true}));
    }
    let added = runtime
        .add_follow_up(FollowUpCreateRequest {
            title: title.to_owned(),
            notes: optional_string(input, "notes")
                .unwrap_or_default()
                .to_owned(),
            source_thread_id: Some(context.thread_id),
        })
        .await
        .map_err(core_error)?;
    Ok(json!({"key": added.key, "title": added.title}))
}
