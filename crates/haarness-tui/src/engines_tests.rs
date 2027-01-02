//! External engines in the terminal: what is offered, what is drawn, and
//! what a chat on one can and cannot do. The engines here are made up, since
//! nothing in this client may know one by name.
use super::*;
use crate::state::{EngineWork, OptionsKind, Overlay};
use haarness_protocol::{ApprovalMode, EngineInfo, EngineRef, ThreadCapabilities};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

/// What a terminal of `size` shows, drawn into OpenTUI's own buffer.
pub(super) fn screen(app: &App, size: (u32, u32)) -> String {
    let lines = app.lines(size);
    for (row, line) in lines.iter().enumerate() {
        assert!(
            line.width() <= size.0 as usize,
            "row {row} is {} cells wide in {}: {}",
            line.width(),
            size.0,
            line.text()
        );
    }
    haarness_opentui::Renderer::new(size.0, size.1, true)
        .unwrap()
        .snapshot_lines(&lines)
}

pub(super) fn row_with<'a>(drawn: &'a str, words: &str) -> &'a str {
    drawn
        .lines()
        .find(|row| row.contains(words))
        .unwrap_or_else(|| panic!("{words:?} is not in\n{drawn}"))
}

/// The colour `words` are drawn in, wherever they are on the screen.
fn colour_of(app: &App, size: (u32, u32), words: &str) -> Color {
    app.lines(size)
        .iter()
        .flat_map(|line| line.spans.clone())
        .find(|span| span.text.contains(words))
        .unwrap_or_else(|| panic!("{words:?} has no span of its own"))
        .fg
}

/// An engine that is on, signed in and able to do nothing extra.
fn engine(id: &str, name: &str) -> EngineInfo {
    serde_json::from_value(json!({
        "id": id, "driverId": id, "name": name, "description": format!("{name} for tests"),
        "protocol": "acp", "builtin": true, "available": true, "enabled": true,
        "autoDelegate": false, "directEnabled": true, "delegateEnabled": true, "hostMcp": true,
        "aliases": [id], "version": "1.4.2", "binary": format!("/opt/{id}"),
        "sandboxDescription": "", "continuationGroup": id, "authStatus": "authenticated",
        "models": [
            {"id":"large","name":"Large","contextWindow":200_000},
            {"id":"small","name":"Small"},
        ],
        "defaultModel": "large",
    }))
    .unwrap()
}

fn on(engine: &EngineInfo) -> EngineRef {
    EngineRef::External {
        instance_id: engine.id.clone(),
        driver_id: engine.driver_id.clone(),
    }
}

fn knows_engines(app: &mut App, engines: Vec<EngineInfo>) {
    app.server_info = Some(side_server_info(vec!["engines.v1".into()]));
    app.engines.list = engines;
}

fn native_app() -> App {
    let mut app = selector_fixture();
    knows_engines(
        &mut app,
        vec![engine("birch", "Birch Agent"), engine("cedar", "Cedar")],
    );
    app
}

/// A chat on the engine Birch Agent with `able` capabilities.
fn engine_app(able: ThreadCapabilities) -> App {
    let mut app = native_app();
    app.engines.list[0].capabilities = able.clone();
    app.thread.engine = Some(Box::new(on(&app.engines.list[0])));
    app.thread.capabilities = Some(Box::new(able));
    app.thread.provider = "birch".into();
    app.thread.model = "large".into();
    app.threads[0] = app.thread.clone();
    app
}

fn say(app: &mut App, text: &str) {
    let item = message_item(
        1,
        &app.thread,
        ItemData::UserMessage {
            text: text.into(),
            attachments: vec![],
            queued: false,
            synthetic: false,
            command_line: None,
            hook: None,
        },
    );
    app.items.push(item);
}

pub(super) fn type_in(app: &mut App, text: &str) {
    for character in text.chars() {
        app.composer.insert_char(character);
    }
}

pub(super) async fn press(app: &mut App, client: &crate::api::ApiClient, code: KeyCode) {
    let key = KeyEvent::new(code, KeyModifiers::NONE);
    crate::input::handle_key(app, key, client).await.unwrap();
}

pub(super) type Asked = Arc<Mutex<Vec<(String, Value)>>>;

/// What any server says of a chat with nothing in it.
fn ordinary(line: &str) -> Option<Value> {
    let path = line.strip_prefix("GET /v1/")?;
    if path == "info" {
        let info = side_server_info(vec![
            "engines.v1".into(),
            haarness_protocol::INPUT_QUEUE_CAPABILITY.into(),
        ]);
        return serde_json::to_value(info).ok();
    }
    if path.ends_with("/input/queue") {
        return Some(json!({"revision":0,"items":[]}));
    }
    ["/items", "/todos", "/activity", "/background", "/commands"]
        .iter()
        .any(|part| path.ends_with(part))
        .then(|| json!([]))
}

/// A server that answers `"<METHOD> <path>"` with what `answer` gives for it
/// and its body, 404 where that is nothing, and keeps what was asked.
pub(super) async fn serving(
    answer: impl Fn(&str, &Value) -> Option<Value> + Send + Sync + 'static,
) -> (crate::api::ApiClient, Asked) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let asked = Asked::default();
    let (kept, answer) = (Arc::clone(&asked), Arc::new(answer));
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let (kept, answer) = (Arc::clone(&kept), Arc::clone(&answer));
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut chunk = [0_u8; 4096];
                let (head, body) = loop {
                    let read = socket.read(&mut chunk).await.unwrap_or(0);
                    if read == 0 {
                        return;
                    }
                    request.extend_from_slice(&chunk[..read]);
                    let Some(end) = request.windows(4).position(|part| part == b"\r\n\r\n") else {
                        continue;
                    };
                    let head = String::from_utf8_lossy(&request[..end]).into_owned();
                    let length = head
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|value| value.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if request.len() >= end + 4 + length {
                        break (head, request[end + 4..].to_vec());
                    }
                };
                let line: Vec<_> = head.split_whitespace().take(2).collect();
                let line = line.join(" ");
                let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let (status, said) = match answer(&line, &body).or_else(|| ordinary(&line)) {
                    Some(said) => ("200 OK", said),
                    None => (
                        "404 Not Found",
                        json!({"error":{"message": format!("nothing at {line}")}}),
                    ),
                };
                kept.lock().unwrap().push((line, body));
                let said = said.to_string();
                let _ = socket
                    .write_all(
                        format!(
                            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{said}",
                            said.len()
                        )
                        .as_bytes(),
                    )
                    .await;
            });
        }
    });
    let client = crate::api::ApiClient::new(&format!("http://{address}"), "test-token").unwrap();
    (client, asked)
}

pub(super) fn asked_for(asked: &Asked, line: &str) -> Vec<Value> {
    asked
        .lock()
        .unwrap()
        .iter()
        .filter(|(asked, _)| asked == line)
        .map(|(_, body)| body.clone())
        .collect()
}

fn handoff_item(sequence: u64, thread: &Thread, from: &str, to: &str) -> Item {
    message_item(
        sequence,
        thread,
        serde_json::from_value(json!({
            "type": "handoff", "from_name": from, "to_name": to, "summary": "What was said so far",
        }))
        .unwrap(),
    )
}

#[test]
fn a_handoff_is_a_rule_across_the_chat_with_both_engines_in_its_middle() {
    let mut app = native_app();
    say(&mut app, "Start here");
    let divider = handoff_item(2, &app.thread, "Pengby", "Birch Agent");
    app.items.push(divider);

    let drawn = screen(&app, (100, 24));
    let row = row_with(&drawn, "⇄ Handed off from Pengby to Birch Agent").trim_end();
    let (left, right) = row
        .split_once("⇄ Handed off from Pengby to Birch Agent")
        .unwrap();
    let (left, right) = (left.matches('─').count(), right.matches('─').count());
    assert!(
        left > 10 && right.abs_diff(left) <= 1,
        "{left} and {right}: {row}"
    );
    assert!(!drawn.contains("What was said so far"), "{drawn}");

    // A name cannot reorder the divider, and a narrow one stays one row.
    let spoofed = handoff_item(
        3,
        &app.thread,
        "Pengby",
        "Birch\u{202e}Agent with a long name",
    );
    app.items.push(spoofed);
    let drawn = screen(&app, (100, 24));
    assert!(drawn.contains("Birch[U+202E RLO]Agent"), "{drawn}");
    let narrow = screen(&app, (38, 24));
    assert_eq!(narrow.matches('⇄').count(), 2, "{narrow}");
}

