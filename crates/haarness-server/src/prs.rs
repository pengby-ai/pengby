//! The project's pull requests over HTTP, as GitHub's own command-line
//! program (`gh`) tells them. Reads only.
//!
//! `gh` works out the repository and the branch from the folder it runs in,
//! so nothing of a request becomes an argument. It runs Git with the
//! repository's settings, so only a project the person trusts is asked
//! about. Whatever keeps it from answering is told as a reason, not as a
//! failed request: most folders have no pull request to show.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::{Query, State},
    routing::get,
};
use chrono::{DateTime, Utc};
use haarness_core::redact;
use haarness_protocol::{
    PULL_REQUEST_ROWS_LIMIT, PULL_REQUESTS_LIMIT, PullRequest, PullRequestCheck,
    PullRequestCheckCounts, PullRequestCheckStatus, PullRequestFeedback, PullRequestFile,
    PullRequestReviewDecision, PullRequestReviewState, PullRequestReviewer, PullRequestState,
    PullRequestSummary, PullRequestsUnavailable, VcsPullRequestResponse, VcsPullRequestsResponse,
};
use haarness_workspaces::branches;
use serde::Deserialize;
use tokio::io::AsyncReadExt as _;

use crate::api::{ApiResult, ServerState};

/// How long GitHub may take to answer.
const TIMEOUT: Duration = Duration::from_secs(20);
/// An answer is given again for this long, so several windows and the badge
/// they all show cost one request.
const FRESH: Duration = Duration::from_secs(20);
/// Asked to look again, it still waits this long between two requests.
const FLOOR: Duration = Duration::from_secs(2);
/// The most of `gh`'s answer that is read.
const MOST_BYTES: u64 = 8 * 1024 * 1024;
/// The most characters kept of one piece of feedback.
const FEEDBACK_CHARS: usize = 600;
const FEEDBACK_ROWS: usize = 20;

const SUMMARY_FIELDS: &str = "number,title,state,isDraft,url,headRefName,baseRefName,author,reviewDecision,statusCheckRollup,updatedAt";
const DETAIL_FIELDS: &str = "number,title,state,isDraft,url,headRefName,baseRefName,author,reviewDecision,statusCheckRollup,updatedAt,changedFiles,additions,deletions,files,comments,latestReviews";

pub fn routes() -> Router<ServerState> {
    Router::new()
        .route("/vcs/pr", get(vcs_pull_request))
        .route("/vcs/prs", get(vcs_pull_requests))
}

#[derive(Default, Deserialize)]
struct VcsPullRequestQuery {
    /// Ask GitHub again instead of taking a recent answer.
    #[serde(default)]
    refresh: bool,
}

/// The pull request of the branch the project folder is on, with its checks,
/// files and feedback.
async fn vcs_pull_request(
    State(state): State<ServerState>,
    Query(query): Query<VcsPullRequestQuery>,
) -> ApiResult<Json<VcsPullRequestResponse>> {
    static ANSWERS: Answers<VcsPullRequestResponse> = LazyLock::new(Default::default);
    let place = place(&state).await;
    let (folder, head) = match place {
        Ok(place) => place,
        Err(reason) => {
            return Ok(Json(VcsPullRequestResponse {
                unavailable: Some(reason),
                ..VcsPullRequestResponse::default()
            }));
        }
    };
    // A commit checked out by itself is on no branch that could have one.
    let Some(branch) = head else {
        return Ok(Json(VcsPullRequestResponse::default()));
    };
    let answer = recent(
        &ANSWERS,
        format!("{}\n{branch}", folder.display()),
        query.refresh,
        async {
            match ask(
                program_here().as_deref(),
                &folder,
                &["pr", "view", "--json", DETAIL_FIELDS],
            )
            .await
            .and_then(|text| read_detail(&text))
            {
                Ok(pull_request) => VcsPullRequestResponse {
                    pull_request: Some(pull_request),
                    ..VcsPullRequestResponse::default()
                },
                Err(Trouble::NoPullRequest) => VcsPullRequestResponse::default(),
                Err(Trouble::Unavailable(reason, message)) => VcsPullRequestResponse {
                    unavailable: Some(reason),
                    message,
                    ..VcsPullRequestResponse::default()
                },
            }
        },
    )
    .await;
    Ok(Json(VcsPullRequestResponse {
        branch: Some(branch),
        ..answer
    }))
}

