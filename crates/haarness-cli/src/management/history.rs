//! `history_search` and `history_read`: what a chat's agent can look up of
//! its own conversation and of the subagents it started. A compaction
//! replaces earlier messages with a summary and old tool output is cut from
//! requests, but the chat's record keeps all of it; these read that record.
//!
//! No other chat is within reach: `session_manage` reads those.

use super::{core_error, optional_string, required_string};
use anyhow::{Context as _, Result, bail};
use haarness_core::{AgentRuntime, CoreError, ToolContext, ToolOutput};
use haarness_protocol::{Item, ItemData, Thread, ThreadId};
use serde_json::{Value, json};
use std::{borrow::Cow, collections::HashSet, fmt::Write as _};

use super::session_search::{SEARCH_TIME, excerpt, stored_fragment};

/// The most bytes one answer takes.
const ANSWER_BYTES: usize = 46 * 1024;
/// What a match takes in the answer besides its excerpt.
const MATCH_FRAME: usize = 240;
/// An item's text is not begun with less room than this left.
const LEAST_ROOM: usize = 512;
const MOST_MATCHES: u64 = 50;
const MOST_ITEMS: u64 = 100;
const USUAL_COUNT: u64 = 20;

/// Something said, done or returned in a chat.
struct Entry<'a> {
    kind: &'static str,
    tool: Option<&'a str>,
    failed: bool,
    text: Cow<'a, str>,
}

/// What the record says of `item`; nothing for bookkeeping, for the hidden
/// reminders that only repeat what the model is told anew, and for these
/// tools' own calls, which would find themselves.
fn entry(item: &Item) -> Option<Entry<'_>> {
    let plain = |kind, text: &'_ str| Entry {
        kind,
        tool: None,
        failed: false,
        text: Cow::Owned(text.to_owned()),
    };
    Some(match &item.data {
        ItemData::UserMessage {
            text, synthetic, ..
        } => {
            if *synthetic && haarness_core::is_turn_reminder(text) {
                return None;
            }
            plain(
                if *synthetic {
                    "runtime_message"
                } else {
                    "user_message"
                },
                text,
            )
        }
        ItemData::AssistantMessage { text, .. } => plain("assistant_message", text),
        ItemData::Reasoning { text, .. } => plain("reasoning", text),
        ItemData::Compaction { summary, .. } => plain("summary", summary),
        ItemData::Error { message, .. } => plain("error", message),
        ItemData::ToolCall {
            name, arguments, ..
        } if !own(name) => {
            let text = arguments.to_string();
            if gathers(name) && text.contains("history_") {
                return None;
            }
            Entry {
                kind: "tool_call",
                tool: Some(name),
                failed: false,
                text: Cow::Owned(text),
            }
        }
        ItemData::ToolResult {
            name,
            output,
            is_error,
            ..
        } if !(own(name) || gathers(name) && output.contains("history_")) => Entry {
            kind: "tool_result",
            tool: Some(name),
            failed: *is_error,
            text: Cow::Borrowed(output),
        },
        _ => return None,
    })
}

fn own(tool: &str) -> bool {
    matches!(tool, "history_search" | "history_read")
}

/// The tools that call others, these among them.
fn gathers(tool: &str) -> bool {
    matches!(tool, "batch" | "execute" | "workflow")
}

/// The chat `caller` and the subagents below it, itself first and then the
/// most recently active.
async fn family(runtime: &AgentRuntime, caller: ThreadId) -> Result<Vec<Thread>> {
    let mut threads = runtime.list_threads(true).await.map_err(core_error)?;
    let mut within = HashSet::from([caller]);
    // A child can be listed before its parent: go round until none is added.
    loop {
        let before = within.len();
        for thread in &threads {
            if thread.is_subagent
                && thread
                    .parent_id
                    .is_some_and(|parent| within.contains(&parent))
            {
                within.insert(thread.id);
            }
        }
        if within.len() == before {
            break;
        }
    }
    threads.retain(|thread| within.contains(&thread.id));
    threads.sort_by_key(|thread| (thread.id != caller, std::cmp::Reverse(thread.updated_at)));
    if threads.first().is_none_or(|thread| thread.id != caller) {
        threads.insert(0, runtime.get_thread(caller).await.map_err(core_error)?);
    }
    Ok(threads)
}

