//! The `present` tool: a report is noted and the turn goes on; a plan waits
//! for the person, whatever the chat's approval mode is.
//!
//! An approved plan is carried out by the agent it names. When that is
//! another agent than the one that planned, or the person asked for a fresh
//! context, the planning turn ends here and a new one carries the plan out: a
//! turn keeps its agent, its tools and its prompt from start to end. A fresh
//! context is a compaction whose summary is the plan and which keeps nothing
//! else, so the transcript stays whole while the model starts over.

use haarness_protocol::{
    CompactRequest, FRESH_CONTEXT_PREFIX, InputDelivery, ItemData, PRESENT_TOOL, PendingPlanReview,
    PlanReviewReply, Presentation, PresentedPlan, QueueInputRequest, RequestId, TodoCheckpoint,
    UpdateThreadRequest,
};
use serde_json::{Value, json};

use super::{
    AgentRuntime, ChatSize, CompactionTrigger, RunStance, RunnerTask, append_post_tool_hooks,
    hook_block, tool_execution_gate, unconsumed_queued,
};
use crate::{CoreError, CoreResult, PermissionDecision, ToolOutput};

/// What a call of the same reply is told when the person's decision on a plan
/// came first: it was written before the decision, so it does not count on it.
pub(super) const DECIDED_FIRST: &str =
    "Not run: the plan presented in the same reply was decided on first.";

/// What a decided plan means for the turn that presented it.
#[derive(Debug, Default)]
pub(super) enum Outcome {
    /// None decided, or approved for this same turn to carry out.
    #[default]
    GoesOn,
    /// Sent back or put away: what else the reply asked for does not run, and
    /// the model hears why.
    Declined,
    /// Approved for a turn of its own: this one ends.
    HandOver(Handover),
}

/// The approved plan a new turn carries out.
#[derive(Debug, Clone)]
pub(super) struct Handover {
    title: String,
    /// The plan as the fresh context holds it, when the person asked for one.
    fresh: Option<String>,
}

/// Whether a call waits for the person's decision on a plan. Calls after it in
/// the same reply must not start before that.
pub(super) fn waits(name: &str, arguments: &Value) -> bool {
    name == PRESENT_TOOL && arguments["kind"] == "plan"
}

impl RunnerTask {
    /// Whether the person can be shown something here: in a chat of theirs,
    /// on a client that asks them questions. A subagent's or a workflow
    /// agent's answer goes to whoever started it.
    pub(super) fn can_present(&self) -> bool {
        self.depth == 0
            && !self.thread.is_subagent
            && !self.workflow_agent
            && !self.unattended
            && self.output_schema.is_none()
            && self
                .request
                .tools
                .as_ref()
                .and_then(|tools| tools.get("question"))
                != Some(&false)
    }

    pub(super) async fn present_call(
        &self,
        agent: &str,
        call_id: &str,
        mut arguments: Value,
    ) -> CoreResult<ToolOutput> {
        let hook_call = self.hook_call(Some(agent));
        let mut hook_context = None;
        self.set_status("tool", Some((PRESENT_TOOL, call_id)));
        if let Some(hooks) = &self.hooks {
            let decision = tokio::select! {
                biased;
                () = self.cancel.cancelled() => return Err(CoreError::Cancelled),
                decision = hooks.pre_tool_use(&hook_call, PRESENT_TOOL, &arguments) => decision,
            };
            if let Some(reason) = decision.block {
                return Err(CoreError::PermissionDenied(format!(
                    "blocked by a PreToolUse hook: {reason}"
                )));
            }
            // A hook may keep a plan from the person. It cannot approve one.
            if decision.permission == Some(PermissionDecision::Deny) {
                return Err(CoreError::PermissionDenied(
                    "denied by a PreToolUse hook".into(),
                ));
            }
            hook_context = decision.context;
            if let Some(updated) = decision.updated_input {
                self.validate_tool_arguments(PRESENT_TOOL, &updated)?;
                arguments = updated;
            }
        }
        let shown = Presentation::read(&arguments).map_err(CoreError::Invalid)?;
        {
            let gate = tool_execution_gate(&self.tool_execution_gates, PRESENT_TOOL);
            let _authority = gate.read().await;
            if !self.tool_enabled(PRESENT_TOOL) {
                return Err(CoreError::PermissionDenied(
                    "tool present was disabled by workspace tool availability before execution"
                        .into(),
                ));
            }
        }
        let mut output = match shown {
            Presentation::Plan(plan) => self.review_plan(agent, call_id, plan).await?,
            report @ Presentation::Report(_) => shown_output(
                "The report is in the chat. Do not repeat it in your reply.".into(),
                &report,
            ),
        };
        if let Some(context) = hook_context {
            output.text.push_str(&hook_block("hook-context", &context));
        }
        if let Some(hooks) = &self.hooks {
            let decision = tokio::select! {
                biased;
                () = self.cancel.cancelled() => crate::HookDecision::default(),
                decision = hooks.post_tool_use(&hook_call, PRESENT_TOOL, &arguments, &output.text, false) => decision,
            };
            append_post_tool_hooks(&mut output.text, decision);
        }
        Ok(output)
    }