fn engine_request(thread: ThreadId, root: ThreadId) -> haarness_protocol::EventEnvelope {
    fixture_event(
        "permission.requested",
        thread,
        root,
        json!({
            "permissionId": "ask-1",
            "operation": "bash:rm -rf build",
            "permission": "bash",
            "patterns": ["rm -rf build"],
            "alwaysPatterns": [],
            "detail": {"command": "echo ok\u{202e}cod.sh \u{200b}&& rm -rf build"},
            "engineName": "Birch Agent",
            "subagentTitle": "Sweep out old artifacts",
            "overrideReason": "This removes files outside the project.",
            "options": [
                {"id":"yes-1","label":"Yes, this time","kind":"allow_once"},
                {"id":"yes-2","label":"Yes, and stop asking for rm","kind":"allow_always"},
                {"id":"no-1","label":"No, tell it why","kind":"reject_once"},
            ],
        }),
    )
}

#[tokio::test]
async fn an_engines_request_names_who_asks_marks_hidden_characters_and_sends_its_own_answer_back() {
    let (client, asked) = serving(|line, _| {
        line.starts_with("POST /v1/permissions/ask-1")
            .then(|| json!({}))
    })
    .await;
    let mut app = native_app();
    say(&mut app, "Clean up");
    // A delegated chat asks: its parent, which is on screen, shows it.
    let child = Thread {
        is_subagent: true,
        parent_id: Some(app.thread.id),
        engine: Some(Box::new(on(&app.engines.list[0]))),
        ..fixture_thread()
    };
    app.threads.push(child.clone());
    // A server that does not say whether Yolo answers keeps what the engine
    // leaves to a person with one.
    app.yolo = true;
    app.reduce(engine_request(child.id, app.thread.id), &client)
        .await
        .unwrap();
    assert!(
        asked.lock().unwrap().is_empty(),
        "{:?}",
        asked.lock().unwrap()
    );

    let size = (110, 40);
    let drawn = screen(&app, size);
    for words in [
        "Birch Agent wants to",
        "Sweep out old artifacts",
        "echo ok[U+202E RLO]cod.sh [U+200B ZWSP]&& rm -rf build",
        "This removes files outside the project.",
        "Yes, this time",
        "Yes, and stop asking for rm",
        "No, tell it why",
    ] {
        assert!(drawn.contains(words), "{words:?} is not in\n{drawn}");
    }
    assert!(!drawn.contains('\u{202e}') && !drawn.contains('\u{200b}'));
    assert_eq!(colour_of(&app, size, "[U+202E RLO]"), app.theme.accent);
    assert_ne!(colour_of(&app, size, "echo ok"), app.theme.accent);

    // The letter again says it was no word begun.
    press(&mut app, &client, KeyCode::Char('y')).await;
    press(&mut app, &client, KeyCode::Char('y')).await;
    let line = asked.lock().unwrap()[0].0.clone();
    assert_eq!(
        asked_for(&asked, &line),
        [json!({"decision":"once","feedback":null,"optionId":"yes-1"})]
    );
    assert!(app.pending_permissions.is_empty());
}

/// `--yolo` answers an engine once where the server says so, also what the
/// engine itself leaves to a person.
#[tokio::test]
async fn yolo_answers_an_engines_request_where_the_server_says_so() {
    let (client, asked) = serving(|line, _| {
        line.starts_with("POST /v1/permissions/ask-1")
            .then(|| json!({}))
    })
    .await;
    for answers in [false, true] {
        let mut app = native_app();
        app.yolo = true;
        let mut event = engine_request(app.thread.id, app.thread.id);
        event.payload["yoloAnswers"] = json!(answers);
        app.reduce(event, &client).await.unwrap();
        assert_eq!(app.pending_permissions.is_empty(), answers);
        assert_eq!(asked.lock().unwrap().len(), usize::from(answers));
    }
    let line = asked.lock().unwrap()[0].0.clone();
    let body = &asked_for(&asked, &line)[0];
    assert_eq!(body["decision"], "once");
    assert!(body["optionId"].is_null(), "{body}");
}

#[tokio::test]
async fn an_answer_that_lasts_is_confirmed_and_a_no_is_the_engines_own() {
    let (client, asked) = serving(|_, _| Some(json!({}))).await;
    for (keys, decision, option) in [
        (vec![KeyCode::Char('a'), KeyCode::Enter], "always", "yes-2"),
        (vec![KeyCode::Esc], "reject", "no-1"),
    ] {
        asked.lock().unwrap().clear();
        let mut app = native_app();
        app.reduce(engine_request(app.thread.id, app.thread.id), &client)
            .await
            .unwrap();
        for (at, key) in keys.iter().enumerate() {
            assert!(asked.lock().unwrap().is_empty(), "answered after {at} keys");
            press(&mut app, &client, *key).await;
            if at + 1 < keys.len() {
                let drawn = screen(&app, (110, 40));
                assert!(drawn.contains("remembers this answer"), "{drawn}");
            }
        }
        let sent = asked.lock().unwrap()[0].1.clone();
        assert_eq!(sent["decision"], decision, "{sent}");
        assert_eq!(sent["optionId"], option, "{sent}");
    }
}

#[tokio::test]
async fn an_at_sign_offers_the_engines_that_take_work_and_writes_their_name() {
    let client = offline_client();
    let mut app = native_app();
    app.engines.list[1].delegate_enabled = false;
    type_in(&mut app, "@bir");
    crate::input::refresh_mentions(&mut app, &client);
    crate::file_search::answered(&mut app, &client).await;
    assert_eq!(app.mention_suggestions, ["engine://birch"]);
    assert!(app.engine_mentions("ced").is_empty(), "Cedar takes no work");
    let drawn = screen(&app, (100, 30));
    let row = row_with(&drawn, "@birch");
    assert!(row.contains("engine · Birch Agent"), "{row}");

    press(&mut app, &client, KeyCode::Enter).await;
    assert_eq!(app.composer.text(), "@birch ");
    assert!(app.attachments.is_empty());

    // What starts with the word typed is meant before what only holds it.
    let mut app = native_app();
    let mut codex = engine("codex", "Codex");
    codex.aliases = vec!["openai codex".into()];
    app.engines.list = vec![engine("claude-code", "Claude Code"), codex];
    type_in(&mut app, "@cod");
    crate::input::refresh_mentions(&mut app, &client);
    crate::file_search::answered(&mut app, &client).await;
    assert_eq!(
        app.mention_suggestions,
        ["engine://codex", "engine://claude-code"]
    );
    press(&mut app, &client, KeyCode::Enter).await;
    assert_eq!(app.composer.text(), "@codex ");

    // Planning reads only, and an engine's chat has no one to hand on to.
    let plan = app
        .agents
        .iter()
        .position(|agent| agent.id == "plan")
        .unwrap();
    app.pick_agent(plan);
    assert!(app.engine_mentions("").is_empty());
    let app = engine_app(ThreadCapabilities::default());
    assert!(app.engine_mentions("").is_empty());
}

#[tokio::test]
async fn the_model_picker_has_a_shelf_for_engines_and_a_new_chat_starts_on_the_one_picked() {
    let mut app = native_app();
    app.engines.list[1].auth_status = haarness_protocol::EngineAuthStatus::SignedOut;
    app.engines.list[1].models.clear();
    app.engines.list.push(EngineInfo {
        direct_enabled: false,
        ..engine("dogwood", "Dogwood")
    });
    app.open_overlay(Overlay::Models);
    let drawn = screen(&app, (110, 40));
    let at = |words: &str| {
        drawn
            .lines()
            .position(|row| row.contains(words))
            .unwrap_or_else(|| panic!("{words:?} is not in\n{drawn}"))
    };
    assert!(at("Pengby") < at("gpt-5.4-mini"), "{drawn}");
    assert!(at("gpt-5.4-mini") < at("External engines"), "{drawn}");
    assert!(
        at("External engines") < at("Birch Agent default"),
        "{drawn}"
    );
    assert!(at("Birch Agent · Large") < at("Cedar default"), "{drawn}");
    assert!(
        row_with(&drawn, "Birch Agent default").contains("v1.4.2"),
        "{drawn}"
    );
    assert!(
        row_with(&drawn, "Birch Agent · Large").contains("200K context"),
        "{drawn}"
    );
    assert!(
        row_with(&drawn, "Cedar default").contains("Sign in needed"),
        "{drawn}"
    );
    assert!(!drawn.contains("Dogwood"), "{drawn}");

    let bound = Thread {
        engine: Some(Box::new(on(&app.engines.list[0]))),
        provider: "birch".into(),
        model: "small".into(),
        ..fixture_thread()
    };
    let answer = serde_json::to_value(&bound).unwrap();
    let threads = json!([bound]);
    let (client, asked) = serving(move |line, _| match line {
        "POST /v1/threads" => Some(answer.clone()),
        "GET /v1/threads" => Some(threads.clone()),
        _ => None,
    })
    .await;
    app.thread.title = haarness_protocol::UNTITLED_CHAT_TITLE.into();
    type_in(&mut app, "words not sent yet");
    app.overlay_filter = "birch small".into();
    app.selection = 0;
    press(&mut app, &client, KeyCode::Enter).await;
    let sent = asked_for(&asked, "POST /v1/threads");
    assert_eq!(sent.len(), 1, "{:?}", asked.lock().unwrap());
    assert_eq!(
        sent[0]["engine"],
        json!({"type":"external","instanceId":"birch","driverId":"birch"})
    );
    assert_eq!(sent[0]["model"], "small");
    assert_eq!(app.thread.id, bound.id);
    assert_eq!(app.composer.text(), "words not sent yet");
    let band = screen(&app, (110, 40));
    let band = band.trim_end().lines().last().unwrap().to_owned();
    assert!(
        band.contains("Birch Agent") && band.contains("Small"),
        "{band}"
    );
}

