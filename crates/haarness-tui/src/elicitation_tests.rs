//! The card for what an MCP server asks: filling in a form by key, burst and
//! paste, what goes to the server and when, the page a server wants opened,
//! and how the card shares the keyboard with the prompt, questions and
//! approvals.
use super::background_tests::{recording_server, requested};
use super::reply_files_tests::mouse;
use super::*;
use crate::api::ApiClient;
use crate::elicitation::{Answer, Entry, Outcome, Stop};
use crate::view::frame::HitTarget;
use crossterm::event::{KeyEventKind, MouseButton, MouseEventKind};
use haarness_protocol::{
    ElicitationKind, ElicitationReply, PendingElicitationInfo, elicitation_form, elicitation_url,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const NONE: KeyModifiers = KeyModifiers::NONE;
const CTRL: KeyModifiers = KeyModifiers::CONTROL;

/// A form with one field of each kind, the secret one last.
fn booking() -> ElicitationKind {
    elicitation_form(&json!({
        "type": "object",
        "required": ["guest", "nights", "code"],
        "properties": {
            "guest": {"type": "string", "title": "Guest", "minLength": 2,
                "description": "The name on the door"},
            "nights": {"type": "integer", "title": "Nights", "minimum": 1, "maximum": 14},
            "breakfast": {"type": "boolean", "title": "Breakfast"},
            "room": {"type": "string", "title": "Room", "oneOf": [
                {"const": "s", "title": "Single"}, {"const": "d", "title": "Double"}]},
            "extras": {"type": "array", "title": "Extras",
                "items": {"type": "string", "enum": ["crib", "desk", "parking"]}},
            "code": {"type": "string", "title": "Door code", "format": "password",
                "minLength": 4},
        },
    }))
    .unwrap()
}

fn page() -> ElicitationKind {
    elicitation_url("https://accounts.example.com/connect?state=abc", "visit-1").unwrap()
}

fn asked(thread: &Thread, id: &str, request: ElicitationKind) -> PendingElicitationInfo {
    PendingElicitationInfo {
        id: id.into(),
        server_name: "hotel".into(),
        tool: Some("book".into()),
        message: "Who stays, and for how long?".into(),
        request,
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

/// A chat in which a server just asked for `request`.
async fn asking(request: ElicitationKind) -> (App, Thread) {
    let thread = fixture_thread();
    let mut app = App::new(thread.clone(), vec![thread.clone()], vec![], vec![], vec![]);
    let info = serde_json::to_value(asked(&thread, "ask-1", request)).unwrap();
    send(&mut app, &thread, "elicitation.requested", info).await;
    assert!(app.elicitation_owns_keys());
    (app, thread)
}

async fn hotel() -> (ApiClient, Arc<Mutex<Vec<(String, String)>>>) {
    recording_server(|line, _| {
        if line.starts_with("POST /v1/elicitations/") {
            ("204 No Content", String::new())
        } else {
            ("200 OK", "[]".into())
        }
    })
    .await
}

async fn key(app: &mut App, client: &ApiClient, code: KeyCode, modifiers: KeyModifiers) {
    crate::input::handle_key(app, KeyEvent::new(code, modifiers), client)
        .await
        .unwrap();
}

/// Every key of `text` at once, as a fast hand or a console's paste sends
/// them, with their releases.
async fn burst(app: &mut App, client: &ApiClient, text: &str) {
    for character in text.chars() {
        let (code, modifiers) = match character {
            '\n' => (KeyCode::Enter, NONE),
            '\t' => (KeyCode::Tab, NONE),
            upper if upper.is_uppercase() => (KeyCode::Char(upper), KeyModifiers::SHIFT),
            other => (KeyCode::Char(other), NONE),
        };
        for kind in [KeyEventKind::Press, KeyEventKind::Release] {
            let event = KeyEvent::new_with_kind(code, modifiers, kind);
            crate::input::handle_key(app, event, client).await.unwrap();
        }
    }
}

/// The text of each field written in, in order.
fn written(app: &App) -> Vec<String> {
    app.elicitation_card()
        .unwrap()
        .1
        .entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Text(text) => Some(text.text().to_owned()),
            _ => None,
        })
        .collect()
}

fn stop(app: &App) -> Stop {
    app.elicitation_card().unwrap().1.stop()
}

/// The answers sent, as the server read them.
fn sent(seen: &Arc<Mutex<Vec<(String, String)>>>) -> Vec<Value> {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|(line, _)| line.starts_with("POST /v1/elicitations/ask-1 "))
        .map(|(_, body)| serde_json::from_str(body).unwrap())
        .collect()
}

