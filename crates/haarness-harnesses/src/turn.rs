//! One turn's events, kept honest: every call that starts ends, nothing
//! follows the end, and the end always comes.

use std::sync::Arc;

use parking_lot::Mutex;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::normalize::{ErrorKind, HarnessEvent, HarnessUsage, StopReason};

pub(crate) struct Turn {
    inner: Mutex<Inner>,
    ended: CancellationToken,
}

struct Inner {
    events: mpsc::UnboundedSender<HarnessEvent>,
    /// Calls that started and have not ended: id, tool and title.
    calls: Vec<(String, String, String)>,
    subagents: Vec<String>,
    /// What the engine said since its last call.
    text: String,
    /// The next text is another message, not more of the last one.
    new_message: bool,
    usage: Option<HarnessUsage>,
    session: Option<String>,
    turn_id: Option<String>,
    /// A stop was asked for, so however it ends, it was cancelled.
    stopping: bool,
    ended: bool,
}

impl Turn {
    pub fn start(session: Option<String>) -> (Arc<Self>, mpsc::UnboundedReceiver<HarnessEvent>) {
        let (events, receiver) = mpsc::unbounded_channel();
        let turn = Self {
            inner: Mutex::new(Inner {
                events,
                calls: Vec::new(),
                subagents: Vec::new(),
                text: String::new(),
                new_message: false,
                usage: None,
                session,
                turn_id: None,
                stopping: false,
                ended: false,
            }),
            ended: CancellationToken::new(),
        };
        (Arc::new(turn), receiver)
    }

    /// What the engine says next is a message of its own.
    pub fn start_message(&self) {
        self.inner.lock().new_message = true;
    }

    pub fn emit(&self, mut event: HarnessEvent) {
        let mut inner = self.inner.lock();
        if inner.ended {
            return;
        }
        match &mut event {
            HarnessEvent::SessionReady {
                external_session_id,
                ..
            } => inner.session = Some(external_session_id.clone()),
            HarnessEvent::TextDelta(text) => {
                if text.is_empty() {
                    return;
                }
                if std::mem::take(&mut inner.new_message) && !inner.text.is_empty() {
                    text.insert_str(0, "\n\n");
                }
                inner.text.push_str(text);
            }
            HarnessEvent::ReasoningDelta(text) if text.is_empty() => return,
            HarnessEvent::ToolStart {
                call_id,
                canonical_tool,
                title,
                parent_call_id,
                ..
            } => {
                if inner.calls.iter().any(|(id, ..)| id == call_id) {
                    return;
                }
                inner
                    .calls
                    .push((call_id.clone(), canonical_tool.clone(), title.clone()));
                if parent_call_id.is_none() {
                    inner.text.clear();
                }
            }
            HarnessEvent::ToolUpdate { call_id, .. } => {
                if !inner.calls.iter().any(|(id, ..)| id == call_id) {
                    return;
                }
            }
            HarnessEvent::ToolEnd { call_id, .. } => {
                let open = inner.calls.iter().position(|(id, ..)| id == call_id);
                let Some(open) = open else { return };
                inner.calls.remove(open);
            }
            HarnessEvent::SubagentStart { id, .. } => {
                if inner.subagents.contains(id) {
                    return;
                }
                inner.subagents.push(id.clone());
            }
            HarnessEvent::SubagentUpdate { id, .. } => {
                if !inner.subagents.contains(id) {
                    return;
                }
            }
            HarnessEvent::SubagentEnd { id, .. } => {
                let open = inner.subagents.iter().position(|open| open == id);
                let Some(open) = open else { return };
                inner.subagents.remove(open);
            }
            HarnessEvent::Usage(usage) => inner.usage = Some(usage.clone()),
            _ => {}
        }
        let _ = inner.events.send(event);
    }

    /// The tool and title of a call that has started and not ended.
    pub fn open_call(&self, id: &str) -> Option<(String, String)> {
        self.inner
            .lock()
            .calls
            .iter()
            .find(|(call, ..)| call == id)
            .map(|(_, tool, title)| (tool.clone(), title.clone()))
    }

    pub fn set_turn_id(&self, id: &str) {
        self.inner.lock().turn_id = Some(id.to_owned());
    }

    pub fn turn_id(&self) -> Option<String> {
        self.inner.lock().turn_id.clone()
    }

    pub fn mark_stopping(&self) {
        self.inner.lock().stopping = true;
    }

    pub fn is_stopping(&self) -> bool {
        self.inner.lock().stopping
    }

    pub fn has_ended(&self) -> bool {
        self.ended.is_cancelled()
    }

    /// Resolves once the turn's last event is out.
    pub async fn ended(&self) {
        self.ended.cancelled().await;
    }