/// The chat `input` names among `family`, by its id or the start of it.
fn named<'a>(family: &'a [Thread], input: &Value) -> Result<Option<&'a Thread>> {
    let Some(wanted) = optional_string(input, "threadId") else {
        return Ok(None);
    };
    let mut found = family
        .iter()
        .filter(|thread| thread.id.to_string().starts_with(wanted));
    match (found.next(), found.next()) {
        (Some(thread), None) => Ok(Some(thread)),
        (Some(_), Some(_)) => bail!("'{wanted}' is the start of more than one chat's id"),
        (None, _) => bail!(
            "'{wanted}' is neither this chat nor a subagent it started; history covers only those"
        ),
    }
}

/// Whether an undo took `item` back: it is gone for the model, and will be
/// from the record.
fn undone(thread: &Thread, item: &Item) -> bool {
    thread
        .revert
        .as_ref()
        .is_some_and(|revert| item.sequence > revert.sequence)
}

/// The last place at or before `at` where `text` can be cut.
fn char_floor(text: &str, at: usize) -> usize {
    let mut end = at.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}

fn count(input: &Value, most: u64) -> usize {
    let asked = input
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(USUAL_COUNT);
    usize::try_from(asked.clamp(1, most)).unwrap_or(1)
}

pub(super) async fn search(
    runtime: &AgentRuntime,
    input: &Value,
    context: &ToolContext,
) -> Result<Value> {
    let started = tokio::time::Instant::now();
    let needle = required_string(input, "query")?.to_ascii_lowercase();
    let family = family(runtime, context.thread_id).await?;
    let only = named(&family, input)?;
    let after = only
        .and(input.get("after").and_then(Value::as_u64))
        .unwrap_or(0);
    let searched: Vec<&Thread> = only.map_or_else(|| family.iter().collect(), |one| vec![one]);
    let most = count(input, MOST_MATCHES);
    let fragment = stored_fragment(&needle);

    let mut matches = Vec::new();
    let mut size = 0;
    for (position, thread) in searched.iter().enumerate() {
        if context.cancel.is_cancelled() {
            return Err(CoreError::Cancelled.into());
        }
        let mut read = after;
        let mut stopped = started.elapsed() >= SEARCH_TIME;
        if !stopped {
            for item in runtime
                .items_holding(thread.id, fragment)
                .await
                .map_err(core_error)?
            {
                if item.sequence <= after || undone(thread, &item) {
                    continue;
                }
                let Some(entry) = entry(&item) else { continue };
                // ASCII case folding keeps every byte where it was.
                let Some(at) = entry.text.to_ascii_lowercase().find(&needle) else {
                    continue;
                };
                let excerpt = excerpt(&entry.text, at);
                size += excerpt.len() + MATCH_FRAME;
                if matches.len() >= most || size > ANSWER_BYTES {
                    stopped = true;
                    break;
                }
                read = item.sequence;
                let mut hit = json!({
                    "threadId": thread.id,
                    "sequence": item.sequence,
                    "kind": entry.kind,
                    "at": item.created_at,
                    "excerpt": excerpt,
                });
                if let Some(tool) = entry.tool {
                    hit["tool"] = json!(tool);
                }
                matches.push(hit);
            }
        }
        if stopped {
            let left = searched.len() - position - 1;
            let mut note = format!(
                "More may match: search again with \"threadId\": \"{}\", \"after\": {read}",
                thread.id
            );
            if left > 0 {
                let _ = write!(
                    note,
                    ", and each of the {left} subagents not searched yet by its threadId"
                );
            }
            let unsearched: Vec<_> = searched[position + 1..]
                .iter()
                .map(|thread| json!({"threadId": thread.id, "title": thread.title}))
                .collect();
            return Ok(json!({
                "matches": matches,
                "stopped": note,
                "notSearched": unsearched,
            }));
        }
    }
    Ok(json!({
        "matches": matches,
        "searched": {"thisChat": only.is_none_or(|one| one.id == context.thread_id), "subagents": searched.iter().filter(|thread| thread.id != context.thread_id).count()},
    }))
}

