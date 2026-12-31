//! `/local-models` in the terminal: what it lists, what Enter and → do, and
//! how a download is followed. The server is a stand-in that keeps a runner.
use super::engines_tests::{Asked, asked_for, press, row_with, screen, serving, type_in};
use super::*;
use crate::state::{OptionsKind, Overlay};
use haarness_protocol::{ModelInfo, ProviderInfo, RUNNER_CAPABILITY};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const SIZE: (u32, u32) = (120, 40);

/// The runner the stand-in server speaks for.
struct Runner {
    program: bool,
    running: bool,
    engine: &'static str,
    installed: Vec<&'static str>,
    loaded: bool,
    /// The bytes that are here of a download of 1,000 MB.
    download: Option<u64>,
}

impl Runner {
    fn status(&self) -> Value {
        if !self.running {
            return json!({
                "installed": self.program, "running": false, "local": true,
                "url": "http://127.0.0.1:11440", "dashboardUrl": "http://127.0.0.1:11440/ui",
                "message": "It isn't there.",
                "installCommand": (!self.program).then_some("get-runner | sh"),
            });
        }
        json!({
            "installed": true, "running": true, "local": true,
            "url": "http://127.0.0.1:11440", "dashboardUrl": "http://127.0.0.1:11440/ui",
            "version": "0.4.0", "engine": self.engine,
            "engines": [
                {"engine": "mlx", "available": true, "detail": "Metal 4"},
                {"engine": "rack", "available": false, "detail": "Needs Linux"},
            ],
            "hardware": {"os": "macos", "chip": "Apple M5 Max", "gpus": ["Apple M5 Max"],
                         "memoryBytes": 137_438_953_472_u64, "unifiedMemory": true},
        })
    }

    fn answer(&mut self, line: &str, body: &Value) -> Option<Value> {
        Some(match line {
            "GET /v1/runner/status" => self.status(),
            "POST /v1/runner/start" => {
                self.running = true;
                self.status()
            }
            "POST /v1/runner/stop" => {
                self.running = false;
                self.status()
            }
            "POST /v1/runner/engine" => {
                self.engine = if body["engine"] == "mlx" {
                    "mlx"
                } else {
                    "auto"
                };
                self.status()
            }
            "GET /v1/runner/models" => json!({
                "running": self.running,
                "models": self.installed.iter().map(|copy| {
                    // `id@format` is a second copy, in another format.
                    let (id, format) = copy.split_once('@').unwrap_or((copy, "mlx"));
                    json!({
                        "id": id, "name": id, "format": format, "quantization": "4bit",
                        "engine": if format == "mlx" { "mlx" } else { "ggml" },
                        "sizeBytes": 2_300_000_000_u64, "contextLength": 40_960,
                        "capabilities": {"tools": true, "embeddings": id.contains("embed")},
                        "loaded": self.loaded && *copy == "qwen3:4b",
                    })
                }).collect::<Vec<_>>(),
            }),
            "GET /v1/runner/catalog" => json!({"running": self.running, "models": [
                {"id": "qwen3:4b", "name": "Qwen3 4B", "fit": "fits_fast"},
                {"id": "gemma3:12b", "name": "Gemma 3 12B", "format": "mlx", "quantization": "4bit",
                 "sizeBytes": 8_100_000_000_u64, "fit": "fits_tight",
                 "capabilities": {"tools": true, "vision": true}},
                {"id": "llama3.3:70b", "name": "Llama 3.3 70B", "fit": "cluster_split"},
                {"id": "deepseek-r2:671b", "name": "DeepSeek R2", "fit": "too_large",
                 "fitDetail": "Needs 400 GB of memory."},
            ]}),
            "GET /v1/runner/cluster" => json!({
                "running": true, "enabled": true,
                "peers": [{"id": "n2", "name": "laptop", "health": "online"}],
            }),
            "POST /v1/runner/models/pull" => {
                self.download = Some(400_000_000);
                self.downloading()
            }
            "GET /v1/runner/downloads" => json!({
                "running": self.running,
                "downloads": self.download.map(|_| vec![self.downloading()]).unwrap_or_default(),
            }),
            "DELETE /v1/runner/downloads/dl-1" => {
                self.download = None;
                Value::Null
            }
            "POST /v1/runner/models/qwen3%3A4b/unload" => {
                self.loaded = false;
                Value::Null
            }
            "DELETE /v1/runner/models/qwen3%3A4b?format=mlx" => {
                self.installed.retain(|id| *id != "qwen3:4b");
                Value::Null
            }
            _ => return None,
        })
    }

