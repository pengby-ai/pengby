//! Every driver against an engine that is played by this test binary: a
//! small script starts it again as `fake_engine`, which speaks the protocol
//! in the shapes the real programs were seen to use.
#![cfg(unix)]

use std::{
    io::{BufRead, Write},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use haarness_core::EngineChoice;
use haarness_harnesses::{
    ApprovalDecision, ApprovalOutcome, ApprovalRequest, EngineInstance, HarnessError, HarnessEvent,
    HarnessHost, HarnessSession, HostMcp, QuestionReply, QuestionRequest, Resume, SessionOptions,
    TurnEvents, detect::Detector, normalize::ErrorKind, normalize::StopReason, open_session,
    policy::BoundaryPolicy, supervisor::ProcessObserver, supervisor::Unobserved,
    supervisor::WarmPool,
};
use haarness_protocol::{ApprovalMode, EngineAuthStatus, FileDiffStatus};
use parking_lot::Mutex;
use serde_json::{Value, json};

const ALL: [&str; 4] = ["claude-code", "codex", "antigravity", "pi"];

// ---------------------------------------------------------------- the host

/// Answers every request the same way and remembers what it was asked.
struct Host {
    outcome: ApprovalOutcome,
    approvals: Mutex<Vec<ApprovalRequest>>,
    questions: Mutex<Vec<QuestionRequest>>,
    started: Mutex<Vec<u32>>,
    ended: Mutex<Vec<u32>>,
    /// Never answers.
    silent: bool,
}

impl Host {
    fn with(outcome: ApprovalOutcome) -> Arc<Self> {
        Arc::new(Self {
            outcome,
            approvals: Mutex::default(),
            questions: Mutex::default(),
            started: Mutex::default(),
            ended: Mutex::default(),
            silent: false,
        })
    }

    fn silent() -> Arc<Self> {
        let mut host = Self::with(ApprovalOutcome::Reject);
        Arc::get_mut(&mut host).unwrap().silent = true;
        host
    }
}

impl ProcessObserver for Host {
    fn on_pid_spawned(&self, pid: u32) {
        self.started.lock().push(pid);
    }
    fn on_pid_exited(&self, pid: u32) {
        self.ended.lock().push(pid);
    }
}

#[async_trait]
impl HarnessHost for Host {
    async fn approve(&self, request: ApprovalRequest) -> ApprovalDecision {
        self.approvals.lock().push(request);
        if self.silent {
            std::future::pending::<()>().await;
        }
        ApprovalDecision {
            outcome: self.outcome.clone(),
            message: Some("Use another file".into()),
        }
    }

    async fn ask(&self, request: QuestionRequest) -> QuestionReply {
        let answers = request
            .questions
            .iter()
            .map(|question| {
                let answer = question.options.last().map(|option| option.label.clone());
                (
                    question.id.clone(),
                    vec![answer.unwrap_or_else(|| "Tea".into())],
                )
            })
            .collect();
        self.questions.lock().push(request);
        QuestionReply::Answered(answers)
    }
}

/// An engine played by this binary, and the folder it works in.
struct Stage {
    folder: tempfile::TempDir,
    instance: EngineInstance,
}

impl Stage {
    fn new(driver: &str) -> Self {
        Self::set(driver, json!({}))
    }

    fn set(driver: &str, more: Value) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("engine");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{folder}/args'\nenv > '{folder}/env'\n\
             FAKE_ARGS=$(printf '%s\n' \"$@\") FAKE_ENGINE={driver} FAKE_FOLDER='{folder}' \
             exec '{exe}' \
             --ignored --exact fake_engine --nocapture\n",
            folder = folder.path().display(),
            exe = std::env::current_exe().unwrap().display(),
        );
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::create_dir(folder.path().join("work")).unwrap();
        let mut config = json!({"enabled": true, "command": program});
        for (key, value) in more.as_object().unwrap() {
            config[key] = value.clone();
        }
        let instance = EngineInstance::new(driver, serde_json::from_value(config).unwrap());
        Self {
            folder,
            instance: instance.unwrap(),
        }
    }

    fn options(&self) -> SessionOptions {
        SessionOptions {
            cwd: self.folder.path().join("work"),
            // The only mode every engine has.
            approval_mode: ApprovalMode::Yolo,
            ..SessionOptions::default()
        }
    }

    async fn open(&self, options: SessionOptions, host: &Arc<Host>) -> Arc<dyn HarnessSession> {
        open_session(&Detector::new(), &self.instance, options, host.clone())
            .await
            .unwrap()
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.folder.path().join(file)).unwrap_or_default()
    }

    /// The messages the engine received, in order.
    fn received(&self) -> Vec<Value> {
        self.read("received")
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

async fn all(mut events: TurnEvents) -> Vec<HarnessEvent> {
    let mut seen = Vec::new();
    while let Some(event) = within(events.recv()).await {
        let done = matches!(event, HarnessEvent::Done { .. });
        seen.push(event);
        if done {
            break;
        }
    }
    assert!(
        matches!(seen.last(), Some(HarnessEvent::Done { .. })),
        "a turn must end: {seen:#?}"
    );
    seen
}

/// Reads events up to and with the first that `wanted` accepts.
async fn until(events: &mut TurnEvents, wanted: impl Fn(&HarnessEvent) -> bool) {
    loop {
        let event = within(events.recv()).await.expect("the turn ended early");
        if wanted(&event) {
            return;
        }
        assert!(!matches!(event, HarnessEvent::Done { .. }), "{event:?}");
    }
}

async fn within<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(20), work)
        .await
        .expect("took too long")
}

fn ending(events: &[HarnessEvent]) -> (&str, StopReason) {
    match events.last() {
        Some(HarnessEvent::Done {
            text, stop_reason, ..
        }) => (text, *stop_reason),
        other => panic!("{other:?}"),
    }
}

fn is_tool_start(event: &HarnessEvent) -> bool {
    matches!(event, HarnessEvent::ToolStart { .. })
}

fn alive(pid: u32) -> bool {
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(i32::try_from(pid).unwrap()),
        None,
    )
    .is_ok()
}

// --------------------------------------------------------------- the tests

#[tokio::test]
async fn a_turn_streams_asks_changes_a_file_and_ends() {
    for driver in ALL {
        let stage = Stage::new(driver);
        let host = Host::with(ApprovalOutcome::AllowOnce);
        let session = stage.open(stage.options(), &host).await;
        let events = all(session.prompt("work".into()).await.unwrap()).await;

        let mut text = String::new();
        let mut thought = String::new();
        for event in &events {
            match event {
                HarnessEvent::TextDelta(delta) => text += delta,
                HarnessEvent::ReasoningDelta(delta) => thought += delta,
                _ => {}
            }
        }
        assert!(text.ends_with("All done."), "{driver}: {text}");
        assert_eq!(thought, "Let me see.", "{driver}");
        assert_eq!(
            ending(&events),
            ("All done.", StopReason::Completed),
            "{driver}"
        );

        let Some(HarnessEvent::ToolStart {
            canonical_tool,
            call_id,
            title,
            ..
        }) = events.iter().find(|event| is_tool_start(event))
        else {
            panic!("{driver} started no tool");
        };
        let expected = if driver == "codex" {
            "apply_patch"
        } else {
            "write"
        };
        assert_eq!(canonical_tool, expected, "{driver}");
        // As seen from the project, however the engine wrote the path.
        assert_eq!(title, "hello.txt", "{driver}");
        let ended = events.iter().find_map(|event| match event {
            HarnessEvent::ToolEnd {
                call_id,
                diffs,
                error,
                ..
            } => Some((call_id, diffs, error)),
            _ => None,
        });
        let (ended, diffs, error) = ended.unwrap();
        assert_eq!((ended, error), (call_id, &None), "{driver}");
        assert_eq!(diffs.len(), 1, "{driver}");
        let diff = &diffs[0];
        assert_eq!(
            (diff.file.as_str(), diff.additions),
            ("hello.txt", 1),
            "{driver}"
        );
        assert_eq!(diff.status, FileDiffStatus::Added, "{driver}");

        let Some(HarnessEvent::Done {
            usage: Some(usage),
            external_session_id: Some(id),
            ..
        }) = events.last()
        else {
            panic!("{driver} told no usage or session");
        };
        // However an engine counts, cached tokens are part of the input.
        assert_eq!(
            (
                usage.input_tokens,
                usage.cache_read_tokens,
                usage.output_tokens
            ),
            (100, 60, 7),
            "{driver}"
        );
        assert_eq!(session.external_session_id().as_ref(), Some(id), "{driver}");

        let approvals = host.approvals.lock().clone();
        assert_eq!(approvals.len(), 1, "{driver}");
        if driver != "pi" {
            assert_eq!(approvals[0].call_id.as_ref(), Some(call_id), "{driver}");
            assert!(approvals[0].options.len() >= 2, "{driver}");
            // Asked although the chat is in Yolo, and it says so.
            assert!(approvals[0].override_reason.is_some(), "{driver}");
        }
        assert_eq!(*host.started.lock(), [session.pid()], "{driver}");
        within(session.shutdown()).await;
        assert_eq!(*host.ended.lock(), [session.pid()], "{driver}");
        assert!(!session.is_usable());
    }
}

#[tokio::test]
async fn a_refusal_reaches_the_engine_and_the_turn_goes_on() {
    for driver in ["claude-code", "codex", "antigravity"] {
        let stage = Stage::new(driver);
        let host = Host::with(ApprovalOutcome::Reject);
        let session = stage.open(stage.options(), &host).await;
        let events = all(session.prompt("work".into()).await.unwrap()).await;
        let refused = events.iter().any(|event| {
            matches!(event, HarnessEvent::ToolEnd { error: Some(_), diffs, .. } if diffs.is_empty())
        });
        assert!(refused, "{driver}: {events:#?}");
        assert_eq!(ending(&events).1, StopReason::Completed, "{driver}");
        if driver == "claude-code" {
            // It is told why.
            assert!(stage.read("received").contains("Use another file"));
        }
        session.shutdown().await;
    }
}