/// Items in full, in order, as plain text: a tool's output is easier read
/// than its JSON. A long one is cut where the answer ends and goes on from
/// there.
pub(super) async fn read(
    runtime: &AgentRuntime,
    input: &Value,
    context: &ToolContext,
) -> Result<ToolOutput> {
    let family = family(runtime, context.thread_id).await?;
    let thread = match named(&family, input)? {
        Some(thread) => thread,
        None => family.first().context("this chat is not in the record")?,
    };
    let from = input.get("sequence").and_then(Value::as_u64).unwrap_or(0);
    let mut offset = input
        .get("offset")
        .and_then(Value::as_u64)
        .and_then(|offset| usize::try_from(offset).ok())
        .unwrap_or(0);
    let most = count(input, MOST_ITEMS);
    let items = runtime
        .items(thread.id, from.checked_sub(1).filter(|after| *after > 0))
        .await
        .map_err(core_error)?;

    let mut text = if thread.id == context.thread_id {
        "This chat's record".to_owned()
    } else {
        format!(
            "The record of subagent {} ({})",
            haarness_protocol::clean_chat_title(&thread.title),
            thread.id
        )
    };
    let (mut shown, mut next) = (0, None);
    for item in &items {
        if item.sequence < from || undone(thread, item) {
            continue;
        }
        let Some(entry) = entry(item) else { continue };
        // An offset belongs to the item it was given with.
        let skipped = if item.sequence == from {
            char_floor(&entry.text, std::mem::take(&mut offset))
        } else {
            0
        };
        let rest = &entry.text[skipped..];
        let room = ANSWER_BYTES.saturating_sub(text.len());
        if shown == most || room < LEAST_ROOM.min(rest.len() + MATCH_FRAME) {
            next = Some((item.sequence, skipped));
            break;
        }
        let _ = write!(text, "\n\n[{}] {}", item.sequence, entry.kind);
        if let Some(tool) = entry.tool {
            let _ = write!(text, " {tool}");
        }
        if entry.failed {
            text.push_str(" (failed)");
        }
        let _ = write!(text, " · {}", item.created_at.format("%Y-%m-%d %H:%M:%SZ"));
        if skipped > 0 {
            let _ = write!(text, " · from {skipped}");
        }
        text.push('\n');
        shown += 1;
        let kept = char_floor(rest, ANSWER_BYTES.saturating_sub(text.len()));
        text.push_str(&rest[..kept]);
        if kept < rest.len() {
            next = Some((item.sequence, skipped + kept));
            break;
        }
    }
    let mut metadata = json!({"title": "history_read", "threadId": thread.id, "items": shown});
    if let Some((sequence, offset)) = next {
        metadata["next"] = json!({"sequence": sequence, "offset": offset});
        let _ = write!(
            text,
            "\n\n[There is more: go on with \"sequence\": {sequence}"
        );
        if offset > 0 {
            let _ = write!(text, ", \"offset\": {offset}");
        }
        text.push_str(".]");
    } else if shown == 0 {
        text.push_str("\n\n[Nothing from there on.]");
    } else {
        text.push_str("\n\n[That is all of it.]");
    }
    Ok(ToolOutput { text, metadata })
}

#[cfg(test)]
mod tests {
    use super::*;
    use haarness_core::{EmptyToolRegistry, EventBus, StaticProviderRegistry, ThreadRepository};
    use haarness_protocol::{CreateThreadRequest, TurnId};
    use haarness_store::SqliteStore;
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    struct Record {
        store: Arc<SqliteStore>,
        runtime: AgentRuntime,
    }

    impl Record {
        fn new() -> Self {
            let store = Arc::new(SqliteStore::in_memory().unwrap());
            let runtime = AgentRuntime::new(
                store.clone(),
                Arc::new(StaticProviderRegistry::new(Vec::new())),
                Arc::new(EmptyToolRegistry),
                EventBus::new(8),
            );
            Self { store, runtime }
        }

