use super::*;
use serde_json::json;

fn check(name: &str, status: &str, conclusion: &str, started: &str) -> serde_json::Value {
    json!({
        "__typename": "CheckRun", "name": name, "workflowName": "Build",
        "status": status, "conclusion": conclusion, "startedAt": started,
        "completedAt": "0001-01-01T00:00:00Z",
        "detailsUrl": format!("https://example.invalid/runs/{name}"),
    })
}

fn sample(checks: &serde_json::Value) -> String {
    json!({
        "number": 142, "title": "Keep\nthe order", "state": "OPEN", "isDraft": false,
        "url": "https://github.com/acme/widgets/pull/142",
        "headRefName": "keep-order", "baseRefName": "main",
        "author": {"login": "app/helper", "is_bot": true},
        "reviewDecision": "CHANGES_REQUESTED",
        "statusCheckRollup": checks,
        "updatedAt": "2026-12-01T10:00:00Z",
        "changedFiles": 3, "additions": 40, "deletions": 6,
        "files": [{"path": "src/order.rs", "additions": 38, "deletions": 6, "changeType": "MODIFIED"}],
        "comments": [
            {"author": {"login": "ada"}, "body": "Could this be shorter?\n<!-- bot: 1 -->",
             "createdAt": "2026-12-01T08:00:00Z", "isMinimized": false,
             "url": "https://github.com/acme/widgets/pull/142#issuecomment-1"},
            {"author": {"login": "spam"}, "body": "buy", "createdAt": "2026-12-01T09:30:00Z", "isMinimized": true},
            {"author": null, "body": "<!-- only a marker", "createdAt": "2026-12-01T09:31:00Z"}
        ],
        "latestReviews": [
            {"author": {"login": "bo"}, "body": "Please add a test.", "state": "CHANGES_REQUESTED", "submittedAt": "2026-12-01T09:00:00Z"},
            {"author": {"login": "cy"}, "body": "", "state": "APPROVED", "submittedAt": "2026-12-01T09:10:00Z"},
            {"author": {"login": "me"}, "body": "draft", "state": "PENDING", "submittedAt": null}
        ],
        "aFieldOfTheFuture": {"x": 1}
    })
    .to_string()
}

#[test]
fn a_pull_request_is_read_with_its_checks_files_and_feedback() {
    let pull = read_detail(&sample(&json!([
        check("lint", "COMPLETED", "SUCCESS", "2026-12-01T09:00:00Z"),
        check("test", "COMPLETED", "FAILURE", "2026-12-01T09:00:00Z"),
        check("docs", "COMPLETED", "SKIPPED", "2026-12-01T09:00:00Z"),
        {"__typename": "StatusContext", "context": "deploy/preview", "state": "PENDING",
         "targetUrl": "javascript:alert(1)", "startedAt": "2026-12-01T09:00:00Z"},
    ])))
    .unwrap();
    assert_eq!(
        (pull.summary.number, pull.summary.title.as_str()),
        (142, "Keep the order")
    );
    assert_eq!(pull.summary.state, PullRequestState::Open);
    assert_eq!(pull.summary.author.as_deref(), Some("helper"));
    assert_eq!(
        pull.summary.review_decision,
        Some(PullRequestReviewDecision::ChangesRequested)
    );
    assert_eq!(pull.summary.checks, Some(PullRequestCheckStatus::Failing));
    assert_eq!(
        pull.summary.check_counts,
        PullRequestCheckCounts {
            passing: 1,
            failing: 1,
            pending: 1,
            skipped: 1
        }
    );
    let order: Vec<_> = pull
        .check_runs
        .iter()
        .map(|check| check.name.as_str())
        .collect();
    assert_eq!(order, ["test", "deploy/preview", "lint", "docs"]);
    assert!(
        pull.check_runs[1].url.is_none(),
        "only web addresses are links"
    );
    assert!(
        pull.check_runs[0].completed_at.is_none(),
        "the year 1 is no time"
    );
    assert_eq!(
        (pull.changed_files, pull.files.len(), pull.comment_count),
        (3, 1, 3)
    );
    let said: Vec<_> = pull
        .feedback
        .iter()
        .map(|item| (item.author.as_str(), item.text.as_str(), item.review))
        .collect();
    assert_eq!(
        said,
        [
            (
                "bo",
                "Please add a test.",
                Some(PullRequestReviewState::ChangesRequested)
            ),
            ("ada", "Could this be shorter?", None),
        ]
    );
    let reviewers: Vec<_> = pull
        .reviewers
        .iter()
        .map(|who| who.author.as_str())
        .collect();
    assert_eq!(reviewers, ["bo", "cy"]);
}

#[test]
fn a_check_that_ran_again_counts_as_its_last_run() {
    let pull = read_detail(&sample(&json!([
        check("test", "COMPLETED", "FAILURE", "2026-12-01T09:00:00Z"),
        check("test", "COMPLETED", "SUCCESS", "2026-12-01T10:00:00Z"),
        check("lint", "COMPLETED", "SUCCESS", "2026-12-01T10:00:00Z"),
        check("lint", "COMPLETED", "FAILURE", "2026-12-01T08:00:00Z"),
    ])))
    .unwrap();
    assert_eq!(pull.summary.checks, Some(PullRequestCheckStatus::Passing));
    assert_eq!(pull.check_runs.len(), 2);
    // Queued again, it has not started: the earlier success no longer holds.
    let pull = read_detail(&sample(&json!([
        check("test", "COMPLETED", "SUCCESS", "2026-12-01T10:00:00Z"),
        check("test", "QUEUED", "", "0001-01-01T00:00:00Z"),
    ])))
    .unwrap();
    assert_eq!(pull.summary.checks, Some(PullRequestCheckStatus::Pending));
}

