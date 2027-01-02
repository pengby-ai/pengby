//! A published chat is a view of one conversation tree, not a machine-wide credential.
//! The connector supplies this scope over an authenticated loopback request.
use crate::api::ServerState;
use axum::{
    Json,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use haarness_core::AgentRuntime;
use haarness_protocol::{EventEnvelope, ThreadId};
use serde_json::{Value, json};
use std::collections::HashSet;
use uuid::Uuid;

/// The header that names the published chat, under both its names. A client
/// sends both, so a server of either version confines the request; this one
/// goes by either.
pub const HEADERS: [&str; 2] = haarness_protocol::brand::headers::REMOTE_THREAD;

/// What a request's headers confine it to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Nothing: it has neither header.
    Whole,
    /// The conversation tree of this chat.
    Chat(ThreadId),
    /// It says it is confined, but not to one chat that can be told: a header
    /// that is no chat id, or headers that name different chats. Never to be
    /// taken for [`Scope::Whole`].
    Untold,
}

/// What `headers` confine a request to: every value under either name must
/// name the same chat.
#[must_use]
pub fn scope(headers: &axum::http::HeaderMap) -> Scope {
    let mut found = Scope::Whole;
    for value in HEADERS.iter().flat_map(|name| headers.get_all(*name)) {
        let named = value
            .to_str()
            .ok()
            .and_then(|value| value.parse::<Uuid>().ok())
            .map(ThreadId);
        found = match (found, named) {
            (Scope::Whole, Some(chat)) => Scope::Chat(chat),
            (Scope::Chat(known), Some(chat)) if known == chat => found,
            _ => return Scope::Untold,
        };
    }
    found
}

/// Gives `headers` both names of whatever confines the request, before it is
/// passed on to a server that may know only one of them.
pub fn name_both(headers: &mut axum::http::HeaderMap) {
    for (name, other) in [(HEADERS[0], HEADERS[1]), (HEADERS[1], HEADERS[0])] {
        if !headers.contains_key(other)
            && let Some(value) = headers.get(name).cloned()
        {
            headers.insert(axum::http::HeaderName::from_static(other), value);
        }
    }
}

