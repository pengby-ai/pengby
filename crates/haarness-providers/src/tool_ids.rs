//! Tool-call ids in the forms providers accept: Anthropic's and Bedrock's
//! characters ([`portable`]), and Mistral's nine letters and digits
//! ([`MistralToolIds`]).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use serde_json::Value;
use sha2::{Digest as _, Sha256};

/// `id` with every character outside `[A-Za-z0-9_-]` replaced by `_`, the only
/// characters Anthropic's `tool_use.id` and Bedrock's `toolUseId` take. A chat
/// moved from another model carries that model's ids (Kimi writes
/// `functions.read:0`), and Claude refuses the whole request over one of them.
/// The same id always maps to the same replacement, so a call and its result
/// still match.
pub(crate) fn portable(id: &str) -> Cow<'_, str> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if id.is_empty() {
        return Cow::Borrowed("_");
    }
    if id.chars().all(allowed) {
        return Cow::Borrowed(id);
    }
    Cow::Owned(
        id.chars()
            .map(|c| if allowed(c) { c } else { '_' })
            .collect(),
    )
}

/// Whether `id` is one Mistral writes and takes: nine ASCII letters or digits.
fn is_mistral_id(id: &str) -> bool {
    id.len() == 9 && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

/// The tool-call ids of one request as Mistral takes them. A chat moved from
/// another model carries that model's ids (`call_…`, `toolu_…`), and
/// Mistral's API and chat templates refuse the whole request over one that is
/// not nine letters or digits. An id already in that form stays; every other
/// becomes one derived from it, so a call and its result still match, the
/// same chat is written the same way in every request, and no two ids of a
/// request become one.
pub(crate) struct MistralToolIds {
    assigned: HashMap<String, String>,
    taken: HashSet<String>,
}

impl MistralToolIds {
    /// `ids` are all the request holds: those that stay as they are must be
    /// known before any other is given one.
    pub(crate) fn new<'a>(ids: impl IntoIterator<Item = &'a str>) -> Self {
        Self {
            assigned: HashMap::new(),
            taken: ids
                .into_iter()
                .filter(|id| is_mistral_id(id))
                .map(str::to_owned)
                .collect(),
        }
    }

    pub(crate) fn map(&mut self, id: &str) -> String {
        if is_mistral_id(id) {
            return id.to_owned();
        }
        if let Some(assigned) = self.assigned.get(id) {
            return assigned.clone();
        }
        let mut attempt = 0_u64;
        let free = loop {
            let candidate = nine_characters(id, attempt);
            if self.taken.insert(candidate.clone()) {
                break candidate;
            }
            attempt += 1;
        };
        self.assigned.insert(id.to_owned(), free.clone());
        free
    }

    /// Writes every tool-call id in a Chat Completions `body` as Mistral takes
    /// it, a call's and its result's alike. Whether any had to change.
    pub(crate) fn rewrite(body: &mut Value) -> bool {
        let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) else {
            return false;
        };
        let mut ids = Self::new(messages.iter().flat_map(|message| {
            message["tool_calls"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|call| call["id"].as_str())
                .chain(message["tool_call_id"].as_str())
        }));
        let mut changed = false;
        let mut write = |id: Option<&mut Value>| {
            if let Some(id) = id
                && let Some(written) = id.as_str().map(|id| ids.map(id))
                && *id != written.as_str()
            {
                *id = written.into();
                changed = true;
            }
        };
        for message in messages {
            for call in message
                .get_mut("tool_calls")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                write(call.get_mut("id"));
            }
            write(message.get_mut("tool_call_id"));
        }
        changed
    }
}

/// Nine letters or digits derived from `id`, others for each `attempt`.
fn nine_characters(id: &str, attempt: u64) -> String {
    const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let digest = Sha256::new()
        .chain_update(attempt.to_be_bytes())
        .chain_update(id.as_bytes())
        .finalize();
    digest
        .iter()
        .take(9)
        .map(|byte| char::from(ALPHABET[usize::from(*byte) % ALPHABET.len()]))
        .collect()
}

/// Whether `model`, with or without a vendor before it, is one of Mistral's,
/// whose API and chat templates take only ids of nine letters or digits.
pub(crate) fn mistral_model(model: &str) -> bool {
    let name = model.rsplit('/').next().unwrap_or(model);
    let name = name.to_ascii_lowercase();
    [
        "mistral",
        "ministral",
        "mixtral",
        "devstral",
        "pixtral",
        "magistral",
        "codestral",
    ]
    .iter()
    .any(|family| name.starts_with(family))
}