/// The repository's open pull requests, the newest first.
async fn vcs_pull_requests(
    State(state): State<ServerState>,
    Query(query): Query<VcsPullRequestQuery>,
) -> ApiResult<Json<VcsPullRequestsResponse>> {
    static ANSWERS: Answers<VcsPullRequestsResponse> = LazyLock::new(Default::default);
    let folder = match place(&state).await {
        Ok((folder, _)) => folder,
        Err(reason) => {
            return Ok(Json(VcsPullRequestsResponse {
                unavailable: Some(reason),
                ..VcsPullRequestsResponse::default()
            }));
        }
    };
    let answer = recent(
        &ANSWERS,
        folder.display().to_string(),
        query.refresh,
        async {
            // One more than is told, to know whether there are more.
            let limit = (PULL_REQUESTS_LIMIT + 1).to_string();
            let args = [
                "pr",
                "list",
                "--state",
                "open",
                "--limit",
                &limit,
                "--json",
                SUMMARY_FIELDS,
            ];
            match ask(program_here().as_deref(), &folder, &args)
                .await
                .and_then(|text| read_list(&text))
            {
                Ok(mut pull_requests) => VcsPullRequestsResponse {
                    truncated: pull_requests.len() > PULL_REQUESTS_LIMIT,
                    pull_requests: {
                        pull_requests.truncate(PULL_REQUESTS_LIMIT);
                        pull_requests
                    },
                    ..VcsPullRequestsResponse::default()
                },
                Err(Trouble::NoPullRequest) => VcsPullRequestsResponse::default(),
                Err(Trouble::Unavailable(reason, message)) => VcsPullRequestsResponse {
                    unavailable: Some(reason),
                    message,
                    ..VcsPullRequestsResponse::default()
                },
            }
        },
    )
    .await;
    Ok(Json(answer))
}

/// The folder to ask from and the branch it is on, or why there is no asking.
async fn place(state: &ServerState) -> Result<(PathBuf, Option<String>), PullRequestsUnavailable> {
    let folder = state.workspace.clone();
    let head = tokio::task::spawn_blocking(move || branches::head(&folder))
        .await
        .ok()
        .and_then(Result::ok)
        .flatten()
        .ok_or(PullRequestsUnavailable::NoRepository)?;
    if !state.project_trusted {
        return Err(PullRequestsUnavailable::Untrusted);
    }
    if !head.has_remote {
        return Err(PullRequestsUnavailable::NotGithub);
    }
    Ok((state.workspace.clone(), head.branch))
}

type Slot<T> = Arc<tokio::sync::Mutex<Option<(Instant, T)>>>;
/// Recent answers by what was asked. One request at a time for each: the
/// others wait for it and take its answer.
type Answers<T> = LazyLock<parking_lot::Mutex<HashMap<String, Slot<T>>>>;

async fn recent<T: Clone>(
    answers: &Answers<T>,
    key: String,
    refresh: bool,
    ask: impl Future<Output = T>,
) -> T {
    let slot = {
        let mut answers = answers.lock();
        // Branches come and go; what nobody asks about any more is dropped.
        answers.retain(|other, slot| {
            *other == key
                || slot.try_lock().map_or(true, |kept| {
                    kept.as_ref().is_some_and(|(at, _)| at.elapsed() < FRESH)
                })
        });
        Arc::clone(answers.entry(key).or_default())
    };
    let mut kept = slot.lock().await;
    let fresh = if refresh { FLOOR } else { FRESH };
    if let Some((_, answer)) = kept.as_ref().filter(|(at, _)| at.elapsed() < fresh) {
        return answer.clone();
    }
    let answer = ask.await;
    *kept = Some((Instant::now(), answer.clone()));
    answer
}

