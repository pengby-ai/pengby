//! Local servers that start when used and stop when not, over real processes.
use super::*;
use crate::elicitation_tests::until;
use haarness_core::ElicitationRequest;
use haarness_protocol::{ElicitationReply, ThreadId};
use serde_json::json;

/// A server with one of everything, which writes a line to its log each time
/// it starts and says which process answered.
const SERVER: &str = r#"
import json, os, sys, threading, time
log = os.environ["LOG"]
def note(line):
    with open(log, "a") as out:
        out.write(line + "\n")
note("start %d" % os.getpid())
if os.path.exists(log + ".broken"):
    sys.exit("the server is broken")
lock = threading.Lock()
def send(message):
    with lock:
        sys.stdout.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
        sys.stdout.flush()
answers = {}
def call(message):
    params = message["params"]
    name = params["name"]
    text = str(os.getpid())
    if name == "slow":
        time.sleep(params["arguments"]["seconds"])
    if name == "ask":
        ready = threading.Event()
        answers["q1"] = [ready, None]
        send({"id": "q1", "method": "elicitation/create", "params": {
            "message": "Which one?",
            "requestedSchema": {"type": "object", "properties": {"one": {"type": "string"}}}}})
        ready.wait()
        text = json.dumps(answers["q1"][1])
    send({"id": message["id"], "result": {"content": [{"type": "text", "text": text}]}})
for line in sys.stdin:
    message = json.loads(line)
    method = message.get("method")
    if method is None:
        waiting = answers[message["id"]]
        waiting[1] = message.get("result")
        waiting[0].set()
        continue
    if "id" not in message:
        continue
    result = None
    if method == "initialize":
        result = {"protocolVersion": message["params"]["protocolVersion"],
                  "capabilities": {"tools": {}, "resources": {}, "prompts": {}},
                  "serverInfo": {"name": "rests", "version": "1"}}
    elif method == "tools/list":
        result = {"tools": [{"name": name, "description": name, "inputSchema": {"type": "object"}}
                            for name in ["pid", "slow", "ask"]]}
    elif method == "resources/list":
        note("resources")
        result = {"resources": [{"uri": "note://one", "name": "one"}]}
    elif method == "resources/templates/list":
        result = {"resourceTemplates": []}
    elif method == "resources/read":
        result = {"contents": [{"uri": "note://one", "text": str(os.getpid())}]}
    elif method == "prompts/list":
        result = {"prompts": [{"name": "review"}]}
    elif method == "prompts/get":
        result = {"messages": [{"role": "user", "content": {"type": "text", "text": "Review it"}}]}
    elif method == "tools/call":
        threading.Thread(target=call, args=(message,), daemon=True).start()
        continue
    if result is None:
        send({"id": message["id"], "error": {"code": -32601, "message": "no " + method}})
    else:
        send({"id": message["id"], "result": result})
"#;

struct Fixture {
    root: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("haarness-mcp-rest-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&root).unwrap();
        Self { root }
    }
    fn config(&self, more: Value) -> McpConfigureRequest {
        let mut config = json!({
            "transport": "stdio", "command": "python3", "args": ["-c", SERVER],
            "env": {"LOG": self.root.join("log")},
        });
        for (key, value) in more.as_object().unwrap() {
            config[key] = value.clone();
        }
        serde_json::from_value(config).unwrap()
    }
    /// A registry as Pengby makes one when it starts, whose servers rest
    /// after a tenth of a second.
    fn registry(&self) -> NativeMcpRegistry {
        NativeMcpRegistry::default()
            .in_folder(&self.root)
            .remembering_in(self.root.join("inventory"))
            .with_local_servers(LocalServers {
                keep_alive: false,
                idle_timeout: Duration::from_millis(100),
            })
    }
    fn logged(&self, what: &str) -> usize {
        std::fs::read_to_string(self.root.join("log"))
            .unwrap_or_default()
            .lines()
            .filter(|line| line.starts_with(what))
            .count()
    }
    fn starts(&self) -> usize {
        self.logged("start")
    }
}