/// Whether a server's refusal is over tool-call ids that are not nine letters
/// or digits: a Mistral chat template's "Tool call IDs should be alphanumeric
/// strings with length 9!", or its API's "Tool call id was … but must be a-z,
/// A-Z, 0-9, with a length of 9."
pub(crate) fn refuses_foreign_ids(text: &str) -> bool {
    let lower = text.to_ascii_lowercase().replace('_', " ");
    lower.contains("tool call id")
        && (lower.contains("length 9")
            || lower.contains("length of 9")
            || (lower.contains("alphanumeric") && lower.contains('9')))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        MistralToolIds, is_mistral_id, mistral_model, nine_characters, portable,
        refuses_foreign_ids,
    };

    #[test]
    fn foreign_ids_keep_their_shape_in_the_accepted_characters() {
        assert_eq!(portable("toolu_01AbC-9"), "toolu_01AbC-9");
        assert_eq!(portable("functions.read:0"), "functions_read_0");
        assert_eq!(portable("call 1/ü"), "call_1__");
        assert_eq!(portable(""), "_");
    }

    #[test]
    fn foreign_ids_become_nine_letters_or_digits_each_its_own() {
        let foreign = [
            "call_abc123",
            "toolu_01Xy",
            "functions.read:0",
            "",
            "abc-12345",
            "0123456789",
            "ünïcödé",
        ];
        let kept = ["aB3dE6gH9", "123456789"];
        let mut ids = MistralToolIds::new(foreign.into_iter().chain(kept));
        let mapped = foreign.map(|id| ids.map(id));
        for (id, written) in foreign.iter().zip(&mapped) {
            assert!(is_mistral_id(written), "{id}: {written}");
            assert_eq!(ids.map(id), *written, "{id}");
        }
        for id in kept {
            assert_eq!(ids.map(id), id);
        }
        let distinct: std::collections::HashSet<_> =
            mapped.iter().map(String::as_str).chain(kept).collect();
        assert_eq!(distinct.len(), foreign.len() + kept.len());
        // The next request writes the same chat the same way.
        let mut again = MistralToolIds::new(foreign.into_iter().chain(kept));
        assert_eq!(foreign.map(|id| again.map(id)), mapped);
    }

    #[test]
    fn an_id_already_in_the_request_is_never_given_to_another() {
        let first = nine_characters("call_abc123", 0);
        let second = nine_characters("call_abc123", 1);
        assert_ne!(first, second);
        let mut ids = MistralToolIds::new(["call_abc123", first.as_str()]);
        assert_eq!(ids.map("call_abc123"), second);
        assert_eq!(ids.map(&first), first);
        assert_eq!(ids.map("call_abc123"), second);
    }

    #[test]
    fn a_body_is_rewritten_in_calls_and_results_alike() {
        let mut body = json!({"messages": [
            {"role": "user", "content": "hello"},
            {"role": "assistant", "tool_calls": [{"id": "call_1"}, {"id": "aB3dE6gH9"}]},
            {"role": "tool", "tool_call_id": "call_1", "content": "one"},
            {"role": "tool", "tool_call_id": "aB3dE6gH9", "content": "two"},
        ]});
        assert!(MistralToolIds::rewrite(&mut body));
        let written = body["messages"][1]["tool_calls"][0]["id"].as_str().unwrap();
        assert!(is_mistral_id(written));
        assert_eq!(body["messages"][2]["tool_call_id"], written);
        assert_eq!(body["messages"][1]["tool_calls"][1]["id"], "aB3dE6gH9");
        assert_eq!(body["messages"][3]["tool_call_id"], "aB3dE6gH9");
        assert_eq!(
            body["messages"][0],
            json!({"role": "user", "content": "hello"})
        );
        // Nothing left to change.
        assert!(!MistralToolIds::rewrite(&mut body));
        assert!(!MistralToolIds::rewrite(&mut json!({"input": []})));
    }

    #[test]
    fn mistrals_models_and_refusals_are_known_by_their_words() {
        for model in [
            "mistral-large-4",
            "mistralai/Mistral-7B-Instruct-v0.3",
            "org/team/Devstral-Small",
            "mixtral-8x7b",
            "ministral-8b",
            "pixtral-12b",
            "magistral-small-latest",
            "codestral-latest",
        ] {
            assert!(mistral_model(model), "{model}");
        }
        for model in ["gpt-6.1-sol", "mistralai/voxtral", "llama-3-mistral-merge"] {
            assert!(!mistral_model(model), "{model}");
        }
        for refusal in [
            "Error: Jinja Exception: Tool call IDs should be alphanumeric strings with length 9!",
            "Tool call id was toolu_01 but must be a-z, A-Z, 0-9, with a length of 9.",
            "tool_call_id must be 9 alphanumeric characters",
        ] {
            assert!(refuses_foreign_ids(refusal), "{refusal}");
        }
        for other in [
            "tool call id call_9 has no matching result",
            "maximum context length is 8192 tokens",
        ] {
            assert!(!refuses_foreign_ids(other), "{other}");
        }
    }
}