    async fn review_plan(
        &self,
        agent: &str,
        call_id: &str,
        mut plan: PresentedPlan,
    ) -> CoreResult<ToolOutput> {
        let target = self.plan_target(agent, plan.target_agent.as_deref())?;
        plan.target_agent = Some(target.clone());
        let waiting = PendingPlanReview {
            id: uuid::Uuid::now_v7().to_string(),
            title: plan.title.clone(),
            summary: plan.summary.clone(),
            body: plan.body.clone(),
            agent: agent.to_owned(),
            target_agent: target.clone(),
            thread_id: self.thread.id,
            root_thread_id: Some(self.root_thread_id),
            turn_id: Some(self.turn.id),
            call_id: Some(call_id.to_owned()),
            created_at: chrono::Utc::now(),
        };
        self.set_status("waiting_question", Some((PRESENT_TOOL, call_id)));
        let Some(reply) = self.plan_reviews.ask(waiting, &self.cancel).await else {
            return Err(CoreError::Cancelled);
        };
        if !self.cancel.is_cancelled() {
            self.set_status("tool", Some((PRESENT_TOOL, call_id)));
        }
        plan.action = Some(reply.action());
        let text = match reply {
            PlanReviewReply::Approve | PlanReviewReply::ApproveClear => {
                let clear = matches!(reply, PlanReviewReply::ApproveClear);
                plan.switched = target != agent;
                if plan.switched {
                    self.move_to_agent(&target).await?;
                }
                if plan.switched || clear {
                    *self.plan_outcome.lock() = Outcome::HandOver(Handover {
                        title: plan.title.clone(),
                        fresh: clear.then(|| fresh_context(&plan)),
                    });
                    format!(
                        "The person approved the plan. The {target} agent carries it out in the next turn of this chat."
                    )
                } else {
                    "The person approved the plan. Carry it out now, as approved.".to_owned()
                }
            }
            PlanReviewReply::Revise { feedback } => {
                *self.plan_outcome.lock() = Outcome::Declined;
                let text = format!(
                    "The person wants the plan changed before anything is built. What they ask for:\n\n{feedback}\n\nRework the plan and present it again."
                );
                plan.feedback = Some(feedback);
                text
            }
            PlanReviewReply::Dismiss => {
                *self.plan_outcome.lock() = Outcome::Declined;
                "The person put the plan away without approving it. Build nothing and present nothing again for now: say in a line that you stopped, and wait for them.".to_owned()
            }
        };
        Ok(shown_output(text, &Presentation::Plan(plan)))
    }

    /// The agent that carries out a plan of `agent`'s: the one it names, or
    /// Build after an agent that only plans, or itself.
    fn plan_target(&self, agent: &str, named: Option<&str>) -> CoreResult<String> {
        let plans_only = |id: &str| {
            id == "plan"
                || self
                    .custom_agent(id)
                    .is_some_and(|custom| custom.read_only())
        };
        let target = named.unwrap_or(if plans_only(agent) { "build" } else { agent });
        if target == agent && !plans_only(agent) {
            return Ok(target.to_owned());
        }
        let refused = |why: &str| {
            Err(CoreError::Invalid(format!(
                "present.target_agent: \"{target}\" {why}. Leave it out for the build agent."
            )))
        };
        if plans_only(target) {
            return refused("cannot change files, so it cannot carry out a plan");
        }
        let Some(profile) = self
            .runtime_handle()
            .agent_profiles()
            .into_iter()
            .find(|profile| profile.id == target && !profile.hidden)
        else {
            return refused("is not an agent of this project");
        };
        if profile.mode.as_deref() == Some("subagent") {
            return refused("works only as a subagent");
        }
        // Which engine a chat is on is the person's choice.
        if profile.external_engine().is_some() {
            return refused("runs on another engine");
        }
        Ok(target.to_owned())
    }

    /// Makes `target` the chat's agent, with the model its definition names.
    async fn move_to_agent(&self, target: &str) -> CoreResult<()> {
        let runtime = self.runtime_handle();
        let model = match self.custom_agent(target).and_then(|custom| custom.model) {
            Some(model) => runtime.resolve_definition_model(Some(&self.thread.provider), &model)?,
            None => None,
        };
        let (provider, model) = model.unzip();
        runtime
            .update_thread(
                self.thread.id,
                UpdateThreadRequest {
                    title: None,
                    archived: None,
                    agent: Some(target.to_owned()),
                    provider,
                    model,
                    ultracode: None,
                    engine: None,
                    pinned: None,
                },
            )
            .await?;
        Ok(())
    }