    fn downloading(&self) -> Value {
        let here = self.download.unwrap_or_default();
        json!({
            "id": "dl-1", "model": "gemma3:12b",
            "state": if here == 1_000_000_000 { "completed" } else { "downloading" },
            "totalBytes": 1_000_000_000, "downloadedBytes": here, "bytesPerSecond": 20_000_000.0,
        })
    }
}

type Shared = Arc<Mutex<Runner>>;

async fn stage(change: impl FnOnce(&mut Runner)) -> (App, crate::api::ApiClient, Asked, Shared) {
    let mut runner = Runner {
        program: true,
        running: true,
        engine: "auto",
        installed: vec!["qwen3:4b", "embed:300m"],
        loaded: true,
        download: None,
    };
    change(&mut runner);
    let runner = Arc::new(Mutex::new(runner));
    let kept = Arc::clone(&runner);
    let (client, asked) = serving(move |line, body| kept.lock().unwrap().answer(line, body)).await;
    let mut app = selector_fixture();
    app.server_info = Some(side_server_info(vec![RUNNER_CAPABILITY.into()]));
    (app, client, asked, runner)
}

/// Lets every request under way end and shows what it brought.
async fn settle(app: &mut App, client: &crate::api::ApiClient) {
    for _ in 0..500 {
        app.poll_local_models(client);
        if app.local_models.idle() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the runner's requests did not end");
}

fn choose(app: &mut App, value: &str) {
    let Overlay::Options { entries, .. } = &app.overlay else {
        panic!("no list is open");
    };
    app.selection = app
        .filtered_options(entries)
        .iter()
        .position(|entry| entry.value == value)
        .unwrap_or_else(|| panic!("no row {value}"));
}

fn kind(app: &App) -> Option<OptionsKind> {
    match &app.overlay {
        Overlay::Options { kind, .. } => Some(*kind),
        _ => None,
    }
}

/// The requests that change something, as `METHOD path`.
fn changes(asked: &Asked) -> Vec<String> {
    asked
        .lock()
        .unwrap()
        .iter()
        .map(|(line, _)| line.clone())
        .filter(|line| line.contains("/runner/") && !line.starts_with("GET"))
        .collect()
}

#[tokio::test]
async fn the_list_has_the_computer_its_models_and_the_hub_on_shelves() {
    for command in ["/local-models", "/runner"] {
        let (mut app, client, _, _) = stage(|_| {}).await;
        app.execute_command(command, &client).await.unwrap();
        assert!(screen(&app, SIZE).contains("Checking…"));
        settle(&mut app, &client).await;
        let drawn = screen(&app, SIZE);
        assert!(
            row_with(&drawn, "Pengby Model Runner").contains("Running · v0.4.0 · Auto"),
            "{drawn}"
        );
        assert!(
            row_with(&drawn, "Computer").contains("Apple M5 Max · 128 GB memory"),
            "{drawn}"
        );
        assert!(
            row_with(&drawn, "Cluster  ").contains("1 paired computer · laptop"),
            "{drawn}"
        );
        assert!(
            row_with(&drawn, "qwen3:4b").contains("In memory · 2.3 GB · MLX 4bit"),
            "{drawn}"
        );
        for (model, words) in [
            (
                "gemma3:12b",
                "Fits tight · 8.1 GB · MLX 4bit · Tools, Vision",
            ),
            ("llama3.3:70b", "Cluster"),
            ("deepseek-r2:671b", "Too large"),
        ] {
            assert!(row_with(&drawn, model).contains(words), "{drawn}");
        }
        let at = |words: &str| drawn.lines().position(|row| row.contains(words)).unwrap();
        assert!(at("Models on this computer") < at("qwen3:4b"), "{drawn}");
        assert!(at("embed:300m") < at("Pengby Model Hub"), "{drawn}");
        assert!(at("Pengby Model Hub") < at("gemma3:12b"), "{drawn}");
        // The hub does not offer again what is here.
        assert_eq!(drawn.matches("qwen3:4b").count(), 1, "{drawn}");
        // Narrow terminals and other languages keep every row inside.
        for size in [(60, 20), (40, 14)] {
            screen(&app, size);
        }
        app.language = crate::locale::Language::German;
        screen(&app, SIZE);
    }
}

#[tokio::test]
async fn enter_on_a_model_moves_the_chat_to_it() {
    let (mut app, client, asked, _) = stage(|_| {}).await;
    let mut thread = app.thread.clone();
    thread.provider = "pengby-runner".into();
    thread.model = "qwen3:4b".into();
    let model = ModelInfo {
        id: "qwen3:4b".into(),
        ..app.providers[0].models[0].clone()
    };
    app.providers.push(ProviderInfo {
        id: "pengby-runner".into(),
        name: "Pengby Model Runner".into(),
        authenticated: true,
        models: vec![model],
    });
    // A second server that also changes chats.
    let id = app.thread.id;
    let patched = json!(thread);
    let runner = Runner {
        program: true,
        running: true,
        engine: "auto",
        installed: vec!["qwen3:4b", "embed:300m"],
        loaded: false,
        download: None,
    };
    let runner = Mutex::new(runner);
    drop((client, asked));
    let (client, asked) = serving(move |line, body| {
        if line == format!("PATCH /v1/threads/{id}") {
            return Some(patched.clone());
        }
        runner.lock().unwrap().answer(line, body)
    })
    .await;
    app.execute_command("/local-models qwen", &client)
        .await
        .unwrap();
    settle(&mut app, &client).await;
    assert_eq!(app.overlay_filter, "qwen");
    press(&mut app, &client, KeyCode::Enter).await;
    assert!(kind(&app).is_none(), "the chat is back");
    let sent = asked_for(&asked, &format!("PATCH /v1/threads/{id}"));
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (&sent[0]["provider"], &sent[0]["model"]),
        (&json!("pengby-runner"), &json!("qwen3:4b"))
    );
    assert_eq!(app.thread.model, "qwen3:4b");

    // The chat's model is marked and chosen the next time.
    app.execute_command("/local-models", &client).await.unwrap();
    settle(&mut app, &client).await;
    assert!(row_with(&screen(&app, SIZE), "qwen3:4b").contains('●'));
    // One that only makes embeddings has nothing to say in a chat.
    choose(&mut app, "model:embed:300m");
    press(&mut app, &client, KeyCode::Enter).await;
    assert!(app.notice.contains("embeddings"), "{}", app.notice);
    assert_eq!(app.thread.model, "qwen3:4b");
}