#[tokio::test]
async fn a_chat_with_messages_asks_before_it_changes_engines() {
    for (row, mode) in [(0, "in_place"), (1, "fork")] {
        let mut app = native_app();
        say(&mut app, "Start here");
        let mut moved = Thread {
            engine: Some(Box::new(on(&app.engines.list[0]))),
            provider: "birch".into(),
            model: "large".into(),
            ..app.thread.clone()
        };
        if mode == "fork" {
            moved.id = ThreadId::new();
        }
        let items =
            serde_json::to_value([handoff_item(2, &moved, "Pengby", "Birch Agent")]).unwrap();
        let answer = json!({"thread": moved});
        let threads = json!([app.threads[0], moved]);
        let before = app.thread.id;
        let (client, asked) = serving(move |line, _| {
            if line == format!("POST /v1/threads/{before}/handoff") {
                Some(answer.clone())
            } else if line == "GET /v1/threads" {
                Some(threads.clone())
            } else {
                line.contains("/items").then(|| items.clone())
            }
        })
        .await;

        app.open_overlay(Overlay::Models);
        app.overlay_filter = "birch large".into();
        app.selection = 0;
        press(&mut app, &client, KeyCode::Enter).await;
        assert!(asked.lock().unwrap().is_empty(), "nothing moves unasked");
        let drawn = screen(&app, (100, 30));
        for words in [
            "Switch to Birch Agent",
            "Hand off this chat",
            "Fork into Birch Agent",
            "Starts a new Birch Agent session with a summary of recent messages.",
        ] {
            assert!(drawn.contains(words), "{words:?} is not in\n{drawn}");
        }

        app.selection = row;
        press(&mut app, &client, KeyCode::Enter).await;
        let sent = asked_for(&asked, &format!("POST /v1/threads/{before}/handoff"));
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["mode"], mode);
        assert_eq!(sent[0]["targetModel"], "large");
        assert_eq!(sent[0]["targetEngine"]["instanceId"], "birch");
        assert_eq!(app.thread.id == before, mode == "in_place");
        assert_eq!(app.chat_engine_name().as_deref(), Some("Birch Agent"));
        if mode == "in_place" {
            assert!(screen(&app, (100, 30)).contains("⇄ Handed off from Pengby to Birch Agent"));
        }
    }
}

#[tokio::test]
async fn leaving_the_question_unanswered_leaves_the_chat_where_it_is() {
    let (client, asked) = serving(|_, _| None).await;
    let mut app = native_app();
    say(&mut app, "Start here");
    app.execute_command("/handoff cedar", &client)
        .await
        .unwrap();
    assert!(matches!(
        app.overlay,
        Overlay::Options {
            kind: OptionsKind::EngineSwitch,
            ..
        }
    ));
    press(&mut app, &client, KeyCode::Esc).await;
    assert!(matches!(app.overlay, Overlay::None));
    assert!(asked.lock().unwrap().is_empty());
    assert!(app.chat_engine_name().is_none());

    // Not while a reply is on its way, either.
    app.active_turn = Some(TurnId::new());
    app.execute_command("/handoff cedar", &client)
        .await
        .unwrap();
    assert!(matches!(app.overlay, Overlay::None));
    assert!(app.notice.contains("Wait for the reply"), "{}", app.notice);
}

#[tokio::test]
async fn the_engines_menu_lists_flips_asks_and_removes() {
    let mut mine = engine("mine", "My Agent");
    mine.removable = true;
    let mut missing = engine("elm", "Elm");
    missing.available = false;
    missing.version = None;
    missing.install_hint = Some("Install it with: get-elm --latest".into());
    let mut birch = engine("birch", "Birch Agent");
    birch.quotas = serde_json::from_value(json!([
        {"id":"week","label":"Weekly","usedPercent":81.4},
    ]))
    .unwrap();
    let all = vec![birch.clone(), mine, missing];
    let listed = serde_json::to_value(&all).unwrap();
    let (client, asked) = serving(move |line, body| {
        let mut birch = birch.clone();
        match line {
            "GET /v1/engines" | "GET /v1/engines?versions=true" => Some(listed.clone()),
            "PATCH /v1/engines/birch" => {
                birch.auto_delegate = body["autoDelegate"] == true;
                Some(json!(birch))
            }
            "POST /v1/engines/birch/probe" => {
                birch.version = Some("1.5.0".into());
                Some(json!(birch))
            }
            "DELETE /v1/engines/mine" => Some(json!({})),
            _ => None,
        }
    })
    .await;
    let mut app = selector_fixture();
    knows_engines(&mut app, Vec::new());

    app.execute_command("/engines", &client).await.unwrap();
    let drawn = screen(&app, (110, 40));
    assert!(
        row_with(&drawn, "Birch Agent").contains("Signed in · v1.4.2 · Weekly 81% used"),
        "{drawn}"
    );
    let at = |words: &str| drawn.lines().position(|row| row.contains(words)).unwrap();
    assert!(
        at("Installed on this computer") < at("Birch Agent"),
        "{drawn}"
    );
    assert!(at("My Agent") < at("More engines (1)"), "{drawn}");
    assert!(
        row_with(&drawn, "Elm").contains("get-elm --latest"),
        "{drawn}"
    );
    assert!(at("Elm") < at("Add engine"), "{drawn}");

    // Into the engine, and its switches.
    app.selection = 0;
    press(&mut app, &client, KeyCode::Enter).await;
    let drawn = screen(&app, (110, 40));
    for words in [
        "Turn off",
        "Use in chats",
        "Take work by name",
        "when your message says @birch",
        "Take work unasked",
        "Share Pengby's tools",
        "On · browser, screen, previews, skills, MCPs, memory, engines",
        "Refresh models & status",
        "/opt/birch",
    ] {
        assert!(drawn.contains(words), "{words:?} is not in\n{drawn}");
    }
    let Overlay::Options { entries, .. } = &app.overlay else {
        panic!("no page is open");
    };
    let row = entries
        .iter()
        .position(|entry| entry.label.contains("Take work unasked"))
        .unwrap();
    app.selection = row;
    press(&mut app, &client, KeyCode::Enter).await;
    assert_eq!(
        asked_for(&asked, "PATCH /v1/engines/birch"),
        [json!({"autoDelegate": true})]
    );
    assert_eq!(app.selection, row, "the cursor stays on the switch");
    assert!(
        row_with(&screen(&app, (110, 40)), "Take work unasked").contains("On"),
        "{}",
        screen(&app, (110, 40))
    );

    app.open_management(
        crate::engines::RESOURCE,
        &json!({"action":"ask","id":"birch","key":"ask"}),
        &client,
    )
    .await
    .unwrap();
    assert_eq!(
        app.engine("birch").unwrap().version.as_deref(),
        Some("1.5.0")
    );

    app.open_management(
        crate::engines::RESOURCE,
        &json!({"action":"remove","id":"mine"}),
        &client,
    )
    .await
    .unwrap();
    assert_eq!(asked_for(&asked, "DELETE /v1/engines/mine").len(), 1);
    assert!(app.engine("mine").is_none());
}

