//! What `pengby run --format json` writes on stdout, one JSON object a line:
//! each reply, thought, tool call and tool result of the run as it is kept in
//! the chat, and a last `result` line that says how the run ended and what it
//! used. All of it is read from the chat's own records, so it is the same
//! whatever provider ran the model.

use chrono::{DateTime, Utc};
use haarness_protocol::{
    Item, ItemData, StopReason, ThreadId, TurnId, TurnStatus, UsageBillingKind,
};
use serde_json::{Value, json};

/// The line for `item`; `None` when the run prints none for it. Reasoning is
/// printed only with `thinking`.
pub(crate) fn line(item: &Item, thinking: bool) -> Option<Value> {
    let mut line = match &item.data {
        ItemData::AssistantMessage { text, note } => {
            let mut line = json!({"type": "assistant", "text": text});
            if *note {
                line["note"] = json!(true);
            }
            line
        }
        ItemData::Reasoning { text, .. } if thinking => json!({"type": "reasoning", "text": text}),
        ItemData::ToolCall {
            call_id,
            name,
            arguments,
            ..
        } => json!({"type": "tool_call", "callID": call_id, "tool": name, "input": arguments}),
        ItemData::ToolResult {
            call_id,
            name,
            output,
            is_error,
            ..
        } => json!({
            "type": "tool_result",
            "callID": call_id,
            "tool": name,
            "status": if *is_error { "error" } else { "completed" },
            "output": output,
        }),
        _ => return None,
    };
    line["threadID"] = json!(item.thread_id);
    line["turnID"] = json!(item.turn_id);
    Some(line)
}

/// What a run has started so far, for its last line: filled in as it goes,
/// so a run that fails or is stopped half way says as much as is known.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Started {
    pub(crate) chat: Option<ThreadId>,
    pub(crate) turn: Option<TurnId>,
    /// When its turn or workflow began, by the server's clock. What the
    /// chat's requests used before is not the run's.
    pub(crate) at: Option<DateTime<Utc>>,
}

/// How a run ended.
#[derive(Debug, Clone, Copy)]
pub(crate) enum End<'a> {
    /// It went through, `refused` requests that needed a person aside.
    Completed {
        refused: u32,
    },
    Failed(&'a str),
    /// Ctrl-C, or a signal.
    Interrupted,
}

/// What model requests used. Every input token counts in `input`, those read
/// from or written to a prompt cache too.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Totals {
    requests: u64,
    input: u64,
    cache_read: u64,
    cache_write: u64,
    output: u64,
    cost: f64,
    /// A request nobody knows the price of.
    unpriced: bool,
}

impl Totals {
    fn add(&mut self, data: &ItemData) {
        let ItemData::Usage {
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
            cost_usd,
            billing_kind,
            ..
        } = data
        else {
            return;
        };
        self.requests += 1;
        self.input = self.input.saturating_add(*input_tokens);
        self.output = self.output.saturating_add(*output_tokens);
        self.cache_read = self.cache_read.saturating_add(*cache_read_tokens);
        self.cache_write = self.cache_write.saturating_add(*cache_write_tokens);
        match (billing_kind.unwrap_or_default(), cost_usd) {
            (UsageBillingKind::ApiMetered, Some(cost)) => self.cost += cost,
            // A plan covers it, so it adds nothing: as a model of such a
            // plan, whose catalog price is nought, always did.
            (UsageBillingKind::Subscription, _) => {}
            _ => self.unpriced = true,
        }
    }
}