#[tokio::test]
async fn a_form_filled_in_at_speed_keeps_each_value_in_its_own_field() {
    let (mut app, _) = asking(booking()).await;
    let (client, seen) = hotel().await;
    let text = frame_text(&app, (100, 40));
    for shown in [
        "hotel needs your input",
        "Who stays, and for how long?",
        "Guest *",
        "The name on the door",
        "Nights *",
        "[ ] crib",
        "Submit",
        "ctrl+s",
        "Decline",
        "Cancel",
    ] {
        assert!(text.contains(shown), "{shown}: {text}");
    }

    // Name, Tab, nights, Tab, and on: one run of keys without a pause.
    burst(&mut app, &client, "Ada Lovelace\t3\t \t  \t").await;
    assert_eq!(written(&app), ["Ada Lovelace", "3", ""]);
    assert_eq!(stop(&app), Stop::Pick(4, 0));
    // The second and third extra, by arrow and space.
    key(&mut app, &client, KeyCode::Down, NONE).await;
    burst(&mut app, &client, " ").await;
    key(&mut app, &client, KeyCode::Down, NONE).await;
    burst(&mut app, &client, " \t").await;
    // The secret, whose keys would each mean something elsewhere: it is one
    // value, and Enter after it only moves on.
    burst(&mut app, &client, "y n o 12sd\n").await;
    assert_eq!(written(&app), ["Ada Lovelace", "3", "y n o 12sd"]);
    assert_eq!(stop(&app), Stop::Answer(Answer::Accept));
    assert!(sent(&seen).is_empty(), "nothing goes before Submit");
    assert!(app.composer.is_empty());

    let text = frame_text(&app, (100, 40));
    assert!(!text.contains("12sd"), "{text}");
    assert!(text.contains("••••••••••"), "{text}");
    assert!(
        text.contains("Double") && text.contains("[✓] desk"),
        "{text}"
    );

    key(&mut app, &client, KeyCode::Enter, NONE).await;
    assert_eq!(
        sent(&seen),
        [json!({"action": "accept", "content": {
            "guest": "Ada Lovelace", "nights": 3, "breakfast": true, "room": "d",
            "extras": ["desk", "parking"], "code": "y n o 12sd",
        }})]
    );
    assert!(app.pending_elicitations.is_empty() && !app.elicitation_owns_keys());
    assert_eq!(app.notice, "Sent to hotel");
}