/// Why `gh` told of no pull request.
#[derive(Debug, PartialEq, Eq)]
enum Trouble {
    /// There is none.
    NoPullRequest,
    Unavailable(PullRequestsUnavailable, Option<String>),
}

fn failed(message: impl Into<String>) -> Trouble {
    Trouble::Unavailable(PullRequestsUnavailable::Failed, Some(message.into()))
}

/// The program, by its full path: what `PENGBY_GH_BIN` names, else the one
/// on `PATH` or where package managers put it, which an app opened from the
/// desktop does not have on its `PATH`. A relative folder on `PATH` is
/// passed over: it would be one inside the project.
fn program_here() -> Option<PathBuf> {
    if let Some(chosen) = std::env::var_os("PENGBY_GH_BIN").filter(|chosen| !chosen.is_empty()) {
        return Some(PathBuf::from(chosen))
            .filter(|chosen| chosen.is_absolute() && chosen.is_file());
    }
    find_program(
        std::env::var_os("PATH"),
        haarness_protocol::home_dir().as_deref(),
    )
}

fn find_program(path: Option<std::ffi::OsString>, home: Option<&Path>) -> Option<PathBuf> {
    let mut folders: Vec<PathBuf> = path
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    if cfg!(not(windows)) {
        folders.extend(
            [
                "/opt/homebrew/bin",
                "/usr/local/bin",
                "/home/linuxbrew/.linuxbrew/bin",
                "/snap/bin",
            ]
            .map(PathBuf::from),
        );
        folders.extend(home.map(|home| home.join(".local/bin")));
    }
    let name = if cfg!(windows) { "gh.exe" } else { "gh" };
    folders
        .into_iter()
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(name))
        .find(|program| program.is_file())
}

/// Runs `gh` in `folder` and returns what it printed.
async fn ask(program: Option<&Path>, folder: &Path, args: &[&str]) -> Result<String, Trouble> {
    let Some(program) = program else {
        return Err(Trouble::Unavailable(
            PullRequestsUnavailable::GhMissing,
            None,
        ));
    };
    let mut command = std::process::Command::new(program);
    haarness_protocol::process::without_window(&mut command);
    for name in haarness_core::private_env_names() {
        command.env_remove(name);
    }
    command
        .args(args)
        .current_dir(folder)
        // It asks nobody anything, and says what it says plainly.
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1")
        .env("GH_SPINNER_DISABLED", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("NO_COLOR", "1")
        .env_remove("CLICOLOR_FORCE")
        .env_remove("GH_FORCE_TTY")
        .env_remove("GH_DEBUG")
        .env_remove("DEBUG")
        // Another repository than the folder's.
        .env_remove("GH_REPO")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut command = tokio::process::Command::from(command);
    command.kill_on_drop(true);
    // A group of its own, so the Git it started ends with it.
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command
        .spawn()
        .map_err(|error| failed(format!("gh could not be started: {error}")))?;
    let leader = child.id();
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(failed("gh could not be read"));
    };
    let (mut stdout, mut stderr) = (stdout.take(MOST_BYTES + 1), stderr.take(64 * 1024));
    let (mut printed, mut said) = (Vec::new(), Vec::new());
    let finished = tokio::time::timeout(TIMEOUT, async {
        let (out, err) = tokio::join!(
            async {
                let read = stdout.read_to_end(&mut printed).await;
                // Past the limit nobody reads on: it would wait for that, and
                // what it still has to say would never end.
                if printed.len() as u64 > MOST_BYTES {
                    crate::branches::end_group(leader);
                }
                read
            },
            stderr.read_to_end(&mut said)
        );
        out?;
        err?;
        if printed.len() as u64 > MOST_BYTES {
            return Ok(None);
        }
        child.wait().await.map(Some)
    })
    .await;
    let status = match finished {
        Ok(Ok(Some(status))) => status,
        Ok(Ok(None)) => return Err(failed("gh's answer is too long to read")),
        Ok(Err(error)) => return Err(failed(format!("gh could not be read: {error}"))),
        Err(_) => {
            crate::branches::end_group(leader);
            return Err(failed(format!(
                "GitHub did not answer within {} seconds",
                TIMEOUT.as_secs()
            )));
        }
    };
    if status.success() {
        return String::from_utf8(printed).map_err(|_| failed("gh's answer is not text"));
    }
    Err(refusal(status.code(), &String::from_utf8_lossy(&said)))
}

