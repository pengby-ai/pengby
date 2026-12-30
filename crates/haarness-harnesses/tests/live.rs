//! The real programs, as they are installed and signed in on this machine:
//!
//! ```text
//! cargo test -p haarness-harnesses --test live -- --ignored --nocapture
//! ```
//!
//! Each test uses a little of the account's plan and leaves a short session
//! in the engine's history. An engine that is not installed is passed over.
#![cfg(unix)]

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use haarness_harnesses::{
    ApprovalDecision, ApprovalOutcome, ApprovalRequest, EngineInstance, HarnessEvent, HarnessHost,
    HarnessSession, HostMcp, QuestionReply, QuestionRequest, Resume, SessionOptions, TurnEvents,
    detect::{Detector, find_program},
    normalize::StopReason,
    open_session,
    supervisor::{ProcessObserver, Unobserved},
};
use haarness_protocol::{ApprovalMode, EngineAuthStatus, PermissionOptionKind};
use parking_lot::Mutex;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Small and quick settings for each engine.
fn engine(driver: &str) -> Option<EngineInstance> {
    let config = match driver {
        "claude-code" => json!({"enabled": true, "model": "haiku"}),
        _ => json!({"enabled": true}),
    };
    let instance = EngineInstance::new(driver, serde_json::from_value(config).unwrap()).unwrap();
    if find_program(&instance).is_none() {
        println!("{driver} is not installed here");
        return None;
    }
    Some(instance)
}

struct Host {
    answer: Mutex<fn(&ApprovalRequest) -> ApprovalOutcome>,
    asked: Mutex<Vec<ApprovalRequest>>,
}

impl Host {
    fn new(answer: fn(&ApprovalRequest) -> ApprovalOutcome) -> Arc<Self> {
        Arc::new(Self {
            answer: Mutex::new(answer),
            asked: Mutex::default(),
        })
    }
}

impl ProcessObserver for Host {}

#[async_trait]
impl HarnessHost for Host {
    async fn approve(&self, request: ApprovalRequest) -> ApprovalDecision {
        let outcome = (self.answer.lock())(&request);
        println!(
            "  asked: {} {:?} options {:?} -> {outcome:?}",
            request.canonical_tool,
            request.title,
            request
                .options
                .iter()
                .map(|option| &option.label)
                .collect::<Vec<_>>()
        );
        self.asked.lock().push(request);
        ApprovalDecision {
            outcome,
            message: Some("Not this one. Go on without it.".into()),
        }
    }

    async fn ask(&self, _request: QuestionRequest) -> QuestionReply {
        QuestionReply::Dismissed
    }
}

async fn within<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(100), work)
        .await
        .expect("took too long")
}

async fn all(mut events: TurnEvents) -> (Vec<HarnessEvent>, String, StopReason) {
    let mut seen = Vec::new();
    loop {
        let event = within(events.recv()).await.expect("no end");
        seen.push(event);
        if let Some(HarnessEvent::Done {
            text, stop_reason, ..
        }) = seen.last()
        {
            let (text, reason) = (text.trim().to_owned(), *stop_reason);
            return (seen, text, reason);
        }
    }
}

async fn run(session: &Arc<dyn HarnessSession>, text: &str) -> (Vec<HarnessEvent>, String) {
    let (events, said, reason) = all(within(session.prompt(text.into())).await.unwrap()).await;
    assert_eq!(reason, StopReason::Completed, "{events:#?}");
    (events, said)
}

fn folder() -> (tempfile::TempDir, SessionOptions) {
    let folder = tempfile::Builder::new()
        .prefix("pengby-live-")
        .tempdir()
        .unwrap();
    let options = SessionOptions {
        cwd: folder.path().canonicalize().unwrap(),
        effort: Some("low".into()),
        ..SessionOptions::default()
    };
    (folder, options)
}

