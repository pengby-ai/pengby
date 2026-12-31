//! The project's follow-ups and pull requests over HTTP, as clients use them.
use super::backend_apis::{Server, git};
use super::*;
use haarness_protocol::{
    FollowUp, FollowUpStatus, PullRequestsUnavailable, VcsPullRequestResponse,
    VcsPullRequestsResponse,
};
use reqwest::{Method, StatusCode};
use serde_json::json;

async fn add(server: &Server, body: Value) -> (StatusCode, Value) {
    let response = server
        .request(Method::POST, "/followups")
        .json(&body)
        .send()
        .await
        .unwrap();
    (response.status(), response.json().await.unwrap())
}

#[tokio::test]
async fn follow_ups_are_noted_changed_listed_and_removed() {
    let server = Server::start(true, None).await;
    let info: ServerInfo = server.get("/info").await;
    for capability in [
        haarness_protocol::FOLLOW_UPS_CAPABILITY,
        haarness_protocol::VCS_PULL_REQUESTS_CAPABILITY,
    ] {
        assert!(info.capabilities.iter().any(|known| known == capability));
    }
    assert!(server.get::<Vec<FollowUp>>("/followups").await.is_empty());

    let chat = server.chat("Parser work").await;
    let mut events = server.runtime.events().subscribe(None).receiver;
    let (status, first) = add(
        &server,
        json!({"title": " Tidy the\nparser ", "notes": "It repeats itself.\n", "sourceThreadId": chat.id}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let first: FollowUp = serde_json::from_value(first).unwrap();
    assert_eq!(
        (
            first.key.as_str(),
            first.title.as_str(),
            first.notes.as_str()
        ),
        ("FU-1", "Tidy the parser", "It repeats itself.")
    );
    assert_eq!(first.source_thread_id, Some(chat.id));
    let told = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let event = events.recv().await.unwrap();
            if event.event_type == "followups.updated" {
                return event.payload;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(told["key"], "FU-1");
    assert!(
        server.runtime.active_turns().await.unwrap().is_empty(),
        "noting something starts nothing"
    );

    for (body, why) in [
        (json!({"title": "  "}), "nothing to do is no follow-up"),
        (
            json!({"title": "x".repeat(301)}),
            "a title is one short line",
        ),
    ] {
        assert_eq!(add(&server, body).await.0, StatusCode::BAD_REQUEST, "{why}");
    }
    let nobody = add(
        &server,
        json!({"title": "x", "sourceThreadId": uuid::Uuid::now_v7()}),
    )
    .await;
    assert_eq!(nobody.0, StatusCode::NOT_FOUND);

    assert_eq!(
        add(&server, json!({"title": "Add tests"})).await.1["key"],
        "FU-2"
    );
    let done: FollowUp = server
        .request(Method::PATCH, "/followups/fu-1")
        .json(&json!({"status": "done", "notes": ""}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        (done.status, done.notes.as_str()),
        (FollowUpStatus::Done, "")
    );
    assert_eq!(done.id, first.id);
    let keys = async |query: &str| -> Vec<String> {
        server
            .get::<Vec<FollowUp>>(&format!("/followups{query}"))
            .await
            .into_iter()
            .map(|item| item.key)
            .collect()
    };
    assert_eq!(keys("").await, ["FU-2", "FU-1"], "open ones come first");
    assert_eq!(keys("?status=done").await, ["FU-1"]);
    assert_eq!(keys("?status=dismissed").await, Vec::<String>::new());

    let remove = async |id: &str| {
        server
            .request(Method::DELETE, &format!("/followups/{id}"))
            .send()
            .await
            .unwrap()
            .status()
    };
    assert_eq!(remove(&first.id).await, StatusCode::NO_CONTENT);
    assert_eq!(remove(&first.id).await, StatusCode::NOT_FOUND);
    assert_eq!(keys("").await, ["FU-2"]);
}

/// What a subagent comes across is noted under the chat a person can open.
#[tokio::test]
async fn a_subagents_find_belongs_to_the_chat_that_started_it() {
    let server = Server::start(true, None).await;
    let chat = server.chat("Lead").await;
    let helper = server
        .runtime
        .create_thread(CreateThreadRequest {
            parent_id: Some(chat.id),
            ..CreateThreadRequest::default()
        })
        .await
        .unwrap();
    let (_, item) = add(&server, json!({"title": "x", "sourceThreadId": helper.id})).await;
    let expected = if helper.is_subagent {
        chat.id
    } else {
        helper.id
    };
    assert_eq!(item["sourceThreadId"], json!(expected));
}

#[tokio::test]
async fn pull_requests_that_cannot_be_read_say_why() {
    let server = Server::start(true, None).await;
    let pull: VcsPullRequestResponse = server.get("/vcs/pr").await;
    assert_eq!(pull.unavailable, Some(PullRequestsUnavailable::NotGithub));
    assert!(pull.pull_request.is_none());
    let open: VcsPullRequestsResponse = server.get("/vcs/prs").await;
    assert_eq!(open.unavailable, Some(PullRequestsUnavailable::NotGithub));

    // On no branch there is none to ask about, whatever the remote is.
    git(
        &server.folder,
        &[
            "remote",
            "add",
            "origin",
            "https://example.invalid/acme/widgets.git",
        ],
    );
    git(&server.folder, &["switch", "--quiet", "--detach"]);
    let pull: VcsPullRequestResponse = server.get("/vcs/pr?refresh=true").await;
    assert_eq!(pull, VcsPullRequestResponse::default());

    std::fs::remove_dir_all(server.folder.join(".git")).unwrap();
    let pull: VcsPullRequestResponse = server.get("/vcs/pr").await;
    assert_eq!(
        pull.unavailable,
        Some(PullRequestsUnavailable::NoRepository)
    );

    let untrusted = Server::start(false, None).await;
    let pull: VcsPullRequestResponse = untrusted.get("/vcs/pr").await;
    assert_eq!(pull.unavailable, Some(PullRequestsUnavailable::Untrusted));
}

#[tokio::test]
async fn a_guest_of_a_published_chat_gets_neither() {
    let server = Server::start(true, None).await;
    let chat = server.chat("Shared").await;
    add(&server, json!({"title": "The owner's own"})).await;
    let guest = |method, path| {
        server
            .request(method, path)
            .header("x-pengby-remote-thread", chat.id.to_string())
    };
    for request in [
        guest(Method::GET, "/followups"),
        guest(Method::GET, "/followups?status=open"),
        guest(Method::POST, "/followups").json(&json!({"title": "From a guest"})),
        guest(Method::PATCH, "/followups/FU-1").json(&json!({"status": "done"})),
        guest(Method::DELETE, "/followups/FU-1"),
        guest(Method::GET, "/vcs/pr"),
        guest(Method::GET, "/vcs/prs"),
    ] {
        assert_eq!(
            request.send().await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
    }
    let kept: Vec<FollowUp> = server.get("/followups").await;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].status, FollowUpStatus::Open);
    let shown: ServerInfo = guest(Method::GET, "/info")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        !shown
            .capabilities
            .iter()
            .any(|known| known.starts_with("followups") || known.starts_with("vcs-"))
    );
}