    /// Ends the turn whose plan was approved for the next one. Stop hooks do
    /// not run: the work they would look at is about to start. What the person
    /// wrote while the plan waited goes on to the next turn, in a fresh
    /// context too.
    pub(super) async fn hand_over(&self, handover: &Handover) -> CoreResult<()> {
        let active = self
            .active
            .get(&self.thread.id)
            .filter(|active| active.id == self.turn.id)
            .map(|active| std::sync::Arc::clone(active.value()))
            .ok_or_else(|| CoreError::Conflict("turn lost its active queue state".into()))?;
        let accepting = active.accepting.lock().await;
        let items = self.repository.list_items(self.thread.id, None).await?;
        let unread = unconsumed_queued(&items, self.turn.id);
        for item_id in &unread {
            self.publish_item(ItemData::QueueConsumed { item_id: *item_id })
                .await?;
        }
        if let Some(plan) = &handover.fresh {
            let kept = items
                .iter()
                .filter(|item| unread.contains(&item.id))
                .map(|item| item.sequence)
                .collect();
            self.start_afresh(plan, kept).await?;
        }
        self.complete_turn(&active, accepting).await
    }

    /// A compaction that leaves the model `plan` and the items `kept`, and
    /// nothing else: no recent turns and no task list, which was the
    /// planning's.
    async fn start_afresh(&self, plan: &str, kept: Vec<u64>) -> CoreResult<()> {
        let before = self.repository.list_items(self.thread.id, None).await?;
        let item = self
            .repository
            .compact(
                self.thread.id,
                CompactRequest {
                    summary: Some(plan.to_owned()),
                    files_touched: Vec::new(),
                    outstanding: Vec::new(),
                    todo_checkpoint: Some(TodoCheckpoint {
                        version: 1,
                        revision: 0,
                        todos: Vec::new(),
                    }),
                    tail_start_sequence: None,
                    kept_sequences: kept,
                    tool_output_chars: None,
                },
                before.last().map(|item| (item.id, item.sequence)),
            )
            .await?;
        for event in ["item.created", "thread.compacted"] {
            self.events.publish_scoped(
                event,
                Some(self.thread.id),
                Some(self.root_thread_id),
                Some(self.turn.id),
                Some(item.id),
                json!(item),
            );
        }
        let after = self.repository.list_items(self.thread.id, None).await?;
        self.prompt_diagnostics.compacted(
            self.thread.id,
            Some(self.turn.id),
            CompactionTrigger::Manual,
            (&self.turn.provider, &self.turn.model),
            ChatSize::of(&before, &self.turn.model),
            ChatSize::of(&after, &self.turn.model),
        );
        if let Some(hooks) = &self.hooks {
            let call = self.hook_call(None);
            tokio::select! {
                biased;
                () = self.cancel.cancelled() => return Err(CoreError::Cancelled),
                () = hooks.post_compact(&call, "manual", &item) => {}
            }
        }
        Ok(())
    }
}

impl AgentRuntime {
    /// Starts the turn that carries out the plan `task` had approved, under
    /// the agent the chat moved to. A message that opened a turn first takes
    /// it along instead.
    pub(super) async fn carry_out(&self, task: &RunnerTask, handover: Handover) {
        let title = &handover.title;
        let text = if handover.fresh.is_some() {
            format!(
                "The person approved the plan \"{title}\" and asked for it to be carried out from a fresh context. The summary above holds the whole plan and is what you work from: carry it out now. What was read while planning is not in view, so read again what you need."
            )
        } else {
            format!(
                "The person approved the plan \"{title}\" above. Carry it out now, as approved."
            )
        };
        let request = QueueInputRequest {
            delivery: InputDelivery::Steer,
            request_id: RequestId::new(),
            text,
            synthetic: true,
            ..Default::default()
        };
        if let Err(error) = self
            .queue_input_with_options(
                task.thread.id,
                request,
                RunStance {
                    auto_approve: task.request.auto_approve,
                    ..RunStance::default()
                },
                task.client_tools.clone(),
                None,
            )
            .await
        {
            tracing::warn!(%error, thread = %task.thread.id, "an approved plan's turn could not start");
        }
    }
}

fn shown_output(text: String, shown: &Presentation) -> ToolOutput {
    ToolOutput {
        text,
        metadata: json!({ PRESENT_TOOL: shown }),
    }
}

fn fresh_context(plan: &PresentedPlan) -> String {
    format!(
        "{FRESH_CONTEXT_PREFIX}\n\n# {}\n\n{}\n\n{}",
        plan.title, plan.summary, plan.body
    )
}
