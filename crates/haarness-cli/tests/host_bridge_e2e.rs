//! What the person set up in Pengby once, used from chats on other coding
//! agents: their skills, their MCP servers, and each other.
//!
//! The server is the real program, with a real MCP server and a real skill
//! folder. Claude Code, Codex and Antigravity are stood in for by a script
//! that speaks the protocol of each and does what a message tells it to.
#![cfg(unix)]

use std::{
    fs,
    net::TcpListener,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

const TOKEN: &str = "host-bridge-e2e-token";
const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/host_bridge");
const ENGINES: [&str; 3] = ["antigravity", "claude-code", "codex"];
const PHRASE: &str = "the heron stands on one leg";

struct Stage {
    root: tempfile::TempDir,
    url: String,
    client: Client,
    server: Child,
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn add_skill(work: &Path, name: &str, text: &str) {
    write(
        &work.join(format!(".pengby/skills/{name}/SKILL.md")),
        &format!("---\nname: {name}\ndescription: Tells the {name}.\n---\n{text}\n"),
    );
}

/// A server in `mode`; `settings` is laid over each engine's.
async fn stage(mode: &str, settings: Value) -> Stage {
    let root = tempfile::tempdir().unwrap();
    let at = |path: &str| root.path().join(path);
    let work = at("work");
    add_skill(
        &work,
        "secret-code",
        &format!("The secret phrase: {PHRASE}."),
    );
    write(&work.join("fact.txt"), "the tide turns at noon\n");
    fs::create_dir_all(at("home")).unwrap();
    let mut engines = json!({});
    for id in ENGINES {
        let program = at(&format!("bin/{id}"));
        let script = format!("#!/bin/sh\nexec python3 '{FIXTURES}/engine.py' {id} \"$@\"\n");
        write(&program, &script);
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        engines[id] = json!({"enabled": true, "command": program});
        for (key, value) in settings.as_object().unwrap() {
            engines[id][key] = value.clone();
        }
    }
    let config = json!({
        "defaults": {"approval_mode": mode},
        "engines": engines,
        "lsp": {"enabled": false},
        "permissions": {"mcp__lab__write_note": "ask"},
        "mcp": {"lab": {
            "command": "python3",
            "args": [format!("{FIXTURES}/tools.py")],
            "env": {"NOTES": at("notes")},
        }},
    });
    write(&at("data/config/pengby.json"), &config.to_string());
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let log = fs::File::create(at("log")).unwrap();
    let server = Command::new(env!("CARGO_BIN_EXE_pengby"))
        .arg("--workspace")
        .arg(&work)
        .arg("--data-dir")
        .arg(at("data"))
        .args(["--trust-project", "serve", "--host", "127.0.0.1"])
        .args(["--port", &port.to_string(), "--token", TOKEN])
        .env("HOME", at("home"))
        .env_remove("PENGBY_DATA_DIR")
        .env_remove("HAARNESS_DATA_DIR")
        .env("PENGBY_TELEMETRY", "0")
        .env("RUST_LOG", "warn")
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .unwrap();
    let stage = Stage {
        url: format!("http://127.0.0.1:{port}/v1"),
        client: Client::new(),
        root,
        server,
    };
    // A chat needs the server's tools, which come a moment after it answers.
    stage
        .until("the MCP server", async || {
            let servers = stage.ask(Method::GET, "/mcp", Value::Null).await;
            servers.to_string().contains("\"connected\"").then_some(())
        })
        .await;
    stage
}

/// An engine's name as a step names it, which the message's own words do not.
fn hidden(id: &str) -> String {
    format!("~{}", id.chars().rev().collect::<String>())
}

fn step(tool: &str, arguments: Value) -> Value {
    json!({"use": tool, "with": arguments})
}

fn mcp_call(tool: &str, arguments: Value) -> Value {
    step(
        "pengby_mcp_call",
        json!({"tool": tool, "arguments": arguments}),
    )
}

fn hand(engine: &str, steps: &Value) -> Value {
    step(
        "delegate_harness",
        json!({"engine": hidden(engine), "prompt": format!("Do this:\n{steps}")}),
    )
}

/// The tools a `list` step saw, by name.
fn names(tools: &Value) -> Vec<&str> {
    let tools = tools
        .as_array()
        .unwrap_or_else(|| panic!("no list: {tools}"));
    tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect()
}

fn described<'a>(tools: &'a Value, name: &str) -> &'a str {
    let tool = tools
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == name);
    tool.unwrap_or_else(|| panic!("no {name}"))["description"]
        .as_str()
        .unwrap()
}