#[tokio::test]
async fn a_download_shows_its_progress_until_the_model_is_here() {
    let (mut app, client, asked, runner) = stage(|_| {}).await;
    app.execute_command("/local-models", &client).await.unwrap();
    settle(&mut app, &client).await;
    choose(&mut app, "hub:gemma3:12b");
    press(&mut app, &client, KeyCode::Enter).await;
    settle(&mut app, &client).await;
    let drawn = screen(&app, SIZE);
    assert!(
        row_with(&drawn, "gemma3:12b")
            .contains("████░░░░░░ 40% · 400 MB of 1.0 GB · 20 MB/s · 30s left"),
        "{drawn}"
    );
    let at = |words: &str| drawn.lines().position(|row| row.contains(words)).unwrap();
    assert!(at("Downloading") < at("gemma3:12b"), "{drawn}");
    assert!(at("gemma3:12b") < at("Models on this computer"), "{drawn}");
    // Its row moved, and stays the chosen one.
    let Overlay::Options { entries, .. } = &app.overlay else {
        panic!("the list closed");
    };
    assert_eq!(entries[app.selection].value, "download:gemma3:12b");

    {
        let mut runner = runner.lock().unwrap();
        runner.download = Some(1_000_000_000);
        runner.installed.push("gemma3:12b");
    }
    app.local_models.hurry();
    settle(&mut app, &client).await;
    settle(&mut app, &client).await;
    let drawn = screen(&app, SIZE);
    assert!(!drawn.contains("Downloading"), "{drawn}");
    let at = |words: &str| drawn.lines().position(|row| row.contains(words)).unwrap();
    // The space after its id tells its row from the message that it is ready.
    assert!(
        at("Models on this computer") < at("gemma3:12b  "),
        "{drawn}"
    );
    assert!(at("gemma3:12b  ") < at("Pengby Model Hub"), "{drawn}");
    let toast = app.notification_toast.as_ref().expect("its end is said");
    assert_eq!(toast.message, "gemma3:12b is ready");
    assert_eq!(changes(&asked), ["POST /v1/runner/models/pull"]);
}