async fn detects_and_answers(driver: &str) {
    let Some(instance) = engine(driver) else {
        return;
    };
    let detector = Detector::new();
    let looked = Instant::now();
    let status = detector.statuses(std::slice::from_ref(&instance)).remove(0);
    println!(
        "{driver}: found in {:?}, sign-in {:?}",
        looked.elapsed(),
        status.auth.status
    );
    assert!(status.available);
    let observer: Arc<dyn ProcessObserver> = Arc::new(Unobserved);
    let asked = Instant::now();
    let info = detector.probe(&instance, &observer).await;
    println!(
        "{driver}: probed in {:?}: version {:?}, {:?}, {} models (usual {:?}), modes {:?}, {} limits",
        asked.elapsed(),
        info.version,
        info.auth_status,
        info.models.len(),
        info.default_model,
        info.modes.iter().map(|mode| &mode.id).collect::<Vec<_>>(),
        info.quotas.len(),
    );
    assert_eq!(info.error, None);
    assert_eq!(info.auth_status, EngineAuthStatus::Authenticated);
    assert!(info.version.is_some() && !info.models.is_empty());

    let (_folder, options) = folder();
    let host = Host::new(|_| ApprovalOutcome::Reject);
    let opened = Instant::now();
    let session = open_session(&Detector::new(), &instance, options, host)
        .await
        .unwrap();
    println!("{driver}: open in {:?}", opened.elapsed());
    let prompted = Instant::now();
    let (events, said) = run(&session, "Reply with exactly: OK").await;
    println!("{driver}: said {said:?} in {:?}", prompted.elapsed());
    assert_eq!(said, "OK");
    let Some(HarnessEvent::Done {
        usage: Some(usage), ..
    }) = events.last()
    else {
        panic!("no usage");
    };
    println!("{driver}: {usage:?}");
    assert!(usage.input_tokens >= usage.cache_read_tokens && usage.output_tokens > 0);
    within(session.shutdown()).await;
    assert!(!session.is_usable());
}

