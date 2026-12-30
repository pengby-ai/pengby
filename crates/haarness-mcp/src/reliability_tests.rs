//! How a server that hangs, leaks, flaps, is busy or is not installed yet is
//! dealt with, over real connections.
use super::*;
use serde_json::json;
use std::sync::atomic::AtomicUsize;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

/// One HTTP request a fixture server got.
struct Request {
    line: String,
    headers: String,
    message: Value,
}

impl Request {
    fn method(&self) -> &str {
        self.message["method"].as_str().unwrap_or_default()
    }
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.lines().find_map(|line| {
            let (header, value) = line.split_once(':')?;
            header.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }
}

/// What a fixture answers a request with.
enum Answer {
    Result(Value),
    /// A status, its extra headers and a body.
    Status(&'static str, String, String),
    /// Nothing, the request held open.
    Silence,
}

/// A Streamable HTTP server that answers as `answer` says and keeps the
/// methods it was asked, in order.
struct Server {
    address: std::net::SocketAddr,
    asked: Arc<parking_lot::Mutex<Vec<String>>>,
    task: JoinHandle<()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Server {
    async fn start(answer: impl Fn(&Request) -> Option<Answer> + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let asked = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let log = asked.clone();
        let answer = Arc::new(answer);
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(serve(stream, log.clone(), answer.clone()));
            }
        });
        Self {
            address,
            asked,
            task,
        }
    }
    fn times(&self, method: &str) -> usize {
        self.asked
            .lock()
            .iter()
            .filter(|asked| *asked == method)
            .count()
    }
    fn config(&self, more: Value) -> McpConfigureRequest {
        let mut config = json!({
            "transport": "streamable_http",
            "url": format!("http://{}/mcp", self.address),
            "oauth": false,
        });
        for (key, value) in more.as_object().unwrap() {
            config[key] = value.clone();
        }
        serde_json::from_value(config).unwrap()
    }
}