#[tokio::test]
async fn a_download_can_be_cancelled_from_its_own_page() {
    let (mut app, client, asked, _) = stage(|runner| runner.download = Some(100_000_000)).await;
    app.execute_command("/local-models", &client).await.unwrap();
    settle(&mut app, &client).await;
    choose(&mut app, "download:gemma3:12b");
    press(&mut app, &client, KeyCode::Enter).await;
    assert!(kind(&app) == Some(OptionsKind::LocalModelActions));
    assert!(screen(&app, SIZE).contains("10% · 100 MB of 1.0 GB"));
    press(&mut app, &client, KeyCode::Enter).await;
    settle(&mut app, &client).await;
    assert_eq!(changes(&asked), ["DELETE /v1/runner/downloads/dl-1"]);
    assert!(kind(&app) == Some(OptionsKind::LocalModels));
    assert!(!screen(&app, SIZE).contains("Downloading"));
    assert!(app.notification_toast.is_none(), "nothing is ready");
}

#[tokio::test]
async fn a_model_is_unloaded_and_deleted_only_after_a_question() {
    let (mut app, client, asked, _) = stage(|_| {}).await;
    app.execute_command("/local-models", &client).await.unwrap();
    settle(&mut app, &client).await;
    choose(&mut app, "model:qwen3:4b");
    press(&mut app, &client, KeyCode::Right).await;
    choose(&mut app, "unload:qwen3:4b");
    press(&mut app, &client, KeyCode::Enter).await;
    settle(&mut app, &client).await;
    assert!(!screen(&app, SIZE).contains("In memory"));

    // Enter twice on Delete deletes nothing: Cancel comes first.
    choose(&mut app, "model:qwen3:4b");
    press(&mut app, &client, KeyCode::Right).await;
    choose(&mut app, "delete:qwen3:4b");
    press(&mut app, &client, KeyCode::Enter).await;
    assert!(screen(&app, SIZE).contains("Delete qwen3:4b?"));
    press(&mut app, &client, KeyCode::Enter).await;
    assert_eq!(
        changes(&asked),
        ["POST /v1/runner/models/qwen3%3A4b/unload"]
    );
    press(&mut app, &client, KeyCode::Right).await;
    choose(&mut app, "delete:qwen3:4b");
    press(&mut app, &client, KeyCode::Enter).await;
    choose(&mut app, "delete-now:qwen3:4b");
    press(&mut app, &client, KeyCode::Enter).await;
    settle(&mut app, &client).await;
    assert_eq!(
        changes(&asked)[1],
        "DELETE /v1/runner/models/qwen3%3A4b?format=mlx"
    );
    let drawn = screen(&app, SIZE);
    let at = |words: &str| drawn.lines().position(|row| row.contains(words)).unwrap();
    assert!(at("Pengby Model Hub") < at("qwen3:4b"), "{drawn}");
}

/// The runner keeps a model in two formats under one id.
#[tokio::test]
async fn two_copies_of_a_model_are_two_rows_and_one_is_deleted_alone() {
    let (mut app, client, asked, _) =
        stage(|runner| runner.installed = vec!["qwen3:4b@gguf", "qwen3:4b"]).await;
    app.thread.provider = "pengby-runner".into();
    app.thread.model = "qwen3:4b".into();
    app.execute_command("/local-models", &client).await.unwrap();
    settle(&mut app, &client).await;
    let drawn = screen(&app, SIZE);
    assert!(
        !row_with(&drawn, "GGUF 4bit").contains("In memory"),
        "{drawn}"
    );
    assert!(
        row_with(&drawn, "MLX 4bit").contains("In memory"),
        "{drawn}"
    );
    // The chat runs on the one in memory.
    assert!(app.is_chat_local_model("model:qwen3:4b mlx"));
    assert!(!app.is_chat_local_model("model:qwen3:4b gguf"));

    choose(&mut app, "model:qwen3:4b mlx");
    press(&mut app, &client, KeyCode::Right).await;
    choose(&mut app, "delete:qwen3:4b mlx");
    press(&mut app, &client, KeyCode::Enter).await;
    let drawn = screen(&app, SIZE);
    assert!(drawn.contains("Delete qwen3:4b?"), "{drawn}");
    assert!(drawn.contains("MLX 4bit"), "{drawn}");
    choose(&mut app, "delete-now:qwen3:4b mlx");
    press(&mut app, &client, KeyCode::Enter).await;
    settle(&mut app, &client).await;
    assert_eq!(
        changes(&asked),
        ["DELETE /v1/runner/models/qwen3%3A4b?format=mlx"]
    );
    let drawn = screen(&app, SIZE);
    assert!(drawn.contains("GGUF 4bit"), "{drawn}");
    assert!(!drawn.contains("MLX 4bit · MLX"), "{drawn}");
}

