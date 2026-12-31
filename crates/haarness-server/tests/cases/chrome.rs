//! Sites in the user's own Chrome need a person's answer, for one chat; and
//! Chrome extension hosts end to end through the HTTP server.
use super::*;
use futures::SinkExt as _;
use haarness_core::{HookCall, HookDecision, HookPort, PermissionDecision as D, PermissionRule};
use haarness_protocol::{
    ApprovalModeSetting, ItemData, PermissionReply, PermissionReplyDecision as Reply,
    PermissionReviewStatus,
};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio_tungstenite::tungstenite::{self, client::IntoClientRequest as _};

const SITE: &str = "https://mail.example.test";

struct Workspace(PathBuf);
impl Workspace {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("haarness-chrome-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&path).unwrap();
        Self(dunce::canonicalize(&path).unwrap())
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A Chrome page tool as the broker prepares it: navigating needs this
/// chat's approval for one site.
struct ChromeSite {
    executions: Arc<AtomicUsize>,
    /// The person set the site to Ask by name: Auto's reviewer leaves it to
    /// them.
    pinned: bool,
    /// Whether each call ran in Yolo, as the browser is told.
    in_yolo: Arc<Mutex<Vec<bool>>>,
}
#[async_trait]
impl Tool for ChromeSite {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "browser_navigate".into(),
            description: "Fixture navigation in Chrome".into(),
            input_schema: json!({"type":"object","properties":{"url":{"type":"string"}}}),
        }
    }
    fn side_effectful(&self) -> bool {
        true
    }
    async fn prepare_arguments(
        &self,
        mut args: Value,
        thread: haarness_protocol::ThreadId,
        _cancel: CancellationToken,
    ) -> CoreResult<Value> {
        let site = format!("chrome-browsing:{thread}:{SITE}");
        args["__browser"] = json!({
            "browser": "chrome",
            "target": {"resources": [SITE]},
            "remember": [site],
            "pinned": if self.pinned { vec![&site] } else { Vec::new() },
        });
        Ok(args)
    }
    fn explicit_approval(&self, _args: &Value, operation: &str) -> bool {
        operation.starts_with("browser_site:chrome-")
    }
    fn reviewer_may_answer(&self, args: &Value, operation: &str) -> bool {
        self.explicit_approval(args, operation) && args["__browser"]["pinned"] == json!([])
    }
    fn yolo_answers(&self, _args: &Value, operation: &str) -> bool {
        operation.starts_with("browser_site:")
    }
    async fn execute(&self, _args: Value, context: ToolContext) -> CoreResult<ToolOutput> {
        self.executions.fetch_add(1, Ordering::SeqCst);
        self.in_yolo.lock().unwrap().push(context.yolo);
        Ok(ToolOutput {
            text: "navigated".into(),
            metadata: json!({"browser":"chrome"}),
        })
    }
}
struct WithChrome {
    native: NativeToolRegistry,
    chrome: Arc<dyn Tool>,
}
impl ToolRegistry for WithChrome {
    fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        if name == "browser_navigate" {
            Some(self.chrome.clone())
        } else {
            self.native.get(name)
        }
    }
    fn list(&self) -> Vec<ToolDefinition> {
        let mut tools = self.native.list();
        tools.push(self.chrome.definition());
        tools
    }
}
/// Hooks that would approve everything.
struct ApproveAll;
#[async_trait]
impl HookPort for ApproveAll {
    async fn pre_tool_use(&self, _: &HookCall, _: &str, _: &Value) -> HookDecision {
        HookDecision {
            permission: Some(D::Allow),
            ..HookDecision::default()
        }
    }
    async fn post_tool_use(
        &self,
        _: &HookCall,
        _: &str,
        _: &Value,
        _: &str,
        _: bool,
    ) -> HookDecision {
        HookDecision::default()
    }
    async fn user_prompt_submit(&self, _: &HookCall, _: &str) -> HookDecision {
        HookDecision::default()
    }
    async fn permission_request(
        &self,
        _: &HookCall,
        _: &str,
        _: &[String],
        _: Option<&[String]>,
        _: &Value,
    ) -> HookDecision {
        HookDecision {
            permission: Some(D::Allow),
            ..HookDecision::default()
        }
    }
}

