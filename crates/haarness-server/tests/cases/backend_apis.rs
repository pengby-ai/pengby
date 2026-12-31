//! Pinned chats, the project folder's branches and rewritten drafts, over
//! HTTP as clients use them.
use super::*;
use haarness_protocol::{
    PromptEnhanceRequest, PromptEnhanceResponse, ThreadId, VcsBranchesResponse, VcsCheckoutRequest,
    VcsCheckoutResponse,
};
use reqwest::{Method, StatusCode};
use serde_json::json;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
};

const TOKEN: &str = "backend-token";

/// Rewrites drafts with the answers it was given, and never finishes a turn.
#[derive(Default)]
struct Scripted {
    answers: Mutex<VecDeque<CoreResult<&'static str>>>,
    asked: Mutex<Vec<ProviderRequest>>,
}
#[async_trait]
impl ModelProvider for Scripted {
    fn id(&self) -> &str {
        "scripted"
    }
    fn info(&self) -> ProviderInfo {
        ProviderInfo {
            id: "scripted".into(),
            name: "Scripted".into(),
            authenticated: true,
            models: ["small", "large"]
                .map(|id| ModelInfo {
                    id: id.into(),
                    display_name: id.into(),
                    reasoning: true,
                    reasoning_efforts: vec!["low".into(), "high".into()],
                    images: false,
                    video: false,
                    tools: true,
                    context_window: None,
                    max_output_tokens: Some(64_000),
                    pricing: None,
                    ..ModelInfo::default()
                })
                .into(),
        }
    }
    async fn stream(
        &self,
        request: ProviderRequest,
        cancel: CancellationToken,
    ) -> CoreResult<ProviderStream> {
        let drafting = request.messages.iter().any(|message| {
            matches!(message, ProviderMessage::Text { content, .. } if content.starts_with("<draft>"))
        });
        if !drafting {
            return Ok(stream::once(async move {
                cancel.cancelled().await;
                Err(CoreError::Cancelled)
            })
            .boxed());
        }
        self.asked.lock().unwrap().push(request);
        let text = self
            .answers
            .lock()
            .unwrap()
            .pop_front()
            .expect("an unexpected request")?;
        Ok(stream::iter([
            Ok(ProviderEvent::TextDelta(text.into())),
            Ok(ProviderEvent::Finished {
                reason: "completed".into(),
            }),
        ])
        .boxed())
    }
}

pub(super) struct Server {
    root: PathBuf,
    pub(super) folder: PathBuf,
    base: String,
    provider: Arc<Scripted>,
    pub(super) runtime: Arc<AgentRuntime>,
    client: reqwest::Client,
    _handle: haarness_server::ServerHandle,
}
impl Server {
    /// A server over a project whose `main` and `topic` differ in one file.
    pub(super) async fn start(trusted: bool, small_model: Option<&str>) -> Self {
        Self::configured(
            trusted,
            RuntimeConfig {
                default_provider: Some("scripted".into()),
                default_model: Some("large".into()),
                small_model: small_model.map(str::to_owned),
                ..RuntimeConfig::default()
            },
        )
        .await
    }

    async fn configured(trusted: bool, config: RuntimeConfig) -> Self {
        let root = std::env::temp_dir().join(format!("pengby-backend-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(root.join("project")).unwrap();
        let root = dunce::canonicalize(&root).unwrap();
        let folder = root.join("project");
        git(&folder, &["init", "--quiet", "--initial-branch=main"]);
        for (key, value) in [
            ("core.autocrlf", "false"),
            ("commit.gpgSign", "false"),
            ("user.email", "test@example.invalid"),
            ("user.name", "Pengby Test"),
        ] {
            git(&folder, &["config", key, value]);
        }
        std::fs::write(folder.join("shared.txt"), "main\n").unwrap();
        git(&folder, &["add", "."]);
        git(&folder, &["commit", "--quiet", "--message", "Start"]);
        git(&folder, &["switch", "--quiet", "--create", "topic"]);
        std::fs::write(folder.join("shared.txt"), "topic\n").unwrap();
        git(
            &folder,
            &["commit", "--quiet", "--all", "--message", "Change"],
        );
        git(&folder, &["switch", "--quiet", "main"]);

        let provider = Arc::new(Scripted::default());
        let runtime = Arc::new(AgentRuntime::with_config(
            Arc::new(SqliteStore::open(root.join("chats.db")).unwrap()),
            Arc::new(StaticProviderRegistry::new([
                provider.clone() as Arc<dyn ModelProvider>
            ])),
            Arc::new(EmptyToolRegistry),
            EventBus::new(256),
            folder.clone(),
            String::new(),
            config,
        ));
        runtime.set_preferences_dir(root.join("config"));
        let handle = serve(
            TcpListener::bind("127.0.0.1:0").await.unwrap(),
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
                workspace: folder.clone(),
                project_trusted: trusted,
                language: None,
                engines: None,
                runner: None,
            },
        )
        .await
        .unwrap();
        Self {
            base: format!("http://{}/v1", handle.address),
            root,
            folder,
            provider,
            runtime,
            client: reqwest::Client::new(),
            _handle: handle,
        }
    }

    pub(super) fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        self.client
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(TOKEN)
    }