#[tokio::test]
async fn a_model_too_large_says_so_before_it_is_downloaded() {
    let (mut app, client, asked, _) = stage(|_| {}).await;
    app.execute_command("/local-models", &client).await.unwrap();
    settle(&mut app, &client).await;
    choose(&mut app, "hub:deepseek-r2:671b");
    press(&mut app, &client, KeyCode::Enter).await;
    let drawn = screen(&app, SIZE);
    assert!(drawn.contains("Needs 400 GB of memory."), "{drawn}");
    assert!(drawn.contains("Download anyway"), "{drawn}");
    press(&mut app, &client, KeyCode::Esc).await;
    assert!(kind(&app) == Some(OptionsKind::LocalModels));
    assert_eq!(changes(&asked), Vec::<String>::new());
    press(&mut app, &client, KeyCode::Esc).await;
    assert!(kind(&app).is_none());
}

#[tokio::test]
async fn a_stopped_runner_is_started_and_its_engine_chosen() {
    let (mut app, client, asked, _) = stage(|runner| runner.running = false).await;
    app.execute_command("/runner", &client).await.unwrap();
    settle(&mut app, &client).await;
    let drawn = screen(&app, SIZE);
    assert!(
        row_with(&drawn, "Pengby Model Runner").contains("Stopped"),
        "{drawn}"
    );
    assert!(drawn.contains("It isn't there."), "{drawn}");
    choose(&mut app, "start");
    press(&mut app, &client, KeyCode::Enter).await;
    assert!(screen(&app, SIZE).contains("Starting…"));
    settle(&mut app, &client).await;
    settle(&mut app, &client).await;
    assert!(screen(&app, SIZE).contains("gemma3:12b"));

    choose(&mut app, "engine");
    press(&mut app, &client, KeyCode::Enter).await;
    let drawn = screen(&app, SIZE);
    assert!(row_with(&drawn, "Rack").contains("Needs Linux"), "{drawn}");
    choose(&mut app, "engine:mlx");
    press(&mut app, &client, KeyCode::Enter).await;
    settle(&mut app, &client).await;
    assert!(row_with(&screen(&app, SIZE), "Running").contains("MLX"));
    choose(&mut app, "stop");
    press(&mut app, &client, KeyCode::Enter).await;
    settle(&mut app, &client).await;
    assert!(screen(&app, SIZE).contains("Stopped"));
    assert_eq!(
        changes(&asked),
        [
            "POST /v1/runner/start",
            "POST /v1/runner/engine",
            "POST /v1/runner/stop"
        ]
    );
}

#[tokio::test]
async fn without_the_program_the_way_to_install_it_is_shown() {
    let (mut app, client, _, _) = stage(|runner| {
        runner.program = false;
        runner.running = false;
    })
    .await;
    app.execute_command("/local-models", &client).await.unwrap();
    settle(&mut app, &client).await;
    let drawn = screen(&app, SIZE);
    assert!(drawn.contains("Not installed"), "{drawn}");
    assert!(
        row_with(&drawn, "Copy command").contains("get-runner | sh"),
        "{drawn}"
    );
    assert!(!drawn.contains("Start "), "{drawn}");
}

