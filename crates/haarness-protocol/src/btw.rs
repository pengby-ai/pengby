use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::RequestId;

/// The most earlier questions one side question may carry.
pub const BTW_HISTORY_LIMIT: usize = 100;
/// The most bytes of earlier questions and answers one side question may carry.
pub const BTW_HISTORY_BYTES: usize = 1024 * 1024;
/// The server streams side questions (`POST /v1/threads/{id}/btw/stream`) and
/// takes their side chat's earlier questions (`history`).
pub const BTW_STREAM_CAPABILITY: &str = "btw.stream.v1";
/// Side questions take images (`attachments`), their own and those of their
/// side chat's earlier questions. A server without it answers as if none came.
pub const BTW_IMAGES_CAPABILITY: &str = "btw.images.v1";
/// The most images one side question may carry, its earlier questions' included.
pub const BTW_IMAGE_LIMIT: usize = 20;

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BtwRequest {
    /// May be empty when `attachments` holds an image.
    pub question: String,
    /// Images the question is about, as a message's attachments are sent:
    /// `data:image/…;base64,…` URLs, or paths the server reads. At most 20
    /// with those of `history`; anything that is no image is refused.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    #[serde(default)]
    pub request_id: RequestId,
    /// Earlier questions of the same side chat and their answers, oldest
    /// first. The server keeps no side chat: a follow-up carries its thread,
    /// and it is sent after the chat's own history, so each follow-up reads
    /// back the previous question's request. At most 100.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<BtwTurn>,
}

/// One finished question of a side chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BtwTurn {
    pub question: String,
    /// The images that question was asked with.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    pub answer: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BtwResponse {
    pub answer: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// What `POST /v1/threads/{id}/btw/stream` sends, one per event: `delta`
/// extends the answer, `text` replaces it (an attempt after a refused tool
/// call starts over), and the stream ends with `done` or `error`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BtwEvent {
    Delta {
        text: String,
    },
    Text {
        text: String,
    },
    Done {
        answer: String,
        #[serde(rename = "inputTokens")]
        input_tokens: u64,
        #[serde(rename = "outputTokens")]
        output_tokens: u64,
    },
    /// The same code, message and retryable flag a failed `POST /btw` answers with.
    Error {
        code: String,
        message: String,
        retryable: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_question_without_images_reads_and_writes_as_before() {
        let request: BtwRequest = serde_json::from_value(json!({
            "question": "Why?",
            "history": [{"question": "What?", "answer": "That."}],
        }))
        .unwrap();
        assert!(request.attachments.is_empty() && request.history[0].attachments.is_empty());
        let written = serde_json::to_value(&request).unwrap();
        assert!(written.get("attachments").is_none());
        assert_eq!(
            written["history"],
            json!([{"question": "What?", "answer": "That."}])
        );
    }

    #[test]
    fn images_travel_with_the_question_they_were_asked_with() {
        let image = "data:image/png;name=a.png;base64,AAAA";
        let body = json!({
            "question": "And this one?",
            "attachments": [image],
            "history": [{"question": "What is this?", "attachments": [image], "answer": "A chart."}],
        });
        let request: BtwRequest = serde_json::from_value(body.clone()).unwrap();
        assert_eq!(request.attachments, [image]);
        assert_eq!(request.history[0].attachments, [image]);
        let written = serde_json::to_value(&request).unwrap();
        assert_eq!(written["attachments"], body["attachments"]);
        assert_eq!(written["history"], body["history"]);
    }
}