/// [`engine`], with levels its models take and no others.
fn levelled(id: &str, name: &str) -> EngineInfo {
    let mut engine = engine(id, name);
    engine.models[0].reasoning_efforts = ["low", "high", "xhigh"].map(str::to_owned).to_vec();
    engine.models[1].reasoning_efforts = ["low", "high"].map(str::to_owned).to_vec();
    engine
}

#[tokio::test]
async fn an_engines_default_model_and_effort_are_picked_on_its_page() {
    let birch = Arc::new(Mutex::new(levelled("birch", "Birch Agent")));
    let kept = birch.clone();
    let (client, asked) = serving(move |line, body| {
        let mut birch = kept.lock().unwrap();
        match line {
            "GET /v1/engines" | "GET /v1/engines?versions=true" => Some(json!([*birch])),
            "PATCH /v1/engines/birch" => {
                let set = |value: &Value| {
                    let text = value.as_str()?;
                    (!text.is_empty()).then(|| text.to_owned())
                };
                if body.get("model").is_some() {
                    birch.model = set(&body["model"]);
                }
                if body.get("effort").is_some() {
                    birch.effort = set(&body["effort"]);
                }
                Some(json!(*birch))
            }
            _ => None,
        }
    })
    .await;
    let mut app = selector_fixture();
    knows_engines(&mut app, Vec::new());
    app.execute_command("/engines", &client).await.unwrap();
    app.selection = 0;
    press(&mut app, &client, KeyCode::Enter).await;
    let size = (110, 40);
    for words in ["Default model", "Default effort"] {
        let drawn = screen(&app, size);
        assert!(
            row_with(&drawn, words).contains("Engine default"),
            "{drawn}"
        );
    }
    let on_row = |app: &App, words: &str| {
        let Overlay::Options { entries, .. } = &app.overlay else {
            panic!("no page is open");
        };
        entries
            .iter()
            .position(|entry| entry.label.contains(words))
            .unwrap_or_else(|| panic!("no {words:?} in {}", screen(app, size)))
    };

    // With the keyboard alone: into the list, onto a model, and back.
    app.selection = on_row(&app, "Default model");
    press(&mut app, &client, KeyCode::Enter).await;
    let drawn = screen(&app, size);
    assert!(drawn.contains("Birch Agent · Default model"), "{drawn}");
    for row in ["Engine default", "Large", "Small"] {
        assert!(drawn.contains(row), "{row:?} is not in\n{drawn}");
    }
    app.selection = on_row(&app, "Small");
    press(&mut app, &client, KeyCode::Enter).await;
    let drawn = screen(&app, size);
    assert!(
        row_with(&drawn, "Default model").contains("Small"),
        "{drawn}"
    );
    assert_eq!(app.selection, on_row(&app, "Default model"));

    // The efforts are those of that model.
    app.selection = on_row(&app, "Default effort");
    press(&mut app, &client, KeyCode::Enter).await;
    let drawn = screen(&app, size);
    assert!(
        drawn.contains("high") && !drawn.contains("xhigh"),
        "{drawn}"
    );
    app.selection = on_row(&app, "high");
    press(&mut app, &client, KeyCode::Enter).await;
    let drawn = screen(&app, size);
    assert!(
        row_with(&drawn, "Default effort").contains("high"),
        "{drawn}"
    );

    app.selection = on_row(&app, "Default model");
    press(&mut app, &client, KeyCode::Enter).await;
    app.selection = on_row(&app, "Engine default");
    press(&mut app, &client, KeyCode::Enter).await;
    assert_eq!(
        asked_for(&asked, "PATCH /v1/engines/birch"),
        [
            json!({"model": "small"}),
            json!({"effort": "high"}),
            json!({"model": ""}),
        ]
    );

    // Nothing is offered where there is nothing to choose.
    app.engines.list[0] = engine("birch", "Birch Agent");
    let page = app
        .engines_view(&json!({"action":"inspect","id":"birch"}), &client)
        .await
        .unwrap();
    assert!(page.entries.iter().any(|row| row.label == "Default model"));
    assert!(page.entries.iter().all(|row| row.label != "Default effort"));
}

#[test]
fn a_chat_shows_and_overrides_the_effort_its_engine_is_set_to() {
    let mut app = engine_app(ThreadCapabilities::default());
    let able = app.engines.list[0].capabilities.clone();
    app.engines.list[0] = EngineInfo {
        capabilities: able,
        model: Some("large".into()),
        effort: Some("xhigh".into()),
        ..levelled("birch", "Birch Agent")
    };
    let band = |app: &App| {
        let drawn = screen(app, (110, 30));
        drawn.trim_end().lines().last().unwrap().to_owned()
    };
    assert_eq!(app.reasoning_choice(), "xhigh");
    assert!(band(&app).contains("xhigh"), "{}", band(&app));
    // It is the engine's to add, so nothing is asked for by name.
    assert_eq!(app.requested_effort(), None);
    app.apply_option(OptionsKind::ReasoningEffort, "low");
    assert_eq!(app.requested_effort().as_deref(), Some("low"));
    app.apply_option(OptionsKind::ReasoningEffort, "off");
    assert_eq!(app.requested_effort().as_deref(), Some("default"));
    assert!(!band(&app).contains("xhigh"), "{}", band(&app));

    // A model without that level runs at its own.
    app.reasoning_effort = None;
    app.thread.model = "small".into();
    assert_eq!(app.reasoning_choice(), "off");
    assert!(!band(&app).contains("xhigh"), "{}", band(&app));
    // Which model the engine picks itself is not known once another is set.
    app.thread.model = "default".into();
    assert_eq!(app.engine_model_name(), None);
}

#[tokio::test]
async fn an_agent_of_the_persons_own_is_added_from_one_line() {
    let (client, asked) = serving(|line, body| {
        (line == "POST /v1/engines").then(|| {
            let mut made = json!(engine("quill-writer", "Quill Writer"));
            made["removable"] = json!(true);
            made["available"] = json!(false);
            assert_eq!(body["id"], "quill-writer");
            made
        })
    })
    .await;
    let mut app = selector_fixture();
    knows_engines(&mut app, Vec::new());
    app.open_management(
        crate::engines::RESOURCE,
        &json!({"action":"add","name":"Quill Writer","command":"quill --mode 'acp server'"}),
        &client,
    )
    .await
    .unwrap();
    let sent = asked_for(&asked, "POST /v1/engines");
    assert_eq!(sent[0]["config"]["command"], "quill");
    assert_eq!(sent[0]["config"]["args"], json!(["--mode", "acp server"]));
    let drawn = screen(&app, (110, 40));
    assert!(
        drawn.contains("Quill Writer") && drawn.contains("Remove"),
        "{drawn}"
    );
}

#[tokio::test]
async fn a_server_without_engines_is_never_asked_and_shows_nothing_of_them() {
    let (client, asked) = serving(|_, _| None).await;
    let mut app = selector_fixture();
    app.server_info = Some(side_server_info(Vec::new()));
    app.refresh_engines(&client).await;
    assert!(asked.lock().unwrap().is_empty());
    assert!(
        app.notice.is_empty() || !app.notice.contains("engine"),
        "{}",
        app.notice
    );

    type_in(&mut app, "/");
    let names: Vec<_> = app
        .filtered_slash_entries("")
        .iter()
        .map(|entry| entry.name.clone())
        .collect();
    for name in ["engines", "handoff", "promote"] {
        assert!(
            !names.iter().any(|listed| listed == name),
            "{name} is offered"
        );
    }
    assert!(names.iter().any(|listed| listed == "btw"));
    app.composer.clear();
    app.open_overlay(Overlay::Models);
    let drawn = screen(&app, (100, 30));
    assert!(!drawn.contains("External engines"), "{drawn}");
}

/// An engine signs in by itself: its id is no provider's, and there is no
/// `/connect` for it.
#[test]
fn a_chat_on_an_engine_opens_ready_and_asks_for_no_provider() {
    let opened = |thread: Thread, providers: &[haarness_protocol::ProviderInfo]| {
        App::new(
            thread.clone(),
            vec![thread],
            vec![],
            providers.to_vec(),
            vec![],
        )
        .notice
    };
    let app = engine_app(ThreadCapabilities::default());
    assert_eq!(opened(app.thread.clone(), &app.providers), "Connected");
    assert_eq!(opened(app.thread.clone(), &[]), "Connected");
    // A chat on a model still needs the model's provider.
    let mut native = native_app();
    assert_eq!(
        opened(native.thread.clone(), &native.providers),
        "Connected"
    );
    native.thread.provider = "anthropic".into();
    assert!(opened(native.thread.clone(), &native.providers).contains("/connect anthropic"));
}