/// The program is installed while the dialog is open: Check again finds it
/// and Enter starts it, and the search it was opened with is still there.
#[tokio::test]
async fn once_installed_the_next_enter_starts_it() {
    let (mut app, client, asked, runner) = stage(|runner| {
        runner.program = false;
        runner.running = false;
    })
    .await;
    app.execute_command("/local-models gemma", &client)
        .await
        .unwrap();
    settle(&mut app, &client).await;
    // The search hides nothing there is to do.
    assert!(screen(&app, SIZE).contains("Copy command"));
    runner.lock().unwrap().program = true;
    choose(&mut app, "again");
    press(&mut app, &client, KeyCode::Enter).await;
    settle(&mut app, &client).await;
    press(&mut app, &client, KeyCode::Enter).await;
    settle(&mut app, &client).await;
    settle(&mut app, &client).await;
    assert_eq!(changes(&asked), ["POST /v1/runner/start"]);
    assert_eq!(app.overlay_filter, "gemma");
    let drawn = screen(&app, SIZE);
    assert!(drawn.contains("gemma3:12b"), "{drawn}");
    assert!(!drawn.contains("llama3.3:70b"), "{drawn}");
}

/// The server finds a runner a few seconds after it starts. A model chosen
/// before that moves the chat as soon as the server offers it.
#[tokio::test]
async fn a_model_chosen_early_waits_for_the_server_to_offer_it() {
    let mut thread = selector_fixture().thread;
    thread.provider = "pengby-runner".into();
    thread.model = "qwen3:4b".into();
    let runner = Mutex::new(Runner {
        program: true,
        running: true,
        engine: "auto",
        installed: vec!["qwen3:4b"],
        loaded: false,
        download: None,
    });
    let patched = json!(thread);
    let (client, asked) = serving(move |line, body| match line {
        line if line.starts_with("PATCH /v1/threads/") => Some(patched.clone()),
        "POST /v1/providers/refresh" => Some(json!([])),
        line => runner.lock().unwrap().answer(line, body),
    })
    .await;
    let moves = || {
        let asked = asked.lock().unwrap();
        let moves = asked.iter().filter(|(line, _)| line.starts_with("PATCH"));
        moves.count()
    };
    let mut app = selector_fixture();
    app.server_info = Some(side_server_info(vec![RUNNER_CAPABILITY.into()]));
    let known = app.providers[0].models[0].clone();
    let offered = ProviderInfo {
        id: "pengby-runner".into(),
        name: "Pengby Model Runner".into(),
        authenticated: true,
        models: vec![ModelInfo {
            id: "qwen3:4b".into(),
            ..known
        }],
    };
    app.execute_command("/local-models", &client).await.unwrap();
    settle(&mut app, &client).await;
    choose(&mut app, "model:qwen3:4b");
    press(&mut app, &client, KeyCode::Enter).await;
    app.join_local_model(&client).await.unwrap();
    assert!(screen(&app, SIZE).contains("Working…"));
    assert_eq!(moves(), 0);
    app.providers.push(offered.clone());
    app.join_local_model(&client).await.unwrap();
    assert_eq!(moves(), 1);
    assert_eq!(app.thread.model, "qwen3:4b");
    assert!(kind(&app).is_none(), "the chat is back");

    // Closing the list takes the choice back.
    app.providers.clear();
    app.execute_command("/local-models", &client).await.unwrap();
    settle(&mut app, &client).await;
    choose(&mut app, "model:qwen3:4b");
    press(&mut app, &client, KeyCode::Enter).await;
    press(&mut app, &client, KeyCode::Esc).await;
    app.join_local_model(&client).await.unwrap();
    app.providers.push(offered);
    app.join_local_model(&client).await.unwrap();
    assert_eq!(moves(), 1);
}

#[tokio::test]
async fn what_the_server_refuses_is_said_in_the_dialog() {
    let (client, _) = serving(|_, _| None).await;
    let mut app = selector_fixture();
    app.server_info = Some(side_server_info(vec![RUNNER_CAPABILITY.into()]));
    app.execute_command("/local-models", &client).await.unwrap();
    settle(&mut app, &client).await;
    assert!(screen(&app, SIZE).contains("nothing at GET /v1/runner/"));
}

#[tokio::test]
async fn a_server_without_a_runner_is_not_asked() {
    let (client, asked) = serving(|_, _| None).await;
    let mut app = selector_fixture();
    app.server_info = Some(side_server_info(Vec::new()));
    type_in(&mut app, "/");
    assert!(
        !app.filtered_slash_entries("")
            .iter()
            .any(|entry| entry.name == "local-models")
    );
    app.execute_command("/local-models", &client).await.unwrap();
    assert_eq!(app.notice, "This server can't run local models");
    assert!(kind(&app).is_none());
    assert!(asked.lock().unwrap().is_empty());
}
