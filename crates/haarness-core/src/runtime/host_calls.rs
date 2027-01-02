//! An engine's calls to Pengby's tools, told in two places.
//!
//! The engine lists a call among its events, under an id of its own, and makes
//! it at Pengby's MCP server, which learns only the tool and its arguments.
//! What Pengby shows of the call (its card, the agent it starts, its images)
//! belongs to the id, so the two are brought together here.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use parking_lot::Mutex;
use serde_json::Value;
use tokio::{sync::Notify, time::Instant};

use crate::HostCall;

/// How long a call waits for the engine to tell of it. Both come at about the
/// same time, by ways of their own.
const ANNOUNCEMENT_WAIT: Duration = Duration::from_secs(1);

/// The calls of one turn that have not ended.
pub(super) struct HostCalls {
    open: Mutex<Vec<Announced>>,
    arrived: Notify,
    /// Cleared by the first call nothing was told of in time: an engine that
    /// keeps its calls to itself is not waited for each time.
    worth_waiting: AtomicBool,
}

struct Announced {
    call_id: String,
    tool: String,
    input: Value,
    /// A call at the MCP server already goes by this one.
    claimed: bool,
    /// What Pengby knows of how it went.
    metadata: Value,
}

impl HostCalls {
    pub(super) fn new() -> Self {
        Self {
            open: Mutex::new(Vec::new()),
            arrived: Notify::new(),
            worth_waiting: AtomicBool::new(true),
        }
    }

    /// The engine tells of a call it makes.
    pub(super) fn announce(&self, call_id: &str, tool: &str, input: &Value) {
        self.open.lock().push(Announced {
            call_id: call_id.to_owned(),
            tool: tool.to_owned(),
            input: input.clone(),
            claimed: false,
            metadata: Value::Null,
        });
        self.arrived.notify_waiters();
    }

    /// The engine's id for the call it `made`, or `None` when it tells of
    /// none that could be it.
    pub(super) async fn claim(&self, made: &HostCall) -> Option<String> {
        let until = Instant::now() + ANNOUNCEMENT_WAIT;
        loop {
            let arrived = self.arrived.notified();
            tokio::pin!(arrived);
            arrived.as_mut().enable();
            if let Some(call_id) = self.take(made, false) {
                return Some(call_id);
            }
            if !self.worth_waiting.load(Ordering::Relaxed)
                || tokio::time::timeout_at(until, arrived).await.is_err()
            {
                self.worth_waiting.store(false, Ordering::Relaxed);
                return self.take(made, true);
            }
        }
    }

    /// Takes the open call that is `made`; with `any`, failing that, the
    /// oldest to the same tool.
    fn take(&self, made: &HostCall, any: bool) -> Option<String> {
        let mut open = self.open.lock();
        let candidates = || {
            open.iter()
                .enumerate()
                .filter(|(_, call)| !call.claimed && call.tool == made.tool)
        };
        let index = candidates()
            .find(|(_, call)| call.input == made.arguments)
            .or_else(|| candidates().find(|(_, call)| tells_of(&call.input, &made.arguments)))
            // Some engines tell of a call before its arguments.
            .or_else(|| candidates().find(|(_, call)| any || is_untold(&call.input)))
            .map(|(index, _)| index)?;
        open[index].claimed = true;
        Some(open[index].call_id.clone())
    }

    /// Keeps what Pengby knows of how call `call_id` went until it ends.
    pub(super) fn note(&self, call_id: &str, metadata: Value) {
        if let Some(call) = self
            .open
            .lock()
            .iter_mut()
            .find(|call| call.call_id == call_id)
        {
            call.metadata = metadata;
        }
    }

    /// The engine tells that a call ended: what was noted of it.
    pub(super) fn end(&self, call_id: &str) -> Value {
        let mut open = self.open.lock();
        open.iter()
            .position(|call| call.call_id == call_id)
            .map_or(Value::Null, |index| open.remove(index).metadata)
    }
}

fn is_untold(input: &Value) -> bool {
    input.is_null() || input.as_object().is_some_and(serde_json::Map::is_empty)
}