fn info(registry: &NativeMcpRegistry) -> McpServerInfo {
    registry.servers.read()["one"].shown()
}

fn process(registry: &NativeMcpRegistry) -> Option<String> {
    let info = info(registry);
    assert!(
        info.status == "connected" || info.process.is_none(),
        "{info:?}"
    );
    info.process
}

async fn rests(registry: &NativeMcpRegistry) {
    until("the server rested", || {
        process(registry).as_deref() == Some("idle")
    })
    .await;
}

async fn pid(registry: &NativeMcpRegistry) -> String {
    registry
        .call("one", "mcp__one__pid", json!({}))
        .await
        .unwrap()
        .text
}

async fn opened(registry: &NativeMcpRegistry, config: McpConfigureRequest) {
    let (_, started) = registry.prepare("one", config).unwrap();
    if let Some(started) = started {
        started.await.unwrap().unwrap();
    }
}

fn runs(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[tokio::test]
async fn an_unused_server_stops_and_the_next_call_starts_it_again() {
    let fixture = Fixture::new();
    let registry = fixture.registry();
    let told = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = told.clone();
    registry.announce_starts(move |_| {
        count.fetch_add(1, Ordering::SeqCst);
    });
    opened(&registry, fixture.config(json!({}))).await;
    let first = pid(&registry).await;
    let offered = registry.tool_snapshot();
    assert_eq!(offered.len(), 3);
    rests(&registry).await;
    until("its process ended", || !runs(&first)).await;

    // It is there as before: listed, offered and named, without a process.
    assert_eq!(registry.tool_snapshot(), offered);
    assert_eq!(registry.tools("one").await.unwrap(), offered);
    assert_eq!(
        registry.tool_server("mcp__one__slow").as_deref(),
        Some("one")
    );
    assert_eq!(registry.resource_servers(), ["one"]);
    assert_eq!(
        registry.resources("one").await.unwrap()[0]["uri"],
        "note://one"
    );
    assert_eq!(registry.prompts("one").await.unwrap()[0]["name"], "review");
    assert!(registry.resource_templates("one").await.unwrap().is_empty());
    assert!(
        registry.starting().is_none(),
        "a turn waits for no server at rest"
    );
    assert_eq!(fixture.starts(), 1);
    let before = told.load(Ordering::SeqCst);

    let second = pid(&registry).await;
    assert_ne!(first, second);
    assert_eq!(process(&registry).as_deref(), Some("running"));
    assert_eq!(registry.tool_snapshot(), offered);
    until("clients heard that it runs", || {
        told.load(Ordering::SeqCst) > before
    })
    .await;

    // Reading a resource and getting a prompt start it as a call does.
    for request in 0..2 {
        rests(&registry).await;
        if request == 0 {
            registry.read_resource("one", "note://one").await.unwrap();
        } else {
            registry
                .get_prompt("one", "review", json!({}))
                .await
                .unwrap();
        }
    }
    assert_eq!(fixture.starts(), 4);
}

#[tokio::test]
async fn requests_that_come_together_start_a_resting_server_once() {
    let fixture = Fixture::new();
    let registry = fixture.registry();
    opened(&registry, fixture.config(json!({}))).await;
    rests(&registry).await;
    let pids = futures::future::join_all((0..8).map(|_| pid(&registry))).await;
    assert!(pids.iter().all(|pid| *pid == pids[0]), "{pids:?}");
    assert_eq!(fixture.starts(), 2);
}

#[tokio::test]
async fn a_known_server_starts_only_when_it_is_used() {
    let fixture = Fixture::new();
    let config = || fixture.config(json!({}));
    let offered = {
        let registry = fixture.registry();
        opened(&registry, config()).await;
        rests(&registry).await;
        until("its inventory was kept", || {
            fixture.root.join("inventory").is_dir()
        })
        .await;
        registry.tool_snapshot()
    };
    assert_eq!(fixture.starts(), 1);

    // Pengby starts again: the server is offered at once, and not started.
    let registry = fixture.registry();
    let (shown, started) = registry.prepare("one", config()).unwrap();
    assert!(started.is_none());
    assert_eq!(shown.status, "connected");
    assert_eq!(shown.process.as_deref(), Some("idle"));
    assert_eq!(shown.keep_alive, Some(false));
    assert_eq!(shown.detail.as_deref(), Some("3 tools discovered"));
    assert_eq!(registry.tool_snapshot(), offered);
    assert!(registry.starting().is_none());
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(info(&registry).status, "connected");
    assert_eq!(fixture.starts(), 1);
    pid(&registry).await;
    assert_eq!(fixture.starts(), 2);

    // With other settings it is another server, asked what it offers.
    let registry = fixture.registry();
    opened(
        &registry,
        fixture.config(json!({"args":["-c", SERVER, "x"]})),
    )
    .await;
    assert_eq!(fixture.starts(), 3);
}

#[tokio::test]
async fn nothing_in_flight_is_cut_off() {
    let fixture = Fixture::new();
    let registry = fixture.registry();
    opened(&registry, fixture.config(json!({}))).await;
    // Many times the time it may go unused.
    let slow = registry.call("one", "slow", json!({"seconds": 1.0}));
    let watched = async {
        for _ in 0..16 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert_eq!(process(&registry).as_deref(), Some("running"));
        }
    };
    let (slow, ()) = tokio::join!(slow, watched);
    slow.unwrap();
    assert_eq!(fixture.starts(), 1);

    // A call nobody waits for any more (Stop) still runs to its end.
    let slow = registry.call("one", "slow", json!({"seconds": 1.0}));
    assert!(
        tokio::time::timeout(Duration::from_millis(200), slow)
            .await
            .is_err()
    );
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(process(&registry).as_deref(), Some("running"));
    rests(&registry).await;
    assert_eq!(fixture.starts(), 1);
}