        async fn chat(
            &self,
            title: &str,
            parent: Option<ThreadId>,
            items: Vec<ItemData>,
        ) -> ThreadId {
            let request = CreateThreadRequest {
                title: Some(title.into()),
                provider: Some("fixture".into()),
                model: Some("fixture-1".into()),
                parent_id: parent,
                ..Default::default()
            };
            let thread = self.store.create_thread(request).await.unwrap();
            self.store
                .append_items(thread.id, None, items)
                .await
                .unwrap();
            thread.id
        }

        fn context(caller: ThreadId) -> ToolContext {
            ToolContext {
                execution: haarness_core::ExecutionSettings::default(),
                thread_id: caller,
                turn_id: TurnId::new(),
                workspace: std::env::temp_dir(),
                authorized_external_paths: Vec::new(),
                yolo: false,
                cancel: CancellationToken::new(),
                invoker: None,
            }
        }

        async fn search(&self, caller: ThreadId, input: Value) -> Result<Value> {
            search(&self.runtime, &input, &Self::context(caller)).await
        }

        async fn read(&self, caller: ThreadId, input: Value) -> Result<ToolOutput> {
            read(&self.runtime, &input, &Self::context(caller)).await
        }
    }

    fn said(text: &str) -> ItemData {
        ItemData::UserMessage {
            text: text.into(),
            attachments: Vec::new(),
            queued: false,
            synthetic: false,
            command_line: None,
            hook: None,
        }
    }

    fn reminder(text: &str) -> ItemData {
        ItemData::UserMessage {
            text: format!("<system-reminder>\nToday's date is now {text}.\n</system-reminder>"),
            attachments: Vec::new(),
            queued: false,
            synthetic: true,
            command_line: None,
            hook: None,
        }
    }

    fn returned(tool: &str, output: &str) -> ItemData {
        ItemData::ToolResult {
            call_id: "call".into(),
            name: tool.into(),
            output: output.into(),
            is_error: false,
            metadata: Value::Null,
        }
    }

    fn called(tool: &str, arguments: Value) -> ItemData {
        ItemData::ToolCall {
            call_id: "call".into(),
            name: tool.into(),
            arguments,
            provider_metadata: Value::Null,
        }
    }

    fn summary(text: &str) -> ItemData {
        ItemData::Compaction {
            summary: text.into(),
            files_touched: Vec::new(),
            outstanding: Vec::new(),
            todo_checkpoint: None,
            tail_start_sequence: None,
            kept_sequences: Vec::new(),
            tool_output_chars: Some(200),
        }
    }

