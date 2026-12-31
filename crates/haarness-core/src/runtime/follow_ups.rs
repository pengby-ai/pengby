//! The project's follow-ups: small notes of what to come back to, which
//! people and agents add without leaving what they are doing.

use haarness_protocol::{
    FOLLOW_UP_NOTES_LIMIT, FOLLOW_UP_TITLE_LIMIT, FollowUp, FollowUpCreateRequest, FollowUpStatus,
    FollowUpUpdateRequest, ThreadId, without_escapes,
};
use serde_json::json;

use super::{AgentRuntime, CoreError, CoreResult};
use crate::FollowUpRepository;

/// Announced after every change, to every client of the project: they ask for
/// the list again.
pub const FOLLOW_UPS_EVENT: &str = "followups.updated";

impl AgentRuntime {
    /// This project's follow-ups, the open ones first.
    pub async fn follow_ups(&self, status: Option<FollowUpStatus>) -> CoreResult<Vec<FollowUp>> {
        self.follow_up_store()?
            .list_follow_ups(&self.workspace_setting_key(), status)
            .await
    }

    /// Notes something for later. Nothing starts and no chat is told.
    pub async fn add_follow_up(&self, request: FollowUpCreateRequest) -> CoreResult<FollowUp> {
        let source_thread_id = match request.source_thread_id {
            Some(id) => Some(self.primary_chat(id).await?),
            None => None,
        };
        let added = self
            .follow_up_store()?
            .add_follow_up(
                &self.workspace_setting_key(),
                FollowUpCreateRequest {
                    title: title(&request.title)?,
                    notes: notes(&request.notes)?,
                    source_thread_id,
                },
            )
            .await?;
        self.tell_follow_up(&added, false);
        Ok(added)
    }

    /// Changes the follow-up `reference` (its id or its key).
    pub async fn update_follow_up(
        &self,
        reference: &str,
        request: FollowUpUpdateRequest,
    ) -> CoreResult<FollowUp> {
        let updated = self
            .follow_up_store()?
            .update_follow_up(
                &self.workspace_setting_key(),
                reference,
                FollowUpUpdateRequest {
                    title: request.title.as_deref().map(title).transpose()?,
                    notes: request.notes.as_deref().map(notes).transpose()?,
                    status: request.status,
                },
            )
            .await?;
        self.tell_follow_up(&updated, false);
        Ok(updated)
    }

    /// Removes the follow-up `reference` (its id or its key) for good.
    pub async fn remove_follow_up(&self, reference: &str) -> CoreResult<()> {
        let removed = self
            .follow_up_store()?
            .remove_follow_up(&self.workspace_setting_key(), reference)
            .await?;
        self.tell_follow_up(&removed, true);
        Ok(())
    }

    fn follow_up_store(&self) -> CoreResult<&dyn FollowUpRepository> {
        self.repository
            .follow_ups()
            .ok_or_else(|| CoreError::Storage("follow-ups are unavailable here".into()))
    }

    fn tell_follow_up(&self, item: &FollowUp, removed: bool) {
        self.events().publish(
            FOLLOW_UPS_EVENT,
            None,
            None,
            None,
            json!({
                "id": item.id,
                "key": item.key,
                "status": item.status,
                "removed": removed,
            }),
        );
    }

    /// The chat a person sees `id` in: a subagent's work belongs to the chat
    /// that started it, however deep.
    async fn primary_chat(&self, id: ThreadId) -> CoreResult<ThreadId> {
        let mut thread = self.get_thread(id).await?;
        // Subagents nest a few levels at most; a damaged record must not hold
        // the request.
        for _ in 0..32 {
            let Some(parent) = thread.parent_id.filter(|_| thread.is_subagent) else {
                break;
            };
            thread = self.get_thread(parent).await?;
        }
        Ok(thread.id)
    }
}

/// One line without terminal codes.
fn title(given: &str) -> CoreResult<String> {
    let title = without_escapes(given)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if title.is_empty() {
        return Err(CoreError::Invalid("say what to follow up on".into()));
    }
    if title.chars().count() > FOLLOW_UP_TITLE_LIMIT {
        return Err(CoreError::Invalid(format!(
            "a follow-up's title can have at most {FOLLOW_UP_TITLE_LIMIT} characters; put the rest in its notes"
        )));
    }
    Ok(title)
}

fn notes(given: &str) -> CoreResult<String> {
    let notes = without_escapes(given).trim().to_owned();
    if notes.chars().count() > FOLLOW_UP_NOTES_LIMIT {
        return Err(CoreError::Invalid(format!(
            "a follow-up's notes can have at most {FOLLOW_UP_NOTES_LIMIT} characters"
        )));
    }
    Ok(notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_one_clean_line_of_bounded_length() {
        assert_eq!(
            title("  Tidy\n the \u{1b}[31mparser\u{1b}[0m ").unwrap(),
            "Tidy the parser"
        );
        assert!(title(" \n ").is_err());
        assert!(title(&"é".repeat(FOLLOW_UP_TITLE_LIMIT)).is_ok());
        assert!(title(&"é".repeat(FOLLOW_UP_TITLE_LIMIT + 1)).is_err());
        assert_eq!(notes(" one\n\ntwo \n").unwrap(), "one\n\ntwo");
        assert!(notes(&"x".repeat(FOLLOW_UP_NOTES_LIMIT + 1)).is_err());
    }
}
