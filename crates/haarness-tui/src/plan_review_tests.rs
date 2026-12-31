//! The card of a plan that waits: what each key and click decides, how it
//! gives way to a message being typed, what is kept while the person writes,
//! and how a decided plan and a report read in the conversation.
use super::background_tests::{recording_server, requested};
use super::reply_files_tests::mouse;
use super::*;
use crate::api::ApiClient;
use crate::plan_review::Choice;
use crate::view::frame::HitTarget;
use crossterm::event::{MouseButton, MouseEventKind};
use haarness_protocol::{FRESH_CONTEXT_PREFIX, PLAN_REVIEW_CAPABILITY, PendingPlanReview};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const NONE: KeyModifiers = KeyModifiers::NONE;
const CTRL: KeyModifiers = KeyModifiers::CONTROL;

fn plan(thread: &Thread, id: &str) -> PendingPlanReview {
    let steps = (1..=40)
        .map(|step| format!("{step}. Step number {step} of the work"))
        .collect::<Vec<_>>()
        .join("\n");
    PendingPlanReview {
        id: id.into(),
        title: "Retry failed uploads".into(),
        summary: "Uploads that fail are tried twice more before anybody is told.".into(),
        body: format!("## Approach\n\n{steps}\n```rust\nfn retry() {{}}\n```\n"),
        agent: "plan".into(),
        target_agent: "build".into(),
        thread_id: thread.id,
        root_thread_id: Some(thread.id),
        turn_id: None,
        call_id: Some("call-1".into()),
        created_at: Utc::now(),
    }
}

async fn send(app: &mut App, thread: &Thread, event: &str, payload: Value) {
    app.reduce(
        fixture_event(event, thread.id, thread.id, payload),
        &offline_client(),
    )
    .await
    .unwrap();
}

/// A chat whose agent just presented a plan.
async fn presented() -> (App, Thread) {
    let thread = fixture_thread();
    let mut app = App::new(thread.clone(), vec![thread.clone()], vec![], vec![], vec![]);
    let shown = serde_json::to_value(plan(&thread, "plan-1")).unwrap();
    send(&mut app, &thread, "plan_review.requested", shown).await;
    assert!(app.plan_owns_keys());
    (app, thread)
}

type Seen = Arc<Mutex<Vec<(String, String)>>>;

async fn server() -> (ApiClient, Seen) {
    recording_server(|line, _| {
        if line.starts_with("POST /v1/plan-reviews/") {
            ("204 No Content", String::new())
        } else {
            ("200 OK", "[]".into())
        }
    })
    .await
}

fn sent(seen: &Seen) -> Vec<Value> {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|(line, _)| line.starts_with("POST /v1/plan-reviews/plan-1 "))
        .map(|(_, body)| serde_json::from_str(body).unwrap())
        .collect()
}

async fn key(app: &mut App, client: &ApiClient, code: KeyCode, modifiers: KeyModifiers) {
    crate::input::handle_key(app, KeyEvent::new(code, modifiers), client)
        .await
        .unwrap();
}

async fn typed(app: &mut App, client: &ApiClient, text: &str) {
    for character in text.chars() {
        key(app, client, KeyCode::Char(character), NONE).await;
    }
}

/// The event loop's wake-up once a letter's moment has passed.
async fn settle(app: &mut App, client: &ApiClient) {
    tokio::time::sleep(crate::input::ANSWER_SETTLE_TIME + std::time::Duration::from_millis(20))
        .await;
    crate::input::settle_answer(app, client, false)
        .await
        .unwrap();
}

#[tokio::test]
async fn each_letter_decides_once_its_moment_has_passed() {
    for (letter, reply, said) in [
        ('a', "approve", "Approved · Switched to build"),
        ('c', "approve_clear", "Approved with fresh context"),
        ('d', "dismiss", "Dismissed"),
    ] {
        let (mut app, _) = presented().await;
        let (client, seen) = server().await;
        key(&mut app, &client, KeyCode::Char(letter), NONE).await;
        assert!(sent(&seen).is_empty(), "{letter} waits a moment");
        settle(&mut app, &client).await;
        assert_eq!(sent(&seen), [json!({"action": reply})]);
        assert!(app.pending_plans.is_empty() && !app.plan_owns_keys());
        assert_eq!(app.notice, said);
    }
}

