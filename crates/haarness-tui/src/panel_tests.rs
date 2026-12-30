//! Number keys on the approval card, and what the sidebar lists: running
//! subagents only, and the workflows that are not over.
use super::background_tests::{recording_server, requested};
use super::reply_files_tests::mouse;
use super::*;
use crate::state::PermissionChoice;
use crate::view::frame::HitTarget;
use haarness_protocol::{PermissionOptionInfo, PermissionOptionKind, WorkflowRunStatus};
use std::time::{Duration, Instant};

/// A chat with an approval waiting that offers `Allow once`, `Always`, `This
/// folder`, `Repository`, `Reject` and `Once + Auto`, in that order.
async fn asking() -> App {
    let thread = fixture_thread();
    let mut app = App::new(thread.clone(), vec![thread.clone()], vec![], vec![], vec![]);
    app.reduce(
        outside_write_event(&thread, "perm-numbers"),
        &offline_client(),
    )
    .await
    .unwrap();
    assert!(app.permission_focus);
    app
}

/// Press a character `after` the moment `start`.
async fn press_at(
    app: &mut App,
    client: &crate::api::ApiClient,
    character: char,
    start: Instant,
    after: Duration,
) {
    crate::input::handle_key_at(
        app,
        KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE),
        start + after,
        client,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_number_picks_the_choice_in_that_place_as_its_letter_does() {
    let app = asking().await;
    let choices = PermissionChoice::available(&app);
    let letters: String = choices.iter().map(|choice| choice.key()).collect();
    assert_eq!(letters, "yawrnu");
    for (index, letter) in letters.chars().enumerate() {
        let number = char::from_digit(u32::try_from(index + 1).unwrap(), 10).unwrap();
        let (mut by_number, mut by_letter) = (asking().await, asking().await);
        press_key(&mut by_number, KeyCode::Char(number)).await;
        press_key(&mut by_letter, KeyCode::Char(letter)).await;
        assert_eq!(by_number.confirm_always, by_letter.confirm_always);
        assert_eq!(
            by_number.permission_selection,
            by_letter.permission_selection
        );
        assert_eq!(by_number.notice, by_letter.notice);
        let settling = |app: &App| app.permission_settling.as_ref().map(|answer| answer.letter);
        assert_eq!(settling(&by_number), settling(&by_letter));
        assert_eq!(
            settling(&by_number).is_some(),
            matches!(letter, 'y' | 'n'),
            "{number} answers on one key only where {letter} does"
        );
        assert_eq!(by_number.pending_permissions.len(), 1, "nothing sent yet");
        assert!(by_number.composer.is_empty());
        assert_eq!(
            frame_text(&by_number, (120, 40)),
            frame_text(&by_letter, (120, 40))
        );
    }
}

#[tokio::test]
async fn a_number_sends_the_answer_of_its_place() {
    for (number, enter, decision) in [
        ('1', false, "\"once\""),
        ('5', false, "\"reject\""),
        ('2', true, "\"always\""),
        ('3', true, "\"always_workspace\""),
    ] {
        let mut app = asking().await;
        let (client, seen) = recording_server(|_, _| ("200 OK", "{}".into())).await;
        press_key(&mut app, KeyCode::Char(number)).await;
        assert_eq!(app.pending_permissions.len(), 1);
        if enter {
            crate::input::handle_key(
                &mut app,
                KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                &client,
            )
            .await
            .unwrap();
        } else {
            settle(&mut app, &client).await;
        }
        assert!(app.pending_permissions.is_empty(), "{number}");
        let seen = seen.lock().unwrap();
        assert!(
            seen.iter().any(|(line, body)| {
                line.contains("/permissions/perm-numbers") && body.contains(decision)
            }),
            "{number}: {seen:?}"
        );
    }
}

#[tokio::test]
async fn numbers_that_begin_a_message_answer_nothing() {
    for message in [
        "1 more thing",
        "2 files are wrong",
        "11 tests fail",
        "22 of them",
        "2a is the section",
        "100% sure?",
        "7 is not a choice",
        "0 idea",
        "1y",
    ] {
        let mut app = asking().await;
        type_text(&mut app, message, &offline_client()).await;
        assert_eq!(app.composer.text(), message);
        assert_eq!(app.pending_permissions.len(), 1, "{message}");
        assert_eq!(app.confirm_always, None, "{message}");
        assert_eq!(app.permission_selection, 0, "{message}");
        assert!(!app.auto_permissions && !app.permission_focus, "{message}");
    }
}

/// Once a lasting answer is staged the chips are Confirm and Cancel, so a
/// number, however long after, neither confirms it nor picks another.
#[tokio::test]
async fn a_number_never_confirms_a_lasting_answer() {
    let client = offline_client();
    let start = Instant::now();
    for (staged, second) in [('2', '2'), ('2', '1'), ('a', '1'), ('a', '2'), ('6', '6')] {
        let mut app = asking().await;
        press_at(&mut app, &client, staged, start, Duration::ZERO).await;
        assert!(app.confirm_always.is_some());
        press_at(&mut app, &client, second, start, Duration::from_secs(5)).await;
        assert_eq!(app.pending_permissions.len(), 1, "{staged}{second}");
        assert_eq!(app.confirm_always, None, "{staged}{second}");
        assert!(!app.auto_permissions);
        assert_eq!(app.composer.text(), format!("{staged}{second}"));
    }
    // Staged with Enter on its chip, too.
    let mut app = asking().await;
    press_key(&mut app, KeyCode::Right).await;
    press_key(&mut app, KeyCode::Enter).await;
    assert_eq!(app.confirm_always, Some('a'));
    press_key(&mut app, KeyCode::Char('1')).await;
    assert_eq!(app.pending_permissions.len(), 1);
    assert_eq!(app.confirm_always, None);
    // The letter the notice names does, once the card could be read.
    let (client, seen) = recording_server(|_, _| ("200 OK", "{}".into())).await;
    let mut app = asking().await;
    press_at(&mut app, &client, '2', start, Duration::ZERO).await;
    press_at(&mut app, &client, 'a', start, Duration::from_secs(1)).await;
    assert!(app.pending_permissions.is_empty());
    assert!(seen.lock().unwrap()[0].1.contains("\"always\""));
}

#[tokio::test]
async fn numbers_stay_text_in_the_prompt_and_in_a_dialog() {
    // The prompt has the keyboard: a message in progress when the card came.
    let thread = fixture_thread();
    let mut app = App::new(thread.clone(), vec![thread.clone()], vec![], vec![], vec![]);
    let client = offline_client();
    type_text(&mut app, "no, use port ", &client).await;
    app.reduce(outside_write_event(&thread, "perm-numbers"), &client)
        .await
        .unwrap();
    assert!(!app.permission_focus);
    type_text(&mut app, "1234", &client).await;
    assert_eq!(app.composer.text(), "no, use port 1234");
    assert!(app.permission_settling.is_none() && app.confirm_always.is_none());

    // A dialog is open over the card: its filter takes the number.
    let mut app = asking().await;
    app.open_overlay(crate::state::Overlay::Commands);
    for number in ['1', '2', '5'] {
        press_key(&mut app, KeyCode::Char(number)).await;
    }
    assert_eq!(app.overlay_filter, "125");
    assert!(app.permission_settling.is_none() && app.confirm_always.is_none());
    assert_eq!(app.pending_permissions.len(), 1);
}

/// An engine's own answers: the number on a chip is its place, so the chips
/// read in order and each number does what it says.
#[tokio::test]
async fn an_engines_chips_show_and_take_the_number_of_their_place() {
    let option = |id: &str, label: &str, kind| PermissionOptionInfo {
        id: id.into(),
        label: label.into(),
        kind,
        description: None,
    };
    let thread = fixture_thread();
    let mut pending = pending_permission_fixture(&thread, "engine-numbers");
    pending.engine_name = Some("Codex".into());
    pending.options = vec![
        option("deny", "No", PermissionOptionKind::RejectOnce),
        option("later", "Ask me later", PermissionOptionKind::Other),
        option(
            "session",
            "For this session",
            PermissionOptionKind::AllowAlways,
        ),
        option("prefix", "This prefix", PermissionOptionKind::AllowAlways),
        option("yes", "Yes", PermissionOptionKind::AllowOnce),
    ];
    let new_app = || {
        let mut app = App::new(thread.clone(), vec![thread.clone()], vec![], vec![], vec![]);
        app.pending_permissions = vec![pending.clone()];
        app.permission_focus = true;
        app
    };
    let app = new_app();
    let keys: String = PermissionChoice::available(&app)
        .iter()
        .map(|choice| choice.key())
        .collect();
    assert_eq!(keys, "y2a4n", "yes, later, session, prefix, no");
    let card = frame_text(&app, (120, 40));
    assert!(card.contains("Ask me later  2"), "{card}");
    assert!(card.contains("This prefix  4"), "{card}");
    for (number, id) in [('1', "yes"), ('2', "later"), ('5', "deny")] {
        let mut app = new_app();
        let (client, seen) = recording_server(|_, _| ("200 OK", "{}".into())).await;
        press_at(&mut app, &client, number, Instant::now(), Duration::ZERO).await;
        settle(&mut app, &client).await;
        assert!(app.pending_permissions.is_empty(), "{number}");
        let body = seen.lock().unwrap()[0].1.clone();
        assert!(body.contains(&format!("\"{id}\"")), "{number}: {body}");
    }
    // A lasting one waits, and the digit it shows confirms it once read.
    let start = Instant::now();
    let mut app = new_app();
    let (client, seen) = recording_server(|_, _| ("200 OK", "{}".into())).await;
    press_at(&mut app, &client, '4', start, Duration::ZERO).await;
    assert_eq!(app.confirm_always, Some('4'));
    assert!(app.notice.contains("enter or 4 confirms"), "{}", app.notice);
    press_at(&mut app, &client, '4', start, Duration::from_secs(1)).await;
    assert!(app.pending_permissions.is_empty());
    assert!(seen.lock().unwrap()[0].1.contains("\"prefix\""));
}

#[tokio::test]
async fn the_card_says_which_numbers_answer() {
    let app = asking().await;
    let card = frame_text(&app, (120, 40));
    assert!(card.contains("1-6 answer"), "{card}");
}

fn child_task(state: &str) -> crate::state::ChildTask {
    crate::state::ChildTask {
        child_thread_id: ThreadId::new(),
        child_turn_id: None,
        invoked_turn_id: None,
        state: state.into(),
        tool_calls: 1,
        last_tool: Some("read".into()),
        started_at: Some(Utc::now()),
        call_sequence: None,
        engine: None,
    }
}

fn sidebar(app: &App) -> String {
    crate::view::sidebar::sidebar_lines(app, 38, 60)
        .lines
        .iter()
        .map(|line| line_text(line) + "\n")
        .collect()
}

#[tokio::test]
async fn the_sidebar_can_list_only_the_subagents_still_running() {
    let thread = fixture_thread();
    let mut app = App::new(thread.clone(), vec![thread], vec![], vec![], vec![]);
    let client = offline_client();
    for (call, state) in [
        ("busy", "running"),
        ("asks", "waiting_permission"),
        ("behind", "background"),
        ("over", "done"),
        ("broke", "failed"),
    ] {
        app.children.insert(call.into(), child_task(state));
    }
    let listed = |app: &App| -> Vec<String> {
        let mut calls: Vec<String> = crate::view::sidebar::sidebar_lines(app, 38, 60)
            .tags
            .into_iter()
            .filter_map(|(_, target)| match target {
                HitTarget::TaskOpen(call) => Some(call),
                _ => None,
            })
            .collect();
        calls.sort();
        calls.dedup();
        calls
    };
    assert!(!app.active_subagents_only, "off until chosen");
    assert_eq!(listed(&app), ["asks", "behind", "broke", "busy", "over"]);
    app.execute_command("/sidebar-agents", &client)
        .await
        .unwrap();
    assert!(app.active_subagents_only);
    assert_eq!(app.notice, "Sidebar shows running subagents only");
    assert_eq!(listed(&app), ["asks", "behind", "busy"]);
    assert!(crate::config::load_active_subagents_only(), "kept");
    // Only finished ones left: the whole section goes, heading and all.
    app.children.retain(|call, _| call == "over");
    assert!(!sidebar(&app).contains("agents"), "{}", sidebar(&app));
    app.execute_command("/sidebar-agents all", &client)
        .await
        .unwrap();
    assert!(!app.active_subagents_only);
    assert_eq!(listed(&app), ["over"]);
    assert!(!crate::config::load_active_subagents_only());
    app.execute_command("/sidebar-agents some", &client)
        .await
        .unwrap();
    assert!(app.notice.starts_with("Usage: /sidebar-agents"));
    assert!(!app.active_subagents_only);
    // It is in the command palette.
    app.open_overlay(crate::state::Overlay::Commands);
    type_text(&mut app, "sidebar", &client).await;
    assert!(frame_text(&app, (120, 40)).contains("/sidebar-agents"));
}

fn launched(
    chat: ThreadId,
    name: &str,
    status: WorkflowRunStatus,
    step: Option<&str>,
) -> haarness_protocol::WorkflowRun {
    let mut run = fixture_workflow_run(name, status);
    run.definition.launch_thread_id = Some(chat);
    run.thread_id = Some(ThreadId::new());
    run.phase = step.map(str::to_owned);
    run
}

/// `workflow.updated` as the server sends it: on the run's own chat, under
/// the chat that started the run.
fn workflow_event(run: &haarness_protocol::WorkflowRun) -> haarness_protocol::EventEnvelope {
    fixture_event(
        "workflow.updated",
        run.thread_id.unwrap(),
        run.definition.launch_thread_id.unwrap(),
        serde_json::json!({"info": run}),
    )
}

#[tokio::test]
async fn the_sidebar_follows_the_conversations_workflows_while_they_are_active() {
    let (chat, elsewhere) = (fixture_thread(), fixture_thread());
    let subagent = Thread {
        parent_id: Some(chat.id),
        is_subagent: true,
        ..fixture_thread()
    };
    let mut app = App::new(
        chat.clone(),
        vec![chat.clone(), elsewhere.clone(), subagent.clone()],
        vec![],
        vec![],
        vec![],
    );
    let client = offline_client();
    assert!(!sidebar(&app).contains("workflows"));

    let mut release = launched(
        chat.id,
        "release",
        WorkflowRunStatus::Running,
        Some("build images"),
    );
    app.reduce(workflow_event(&release), &client).await.unwrap();
    let shown = sidebar(&app);
    assert!(shown.contains("▾ workflows"), "{shown}");
    assert!(shown.contains("release"), "{shown}");
    assert!(shown.contains("build images · running"), "{shown}");

    // The step moves on, and a paused run says so.
    release.phase = Some("publish".into());
    release.status = WorkflowRunStatus::Paused;
    app.reduce(workflow_event(&release), &client).await.unwrap();
    let shown = sidebar(&app);
    assert!(shown.contains("publish · paused"), "{shown}");
    assert!(!shown.contains("build images"), "{shown}");

    // One a subagent started belongs here; another chat's does not.
    let audit = launched(subagent.id, "audit", WorkflowRunStatus::Running, None);
    app.reduce(workflow_event(&audit), &client).await.unwrap();
    let foreign = launched(elsewhere.id, "foreign", WorkflowRunStatus::Running, None);
    app.reduce(workflow_event(&foreign), &client).await.unwrap();
    app.upsert_workflow_run(foreign);
    let shown = sidebar(&app);
    assert!(shown.contains("audit"), "{shown}");
    assert!(!shown.contains("foreign"), "{shown}");

    // Folded like any section, and gone once nothing is active.
    app.sidebar_collapsed
        .insert(crate::view::sidebar::SECTION_WORKFLOWS);
    let shown = sidebar(&app);
    assert!(shown.contains("▸ workflows"), "{shown}");
    assert!(!shown.contains("release"), "{shown}");
    app.sidebar_collapsed.clear();
    for (mut run, ending) in [
        (release, WorkflowRunStatus::Completed),
        (audit, WorkflowRunStatus::Failed),
    ] {
        run.status = ending;
        app.reduce(workflow_event(&run), &client).await.unwrap();
    }
    let shown = sidebar(&app);
    assert!(!shown.contains("workflows"), "{shown}");
    assert!(!shown.contains("release"), "{shown}");
}

#[tokio::test]
async fn a_workflow_in_the_sidebar_opens_the_workflow_list_on_that_run() {
    let chat = fixture_thread();
    let runs: Vec<_> = ["first", "second", "third"]
        .iter()
        .map(|name| launched(chat.id, name, WorkflowRunStatus::Running, Some("verify")))
        .collect();
    let wanted = runs[1].id;
    let (list, catalog) = (
        serde_json::to_string(&runs).unwrap(),
        serde_json::to_string(&haarness_protocol::WorkflowListResponse {
            workflows: vec![],
            invalid: vec![],
        })
        .unwrap(),
    );
    let (client, seen) = recording_server(move |line, _| {
        (
            "200 OK",
            if line.contains("/v1/workflows/runs") {
                list.clone()
            } else {
                catalog.clone()
            },
        )
    })
    .await;
    // Not the home screen, which has no sidebar.
    let items = vec![message_item(
        1,
        &chat,
        ItemData::AssistantMessage {
            text: "started them".into(),
            note: false,
        },
    )];
    let mut app = App::new(chat.clone(), vec![chat.clone()], items, vec![], vec![]);
    app.hydrate_workflow_runs(&client).await;
    let tree = format!("GET /v1/workflows/runs?tree={}&limit=50 ", chat.id);
    assert!(requested(&seen).iter().any(|line| line.starts_with(&tree)));
    let _ = app.lines((160, 48));
    let (row, column) = {
        let rows = app.hit_rows.borrow();
        let hit = rows
            .iter()
            .find(|hit| hit.target == HitTarget::WorkflowList(wanted))
            .expect("a row for the run");
        (hit.row, hit.start + 3)
    };
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        crate::input::mouse::handle_mouse(&mut app, mouse(kind, column, row), &client)
            .await
            .unwrap();
    }
    let crate::state::Overlay::Options {
        kind: crate::state::OptionsKind::WorkflowDashboard,
        entries,
        ..
    } = &app.overlay
    else {
        panic!("the workflow list opens");
    };
    assert_eq!(entries[app.selection].value, format!("run:{wanted}"));
}