#[tokio::test]
async fn a_paste_goes_whole_into_the_field_with_the_keyboard() {
    let (mut app, _) = asking(booking()).await;
    let client = offline_client();
    // A row of a spreadsheet: its tab and line ends leave no field.
    assert!(app.paste_into_elicitation("Ada\tLovelace\r\nof London\n"));
    assert_eq!(written(&app), ["Ada\tLovelace\nof London", "", ""]);
    assert_eq!(stop(&app), Stop::Field(0));
    let text = frame_text(&app, (100, 40));
    assert!(text.contains("Ada Lovelace⏎of London"), "{text}");
    // Into the middle, cursor after it; a number is one line.
    key(&mut app, &client, KeyCode::Home, NONE).await;
    assert!(app.paste_into_elicitation("Dr "));
    burst(&mut app, &client, "A. ").await;
    key(&mut app, &client, KeyCode::Tab, NONE).await;
    assert!(app.paste_into_elicitation("1\n2"));
    assert_eq!(written(&app), ["Dr A. Ada\tLovelace\nof London", "1 2", ""]);
    // A box takes no text, and the prompt does not get it either.
    key(&mut app, &client, KeyCode::Tab, NONE).await;
    assert_eq!(stop(&app), Stop::Field(2));
    assert!(app.paste_into_elicitation("lost"));
    assert!(app.composer.is_empty());
    // The word and line keys of the prompt work in a field.
    key(&mut app, &client, KeyCode::BackTab, NONE).await;
    key(&mut app, &client, KeyCode::Char('w'), CTRL).await;
    assert_eq!(written(&app)[1], "1 ");
    key(&mut app, &client, KeyCode::Char('u'), CTRL).await;
    assert_eq!(written(&app)[1], "");
}

#[tokio::test]
async fn a_value_the_form_does_not_take_is_named_and_nothing_is_sent() {
    let (mut app, _) = asking(booking()).await;
    let (client, seen) = hotel().await;
    burst(&mut app, &client, "A\t20\t").await;
    // A field that was left says so at once.
    let text = frame_text(&app, (100, 40));
    assert!(text.contains("Write at least 2 characters"), "{text}");
    assert!(text.contains("Enter 14 or less"), "{text}");
    assert!(!text.contains("Fill this in"), "{text}");
    // Submit from anywhere names the rest and goes to the first.
    key(&mut app, &client, KeyCode::Char('s'), CTRL).await;
    assert!(sent(&seen).is_empty());
    assert_eq!(stop(&app), Stop::Field(0));
    assert!(frame_text(&app, (100, 40)).contains("Fill this in"));
    // Writing in the field takes its advice away.
    burst(&mut app, &client, "da").await;
    assert!(!frame_text(&app, (100, 40)).contains("Write at least 2 characters"));
    key(&mut app, &client, KeyCode::Tab, NONE).await;
    key(&mut app, &client, KeyCode::Char('u'), CTRL).await;
    burst(&mut app, &client, "2.5\t").await;
    assert!(frame_text(&app, (100, 40)).contains("Enter a whole number"));
    key(&mut app, &client, KeyCode::BackTab, NONE).await;
    key(&mut app, &client, KeyCode::Char('u'), CTRL).await;
    burst(&mut app, &client, "2").await;
    for _ in 0..5 {
        key(&mut app, &client, KeyCode::Tab, NONE).await;
    }
    key(&mut app, &client, KeyCode::Up, NONE).await;
    burst(&mut app, &client, "4711").await;
    // Shown while the person looks, and hidden again once they move on.
    key(&mut app, &client, KeyCode::Char('r'), CTRL).await;
    assert!(frame_text(&app, (100, 40)).contains("4711"));
    key(&mut app, &client, KeyCode::Tab, NONE).await;
    assert!(!frame_text(&app, (100, 40)).contains("4711"));
    key(&mut app, &client, KeyCode::Char('s'), CTRL).await;
    assert_eq!(
        sent(&seen),
        [json!({"action": "accept", "content": {
            "guest": "Ada", "nights": 2, "breakfast": false, "code": "4711",
        }})]
    );
}