#[tokio::test]
async fn a_message_begun_on_the_card_goes_to_the_prompt_and_decides_nothing() {
    let (mut app, _) = presented().await;
    let (client, seen) = server().await;
    typed(&mut app, &client, "actually no").await;
    settle(&mut app, &client).await;
    assert_eq!(app.composer.text(), "actually no");
    assert!(sent(&seen).is_empty());
    assert!(!app.plan_owns_keys() && app.pending_plans.len() == 1);
    // The card waits, and Ctrl+G is the way back to it.
    assert!(frame_text(&app, (100, 40)).contains("Retry failed uploads"));
    key(&mut app, &client, KeyCode::Char('g'), CTRL).await;
    assert!(app.plan_owns_keys());
    // Escape takes a letter back, and a second one leaves the card.
    key(&mut app, &client, KeyCode::Char('a'), NONE).await;
    key(&mut app, &client, KeyCode::Esc, NONE).await;
    settle(&mut app, &client).await;
    assert!(sent(&seen).is_empty() && app.plan_owns_keys());
    key(&mut app, &client, KeyCode::Esc, NONE).await;
    assert!(!app.plan_owns_keys());
    assert_eq!(app.pending_plans.len(), 1);
}

#[tokio::test]
async fn what_to_change_is_written_on_the_card() {
    let (mut app, thread) = presented().await;
    let (client, seen) = server().await;
    key(&mut app, &client, KeyCode::Char('r'), NONE).await;
    assert!(app.plan_writing());
    let text = frame_text(&app, (80, 24));
    assert!(text.contains("What would you change?"), "{text}");
    // Nothing to send yet; the letters of the answers are only letters here.
    key(&mut app, &client, KeyCode::Enter, NONE).await;
    typed(&mut app, &client, "add a cap").await;
    assert!(app.paste_into_plan("\r\nand a metric\r\n"));
    // Closed and opened again, and through a reconnect, it is all there.
    key(&mut app, &client, KeyCode::Esc, NONE).await;
    assert!(!app.plan_writing() && app.plan_owns_keys());
    app.hydrate_plans(vec![plan(&thread, "plan-1")]);
    assert!(app.plan_owns_keys());
    key(&mut app, &client, KeyCode::Char('r'), NONE).await;
    let text = frame_text(&app, (80, 24));
    assert!(
        text.contains("add a cap") && text.contains("and a metric"),
        "{text}"
    );
    assert!(sent(&seen).is_empty());
    key(&mut app, &client, KeyCode::Enter, NONE).await;
    assert_eq!(
        sent(&seen),
        [json!({"action": "revise", "feedback": "add a cap\nand a metric"})]
    );
    assert_eq!(app.notice, "Changes requested");
    assert!(app.composer.is_empty());
}

#[tokio::test]
async fn enter_gives_the_picked_answer_and_a_click_its_own() {
    let (mut app, _) = presented().await;
    let (client, seen) = server().await;
    key(&mut app, &client, KeyCode::Right, NONE).await;
    key(&mut app, &client, KeyCode::Enter, NONE).await;
    assert_eq!(sent(&seen), [json!({"action": "approve_clear"})]);

    let (mut app, _) = presented().await;
    let (client, seen) = server().await;
    app.lines((100, 40));
    let (row, column) = {
        let hits = app.hit_rows.borrow();
        let hit = hits
            .iter()
            .find(|hit| hit.target == HitTarget::PlanChoice(Choice::Dismiss))
            .expect("the answer is on screen");
        (hit.row, hit.start + 2)
    };
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        crate::input::mouse::handle_mouse(&mut app, mouse(kind, column, row), &client)
            .await
            .unwrap();
    }
    assert_eq!(sent(&seen), [json!({"action": "dismiss"})]);
}

#[tokio::test]
async fn a_long_plan_is_read_to_its_end_on_any_terminal() {
    let (mut app, _) = presented().await;
    let client = offline_client();
    for size in [(120, 36), (80, 24), (60, 16)] {
        key(&mut app, &client, KeyCode::Home, NONE).await;
        let text = frame_text(&app, size);
        assert!(text.contains("Retry failed uploads"), "{text}");
        assert!(text.contains("Uploads that fail"), "{text}");
        for answer in [
            "Approve & build",
            "Approve & clear",
            "Request changes",
            "Dismiss",
        ] {
            assert!(text.contains(answer), "{answer} at {size:?}: {text}");
        }
        assert!(!text.contains("fn retry"), "{text}");
        let mut pages = 0;
        while !frame_text(&app, size).contains("fn retry") {
            key(&mut app, &client, KeyCode::PageDown, NONE).await;
            pages += 1;
            assert!(pages < 60, "the plan's end is out of reach at {size:?}");
        }
    }
    // The wheel over the card reads the plan, not the conversation.
    key(&mut app, &client, KeyCode::Home, NONE).await;
    let lines = app.lines((100, 40));
    let (column, row) = screen_cell(&lines, "Uploads that fail");
    let wheel = mouse(MouseEventKind::ScrollDown, column.into(), row.into());
    crate::input::mouse::handle_mouse(&mut app, wheel, &client)
        .await
        .unwrap();
    assert!(!frame_text(&app, (100, 40)).contains("Uploads that fail"));
    assert_eq!(app.viewport_offset, 0);
}