    /// Ends the turn. `text` is the engine's own closing message when it
    /// sends one apart from what it streamed.
    pub fn finish(&self, reason: StopReason, text: Option<String>) {
        let mut inner = self.inner.lock();
        if inner.ended {
            return;
        }
        inner.ended = true;
        let reason = if inner.stopping {
            StopReason::Cancelled
        } else {
            reason
        };
        let unfinished = if reason == StopReason::Cancelled {
            "The turn was stopped while this ran"
        } else {
            "The turn ended before it finished"
        };
        for (call_id, canonical_tool, title) in std::mem::take(&mut inner.calls) {
            let _ = inner.events.send(HarnessEvent::ToolEnd {
                call_id,
                canonical_tool,
                title,
                output: String::new(),
                error: Some(unfinished.to_owned()),
                diffs: Vec::new(),
                metadata: Value::Null,
            });
        }
        for id in std::mem::take(&mut inner.subagents) {
            let _ = inner.events.send(HarnessEvent::SubagentEnd {
                id,
                summary: unfinished.to_owned(),
                failed: true,
            });
        }
        let streamed = std::mem::take(&mut inner.text);
        let done = HarnessEvent::Done {
            text: text.filter(|text| !text.is_empty()).unwrap_or(streamed),
            external_session_id: inner.session.clone(),
            external_turn_id: inner.turn_id.clone(),
            usage: inner.usage.clone(),
            stop_reason: reason,
        };
        let _ = inner.events.send(done);
        drop(inner);
        self.ended.cancel();
    }

    /// Ends the turn with an error, unless it was being stopped, where an
    /// error is only how the stop came out.
    pub fn fail(&self, message: String, kind: ErrorKind) {
        if !self.is_stopping() {
            self.emit(HarnessEvent::Error {
                message,
                kind,
                retryable: false,
            });
        }
        self.finish(StopReason::Failed, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(id: &str) -> HarnessEvent {
        HarnessEvent::ToolStart {
            call_id: id.into(),
            canonical_tool: "bash".into(),
            raw_tool: "Bash".into(),
            title: "make".into(),
            input: Value::Null,
            locations: Vec::new(),
            parent_call_id: None,
        }
    }

    fn all(receiver: &mut mpsc::UnboundedReceiver<HarnessEvent>) -> Vec<HarnessEvent> {
        std::iter::from_fn(|| receiver.try_recv().ok()).collect()
    }

    #[test]
    fn a_stopped_turn_closes_what_is_open_and_ends_once() {
        let (turn, mut events) = Turn::start(Some("s".into()));
        turn.emit(HarnessEvent::TextDelta("Let me run it.".into()));
        turn.emit(start("1"));
        turn.emit(start("1"));
        turn.mark_stopping();
        turn.fail("boom".into(), ErrorKind::Other);
        turn.emit(HarnessEvent::TextDelta("late".into()));
        turn.finish(StopReason::Completed, None);
        let events = all(&mut events);
        assert_eq!(events.len(), 4, "{events:?}");
        assert!(
            matches!(&events[2], HarnessEvent::ToolEnd { call_id, error: Some(_), .. } if call_id == "1")
        );
        assert!(matches!(
            &events[3],
            HarnessEvent::Done { text, stop_reason: StopReason::Cancelled, external_session_id: Some(_), .. } if text.is_empty()
        ));
        assert!(turn.has_ended());
    }

    #[test]
    fn a_failure_says_why_before_the_end() {
        let (turn, mut events) = Turn::start(None);
        turn.fail("no quota".into(), ErrorKind::RateLimit);
        let events = all(&mut events);
        assert!(matches!(
            &events[0],
            HarnessEvent::Error {
                retryable: false,
                ..
            }
        ));
        assert!(matches!(
            &events[1],
            HarnessEvent::Done {
                stop_reason: StopReason::Failed,
                ..
            }
        ));
    }

    #[test]
    fn the_closing_message_is_what_follows_the_last_call() {
        let (turn, mut events) = Turn::start(None);
        turn.emit(HarnessEvent::TextDelta("First. ".into()));
        turn.emit(start("1"));
        turn.emit(HarnessEvent::TextDelta("All ".into()));
        turn.emit(HarnessEvent::TextDelta("done.".into()));
        turn.finish(StopReason::Completed, None);
        let done = all(&mut events).pop();
        assert!(matches!(done, Some(HarnessEvent::Done { text, .. }) if text == "All done."));
    }

    #[test]
    fn two_messages_do_not_run_together() {
        let (turn, mut events) = Turn::start(None);
        for text in ["One.", "Two."] {
            turn.start_message();
            turn.emit(HarnessEvent::TextDelta(text.into()));
        }
        turn.finish(StopReason::Completed, None);
        let done = all(&mut events).pop();
        assert!(matches!(done, Some(HarnessEvent::Done { text, .. }) if text == "One.\n\nTwo."));
    }

    #[test]
    fn updates_and_ends_without_a_start_are_dropped() {
        let (turn, mut events) = Turn::start(None);
        turn.emit(HarnessEvent::SubagentEnd {
            id: "x".into(),
            summary: String::new(),
            failed: false,
        });
        turn.emit(HarnessEvent::ToolUpdate {
            call_id: "x".into(),
            title: None,
            output: None,
            metadata: Value::Null,
        });
        assert!(all(&mut events).is_empty());
    }
}