/// What `gh` meant by ending with an error. It speaks English only.
fn refusal(code: Option<i32>, said: &str) -> Trouble {
    let lower = said.to_lowercase();
    let says = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    if says(&[
        "no pull requests found",
        "no open pull requests",
        "not on any branch",
    ]) {
        return Trouble::NoPullRequest;
    }
    // 4 is its code for "sign in first".
    if code == Some(4) || says(&["gh auth login", "http 401", "bad credentials"]) {
        return Trouble::Unavailable(PullRequestsUnavailable::SignedOut, None);
    }
    if says(&["not a git repository"]) {
        return Trouble::Unavailable(PullRequestsUnavailable::NoRepository, None);
    }
    if says(&[
        "known github host",
        "no git remotes found",
        "no github remotes",
        "none of the git remotes",
    ]) {
        return Trouble::Unavailable(PullRequestsUnavailable::NotGithub, None);
    }
    let said = redact::clip(redact::text(said).trim(), 600);
    failed(if said.is_empty() {
        "gh ended with an error and said nothing".to_owned()
    } else {
        said
    })
}

/// A pull request as `gh --json` prints it. Everything it might leave out has
/// a default: a field GitHub adds or drops must not hide the rest.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Raw {
    number: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    is_draft: bool,
    #[serde(default)]
    url: String,
    #[serde(default)]
    head_ref_name: String,
    #[serde(default)]
    base_ref_name: String,
    #[serde(default)]
    author: Option<RawAuthor>,
    #[serde(default)]
    review_decision: Option<String>,
    #[serde(default)]
    status_check_rollup: Option<Vec<RawCheck>>,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    changed_files: u64,
    #[serde(default)]
    additions: u64,
    #[serde(default)]
    deletions: u64,
    #[serde(default)]
    files: Option<Vec<RawFile>>,
    #[serde(default)]
    comments: Option<Vec<RawComment>>,
    #[serde(default)]
    latest_reviews: Option<Vec<RawReview>>,
}

#[derive(Deserialize)]
struct RawAuthor {
    #[serde(default)]
    login: String,
}

/// A check run of an app such as Actions, or a commit status, which says
/// `context` and `state` for `name` and `conclusion`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCheck {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    context: Option<String>,
    #[serde(default)]
    workflow_name: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    details_url: Option<String>,
    #[serde(default)]
    target_url: Option<String>,
    #[serde(default)]
    started_at: Option<String>,
    #[serde(default)]
    completed_at: Option<String>,
}

