use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// The server tidies dictated words (`POST /v1/dictation/polish`).
pub const DICTATION_POLISH_CAPABILITY: &str = "dictation.polish.v1";
/// The most characters one request may carry: several minutes of speech.
/// Longer dictation keeps the words as they were heard.
pub const DICTATION_POLISH_LIMIT: usize = 6_000;

/// Dictated words to tidy: punctuation, capitals and words the recognizer
/// misheard, never what was said.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DictationPolishRequest {
    pub text: String,
    /// The provider of the chat the words are for; the server's default
    /// provider when it is left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The chat's model. A lighter one of the same provider answers when
    /// there is one, and this one otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// The words to use. Nothing about a provider fails this request: without an
/// answer in time, or with one that says something else, `text` is what was
/// sent and `polished` is false.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DictationPolishResponse {
    pub text: String,
    pub polished: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_request_needs_only_the_words() {
        let request: DictationPolishRequest =
            serde_json::from_value(json!({"text": "hello there"})).unwrap();
        assert_eq!(request.text, "hello there");
        assert!(request.provider.is_none() && request.model.is_none());
        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            json!({"text": "hello there"})
        );
    }

    #[test]
    fn an_answer_says_whether_the_words_changed_hands() {
        assert_eq!(
            serde_json::to_value(DictationPolishResponse {
                text: "Hello there.".into(),
                polished: true,
            })
            .unwrap(),
            json!({"text": "Hello there.", "polished": true})
        );
    }
}