/// Answers a server's question once told to.
struct Person {
    asked: AtomicBool,
    answer: tokio::sync::Notify,
}

#[async_trait]
impl Elicitor for Person {
    fn conversation(&self) -> ThreadId {
        ThreadId::new()
    }
    async fn elicit(&self, _request: ElicitationRequest) -> ElicitationReply {
        self.asked.store(true, Ordering::SeqCst);
        self.answer.notified().await;
        ElicitationReply::Accept {
            content: BTreeMap::from([("one".into(), json!("the first"))]),
        }
    }
}

#[tokio::test]
async fn a_server_waiting_for_a_person_s_answer_keeps_running() {
    let fixture = Fixture::new();
    let registry = fixture.registry();
    opened(&registry, fixture.config(json!({}))).await;
    let person = Arc::new(Person {
        asked: AtomicBool::new(false),
        answer: tokio::sync::Notify::new(),
    });
    let call = registry.call_for("one", "ask", json!({}), Some(person.clone()));
    let answered = async {
        until("the person was asked", || {
            person.asked.load(Ordering::SeqCst)
        })
        .await;
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(process(&registry).as_deref(), Some("running"));
        person.answer.notify_one();
    };
    let (result, ()) = tokio::join!(call, answered);
    assert!(result.unwrap().text.contains("the first"));
    assert_eq!(fixture.starts(), 1);
    rests(&registry).await;
}

