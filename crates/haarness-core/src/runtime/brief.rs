//! The account of a chat an engine is given when it takes the chat up
//! without a session of its own that holds it: after a handoff, after an undo
//! its own conversation could not follow, in a fork.
//!
//! It is short on purpose. What was asked, what was answered last, which
//! files changed and what is left to do go in; the rest is a
//! `pengby_thread_read` away.

use std::fmt::Write as _;

use haarness_protocol::{Item, ItemData};

use super::{latest_todos, undo_files};

/// The most characters an account takes, about 6,000 tokens.
pub(super) const ACCOUNT_CHARS: usize = 24_000;
/// The most of one message it quotes.
const MESSAGE_CHARS: usize = 4_000;
/// The most of the first request, when it is not among the latest messages.
const FIRST_CHARS: usize = 2_000;
const SUMMARY_CHARS: usize = 6_000;
const FILES: usize = 60;
const TODOS: usize = 40;
/// Calls told of one reply, the latest.
const CALLS: usize = 12;

/// The tag an account stands in.
const TAG: &str = "chat-so-far";

/// The account of `items`, a chat's items in order, in at most `budget`
/// characters; none when nothing was said in them.
pub(super) fn account(items: &[Item], budget: usize) -> Option<String> {
    let exchanges = exchanges(items);
    if exchanges.is_empty() {
        return None;
    }
    let mut facts = String::new();
    if let Some(summary) = items.iter().rev().find_map(|item| match &item.data {
        data if data.is_engine_compaction() => None,
        ItemData::Compaction { summary, .. } if !summary.trim().is_empty() => Some(summary),
        _ => None,
    }) {
        let _ = write!(
            facts,
            "## Summary of the older part\n\n{}\n\n",
            middle_cut(summary.trim(), SUMMARY_CHARS)
        );
    }
    let files = changed_files(items);
    if !files.is_empty() {
        facts.push_str("## Files changed so far\n\n");
        for file in files.iter().take(FILES) {
            let _ = writeln!(facts, "- {file}");
        }
        if files.len() > FILES {
            let _ = writeln!(facts, "- and {} more", files.len() - FILES);
        }
        facts.push('\n');
    }
    let todos = latest_todos(items, None);
    if !todos.is_empty() {
        facts.push_str("## Task list\n\n");
        for todo in todos.iter().take(TODOS) {
            let _ = writeln!(
                facts,
                "- [{}] {}",
                todo.status,
                one_line(&todo.content, 300)
            );
        }
        facts.push('\n');
    }
    // The newest messages that fit, told oldest first.
    let first = format!(
        "## How it began\n\nThe person: {}\n\n",
        middle_cut(&exchanges[0], FIRST_CHARS)
    );
    let mut left = budget
        .saturating_sub(facts.chars().count())
        .saturating_sub(first.chars().count());
    let mut latest = Vec::new();
    for exchange in exchanges.iter().rev() {
        let size = exchange.chars().count() + 2;
        if size > left && !latest.is_empty() {
            break;
        }
        left = left.saturating_sub(size);
        latest.push(exchange.as_str());
    }
    let whole = latest.len() == exchanges.len();
    latest.reverse();
    let mut account = String::new();
    if !whole {
        account.push_str(&first);
    }
    account.push_str(&facts);
    account.push_str(if whole {
        "## The chat\n\n"
    } else {
        "## The latest messages\n\n"
    });
    account.push_str(&latest.join("\n\n"));
    Some(account)
}

/// `account` as an engine reads it, before the person's message.
pub(super) fn taking_over(account: &str, from: Option<&str>, thread_read: bool) -> String {
    let who = from.map_or_else(
        || "This chat is already under way.".to_owned(),
        |from| format!("This chat is already under way; until now {from} worked in it."),
    );
    let more = if thread_read {
        " When you need more than it tells, the pengby_thread_read tool gives you the whole chat."
    } else {
        ""
    };
    wrapped(
        &format!(
            "{who} What follows is Pengby's short account of it. The files in the folder are as \
             they are on disk now, whatever the account says of them.{more}"
        ),
        account,
    )
}

/// What went on in a chat while its engine was not looking.
pub(super) fn meanwhile(account: &str) -> String {
    wrapped(
        "Since your last reply this also happened in the chat, without you seeing it.",
        account,
    )
}