#[tokio::test]
async fn the_card_fits_any_terminal_in_every_language() {
    for (language, code, _) in crate::locale::Language::ALL {
        let (mut app, _) = presented().await;
        app.language = language;
        let client = offline_client();
        for writing in [false, true] {
            if writing {
                key(&mut app, &client, KeyCode::Char('r'), NONE).await;
                typed(&mut app, &client, &"a word ".repeat(40)).await;
            }
            for (width, height) in [(160, 50), (80, 24), (60, 16), (40, 12), (30, 8), (30, 5)] {
                let text = frame_text(&app, (width, height));
                assert!(text.contains("Retry failed"), "{code} {width}: {text}");
                for row in text.lines() {
                    assert!(
                        haarness_opentui::display_width(row) <= width as usize,
                        "{code} {width}x{height}: {row}"
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn an_approval_comes_first_and_another_clients_decision_closes_the_card() {
    let (mut app, thread) = presented().await;
    let client = offline_client();
    key(&mut app, &client, KeyCode::Esc, NONE).await;
    send(
        &mut app,
        &thread,
        "permission.requested",
        json!({"permissionId": "p-1", "tool": "bash", "input": {"command": "make"}, "patterns": []}),
    )
    .await;
    assert!(app.permission_focus);
    let text = frame_text(&app, (100, 40));
    assert!(!text.contains("waiting for your decision"), "{text}");
    assert!(
        text.contains("Permission needed") && !text.contains("Approve & build"),
        "{text}"
    );
    send(
        &mut app,
        &thread,
        "permission.resolved",
        json!({"permissionId": "p-1"}),
    )
    .await;
    assert!(app.plan_owns_keys());
    let resolved = json!({"id": "plan-1", "threadId": thread.id, "action": "approve"});
    send(&mut app, &thread, "plan_review.resolved", resolved).await;
    assert!(app.pending_plans.is_empty() && !app.plan_owns_keys());
    assert!(!frame_text(&app, (100, 40)).contains("Approve & build"));
}

#[tokio::test]
async fn a_plan_decided_elsewhere_first_closes_with_a_word() {
    let (mut app, _) = presented().await;
    let (client, seen) = recording_server(|line, _| {
        if line.starts_with("POST /v1/plan-reviews/") {
            (
                "404 Not Found",
                r#"{"error":{"code":"not_found","message":"plan review plan-1"}}"#.into(),
            )
        } else {
            ("200 OK", "[]".into())
        }
    })
    .await;
    key(&mut app, &client, KeyCode::Enter, NONE).await;
    assert!(requested(&seen)[0].starts_with("POST /v1/plan-reviews/plan-1 "));
    assert!(app.pending_plans.is_empty());
    assert_eq!(app.notice, "Already answered");
}

#[tokio::test]
async fn a_guest_reads_the_plan_and_is_told_who_decides() {
    let (mut app, _) = presented().await;
    let (client, seen) = server().await;
    let info = |capabilities: Vec<&str>| {
        serde_json::from_value(json!({
            "name": "pengby", "version": "0", "schemaVersion": "1",
            "serverInstanceId": uuid::Uuid::nil(), "capabilities": capabilities,
        }))
        .unwrap()
    };
    app.server_info = Some(info(vec![]));
    let text = frame_text(&app, (80, 24));
    assert!(text.contains("Only this chat's owner can decide"), "{text}");
    assert!(!text.contains("Approve & build"), "{text}");
    for code in [KeyCode::Enter, KeyCode::Char('a'), KeyCode::Char('r')] {
        key(&mut app, &client, code, NONE).await;
    }
    settle(&mut app, &client).await;
    assert!(sent(&seen).is_empty() && !app.plan_writing());
    app.server_info = Some(info(vec![PLAN_REVIEW_CAPABILITY]));
    assert!(frame_text(&app, (80, 24)).contains("Approve & build"));
}

fn call(sequence: u64, thread: &Thread, id: &str, arguments: Value) -> Item {
    message_item(
        sequence,
        thread,
        ItemData::ToolCall {
            call_id: id.into(),
            name: "present".into(),
            arguments,
            provider_metadata: Value::Null,
        },
    )
}

fn answer(sequence: u64, thread: &Thread, id: &str, shown: Value) -> Item {
    message_item(
        sequence,
        thread,
        ItemData::ToolResult {
            call_id: id.into(),
            name: "present".into(),
            output: "for the agent only".into(),
            is_error: false,
            metadata: json!({"present": shown}),
        },
    )
}

#[tokio::test]
async fn a_decided_plan_is_one_row_that_opens() {
    let thread = fixture_thread();
    let given = |action: &str| {
        json!({"kind": "plan", "title": "Retry failed uploads", "summary": "Twice more.",
            "body": "## Approach\n\nWrap the sender.", "targetAgent": "build",
            "switched": action == "approve", "action": action})
    };
    let mut revised = given("revise");
    revised["feedback"] = json!("Two attempts are enough");
    for (shown, said) in [
        (given("approve"), "Approved · Switched to build"),
        (given("approve_clear"), "Approved with fresh context"),
        (revised, "Changes requested"),
        (given("dismiss"), "Dismissed"),
    ] {
        let items = vec![
            call(1, &thread, "call-1", shown.clone()),
            answer(2, &thread, "call-1", shown),
        ];
        let result = items[1].id;
        let mut app = App::new(thread.clone(), vec![thread.clone()], items, vec![], vec![]);
        let text = frame_text(&app, (80, 24));
        assert!(
            text.contains("Plan · Retry failed uploads") && text.contains(said),
            "{text}"
        );
        assert_eq!(text.contains("Two attempts"), said == "Changes requested");
        assert!(!text.contains("Wrap the sender") && !text.contains("for the agent only"));
        app.expanded.insert(result);
        assert!(frame_text(&app, (80, 24)).contains("Wrap the sender"));
    }
}

#[tokio::test]
async fn a_fresh_context_is_a_line_of_its_own() {
    let thread = fixture_thread();
    let item = message_item(
        1,
        &thread,
        serde_json::from_value(json!({
            "type": "compaction",
            "summary": format!("{FRESH_CONTEXT_PREFIX}\n\n# Retry failed uploads"),
            "files_touched": [], "outstanding": [],
        }))
        .unwrap(),
    );
    let app = App::new(
        thread.clone(),
        vec![thread.clone()],
        vec![item],
        vec![],
        vec![],
    );
    let text = frame_text(&app, (80, 24));
    assert!(
        text.contains("── Fresh context · only the approved plan"),
        "{text}"
    );
}

#[tokio::test]
async fn a_report_is_a_small_block_with_its_parts_in_view() {
    let thread = fixture_thread();
    let files: Vec<Value> = (0..5)
        .map(|index| {
            json!({"path": format!("crates/uploader/src/a/very/long/folder/name/that/goes/on/part{index}.rs"),
                "additions": 10, "deletions": 1})
        })
        .collect();
    let shown = json!({
        "kind": "report", "title": "Uploads are tried again",
        "summary": "A failed upload is sent twice more before anybody is told.",
        "body": "## Notes\n\nThe cap is configurable.",
        "checks": [
            {"label": "42 tests", "status": "passed"},
            {"label": "typecheck", "status": "passed"},
            {"label": "lint", "status": "failed", "detail": "two warnings in old code"},
            {"label": "e2e", "status": "skipped"},
        ],
        "files": files,
        "nextSteps": ["Add a metric for retries"],
    });
    let items = vec![
        call(1, &thread, "call-1", shown.clone()),
        answer(2, &thread, "call-1", shown),
    ];
    let result = items[1].id;
    let mut app = App::new(thread.clone(), vec![thread.clone()], items, vec![], vec![]);
    for (width, height) in [(80, 30), (120, 36)] {
        let text = frame_text(&app, (width, height));
        for part in [
            "Uploads are tried again",
            "✓ 42 tests",
            "✗ lint",
            "– e2e",
            "lint: two warnings in old code",
            "5 files  +50 −5",
            "part0.rs",
            "+3 more",
            "▸ Details",
            "→ Add a metric for retries",
        ] {
            assert!(text.contains(part), "{part} at {width}: {text}");
        }
        assert!(!text.contains("The cap is") && !text.contains("part4.rs"));
        // Both sides of the border line up.
        let rows: Vec<_> = text
            .lines()
            .filter(|row| row.trim_end().ends_with(['│', '╮', '╯']))
            .map(|row| haarness_opentui::display_width(row.trim_end()))
            .collect();
        assert!(rows.len() > 8, "{text}");
        assert!(rows.iter().all(|wide| *wide == rows[0]), "{text}");
        assert!(rows[0] <= width as usize);
    }
    app.expanded.insert(result);
    let text = frame_text(&app, (120, 50));
    assert!(
        text.contains("The cap is") && text.contains("part4.rs"),
        "{text}"
    );

    // What it suggests goes to the prompt, for the person to send.
    let lines = app.lines((120, 50));
    let (column, row) = screen_cell(&lines, "Add a metric for retries");
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        let event = mouse(kind, column.into(), row.into());
        crate::input::mouse::handle_mouse(&mut app, event, &offline_client())
            .await
            .unwrap();
    }
    assert_eq!(app.composer.text(), "Add a metric for retries");
}