#[tokio::test]
async fn a_server_kept_running_starts_with_pengby_and_never_rests() {
    let fixture = Fixture::new();
    {
        let registry = fixture.registry();
        opened(&registry, fixture.config(json!({}))).await;
        rests(&registry).await;
    }
    for (more, starts) in [
        (json!({"keep_alive": true}), 2),
        (json!({"lazy": false}), 3),
        // It may start late and then stay.
        (json!({"idle_timeout_secs": 0}), 3),
    ] {
        let registry = fixture.registry();
        opened(&registry, fixture.config(more.clone())).await;
        assert_eq!(fixture.starts(), starts, "{more}");
        if process(&registry).as_deref() == Some("idle") {
            pid(&registry).await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(process(&registry).as_deref(), Some("running"), "{more}");
        assert_eq!(
            info(&registry).keep_alive,
            Some(more.get("idle_timeout_secs").is_none())
        );
    }
}

/// A server that no longer starts says why to each request, keeps its tools
/// in the model's list meanwhile, and is tried again by the next one.
#[tokio::test]
async fn a_failed_wake_gives_the_server_s_own_reason_and_is_tried_again() {
    let fixture = Fixture::new();
    let registry = fixture.registry();
    opened(&registry, fixture.config(json!({}))).await;
    let offered = registry.tool_snapshot();
    rests(&registry).await;
    let broken = fixture.root.join("log.broken");
    std::fs::write(&broken, "").unwrap();
    for _ in 0..2 {
        let error = registry
            .call("one", "pid", json!({}))
            .await
            .unwrap_err()
            .to_string();
        assert!(!error.contains("is not connected"), "{error}");
        assert_eq!(info(&registry).status, "failed");
        assert_eq!(registry.tool_snapshot(), offered);
    }
    assert_eq!(fixture.starts(), 3);
    std::fs::remove_file(broken).unwrap();
    pid(&registry).await;
    assert_eq!(process(&registry).as_deref(), Some("running"));
}

#[tokio::test]
async fn a_reload_leaves_a_resting_server_be_and_starts_one_now_kept_running() {
    let fixture = Fixture::new();
    let live = fixture.registry();
    opened(&live, fixture.config(json!({}))).await;
    rests(&live).await;
    let reload = |more: Value, local: LocalServers| {
        let candidate = fixture
            .registry()
            .with_local_servers(local)
            .following(&live);
        let (_, started) = candidate
            .prepare_reusing(&live, "one", fixture.config(more))
            .unwrap();
        assert!(started.is_none());
        live.replace_from(&candidate);
    };
    let short = LocalServers {
        keep_alive: false,
        idle_timeout: Duration::from_millis(100),
    };
    reload(json!({}), short);
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(process(&live).as_deref(), Some("idle"));
    assert_eq!(fixture.starts(), 1);

    // The person turns on "keep running": for this server, then for all.
    reload(json!({"keepAlive": true}), short);
    until("the server started", || {
        process(&live).as_deref() == Some("running")
    })
    .await;
    assert_eq!(info(&live).keep_alive, Some(true));
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(process(&live).as_deref(), Some("running"));
    // And off again: the process that runs goes on until it is unused.
    reload(json!({}), short);
    assert_eq!(process(&live).as_deref(), Some("running"));
    rests(&live).await;
    assert_eq!(fixture.starts(), 2);
    reload(
        json!({}),
        LocalServers {
            keep_alive: true,
            ..short
        },
    );
    until("the server started", || {
        process(&live).as_deref() == Some("running")
    })
    .await;
    assert_eq!(fixture.starts(), 3);
}

#[tokio::test]
async fn disconnecting_a_resting_server_keeps_it_from_starting() {
    let fixture = Fixture::new();
    let registry = fixture.registry();
    opened(&registry, fixture.config(json!({}))).await;
    rests(&registry).await;
    let shown = registry.disconnect("one").await.unwrap();
    assert_eq!(
        (shown.status.as_str(), shown.process),
        ("disconnected", None)
    );
    assert!(registry.call("one", "pid", json!({})).await.is_err());
    assert!(registry.resources("one").await.is_err());
    assert_eq!(fixture.starts(), 1);
    // Reconnecting starts it, used or not.
    let shown = registry.reconnect("one").await.unwrap();
    assert_eq!(shown.process.as_deref(), Some("running"));
    assert_eq!(fixture.starts(), 2);
}