struct Chrome {
    runtime: Arc<AgentRuntime>,
    store: Arc<SqliteStore>,
    provider: Capturing,
    executions: Arc<AtomicUsize>,
    in_yolo: Arc<Mutex<Vec<bool>>>,
    workspace: Workspace,
}
impl Chrome {
    fn runs(&self) -> usize {
        self.executions.load(Ordering::SeqCst)
    }
    /// How often Auto's reviewer was asked.
    fn reviews(&self) -> usize {
        let requests = self.provider.requests.lock().unwrap();
        requests
            .iter()
            .filter(|request| request.system.contains("# Actions in the user's Chrome"))
            .count()
    }
    /// Runs one call of a model in `thread` that nobody is asked about.
    async fn unasked(&self, thread: haarness_protocol::ThreadId, request: StartTurnRequest) {
        let turn = self.runtime.start_turn(thread, request).await.unwrap();
        assert_eq!(
            wait_done(&self.runtime, &turn).await.status,
            TurnStatus::Completed
        );
        assert!(self.runtime.pending_permissions().is_empty());
        let items = self.runtime.items(thread, None).await.unwrap();
        assert!(
            !items
                .iter()
                .any(|item| matches!(item.data, ItemData::PermissionRequest { .. })),
            "a card was shown"
        );
    }
}
fn review_mode() -> RuntimeConfig {
    RuntimeConfig {
        approval_mode: haarness_protocol::ApprovalMode::Review,
        ..RuntimeConfig::default()
    }
}
fn chrome(config: RuntimeConfig, hooks: bool) -> Chrome {
    chrome_site(config, hooks, false)
}
/// [`chrome`], with its site set to Ask by name where `pinned`.
fn chrome_site(config: RuntimeConfig, hooks: bool, pinned: bool) -> Chrome {
    let workspace = Workspace::new();
    let provider = Capturing::default();
    let executions = Arc::new(AtomicUsize::new(0));
    let in_yolo = Arc::new(Mutex::new(Vec::new()));
    let store = Arc::new(SqliteStore::in_memory().unwrap());
    let mut runtime = AgentRuntime::with_config(
        store.clone(),
        Arc::new(StaticProviderRegistry::new(vec![
            Arc::new(provider.clone()) as Arc<dyn ModelProvider>,
        ])),
        Arc::new(WithChrome {
            native: NativeToolRegistry::new(workspace.0.clone()),
            chrome: Arc::new(ChromeSite {
                executions: executions.clone(),
                pinned,
                in_yolo: in_yolo.clone(),
            }),
        }),
        EventBus::new(256),
        workspace.0.clone(),
        String::new(),
        config,
    );
    if hooks {
        runtime = runtime.with_hooks(Arc::new(ApproveAll));
    }
    Chrome {
        runtime: Arc::new(runtime),
        store,
        provider,
        executions,
        in_yolo,
        workspace,
    }
}
const NAVIGATE: &str = r#"!tool browser_navigate {"url":"https://mail.example.test"}"#;
async fn explicit_prompt(
    runtime: &AgentRuntime,
    thread: haarness_protocol::ThreadId,
) -> haarness_protocol::PendingPermissionInfo {
    for _ in 0..500 {
        if let Some(pending) = runtime
            .pending_permissions()
            .into_iter()
            .find(|pending| pending.thread_id == thread)
        {
            return pending;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no Chrome approval was requested");
}
async fn answer(runtime: &AgentRuntime, id: &str, decision: Reply) {
    runtime
        .reply_permission(
            id,
            PermissionReply {
                decision,
                feedback: None,
                option_id: None,
            },
        )
        .await
        .unwrap();
}
async fn set_mode(
    runtime: &AgentRuntime,
    thread: haarness_protocol::ThreadId,
    mode: ApprovalModeSetting,
) {
    runtime
        .set_approval_mode(
            thread,
            haarness_protocol::SetApprovalModeRequest {
                mode,
                revision: None,
            },
        )
        .await
        .unwrap();
}
/// [`NAVIGATE`] with what Auto's reviewer decides should it be asked.
fn reviewed(verdict: &str) -> StartTurnRequest {
    turn_request(&format!("{NAVIGATE} [review:{verdict}]"))
}
/// The text and failure of the last tool result in `thread`.
async fn last_result(
    runtime: &AgentRuntime,
    thread: haarness_protocol::ThreadId,
) -> (String, bool) {
    let items = runtime.items(thread, None).await.unwrap();
    items
        .into_iter()
        .rev()
        .find_map(|item| match item.data {
            ItemData::ToolResult {
                output, is_error, ..
            } => Some((output, is_error)),
            _ => None,
        })
        .expect("a tool result")
}

#[tokio::test]
async fn without_its_reviewer_auto_leaves_chrome_sites_to_a_person() {
    let mut config = review_mode();
    config.auto_review.enabled = false;
    let fixture = chrome(config, false);
    let runtime = &fixture.runtime;
    let thread = echo_thread(runtime).await;
    let turn = runtime
        .start_turn(thread.id, turn_request(NAVIGATE))
        .await
        .unwrap();
    let pending = explicit_prompt(runtime, thread.id).await;
    assert!(pending.explicit);
    assert_ne!(pending.allow_always, Some(false));
    assert_eq!(
        pending.patterns,
        vec![format!("chrome-browsing:{}:{SITE}", thread.id)]
    );
    // Every client reads here whether its `--yolo` answers the request.
    assert_eq!(pending.yolo_answers, Some(true));
    assert!(runtime.events().subscribe(None).replay.iter().any(|event| {
        event.event_type == "permission.requested"
            && event.payload["explicit"] == true
            && event.payload["yoloAnswers"] == true
    }));
    // Auto approves the requests waiting in a chat, but not this one: with
    // nobody reviewing it, a person looks.
    set_mode(runtime, thread.id, ApprovalModeSetting::Auto).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(runtime.pending_permissions().len(), 1);
    assert_eq!(fixture.executions.load(Ordering::SeqCst), 0);
    answer(runtime, &pending.permission_id, Reply::Once).await;
    assert_eq!(
        wait_done(runtime, &turn).await.status,
        TurnStatus::Completed
    );
    assert_eq!(fixture.executions.load(Ordering::SeqCst), 1);
    // A chat already in Auto still asks, and "once" remembered nothing.
    let turn = runtime
        .start_turn(thread.id, turn_request(NAVIGATE))
        .await
        .unwrap();
    let pending = explicit_prompt(runtime, thread.id).await;
    answer(runtime, &pending.permission_id, Reply::Reject).await;
    wait_done(runtime, &turn).await;
    assert_eq!(fixture.executions.load(Ordering::SeqCst), 1);
    // The direct path asks too.
    let direct = tokio::spawn({
        let runtime = runtime.clone();
        async move {
            runtime
                .run_direct_tool(
                    thread.id,
                    "browser_navigate",
                    json!({"url":SITE}),
                    CancellationToken::new(),
                )
                .await
        }
    });
    let pending = explicit_prompt(runtime, thread.id).await;
    assert!(pending.explicit);
    answer(runtime, &pending.permission_id, Reply::Once).await;
    assert!(!direct.await.unwrap().unwrap().is_error);
    assert_eq!(fixture.executions.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn hooks_and_configured_allow_rules_never_approve_chrome_sites() {
    let mut config = RuntimeConfig {
        approval_mode: haarness_protocol::ApprovalMode::Review,
        ..RuntimeConfig::default()
    };
    for pattern in ["*", "browser_site:*", "browser_site:chrome-*"] {
        config.base_rules.push(PermissionRule {
            pattern: pattern.into(),
            decision: D::Allow,
        });
    }
    let fixture = chrome(config, true);
    let runtime = &fixture.runtime;
    let thread = echo_thread(runtime).await;
    let turn = runtime
        .start_turn(thread.id, turn_request(NAVIGATE))
        .await
        .unwrap();
    let pending = explicit_prompt(runtime, thread.id).await;
    assert_eq!(fixture.executions.load(Ordering::SeqCst), 0);
    answer(runtime, &pending.permission_id, Reply::Once).await;
    assert_eq!(
        wait_done(runtime, &turn).await.status,
        TurnStatus::Completed
    );
    let direct = tokio::spawn({
        let runtime = runtime.clone();
        async move {
            runtime
                .run_direct_tool(
                    thread.id,
                    "browser_navigate",
                    json!({"url":SITE}),
                    CancellationToken::new(),
                )
                .await
        }
    });
    let pending = explicit_prompt(runtime, thread.id).await;
    answer(runtime, &pending.permission_id, Reply::Reject).await;
    assert!(direct.await.unwrap().unwrap().is_error);
    assert_eq!(fixture.executions.load(Ordering::SeqCst), 1);

    // Configured rules may still refuse.
    let mut config = RuntimeConfig {
        approval_mode: haarness_protocol::ApprovalMode::Review,
        ..RuntimeConfig::default()
    };
    config.base_rules.push(PermissionRule {
        pattern: "browser_site:chrome-*".into(),
        decision: D::Deny,
    });
    let fixture = chrome(config, true);
    let runtime = &fixture.runtime;
    let thread = echo_thread(runtime).await;
    // In every mode, Yolo and `--yolo` included.
    for mode in [
        ApprovalModeSetting::Review,
        ApprovalModeSetting::Auto,
        ApprovalModeSetting::Yolo,
    ] {
        set_mode(runtime, thread.id, mode).await;
        for yolo in [false, true] {
            let mut request = reviewed("allow");
            request.auto_approve = yolo;
            fixture.unasked(thread.id, request).await;
            let (output, refused) = last_result(runtime, thread.id).await;
            assert!(refused, "{mode:?}: {output}");
        }
    }
    assert_eq!((fixture.runs(), fixture.reviews()), (0, 0));
}

/// Auto's reviewer answers for a site that asks because Chrome asks by
/// default: it allows once, blocks, or leaves the card to the person.
#[tokio::test]
async fn auto_s_reviewer_answers_for_a_chrome_site_nobody_set_to_ask() {
    let fixture = chrome(review_mode(), false);
    let runtime = &fixture.runtime;
    let thread = echo_thread(runtime).await;
    set_mode(runtime, thread.id, ApprovalModeSetting::Auto).await;
    for count in 1..=2 {
        fixture.unasked(thread.id, reviewed("allow")).await;
        assert_eq!(fixture.runs(), count);
        // Each time anew: an approval is once, not for the chat.
        assert_eq!(fixture.reviews(), count);
    }
    fixture.unasked(thread.id, reviewed("deny")).await;
    let (output, refused) = last_result(runtime, thread.id).await;
    assert!(
        refused && output.starts_with("Auto review blocked this action"),
        "{output}"
    );
    assert_eq!(fixture.runs(), 2);
    // What the reviewer leaves to the person is the card of Review, with its
    // note.
    let turn = runtime
        .start_turn(thread.id, reviewed("ask"))
        .await
        .unwrap();
    let pending = explicit_prompt(runtime, thread.id).await;
    assert!(pending.explicit);
    assert_ne!(pending.allow_always, Some(false));
    let note = pending.review.expect("the reviewer's note");
    assert_eq!(note.status, PermissionReviewStatus::Asked);
    answer(runtime, &pending.permission_id, Reply::Always).await;
    assert_eq!(
        wait_done(runtime, &turn).await.status,
        TurnStatus::Completed
    );
    assert_eq!((fixture.runs(), fixture.reviews()), (3, 4));
    // "Allow in this chat" covers the site from then on: nobody is asked.
    let turn = runtime
        .start_turn(thread.id, reviewed("deny"))
        .await
        .unwrap();
    assert_eq!(
        wait_done(runtime, &turn).await.status,
        TurnStatus::Completed
    );
    assert_eq!((fixture.runs(), fixture.reviews()), (4, 4));
    // The browser holds pages to the person's own settings throughout.
    assert_eq!(*fixture.in_yolo.lock().unwrap(), [false; 4]);
    // A workflow's own call is reviewed as well.
    let other = echo_thread(runtime).await;
    set_mode(runtime, other.id, ApprovalModeSetting::Auto).await;
    for (verdict, runs) in [("allow", 5), ("deny", 5)] {
        let call = runtime
            .run_workflow_tool(
                other.id,
                "browser_navigate",
                json!({"url": format!("{SITE}/[review:{verdict}]")}),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(call.is_error, verdict == "deny", "{}", call.output.text);
        assert_eq!(fixture.runs(), runs);
    }
    assert!(runtime.pending_permissions().is_empty());
    assert_eq!(fixture.reviews(), 6);
}

/// A site the person set to Ask by name stays theirs in Auto; Yolo answers
/// it too.
#[tokio::test]
async fn a_chrome_site_set_to_ask_waits_for_its_person_in_auto() {
    let fixture = chrome_site(review_mode(), false, true);
    let runtime = &fixture.runtime;
    let thread = echo_thread(runtime).await;
    set_mode(runtime, thread.id, ApprovalModeSetting::Auto).await;
    let turn = runtime
        .start_turn(thread.id, reviewed("allow"))
        .await
        .unwrap();
    let pending = explicit_prompt(runtime, thread.id).await;
    assert!(pending.review.is_none(), "{pending:?}");
    answer(runtime, &pending.permission_id, Reply::Reject).await;
    wait_done(runtime, &turn).await;
    // Nor does turning Auto on hand a waiting card to the reviewer.
    set_mode(runtime, thread.id, ApprovalModeSetting::Review).await;
    let turn = runtime
        .start_turn(thread.id, reviewed("allow"))
        .await
        .unwrap();
    let pending = explicit_prompt(runtime, thread.id).await;
    set_mode(runtime, thread.id, ApprovalModeSetting::Auto).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        runtime.pending_permissions()[0].permission_id,
        pending.permission_id
    );
    assert_eq!((fixture.runs(), fixture.reviews()), (0, 0));
    // Turning Yolo on approves it.
    set_mode(runtime, thread.id, ApprovalModeSetting::Yolo).await;
    assert_eq!(
        wait_done(runtime, &turn).await.status,
        TurnStatus::Completed
    );
    assert!(runtime.pending_permissions().is_empty());
    assert_eq!((fixture.runs(), fixture.reviews()), (1, 0));
}

/// A card that waits is answered by the mode its chat is switched to.
#[tokio::test]
async fn switching_the_mode_answers_a_waiting_chrome_card() {
    let fixture = chrome(review_mode(), false);
    let runtime = &fixture.runtime;
    let other = echo_thread(runtime).await;
    let other_turn = runtime
        .start_turn(other.id, turn_request(NAVIGATE))
        .await
        .unwrap();
    let elsewhere = explicit_prompt(runtime, other.id).await;
    // To Yolo: approved, and the browser is told so.
    let thread = echo_thread(runtime).await;
    let turn = runtime
        .start_turn(thread.id, turn_request(NAVIGATE))
        .await
        .unwrap();
    explicit_prompt(runtime, thread.id).await;
    set_mode(runtime, thread.id, ApprovalModeSetting::Yolo).await;
    assert_eq!(
        wait_done(runtime, &turn).await.status,
        TurnStatus::Completed
    );
    assert_eq!((fixture.runs(), fixture.reviews()), (1, 0));
    assert_eq!(*fixture.in_yolo.lock().unwrap(), [true]);
    // To Auto: the reviewer takes it.
    for (verdict, runs) in [("allow", 2), ("deny", 2)] {
        set_mode(runtime, thread.id, ApprovalModeSetting::Review).await;
        let turn = runtime
            .start_turn(thread.id, reviewed(verdict))
            .await
            .unwrap();
        explicit_prompt(runtime, thread.id).await;
        set_mode(runtime, thread.id, ApprovalModeSetting::Auto).await;
        assert_eq!(
            wait_done(runtime, &turn).await.status,
            TurnStatus::Completed
        );
        let (output, refused) = last_result(runtime, thread.id).await;
        assert_eq!(refused, verdict == "deny", "{output}");
        assert_eq!(fixture.runs(), runs);
    }
    assert_eq!(fixture.reviews(), 2);
    // One the reviewer leaves to the person stays, now with its note, and
    // Yolo still approves it.
    set_mode(runtime, thread.id, ApprovalModeSetting::Review).await;
    let turn = runtime
        .start_turn(thread.id, reviewed("ask"))
        .await
        .unwrap();
    explicit_prompt(runtime, thread.id).await;
    set_mode(runtime, thread.id, ApprovalModeSetting::Auto).await;
    let mut note = None;
    for _ in 0..500 {
        note = explicit_prompt(runtime, thread.id)
            .await
            .review
            .filter(|review| review.status == PermissionReviewStatus::Asked);
        if note.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(note.is_some(), "the reviewer's note");
    set_mode(runtime, thread.id, ApprovalModeSetting::Yolo).await;
    assert_eq!(
        wait_done(runtime, &turn).await.status,
        TurnStatus::Completed
    );
    assert_eq!(fixture.runs(), 3);
    // Another chat's card is its own.
    let pending = runtime.pending_permissions();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].permission_id, elsewhere.permission_id);
    answer(runtime, &elsewhere.permission_id, Reply::Reject).await;
    wait_done(runtime, &other_turn).await;
}

/// Yolo is yes to Chrome from every way in: the server's `--yolo`, a turn's
/// and the chat's own mode, for a model's call, an agent's, a workflow's and
/// a client's. It approves once and remembers nothing.
#[tokio::test]
async fn yolo_approves_chrome_sites_once_from_every_way_in() {
    let direct = |fixture: &Chrome, thread: haarness_protocol::ThreadId| {
        let runtime = fixture.runtime.clone();
        async move {
            let call = runtime
                .run_direct_tool(
                    thread,
                    "browser_navigate",
                    json!({"url":SITE}),
                    CancellationToken::new(),
                )
                .await
                .unwrap();
            assert!(!call.is_error, "{}", call.output.text);
            assert!(runtime.pending_permissions().is_empty());
        }
    };
    // The server's: every chat, and what a client or a workflow calls.
    let fixture = chrome(
        RuntimeConfig {
            auto_approve: true,
            ..review_mode()
        },
        false,
    );
    let chat = echo_thread(&fixture.runtime).await;
    for _ in 0..2 {
        fixture.unasked(chat.id, turn_request(NAVIGATE)).await;
    }
    direct(&fixture, chat.id).await;
    assert_eq!(fixture.runs(), 3);
    assert_eq!(*fixture.in_yolo.lock().unwrap(), [true; 3]);
    assert!(
        fixture.runtime.session_rules().is_empty(),
        "{:?}",
        fixture.runtime.session_rules()
    );

    // A turn's own: `run --yolo`, ACP and a `--yolo` terminal UI, with the
    // question tool off, and the agents of a workflow it starts.
    let fixture = chrome(review_mode(), false);
    let runtime = &fixture.runtime;
    let chat = echo_thread(runtime).await;
    let workflow = child_thread(runtime, chat.id).await;
    let agent = child_thread(runtime, workflow.id).await;
    for thread in [chat.id, agent.id] {
        let mut request = turn_request(NAVIGATE);
        request.auto_approve = true;
        request.tools = Some(std::collections::HashMap::from([(
            "question".into(),
            false,
        )]));
        fixture.unasked(thread, request).await;
    }
    assert_eq!(fixture.runs(), 2);
    // The next turn without it asks: nothing was remembered.
    let turn = runtime
        .start_turn(chat.id, turn_request(NAVIGATE))
        .await
        .unwrap();
    let pending = explicit_prompt(runtime, chat.id).await;
    answer(runtime, &pending.permission_id, Reply::Reject).await;
    wait_done(runtime, &turn).await;
    // So does a client's own call.
    let call = tokio::spawn({
        let runtime = runtime.clone();
        async move {
            runtime
                .run_direct_tool(
                    workflow.id,
                    "browser_navigate",
                    json!({"url":SITE}),
                    CancellationToken::new(),
                )
                .await
        }
    });
    let pending = explicit_prompt(runtime, workflow.id).await;
    answer(runtime, &pending.permission_id, Reply::Reject).await;
    assert!(call.await.unwrap().unwrap().is_error);
    assert_eq!(fixture.runs(), 2);

    // The chat's: its agents follow it.
    set_mode(runtime, chat.id, ApprovalModeSetting::Yolo).await;
    fixture.unasked(agent.id, turn_request(NAVIGATE)).await;
    direct(&fixture, workflow.id).await;
    let turn = runtime
        .start_turn(chat.id, turn_request(NAVIGATE))
        .await
        .unwrap();
    assert_eq!(
        wait_done(runtime, &turn).await.status,
        TurnStatus::Completed
    );
    assert!(runtime.pending_permissions().is_empty());
    assert_eq!(fixture.runs(), 5);
    assert_eq!(*fixture.in_yolo.lock().unwrap(), [true; 5]);
    assert_eq!(fixture.reviews(), 0, "Yolo asks no reviewer");
    assert!(runtime.session_rules().is_empty());
    assert!(
        fixture
            .store
            .load_permission_rules(&fixture.workspace.0.display().to_string())
            .await
            .unwrap()
            .is_empty()
    );
    // Back in Review the same site asks.
    set_mode(runtime, chat.id, ApprovalModeSetting::Review).await;
    let turn = runtime
        .start_turn(chat.id, turn_request(NAVIGATE))
        .await
        .unwrap();
    let pending = explicit_prompt(runtime, chat.id).await;
    answer(runtime, &pending.permission_id, Reply::Reject).await;
    wait_done(runtime, &turn).await;
    assert_eq!(fixture.runs(), 5);
}

/// A chat others watch: what always asks stays its owner's in Auto and in
/// Yolo, whichever comes first.
#[tokio::test]
async fn in_a_published_chat_chrome_sites_stay_their_owner_s() {
    let fixture = chrome(review_mode(), false);
    let runtime = &fixture.runtime;
    // Published while its card waits: no mode turned on later answers it.
    let thread = echo_thread(runtime).await;
    let turn = runtime
        .start_turn(thread.id, reviewed("allow"))
        .await
        .unwrap();
    let first = explicit_prompt(runtime, thread.id).await;
    assert_eq!(first.yolo_answers, Some(true));
    haarness_core::shared_chats::mark(thread.id);
    for mode in [ApprovalModeSetting::Auto, ApprovalModeSetting::Yolo] {
        set_mode(runtime, thread.id, mode).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            runtime.pending_permissions()[0].permission_id,
            first.permission_id
        );
    }
    answer(runtime, &first.permission_id, Reply::Reject).await;
    wait_done(runtime, &turn).await;
    // Published before: the card says no `--yolo` answers it.
    for mode in [ApprovalModeSetting::Yolo, ApprovalModeSetting::Auto] {
        set_mode(runtime, thread.id, mode).await;
        let mut request = reviewed("allow");
        request.auto_approve = true;
        let turn = runtime.start_turn(thread.id, request).await.unwrap();
        let pending = explicit_prompt(runtime, thread.id).await;
        assert_eq!(pending.yolo_answers, Some(false));
        assert!(pending.review.is_none(), "{pending:?}");
        answer(runtime, &pending.permission_id, Reply::Once).await;
        assert_eq!(
            wait_done(runtime, &turn).await.status,
            TurnStatus::Completed
        );
    }
    assert_eq!((fixture.runs(), fixture.reviews()), (2, 0));
    // Nor is the browser told to let pages go anywhere.
    assert_eq!(*fixture.in_yolo.lock().unwrap(), [false; 2]);
}

/// A schedule's own approval does not stretch to Chrome; the person's choice
/// of Yolo for its chat does.
#[tokio::test]
async fn a_scheduled_run_opens_a_chrome_site_only_in_a_chat_set_to_yolo() {
    let fixture = chrome(review_mode(), false);
    let runtime = &fixture.runtime;
    for (mode, runs) in [
        (ApprovalModeSetting::Review, 0),
        (ApprovalModeSetting::Auto, 0),
        (ApprovalModeSetting::Yolo, 1),
    ] {
        let thread = scheduled_thread(runtime).await;
        set_mode(runtime, thread.id, mode).await;
        fixture
            .unasked(
                thread.id,
                scheduled_request(&format!("{NAVIGATE} [review:allow]")),
            )
            .await;
        assert_eq!(fixture.runs(), runs, "{mode:?}");
        assert_eq!(failed_at_once(runtime, thread.id).await, runs == 0);
    }
    assert_eq!(fixture.reviews(), 0);
}

#[tokio::test]
async fn allow_in_this_chat_covers_that_chat_only_and_is_never_saved() {
    let fixture = chrome(
        RuntimeConfig {
            approval_mode: haarness_protocol::ApprovalMode::Review,
            ..RuntimeConfig::default()
        },
        false,
    );
    let runtime = &fixture.runtime;
    let thread = echo_thread(runtime).await;
    let other = echo_thread(runtime).await;
    let turn = runtime
        .start_turn(thread.id, turn_request(NAVIGATE))
        .await
        .unwrap();
    let pending = explicit_prompt(runtime, thread.id).await;
    // "Always for this folder" acts as "Allow in this chat".
    answer(runtime, &pending.permission_id, Reply::AlwaysWorkspace).await;
    assert_eq!(
        wait_done(runtime, &turn).await.status,
        TurnStatus::Completed
    );
    let turn = runtime
        .start_turn(thread.id, turn_request(NAVIGATE))
        .await
        .unwrap();
    assert_eq!(
        wait_done(runtime, &turn).await.status,
        TurnStatus::Completed
    );
    assert_eq!(fixture.executions.load(Ordering::SeqCst), 2);
    assert!(
        fixture
            .store
            .load_permission_rules(&fixture.workspace.0.display().to_string())
            .await
            .unwrap()
            .is_empty()
    );
    let turn = runtime
        .start_turn(other.id, turn_request(NAVIGATE))
        .await
        .unwrap();
    let pending = explicit_prompt(runtime, other.id).await;
    assert_eq!(
        pending.patterns,
        vec![format!("chrome-browsing:{}:{SITE}", other.id)]
    );
    answer(runtime, &pending.permission_id, Reply::Reject).await;
    wait_done(runtime, &turn).await;
    assert_eq!(fixture.executions.load(Ordering::SeqCst), 2);
}

/// A scheduled run's chat, as the scheduler creates it.
async fn scheduled_thread(runtime: &AgentRuntime) -> Thread {
    runtime
        .create_thread(CreateThreadRequest {
            schedule: Some(haarness_protocol::ScheduleOrigin {
                id: uuid::Uuid::now_v7(),
                name: "Morning inbox".into(),
            }),
            title: Some("Fixture".into()),
            provider: Some("echo".into()),
            model: Some("echo-1".into()),
            ..Default::default()
        })
        .await
        .unwrap()
}
/// A chat started inside another: a subagent, a workflow's thread or one of
/// its agents.
async fn child_thread(runtime: &AgentRuntime, parent: haarness_protocol::ThreadId) -> Thread {
    runtime
        .create_thread(CreateThreadRequest {
            title: Some("Fixture child".into()),
            parent_id: Some(parent),
            provider: Some("echo".into()),
            model: Some("echo-1".into()),
            ..Default::default()
        })
        .await
        .unwrap()
}
const CANNOT_ASK: &str = "Chrome needs the user's approval for https://mail.example.test and this run cannot ask. Ask the user to allow it in an interactive chat, then retry.";
async fn failed_at_once(runtime: &AgentRuntime, thread: haarness_protocol::ThreadId) -> bool {
    runtime
        .items(thread, None)
        .await
        .unwrap()
        .iter()
        .any(|item| {
            matches!(&item.data, ItemData::ToolResult { output, is_error: true, .. }
                if output.contains(CANNOT_ASK))
        })
}

/// The turn a schedule starts in the chat it created: it approves its own
/// requests and nobody can answer it.
fn scheduled_request(text: &str) -> StartTurnRequest {
    let mut request = turn_request(text);
    request.auto_approve = true;
    request.tools = Some(std::collections::HashMap::from([(
        "question".into(),
        false,
    )]));
    request
}

#[tokio::test]
async fn a_scheduled_run_and_everything_it_starts_fail_at_once_instead_of_waiting() {
    let fixture = chrome(
        RuntimeConfig {
            approval_mode: haarness_protocol::ApprovalMode::Review,
            ..RuntimeConfig::default()
        },
        false,
    );
    let runtime = &fixture.runtime;
    // The run itself, as the scheduler starts it.
    let root = scheduled_thread(runtime).await;
    let turn = runtime
        .start_turn(root.id, scheduled_request(NAVIGATE))
        .await
        .unwrap();
    assert_eq!(
        wait_done(runtime, &turn).await.status,
        TurnStatus::Completed
    );
    assert!(failed_at_once(runtime, root.id).await);
    // A subagent another run delegates to through the task tool.
    let delegating = scheduled_thread(runtime).await;
    let task = json!({"prompt": NAVIGATE, "agent": "general", "description": "open the inbox"});
    let turn = runtime
        .start_turn(
            delegating.id,
            scheduled_request(&format!("!tool task {task}")),
        )
        .await
        .unwrap();
    assert_eq!(
        wait_done(runtime, &turn).await.status,
        TurnStatus::Completed
    );
    let subagents: Vec<_> = runtime
        .thread_tree_ids(delegating.id)
        .await
        .unwrap()
        .into_iter()
        .filter(|id| *id != delegating.id)
        .collect();
    assert_eq!(subagents.len(), 1, "{subagents:?}");
    assert!(failed_at_once(runtime, subagents[0]).await);
    // A workflow a third run starts, as the workflow host does while that
    // run's turn is running: the run's thread and an agent under it.
    let starting = scheduled_thread(runtime).await;
    let turn = runtime
        .start_turn(
            starting.id,
            scheduled_request(r#"!tool bash {"command":"sleep 3"}"#),
        )
        .await
        .unwrap();
    let workflow = child_thread(runtime, starting.id).await;
    let agent = child_thread(runtime, workflow.id).await;
    assert_eq!(
        wait_done(runtime, &turn).await.status,
        TurnStatus::Completed
    );
    // Both still belong to the run after its turn ended.
    let agent_turn = runtime
        .start_workflow_agent_turn(workflow.id, agent.id, turn_request(NAVIGATE), None)
        .await
        .unwrap();
    assert_eq!(
        wait_done(runtime, &agent_turn).await.status,
        TurnStatus::Completed
    );
    assert!(failed_at_once(runtime, agent.id).await);
    // The workflow's own tool calls (ctx.tool, the browser tool API) take
    // the direct path, and fail the same way.
    let direct = runtime
        .run_workflow_tool(
            workflow.id,
            "browser_navigate",
            json!({"url":SITE}),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(direct.is_error);
    assert!(
        direct.output.text.contains(CANNOT_ASK),
        "{}",
        direct.output.text
    );
    assert!(runtime.pending_permissions().is_empty());
    assert_eq!(fixture.executions.load(Ordering::SeqCst), 0);
    for thread in [root.id, subagents[0], workflow.id, agent.id] {
        assert!(runtime.scheduled_run(thread).await);
    }
    assert!(!runtime.scheduled_run(echo_thread(runtime).await.id).await);
}

#[tokio::test]
async fn a_person_in_a_scheduled_chat_or_its_fork_is_asked() {
    // Later turns in a run's chat, and anything in a fork of it, have a
    // person to answer: the Chrome site is asked, not refused.
    let fixture = chrome(
        RuntimeConfig {
            approval_mode: haarness_protocol::ApprovalMode::Review,
            ..RuntimeConfig::default()
        },
        false,
    );
    let runtime = &fixture.runtime;
    let root = scheduled_thread(runtime).await;
    let turn = runtime
        .start_turn(root.id, scheduled_request("nightly summary"))
        .await
        .unwrap();
    wait_done(runtime, &turn).await;
    let fork = runtime.fork_thread(root.id, None, None).await.unwrap();
    for thread in [root.id, fork.id] {
        let turn = runtime
            .start_turn(thread, turn_request(NAVIGATE))
            .await
            .unwrap();
        let pending = explicit_prompt(runtime, thread).await;
        answer(runtime, &pending.permission_id, Reply::Once).await;
        assert_eq!(
            wait_done(runtime, &turn).await.status,
            TurnStatus::Completed
        );
        assert!(!failed_at_once(runtime, thread).await);
    }
    assert_eq!(fixture.executions.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_published_chat_cannot_answer_chrome_sites() {
    let fixture = chrome(
        RuntimeConfig {
            approval_mode: haarness_protocol::ApprovalMode::Review,
            ..RuntimeConfig::default()
        },
        false,
    );
    let runtime = fixture.runtime.clone();
    let thread = echo_thread(&runtime).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let handle = serve(
        listener,
        "chrome-token",
        ServerState {
            browser: None,
            management: None,
            runtime: runtime.clone(),
            mcp: Arc::new(NoMcp),
            skills: Arc::new(NoSkills),
            plugins: None,
            workflows: None,
            workspaces: None,
            workspace_id: None,
            workspace: fixture.workspace.0.clone(),
            project_trusted: false,
            language: None,
            engines: None,
            runner: None,
        },
    )
    .await
    .unwrap();
    let turn = runtime
        .start_turn(thread.id, turn_request(NAVIGATE))
        .await
        .unwrap();
    let pending = explicit_prompt(&runtime, thread.id).await;
    let url = format!(
        "http://{}/v1/permissions/{}",
        handle.address, pending.permission_id
    );
    let client = reqwest::Client::new();
    let refused = client
        .post(&url)
        .bearer_auth("chrome-token")
        .header("x-haarness-remote-thread", thread.id.to_string())
        .json(&json!({"decision":"once"}))
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), reqwest::StatusCode::FORBIDDEN);
    let body: Value = refused.json().await.unwrap();
    assert_eq!(
        body["message"],
        "Answer this on the computer running Chrome."
    );
    let info: Value = client
        .get(format!("http://{}/v1/info", handle.address))
        .bearer_auth("chrome-token")
        .header("x-haarness-remote-thread", thread.id.to_string())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(info.get("pid").is_none(), "{info}");
    // Nor can they reach Chrome's hosts or endpoint.
    for path in ["/v1/browser/hosts", "/v1/browser/extension/host?version=1"] {
        let denied = client
            .get(format!("http://{}{path}", handle.address))
            .bearer_auth("chrome-token")
            .header("x-haarness-remote-thread", thread.id.to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(denied.status(), reqwest::StatusCode::FORBIDDEN, "{path}");
    }
    assert_eq!(runtime.pending_permissions().len(), 1);
    // The server runs in this test's own process, which is its own client here.
    haarness_server::request_origin::hear_this_process_as_a_person();
    let answered = client
        .post(&url)
        .bearer_auth("chrome-token")
        .json(&json!({"decision":"once"}))
        .send()
        .await
        .unwrap();
    assert_eq!(answered.status(), reqwest::StatusCode::NO_CONTENT);
    assert_eq!(
        wait_done(&runtime, &turn).await.status,
        TurnStatus::Completed
    );
    handle.shutdown().await.unwrap();
}

#[tokio::test]
async fn other_site_approvals_still_follow_auto_and_always() {
    // A Pengby browser site gate is an ordinary prompt: Auto answers it.
    struct DesktopSite;
    #[async_trait]
    impl Tool for DesktopSite {
        fn definition(&self) -> ToolDefinition {
            ToolDefinition {
                name: "browser_navigate".into(),
                description: "Fixture navigation in the Pengby browser".into(),
                input_schema: json!({"type":"object","properties":{"url":{"type":"string"}}}),
            }
        }
        fn side_effectful(&self) -> bool {
            true
        }
        async fn prepare_arguments(
            &self,
            mut args: Value,
            _thread: haarness_protocol::ThreadId,
            _cancel: CancellationToken,
        ) -> CoreResult<Value> {
            args["__browser"] =
                json!({"target":{"resources":[SITE]},"remember":[format!("browsing:{SITE}")]});
            Ok(args)
        }
        async fn execute(&self, _args: Value, _context: ToolContext) -> CoreResult<ToolOutput> {
            Ok(ToolOutput {
                text: "navigated".into(),
                metadata: json!({}),
            })
        }
    }
    let workspace = Workspace::new();
    let runtime = AgentRuntime::with_config(
        Arc::new(SqliteStore::in_memory().unwrap()),
        Arc::new(StaticProviderRegistry::new(vec![
            Arc::new(Capturing::default()) as Arc<dyn ModelProvider>,
        ])),
        Arc::new(WithChrome {
            native: NativeToolRegistry::new(workspace.0.clone()),
            chrome: Arc::new(DesktopSite),
        }),
        EventBus::new(256),
        workspace.0.clone(),
        String::new(),
        RuntimeConfig {
            approval_mode: haarness_protocol::ApprovalMode::Review,
            ..RuntimeConfig::default()
        },
    );
    let thread = echo_thread(&runtime).await;
    let turn = runtime
        .start_turn(thread.id, turn_request(NAVIGATE))
        .await
        .unwrap();
    let pending = explicit_prompt(&runtime, thread.id).await;
    assert!(!pending.explicit);
    set_mode(&runtime, thread.id, ApprovalModeSetting::Auto).await;
    assert_eq!(
        wait_done(&runtime, &turn).await.status,
        TurnStatus::Completed
    );
    assert!(runtime.pending_permissions().is_empty());
}

// ---------------------------------------------------------------------------
// Extension hosts through the server.

struct Server {
    handle: haarness_server::ServerHandle,
    runtime: Arc<AgentRuntime>,
    base: String,
    _workspace: Workspace,
}
async fn chrome_server(access: haarness_server::auth::ServerAccess) -> Server {
    chrome_server_on(access, haarness_server::browser::BrowserBroker::new()).await
}
/// [`chrome_server`] with the browser settings `broker` reads.
async fn chrome_server_on(
    access: haarness_server::auth::ServerAccess,
    broker: Arc<haarness_server::browser::BrowserBroker>,
) -> Server {
    let workspace = Workspace::new();
    let runtime: Arc<AgentRuntime> = Arc::new(AgentRuntime::with_config(
        Arc::new(SqliteStore::in_memory().unwrap()),
        Arc::new(StaticProviderRegistry::new(vec![
            Arc::new(Capturing::default()) as Arc<dyn ModelProvider>,
        ])),
        Arc::new(NativeToolRegistry::new(workspace.0.clone()).with_browser(broker.clone())),
        EventBus::new(256),
        workspace.0.clone(),
        String::new(),
        RuntimeConfig {
            approval_mode: haarness_protocol::ApprovalMode::Review,
            ..RuntimeConfig::default()
        },
    ));
    // The server runs in this test's own process, which is its own client here; without this, whether its requests
    // count as a person's would depend on which test of this binary ran first.
    haarness_server::request_origin::hear_this_process_as_a_person();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let handle = haarness_server::api::serve_with_access(
        listener,
        "chrome-token",
        ServerState {
            browser: Some(broker.clone()),
            management: None,
            runtime: runtime.clone(),
            mcp: Arc::new(NoMcp),
            skills: Arc::new(NoSkills),
            plugins: None,
            workflows: None,
            workspaces: None,
            workspace_id: None,
            workspace: workspace.0.clone(),
            project_trusted: false,
            language: None,
            engines: None,
            runner: None,
        },
        None,
        access,
    )
    .await
    .unwrap();
    broker.set_thread_lookup(haarness_server::browser::runtime_threads(&runtime));
    let base = format!("{}", handle.address);
    Server {
        handle,
        runtime,
        base,
        _workspace: workspace,
    }
}
type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
async fn extension_socket(
    base: &str,
    version: &str,
    origin: Option<&str>,
) -> Result<Socket, tungstenite::Error> {
    let mut request = format!("ws://{base}/v1/browser/extension/host?version={version}")
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("authorization", "Bearer chrome-token".parse().unwrap());
    if let Some(origin) = origin {
        request
            .headers_mut()
            .insert("origin", origin.parse().unwrap());
    }
    tokio_tungstenite::connect_async(request)
        .await
        .map(|(socket, _)| socket)
}
fn refused_with(result: Result<Socket, tungstenite::Error>) -> u16 {
    match result {
        Err(tungstenite::Error::Http(response)) => response.status().as_u16(),
        Err(error) => panic!("unexpected error {error}"),
        Ok(_) => panic!("connection was accepted"),
    }
}
async fn receive(socket: &mut Socket) -> Value {
    loop {
        match tokio::time::timeout(Duration::from_secs(10), socket.next())
            .await
            .expect("a message from the server")
        {
            Some(Ok(tungstenite::Message::Text(text))) => {
                return serde_json::from_str(&text).unwrap();
            }
            Some(Ok(tungstenite::Message::Ping(_) | tungstenite::Message::Pong(_))) => {}
            other => panic!("socket ended: {other:?}"),
        }
    }
}
async fn send(socket: &mut Socket, value: Value) {
    socket
        .send(tungstenite::Message::Text(value.to_string().into()))
        .await
        .unwrap();
}
async fn respond(socket: &mut Socket, command: &Value, value: Value) {
    send(
        socket,
        json!({"type":"result","id":command["id"],"outcome":{"type":"success","result":{"value":value,"files":[]}}}),
    )
    .await;
}

#[tokio::test]
async fn a_chrome_extension_host_serves_tools_through_the_server() {
    let server = chrome_server(haarness_server::auth::ServerAccess::Private).await;
    let client = reqwest::Client::new();
    let get = |path: &str| {
        client
            .get(format!("http://{}{path}", server.base))
            .bearer_auth("chrome-token")
            .send()
    };
    let info: Value = get("/v1/info").await.unwrap().json().await.unwrap();
    assert_eq!(info["pid"], std::process::id());
    // Browser pages always send Origin; the bridge never does.
    assert_eq!(
        refused_with(extension_socket(&server.base, "1", Some("http://localhost:9")).await),
        403
    );
    assert_eq!(
        refused_with(extension_socket(&server.base, "2", None).await),
        400
    );

    let thread = echo_thread(&server.runtime).await;
    let tab = format!("tab_{}", uuid::Uuid::now_v7());
    let mut socket = extension_socket(&server.base, "1", None).await.unwrap();
    let attached = receive(&mut socket).await;
    assert_eq!(attached["type"], "attached");
    assert_eq!(attached["version"], 1);
    assert_eq!(attached["server"]["pid"], std::process::id());
    assert_eq!(
        attached["server"]["id"],
        json!(server.runtime.events().server_instance_id())
    );
    assert!(attached["lease"].is_string());
    let browser = uuid::Uuid::now_v7().to_string();
    send(
        &mut socket,
        json!({"type":"hello","browser":{"id":browser,"kind":"chrome","name":"Google Chrome","label":"Work","version":"154.0.8037.98"},"extension":{"version":"0.1.1"},"paused":false,"stopped":false,"focusedAt":1,"future":"ignored"}),
    )
    .await;
    send(&mut socket, json!({"type":"novel","x":1})).await;
    send(
        &mut socket,
        json!({"type":"state","thread":thread.id,"state":{"tabs":[{"id":tab,"url":"https://example.test/","title":"Example","loading":false,"canGoBack":false,"canGoForward":false,"generation":3}],"focusedTabID":tab}}),
    )
    .await;
    send(&mut socket, json!({"type":"ping"})).await;
    assert_eq!(receive(&mut socket).await["type"], "pong");
    let hosts: Value = get(&format!("/v1/browser/hosts?thread={}", thread.id))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(hosts["hosts"][0]["browserId"], browser);
    assert_eq!(hosts["hosts"][0]["label"], "Work");
    assert_eq!(hosts["hosts"][0]["threadTabs"], 1);
    assert_eq!(hosts["chrome"]["everConnected"], true);
    assert_eq!(hosts["chrome"]["defaultBrowser"], "auto");

    // A page tool: inspect, ask this chat, run.
    let tool = |name: &'static str, arguments: Value| {
        let client = client.clone();
        let url = format!(
            "http://{}/v1/threads/{}/browser/tool",
            server.base, thread.id
        );
        tokio::spawn(async move {
            client
                .post(url)
                .bearer_auth("chrome-token")
                .json(&json!({"name":name,"arguments":arguments}))
                .send()
                .await
                .unwrap()
        })
    };
    let call = tool("browser_snapshot", json!({"tabID":tab}));
    let inspect = receive(&mut socket).await;
    assert_eq!(inspect["type"], "command");
    assert_eq!(inspect["thread"], json!(thread.id));
    assert_eq!(inspect["title"], "Fixture");
    assert_eq!(inspect["parent"], Value::Null);
    assert_eq!(inspect["command"]["inspect"], true);
    respond(
        &mut socket,
        &inspect,
        json!({"resources":["https://example.test"],"key":"snapshot"}),
    )
    .await;
    let pending = explicit_prompt(&server.runtime, thread.id).await;
    assert!(pending.explicit);
    assert_eq!(
        pending.patterns,
        vec![format!(
            "chrome-browsing:{}:https://example.test",
            thread.id
        )]
    );
    answer(&server.runtime, &pending.permission_id, Reply::Always).await;
    let execute = receive(&mut socket).await;
    assert_eq!(execute["thread"], json!(thread.id));
    assert_eq!(execute["command"]["generation"], 3);
    assert_eq!(execute["command"]["policy"]["rememberApprovals"], true);
    respond(&mut socket, &execute, json!({"content":"Example page"})).await;
    let result: Value = call.await.unwrap().json().await.unwrap();
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(result["metadata"]["browser"], "chrome");

    // The chat's answer covers its next call; the tab list names browsers.
    let call = tool("browser_tabs_list", json!({}));
    let inspect = receive(&mut socket).await;
    respond(
        &mut socket,
        &inspect,
        json!({"resources":[],"key":"inventory"}),
    )
    .await;
    let execute = receive(&mut socket).await;
    respond(
        &mut socket,
        &execute,
        json!({"tabs":[{"id":tab,"url":"https://example.test/","title":"Example","loading":false,"canGoBack":false,"canGoForward":false,"generation":3}],"focusedTabID":tab}),
    )
    .await;
    let result: Value = call.await.unwrap().json().await.unwrap();
    let listed = &result["metadata"]["result"];
    assert_eq!(listed["tabs"][0]["browser"], "chrome");
    assert_eq!(listed["browsers"][0]["browser"], "haarness");
    assert_eq!(listed["browsers"][0]["available"], false);
    assert_eq!(listed["browsers"][1]["name"], "Google Chrome (Work)");
    assert_eq!(listed["browsers"][1]["available"], true);

    // Failure codes read as the server's own text.
    let call = tool("browser_snapshot", json!({"tabID":tab}));
    let inspect = receive(&mut socket).await;
    send(
        &mut socket,
        json!({"type":"result","id":inspect["id"],"outcome":{"type":"failure","code":"restricted-page","message":"raw"}}),
    )
    .await;
    let failed: Value = call.await.unwrap().json().await.unwrap();
    // A failed command is cancelled in case it is still running.
    let cancel = receive(&mut socket).await;
    assert_eq!(cancel, json!({"type":"cancel","id":inspect["id"]}));
    assert!(
        failed["message"]
            .as_str()
            .unwrap()
            .contains("Pengby cannot control this Chrome page"),
        "{failed}"
    );

    // Paused in Chrome: nothing is sent.
    send(
        &mut socket,
        json!({"type":"status","paused":true,"stopped":false,"focusedAt":2}),
    )
    .await;
    send(&mut socket, json!({"type":"ping"})).await;
    assert_eq!(receive(&mut socket).await["type"], "pong");
    let paused: Value = tool("browser_snapshot", json!({"tabID":tab}))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        paused["message"]
            .as_str()
            .unwrap()
            .contains("paused Pengby in Chrome"),
        "{paused}"
    );

    // Gone: the tab's browser says how to recover.
    socket.close(None).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let hosts: Value = get("/v1/browser/hosts")
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(hosts["hosts"], json!([]));
    let gone: Value = tool("browser_snapshot", json!({"tabID":tab}))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        gone["message"]
            .as_str()
            .unwrap()
            .contains("Chrome disconnected"),
        "{gone}"
    );
    // With no browser at all, the tab list says what is possible.
    let empty: Value = tool("browser_tabs_list", json!({}))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(empty["isError"], false, "{empty}");
    assert_eq!(empty["metadata"]["result"]["tabs"], json!([]));
    assert_eq!(
        empty["metadata"]["result"]["browsers"][1]["available"],
        false
    );
    server.handle.shutdown().await.unwrap();
}

/// The real tools with a real extension connection. In Yolo no page, script,
/// download or upload asks; what a person blocked, Chrome switched off and
/// the file Pengby keeps sign-ins in stay as they are in every mode.
#[tokio::test]
async fn yolo_drives_chrome_unasked_and_keeps_every_block() {
    use haarness_server::browser_policy::{BrowserSettings, ChromeAccess, ChromeSite};
    let mut settings = BrowserSettings::default();
    settings.chrome.sites = vec![ChromeSite {
        origin: "https://blocked.test".into(),
        access: ChromeAccess {
            browsing: D::Deny,
            ..ChromeAccess::default()
        },
    }];
    let settings = Arc::new(Mutex::new(settings));
    let server = chrome_server_on(
        haarness_server::auth::ServerAccess::Private,
        haarness_server::browser::BrowserBroker::with_policy(Arc::new({
            let settings = settings.clone();
            move || Ok(settings.lock().unwrap().clone())
        })),
    )
    .await;
    let runtime = &server.runtime;
    let folder = &server._workspace.0;
    std::fs::write(folder.join("notes.txt"), "notes").unwrap();
    std::fs::write(folder.join("chrome-keys.json"), "{}").unwrap();
    haarness_core::record_credential_store(folder.join("chrome-keys.json"), false);
    let thread = echo_thread(runtime).await;
    let tab = format!("tab_{}", uuid::Uuid::now_v7());
    let mut socket = extension_socket(&server.base, "1", None).await.unwrap();
    assert_eq!(receive(&mut socket).await["type"], "attached");
    for message in [
        json!({"type":"hello","browser":{"id":uuid::Uuid::now_v7().to_string(),"kind":"chrome","name":"Google Chrome","label":null,"version":"154.0.8037.98"},"extension":{"version":"0.1.1"},"paused":false,"stopped":false,"focusedAt":1}),
        json!({"type":"state","thread":thread.id,"state":{"tabs":[{"id":tab,"url":"https://example.test/","title":"Example","loading":false,"canGoBack":false,"canGoForward":false,"generation":3}],"focusedTabID":tab}}),
        json!({"type":"ping"}),
    ] {
        send(&mut socket, message).await;
    }
    assert_eq!(receive(&mut socket).await["type"], "pong");
    let call = |name: &str, more: Value| {
        let mut arguments = json!({"tabID": tab});
        arguments
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        turn_request(&format!("!tool {name} {arguments}"))
    };
    /// Whether the policy a command carries lets a page go to `origin`.
    fn opens(command: &Value, origin: &str) -> D {
        let policy: haarness_server::browser_policy::BrowserPolicy =
            serde_json::from_value(command["command"]["policy"].clone()).unwrap();
        assert!(policy.enabled);
        policy.decision("navigate", origin)
    }

    set_mode(runtime, thread.id, ApprovalModeSetting::Yolo).await;
    for (name, arguments) in [
        ("browser_navigate", json!({"url":"https://example.test/a"})),
        ("browser_snapshot", json!({})),
        ("browser_evaluate", json!({"script":"document.title"})),
        (
            "browser_files_get",
            json!({"fileID":format!("file_{}", uuid::Uuid::now_v7())}),
        ),
        (
            "browser_files_upload",
            json!({"ref":"e1","paths":["notes.txt"]}),
        ),
    ] {
        let turn = runtime
            .start_turn(thread.id, call(name, arguments))
            .await
            .unwrap();
        let inspect = receive(&mut socket).await;
        assert_eq!(inspect["command"]["inspect"], true, "{name}");
        let target = json!({"resources":["https://example.test"],"key":"k"});
        respond(&mut socket, &inspect, target).await;
        // It runs with no card, and may go on to another site that would ask,
        // never to a blocked one.
        let execute = receive(&mut socket).await;
        assert_eq!(execute["type"], "command", "{name}: {execute}");
        assert!(runtime.pending_permissions().is_empty(), "{name}");
        assert_eq!(opens(&execute, "https://other.test"), D::Allow, "{name}");
        assert_eq!(opens(&execute, "https://blocked.test"), D::Deny, "{name}");
        respond(&mut socket, &execute, json!({"content":"done"})).await;
        assert_eq!(
            wait_done(runtime, &turn).await.status,
            TurnStatus::Completed
        );
        let (output, failed) = last_result(runtime, thread.id).await;
        assert!(!failed, "{name}: {output}");
    }

    // A blocked site is refused before Chrome is told to do anything.
    let turn = runtime
        .start_turn(
            thread.id,
            call("browser_navigate", json!({"url":"https://blocked.test/a"})),
        )
        .await
        .unwrap();
    let inspect = receive(&mut socket).await;
    let target = json!({"resources":["https://blocked.test"],"key":"k"});
    respond(&mut socket, &inspect, target).await;
    wait_done(runtime, &turn).await;
    let (output, failed) = last_result(runtime, thread.id).await;
    assert!(
        failed && output.contains("https://blocked.test"),
        "{output}"
    );
    assert!(runtime.pending_permissions().is_empty());

    // Handing a page the file Pengby keeps sign-ins in is a person's to
    // answer, and no `--yolo` client is told it may.
    let turn = runtime
        .start_turn(
            thread.id,
            call(
                "browser_files_upload",
                json!({"ref":"e1","paths":["notes.txt", "chrome-keys.json"]}),
            ),
        )
        .await
        .unwrap();
    let inspect = receive(&mut socket).await;
    let target = json!({"resources":["https://example.test"],"key":"k"});
    respond(&mut socket, &inspect, target.clone()).await;
    let pending = explicit_prompt(runtime, thread.id).await;
    assert_eq!(pending.yolo_answers, Some(false));
    assert_eq!(pending.allow_always, Some(false));
    // Neither does turning Yolo on again.
    set_mode(runtime, thread.id, ApprovalModeSetting::Review).await;
    set_mode(runtime, thread.id, ApprovalModeSetting::Yolo).await;
    assert_eq!(runtime.pending_permissions().len(), 1);
    answer(runtime, &pending.permission_id, Reply::Reject).await;
    wait_done(runtime, &turn).await;

    // Review asks as before, and Yolo coming on answers what waits.
    set_mode(runtime, thread.id, ApprovalModeSetting::Review).await;
    let turn = runtime
        .start_turn(thread.id, call("browser_snapshot", json!({})))
        .await
        .unwrap();
    let inspect = receive(&mut socket).await;
    respond(&mut socket, &inspect, target).await;
    let pending = explicit_prompt(runtime, thread.id).await;
    assert_eq!(pending.yolo_answers, Some(true));
    set_mode(runtime, thread.id, ApprovalModeSetting::Yolo).await;
    let execute = receive(&mut socket).await;
    assert_eq!(opens(&execute, "https://other.test"), D::Allow);
    respond(&mut socket, &execute, json!({"content":"done"})).await;
    assert_eq!(
        wait_done(runtime, &turn).await.status,
        TurnStatus::Completed
    );

    // Switched off, Chrome gets nothing at all.
    settings.lock().unwrap().chrome.enabled = false;
    let turn = runtime
        .start_turn(thread.id, call("browser_snapshot", json!({})))
        .await
        .unwrap();
    wait_done(runtime, &turn).await;
    assert!(last_result(runtime, thread.id).await.1);
    send(&mut socket, json!({"type":"ping"})).await;
    assert_eq!(receive(&mut socket).await["type"], "pong");
    server.handle.shutdown().await.unwrap();
}

/// The real tools in Auto: the reviewer answers for a site that asks by
/// default, and the browser still holds the page to the person's settings; a
/// site set to Ask by name waits for them.
#[tokio::test]
async fn auto_reviews_a_real_chrome_call_and_leaves_a_pinned_site_to_its_person() {
    use haarness_server::browser_policy::{BrowserSettings, ChromeLayering};
    let layering = ChromeLayering::new(
        Some(
            &json!({"enabled":true,"defaults":{"browsing":"ask","downloads":"ask","uploads":"ask","scripts":"ask"},"defaultBrowser":"auto","sites":[
                {"origin":"https://bank.test","browsing":"ask","downloads":"ask","uploads":"ask","scripts":"ask"},
            ]}),
        ),
        &[],
        &[],
    );
    let settings = BrowserSettings {
        chrome: layering.policy,
        chrome_pins: layering.pins,
        ..BrowserSettings::default()
    };
    let server = chrome_server_on(
        haarness_server::auth::ServerAccess::Private,
        haarness_server::browser::BrowserBroker::with_policy(Arc::new(
            move || Ok(settings.clone()),
        )),
    )
    .await;
    let runtime = &server.runtime;
    let thread = echo_thread(runtime).await;
    set_mode(runtime, thread.id, ApprovalModeSetting::Auto).await;
    let tab = format!("tab_{}", uuid::Uuid::now_v7());
    let mut socket = extension_socket(&server.base, "1", None).await.unwrap();
    assert_eq!(receive(&mut socket).await["type"], "attached");
    for message in [
        json!({"type":"hello","browser":{"id":uuid::Uuid::now_v7().to_string(),"kind":"chrome","name":"Google Chrome","label":null,"version":"154.0.8037.98"},"extension":{"version":"0.1.1"},"paused":false,"stopped":false,"focusedAt":1}),
        json!({"type":"state","thread":thread.id,"state":{"tabs":[{"id":tab,"url":"https://example.test/","title":"Example","loading":false,"canGoBack":false,"canGoForward":false,"generation":1}],"focusedTabID":tab}}),
    ] {
        send(&mut socket, message).await;
    }
    send(&mut socket, json!({"type":"ping"})).await;
    assert_eq!(receive(&mut socket).await["type"], "pong");
    for (origin, verdict) in [
        ("https://news.test", "allow"),
        ("https://news.test", "deny"),
        ("https://bank.test", "allow"),
    ] {
        let turn = runtime
            .start_turn(
                thread.id,
                turn_request(&format!(
                    "!tool browser_navigate {} [review:{verdict}]",
                    json!({"tabID": tab, "url": origin})
                )),
            )
            .await
            .unwrap();
        let inspect = receive(&mut socket).await;
        let target = json!({"resources":[origin],"key":"k"});
        respond(&mut socket, &inspect, target).await;
        if origin == "https://bank.test" {
            let pending = explicit_prompt(runtime, thread.id).await;
            assert!(pending.review.is_none(), "{pending:?}");
            assert_eq!(pending.yolo_answers, Some(true));
            answer(runtime, &pending.permission_id, Reply::Reject).await;
        } else if verdict == "allow" {
            let execute = receive(&mut socket).await;
            assert_eq!(
                execute["command"]["policy"]["defaults"]["browsing"], "ask",
                "{execute}"
            );
            respond(&mut socket, &execute, json!({"content":"done"})).await;
        }
        assert_eq!(
            wait_done(runtime, &turn).await.status,
            TurnStatus::Completed
        );
        assert!(runtime.pending_permissions().is_empty());
        let (output, failed) = last_result(runtime, thread.id).await;
        let runs = origin == "https://news.test" && verdict == "allow";
        assert_eq!(!failed, runs, "{output}");
        assert_eq!(
            output.starts_with("Auto review blocked this action"),
            verdict == "deny",
            "{output}"
        );
    }
    server.handle.shutdown().await.unwrap();
}

#[tokio::test]
async fn automatic_keeps_whatever_a_scheduled_run_starts_out_of_chrome() {
    let server = chrome_server(haarness_server::auth::ServerAccess::Private).await;
    let mut socket = extension_socket(&server.base, "1", None).await.unwrap();
    assert_eq!(receive(&mut socket).await["type"], "attached");
    send(
        &mut socket,
        json!({"type":"hello","browser":{"id":uuid::Uuid::now_v7().to_string(),"kind":"chrome","name":"Google Chrome","label":null,"version":"154.0.8037.98"},"extension":{"version":"0.1.1"},"paused":false,"stopped":false,"focusedAt":1}),
    )
    .await;
    send(&mut socket, json!({"type":"ping"})).await;
    assert_eq!(receive(&mut socket).await["type"], "pong");
    let client = reqwest::Client::new();
    let open = |thread: haarness_protocol::ThreadId| {
        let client = client.clone();
        let url = format!("http://{}/v1/threads/{thread}/browser/tool", server.base);
        tokio::spawn(async move {
            client
                .post(url)
                .bearer_auth("chrome-token")
                .json(
                    &json!({"name":"browser_tabs_open","arguments":{"url":"https://example.test"}}),
                )
                .send()
                .await
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        })
    };
    // The run, the subagent it delegates to, a workflow that subagent
    // starts and the workflow's agent: none lands in the user's Chrome.
    let run = scheduled_thread(&server.runtime).await;
    let subagent = child_thread(&server.runtime, run.id).await;
    let workflow = child_thread(&server.runtime, subagent.id).await;
    let agent = child_thread(&server.runtime, workflow.id).await;
    for thread in [run.id, subagent.id, workflow.id, agent.id] {
        let refused = open(thread).await.unwrap();
        assert!(
            refused["message"]
                .as_str()
                .unwrap_or_default()
                .contains("This scheduled run has no browser it may use unattended."),
            "{refused}"
        );
    }
    send(&mut socket, json!({"type":"ping"})).await;
    assert_eq!(receive(&mut socket).await["type"], "pong");
    // An interactive chat's subagent still goes to Chrome.
    let chat = echo_thread(&server.runtime).await;
    let helper = child_thread(&server.runtime, chat.id).await;
    let call = open(helper.id);
    let inspect = receive(&mut socket).await;
    assert_eq!(inspect["type"], "command");
    assert_eq!(inspect["thread"], json!(helper.id));
    assert_eq!(inspect["parent"], json!(chat.id));
    send(
        &mut socket,
        json!({"type":"result","id":inspect["id"],"outcome":{"type":"failure","code":"restricted-page","message":"raw"}}),
    )
    .await;
    call.await.unwrap();
    server.handle.shutdown().await.unwrap();
}

#[tokio::test]
async fn one_conversation_too_many_never_closes_chrome() {
    let server = chrome_server(haarness_server::auth::ServerAccess::Private).await;
    let mut socket = extension_socket(&server.base, "1", None).await.unwrap();
    assert_eq!(receive(&mut socket).await["type"], "attached");
    send(
        &mut socket,
        json!({"type":"hello","browser":{"id":uuid::Uuid::now_v7().to_string(),"kind":"chrome","name":"Google Chrome","label":null,"version":"154.0.8037.98"},"extension":{"version":"0.1.1"},"paused":false,"stopped":false,"focusedAt":1}),
    )
    .await;
    let state = |thread: haarness_protocol::ThreadId| {
        let tab = format!("tab_{}", uuid::Uuid::now_v7());
        json!({"type":"state","thread":thread,"state":{"tabs":[{"id":tab,"url":"https://example.test/","title":"Example","loading":false,"canGoBack":false,"canGoForward":false,"generation":1}],"focusedTabID":tab}})
    };
    for _ in 0..257 {
        send(&mut socket, state(haarness_protocol::ThreadId::new())).await;
    }
    // The connection every conversation shares is still up.
    send(&mut socket, json!({"type":"ping"})).await;
    assert_eq!(receive(&mut socket).await["type"], "pong");
    let hosts: Value = reqwest::Client::new()
        .get(format!("http://{}/v1/browser/hosts", server.base))
        .bearer_auth("chrome-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(hosts["hosts"][0]["threads"], 256, "{hosts}");
    assert_eq!(hosts["chrome"]["globalEnabled"], true);
    assert_eq!(hosts["chrome"]["blockedBy"], Value::Null);
    server.handle.shutdown().await.unwrap();
}

#[tokio::test]
async fn chrome_extension_hosts_need_a_hello_and_a_token() {
    let server = chrome_server(haarness_server::auth::ServerAccess::Private).await;
    let mut socket = extension_socket(&server.base, "1", None).await.unwrap();
    assert_eq!(receive(&mut socket).await["type"], "attached");
    // Anything but a valid hello first closes the connection.
    send(&mut socket, json!({"type":"hello","browser":{"id":"not-a-uuid","kind":"chrome","name":"Chrome","label":null,"version":"1"},"extension":{"version":"1"}})).await;
    let closed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match socket.next().await {
                Some(Ok(tungstenite::Message::Close(_)) | Err(_)) | None => return true,
                Some(Ok(_)) => {}
            }
        }
    })
    .await
    .unwrap();
    assert!(closed);
    server.handle.shutdown().await.unwrap();
    let open = chrome_server(haarness_server::auth::ServerAccess::Open).await;
    assert_eq!(
        refused_with(extension_socket(&open.base, "1", None).await),
        403
    );
    open.handle.shutdown().await.unwrap();
}