#[tokio::test]
async fn a_message_sent_meanwhile_is_taken_into_the_turn() {
    for driver in ALL {
        let stage = Stage::new(driver);
        let host = Host::with(ApprovalOutcome::AllowOnce);
        let session = stage.open(stage.options(), &host).await;
        assert!(session.capabilities().steer, "{driver}");
        assert!(matches!(
            session.steer("early", "x".into()).await,
            Err(HarnessError::Idle { .. })
        ));
        let mut events = session.prompt("wait".into()).await.unwrap();
        until(&mut events, is_tool_start).await;
        assert!(
            matches!(
                session.prompt("again".into()).await,
                Err(HarnessError::Busy { .. })
            ),
            "{driver} ran two turns at once"
        );
        within(session.steer("steer-1", "blue".into()))
            .await
            .unwrap();
        let events = all(events).await;
        let taken = events
            .iter()
            .filter(|event| {
                matches!(event, HarnessEvent::SteerAck { message_id } if message_id == "steer-1")
            })
            .count();
        assert_eq!(taken, 1, "{driver}: {events:#?}");
        assert_eq!(
            ending(&events),
            ("Noted: blue", StopReason::Completed),
            "{driver}"
        );
        session.shutdown().await;
    }
}

#[tokio::test]
async fn a_stopped_turn_ends_and_the_session_goes_on() {
    for driver in ALL {
        let stage = Stage::new(driver);
        let host = Host::with(ApprovalOutcome::AllowOnce);
        let session = stage.open(stage.options(), &host).await;
        let mut events = session.prompt("wait".into()).await.unwrap();
        until(&mut events, is_tool_start).await;
        let asked = Instant::now();
        within(session.interrupt()).await.unwrap();
        assert!(
            asked.elapsed() < Duration::from_secs(2),
            "{driver} was killed"
        );
        let events = all(events).await;
        assert_eq!(ending(&events).1, StopReason::Cancelled, "{driver}");
        // What was running is closed as well.
        let closed = events
            .iter()
            .any(|event| matches!(event, HarnessEvent::ToolEnd { error: Some(_), .. }));
        assert!(closed, "{driver}: {events:#?}");
        assert!(session.is_usable(), "{driver}");
        let events = all(session.prompt("work".into()).await.unwrap()).await;
        assert_eq!(
            ending(&events),
            ("All done.", StopReason::Completed),
            "{driver}"
        );
        session.shutdown().await;
    }
}

