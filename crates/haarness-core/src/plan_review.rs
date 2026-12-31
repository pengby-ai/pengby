//! Plans that wait for the person's decision.
//!
//! A plan belongs to the turn that presented it. It is listed until the person
//! decides or the turn stops, so a client that reconnects, or opens the chat
//! later, finds it as it was. No approval mode, hook or rule decides for them.
use crate::{CoreError, CoreResult, EventBus};
use haarness_protocol::{
    MAX_PLAN_FEEDBACK, PendingPlanReview, PlanReviewAction, PlanReviewReply,
    PlanReviewResolvedEvent,
};
use parking_lot::Mutex;
use serde_json::json;
use std::collections::BTreeMap;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

/// Every plan waiting for the person, across chats.
pub(crate) struct PlanReviews {
    events: EventBus,
    /// By id, which sorts by age. Events go out while this is held, so none
    /// says a plan is settled before it said it waits.
    pending: Mutex<BTreeMap<String, Pending>>,
}

struct Pending {
    info: PendingPlanReview,
    sender: oneshot::Sender<PlanReviewReply>,
}

impl PlanReviews {
    pub(crate) fn new(events: EventBus) -> Self {
        Self {
            events,
            pending: Mutex::default(),
        }
    }

    pub(crate) fn list(&self) -> Vec<PendingPlanReview> {
        self.pending
            .lock()
            .values()
            .map(|pending| pending.info.clone())
            .collect()
    }

    /// Shows `plan` to every client of its chat and waits for the decision;
    /// `None` once `stop` ends the wait. Dropping the future withdraws the
    /// plan.
    pub(crate) async fn ask(
        &self,
        plan: PendingPlanReview,
        stop: &CancellationToken,
    ) -> Option<PlanReviewReply> {
        let (sender, mut answer) = oneshot::channel();
        let id = plan.id.clone();
        {
            let mut pending = self.pending.lock();
            self.events.publish_scoped(
                "plan_review.requested",
                Some(plan.thread_id),
                plan.root_thread_id,
                plan.turn_id,
                None,
                json!(plan),
            );
            pending.insert(id.clone(), Pending { info: plan, sender });
        }
        let _withdraw = Withdraw { reviews: self, id };
        tokio::select! {
            biased;
            reply = &mut answer => reply.ok(),
            () = stop.cancelled() => None,
        }
    }

    /// Settles plan `id` with the person's decision. Asking for changes
    /// without saying which is refused, and the plan keeps waiting.
    pub(crate) fn reply(&self, id: &str, mut reply: PlanReviewReply) -> CoreResult<()> {
        if let PlanReviewReply::Revise { feedback } = &mut reply {
            *feedback = feedback.trim().to_owned();
            if feedback.is_empty() {
                return Err(CoreError::Invalid("Say what to change in the plan.".into()));
            }
            if feedback.chars().count() > MAX_PLAN_FEEDBACK {
                return Err(CoreError::Invalid(format!(
                    "What to change is longer than {MAX_PLAN_FEEDBACK} characters."
                )));
            }
        }
        let waiting = self
            .take(id, reply.action())
            .ok_or_else(|| CoreError::NotFound(format!("plan review {id}")))?;
        let _ = waiting.sender.send(reply);
        Ok(())
    }

    fn take(&self, id: &str, action: PlanReviewAction) -> Option<Pending> {
        let mut pending = self.pending.lock();
        let waiting = pending.remove(id)?;
        self.events.publish_scoped(
            "plan_review.resolved",
            Some(waiting.info.thread_id),
            waiting.info.root_thread_id,
            waiting.info.turn_id,
            None,
            json!(PlanReviewResolvedEvent {
                id: id.to_owned(),
                thread_id: waiting.info.thread_id,
                action,
            }),
        );
        Some(waiting)
    }
}

/// Takes a plan nobody decided on away once its call no longer waits.
struct Withdraw<'a> {
    reviews: &'a PlanReviews,
    id: String,
}

impl Drop for Withdraw<'_> {
    fn drop(&mut self) {
        self.reviews.take(&self.id, PlanReviewAction::Cancel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use haarness_protocol::ThreadId;
    use std::sync::Arc;

    fn plan() -> PendingPlanReview {
        PendingPlanReview {
            id: uuid::Uuid::now_v7().to_string(),
            title: "Retry uploads".into(),
            summary: "Retry twice.".into(),
            body: "Twice.".into(),
            agent: "plan".into(),
            target_agent: "build".into(),
            thread_id: ThreadId::new(),
            root_thread_id: None,
            turn_id: None,
            call_id: Some("call".into()),
            created_at: Utc::now(),
        }
    }

    fn actions(events: &EventBus) -> Vec<String> {
        events
            .subscribe(Some(0))
            .replay
            .iter()
            .map(|event| match event.payload["action"].as_str() {
                Some(action) => format!("{}:{action}", event.event_type),
                None => event.event_type.clone(),
            })
            .collect()
    }

    async fn waiting(reviews: &PlanReviews) -> String {
        loop {
            if let Some(plan) = reviews.list().first() {
                return plan.id.clone();
            }
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn a_plan_waits_until_it_is_decided_once() {
        let events = EventBus::new(64);
        let reviews = Arc::new(PlanReviews::new(events.clone()));
        let stop = CancellationToken::new();
        let asked = tokio::spawn({
            let (reviews, stop) = (Arc::clone(&reviews), stop.clone());
            async move { reviews.ask(plan(), &stop).await }
        });
        let id = waiting(&reviews).await;
        for blank in ["", " \n "] {
            let blank = PlanReviewReply::Revise {
                feedback: blank.into(),
            };
            assert!(matches!(
                reviews.reply(&id, blank),
                Err(CoreError::Invalid(_))
            ));
        }
        assert_eq!(reviews.list().len(), 1, "it still waits");
        let reply = PlanReviewReply::Revise {
            feedback: " once is enough ".into(),
        };
        reviews.reply(&id, reply).unwrap();
        assert_eq!(
            asked.await.unwrap(),
            Some(PlanReviewReply::Revise {
                feedback: "once is enough".into()
            })
        );
        assert!(matches!(
            reviews.reply(&id, PlanReviewReply::Approve),
            Err(CoreError::NotFound(_))
        ));
        assert_eq!(
            actions(&events),
            ["plan_review.requested", "plan_review.resolved:revise"]
        );
    }

    #[tokio::test]
    async fn a_stopped_turn_takes_its_plan_away() {
        let events = EventBus::new(64);
        let reviews = PlanReviews::new(events.clone());
        let stop = CancellationToken::new();
        stop.cancel();
        assert_eq!(reviews.ask(plan(), &stop).await, None);
        assert!(reviews.list().is_empty());
        assert_eq!(
            actions(&events),
            ["plan_review.requested", "plan_review.resolved:cancel"]
        );
    }
}