#[derive(Deserialize)]
struct RawFile {
    path: String,
    #[serde(default)]
    additions: u64,
    #[serde(default)]
    deletions: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawComment {
    #[serde(default)]
    author: Option<RawAuthor>,
    #[serde(default)]
    body: String,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    is_minimized: bool,
    #[serde(default)]
    url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawReview {
    #[serde(default)]
    author: Option<RawAuthor>,
    #[serde(default)]
    body: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    submitted_at: Option<String>,
}

fn unreadable(error: &serde_json::Error) -> Trouble {
    failed(format!(
        "gh's answer could not be read ({error}); an older gh may need an update"
    ))
}

fn read_detail(text: &str) -> Result<PullRequest, Trouble> {
    serde_json::from_str::<Raw>(text)
        .map(detail)
        .map_err(|error| unreadable(&error))
}

fn read_list(text: &str) -> Result<Vec<PullRequestSummary>, Trouble> {
    serde_json::from_str::<Vec<Raw>>(text)
        .map(|rows| rows.iter().map(|raw| summary(raw, &checks(raw))).collect())
        .map_err(|error| unreadable(&error))
}

/// An instant GitHub gives; it writes the year 1 for one there is not.
fn instant(value: Option<&str>) -> Option<DateTime<Utc>> {
    value?
        .parse::<DateTime<Utc>>()
        .ok()
        .filter(|at| at.timestamp() > 0)
}

/// An address a client may open: a check of any app can name one.
fn link(value: Option<&str>) -> Option<String> {
    let url = url::Url::parse(value?).ok()?;
    matches!(url.scheme(), "https" | "http").then(|| url.to_string())
}

fn login(author: Option<&RawAuthor>) -> Option<String> {
    author
        .map(|author| author.login.trim())
        .filter(|login| !login.is_empty())
        .map(|login| login.strip_prefix("app/").unwrap_or(login).to_owned())
}

/// `text` on one line, without terminal codes.
fn line(text: &str, most: usize) -> String {
    let text = haarness_protocol::without_escapes(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    redact::clip(&text, most)
}

fn check_status(raw: &RawCheck) -> PullRequestCheckStatus {
    let word = |value: Option<&String>| {
        value
            .map(|value| value.trim().to_ascii_uppercase())
            .filter(|value| !value.is_empty())
    };
    // A run has a conclusion only once it is over.
    if word(raw.status.as_ref()).is_some_and(|status| status != "COMPLETED") {
        return PullRequestCheckStatus::Pending;
    }
    match word(raw.conclusion.as_ref())
        .or_else(|| word(raw.state.as_ref()))
        .as_deref()
    {
        Some("SUCCESS") => PullRequestCheckStatus::Passing,
        Some("SKIPPED" | "NEUTRAL") => PullRequestCheckStatus::Skipped,
        Some(
            "FAILURE" | "ERROR" | "TIMED_OUT" | "ACTION_REQUIRED" | "STARTUP_FAILURE" | "CANCELLED",
        ) => PullRequestCheckStatus::Failing,
        _ => PullRequestCheckStatus::Pending,
    }
}

/// Its checks, the ones that need a look first. A check that ran again is
/// told once, as its last run left it.
fn checks(raw: &Raw) -> Vec<PullRequestCheck> {
    let mut latest: Vec<PullRequestCheck> = Vec::new();
    for row in raw.status_check_rollup.iter().flatten() {
        let name = row
            .name
            .as_deref()
            .or(row.context.as_deref())
            .map(|name| line(name, 200))
            .filter(|name| !name.is_empty());
        let Some(name) = name else { continue };
        let check = PullRequestCheck {
            name,
            workflow: row
                .workflow_name
                .as_deref()
                .map(|name| line(name, 200))
                .filter(|name| !name.is_empty()),
            status: check_status(row),
            url: link(row.details_url.as_deref().or(row.target_url.as_deref())),
            started_at: instant(row.started_at.as_deref()),
            completed_at: instant(row.completed_at.as_deref()),
        };
        match latest
            .iter_mut()
            .find(|other| other.name == check.name && other.workflow == check.workflow)
        {
            // One not started yet is the newer of the two.
            Some(other) => {
                if check.started_at.is_none() || check.started_at >= other.started_at {
                    *other = check;
                }
            }
            None => latest.push(check),
        }
    }
    latest.sort_by_key(|check| match check.status {
        PullRequestCheckStatus::Failing => 0,
        PullRequestCheckStatus::Pending => 1,
        PullRequestCheckStatus::Passing => 2,
        PullRequestCheckStatus::Skipped => 3,
    });
    latest
}

fn count(checks: &[PullRequestCheck]) -> PullRequestCheckCounts {
    let mut counts = PullRequestCheckCounts::default();
    for check in checks {
        match check.status {
            PullRequestCheckStatus::Passing => counts.passing += 1,
            PullRequestCheckStatus::Failing => counts.failing += 1,
            PullRequestCheckStatus::Pending => counts.pending += 1,
            PullRequestCheckStatus::Skipped => counts.skipped += 1,
        }
    }
    counts
}

fn summary(raw: &Raw, checks: &[PullRequestCheck]) -> PullRequestSummary {
    let counts = count(checks);
    PullRequestSummary {
        number: raw.number,
        title: line(&raw.title, 400),
        state: match raw.state.to_ascii_uppercase().as_str() {
            "MERGED" => PullRequestState::Merged,
            "CLOSED" => PullRequestState::Closed,
            _ if raw.is_draft => PullRequestState::Draft,
            _ => PullRequestState::Open,
        },
        url: link(Some(&raw.url)).unwrap_or_default(),
        author: login(raw.author.as_ref()),
        branch: raw.head_ref_name.clone(),
        base: raw.base_ref_name.clone(),
        review_decision: match raw.review_decision.as_deref() {
            Some("APPROVED") => Some(PullRequestReviewDecision::Approved),
            Some("CHANGES_REQUESTED") => Some(PullRequestReviewDecision::ChangesRequested),
            Some("REVIEW_REQUIRED") => Some(PullRequestReviewDecision::ReviewRequired),
            _ => None,
        },
        checks: if counts.failing > 0 {
            Some(PullRequestCheckStatus::Failing)
        } else if counts.pending > 0 {
            Some(PullRequestCheckStatus::Pending)
        } else if counts.passing > 0 {
            Some(PullRequestCheckStatus::Passing)
        } else {
            None
        },
        check_counts: counts,
        updated_at: instant(raw.updated_at.as_deref()),
    }
}

fn review_state(state: &str) -> Option<PullRequestReviewState> {
    Some(match state {
        "APPROVED" => PullRequestReviewState::Approved,
        "CHANGES_REQUESTED" => PullRequestReviewState::ChangesRequested,
        "COMMENTED" => PullRequestReviewState::Commented,
        "DISMISSED" => PullRequestReviewState::Dismissed,
        // One its author has not sent yet.
        _ => return None,
    })
}

/// The words of a comment, without the notes programs hide in it.
fn words(body: &str) -> String {
    let mut text = String::new();
    let mut rest = body;
    while let Some((before, hidden)) = rest.split_once("<!--") {
        text.push_str(before);
        rest = hidden.split_once("-->").map_or("", |(_, after)| after);
    }
    text.push_str(rest);
    line(&text, FEEDBACK_CHARS)
}

fn detail(raw: Raw) -> PullRequest {
    let mut check_runs = checks(&raw);
    let summary = summary(&raw, &check_runs);
    check_runs.truncate(PULL_REQUEST_ROWS_LIMIT);
    let comments = raw.comments.unwrap_or_default();
    let reviews = raw.latest_reviews.unwrap_or_default();
    let mut feedback: Vec<PullRequestFeedback> = comments
        .iter()
        .filter(|comment| !comment.is_minimized)
        .map(|comment| PullRequestFeedback {
            author: login(comment.author.as_ref()).unwrap_or_default(),
            text: words(&comment.body),
            review: None,
            url: link(comment.url.as_deref()),
            created_at: instant(comment.created_at.as_deref()),
        })
        .chain(reviews.iter().filter_map(|review| {
            Some(PullRequestFeedback {
                author: login(review.author.as_ref()).unwrap_or_default(),
                text: words(&review.body),
                review: Some(review_state(&review.state)?),
                url: None,
                created_at: instant(review.submitted_at.as_deref()),
            })
        }))
        .filter(|feedback| !feedback.text.is_empty())
        .collect();
    feedback.sort_by_key(|feedback| std::cmp::Reverse(feedback.created_at));
    feedback.truncate(FEEDBACK_ROWS);
    let files = raw.files.unwrap_or_default();
    PullRequest {
        summary,
        check_runs,
        changed_files: raw.changed_files.max(files.len() as u64),
        additions: raw.additions,
        deletions: raw.deletions,
        files: files
            .into_iter()
            .take(PULL_REQUEST_ROWS_LIMIT)
            .map(|file| PullRequestFile {
                path: file.path,
                additions: file.additions,
                deletions: file.deletions,
            })
            .collect(),
        comment_count: comments.len() as u64,
        reviewers: reviews
            .iter()
            .filter_map(|review| {
                Some(PullRequestReviewer {
                    author: login(review.author.as_ref())?,
                    review: review_state(&review.state)?,
                })
            })
            .collect(),
        feedback,
    }
}

#[cfg(test)]
#[path = "prs_tests.rs"]
mod tests;