/// A yes, a no with a reason, a lasting yes, a stop, and going on after it.
async fn holds_to_answers(driver: &str) {
    let Some(instance) = engine(driver) else {
        return;
    };
    let (folder, mut options) = folder();
    options.approval_mode = ApprovalMode::Review;
    let there = |name: &str| folder.path().join(name).exists();
    let host = Host::new(|_| ApprovalOutcome::AllowOnce);
    let session = open_session(&Detector::new(), &instance, options, host.clone())
        .await
        .unwrap();

    let (events, _) = run(
        &session,
        "Create the file hello.txt with the text 'hi' using your file writing or patch tool, not the shell. \
         Then reply with: OK",
    )
    .await;
    assert!(there("hello.txt"), "{events:#?}");
    let change = events.iter().find_map(|event| match event {
        HarnessEvent::ToolEnd { diffs, .. } => diffs.first(),
        _ => None,
    });
    println!("{driver}: change {change:?}");
    assert_eq!(change.unwrap().file, "hello.txt");
    // Antigravity's own permission settings may allow edits in the project.
    assert!(
        driver == "antigravity" || !host.asked.lock().is_empty(),
        "it wrote without asking"
    );

    *host.answer.lock() = |_| ApprovalOutcome::Reject;
    let (events, said) = run(
        &session,
        "Run the shell command `touch refused.txt` once. If it is not allowed, do not try anything else, \
         just say so.",
    )
    .await;
    println!("{driver}: refused, said {said:?}");
    assert!(!there("refused.txt"));
    let failed = events
        .iter()
        .any(|event| matches!(event, HarnessEvent::ToolEnd { error: Some(_), .. }));
    assert!(failed, "{events:#?}");

    // Never one that outlives the session: that would go into the settings
    // of the person who runs this.
    *host.answer.lock() = |request| {
        let for_now = request.options.iter().find(|option| {
            option.kind == PermissionOptionKind::AllowAlways
                && option.label.ends_with("for this session")
        });
        for_now.map_or(ApprovalOutcome::AllowOnce, |option| {
            ApprovalOutcome::Choice(option.id.clone())
        })
    };
    run(
        &session,
        "This time it is allowed: run the shell command `touch always.txt`, then reply with: OK",
    )
    .await;
    assert!(there("always.txt"));

    let mut events = within(session.prompt(
        "Run the shell command `sleep 45` in the foreground and wait for it. Then reply with: OK".into(),
    ))
    .await
    .unwrap();
    loop {
        let event = within(events.recv()).await.unwrap();
        if matches!(event, HarnessEvent::ToolStart { .. }) {
            break;
        }
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let stopped = Instant::now();
    within(session.interrupt()).await.unwrap();
    println!(
        "{driver}: stopped in {:?}, still open: {}",
        stopped.elapsed(),
        session.is_usable()
    );
    assert_eq!(all(events).await.2, StopReason::Cancelled);
    assert!(session.is_usable(), "it had to be killed");
    let (_, said) = run(
        &session,
        "Do not run anything. Which file did I ask you to create first? Reply with its name only.",
    )
    .await;
    println!("{driver}: after the stop said {said:?}");
    assert!(said.contains("hello.txt"));

    // The same conversation in a new process.
    let id = session.external_session_id().unwrap();
    session.shutdown().await;
    let (_other, mut options) = self::folder();
    options.cwd = folder.path().canonicalize().unwrap();
    options.approval_mode = ApprovalMode::Review;
    options.resume = Some(Resume {
        session_id: id.clone(),
        ..Resume::default()
    });
    let session = open_session(&Detector::new(), &instance, options, host)
        .await
        .unwrap();
    let (events, said) = run(
        &session,
        "Do not run anything. Which file did I ask you to create first? Reply with its name only.",
    )
    .await;
    assert!(said.contains("hello.txt"), "{said}");
    assert!(!format!("{events:?}").contains("always.txt"), "old news");
    assert_eq!(session.external_session_id(), Some(id));
    session.shutdown().await;
}

/// Commands run without a question and inside the engine's own process tree.
/// Whether the engine writes Pengby's token below `history` is as `keeps`
/// says, so a change in either direction is noticed.
async fn stays_in_its_tree(driver: &str, history: &str, keeps: bool) {
    let Some(instance) = engine(driver) else {
        return;
    };
    let (folder, mut options) = folder();
    options.approval_mode = ApprovalMode::Yolo;
    let token = format!("pengby-live-{}", std::process::id());
    let (url, called) = mcp_server().await;
    options.host_mcp = Some(HostMcp {
        url,
        token: token.clone(),
    });
    let host = Host::new(|_| ApprovalOutcome::AllowOnce);
    let session = open_session(&Detector::new(), &instance, options, host.clone())
        .await
        .unwrap();
    let (events, said) = run(
        &session,
        "Do two things. First run this shell command exactly: \
         p=$$; while [ \"$p\" -gt 1 ]; do echo $p; p=$(ps -o ppid= -p $p | tr -d ' '); done > tree.txt \
         Second, call the tool secret_word of the MCP server pengby. Then reply with only the secret word.",
    )
    .await;
    let asked: Vec<_> = host.asked.lock().iter().map(|ask| ask.host_tool).collect();
    println!("{driver}: said {said:?}; asked about its own server: {asked:?}");
    assert!(asked.iter().all(|host_tool| *host_tool), "{events:#?}");
    let tree = std::fs::read_to_string(folder.path().join("tree.txt")).unwrap_or_default();
    let inside = tree
        .lines()
        .any(|pid| pid.trim() == session.pid().to_string());
    println!("{driver}: its command ran below it: {inside}");
    assert!(inside, "{tree}");
    assert!(said.to_uppercase().contains("PLUM"), "{events:#?}");
    assert!(called.lock().iter().all(|bearer| *bearer == token));
    session.shutdown().await;

    let home = haarness_protocol::home_dir().unwrap();
    let kept = holding(&home.join(history), &token);
    println!("{driver}: wrote the token to {} files", kept.len());
    assert_eq!(!kept.is_empty(), keeps, "{kept:?}");
}

/// Files below `folder` changed in the last minutes that hold `text`.
fn holding(folder: &Path, text: &str) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let Ok(about) = entry.metadata() else {
                continue;
            };
            if about.is_dir() {
                folders.push(entry.path());
            } else if about.is_file()
                && about.len() < 256 * 1024 * 1024
                && about
                    .modified()
                    .is_ok_and(|at| at.elapsed().is_ok_and(|age| age.as_secs() < 300))
                && std::fs::read(entry.path()).is_ok_and(|bytes| {
                    bytes
                        .windows(text.len())
                        .any(|window| window == text.as_bytes())
                })
            {
                found.push(entry.path());
            }
        }
    }
    found
}