#[tokio::test]
async fn stopping_takes_back_a_question_nobody_answered() {
    for driver in ALL {
        let stage = Stage::new(driver);
        let host = Host::silent();
        let session = stage.open(stage.options(), &host).await;
        let events = session.prompt("work".into()).await.unwrap();
        within(async {
            while host.approvals.lock().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
        within(session.interrupt()).await.unwrap();
        assert_eq!(
            ending(&all(events).await).1,
            StopReason::Cancelled,
            "{driver}"
        );
        assert!(
            session.is_usable(),
            "{driver} was killed for an open question"
        );
        session.shutdown().await;
    }
}

#[tokio::test]
async fn an_engine_that_ignores_the_stop_goes_with_all_it_started() {
    let runs = ALL.map(|driver| async move {
        let stage = Stage::new(driver);
        let host = Host::with(ApprovalOutcome::AllowOnce);
        let session = stage.open(stage.options(), &host).await;
        let mut events = session.prompt("hang".into()).await.unwrap();
        until(&mut events, is_tool_start).await;
        let children = ["child", "stray"].map(|name| stage.read(name).parse::<u32>().unwrap());
        assert!(children.into_iter().all(alive), "{driver}");
        within(session.interrupt()).await.unwrap();
        assert_eq!(
            ending(&all(events).await).1,
            StopReason::Cancelled,
            "{driver}"
        );
        assert!(!session.is_usable(), "{driver}");
        assert_eq!(*host.ended.lock(), [session.pid()], "{driver}");
        within(async {
            while children.into_iter().any(alive) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(session.prompt("more".into()).await.is_err(), "{driver}");
    });
    futures::future::join_all(runs).await;
}

#[tokio::test]
async fn stopping_codex_ends_the_commands_of_that_turn_and_no_others() {
    let stage = Stage::new("codex");
    let host = Host::with(ApprovalOutcome::AllowOnce);
    let session = stage.open(stage.options(), &host).await;
    let mut events = session.prompt("wait".into()).await.unwrap();
    until(&mut events, is_tool_start).await;
    within(session.interrupt()).await.unwrap();
    assert_eq!(ending(&all(events).await).1, StopReason::Cancelled);
    assert!(session.is_usable());
    // The one an earlier turn left running is listed too, and stays.
    assert_eq!(stage.read("ended"), "of-this-turn");
    session.shutdown().await;
}

#[tokio::test]
async fn a_session_let_go_of_leaves_nothing_running() {
    let stage = Stage::new("codex");
    let host = Host::with(ApprovalOutcome::AllowOnce);
    let session = stage.open(stage.options(), &host).await;
    let mut events = session.prompt("hang".into()).await.unwrap();
    until(&mut events, is_tool_start).await;
    let children = ["child", "stray"].map(|name| stage.read(name).parse::<u32>().unwrap());
    assert!(children.into_iter().all(alive));
    drop(events);
    drop(session);
    within(async {
        while children.into_iter().any(alive) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}

#[tokio::test]
async fn an_engine_that_dies_says_why() {
    for driver in ALL {
        let stage = Stage::new(driver);
        let host = Host::with(ApprovalOutcome::AllowOnce);
        let session = stage.open(stage.options(), &host).await;
        let events = all(session.prompt("die".into()).await.unwrap()).await;
        assert_eq!(ending(&events).1, StopReason::Failed, "{driver}");
        let why = events.iter().find_map(|event| match event {
            HarnessEvent::Error { message, kind, .. } => Some((message, *kind)),
            _ => None,
        });
        let (message, kind) = why.unwrap();
        assert_eq!(kind, ErrorKind::Exited, "{driver}");
        assert!(message.contains("out of luck"), "{driver}: {message}");
        assert!(!session.is_usable());
    }
}

#[tokio::test]
async fn questions_go_to_the_person_and_answers_back() {
    for driver in ["claude-code", "codex", "pi"] {
        let stage = Stage::new(driver);
        let host = Host::with(ApprovalOutcome::AllowOnce);
        let session = stage.open(stage.options(), &host).await;
        let events = all(session.prompt("ask".into()).await.unwrap()).await;
        assert_eq!(ending(&events).0, "You chose Coffee", "{driver}");
        let asked = host.questions.lock().clone();
        assert_eq!(asked[0].questions[0].text, "Tea or coffee?", "{driver}");
        assert_eq!(asked[0].questions[0].options.len(), 2, "{driver}");
        session.shutdown().await;
    }
}

#[tokio::test]
async fn sessions_go_on_and_fork() {
    for driver in ALL {
        let stage = Stage::new(driver);
        let host = Host::with(ApprovalOutcome::AllowOnce);
        for fork in [false, true] {
            let options = SessionOptions {
                resume: Some(Resume {
                    session_id: "earlier".into(),
                    fork,
                    fork_after_turn: None,
                }),
                ..stage.options()
            };
            let session = stage.open(options, &host).await;
            let events = all(session.prompt("work".into()).await.unwrap()).await;
            assert_eq!(ending(&events).1, StopReason::Completed, "{driver}");
            let expected = if fork { "forked" } else { "earlier" };
            assert_eq!(
                session.external_session_id().as_deref(),
                Some(expected),
                "{driver}"
            );
            // Nothing of the past is told again as if it were new.
            assert!(!format!("{events:?}").contains("old news"), "{driver}");
            session.shutdown().await;
        }
    }
}

#[tokio::test]
async fn compacting_is_a_turn_of_its_own() {
    for driver in ALL {
        let stage = Stage::new(driver);
        let host = Host::with(ApprovalOutcome::AllowOnce);
        let session = stage.open(stage.options(), &host).await;
        let events = all(within(session.compact()).await.unwrap()).await;
        assert_eq!(ending(&events).1, StopReason::Completed, "{driver}");
        session.shutdown().await;
    }
}

#[tokio::test]
async fn pengbys_tools_are_offered_without_showing_the_token() {
    for driver in ["claude-code", "codex", "antigravity"] {
        let stage = Stage::new(driver);
        let host = Host::with(ApprovalOutcome::AllowOnce);
        let options = SessionOptions {
            host_mcp: Some(HostMcp {
                url: "http://127.0.0.1:9/mcp".into(),
                token: "very-secret".into(),
            }),
            instructions: Some("Be brief.".into()),
            ..stage.options()
        };
        assert!(!format!("{options:?}").contains("very-secret"));
        let session = stage.open(options, &host).await;
        // Other processes can read arguments and environments.
        assert!(!stage.read("args").contains("very-secret"), "{driver}");
        assert!(!stage.read("env").contains("very-secret"), "{driver}");
        let told = if driver == "claude-code" {
            let args = stage.read("args");
            let file = args
                .lines()
                .skip_while(|arg| *arg != "--mcp-config")
                .nth(1)
                .unwrap();
            let mode = std::fs::metadata(file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            let config = std::fs::read_to_string(file).unwrap();
            // Claude Code gives a quiet call up after five minutes, which
            // delegated work and an unanswered card can both outlast.
            let server = &serde_json::from_str::<Value>(&config).unwrap()["mcpServers"]["pengby"];
            assert_eq!(server["timeout"], 3_600_000);
            config
        } else {
            stage.read("received")
        };
        assert!(told.contains("Bearer very-secret"), "{driver}: {told}");
        assert!(told.contains("http://127.0.0.1:9/mcp"), "{driver}");
        let instructed = stage.read("args") + &stage.read("received");
        assert!(instructed.contains("Be brief."), "{driver}");
        session.shutdown().await;
        // An engine that is not to have them gets neither.
        let without = Stage::set(driver, json!({"hostMcp": false}));
        let options = SessionOptions {
            host_mcp: Some(HostMcp {
                url: "http://127.0.0.1:9/mcp".into(),
                token: "very-secret".into(),
            }),
            ..without.options()
        };
        let session = without.open(options, &host).await;
        assert!(!without.read("args").contains("--mcp-config"));
        assert!(!without.read("received").contains("very-secret"));
        session.shutdown().await;
    }
}

#[tokio::test]
async fn antigravity_gets_its_settings_in_order() {
    let stage = Stage::new("antigravity");
    let host = Host::with(ApprovalOutcome::AllowOnce);
    let mut options = SessionOptions {
        model: Some("neon".into()),
        effort: Some("low".into()),
        approval_mode: ApprovalMode::Auto,
        ..stage.options()
    };
    let session = stage.open(options.clone(), &host).await;
    let set = || -> Vec<_> {
        stage
            .received()
            .iter()
            .filter(|message| message["method"] == "session/set_config_option")
            .map(|message| {
                let text = |key: &str| message["params"][key].as_str().unwrap().to_owned();
                (text("configId"), text("value"))
            })
            .collect()
    };
    let pair = |id: &str, value: &str| (id.to_owned(), value.to_owned());
    // The model is sent although it is the current one, and comes first: it
    // resets the effort.
    let first = [
        pair("model", "neon"),
        pair("effort", "low"),
        pair("mode", "auto"),
    ];
    assert_eq!(set(), first);
    // For the next turn only what is new.
    options.plan = true;
    assert!(session.adopt(&options).await.unwrap());
    assert_eq!(set().last(), Some(&pair("mode", "plan")));
    // Full access can only be had from the start.
    options.plan = false;
    options.approval_mode = ApprovalMode::Yolo;
    assert!(!session.adopt(&options).await.unwrap());
    session.shutdown().await;
    options.model = Some("unknown".into());
    options.approval_mode = ApprovalMode::Review;
    let refused = open_session(&Detector::new(), &stage.instance, options, host.clone()).await;
    let refused = refused.err().unwrap().to_string();
    assert!(refused.contains("unknown"), "{refused}");
}

/// The model and effort a turn is said to run with.
fn runs_with(events: &[HarnessEvent]) -> (Option<&str>, Option<&str>) {
    let told = events.iter().find_map(|event| match event {
        HarnessEvent::SessionReady { model, effort, .. } => {
            Some((model.as_deref(), effort.as_deref()))
        }
        _ => None,
    });
    told.unwrap()
}

/// A model and an effort of each engine, in words, and as the engine has them.
const CHOICES: [(&str, [&str; 2], [&str; 2]); 4] = [
    ("claude-code", ["Opus 5.6", "x-high"], ["opus", "xhigh"]),
    ("codex", ["gpt sol", "Extra High"], ["sol", "xhigh"]),
    ("antigravity", ["neon xhigh", ""], ["neon", "xhigh"]),
    ("pi", ["large", "HIGH"], ["local/large", "high"]),
];

#[tokio::test]
async fn sessions_run_with_the_model_and_effort_asked_for() {
    for (driver, [model, effort], [id, level]) in CHOICES {
        let stage = Stage::new(driver);
        let host = Host::with(ApprovalOutcome::AllowOnce);
        let some = |text: &str| Some(text.to_owned()).filter(|text| !text.is_empty());
        for resume in [None, Some("earlier")] {
            let options = SessionOptions {
                model: some(model),
                effort: some(effort),
                resume: resume.map(|id| Resume {
                    session_id: id.into(),
                    ..Resume::default()
                }),
                ..stage.options()
            };
            let session = stage.open(options.clone(), &host).await;
            let events = all(session.prompt("work".into()).await.unwrap()).await;
            assert_eq!(runs_with(&events), (Some(id), Some(level)), "{driver}");
            // The next turn of the same session keeps both, or changes them.
            assert!(session.adopt(&options).await.unwrap(), "{driver}");
            let lower = SessionOptions {
                model: some(id),
                effort: some("low"),
                ..options
            };
            assert!(session.adopt(&lower).await.unwrap(), "{driver}");
            let events = all(session.prompt("work".into()).await.unwrap()).await;
            assert_eq!(runs_with(&events), (Some(id), Some("low")), "{driver}");
            // Back to the engine's own takes a new session, or its name.
            let own = SessionOptions {
                model: None,
                effort: None,
                ..lower
            };
            assert!(!session.adopt(&own).await.unwrap(), "{driver}");
            if driver == "claude-code" {
                let named = SessionOptions {
                    model: some("default"),
                    ..own
                };
                assert!(session.adopt(&named).await.unwrap());
                let events = all(session.prompt("work".into()).await.unwrap()).await;
                assert_eq!(runs_with(&events), (Some("claude-haiku-5-5"), Some("high")));
                let sent = stage.received();
                let mut models = sent.iter().filter_map(|message| {
                    let request = &message["request"];
                    (request["subtype"] == "set_model").then(|| request["model"].clone())
                });
                assert_eq!(models.next_back(), Some(json!("default")));
            }
            session.shutdown().await;
        }
    }
    // Codex hears of both with every message, not only as the thread opens.
    let stage = Stage::new("codex");
    let host = Host::with(ApprovalOutcome::AllowOnce);
    let options = SessionOptions {
        model: Some("luna".into()),
        effort: Some("high".into()),
        ..stage.options()
    };
    let session = stage.open(options, &host).await;
    all(session.prompt("work".into()).await.unwrap()).await;
    session.shutdown().await;
    let sent = stage.received();
    let params = |method: &str| {
        let message = sent.iter().find(|message| message["method"] == method);
        message.unwrap()["params"].clone()
    };
    assert_eq!(params("thread/start")["model"], "luna");
    assert_eq!(params("turn/start")["model"], "luna");
    assert_eq!(params("turn/start")["effort"], "high");
}

#[tokio::test]
async fn an_effort_the_model_has_not_is_an_error_unless_it_yields() {
    for (driver, model, effort) in [
        ("claude-code", "haiku", "xhigh"),
        ("claude-code", "old", "low"),
        ("codex", "luna", "xhigh"),
        ("antigravity", "carbon", "xhigh"),
        ("antigravity", "conductor", "low"),
        ("pi", "local/small", "xhigh"),
    ] {
        let stage = Stage::new(driver);
        let host = Host::with(ApprovalOutcome::AllowOnce);
        let mut options = SessionOptions {
            model: Some(model.into()),
            effort: Some(effort.into()),
            ..stage.options()
        };
        let detector = Detector::new();
        let open = open_session(&detector, &stage.instance, options.clone(), host.clone());
        let Err(HarnessError::Settings(error)) = open.await else {
            panic!("{driver} took {effort} for {model}");
        };
        assert!(error.contains(effort), "{driver}: {error}");
        assert!(error.contains("no reasoning effort"), "{driver}: {error}");
        options.effort_yields = true;
        let session = stage.open(options, &host).await;
        let events = all(session.prompt("work".into()).await.unwrap()).await;
        assert_ne!(runs_with(&events).1, Some(effort), "{driver}");
        session.shutdown().await;
    }
}

#[tokio::test]
async fn an_unknown_model_is_answered_with_those_there_are() {
    for (driver, known) in [
        ("claude-code", "opus (Opus 5.6) [low, high, xhigh]"),
        ("codex", "sol (GPT Sol) [low, high, xhigh]"),
        ("antigravity", "carbon"),
        ("pi", "local/large (Large)"),
    ] {
        let stage = Stage::new(driver);
        let host = Host::with(ApprovalOutcome::AllowOnce);
        let options = SessionOptions {
            model: Some("nonexistent-model".into()),
            ..stage.options()
        };
        let refused = open_session(&Detector::new(), &stage.instance, options, host.clone()).await;
        let error = refused.err().unwrap().to_string();
        assert!(
            error.contains("has no model \"nonexistent-model\"") && error.contains(known),
            "{driver}: {error}"
        );
    }
    // Claude Code takes some it does not list, and says which.
    let stage = Stage::new("claude-code");
    let options = SessionOptions {
        model: Some("unlisted".into()),
        ..stage.options()
    };
    let session = stage
        .open(options, &Host::with(ApprovalOutcome::AllowOnce))
        .await;
    session.shutdown().await;
}

#[tokio::test]
async fn antigravitys_levels_are_read_for_each_model() {
    let stage = Stage::new("antigravity");
    let observer: Arc<dyn ProcessObserver> = Host::with(ApprovalOutcome::AllowOnce);
    let detector = Detector::new();
    let info = within(detector.probe(&stage.instance, &observer)).await;
    let levels: Vec<_> = info
        .models
        .iter()
        .map(|model| (model.id.as_str(), model.reasoning_efforts.join(" ")))
        .collect();
    let expected = [
        ("neon", "low high xhigh"),
        ("carbon", "low high"),
        ("conductor", ""),
    ];
    assert_eq!(levels, expected.map(|(id, levels)| (id, levels.to_owned())));
    assert_eq!(
        info.models[1].default_reasoning_effort.as_deref(),
        Some("high")
    );
    // The session is left as it was found, with nothing said in it.
    let set: Vec<_> = stage
        .received()
        .into_iter()
        .filter(|message| message["method"] == "session/set_config_option")
        .map(|message| message["params"]["value"].clone())
        .collect();
    assert_eq!(set, ["carbon", "conductor", "neon"]);

    // What was learned of it holds when the person sets a default.
    let mut config = stage.instance.config.clone();
    config.model = Some("carbon".into());
    config.effort = Some("high".into());
    let set = EngineInstance::new("antigravity", config).unwrap();
    let info = detector.info(&set);
    assert_eq!(
        (info.model.as_deref(), info.effort.as_deref()),
        (Some("carbon"), Some("high"))
    );
    assert_eq!(info.models.len(), 3);
    let fit = detector.settle(&set, &[]).unwrap();
    assert_eq!(
        (fit.model.as_deref(), fit.effort.as_deref()),
        (Some("carbon"), Some("high"))
    );

    // Another agent may keep what it is set to, so it is only looked at, and
    // the levels of its other models are for it to judge.
    let mine = EngineInstance::new("mine", stage.instance.config.clone()).unwrap();
    within(detector.probe(&mine, &observer)).await;
    assert!(
        detector
            .settle(&mine, &[EngineChoice::new(Some("carbon"), Some("max"))])
            .is_ok()
    );
    assert!(
        detector
            .settle(&mine, &[EngineChoice::new(Some("neon"), Some("max"))])
            .is_err()
    );
}

#[tokio::test]
async fn an_agent_that_wants_a_sign_in_gets_one_or_says_so() {
    let host = Host::with(ApprovalOutcome::AllowOnce);
    let stage = Stage::set("antigravity", json!({"env": {"FAKE_SIGN_IN": "stored"}}));
    let session = stage.open(stage.options(), &host).await;
    let events = all(session.prompt("work".into()).await.unwrap()).await;
    assert_eq!(ending(&events).1, StopReason::Completed);
    session.shutdown().await;

    let stage = Stage::set("antigravity", json!({"env": {"FAKE_SIGN_IN": "none"}}));
    let refused = open_session(
        &Detector::new(),
        &stage.instance,
        stage.options(),
        host.clone(),
    )
    .await;
    let Err(HarnessError::SignIn { hint, .. }) = refused else {
        panic!("it opened without a sign-in");
    };
    assert!(hint.contains("agy login"), "{hint}");
    // Looking at an engine never signs in.
    let observer: Arc<dyn ProcessObserver> = host.clone();
    let stage = Stage::set("antigravity", json!({"env": {"FAKE_SIGN_IN": "stored"}}));
    let info = within(Detector::new().probe(&stage.instance, &observer)).await;
    assert_eq!(info.auth_status, EngineAuthStatus::SignedOut);
    assert!(!stage.read("received").contains("authenticate"));
}

/// An agent with no place for a role reads it with its first message, in each
/// process once.
#[tokio::test]
async fn an_agent_that_takes_no_instructions_is_told_them_once() {
    let known = Stage::new("antigravity");
    let mine = EngineInstance::new("mine", known.instance.config.clone()).unwrap();
    let host = Host::with(ApprovalOutcome::AllowOnce);
    let options = SessionOptions {
        instructions: Some("Be brief.".into()),
        ..known.options()
    };
    let session = open_session(&Detector::new(), &mine, options, host.clone())
        .await
        .unwrap();
    // Its own commands have to come first in their message.
    for text in ["/compact", "work", "work"] {
        all(session.prompt(text.into()).await.unwrap()).await;
    }
    session.shutdown().await;
    let said: Vec<_> = known
        .received()
        .iter()
        .filter(|message| message["method"] == "session/prompt")
        .map(|message| {
            message["params"]["prompt"][0]["text"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(said.len(), 3);
    assert_eq!(said[0], "/compact");
    assert!(
        said[1].contains("Be brief.") && said[1].ends_with("\n\nwork"),
        "{}",
        said[1]
    );
    assert_eq!(said[2], "work");
}

/// Claude Code names the path a call needs leave for even in the chat's own
/// folder, which is no reason to say that the call reaches out of it.
#[tokio::test]
async fn claude_code_is_said_to_reach_outside_only_when_it_does() {
    let stage = Stage::new("claude-code");
    let host = Host::with(ApprovalOutcome::Reject);
    let session = stage.open(stage.options(), &host).await;
    all(session.prompt("work".into()).await.unwrap()).await;
    all(session.prompt("outside".into()).await.unwrap()).await;
    let asked = host.approvals.lock().clone();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0].reason, None);
    assert_eq!(
        asked[1].reason.as_deref(),
        Some("It reaches /etc/pengby-test, outside the folders it may use.")
    );
    session.shutdown().await;
}

/// An agent Pengby has no entry for, held to Pengby's own rules.
#[tokio::test]
async fn a_custom_agent_works_in_the_project_and_asks_beyond_it() {
    let known = Stage::new("antigravity");
    let mut config = known.instance.config.clone();
    config.name = Some("My agent".into());
    let mine = EngineInstance::new("mine", config).unwrap();
    let work = known.folder.path().join("work");
    let host = Host::with(ApprovalOutcome::Reject);
    let options = SessionOptions {
        cwd: work.clone(),
        approval_mode: ApprovalMode::Auto,
        boundary: Some(BoundaryPolicy::new(&work, true)),
        ..SessionOptions::default()
    };
    let session = open_session(&Detector::new(), &mine, options, host.clone())
        .await
        .unwrap();
    let events = all(session.prompt("work".into()).await.unwrap()).await;
    assert!(
        host.approvals.lock().is_empty(),
        "a project file needs no answer"
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, HarnessEvent::ToolEnd { error: None, .. }))
    );
    all(session.prompt("outside".into()).await.unwrap()).await;
    let asked = host.approvals.lock().clone();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].engine_name, "My agent");
    // It has no mode that would let things pass, so its asking overrides
    // nothing: the chat's mode and rules decide.
    assert_eq!(asked[0].override_reason, None);
    session.shutdown().await;
}

#[tokio::test]
async fn an_engine_that_is_off_is_never_started() {
    let stage = Stage::set("codex", json!({"enabled": false}));
    let host = Host::with(ApprovalOutcome::AllowOnce);
    let refused = open_session(
        &Detector::new(),
        &stage.instance,
        stage.options(),
        host.clone(),
    )
    .await;
    assert!(matches!(refused, Err(HarnessError::Settings(_))));
    assert!(host.started.lock().is_empty());
}

#[tokio::test]
async fn a_probe_learns_models_and_sign_in_and_leaves_nothing_running() {
    for driver in ALL {
        let stage = Stage::new(driver);
        let host = Host::with(ApprovalOutcome::AllowOnce);
        let observer: Arc<dyn ProcessObserver> = host.clone();
        let detector = Detector::new();
        let info = within(detector.probe(&stage.instance, &observer)).await;
        assert_eq!(info.error, None, "{driver}");
        assert!(info.available && info.enabled, "{driver}");
        assert_eq!(
            info.auth_status,
            EngineAuthStatus::Authenticated,
            "{driver}"
        );
        assert!(!info.models.is_empty(), "{driver}");
        assert_eq!(info.version.as_deref(), Some("9.8.7"), "{driver}");
        assert_eq!(
            info.quotas.is_empty(),
            matches!(driver, "claude-code" | "pi")
        );
        let ended = host.ended.lock().clone();
        for pid in host.started.lock().iter() {
            assert!(ended.contains(pid), "{driver} left {pid} running");
        }
        assert!(!stage.read("received").contains("\"prompt\":"), "{driver}");
        if driver == "codex" {
            // What the person set, not what Codex would take.
            assert_eq!(info.default_model.as_deref(), Some("luna"));
            let usual = |at: usize| info.models[at].default_reasoning_effort.as_deref();
            assert_eq!((usual(0), usual(1)), (Some("xhigh"), None));
        }
        // What a probe learned is there without another.
        assert_eq!(detector.info(&stage.instance), info, "{driver}");
    }
}

/// How often the engine was asked for each way into a session.
fn sessions_asked(stage: &Stage) -> [usize; 3] {
    let received = stage.received();
    ["session/new", "session/resume", "session/load"].map(|method| {
        received
            .iter()
            .filter(|message| message["method"] == method)
            .count()
    })
}

/// Agents keep every session they open, so looking at one again and again,
/// from one Pengby or after a restart, must not leave another behind.
#[tokio::test]
async fn probing_an_agent_again_goes_back_to_its_one_session() {
    let host = Host::with(ApprovalOutcome::AllowOnce);
    let observer: Arc<dyn ProcessObserver> = host.clone();
    let data = tempfile::tempdir().unwrap();
    let file = data.path().join("probe-sessions.json");
    for (more, returns) in [
        (json!({}), [1, 4, 0]),
        (json!({"env": {"FAKE_ONLY_LOADS": "1"}}), [1, 0, 4]),
    ] {
        let _ = std::fs::remove_file(&file);
        let stage = Stage::set("antigravity", more);
        let detector = Detector::keeping_sessions_in(file.clone());
        let first = within(detector.probe(&stage.instance, &observer)).await;
        assert_eq!(first.error, None);
        assert!(!first.models.is_empty() && !first.modes.is_empty());
        // Two at once take turns.
        let (second, third) = within(async {
            tokio::join!(
                detector.probe(&stage.instance, &observer),
                detector.probe(&stage.instance, &observer)
            )
        })
        .await;
        assert_eq!([&second, &third], [&first, &first]);
        let restarted = Detector::keeping_sessions_in(file.clone());
        for _ in 0..2 {
            let again = within(restarted.probe(&stage.instance, &observer)).await;
            assert_eq!(again, first);
        }
        assert_eq!(sessions_asked(&stage), returns);
        let returned = stage.received().into_iter().filter(|message| {
            message["method"] == "session/resume" || message["method"] == "session/load"
        });
        for message in returned {
            assert_eq!(message["params"]["sessionId"], "new");
        }
    }
}

#[tokio::test]
async fn a_probe_opens_another_session_only_when_the_last_is_of_no_use() {
    let host = Host::with(ApprovalOutcome::AllowOnce);
    let observer: Arc<dyn ProcessObserver> = host.clone();
    // Deleted meanwhile, or not telling its models a second time.
    for env in [
        json!({"FAKE_GONE": "new"}),
        json!({"FAKE_QUIET_RETURN": "1"}),
    ] {
        let stage = Stage::set("antigravity", json!({"env": env}));
        let detector = Detector::new();
        for _ in 0..2 {
            let info = within(detector.probe(&stage.instance, &observer)).await;
            assert_eq!(info.error, None, "{env}");
            assert!(!info.models.is_empty(), "{env}");
        }
        assert_eq!(sessions_asked(&stage), [2, 1, 0], "{env}");
    }
    // Signed out since: it says so, and opens nothing.
    let stage = Stage::new("antigravity");
    let detector = Detector::new();
    within(detector.probe(&stage.instance, &observer)).await;
    let mut config = stage.instance.config.clone();
    config.env = Some([("FAKE_SIGN_IN".to_owned(), "none".to_owned())].into());
    let signed_out = EngineInstance::new("antigravity", config).unwrap();
    let info = within(detector.probe(&signed_out, &observer)).await;
    assert_eq!(info.auth_status, EngineAuthStatus::SignedOut);
    assert_eq!(sessions_asked(&stage), [1, 1, 0]);
}

#[tokio::test]
async fn a_probe_gives_up_on_an_engine_that_says_nothing() {
    let stage = Stage::new("codex");
    let script = "#!/bin/sh\nexec sleep 300\n";
    std::fs::write(stage.folder.path().join("engine"), script).unwrap();
    let host = Host::with(ApprovalOutcome::AllowOnce);
    let observer: Arc<dyn ProcessObserver> = host.clone();
    let asked = Instant::now();
    let info = within(Detector::new().probe(&stage.instance, &observer)).await;
    assert!(asked.elapsed() < Duration::from_secs(14));
    assert!(info.error.unwrap().contains("in time"));
    within(async {
        while host.ended.lock().len() < host.started.lock().len() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}

#[tokio::test]
async fn a_warm_pool_keeps_the_process_between_turns() {
    let stage = Stage::new("codex");
    let host = Host::with(ApprovalOutcome::AllowOnce);
    let pool: WarmPool<&str, dyn HarnessSession> = WarmPool::default();
    let session = stage.open(stage.options(), &host).await;
    let pid = session.pid();
    all(session.prompt("work".into()).await.unwrap()).await;
    pool.put("chat", session).await;
    let again = pool.take(&"chat").unwrap();
    assert_eq!(again.pid(), pid);
    all(again.prompt("work".into()).await.unwrap()).await;
    pool.put("chat", again).await;
    within(pool.shutdown_all()).await;
    assert_eq!(*host.ended.lock(), [pid]);
    assert!(pool.take(&"chat").is_none());
}

/// Secrets in Pengby's own environment. Setting a variable of a running
/// process is not safe, so this runs the check in a process that has them.
#[test]
fn an_engine_is_not_given_pengbys_secrets() {
    let checked = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "with_secrets", "--nocapture"])
        .env("WITH_SECRETS", "1")
        .env("PENGBY_SERVER_TOKEN", "leaked")
        .env("PENGBY_SERVER_PASSWORD", "leaked")
        .env("HAARNESS_SERVER_TOKEN", "leaked")
        .env("HAARNESS_SERVER_PASSWORD", "leaked")
        .env("CLAUDE_CODE_MESSAGING_TOKEN", "leaked")
        .env("ANTHROPIC_API_KEY", "ambient-key")
        .env("OPENAI_API_KEY", "ambient-key")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&checked.stdout);
    assert!(checked.status.success(), "{said}");
    assert!(said.contains("1 passed"), "{said}");
}

#[tokio::test]
#[ignore = "started by an_engine_is_not_given_pengbys_secrets"]
async fn with_secrets() {
    if std::env::var_os("WITH_SECRETS").is_none() {
        return;
    }
    let host = Host::with(ApprovalOutcome::AllowOnce);
    for driver in ALL {
        let stage = Stage::set(driver, json!({"env": {"MY_OWN": "kept"}}));
        let session = stage.open(stage.options(), &host).await;
        let env = stage.read("env");
        assert!(!env.contains("leaked"), "{driver}");
        assert!(env.contains("MY_OWN=kept"), "{driver}");
        session.shutdown().await;
    }
    // An account of its own does not run on another account's key.
    let keyed = Stage::new("claude-code");
    let session = keyed.open(keyed.options(), &host).await;
    assert!(keyed.read("env").contains("ANTHROPIC_API_KEY=ambient-key"));
    session.shutdown().await;
    let folder = keyed.folder.path().join("account");
    let own = Stage::set("claude-code", json!({"configDir": folder}));
    let session = own.open(own.options(), &host).await;
    let env = own.read("env");
    assert!(!env.contains("ANTHROPIC_API_KEY"));
    assert!(env.contains(&format!("CLAUDE_CONFIG_DIR={}", folder.display())));
    session.shutdown().await;
}

#[tokio::test]
async fn reading_versions_starts_each_program_once() {
    let stage = Stage::new("codex");
    let observer: Arc<dyn ProcessObserver> = Arc::new(Unobserved);
    let detector = Detector::new();
    let engines = [stage.instance.clone()];
    detector.read_versions(&engines, &observer).await;
    assert_eq!(stage.read("args").trim(), "--version");
    std::fs::remove_file(stage.folder.path().join("args")).unwrap();
    detector.read_versions(&engines, &observer).await;
    assert_eq!(stage.read("args"), "");
}

// --------------------------------------------------------------- the engine

struct Fake {
    folder: PathBuf,
    lines: std::io::Lines<std::io::StdinLock<'static>>,
    received: std::fs::File,
}

#[allow(clippy::unused_self)]
impl Fake {
    /// The next message; the engine ends with its input.
    fn read(&mut self) -> Value {
        let Some(Ok(line)) = self.lines.next() else {
            std::process::exit(0);
        };
        writeln!(self.received, "{line}").unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn say(&self, message: &Value) {
        let mut out = std::io::stdout().lock();
        writeln!(out, "{message}").unwrap();
        out.flush().unwrap();
    }

    fn file(&self) -> String {
        self.folder.join("work/hello.txt").display().to_string()
    }

    /// Starts something that would outlive the engine, then goes deaf.
    #[allow(clippy::zombie_processes)]
    fn start_child(&self) {
        let mut command = Command::new("sleep");
        command.arg("300");
        let child = command.spawn().unwrap();
        std::fs::write(self.folder.join("child"), child.id().to_string()).unwrap();
        // Codex runs each command in a group of its own.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let stray = command.spawn().unwrap();
        std::fs::write(self.folder.join("stray"), stray.id().to_string()).unwrap();
    }

    fn hang(&mut self) -> ! {
        loop {
            if self.lines.next().is_none() {
                std::thread::sleep(Duration::from_secs(300));
            }
        }
    }

    fn die(&self) -> ! {
        eprintln!("out of luck");
        std::process::exit(3);
    }
}

#[test]
#[ignore = "started by the other tests as the engine"]
fn fake_engine() {
    let (Ok(driver), Ok(folder)) = (std::env::var("FAKE_ENGINE"), std::env::var("FAKE_FOLDER"))
    else {
        return;
    };
    let folder = PathBuf::from(folder);
    // Not from the file: a probe runs two of these at once.
    let args = std::env::var("FAKE_ARGS").unwrap();
    if args.trim() == "--version" {
        println!("\nengine 9.8.7");
        std::process::exit(0);
    }
    if args.trim() == "usage" {
        println!("\nNeon Models\tWeekly Limit Remaining\t92%\t2027-01-03T01:36:41Z");
        std::process::exit(0);
    }
    let received = std::fs::File::options()
        .create(true)
        .append(true)
        .open(folder.join("received"))
        .unwrap();
    let mut fake = Fake {
        folder,
        lines: std::io::stdin().lock().lines(),
        received,
    };
    // Some programs greet before they speak their protocol.
    println!("Welcome!");
    match driver.as_str() {
        "claude-code" => claude(&mut fake, &args),
        "codex" => codex(&mut fake),
        "antigravity" => acp(&mut fake),
        "pi" => pi(&mut fake),
        other => panic!("{other}"),
    }
}

// Claude Code

fn claude(fake: &mut Fake, args: &str) {
    let resumed = args.contains("--resume\nearlier");
    let session = match (resumed, args.contains("--fork-session")) {
        (true, true) => "forked",
        (true, false) => "earlier",
        _ => "new",
    };
    let given = |flag: &str| args.lines().skip_while(|arg| *arg != flag).nth(1);
    let mut runs = (
        given("--model").unwrap_or("default").to_owned(),
        given("--effort").map(str::to_owned),
    );
    loop {
        let message = fake.read();
        match message["type"].as_str().unwrap() {
            "control_request" => claude_control(fake, &message, &mut runs),
            "user" => claude_turn(fake, session, &message),
            other => panic!("{other}"),
        }
    }
}

fn claude_control(fake: &Fake, message: &Value, runs: &mut (String, Option<String>)) {
    let request = &message["request"];
    let levels = |model: &str| match model {
        "haiku" => &["low", "high"][..],
        "old" => &[],
        _ => &["low", "high", "xhigh"],
    };
    let answer = match request["subtype"].as_str().unwrap() {
        "initialize" => {
            let model = |id: &str, name: &str| {
                json!({"value": id, "displayName": name, "description": "The usual",
                       "supportedEffortLevels": levels(id)})
            };
            json!({
                "models": [model("default", "Default"), model("opus", "Opus 5.6"),
                           model("haiku", "Haiku 5.5"), model("old", "Haiku 4.5")],
                "account": {"subscriptionType": "max", "apiProvider": "firstParty"},
                "current_permission_mode": "default",
            })
        }
        "set_model" => {
            let model = request["model"].as_str().unwrap();
            if !["default", "opus", "haiku", "old", "unlisted"].contains(&model) {
                return fake.say(&json!({"type": "control_response", "response": {
                    "subtype": "error", "request_id": message["request_id"],
                    "error": format!("Model '{model}' not found")}}));
            }
            model.clone_into(&mut runs.0);
            json!({})
        }
        "apply_flag_settings" => {
            runs.1 = request["settings"]["effortLevel"]
                .as_str()
                .map(str::to_owned);
            json!({})
        }
        // What it does not take, it passes over.
        "get_settings" => {
            let levels = levels(&runs.0);
            let asked = runs.1.as_deref().filter(|effort| levels.contains(effort));
            let effort = asked.or(levels.contains(&"high").then_some("high"));
            json!({"applied": {"model": runs.0, "effort": effort}})
        }
        _ => json!({}),
    };
    fake.say(&json!({"type": "control_response", "response": {
        "subtype": "success", "request_id": message["request_id"], "response": answer}}));
}

/// A message is a text, or a list with the text after any images.
fn claude_text(message: &Value) -> String {
    let content = &message["message"]["content"];
    let text = content.as_str().or(content[0]["text"].as_str());
    text.unwrap().to_owned()
}

fn claude_turn(fake: &mut Fake, session: &str, message: &Value) {
    let text = claude_text(message);
    let mut answered = vec![message["uuid"].clone()];
    fake.say(
        &json!({"type": "system", "subtype": "init", "session_id": session,
                      "model": "claude-haiku-5-5", "apiKeySource": "none", "tools": []}),
    );
    if text != "/compact" {
        fake.say(
            &json!({"type": "user", "isReplay": true, "uuid": message["uuid"],
                          "message": message["message"], "session_id": session}),
        );
    }
    let stream = |fake: &Fake, event: Value| {
        fake.say(
            &json!({"type": "stream_event", "event": event, "parent_tool_use_id": null,
                         "session_id": session}),
        );
    };
    let call = |fake: &Fake, name: &str, input: Value| {
        fake.say(
            &json!({"type": "assistant", "parent_tool_use_id": null, "session_id": session,
                          "message": {"id": "msg_1", "role": "assistant", "content": [
                              {"type": "tool_use", "id": "toolu_1", "name": name, "input": input}]}}),
        );
    };
    let returned = |fake: &Fake, content: &str, failed: bool, details: Value| {
        fake.say(
            &json!({"type": "user", "parent_tool_use_id": null, "session_id": session,
                          "message": {"role": "user", "content": [
                              {"type": "tool_result", "tool_use_id": "toolu_1",
                               "content": content, "is_error": failed}]},
                          "tool_use_result": details}),
        );
    };
    let ask = |fake: &mut Fake, name: &str, input: &Value| -> Value {
        fake.say(
            &json!({"type": "control_request", "request_id": "ask-1", "request": {
            "subtype": "can_use_tool", "tool_name": name, "input": input, "tool_use_id": "toolu_1",
            "blocked_path": input["file_path"],
            "permission_suggestions": [
                {"type": "setMode", "mode": "acceptEdits", "destination": "session"}]}}),
        );
        loop {
            let message = fake.read();
            // Our own answers come back, as they do with replay on.
            if message["type"] == "control_response" {
                fake.say(&message);
                return message["response"]["response"].clone();
            }
            claude_control(fake, &message, &mut Default::default());
        }
    };
    let mut reply = "All done.".to_owned();
    let mut stopped = false;
    match text.as_str() {
        "work" | "outside" => {
            stream(
                fake,
                json!({"type": "content_block_delta", "index": 0,
                       "delta": {"type": "thinking_delta", "thinking": "Let me see."}}),
            );
            let path = if text == "work" {
                fake.file()
            } else {
                "/etc/pengby-test".to_owned()
            };
            let input = json!({"file_path": path, "content": "hi\n"});
            call(fake, "Write", input.clone());
            let answer = ask(fake, "Write", &input);
            stopped = answer["interrupt"] == true;
            if answer["behavior"] == "allow" {
                assert_eq!(answer["updatedInput"], input);
                returned(
                    fake,
                    "File created",
                    false,
                    json!({"type": "create", "filePath": fake.file(), "content": "hi\n",
                           "structuredPatch": [], "originalFile": null}),
                );
            } else {
                let why = answer["message"].as_str().unwrap().to_owned();
                returned(fake, &why, true, json!(format!("Error: {why}")));
            }
        }
        "ask" => {
            let input = json!({"questions": [{"question": "Tea or coffee?", "header": "Drink",
                "multiSelect": false, "options": [
                    {"label": "Tea", "description": ""}, {"label": "Coffee", "description": ""}]}]});
            call(fake, "AskUserQuestion", input.clone());
            let answer = ask(fake, "AskUserQuestion", &input);
            let chosen = &answer["updatedInput"]["answers"]["Tea or coffee?"];
            reply = format!("You chose {}", chosen.as_str().unwrap());
            returned(fake, "answered", false, Value::Null);
        }
        "wait" => {
            call(fake, "Bash", json!({"command": "sleep 60"}));
            loop {
                let message = fake.read();
                if message["type"] == "user" {
                    let progress = |state: &str| {
                        json!({"type": "command_lifecycle", "command_uuid": message["uuid"],
                               "state": state, "session_id": session})
                    };
                    fake.say(&progress("queued"));
                    returned(fake, "slept", false, json!({"stdout": "slept"}));
                    fake.say(&progress("started"));
                    fake.say(
                        &json!({"type": "user", "isReplay": true, "uuid": message["uuid"],
                                     "message": message["message"]}),
                    );
                    reply = format!("Noted: {}", claude_text(&message));
                    answered.push(message["uuid"].clone());
                    fake.say(&progress("completed"));
                    break;
                }
                claude_control(fake, &message, &mut Default::default());
                if message["request"]["subtype"] == "interrupt" {
                    returned(fake, "Interrupted by user", true, Value::Null);
                    stopped = true;
                    break;
                }
            }
        }
        "hang" => {
            fake.start_child();
            call(fake, "Bash", json!({"command": "sleep 300"}));
            fake.hang();
        }
        "die" => fake.die(),
        "/compact" => reply = String::new(),
        other => panic!("{other}"),
    }
    let usage = json!({"input_tokens": 30, "cache_read_input_tokens": 60,
                       "cache_creation_input_tokens": 10, "output_tokens": 7});
    if stopped {
        fake.say(
            &json!({"type": "result", "subtype": "error_during_execution", "is_error": true,
                          "num_turns": 1, "session_id": session, "usage": usage,
                          "total_cost_usd": 0.01, "errors": ["[ede_diagnostic] stopped"],
                          "user_message_uuids": answered}),
        );
        return;
    }
    if !reply.is_empty() {
        let (first, second) = reply.split_at(3);
        stream(
            fake,
            json!({"type": "content_block_start", "index": 1,
                   "content_block": {"type": "text", "text": ""}}),
        );
        for part in [first, second] {
            stream(
                fake,
                json!({"type": "content_block_delta", "index": 1,
                       "delta": {"type": "text_delta", "text": part}}),
            );
        }
        fake.say(
            &json!({"type": "assistant", "parent_tool_use_id": null, "session_id": session,
                          "message": {"id": "msg_2", "role": "assistant",
                                      "content": [{"type": "text", "text": reply}]}}),
        );
    }
    fake.say(
        &json!({"type": "result", "subtype": "success", "is_error": false, "result": reply,
                      "stop_reason": "end_turn", "num_turns": 1, "session_id": session,
                      "total_cost_usd": 0.01, "usage": usage, "user_message_uuids": answered}),
    );
}

// Codex

fn codex(fake: &mut Fake) {
    let mut thread = "new".to_owned();
    let mut turns = 0;
    loop {
        let message = fake.read();
        let Some(id) = message.get("id").cloned() else {
            continue;
        };
        let params = &message["params"];
        let result = match message["method"].as_str().unwrap() {
            "initialize" => json!({"userAgent": "engine/9.8.7"}),
            "account/read" => json!({"account": {"type": "chatgpt", "planType": "pro"},
                                     "requiresOpenaiAuth": true}),
            "account/rateLimits/read" => json!({"rateLimits": {"limitId": "codex", "primary":
                {"usedPercent": 7, "windowDurationMins": 10080, "resetsAt": 1_799_112_957}}}),
            "config/read" => json!({"config": {
                "model": "luna", "model_reasoning_effort": "xhigh"}, "origins": {}}),
            "model/list" => {
                let model = |id: &str, name: &str, efforts: &[&str]| {
                    let efforts: Vec<_> = efforts
                        .iter()
                        .map(|effort| json!({"reasoningEffort": effort}))
                        .collect();
                    json!({"id": id, "model": id, "displayName": name, "isDefault": id == "sol",
                           "supportedReasoningEfforts": efforts})
                };
                json!({"data": [model("sol", "GPT Sol", &["low", "high", "xhigh"]),
                                model("luna", "GPT Luna", &["low", "high"])]})
            }
            "thread/start" | "thread/resume" | "thread/fork" => {
                thread = match message["method"].as_str().unwrap() {
                    "thread/start" => "new",
                    "thread/fork" => "forked",
                    _ => "earlier",
                }
                .into();
                json!({"thread": {"id": thread}, "model": params["model"].as_str().unwrap_or("sol"),
                       "reasoningEffort": "low"})
            }
            method @ ("turn/start" | "thread/compact/start") => {
                turns += 1;
                let turn = format!("turn-{turns}");
                let text = params["input"][0]["text"].as_str().unwrap_or("compact");
                let started = method == "turn/start";
                fake.say(&json!({"id": id, "result": if started {
                    json!({"turn": {"id": turn, "status": "inProgress"}})
                } else {
                    json!({})
                }}));
                codex_turn(fake, &thread, &turn, text);
                continue;
            }
            // Two pages: what an earlier turn left running, then this turn's.
            "thread/backgroundTerminals/list" => {
                let (call, process, next) = match params["cursor"].as_str() {
                    None => ("exec-before", "of-an-earlier-turn", Some("more")),
                    Some(_) => ("exec-2", "of-this-turn", None),
                };
                json!({"data": [{"itemId": call, "processId": process, "command": "sleep 60",
                    "cwd": "/"}], "nextCursor": next})
            }
            "thread/backgroundTerminals/terminate" => {
                let process = params["processId"].as_str().unwrap();
                std::fs::write(fake.folder.join("ended"), process).unwrap();
                json!({"terminated": true})
            }
            other => panic!("{other}"),
        };
        fake.say(&json!({"id": id, "result": result}));
    }
}

/// Waits for the answer to the request `asked`; stops are heeded.
fn codex_answer(fake: &mut Fake, asked: u64) -> Option<Value> {
    let mut stopped = false;
    loop {
        let message = fake.read();
        if message["method"] == "turn/interrupt" {
            fake.say(&json!({"id": message["id"], "result": {}}));
            stopped = true;
        } else if message["id"] == asked {
            if !stopped && message["result"]["decision"] == "cancel" {
                // Stopped with the refusal; the interrupt follows.
                let interrupt = fake.read();
                fake.say(&json!({"id": interrupt["id"], "result": {}}));
                stopped = true;
            }
            return (!stopped).then(|| message["result"].clone());
        }
    }
}

fn codex_turn(fake: &mut Fake, thread: &str, turn: &str, text: &str) {
    let tell = |fake: &Fake, method: &str, more: Value| {
        let mut params = json!({"threadId": thread, "turnId": turn});
        for (key, value) in more.as_object().unwrap() {
            params[key] = value.clone();
        }
        fake.say(&json!({"method": method, "params": params, "emittedAtMs": 1}));
    };
    let end = |fake: &Fake, status: &str| {
        tell(
            fake,
            "turn/completed",
            json!({"turn": {"id": turn, "status": status, "error": null, "items": []}}),
        );
    };
    tell(
        fake,
        "turn/started",
        json!({"turn": {"id": turn, "status": "inProgress"}}),
    );
    let mut reply = "All done.".to_owned();
    match text {
        "work" => {
            tell(
                fake,
                "item/reasoning/summaryTextDelta",
                json!({"itemId": "r", "delta": "Let me see.", "summaryIndex": 0}),
            );
            let item = |status: &str| {
                json!({"item": {"type": "fileChange", "id": "exec-1", "status": status,
                    "changes": [{"path": fake.file(), "kind": {"type": "add"}, "diff": "hi\n"}]}})
            };
            let (begun, made, declined) = (item("inProgress"), item("completed"), item("declined"));
            tell(fake, "item/started", begun);
            fake.say(
                &json!({"id": 0, "method": "item/fileChange/requestApproval", "params":
                {"threadId": thread, "turnId": turn, "itemId": "exec-1", "reason": null}}),
            );
            let Some(answer) = codex_answer(fake, 0) else {
                return end(fake, "interrupted");
            };
            tell(fake, "serverRequest/resolved", json!({"requestId": 0}));
            let accepted = answer["decision"] == "accept";
            tell(
                fake,
                "item/completed",
                if accepted { made } else { declined },
            );
        }
        "ask" => {
            fake.say(
                &json!({"id": 5, "method": "item/tool/requestUserInput", "params":
                {"threadId": thread, "turnId": turn, "itemId": "ask-1", "questions": [
                    {"id": "drink", "header": "Drink", "question": "Tea or coffee?",
                     "isOther": false, "isSecret": false, "options": [
                        {"label": "Tea", "description": ""},
                        {"label": "Coffee", "description": ""}]}]}}),
            );
            let answer = codex_answer(fake, 5).unwrap();
            let chosen = &answer["answers"]["drink"]["answers"][0];
            reply = format!("You chose {}", chosen.as_str().unwrap());
        }
        "wait" | "hang" => {
            if text == "hang" {
                fake.start_child();
            }
            let item = |status: &str| {
                json!({"item": {"type": "commandExecution", "id": "exec-2", "status": status,
                    "command": "/bin/zsh -lc 'sleep 60'", "aggregatedOutput": null,
                    "exitCode": 0}})
            };
            tell(fake, "item/started", item("inProgress"));
            if text == "hang" {
                fake.hang();
            }
            let message = fake.read();
            if message["method"] == "turn/interrupt" {
                fake.say(&json!({"id": message["id"], "result": {}}));
                // The command is never said to have ended.
                return end(fake, "interrupted");
            }
            assert_eq!(message["method"], "turn/steer");
            assert_eq!(message["params"]["expectedTurnId"], turn);
            fake.say(&json!({"id": message["id"], "result": {"turnId": turn}}));
            tell(fake, "item/completed", item("completed"));
            let steer = json!({"item": {"type": "userMessage", "id": "u",
                "clientId": message["params"]["clientUserMessageId"],
                "content": message["params"]["input"]}});
            tell(fake, "item/started", steer.clone());
            tell(fake, "item/completed", steer);
            let word = &message["params"]["input"][0]["text"];
            reply = format!("Noted: {}", word.as_str().unwrap());
        }
        "die" => fake.die(),
        "compact" => {
            let item = json!({"item": {"type": "contextCompaction", "id": "c"}});
            tell(fake, "item/started", item.clone());
            tell(fake, "item/completed", item);
            return end(fake, "completed");
        }
        other => panic!("{other}"),
    }
    let said = |text: &str| {
        json!({"item": {"type": "agentMessage", "id": "m", "text": text,
                               "phase": "final_answer"}})
    };
    tell(fake, "item/started", said(""));
    let (first, second) = reply.split_at(3);
    for part in [first, second] {
        tell(
            fake,
            "item/agentMessage/delta",
            json!({"itemId": "m", "delta": part}),
        );
    }
    tell(fake, "item/completed", said(&reply));
    let count = json!({"totalTokens": 107, "inputTokens": 100, "cachedInputTokens": 60,
                       "outputTokens": 7, "reasoningOutputTokens": 0});
    tell(
        fake,
        "thread/tokenUsage/updated",
        json!({"tokenUsage": {"total": count, "last": count, "modelContextWindow": 1000}}),
    );
    end(fake, "completed");
}

// Antigravity, as an ACP agent

fn acp(fake: &mut Fake) {
    let mut settings = acp_settings("neon");
    let mut sign_in = std::env::var("FAKE_SIGN_IN").unwrap_or_default();
    let mut session = "new".to_owned();
    // A session the agent has no more, and one that tells nothing again.
    let gone = std::env::var("FAKE_GONE").unwrap_or_default();
    let quiet = std::env::var("FAKE_QUIET_RETURN").is_ok();
    let only_loads = std::env::var("FAKE_ONLY_LOADS").is_ok();
    loop {
        let message = fake.read();
        let Some(id) = message.get("id").cloned() else {
            continue;
        };
        let params = message["params"].clone();
        let opened = |settings: &Value, id: Option<&str>| {
            let mut opened = json!({"configOptions": settings});
            if let Some(id) = id {
                opened["sessionId"] = json!(id);
            }
            opened
        };
        let result = match message["method"].as_str().unwrap() {
            "initialize" => {
                let can = &params["clientCapabilities"];
                assert_ne!(can["fs"]["writeTextFile"], true);
                assert_ne!(can["terminal"], true);
                let sessions = if only_loads {
                    json!({"close": {}})
                } else {
                    json!({"resume": {}, "close": {}, "fork": {}})
                };
                json!({"protocolVersion": 1, "agentInfo": {"name": "engine", "version": "9.8.7"},
                    "agentCapabilities": {"loadSession": true, "promptCapabilities": {"image": true},
                        "mcpCapabilities": {"http": true},
                        "sessionCapabilities": sessions,
                        "_meta": {"antigravity": {"systemPrompt": {"append": true}}}},
                    "authMethods": [{"id": "google", "name": "Google"}]})
            }
            "authenticate" if sign_in == "stored" => {
                assert_eq!(params["methodId"], "google");
                sign_in.clear();
                json!({})
            }
            "session/resume" | "session/load" if params["sessionId"] == gone.as_str() => {
                fake.say(&json!({"jsonrpc": "2.0", "id": id, "error":
                    {"code": -32603, "message": "Failed to read the session"}}));
                continue;
            }
            "session/resume" if quiet => json!({}),
            "authenticate" | "session/new" | "session/resume" if !sign_in.is_empty() => {
                fake.say(&json!({"jsonrpc": "2.0", "id": id, "error":
                    {"code": -32000, "message": "Authentication required"}}));
                continue;
            }
            "session/new" => opened(&settings, Some("new")),
            "session/resume" | "session/load" => {
                session = params["sessionId"].as_str().unwrap().into();
                opened(&settings, None)
            }
            "session/fork" => {
                session = "forked".into();
                opened(&settings, Some("forked"))
            }
            "session/set_config_option" => {
                let value = params["value"].as_str().unwrap();
                if params["configId"] == "model" {
                    // Its levels are the model's.
                    settings = acp_settings(value);
                } else {
                    let setting = settings.as_array_mut().unwrap().iter_mut();
                    let mut setting = setting.filter(|one| one["id"] == params["configId"]);
                    setting.next().unwrap()["currentValue"] = json!(value);
                }
                opened(&settings, None)
            }
            "session/close" => json!({}),
            "session/prompt" => {
                let text = params["prompt"][0]["text"].as_str().unwrap();
                // What it is to do comes after what it is to be.
                let text = text.rsplit("\n\n").next().unwrap();
                acp_turn(fake, &session, &id, text);
                continue;
            }
            other => panic!("{other}"),
        };
        fake.say(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }
}

fn acp_settings(model: &str) -> Value {
    let one = |id: &str, category: &str, current: &str, values: &[&str]| {
        let options: Vec<_> = values
            .iter()
            .map(|value| json!({"value": value, "name": value}))
            .collect();
        json!({"id": id, "name": id, "category": category, "type": "select",
               "currentValue": current, "options": options})
    };
    let effort = match model {
        "neon" => Some(&["low", "high", "xhigh"][..]),
        "carbon" => Some(&["low", "high"][..]),
        _ => None,
    };
    let models = one("model", "model", model, &["neon", "carbon", "conductor"]);
    let effort = effort.map(|levels| one("effort", "thought_level", "high", levels));
    let working = ["default", "accept-edits", "auto", "plan"];
    let working = one("mode", "mode", "default", &working);
    Value::Array(
        [models]
            .into_iter()
            .chain(effort)
            .chain([working])
            .collect(),
    )
}

fn acp_turn(fake: &mut Fake, session: &str, prompt: &Value, text: &str) {
    let update = |fake: &Fake, update: Value| {
        fake.say(&json!({"jsonrpc": "2.0", "method": "session/update",
                         "params": {"sessionId": session, "update": update}}));
    };
    let settle = |fake: &Fake, prompt: &Value, reason: &str, tokens: [u64; 3]| {
        let [input, cached, output] = tokens;
        fake.say(
            &json!({"jsonrpc": "2.0", "id": prompt, "result": {"stopReason": reason,
            "usage": {"inputTokens": input, "cachedReadTokens": cached, "cachedWriteTokens": 0,
                      "outputTokens": output, "totalTokens": input + cached + output}}}),
        );
    };
    let mut reply = "All done.".to_owned();
    let mut last = prompt.clone();
    match text {
        "work" | "outside" => {
            update(
                fake,
                json!({"sessionUpdate": "agent_thought_chunk",
                       "content": {"type": "text", "text": "Let me see."}}),
            );
            let path = if text == "work" {
                fake.file()
            } else {
                "/etc/pengby-test".to_owned()
            };
            let call = |kind: &str, status: &str, content: Value| {
                json!({"sessionUpdate": kind, "toolCallId": "call-1", "name": "write_file",
                    "args": {"Path": path, "Content": "hi\n"}, "kind": "edit", "status": status,
                    "title": format!("File ../../..{path}"), "locations": [{"path": path}],
                    "rawInput": {"Path": path, "Content": "hi\n"}, "content": content})
            };
            update(fake, call("tool_call", "in_progress", json!([])));
            update(fake, call("tool_call_update", "pending", json!([])));
            fake.say(
                &json!({"jsonrpc": "2.0", "id": "1", "method": "session/request_permission",
                "params": {"sessionId": session, "toolCall": call("tool_call", "pending", json!([])),
                    "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                                {"optionId": "deny", "name": "Deny", "kind": "reject_once"}]}}),
            );
            let mut answer = Value::Null;
            let mut cancelled = false;
            while answer.is_null() {
                let message = fake.read();
                if message["method"] == "session/cancel" {
                    cancelled = true;
                } else {
                    assert_eq!(message["id"], "1");
                    answer = message["result"]["outcome"].clone();
                }
            }
            if cancelled || answer["outcome"] == "cancelled" {
                return settle(fake, prompt, "cancelled", [1, 0, 0]);
            }
            let made = json!([{"type": "diff", "path": path, "newText": "hi\n"}]);
            let mut ended = if answer["optionId"] == "allow" {
                call("tool_call_update", "completed", made)
            } else {
                call("tool_call_update", "failed", json!([]))
            };
            ended["rawOutput"] = json!("Permission denied");
            update(fake, ended);
        }
        "wait" | "hang" => {
            if text == "hang" {
                fake.start_child();
            }
            update(
                fake,
                json!({"sessionUpdate": "tool_call", "toolCallId": "call-2", "kind": "execute",
                       "name": "run_command", "status": "in_progress", "title": "sleep 60",
                       "rawInput": {"CommandLine": "sleep 60"}}),
            );
            if text == "hang" {
                fake.hang();
            }
            let message = fake.read();
            if message["method"] == "session/cancel" {
                return settle(fake, prompt, "cancelled", [1, 0, 0]);
            }
            // The first prompt is over at once; its work goes on in the next.
            settle(fake, prompt, "end_turn", [1, 0, 0]);
            last = message["id"].clone();
            update(
                fake,
                json!({"sessionUpdate": "tool_call_update", "toolCallId": "call-2",
                       "status": "completed", "rawOutput": {"output": "slept"}}),
            );
            let word = &message["params"]["prompt"][0]["text"];
            reply = format!("Noted: {}", word.as_str().unwrap());
        }
        "die" => fake.die(),
        "/compact" => return settle(fake, prompt, "end_turn", [1, 0, 0]),
        other => panic!("{other}"),
    }
    let (first, second) = reply.split_at(3);
    for part in [first, second] {
        update(
            fake,
            json!({"sessionUpdate": "agent_message_chunk", "messageId": "m",
                   "content": {"type": "text", "text": part}}),
        );
    }
    update(
        fake,
        json!({"sessionUpdate": "usage_update", "used": 107, "size": 1000}),
    );
    settle(fake, &last, "end_turn", [40, 60, 7]);
}

// Pi

fn pi(fake: &mut Fake) {
    let mut session = "new".to_owned();
    let mut runs = ("small".to_owned(), "low".to_owned());
    loop {
        let message = fake.read();
        let command = message["type"].as_str().unwrap().to_owned();
        let data = match command.as_str() {
            "get_available_models" => json!({"models": [{"id": "small", "name": "Small",
                "provider": "local", "contextWindow": 1000},
                {"id": "large", "name": "Large", "provider": "local"}]}),
            "get_state" => json!({"model": {"id": runs.0, "provider": "local",
                "contextWindow": 1000}, "thinkingLevel": runs.1, "sessionId": "x",
                "sessionFile": session}),
            "set_model" => {
                message["modelId"].as_str().unwrap().clone_into(&mut runs.0);
                json!({})
            }
            "set_thinking_level" => {
                let level = message["level"].as_str().unwrap();
                let near = if level == "xhigh" { "high" } else { level };
                near.clone_into(&mut runs.1);
                json!({})
            }
            "switch_session" => {
                session = message["sessionPath"].as_str().unwrap().into();
                json!({"cancelled": false})
            }
            "clone" => {
                session = "forked".into();
                json!({"cancelled": false})
            }
            "compact" => json!({"summary": "short"}),
            "prompt" => json!({"disposition": "started"}),
            other => panic!("{other}"),
        };
        pi_answer(fake, &message, data);
        if command == "prompt" {
            pi_turn(fake, message["message"].as_str().unwrap());
        }
    }
}

fn pi_answer(fake: &Fake, message: &Value, data: Value) {
    fake.say(
        &json!({"type": "response", "id": message["id"], "command": message["type"],
                      "success": true, "data": data}),
    );
}

/// Heeds a stop until the answer to an open question comes; none if stopped.
fn pi_reply(fake: &mut Fake) -> Option<Value> {
    let mut stopped = false;
    let mut reply = None;
    loop {
        let message = fake.read();
        match message["type"].as_str().unwrap() {
            "extension_ui_response" if message["cancelled"] == true => {}
            "extension_ui_response" => reply = Some(message),
            "abort" => {
                pi_answer(fake, &message, Value::Null);
                stopped = true;
            }
            _ => pi_answer(fake, &message, Value::Null),
        }
        if stopped {
            fake.say(&json!({"type": "agent_settled", "aborted": true}));
            return None;
        }
        if reply.is_some() {
            return reply;
        }
    }
}

fn pi_turn(fake: &mut Fake, text: &str) {
    let mut reply = "All done.".to_owned();
    let delta = |fake: &Fake, kind: &str, delta: &str| {
        fake.say(&json!({"type": "message_update", "usage": {},
                         "assistantMessageEvent": {"type": kind, "contentIndex": 0, "delta": delta}}));
    };
    let user = |text: &str| {
        json!({"type": "message_start", "message": {"role": "user",
                        "content": [{"type": "text", "text": text}]}})
    };
    fake.say(&user(text));
    match text {
        "work" => {
            delta(fake, "thinking_delta", "Let me see.");
            fake.say(
                &json!({"type": "tool_execution_start", "toolCallId": "call-1",
                "toolName": "write", "args": {"path": fake.file(), "content": "hi\n"}}),
            );
            fake.say(
                &json!({"type": "extension_ui_request", "id": "ui-0", "method": "notify",
                             "message": "Nobody answers this"}),
            );
            fake.say(
                &json!({"type": "extension_ui_request", "id": "ui-1", "method": "confirm",
                             "title": "Write hello.txt?", "message": "It is new."}),
            );
            let Some(answer) = pi_reply(fake) else {
                return;
            };
            assert_eq!(answer["id"], "ui-1");
            assert_eq!(answer["confirmed"], true);
            fake.say(
                &json!({"type": "tool_execution_end", "toolCallId": "call-1",
                "toolName": "write", "isError": false, "durationMs": 3,
                "result": {"content": [{"type": "text", "text": "Written"}], "details": {}}}),
            );
        }
        "ask" => {
            fake.say(
                &json!({"type": "extension_ui_request", "id": "ui-2", "method": "select",
                             "title": "Tea or coffee?", "options": ["Tea", "Coffee"]}),
            );
            let answer = pi_reply(fake).unwrap();
            reply = format!("You chose {}", answer["value"].as_str().unwrap());
        }
        "wait" | "hang" => {
            if text == "hang" {
                fake.start_child();
            }
            fake.say(
                &json!({"type": "tool_execution_start", "toolCallId": "call-2",
                             "toolName": "bash", "args": {"command": "sleep 60"}}),
            );
            if text == "hang" {
                fake.hang();
            }
            loop {
                let message = fake.read();
                match message["type"].as_str().unwrap() {
                    "steer" => {
                        pi_answer(fake, &message, json!({"disposition": "queued"}));
                        fake.say(
                            &json!({"type": "tool_execution_end", "toolCallId": "call-2",
                            "toolName": "bash", "isError": false, "result": {"content": []}}),
                        );
                        let word = message["message"].as_str().unwrap();
                        fake.say(&user(word));
                        reply = format!("Noted: {word}");
                        break;
                    }
                    "abort" => {
                        fake.say(&json!({"type": "agent_settled", "aborted": true}));
                        pi_answer(fake, &message, Value::Null);
                        return;
                    }
                    _ => pi_answer(fake, &message, Value::Null),
                }
            }
        }
        "die" => fake.die(),
        other => panic!("{other}"),
    }
    delta(fake, "text_start", "");
    let (first, second) = reply.split_at(3);
    for part in [first, second] {
        delta(fake, "text_delta", part);
    }
    fake.say(
        &json!({"type": "message_end", "message": {"role": "assistant", "stopReason": "stop",
        "content": [{"type": "text", "text": reply}],
        "usage": {"input": 40, "cacheRead": 60, "cacheWrite": 0, "output": 7,
                  "cost": {"total": 0.01}}}}),
    );
    fake.say(&json!({"type": "agent_settled", "aborted": false}));
}