/// Engines name their arguments as they like, so a row falls back on the
/// title the engine gave the call.
#[test]
fn an_engines_call_says_what_it_is_about_whatever_its_arguments_are_called() {
    let mut app = engine_app(ThreadCapabilities::default());
    let call = |sequence, name: &str, arguments: Value, about: Value| {
        message_item(
            sequence,
            &app.thread,
            ItemData::ToolCall {
                call_id: format!("call-{sequence}"),
                name: name.into(),
                arguments,
                provider_metadata: about,
            },
        )
    };
    let items = vec![
        call(
            1,
            "read",
            json!({"AbsolutePath": "/work/src/harbour.rs"}),
            json!({"engine": "birch", "rawTool": "view_file", "title": "src/harbour.rs"}),
        ),
        call(
            2,
            "bash",
            json!({"CommandLine": "make lanterns"}),
            json!({"engine": "birch", "rawTool": "run", "title": "make lanterns"}),
        ),
        // Nothing but the tool's own name, and a title no engine gave.
        call(
            3,
            "grep",
            json!({"Query": "x"}),
            json!({"engine": "birch", "rawTool": "find_text", "title": "find_text"}),
        ),
        call(
            4,
            "glob",
            json!({"Where": "x"}),
            json!({"title": "not an engine's"}),
        ),
    ];
    app.items.extend(items);
    let drawn = screen(&app, (100, 30));
    row_with(&drawn, "read src/harbour.rs");
    row_with(&drawn, "bash make lanterns");
    assert!(!drawn.contains("find_text"), "{drawn}");
    assert!(!drawn.contains("not an engine's"), "{drawn}");
}

/// What an engine does with Pengby's own tools reads as the skill or the MCP
/// tool it was for, never as the tool it went through.
#[test]
fn an_engines_use_of_skills_and_servers_reads_as_pengbys_own() {
    let mut app = engine_app(ThreadCapabilities::default());
    let mut sequence = 0;
    let thread = app.thread.clone();
    let mut made = |name: &str, arguments: Value, ended: Option<bool>| {
        sequence += 2;
        let call_id = format!("call-{sequence}");
        let raw = format!("mcp__pengby__{name}");
        let call = ItemData::ToolCall {
            call_id: call_id.clone(),
            name: name.into(),
            arguments,
            provider_metadata: json!({"engine": "birch", "rawTool": raw, "title": raw}),
        };
        let mut items = vec![message_item(sequence, &thread, call)];
        items.extend(ended.map(|is_error| {
            let result = ItemData::ToolResult {
                call_id,
                name: name.into(),
                output: "THE ANSWER".into(),
                is_error,
                metadata: json!({"engine": "birch"}),
            };
            message_item(sequence + 1, &thread, result)
        }));
        items
    };
    let token = json!({"tool": "mcp__lab__get_token", "arguments": {"path": "fact.txt"}});
    let as_text = json!({"tool": "ext__lint__run", "arguments": "{\"path\":\"src\"}"});
    let resource = json!({
        "tool": "mcp_resource_read", "arguments": {"server": "lab", "uri": "lab://tides"},
    });
    let both = json!({"server": "lab", "query": "token"});
    let items = [
        made("pengby_skill", json!({"name": "secret-code"}), Some(false)),
        made("pengby_mcp_tools", json!({}), Some(false)),
        made("pengby_mcp_tools", both.clone(), Some(false)),
        made("pengby_mcp_call", token, Some(false)),
        made("pengby_mcp_call", as_text, Some(false)),
        made("pengby_mcp_call", resource, Some(false)),
        // Nothing the server refuses reads as the tool it asked for.
        made("pengby_mcp_call", json!({"tool": "bash"}), Some(true)),
        made("pengby_mcp_tools", both, Some(true)),
        made("pengby_mcp_tools", json!({"server": "lab"}), None),
    ];
    app.items.extend(items.concat());
    let drawn = screen(&app, (100, 50));
    for row in [
        "● skill secret-code",
        "● Listed MCP tools",
        "● Searched MCP tools token in lab",
        "● lab · get_token fact.txt",
        "● lint · run src",
        "● mcp_resource_read lab://tides",
        "✗ Tried to use an MCP tool bash",
        "✗ Tried to search MCP tools token in lab",
        " Listing MCP tools lab",
    ] {
        row_with(&drawn, row);
    }
    assert!(!drawn.contains("mcp__"), "{drawn}");
    assert!(!drawn.contains("pengby_"), "{drawn}");

    app.language = crate::locale::Language::German;
    let german = screen(&app, (100, 50));
    row_with(&german, "MCP-Tools durchsucht token in lab");
    row_with(&german, "lab · get_token fact.txt");
}

#[tokio::test]
async fn a_chat_offers_and_does_only_what_its_engine_can() {
    let (client, asked) = serving(|_, _| None).await;
    let mut app = engine_app(ThreadCapabilities {
        approval_modes: vec![ApprovalMode::Review, ApprovalMode::Yolo],
        ..ThreadCapabilities::default()
    });
    app.approval_server = true;
    app.approval_yolo = true;
    say(&mut app, "Start here");

    let names: Vec<_> = {
        type_in(&mut app, "/");
        let entries = app.filtered_slash_entries("");
        app.composer.clear();
        entries.iter().map(|entry| entry.name.clone()).collect()
    };
    for name in ["btw", "compact", "agents"] {
        assert!(
            !names.iter().any(|listed| listed == name),
            "{name} is offered"
        );
    }
    for command in ["/btw how is it going?", "/compact", "/agents", "/plan"] {
        app.notice.clear();
        app.execute_command(command, &client).await.unwrap();
        assert!(
            app.notice.contains("Birch Agent"),
            "{command}: {:?}",
            app.notice
        );
        assert!(matches!(app.overlay, Overlay::None), "{command}");
    }
    assert!(
        asked.lock().unwrap().is_empty(),
        "{:?}",
        asked.lock().unwrap()
    );

    // The modes it works in, and no other.
    assert_eq!(
        app.next_approval_mode(ApprovalMode::Review),
        Some(ApprovalMode::Yolo)
    );
    assert_eq!(
        app.next_approval_mode(ApprovalMode::Yolo),
        Some(ApprovalMode::Review)
    );
    app.set_approval_mode(ApprovalMode::Auto, &client).await;
    assert!(app.notice.contains("Birch Agent"), "{}", app.notice);
    assert!(asked.lock().unwrap().is_empty());

    // One that can do all of it is not held back.
    let able = engine_app(ThreadCapabilities::native());
    assert!(able.side_chat_refusal().is_none() && able.compaction_refusal().is_none());
    assert!(!able.only_queues() && able.chooses_agents());
}

#[tokio::test]
async fn a_message_to_an_engine_that_cannot_be_steered_waits_its_turn() {
    let (client, asked) = serving(|line, _| {
        (line.starts_with("POST ") && line.ends_with("/input")).then(|| json!({"queued":true}))
    })
    .await;
    let mut app = engine_app(ThreadCapabilities::default());
    say(&mut app, "Start here");
    let idle = screen(&app, (100, 24));
    assert!(!idle.contains("Queue"), "{idle}");

    app.active_turn = Some(TurnId::new());
    let working = screen(&app, (100, 24));
    assert!(working.contains("  Enter queues "), "{working}");
    type_in(&mut app, "and then the tests");
    let typed = screen(&app, (100, 24));
    assert!(row_with(&typed, " Queue ").contains('━'), "{typed}");
    press(&mut app, &client, KeyCode::Enter).await;
    let sent = asked.lock().unwrap().clone();
    assert!(
        sent.iter().any(|(line, body)| line.starts_with("POST ")
            && line.contains("input")
            && body.to_string().contains("and then the tests")),
        "{sent:?}"
    );
    assert!(
        !sent.iter().any(|(_, body)| body["delivery"] == "steer"),
        "{sent:?}"
    );

    app.thread.capabilities.as_mut().unwrap().steer = true;
    type_in(&mut app, "x");
    assert!(
        !screen(&app, (100, 24)).contains(" Queue "),
        "it can be steered"
    );
}

