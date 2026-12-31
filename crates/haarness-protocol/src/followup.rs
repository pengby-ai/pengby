use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::ThreadId;

/// The server keeps the project's follow-ups (`/v1/followups`).
pub const FOLLOW_UPS_CAPABILITY: &str = "followups.v1";
/// The most characters a follow-up's title may have.
pub const FOLLOW_UP_TITLE_LIMIT: usize = 300;
/// The most characters its notes may have.
pub const FOLLOW_UP_NOTES_LIMIT: usize = 8_000;
/// The most open follow-ups one project holds: past that it is no longer a
/// list anybody reads.
pub const FOLLOW_UPS_OPEN_LIMIT: usize = 500;
/// The most follow-ups one listing holds.
pub const FOLLOW_UPS_LIST_LIMIT: usize = 1_000;

/// Where a follow-up stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FollowUpStatus {
    #[default]
    Open,
    Done,
    /// Put away without being done.
    Dismissed,
}

impl FollowUpStatus {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Done => "done",
            Self::Dismissed => "dismissed",
        }
    }
}

/// Something to come back to in this project, noted while other work went on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FollowUp {
    pub id: String,
    /// The name people use for it: `FU-1`, `FU-2` and so on, in the order
    /// they were noted. A removed one's key is not given out again.
    pub key: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
    pub status: FollowUpStatus,
    /// The chat it came up in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_thread_id: Option<ThreadId>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Notes a follow-up.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FollowUpCreateRequest {
    /// One line that says what to do.
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_thread_id: Option<ThreadId>,
}

/// Changes a follow-up; what is left out stays as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FollowUpUpdateRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The new notes; an empty text takes them off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<FollowUpStatus>,
}

/// The number in a follow-up's key, in any letter case: 12 for `fu-12`.
#[must_use]
pub fn follow_up_number(key: &str) -> Option<u32> {
    let (prefix, number) = key.trim().split_once('-')?;
    (prefix.eq_ignore_ascii_case("fu")
        && !number.is_empty()
        && number.bytes().all(|byte| byte.is_ascii_digit()))
    .then(|| number.parse().ok())
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_key_is_read_in_any_letter_case_and_nothing_else_is() {
        assert_eq!(follow_up_number("FU-1"), Some(1));
        assert_eq!(follow_up_number(" fu-42 "), Some(42));
        for other in [
            "FU-",
            "FU-+1",
            "FU-1a",
            "1",
            "TODO-1",
            "FU--1",
            "FU-99999999999",
        ] {
            assert_eq!(follow_up_number(other), None, "{other}");
        }
    }

    #[test]
    fn a_request_needs_only_its_title() {
        let request: FollowUpCreateRequest =
            serde_json::from_value(json!({"title": "Tidy the parser"})).unwrap();
        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            json!({"title": "Tidy the parser"})
        );
        let update: FollowUpUpdateRequest =
            serde_json::from_value(json!({"status": "done"})).unwrap();
        assert_eq!(update.status, Some(FollowUpStatus::Done));
        assert!(update.title.is_none() && update.notes.is_none());
    }
}