#[tokio::test]
async fn escape_asks_before_it_drops_what_was_filled_in() {
    let (mut app, _) = asking(booking()).await;
    let (client, seen) = hotel().await;
    burst(&mut app, &client, "Ada").await;
    key(&mut app, &client, KeyCode::Esc, NONE).await;
    assert!(sent(&seen).is_empty());
    assert!(frame_text(&app, (100, 40)).contains("Press Esc again to cancel"));
    // Any other key goes on filling it in.
    burst(&mut app, &client, " L").await;
    assert_eq!(written(&app)[0], "Ada L");
    key(&mut app, &client, KeyCode::Esc, NONE).await;
    assert!(sent(&seen).is_empty());
    key(&mut app, &client, KeyCode::Esc, NONE).await;
    assert_eq!(sent(&seen), [json!({"action": "cancel"})]);
    assert_eq!(app.notice, "Cancelled");

    // An untouched form goes at once, and so does a no.
    for (press, modifiers, action) in [
        (KeyCode::Esc, NONE, "cancel"),
        (KeyCode::Char('d'), CTRL, "decline"),
    ] {
        let (mut app, _) = asking(booking()).await;
        let (client, seen) = hotel().await;
        key(&mut app, &client, press, modifiers).await;
        assert_eq!(sent(&seen), [json!({"action": action})]);
        assert!(app.pending_elicitations.is_empty());
    }
}

#[tokio::test]
async fn a_page_says_where_it_leads_before_it_is_opened() {
    let (mut app, _) = asking(page()).await;
    let (client, seen) = hotel().await;
    let text = frame_text(&app, (100, 40));
    for shown in [
        "hotel needs your input",
        "Opens https://accounts.example.com in your browser",
        "https://accounts.example.com/connect?state=abc",
        "Open link",
        "Continue",
        "Decline",
        "Cancel",
    ] {
        assert!(text.contains(shown), "{shown}: {text}");
    }
    // Enter asks for the page. No test opens a browser, so the app does it
    // here with a stand-in.
    assert_eq!(stop(&app), Stop::Answer(Answer::Open));
    let enter = KeyEvent::new(KeyCode::Enter, NONE);
    assert_eq!(app.elicitation_key(enter), Outcome::Open);
    app.open_elicitation_page(|_| false);
    assert!(frame_text(&app, (100, 40)).contains("The browser did not open"));
    assert_eq!(stop(&app), Stop::Answer(Answer::Open));
    let mut opened = String::new();
    app.open_elicitation_page(|url| {
        url.clone_into(&mut opened);
        true
    });
    assert_eq!(opened, "https://accounts.example.com/connect?state=abc");
    assert!(frame_text(&app, (100, 40)).contains("Finish in your browser, then continue"));
    assert!(sent(&seen).is_empty(), "opening it is no answer");
    // The keyboard is on Continue now.
    key(&mut app, &client, KeyCode::Enter, NONE).await;
    assert_eq!(sent(&seen), [json!({"action": "accept"})]);

    // The arrows reach a no, and every answer has its own key too.
    let (mut app, _) = asking(page()).await;
    let (client, seen) = hotel().await;
    key(&mut app, &client, KeyCode::Right, NONE).await;
    key(&mut app, &client, KeyCode::Right, NONE).await;
    assert_eq!(stop(&app), Stop::Answer(Answer::Decline));
    key(&mut app, &client, KeyCode::Enter, NONE).await;
    assert_eq!(sent(&seen), [json!({"action": "decline"})]);

    // A message begun while the page waits goes to the prompt.
    let (mut app, _) = asking(page()).await;
    burst(&mut app, &client, "hold on").await;
    assert_eq!(app.composer.text(), "hold on");
    assert!(!app.elicitation_owns_keys());
    assert_eq!(app.pending_elicitations.len(), 1);
}