/// Why the run stopped: what its last request says, unless the run ended
/// otherwise than that request did.
fn stop_reason(end: End<'_>, last: Option<StopReason>, stopped: bool) -> &'static str {
    match end {
        End::Interrupted => "interrupted",
        End::Failed(_) if stopped => "interrupted",
        End::Failed(_) if last == Some(StopReason::OutputLimit) => "output_limit",
        End::Failed(_) => "error",
        End::Completed { .. } => "end_turn",
    }
}

fn result(
    started: Started,
    end: End<'_>,
    last: Option<StopReason>,
    stopped: bool,
    totals: Option<Totals>,
) -> Value {
    let reason = stop_reason(end, last, stopped);
    let mut line = json!({
        "type": "result",
        "status": match end {
            End::Completed { .. } => "completed",
            _ if reason == "interrupted" => "interrupted",
            _ => "failed",
        },
        "stop_reason": reason,
        "session_id": started.chat,
        "threadID": started.chat,
        "turnID": started.turn,
        "requests": totals.map(|totals| totals.requests),
        "usage": totals.map(|totals| json!({
            "input_tokens": totals.input,
            "cache_read_tokens": totals.cache_read,
            "cache_write_tokens": totals.cache_write,
            "output_tokens": totals.output,
        })),
        "cost_usd": totals
            .filter(|totals| totals.requests > 0 && !totals.unpriced)
            .map(|totals| totals.cost),
    });
    match end {
        End::Completed { refused } if refused > 0 => line["refused"] = json!(refused),
        End::Failed(message) => line["message"] = json!(message),
        _ => {}
    }
    line
}

/// The last line of a run: how it ended, and what its chat and the agents
/// working under it used since it `started`. What the server cannot say any
/// more is null.
pub(crate) async fn last_line(
    client: Option<&haarness_tui::api::ApiClient>,
    started: Started,
    end: End<'_>,
) -> Value {
    let (Some(client), Some(chat)) = (client, started.chat) else {
        return result(started, end, None, false, Some(Totals::default()));
    };
    let Some(since) = started.at else {
        return result(started, end, None, false, Some(Totals::default()));
    };
    let stopped = match started.turn {
        Some(turn) => client
            .turn(turn)
            .await
            .is_ok_and(|turn| turn.status == TurnStatus::Interrupted),
        None => false,
    };
    let used = async {
        let threads = client.threads_including_archived().await?;
        let mut totals = Totals::default();
        let mut last = None;
        for thread in super::run_tree(chat, &threads) {
            for item in client.items(thread).await? {
                if item.created_at < since {
                    continue;
                }
                totals.add(&item.data);
                if thread == chat
                    && let ItemData::Usage { stop_reason, .. } = item.data
                {
                    last = stop_reason;
                }
            }
        }
        anyhow::Ok((totals, last))
    }
    .await;
    match used {
        Ok((totals, last)) => result(started, end, last, stopped, Some(totals)),
        Err(_) => result(started, end, None, stopped, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haarness_protocol::ItemId;

    fn item(data: Value) -> Item {
        Item {
            id: ItemId::new(),
            thread_id: ThreadId::new(),
            turn_id: Some(TurnId::new()),
            sequence: 1,
            data: serde_json::from_value(data).unwrap(),
            created_at: Utc::now(),
        }
    }

    fn usage(data: Value) -> ItemData {
        let mut usage = json!({"type": "usage", "input_tokens": 100, "output_tokens": 7,
            "cache_read_tokens": 80, "cache_write_tokens": 5, "cost_usd": 0.25});
        for (key, value) in data.as_object().unwrap() {
            usage[key] = value.clone();
        }
        serde_json::from_value(usage).unwrap()
    }

    #[test]
    fn each_step_of_a_run_is_a_line_and_a_reply_reads_as_it_always_did() {
        let reply = item(json!({"type": "assistant_message", "text": "done"}));
        assert_eq!(
            line(&reply, false).unwrap(),
            json!({"type": "assistant", "threadID": reply.thread_id, "turnID": reply.turn_id,
                "text": "done"})
        );
        let note = item(json!({"type": "assistant_message", "text": "looking", "note": true}));
        assert_eq!(line(&note, false).unwrap()["note"], true);
        let thought = item(json!({"type": "reasoning", "text": "hm"}));
        assert!(line(&thought, false).is_none());
        assert_eq!(line(&thought, true).unwrap()["type"], "reasoning");

        let call = item(json!({"type": "tool_call", "call_id": "c1", "name": "read",
            "arguments": {"path": "a.txt"}}));
        assert_eq!(
            line(&call, false).unwrap(),
            json!({"type": "tool_call", "threadID": call.thread_id, "turnID": call.turn_id,
                "callID": "c1", "tool": "read", "input": {"path": "a.txt"}})
        );
        for (is_error, status) in [(false, "completed"), (true, "error")] {
            let result = item(
                json!({"type": "tool_result", "call_id": "c1", "name": "read",
                "output": "text", "is_error": is_error}),
            );
            assert_eq!(
                line(&result, false).unwrap(),
                json!({"type": "tool_result", "threadID": result.thread_id,
                    "turnID": result.turn_id, "callID": "c1", "tool": "read",
                    "status": status, "output": "text"})
            );
        }
        let used = item(serde_json::to_value(usage(json!({}))).unwrap());
        assert!(line(&used, true).is_none());
    }

    #[test]
    fn the_last_line_adds_the_requests_up_and_knows_a_cost_only_when_all_are_priced() {
        let started = Started {
            chat: Some(ThreadId::new()),
            turn: Some(TurnId::new()),
            at: Some(Utc::now()),
        };
        let mut totals = Totals::default();
        totals.add(&usage(json!({})));
        totals.add(&usage(json!({"cost_usd": 0.5})));
        let completed = End::Completed { refused: 0 };
        assert_eq!(
            result(
                started,
                completed,
                Some(StopReason::EndTurn),
                false,
                Some(totals)
            ),
            json!({
                "type": "result", "status": "completed", "stop_reason": "end_turn",
                "session_id": started.chat, "threadID": started.chat, "turnID": started.turn,
                "requests": 2,
                "usage": {"input_tokens": 200, "cache_read_tokens": 160,
                    "cache_write_tokens": 10, "output_tokens": 14},
                "cost_usd": 0.75,
            })
        );
        for unpriced in [
            json!({"cost_usd": null}),
            json!({"billing_kind": UsageBillingKind::Unknown}),
        ] {
            let mut totals = totals;
            totals.add(&usage(unpriced));
            let line = result(started, completed, None, false, Some(totals));
            assert_eq!(line["cost_usd"], Value::Null);
            assert_eq!(line["requests"], 3);
        }
        // What a plan covers costs nothing more.
        let mut covered = totals;
        covered.add(&usage(
            json!({"billing_kind": UsageBillingKind::Subscription, "cost_usd": 9.0}),
        ));
        let line = result(started, completed, None, false, Some(covered));
        assert_eq!(
            (&line["requests"], &line["cost_usd"]),
            (&json!(3), &json!(0.75))
        );
        // Nothing was asked of a model, or nobody can say what was.
        let line = result(started, completed, None, false, Some(Totals::default()));
        assert_eq!(
            (&line["usage"]["input_tokens"], &line["cost_usd"]),
            (&json!(0), &Value::Null)
        );
        let line = result(started, completed, None, false, None);
        assert_eq!(line["usage"], Value::Null);
        let refused = End::Completed { refused: 2 };
        assert_eq!(result(started, refused, None, false, None)["refused"], 2);
    }

    #[test]
    fn the_last_line_says_why_a_run_stopped() {
        let ended = |end, last, stopped| {
            let line = result(Started::default(), end, last, stopped, None);
            (
                line["status"].as_str().unwrap().to_owned(),
                line["stop_reason"].as_str().unwrap().to_owned(),
            )
        };
        let pair = |status: &str, reason: &str| (status.to_owned(), reason.to_owned());
        let failed = End::Failed("it broke");
        assert_eq!(
            ended(failed, Some(StopReason::OutputLimit), false),
            pair("failed", "output_limit")
        );
        assert_eq!(
            ended(failed, Some(StopReason::ToolCalls), false),
            pair("failed", "error")
        );
        assert_eq!(
            ended(failed, None, true),
            pair("interrupted", "interrupted")
        );
        assert_eq!(
            ended(End::Interrupted, Some(StopReason::ToolCalls), false),
            pair("interrupted", "interrupted")
        );
        assert_eq!(
            result(Started::default(), failed, None, false, None)["message"],
            "it broke"
        );
    }
}
