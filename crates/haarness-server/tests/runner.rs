//! `/v1/runner/*` against a stand-in for Pengby Model Runner that keeps
//! models, downloads and an engine, and wants its token.

use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    Json, Router,
    extract::{Path as UrlPath, Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use haarness_core::{
    AgentRuntime, CoreError, CoreResult, EmptyToolRegistry, EventBus, McpRegistry, ModelProvider,
    ProviderRequest, ProviderStream, SkillRegistry, StaticProviderRegistry, ToolDefinition,
    ToolOutput,
};
use haarness_protocol::{
    McpConfigureRequest, McpServerInfo, ProviderInfo, RunnerAddress, SkillInfo,
    runner_install_command,
};
use haarness_server::{
    ServerState,
    request_origin::{Sender, forwarded_headers, forwarding_key},
    runner::RunnerHub,
    serve,
};
use haarness_store::SqliteStore;
use reqwest::Method;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

const TOKEN: &str = "runner-token";

struct NoMcp;

#[async_trait]
impl McpRegistry for NoMcp {
    fn tool_snapshot(&self) -> Vec<ToolDefinition> {
        Vec::new()
    }
    async fn list(&self) -> CoreResult<Vec<McpServerInfo>> {
        Ok(Vec::new())
    }
    async fn configure(&self, _: &str, _: McpConfigureRequest) -> CoreResult<McpServerInfo> {
        Err(CoreError::NotFound("none here".into()))
    }
    async fn reconnect(&self, _: &str) -> CoreResult<McpServerInfo> {
        Err(CoreError::NotFound("none here".into()))
    }
    async fn disconnect(&self, _: &str) -> CoreResult<McpServerInfo> {
        Err(CoreError::NotFound("none here".into()))
    }
    async fn tools(&self, _: &str) -> CoreResult<Vec<ToolDefinition>> {
        Ok(Vec::new())
    }
    async fn call(&self, _: &str, _: &str, _: Value) -> CoreResult<ToolOutput> {
        Err(CoreError::NotFound("none here".into()))
    }
    async fn resources(&self, _: &str) -> CoreResult<Vec<Value>> {
        Ok(Vec::new())
    }
    async fn resource_templates(&self, _: &str) -> CoreResult<Vec<Value>> {
        Ok(Vec::new())
    }
    async fn read_resource(&self, _: &str, _: &str) -> CoreResult<Value> {
        Err(CoreError::NotFound("none here".into()))
    }
    async fn prompts(&self, _: &str) -> CoreResult<Vec<Value>> {
        Ok(Vec::new())
    }
    async fn get_prompt(&self, _: &str, _: &str, _: Value) -> CoreResult<Value> {
        Err(CoreError::NotFound("none here".into()))
    }
}

struct NoSkills;

#[async_trait]
impl SkillRegistry for NoSkills {
    async fn discover(&self) -> CoreResult<Vec<SkillInfo>> {
        Ok(Vec::new())
    }
    async fn load(&self, name: &str) -> CoreResult<String> {
        Err(CoreError::NotFound(name.into()))
    }
}

/// The runner's place among the providers, which counts how often its models
/// are read again.
#[derive(Default)]
struct Listed(Mutex<u32>);
#[async_trait]
impl ModelProvider for Listed {
    fn id(&self) -> &str {
        "pengby-runner"
    }
    fn info(&self) -> ProviderInfo {
        ProviderInfo {
            id: "pengby-runner".into(),
            name: "Pengby Model Runner".into(),
            authenticated: true,
            models: Vec::new(),
        }
    }
    async fn refresh_models(&self, _force: bool) {
        *self.0.lock().unwrap() += 1;
    }
    async fn stream(&self, _: ProviderRequest, _: CancellationToken) -> CoreResult<ProviderStream> {
        unreachable!("no turn runs here")
    }
}

/// What the stand-in keeps, and every request it was sent.
#[derive(Default)]
struct Kept {
    installed: Vec<String>,
    loaded: Vec<String>,
    engine: String,
    /// Looks at the download that are left until it is over.
    looks: u32,
    download: Option<(String, String)>,
    /// What each download was asked for with.
    pulls: Vec<Value>,
    asked: Vec<String>,
    /// Ends it, as its API is asked to.
    stop: CancellationToken,
}
type Shared = Arc<Mutex<Kept>>;

async fn signed_in(State(kept): State<Shared>, request: Request, next: Next) -> Response {
    let line = format!("{} {}", request.method(), request.uri());
    kept.lock().unwrap().asked.push(line);
    let sent = request.headers().get("authorization");
    if sent.is_none_or(|sent| sent != format!("Bearer {TOKEN}").as_str()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    next.run(request).await
}

fn refused(status: StatusCode, words: &str) -> Response {
    (status, Json(json!({"error": {"message": words}}))).into_response()
}

fn stand_in(kept: Shared) -> Router {
    let api = Router::new()
        .route("/status", get(|State(kept): State<Shared>| async move {
            let kept = kept.lock().unwrap();
            let loaded: Vec<_> = kept.loaded.iter()
                .map(|id| json!({"id": id, "engine": "mlx", "memory_bytes": 5_000}))
                .collect();
            Json(json!({
                "version": "0.4.0", "engine_choice": kept.engine, "loaded_models": loaded,
                "engines": [
                    {"kind": "mlx", "available": true, "detail": "Apple M5 Max", "version": null, "devices": []},
                    {"kind": "rack", "available": false, "detail": "Needs Linux.", "version": null, "devices": []},
                ],
            }))
        }))
        .route("/hardware", get(|| async {
            Json(json!({
                "os": "macos", "arch": "aarch64", "cpu": {"brand": "Apple M5 Max"},
                "memory": {"total_bytes": 137_438_953_472_u64, "available_bytes": 90_000_000_000_u64, "unified": true},
                "gpus": [{"index": 0, "name": "Apple M5 Max", "backend": "metal", "memory_total_bytes": 103_079_215_104_u64}],
            }))
        }))
        .route("/catalog", get(|| async {
            Json(json!({"models": [
                {
                    "id": "qwen3:4b", "name": "Qwen3 4B", "family": "qwen3", "tier": "fast",
                    "capabilities": {"tools": true, "reasoning": true}, "context_length": 40_960,
                    "variants": [{"format": "mlx", "quantization": "4bit", "total_bytes": 2_280_000_000_u64}],
                    "fit": {"verdict": "fits_fast", "explanation": "Runs on the GPU.", "recommended_engine": "mlx"},
                },
                {
                    "id": "llama3.3:70b", "name": "Llama 3.3 70B", "variants": [],
                    "fit": {"verdict": "cluster_split", "explanation": "Needs a pair.", "recommended_engine": "ggml"},
                },
            ]}))
        }))
        .route("/models", get(|State(kept): State<Shared>| async move {
            let kept = kept.lock().unwrap();
            Json(kept.installed.iter().map(|id| json!({
                "id": id, "format": "mlx", "quantization": "4bit", "total_bytes": 2_280_000_000_u64,
                "context_length": 40_960, "capabilities": {"tools": true},
            })).collect::<Vec<_>>())
        }))
        .route("/models/pull", post(|State(kept): State<Shared>, Json(body): Json<Value>| async move {
            let model = body["model"].as_str().unwrap().to_owned();
            let mut kept = kept.lock().unwrap();
            kept.pulls.push(body);
            if kept.installed.contains(&model) {
                return refused(StatusCode::CONFLICT, &format!("{model} is already installed"));
            }
            if model == "nobody:1b" {
                return refused(StatusCode::NOT_FOUND, "the hub has no model nobody:1b");
            }
            if kept.download.is_some() {
                return refused(StatusCode::CONFLICT, "already downloading");
            }
            kept.download = Some(("dl-1".into(), model.clone()));
            Json(json!({"id": "dl-1", "model_id": model, "state": "queued"})).into_response()
        }))
        .route("/models/{id}", delete(|State(kept): State<Shared>, UrlPath(id): UrlPath<String>| async move {
            let mut kept = kept.lock().unwrap();
            let before = kept.installed.len();
            kept.installed.retain(|model| *model != id);
            if kept.installed.len() == before {
                refused(StatusCode::NOT_FOUND, &format!("{id} is not installed"))
            } else {
                StatusCode::NO_CONTENT.into_response()
            }
        }))
        .route("/models/{id}/unload", post(|State(kept): State<Shared>, UrlPath(id): UrlPath<String>| async move {
            kept.lock().unwrap().loaded.retain(|model| *model != id);
            Json(json!({"unloaded": true}))
        }))
        .route("/downloads", get(|State(kept): State<Shared>| async move {
            let mut kept = kept.lock().unwrap();
            let Some((id, model)) = kept.download.clone() else {
                return Json(json!({"downloads": []}));
            };
            let over = kept.looks == 0;
            kept.looks = kept.looks.saturating_sub(1);
            if over && !kept.installed.contains(&model) {
                kept.installed.push(model.clone());
            }
            Json(json!({"downloads": [{
                "id": id, "model_id": model, "state": if over { "completed" } else { "downloading" },
                "total_bytes": 1_000, "downloaded_bytes": if over { 1_000 } else { 400 },
                "bytes_per_second": 100.0, "files_total": 3, "files_done": 1, "error": null,
            }]}))
        }))
        .route("/downloads/{id}", delete(|State(kept): State<Shared>, UrlPath(id): UrlPath<String>| async move {
            let mut kept = kept.lock().unwrap();
            if kept.download.as_ref().is_some_and(|(known, _)| *known == id) {
                kept.download = None;
                StatusCode::NO_CONTENT.into_response()
            } else {
                refused(StatusCode::NOT_FOUND, "no such download")
            }
        }))
        .route("/engines", post(|State(kept): State<Shared>, Json(body): Json<Value>| async move {
            let engine = body["engine"].as_str().unwrap().to_owned();
            if engine == "rack" {
                return refused(StatusCode::BAD_REQUEST, "The rack engine needs Linux.");
            }
            kept.lock().unwrap().engine = engine;
            StatusCode::NO_CONTENT.into_response()
        }))
        .route("/shutdown", post(|State(kept): State<Shared>| async move {
            kept.lock().unwrap().stop.cancel();
            Json(json!({"stopping": true}))
        }))
        .route("/cluster/state", get(|| async {
            Json(json!({
                "enabled": true, "node_id": "n1", "node_name": "studio", "fingerprint": "ab",
                "peers": [{"node_id": "n2", "name": "laptop", "address": "10.0.0.7:11441", "health": "online",
                           "free_memory_bytes": 8_000, "total_memory_bytes": 16_000, "loaded_models": ["qwen3:4b"]}],
                "discovered": [], "pairing": {"pin": "482913", "expires_at_ms": 1},
            }))
        }))
        .route_layer(middleware::from_fn_with_state(kept.clone(), signed_in));
    Router::new()
        .route("/healthz", get(|| async { Json(json!({"status": "ok"})) }))
        .nest("/api/v1", api)
        .with_state(kept)
}

struct Stage {
    base: String,
    client: reqwest::Client,
    runtime: Arc<AgentRuntime>,
    provider: Arc<Listed>,
    kept: Shared,
    root: tempfile::TempDir,
}

/// A Pengby server whose runner is at `url`, with `program` to start it.
async fn stage(url: String, kept: Shared, program: Option<&str>) -> Stage {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("runner");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("token"), format!("{TOKEN}\n")).unwrap();
    let program = program.map(|script| script_in(root.path(), script));
    let hub = RunnerHub::new(
        RunnerAddress {
            url,
            home: Some(home),
        },
        Box::new(move || program.clone()),
        root.path(),
    );
    let provider = Arc::new(Listed::default());
    let runtime = Arc::new(AgentRuntime::new(
        Arc::new(SqliteStore::in_memory().unwrap()),
        Arc::new(StaticProviderRegistry::new([
            provider.clone() as Arc<dyn ModelProvider>
        ])),
        Arc::new(EmptyToolRegistry),
        EventBus::new(64),
    ));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let handle = serve(
        listener,
        "t",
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
            workspace: root.path().to_owned(),
            project_trusted: false,
            language: None,
            engines: None,
            runner: Some(hub),
        },
    )
    .await
    .unwrap();
    Stage {
        base: format!("http://{}", handle.address),
        client: reqwest::Client::new(),
        runtime,
        provider,
        kept,
        root,
    }
}