#[test]
fn yolo_shows_at_every_width_whatever_else_the_band_says() {
    let mut app = engine_app(ThreadCapabilities {
        approval_modes: vec![ApprovalMode::Review, ApprovalMode::Auto, ApprovalMode::Yolo],
        ..ThreadCapabilities::default()
    });
    say(&mut app, "Start here");
    app.approval_server = true;
    app.approval_yolo = true;
    app.approval_mode = Some(haarness_protocol::ApprovalModeInfo {
        thread_id: app.thread.id,
        mode: ApprovalMode::Yolo,
        source_thread_id: app.thread.id,
        explicit: true,
        revision: "1".into(),
    });
    for running in [false, true] {
        app.active_turn = running.then(TurnId::new);
        app.notice = "Something was done that takes a good many words to say in full".into();
        for width in 30..140 {
            let drawn = frame_text(&app, (width, 24));
            let band = drawn.trim_end().lines().last().unwrap();
            assert!(
                band.contains("yolo"),
                "{width} cells, running {running}: {band}"
            );
        }
    }
    assert_eq!(colour_of(&app, (120, 24), "yolo"), app.theme.danger);
    let small = screen(&app, (60, 6));
    assert!(small.contains("yolo"), "{small}");
}

fn delegated(app: &mut App, state: &str) -> ThreadId {
    say(app, "Ask @birch to mend the date reader");
    let child = Thread {
        is_subagent: true,
        parent_id: Some(app.thread.id),
        engine: Some(Box::new(on(&app.engines.list[0]))),
        capabilities: Some(Box::new(ThreadCapabilities {
            promote_to_thread: true,
            ..ThreadCapabilities::default()
        })),
        title: "Mend the date reader".into(),
        ..fixture_thread()
    };
    let call = message_item(
        2,
        &app.thread,
        ItemData::ToolCall {
            call_id: "work-1".into(),
            name: "delegate_harness".into(),
            arguments: json!({
                "engine":"birch","prompt":"You are helping…","description":"Mend the date reader",
            }),
            provider_metadata: Value::Null,
        },
    );
    app.items.push(call);
    app.children.insert(
        "work-1".into(),
        crate::state::ChildTask {
            child_thread_id: child.id,
            child_turn_id: None,
            invoked_turn_id: None,
            state: state.into(),
            tool_calls: 0,
            last_tool: None,
            started_at: Some(Utc::now() - chrono::TimeDelta::seconds(95)),
            call_sequence: Some(2),
            engine: Some(EngineWork {
                name: "Birch Agent".into(),
                model: None,
                effort: None,
                steps: 7,
                step: Some("cargo test -p dates".into()),
                took_ms: (state == "done").then_some(134_000),
            }),
        },
    );
    let id = child.id;
    app.threads.push(child);
    id
}

#[tokio::test]
async fn work_an_engine_has_reads_as_a_task_of_that_engine() {
    let client = offline_client();
    let mut app = native_app();
    let child = delegated(&mut app, "running");
    let drawn = screen(&app, (100, 24));
    assert!(
        row_with(&drawn, "Birch Agent Mend the date reader").len() > 10,
        "{drawn}"
    );
    let detail = row_with(&drawn, "↳");
    assert!(
        detail.contains("↳ cargo test -p dates · 7 steps · 1m 3"),
        "{detail}"
    );
    assert!(!drawn.contains("delegate_harness"), "{drawn}");

    // Its progress lands on the same row.
    app.reduce(
        fixture_event(
            "task.updated",
            app.thread.id,
            app.thread.id,
            json!({
                "callId":"work-1","childThreadId":child,"state":"running","engineId":"birch",
                "engineName":"Birch Agent","steps":8,"currentStep":"Reading\u{202e} lib.rs",
                "model":"large","modelName":"Large","effort":"xhigh",
            }),
        ),
        &client,
    )
    .await
    .unwrap();
    let drawn = screen(&app, (100, 24));
    assert!(
        row_with(&drawn, "↳").contains("↳ Large · xhigh · Reading[U+202E RLO] lib.rs · 8 steps"),
        "{drawn}"
    );
    // A call its engine has no words for goes by the tool it is for.
    let mut told = app.children["work-1"].clone();
    told.last_tool = Some("mcp__lab__get_token".into());
    assert_eq!(told.doing(), Some("Reading[U+202E RLO] lib.rs"));
    told.engine.as_mut().unwrap().step = None;
    assert_eq!(told.doing(), Some("mcp__lab__get_token"));
    // Too narrow for all of it, what it does comes first.
    let narrow = screen(&app, (50, 24));
    assert!(row_with(&narrow, "↳").contains("↳ Reading"), "{narrow}");
    // Wide enough for the sidebar, the engine is named there too.
    app.sidebar_open = true;
    let wide = screen(&app, (150, 40));
    assert!(wide.matches("Birch Agent").count() >= 2, "{wide}");

    let mut app = native_app();
    delegated(&mut app, "done");
    let drawn = screen(&app, (100, 24));
    assert!(
        row_with(&drawn, "└").contains("└ 7 steps · 2m 14s · /promote makes it a chat"),
        "{drawn}"
    );
}

/// The band of an engine's delegated chat names the engine, its model and the
/// effort it was given, and gives them up in turn as the terminal narrows.
#[test]
fn an_engines_child_chat_says_who_works_on_what_and_how_it_stands() {
    let mut app = native_app();
    let child = delegated(&mut app, "running");
    app.thread = app.threads.last().unwrap().clone();
    assert_eq!(app.thread.id, child);
    app.active_turn = Some(haarness_protocol::TurnId::new());
    let given = |app: &mut App, model: Option<&str>, effort: Option<&str>| {
        let work = app.children.get_mut("work-1").unwrap();
        let work = work.engine.as_mut().unwrap();
        (work.model, work.effort) = (model.map(Into::into), effort.map(Into::into));
    };
    let band = |app: &App, width: u32| {
        let drawn = screen(app, (width, 24));
        drawn.lines().last().unwrap().trim_end().to_owned()
    };
    given(&mut app, Some("Small"), Some("xhigh"));
    for width in [120, 80] {
        let band = band(&app, width);
        assert!(
            band.contains("child   Birch Agent  Small  xhigh  running 9"),
            "{width}: {band}"
        );
        // It is told once, and Pengby's own provider and model are not its.
        assert_eq!(band.matches("Birch Agent").count(), 1, "{band}");
        assert!(!band.contains("openai"), "{band}");
    }
    let narrow = band(&app, 40);
    assert!(narrow.contains("child"), "{narrow}");
    assert!(narrow.contains("running"), "{narrow}");
    assert!(!narrow.contains("xhigh"), "{narrow}");

    // Left to the engine, its effort is not made up, nor shown as a default.
    given(&mut app, Some("Small"), Some("default"));
    assert!(band(&app, 100).contains("Small  running"));
    given(&mut app, Some("Small"), None);
    assert!(band(&app, 100).contains("Small  running"));
    // The chat's own model stands in until the engine has said.
    app.thread.model = "large".into();
    given(&mut app, None, None);
    assert!(band(&app, 100).contains("Birch Agent  Large  running"));

    // Made for the engine, the person's agent is named before it.
    app.agents.push(haarness_protocol::AgentProfile {
        id: "mender".into(),
        name: "mender".into(),
        description: String::new(),
        hidden: false,
        max_subagents: 0,
        mode: Some("subagent".into()),
        model: None,
        effort: None,
        engine: Some("birch".into()),
    });
    app.thread.agent = "mender".into();
    let named = band(&app, 100);
    assert!(named.contains("mender  Birch Agent  Large"), "{named}");
    // Its own effort is what the engine was given, where none was heard of.
    app.agents.last_mut().unwrap().effort = Some("medium".into());
    let set = band(&app, 100);
    assert!(set.contains("Large  medium  running"), "{set}");

    // Done, it still says who did it.
    app.active_turn = None;
    given(&mut app, Some("Small"), Some("low"));
    for (state, word) in [("done", "completed"), ("failed", "failed")] {
        app.children.get_mut("work-1").unwrap().state = state.into();
        let band = band(&app, 120);
        assert!(
            band.contains(&format!("mender  Birch Agent  Small  low  {word}")),
            "{band}"
        );
        assert!(!band.contains("running"), "{band}");
    }
}

