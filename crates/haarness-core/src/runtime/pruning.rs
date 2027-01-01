//! Clearing old tool output from what the model is sent.
//!
//! A long chat carries every file it read and every log it printed in each
//! request. Once enough of that is old, a pass marks the results
//! ([`haarness_protocol::tokens::CLEARED`]) and requests show a line in place
//! of each one's output. The chat's record keeps the output: clients show it,
//! and the model reads it back with `history_read`.
//!
//! A pass changes what was already sent, so the provider reads the chat anew
//! from the first result it clears. It therefore waits until there is enough
//! to clear, takes all of it at once, oldest first, and leaves the chat alone
//! for as long as the provider keeps its prompt cache, unless much more has
//! gathered by then. The marks are stored, so every later request, and one
//! after a restart, shows the same.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::Duration,
};

use chrono::{DateTime, Utc};
use haarness_protocol::{
    Item, ItemData, ItemId,
    tokens::{OutputCut, Tokenizer, cleared_at, cleared_note},
};
use serde_json::Value;

use super::undo_files::written_paths;
use crate::permissions::resolve_permission_path;

/// The person's newest messages whose turns keep every output.
const TURNS_KEPT: usize = 2;
/// Tokens of the newest tool results that stay, whatever turn they are of.
const NEWEST_KEPT: u64 = 40_000;
/// A pass clears more tokens than this, or nothing.
const WORTH_A_PASS: u64 = 20_000;
/// The same while the provider may still keep what the last pass left.
const WORTH_A_PASS_SOON: u64 = 40_000;
/// An output this short says as much as the line in its place.
const SHORT: usize = 200;

/// What one pass clears: results, oldest first, and about how many tokens
/// that saves each request.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Pass {
    pub items: Vec<ItemId>,
    pub tokens: u64,
}

/// The pass due at `now` for the chat `items`, of which the model is sent
/// `visible`; `None` while there is too little to clear. `cached_for` is how
/// long the provider keeps a prompt.
pub(super) fn due(
    items: &[Item],
    visible: &[&Item],
    workspace: &Path,
    tokenizer: Tokenizer,
    cached_for: Duration,
    now: DateTime<Utc>,
) -> Option<Pass> {
    // Everything from the first of the newest turns on stays.
    let recent = visible
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, item)| {
            matches!(
                item.data,
                ItemData::UserMessage {
                    synthetic: false,
                    queued: false,
                    ..
                }
            )
        })
        .nth(TURNS_KEPT - 1)
        .map(|(index, _)| index)?;
    let cut = OutputCut::of(items);
    // Newest first: each result older than all that stays, with what
    // clearing it saves.
    let mut old = Vec::new();
    let mut newer = 0_u64;
    for (index, item) in visible.iter().enumerate().rev() {
        let ItemData::ToolResult {
            call_id,
            name,
            output,
            metadata,
            ..
        } = &item.data
        else {
            continue;
        };
        let size = tokenizer.shown(item, cut);
        let kept = index >= recent || newer < NEWEST_KEPT;
        newer = newer.saturating_add(size);
        if kept
            || cleared_at(&item.data).is_some()
            // Told as the words of another engine, which has its own record.
            || metadata.get("engine").is_some()
            || output.chars().nth(SHORT).is_none()
        {
            continue;
        }
        let note = tokenizer.text(&cleared_note(item.sequence, name, output));
        old.push((
            item.id,
            call_id.as_str(),
            name.as_str(),
            size.saturating_sub(note),
        ));
    }
    let last = visible
        .iter()
        .filter_map(|item| cleared_at(&item.data))
        .max();
    let soon = last.is_some_and(|at| {
        u128::try_from(now.timestamp_millis().saturating_sub(at))
            .is_ok_and(|passed| passed < cached_for.as_millis())
    });
    let minimum = if soon {
        WORTH_A_PASS_SOON
    } else {
        WORTH_A_PASS
    };
    if old.iter().map(|(.., tokens)| tokens).sum::<u64>() <= minimum {
        return None;
    }

    let arguments: HashMap<&str, &Value> = visible
        .iter()
        .filter_map(|item| match &item.data {
            ItemData::ToolCall {
                call_id, arguments, ..
            } => Some((call_id.as_str(), arguments)),
            _ => None,
        })
        .collect();
    let written: HashSet<PathBuf> = written_paths(items.iter())
        .iter()
        .map(|path| resolve_permission_path(workspace, path))
        .collect();
    let mut pass = Pass::default();
    for (id, call_id, name, tokens) in old.into_iter().rev() {
        let asked = arguments.get(call_id).copied().unwrap_or(&Value::Null);
        if !stays(name, asked, workspace, &written) {
            pass.items.push(id);
            pass.tokens = pass.tokens.saturating_add(tokens);
        }
    }
    (pass.tokens > minimum).then_some(pass)
}