    fn found(result: &Value) -> Vec<(String, String)> {
        result["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|hit| {
                (
                    hit["threadId"].as_str().unwrap().to_owned(),
                    hit["kind"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    /// The build log a compaction cut from the chat, the summary itself and
    /// what a subagent's own subagent found are all there; another chat's
    /// words, reminders and the search's own call are not.
    #[tokio::test]
    async fn a_chat_finds_what_was_summarized_and_what_its_subagents_did() {
        let record = Record::new();
        let chat = record
            .chat(
                "Release",
                None,
                vec![
                    said("Why does the Zebra build fail?"),
                    returned("bash", "linking zebra: undefined symbol"),
                    summary("The zebra build lacked a symbol."),
                    reminder("zebra"),
                    called("history_search", json!({"query": "zebra"})),
                    returned("history_search", "zebra"),
                    called(
                        "batch",
                        json!({"calls": [{"tool": "history_search", "query": "zebra"}]}),
                    ),
                ],
            )
            .await;
        let child = record
            .chat("Look", Some(chat), vec![said("Find zebra users")])
            .await;
        let grandchild = record
            .chat("Deeper", Some(child), vec![returned("grep", "zebra.rs:3")])
            .await;
        let stranger = record
            .chat("Other", None, vec![said("my zebra plans")])
            .await;

        let result = record
            .search(chat, json!({"query": "zebra"}))
            .await
            .unwrap();
        let mut hits = found(&result);
        let of = |id: ThreadId, kind: &str| (id.to_string(), kind.to_owned());
        assert_eq!(
            hits.drain(..3).collect::<Vec<_>>(),
            [
                of(chat, "user_message"),
                of(chat, "tool_result"),
                of(chat, "summary")
            ],
            "its own first, in order"
        );
        hits.sort();
        let mut below = vec![of(child, "user_message"), of(grandchild, "tool_result")];
        below.sort();
        assert_eq!(hits, below);
        assert_eq!(result["searched"]["subagents"], 2);

        // A subagent sees itself and below, never its parent.
        let result = record
            .search(child, json!({"query": "zebra"}))
            .await
            .unwrap();
        assert_eq!(found(&result).len(), 2);
        for (caller, other) in [(child, chat), (chat, stranger)] {
            let input = json!({"query": "zebra", "threadId": other.to_string()});
            let error = record.search(caller, input).await.unwrap_err();
            assert!(error.to_string().contains("neither this chat"), "{error}");
            let input = json!({"threadId": other.to_string()});
            assert!(record.read(caller, input).await.is_err());
        }
    }

    #[tokio::test]
    async fn a_search_that_stops_says_where_to_go_on() {
        let record = Record::new();
        let lines = (0..30)
            .map(|line| said(&format!("needle {line}")))
            .collect();
        let chat = record.chat("Long", None, lines).await;
        let child = record
            .chat("Below", Some(chat), vec![said("needle below")])
            .await;
        let first = record
            .search(chat, json!({"query": "needle", "limit": 20}))
            .await
            .unwrap();
        assert_eq!(found(&first).len(), 20);
        let last = first["matches"][19]["sequence"].as_u64().unwrap();
        assert!(
            first["stopped"]
                .as_str()
                .unwrap()
                .contains(&format!("\"after\": {last}"))
        );
        assert_eq!(first["notSearched"][0]["threadId"], child.to_string());
        let rest = record
            .search(
                chat,
                json!({"query": "needle", "threadId": chat.to_string(), "after": last}),
            )
            .await
            .unwrap();
        assert_eq!(found(&rest).len(), 10);
        assert!(rest.get("stopped").is_none());
    }

    /// Every byte of an output too long for one answer comes back over
    /// several, cut between characters.
    #[tokio::test]
    async fn a_long_output_is_read_in_pieces_that_add_up_to_it() {
        let record = Record::new();
        let output = "línea de salida\n".repeat(8_000);
        let chat = record
            .chat(
                "Long",
                None,
                vec![said("build"), returned("bash", &output), said("thanks")],
            )
            .await;
        let (mut input, mut pieces) = (json!({}), Vec::new());
        loop {
            let answer = record.read(chat, input).await.unwrap();
            assert!(
                answer.text.len() <= ANSWER_BYTES + 200,
                "{}",
                answer.text.len()
            );
            let next = answer.metadata["next"].clone();
            pieces.push(answer.text);
            if next.is_null() {
                break;
            }
            input = next;
        }
        assert!(pieces.len() > 2, "{}", pieces.len());
        let whole: String = pieces
            .iter()
            .filter_map(|piece| {
                let body = piece.split_once("tool_result bash")?.1.split_once('\n')?.1;
                Some(body.split("\n\n[").next().unwrap_or(body))
            })
            .collect();
        assert_eq!(whole, output);
        assert!(pieces[0].contains("user_message") && pieces[0].contains("build"));
        let last = pieces.last().unwrap();
        assert!(
            last.contains("thanks") && last.ends_with("[That is all of it.]"),
            "{last}"
        );
    }

    #[tokio::test]
    async fn reading_starts_at_an_item_and_stops_after_so_many() {
        let record = Record::new();
        let chat = record
            .chat(
                "Chat",
                None,
                vec![said("one"), reminder("x"), said("two"), said("three")],
            )
            .await;
        let answer = record
            .read(chat, json!({"sequence": 2, "limit": 1}))
            .await
            .unwrap();
        assert!(
            answer.text.contains("two") && !answer.text.contains("three"),
            "{}",
            answer.text
        );
        assert!(!answer.text.contains("one") && !answer.text.contains("reminder"));
        assert_eq!(answer.metadata["next"]["sequence"], 4);
        let after = record.read(chat, json!({"sequence": 99})).await.unwrap();
        assert!(
            after.text.contains("Nothing from there on"),
            "{}",
            after.text
        );
    }
}