/// Sent to the background, by the person or for their message, an engine's
/// work goes on: its row says so, and the count its call answered with does
/// not stand in the way of the newer ones.
#[tokio::test]
async fn work_an_engine_goes_on_with_reads_as_in_the_background() {
    let client = offline_client();
    let mut app = native_app();
    let child = delegated(&mut app, "running");
    let told = json!({
        "childThreadId":child,"state":"running","background":true,"stopped":false,
        "engineId":"birch","engineName":"Birch Agent","steps":2,"durationMs":9000,
        "modelName":"Large","effort":"high","refusedApprovals":0,
    });
    let result = message_item(
        3,
        &app.thread,
        ItemData::ToolResult {
            call_id: "work-1".into(),
            name: "delegate_harness".into(),
            output: "engine: Birch Agent\nstate: running\n\nIt works on.".into(),
            is_error: false,
            metadata: told.clone(),
        },
    );
    let ItemData::ToolResult { output, .. } = &result.data else {
        unreachable!()
    };
    assert_eq!(
        crate::state::task_result_state(output, false, &told),
        "background"
    );
    assert_eq!(
        crate::state::task_result_state(output, false, &json!({"state": "completed"})),
        "done"
    );
    app.reduce(
        fixture_event("item.created", app.thread.id, app.thread.id, json!(result)),
        &client,
    )
    .await
    .unwrap();
    let work = &app.children["work-1"];
    assert_eq!(work.state, "background");
    let engine = work.engine.as_ref().unwrap();
    assert_eq!((engine.steps, engine.took_ms), (7, None));
    assert_eq!(
        [engine.model.as_deref(), engine.effort.as_deref()],
        [Some("Large"), Some("high")]
    );
    let drawn = screen(&app, (100, 24));
    assert!(
        row_with(&drawn, "Birch Agent Mend the date reader").len() > 10,
        "{drawn}"
    );
    let detail = row_with(&drawn, "↳");
    assert!(
        detail.contains("cargo test -p dates · 7 steps") && !detail.contains("2 steps"),
        "{drawn}"
    );
    assert!(!drawn.contains("It works on."), "{drawn}");
}

#[tokio::test]
async fn finished_work_becomes_a_chat_of_its_own() {
    let mut app = native_app();
    let child = delegated(&mut app, "done");
    let mut own = app.threads.last().unwrap().clone();
    own.is_subagent = false;
    own.parent_id = None;
    let (threads, answer) = (json!([app.threads[0], own]), json!({"thread": own}));
    let before = json!(app.threads);
    let promoted = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (client, asked) = serving(move |line, _| {
        use std::sync::atomic::Ordering::SeqCst;
        if line == format!("POST /v1/threads/{child}/promote") {
            promoted.store(true, SeqCst);
            return Some(answer.clone());
        }
        (line == "GET /v1/threads").then(|| {
            if promoted.load(SeqCst) {
                threads.clone()
            } else {
                before.clone()
            }
        })
    })
    .await;
    app.execute_command("/promote", &client).await.unwrap();
    assert_eq!(
        asked_for(&asked, &format!("POST /v1/threads/{child}/promote")).len(),
        1,
        "{:?} {:?}",
        app.notice,
        asked.lock().unwrap()
    );
    assert_eq!(app.thread.id, child);
    assert!(!app.is_child_view());
    assert!(app.notice.contains("chat of its own"), "{}", app.notice);
}

#[tokio::test]
async fn an_engine_out_of_allowance_says_until_when_and_what_else_there_is() {
    let client = offline_client();
    let mut app = engine_app(ThreadCapabilities::default());
    say(&mut app, "Start here");
    let limit = |thread: ThreadId, engine: &str| {
        fixture_event(
            "engine.limit",
            thread,
            thread,
            json!({
                "engineId":engine,"engineName":"Birch Agent",
                "message":"You've used all of this\nweek's allowance",
                "resetAt": Utc::now() + chrono::TimeDelta::days(3),"window":"Weekly",
            }),
        )
    };
    // One in another chat waits for that chat.
    app.reduce(limit(app.threads[1].id, "birch"), &client)
        .await
        .unwrap();
    assert!(app.engine_limit().is_none());

    app.reduce(limit(app.thread.id, "birch"), &client)
        .await
        .unwrap();
    let drawn = screen(&app, (110, 24));
    let row = row_with(&drawn, "You've used all of this week's allowance");
    assert!(
        row.contains("Birch Agent · ") && row.contains(" · resets "),
        "{row}"
    );
    assert!(
        drawn.contains("/model picks another model · /handoff"),
        "{drawn}"
    );
    let narrow = screen(&app, (60, 24));
    assert!(
        row_with(&narrow, "Birch Agent · ").contains("resets"),
        "{narrow}"
    );

    let mut turn = fixture_event("turn.started", app.thread.id, app.thread.id, json!({}));
    turn.turn_id = Some(TurnId::new());
    app.reduce(turn, &client).await.unwrap();
    assert!(app.engine_limit().is_none(), "a new turn tries again");
}

#[tokio::test]
async fn a_change_of_engines_elsewhere_is_read_again() {
    let listed = json!([engine("fir", "Fir")]);
    let (client, asked) =
        serving(move |line, _| (line == "GET /v1/engines").then(|| listed.clone())).await;
    let mut app = native_app();
    let mut changed = fixture_event(
        "assets.updated",
        app.thread.id,
        app.thread.id,
        json!({"resource":"engines","action":"update"}),
    );
    changed.thread_id = None;
    changed.root_thread_id = None;
    app.reduce(changed, &client).await.unwrap();
    let asked: Vec<_> = asked
        .lock()
        .unwrap()
        .iter()
        .map(|(line, _)| line.clone())
        .collect();
    assert_eq!(asked, ["GET /v1/engines"], "only the list is read again");
    assert_eq!(app.engines.list.len(), 1);
    assert_eq!(app.engines.list[0].id, "fir");
}

#[test]
fn an_undo_says_when_the_engine_starts_over() {
    let app = engine_app(ThreadCapabilities::default());
    let said = app.undo_consequence().unwrap();
    assert!(
        said.contains("Files restored") && said.contains("Birch Agent"),
        "{said}"
    );
    let able = ThreadCapabilities {
        rollback_conversation: true,
        ..ThreadCapabilities::default()
    };
    assert!(engine_app(able).undo_consequence().is_none());
    assert!(native_app().undo_consequence().is_none());
}

#[tokio::test]
async fn an_empty_chat_no_provider_can_answer_starts_on_an_engine_that_is_signed_in() {
    use haarness_protocol::EngineAuthStatus;
    let listed = |cedar: EngineAuthStatus| {
        json!([
            EngineInfo {
                auth_status: EngineAuthStatus::SignedOut,
                ..engine("birch", "Birch Agent")
            },
            EngineInfo {
                auth_status: cedar,
                ..engine("cedar", "Cedar")
            },
        ])
    };
    let bound = Thread {
        engine: Some(Box::new(on(&engine("cedar", "Cedar")))),
        provider: "cedar".into(),
        model: "default".into(),
        ..fixture_thread()
    };
    let start = async |engines: Value| {
        let mut app = native_app();
        app.engines.list.clear();
        let (answer, threads) = (serde_json::to_value(&bound).unwrap(), json!([bound]));
        let (client, asked) = serving(move |line, _| match line {
            "GET /v1/engines" => Some(engines.clone()),
            "POST /v1/threads" => Some(answer.clone()),
            "GET /v1/threads" => Some(threads.clone()),
            _ => None,
        })
        .await;
        let started = app.start_on_engine(&client).await.unwrap();
        (started, asked_for(&asked, "POST /v1/threads"), app)
    };
    let (started, sent, app) = Box::pin(start(listed(EngineAuthStatus::Authenticated))).await;
    assert!(started);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["engine"]["instanceId"], "cedar");
    assert_eq!(app.thread.id, bound.id);
    assert!(!screen(&app, (110, 40)).contains("no provider connected"));

    // Signed out, neither can: connecting stays the first thing to do.
    let (started, sent, _) = Box::pin(start(listed(EngineAuthStatus::SignedOut))).await;
    assert!(!started);
    assert!(sent.is_empty());
}

#[test]
fn a_model_an_engine_only_calls_its_default_goes_by_the_engine_alone() {
    let mut app = engine_app(ThreadCapabilities::default());
    app.thread.model = "default".into();
    assert_eq!(app.engine_model_name().as_deref(), Some("Large"));
    app.engines.list[0].default_model = Some("default".into());
    app.engines.list[0].models[0].id = "default".into();
    app.engines.list[0].models[0].name = "Default (the usual)".into();
    assert_eq!(app.engine_model_name(), None);
}

// ------------------------------------------------ agents that name an engine

/// An app that knows `reviewer`, which runs on Birch Agent, and agents whose
/// engines are off, not on this computer, and not on this server.
fn agents_app() -> App {
    let mut app = native_app();
    app.engines.list.push(EngineInfo {
        enabled: false,
        ..engine("dogwood", "Dogwood")
    });
    // One that is not installed is off as well.
    app.engines.list.push(EngineInfo {
        available: false,
        enabled: false,
        ..engine("elm", "Elm")
    });
    for (id, engine) in [
        ("reviewer", "birch"),
        ("sleeper", "dogwood"),
        ("missing", "elm"),
        ("lost", "fir"),
    ] {
        app.agents.push(haarness_protocol::AgentProfile {
            id: id.into(),
            name: id.into(),
            description: format!("The {id}"),
            hidden: false,
            max_subagents: 4,
            mode: Some("all".into()),
            model: None,
            effort: None,
            engine: Some(engine.into()),
        });
    }
    app
}

