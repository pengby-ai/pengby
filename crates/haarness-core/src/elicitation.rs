//! What MCP servers ask the person for while their tools run.
//!
//! A request belongs to one tool call: [`Elicitor`] carries the call's chat
//! and turn to the connection the server asks on, and the request is gone
//! once the person answers, the turn stops, or the call ends. What the person
//! fills in goes to the server that asked and nowhere else. It is in no event,
//! no transcript and no log.
use crate::{CoreError, CoreResult, EventBus};
use async_trait::async_trait;
use haarness_protocol::{
    ElicitationAction, ElicitationKind, ElicitationReply, ElicitationResolvedEvent,
    PendingElicitationInfo, ThreadId, elicitation_content,
};
use parking_lot::Mutex;
use serde_json::json;
use std::{collections::BTreeMap, sync::Arc};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

/// One request of an MCP server, checked and ready to show.
#[derive(Debug, Clone)]
pub struct ElicitationRequest {
    /// The server, by its configured name.
    pub server_name: String,
    /// The tool that was called, by the server's own name.
    pub tool: String,
    pub message: String,
    pub kind: ElicitationKind,
    /// Cancelled when the server says the page it sent the person to is done
    /// with, which answers for them that it is.
    pub finished: CancellationToken,
}

/// Asks the person on behalf of the MCP server a tool call runs on.
#[async_trait]
pub trait Elicitor: Send + Sync {
    /// The conversation the call belongs to: its root chat.
    fn conversation(&self) -> ThreadId;
    /// Shows `request` in the call's chat and waits for the person. The answer
    /// is [`ElicitationReply::Cancel`] once the turn stops. Dropping the future
    /// withdraws the request.
    async fn elicit(&self, request: ElicitationRequest) -> ElicitationReply;
}

/// Every request waiting for the person, across chats.
pub(crate) struct Elicitations {
    events: EventBus,
    /// By id, which sorts by age. Events go out while this is held, so none
    /// says a request is resolved before it said it was made.
    pending: Mutex<BTreeMap<String, Pending>>,
}

struct Pending {
    info: PendingElicitationInfo,
    sender: oneshot::Sender<ElicitationReply>,
}

impl Elicitations {
    pub(crate) fn new(events: EventBus) -> Self {
        Self {
            events,
            pending: Mutex::default(),
        }
    }

    pub(crate) fn list(&self) -> Vec<PendingElicitationInfo> {
        self.pending
            .lock()
            .values()
            .map(|pending| pending.info.clone())
            .collect()
    }

    /// Shows `info` to every client of its chat, until the answer or until the
    /// result is dropped.
    pub(crate) fn ask(self: &Arc<Self>, info: PendingElicitationInfo) -> Asked {
        let (sender, answer) = oneshot::channel();
        let id = info.id.clone();
        let mut pending = self.pending.lock();
        self.events.publish_scoped(
            "elicitation.requested",
            Some(info.thread_id),
            info.root_thread_id,
            info.turn_id,
            None,
            json!(info),
        );
        pending.insert(id.clone(), Pending { info, sender });
        drop(pending);
        Asked {
            elicitations: Arc::clone(self),
            id,
            answer,
        }
    }

    /// Answers request `id` for the person. A form that is not filled in right
    /// keeps waiting; the error names its fields, never their values.
    pub(crate) fn reply(&self, id: &str, reply: ElicitationReply) -> CoreResult<()> {
        let mut pending = self.pending.lock();
        let waiting = pending
            .get(id)
            .ok_or_else(|| CoreError::NotFound(format!("elicitation {id}")))?;
        let reply = match (reply, &waiting.info.request) {
            (ElicitationReply::Accept { content }, ElicitationKind::Form { fields }) => {
                let content = elicitation_content(fields, &content).map_err(|problems| {
                    let problems: Vec<_> = problems
                        .iter()
                        .map(|(name, problem)| format!("{name} {problem}"))
                        .collect();
                    CoreError::Invalid(problems.join("; "))
                })?;
                ElicitationReply::Accept { content }
            }
            (ElicitationReply::Accept { .. }, ElicitationKind::Url { .. }) => {
                ElicitationReply::Accept {
                    content: BTreeMap::new(),
                }
            }
            (reply, _) => reply,
        };
        let action = reply.action();
        if let Some(waiting) = self.take(&mut pending, id, action) {
            let _ = waiting.sender.send(reply);
        }
        Ok(())
    }

