//! What an agent presents: a plan waits for the person whatever the chat's
//! approval mode is, and their decision says who builds it and from which
//! context; a report is in the chat at once and waits for nobody.
use super::*;
use haarness_protocol::{
    ApprovalMode, FRESH_CONTEXT_PREFIX, InputDelivery, Item, ItemData, PLAN_REVIEW_CAPABILITY,
    PendingPlanReview, PlanReviewAction, Presentation, QueueInputRequest, ThreadId,
};
use serde_json::json;
use std::collections::VecDeque;

/// The tools one reply calls, each with its arguments.
type Calls = Vec<(&'static str, Value)>;

/// A model that says what its script says, a reply for each request, and
/// "All done." after its end. It keeps the requests it got.
#[derive(Clone, Default)]
struct Scripted {
    replies: Arc<std::sync::Mutex<VecDeque<Calls>>>,
    requests: Arc<std::sync::Mutex<Vec<ProviderRequest>>>,
}

#[async_trait]
impl ModelProvider for Scripted {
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
        let round = {
            let mut requests = self.requests.lock().unwrap();
            requests.push(request);
            requests.len()
        };
        let calls = self.replies.lock().unwrap().pop_front();
        let mut events: Vec<_> = match calls {
            Some(calls) => calls
                .into_iter()
                .enumerate()
                .map(|(index, (name, arguments))| ProviderEvent::ToolCall {
                    call_id: format!("call-{round}-{index}"),
                    name: name.into(),
                    arguments,
                    provider_metadata: Value::Null,
                })
                .collect(),
            None => vec![ProviderEvent::TextDelta("All done.".into())],
        };
        events.push(ProviderEvent::Finished {
            reason: "done".into(),
        });
        Ok(Box::pin(stream::iter(
            events.into_iter().map(Ok).collect::<Vec<_>>(),
        )))
    }
}

/// Every text of `request` the model reads besides its instructions.
fn seen(request: &ProviderRequest) -> String {
    serde_json::to_string(&request.messages).unwrap()
}

fn plan(title: &str) -> Value {
    json!({
        "kind": "plan", "title": title, "summary": "Failed uploads are tried twice more.",
        "body": "## Approach\n\nWrap the sender in a RETRY-LOOP.\n\n## Risks\n\nNone.",
    })
}

struct Fixture {
    base: String,
    model: Scripted,
    runtime: Arc<AgentRuntime>,
    handle: haarness_server::ServerHandle,
    folder: tempfile::TempDir,
}

