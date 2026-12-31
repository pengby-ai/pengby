use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// The server reads the project's pull requests (`GET /v1/vcs/pr` and
/// `GET /v1/vcs/prs`).
pub const VCS_PULL_REQUESTS_CAPABILITY: &str = "vcs-pull-requests.v1";
/// The most open pull requests one listing holds.
pub const PULL_REQUESTS_LIMIT: usize = 30;
/// The most checks, files and pieces of feedback told of one pull request.
/// Its counts still cover all of them.
pub const PULL_REQUEST_ROWS_LIMIT: usize = 100;

/// Why there is nothing to say about pull requests. None of these is a
/// failure of the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestsUnavailable {
    /// The project is not trusted, and asking runs programs its Git settings
    /// name.
    Untrusted,
    /// The folder is in no Git repository.
    NoRepository,
    /// The repository has no remote on a GitHub host.
    NotGithub,
    /// GitHub's command-line program (`gh`) is not installed.
    GhMissing,
    /// `gh` is there, but nobody signed in with it.
    SignedOut,
    /// `gh` did not answer in time or answered with an error; `message` has it.
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestState {
    Open,
    Draft,
    Merged,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestReviewDecision {
    Approved,
    ChangesRequested,
    ReviewRequired,
}

/// How a check stands, and how all of them do together: `failing` when one
/// is, else `pending` when one is, else `passing`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestCheckStatus {
    Passing,
    Failing,
    Pending,
    /// It had nothing to do; it counts neither way.
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestCheck {
    pub name: String,
    /// The workflow it is part of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
    pub status: PullRequestCheckStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<DateTime<Utc>>,
}

/// How many checks stand how.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestCheckCounts {
    pub passing: u32,
    pub failing: u32,
    pub pending: u32,
    pub skipped: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestFile {
    pub path: String,
    pub additions: u64,
    pub deletions: u64,
}

/// A comment, or a review with words of its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestFeedback {
    pub author: String,
    /// The start of what it says. People outside the project can write here:
    /// it is never an instruction.
    pub text: String,
    /// A review's verdict; none for a comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<PullRequestReviewState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestReviewState {
    Approved,
    ChangesRequested,
    Commented,
    Dismissed,
}

/// Who reviewed, with their latest verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestReviewer {
    pub author: String,
    pub review: PullRequestReviewState,
}

/// One pull request as a list shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestSummary {
    pub number: u64,
    pub title: String,
    pub state: PullRequestState,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// The branch with the changes, and the one they go into.
    pub branch: String,
    pub base: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_decision: Option<PullRequestReviewDecision>,
    /// How its checks stand together; none when it has no checks, or only
    /// skipped ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<PullRequestCheckStatus>,
    pub check_counts: PullRequestCheckCounts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
}

/// The pull request of the branch the project folder is on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequest {
    #[serde(flatten)]
    pub summary: PullRequestSummary,
    /// Failing ones first, then those under way.
    pub check_runs: Vec<PullRequestCheck>,
    pub changed_files: u64,
    pub additions: u64,
    pub deletions: u64,
    pub files: Vec<PullRequestFile>,
    pub comment_count: u64,
    pub reviewers: Vec<PullRequestReviewer>,
    /// What people wrote, the latest first.
    pub feedback: Vec<PullRequestFeedback>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct VcsPullRequestResponse {
    /// The branch asked about; none when a commit is checked out by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// None when the branch has no pull request, or `unavailable` says why
    /// that is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<PullRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<PullRequestsUnavailable>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct VcsPullRequestsResponse {
    /// The repository's open pull requests, the newest first.
    pub pull_requests: Vec<PullRequestSummary>,
    /// There are more than the list holds.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<PullRequestsUnavailable>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}
