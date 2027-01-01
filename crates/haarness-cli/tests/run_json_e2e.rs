//! `pengby run --format json` against a model endpoint on this computer: the
//! tools a run without a person offers, its agents included, a line for each
//! tool call, the last line with what the run used, and the exit status of a
//! reply that never fits the model's output limit.

use std::{
    path::PathBuf,
    process::{Output, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{net::TcpListener, process::Command, time::timeout};
use uuid::Uuid;

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(port: u16) -> Self {
        let root = std::env::temp_dir().join(format!("haarness-run-json-{}", Uuid::now_v7()));
        for folder in ["workspace/.haarness", "data", "home"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        std::fs::write(
            root.join("workspace/.haarness/config.toml"),
            format!(
                "[providers.local]\nprotocol = \"openai-chat-completions\"\nname = \"Local\"\n\
                 base_url = \"http://127.0.0.1:{port}/v1\"\nrequires_auth = false\n\
                 models = [\"local-1\"]\ncontext_window = 200000\n"
            ),
        )
        .unwrap();
        std::fs::write(root.join("workspace/notes.txt"), "the notes\n").unwrap();
        Self { root }
    }

    fn arguments(&self) -> Vec<std::ffi::OsString> {
        vec![
            "--workspace".into(),
            self.root.join("workspace").into(),
            "--data-dir".into(),
            self.root.join("data").into(),
        ]
    }

    async fn run(&self, arguments: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pengby"));
        command
            .args(self.arguments())
            .args(["run", "-m", "local/local-1"])
            .args(arguments)
            .current_dir(self.root.join("workspace"))
            .env("HOME", self.root.join("home"))
            .env("HAARNESS_HOME", self.root.join("home"))
            .env("RUST_LOG", "warn")
            .stdin(Stdio::null())
            .kill_on_drop(true);
        timeout(Duration::from_secs(120), command.output())
            .await
            .expect("the run ends")
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::process::Command::new(env!("CARGO_BIN_EXE_pengby"))
            .args(self.arguments())
            .args(["serve", "--stop"])
            .current_dir(self.root.join("workspace"))
            .env("HOME", self.root.join("home"))
            .env("HAARNESS_HOME", self.root.join("home"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn reply(delta: &Value, finish: &str) -> String {
    let chunk = json!({"choices": [{"delta": delta}]});
    let end = json!({
        "choices": [{"delta": {}, "finish_reason": finish}],
        "usage": {"prompt_tokens": 1000, "completion_tokens": 10,
            "prompt_tokens_details": {"cached_tokens": 600}},
    });
    format!("data: {chunk}\n\ndata: {end}\n\ndata: [DONE]\n\n")
}

fn call(name: &str, arguments: &Value) -> String {
    reply(
        &json!({"tool_calls": [{"index": 0, "id": format!("call_{name}"), "type": "function",
            "function": {"name": name, "arguments": arguments.to_string()}}]}),
        "tool_calls",
    )
}

/// What the model says to `body`: it follows the words of the prompt.
fn answer(body: &Value) -> String {
    let messages = body["messages"].as_array().unwrap();
    let said = |words: &str| {
        messages.iter().any(|message| {
            message["role"] == "user" && message["content"].to_string().contains(words)
        })
    };
    let answered = messages.iter().any(|message| message["role"] == "tool");
    if body["tools"].as_array().is_none_or(Vec::is_empty) {
        reply(&json!({"content": "A title"}), "stop")
    } else if said("never ends") {
        reply(&json!({"content": "and on"}), "length")
    } else if said("look into the notes") && !answered {
        call("read", &json!({"path": "notes.txt"}))
    } else if said("hand it on") && !answered {
        call(
            "task",
            &json!({"prompt": "look into the notes", "agent": "general",
                "description": "Read the notes"}),
        )
    } else {
        reply(&json!({"content": "All done."}), "stop")
    }
}

fn lines(output: &Output) -> Vec<Value> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|_| panic!("not JSON: {line}")))
        .collect()
}

fn kinds(lines: &[Value]) -> Vec<&str> {
    lines
        .iter()
        .map(|line| line["type"].as_str().unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_json_run_tells_its_tools_its_usage_and_a_reply_that_never_fits() {
    let bodies: Arc<Mutex<Vec<Value>>> = Arc::default();
    let seen = bodies.clone();
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
            let seen = seen.clone();
            async move {
                let stream = answer(&body);
                seen.lock().unwrap().push(body);
                (
                    [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                    stream,
                )
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let endpoint = tokio::spawn(async move { axum::serve(listener, app).await });
    let fixture = Fixture::new(port);

    // The run hands its work to an agent, which reads a file.
    let output = fixture
        .run(&["--yolo", "--format", "json", "hand it on"])
        .await;
    let printed = lines(&output);
    assert!(
        output.status.success(),
        "{printed:?}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        kinds(&printed),
        ["tool_call", "tool_result", "assistant", "result"]
    );
    let [called, returned, said, last] = &printed[..] else {
        unreachable!()
    };
    assert_eq!(called["tool"], "task");
    assert_eq!(called["input"]["prompt"], "look into the notes");
    assert_eq!(called["callID"], returned["callID"]);
    assert_eq!(returned["status"], "completed");
    assert!(
        returned["output"].as_str().unwrap().contains("All done."),
        "{returned}"
    );
    assert_eq!(
        *said,
        json!({"type": "assistant", "threadID": called["threadID"], "turnID": called["turnID"],
            "text": "All done."}),
        "a reply's line is what it always was"
    );
    assert_eq!(last["status"], "completed");
    assert_eq!(last["stop_reason"], "end_turn");
    assert_eq!(last["session_id"], called["threadID"]);
    // Two requests of the run and two of its agent.
    assert_eq!(last["requests"], 4);
    assert_eq!(
        last["usage"],
        json!({"input_tokens": 4000, "cache_read_tokens": 2400, "cache_write_tokens": 0,
            "output_tokens": 40})
    );
    assert_eq!(last["cost_usd"], Value::Null, "nobody knows the price");

    // Neither the run nor its agent was offered a tool that needs a person.
    let offered = {
        let bodies = bodies.lock().unwrap();
        bodies
            .iter()
            .filter_map(|body| body["tools"].as_array())
            .filter(|tools| !tools.is_empty())
            .map(|tools| {
                tools
                    .iter()
                    .map(|tool| tool["function"]["name"].as_str().unwrap().to_owned())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(offered.len(), 4);
    for tools in &offered {
        assert!(tools.iter().any(|name| name == "read"), "{tools:?}");
        for name in ["question", "present"] {
            assert!(!tools.iter().any(|tool| tool == name), "{name}: {tools:?}");
        }
    }

    // A reply still cut off after the run went on is no success.
    let output = fixture
        .run(&["--format", "json", "a story that never ends"])
        .await;
    assert_eq!(output.status.code(), Some(1));
    let printed = lines(&output);
    assert_eq!(
        kinds(&printed),
        ["assistant", "assistant", "assistant", "error", "result"]
    );
    assert!(
        printed[3]["message"]
            .as_str()
            .unwrap()
            .contains("was cut off at its output limit"),
        "{printed:?}"
    );
    let last = &printed[4];
    assert_eq!(last["status"], "failed");
    assert_eq!(last["stop_reason"], "output_limit");
    assert_eq!(last["message"], printed[3]["message"]);
    assert_eq!(last["requests"], 3);
    assert_eq!(last["usage"]["output_tokens"], 30);

    // In plain words too, with what there is of the reply.
    let output = fixture.run(&["another that never ends"]).await;
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stdout).contains("and on"));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("was cut off at its output limit"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    // A run refused before it has a chat ends with a last line as well.
    let output = fixture
        .run(&["--format", "json", "--command", "no-such-command", "x"])
        .await;
    assert_eq!(output.status.code(), Some(1));
    let printed = lines(&output);
    assert_eq!(kinds(&printed), ["error", "result"]);
    assert_eq!(printed[1]["status"], "failed");
    assert_eq!(printed[1]["stop_reason"], "error");
    assert_eq!(printed[1]["requests"], 0);
    endpoint.abort();
}