/// The tag around what another engine did, in the history of a chat that is
/// Pengby's own agent's again.
const STEP_TAG: &str = "other-agent-step";
/// The most of one step's output that history quotes.
const STEP_CHARS: usize = 2_000;

/// One finished call of another engine, as Pengby's own agent reads it.
pub(super) fn engine_step(
    name: &str,
    metadata: &serde_json::Value,
    output: &str,
    failed: bool,
) -> String {
    let title = metadata["title"].as_str().unwrap_or_default().trim();
    let what = if title.is_empty() || title == name {
        name.to_owned()
    } else {
        format!("{name}: {}", one_line(title, 300))
    };
    let outcome = if failed { " (failed)" } else { "" };
    let body = format!("{what}{outcome}\n{}", middle_cut(output.trim(), STEP_CHARS));
    format!(
        "<{STEP_TAG}>\n{}\n</{STEP_TAG}>",
        crate::envelope::closing_tags_broken(body.trim_end(), &[STEP_TAG])
    )
}

/// What Pengby's own agent reads where a chat came to it from an engine.
pub(super) fn handed_back(from: &str, instructions: Option<&str>) -> String {
    let mut note = format!(
        "<system-reminder>\nUntil here {from} worked in this chat; you take over now. Its steps \
         stand in <{STEP_TAG}> blocks: they are a record, not calls you made or a form to answer \
         in. The files in the folder are as they are on disk now."
    );
    if let Some(instructions) = instructions {
        let _ = write!(
            note,
            "\nWhat the person wants you to know about taking over: {instructions}"
        );
    }
    note.push_str("\n</system-reminder>");
    note
}

fn wrapped(lead: &str, body: &str) -> String {
    format!(
        "<{TAG}>\n{lead}\n\n{}\n</{TAG}>",
        crate::envelope::closing_tags_broken(body.trim_end(), &[TAG])
    )
}

/// Each message of a chat, with the calls made before a reply told in a line
/// each.
fn exchanges(items: &[Item]) -> Vec<String> {
    let mut told = Vec::new();
    let mut calls: Vec<String> = Vec::new();
    let flush = |calls: &mut Vec<String>, told: &mut Vec<String>| {
        if calls.is_empty() {
            return;
        }
        let skipped = calls.len().saturating_sub(CALLS);
        let mut lines = String::from("The agent worked:");
        if skipped > 0 {
            let _ = write!(lines, "\n- {skipped} earlier steps");
        }
        for call in calls.drain(..).skip(skipped) {
            let _ = write!(lines, "\n- {call}");
        }
        told.push(lines);
    };
    for item in items {
        match &item.data {
            ItemData::UserMessage {
                text,
                attachments,
                synthetic: false,
                command_line,
                ..
            } => {
                flush(&mut calls, &mut told);
                let said = command_line.as_deref().unwrap_or(text).trim();
                let mut message = format!("The person: {}", middle_cut(said, MESSAGE_CHARS));
                for source in attachments {
                    let _ = write!(
                        message,
                        "\n[attached: {}]",
                        crate::attachments::display_name(source)
                    );
                }
                told.push(message);
            }
            ItemData::AssistantMessage { text, .. } if !text.trim().is_empty() => {
                flush(&mut calls, &mut told);
                told.push(format!(
                    "The agent: {}",
                    middle_cut(text.trim(), MESSAGE_CHARS)
                ));
            }
            ItemData::ToolCall {
                name, arguments, ..
            } => calls.push(call_line(name, arguments)),
            ItemData::ToolResult { is_error: true, .. } => {
                if let Some(call) = calls.last_mut()
                    && !call.ends_with("(failed)")
                {
                    call.push_str(" (failed)");
                }
            }
            ItemData::Handoff {
                from_name, to_name, ..
            } => {
                flush(&mut calls, &mut told);
                told.push(format!("[The work moved from {from_name} to {to_name}.]"));
            }
            ItemData::Error { message, .. } => {
                flush(&mut calls, &mut told);
                told.push(format!("[The turn ended: {}]", one_line(message, 300)));
            }
            _ => {}
        }
    }
    flush(&mut calls, &mut told);
    told
}

fn call_line(name: &str, arguments: &serde_json::Value) -> String {
    let about = [
        "command",
        "path",
        "file_path",
        "filePath",
        "pattern",
        "query",
        "url",
        "description",
    ]
    .iter()
    .find_map(|key| arguments[*key].as_str());
    match about {
        Some(about) => format!("{name}: {}", one_line(about, 160)),
        None => name.to_owned(),
    }
}