/// Whether the result of a call stays however old it is: instructions and
/// answers the work still follows, and a file the chat went on to change,
/// which the model may compare with. A batch stays for any such call in it.
fn stays(name: &str, arguments: &Value, workspace: &Path, written: &HashSet<PathBuf>) -> bool {
    match name.strip_prefix("functions.").unwrap_or(name) {
        "skill" | "question" | crate::LOAD_TOOL_NAME => true,
        "read" => ["path", "file_path", "filePath"]
            .iter()
            .filter_map(|key| arguments.get(key)?.as_str())
            .any(|path| written.contains(&resolve_permission_path(workspace, path))),
        "batch" => arguments
            .get("tool_calls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .any(|call| {
                call["tool"]
                    .as_str()
                    .is_some_and(|name| stays(name, &call["parameters"], workspace, written))
            }),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haarness_protocol::{ThreadId, TurnId, tokens::CLEARED};
    use serde_json::json;

    const CACHED: Duration = Duration::from_secs(300);

    /// A chat built message by message, each item a second after the last.
    #[derive(Default)]
    struct Chat(Vec<Item>);

    impl Chat {
        fn add(&mut self, data: ItemData) -> ItemId {
            let sequence = self.0.len() as u64 + 1;
            let id = ItemId::new();
            self.0.push(Item {
                id,
                thread_id: ThreadId::new(),
                turn_id: Some(TurnId(uuid::Uuid::nil())),
                sequence,
                data,
                created_at: at(sequence),
            });
            id
        }

        fn asks(&mut self, synthetic: bool) {
            self.add(ItemData::UserMessage {
                text: "go on".into(),
                attachments: Vec::new(),
                queued: false,
                synthetic,
                command_line: None,
                hook: None,
            });
        }

        /// A call answered with about `tokens` tokens; the result's id.
        fn runs(&mut self, name: &str, arguments: Value, tokens: usize) -> ItemId {
            let call_id = format!("call-{}", self.0.len());
            self.add(ItemData::ToolCall {
                call_id: call_id.clone(),
                name: name.into(),
                arguments,
                provider_metadata: Value::Null,
            });
            self.add(ItemData::ToolResult {
                call_id,
                name: name.into(),
                // A little over a token a line for every tokenizer.
                output: "a1\n".repeat(tokens),
                is_error: false,
                metadata: Value::Null,
            })
        }

        fn due(&self, now: DateTime<Utc>) -> Option<Pass> {
            due(
                &self.0,
                &self.0.iter().collect::<Vec<_>>(),
                Path::new("/project"),
                Tokenizer::Claude,
                CACHED,
                now,
            )
        }

        fn clear(&mut self, pass: &Pass, now: DateTime<Utc>) {
            for item in &mut self.0 {
                if let ItemData::ToolResult { metadata, .. } = &mut item.data
                    && pass.items.contains(&item.id)
                {
                    *metadata = json!({ CLEARED: now.timestamp_millis() });
                }
            }
        }
    }

    fn at(second: u64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + i64::try_from(second).unwrap(), 0).unwrap()
    }

    fn lines(tokens: usize) -> usize {
        // What `runs` counts as for the tokenizer of these tests.
        let one = Tokenizer::Claude.text(&"a1\n".repeat(1_000));
        tokens * 1_000 / usize::try_from(one).unwrap()
    }

    #[test]
    fn the_newest_turns_and_the_newest_outputs_stay() {
        let mut chat = Chat::default();
        chat.asks(false);
        let first = chat.runs("bash", json!({"command": "a"}), lines(15_000));
        let second = chat.runs("bash", json!({"command": "b"}), lines(15_000));
        // Forty thousand tokens of newer results, in the turn after.
        chat.asks(false);
        chat.runs("bash", json!({"command": "c"}), lines(41_000));
        assert_eq!(chat.due(at(900)), None, "only two turns");
        // What Pengby asks by itself opens no turn of the person's.
        chat.asks(true);
        assert_eq!(chat.due(at(900)), None);
        chat.asks(false);
        let pass = chat.due(at(900)).unwrap();
        assert_eq!(pass.items, [first, second], "oldest first");
        assert!((28_000..32_000).contains(&pass.tokens), "{}", pass.tokens);

        // The same chat with little after them: they are the newest.
        let mut chat = Chat::default();
        chat.asks(false);
        chat.runs("bash", json!({"command": "a"}), lines(39_000));
        chat.asks(false);
        chat.asks(false);
        assert_eq!(chat.due(at(900)), None);
    }

    /// A chat of old results of `sizes`, behind a turn of enough newer ones.
    fn aged(sizes: &[usize]) -> (Chat, Vec<ItemId>) {
        let mut chat = Chat::default();
        chat.asks(false);
        let old = sizes
            .iter()
            .map(|size| chat.runs("bash", json!({"command": "a"}), lines(*size)))
            .collect();
        chat.asks(false);
        chat.runs("bash", json!({"command": "new"}), lines(41_000));
        chat.asks(false);
        (chat, old)
    }

    #[test]
    fn a_pass_waits_for_enough_and_then_for_the_cache_to_run_out() {
        assert_eq!(aged(&[19_000]).0.due(at(900)), None);
        let (mut chat, old) = aged(&[21_000]);
        let pass = chat.due(at(900)).unwrap();
        assert_eq!(pass.items, old);
        chat.clear(&pass, at(900));
        assert_eq!(chat.due(at(900)), None, "nothing is cleared twice");

        // The next turns bring enough for another pass, too soon.
        chat.asks(false);
        chat.asks(false);
        assert_eq!(chat.due(at(1_199)), None, "newest results stay");
        chat.runs("bash", json!({"command": "newer"}), lines(41_000));
        chat.asks(false);
        chat.asks(false);
        // 41,000 old tokens are more than waits for the cache.
        assert!(chat.due(at(1_199)).is_some());

        let (mut waiting, old) = aged(&[500, 30_000]);
        waiting.clear(
            &Pass {
                items: vec![old[0]],
                tokens: 0,
            },
            at(900),
        );
        assert_eq!(waiting.due(at(1_199)), None, "within the cache's time");
        assert_eq!(waiting.due(at(1_200)).unwrap().items, [old[1]]);
    }

    #[test]
    fn answers_the_work_still_follows_stay() {
        let mut chat = Chat::default();
        chat.asks(false);
        let big = lines(25_000);
        let other = chat.runs("read", json!({"path": "src/other.rs"}), big);
        chat.runs("read", json!({"path": "./src/../src/main.rs"}), big);
        chat.runs("skill", json!({"name": "pdf"}), big);
        chat.runs("question", json!({"prompt": "?"}), big);
        chat.runs(crate::LOAD_TOOL_NAME, json!({"names": ["x"]}), big);
        chat.runs(
            "batch",
            json!({"tool_calls": [
                {"tool": "glob", "parameters": {"pattern": "*"}},
                {"tool": "read", "parameters": {"path": "/project/src/main.rs"}},
            ]}),
            big,
        );
        let batch = chat.runs(
            "batch",
            json!({"tool_calls": [{"tool": "read", "parameters": {"path": "src/other.rs"}}]}),
            big,
        );
        chat.runs("bash", json!({"command": "true"}), 60);
        chat.asks(false);
        chat.runs(
            "edit",
            json!({"path": "src/main.rs", "old": "a", "new": "b"}),
            1,
        );
        chat.runs("bash", json!({"command": "new"}), lines(41_000));
        chat.asks(false);
        assert_eq!(chat.due(at(900)).unwrap().items, [other, batch]);
    }
}
