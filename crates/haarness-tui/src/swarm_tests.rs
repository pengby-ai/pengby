//! The pane behind `/swarm`: it follows the team's events, reads well at
//! small and wide sizes, and only its keys post, open and stop.
use super::background_tests::recording_server;
use super::*;
use crate::api::ApiClient;
use crate::state::Overlay;
use haarness_protocol::{
    TEAM_COORDINATOR, TEAMS_CAPABILITY, Team, TeamId, TeamMember, TeamMemberStatus, TeamMessage,
    TeamStatus, TeamTask, TeamTaskStatus, TeamWorkspaceMode,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

const NONE: KeyModifiers = KeyModifiers::NONE;
const CTRL: KeyModifiers = KeyModifiers::CONTROL;

struct Scene {
    app: App,
    root: Thread,
    team: Team,
}

impl Scene {
    /// A chat on a server with teams, before it has one.
    fn new() -> Self {
        let root = fixture_thread();
        let mut app = App::new(root.clone(), vec![root.clone()], vec![], vec![], vec![]);
        app.server_info = Some(side_server_info(vec![TEAMS_CAPABILITY.into()]));
        let team = Team {
            id: TeamId::new(),
            title: "Auth refactor".into(),
            goal: "Split the auth module".into(),
            root_thread_id: root.id,
            status: TeamStatus::Active,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        Self { app, root, team }
    }

    async fn event(&mut self, event: &str, payload: Value) {
        let root = self.root.id;
        self.app
            .reduce(fixture_event(event, root, root, payload), &offline_client())
            .await
            .unwrap();
    }

    async fn status(&mut self, status: TeamStatus) {
        self.team.status = status;
        self.event("team.updated", json!({"team": self.team})).await;
    }

    fn member(&self, name: &str, role: &str, status: TeamMemberStatus) -> TeamMember {
        let leads = name == TEAM_COORDINATOR;
        TeamMember {
            // The same member each time it is told about.
            id: Uuid::from_u128(name.bytes().fold(0, |id, byte| id * 256 + u128::from(byte))),
            team_id: self.team.id,
            name: name.into(),
            role: role.into(),
            thread_id: if leads {
                self.root.id
            } else {
                haarness_protocol::ThreadId::new()
            },
            agent: "build".into(),
            provider: "echo".into(),
            model: "echo-1".into(),
            engine: None,
            workspace_mode: TeamWorkspaceMode::Worktree,
            worktree_path: (name == "backend").then(|| "/tmp/backend".into()),
            branch: (name == "backend").then(|| "swarm/auth-refactor-1a2b/backend".into()),
            status,
            created_at: Utc::now(),
        }
    }

    async fn joins(&mut self, name: &str, role: &str, status: TeamMemberStatus) {
        let member = self.member(name, role, status);
        self.event("team.member_updated", json!({"member": member}))
            .await;
    }

    async fn task(&mut self, id: u32, title: &str, owner: Option<&str>, status: TeamTaskStatus) {
        let task = TeamTask {
            id: format!("t{id}"),
            team_id: self.team.id,
            title: title.into(),
            description: String::new(),
            owner: owner.map(str::to_owned),
            status,
            depends_on: Vec::new(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        self.event("team.task_updated", json!({"task": task})).await;
    }

    async fn says(&mut self, sequence: u64, author: &str, body: &str) {
        let message = TeamMessage {
            id: Uuid::now_v7(),
            team_id: self.team.id,
            sequence,
            author: author.into(),
            body: body.into(),
            mentions: Vec::new(),
            created_at: Utc::now(),
        };
        self.event("team.message_posted", json!({"message": message}))
            .await;
    }

    /// Four chats, five tasks and a board.
    async fn at_work() -> Self {
        let mut scene = Self::new();
        scene.status(TeamStatus::Active).await;
        scene
            .joins(TEAM_COORDINATOR, "Leads the team", TeamMemberStatus::Idle)
            .await;
        scene
            .joins(
                "backend",
                "REST endpoints and storage",
                TeamMemberStatus::Working,
            )
            .await;
        scene
            .joins(
                "ui",
                "Login and settings screens",
                TeamMemberStatus::Waiting,
            )
            .await;
        scene
            .joins("review", "Reads every branch", TeamMemberStatus::Done)
            .await;
        scene
            .task(
                1,
                "Split the session store",
                Some("backend"),
                TeamTaskStatus::Done,
            )
            .await;
        scene
            .task(
                2,
                "Move tokens to the new store",
                Some("backend"),
                TeamTaskStatus::InProgress,
            )
            .await;
        scene
            .task(
                3,
                "Rebuild the login screen",
                Some("ui"),
                TeamTaskStatus::Review,
            )
            .await;
        scene
            .task(4, "Rotate old tokens", None, TeamTaskStatus::Blocked)
            .await;
        scene
            .task(
                5,
                "Read the merged result",
                Some("review"),
                TeamTaskStatus::Open,
            )
            .await;
        scene
            .says(1, "coordinator", "@backend take `t1` first, then `t2`.")
            .await;
        scene
            .says(2, "backend", "@coordinator `t1` is done.\n\n- 14 tests pass\n- on `swarm/auth-refactor-1a2b/backend`")
            .await;
        scene
            .says(3, "user", "@ui keep the old colours, please")
            .await;
        scene
    }

    fn open(&mut self) {
        assert!(self.app.toggle_swarm("swarm", ""));
        assert!(matches!(self.app.overlay, Overlay::Swarm));
    }
}

type Seen = Arc<Mutex<Vec<(String, String)>>>;

async fn server() -> (ApiClient, Seen) {
    recording_server(|line, _| {
        if line.contains("/messages ") {
            ("201 Created", "{}".into())
        } else {
            ("200 OK", "[]".into())
        }
    })
    .await
}

fn posts(seen: &Seen) -> Vec<(String, Value)> {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|(line, _)| line.starts_with("POST "))
        .map(|(line, body)| {
            let path = line.split(' ').nth(1).unwrap().to_owned();
            (path, serde_json::from_str(body).unwrap())
        })
        .collect()
}

async fn key(app: &mut App, client: &ApiClient, code: KeyCode, modifiers: KeyModifiers) {
    crate::input::handle_key(app, KeyEvent::new(code, modifiers), client)
        .await
        .unwrap();
}

#[tokio::test]
async fn nothing_shows_until_the_chat_has_a_team() {
    let mut scene = Scene::new();
    let plain = frame_text(&scene.app, (80, 24));
    assert!(!plain.contains("swarm"), "{plain}");
    // The line stays at the prompt, to be given a goal.
    assert!(scene.app.toggle_swarm("swarm", ""));
    assert!(matches!(scene.app.overlay, Overlay::None));
    assert!(scene.app.notice.contains("/swarm <goal>"));
    // With one it goes to the server, and so does all of it where the server
    // has no teams.
    assert!(!scene.app.toggle_swarm("swarm", "Refactor auth"));
    scene.app.server_info = None;
    assert!(!scene.app.toggle_swarm("swarm", ""));

    // Another conversation's team changes nothing here.
    let mut scene = Scene::new();
    let other = haarness_protocol::ThreadId::new();
    let event = fixture_event("team.updated", other, other, json!({"team": scene.team}));
    scene.app.reduce(event, &offline_client()).await.unwrap();
    assert!(scene.app.swarm.team.is_none());
}

#[tokio::test]
async fn the_status_band_counts_a_team_while_it_is_under_way() {
    let mut scene = Scene::at_work().await;
    // The note that no provider is connected goes before everything else.
    scene.app.notice.clear();
    let band = "/swarm 1 working · 1 waiting · 1/5";
    for size in [(80, 24), (120, 36)] {
        let shown = frame_text(&scene.app, size);
        assert!(shown.contains(band), "{size:?}\n{shown}");
    }
    scene.status(TeamStatus::Paused).await;
    assert!(frame_text(&scene.app, (80, 24)).contains("/swarm paused · 1/5"));
    scene.status(TeamStatus::Completed).await;
    assert!(!frame_text(&scene.app, (80, 24)).contains("/swarm"));
}

#[tokio::test]
async fn the_pane_shows_who_does_what_and_the_newest_messages() {
    let mut scene = Scene::at_work().await;
    scene.open();
    for (width, height) in [(80, 24), (120, 36), (60, 20)] {
        let shown = frame_text(&scene.app, (width, height));
        if std::env::var_os("SHOW_FRAMES").is_some() {
            println!("{width}x{height}\n{shown}\n");
        }
        for text in [
            "Auth refactor",
            "coordinator",
            "backend",
            "1/5",
            "Rebuild the login screen",
            "keep the old colours",
            "enter open chat",
        ] {
            assert!(shown.contains(text), "{text} at {width}x{height}\n{shown}");
        }
        assert!(shown.lines().all(|line| line.width() <= width as usize));
    }
    let wide = frame_text(&scene.app, (120, 36));
    assert!(wide.contains("swarm/auth-refactor-1a2b/backend"), "{wide}");
    assert!(frame_text(&scene.app, (80, 24)).contains("1a2b/backend"));

    // A long board scrolls; the newest stays in view until it does.
    for sequence in 4..30 {
        scene
            .says(sequence, "backend", &format!("Message {sequence}"))
            .await;
    }
    let newest = frame_text(&scene.app, (80, 24));
    assert!(newest.contains("Message 29") && !newest.contains("Message 4\n"));
    let (client, _) = server().await;
    for _ in 0..40 {
        key(&mut scene.app, &client, KeyCode::PageUp, NONE).await;
    }
    let oldest = frame_text(&scene.app, (80, 24));
    assert!(oldest.contains("first, then"), "{oldest}");

    // Many tasks give way to the board, those that are done first.
    for id in 6..30 {
        scene
            .task(id, &format!("Task {id}"), None, TeamTaskStatus::Done)
            .await;
    }
    let crowded = frame_text(&scene.app, (80, 24));
    assert!(
        crowded.contains("Rotate old tokens") && crowded.contains("more"),
        "{crowded}"
    );
    assert!(crowded.contains("Board"), "{crowded}");

    scene.app.language = crate::locale::Language::Arabic;
    let arabic = frame_text(&scene.app, (80, 24));
    assert!(arabic.contains("backend") && arabic.lines().all(|line| line.width() <= 80));
}

#[tokio::test]
async fn the_person_posts_mentions_and_stops_from_the_pane() {
    let mut scene = Scene::at_work().await;
    let (client, seen) = server().await;
    scene.open();
    let app = &mut scene.app;
    key(app, &client, KeyCode::Down, NONE).await;
    key(app, &client, KeyCode::Tab, NONE).await;
    assert_eq!(app.swarm.composer.text(), "@backend ");
    for character in "go on".chars() {
        key(app, &client, KeyCode::Char(character), NONE).await;
    }
    assert!(posts(&seen).is_empty());
    key(app, &client, KeyCode::Enter, NONE).await;
    let team = scene.team.id;
    assert_eq!(
        posts(&seen),
        [(
            format!("/v1/teams/{team}/messages"),
            json!({"body": "@backend go on"})
        )]
    );
    assert!(app.swarm.composer.is_empty());

    // Stopping takes the same key twice, for the same member.
    seen.lock().unwrap().clear();
    key(app, &client, KeyCode::Char('x'), CTRL).await;
    assert!(frame_text(app, (80, 24)).contains("ctrl+x again stops backend"));
    key(app, &client, KeyCode::Down, NONE).await;
    key(app, &client, KeyCode::Char('x'), CTRL).await;
    assert!(posts(&seen).is_empty());
    key(app, &client, KeyCode::Char('x'), CTRL).await;
    key(app, &client, KeyCode::Up, NONE).await;
    key(app, &client, KeyCode::Up, NONE).await;
    key(app, &client, KeyCode::Char('x'), CTRL).await;
    assert!(frame_text(app, (80, 24)).contains("stops the whole team"));
    key(app, &client, KeyCode::Char('x'), CTRL).await;
    let stop = |body: Value| (format!("/v1/teams/{team}/stop"), body);
    assert_eq!(
        posts(&seen),
        [
            stop(json!({"member": "ui", "cleanWorktrees": false})),
            stop(json!({"member": null, "cleanWorktrees": false})),
        ]
    );
    // Its keys never reach the prompt behind it, and Esc leaves it.
    assert!(app.composer.is_empty());
    key(app, &client, KeyCode::Esc, NONE).await;
    assert!(matches!(app.overlay, Overlay::None));

    scene.status(TeamStatus::Stopped).await;
    scene.open();
    let over = frame_text(&scene.app, (80, 24));
    assert!(
        over.contains("stopped") && !over.contains("Post to the board"),
        "{over}"
    );
}

#[tokio::test]
async fn a_members_chat_says_how_it_stands_and_leads_to_the_team() {
    let mut scene = Scene::at_work().await;
    let (client, _) = server().await;
    let team = scene.app.swarm.team.as_ref().unwrap();
    let ui = team.members.iter().position(|it| it.name == "ui").unwrap();
    let chat = team.members[ui].thread_id;
    let app = &mut scene.app;
    assert!(app.swarm_member().is_none());
    assert_eq!(
        app.child_notice(),
        "Child agent view — ↑ parent · ←/→ siblings"
    );
    let root = app.thread.clone();
    app.parent_stack.push(root.clone());
    app.thread.id = chat;
    app.thread.is_subagent = true;
    app.thread.title = "Login and settings screens".into();
    app.notice = app.child_notice();
    for size in [(80, 24), (120, 36)] {
        let shown = frame_text(app, size);
        for text in ["↵ team", "waiting", "↑ parent · enter team"] {
            assert!(shown.contains(text), "{size:?} {text}\n{shown}");
        }
        assert!(!shown.contains("status unavailable"), "{shown}");
    }

    key(app, &client, KeyCode::Enter, NONE).await;
    assert!(matches!(app.overlay, Overlay::Swarm));
    assert_eq!(app.swarm.picked, ui);
    assert!(app.swarm.composer.is_empty());
    key(app, &client, KeyCode::Esc, NONE).await;
    // What is typed there is a message to that member, on the board.
    for character in "hi".chars() {
        key(app, &client, KeyCode::Char(character), NONE).await;
    }
    assert!(matches!(app.overlay, Overlay::Swarm));
    assert_eq!(app.swarm.composer.text(), "@ui hi");
    assert!(app.composer.is_empty());
    // A draft left in the box is gone on with.
    key(app, &client, KeyCode::Esc, NONE).await;
    key(app, &client, KeyCode::Char('!'), NONE).await;
    assert_eq!(app.swarm.composer.text(), "@ui hi!");
}

#[test]
fn a_team_tools_row_names_whom_or_what_it_is_about() {
    use crate::view::swarm::tool_argument;
    for (step, arguments, shown) in [
        (
            "create",
            json!({"title": "Passkeys", "goal": "…"}),
            "Passkeys",
        ),
        ("spawn", json!({"name": "ui", "role": "Screens"}), "@ui"),
        ("post", json!({"body": "@ui go\n\non"}), "@ui go on"),
        ("task", json!({"id": "t1", "status": "done"}), "t1 · done"),
        ("task", json!({"title": "Read it"}), "Read it"),
        ("stop", json!({"member": "@ui"}), "@ui"),
    ] {
        assert_eq!(tool_argument(step, &arguments).as_deref(), Some(shown));
    }
    assert_eq!(tool_argument("stop", &json!({})), None);
    assert_eq!(tool_argument("status", &json!({})), None);
}

#[test]
fn the_card_for_a_new_member_says_who_it_is_and_what_it_is_told() {
    let detail = json!({
        "name": "ui", "role": "Login screen", "workspace": "worktree", "brief": "Take `t4`.\nLeave the API alone.",
    });
    let card = |detail: &Value| crate::view::approval::team_member(detail, &str::to_owned);
    assert_eq!(
        card(&detail).as_deref(),
        Some("@ui · Login screen · worktree\nTake `t4`.\nLeave the API alone.")
    );
    let reads = json!({"name": "qa", "role": "Reads", "workspace": "inherit", "brief": "Read."});
    assert_eq!(card(&reads).as_deref(), Some("@qa · Reads\nRead."));
    assert_eq!(card(&json!({"role": "Nobody"})), None);
}
