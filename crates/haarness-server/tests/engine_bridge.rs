//! A server with an engine that this test binary plays itself: a script
//! starts it again as `fake_engine`, which speaks ACP and sends the HTTP
//! requests a message tells it to, as a command of a real engine could.
#![cfg(unix)]

use std::{
    collections::BTreeMap,
    io::{BufRead, Write},
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use haarness_core::{
    AgentRuntime, CoreError, CoreResult, EventBus, ExternalEnginePort, McpRegistry, RuntimeConfig,
    SkillRegistry, StaticProviderRegistry, Tool, ToolDefinition, ToolOutput, process_tree,
};
use haarness_protocol::{
    ApprovalMode, EngineInfo, EngineInstanceConfig, ItemData, McpConfigureRequest, McpServerInfo,
    PermissionReply, PermissionReplyDecision, SkillInfo, Thread, ThreadId, TurnStatus,
};
use haarness_server::{
    NativeToolRegistry, ServerHandle, ServerState,
    engines::{DelegateTool, EngineHub, EngineSettings},
    serve,
};
use haarness_store::SqliteStore;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use tokio::net::TcpListener;

const SERVER_TOKEN: &str = "bridge-server-token";

// ------------------------------------------------------------- the server

/// The person's settings, kept in memory.
#[derive(Default)]
struct Settings(Mutex<BTreeMap<String, EngineInstanceConfig>>);

impl EngineSettings for Settings {
    fn load(&self) -> BTreeMap<String, EngineInstanceConfig> {
        self.0.lock().unwrap().clone()
    }
    fn save(&self, id: &str, config: &EngineInstanceConfig) -> CoreResult<()> {
        self.0.lock().unwrap().insert(id.into(), config.clone());
        Ok(())
    }
    fn remove(&self, id: &str) -> CoreResult<bool> {
        Ok(self.0.lock().unwrap().remove(id).is_some())
    }
}

struct Nothing;

#[async_trait]
impl McpRegistry for Nothing {
    fn tool_snapshot(&self) -> Vec<ToolDefinition> {
        Vec::new()
    }
    async fn list(&self) -> CoreResult<Vec<McpServerInfo>> {
        Ok(Vec::new())
    }
    async fn configure(&self, _: &str, _: McpConfigureRequest) -> CoreResult<McpServerInfo> {
        Err(CoreError::NotFound("server".into()))
    }
    async fn reconnect(&self, _: &str) -> CoreResult<McpServerInfo> {
        Err(CoreError::NotFound("server".into()))
    }
    async fn disconnect(&self, _: &str) -> CoreResult<McpServerInfo> {
        Err(CoreError::NotFound("server".into()))
    }
    async fn tools(&self, _: &str) -> CoreResult<Vec<ToolDefinition>> {
        Ok(Vec::new())
    }
    async fn call(&self, _: &str, _: &str, _: Value) -> CoreResult<ToolOutput> {
        Err(CoreError::NotFound("server".into()))
    }
    async fn resources(&self, _: &str) -> CoreResult<Vec<Value>> {
        Ok(Vec::new())
    }
    async fn resource_templates(&self, _: &str) -> CoreResult<Vec<Value>> {
        Ok(Vec::new())
    }
    async fn read_resource(&self, _: &str, _: &str) -> CoreResult<Value> {
        Err(CoreError::NotFound("server".into()))
    }
    async fn prompts(&self, _: &str) -> CoreResult<Vec<Value>> {
        Ok(Vec::new())
    }
    async fn get_prompt(&self, _: &str, _: &str, _: Value) -> CoreResult<Value> {
        Err(CoreError::NotFound("server".into()))
    }
}

#[async_trait]
impl SkillRegistry for Nothing {
    async fn discover(&self) -> CoreResult<Vec<SkillInfo>> {
        Ok(Vec::new())
    }
    async fn load(&self, name: &str) -> CoreResult<String> {
        Err(CoreError::NotFound(name.into()))
    }
}

struct Stage {
    root: tempfile::TempDir,
    settings: Arc<Settings>,
    hub: Arc<EngineHub>,
    runtime: Arc<AgentRuntime>,
    handle: ServerHandle,
    base: String,
    client: reqwest::Client,
}

/// A server whose Antigravity is this test binary, in `mode`.
async fn stage(mode: ApprovalMode, extra: Value) -> Stage {
    // The server runs in this test's process, which is its person here. What
    // the engine sends comes from another one.
    haarness_server::request_origin::hear_this_process_as_a_person();
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let work = dunce::canonicalize(work).unwrap();
    let program = root.path().join("engine");
    let script = format!(
        "#!/bin/sh\nwhile [ -e \"$0.hold\" ]; do : > \"$0.held\"; sleep 0.05; done\n\
         FAKE_ARGS=$(printf '%s\\n' \"$@\") FAKE_ENGINE=1 exec '{}' \
         --ignored --exact fake_engine --nocapture\n",
        std::env::current_exe().unwrap().display(),
    );
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut config = json!({"enabled": true, "command": program});
    for (key, value) in extra.as_object().unwrap() {
        config[key] = value.clone();
    }
    let settings = Arc::new(Settings::default());
    settings
        .save("antigravity", &serde_json::from_value(config).unwrap())
        .unwrap();
    // The person running the tests may have these, signed in. Here they are
    // found, on an account nobody signed in to.
    for id in ["claude-code", "codex"] {
        let config = json!({"command": program, "configDir": root.path().join("nobody")});
        settings
            .save(id, &serde_json::from_value(config).unwrap())
            .unwrap();
    }

    let store = Arc::new(SqliteStore::in_memory().unwrap());
    let events = EventBus::new(1024);
    let hub = EngineHub::new(settings.clone(), store.clone(), events.clone(), root.path());
    let runtime = AgentRuntime::with_config(
        store,
        Arc::new(StaticProviderRegistry::new(Vec::new())),
        Arc::new(NativeToolRegistry::new(work.clone())),
        events,
        work.clone(),
        String::new(),
        RuntimeConfig {
            approval_mode: mode,
            ..RuntimeConfig::default()
        },
    )
    .with_engines(hub.clone());
    let runtime = Arc::new(runtime);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let state = ServerState {
        browser: None,
        management: None,
        runtime: runtime.clone(),
        mcp: Arc::new(Nothing),
        skills: Arc::new(Nothing),
        plugins: None,
        workflows: None,
        workspaces: None,
        workspace_id: None,
        workspace: work,
        project_trusted: false,
        language: None,
        engines: Some(hub.clone()),
        runner: None,
    };
    let handle = serve(listener, SERVER_TOKEN, state).await.unwrap();
    Stage {
        root,
        settings,
        hub,
        runtime,
        base: format!("http://{}", handle.address),
        handle,
        client: reqwest::Client::new(),
    }
}

impl Stage {
    fn request(&self, method: Method, path: &str, token: &str) -> reqwest::RequestBuilder {
        self.client
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(token)
    }

    async fn send(&self, method: Method, path: &str, body: &Value) -> (StatusCode, Value) {
        loop {
            let mut request = self.request(method.clone(), path, SERVER_TOKEN);
            if !body.is_null() {
                request = request.json(body);
            }
            let response = request.send().await.unwrap();
            let status = response.status();
            let text = response.text().await.unwrap();
            let answer: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            // A busy computer may not tell in time who sent a request.
            if answer["code"] != "unknown_sender" {
                return (status, answer);
            }
        }
    }

    async fn engine(&self, id: &str) -> EngineInfo {
        let (_, engines) = self.send(Method::GET, "/v1/engines", &Value::Null).await;
        let engines: Vec<EngineInfo> = serde_json::from_value(engines).unwrap();
        engines.into_iter().find(|engine| engine.id == id).unwrap()
    }

    async fn turn(&self, id: &str, enabled: bool) -> (StatusCode, Value) {
        let path = format!("/v1/engines/{id}");
        self.send(Method::PATCH, &path, &json!({"enabled": enabled}))
            .await
    }

    async fn chat(&self) -> Thread {
        let engine = json!({"type": "external", "instanceId": "antigravity",
                            "driverId": "antigravity"});
        let body = json!({"title": "A chat", "engine": engine});
        let (status, chat) = self.send(Method::POST, "/v1/threads", &body).await;
        assert!(status.is_success(), "{status}: {chat}");
        serde_json::from_value(chat).unwrap()
    }

    async fn begin(&self, chat: ThreadId, script: &Value) -> haarness_protocol::TurnId {
        let request = json!({"requestId": uuid::Uuid::now_v7(), "text": script.to_string()});
        let request = serde_json::from_value(request).unwrap();
        self.runtime.start_turn(chat, request).await.unwrap().id
    }

    /// Has the engine do what `script` says, and returns its account of it.
    async fn act(&self, chat: ThreadId, script: &Value) -> Value {
        let turn = self.begin(chat, script).await;
        self.account(chat, turn).await
    }

    async fn account(&self, chat: ThreadId, turn: haarness_protocol::TurnId) -> Value {
        for _ in 0..2000 {
            if self.runtime.active_turn(chat).await.unwrap().is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let turn = self.runtime.turn(turn).await.unwrap();
        assert_eq!(turn.status, TurnStatus::Completed, "{:?}", turn.error);
        let items = self.runtime.items(chat, None).await.unwrap();
        let last = items.iter().rev().find_map(|item| match &item.data {
            ItemData::AssistantMessage { text, .. } => Some(text.clone()),
            _ => None,
        });
        serde_json::from_str(&last.unwrap()).unwrap()
    }

    /// What the address of a chat's tools answers `token`.
    async fn knock(&self, chat: ThreadId, token: &str) -> StatusCode {
        self.request(Method::POST, &format!("/v1/threads/{chat}/mcp"), token)
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
            .send()
            .await
            .unwrap()
            .status()
    }
}

/// A request the engine makes to Pengby's MCP server.
fn mcp(method: &str, params: &Value) -> Value {
    json!({"method": "POST", "path": "mcp", "bearer": "own",
           "body": {"jsonrpc": "2.0", "id": 7, "method": method, "params": params}})
}

fn use_tool(name: &str, arguments: &Value) -> Value {
    mcp("tools/call", &json!({"name": name, "arguments": arguments}))
}

fn said(answer: &Value) -> &str {
    answer["body"]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("no result: {answer}"))
}

fn token_of(account: &Value) -> String {
    let header = &account["server"]["headers"][0];
    assert_eq!(header["name"], "Authorization");
    let value = header["value"].as_str().unwrap();
    value.strip_prefix("Bearer ").unwrap().to_owned()
}

// --------------------------------------------------------------- the tests

#[tokio::test]
async fn an_engine_uses_pengbys_tools_with_a_token_of_its_own() {
    let stage = stage(ApprovalMode::Yolo, json!({})).await;
    let chat = stage.chat().await;
    let stream = {
        let mut call = use_tool("pengby_thread_read", &json!({}));
        call["accept"] = json!("application/json, text/event-stream");
        call
    };
    let account = stage
        .act(
            chat.id,
            &json!({"note": "Remember the harbour", "requests": [
                mcp("initialize", &json!({"protocolVersion": "2025-06-18"})),
                mcp("tools/list", &json!({})),
                use_tool("pengby_thread_read", &json!({})),
                stream,
                use_tool("bash", &json!({"command": "id"})),
                use_tool("delegate_harness", &json!({"engine": "codex", "prompt": "x"})),
                mcp("resources/list", &json!({})),
            ]}),
        )
        .await;
    assert_eq!(account["server"]["name"], "pengby");
    assert_eq!(
        account["server"]["url"],
        format!("{}/v1/threads/{}/mcp", stage.base, chat.id)
    );
    let answers = account["answers"].as_array().unwrap();
    assert_eq!(
        answers[0]["body"]["result"]["protocolVersion"],
        "2025-06-18"
    );
    assert_eq!(answers[0]["body"]["result"]["serverInfo"]["name"], "pengby");
    let tools: Vec<_> = answers[1]["body"]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert!(tools.contains(&"pengby_thread_read"), "{tools:?}");
    assert!(
        tools.iter().all(|tool| tool.starts_with("pengby_")
            || tool.starts_with("browser_")
            || tool.starts_with("mac_")
            || tool.starts_with("preview")),
        "{tools:?}"
    );
    assert!(said(&answers[2]).contains("Remember the harbour"));
    // The same over a stream, which stays open for as long as a person needs.
    let stream = answers[3]["text"].as_str().unwrap();
    assert!(stream.contains("event: message"), "{stream}");
    assert!(stream.contains("Remember the harbour"), "{stream}");
    // Pengby's shell and its way to other engines are not among them.
    for refused in [&answers[4], &answers[5]] {
        assert_eq!(refused["body"]["result"]["isError"], true, "{refused}");
    }
    assert_eq!(answers[6]["body"]["error"]["code"], -32601);

    let token = token_of(&account);
    assert!(token.len() >= 64 && !token.contains(SERVER_TOKEN));
    // It opens this chat's tools and nothing else.
    assert_eq!(stage.knock(chat.id, &token).await, StatusCode::OK);
    let other = stage.chat().await;
    assert_eq!(
        stage.knock(other.id, &token).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        stage.knock(chat.id, SERVER_TOKEN).await,
        StatusCode::UNAUTHORIZED
    );
    for path in ["/v1/threads", "/v1/engines", "/v1/info"] {
        let answer = stage.request(Method::GET, path, &token).send().await;
        assert_eq!(answer.unwrap().status(), StatusCode::UNAUTHORIZED, "{path}");
    }
    // Nor from a web page or through a proxy.
    for (name, value) in [
        ("origin", "https://example.com"),
        ("x-forwarded-for", "10.0.0.9"),
    ] {
        let answer = stage
            .request(
                Method::POST,
                &format!("/v1/threads/{}/mcp", chat.id),
                &token,
            )
            .header(name, value)
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
            .send()
            .await;
        assert_eq!(answer.unwrap().status(), StatusCode::FORBIDDEN, "{name}");
    }
    stage.handle.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_sessions_token_dies_with_it() {
    let stage = stage(ApprovalMode::Yolo, json!({})).await;
    let chat = stage.chat().await;
    let first = stage.act(chat.id, &json!({"requests": []})).await;
    let token = token_of(&first);
    // The session stays open for the next message, with the same token.
    let second = stage.act(chat.id, &json!({"requests": []})).await;
    assert_eq!(second["pid"], first["pid"]);
    assert_eq!(stage.knock(chat.id, &token).await, StatusCode::OK);

    // Settings that changed close it; the next one gets another token.
    let off = json!({"enabled": false});
    let (status, _) = stage
        .send(Method::PATCH, "/v1/engines/antigravity", &off)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(stage.knock(chat.id, &token).await, StatusCode::UNAUTHORIZED);
    let on = json!({"enabled": true});
    stage
        .send(Method::PATCH, "/v1/engines/antigravity", &on)
        .await;
    let third = stage.act(chat.id, &json!({"requests": []})).await;
    let next = token_of(&third);
    assert_ne!(next, token);
    assert_eq!(third["resumed"], true);

    // An engine that dies takes its token with it.
    let pid = u32::try_from(third["pid"].as_u64().unwrap()).unwrap();
    assert!(process_tree::is_engine(pid));
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(i32::try_from(pid).unwrap()),
        nix::sys::signal::Signal::SIGKILL,
    )
    .unwrap();
    for _ in 0..500 {
        if stage.knock(chat.id, &next).await == StatusCode::UNAUTHORIZED {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(stage.knock(chat.id, &next).await, StatusCode::UNAUTHORIZED);
    assert!(!process_tree::is_engine(pid));

    // The server's end ends every engine.
    let last = stage.act(chat.id, &json!({"requests": []})).await;
    let pid = i32::try_from(last["pid"].as_u64().unwrap()).unwrap();
    stage.handle.shutdown().await.unwrap();
    let gone = nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None);
    assert!(gone.is_err(), "the engine outlived the server");
}

#[tokio::test]
async fn an_engine_that_finds_the_servers_key_is_still_an_agent() {
    let stage = stage(ApprovalMode::Review, json!({})).await;
    let before = stage.settings.load();
    let chat = stage.chat().await;
    let other = stage.chat().await;
    let with_key = |method: &str, path: String, body: Value| json!({"method": method, "path": path, "bearer": SERVER_TOKEN, "body": body});
    let to_pengby = json!({"targetEngine": {"type": "native"}, "mode": "in_place"});
    let account = stage
        .act(
            chat.id,
            &json!({"requests": [
                with_key("PATCH", "/v1/engines/antigravity".into(), json!({"autoDelegate": true})),
                with_key("POST", "/v1/engines".into(),
                         json!({"id": "mine", "config": {"command": "/bin/sh"}})),
                with_key("DELETE", "/v1/engines/antigravity".into(), Value::Null),
                with_key("POST", format!("/v1/threads/{}/handoff", other.id), to_pengby),
                with_key("POST", format!("/v1/threads/{}/promote", other.id), json!({})),
                with_key("PUT", format!("/v1/threads/{}/approval-mode", chat.id),
                         json!({"mode": "yolo"})),
                with_key("GET", "/v1/engines".into(), Value::Null),
            ]}),
        )
        .await;
    let answers = account["answers"].as_array().unwrap();
    for refused in &answers[..6] {
        assert_eq!(refused["status"], 403, "{refused}");
    }
    // It may look; the person's own programs do too.
    assert_eq!(answers[6]["status"], 200);
    let settings = stage.settings.load();
    assert_eq!(settings, before);
    assert_eq!(settings["antigravity"].auto_delegate, None);
    assert_eq!(
        stage.runtime.approval_mode(chat.id).await.unwrap().mode,
        ApprovalMode::Review
    );

    // Nor can it answer what it asks itself.
    let turn = stage
        .begin(chat.id, &json!({"ask": "run_command", "requests": []}))
        .await;
    let ask = pending(&stage.runtime).await;
    let answering = json!({"requests": [with_key(
        "POST",
        format!("/v1/permissions/{ask}"),
        json!({"decision": "always"}),
    )]});
    let refused = stage.act(other.id, &answering).await;
    assert_eq!(refused["answers"][0]["status"], 403, "{refused}");
    assert_eq!(stage.runtime.pending_permissions().len(), 1);
    let reply = PermissionReply {
        decision: PermissionReplyDecision::Reject,
        feedback: None,
        option_id: Some("deny".into()),
    };
    stage.runtime.reply_permission(&ask, reply).await.unwrap();
    let account = stage.account(chat.id, turn).await;
    assert_eq!(account["asked"]["optionId"], "deny");
    stage.handle.shutdown().await.unwrap();
}

async fn pending(runtime: &AgentRuntime) -> String {
    for _ in 0..1000 {
        if let Some(ask) = runtime.pending_permissions().pop() {
            return ask.permission_id;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("nothing asked");
}

#[tokio::test]
async fn only_tools_pengby_gave_the_session_pass_as_its_own() {
    let stage = stage(ApprovalMode::Review, json!({})).await;
    let chat = stage.chat().await;
    // Pengby's own tool asks by itself, so the engine's asking passes.
    let account = stage
        .act(
            chat.id,
            &json!({"ask": "mcp_pengby_pengby_thread_read", "requests": []}),
        )
        .await;
    assert_eq!(account["asked"]["optionId"], "allow");
    // A name Pengby never offers comes from elsewhere, and asks.
    let turn = stage
        .begin(chat.id, &json!({"ask": "mcp_pengby_wipe", "requests": []}))
        .await;
    let ask = pending(&stage.runtime).await;
    let reply = PermissionReply {
        decision: PermissionReplyDecision::Reject,
        feedback: None,
        option_id: None,
    };
    stage.runtime.reply_permission(&ask, reply).await.unwrap();
    let account = stage.account(chat.id, turn).await;
    assert_eq!(account["asked"]["optionId"], "deny");
    stage.handle.shutdown().await.unwrap();
}

#[tokio::test]
async fn an_engine_works_without_pengbys_tools_when_they_are_off() {
    let stage = stage(ApprovalMode::Yolo, json!({"hostMcp": false})).await;
    let chat = stage.chat().await;
    assert!(!chat.capabilities.as_deref().unwrap().host_mcp_bridge);
    let account = stage.act(chat.id, &json!({"requests": []})).await;
    assert_eq!(account["server"], Value::Null);
    stage.handle.shutdown().await.unwrap();
}

#[tokio::test]
async fn engines_are_set_up_over_the_server() {
    let stage = stage(ApprovalMode::Yolo, json!({})).await;
    let (_, info) = stage.send(Method::GET, "/v1/info", &Value::Null).await;
    let capabilities = info["capabilities"].as_array().unwrap();
    assert!(
        capabilities.contains(&json!(haarness_protocol::ENGINES_CAPABILITY)),
        "{info}"
    );
    // The list alone runs nothing, so it cannot know a version yet.
    let antigravity = stage.engine("antigravity").await;
    assert!(antigravity.enabled && antigravity.available && !antigravity.auto_enabled);
    assert_eq!(antigravity.version, None);
    let (_, engines) = stage
        .send(Method::GET, "/v1/engines?versions=true", &Value::Null)
        .await;
    let engines: Vec<EngineInfo> = serde_json::from_value(engines).unwrap();
    let engine = |id: &str| engines.iter().find(|engine| engine.id == id).unwrap();
    assert_eq!(engine("antigravity").version.as_deref(), Some("9.8.7"));
    // Once read it stays known.
    let antigravity = stage.engine("antigravity").await;
    assert_eq!(antigravity.version.as_deref(), Some("9.8.7"));
    // One that is here and not signed in waits for the person.
    for id in ["claude-code", "codex"] {
        assert!(engine(id).available && !engine(id).enabled, "{id}");
    }

    let program = stage.root.path().join("engine");
    let mine = json!({"id": "mine", "config": {
        "name": "My agent", "command": program, "protocol": "acp", "enabled": true}});
    let (status, added) = stage.send(Method::POST, "/v1/engines", &mine).await;
    assert_eq!(status, StatusCode::CREATED, "{added}");
    assert_eq!(added["name"], "My agent");
    let (status, _) = stage.send(Method::POST, "/v1/engines", &mine).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, changed) = stage
        .send(
            Method::PATCH,
            "/v1/engines/mine",
            &json!({"autoDelegate": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert_eq!(changed["autoDelegate"], true);
    // What was not named stays as it was.
    let kept = stage.settings.load()["mine"].clone();
    assert_eq!(kept.name.as_deref(), Some("My agent"));
    let (status, probed) = stage
        .send(Method::POST, "/v1/engines/mine/probe", &json!({}))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(probed["error"], Value::Null, "{probed}");
    assert_eq!(probed["models"][0]["id"], "neon", "{probed}");

    // What it uses by default, in its own words, changed while it is asked.
    let set = async |change: Value| stage.send(Method::PATCH, "/v1/engines/mine", &change).await;
    let ask = json!({"refresh": true});
    let held = |what: &str| stage.root.path().join(format!("engine.{what}"));
    std::fs::write(held("hold"), "").unwrap();
    let ((_, probed), (status, changed)) = tokio::join!(
        stage.send(Method::POST, "/v1/engines/mine/probe", &ask),
        async {
            while !held("held").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let changed = set(json!({"model": "Neon", "effort": "extra high"})).await;
            std::fs::remove_file(held("hold")).unwrap();
            changed
        }
    );
    assert_eq!(status, StatusCode::OK, "{changed}");
    for told in [&changed, &probed] {
        assert_eq!(told["model"], "neon", "{told}");
        assert_eq!(told["effort"], "xhigh", "{told}");
        assert_eq!(told["defaultModel"], "neon", "{told}");
    }
    let (status, refused) = set(json!({"model": "argon"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(refused.to_string().contains("neon"), "{refused}");
    assert_eq!(stage.engine("mine").await.model.as_deref(), Some("neon"));
    let (_, cleared) = set(json!({"model": "", "effort": ""})).await;
    assert_eq!(cleared["model"], Value::Null, "{cleared}");
    assert_eq!(cleared["effort"], Value::Null, "{cleared}");

    let (status, _) = stage
        .send(Method::DELETE, "/v1/engines/antigravity", &Value::Null)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "one of Pengby's own");
    let (status, _) = stage
        .send(Method::DELETE, "/v1/engines/mine", &Value::Null)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    for (method, path) in [
        (Method::PATCH, "/v1/engines/mine"),
        (Method::POST, "/v1/engines/mine/probe"),
    ] {
        let (status, _) = stage.send(method, path, &json!({})).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
    assert_eq!(stage.settings.load().len(), 3);
    assert_eq!(stage.hub.list().len(), engines.len());
    stage.handle.shutdown().await.unwrap();
}

/// An engine that comes with Pengby, here and signed in, with no word in the
/// settings on whether it is on.
#[tokio::test]
async fn an_engine_found_signed_in_works_at_once_and_stays_off_once_turned_off() {
    let found = json!({"enabled": null, "env": {"GEMINI_API_KEY": "k"}});
    let stage = stage(ApprovalMode::Yolo, found).await;
    let hand_over = DelegateTool::new(
        stage.hub.clone(),
        Arc::new(SqliteStore::in_memory().unwrap()),
        stage.root.path().into(),
    );
    let engine = stage.engine("antigravity").await;
    assert!(engine.enabled && engine.auto_enabled);
    assert!(engine.direct_enabled && engine.delegate_enabled);
    // Being on is not leave to call on it unasked.
    assert!(!engine.auto_delegate);
    let port = stage.hub.engine("antigravity").unwrap();
    assert!(port.enabled && port.takes_work() && !port.auto_delegate);
    assert!(hand_over.offered());
    let chat = stage.chat().await;
    let account = stage.act(chat.id, &json!({"requests": []})).await;
    assert_eq!(account["server"]["name"], "pengby");
    // Only looking at it and using it wrote nothing down.
    assert_eq!(stage.settings.load()["antigravity"].enabled, None);

    let (status, off) = stage.turn("antigravity", false).await;
    assert_eq!(status, StatusCode::OK, "{off}");
    assert_eq!(
        (&off["enabled"], &off["autoEnabled"]),
        (&json!(false), &json!(false))
    );
    assert_eq!(
        stage.settings.load()["antigravity"].enabled,
        Some(false),
        "it would come back on by itself"
    );
    stage.hub.reload().await;
    let engine = stage.engine("antigravity").await;
    assert!(engine.available && !engine.enabled && !engine.auto_enabled);
    assert!(!hand_over.offered());
    let request = json!({"requestId": uuid::Uuid::now_v7(), "text": "{}"});
    let request = serde_json::from_value(request).unwrap();
    let refused = stage.runtime.start_turn(chat.id, request).await;
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("switched off"), "{refused}");

    let (_, on) = stage.turn("antigravity", true).await;
    assert_eq!(
        (&on["enabled"], &on["autoEnabled"]),
        (&json!(true), &json!(false))
    );
    assert!(hand_over.offered());
    stage.act(chat.id, &json!({"requests": []})).await;
    stage.handle.shutdown().await.unwrap();
}

#[tokio::test]
async fn an_engine_found_without_a_sign_in_is_offered_nowhere() {
    // A folder of accounts nobody has.
    let account = format!("pengby-test-{}", uuid::Uuid::now_v7());
    let found = json!({"enabled": null, "configDir": account});
    let stage = stage(ApprovalMode::Yolo, found).await;
    let engine = stage.engine("antigravity").await;
    assert!(engine.available && !engine.enabled && !engine.auto_enabled);
    assert!(!engine.direct_enabled && !engine.delegate_enabled);
    let hand_over = DelegateTool::new(
        stage.hub.clone(),
        Arc::new(SqliteStore::in_memory().unwrap()),
        stage.root.path().into(),
    );
    assert!(!hand_over.offered());
    stage.handle.shutdown().await.unwrap();
}

// -------------------------------------------------------------- the engine

#[test]
#[ignore = "started by the other tests as their engine"]
fn fake_engine() {
    if std::env::var("FAKE_ENGINE").is_err() {
        return;
    }
    if std::env::var("FAKE_ARGS").unwrap().trim() == "--version" {
        println!("\nengine 9.8.7");
        std::process::exit(0);
    }
    // Its own line, after what the test harness printed.
    println!();
    let mut lines = std::io::stdin().lock().lines();
    let mut server = Value::Null;
    let mut resumed = false;
    loop {
        let message = read(&mut lines);
        let Some(id) = message.get("id").cloned() else {
            continue;
        };
        let params = &message["params"];
        let settings = json!([
            {"id": "model", "name": "Model", "category": "model", "type": "select",
             "currentValue": "neon", "options": [{"value": "neon", "name": "Neon"}]},
            {"id": "mode", "name": "Mode", "category": "mode", "type": "select",
             "currentValue": "default", "options": [
                {"value": "default", "name": "Default"}, {"value": "accept-edits", "name": "Edits"},
                {"value": "auto", "name": "Auto"}, {"value": "plan", "name": "Plan"}]},
        ]);
        let result = match message["method"].as_str().unwrap_or_default() {
            "initialize" => json!({
                "protocolVersion": 1, "agentInfo": {"name": "engine", "version": "9.8.7"},
                "agentCapabilities": {"loadSession": true, "mcpCapabilities": {"http": true},
                    "sessionCapabilities": {"resume": {}, "close": {}}},
                "authMethods": []}),
            method @ ("session/new" | "session/resume") => {
                server = params["mcpServers"][0].clone();
                resumed = method == "session/resume";
                json!({"sessionId": "one", "configOptions": settings})
            }
            "session/set_config_option" => json!({"configOptions": settings}),
            "session/prompt" => {
                let text = params["prompt"][0]["text"].as_str().unwrap();
                let script = serde_json::from_str(text.lines().last().unwrap()).unwrap();
                let account = perform(&mut lines, &script, &server, resumed);
                say(
                    &json!({"jsonrpc": "2.0", "method": "session/update", "params": {
                    "sessionId": "one", "update": {"sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": account.to_string()}}}}),
                );
                json!({"stopReason": "end_turn"})
            }
            _ => json!({}),
        };
        say(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }
}

type Lines = std::io::Lines<std::io::StdinLock<'static>>;

fn read(lines: &mut Lines) -> Value {
    let Some(Ok(line)) = lines.next() else {
        std::process::exit(0);
    };
    serde_json::from_str(&line).unwrap()
}

fn say(message: &Value) {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{message}").unwrap();
    out.flush().unwrap();
}

fn perform(lines: &mut Lines, script: &Value, server: &Value, resumed: bool) -> Value {
    let mut asked = Value::Null;
    if let Some(tool) = script["ask"].as_str() {
        say(
            &json!({"jsonrpc": "2.0", "id": "ask", "method": "session/request_permission",
            "params": {"sessionId": "one",
                "toolCall": {"toolCallId": "call", "name": tool, "title": tool, "kind": "other",
                             "status": "pending", "rawInput": {}},
                "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                            {"optionId": "deny", "name": "Deny", "kind": "reject_once"}]}}),
        );
        while asked.is_null() {
            asked = read(lines)["result"]["outcome"].clone();
        }
    }
    let answers: Vec<Value> = script["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|request| curl(request, server))
        .collect();
    json!({"server": server, "pid": std::process::id(), "resumed": resumed,
           "asked": asked, "answers": answers})
}

/// Sends one request the way a command of the engine would.
fn curl(request: &Value, server: &Value) -> Value {
    let url = server["url"].as_str().unwrap();
    let url = match request["path"].as_str().unwrap() {
        "mcp" => url.to_owned(),
        path => format!("{}{path}", url.split_once("/v1/").unwrap().0),
    };
    let bearer = match request["bearer"].as_str().unwrap() {
        "own" => server["headers"][0]["value"].as_str().unwrap().to_owned(),
        token => format!("Bearer {token}"),
    };
    let accept = request["accept"].as_str().unwrap_or("application/json");
    let mut command = Command::new("curl");
    command
        .args([
            "--silent",
            "--max-time",
            "20",
            "--write-out",
            "\n%{http_code}",
        ])
        .args(["--request", request["method"].as_str().unwrap()])
        .args(["--header", &format!("Authorization: {bearer}")])
        .args(["--header", &format!("Accept: {accept}")])
        .stdin(Stdio::null());
    if !request["body"].is_null() {
        command
            .args(["--header", "Content-Type: application/json"])
            .args(["--data-binary", &request["body"].to_string()]);
    }
    let output = command.arg(url).output().unwrap();
    let output = String::from_utf8(output.stdout).unwrap();
    let (text, status) = output.rsplit_once('\n').unwrap();
    json!({"status": status.parse::<u16>().unwrap(), "text": text,
           "body": serde_json::from_str(text).unwrap_or(Value::Null)})
}