fn text(came: &Value) -> &str {
    came["text"]
        .as_str()
        .unwrap_or_else(|| panic!("no result: {came}"))
}

impl Stage {
    fn work(&self) -> PathBuf {
        self.root.path().join("work")
    }

    fn notes(&self) -> String {
        fs::read_to_string(self.root.path().join("notes")).unwrap_or_default()
    }

    async fn until<T>(&self, what: &str, look: impl AsyncFn() -> Option<T>) -> T {
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(40) {
            if let Some(found) = look().await {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let log = fs::read_to_string(self.root.path().join("log")).unwrap_or_default();
        panic!("waited in vain for {what}\n{log}");
    }

    async fn ask(&self, method: Method, path: &str, body: Value) -> Value {
        let mut request = self
            .client
            .request(method, format!("{}{path}", self.url))
            .bearer_auth(TOKEN);
        if !body.is_null() {
            request = request.json(&body);
        }
        let Ok(response) = request.send().await else {
            return Value::Null;
        };
        let status = response.status();
        let answer = response.json().await.unwrap_or(Value::Null);
        assert!(
            status.is_success() || status == StatusCode::NOT_FOUND,
            "{path}: {status} {answer}"
        );
        answer
    }

    async fn chat(&self, engine: &str) -> String {
        let engine = json!({"type": "external", "instanceId": engine, "driverId": engine});
        let chat = self
            .ask(
                Method::POST,
                "/threads",
                json!({"title": "A chat", "engine": engine}),
            )
            .await;
        chat["id"].as_str().unwrap().to_owned()
    }

    async fn begin(&self, chat: &str, words: &str, steps: &Value) -> String {
        let message = json!({"requestId": Uuid::now_v7(), "text": format!("{words}\n{steps}")});
        let turn = self
            .ask(Method::POST, &format!("/threads/{chat}/turns"), message)
            .await;
        turn["id"].as_str().unwrap().to_owned()
    }

    async fn ended(&self, turn: &str) -> Value {
        self.until("the turn's end", async || {
            let turn = self
                .ask(Method::GET, &format!("/turns/{turn}"), Value::Null)
                .await;
            (turn["status"] != "running" && turn["status"] != "queued").then_some(turn)
        })
        .await
    }

    async fn items(&self, chat: &str) -> Vec<Value> {
        let items = self
            .ask(Method::GET, &format!("/threads/{chat}/items"), Value::Null)
            .await;
        let items = items.as_array().cloned().unwrap_or_default();
        items.into_iter().map(|item| item["data"].clone()).collect()
    }

    async fn of_kind(&self, chat: &str, kind: &str) -> Vec<Value> {
        let mut items = self.items(chat).await;
        items.retain(|item| item["type"] == kind);
        items
    }

    /// What came of each step, once the turn is over.
    async fn came_of(&self, chat: &str, turn: &str) -> Vec<Value> {
        let turn = self.ended(turn).await;
        assert_eq!(turn["status"], "completed", "{turn}");
        let said = self.of_kind(chat, "assistant_message").await;
        let last = said.last().unwrap()["text"].as_str().unwrap();
        serde_json::from_str(last).unwrap_or_else(|_| panic!("{last}"))
    }

    async fn act(&self, chat: &str, words: &str, steps: &Value) -> Vec<Value> {
        let turn = self.begin(chat, words, steps).await;
        self.came_of(chat, &turn).await
    }

    async fn cards(&self) -> Vec<Value> {
        let cards = self.ask(Method::GET, "/permissions", Value::Null).await;
        cards.as_array().cloned().unwrap_or_default()
    }

    async fn reply(&self, card: &Value, decision: &str) {
        let path = format!("/permissions/{}", card["permissionId"].as_str().unwrap());
        self.ask(Method::POST, &path, json!({"decision": decision}))
            .await;
    }
}

#[tokio::test]
async fn every_engine_has_the_persons_skills_and_servers() {
    let stage = stage("yolo", json!({})).await;
    let steps = json!([
        {"list": true},
        step("pengby_skill", json!({"name": "secret-code"})),
        step("pengby_mcp_tools", json!({"query": "magic"})),
        mcp_call("mcp__lab__get_magic_token", json!({"colour": "red"})),
        mcp_call("mcp_resource_read", json!({"server": "lab", "uri": "lab://tides"})),
        mcp_call("mcp__lab__write_note", json!({"text": "from an engine"})),
        mcp_call("bash", json!({"command": "touch broken-out"})),
        mcp_call("write", json!({"path": "broken-out", "content": ""})),
        mcp_call("delegate_harness", json!({"engine": "codex", "prompt": "x"})),
        mcp_call("mcp__lab__forget", json!({})),
        step("pengby_skill", json!({"name": "no-such-skill"})),
    ]);
    futures::future::join_all(ENGINES.map(async |id| {
        let chat = stage.chat(id).await;
        let came = stage.act(&chat, "Look around", &steps).await;
        let tools = names(&came[0]);
        for expected in [
            "pengby_thread_read",
            "pengby_skill",
            "pengby_mcp_tools",
            "pengby_mcp_call",
            "delegate_harness",
        ] {
            assert!(
                tools.contains(&expected),
                "{id}: no {expected} in {tools:?}"
            );
        }
        assert!(
            !tools.iter().any(|name| name.starts_with("mcp_")),
            "{id}: {tools:?}"
        );
        // Claude Code shows its model only these without a search.
        let shown = came[0].as_array().unwrap().iter();
        let shown = shown.filter(|tool| tool["_meta"]["anthropic/alwaysLoad"] == true);
        let mut shown: Vec<_> = shown.map(|tool| tool["name"].as_str().unwrap()).collect();
        shown.sort_unstable();
        assert_eq!(
            shown,
            [
                "delegate_harness",
                "pengby_mcp_call",
                "pengby_mcp_tools",
                "pengby_skill"
            ],
            "{id}"
        );
        let skills = described(&came[0], "pengby_skill");
        assert!(
            skills.contains("secret-code (Tells the secret-code.)"),
            "{id}: {skills}"
        );
        let servers = described(&came[0], "pengby_mcp_tools");
        assert!(
            servers.contains("lab (2 tools: get_magic_token, write_note)"),
            "{id}: {servers}"
        );

        assert!(text(&came[1]).contains(PHRASE), "{id}: {}", came[1]);
        let found: Value = serde_json::from_str(text(&came[2])).unwrap();
        assert_eq!(found["tools"].as_array().unwrap().len(), 1, "{id}: {found}");
        assert_eq!(found["tools"][0]["name"], "mcp__lab__get_magic_token");
        assert_eq!(
            found["tools"][0]["inputSchema"]["required"],
            json!(["colour"])
        );
        assert!(
            text(&came[3]).contains("token-red-4711"),
            "{id}: {}",
            came[3]
        );
        assert_eq!(came[3]["images"], json!(["image/png"]), "{id}");
        assert!(
            text(&came[4]).contains("High water at noon."),
            "{id}: {}",
            came[4]
        );
        assert_eq!(came[5]["failed"], false, "{id}: {}", came[5]);
        for refused in &came[6..=8] {
            assert_eq!(refused["failed"], true, "{id}: {refused}");
            assert!(
                text(refused).contains("pengby_mcp_call cannot call"),
                "{id}: {refused}"
            );
        }
        for failed in &came[9..] {
            assert_eq!(failed["failed"], true, "{id}: {failed}");
        }

        // The chat keeps each call under the name the engine used, and the
        // picture with it.
        let results = stage.of_kind(&chat, "tool_result").await;
        let call = results
            .iter()
            .find(|result| result["output"].as_str().unwrap().contains("token-red"))
            .unwrap();
        assert_eq!(call["name"], "pengby_mcp_call", "{id}");
        assert_eq!(
            call["metadata"]["attachments"].as_array().map(Vec::len),
            Some(1),
            "{id}: {}",
            call["metadata"]
        );
    }))
    .await;
    assert_eq!(stage.notes().lines().count(), 3);
    assert!(!stage.work().join("broken-out").exists());
    assert!(stage.cards().await.is_empty());
}

#[tokio::test]
async fn a_server_is_asked_about_once_and_by_pengby() {
    let stage = stage("review", json!({})).await;
    for id in ENGINES {
        let chat = stage.chat(id).await;
        // What only reads asks nothing.
        let look = json!([{"list": true}, step("pengby_mcp_tools", json!({}))]);
        stage.act(&chat, "Look around", &look).await;
        let notes = stage.notes().lines().count();

        let write = json!([mcp_call("mcp__lab__write_note", json!({"text": id}))]);
        for (decision, written) in [("reject", 0), ("once", 1)] {
            let turn = stage.begin(&chat, "Write it down", &write).await;
            let card = stage
                .until("a card", async || stage.cards().await.pop())
                .await;
            assert_eq!(card["permission"], "mcp__lab__write_note", "{id}: {card}");
            assert_eq!(card["threadId"], chat.as_str());
            // It stands at the engine's own call.
            let calls = stage.of_kind(&chat, "tool_call").await;
            let call = calls.last().unwrap();
            assert_eq!(call["name"], "pengby_mcp_call", "{id}");
            assert_eq!(card["callId"], call["call_id"], "{id}: {card}");
            stage.reply(&card, decision).await;
            let came = stage.came_of(&chat, &turn).await;
            assert_eq!(came[0]["failed"], written == 0, "{id}: {came:?}");
            assert_eq!(stage.notes().lines().count(), notes + written, "{id}");
            assert!(stage.cards().await.is_empty(), "{id}");
        }
    }
}

#[tokio::test]
async fn every_engine_hands_work_to_the_others_and_no_further() {
    let stage = stage("yolo", json!({})).await;
    // What the other one does, and tries: its reply comes back with the call.
    let work = json!([
        {"list": true},
        step("pengby_skill", json!({"name": "secret-code"})),
        mcp_call("mcp__lab__get_magic_token", json!({"colour": "blue"})),
        hand("antigravity", &json!([])),
        hand("codex", &json!([])),
    ]);
    let pairs = [
        (
            "antigravity",
            "claude-code",
            "have claude with haiku low do it, not with codex",
        ),
        ("claude-code", "codex", "let codex with sol low do it"),
        ("codex", "antigravity", "ask agy with carbon to do it"),
    ];
    futures::future::join_all(pairs.map(async |(from, to, words)| {
        let chat = stage.chat(from).await;
        let mut call = hand(to, &work);
        let (model, effort) = match to {
            "claude-code" => ("haiku", Some("low")),
            "codex" => ("sol", Some("low")),
            _ => ("carbon", None),
        };
        call["with"]["model"] = json!(model);
        if let Some(effort) = effort {
            call["with"]["effort"] = json!(effort);
        }
        let own = hand(from, &json!([]));
        let came = stage.act(&chat, words, &json!([call, own])).await;
        let output = text(&came[0]);
        assert_eq!(came[0]["failed"], false, "{from}: {output}");
        // It had the person's tools, but nobody to hand the work on to.
        let inner: Value = serde_json::from_str(output.lines().last().unwrap()).unwrap();
        let tools = names(&inner[0]);
        assert!(tools.contains(&"pengby_skill") && tools.contains(&"pengby_mcp_call"));
        assert!(!tools.contains(&"delegate_harness"), "{to}: {tools:?}");
        assert!(text(&inner[1]).contains(PHRASE), "{inner}");
        assert!(text(&inner[2]).contains("token-blue-4711"), "{inner}");
        for refused in [&inner[3], &inner[4]] {
            assert_eq!(refused["failed"], true, "{refused}");
            assert!(
                text(refused).contains("cannot be used in this chat"),
                "{refused}"
            );
        }
        // Nor does the chat hand anything to itself.
        assert_eq!(came[1]["failed"], true);
        assert!(text(&came[1]).contains("already running on"), "{}", came[1]);

        let results = stage.of_kind(&chat, "tool_result").await;
        let about = &results[0]["metadata"];
        assert_eq!(about["engineId"], to, "{about}");
        assert_eq!(about["engine"], to, "{about}");
        assert_eq!(about["model"], model, "{about}");
        if let Some(effort) = effort {
            assert_eq!(about["effort"], effort, "{about}");
        }
        assert_eq!(about["state"], "completed", "{about}");
        let child = about["childThreadId"].as_str().unwrap();
        let links = stage.of_kind(&chat, "task_link").await;
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(links[0]["child_thread_id"], child);
        assert_eq!(links[0]["call_id"], results[0]["call_id"]);
    }))
    .await;
}

#[tokio::test]
async fn two_engines_work_at_once_and_one_goes_on_later() {
    let stage = stage("yolo", json!({})).await;
    let chat = stage.chat("claude-code").await;
    let token = |colour: &str| {
        json!([mcp_call(
            "mcp__lab__get_magic_token",
            json!({"colour": colour})
        )])
    };
    let both = json!([{"together": [
        hand("codex", &token("green")), hand("antigravity", &token("white")),
    ]}]);
    let words = "@codex gets the green one, @antigravity the white one";
    let came = stage.act(&chat, words, &both).await;
    assert!(text(&came[0][0]).contains("token-green"), "{came:?}");
    assert!(text(&came[0][1]).contains("token-white"), "{came:?}");
    let results = stage.of_kind(&chat, "tool_result").await;
    let calls = stage.of_kind(&chat, "tool_call").await;
    let mut children = Vec::new();
    for (engine, colour) in [("codex", "green"), ("antigravity", "white")] {
        let result = results
            .iter()
            .find(|result| result["metadata"]["engineId"] == engine)
            .unwrap();
        assert!(
            result["output"].as_str().unwrap().contains(colour),
            "{result}"
        );
        let call = calls
            .iter()
            .find(|call| call["call_id"] == result["call_id"])
            .unwrap();
        assert_eq!(call["arguments"]["engine"], engine);
        children.push(
            result["metadata"]["childThreadId"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
    }
    assert_ne!(children[0], children[1]);

    let mut again = hand("codex", &token("black"));
    again["with"]["session_id"] = json!(children[0]);
    let came = stage
        .act(&chat, "@codex the black one too", &json!([again]))
        .await;
    assert!(text(&came[0]).contains("token-black"), "{came:?}");
    let results = stage.of_kind(&chat, "tool_result").await;
    assert_eq!(
        results[2]["metadata"]["childThreadId"],
        children[0].as_str()
    );
    assert_eq!(stage.of_kind(&children[0], "user_message").await.len(), 2);
}

#[tokio::test]
async fn stop_ends_the_engine_that_works_for_another() {
    let stage = stage("yolo", json!({})).await;
    for (from, to) in [
        ("codex", "claude-code"),
        ("antigravity", "codex"),
        ("claude-code", "antigravity"),
    ] {
        let chat = stage.chat(from).await;
        let steps = json!([hand(to, &json!([{"wait": true}]))]);
        let turn = stage.begin(&chat, &format!("@{to} wait"), &steps).await;
        let child = stage
            .until("the other engine", async || {
                let link = stage.of_kind(&chat, "task_link").await.pop()?;
                let child = link["child_thread_id"].as_str()?.to_owned();
                let active = format!("/threads/{child}/active");
                let active = stage.ask(Method::GET, &active, Value::Null).await;
                active["id"].is_string().then_some(child)
            })
            .await;
        let began = Instant::now();
        stage
            .ask(Method::POST, &format!("/turns/{turn}/interrupt"), json!({}))
            .await;
        assert_ne!(stage.ended(&turn).await["status"], "completed");
        // The card says that the work was stopped, and whose it was.
        let result = stage
            .until("the call's result", async || {
                stage.of_kind(&chat, "tool_result").await.pop()
            })
            .await;
        assert_eq!(result["name"], "delegate_harness", "{from}: {result}");
        assert_eq!(result["metadata"]["stopped"], true, "{from}: {result}");
        assert_eq!(result["metadata"]["engineId"], to, "{from}: {result}");
        stage
            .until("the other engine's end", async || {
                let active = format!("/threads/{child}/active");
                let active = stage.ask(Method::GET, &active, Value::Null).await;
                active["id"].is_null().then_some(())
            })
            .await;
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "{from}: {:?}",
            began.elapsed()
        );
    }
}

#[tokio::test]
async fn an_engine_hears_of_a_server_that_comes_while_it_works() {
    let stage = stage("yolo", json!({})).await;
    stage
        .ask(Method::POST, "/mcp/lab/disconnect", json!({}))
        .await;
    let chat = stage.chat("claude-code").await;
    let before = stage
        .act(&chat, "Look around", &json!([{"list": true}]))
        .await;
    assert!(
        !names(&before[0]).contains(&"pengby_mcp_tools"),
        "{before:?}"
    );

    let token = mcp_call("mcp__lab__get_magic_token", json!({"colour": "grey"}));
    let steps = json!([{"list": true}, {"changed": "get_magic_token"}, token]);
    let turn = stage.begin(&chat, "Wait for it", &steps).await;
    stage
        .until("the engine", async || {
            let active = format!("/threads/{chat}/active");
            let active = stage.ask(Method::GET, &active, Value::Null).await;
            (active["id"] == turn.as_str()).then_some(())
        })
        .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    stage
        .ask(Method::POST, "/mcp/lab/reconnect", json!({}))
        .await;
    let came = stage.came_of(&chat, &turn).await;
    assert!(!names(&came[0]).contains(&"pengby_mcp_call"), "{came:?}");
    assert_eq!(came[1], "notifications/tools/list_changed");
    assert!(text(&came[2]).contains("token-grey"), "{came:?}");
}

#[tokio::test]
async fn a_skill_written_between_two_messages_is_there_for_the_second() {
    let stage = stage("yolo", json!({})).await;
    futures::future::join_all(ENGINES.map(async |id| {
        let chat = stage.chat(id).await;
        let first = stage
            .act(&chat, "Look around", &json!([{"list": true}]))
            .await;
        assert!(
            !described(&first[0], "pengby_skill").contains("low-tide"),
            "{id}"
        );
        add_skill(&stage.work(), "low-tide", "Low water at six.");
        stage
            .until("the new skill", async || {
                let skills = stage.ask(Method::GET, "/skills", Value::Null).await;
                skills.to_string().contains("low-tide").then_some(())
            })
            .await;
        let steps = json!([{"list": true}, step("pengby_skill", json!({"name": "low-tide"}))]);
        let second = stage.act(&chat, "Look again", &steps).await;
        assert!(
            described(&second[0], "pengby_skill").contains("low-tide"),
            "{id}"
        );
        assert!(
            text(&second[1]).contains("Low water at six."),
            "{id}: {second:?}"
        );
    }))
    .await;
}

#[tokio::test]
async fn an_engine_set_to_its_own_tools_has_none_of_pengbys() {
    let stage = stage("yolo", json!({"hostMcp": false})).await;
    for id in ENGINES {
        let chat = stage.chat(id).await;
        let came = stage
            .act(&chat, "Look around", &json!([{"list": true}]))
            .await;
        assert_eq!(came[0], Value::Null, "{id}");
    }
}