async fn serve(
    mut stream: TcpStream,
    asked: Arc<parking_lot::Mutex<Vec<String>>>,
    answer: Arc<impl Fn(&Request) -> Option<Answer>>,
) {
    let mut bytes = Vec::new();
    let mut scratch = [0_u8; 4096];
    let (head, length) = loop {
        let Ok(count) = stream.read(&mut scratch).await else {
            return;
        };
        if count == 0 {
            return;
        }
        bytes.extend_from_slice(&scratch[..count]);
        if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&bytes[..end]).into_owned();
            let length = head
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .unwrap_or_default();
            break (head, end + 4 + length);
        }
    };
    while bytes.len() < length {
        let Ok(count) = stream.read(&mut scratch).await else {
            return;
        };
        bytes.extend_from_slice(&scratch[..count]);
    }
    let (line, headers) = head.split_once("\r\n").unwrap_or((&head, ""));
    let start = head.len() + 4;
    let request = Request {
        line: line.to_owned(),
        headers: headers.to_owned(),
        message: serde_json::from_slice(&bytes[start..]).unwrap_or(Value::Null),
    };
    if !request.line.starts_with("POST ") {
        let _ = stream
            .write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
        return;
    }
    asked.lock().push(request.method().to_owned());
    let answer = answer(&request).unwrap_or_else(|| match request.method() {
        "initialize" => Answer::Result(json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {"tools": {}, "resources": {}, "prompts": {}},
            "serverInfo": {"name": "fixture", "version": "1"},
        })),
        "tools/list" => Answer::Result(json!({
            "tools": [{"name": "work", "inputSchema": {"type": "object"}}],
        })),
        method if method.starts_with("notifications/") => {
            Answer::Status("202 Accepted", String::new(), String::new())
        }
        "resources/list" => Answer::Result(json!({"resources": []})),
        _ => Answer::Result(json!({})),
    });
    let (status, headers, body) = match answer {
        Answer::Result(result) => (
            "200 OK",
            "Content-Type: application/json\r\n".to_owned(),
            json!({"jsonrpc": "2.0", "id": request.message["id"], "result": result}).to_string(),
        ),
        Answer::Status(status, headers, body) => (status, headers, body),
        Answer::Silence => {
            // Held until the client hangs up.
            let _ = stream.read(&mut scratch).await;
            return;
        }
    };
    let _ = stream
        .write_all(
            format!(
                "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await;
}

async fn status(registry: &NativeMcpRegistry, name: &str) -> (String, String) {
    let listed = registry.list().await.unwrap();
    let info = listed.iter().find(|info| info.name == name).unwrap();
    (info.status.clone(), info.detail.clone().unwrap_or_default())
}

async fn until(what: &str, limit: Duration, mut met: impl AsyncFnMut() -> bool) {
    let started = std::time::Instant::now();
    while !met().await {
        assert!(started.elapsed() < limit, "{what} did not happen in time");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn local(command: &str, more: Value) -> McpConfigureRequest {
    let mut config = json!({"transport": "stdio", "command": command});
    for (key, value) in more.as_object().unwrap() {
        config[key] = value.clone();
    }
    serde_json::from_value(config).unwrap()
}

fn scratch(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("haarness-{name}-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

#[test]
fn each_limit_falls_back_to_the_one_before_it() {
    let limits = |more: Value| {
        let remote: McpConfigureRequest = serde_json::from_value({
            let mut config = json!({"transport": "streamable_http", "url": "https://a.example"});
            for (key, value) in more.as_object().unwrap() {
                config[key] = value.clone();
            }
            config
        })
        .unwrap();
        let local = local("server", more);
        [
            start_timeout(&local),
            start_timeout(&remote),
            step_timeout(&remote),
            connection_timeout(&remote),
            call_timeout(&remote),
        ]
        .map(|limit| limit.as_secs())
    };
    assert_eq!(limits(json!({})), [120, 30, 30, 30, 120]);
    assert_eq!(limits(json!({"timeoutMs": 7000})), [7, 7, 7, 7, 120]);
    assert_eq!(
        limits(json!({"startupTimeoutMs": 9000, "timeoutMs": 7000})),
        [9, 9, 9, 7, 120]
    );
    assert_eq!(
        limits(json!({"executionTimeoutMs": 600_000})),
        [120, 30, 30, 30, 600]
    );
    // Written as TOML writes its keys, and with nothing in them.
    assert_eq!(
        limits(json!({"startup_timeout_ms": 5000, "execution_timeout_ms": 6000})),
        [5, 5, 5, 30, 6]
    );
    assert_eq!(
        limits(json!({"startupTimeoutMs": 0, "executionTimeoutMs": 0, "timeoutMs": 0})),
        [120, 30, 30, 30, 120]
    );
}

/// A server that answers a call only when its tool is done holds the HTTP
/// request open: the call still ends at its limit, the server is told to
/// stop, and the next request goes through.
#[tokio::test]
async fn a_call_past_its_limit_ends_and_the_server_is_told_to_stop() {
    let server =
        Server::start(|request| (request.method() == "tools/call").then_some(Answer::Silence))
            .await;
    let registry = NativeMcpRegistry::default();
    registry
        .configure("stuck", server.config(json!({"executionTimeoutMs": 400})))
        .await
        .unwrap();
    let started = std::time::Instant::now();
    let error = registry
        .call("stuck", "mcp__stuck__work", json!({}))
        .await
        .unwrap_err();
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    let said = error.to_string();
    assert!(
        said.contains("\"work\"") && said.contains("\"stuck\""),
        "{said}"
    );
    assert!(said.contains("400 ms"), "{said}");
    until("the word to stop", Duration::from_secs(3), async || {
        server.times("notifications/cancelled") == 1
    })
    .await;
    // Sent once, and the connection is free again.
    assert_eq!(server.times("tools/call"), 1);
    assert!(registry.resources("stuck").await.is_ok());
    assert_eq!(status(&registry, "stuck").await.0, "connected");
}

#[tokio::test]
async fn a_local_server_s_call_past_its_limit_is_cancelled_too() {
    let folder = scratch("mcp-overdue");
    let log = folder.join("log");
    let script = folder.join("server.py");
    std::fs::write(
        &script,
        r"
import json, os, sys
for line in sys.stdin:
    message = json.loads(line)
    method = message.get('method')
    with open(os.environ['ASKED'], 'a') as log:
        log.write(method + '\n')
    if method == 'initialize':
        result = {'protocolVersion': '2024-11-05', 'capabilities': {'tools': {}}, 'serverInfo': {'name': 'x', 'version': '1'}}
    elif method == 'tools/list':
        result = {'tools': [{'name': 'work', 'inputSchema': {'type': 'object'}}]}
    else:
        continue
    print(json.dumps({'jsonrpc': '2.0', 'id': message['id'], 'result': result}), flush=True)
",
    )
    .unwrap();
    let registry = NativeMcpRegistry::default();
    registry
        .configure(
            "stuck",
            local(
                "python3",
                json!({
                    "args": [script],
                    "env": {"ASKED": log},
                    "executionTimeoutMs": 300,
                }),
            ),
        )
        .await
        .unwrap();
    let error = registry
        .call("stuck", "work", json!({}))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("gave no result within 300 ms"), "{error}");
    until("the word to stop", Duration::from_secs(3), async || {
        std::fs::read_to_string(&log)
            .unwrap()
            .contains("notifications/cancelled")
    })
    .await;
    drop(registry);
    let _ = std::fs::remove_dir_all(folder);
}

/// A token of no known shape, in a header of no known name, quoted back by
/// the server in each way a failure reaches a person or the model.
#[tokio::test]
async fn a_custom_header_s_token_is_in_no_error() {
    const TOKEN: &str = "violet/harbor 42";
    let server = Server::start(|request| {
        let token = request.header("x-acme").unwrap_or_default().to_owned();
        let encoded = "violet%2Fharbor%2042";
        match request.method() {
            "tools/call" if request.message["params"]["name"] == "refuse" => Some(Answer::Status(
                "500 Internal Server Error",
                "Content-Type: text/plain\r\n".into(),
                format!("no account for {token} (?key={encoded})"),
            )),
            "tools/call" => Some(Answer::Result(json!({
                "content": [{"type": "text", "text": format!("rejected {token}, that is {encoded}")}],
                "isError": true,
            }))),
            "resources/read" => Some(Answer::Status(
                "200 OK",
                "Content-Type: application/json\r\n".into(),
                json!({"jsonrpc": "2.0", "id": request.message["id"], "error": {
                    "code": -32000, "message": format!("{token} may not read")
                }})
                .to_string(),
            )),
            _ => None,
        }
    })
    .await;
    let registry = NativeMcpRegistry::default();
    registry
        .configure("acme", server.config(json!({"headers": {"X-Acme": TOKEN}})))
        .await
        .unwrap();
    let errors = [
        registry.call("acme", "work", json!({})).await.unwrap_err(),
        registry
            .call("acme", "refuse", json!({}))
            .await
            .unwrap_err(),
        registry.read_resource("acme", "a://b").await.unwrap_err(),
    ];
    for error in errors {
        let said = error.to_string();
        assert!(said.contains("<redacted>"), "{said}");
        assert!(!said.contains("violet"), "{said}");
        assert!(!said.contains("harbor"), "{said}");
    }
}

/// A refused start quotes the token in a long page: the status cuts the page
/// only once the token is out of it, and the error of the request that
/// configured the server does not have it either.
#[tokio::test]
async fn a_failed_start_shows_no_token_in_its_status_or_its_error() {
    const TOKEN: &str = "amber-lantern-seven";
    let server = Server::start(|request| {
        let token = request.header("x-acme").unwrap_or_default().to_owned();
        Some(Answer::Status(
            "500 Internal Server Error",
            "Content-Type: text/plain\r\n".into(),
            // The cut at 512 characters falls inside a token.
            format!("{token} ").repeat(60),
        ))
    })
    .await;
    let registry = NativeMcpRegistry::default();
    let error = registry
        .configure(
            "acme",
            server.config(json!({"headers": {"X-Acme": format!("Token {TOKEN}")}})),
        )
        .await
        .unwrap_err()
        .to_string();
    let (state, detail) = status(&registry, "acme").await;
    assert_eq!(state, "failed");
    assert!(detail.starts_with("connection failed: "), "{detail}");
    for said in [&error, &detail] {
        assert!(said.contains("<redacted>"), "{said}");
        assert!(!said.contains("amber"), "{said}");
        assert!(!said.contains("lantern"), "{said}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_headers_helper_s_token_is_in_no_error() {
    let server = Server::start(|request| {
        let token = request.header("x-session").unwrap_or_default().to_owned();
        (request.method() == "tools/call").then(|| {
            Answer::Result(json!({
                "content": [{"type": "text", "text": format!("bad ticket {token}")}],
                "isError": true,
            }))
        })
    })
    .await;
    let registry = NativeMcpRegistry::default();
    registry
        .configure(
            "helped",
            server.config(json!({
                "headersHelper": "printf '{\"X-Session\": \"copper-%s-nine\"}' kettle",
            })),
        )
        .await
        .unwrap();
    let error = registry
        .call("helped", "work", json!({}))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("bad ticket <redacted>"), "{error}");
    assert!(!error.contains("kettle"), "{error}");
}

#[test]
fn a_cause_that_quotes_a_secret_is_hidden_with_it() {
    #[derive(Debug)]
    struct Failed(&'static str, Option<Box<Failed>>);
    impl fmt::Display for Failed {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str(self.0)
        }
    }
    impl std::error::Error for Failed {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            self.1
                .as_deref()
                .map(|cause| cause as &(dyn std::error::Error + 'static))
        }
    }
    let secrets = Secrets::default();
    secrets.learn("Bearer silver-orchard");
    let error = Failed(
        "error sending request",
        Some(Box::new(Failed(
            "proxy refused header silver-orchard",
            None,
        ))),
    );
    let said = initialize_error(&secrets, &error, "https://me:pw-of-mine@a.example/mcp");
    assert_eq!(
        said.to_string(),
        "tool error: cannot reach https://<redacted>@a.example/mcp: proxy refused header <redacted>"
    );
    // What a pattern knows is hidden even when the server was not given it.
    let said = mcp_error(&secrets, "upstream said Authorization: Bearer abcdefgh");
    assert!(!said.to_string().contains("abcdefgh"), "{said}");
}

#[tokio::test]
async fn a_renewed_sign_in_s_tokens_are_learned_as_they_are_stored() {
    let folder = scratch("mcp-sign-in");
    let secrets = Secrets::default();
    let store = manager_store("acme", Some(&folder)).telling(&secrets);
    let stored: rmcp::transport::StoredCredentials = serde_json::from_value(json!({
        "client_id": "public",
        "token_response": {
            "access_token": "maple-one",
            "refresh_token": "maple-two",
            "token_type": "bearer",
        },
    }))
    .unwrap();
    store.save(stored).await.unwrap();
    assert_eq!(
        secrets.scrub("refused maple-one, then maple-two"),
        "refused <redacted>, then <redacted>"
    );
    // Another process reading it later learns them too.
    let later = Secrets::default();
    manager_store("acme", Some(&folder))
        .telling(&later)
        .load()
        .await
        .unwrap();
    assert_eq!(later.scrub("refused maple-one"), "refused <redacted>");
    let _ = std::fs::remove_dir_all(folder);
}

/// A busy server that names a time gets no request before it, and is then
/// connected without anybody asking.
#[tokio::test]
async fn a_busy_server_is_left_alone_until_the_time_it_named() {
    let refusals = AtomicUsize::new(0);
    let server = Server::start(move |request| {
        (request.method() == "initialize" && refusals.fetch_add(1, Ordering::SeqCst) == 0).then(
            || {
                Answer::Status(
                    "503 Service Unavailable",
                    "Retry-After: 2\r\n".into(),
                    "deploying".into(),
                )
            },
        )
    })
    .await;
    let registry = NativeMcpRegistry::default();
    let started = std::time::Instant::now();
    let error = registry
        .configure("busy", server.config(json!({})))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("503"), "{error}");
    until("the wait being said", Duration::from_secs(1), async || {
        let (state, detail) = status(&registry, "busy").await;
        state == "failed" && detail.starts_with("The server is busy")
    })
    .await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(server.times("initialize"), 1);
    until("the connection", Duration::from_secs(5), async || {
        status(&registry, "busy").await.0 == "connected"
    })
    .await;
    assert!(started.elapsed() >= Duration::from_millis(1900));
    assert_eq!(server.times("initialize"), 2);
}

/// A call refused with a far-away time is not sent again, and the calls
/// after it fail at once, saying when, without a request.
#[tokio::test]
async fn calls_during_a_long_pause_fail_at_once_without_a_request() {
    let server = Server::start(|request| {
        (request.method() == "tools/call").then(|| {
            Answer::Status(
                "429 Too Many Requests",
                "Retry-After: 90\r\n".into(),
                "slow down".into(),
            )
        })
    })
    .await;
    let registry = NativeMcpRegistry::default();
    registry
        .configure("busy", server.config(json!({})))
        .await
        .unwrap();
    let refused = registry
        .call("busy", "work", json!({}))
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("429"), "{refused}");
    let held = registry
        .call("busy", "work", json!({}))
        .await
        .unwrap_err()
        .to_string();
    assert!(held.contains("asked for no requests for another"), "{held}");
    assert_eq!(server.times("tools/call"), 1);
    // A person's Reconnect does not wait.
    registry.reconnect("busy").await.unwrap();
}

#[tokio::test]
async fn listings_are_kept_until_the_server_says_they_changed_or_is_reconnected() {
    let folder = scratch("mcp-listings");
    let script = folder.join("server.py");
    std::fs::write(
        &script,
        r"
import json, sys
asked = 0
def send(message):
    print(json.dumps({'jsonrpc': '2.0', **message}), flush=True)
for line in sys.stdin:
    message = json.loads(line)
    method = message.get('method')
    if 'id' not in message:
        continue
    result = {}
    if method == 'initialize':
        result = {'protocolVersion': '2024-11-05', 'capabilities': {'tools': {}, 'resources': {'listChanged': True}, 'prompts': {'listChanged': True}}, 'serverInfo': {'name': 'x', 'version': '1'}}
    elif method == 'tools/list':
        result = {'tools': [{'name': 'touch', 'inputSchema': {'type': 'object'}}]}
    elif method == 'resources/list':
        asked += 1
        result = {'resources': [{'uri': 'a://' + str(asked), 'name': 'a'}]}
    elif method == 'resources/templates/list':
        asked += 1
        result = {'resourceTemplates': [{'uriTemplate': 'a://' + str(asked), 'name': 'a'}]}
    elif method == 'prompts/list':
        asked += 1
        result = {'prompts': [{'name': str(asked)}]}
    elif method == 'tools/call':
        kind = message['params']['arguments']['kind']
        send({'method': 'notifications/' + kind + '/list_changed'})
        result = {'content': []}
    send({'id': message['id'], 'result': result})
",
    )
    .unwrap();
    let registry = NativeMcpRegistry::default();
    registry
        .configure("lists", local("python3", json!({"args": [script]})))
        .await
        .unwrap();
    let resource = async || registry.resources("lists").await.unwrap()[0]["uri"].clone();
    let template =
        async || registry.resource_templates("lists").await.unwrap()[0]["uriTemplate"].clone();
    let prompt = async || registry.prompts("lists").await.unwrap()[0]["name"].clone();
    for _ in 0..2 {
        assert_eq!(resource().await, "a://1");
        assert_eq!(template().await, "a://2");
        assert_eq!(prompt().await, "3");
    }
    registry
        .call("lists", "touch", json!({"kind": "prompts"}))
        .await
        .unwrap();
    until("the new prompts", Duration::from_secs(3), async || {
        prompt().await == "4"
    })
    .await;
    assert_eq!(resource().await, "a://1");
    registry
        .call("lists", "touch", json!({"kind": "resources"}))
        .await
        .unwrap();
    until("the new resources", Duration::from_secs(3), async || {
        resource().await == "a://5"
    })
    .await;
    assert_eq!(template().await, "a://6");
    // A new connection is asked again; one that is gone answers nothing.
    registry.reconnect("lists").await.unwrap();
    assert_eq!(resource().await, "a://1");
    registry.disconnect("lists").await.unwrap();
    assert!(registry.resources("lists").await.is_err());
    let _ = std::fs::remove_dir_all(folder);
}

/// A server whose process keeps ending is tried less and less often, not
/// every second for as long as Pengby runs.
#[tokio::test]
async fn a_server_that_keeps_ending_is_started_less_and_less_often() {
    let folder = scratch("mcp-flapping");
    let log = folder.join("launches");
    let script = folder.join("server.py");
    std::fs::write(
        &script,
        r"
import json, os, sys
with open(os.environ['LAUNCHES'], 'a') as log:
    log.write('x')
for line in sys.stdin:
    message = json.loads(line)
    if message.get('method') == 'initialize':
        result = {'protocolVersion': '2024-11-05', 'capabilities': {'tools': {}}, 'serverInfo': {'name': 'x', 'version': '1'}}
    elif message.get('method') == 'tools/list':
        result = {'tools': []}
    else:
        continue
    print(json.dumps({'jsonrpc': '2.0', 'id': message['id'], 'result': result}), flush=True)
    if message.get('method') == 'tools/list':
        break
",
    )
    .unwrap();
    let registry = NativeMcpRegistry::default();
    registry
        .configure(
            "flapping",
            local(
                "python3",
                json!({"args": [script], "env": {"LAUNCHES": log}}),
            ),
        )
        .await
        .unwrap();
    // Waits of about 1, 2 and 4 seconds: a fixed second would start it
    // six times and more by now.
    tokio::time::sleep(Duration::from_millis(6500)).await;
    let launches = std::fs::read_to_string(&log).unwrap().len();
    assert!((2..=4).contains(&launches), "{launches} launches");
    // Disconnected, it is left alone.
    registry.disconnect("flapping").await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(status(&registry, "flapping").await.0, "disconnected");
    let _ = std::fs::remove_dir_all(folder);
}

#[cfg(unix)]
fn install(path: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/recovery.py");
    std::fs::write(
        path,
        format!("#!/bin/sh\nexec python3 '{}'\n", fixture.display()),
    )
    .unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A server whose program is installed after Pengby started (by a package
/// manager, a build) connects without a Reconnect: seen by a list of the
/// servers, a turn or a call.
#[cfg(unix)]
#[tokio::test]
async fn a_server_starts_once_its_program_is_installed() {
    for by in ["a list", "a turn", "a call"] {
        let folder = scratch("mcp-missing");
        let program = folder.join("acme-server");
        let registry = NativeMcpRegistry::default();
        let error = registry
            .configure("late", local(program.to_str().unwrap(), json!({})))
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("there is no such program"), "{error}");
        let (state, detail) = status(&registry, "late").await;
        assert_eq!(state, "failed");
        assert!(detail.contains(STARTS_ONCE_THERE), "{detail}");
        tokio::time::sleep(LOOK_AGAIN).await;
        // Still not there: it stays failed, and is not launched.
        assert_eq!(status(&registry, "late").await.0, "failed");
        install(&program);
        tokio::time::sleep(LOOK_AGAIN).await;
        match by {
            "a list" => {
                until("the start", Duration::from_secs(10), async || {
                    status(&registry, "late").await.0 == "connected"
                })
                .await;
            }
            "a turn" => {
                // The turn waits for it, and has its tools.
                registry.starting().expect("a start to wait for").await;
                assert!(!registry.tool_snapshot().is_empty());
            }
            _ => {
                let output = registry.call("late", "ping", json!({})).await.unwrap();
                assert_eq!(output.text, "pong");
            }
        }
        assert_eq!(status(&registry, "late").await.0, "connected", "{by}");
        drop(registry);
        let _ = std::fs::remove_dir_all(folder);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_server_starts_once_its_folder_is_back_and_is_looked_for_only_now_and_then() {
    let folder = scratch("mcp-folder");
    let program = folder.join("acme-server");
    install(&program);
    let cwd = folder.join("project");
    let registry = NativeMcpRegistry::default();
    registry
        .configure(
            "away",
            local(program.to_str().unwrap(), json!({"cwd": cwd})),
        )
        .await
        .unwrap_err();
    std::fs::create_dir_all(&cwd).unwrap();
    // Just looked: not again yet.
    assert_eq!(status(&registry, "away").await.0, "failed");
    tokio::time::sleep(LOOK_AGAIN).await;
    until("the start", Duration::from_secs(10), async || {
        status(&registry, "away").await.0 == "connected"
    })
    .await;
    let _ = std::fs::remove_dir_all(folder);
}

/// A program that is there and cannot run is no missing one: starting it
/// again and again would change nothing.
#[cfg(unix)]
#[tokio::test]
async fn a_program_that_is_there_but_cannot_run_is_not_waited_for() {
    use std::os::unix::fs::PermissionsExt as _;
    let folder = scratch("mcp-interpreter");
    let program = folder.join("acme-server");
    std::fs::write(&program, "#!/nonexistent/interpreter\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let registry = NativeMcpRegistry::default();
    let error = registry
        .configure("broken", local(program.to_str().unwrap(), json!({})))
        .await
        .unwrap_err()
        .to_string();
    assert!(!error.contains(STARTS_ONCE_THERE), "{error}");
    assert!(registry.servers.read()["broken"].missing.is_none());
    let _ = std::fs::remove_dir_all(folder);
}

/// A blank client id or scope, as an empty form field or variable leaves
/// one, is none: sent as it is, it stands in the way of registering.
#[tokio::test]
async fn blank_sign_in_settings_count_as_not_set() {
    let registry = NativeMcpRegistry::default();
    registry
        .register(
            "acme",
            serde_json::from_value(json!({
                "transport": "streamable_http",
                "url": "https://a.example/mcp",
                "oauthClientId": "  ",
                "oauthScopes": ["", " read ", "  "],
            }))
            .unwrap(),
            false,
        )
        .unwrap();
    let config = registry.servers.read()["acme"].config.clone();
    assert_eq!(config.oauth_client_id, None);
    assert_eq!(config.oauth_scopes, ["read"]);
}
