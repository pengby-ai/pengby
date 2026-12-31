use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::ThreadId;

/// The server rewrites a draft message (`POST /v1/prompt/enhance`).
pub const PROMPT_ENHANCE_CAPABILITY: &str = "prompt-enhance.v1";
/// The most characters a draft may have.
pub const PROMPT_ENHANCE_LIMIT: usize = 24_000;

/// A draft message to write out more clearly before the person sends it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PromptEnhanceRequest {
    pub draft: String,
    /// The chat the draft is for. Its model does the work when no small model
    /// is configured or that one fails; without a chat, the default model
    /// does. Nothing of the chat itself is sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// The rewritten draft. Every `@` mention, link, path and piece of code in it
/// is as it was in the draft: a rewrite that changed one is an error, and the
/// draft stays as it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PromptEnhanceResponse {
    pub text: String,
    /// The provider and model that wrote it.
    pub provider: String,
    pub model: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_request_needs_only_the_draft() {
        let request: PromptEnhanceRequest =
            serde_json::from_value(json!({"draft": "fix it"})).unwrap();
        assert!(request.thread_id.is_none());
        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            json!({"draft": "fix it"})
        );
    }
}