    fn take(
        &self,
        pending: &mut BTreeMap<String, Pending>,
        id: &str,
        action: ElicitationAction,
    ) -> Option<Pending> {
        let waiting = pending.remove(id)?;
        self.events.publish_scoped(
            "elicitation.resolved",
            Some(waiting.info.thread_id),
            waiting.info.root_thread_id,
            waiting.info.turn_id,
            None,
            json!(ElicitationResolvedEvent {
                id: id.to_owned(),
                thread_id: waiting.info.thread_id,
                action,
            }),
        );
        Some(waiting)
    }
}

/// A request shown to the person. Dropped before it is answered, it is
/// withdrawn.
pub(crate) struct Asked {
    elicitations: Arc<Elicitations>,
    id: String,
    answer: oneshot::Receiver<ElicitationReply>,
}

impl Asked {
    /// The person's answer, unless `stop` or the server's own word that it is
    /// `finished` comes first.
    pub(crate) async fn answer(
        mut self,
        stop: &CancellationToken,
        finished: &CancellationToken,
    ) -> ElicitationReply {
        let ended = tokio::select! {
            biased;
            answer = &mut self.answer => return answer.unwrap_or(ElicitationReply::Cancel),
            () = stop.cancelled() => ElicitationReply::Cancel,
            () = finished.cancelled() => ElicitationReply::Accept { content: BTreeMap::new() },
        };
        if self.withdraw(ended.action()) {
            ended
        } else {
            // Answered in the same moment: the person's word stands.
            self.answer.try_recv().unwrap_or(ElicitationReply::Cancel)
        }
    }

