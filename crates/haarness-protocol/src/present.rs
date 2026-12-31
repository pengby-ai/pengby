//! What an agent shows the person on purpose: a plan to decide on, or a
//! report of work that is done.
//!
//! Both are the `present` tool's input, read here once so that the server,
//! the terminal and every other client agree on what a plan or a report
//! holds. A plan waits for the person's answer ([`PlanReviewReply`]); a
//! report waits for nobody.
use crate::{ThreadId, TurnId, without_escapes};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

/// The tool an agent presents plans and reports with.
pub const PRESENT_TOOL: &str = "present";

/// Server capability for `GET /v1/plan-reviews`, `POST /v1/plan-reviews/{id}`
/// and the `plan_review.requested` and `plan_review.resolved` events. A
/// published chat's guests do not see it: they may read a plan and not decide
/// on it.
pub const PLAN_REVIEW_CAPABILITY: &str = "plan-reviews.v1";

/// How the summary of a compaction that keeps an approved plan alone begins.
/// Clients tell it by this from a summary of the conversation.
pub const FRESH_CONTEXT_PREFIX: &str = "Fresh context for an approved plan.";

/// The most characters of a title, a check's label and a next step.
const MAX_LINE: usize = 200;
/// The most characters of a summary, and of a check's detail.
const MAX_SUMMARY: usize = 2_000;
/// The most characters of a plan's or report's Markdown.
const MAX_BODY: usize = 100_000;
/// The most characters of what the person asks to change.
pub const MAX_PLAN_FEEDBACK: usize = 20_000;
const MAX_CHECKS: usize = 24;
const MAX_FILES: usize = 200;
const MAX_NEXT_STEPS: usize = 3;

/// A plan an agent wants a decision on. It is process-local and goes away
/// once the person decides, or once the turn that presented it stops.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PendingPlanReview {
    pub id: String,
    pub title: String,
    pub summary: String,
    /// The plan itself, in Markdown.
    pub body: String,
    /// The agent that presents it.
    pub agent: String,
    /// The agent that carries it out once approved; the same as `agent` when
    /// the chat stays with it.
    pub target_agent: String,
    pub thread_id: ThreadId,
    #[serde(default)]
    pub root_thread_id: Option<ThreadId>,
    #[serde(default)]
    pub turn_id: Option<TurnId>,
    /// The `present` call that waits, by the id of its `tool_call` item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// The person's answer to a plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum PlanReviewReply {
    /// Carry it out, with the conversation so far in view.
    Approve,
    /// Carry it out from a fresh context that holds the plan alone. The
    /// transcript keeps everything; only the model starts over.
    ApproveClear,
    /// Not yet: the agent reworks the plan by `feedback` and presents it again.
    Revise { feedback: String },
    /// Put it away. Nothing is built and the chat's agent stays.
    Dismiss,
}

/// How a plan's wait ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlanReviewAction {
    Approve,
    ApproveClear,
    Revise,
    Dismiss,
    /// Nobody decided: the turn that presented it stopped.
    Cancel,
}

/// The payload of `plan_review.resolved`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PlanReviewResolvedEvent {
    pub id: String,
    pub thread_id: ThreadId,
    pub action: PlanReviewAction,
}

impl PlanReviewReply {
    #[must_use]
    pub const fn action(&self) -> PlanReviewAction {
        match self {
            Self::Approve => PlanReviewAction::Approve,
            Self::ApproveClear => PlanReviewAction::ApproveClear,
            Self::Revise { .. } => PlanReviewAction::Revise,
            Self::Dismiss => PlanReviewAction::Dismiss,
        }
    }
}

/// What a `present` call showed, as its `tool_result` keeps it under
/// `metadata.present`: checked and tidied, so a client draws it as it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Presentation {
    Plan(PresentedPlan),
    Report(CompletionReport),
}

