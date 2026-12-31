//! `/followups`: what each spelling asks the server for, and what the person
//! is left with.
use super::background_tests::recording_server;
use super::*;
use crate::followups::{Asked, opening, parse};
use crate::state::{OptionsKind, Overlay, OverlayChoice};
use haarness_protocol::{FollowUp, FollowUpStatus};
use serde_json::{Value, json};

fn item(number: u32, title: &str, notes: &str) -> FollowUp {
    FollowUp {
        id: format!("id-{number}"),
        key: format!("FU-{number}"),
        title: title.into(),
        notes: notes.into(),
        status: FollowUpStatus::Open,
        source_thread_id: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    }
}

/// A window with a chat nobody has written in.
fn app() -> App {
    let mut thread = fixture_thread();
    thread.title = haarness_protocol::UNTITLED_CHAT_TITLE.into();
    App::new(thread.clone(), vec![thread], vec![], vec![], vec![])
}

#[test]
fn every_spelling_is_read_and_an_unclear_one_is_refused() {
    let done = |key: &str| Asked::Mark(key.into(), FollowUpStatus::Done);
    for (arguments, expected) in [
        ("", Some(Asked::List)),
        ("list", Some(Asked::List)),
        (
            "add Tidy  the parser",
            Some(Asked::Add("Tidy  the parser".into())),
        ),
        ("ADD x", Some(Asked::Add("x".into()))),
        ("done FU-3", Some(done("FU-3"))),
        ("done fu-3", Some(done("FU-3"))),
        ("done 3", Some(done("FU-3"))),
        (
            "dismiss fu-12",
            Some(Asked::Mark("FU-12".into(), FollowUpStatus::Dismissed)),
        ),
        ("start FU-1", Some(Asked::Start("FU-1".into()))),
        ("add", None),
        ("done", None),
        ("done FU-1 FU-2", None),
        ("tidy the parser", None),
    ] {
        assert_eq!(parse(arguments), expected, "{arguments:?}");
    }
    assert_eq!(opening(&item(3, "Tidy", "")), "Tidy (FU-3)");
    assert_eq!(
        opening(&item(3, "Tidy", "See a.rs")),
        "Tidy (FU-3)\n\nSee a.rs"
    );
}

#[tokio::test]
async fn noting_one_leaves_the_chat_and_says_its_key() {
    let (client, seen) = recording_server(|line, _| {
        assert!(line.starts_with("POST /v1/followups "), "{line}");
        ("201 Created", json!(item(4, "Add tests", "")).to_string())
    })
    .await;
    let mut app = app();
    let chat = app.thread.id;
    app.execute_command("/followups add Add tests", &client)
        .await
        .unwrap();
    assert_eq!(app.thread.id, chat);
    assert!(app.notice.contains("FU-4"), "{}", app.notice);
    assert!(matches!(app.overlay, Overlay::None));
    let body: Value = serde_json::from_str(&seen.lock().unwrap()[0].1).unwrap();
    assert_eq!(
        body,
        json!({"title": "Add tests"}),
        "an empty chat is no source"
    );
    app.thread.title = "The parser".into();
    app.execute_command("/followups add Add tests", &client)
        .await
        .unwrap();
    let body: Value = serde_json::from_str(&seen.lock().unwrap()[1].1).unwrap();
    assert_eq!(
        body,
        json!({"title": "Add tests", "sourceThreadId": chat.to_string()})
    );
}

#[tokio::test]
async fn the_list_opens_what_can_be_done_and_a_settled_one_leaves_it() {
    let (client, seen) = recording_server(|line, _| {
        if line.starts_with("PATCH /v1/followups/FU-1 ") {
            let mut done = item(1, "Tidy", "");
            done.status = FollowUpStatus::Done;
            ("200 OK", json!(done).to_string())
        } else {
            assert!(line.starts_with("GET /v1/followups?status=open "), "{line}");
            (
                "200 OK",
                json!([item(1, "Tidy", "See a.rs"), item(2, "Add tests", "")]).to_string(),
            )
        }
    })
    .await;
    let mut app = app();
    app.execute_command("/fu", &client).await.unwrap();
    let Overlay::Options { kind, entries, .. } = &app.overlay else {
        panic!("the list is open");
    };
    assert!(matches!(kind, OptionsKind::FollowUps));
    assert_eq!(entries.len(), 2);
    assert_eq!(
        (entries[0].label.as_str(), entries[0].description.as_str()),
        ("FU-1  Tidy", "See a.rs")
    );
    app.execute_choice(
        OverlayChoice::Option(OptionsKind::FollowUps, "FU-1".into()),
        &client,
    )
    .await
    .unwrap();
    assert!(matches!(
        app.overlay,
        Overlay::Options {
            kind: OptionsKind::FollowUpActions,
            ..
        }
    ));
    app.execute_choice(
        OverlayChoice::Option(OptionsKind::FollowUpActions, "done:FU-1".into()),
        &client,
    )
    .await
    .unwrap();
    assert_eq!(app.notice, "FU-1 is done");
    assert!(matches!(
        app.overlay,
        Overlay::Options {
            kind: OptionsKind::FollowUps,
            ..
        }
    ));
    let changed: Value = serde_json::from_str(&seen.lock().unwrap()[1].1).unwrap();
    assert_eq!(changed, json!({"status": "done"}));
}

/// The new chat's first message is the person's to send.
#[tokio::test]
async fn starting_one_puts_it_in_the_message_box() {
    let (client, seen) = recording_server(|_, _| {
        (
            "200 OK",
            json!([item(2, "Add tests", "For a.rs")]).to_string(),
        )
    })
    .await;
    let mut app = app();
    app.execute_command("/followups start 2", &client)
        .await
        .unwrap();
    assert_eq!(app.composer.text(), "Add tests (FU-2)\n\nFor a.rs");
    app.composer.set_text(String::new());
    app.execute_command("/followups start 9", &client)
        .await
        .unwrap();
    assert!(app.composer.is_empty());
    assert_eq!(seen.lock().unwrap().len(), 2, "nothing was started");
}

#[tokio::test]
async fn an_older_server_says_so() {
    let (client, _) = recording_server(|_, _| ("404 Not Found", String::new())).await;
    let mut app = app();
    app.execute_command("/followups", &client).await.unwrap();
    assert!(app.notice.contains("update and restart"), "{}", app.notice);
    // One that has follow-ups, but not this one, is not out of date.
    let (client, _) = recording_server(|_, _| {
        (
            "404 Not Found",
            json!({"error": {"code": "not_found", "message": "There is no follow-up FU-9"}})
                .to_string(),
        )
    })
    .await;
    app.execute_command("/followups done 9", &client)
        .await
        .unwrap();
    assert!(app.notice.contains("FU-9"), "{}", app.notice);
}