#[test]
fn a_pull_request_without_checks_claims_nothing_about_them() {
    for checks in [
        json!([]),
        json!(null),
        json!([check("docs", "COMPLETED", "NEUTRAL", "")]),
    ] {
        assert_eq!(
            read_detail(&sample(&checks)).unwrap().summary.checks,
            None,
            "{checks}"
        );
    }
    let bare = read_detail(r#"{"number": 7, "state": "MERGED", "isDraft": true}"#).unwrap();
    assert_eq!(bare.summary.state, PullRequestState::Merged);
    assert!(matches!(
        read_detail("<html>"),
        Err(Trouble::Unavailable(
            PullRequestsUnavailable::Failed,
            Some(_)
        ))
    ));
}

#[test]
fn what_gh_says_is_told_as_a_reason() {
    for (code, said, expected) in [
        (
            1,
            "no pull requests found for branch \"topic\"",
            Trouble::NoPullRequest,
        ),
        (
            1,
            "could not determine current branch: failed to run git: not on any branch",
            Trouble::NoPullRequest,
        ),
        (
            4,
            "To get started with GitHub CLI, please run:  gh auth login",
            Trouble::Unavailable(PullRequestsUnavailable::SignedOut, None),
        ),
        (
            1,
            "HTTP 401: Bad credentials (https://api.github.com/graphql)",
            Trouble::Unavailable(PullRequestsUnavailable::SignedOut, None),
        ),
        (
            1,
            "none of the git remotes configured for this repository point to a known GitHub host.",
            Trouble::Unavailable(PullRequestsUnavailable::NotGithub, None),
        ),
        (
            1,
            "no git remotes found",
            Trouble::Unavailable(PullRequestsUnavailable::NotGithub, None),
        ),
    ] {
        assert_eq!(refusal(Some(code), said), expected, "{said}");
    }
    let Trouble::Unavailable(PullRequestsUnavailable::Failed, Some(message)) =
        refusal(Some(1), "error connecting to api.github.com\n")
    else {
        panic!("another failure is told in gh's words");
    };
    assert_eq!(message, "error connecting to api.github.com");
}

#[tokio::test]
async fn a_missing_program_is_a_reason_and_no_failure() {
    let asked = ask(None, &std::env::temp_dir(), &["pr", "view"]).await;
    assert_eq!(
        asked,
        Err(Trouble::Unavailable(
            PullRequestsUnavailable::GhMissing,
            None
        ))
    );
    // A folder relative to the project is never looked in.
    let found = find_program(Some("bin:.".into()), None);
    assert!(found.is_none_or(|program| program.is_absolute()));
}

/// A stand-in for `gh` that a test writes.
#[cfg(unix)]
struct Fake(PathBuf);

#[cfg(unix)]
impl Fake {
    fn new(script: &str) -> Self {
        use std::os::unix::fs::PermissionsExt as _;
        let folder = std::env::temp_dir().join(format!("pengby-gh-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&folder).unwrap();
        let program = folder.join("gh");
        std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        Self(folder)
    }
    fn program(&self) -> PathBuf {
        self.0.join("gh")
    }
}

#[cfg(unix)]
impl Drop for Fake {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Arguments reach the program one by one, with no shell in between.
#[cfg(unix)]
#[tokio::test]
async fn arguments_are_passed_as_they_are() {
    let fake = Fake::new(r#"printf '%s|' "$@"; printf '%s' "$GH_PROMPT_DISABLED$GH_REPO""#);
    let hostile = "$(touch owned); `id` && echo '\"";
    let printed = ask(Some(&fake.program()), &fake.0, &["pr", hostile])
        .await
        .unwrap();
    assert_eq!(printed, format!("pr|{hostile}|1"));
    assert!(!fake.0.join("owned").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn an_answer_without_end_is_cut_off() {
    let fake = Fake::new("yes 0123456789012345678901234567890123456789");
    let begun = Instant::now();
    let asked = ask(Some(&fake.program()), &fake.0, &["pr"]).await;
    assert!(
        matches!(
            asked,
            Err(Trouble::Unavailable(
                PullRequestsUnavailable::Failed,
                Some(_)
            ))
        ),
        "{asked:?}"
    );
    assert!(begun.elapsed() < TIMEOUT);
}

#[tokio::test]
async fn an_answer_is_shared_until_it_is_old_or_a_new_one_is_asked_for() {
    static ANSWERS: Answers<u32> = LazyLock::new(Default::default);
    let asked = std::sync::atomic::AtomicU32::new(0);
    let ask = || async { asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1 };
    assert_eq!(recent(&ANSWERS, "a".into(), false, ask()).await, 1);
    assert_eq!(recent(&ANSWERS, "a".into(), false, ask()).await, 1);
    assert_eq!(recent(&ANSWERS, "b".into(), false, ask()).await, 2);
    // Pressed again at once, refresh waits for its turn.
    assert_eq!(recent(&ANSWERS, "a".into(), true, ask()).await, 1);
    let slot = ANSWERS.lock().get("a").cloned().unwrap();
    slot.lock().await.as_mut().unwrap().0 = Instant::now().checked_sub(FLOOR * 2).unwrap();
    assert_eq!(recent(&ANSWERS, "a".into(), false, ask()).await, 1);
    assert_eq!(recent(&ANSWERS, "a".into(), true, ask()).await, 3);
}