    pub(super) async fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> T {
        self.request(Method::GET, path)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    pub(super) async fn chat(&self, title: &str) -> Thread {
        self.request(Method::POST, "/threads")
            .json(&json!({"title": title, "provider": "scripted", "model": "large"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn switch(&self, request: VcsCheckoutRequest) -> (StatusCode, Value) {
        let response = self
            .request(Method::POST, "/vcs/checkout")
            .json(&request)
            .send()
            .await
            .unwrap();
        (response.status(), response.json().await.unwrap())
    }

    async fn enhance(&self, draft: &str, thread: Option<ThreadId>) -> (StatusCode, Value) {
        let response = self
            .request(Method::POST, "/prompt/enhance")
            .json(&PromptEnhanceRequest {
                draft: draft.into(),
                thread_id: thread,
            })
            .send()
            .await
            .unwrap();
        (response.status(), response.json().await.unwrap())
    }

    fn answers(&self, answers: impl IntoIterator<Item = CoreResult<&'static str>>) {
        self.provider.answers.lock().unwrap().extend(answers);
    }

    fn models_asked(&self) -> Vec<String> {
        std::mem::take(&mut *self.provider.asked.lock().unwrap())
            .into_iter()
            .map(|request| request.model)
            .collect()
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub(super) fn git(folder: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn to(branch: &str) -> VcsCheckoutRequest {
    VcsCheckoutRequest {
        branch: branch.into(),
        ..VcsCheckoutRequest::default()
    }
}

#[tokio::test]
async fn a_pinned_chat_is_told_kept_filtered_and_listed_first() {
    let server = Server::start(true, None).await;
    let info: ServerInfo = server.get("/info").await;
    for capability in [
        haarness_protocol::PINNED_CHATS_CAPABILITY,
        haarness_protocol::VCS_BRANCHES_CAPABILITY,
        haarness_protocol::PROMPT_ENHANCE_CAPABILITY,
        haarness_protocol::MCP_IDLE_CAPABILITY,
    ] {
        assert!(
            info.capabilities.iter().any(|known| known == capability),
            "{capability}"
        );
    }

    let (first, second, third) = (
        server.chat("First").await,
        server.chat("Second").await,
        server.chat("Third").await,
    );
    assert!(!first.pinned);
    let mut events = server
        .request(Method::GET, "/events")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .bytes_stream();
    let pinned: Thread = server
        .request(Method::PATCH, &format!("/threads/{}", first.id))
        .json(&json!({"pinned": true}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(pinned.pinned);
    assert_eq!(
        (pinned.title.as_str(), pinned.updated_at),
        ("First", first.updated_at),
        "a pin is no activity in the chat"
    );
    let told = tokio::time::timeout(Duration::from_secs(20), async {
        let mut seen = String::new();
        while let Some(chunk) = events.next().await {
            seen.push_str(&String::from_utf8_lossy(&chunk.unwrap()));
            if seen
                .lines()
                .any(|line| line.contains("thread.updated") && line.contains(r#""pinned":true"#))
            {
                return true;
            }
        }
        false
    })
    .await;
    assert_eq!(told, Ok(true));

    let titles = async |query: &str| -> Vec<String> {
        server
            .get::<Vec<Thread>>(&format!("/threads{query}"))
            .await
            .into_iter()
            .map(|thread| thread.title)
            .collect()
    };
    assert_eq!(titles("").await, ["Third", "Second", "First"]);
    assert_eq!(titles("?sort=pinned").await, ["First", "Third", "Second"]);
    assert_eq!(titles("?pinned=true").await, ["First"]);
    assert_eq!(titles("?pinned=false").await, ["Third", "Second"]);

    // Other changes leave the pin alone, and it can be taken off again.
    for (change, expected) in [
        (json!({"title": "Renamed"}), true),
        (json!({"pinned": false}), false),
    ] {
        server
            .request(Method::PATCH, &format!("/threads/{}", first.id))
            .json(&change)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let read: Thread = server.get(&format!("/threads/{}", first.id)).await;
        assert_eq!((read.pinned, read.title.as_str()), (expected, "Renamed"));
    }
    drop((second, third));
}

#[tokio::test]
async fn the_folder_switches_branches_and_uncommitted_work_is_never_lost() {
    let server = Server::start(true, None).await;
    let listing: VcsBranchesResponse = server.get("/vcs/branches").await;
    assert!(listing.repository);
    assert_eq!(listing.current.as_deref(), Some("main"));
    assert_eq!(listing.dirty, Some(false));
    assert_eq!(listing.branches.len(), 2);

    let (status, moved) = server.switch(to("topic")).await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    let moved: VcsCheckoutResponse = serde_json::from_value(moved).unwrap();
    assert_eq!(
        (moved.branch.as_str(), moved.previous.as_deref()),
        ("topic", Some("main"))
    );
    let info: ServerInfo = server.get("/info").await;
    assert_eq!(info.git_branch.as_deref(), Some("topic"));

    let shared = server.folder.join("shared.txt");
    std::fs::write(&shared, "mine\n").unwrap();
    std::fs::write(server.folder.join("new.txt"), "new\n").unwrap();
    let listing: VcsBranchesResponse = server.get("/vcs/branches").await;
    assert_eq!(
        (
            listing.dirty,
            listing.changed_files,
            listing.untracked_files
        ),
        (Some(true), 1, 1)
    );
    let (status, refused) = server.switch(to("main")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(
        refused["message"].as_str().unwrap().contains("shared.txt"),
        "{refused}"
    );
    assert_eq!(std::fs::read_to_string(&shared).unwrap(), "mine\n");

    // A new branch from here takes the work along.
    let (status, made) = server
        .switch(VcsCheckoutRequest {
            branch: "fix/one".into(),
            create: true,
            base: None,
        })
        .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["created"], json!(true));
    assert_eq!(std::fs::read_to_string(&shared).unwrap(), "mine\n");
    assert_eq!(server.switch(to("nowhere")).await.0, StatusCode::NOT_FOUND);
    assert_eq!(server.switch(to(" ")).await.0, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_working_chat_an_untrusted_project_and_a_guest_keep_the_branch() {
    let server = Server::start(true, None).await;
    let chat = server.chat("Long task").await;
    let turn: Turn = server
        .request(Method::POST, &format!("/threads/{}/turns", chat.id))
        .json(&json!({"text": "work on this", "requestId": uuid::Uuid::now_v7()}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let (status, refused) = server.switch(to("topic")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(
        refused["message"].as_str().unwrap().contains("Long task"),
        "{refused}"
    );
    server
        .request(Method::POST, &format!("/turns/{}/interrupt", turn.id))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(20), async {
        while !server.runtime.active_turns().await.unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();

    // Someone a chat was published to sees its changes, and neither the
    // repository's branches nor a way to move the owner's files about.
    let guest = |method, path| {
        server
            .request(method, path)
            .header("x-pengby-remote-thread", chat.id.to_string())
    };
    assert!(
        guest(Method::GET, "/vcs/diff")
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    for request in [
        guest(Method::GET, "/vcs/branches"),
        guest(Method::POST, "/vcs/checkout").json(&to("topic")),
        guest(Method::POST, "/prompt/enhance").json(&json!({"draft": "x"})),
    ] {
        assert_eq!(
            request.send().await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
    }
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
            .any(|known| known.starts_with("vcs-branches") || known.starts_with("prompt-enhance"))
    );
    assert_eq!(server.switch(to("topic")).await.0, StatusCode::OK);

    let untrusted = Server::start(false, None).await;
    let listing: VcsBranchesResponse = untrusted.get("/vcs/branches?fetch=true").await;
    assert_eq!((listing.branches.len(), listing.fetching), (2, false));
    assert!(listing.fetch_error.unwrap().contains("trust"));
    assert_eq!(untrusted.switch(to("topic")).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_fetch_runs_behind_the_listing_and_says_when_it_failed() {
    let server = Server::start(true, None).await;
    let remote = server.root.join("remote.git");
    let remote = remote.to_str().unwrap();
    git(&server.folder, &["clone", "--quiet", "--bare", ".", remote]);
    git(&server.folder, &["remote", "add", "origin", remote]);
    let settled = async || {
        tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                let listing: VcsBranchesResponse = server.get("/vcs/branches").await;
                if !listing.fetching {
                    return listing;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap()
    };
    let at_once: VcsBranchesResponse = server.get("/vcs/branches?fetch=true").await;
    assert!(at_once.branches.iter().any(|branch| branch.current));
    let listing = settled().await;
    assert_eq!(listing.fetch_error, None);
    assert!(
        listing
            .branches
            .iter()
            .any(|branch| branch.name == "origin/topic"
                && branch.remote.as_deref() == Some("origin"))
    );

    std::fs::remove_dir_all(remote).unwrap();
    let _: VcsBranchesResponse = server.get("/vcs/branches?fetch=true").await;
    let listing = settled().await;
    assert!(listing.fetch_error.is_some());
    // What was known stays listed.
    assert!(
        listing
            .branches
            .iter()
            .any(|branch| branch.name == "origin/topic")
    );
}

#[tokio::test]
async fn a_draft_is_rewritten_by_the_small_model_and_what_it_points_at_stays() {
    let server = Server::start(true, Some("scripted/small")).await;
    server.answers([Ok(
        "<draft>\nFix the crash in @src/main.rs and run `make check`.\n</draft>",
    )]);
    let (status, answer) = server
        .enhance("/review fix crash @src/main.rs then `make check`", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let answer: PromptEnhanceResponse = serde_json::from_value(answer).unwrap();
    assert_eq!(
        (
            answer.text.as_str(),
            answer.provider.as_str(),
            answer.model.as_str()
        ),
        (
            "/review Fix the crash in @src/main.rs and run `make check`.",
            "scripted",
            "small"
        )
    );
    {
        let asked = server.provider.asked.lock().unwrap();
        let ProviderMessage::Text { content, .. } = &asked[0].messages[0] else {
            panic!("the draft is text");
        };
        // The command is the client's; the model never sees it.
        assert!(!content.contains("/review"), "{content}");
        assert!(asked[0].tools.is_empty());
        assert_eq!(asked[0].reasoning_effort.as_deref(), Some("low"));
    }
    server.models_asked();

    // A mention that was dropped is asked for once more, by name.
    server.answers([Ok("Fix the crash."), Ok("Fix the crash in @src/main.rs.")]);
    let (status, answer) = server.enhance("fix crash @src/main.rs", None).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["text"], "Fix the crash in @src/main.rs.");
    {
        let asked = server.provider.asked.lock().unwrap();
        let Some(ProviderMessage::Text { content, .. }) = asked[1].messages.last() else {
            panic!("the correction is text");
        };
        assert!(content.contains("@src/main.rs"), "{content}");
    }
    assert_eq!(server.models_asked(), ["small", "small"]);
}

#[tokio::test]
async fn the_chats_model_steps_in_and_a_rewrite_that_lost_something_is_an_error() {
    let server = Server::start(true, Some("scripted/small")).await;
    let chat = server.chat("Draft").await;
    server.answers([
        Err(CoreError::Provider("overloaded".into())),
        Ok("Fix the crash."),
    ]);
    let (status, answer) = server.enhance("fix crash", Some(chat.id)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["model"], "large");
    assert_eq!(server.models_asked(), ["small", "large"]);

    server.answers([
        Ok("Fix it."),
        Ok("Fix it."),
        Ok("Fix it with @explore."),
        Ok("Fix it with @explore."),
    ]);
    let (status, refused) = server.enhance("fix src/main.rs", Some(chat.id)).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert!(
        refused["message"].as_str().unwrap().contains("src/main.rs"),
        "{refused}"
    );
    assert_eq!(server.models_asked().len(), 4);

    for draft in ["", "  ", "/review ", "!make check"] {
        assert_eq!(
            server.enhance(draft, None).await.0,
            StatusCode::BAD_REQUEST,
            "{draft:?}"
        );
    }
    let missing = ThreadId(uuid::Uuid::now_v7());
    assert_eq!(
        server.enhance("fix it", Some(missing)).await.0,
        StatusCode::NOT_FOUND
    );
    assert!(server.models_asked().is_empty());
}

/// What `/info` says a new chat gets, as `provider/model`, and what the
/// configuration alone says.
async fn selected(server: &Server) -> (Option<String>, Option<String>) {
    let info: ServerInfo = server.get("/info").await;
    (
        info.selected_provider
            .zip(info.selected_model)
            .map(|(provider, model)| format!("{provider}/{model}")),
        info.default_model,
    )
}

#[tokio::test]
async fn the_picked_model_is_kept_for_every_client_and_told_with_the_info() {
    let server = Server::configured(true, RuntimeConfig::default()).await;
    let put = async |body: Value| {
        let response = server
            .request(Method::PUT, "/preferences/model")
            .json(&body)
            .send()
            .await
            .unwrap();
        (response.status(), response.json::<Value>().await.unwrap())
    };
    let info: ServerInfo = server.get("/info").await;
    assert!(
        info.capabilities
            .iter()
            .any(|known| known == haarness_protocol::SELECTED_MODEL_CAPABILITY)
    );
    // Nothing picked: the automatic choice, which is what a new chat gets.
    let kept: Value = server.get("/preferences/model").await;
    assert_eq!(kept, json!({"preference": null}));
    assert_eq!(
        selected(&server).await,
        (Some("scripted/small".into()), None)
    );
    let thread: Thread = server
        .request(Method::POST, "/threads")
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!((&*thread.provider, &*thread.model), ("scripted", "small"));

    // A terminal UI from before picks were kept here tells its last one.
    let config = server.root.join("config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("tui-state.toml"),
        "model_recents = [\"gone/model\", \"scripted/large\"]\n",
    )
    .unwrap();
    assert_eq!(
        selected(&server).await,
        (Some("scripted/large".into()), None)
    );

    // Refused as a bad request, and nothing kept.
    for body in [
        json!({"provider": "", "model": "small"}),
        json!({"provider": "scripted", "model": "  "}),
        json!({"provider": "scripted", "model": "sm\u{7}all"}),
        json!({"provider": "scripted", "model": "x".repeat(4096)}),
    ] {
        let (status, answer) = put(body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body} {answer}");
    }
    assert!(!config.join("selected-model.json").exists());

    let picked = json!({"provider": "scripted", "model": "small"});
    let (status, answer) = put(json!({"provider": " scripted ", "model": "small"})).await;
    assert_eq!(
        (status, &answer),
        (StatusCode::OK, &json!({"preference": picked}))
    );
    let kept: Value = server.get("/preferences/model").await;
    assert_eq!(kept, json!({"preference": picked}));
    // The configured default stays what the configuration says: none.
    assert_eq!(
        selected(&server).await,
        (Some("scripted/small".into()), None)
    );

    // A model no provider lists now is kept, and passed over until it is.
    assert_eq!(
        put(json!({"provider": "scripted", "model": "later"}))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        selected(&server).await,
        (Some("scripted/large".into()), None)
    );
}

#[tokio::test]
async fn a_configured_model_comes_before_a_picked_one() {
    let server = Server::start(true, None).await;
    let response = server
        .request(Method::PUT, "/preferences/model")
        .json(&json!({"provider": "scripted", "model": "small"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        selected(&server).await,
        (Some("scripted/large".into()), Some("large".into()))
    );
}

/// Someone a single chat was published to neither changes nor reads what the
/// owner picked for every new chat.
#[tokio::test]
async fn a_published_chat_has_no_part_in_the_picked_model() {
    let server = Server::configured(true, RuntimeConfig::default()).await;
    let chat = server.chat("Shared").await;
    for header in ["x-pengby-remote-thread", "x-haarness-remote-thread"] {
        let guest = |method, path| {
            server
                .request(method, path)
                .header(header, chat.id.to_string())
        };
        for request in [
            guest(Method::GET, "/preferences/model"),
            guest(Method::PUT, "/preferences/model")
                .json(&json!({"provider": "scripted", "model": "large"})),
        ] {
            assert_eq!(
                request.send().await.unwrap().status(),
                StatusCode::FORBIDDEN
            );
        }
        let info = guest(Method::GET, "/info").send().await.unwrap();
        assert_eq!(info.status(), StatusCode::OK);
        let info: Value = info.json().await.unwrap();
        assert!(info.get("selectedProvider").is_none() && info.get("selectedModel").is_none());
        assert!(!info["capabilities"].to_string().contains("selected-model"));
    }
    let kept: Value = server.get("/preferences/model").await;
    assert_eq!(kept, json!({"preference": null}));
    // Nor does anyone without the server's token.
    let stranger = server
        .client
        .put(format!("{}/preferences/model", server.base))
        .json(&json!({"provider": "scripted", "model": "large"}))
        .send()
        .await
        .unwrap();
    assert_eq!(stranger.status(), StatusCode::UNAUTHORIZED);
}