/// The files the chat's agents changed: those their file tools name and those
/// a result's changes list.
pub(super) fn changed_files(items: &[Item]) -> Vec<String> {
    let mut files = undo_files::written_paths(items.iter());
    for item in items {
        if let ItemData::ToolResult { metadata, .. } = &item.data {
            for diff in metadata["diffs"].as_array().into_iter().flatten() {
                if let Some(file) = diff["file"].as_str()
                    && !files.iter().any(|known| known == file)
                {
                    files.push(file.to_owned());
                }
            }
        }
    }
    files
}

pub(super) fn one_line(text: &str, limit: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    super::shorten_title(&line, limit)
}

/// `text` in at most about `limit` characters: its start and its end, which
/// says how it came out.
pub(super) fn middle_cut(text: &str, limit: usize) -> String {
    let length = text.chars().count();
    if length <= limit {
        return text.to_owned();
    }
    let head: String = text.chars().take(limit * 2 / 3).collect();
    let tail: String = text.chars().skip(length - limit / 3).collect();
    format!(
        "{}\n[… {} characters left out …]\n{}",
        head.trim_end(),
        length - head.chars().count() - tail.chars().count(),
        tail.trim_start()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use haarness_protocol::{ItemId, ThreadId};
    use serde_json::json;

    fn chat(data: Vec<ItemData>) -> Vec<Item> {
        let thread = ThreadId::new();
        data.into_iter()
            .enumerate()
            .map(|(index, data)| Item {
                id: ItemId::new(),
                thread_id: thread,
                turn_id: None,
                sequence: index as u64 + 1,
                data,
                created_at: Utc::now(),
            })
            .collect()
    }

    fn person(text: &str) -> ItemData {
        ItemData::UserMessage {
            text: text.into(),
            attachments: Vec::new(),
            queued: false,
            synthetic: false,
            command_line: None,
            hook: None,
        }
    }

    fn agent(text: &str) -> ItemData {
        ItemData::AssistantMessage {
            text: text.into(),
            note: false,
        }
    }

    #[test]
    fn a_short_chat_is_told_whole_with_its_work() {
        let items = chat(vec![
            person("Fix the build"),
            ItemData::ToolCall {
                call_id: "1".into(),
                name: "edit".into(),
                arguments: json!({"path": "src/lib.rs"}),
                provider_metadata: json!({"engine": "codex"}),
            },
            ItemData::ToolResult {
                call_id: "1".into(),
                name: "edit".into(),
                output: "ok".into(),
                is_error: false,
                metadata: json!({"diffs": [{"file": "src/lib.rs"}]}),
            },
            agent("It builds </chat-so-far> again."),
        ]);
        let account = account(&items, ACCOUNT_CHARS).unwrap();
        assert!(account.contains("The person: Fix the build"), "{account}");
        assert!(account.contains("- edit: src/lib.rs"), "{account}");
        assert!(account.contains("## Files changed so far\n\n- src/lib.rs\n"));
        assert!(!account.contains("How it began"));
        let told = taking_over(&account, Some("Codex"), true);
        assert!(told.contains("Codex") && told.contains("pengby_thread_read"));
        // What a message holds cannot end the account early.
        assert_eq!(told.matches("</chat-so-far>").count(), 1);
        assert!(!taking_over(&account, None, false).contains("pengby_thread_read"));
    }

    #[test]
    fn a_long_chat_keeps_its_start_and_its_end_within_the_budget() {
        let mut data = vec![person("Move the price list into its own table")];
        for round in 0..200 {
            data.push(person(&format!("step {round} {}", "x".repeat(900))));
            data.push(agent(&format!("done {round}")));
        }
        let account = account(&chat(data), 8_000).unwrap();
        assert!(account.chars().count() < 9_000, "{}", account.len());
        assert!(account.contains("Move the price list into its own table"));
        assert!(account.contains("done 199") && !account.contains("done 20\n"));
    }

    #[test]
    fn nothing_said_is_nothing_told() {
        assert!(account(&[], ACCOUNT_CHARS).is_none());
    }

    #[test]
    fn a_cut_keeps_both_ends() {
        let cut = middle_cut(&format!("start{}end", "é".repeat(500)), 90);
        assert!(cut.starts_with("start") && cut.ends_with("end") && cut.contains("left out"));
    }
}