/// Whether `told`, an engine's account of a call, holds the `made` arguments.
/// An engine may add words of its own for the person, and write a number
/// another way.
fn tells_of(told: &Value, made: &Value) -> bool {
    match (told, made) {
        (Value::Object(told), Value::Object(made)) => made
            .iter()
            .all(|(key, value)| told.get(key).is_some_and(|told| tells_of(told, value))),
        (Value::Array(told), Value::Array(made)) => {
            told.len() == made.len()
                && told
                    .iter()
                    .zip(made)
                    .all(|(told, made)| tells_of(told, made))
        }
        (Value::Number(told), Value::Number(made)) => told.as_f64() == made.as_f64(),
        _ => told == made,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;

    fn made(tool: &str, arguments: Value) -> HostCall {
        HostCall {
            tool: tool.into(),
            arguments,
        }
    }

    #[tokio::test]
    async fn calls_made_together_keep_their_own_ids() {
        let calls = HostCalls::new();
        let codex = json!({"engine": "codex", "prompt": "Read a."});
        let claude = json!({"engine": "claude", "prompt": "Read b."});
        calls.announce("one", "delegate_harness", &codex);
        calls.announce("two", "delegate_harness", &claude);

        let second = calls.claim(&made("delegate_harness", claude)).await;
        let first = calls.claim(&made("delegate_harness", codex)).await;

        assert_eq!(second.as_deref(), Some("two"));
        assert_eq!(first.as_deref(), Some("one"));
        calls.note("two", json!({"childThreadId": "b"}));
        calls.note("one", json!({"childThreadId": "a"}));
        assert_eq!(calls.end("one")["childThreadId"], "a");
        assert_eq!(calls.end("two")["childThreadId"], "b");
        assert_eq!(calls.end("two"), Value::Null);
    }

    #[tokio::test]
    async fn the_same_call_twice_takes_each_id_once() {
        let calls = HostCalls::new();
        let look = json!({"tool": "mcp__docs__find", "arguments": {"count": 2}});
        calls.announce("one", "pengby_mcp_call", &look);
        calls.announce("two", "pengby_mcp_call", &look);

        assert_eq!(
            calls.claim(&made("pengby_mcp_call", look.clone())).await,
            Some("one".into())
        );
        assert_eq!(
            calls.claim(&made("pengby_mcp_call", look)).await,
            Some("two".into())
        );
    }

    #[tokio::test]
    async fn an_engine_may_add_to_what_it_tells() {
        let calls = HostCalls::new();
        calls.announce(
            "one",
            "pengby_skill",
            &json!({"name": "other", "summary": "Load a skill"}),
        );
        calls.announce(
            "two",
            "pengby_skill",
            &json!({"name": "release", "times": 1.0, "summary": "Load a skill"}),
        );

        assert_eq!(
            calls
                .claim(&made(
                    "pengby_skill",
                    json!({"name": "release", "times": 1})
                ))
                .await,
            Some("two".into())
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_waits_to_be_told_of() {
        let calls = Arc::new(HostCalls::new());
        // Another call to the same tool is not taken for this one.
        calls.announce("other", "pengby_skill", &json!({"name": "release"}));
        let waiting = tokio::spawn({
            let calls = Arc::clone(&calls);
            async move {
                calls
                    .claim(&made("pengby_skill", json!({"name": "review"})))
                    .await
            }
        });
        tokio::time::sleep(ANNOUNCEMENT_WAIT / 2).await;
        calls.announce("late", "pengby_skill", &json!({"name": "review"}));

        assert_eq!(waiting.await.unwrap(), Some("late".into()));
    }

    #[tokio::test(start_paused = true)]
    async fn an_engine_that_tells_nothing_is_waited_for_once() {
        let calls = HostCalls::new();
        let call = made("browser_click", json!({"ref": "e1"}));
        let began = Instant::now();
        assert_eq!(calls.claim(&call).await, None);
        assert_eq!(began.elapsed(), ANNOUNCEMENT_WAIT);
        assert_eq!(calls.claim(&call).await, None);
        assert_eq!(began.elapsed(), ANNOUNCEMENT_WAIT);
        // Nor is one whose words for a call cannot be matched.
        calls.announce("one", "browser_click", &json!({"target": "the button"}));
        assert_eq!(calls.claim(&call).await, Some("one".into()));
        assert_eq!(calls.claim(&call).await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_told_before_its_arguments_is_found_at_once() {
        let calls = HostCalls::new();
        let began = Instant::now();
        calls.announce("one", "browser_click", &json!({}));
        assert_eq!(
            calls
                .claim(&made("browser_click", json!({"ref": "e1"})))
                .await,
            Some("one".into())
        );
        assert_eq!(began.elapsed(), Duration::ZERO);
    }
}