#[tokio::test]
async fn agents_are_listed_with_the_engine_they_run_on() {
    let client = offline_client();
    let mut app = agents_app();
    app.open_overlay(Overlay::Agents);
    let drawn = screen(&app, (110, 40));
    for (agent, engine) in [
        ("reviewer", "Birch Agent · The reviewer"),
        ("sleeper", "Dogwood (off)"),
        ("missing", "Elm (not found)"),
        ("lost", "fir (not available)"),
    ] {
        let row = row_with(&drawn, agent);
        assert!(row.contains(engine), "{row}");
    }
    app.close_overlay();

    // `@` offers only those whose engine takes work now.
    type_in(&mut app, "@e");
    crate::input::refresh_mentions(&mut app, &client);
    crate::file_search::answered(&mut app, &client).await;
    let offered = |app: &App, id: &str| app.mention_suggestions.contains(&format!("agent://{id}"));
    assert!(offered(&app, "reviewer"), "{:?}", app.mention_suggestions);
    for id in ["sleeper", "missing", "lost"] {
        assert!(!offered(&app, id), "{id}: {:?}", app.mention_suggestions);
    }
    let drawn = screen(&app, (110, 40));
    assert!(
        row_with(&drawn, "@reviewer").contains("Delegate to agent · Birch Agent"),
        "{drawn}"
    );
}

#[tokio::test]
async fn an_engines_agent_starts_an_empty_chat_over_on_its_engine() {
    let mut app = agents_app();
    let bound = Thread {
        engine: Some(Box::new(on(&app.engines.list[0]))),
        provider: "birch".into(),
        model: "large".into(),
        agent: "reviewer".into(),
        ..fixture_thread()
    };
    let answer = serde_json::to_value(&bound).unwrap();
    let threads = json!([bound]);
    let (client, asked) = serving(move |line, _| match line {
        "POST /v1/threads" => Some(answer.clone()),
        "GET /v1/threads" => Some(threads.clone()),
        _ => None,
    })
    .await;
    app.thread.title = haarness_protocol::UNTITLED_CHAT_TITLE.into();
    app.set_agent("reviewer", &client).await.unwrap();
    let sent = asked_for(&asked, "POST /v1/threads");
    assert_eq!(sent.len(), 1, "{:?}", asked.lock().unwrap());
    assert_eq!(sent[0]["agent"], "reviewer");
    assert_eq!(sent[0]["engine"]["instanceId"], "birch");
    // Its model is the agent's own to bring.
    assert!(sent[0]["model"].is_null() && sent[0]["provider"].is_null());
    assert_eq!(app.thread.id, bound.id);
    assert_eq!(app.agent(), "reviewer");
}

#[tokio::test]
async fn an_engines_agent_takes_over_a_chat_only_once_the_person_says_how() {
    let mut app = agents_app();
    say(&mut app, "Start here");
    let moved = Thread {
        engine: Some(Box::new(on(&app.engines.list[0]))),
        provider: "birch".into(),
        model: "large".into(),
        agent: "reviewer".into(),
        ..app.thread.clone()
    };
    let before = app.thread.id;
    let answer = json!({"thread": moved});
    let threads = json!([moved]);
    let (client, asked) = serving(move |line, _| {
        if line == format!("POST /v1/threads/{before}/handoff") {
            Some(answer.clone())
        } else {
            (line == "GET /v1/threads").then(|| threads.clone())
        }
    })
    .await;
    // Tab goes round the agents that answer here, and asks nothing.
    for _ in 0..app.agents.len() {
        app.cycle_agent();
        assert!(app.agent_engine(app.agent()).is_none(), "{}", app.agent());
    }
    app.set_agent("reviewer", &client).await.unwrap();
    assert!(asked.lock().unwrap().is_empty(), "nothing moves unasked");
    assert!(screen(&app, (100, 30)).contains("Switch to Birch Agent"));
    app.selection = 0;
    press(&mut app, &client, KeyCode::Enter).await;
    let sent = asked_for(&asked, &format!("POST /v1/threads/{before}/handoff"));
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["targetAgent"], "reviewer");
    assert_eq!(sent[0]["targetEngine"]["instanceId"], "birch");
    assert!(sent[0]["targetModel"].is_null());
    assert_eq!(app.agent(), "reviewer");
}

#[tokio::test]
async fn an_agent_whose_engine_cannot_run_says_why_and_changes_nothing() {
    let (client, asked) = serving(|_, _| None).await;
    let mut app = agents_app();
    app.engines.list[1].direct_enabled = false;
    app.agents.push(haarness_protocol::AgentProfile {
        id: "helper".into(),
        engine: Some("cedar".into()),
        ..app.agents.last().unwrap().clone()
    });
    let agent = app.agent().to_owned();
    for (id, words) in [
        (
            "sleeper",
            "Agent \"sleeper\" runs on Dogwood, which is switched off. Turn it on in /engines.",
        ),
        (
            "missing",
            "Agent \"missing\" runs on Elm, which was not found on this computer.",
        ),
        (
            "lost",
            "Agent \"lost\" runs on fir, which is not available on this server.",
        ),
        (
            "helper",
            "Agent \"helper\" runs on Cedar, which is not set to run chats. Allow that in /engines.",
        ),
    ] {
        app.set_agent(id, &client).await.unwrap();
        assert_eq!(app.notice, words);
        assert_eq!(app.agent(), agent);
    }
    assert!(asked.lock().unwrap().is_empty());
}

#[test]
fn work_an_engines_agent_has_names_the_agent_and_its_engine() {
    let mut app = agents_app();
    delegated(&mut app, "running");
    let Some(ItemData::ToolCall {
        name, arguments, ..
    }) = app.items.last_mut().map(|item| &mut item.data)
    else {
        panic!("the last item is the call");
    };
    *name = "task".into();
    *arguments = json!({
        "subagent_type":"reviewer","prompt":"Mend it","description":"Mend the date reader",
    });
    let drawn = screen(&app, (110, 24));
    assert!(drawn.contains("reviewer · Birch Agent"), "{drawn}");
    // Like any agent's task, it is titled by its prompt.
    assert!(row_with(&drawn, "task Mend it").len() > 10, "{drawn}");
}

#[tokio::test]
async fn a_request_to_hand_an_agent_work_says_who_gets_it_and_what_it_is_told() {
    let client = offline_client();
    let mut app = agents_app();
    say(&mut app, "Have @reviewer mend it");
    let request = |app: &App, detail: Value| {
        fixture_event(
            "permission.requested",
            app.thread.id,
            app.thread.id,
            json!({
                "permissionId": "ask-1",
                "operation": "delegate_harness:birch",
                "permission": "delegate_harness",
                "patterns": ["birch"],
                "alwaysPatterns": ["birch"],
                "detail": detail,
            }),
        )
    };
    let named = request(
        &app,
        json!({
            "agent": "reviewer", "engine": "birch", "engineName": "Birch\u{202e} Agent",
            "prompt": "Mend the date reader", "sandbox": "asks first", "folder": "/orchard",
        }),
    );
    app.reduce(named, &client).await.unwrap();
    let drawn = screen(&app, (110, 40));
    for words in [
        "Hand work to an external engine",
        "reviewer · Birch[U+202E RLO] Agent · /orchard",
        "asks first",
        "Mend the date reader",
    ] {
        assert!(drawn.contains(words), "{words:?} is not in\n{drawn}");
    }

    // An engine that works as itself is asked about with the same detail.
    let mut app = agents_app();
    let unnamed = request(
        &app,
        json!({
            "engine": "birch", "engineName": "Birch Agent",
            "prompt": "Mend the date reader", "sandbox": "asks first", "folder": "/orchard",
        }),
    );
    app.reduce(unnamed, &client).await.unwrap();
    let drawn = screen(&app, (110, 40));
    for expected in [
        "Hand work to an external engine",
        "Birch Agent · /orchard",
        "asks first",
        "Mend the date reader",
    ] {
        assert!(drawn.contains(expected), "{expected}\n{drawn}");
    }
    assert!(!drawn.contains("reviewer · "), "{drawn}");
}