/// A plan and what became of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PresentedPlan {
    pub title: String,
    pub summary: String,
    /// Markdown.
    pub body: String,
    /// The agent that carries it out. Absent where the call named none and
    /// the server had not chosen one yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_agent: Option<String>,
    /// Whether approving it moved the chat to `target_agent`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub switched: bool,
    /// The decision. Absent while it waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<PlanReviewAction>,
    /// What the person asked to change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback: Option<String>,
}

/// What an agent did, in short.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CompletionReport {
    pub title: String,
    pub summary: String,
    /// More of it, in Markdown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<ReportCheck>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<ReportFile>,
    /// Messages the person may send next, at most three.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub next_steps: Vec<String>,
}

/// Something the agent verified, or could not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReportCheck {
    pub label: String,
    pub status: ReportCheckStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReportCheckStatus {
    Passed,
    Failed,
    Skipped,
}

/// A file the work touched, with its changed lines where the agent said.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReportFile {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additions: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletions: Option<u64>,
}

impl Presentation {
    /// Reads the input of a `present` call. The error is for the agent that
    /// wrote it and says what to change.
    pub fn read(arguments: &Value) -> Result<Self, String> {
        let title = line(&arguments["title"], MAX_LINE).ok_or("present.title is required")?;
        let summary = text(&arguments["summary"], MAX_SUMMARY, "summary")?
            .ok_or("present.summary is required")?;
        let body = text(&arguments["body"], MAX_BODY, "body")?;
        match arguments["kind"].as_str() {
            Some("plan") => Ok(Self::Plan(PresentedPlan {
                title,
                summary,
                body: body.ok_or("present.body is required for a plan: write the plan there")?,
                target_agent: line(&arguments["target_agent"], MAX_LINE),
                switched: false,
                action: None,
                feedback: None,
            })),
            Some("report") => Ok(Self::Report(CompletionReport {
                title,
                summary,
                body,
                checks: rows(&arguments["checks"], MAX_CHECKS, check),
                files: rows(&arguments["files"], MAX_FILES, file),
                next_steps: rows(&arguments["next_steps"], MAX_NEXT_STEPS, |step| {
                    line(step, MAX_LINE)
                }),
            })),
            _ => Err("present.kind must be \"plan\" or \"report\"".into()),
        }
    }

    /// What a call showed: as its result keeps it, or read from the call
    /// itself where no result does (it still waits, or its turn stopped).
    #[must_use]
    pub fn of_call(arguments: &Value, metadata: Option<&Value>) -> Option<Self> {
        metadata
            .and_then(|metadata| serde_json::from_value(metadata[PRESENT_TOOL].clone()).ok())
            .or_else(|| Self::read(arguments).ok())
    }
}

/// One line of plain text, cut to `most` characters; `None` when blank.
fn line(value: &Value, most: usize) -> Option<String> {
    let text = without_escapes(value.as_str()?);
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return None;
    }
    if text.chars().count() <= most {
        return Some(text);
    }
    let mut cut: String = text.chars().take(most - 1).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    Some(cut)
}

/// Text of several lines, refused rather than cut past `most`: a plan with
/// its end missing would be approved for what it does not say.
fn text(value: &Value, most: usize, name: &str) -> Result<Option<String>, String> {
    let Some(text) = value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    else {
        return Ok(None);
    };
    if text.chars().count() > most {
        return Err(format!(
            "present.{name} is longer than {most} characters: shorten it"
        ));
    }
    Ok(Some(text.to_owned()))
}

fn rows<T>(value: &Value, most: usize, read: impl Fn(&Value) -> Option<T>) -> Vec<T> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(read)
        .take(most)
        .collect()
}

fn check(value: &Value) -> Option<ReportCheck> {
    Some(ReportCheck {
        label: line(&value["label"], MAX_LINE)?,
        status: serde_json::from_value(value["status"].clone()).ok()?,
        detail: line(&value["detail"], MAX_SUMMARY),
    })
}