    fn withdraw(&self, action: ElicitationAction) -> bool {
        let mut pending = self.elicitations.pending.lock();
        self.elicitations
            .take(&mut pending, &self.id, action)
            .is_some()
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        self.withdraw(ElicitationAction::Cancel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use haarness_protocol::{elicitation_form, elicitation_url};

    fn info(request: ElicitationKind) -> PendingElicitationInfo {
        PendingElicitationInfo {
            id: uuid::Uuid::now_v7().to_string(),
            server_name: "vault".into(),
            tool: Some("unlock".into()),
            message: "Unlock the vault".into(),
            request,
            thread_id: ThreadId::new(),
            root_thread_id: Some(ThreadId::new()),
            turn_id: Some(haarness_protocol::TurnId::new()),
            call_id: Some("call-1".into()),
            created_at: Utc::now(),
        }
    }

    fn form() -> ElicitationKind {
        elicitation_form(&json!({"required": ["pin"], "properties": {
            "pin": {"type": "string", "format": "password", "minLength": 4},
            "days": {"type": "integer", "maximum": 7}
        }}))
        .unwrap()
    }

    fn accept(content: &serde_json::Value) -> ElicitationReply {
        serde_json::from_value(json!({"action": "accept", "content": content})).unwrap()
    }

    fn events(bus: &EventBus) -> Vec<(String, serde_json::Value)> {
        bus.subscribe(Some(0))
            .replay
            .into_iter()
            .map(|event| (event.event_type, event.payload))
            .collect()
    }

    fn setup() -> (EventBus, Arc<Elicitations>, CancellationToken) {
        let bus = EventBus::new(64);
        let elicitations = Arc::new(Elicitations::new(bus.clone()));
        (bus, elicitations, CancellationToken::new())
    }

    #[tokio::test]
    async fn an_answer_reaches_only_the_server_that_asked() {
        let (bus, elicitations, never) = setup();
        let info = info(form());
        let (id, thread) = (info.id.clone(), info.thread_id);
        let asked = elicitations.ask(info);
        assert_eq!(elicitations.list().len(), 1);
        elicitations
            .reply(&id, accept(&json!({"pin": "hunter2", "days": 3.0})))
            .unwrap();
        let ElicitationReply::Accept { content } = asked.answer(&never, &never).await else {
            panic!("accepted");
        };
        assert_eq!(content["pin"], "hunter2");
        assert_eq!(content["days"], json!(3));
        assert!(elicitations.list().is_empty());

        let events = events(&bus);
        assert_eq!(events.len(), 2, "one request, one resolution: {events:?}");
        assert_eq!(events[0].0, "elicitation.requested");
        assert_eq!(events[1].0, "elicitation.resolved");
        assert_eq!(
            events[1].1,
            json!({"id": id, "threadId": thread, "action": "accept"})
        );
        assert!(!format!("{events:?}").contains("hunter2"));
        // Two people cannot both answer.
        assert!(matches!(
            elicitations.reply(&id, ElicitationReply::Decline),
            Err(CoreError::NotFound(_))
        ));
    }

    #[tokio::test]
    async fn a_form_filled_in_wrong_keeps_waiting_and_quotes_no_value() {
        let (bus, elicitations, never) = setup();
        let info = info(form());
        let id = info.id.clone();
        let asked = elicitations.ask(info);
        let error = elicitations
            .reply(&id, accept(&json!({"pin": "abc", "days": 99})))
            .unwrap_err()
            .to_string();
        assert!(error.contains("pin needs at least 4 characters"), "{error}");
        assert!(error.contains("days must be at most 7"), "{error}");
        assert!(!error.contains("abc") && !error.contains("99"), "{error}");
        assert_eq!(elicitations.list().len(), 1);
        assert_eq!(events(&bus).len(), 1);
        elicitations.reply(&id, ElicitationReply::Decline).unwrap();
        assert_eq!(
            asked.answer(&never, &never).await,
            ElicitationReply::Decline
        );
    }

    #[tokio::test]
    async fn a_stopped_turn_or_a_dropped_call_withdraws_the_request() {
        let (bus, elicitations, never) = setup();
        let stop = CancellationToken::new();
        let asked = elicitations.ask(info(form()));
        stop.cancel();
        assert_eq!(asked.answer(&stop, &never).await, ElicitationReply::Cancel);
        drop(elicitations.ask(info(form())));
        assert!(elicitations.list().is_empty());
        let resolved: Vec<_> = events(&bus)
            .into_iter()
            .filter(|(kind, _)| kind == "elicitation.resolved")
            .map(|(_, payload)| payload["action"].clone())
            .collect();
        assert_eq!(resolved, ["cancel", "cancel"]);
    }

    #[tokio::test]
    async fn a_page_the_server_calls_finished_is_accepted_without_content() {
        let (bus, elicitations, never) = setup();
        let page = elicitation_url("https://example.com/connect", "visit-1").unwrap();
        let asked = elicitations.ask(info(page.clone()));
        let finished = CancellationToken::new();
        finished.cancel();
        assert_eq!(
            asked.answer(&never, &finished).await.action(),
            ElicitationAction::Accept
        );
        assert_eq!(events(&bus)[1].1["action"], "accept");
        // What a client sends along with a page's answer goes nowhere.
        let info = info(page);
        let id = info.id.clone();
        let asked = elicitations.ask(info);
        elicitations
            .reply(&id, accept(&json!({"extra": "x"})))
            .unwrap();
        assert_eq!(
            asked.answer(&never, &never).await,
            ElicitationReply::Accept {
                content: BTreeMap::new()
            }
        );
    }
}