#[tokio::test]
async fn the_card_shares_the_keyboard_with_the_prompt_questions_and_approvals() {
    let (mut app, thread) = asking(booking()).await;
    let client = offline_client();
    burst(&mut app, &client, "Ada").await;
    // An approval and a question that come now wait: the next key is still
    // the form's.
    app.reduce(outside_write_event(&thread, "perm-1"), &client)
        .await
        .unwrap();
    let question = json!({"questionId": "q-1", "prompt": "Which?", "choices": ["a", "b"]});
    send(&mut app, &thread, "question.requested", question).await;
    burst(&mut app, &client, " y1").await;
    assert_eq!(written(&app)[0], "Ada y1");
    assert_eq!(app.pending_permissions.len(), 1);
    assert!(frame_text(&app, (100, 40)).contains("hotel needs your input"));

    // Ctrl+G lets go of it: the approval shows, and then takes its keys.
    key(&mut app, &client, KeyCode::Char('g'), CTRL).await;
    assert!(!app.elicitation_owns_keys());
    assert!(!frame_text(&app, (100, 40)).contains("Guest *"));
    send(
        &mut app,
        &thread,
        "permission.resolved",
        json!({"permissionId": "perm-1", "decision": "once"}),
    )
    .await;
    assert!(!app.elicitation_owns_keys(), "the question comes first");
    send(
        &mut app,
        &thread,
        "question.resolved",
        json!({"questionId": "q-1", "resolution": "answered"}),
    )
    .await;
    assert!(app.elicitation_owns_keys());
    assert_eq!(written(&app)[0], "Ada y1", "what was filled in is kept");

    // Over a message being written, a new request does not take the keys;
    // ctrl+g gives them to it.
    key(&mut app, &client, KeyCode::Char('g'), CTRL).await;
    burst(&mut app, &client, "hi").await;
    assert_eq!(app.composer.text(), "hi");
    let next = serde_json::to_value(asked(&thread, "ask-2", page())).unwrap();
    send(&mut app, &thread, "elicitation.requested", next).await;
    assert!(!app.elicitation_owns_keys());
    let text = frame_text(&app, (100, 40));
    assert!(text.contains("1 of 2") && text.contains("Ada y1"), "{text}");
    key(&mut app, &client, KeyCode::Char('g'), CTRL).await;
    assert!(app.elicitation_owns_keys());

    // Its server left: the next request is on the card, and nobody else's
    // answer says what was in it.
    send(
        &mut app,
        &thread,
        "elicitation.resolved",
        json!({"id": "ask-1", "threadId": thread.id, "action": "cancel"}),
    )
    .await;
    assert_eq!(app.notice, "hotel no longer needs your input");
    let text = frame_text(&app, (100, 40));
    assert!(
        text.contains("accounts.example.com") && !text.contains("Ada"),
        "{text}"
    );
}

#[tokio::test]
async fn a_reconnect_keeps_the_form_and_an_answer_that_fails_leaves_it() {
    let (mut app, thread) = asking(booking()).await;
    let client = offline_client();
    burst(&mut app, &client, "Ada").await;
    let waiting = asked(&thread, "ask-1", booking());
    let mut elsewhere = asked(&fixture_thread(), "ask-9", booking());
    elsewhere.root_thread_id = None;
    app.hydrate_elicitations(vec![waiting, elsewhere]);
    assert!(app.elicitation_owns_keys());
    assert_eq!(app.pending_elicitations.len(), 1);
    assert_eq!(written(&app)[0], "Ada");

    // The server cannot be reached: the form stays, filled in.
    let failed = crate::input::settle_elicitation(
        &mut app,
        &client,
        Outcome::Send(ElicitationReply::Decline),
    )
    .await;
    assert!(failed.is_err());
    assert_eq!(written(&app)[0], "Ada");

    // Answered in another client: the card goes, quietly.
    let (gone, seen) = recording_server(|_, _| {
        (
            "404 Not Found",
            json!({"code": "not_found", "message": "not found", "retryable": false}).to_string(),
        )
    })
    .await;
    key(&mut app, &gone, KeyCode::Char('d'), CTRL).await;
    assert_eq!(requested(&seen).len(), 1);
    assert!(app.pending_elicitations.is_empty());
    assert_eq!(app.notice, "Already answered");
}