fn file(value: &Value) -> Option<ReportFile> {
    Some(ReportFile {
        // A path is not reflowed: two spaces in a name are two spaces.
        path: value["path"]
            .as_str()
            .map(without_escapes)
            .map(|path| path.trim().to_owned())
            .filter(|path| !path.is_empty())?,
        additions: value["additions"].as_u64(),
        deletions: value["deletions"].as_u64(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_plan_needs_its_three_texts() {
        let whole = json!({
            "kind": "plan", "title": " Retry\nuploads ", "summary": "Retry twice.",
            "body": "## Approach\n\nTwice.",
        });
        let Presentation::Plan(plan) = Presentation::read(&whole).unwrap() else {
            panic!("a plan");
        };
        assert_eq!(plan.title, "Retry uploads");
        assert_eq!(plan.body, "## Approach\n\nTwice.");
        assert_eq!((plan.target_agent, plan.action), (None, None));
        for missing in ["title", "summary", "body"] {
            let mut part = whole.clone();
            part[missing] = json!("  ");
            let error = Presentation::read(&part).unwrap_err();
            assert!(error.contains(&format!("present.{missing}")), "{error}");
        }
        let mut endless = whole;
        endless["body"] = json!("x".repeat(MAX_BODY + 1));
        assert!(
            Presentation::read(&endless)
                .unwrap_err()
                .contains("shorten")
        );
        assert!(
            Presentation::read(&json!({"kind": "poem", "title": "a", "summary": "b"})).is_err()
        );
    }

    #[test]
    fn a_report_keeps_what_can_be_shown() {
        let given = json!({
            "kind": "report", "title": "Done", "summary": "It works.",
            "checks": [
                {"label": "42 tests", "status": "passed"},
                {"label": "lint", "status": "exploded"},
                {"label": "  ", "status": "failed"},
                {"label": "e2e", "status": "skipped", "detail": "no display"},
            ],
            "files": [{"path": "src/a  b.rs", "additions": 3, "deletions": 0}, {"path": ""}],
            "next_steps": ["one", "two", "three", "four"],
        });
        let read = Presentation::read(&given).unwrap();
        let Presentation::Report(report) = &read else {
            panic!("a report");
        };
        let labels: Vec<_> = report.checks.iter().map(|check| &*check.label).collect();
        assert_eq!(labels, ["42 tests", "e2e"]);
        assert_eq!(report.files.len(), 1);
        assert_eq!(report.files[0].path, "src/a  b.rs");
        assert_eq!(report.next_steps, ["one", "two", "three"]);
        // As its result keeps it, and as an old client's call reads.
        let kept = json!({"present": read});
        assert_eq!(kept["present"]["kind"], "report");
        assert_eq!(kept["present"]["nextSteps"][0], "one");
        assert_eq!(
            Presentation::of_call(&Value::Null, Some(&kept)).as_ref(),
            Some(&read)
        );
        assert_eq!(Presentation::of_call(&given, None), Some(read));
        assert_eq!(
            Presentation::of_call(&json!({"kind": "report"}), None),
            None
        );
    }

    #[test]
    fn replies_name_their_action() {
        for (sent, action) in [
            (json!({"action": "approve"}), PlanReviewAction::Approve),
            (
                json!({"action": "approve_clear"}),
                PlanReviewAction::ApproveClear,
            ),
            (
                json!({"action": "revise", "feedback": "smaller"}),
                PlanReviewAction::Revise,
            ),
            (json!({"action": "dismiss"}), PlanReviewAction::Dismiss),
        ] {
            let reply: PlanReviewReply = serde_json::from_value(sent.clone()).unwrap();
            assert_eq!(reply.action(), action);
            assert_eq!(serde_json::to_value(action).unwrap(), sent["action"]);
        }
        assert!(serde_json::from_value::<PlanReviewReply>(json!({"action": "cancel"})).is_err());
        assert!(serde_json::from_value::<PlanReviewReply>(json!({"action": "revise"})).is_err());
    }
}