impl Fixture {
    async fn new(replies: Vec<Vec<(&'static str, Value)>>) -> Self {
        Self::with_mode(ApprovalMode::Yolo, replies).await
    }

    async fn with_mode(mode: ApprovalMode, replies: Vec<Vec<(&'static str, Value)>>) -> Self {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("notes.txt"), "EXPLORED-TEXT\n").unwrap();
        let model = Scripted {
            replies: Arc::new(std::sync::Mutex::new(replies.into())),
            ..Default::default()
        };
        let runtime = Arc::new(Self::runtime(folder.path(), mode, &model));
        let handle = activity_server(runtime.clone(), None, folder.path()).await;
        haarness_server::request_origin::hear_this_process_as_a_person();
        Self {
            base: format!("http://{}/v1", handle.address),
            model,
            runtime,
            handle,
            folder,
        }
    }

    fn runtime(folder: &std::path::Path, mode: ApprovalMode, model: &Scripted) -> AgentRuntime {
        AgentRuntime::with_config(
            Arc::new(SqliteStore::open(folder.join("chats.sqlite")).unwrap()),
            Arc::new(StaticProviderRegistry::new(vec![
                Arc::new(model.clone()) as Arc<dyn ModelProvider>
            ])),
            Arc::new(NativeToolRegistry::new(folder.to_path_buf())),
            EventBus::new(2048),
            folder.to_path_buf(),
            String::new(),
            RuntimeConfig {
                approval_mode: mode,
                ..RuntimeConfig::default()
            },
        )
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

    async fn say(&self, chat: &Thread, text: &str) -> Turn {
        self.runtime
            .start_turn(chat.id, turn_request(text))
            .await
            .unwrap()
    }

    fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        guest_of: Option<ThreadId>,
    ) -> reqwest::RequestBuilder {
        let request = reqwest::Client::new()
            .request(method, format!("{}{path}", self.base))
            .bearer_auth("activity-token");
        match guest_of {
            Some(chat) => request.header("x-haarness-remote-thread", chat.to_string()),
            None => request,
        }
    }

    /// The plans that wait, as a client that just connected reads them.
    async fn listed(&self, guest_of: Option<ThreadId>) -> Vec<PendingPlanReview> {
        self.request(reqwest::Method::GET, "/plan-reviews", guest_of)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    /// The plan `chat` waits with, once it does; another one than `after`.
    async fn waiting(&self, chat: &Thread, after: Option<&str>) -> PendingPlanReview {
        for _ in 0..1_000 {
            if let Some(plan) = self
                .listed(None)
                .await
                .into_iter()
                .find(|plan| plan.thread_id == chat.id && Some(&*plan.id) != after)
            {
                return plan;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!(
            "no plan waited: {:#?}",
            self.runtime.items(chat.id, None).await.unwrap()
        );
    }

    async fn decide(&self, id: &str, reply: Value) -> (reqwest::StatusCode, String) {
        self.decide_as(id, reply, None).await
    }

    async fn decide_as(
        &self,
        id: &str,
        reply: Value,
        guest_of: Option<ThreadId>,
    ) -> (reqwest::StatusCode, String) {
        let answer = self
            .request(
                reqwest::Method::POST,
                &format!("/plan-reviews/{id}"),
                guest_of,
            )
            .json(&reply)
            .send()
            .await
            .unwrap();
        (answer.status(), answer.text().await.unwrap())
    }

    async fn settle(&self, id: &str, reply: Value) {
        let (status, said) = self.decide(id, reply).await;
        assert_eq!(status, reqwest::StatusCode::NO_CONTENT, "{said}");
    }

    async fn items(&self, chat: &Thread) -> Vec<Item> {
        self.runtime.items(chat.id, None).await.unwrap()
    }

    /// The chat's items once all of its turns are over, `turns` of them.
    async fn after_turns(&self, chat: &Thread, turns: usize) -> Vec<Item> {
        for _ in 0..1_000 {
            let ids: std::collections::BTreeSet<_> = self
                .items(chat)
                .await
                .iter()
                .filter_map(|item| item.turn_id.map(|turn| turn.0))
                .collect();
            let mut done = Vec::new();
            for id in ids {
                done.push(
                    self.runtime
                        .turn(haarness_protocol::TurnId(id))
                        .await
                        .unwrap(),
                );
            }
            if done.len() >= turns
                && done
                    .iter()
                    .all(|turn| !matches!(turn.status, TurnStatus::Queued | TurnStatus::Running))
                && self.runtime.active_turn(chat.id).await.unwrap().is_none()
            {
                assert_eq!(done.len(), turns);
                assert!(
                    done.iter().all(|turn| turn.status == TurnStatus::Completed),
                    "{done:#?}"
                );
                return self.items(chat).await;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the turns never ended: {:#?}", self.items(chat).await);
    }

    async fn agent_of(&self, chat: &Thread) -> String {
        self.runtime.get_thread(chat.id).await.unwrap().agent
    }

    fn requests(&self) -> Vec<ProviderRequest> {
        self.model.requests.lock().unwrap().clone()
    }

    /// `plan_review.*` events so far: the kind and the action it ended with.
    fn events(&self) -> Vec<String> {
        self.runtime
            .events()
            .subscribe(None)
            .replay
            .iter()
            .filter_map(|event| {
                let kind = event.event_type.strip_prefix("plan_review.")?;
                Some(match event.payload["action"].as_str() {
                    Some(action) => format!("{kind}:{action}"),
                    None => kind.to_owned(),
                })
            })
            .collect()
    }
}

/// What the `present` calls of a chat keep to show, in order.
fn shown(items: &[Item]) -> Vec<Presentation> {
    items
        .iter()
        .filter_map(|item| match &item.data {
            ItemData::ToolResult { metadata, .. } => {
                serde_json::from_value(metadata.get("present")?.clone()).ok()
            }
            _ => None,
        })
        .collect()
}

fn decided(items: &[Item]) -> Vec<(Option<PlanReviewAction>, bool)> {
    shown(items)
        .into_iter()
        .filter_map(|shown| match shown {
            Presentation::Plan(plan) => Some((plan.action, plan.switched)),
            Presentation::Report(_) => None,
        })
        .collect()
}

fn outputs(items: &[Item]) -> Vec<(bool, String)> {
    items
        .iter()
        .filter_map(|item| match &item.data {
            ItemData::ToolResult {
                output, is_error, ..
            } => Some((*is_error, output.clone())),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn an_approved_plan_is_built_by_the_build_agent_in_the_same_chat() {
    // Yolo asks about nothing else, and still leaves a plan to the person.
    let write = || ("write", json!({"path": "made.txt", "content": "built"}));
    let fixture = Fixture::new(vec![
        vec![("read", json!({"path": "notes.txt"})), write()],
        vec![("present", plan("Retry uploads"))],
        vec![write()],
    ])
    .await;
    let info: ServerInfo = fixture
        .request(reqwest::Method::GET, "/info", None)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        info.capabilities
            .iter()
            .any(|c| c == PLAN_REVIEW_CAPABILITY)
    );

    let chat = fixture.chat("plan").await;
    let turn = fixture.say(&chat, "Plan a retry for uploads").await;
    let asked = fixture.waiting(&chat, None).await;
    assert_eq!(asked.title, "Retry uploads");
    assert!(asked.body.contains("RETRY-LOOP"));
    assert_eq!((&*asked.agent, &*asked.target_agent), ("plan", "build"));
    assert_eq!(asked.turn_id, Some(turn.id));
    assert_eq!(asked.root_thread_id, Some(chat.id));
    assert_eq!(asked.call_id.as_deref(), Some("call-2-0"));
    // It waits as long as they take, and a client that connects anew finds
    // it as it was.
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(fixture.listed(None).await, std::slice::from_ref(&asked));
    assert_eq!(
        fixture.runtime.turn(turn.id).await.unwrap().status,
        TurnStatus::Running
    );
    assert!(!fixture.folder.path().join("made.txt").exists());

    fixture
        .settle(&asked.id, json!({"action": "approve"}))
        .await;
    let items = fixture.after_turns(&chat, 2).await;
    assert_eq!(fixture.agent_of(&chat).await, "build");
    assert_eq!(decided(&items), [(Some(PlanReviewAction::Approve), true)]);
    assert_eq!(
        std::fs::read_to_string(fixture.folder.path().join("made.txt")).unwrap(),
        "built"
    );
    // The build turn reads what planning found out.
    let requests = fixture.requests();
    assert_eq!(requests.len(), 4);
    let build = seen(&requests[2]);
    assert!(build.contains("EXPLORED-TEXT") && build.contains("RETRY-LOOP"));
    // One answer is all it takes.
    assert_eq!(
        fixture
            .decide(&asked.id, json!({"action": "dismiss"}))
            .await
            .0,
        reqwest::StatusCode::NOT_FOUND
    );
    assert!(fixture.listed(None).await.is_empty());
    assert_eq!(fixture.events(), ["requested", "resolved:approve"]);
    fixture.handle.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_fresh_context_holds_the_plan_and_the_transcript_keeps_everything() {
    let fixture = Fixture::new(vec![
        vec![("read", json!({"path": "notes.txt"}))],
        vec![("present", plan("Retry uploads"))],
    ])
    .await;
    let chat = fixture.chat("plan").await;
    fixture.say(&chat, "Plan a retry, FIRST-REQUEST").await;
    let asked = fixture.waiting(&chat, None).await;
    // What the person adds while the plan waits is not lost with the rest.
    fixture
        .runtime
        .queue_input(
            chat.id,
            QueueInputRequest {
                delivery: InputDelivery::Steer,
                request_id: RequestId::new(),
                text: "And keep the log short, SAID-MEANWHILE".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    fixture
        .settle(&asked.id, json!({"action": "approve_clear"}))
        .await;
    let items = fixture.after_turns(&chat, 2).await;
    assert_eq!(fixture.agent_of(&chat).await, "build");
    assert_eq!(
        decided(&items),
        [(Some(PlanReviewAction::ApproveClear), true)]
    );

    let requests = fixture.requests();
    assert_eq!(requests.len(), 3);
    let planning = seen(&requests[1]);
    assert!(planning.contains("EXPLORED-TEXT") && planning.contains("FIRST-REQUEST"));
    let build = seen(&requests[2]);
    assert!(build.contains("RETRY-LOOP") && build.contains("Retry uploads"));
    assert!(build.contains("SAID-MEANWHILE"));
    for gone in ["EXPLORED-TEXT", "FIRST-REQUEST", "notes.txt"] {
        assert!(!build.contains(gone), "{gone} is still in view: {build}");
    }
    assert!(
        !requests[2]
            .messages
            .iter()
            .any(|message| matches!(message, ProviderMessage::ToolResult { .. })),
        "{build}"
    );

    // The person still reads all of it, and where the model started over.
    let transcript = serde_json::to_string(&items).unwrap();
    for kept in ["EXPLORED-TEXT", "FIRST-REQUEST", "SAID-MEANWHILE"] {
        assert!(transcript.contains(kept), "{kept} left the transcript");
    }
    let summaries: Vec<_> = items
        .iter()
        .filter_map(|item| match &item.data {
            ItemData::Compaction { summary, .. } => Some(summary.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(summaries.len(), 1);
    assert!(summaries[0].starts_with(FRESH_CONTEXT_PREFIX));
    fixture.handle.shutdown().await.unwrap();
}

#[tokio::test]
async fn changes_go_back_to_the_agent_until_its_plan_is_approved() {
    let fixture = Fixture::new(vec![
        vec![
            ("present", plan("Retry forever")),
            // Written before the person had read the plan.
            ("read", json!({"path": "notes.txt"})),
        ],
        vec![("present", plan("Retry twice"))],
    ])
    .await;
    let chat = fixture.chat("plan").await;
    let turn = fixture.say(&chat, "Plan a retry").await;
    let first = fixture.waiting(&chat, None).await;
    // Without saying what to change there is nothing to rework.
    let (status, said) = fixture
        .decide(&first.id, json!({"action": "revise", "feedback": " "}))
        .await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{said}");
    fixture
        .settle(
            &first.id,
            json!({"action": "revise", "feedback": "Two attempts are ENOUGH"}),
        )
        .await;
    let second = fixture.waiting(&chat, Some(&first.id)).await;
    assert_eq!(second.title, "Retry twice");
    assert_eq!(second.turn_id, Some(turn.id), "the same turn reworks it");
    assert_eq!(fixture.agent_of(&chat).await, "plan");
    let items = fixture.items(&chat).await;
    let said = outputs(&items);
    assert!(said[0].1.contains("Two attempts are ENOUGH"), "{said:?}");
    assert!(said[1].0 && !said[1].1.contains("EXPLORED"), "{said:?}");
    assert!(seen(&fixture.requests()[1]).contains("Two attempts are ENOUGH"));

    fixture
        .settle(&second.id, json!({"action": "approve"}))
        .await;
    let items = fixture.after_turns(&chat, 2).await;
    assert_eq!(
        decided(&items),
        [
            (Some(PlanReviewAction::Revise), false),
            (Some(PlanReviewAction::Approve), true)
        ]
    );
    assert_eq!(fixture.agent_of(&chat).await, "build");
    let Presentation::Plan(reworked) = &shown(&items)[0] else {
        panic!("a plan");
    };
    assert_eq!(
        reworked.feedback.as_deref(),
        Some("Two attempts are ENOUGH")
    );
    fixture.handle.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_plan_put_away_builds_nothing_and_a_stopped_turn_withdraws_its_own() {
    let fixture = Fixture::new(vec![
        vec![
            ("present", plan("Retry uploads")),
            ("write", json!({"path": "made.txt", "content": "built"})),
        ],
        // Without an end to its script the model says it is done.
    ])
    .await;
    let chat = fixture.chat("build").await;
    fixture.say(&chat, "Plan a retry").await;
    let asked = fixture.waiting(&chat, None).await;
    fixture
        .settle(&asked.id, json!({"action": "dismiss"}))
        .await;
    let items = fixture.after_turns(&chat, 1).await;
    assert_eq!(decided(&items), [(Some(PlanReviewAction::Dismiss), false)]);
    assert_eq!(fixture.agent_of(&chat).await, "build");
    assert!(!fixture.folder.path().join("made.txt").exists());

    fixture
        .model
        .replies
        .lock()
        .unwrap()
        .push_back(vec![("present", plan("Retry again"))]);
    let turn = fixture.say(&chat, "Another one").await;
    fixture.waiting(&chat, None).await;
    fixture.runtime.interrupt(turn.id).await.unwrap();
    assert_eq!(
        wait_done(&fixture.runtime, &turn).await.status,
        TurnStatus::Interrupted
    );
    assert!(fixture.listed(None).await.is_empty());
    assert_eq!(
        fixture.events(),
        [
            "requested",
            "resolved:dismiss",
            "requested",
            "resolved:cancel"
        ]
    );
    fixture.handle.shutdown().await.unwrap();
}

#[tokio::test]
async fn an_agent_that_builds_carries_its_own_plan_out_in_the_same_turn() {
    for (action, turns) in [("approve", 1), ("approve_clear", 2)] {
        let fixture = Fixture::new(vec![
            vec![("read", json!({"path": "notes.txt"}))],
            vec![("present", plan("Retry uploads"))],
            vec![("write", json!({"path": "made.txt", "content": "built"}))],
        ])
        .await;
        let chat = fixture.chat("build").await;
        fixture.say(&chat, "Retry uploads").await;
        let asked = fixture.waiting(&chat, None).await;
        assert_eq!((&*asked.agent, &*asked.target_agent), ("build", "build"));
        fixture.settle(&asked.id, json!({"action": action})).await;
        let items = fixture.after_turns(&chat, turns).await;
        assert!(!decided(&items)[0].1, "the chat stays with its agent");
        assert!(fixture.folder.path().join("made.txt").exists());
        assert_eq!(
            seen(&fixture.requests()[2]).contains("EXPLORED-TEXT"),
            action == "approve"
        );
        fixture.handle.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn a_plan_names_only_an_agent_that_can_build_it() {
    let named = |agent: &str| {
        let mut plan = plan("Retry uploads");
        plan["target_agent"] = json!(agent);
        vec![("present", plan)]
    };
    let fixture = Fixture::new(vec![named("plan"), named("nobody"), named("build")]).await;
    let chat = fixture.chat("plan").await;
    fixture.say(&chat, "Plan a retry").await;
    let asked = fixture.waiting(&chat, None).await;
    assert_eq!(asked.target_agent, "build");
    let refused = outputs(&fixture.items(&chat).await);
    assert_eq!(refused.len(), 2);
    for (index, name) in ["plan", "nobody"].iter().enumerate() {
        assert!(
            refused[index].0 && refused[index].1.contains(name),
            "{refused:?}"
        );
    }
    fixture
        .settle(&asked.id, json!({"action": "dismiss"}))
        .await;
    fixture.after_turns(&chat, 1).await;
    fixture.handle.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_report_is_in_the_chat_at_once_and_after_a_restart() {
    let report = json!({
        "kind": "report", "title": "Uploads retry", "summary": "Failed uploads are tried again.",
        "checks": [{"label": "42 tests", "status": "passed"}],
        "files": [{"path": "src/upload.rs", "additions": 12, "deletions": 3}],
        "next_steps": ["Add a metric"],
    });
    let fixture = Fixture::with_mode(
        ApprovalMode::Review,
        vec![
            vec![("present", report)],
            vec![("present", plan("Retry downloads"))],
        ],
    )
    .await;
    let chat = fixture.chat("build").await;
    fixture.say(&chat, "Retry uploads").await;
    // The turn went on by itself, with nobody asked, to the plan after it.
    let asked = fixture.waiting(&chat, None).await;
    assert_eq!(asked.title, "Retry downloads");
    fixture
        .settle(&asked.id, json!({"action": "dismiss"}))
        .await;
    let items = fixture.after_turns(&chat, 1).await;
    let before = shown(&items);
    let Presentation::Report(report) = &before[0] else {
        panic!("a report: {before:?}");
    };
    assert_eq!(report.checks.len(), 1);
    assert_eq!(report.files[0].additions, Some(12));
    assert_eq!(report.next_steps, ["Add a metric"]);
    assert_eq!(fixture.events(), ["requested", "resolved:dismiss"]);

    // Both cards are drawn from what is stored.
    fixture.handle.shutdown().await.unwrap();
    let again = Fixture::runtime(fixture.folder.path(), ApprovalMode::Review, &fixture.model);
    assert_eq!(shown(&again.items(chat.id, None).await.unwrap()), before);
}

#[tokio::test]
async fn only_a_chat_with_a_person_in_it_is_offered_the_tool() {
    let offers = |request: &ProviderRequest| request.tools.iter().any(|t| t.name == "present");
    let fixture = Fixture::new(Vec::new()).await;
    let chat = fixture.chat("plan").await;
    fixture.say(&chat, "Hello").await;
    fixture.after_turns(&chat, 1).await;
    assert!(offers(&fixture.requests()[0]));

    // A client without a way to ask questions, as headless runs are.
    let quiet = fixture.chat("build").await;
    let mut request = turn_request("Hello");
    request.tools = Some([("question".to_owned(), false)].into());
    fixture.runtime.start_turn(quiet.id, request).await.unwrap();
    fixture.after_turns(&quiet, 1).await;
    assert!(!offers(&fixture.requests()[1]));

    // A subagent answers to the agent that started it.
    fixture.model.replies.lock().unwrap().push_back(vec![(
        "task",
        json!({"description": "look", "prompt": "Look around", "subagent_type": "explore"}),
    )]);
    let parent = fixture.chat("build").await;
    fixture.say(&parent, "Delegate it").await;
    fixture.after_turns(&parent, 1).await;
    let requests = fixture.requests();
    let sub = requests
        .iter()
        .find(|request| {
            seen(request).contains("Look around") && !seen(request).contains("Delegate it")
        })
        .expect("the subagent's request");
    assert!(!offers(sub));
    fixture.handle.shutdown().await.unwrap();
}

#[tokio::test]
async fn guests_of_a_published_chat_read_its_plan_and_leave_the_decision() {
    let fixture = Fixture::new(vec![
        vec![("present", plan("Shared"))],
        vec![("present", plan("Private"))],
    ])
    .await;
    let shared = fixture.chat("plan").await;
    fixture.say(&shared, "Plan it").await;
    let asked = fixture.waiting(&shared, None).await;
    let private = fixture.chat("plan").await;
    fixture.say(&private, "Plan it").await;
    fixture.waiting(&private, None).await;
    assert_eq!(fixture.listed(None).await.len(), 2);

    let guest = Some(shared.id);
    assert_eq!(fixture.listed(guest).await, std::slice::from_ref(&asked));
    for reply in [
        json!({"action": "approve"}),
        json!({"action": "approve_clear"}),
        json!({"action": "revise", "feedback": "Bigger"}),
        json!({"action": "dismiss"}),
    ] {
        let (status, said) = fixture.decide_as(&asked.id, reply, guest).await;
        assert_eq!(status, reqwest::StatusCode::FORBIDDEN, "{said}");
    }
    let info: ServerInfo = fixture
        .request(reqwest::Method::GET, "/info", guest)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        !info
            .capabilities
            .iter()
            .any(|c| c == PLAN_REVIEW_CAPABILITY)
    );
    assert_eq!(fixture.listed(None).await.len(), 2, "both still wait");
    fixture.handle.shutdown().await.unwrap();
}