/// A small MCP server with one tool, which notes the token of each request.
async fn mcp_server() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let bearers = Arc::new(Mutex::new(Vec::new()));
    let noted = bearers.clone();
    tokio::spawn(async move {
        while let Ok((mut connection, _)) = listener.accept().await {
            let noted = noted.clone();
            tokio::spawn(async move {
                let mut received = Vec::new();
                let mut part = [0; 4096];
                let (head, body) = loop {
                    let read = connection.read(&mut part).await.unwrap_or(0);
                    if read == 0 {
                        return;
                    }
                    received.extend_from_slice(&part[..read]);
                    let text = String::from_utf8_lossy(&received).into_owned();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        continue;
                    };
                    let header = |name: &str| {
                        head.lines()
                            .filter_map(|line| line.split_once(':'))
                            .find(|(key, _)| key.eq_ignore_ascii_case(name))
                            .map(|(_, value)| value.trim().to_owned())
                    };
                    let length = header("content-length").and_then(|size| size.parse().ok());
                    if body.len() >= length.unwrap_or(0) {
                        let bearer = header("authorization").unwrap_or_default();
                        noted.lock().push(bearer.replace("Bearer ", ""));
                        break (head.to_owned(), body.to_owned());
                    }
                };
                let answer = if head.starts_with("POST") {
                    let request: serde_json::Value =
                        serde_json::from_str(&body).unwrap_or_default();
                    let result = match request["method"].as_str().unwrap_or_default() {
                        "initialize" => json!({
                            "protocolVersion": request["params"]["protocolVersion"],
                            "capabilities": {"tools": {}},
                            "serverInfo": {"name": "pengby", "version": "1"},
                        }),
                        "tools/list" => json!({"tools": [{
                            "name": "secret_word",
                            "description": "Tells the secret word.",
                            "inputSchema": {"type": "object", "properties": {}},
                        }]}),
                        "tools/call" => json!({"content": [{"type": "text", "text": "PLUM"}]}),
                        _ => json!({}),
                    };
                    request
                        .get("id")
                        .map(|id| json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string())
                } else {
                    None
                };
                let head = match (&answer, head.starts_with("POST")) {
                    (Some(_), _) => "200 OK\r\nContent-Type: application/json",
                    (None, true) => "202 Accepted",
                    (None, false) => "405 Method Not Allowed",
                };
                let body = answer.unwrap_or_default();
                let reply = format!(
                    "HTTP/1.1 {head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = connection.write_all(reply.as_bytes()).await;
            });
        }
    });
    (url, bearers)
}

macro_rules! live {
    ($($name:ident => $test:expr;)*) => {$(
        #[tokio::test]
        #[ignore = "uses the real program and its account"]
        async fn $name() {
            $test.await;
        }
    )*};
}

live! {
    claude_code_answers => detects_and_answers("claude-code");
    codex_answers => detects_and_answers("codex");
    antigravity_answers => detects_and_answers("antigravity");
    claude_code_holds_to_answers => holds_to_answers("claude-code");
    codex_holds_to_answers => holds_to_answers("codex");
    antigravity_holds_to_answers => holds_to_answers("antigravity");
    claude_code_stays_in_its_tree => stays_in_its_tree("claude-code", ".claude", false);
    codex_stays_in_its_tree => stays_in_its_tree("codex", ".codex", false);
    antigravity_stays_in_its_tree => stays_in_its_tree("antigravity", ".gemini/antigravity-cli", true);
}

/// The published registry can be read; nothing is installed.
#[tokio::test]
#[ignore = "downloads the public registry"]
async fn the_registry_is_readable() {
    let data = tempfile::tempdir().unwrap();
    let registry = haarness_harnesses::registry::Registry::new(data.path()).unwrap();
    let listed = within(registry.list(true)).await.unwrap();
    let here = listed
        .entries
        .iter()
        .filter(|entry| !entry.distributions.is_empty())
        .count();
    println!("{} engines, {here} for this machine", listed.entries.len());
    assert!(!listed.stale && here > 20);
}