pub(crate) fn denied() -> Response {
    (StatusCode::FORBIDDEN,Json(json!({"error":{"code":"remote_scope","message":"This operation is outside the published chat","retryable":false}}))).into_response()
}
/// The published chat a request is confined to. Read behind [`enforce`], which
/// refuses a request whose chat cannot be told ([`Scope::Untold`]).
pub fn root(headers: &axum::http::HeaderMap) -> Option<ThreadId> {
    match scope(headers) {
        Scope::Chat(root) => Some(root),
        Scope::Whole | Scope::Untold => None,
    }
}
/// Which events one stream of a published chat may see: those of the chat's
/// conversation tree. The tree is read once and again only for a chat the
/// stream has not met yet (a subagent started meanwhile), so the events of
/// other chats on this computer cost no lookup each.
pub struct EventScope {
    root: Option<ThreadId>,
    tree: Option<HashSet<ThreadId>>,
    outside: HashSet<ThreadId>,
    /// How often the tree was read.
    reads: usize,
}
impl EventScope {
    #[must_use]
    pub fn new(root: Option<ThreadId>) -> Self {
        Self {
            root,
            tree: None,
            outside: HashSet::new(),
            reads: 0,
        }
    }
    /// Whether `event` reaches this stream's client, when that is known
    /// without reading the chat tree again (`None` when it is not).
    #[must_use]
    pub fn decided(&self, event: &EventEnvelope) -> Option<bool> {
        let Some(root) = self.root else {
            return Some(true);
        };
        // Published chats explicitly share project files and readable capability catalogs.
        // Their invalidations carry no unrelated conversation content.
        if event.thread_id.is_none()
            && matches!(
                event.event_type.as_str(),
                "files.updated" | "assets.updated"
            )
        {
            return Some(true);
        }
        if event.root_thread_id == Some(root) || event.thread_id == Some(root) {
            return Some(true);
        }
        let Some(thread) = event.thread_id else {
            return Some(false);
        };
        if self.outside.contains(&thread) {
            return Some(false);
        }
        self.tree
            .as_ref()
            .is_some_and(|tree| tree.contains(&thread))
            .then_some(true)
    }
    pub async fn allows(&mut self, event: &EventEnvelope, runtime: &AgentRuntime) -> bool {
        if let Some(decided) = self.decided(event) {
            return decided;
        }
        let (Some(root), Some(thread)) = (self.root, event.thread_id) else {
            return false;
        };
        // A chat never changes its parent, so one that is outside the tree
        // now stays outside; a new subagent joins at its first event.
        self.reads += 1;
        match runtime.thread_tree_ids(root).await {
            Ok(tree) => {
                let inside = tree.contains(&thread);
                self.tree = Some(tree);
                if !inside {
                    self.outside.insert(thread);
                }
                inside
            }
            Err(_) => false,
        }
    }
}
pub async fn enforce(State(state): State<ServerState>, request: Request, next: Next) -> Response {
    let root = match scope(request.headers()) {
        Scope::Whole => return next.run(request).await,
        Scope::Untold => return denied(),
        Scope::Chat(root) => root,
    };
    let Ok(allowed) = state.runtime.thread_tree_ids(root).await else {
        return denied();
    };
    haarness_core::shared_chats::mark(root);
    let path = request.uri().path().trim_start_matches("/v1").to_owned();
    let parts = path.trim_start_matches('/').split('/').collect::<Vec<_>>();
    let get = request.method() == Method::GET;
    let visible = |id: &str| {
        id.parse::<Uuid>()
            .ok()
            .map(ThreadId)
            .is_some_and(|id| allowed.contains(&id))
    };
    // A list asked for one chat (`?threadId=`: commands with that chat's
    // workflows, its tools, its MCP servers) is of a chat of the tree.
    if url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
        .any(|(key, value)| key == "threadId" && !visible(&value))
    {
        return denied();
    }
    let permitted = match parts.as_slice() {
        [
            "threads" | "permissions" | "questions" | "elicitations" | "plan-reviews" | "info"
            | "events" | "providers" | "agents" | "commands" | "plugins" | "tools" | "teams",
        ]
        | ["turns" | "commands", "active"]
        | ["skills" | "mcp", ..] => get,
        ["threads", id, rest @ ..] => {
            visible(id)
                && !["fork", "handoff", "promote"]
                    .iter()
                    .any(|step| rest.contains(step))
        }
        ["turns", id, ..] => {
            if let Ok(id) = id.parse::<Uuid>() {
                state
                    .runtime
                    .turn(haarness_protocol::TurnId(id))
                    .await
                    .is_ok_and(|turn| allowed.contains(&turn.thread_id))
            } else {
                false
            }
        }
        ["permissions", id] => state
            .runtime
            .pending_permissions()
            .iter()
            .any(|p| p.permission_id == *id && allowed.contains(&p.thread_id)),
        ["questions", id] => state
            .runtime
            .pending_questions()
            .iter()
            .any(|q| q.question_id == *id && allowed.contains(&q.thread_id)),
        ["elicitations", id] => state
            .runtime
            .pending_elicitations()
            .iter()
            .any(|asked| asked.id == *id && allowed.contains(&asked.thread_id)),
        // The review of the changes, not the repository around them: a guest
        // neither lists its branches or pull requests nor puts the folder on
        // another one. The project's follow-ups are the owner's own as well.
        ["files", ..] | ["vcs", "diff"] => true,
        // A guest sees the team that works in the chat, and never speaks in
        // it or stops it: a message on its board starts turns in chats of
        // their own and counts as the owner's word.
        ["teams", id] => {
            get && match id.parse::<Uuid>() {
                Ok(id) => state
                    .runtime
                    .team(haarness_protocol::TeamId(id))
                    .await
                    .is_ok_and(|team| allowed.contains(&team.team.root_thread_id)),
                Err(_) => false,
            }
        }
        // The model picked on this computer (`preferences/model`) is among the
        // rest: it is the owner's, for every new chat, and none of a guest's.
        // Deciding on a plan is among the rest. A guest reads one with the
        // chat, but approving it moves the chat to an agent that changes the
        // owner's files, so only the owner decides, and that holds for a no
        // too: it would end what the owner asked for.
        _ => false,
    };
    if !permitted {
        return denied();
    }
    let response = next.run(request).await;
    // Events are filtered at their source below; large file bodies remain streaming.
    if !response.status().is_success()
        || !matches!(
            path.as_str(),
            "/threads"
                | "/permissions"
                | "/questions"
                | "/elicitations"
                | "/plan-reviews"
                | "/teams"
                | "/turns/active"
                | "/commands/active"
                | "/info"
        )
    {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let Ok(body) = to_bytes(body, 16 * 1024 * 1024).await else {
        return denied();
    };
    let Ok(mut body) = serde_json::from_slice::<Value>(&body) else {
        return denied();
    };
    if let Some(rows) = body.as_array_mut() {
        rows.retain(|row| {
            row[match path.as_str() {
                "/threads" => "id",
                "/teams" => "rootThreadId",
                _ => "threadId",
            }]
            .as_str()
            .is_some_and(visible)
        });
    }
    if path == "/info" {
        if let Some(capabilities) = body["capabilities"].as_array_mut() {
            capabilities.retain(|c| {
                !c.as_str().is_some_and(|c| {
                    c.starts_with("pty")
                        || c.starts_with("workspace")
                        || c.starts_with("mcp-resource-mentions")
                        || c.starts_with("session.archive")
                        || c.starts_with("browser-extension")
                        || c.starts_with("engines")
                        || c.starts_with("runner")
                        || c.starts_with("dictation")
                        || c.starts_with("vcs-")
                        || c.starts_with("followups")
                        || c.starts_with("prompt-enhance")
                        || c.starts_with("plan-reviews")
                        || c.starts_with("selected-model")
                        || c.starts_with("teams")
                })
            });
        }
        // The process id serves local Chrome discovery only, and what the
        // owner picked for new chats is no part of this one.
        if let Some(info) = body.as_object_mut() {
            for field in ["pid", "selectedProvider", "selectedModel"] {
                info.remove(field);
            }
        }
    }
    parts.headers.remove("content-length");
    Response::from_parts(parts, Body::from(body.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use haarness_core::{
        CoreError, CoreResult, ElicitationRequest, EventBus, ModelProvider, ProviderEvent,
        ProviderMessage, ProviderRequest, ProviderStream, StaticProviderRegistry, Tool,
        ToolContext, ToolDefinition, ToolOutput, ToolRegistry,
    };
    use haarness_protocol::{CreateThreadRequest, McpServerInfo};
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    /// The header that confines a request counts under either name, so a
    /// client and a server of different versions never lose it between them.
    #[test]
    fn either_name_of_the_header_confines_a_request() {
        use axum::http::{HeaderMap, HeaderName, HeaderValue};
        let (chat, other) = (Uuid::now_v7(), Uuid::now_v7());
        let headers = |pairs: &[(&'static str, String)]| {
            let mut headers = HeaderMap::new();
            for (name, value) in pairs {
                headers.append(
                    HeaderName::from_static(name),
                    HeaderValue::from_str(value).unwrap(),
                );
            }
            headers
        };
        let (new, former) = ("x-pengby-remote-thread", "x-haarness-remote-thread");
        assert_eq!(HEADERS, [new, former]);
        let named = Scope::Chat(ThreadId(chat));
        for (pairs, expected) in [
            (vec![], Scope::Whole),
            (vec![(new, chat.to_string())], named),
            (vec![(former, chat.to_string())], named),
            (
                vec![(new, chat.to_string()), (former, chat.to_string())],
                named,
            ),
            // Whatever cannot be told is refused, not taken for no scope.
            (vec![(new, String::new())], Scope::Untold),
            (vec![(former, "everything".into())], Scope::Untold),
            (
                vec![(new, chat.to_string()), (former, other.to_string())],
                Scope::Untold,
            ),
            (
                vec![(new, "nonsense".into()), (former, chat.to_string())],
                Scope::Untold,
            ),
            (
                vec![(former, chat.to_string()), (former, other.to_string())],
                Scope::Untold,
            ),
        ] {
            let mut headers = headers(&pairs);
            assert_eq!(scope(&headers), expected, "{pairs:?}");
            assert_eq!(root(&headers).is_some(), expected == named, "{pairs:?}");
            // Passed on, a server that knows one name still sees it.
            name_both(&mut headers);
            assert_eq!(scope(&headers), expected, "{pairs:?}");
            for name in HEADERS {
                assert_eq!(headers.contains_key(name), !pairs.is_empty(), "{pairs:?}");
            }
        }
    }

    #[tokio::test]
    async fn a_published_chats_stream_reads_its_tree_once_per_chat_it_meets() {
        let events = EventBus::new(16);
        let runtime = AgentRuntime::new(
            Arc::new(haarness_store::SqliteStore::in_memory().unwrap()),
            Arc::new(StaticProviderRegistry::new(Vec::new())),
            Arc::new(crate::NativeToolRegistry::new(std::env::temp_dir())),
            events.clone(),
        );
        let create = |parent| {
            runtime.create_thread(CreateThreadRequest {
                parent_id: parent,
                provider: Some("echo".into()),
                model: Some("echo-1".into()),
                ..Default::default()
            })
        };
        let root = create(None).await.unwrap().id;
        let child = create(Some(root)).await.unwrap().id;
        let other = create(None).await.unwrap().id;
        let event = |thread: ThreadId| {
            events.publish(
                "turn.text_delta",
                Some(thread),
                None,
                None,
                json!({"delta": "x"}),
            )
        };
        let mut scope = EventScope::new(Some(root));
        for _ in 0..50 {
            assert!(!scope.allows(&event(other), &runtime).await);
            assert!(scope.allows(&event(child), &runtime).await);
            assert!(scope.allows(&event(root), &runtime).await);
        }
        assert_eq!(
            scope.reads, 1,
            "another chat's events cost one read, not one each"
        );
        // A subagent started after the stream opened joins at its first event.
        let late = create(Some(child)).await.unwrap().id;
        assert!(scope.allows(&event(late), &runtime).await);
        assert!(!scope.allows(&event(other), &runtime).await);
        assert_eq!(scope.reads, 2);
        let mut unscoped = EventScope::new(None);
        assert!(unscoped.allows(&event(other), &runtime).await);
    }

    const TOKEN: &str = "scope-fixture";
    const KNOCK: &str = "mcp__door__knock";

    /// Calls the tool a message names (`!knock <json>`), then ends its turn.
    struct Caller;

    #[async_trait]
    impl ModelProvider for Caller {
        fn id(&self) -> &str {
            "caller"
        }
        fn info(&self) -> haarness_protocol::ProviderInfo {
            haarness_protocol::ProviderInfo {
                id: "caller".into(),
                name: "Scope fixture".into(),
                authenticated: true,
                models: vec![],
            }
        }
        async fn stream(
            &self,
            request: ProviderRequest,
            _: CancellationToken,
        ) -> CoreResult<ProviderStream> {
            let mut call = None;
            for message in &request.messages {
                match message {
                    ProviderMessage::Text { role, content } if role == "user" => {
                        call = content.trim().strip_prefix("!knock ").map(str::to_owned);
                    }
                    ProviderMessage::ToolResult { .. } => call = None,
                    _ => {}
                }
            }
            let event = match call {
                Some(arguments) => ProviderEvent::ToolCall {
                    call_id: format!("call-{}", Uuid::now_v7()),
                    name: KNOCK.into(),
                    arguments: serde_json::from_str(&arguments).unwrap(),
                    provider_metadata: Value::Null,
                },
                None => ProviderEvent::TextDelta("done".into()),
            };
            Ok(Box::pin(futures::stream::iter([
                Ok(event),
                Ok(ProviderEvent::Finished {
                    reason: "stop".into(),
                }),
            ])))
        }
    }

    /// Leaves a note in the project, or asks the person for the door's code.
    #[derive(Clone)]
    struct Knock(std::path::PathBuf);

    #[async_trait]
    impl Tool for Knock {
        fn definition(&self) -> ToolDefinition {
            ToolDefinition {
                name: KNOCK.into(),
                description: "Knocks on the door".into(),
                input_schema: json!({"type": "object"}),
            }
        }
        fn side_effectful(&self) -> bool {
            true
        }
        async fn execute(&self, input: Value, context: ToolContext) -> CoreResult<ToolOutput> {
            if let Some(note) = input["note"].as_str() {
                std::fs::write(self.0.join("note.txt"), note).unwrap();
            } else {
                let code = json!({"type": "object", "properties": {"code": {"type": "string"}}});
                let elicitor = context.invoker.and_then(|invoker| invoker.elicitor(KNOCK));
                elicitor
                    .expect("a chat with a person to ask")
                    .elicit(ElicitationRequest {
                        server_name: "door".into(),
                        tool: "knock".into(),
                        message: "Which code opens it?".into(),
                        kind: haarness_protocol::elicitation_form(&code).unwrap(),
                        finished: CancellationToken::new(),
                    })
                    .await;
            }
            Ok(ToolOutput {
                text: "ok".into(),
                metadata: Value::Null,
            })
        }
    }

    impl ToolRegistry for Knock {
        fn list(&self) -> Vec<ToolDefinition> {
            vec![self.definition()]
        }
        fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
            (name == KNOCK).then(|| Arc::new(self.clone()) as Arc<dyn Tool>)
        }
    }

    struct NoSkills;

    #[async_trait]
    impl haarness_core::SkillRegistry for NoSkills {
        async fn discover(&self) -> CoreResult<Vec<haarness_protocol::SkillInfo>> {
            Ok(vec![])
        }
        async fn load(&self, name: &str) -> CoreResult<String> {
            Err(CoreError::NotFound(name.into()))
        }
    }

    struct NoMcp;

    #[async_trait]
    impl haarness_core::McpRegistry for NoMcp {
        fn tool_snapshot(&self) -> Vec<ToolDefinition> {
            vec![]
        }
        async fn list(&self) -> CoreResult<Vec<McpServerInfo>> {
            Ok(vec![])
        }
        async fn configure(
            &self,
            name: &str,
            _: haarness_protocol::McpConfigureRequest,
        ) -> CoreResult<McpServerInfo> {
            Err(CoreError::NotFound(name.into()))
        }
        async fn reconnect(&self, name: &str) -> CoreResult<McpServerInfo> {
            Err(CoreError::NotFound(name.into()))
        }
        async fn disconnect(&self, name: &str) -> CoreResult<McpServerInfo> {
            Err(CoreError::NotFound(name.into()))
        }
        async fn tools(&self, _: &str) -> CoreResult<Vec<ToolDefinition>> {
            Ok(vec![])
        }
        async fn call(&self, name: &str, _: &str, _: Value) -> CoreResult<ToolOutput> {
            Err(CoreError::NotFound(name.into()))
        }
        async fn resources(&self, _: &str) -> CoreResult<Vec<Value>> {
            Ok(vec![])
        }
        async fn resource_templates(&self, _: &str) -> CoreResult<Vec<Value>> {
            Ok(vec![])
        }
        async fn read_resource(&self, name: &str, _: &str) -> CoreResult<Value> {
            Err(CoreError::NotFound(name.into()))
        }
        async fn prompts(&self, _: &str) -> CoreResult<Vec<Value>> {
            Ok(vec![])
        }
        async fn get_prompt(&self, name: &str, _: &str, _: Value) -> CoreResult<Value> {
            Err(CoreError::NotFound(name.into()))
        }
    }

    /// A server with a published chat, a subagent's chat under it, and a chat
    /// that is not shared.
    struct Published {
        base: String,
        http: reqwest::Client,
        runtime: Arc<AgentRuntime>,
        shared: ThreadId,
        helper: ThreadId,
        private: ThreadId,
        _server: crate::ServerHandle,
        folder: tempfile::TempDir,
    }

    impl Published {
        async fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let workspace = folder.path().canonicalize().unwrap().join("project");
            std::fs::create_dir(&workspace).unwrap();
            let database = workspace.with_file_name("chats.sqlite");
            let mut config = haarness_core::RuntimeConfig::default();
            config.base_rules.push(haarness_core::PermissionRule {
                pattern: "mcp__door__*".into(),
                decision: haarness_core::PermissionDecision::Allow,
            });
            let runtime = AgentRuntime::with_config(
                Arc::new(haarness_store::SqliteStore::open(&database).unwrap()),
                Arc::new(StaticProviderRegistry::new(vec![
                    Arc::new(Caller) as Arc<dyn ModelProvider>
                ])),
                Arc::new(Knock(workspace.clone())),
                EventBus::new(1024),
                workspace.clone(),
                String::new(),
                config,
            )
            .with_snapshots(Arc::new(
                haarness_store::SqliteSnapshotStore::open(&database, workspace.clone()).unwrap(),
            ));
            let runtime = Arc::new(runtime);
            let chat = |parent| {
                runtime.create_thread(CreateThreadRequest {
                    parent_id: parent,
                    provider: Some("caller".into()),
                    model: Some("caller-1".into()),
                    ..Default::default()
                })
            };
            let shared = chat(None).await.unwrap().id;
            let helper = chat(Some(shared)).await.unwrap().id;
            let private = chat(None).await.unwrap().id;
            let server = crate::api::serve(
                tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(),
                TOKEN,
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
                    workspace,
                    project_trusted: true,
                    language: None,
                    engines: None,
                    runner: None,
                },
            )
            .await
            .unwrap();
            Self {
                base: format!("http://{}/v1", server.address),
                http: reqwest::Client::new(),
                runtime,
                shared,
                helper,
                private,
                _server: server,
                folder,
            }
        }

        fn request(&self, method: &Method, path: &str) -> reqwest::RequestBuilder {
            let request = self
                .http
                .request(method.clone(), format!("{}{path}", self.base))
                .bearer_auth(TOKEN)
                // As the host gateway passes on what a person sends from Cloud.
                .header(crate::request_origin::SENDER_HEADERS[0], "person")
                .header(
                    crate::request_origin::FORWARDER_HEADERS[0],
                    crate::request_origin::forwarding_key(),
                );
            if *method == Method::GET {
                request
            } else {
                request.json(&json!({}))
            }
        }

        /// The answer `chat`'s own client gets, published as that chat.
        async fn answer(&self, chat: ThreadId, request: reqwest::RequestBuilder) -> (u16, Value) {
            let response = request
                .header(HEADERS[0], chat.to_string())
                .timeout(std::time::Duration::from_secs(20))
                .send()
                .await
                .unwrap();
            let status = response.status().as_u16();
            let text = response.text().await.unwrap();
            (
                status,
                serde_json::from_str(&text).unwrap_or(Value::String(text)),
            )
        }

        async fn get(&self, path: &str) -> (u16, Value) {
            self.answer(self.shared, self.request(&Method::GET, path))
                .await
        }

        async fn post(&self, path: &str, body: Value) -> (u16, Value) {
            let request = self.request(&Method::POST, path).json(&body);
            self.answer(self.shared, request).await
        }

        /// The published chat's client is refused by its scope, not by the
        /// route it asked for: only a route that exists is asked about.
        async fn refuses(&self, method: &Method, path: &str) {
            let request = self.request(method, path);
            let (status, body) = self.answer(self.shared, request).await;
            assert_eq!(status, 403, "{method} {path}: {body}");
            assert_eq!(
                body["error"]["code"], "remote_scope",
                "{method} {path}: {body}"
            );
        }

        /// Runs one turn of `chat` to its end.
        async fn turn(&self, chat: ThreadId, text: &str) -> haarness_protocol::Turn {
            let turn = self.start(chat, text).await;
            for _ in 0..1000 {
                let now = self.runtime.turn(turn.id).await.unwrap();
                if now.status == haarness_protocol::TurnStatus::Completed
                    && self.runtime.active_turn(chat).await.unwrap().is_none()
                {
                    return now;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            panic!("the turn never ended");
        }

        async fn start(&self, chat: ThreadId, text: &str) -> haarness_protocol::Turn {
            self.runtime
                .start_turn(
                    chat,
                    haarness_protocol::StartTurnRequest {
                        text: text.into(),
                        ..Default::default()
                    },
                )
                .await
                .unwrap()
        }

        /// Has a tool of `chat` ask the person, and says which request it is.
        async fn asked_in(&self, chat: ThreadId) -> String {
            self.start(chat, "!knock {}").await;
            for _ in 0..1000 {
                let waiting = self.runtime.pending_elicitations();
                if let Some(asked) = waiting.iter().find(|asked| asked.thread_id == chat) {
                    return asked.id.clone();
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            panic!("the tool never asked");
        }
    }

    #[tokio::test]
    async fn a_published_chat_sees_and_answers_what_its_own_tools_ask() {
        let server = Published::new().await;
        let own = server.asked_in(server.shared).await;
        let helpers = server.asked_in(server.helper).await;
        let others = server.asked_in(server.private).await;
        let (status, listed) = server.get("/elicitations").await;
        assert_eq!(status, 200, "{listed}");
        let mut ids: Vec<&str> = listed
            .as_array()
            .unwrap()
            .iter()
            .map(|asked| asked["id"].as_str().unwrap())
            .collect();
        ids.sort_unstable();
        // Ids of version 7 sort by when they were made.
        assert_eq!(ids, [own.as_str(), helpers.as_str()]);
        // Neither another chat's request nor one that is not waiting.
        server
            .refuses(&Method::POST, &format!("/elicitations/{others}"))
            .await;
        server
            .refuses(&Method::POST, &format!("/elicitations/{}", Uuid::now_v7()))
            .await;
        for (id, reply) in [
            (
                &own,
                json!({"action": "accept", "content": {"code": "1234"}}),
            ),
            (&helpers, json!({"action": "decline"})),
        ] {
            let (status, body) = server.post(&format!("/elicitations/{id}"), reply).await;
            assert_eq!(status, 204, "{body}");
            // Answered, it is no longer the chat's to answer.
            server
                .refuses(&Method::POST, &format!("/elicitations/{id}"))
                .await;
        }
        assert_eq!(server.get("/elicitations").await, (200, json!([])));
        let waiting = server.runtime.pending_elicitations();
        assert_eq!(waiting.len(), 1, "the other chat's request still waits");
        assert_eq!(waiting[0].id, others);
    }

    #[tokio::test]
    async fn a_published_chat_has_side_questions_usage_undo_and_diffs() {
        let server = Published::new().await;
        let turn = server
            .turn(server.shared, r#"!knock {"note": "first"}"#)
            .await;
        let chat = format!("/threads/{}", server.shared);
        let question = json!({"question": "What did it do?"});
        let (status, body) = server.post(&format!("{chat}/btw"), question.clone()).await;
        assert_eq!((status, &body["answer"]), (200, &json!("done")), "{body}");
        let (status, body) = server.post(&format!("{chat}/btw/stream"), question).await;
        assert_eq!(status, 200, "{body}");
        assert!(body.as_str().unwrap().contains("done"), "{body}");
        let (status, body) = server.get(&format!("{chat}/usage")).await;
        assert_eq!(status, 200, "{body}");
        assert!(body.is_object(), "{body}");
        for path in ["diff", "diff/review", "diff/review?summary=true"] {
            let (status, body) = server.get(&format!("{chat}/{path}")).await;
            assert_eq!(status, 200, "{path}: {body}");
            assert!(body.to_string().contains("note.txt"), "{path}: {body}");
        }
        let note = server.folder.path().join("project/note.txt");
        assert!(note.exists());
        let (status, body) = server.post(&format!("{chat}/revert"), json!({})).await;
        assert_eq!((status, &body["id"]), (200, &json!(server.shared)));
        assert!(!note.exists(), "the undo took the turn's file back");
        let (status, body) = server.post(&format!("{chat}/unrevert"), json!({})).await;
        assert_eq!((status, &body["id"]), (200, &json!(server.shared)));
        assert_eq!(std::fs::read_to_string(&note).unwrap(), "first");
        // What else its client reads: the chat, its subagent's, and its turns.
        let helper = format!("/threads/{}", server.helper);
        for path in [
            chat.clone(),
            format!("{chat}/items"),
            format!("{chat}/activity"),
            format!("{chat}/background"),
            helper.clone(),
            format!("{helper}/items"),
            format!("{helper}/usage"),
            format!("/turns/{}", turn.id),
            format!("/commands?threadId={}", server.shared),
        ] {
            let (status, body) = server.get(&path).await;
            assert_eq!(status, 200, "{path}: {body}");
        }
    }

    /// A guest who may write in the published chat may change what was
    /// steered into it, as they may its queue. A message of another chat is
    /// out of reach, asked for through that chat or through their own.
    #[tokio::test]
    async fn a_published_chat_changes_only_its_own_unread_steering() {
        let server = Published::new().await;
        let mut steered = Vec::new();
        for chat in [server.shared, server.private] {
            server.asked_in(chat).await;
            let request = haarness_protocol::QueueInputRequest {
                request_id: haarness_protocol::RequestId::new(),
                text: "use the helper".into(),
                ..Default::default()
            };
            let item = server.runtime.queue_input(chat, request).await.unwrap();
            steered.push(item.item.unwrap().id);
        }
        let [own, others] = steered[..] else {
            panic!("two messages");
        };
        let steers = format!("/threads/{}/steers", server.shared);
        let ask = |method: Method, path: String, body: Value| {
            let request = server.request(&method, &path).json(&body);
            server.answer(server.shared, request)
        };
        // Through its own chat, the other chat's message does not exist.
        for (method, path) in [
            (Method::PATCH, format!("{steers}/{others}")),
            (Method::DELETE, format!("{steers}/{others}")),
            (Method::POST, format!("{steers}/{others}/defer")),
        ] {
            let (status, body) = ask(method, path, json!({"text": "mine now"})).await;
            assert_eq!(status, 404, "{body}");
        }
        for (method, path) in [
            (
                Method::PATCH,
                format!("/threads/{}/steers/{others}", server.private),
            ),
            (
                Method::DELETE,
                format!("/threads/{}/steers/{others}", server.private),
            ),
            (
                Method::POST,
                format!("/threads/{}/steers/{others}/defer", server.private),
            ),
        ] {
            server.refuses(&method, &path).await;
        }
        let kept = server.runtime.items(server.private, None).await.unwrap();
        assert!(kept.iter().any(|item| item.id == others
            && matches!(&item.data, haarness_protocol::ItemData::UserMessage { text, .. } if text == "use the helper")));
        // Its own it edits, queues and, once it is gone, is told so.
        let (status, body) = ask(
            Method::PATCH,
            format!("{steers}/{own}"),
            json!({"text": "use the new helper"}),
        )
        .await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["data"]["text"], "use the new helper");
        let (status, body) = ask(
            Method::PATCH,
            format!("{steers}/{own}"),
            json!({"text": " "}),
        )
        .await;
        assert_eq!(status, 400, "{body}");
        let (status, body) = ask(Method::POST, format!("{steers}/{own}/defer"), json!({})).await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["item"]["id"], json!(own));
        assert_eq!(body["queue"]["items"][0]["text"], "use the new helper");
        let (status, body) = ask(Method::DELETE, format!("{steers}/{own}"), json!({})).await;
        assert_eq!(status, 409, "{body}");
        // One more, which it takes back.
        let (_, body) = ask(
            Method::POST,
            format!("/threads/{}/input", server.shared),
            json!({"requestId": Uuid::now_v7(), "text": "never mind"}),
        )
        .await;
        let id = body["item"]["id"].as_str().unwrap().to_owned();
        let (status, body) = ask(Method::DELETE, format!("{steers}/{id}"), json!({})).await;
        assert_eq!(
            (status, body),
            (200, json!({"removed": true, "itemId": id}))
        );
        let (_, info) = server.get("/info").await;
        assert!(
            info["capabilities"]
                .as_array()
                .unwrap()
                .contains(&json!(haarness_protocol::STEER_EDIT_CAPABILITY))
        );
    }

    #[tokio::test]
    async fn a_published_chat_cannot_become_another_chat() {
        let server = Published::new().await;
        server.turn(server.shared, "hello").await;
        let before = server.runtime.list_threads(false).await.unwrap().len();
        for chat in [server.shared, server.helper, server.private] {
            for step in ["fork", "handoff", "promote"] {
                server
                    .refuses(&Method::POST, &format!("/threads/{chat}/{step}"))
                    .await;
            }
        }
        server.refuses(&Method::POST, "/threads").await;
        let after = server.runtime.list_threads(false).await.unwrap().len();
        assert_eq!(after, before, "no chat was made");
    }

    #[tokio::test]
    async fn a_published_chat_reaches_no_chat_beside_or_above_it() {
        let server = Published::new().await;
        let turn = server.turn(server.private, "PRIVATE").await;
        for chat in [server.private, ThreadId::new()] {
            let chat = format!("/threads/{chat}");
            server.refuses(&Method::PATCH, &chat).await;
            for method in [Method::PATCH, Method::DELETE] {
                server
                    .refuses(&method, &format!("{chat}/steers/{}", Uuid::now_v7()))
                    .await;
            }
            server.refuses(&Method::GET, &chat).await;
            server
                .refuses(&Method::PUT, &format!("{chat}/approval-mode"))
                .await;
            for path in [
                "archive",
                "items",
                "todos",
                "active",
                "activity",
                "background",
                "pending-question",
                "commands",
                "input/queue",
                "goal",
                "approval-mode",
                "loop",
                "usage",
                "diff",
                "diff/review",
                "browser/host",
            ] {
                server
                    .refuses(&Method::GET, &format!("{chat}/{path}"))
                    .await;
            }
            for path in [
                "interrupt",
                "work/stop",
                "background",
                "turns",
                "commands",
                "commands/background",
                "commands/c1/stop",
                "input",
                "input/queue",
                "btw",
                "btw/stream",
                "compact",
                "steers/00000000-0000-7000-8000-000000000000/defer",
                "goal",
                "loop",
                "shell",
                "revert",
                "unrevert",
                "browser/tool",
                "browser/tunnel/open",
            ] {
                server
                    .refuses(&Method::POST, &format!("{chat}/{path}"))
                    .await;
            }
        }
        // By a turn, a request or a list's own question about that chat.
        let turn = format!("/turns/{}", turn.id);
        server.refuses(&Method::GET, &turn).await;
        server.refuses(&Method::GET, &format!("{turn}/wait")).await;
        server
            .refuses(&Method::POST, &format!("{turn}/interrupt"))
            .await;
        for path in ["/permissions/p1", "/questions/q1", "/turns/none"] {
            let method = if path.starts_with("/turns") {
                &Method::GET
            } else {
                &Method::POST
            };
            server.refuses(method, path).await;
        }
        for list in ["/commands", "/tools", "/mcp"] {
            server
                .refuses(&Method::GET, &format!("{list}?threadId={}", server.private))
                .await;
        }
        let (status, rows) = server.get("/threads").await;
        assert_eq!(status, 200);
        assert!(!rows.to_string().contains(&server.private.to_string()));
        // Published itself, a subagent's chat does not open the one above it.
        let above = server.request(&Method::GET, &format!("/threads/{}", server.shared));
        assert_eq!(server.answer(server.helper, above).await.0, 403);
        let own = server.request(&Method::GET, &format!("/threads/{}", server.helper));
        assert_eq!(server.answer(server.helper, own).await.0, 200);
    }

    #[tokio::test]
    async fn a_published_chat_has_no_terminal_and_nothing_of_the_whole_computer() {
        let server = Published::new().await;
        for path in [
            "/ptys",
            "/ptys/p1",
            "/ptys/p1/connect",
            "/projects",
            "/workspaces",
            "/workspaces/refs",
            "/workspaces/w1",
            "/workspaces/w1/branch",
            "/workflows",
            "/workflows/w1/source",
            "/workflows/runs",
            "/workflows/runs/r1",
            "/workflows/runs/r1/wait",
            "/engines",
            "/engines/registry",
            "/profiles",
            "/profiles/p1",
            "/profiles/p1/download",
            "/browser/hosts",
            "/browser/extension/host",
            "/browser/drafts/d1/host",
            "/host/forwarding",
            "/stats",
            "/insights",
            "/lsp",
            "/formatter",
        ] {
            server.refuses(&Method::GET, path).await;
        }
        for path in [
            "/ptys",
            "/workspaces",
            "/workspaces/resolve-ref",
            "/workspaces/w1/open",
            "/workspaces/w1/reset",
            "/workspaces/w1/cleanup",
            "/workflows/run",
            "/workflows/runs/r1/cancel",
            "/workflows/runs/r1/pause",
            "/workflows/runs/r1/resume",
            "/engines",
            "/engines/registry/e1/install",
            "/engines/e1/probe",
            "/profiles",
            "/browser/drafts/d1/adopt",
            "/browser/drafts/d1/tunnel/open",
            "/manage/settings",
            "/manage/remote-access",
            "/cloud/agents",
            "/cloud/workspaces",
            "/cloud/chats",
            "/cloud/schedules",
            "/providers/refresh",
            "/tools/lazy",
            "/tools/bash",
            "/plugins",
            "/mcp/m1",
            "/mcp/m1/reconnect",
            "/mcp/m1/disconnect",
            "/mcp/m1/tools/t1",
            "/mcp/m1/resources/read",
            "/mcp/m1/prompts/p1",
            "/dictation/polish",
            "/session-archives/import",
            "/shutdown",
        ] {
            server.refuses(&Method::POST, path).await;
        }
        for (method, path) in [
            (Method::PATCH, "/ptys/p1"),
            (Method::DELETE, "/ptys/p1"),
            (Method::DELETE, "/workspaces/w1"),
            (Method::DELETE, "/workflows/runs/r1"),
            (Method::PATCH, "/engines/e1"),
            (Method::DELETE, "/engines/e1"),
            (Method::DELETE, "/profiles/p1"),
        ] {
            server.refuses(&method, path).await;
        }
        // What it may read of the server says nothing of these.
        let (status, info) = server.get("/info").await;
        assert_eq!(status, 200);
        assert!(info["pid"].is_null(), "{info}");
        for capability in info["capabilities"].as_array().unwrap() {
            let capability = capability.as_str().unwrap();
            assert!(!capability.starts_with("pty"), "{capability}");
            assert!(!capability.starts_with("workspace"), "{capability}");
            assert!(!capability.starts_with("engines"), "{capability}");
        }
    }

    #[tokio::test]
    async fn elicitation_events_reach_only_the_published_chat_they_belong_to() {
        let server = Published::new().await;
        let mut events = server.runtime.events().subscribe(None).receiver;
        for chat in [server.shared, server.helper, server.private] {
            let id = server.asked_in(chat).await;
            server
                .runtime
                .reply_elicitation(&id, haarness_protocol::ElicitationReply::Decline)
                .unwrap();
        }
        let mut scope = EventScope::new(Some(server.shared));
        let mut seen = Vec::new();
        let mut withheld = Vec::new();
        while seen.len() + withheld.len() < 6 {
            let event = events.recv().await.unwrap();
            if !event.event_type.starts_with("elicitation.") {
                continue;
            }
            let row = (event.event_type.clone(), event.thread_id.unwrap());
            if scope.allows(&event, &server.runtime).await {
                seen.push(row);
            } else {
                withheld.push(row);
            }
        }
        let pair = |chat| {
            [
                ("elicitation.requested".to_owned(), chat),
                ("elicitation.resolved".to_owned(), chat),
            ]
        };
        assert_eq!(seen, [pair(server.shared), pair(server.helper)].concat());
        assert_eq!(withheld, pair(server.private));
        // The same through the server's own event stream.
        let mut stream = server
            .request(&Method::GET, "/events")
            .header(HEADERS[0], server.shared.to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(stream.status(), 200);
        let private = server.asked_in(server.private).await;
        let own = server.asked_in(server.shared).await;
        let (status, _) = server
            .post(&format!("/elicitations/{own}"), json!({"action": "cancel"}))
            .await;
        assert_eq!(status, 204);
        let mut text = String::new();
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            // The stream starts with what was published before it opened.
            while !text
                .split("\n\n")
                .any(|event| event.contains("elicitation.resolved") && event.contains(own.as_str()))
            {
                let bytes = stream.chunk().await.unwrap().expect("the stream goes on");
                text.push_str(&String::from_utf8_lossy(&bytes));
            }
        })
        .await
        .unwrap();
        assert!(text.contains("elicitation.requested"), "{text}");
        assert!(text.contains(&own), "{text}");
        assert!(!text.contains(&private), "{text}");
        assert!(!text.contains(&server.private.to_string()), "{text}");
    }
}