fn script_in(folder: &Path, script: &str) -> std::path::PathBuf {
    let program = folder.join("pengby-runner");
    std::fs::write(&program, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    program
}

/// A server beside a runner that has one model, in memory.
async fn with_runner() -> Stage {
    let kept = Shared::default();
    {
        let mut kept = kept.lock().unwrap();
        kept.installed = vec!["qwen3:0.6b".into(), "acme/tiny:1b".into()];
        kept.loaded = vec!["qwen3:0.6b".into()];
        kept.engine = "auto".into();
        kept.looks = 1;
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = stand_in(kept.clone());
    let stop = kept.lock().unwrap().stop.clone().cancelled_owned();
    tokio::spawn(async move {
        let serving = axum::serve(listener, app).with_graceful_shutdown(stop);
        serving.await.unwrap();
    });
    stage(url, kept, None).await
}

/// An address nothing listens at.
fn nowhere() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    format!("http://{}", listener.local_addr().unwrap())
}

impl Stage {
    async fn send_as(
        &self,
        sender: Sender,
        method: Method,
        path: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut request = self
            .client
            .request(method, format!("{}/v1/runner/{path}", self.base))
            .bearer_auth("t")
            .headers(forwarded_headers(sender, Some(forwarding_key())));
        if !body.is_null() {
            request = request.json(&body);
        }
        let response = request.send().await.unwrap();
        let status = response.status();
        let text = response.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    async fn send(&self, method: Method, path: &str, body: Value) -> (StatusCode, Value) {
        self.send_as(Sender::Person, method, path, body).await
    }

    async fn read(&self, path: &str) -> Value {
        let (status, body) = self.send(Method::GET, path, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        body
    }

    fn asked(&self) -> Vec<String> {
        self.kept.lock().unwrap().asked.clone()
    }
}

#[tokio::test]
async fn the_status_sums_up_a_runner_that_runs() {
    let stage = with_runner().await;
    let status = stage.read("status").await;
    for (field, value) in [
        ("installed", json!(true)),
        ("running", json!(true)),
        ("local", json!(true)),
        ("version", json!("0.4.0")),
        ("engine", json!("auto")),
        ("installedModels", json!(2)),
        ("loadedModels", json!(["qwen3:0.6b"])),
        ("clusterPeers", json!(1)),
    ] {
        assert_eq!(status[field], value, "{field}");
    }
    assert!(status["dashboardUrl"].as_str().unwrap().ends_with("/ui"));
    assert_eq!(status["hardware"]["chip"], "Apple M5 Max");
    assert_eq!(status["hardware"]["unifiedMemory"], true);
    assert_eq!(status["engines"][1]["detail"], "Needs Linux.");
    assert!(status.get("message").is_none(), "{status}");
    // The runner's token stays with the server.
    assert!(!status.to_string().contains(TOKEN));
    // And clients know to ask.
    let info: Value = stage
        .client
        .get(format!("{}/v1/info", stage.base))
        .bearer_auth("t")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        info["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("runner.v1"))
    );
}

#[tokio::test]
async fn models_the_catalog_and_the_cluster_are_read_through_the_server() {
    let stage = with_runner().await;
    let models = stage.read("models").await;
    assert_eq!(models["running"], true);
    assert_eq!(models["models"][0]["id"], "qwen3:0.6b");
    assert_eq!(models["models"][0]["loaded"], true);
    assert_eq!(models["models"][0]["memoryBytes"], 5_000);
    assert_eq!(models["models"][1]["loaded"], false);
    assert_eq!(models["models"][1]["engine"], "mlx");

    let catalog = stage.read("catalog").await;
    let first = &catalog["models"][0];
    assert_eq!(
        (&first["name"], &first["fit"], &first["format"]),
        (&json!("Qwen3 4B"), &json!("fits_fast"), &json!("mlx"))
    );
    assert_eq!(first["sizeBytes"], 2_280_000_000_u64);
    assert_eq!(catalog["models"][1]["fit"], "cluster_split");

    let cluster = stage.read("cluster").await;
    assert_eq!(cluster["peers"][0]["name"], "laptop");
    assert_eq!(cluster["peers"][0]["health"], "online");
    assert!(!cluster.to_string().contains("482913"), "{cluster}");
}

#[tokio::test]
async fn a_download_is_followed_to_its_end_and_its_model_offered() {
    let stage = with_runner().await;
    let mut events = stage.runtime.events().subscribe(None).receiver;
    let pull = json!({"model": "pengby-runner/qwen3:4b"});
    let (status, download) = stage.send(Method::POST, "models/pull", pull.clone()).await;
    assert_eq!(status, StatusCode::OK, "{download}");
    assert_eq!(
        (&download["id"], &download["model"]),
        (&json!("dl-1"), &json!("qwen3:4b"))
    );
    // Asked for again, it is the same download.
    let (status, again) = stage.send(Method::POST, "models/pull", pull.clone()).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(
        (&again["id"], &again["downloadedBytes"]),
        (&json!("dl-1"), &json!(400))
    );
    // Nobody looks any more, and its end is still noticed.
    let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
        .await
        .expect("the finished download was announced")
        .unwrap();
    assert_eq!(event.event_type, "assets.updated");
    assert_eq!(event.payload["resource"], "provider");
    assert_eq!(*stage.provider.0.lock().unwrap(), 1);
    assert_eq!(stage.read("models").await["models"][2]["id"], "qwen3:4b");
    // It is here now, in the runner's words.
    let (status, refused) = stage.send(Method::POST, "models/pull", pull).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(refused["message"], "qwen3:4b is already installed");
    let (status, refused) = stage
        .send(Method::POST, "models/pull", json!({"model": "nobody:1b"}))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(refused["message"], "the hub has no model nobody:1b");
}

/// The runner picks the format unless it is told which, and one that knows
/// nothing of formats is sent nothing about them.
#[tokio::test]
async fn a_model_is_downloaded_in_the_format_that_is_named() {
    for (body, sent) in [
        (
            json!({"model": "qwen3:4b", "format": "mlx"}),
            json!({"model": "qwen3:4b", "format": "mlx"}),
        ),
        (
            json!({"model": "qwen3:4b", "format": " GGUF "}),
            json!({"model": "qwen3:4b", "format": "gguf"}),
        ),
        (
            json!({"model": "qwen3:4b", "format": "safetensors"}),
            json!({"model": "qwen3:4b", "format": "safetensors"}),
        ),
        (json!({"model": "qwen3:4b"}), json!({"model": "qwen3:4b"})),
        (
            json!({"model": "qwen3:4b", "format": null}),
            json!({"model": "qwen3:4b"}),
        ),
    ] {
        let stage = with_runner().await;
        let (status, download) = stage.send(Method::POST, "models/pull", body).await;
        assert_eq!(status, StatusCode::OK, "{download}");
        assert_eq!(download["model"], "qwen3:4b");
        assert_eq!(stage.kept.lock().unwrap().pulls, [sent]);
    }
}

#[tokio::test]
async fn a_format_no_model_comes_in_never_reaches_the_runner() {
    let running = with_runner().await;
    // Refused for its format before anybody looks for a runner to start.
    let absent = stage(nowhere(), Shared::default(), None).await;
    for stage in [&running, &absent] {
        for format in ["", " ", "zip", "../mlx", "gguf,mlx"] {
            let body = json!({"model": "qwen3:4b", "format": format});
            let (status, refused) = stage.send(Method::POST, "models/pull", body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{format:?}");
            assert_eq!(
                refused["message"], "Name one format, such as gguf or mlx.",
                "{format:?}"
            );
        }
        assert_eq!(stage.asked(), Vec::<String>::new());
    }
}

#[tokio::test]
async fn a_download_can_be_cancelled() {
    let stage = with_runner().await;
    stage.kept.lock().unwrap().looks = 100;
    let pull = json!({"model": "qwen3:4b"});
    stage.send(Method::POST, "models/pull", pull).await;
    let downloads = stage.read("downloads").await;
    assert_eq!(downloads["downloads"][0]["state"], "downloading");
    let (status, _) = stage
        .send(Method::DELETE, "downloads/dl-1", Value::Null)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(stage.read("downloads").await["downloads"], json!([]));
    let (status, _) = stage
        .send(Method::DELETE, "downloads/dl-9", Value::Null)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// Ids hold colons and slashes, which stay in one piece on the way.
#[tokio::test]
async fn models_are_unloaded_and_removed_by_their_whole_id() {
    let stage = with_runner().await;
    let (status, _) = stage
        .send(Method::POST, "models/qwen3:0.6b/unload", Value::Null)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(stage.read("models").await["models"][0]["loaded"], false);
    let (status, _) = stage
        .send(Method::DELETE, "models/acme%2Ftiny:1b", Value::Null)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(stage.kept.lock().unwrap().installed, ["qwen3:0.6b"]);
    assert_eq!(*stage.provider.0.lock().unwrap(), 1, "no longer offered");
    let (status, refused) = stage
        .send(Method::DELETE, "models/acme%2Ftiny:1b", Value::Null)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(refused["message"], "acme/tiny:1b is not installed");
    // No id leads out of the models.
    let before = stage.asked().len();
    let (status, _) = stage
        .send(Method::DELETE, "models/%2E%2E%2F", Value::Null)
        .await;
    assert_ne!(status, StatusCode::NO_CONTENT);
    assert!(
        stage.asked()[before..]
            .iter()
            .all(|line| line.starts_with("DELETE /models/")),
        "{:?}",
        stage.asked()
    );
}

/// The runner deletes a model in every format unless it is told which.
#[tokio::test]
async fn one_format_of_a_model_is_removed_when_it_is_named() {
    let stage = with_runner().await;
    let (status, _) = stage
        .send(
            Method::DELETE,
            "models/acme%2Ftiny:1b?format=mlx",
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(
        stage
            .asked()
            .contains(&"DELETE /models/acme%2Ftiny%3A1b?format=mlx".into()),
        "{:?}",
        stage.asked()
    );
    // A format that names nothing does not come to mean all of them.
    let before = stage.asked().len();
    let (status, _) = stage
        .send(Method::DELETE, "models/qwen3:0.6b?format=", Value::Null)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(stage.asked().len(), before);
    assert_eq!(stage.kept.lock().unwrap().installed, ["qwen3:0.6b"]);
}

#[tokio::test]
async fn the_engine_is_chosen_by_name() {
    let stage = with_runner().await;
    let (status, now) = stage
        .send(Method::POST, "engine", json!({"engine": "mlx"}))
        .await;
    assert_eq!((status, &now["engine"]), (StatusCode::OK, &json!("mlx")));
    let (status, refused) = stage
        .send(Method::POST, "engine", json!({"engine": "rack"}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refused["message"], "The rack engine needs Linux.");
    let (status, _) = stage
        .send(Method::POST, "engine", json!({"engine": "gpu"}))
        .await;
    assert!(status.is_client_error(), "{status}");
}

/// An agent's command may look, and change nothing.
#[tokio::test]
async fn an_agent_only_looks() {
    let stage = with_runner().await;
    for (method, path, body) in [
        (Method::POST, "start", Value::Null),
        (Method::POST, "stop", Value::Null),
        (Method::POST, "models/pull", json!({"model": "qwen3:4b"})),
        (Method::DELETE, "models/qwen3:0.6b", Value::Null),
        (Method::POST, "models/qwen3:0.6b/unload", Value::Null),
        (Method::DELETE, "downloads/dl-1", Value::Null),
        (Method::POST, "engine", json!({"engine": "mlx"})),
    ] {
        let (status, _) = stage.send_as(Sender::Agent, method, path, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
    }
    assert_eq!(stage.asked(), Vec::<String>::new());
    let (status, _) = stage
        .send_as(Sender::Agent, Method::GET, "models", Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn without_a_runner_every_read_says_so_and_changes_are_refused() {
    let stage = stage(nowhere(), Shared::default(), None).await;
    let status = stage.read("status").await;
    assert_eq!(
        (&status["installed"], &status["running"]),
        (&json!(false), &json!(false))
    );
    assert_eq!(status["installCommand"], runner_install_command());
    for path in ["catalog", "models"] {
        let answer = stage.read(path).await;
        assert_eq!(answer["running"], false, "{path}");
        assert_eq!(answer["models"], json!([]), "{path}");
        let message = answer["message"].as_str().unwrap();
        assert!(message.contains("pengby runner install"), "{message}");
    }
    assert_eq!(stage.read("downloads").await["running"], false);
    assert_eq!(stage.read("cluster").await["running"], false);
    // Nothing to start, so nothing to download with.
    for (path, body) in [
        ("start", Value::Null),
        ("models/pull", json!({"model": "qwen3:4b"})),
    ] {
        let (status, refused) = stage.send(Method::POST, path, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
        assert!(
            refused["message"]
                .as_str()
                .unwrap()
                .contains("isn't installed")
        );
    }
    for (method, path, body) in [
        (Method::DELETE, "models/qwen3:4b", Value::Null),
        (Method::POST, "models/qwen3:4b/unload", Value::Null),
        (Method::DELETE, "downloads/dl-1", Value::Null),
        (Method::POST, "engine", json!({"engine": "mlx"})),
    ] {
        let (status, refused) = stage.send(method, path, body).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{path}");
        assert!(
            refused["message"]
                .as_str()
                .unwrap()
                .contains("pengby runner start"),
            "{refused}"
        );
    }
    // One that is not running is already stopped.
    let (status, _) = stage.send(Method::POST, "stop", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn a_token_the_runner_does_not_know_is_said_and_never_shown() {
    let stage = with_runner().await;
    std::fs::write(stage.root.path().join("runner/token"), "stale-token").unwrap();
    let status = stage.read("status").await;
    assert_eq!(status["running"], true);
    let message = status["message"].as_str().unwrap();
    assert!(message.contains("PENGBY_RUNNER_HOME"), "{message}");
    let (code, refused) = stage.send(Method::GET, "models", Value::Null).await;
    assert_eq!(code, StatusCode::BAD_GATEWAY);
    assert!(!refused.to_string().contains("stale-token"));
}

/// A program that says why it cannot start is quoted.
#[cfg(unix)]
#[tokio::test]
async fn a_runner_that_fails_to_start_says_why() {
    let stage = stage(
        nowhere(),
        Shared::default(),
        Some("#!/bin/sh\necho \"error: no room for models on $1 $2 $3\" >&2\nexit 3\n"),
    )
    .await;
    assert_eq!(stage.read("status").await["installed"], true);
    let (status, refused) = stage.send(Method::POST, "start", Value::Null).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(
        refused["message"],
        "Pengby Model Runner didn't start: error: no room for models on serve --idle-exit 0"
    );
}

/// Started on the port and in the folder this server knows, kept from
/// Pengby's own secrets, and stopped through its API. The stop is over once
/// the runner has saved its things, which it does after its last answer.
#[cfg(unix)]
#[tokio::test]
async fn a_download_starts_the_runner_and_stop_ends_it() {
    // Answers as a runner does, with what python has at hand.
    const RUNNER: &str = r#"#!/usr/bin/env python3
import json, os, sys, threading, time
from http.server import BaseHTTPRequestHandler, HTTPServer
home = os.environ["PENGBY_RUNNER_HOME"]
note = os.path.join(home, "runner.json")
assert sys.argv[1:] == ["serve", "--idle-exit", "0"], sys.argv
class Runner(BaseHTTPRequestHandler):
    def answer(self):
        body = json.dumps({"id": "dl-7", "model_id": "qwen3:4b", "state": "queued"}).encode()
        self.send_response(200)
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    do_GET = answer
    def do_POST(self):
        self.rfile.read(int(self.headers.get("content-length") or 0))
        if self.path == "/api/v1/shutdown":
            assert self.headers["authorization"] == "Bearer runner-token"
            threading.Thread(target=server.shutdown).start()
        self.answer()
    def log_message(self, *args): pass
server = HTTPServer((os.environ["PENGBY_RUNNER_HOST"], int(os.environ["PENGBY_RUNNER_PORT"])), Runner)
open(note, "w").write("{}")
server.serve_forever()
server.server_close()
time.sleep(0.5)
open(os.path.join(home, "saved"), "w").close()
os.remove(note)
"#;
    let stage = stage(nowhere(), Shared::default(), Some(RUNNER)).await;
    let (status, download) = stage
        .send(Method::POST, "models/pull", json!({"model": "qwen3:4b"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{download}");
    assert_eq!(download["id"], "dl-7");
    assert_eq!(stage.read("status").await["running"], true);
    // A second start finds it there.
    let (status, _) = stage.send(Method::POST, "start", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    let (status, stopped) = stage.send(Method::POST, "stop", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{stopped}");
    assert_eq!(stopped["running"], false);
    assert!(stage.root.path().join("runner/saved").exists());
}

/// One that somebody else started stops as well, without its program; one
/// that wants another token stays, and the person hears why.
#[tokio::test]
async fn stop_asks_the_runner_itself() {
    let stage = with_runner().await;
    let token = stage.root.path().join("runner/token");
    std::fs::write(&token, "stale-token").unwrap();
    let (status, refused) = stage.send(Method::POST, "stop", Value::Null).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    let message = refused["message"].as_str().unwrap();
    assert!(message.contains("couldn't be told to stop"), "{message}");
    assert!(message.contains("PENGBY_RUNNER_HOME"), "{message}");
    assert_eq!(stage.read("status").await["running"], true);

    std::fs::write(&token, TOKEN).unwrap();
    let (status, stopped) = stage.send(Method::POST, "stop", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{stopped}");
    assert_eq!(stopped["running"], false);
    let asked = stage.asked();
    assert!(asked.contains(&"POST /shutdown".into()), "{asked:?}");
}

/// A chat shared with others is no way to this computer's models.
#[tokio::test]
async fn a_published_chat_reaches_no_runner() {
    let stage = with_runner().await;
    let chat = stage
        .runtime
        .create_thread(haarness_protocol::CreateThreadRequest {
            provider: Some("pengby-runner".into()),
            model: Some("qwen3:0.6b".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let scoped = BTreeMap::from([("x-pengby-remote-thread", chat.id.0.to_string())]);
    for path in ["runner/status", "runner/models"] {
        let mut request = stage
            .client
            .get(format!("{}/v1/{path}", stage.base))
            .bearer_auth("t");
        for (name, value) in &scoped {
            request = request.header(*name, value);
        }
        assert_eq!(request.send().await.unwrap().status(), 403, "{path}");
    }
}