#[tokio::test]
async fn a_click_picks_a_field_a_box_or_an_answer() {
    let (mut app, _) = asking(booking()).await;
    let (client, seen) = hotel().await;
    let click = async |app: &mut App, stop: Stop| {
        app.lines((100, 40));
        let (row, column) = {
            let hits = app.hit_rows.borrow();
            let hit = hits
                .iter()
                .find(|hit| hit.target == HitTarget::ElicitationStop(stop))
                .unwrap_or_else(|| panic!("{stop:?} is not on screen"));
            (hit.row, hit.start + 3)
        };
        for kind in [
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::Up(MouseButton::Left),
        ] {
            crate::input::mouse::handle_mouse(app, mouse(kind, column, row), &client)
                .await
                .unwrap();
        }
    };
    click(&mut app, Stop::Field(1)).await;
    burst(&mut app, &client, "3").await;
    assert_eq!(written(&app), ["", "3", ""]);
    click(&mut app, Stop::Pick(4, 1)).await;
    assert!(frame_text(&app, (100, 40)).contains("[✓] desk"));
    click(&mut app, Stop::Answer(Answer::Decline)).await;
    assert_eq!(sent(&seen), [json!({"action": "decline"})]);
}

/// Every row fits the terminal, the title and the answers are always there,
/// and the field with the keyboard is always in view.
#[tokio::test]
async fn the_card_fits_any_terminal_in_every_language() {
    let long = json!({
        "type": "object",
        "properties": (0..30)
            .map(|index| (
                format!("field{index}"),
                json!({"type": "string", "title": format!("Setting number {index} of the service"),
                    "description": "What the service does with it, in a sentence long enough to wrap"}),
            ))
            .collect::<serde_json::Map<_, _>>(),
    });
    let (mut app, _) = asking(elicitation_form(&long).unwrap()).await;
    let client = offline_client();
    for at in 0..33 {
        for (width, height) in [(160, 50), (80, 24), (60, 16), (40, 12), (30, 8), (30, 5)] {
            let text = frame_text(&app, (width, height));
            for row in text.lines() {
                assert!(
                    haarness_opentui::display_width(row) <= width as usize,
                    "{width}x{height}: {row}"
                );
            }
            if at < 30 {
                let name = format!("Setting number {at}");
                assert!(
                    text.contains(&name[..name.len().min(16)]),
                    "{width}: {text}"
                );
            }
            if width >= 60 {
                assert!(text.contains("hotel needs your input"), "{text}");
                assert!(text.contains("Submit") && text.contains("Cancel"), "{text}");
            }
        }
        key(&mut app, &client, KeyCode::Down, NONE).await;
    }
    // Page keys read the rest of it without moving the keyboard.
    let (before, shown, total) = app.elicitation_rows.get();
    assert!(before + shown == total && shown < total);
    key(&mut app, &client, KeyCode::PageUp, NONE).await;
    frame_text(&app, (80, 24));
    assert!(app.elicitation_rows.get().0 < before);

    for (language, code, _) in crate::locale::Language::ALL {
        for request in [booking(), page()] {
            let (mut app, _) = asking(request).await;
            app.language = language;
            for width in [100, 60, 40] {
                for row in frame_text(&app, (width, 40)).lines() {
                    assert!(
                        haarness_opentui::display_width(row) <= width as usize,
                        "{code} {width}: {row}"
                    );
                }
            }
        }
    }
}

/// An address made to look like another site's never gets as far as the
/// card, and one too long for a row shows all of its site.
#[tokio::test]
async fn a_long_site_is_shown_to_its_end() {
    for refused in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "http://example.com/",
        "https://bank.example@elsewhere.example/",
    ] {
        assert!(elicitation_url(refused, "v").is_err(), "{refused}");
    }
    let site = format!(
        "https://{}.example.com",
        ["login-bank-example"; 4].join(".")
    );
    let (app, _) = asking(elicitation_url(&format!("{site}/a"), "v").unwrap()).await;
    let text: String = frame_text(&app, (60, 30))
        .lines()
        .map(|row| row.trim_start_matches('▎').trim())
        .collect();
    assert!(text.contains(&site), "{text}");
}
