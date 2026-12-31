//! A team at work over the real server: who joins it, where its members
//! work, what wakes them, how it ends, and who has a say in it.
use super::*;
use haarness_protocol::{
    ApprovalMode, ItemData, TEAM_MEMBER_UPDATED_EVENT, TEAM_MESSAGE_POSTED_EVENT,
    TEAM_TASK_UPDATED_EVENT, TEAM_UPDATED_EVENT, TEAMS_CAPABILITY, Team, TeamMember,
    TeamMemberStatus, TeamSnapshot, TeamStatus, TeamStopResponse, TeamTaskStatus,
    TeamWorkspaceMode, ThreadId,
};
use haarness_server::teams::{ManagedTeamWorktrees, team_tools};
use reqwest::{Method, StatusCode};
use serde_json::json;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// One reply of a model.
enum Reply {
    Call(&'static str, Value),
    Say(&'static str),
    Fail(&'static str),
    /// Silence until the turn is stopped.
    Hang,
}
use Reply::{Call, Fail, Hang, Say};

struct Line {
    /// Text the model waits for before it says this. Until it has read it, it
    /// says "Waiting." and its turn ends, as one ends that has nothing to do
    /// before a message wakes it.
    after: &'static str,
    reply: Reply,
}

fn now(reply: Reply) -> Line {
    Line { after: "", reply }
}

fn once(after: &'static str, reply: Reply) -> Line {
    Line { after, reply }
}

const LEAD: &str = "coordinator";

/// A model with a script for each member, told apart by the instructions its
/// chat works under.
#[derive(Clone, Default)]
struct Cast {
    scripts: Arc<Mutex<HashMap<&'static str, VecDeque<Line>>>>,
    requests: Arc<Mutex<Vec<(String, ProviderRequest)>>>,
}

fn who(request: &ProviderRequest) -> String {
    let all = format!("{}{}", request.system, seen(request));
    all.split_once("You are `")
        .filter(|(_, rest)| rest.contains("one of a team of agents"))
        .and_then(|(_, rest)| rest.split_once('`'))
        .map_or_else(|| LEAD.to_owned(), |(name, _)| name.to_owned())
}

fn seen(request: &ProviderRequest) -> String {
    serde_json::to_string(&request.messages).unwrap()
}

#[async_trait]
impl ModelProvider for Cast {
    fn id(&self) -> &str {
        "echo"
    }
    fn info(&self) -> ProviderInfo {
        let mut info = Echo.info();
        info.models[0].tools = true;
        info
    }
    async fn stream(
        &self,
        request: ProviderRequest,
        _cancel: CancellationToken,
    ) -> CoreResult<ProviderStream> {
        if let Some(title) = title_fixture(&request) {
            return title;
        }
        let who = who(&request);
        let read = seen(&request);
        let round = {
            let mut requests = self.requests.lock().unwrap();
            requests.push((who.clone(), request));
            requests.len()
        };
        let line = {
            let mut scripts = self.scripts.lock().unwrap();
            scripts.get_mut(who.as_str()).and_then(|script| {
                script
                    .front()
                    .is_some_and(|line| read.contains(line.after))
                    .then(|| script.pop_front())
                    .flatten()
            })
        };
        let event = match line.map(|line| line.reply) {
            Some(Call(name, arguments)) => ProviderEvent::ToolCall {
                call_id: format!("call-{round}"),
                name: name.into(),
                arguments,
                provider_metadata: Value::Null,
            },
            Some(Say(text)) => ProviderEvent::TextDelta(text.into()),
            Some(Fail(why)) => return Err(CoreError::Invalid(why.into())),
            Some(Hang) => return Ok(Box::pin(stream::pending())),
            None => ProviderEvent::TextDelta("Waiting.".into()),
        };
        Ok(Box::pin(stream::iter([
            Ok(event),
            Ok(ProviderEvent::Finished {
                reason: "done".into(),
            }),
        ])))
    }
}

/// A project with a commit, a server with teams on it and a cast of models.
struct Fixture {
    base: String,
    cast: Cast,
    runtime: Arc<AgentRuntime>,
    handle: Option<haarness_server::ServerHandle>,
    root: PathBuf,
    mode: ApprovalMode,
    _folder: tempfile::TempDir,
}

fn git(folder: &Path, arguments: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(arguments)
        .output()
        .unwrap();
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

impl Fixture {
    async fn new(scripts: Vec<(&'static str, Vec<Line>)>) -> Self {
        Self::with_mode(ApprovalMode::Yolo, scripts).await
    }

    async fn with_mode(mode: ApprovalMode, scripts: Vec<(&'static str, Vec<Line>)>) -> Self {
        haarness_server::request_origin::hear_this_process_as_a_person();
        let folder = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(folder.path()).unwrap();
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        git_fixture_command(&project, ["init", "-b", "main"]);
        git_fixture_command(&project, ["config", "user.email", "team@example.invalid"]);
        git_fixture_command(&project, ["config", "user.name", "Team Test"]);
        std::fs::write(project.join("notes.txt"), "one\n").unwrap();
        git_fixture_command(&project, ["add", "."]);
        git_fixture_command(&project, ["commit", "-m", "base"]);
        let cast = Cast::default();
        for (name, lines) in scripts {
            cast.scripts.lock().unwrap().insert(name, lines.into());
        }
        let (runtime, handle) = Self::start(&root, mode, &cast).await;
        Self {
            base: format!("http://{}/v1", handle.address),
            cast,
            runtime,
            handle: Some(handle),
            root,
            mode,
            _folder: folder,
        }
    }

    async fn start(
        root: &Path,
        mode: ApprovalMode,
        cast: &Cast,
    ) -> (Arc<AgentRuntime>, haarness_server::ServerHandle) {
        let project = root.join("project");
        let store = Arc::new(SqliteStore::open(root.join("chats.sqlite")).unwrap());
        let manager = Arc::new(
            WorkspaceManager::new(
                root.join("data/workspaces.json"),
                root.join("managed"),
                root.join("runtime"),
            )
            .unwrap(),
        );
        let workspace = manager.register_local(&project).unwrap();
        let runtime = AgentRuntime::with_config(
            store.clone(),
            Arc::new(StaticProviderRegistry::new(vec![
                Arc::new(cast.clone()) as Arc<dyn ModelProvider>
            ])),
            Arc::new(NativeToolRegistry::new(project.clone()).with_tools(team_tools())),
            EventBus::new(4096),
            project.clone(),
            String::new(),
            RuntimeConfig {
                approval_mode: mode,
                ..RuntimeConfig::default()
            },
        )
        .with_teams(
            store,
            Some(Arc::new(ManagedTeamWorktrees::new(manager, workspace.id))),
        );
        let runtime = Arc::new(runtime);
        runtime.recover().await.unwrap();
        let handle = activity_server(runtime.clone(), None, &project).await;
        (runtime, handle)
    }

    /// The server goes and another one comes up on the same data.
    async fn restart(&mut self) {
        drop(self.handle.take());
        let (runtime, handle) = Self::start(&self.root, self.mode, &self.cast).await;
        self.base = format!("http://{}/v1", handle.address);
        self.runtime = runtime;
        self.handle = Some(handle);
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    async fn chat(&self, agent: &str) -> Thread {
        self.runtime
            .create_thread(CreateThreadRequest {
                agent: Some(agent.into()),
                provider: Some("echo".into()),
                model: Some("echo-1".into()),
                ..Default::default()
            })
            .await
            .unwrap()
    }

    fn request(
        &self,
        method: Method,
        path: &str,
        guest_of: Option<ThreadId>,
    ) -> reqwest::RequestBuilder {
        let request = reqwest::Client::new()
            .request(method, format!("{}{path}", self.base))
            .bearer_auth("activity-token");
        match guest_of {
            Some(chat) => request.header("x-pengby-remote-thread", chat.to_string()),
            None => request,
        }
    }

    async fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> T {
        let answer = self.request(Method::GET, path, None).send().await.unwrap();
        assert_eq!(answer.status(), StatusCode::OK, "{path}");
        answer.json().await.unwrap()
    }

    async fn post(
        &self,
        path: &str,
        body: Value,
        guest_of: Option<ThreadId>,
    ) -> (StatusCode, Value) {
        // A busy machine may not say in time which program sent a request.
        // Nothing has changed then, and clients send it again.
        for _ in 0..20 {
            let answer = self
                .request(Method::POST, path, guest_of)
                .json(&body)
                .send()
                .await
                .unwrap();
            let status = answer.status();
            let answer: Value = answer.json().await.unwrap_or(Value::Null);
            if answer["code"] != "unknown_sender" {
                return (status, answer);
            }
        }
        panic!("the server never told who sent {path}");
    }

    /// `/swarm <goal>` as every client sends it.
    async fn swarm(&self, chat: &Thread, goal: &str) -> Value {
        let (status, body) = self
            .post(
                &format!("/threads/{}/commands", chat.id),
                json!({"requestId": RequestId::new(), "name": "swarm", "arguments": goal}),
                None,
            )
            .await;
        assert!(status.is_success(), "{status} {body}");
        body
    }

    async fn team_of(&self, chat: &Thread) -> TeamSnapshot {
        let teams: Vec<Team> = self.get(&format!("/teams?threadId={}", chat.id)).await;
        assert_eq!(teams.len(), 1, "{chat:?} is in no team");
        self.get(&format!("/teams/{}", teams[0].id)).await
    }

    /// The chat's team once `holds` says so of it.
    async fn until(
        &self,
        chat: &Thread,
        what: &str,
        holds: impl Fn(&TeamSnapshot) -> bool,
    ) -> TeamSnapshot {
        let mut last = None;
        for _ in 0..1_500 {
            let teams = self.runtime.teams(Some(chat.id), 1).await.unwrap();
            if let Some(team) = teams.first() {
                let team = self.runtime.team(team.id).await.unwrap();
                if holds(&team) {
                    return team;
                }
                last = Some(team);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let items = self.runtime.items(chat.id, None).await.unwrap();
        let said: Vec<_> = items
            .iter()
            .map(|item| json!(item.data).to_string())
            .collect();
        panic!("never {what}: {last:#?}\n{}", said.join("\n"));
    }

    async fn activity(&self, chat: &Thread) -> Value {
        self.get(&format!("/threads/{}/activity", chat.id)).await
    }

    /// The tools the last request of `who` offered.
    fn offered(&self, who: &str) -> Vec<String> {
        let requests = self.cast.requests.lock().unwrap();
        let (_, request) = requests
            .iter()
            .rev()
            .find(|(name, _)| name == who)
            .unwrap_or_else(|| panic!("{who} asked nothing"));
        request.tools.iter().map(|tool| tool.name.clone()).collect()
    }

    async fn outputs(&self, chat: ThreadId) -> Vec<(bool, String)> {
        self.runtime
            .items(chat, None)
            .await
            .unwrap()
            .into_iter()
            .filter_map(|item| match item.data {
                ItemData::ToolResult {
                    output, is_error, ..
                } => Some((is_error, output)),
                _ => None,
            })
            .collect()
    }

    /// Whether `text` reaches the coordinator's model.
    async fn lead_reads(&self, text: &str) -> bool {
        let reads = || {
            let requests = self.cast.requests.lock().unwrap();
            requests
                .iter()
                .any(|(who, request)| who == LEAD && seen(request).contains(text))
        };
        for _ in 0..1_500 {
            if reads() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }

    fn events(&self, kind: &str) -> Vec<Value> {
        self.runtime
            .events()
            .subscribe(None)
            .replay
            .iter()
            .filter(|event| event.event_type == kind)
            .map(|event| {
                assert!(event.root_thread_id.is_some(), "guests are told by it");
                event.payload.clone()
            })
            .collect()
    }
}

fn member<'a>(team: &'a TeamSnapshot, name: &str) -> &'a TeamMember {
    team.members
        .iter()
        .find(|member| member.name == name)
        .unwrap_or_else(|| panic!("no {name} in {team:#?}"))
}

fn said<'a>(team: &'a TeamSnapshot, author: &str) -> Vec<&'a str> {
    team.messages
        .iter()
        .filter(|message| message.author == author)
        .map(|message| message.body.as_str())
        .collect()
}

fn is(team: &TeamSnapshot, name: &str, status: TeamMemberStatus) -> bool {
    team.members
        .iter()
        .any(|member| member.name == name && member.status == status)
}

fn create(tasks: Value) -> Line {
    now(Call(
        "team_create",
        json!({"title": "Greeting", "goal": "Greet, and prove it.", "tasks": tasks}),
    ))
}

fn spawn(name: &str, workspace: &str) -> Line {
    now(Call(
        "team_spawn",
        json!({"name": name, "role": format!("The {name} part"), "brief": format!("BRIEF-{name}"), "workspace": workspace}),
    ))
}

#[tokio::test]
async fn a_team_builds_in_a_worktree_reports_merges_and_closes() {
    let fixture = Fixture::new(vec![
        (
            LEAD,
            vec![
                create(json!([
                    {"title": "Write the greeting", "owner": "backend"},
                    {"title": "Check it", "depends_on": ["t1"]},
                ])),
                spawn("backend", "worktree"),
                once("WRITTEN", Call("bash", json!({"command": "git merge --no-edit $(git for-each-ref --format='%(refname:short)' refs/heads/swarm)"}))),
                spawn("review", "inherit"),
                once("NEEDS-NAME", Call("team_post", json!({"body": "@backend please ADD-NAME."}))),
                once("NAMED", Call("team_task", json!({"id": "t2", "status": "done"}))),
                now(Call("bash", json!({"command": "git merge --no-edit $(git for-each-ref --format='%(refname:short)' refs/heads/swarm)"}))),
                now(Call("team_stop", json!({"outcome": "completed", "clean_worktrees": true}))),
                now(Say("The greeting is in.")),
            ],
        ),
        (
            "backend",
            vec![
                now(Call("team_task", json!({"id": "t1", "owner": "me", "status": "in_progress"}))),
                now(Call("write", json!({"path": "greeting.txt", "content": "hello\n"}))),
                now(Call("bash", json!({"command": "git add -A && git commit -q -m greeting && git branch --show-current"}))),
                now(Call("team_post", json!({"body": "@coordinator WRITTEN and committed."}))),
                now(Say("My part is written.")),
                once("ADD-NAME", Call("bash", json!({"command": "echo Ada >> greeting.txt && git commit -q -am name"}))),
                now(Call("team_task", json!({"id": "t1", "status": "done"}))),
                now(Call("team_post", json!({"body": "@coordinator NAMED."}))),
                now(Say("Named.")),
            ],
        ),
        ("review", vec![now(Say("It greets nobody: NEEDS-NAME."))]),
    ])
    .await;
    let chat = fixture.chat("build").await;
    fixture.swarm(&chat, "Greet somebody").await;

    // While the team works its files are its own.
    let team = fixture
        .until(&chat, "had a backend", |team| team.members.len() > 1)
        .await;
    let backend = member(&team, "backend").clone();
    let worktree = PathBuf::from(backend.worktree_path.clone().unwrap());
    assert_eq!(backend.workspace_mode, TeamWorkspaceMode::Worktree);
    assert!(worktree.starts_with(fixture.root.join("managed")));
    let branch = backend.branch.clone().unwrap();
    assert!(branch.starts_with("swarm/greeting-") && branch.ends_with("/backend"));
    let works_in = fixture.runtime.get_thread(backend.thread_id).await.unwrap();
    assert_eq!(works_in.directory, backend.worktree_path);
    assert_eq!(works_in.parent_id, Some(chat.id));

    let team = fixture
        .until(&chat, "completed", |team| {
            team.team.status == TeamStatus::Completed
                && !team.members.iter().any(|member| member.status.busy())
        })
        .await;
    assert_eq!(
        std::fs::read_to_string(fixture.project().join("greeting.txt")).unwrap(),
        "hello\nAda\n"
    );
    // The commit was made on the member's own branch, not on main.
    let outputs = fixture.outputs(backend.thread_id).await;
    assert!(
        outputs.iter().any(|(_, text)| text.contains(&branch)),
        "{outputs:#?}"
    );
    assert!(outputs.iter().all(|(error, _)| !error), "{outputs:#?}");
    assert!(
        !worktree.exists(),
        "it was merged and clean: {:#?}",
        fixture.outputs(chat.id).await
    );
    assert_eq!(
        git(&fixture.project(), &["branch", "--list", "swarm/*"]),
        ""
    );
    assert_eq!(member(&team, "backend").worktree_path, None);
    assert!(
        team.tasks
            .iter()
            .all(|task| task.status == TeamTaskStatus::Done)
    );
    assert_eq!(team.tasks[0].owner.as_deref(), Some("backend"));

    // The brief is on the board, and so is what a member that did not post
    // said last.
    assert_eq!(said(&team, LEAD)[0], "@backend BRIEF-backend");
    assert_eq!(
        said(&team, "review"),
        ["@coordinator It greets nobody: NEEDS-NAME."]
    );
    // The brief is the first message of the member's chat, in full view.
    let items = fixture
        .runtime
        .items(backend.thread_id, None)
        .await
        .unwrap();
    assert!(items.iter().any(|item| matches!(
        &item.data,
        ItemData::UserMessage { text, synthetic: false, .. } if text.contains("BRIEF-backend") && text.contains("t1")
    )));

    // Every client hears of each change.
    for kind in [
        TEAM_UPDATED_EVENT,
        TEAM_MEMBER_UPDATED_EVENT,
        TEAM_MESSAGE_POSTED_EVENT,
        TEAM_TASK_UPDATED_EVENT,
    ] {
        assert!(!fixture.events(kind).is_empty(), "{kind}");
    }
    let statuses: Vec<_> = fixture
        .events(TEAM_MEMBER_UPDATED_EVENT)
        .iter()
        .filter(|event| event["member"]["name"] == "backend")
        .map(|event| event["member"]["status"].as_str().unwrap().to_owned())
        .collect();
    assert!(
        statuses.starts_with(&[
            "idle".into(),
            "working".into(),
            "idle".into(),
            "working".into()
        ]),
        "{statuses:?}"
    );

    // Nothing is owed once it is over.
    assert_eq!(fixture.activity(&chat).await["background"], 0);
}

#[tokio::test]
async fn a_message_wakes_whom_it_names_and_the_coordinator_when_it_names_nobody() {
    let fixture = Fixture::new(vec![
        (
            LEAD,
            vec![
                create(json!([])),
                spawn("ui", "inherit"),
                once("STATUS-PLEASE", Say("Going well.")),
            ],
        ),
        (
            "ui",
            vec![
                now(Say("Ready.")),
                once(
                    "MAKE-IT-BLUE",
                    Call(
                        "team_post",
                        json!({"body": "It is blue, `@coordinator` need not act."}),
                    ),
                ),
            ],
        ),
    ])
    .await;
    let chat = fixture.chat("build").await;
    fixture.swarm(&chat, "Paint the screen").await;
    let team = fixture
        .until(&chat, "heard from ui", |team| {
            said(team, "ui") == ["@coordinator Ready."] && is(team, "ui", TeamMemberStatus::Idle)
        })
        .await;
    let path = format!("/teams/{}/messages", team.team.id);

    let (status, message) = fixture
        .post(
            &path,
            json!({"body": "@ui MAKE-IT-BLUE, not support@ui.example"}),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(message["author"], "user");
    assert_eq!(message["mentions"], json!(["ui"]));
    let team = fixture
        .until(&chat, "went blue", |team| said(team, "ui").len() > 1)
        .await;
    // A name in code calls nobody.
    let blue = team
        .messages
        .iter()
        .find(|message| message.body.starts_with("It is blue"))
        .unwrap();
    assert!(blue.mentions.is_empty());

    let (status, message) = fixture
        .post(&path, json!({"body": "STATUS-PLEASE"}), None)
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(message["mentions"], json!([LEAD]));
    let lead_says = |text: &'static str| {
        let (runtime, chat) = (fixture.runtime.clone(), chat.id);
        async move {
            for _ in 0..1_000 {
                let items = runtime.items(chat, None).await.unwrap();
                if items.iter().any(|item| matches!(&item.data, ItemData::AssistantMessage { text: said, .. } if said == text)) {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            false
        }
    };
    assert!(lead_says("Going well.").await);
    // The wake is Pengby's message, not one the person typed in that chat.
    let items = fixture.runtime.items(chat.id, None).await.unwrap();
    assert!(items.iter().any(|item| matches!(
        &item.data,
        ItemData::UserMessage { text, synthetic: true, .. } if text.contains("STATUS-PLEASE") && text.starts_with("<team-board>")
    )));

    for body in [json!({"body": "  "}), json!({"body": "x".repeat(20_001)})] {
        assert_eq!(
            fixture.post(&path, body, None).await.0,
            StatusCode::BAD_REQUEST
        );
    }
}

#[tokio::test]
async fn stopping_a_team_ends_its_turns_and_keeps_unfinished_work() {
    let fixture = Fixture::new(vec![
        (
            LEAD,
            vec![
                create(json!([])),
                spawn("backend", "worktree"),
                spawn("docs", "worktree"),
                spawn("review", "inherit"),
                now(Hang),
            ],
        ),
        (
            "backend",
            vec![
                now(Call(
                    "write",
                    json!({"path": "half.txt", "content": "half"}),
                )),
                now(Hang),
            ],
        ),
        ("docs", vec![now(Hang)]),
        ("review", vec![now(Hang)]),
    ])
    .await;
    let chat = fixture.chat("build").await;
    fixture.swarm(&chat, "Never end").await;
    let team = fixture
        .until(&chat, "all at work", |team| {
            team.members.len() == 4
                && team
                    .members
                    .iter()
                    .all(|member| member.status == TeamMemberStatus::Working)
                && member(team, "backend")
                    .worktree_path
                    .as_ref()
                    .is_some_and(|path| Path::new(path).join("half.txt").exists())
        })
        .await;
    assert_eq!(fixture.activity(&chat).await["background"], 3);
    let path = format!("/teams/{}/stop", team.team.id);

    let (status, body) = fixture
        .post(&path, json!({"member": "@review"}), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let one: TeamStopResponse = serde_json::from_value(body).unwrap();
    assert!(is(&one.team, "review", TeamMemberStatus::Stopped));
    assert!(is(&one.team, "backend", TeamMemberStatus::Working));
    assert_eq!(one.team.team.status, TeamStatus::Active);
    assert_eq!(fixture.activity(&chat).await["background"], 2);
    assert_eq!(
        fixture
            .post(&path, json!({"member": "nobody"}), None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        fixture.post(&path, json!({"member": LEAD}), None).await.0,
        StatusCode::BAD_REQUEST
    );

    let (status, body) = fixture
        .post(&path, json!({"cleanWorktrees": true}), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let all: TeamStopResponse = serde_json::from_value(body).unwrap();
    assert_eq!(all.team.team.status, TeamStatus::Stopped);
    assert!(!all.team.members.iter().any(|member| member.status.busy()));
    for chat in all.team.members.iter().map(|member| member.thread_id) {
        assert!(fixture.runtime.active_turn(chat).await.unwrap().is_none());
    }
    let outcome = |name: &str| {
        all.worktrees
            .iter()
            .find(|worktree| worktree.member == name)
            .unwrap()
    };
    // The one with work in it stays, and says why; the untouched one goes.
    assert!(!outcome("backend").removed);
    assert_eq!(
        outcome("backend").reason.as_deref(),
        Some("it has uncommitted changes")
    );
    assert!(
        Path::new(&outcome("backend").path)
            .join("half.txt")
            .exists()
    );
    assert!(outcome("docs").removed, "{:?}", outcome("docs"));
    assert!(!Path::new(&outcome("docs").path).exists());
    assert_eq!(fixture.activity(&chat).await["background"], 0);

    // It is over for good: nobody is woken any more.
    let (status, _) = fixture
        .post(
            &format!("/teams/{}/messages", team.team.id),
            json!({"body": "@docs go on"}),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    // The chat may lead another one.
    assert!(
        !fixture
            .runtime
            .team(team.team.id)
            .await
            .unwrap()
            .team
            .status
            .open()
    );
}

#[tokio::test]
async fn a_team_is_there_after_a_restart_and_waits_for_the_person() {
    let mut fixture = Fixture::new(vec![
        (
            LEAD,
            vec![
                create(json!([{"title": "Go on"}])),
                spawn("backend", "worktree"),
            ],
        ),
        ("backend", vec![now(Hang), once("GO-ON", Say("I am back."))]),
    ])
    .await;
    let chat = fixture.chat("build").await;
    fixture.swarm(&chat, "Outlive the server").await;
    let before = fixture
        .until(&chat, "at work", |team| {
            is(team, "backend", TeamMemberStatus::Working) && is(team, LEAD, TeamMemberStatus::Idle)
        })
        .await;
    fixture.restart().await;

    let team = fixture.team_of(&chat).await;
    assert_eq!(team.team.id, before.team.id);
    assert_eq!(team.team.status, TeamStatus::Paused);
    assert_eq!(team.tasks, before.tasks);
    assert!(is(&team, "backend", TeamMemberStatus::Idle));
    assert!(said(&team, "backend")[0].contains("cut off"));
    assert_eq!(fixture.activity(&chat).await["background"], 0);

    // The person's word sets it going again, in the same worktree.
    let (status, _) = fixture
        .post(
            &format!("/teams/{}/messages", team.team.id),
            json!({"body": "@backend GO-ON"}),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let team = fixture
        .until(&chat, "back", |team| said(team, "backend").len() == 2)
        .await;
    assert_eq!(team.team.status, TeamStatus::Active);
    assert_eq!(said(&team, "backend")[1], "@coordinator I am back.");
}

#[tokio::test]
async fn a_guest_sees_its_chats_team_and_has_no_say_in_it() {
    let fixture = Fixture::new(vec![(
        LEAD,
        vec![
            create(json!([])),
            now(Say("One.")),
            create(json!([])),
            now(Say("Two.")),
        ],
    )])
    .await;
    let (shown, hidden) = (fixture.chat("build").await, fixture.chat("build").await);
    for chat in [&shown, &hidden] {
        fixture.swarm(chat, "Lead").await;
        fixture
            .until(chat, "at rest", |team| {
                is(team, LEAD, TeamMemberStatus::Idle)
            })
            .await;
    }
    let (own, other) = (
        fixture.team_of(&shown).await,
        fixture.team_of(&hidden).await,
    );
    let guest = Some(shown.id);
    let get = |path: String| {
        let request = fixture.request(Method::GET, &path, guest);
        async move {
            let answer = request.send().await.unwrap();
            (answer.status(), answer.json::<Value>().await.unwrap())
        }
    };
    let (status, teams) = get("/teams".into()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(teams.as_array().unwrap().len(), 1);
    assert_eq!(teams[0]["id"], json!(own.team.id));
    assert_eq!(
        get(format!("/teams/{}", own.team.id)).await.0,
        StatusCode::OK
    );
    assert_eq!(
        get(format!("/teams/{}", other.team.id)).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        get(format!("/teams?threadId={}", hidden.id)).await.0,
        StatusCode::FORBIDDEN
    );
    let (_, info) = get("/info".into()).await;
    assert!(
        !info["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!(TEAMS_CAPABILITY))
    );

    for path in ["messages", "stop"] {
        let (status, body) = fixture
            .post(
                &format!("/teams/{}/{path}", own.team.id),
                json!({"body": "@coordinator go"}),
                guest,
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(body["error"]["code"], "remote_scope");
    }
    let after = fixture.team_of(&shown).await;
    assert_eq!(after.team, own.team);
    assert!(after.messages.is_empty());
    let info: Value = fixture.get("/info").await;
    assert!(
        info["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!(TEAMS_CAPABILITY))
    );
}

#[tokio::test]
async fn only_the_coordinator_starts_members() {
    let more = |name| {
        Call(
            "team_spawn",
            json!({"name": name, "role": "More", "brief": "More."}),
        )
    };
    let fixture = Fixture::new(vec![
        (
            LEAD,
            vec![
                create(json!([])),
                spawn("backend", "inherit"),
                now(more("backend")),
                now(more("Not a name")),
            ],
        ),
        (
            "backend",
            vec![
                now(more("helper")),
                now(Call(
                    "team_create",
                    json!({"title": "Mine", "goal": "Grow"}),
                )),
                now(Call("team_stop", json!({}))),
                now(Call(
                    "task",
                    json!({"description": "x", "prompt": "x", "subagent_type": "build"}),
                )),
                now(Call("team_status", json!({}))),
                now(Say("TRIED-ALL")),
            ],
        ),
    ])
    .await;
    let chat = fixture.chat("build").await;
    fixture.swarm(&chat, "Stay small").await;
    let team = fixture
        .until(&chat, "tried", |team| {
            said(team, "backend") == ["@coordinator TRIED-ALL"]
        })
        .await;
    assert_eq!(team.members.len(), 2);
    assert_eq!(team.team.status, TeamStatus::Active);
    let backend = member(&team, "backend").thread_id;
    let outputs = fixture.outputs(backend).await;
    assert_eq!(outputs.len(), 5);
    assert!(outputs[..4].iter().all(|(error, _)| *error), "{outputs:#?}");
    assert!(
        outputs[4].1.contains("@backend (you) [working]"),
        "{}",
        outputs[4].1
    );
    let teams: Vec<Team> = fixture.get("/teams").await;
    assert_eq!(teams.len(), 1);
    let children = fixture.runtime.list_threads(false).await.unwrap();
    assert_eq!(
        children
            .iter()
            .filter(|thread| thread.parent_id.is_some())
            .count(),
        1
    );

    let offered = fixture.offered("backend");
    for tool in ["team_post", "team_task", "team_status", "bash"] {
        assert!(
            offered.iter().any(|name| name == tool),
            "{tool}: {offered:?}"
        );
    }
    for tool in ["team_create", "team_spawn", "team_stop", "task", "workflow"] {
        assert!(!offered.iter().any(|name| name == tool), "{tool}");
    }
    // A name twice and a name that is none are refused, and leave no chat.
    let refused: Vec<_> = fixture
        .outputs(chat.id)
        .await
        .into_iter()
        .filter(|(error, _)| *error)
        .collect();
    assert_eq!(refused.len(), 2, "{refused:#?}");
}

#[tokio::test]
async fn a_chat_without_a_team_has_no_team_tools_until_one_is_asked_for() {
    let fixture = Fixture::new(vec![]).await;
    let chat = fixture.chat("build").await;
    let ask = |text: &'static str| {
        let (runtime, chat) = (fixture.runtime.clone(), chat.id);
        async move {
            let turn = runtime.start_turn(chat, turn_request(text)).await.unwrap();
            for _ in 0..1_000 {
                if runtime.turn(turn.id).await.unwrap().status == TurnStatus::Completed
                    && runtime.active_turn(chat).await.unwrap().is_none()
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("the turn never ended");
        }
    };
    ask("Fix the typo in notes.txt").await;
    assert!(
        !fixture
            .offered(LEAD)
            .iter()
            .any(|name| name.starts_with("team_"))
    );
    ask("Put a team of agents on this").await;
    assert!(
        fixture
            .offered(LEAD)
            .iter()
            .any(|name| name == "team_create")
    );

    // `/swarm` alone starts nothing.
    let body = fixture.swarm(&chat, " ").await;
    assert!(
        body["text"].as_str().unwrap().contains("/swarm <goal>"),
        "{body}"
    );
    let commands: Value = fixture.get("/commands").await;
    let swarm = commands
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == "swarm")
        .unwrap();
    assert_eq!(swarm["source"], "builtin");
    assert!(fixture.get::<Vec<Team>>("/teams").await.is_empty());
}

#[tokio::test]
async fn a_member_never_does_what_its_coordinator_may_not() {
    let write = || Call("write", json!({"path": "made.txt", "content": "x"}));
    let build = |name: &str, workspace: &str| {
        now(Call(
            "team_spawn",
            json!({"name": name, "role": "Builder", "brief": "Build.", "agent": "build", "workspace": workspace}),
        ))
    };
    let fixture = Fixture::new(vec![
        (
            LEAD,
            vec![
                create(json!([])),
                build("alone", "worktree"),
                build("builder", "inherit"),
            ],
        ),
        ("builder", vec![now(write()), now(Say("TRIED"))]),
    ])
    .await;
    let chat = fixture.chat("plan").await;
    fixture.swarm(&chat, "Only look").await;
    let team = fixture
        .until(&chat, "tried", |team| {
            said(team, "builder") == ["@coordinator TRIED"]
        })
        .await;
    assert_eq!(team.members.len(), 2, "a planner gets nobody a branch");
    assert_eq!(member(&team, "builder").agent, "build");
    let outputs = fixture.outputs(member(&team, "builder").thread_id).await;
    assert!(outputs[0].0, "{outputs:#?}");
    assert!(!fixture.project().join("made.txt").exists());
}

#[tokio::test]
async fn a_member_that_waits_for_an_approval_says_so_and_goes_on_with_it() {
    let fixture = Fixture::with_mode(
        ApprovalMode::Review,
        vec![
            (LEAD, vec![create(json!([])), spawn("backend", "inherit")]),
            (
                "backend",
                vec![
                    now(Call("read", json!({"path": ".env"}))),
                    now(Say("Done.")),
                ],
            ),
        ],
    )
    .await;
    std::fs::write(fixture.project().join(".env"), "KEY=SHOWN-ONCE-ALLOWED\n").unwrap();
    let chat = fixture.chat("build").await;
    fixture.swarm(&chat, "Ask first").await;
    // Making the team asks nothing; each member is asked about.
    let asked = |tool: &'static str| {
        let runtime = fixture.runtime.clone();
        async move {
            for _ in 0..1_000 {
                if let Some(asked) = runtime.pending_permissions().into_iter().next() {
                    assert_eq!(asked.permission, tool, "{asked:#?}");
                    return asked;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("nobody asked about {tool}");
        }
    };
    let spawn = asked("team_spawn").await;
    assert_eq!(fixture.team_of(&chat).await.members.len(), 1);
    let allow = json!({"decision": "once"});
    let (status, body) = fixture
        .post(
            &format!("/permissions/{}", spawn.permission_id),
            allow.clone(),
            None,
        )
        .await;
    assert!(status.is_success(), "{body}");
    let read = asked("read").await;
    let team = fixture
        .until(&chat, "waiting", |team| {
            is(team, "backend", TeamMemberStatus::Waiting)
        })
        .await;
    assert_eq!(read.thread_id, member(&team, "backend").thread_id);
    assert_eq!(fixture.activity(&chat).await["background"], 1);
    fixture
        .post(&format!("/permissions/{}", read.permission_id), allow, None)
        .await;
    let team = fixture
        .until(&chat, "done", |team| {
            is(team, "backend", TeamMemberStatus::Idle)
        })
        .await;
    let outputs = fixture.outputs(member(&team, "backend").thread_id).await;
    assert!(outputs[0].1.contains("SHOWN-ONCE-ALLOWED"), "{outputs:#?}");
}

#[tokio::test]
async fn a_failed_turn_is_reported_and_a_stopped_coordinator_pauses_its_team() {
    let fixture = Fixture::new(vec![
        (
            LEAD,
            vec![
                create(json!([])),
                spawn("backend", "inherit"),
                once("My turn failed", Hang),
            ],
        ),
        ("backend", vec![now(Fail("the model is on fire"))]),
    ])
    .await;
    let chat = fixture.chat("build").await;
    fixture.swarm(&chat, "Fail").await;
    let team = fixture
        .until(&chat, "failed", |team| {
            is(team, "backend", TeamMemberStatus::Failed) && !said(team, "backend").is_empty()
        })
        .await;
    assert!(said(&team, "backend")[0].contains("on fire"), "{team:#?}");
    // The coordinator is at it; the person stops it.
    assert!(fixture.lead_reads("My turn failed").await);
    let turn = fixture.runtime.active_turn(chat.id).await.unwrap().unwrap();
    fixture.runtime.interrupt(turn.id).await.unwrap();
    let team = fixture
        .until(&chat, "paused", |team| {
            team.team.status == TeamStatus::Paused
        })
        .await;
    assert!(is(&team, LEAD, TeamMemberStatus::Idle));
    // Writing in its chat goes on with the team.
    fixture
        .runtime
        .start_turn(chat.id, turn_request("Go on"))
        .await
        .unwrap();
    fixture
        .until(&chat, "active", |team| {
            team.team.status == TeamStatus::Active
        })
        .await;
}

#[tokio::test]
async fn a_member_that_works_on_after_a_word_on_the_way_still_reports_its_end() {
    let post = |body: &str| now(Call("team_post", json!({"body": body})));
    let look = || now(Call("glob", json!({"pattern": "*"})));
    let fixture = Fixture::new(vec![
        (
            LEAD,
            vec![
                create(json!([])),
                spawn("backend", "inherit"),
                spawn("docs", "inherit"),
                now(Say("Two are on it.")),
            ],
        ),
        (
            "backend",
            vec![
                post("@coordinator Half of it is in."),
                look(),
                now(Say("Storage works, with tests.")),
            ],
        ),
        (
            "docs",
            vec![
                look(),
                post("@coordinator The page is written."),
                now(Say("Nothing else to say.")),
            ],
        ),
    ])
    .await;
    let chat = fixture.chat("build").await;
    fixture.swarm(&chat, "Report").await;
    let team = fixture
        .until(&chat, "reported", |team| {
            said(team, "backend").len() == 2
                && is(team, "backend", TeamMemberStatus::Idle)
                && is(team, "docs", TeamMemberStatus::Idle)
                && is(team, LEAD, TeamMemberStatus::Idle)
        })
        .await;
    assert_eq!(
        said(&team, "backend"),
        [
            "@coordinator Half of it is in.",
            "@coordinator Storage works, with tests."
        ]
    );
    // One whose word was its last is not repeated.
    assert_eq!(said(&team, "docs"), ["@coordinator The page is written."]);
    // The coordinator has read how it ended.
    assert!(fixture.lead_reads("Storage works").await);
}
