//! Pengby's own tools for the engine that runs a chat, over MCP at
//! `POST /v1/threads/{id}/mcp`, with a stream at `GET` that tells when they
//! change.
//!
//! Each session of an engine gets a token of its own ([`HostMcpSessionLease`]).
//! It opens this one route for this one chat, and it is dead the moment the
//! session closes: an engine may write it to disk, and its commands may read
//! it. The server's own token never reaches an engine.
//!
//! A call runs as one of Pengby's own agent would in that chat, under the
//! chat's rules and with Pengby's own approval cards, and only while a turn
//! runs there.

mod connected;

use std::{
    collections::HashMap,
    convert::Infallible,
    fmt::Write as _,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Weak},
    time::Duration,
};

use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::get,
};
use connected::{MCP_CALL, MCP_TOOLS};
use haarness_core::{
    CoreError, CoreResult, DELEGATE_TOOL, ExternalTurnHost, HostCall, SKILL_TOOL_NAME,
    ThreadRepository, ToolDefinition, ToolOutput,
};
use haarness_harnesses::{HostMcp, normalize::HOST_MCP_NAME};
use haarness_protocol::{Item, ItemData, Thread, ThreadId};
use parking_lot::{Mutex, RwLock};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio_util::sync::CancellationToken;

use crate::api::ServerState;

/// The MCP versions this speaks, newest first. What it uses of them is the
/// same in all three.
const VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];

/// What a proxy on this computer adds to a request from somewhere else.
const PROXY_HEADERS: [&str; 5] = [
    "forwarded",
    "via",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-real-ip",
];

/// How often an open stream looks whether the chat's tools have changed: a
/// server connected, a skill written, an engine turned off.
const CHANGE_WATCH: Duration = Duration::from_secs(3);
/// How often a call under way says that it is. Some engines give up on one
/// they hear nothing of for some minutes, and a call may wait for a person or
/// for another engine's work much longer.
const PROGRESS_EVERY: Duration = Duration::from_secs(15);

/// The most characters one read of the chat returns.
const PAGE_CHARS: usize = 24_000;
/// The most characters of one entry in a page of several.
const ENTRY_CHARS: usize = 2_000;

/// The turn an engine's session works on now, as Pengby's tools reach it.
#[derive(Default)]
pub struct TurnSeat(Mutex<Option<Seated>>);

#[derive(Clone)]
struct Seated {
    host: Arc<dyn ExternalTurnHost>,
    /// Ends the calls still running when the turn is over.
    over: CancellationToken,
}

impl TurnSeat {
    /// The session works for `host` from now on.
    pub fn seat(&self, host: Arc<dyn ExternalTurnHost>) {
        let seated = Seated {
            host,
            over: CancellationToken::new(),
        };
        if let Some(before) = self.0.lock().replace(seated) {
            before.over.cancel();
        }
    }

    /// The turn is over; nothing more is done for it.
    pub fn clear(&self) {
        if let Some(before) = self.0.lock().take() {
            before.over.cancel();
        }
    }

    pub fn host(&self) -> Option<Arc<dyn ExternalTurnHost>> {
        self.0.lock().as_ref().map(|seated| seated.host.clone())
    }
}

/// What one token opens.
struct Lease {
    thread: ThreadId,
    seat: Weak<TurnSeat>,
    /// The tools the engine was last told of.
    told: Mutex<Option<Vec<ToolDefinition>>>,
    /// Calls under way, by the engine's id for each.
    calls: Mutex<HashMap<String, CancellationToken>>,
    /// The session is closed.
    over: CancellationToken,
}

impl Lease {
    fn host(&self) -> Option<Arc<dyn ExternalTurnHost>> {
        self.seat.upgrade()?.host()
    }

    /// The chat's tools as they are now, when the engine knows others.
    fn news(&self) -> Option<Vec<ToolDefinition>> {
        let host = self.host()?;
        // Not asked for while the engine has none: what it is told then is
        // what there is.
        self.told.lock().as_ref()?;
        let now = offered(host.as_ref());
        (self.told.lock().as_ref() != Some(&now)).then_some(now)
    }
}

/// Pengby's MCP server for engines.
pub struct HostBridge {
    repository: Arc<dyn ThreadRepository>,
    /// Where engines on this computer reach the server.
    base: RwLock<Option<String>>,
    /// By the token's digest: what is not kept cannot leak.
    leases: Mutex<HashMap<[u8; 32], Arc<Lease>>>,
}

/// A session's own way to Pengby's tools. Dropping it ends it.
pub struct HostMcpSessionLease {
    bridge: Weak<HostBridge>,
    key: [u8; 32],
    lease: Arc<Lease>,
    mcp: HostMcp,
}

impl HostMcpSessionLease {
    /// The address and token to give the engine.
    pub fn mcp(&self) -> &HostMcp {
        &self.mcp
    }

    /// Whether the engine was told of other tools than `host` has now. One
    /// that never asked is told when it does.
    pub fn is_outdated(&self, host: &dyn ExternalTurnHost) -> bool {
        self.lease
            .told
            .lock()
            .as_ref()
            .is_some_and(|told| *told != offered(host))
    }
}

impl Drop for HostMcpSessionLease {
    fn drop(&mut self) {
        if let Some(bridge) = self.bridge.upgrade() {
            bridge.leases.lock().remove(&self.key);
        }
        self.lease.over.cancel();
        for (_, call) in self.lease.calls.lock().drain() {
            call.cancel();
        }
    }
}

fn digest(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

impl HostBridge {
    pub fn new(repository: Arc<dyn ThreadRepository>) -> Arc<Self> {
        Arc::new(Self {
            repository,
            base: RwLock::default(),
            leases: Mutex::default(),
        })
    }

    /// The server answers at `address`. Engines are given a loopback address
    /// only; a server that has none offers them no tools.
    pub fn listening_on(&self, address: SocketAddr) {
        let ip = match address.ip() {
            ip if ip.is_loopback() => Some(ip),
            IpAddr::V4(ip) if ip.is_unspecified() => Some(IpAddr::from([127, 0, 0, 1])),
            IpAddr::V6(ip) if ip.is_unspecified() => Some(IpAddr::from([0, 0, 0, 0, 0, 0, 0, 1])),
            _ => None,
        };
        *self.base.write() = ip.map(|ip| format!("http://{}", SocketAddr::new(ip, address.port())));
    }

    /// A new way in for a session that works in `thread`; none when no
    /// engine can reach the server.
    pub fn lease(
        self: &Arc<Self>,
        thread: ThreadId,
        seat: &Arc<TurnSeat>,
    ) -> Option<HostMcpSessionLease> {
        use rand::RngCore as _;
        let base = self.base.read().clone()?;
        let mut secret = [0_u8; 32];
        rand::rng().fill_bytes(&mut secret);
        let token = hex::encode(secret);
        let key = digest(&token);
        let lease = Arc::new(Lease {
            thread,
            seat: Arc::downgrade(seat),
            told: Mutex::default(),
            calls: Mutex::default(),
            over: CancellationToken::new(),
        });
        self.leases.lock().insert(key, Arc::clone(&lease));
        Some(HostMcpSessionLease {
            bridge: Arc::downgrade(self),
            key,
            lease,
            mcp: HostMcp {
                url: format!("{base}/v1/threads/{thread}/mcp"),
                token,
            },
        })
    }

    /// What the bearer token in `headers` opens, when that is `thread`.
    fn admitted(&self, thread: ThreadId, headers: &HeaderMap) -> Option<Arc<Lease>> {
        let token = headers
            .get(header::AUTHORIZATION)?
            .to_str()
            .ok()?
            .strip_prefix("Bearer ")?;
        self.leases
            .lock()
            .get(&digest(token.trim()))
            .filter(|lease| lease.thread == thread)
            .cloned()
    }
}

/// The route, for the server to put outside its own sign-in: a lease is the
/// only key it takes.
pub(crate) fn routes() -> Router<ServerState> {
    Router::new().route(
        "/threads/{id}/mcp",
        get(listen)
            .post(receive)
            .layer(DefaultBodyLimit::max(8 * 1024 * 1024)),
    )
}

/// The lease a request comes with, or why it is turned away.
fn admit(
    state: &ServerState,
    thread: ThreadId,
    connection: crate::request_origin::Connection,
    headers: &HeaderMap,
) -> Result<(Arc<HostBridge>, Arc<Lease>), Box<Response>> {
    let refused = |status: StatusCode, why: &str| {
        Err(Box::new(
            (status, axum::Json(json!({"error": why}))).into_response(),
        ))
    };
    // From a program on this computer, straight to this server: nothing
    // forwarded, and no web page.
    let elsewhere = connection
        .is_some_and(|axum::Extension(client)| !client.0.address.ip().to_canonical().is_loopback());
    let forwarded = crate::request_origin::SENDER_HEADERS
        .iter()
        .chain(&crate::request_origin::FORWARDER_HEADERS)
        .chain(&PROXY_HEADERS)
        .any(|name| headers.contains_key(*name));
    if elsewhere || forwarded || crate::auth::refuse_browser_request(headers, true).is_some() {
        return refused(
            StatusCode::FORBIDDEN,
            "Only an engine on this computer can use this address.",
        );
    }
    let Some(bridge) = state.engines.as_ref().map(|engines| engines.bridge()) else {
        return refused(StatusCode::NOT_FOUND, "This server runs no other engines.");
    };
    let Some(lease) = bridge.admitted(thread, headers) else {
        return refused(
            StatusCode::UNAUTHORIZED,
            "This token does not open the chat's tools, or its session is over.",
        );
    };
    Ok((bridge, lease))
}

/// Tells an engine that listens when the chat's tools change while it works.
/// Between turns nothing is told: the next one starts with what there is.
async fn listen(
    State(state): State<ServerState>,
    Path(thread): Path<ThreadId>,
    connection: crate::request_origin::Connection,
    headers: HeaderMap,
) -> Response {
    let lease = match admit(&state, thread, connection, &headers) {
        Ok((_, lease)) => lease,
        Err(refusal) => return *refusal,
    };
    let changes = futures::stream::unfold((lease, None), |(lease, mut said)| async move {
        loop {
            tokio::select! {
                biased;
                () = lease.over.cancelled() => return None,
                () = tokio::time::sleep(CHANGE_WATCH) => {}
            }
            let news = lease.news();
            // Once for each change, whether the engine asks again or not.
            if news.is_some() && news != said {
                said = news;
                let change = json!({
                    "jsonrpc": "2.0",
                    "method": "notifications/tools/list_changed",
                });
                return Some((Ok::<_, Infallible>(message(&change)), (lease, said)));
            }
        }
    });
    Sse::new(changes).keep_alive(awake()).into_response()
}

async fn receive(
    State(state): State<ServerState>,
    Path(thread): Path<ThreadId>,
    connection: crate::request_origin::Connection,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (bridge, lease) = match admit(&state, thread, connection, &headers) {
        Ok(admitted) => admitted,
        Err(refusal) => return *refusal,
    };
    let Ok(request) = serde_json::from_slice::<Value>(&body) else {
        return answer(&failure(&Value::Null, -32700, "This is not JSON."));
    };
    let Some(method) = request["method"].as_str() else {
        // The client answers something Pengby never asked: it asks nothing here.
        return if request.is_object() {
            StatusCode::ACCEPTED.into_response()
        } else {
            answer(&failure(
                &Value::Null,
                -32600,
                "Send one message at a time.",
            ))
        };
    };
    let params = &request["params"];
    let Some(id) = request.get("id").filter(|id| !id.is_null()).cloned() else {
        if method == "notifications/cancelled"
            && let Some(call) = lease.calls.lock().remove(&params["requestId"].to_string())
        {
            call.cancel();
        }
        return StatusCode::ACCEPTED.into_response();
    };
    match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or_default();
            let version = VERSIONS
                .into_iter()
                .find(|version| *version == asked)
                .unwrap_or(VERSIONS[0]);
            answer(&success(
                &id,
                &json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": true}},
                    "serverInfo": {
                        "name": HOST_MCP_NAME,
                        "title": "Pengby",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                    "instructions": INSTRUCTIONS,
                }),
            ))
        }
        "ping" => answer(&success(&id, &json!({}))),
        "tools/list" => {
            let tools = match lease.host() {
                Some(host) => {
                    let tools = offered(host.as_ref());
                    *lease.told.lock() = Some(tools.clone());
                    tools
                }
                // Between turns an engine goes on with what it knows.
                None => lease.told.lock().clone().unwrap_or_else(own_tools),
            };
            let tools: Vec<Value> = tools.into_iter().map(listed).collect();
            answer(&success(&id, &json!({"tools": tools})))
        }
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default().to_owned();
            let arguments = match &params["arguments"] {
                Value::Null => json!({}),
                arguments => arguments.clone(),
            };
            let streams = headers
                .get_all(header::ACCEPT)
                .iter()
                .filter_map(|accept| accept.to_str().ok())
                .any(|accept| accept.contains("text/event-stream"));
            let heard = params["_meta"]["progressToken"].clone();
            let work = respond(bridge, lease, id, name, arguments);
            if !streams {
                return answer(&work.await);
            }
            // The answer may wait for a person, longer than an HTTP client
            // waits for one: the stream opens now and stays awake.
            Sse::new(answering(work, heard))
                .keep_alive(awake())
                .into_response()
        }
        _ => answer(&failure(&id, -32601, "Pengby has no such method.")),
    }
}

/// The answer `work` comes to, after a sign of life now and then for an engine
/// that gave a token to `heard` them by.
fn answering(
    work: impl Future<Output = Value> + Send + 'static,
    heard: Value,
) -> impl futures::Stream<Item = Result<Event, Infallible>> + Send {
    let state = Some((Box::pin(work), 0_u64));
    futures::stream::unfold(state, move |state| {
        let heard = heard.clone();
        async move {
            let (mut work, signs) = state?;
            let next = async {
                if heard.is_null() {
                    std::future::pending::<()>().await;
                }
                tokio::time::sleep(PROGRESS_EVERY).await;
            };
            tokio::select! {
                biased;
                result = &mut work => Some((Ok(message(&result)), None)),
                () = next => {
                    let signs = signs + 1;
                    let progress = json!({
                        "jsonrpc": "2.0",
                        "method": "notifications/progress",
                        "params": {"progressToken": heard, "progress": signs},
                    });
                    Some((Ok(message(&progress)), Some((work, signs))))
                }
            }
        }
    })
}

fn message(message: &Value) -> Event {
    Event::default().event("message").data(message.to_string())
}

fn awake() -> KeepAlive {
    KeepAlive::new().interval(Duration::from_secs(15))
}

const INSTRUCTIONS: &str = "Tools of Pengby, the app this chat runs in. As far as the chat has \
    them: its browser, the person's Mac and phones, previews, their skills, their MCP servers and \
    extensions, project memory, this chat's history, and other coding agents to hand work to when \
    the person asks for one. A skill or an MCP server you do not find among your own may be one of \
    these: `pengby_skill` and `pengby_mcp_tools` say which there are. Pengby asks the person \
    itself where a call needs their approval.";

/// A tool as `tools/list` gives it. Claude Code keeps an MCP server's tools
/// out of its model's sight until a search finds them, and a skill nobody
/// sees is never looked for. So the few that stand for what the person set
/// up ask to be shown from the start; the many that drive a browser or a
/// phone stay where a search finds them.
fn listed(tool: ToolDefinition) -> Value {
    let mut told = json!({
        "name": tool.name,
        "description": tool.description,
        "inputSchema": tool.input_schema,
    });
    if [SKILL, MCP_TOOLS, MCP_CALL, DELEGATE_TOOL].contains(&tool.name.as_str()) {
        told["_meta"] = json!({"anthropic/alwaysLoad": true});
    }
    told
}

fn answer(message: &Value) -> Response {
    axum::Json(message).into_response()
}

fn success(id: &Value, result: &Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn failure(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// Forgets a call once it is over or its client has gone.
struct Underway {
    lease: Arc<Lease>,
    id: String,
}

impl Drop for Underway {
    fn drop(&mut self) {
        self.lease.calls.lock().remove(&self.id);
    }
}

/// Runs one call and words its result as MCP has it.
async fn respond(
    bridge: Arc<HostBridge>,
    lease: Arc<Lease>,
    id: Value,
    name: String,
    arguments: Value,
) -> Value {
    let withdrawn = CancellationToken::new();
    let underway = Underway {
        lease: Arc::clone(&lease),
        id: id.to_string(),
    };
    lease
        .calls
        .lock()
        .insert(underway.id.clone(), withdrawn.clone());
    let ended = tokio::select! {
        biased;
        () = withdrawn.cancelled() => Err(CoreError::Cancelled),
        ended = call(&bridge, &lease, &name, arguments) => ended,
    };
    let (content, is_error) = match ended {
        Ok(output) => (content_of(output).await, false),
        Err(error) => {
            let words = match error {
                CoreError::Tool(words)
                | CoreError::Invalid(words)
                | CoreError::Conflict(words)
                | CoreError::PermissionDenied(words) => words,
                CoreError::Cancelled => "The call was stopped.".into(),
                other => other.to_string(),
            };
            (vec![json!({"type": "text", "text": words})], true)
        }
    };
    success(&id, &json!({"content": content, "isError": is_error}))
}

/// The text and the images of a result.
async fn content_of(output: ToolOutput) -> Vec<Value> {
    let mut content = vec![json!({"type": "text", "text": output.text})];
    let attached: Vec<String> = output.metadata["attachments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|source| source.as_str().map(str::to_owned))
        .collect();
    if attached.is_empty() {
        return content;
    }
    let images = tokio::task::spawn_blocking(move || {
        attached
            .iter()
            .filter_map(|source| haarness_core::attachments::inline_image(source))
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    content.extend(
        images.into_iter().map(
            |image| json!({"type": "image", "data": image.data, "mimeType": image.media_type}),
        ),
    );
    content
}

async fn call(
    bridge: &HostBridge,
    lease: &Lease,
    name: &str,
    arguments: Value,
) -> CoreResult<ToolOutput> {
    if name == THREAD_READ {
        return read_thread(bridge.repository.as_ref(), lease.thread, &arguments).await;
    }
    let seated = lease
        .seat
        .upgrade()
        .and_then(|seat| seat.0.lock().clone())
        .ok_or_else(|| {
            CoreError::Conflict("Pengby's tools work only while a turn runs in the chat.".into())
        })?;
    if name == MCP_TOOLS {
        return connected::look(seated.host.as_ref(), &arguments);
    }
    let made = HostCall {
        tool: name.to_owned(),
        arguments: arguments.clone(),
    };
    let (tool, arguments) = behind(name, arguments)?;
    if !seated.host.tools().iter().any(|known| known.name == tool) {
        return Err(CoreError::Invalid(if name == MCP_CALL {
            format!("Pengby has no tool {tool} now. {MCP_TOOLS} lists those it has.")
        } else {
            format!("{name} cannot be used in this chat now.")
        }));
    }
    tokio::select! {
        biased;
        () = seated.over.cancelled() => Err(CoreError::Cancelled),
        output = seated.host.call_tool(&made, &tool, arguments) => output,
    }
}

const MEMORY_READ: &str = "pengby_memory_read";
const MEMORY_WRITE: &str = "pengby_memory_write";
const THREAD_READ: &str = "pengby_thread_read";
const SKILL: &str = "pengby_skill";

/// Whether an engine gets Pengby's tool `name` under its own name.
fn bridged(name: &str) -> bool {
    name.starts_with("browser_")
        || name.starts_with("mac_")
        || name.starts_with("mobile_")
        || name == "preview"
        || name.starts_with("preview_")
        // Left out of the chat's tools where it may not be used.
        || name == DELEGATE_TOOL
        // How a team member on another engine reports, and takes its tasks.
        || matches!(
            name,
            haarness_core::TEAM_POST_TOOL
                | haarness_core::TEAM_TASK_TOOL
                | haarness_core::TEAM_STATUS_TOOL
        )
}

/// Whether an engine can be offered a tool of this name here.
pub(crate) fn is_ours(name: &str) -> bool {
    matches!(
        name,
        MEMORY_READ | MEMORY_WRITE | THREAD_READ | SKILL | MCP_TOOLS | MCP_CALL
    ) || bridged(name)
}

/// The tool of Pengby's a call by an engine runs, with its arguments.
fn behind(name: &str, arguments: Value) -> CoreResult<(String, Value)> {
    let given = |key: &str| {
        arguments[key]
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    let (tool, arguments) = match name {
        MEMORY_READ => match (given("name"), given("query")) {
            (Some(entry), _) => ("memory_read", json!({"name": entry})),
            (None, Some(query)) => ("memory_search", json!({"query": query})),
            (None, None) => ("memory_list", json!({})),
        },
        MEMORY_WRITE => ("memory_save", arguments),
        SKILL => (SKILL_TOOL_NAME, arguments),
        MCP_CALL => return connected::meant(&arguments),
        name if bridged(name) => (name, arguments),
        _ => {
            return Err(CoreError::Invalid(format!(
                "Pengby offers no tool called {name}."
            )));
        }
    };
    Ok((tool.to_owned(), arguments))
}

/// The tools an engine is offered while `host`'s turn runs.
fn offered(host: &dyn ExternalTurnHost) -> Vec<ToolDefinition> {
    let all = host.tools();
    let has = |name: &str| all.iter().any(|tool| tool.name == name);
    let mut tools = own_tools();
    if has("memory_read") && has("memory_list") {
        tools.push(ToolDefinition {
            name: MEMORY_READ.into(),
            description: "Look into what Pengby remembers about this project from earlier chats. \
                With neither field it names every note; `query` searches them; `name` opens one."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string", "description": "The note to open."},
                    "query": {"type": "string", "description": "Words to look for in the notes."},
                },
                "additionalProperties": false,
            }),
        });
    }
    if let Some(save) = all.iter().find(|tool| tool.name == "memory_save") {
        tools.push(ToolDefinition {
            name: MEMORY_WRITE.into(),
            description: "Keep a note about this project for later chats, when the person asks \
                to have something remembered. A note of the same name is replaced. Passwords and \
                keys do not belong here."
                .into(),
            input_schema: save.input_schema.clone(),
        });
    }
    if let Some((skill, list)) = all
        .iter()
        .find_map(|tool| Some((tool, haarness_core::listed_skills(tool)?)))
    {
        tools.push(ToolDefinition {
            name: SKILL.into(),
            description: format!(
                "Load one of the skills the person keeps in Pengby and get its full instructions. \
                 Load one by its name when the task is what it is for, or when the person asks for \
                 it, and follow it from there.{list}"
            ),
            input_schema: skill.input_schema.clone(),
        });
    }
    tools.extend(connected::definitions(host, &all).into_iter().flatten());
    let mut more: Vec<ToolDefinition> =
        all.into_iter().filter(|tool| bridged(&tool.name)).collect();
    more.sort_by(|left, right| left.name.cmp(&right.name));
    tools.extend(more);
    tools
}

/// What is offered in every chat.
fn own_tools() -> Vec<ToolDefinition> {
    vec![ToolDefinition {
        name: THREAD_READ.into(),
        description: "Read this chat as Pengby keeps it, including what other agents did in it \
            before you. Without arguments it shows the latest entries, long ones cut short. Each \
            entry has a number: `before` goes further back from one, `after` goes on from one, \
            and `entry` shows one in full, from character `offset`."
            .into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "before": {"type": "integer", "minimum": 1, "description": "Show the entries that come before this one."},
                "after": {"type": "integer", "minimum": 0, "description": "Show the entries that come after this one."},
                "entry": {"type": "integer", "minimum": 1, "description": "Show only this entry, uncut."},
                "offset": {"type": "integer", "minimum": 0, "description": "With `entry`: the character to start at."},
            },
            "additionalProperties": false,
        }),
    }]
}

/// One entry of a chat to read: its number, who it is from, what it says.
struct Entry {
    number: u64,
    from: String,
    text: String,
}

fn entry(item: &Item) -> Option<Entry> {
    let (from, text) = match &item.data {
        ItemData::UserMessage {
            text,
            attachments,
            synthetic,
            command_line,
            ..
        } => {
            let mut text = text.clone();
            for attachment in attachments {
                let _ = write!(
                    text,
                    "\n[attached: {}]",
                    haarness_core::attachments::display_name(attachment)
                );
            }
            let from = match (synthetic, command_line) {
                (true, _) => "Pengby".to_owned(),
                (false, Some(line)) => format!("person (ran {line})"),
                (false, None) => "person".to_owned(),
            };
            (from, text)
        }
        ItemData::AssistantMessage { text, .. } => ("agent".to_owned(), text.clone()),
        ItemData::ToolCall {
            name, arguments, ..
        } => (format!("agent used {name}"), arguments.to_string()),
        ItemData::ToolResult {
            name,
            output,
            is_error,
            ..
        } => {
            let outcome = if *is_error { "failure" } else { "result" };
            (format!("{outcome} of {name}"), output.clone())
        }
        ItemData::Question {
            prompt, choices, ..
        } => (
            "agent asked".to_owned(),
            format!("{prompt}\n{}", choices.join(" / ")),
        ),
        ItemData::Compaction { summary, .. } if !summary.trim().is_empty() => {
            ("summary of the chat until here".to_owned(), summary.clone())
        }
        ItemData::Plan { markdown } => ("plan".to_owned(), markdown.clone()),
        ItemData::Review { findings } => (
            "review".to_owned(),
            serde_json::to_string_pretty(findings).unwrap_or_default(),
        ),
        ItemData::Todo { items } => (
            "task list".to_owned(),
            items
                .iter()
                .map(|todo| format!("[{}] {}", todo.status, todo.content))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        ItemData::Error { message, .. } => ("the turn failed".to_owned(), message.clone()),
        ItemData::Handoff {
            from_name,
            to_name,
            instructions,
            ..
        } => (
            format!("the chat went from {from_name} to {to_name}"),
            instructions.clone().unwrap_or_default(),
        ),
        _ => return None,
    };
    Some(Entry {
        number: item.sequence,
        from,
        text: text.trim().to_owned(),
    })
}

/// What of `thread` a read may show: not the part taken back by an undo.
fn readable(thread: &Thread, items: &[Item]) -> Vec<Entry> {
    let end = thread.revert.as_ref().map(|undone| undone.sequence);
    items
        .iter()
        .filter(|item| end.is_none_or(|end| item.sequence <= end))
        .filter_map(entry)
        .collect()
}

async fn read_thread(
    repository: &dyn ThreadRepository,
    id: ThreadId,
    arguments: &Value,
) -> CoreResult<ToolOutput> {
    let thread = repository.get_thread(id).await?;
    let entries = readable(&thread, &repository.list_items(id, None).await?);
    let number = |key: &str| arguments[key].as_u64();
    let text = match number("entry") {
        Some(wanted) => whole_entry(&entries, wanted, number("offset").unwrap_or(0))?,
        None => page(&thread.title, &entries, number("before"), number("after")),
    };
    Ok(ToolOutput {
        text,
        metadata: json!({"entries": entries.len()}),
    })
}

fn whole_entry(entries: &[Entry], wanted: u64, offset: u64) -> CoreResult<String> {
    let entry = entries
        .iter()
        .find(|entry| entry.number == wanted)
        .ok_or_else(|| CoreError::Invalid(format!("The chat has no entry {wanted} to show.")))?;
    let offset = usize::try_from(offset).unwrap_or(usize::MAX);
    let length = entry.text.chars().count();
    let shown: String = entry.text.chars().skip(offset).take(PAGE_CHARS).collect();
    let end = offset.saturating_add(shown.chars().count());
    let mut text = format!("#{} {}\n{shown}", entry.number, entry.from);
    if end < length {
        let _ = write!(
            text,
            "\n\n(characters {offset} to {end} of {length}; go on with offset {end})"
        );
    }
    Ok(text)
}

fn page(title: &str, entries: &[Entry], before: Option<u64>, after: Option<u64>) -> String {
    let inside: Vec<&Entry> = entries
        .iter()
        .filter(|entry| before.is_none_or(|before| entry.number < before))
        .filter(|entry| after.is_none_or(|after| entry.number > after))
        .collect();
    if inside.is_empty() {
        return "There are no entries there.".into();
    }
    let told = |entry: &Entry| {
        let length = entry.text.chars().count();
        let mut text = format!("#{} {}\n", entry.number, entry.from);
        text.extend(entry.text.chars().take(ENTRY_CHARS));
        if length > ENTRY_CHARS {
            let _ = write!(
                text,
                "\n(the first {ENTRY_CHARS} of {length} characters; entry {} shows the rest)",
                entry.number
            );
        }
        text
    };
    let mut left = PAGE_CHARS;
    let mut fits = |entry: &&Entry| {
        let text = told(entry);
        let size = text.chars().count() + 2;
        let room = size <= left;
        left = left.saturating_sub(size);
        room.then_some((entry.number, text))
    };
    // Forwards from `after`; otherwise the latest ones, told in order.
    let shown: Vec<(u64, String)> = if after.is_some() {
        inside.iter().map_while(&mut fits).collect()
    } else {
        let mut latest: Vec<_> = inside.iter().rev().map_while(fits).collect();
        latest.reverse();
        latest
    };
    let (first, last) = (shown[0].0, shown[shown.len() - 1].0);
    let mut text = format!("Chat: {title}\n");
    if entries.iter().any(|entry| entry.number < first) {
        let _ = writeln!(text, "(there is more: before {first})");
    }
    for (_, entry) in &shown {
        let _ = write!(text, "\n{entry}\n");
    }
    if entries.iter().any(|entry| entry.number > last) {
        let _ = write!(text, "\n(there is more: after {last})");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(texts: &[String]) -> Vec<Entry> {
        texts
            .iter()
            .zip(1..)
            .map(|(text, number)| Entry {
                number,
                from: "person".into(),
                text: text.clone(),
            })
            .collect()
    }

    #[test]
    fn every_entry_and_character_of_a_chat_can_be_reached() {
        let long = "é".repeat(PAGE_CHARS + 10);
        let mut texts: Vec<String> = (1..=60)
            .map(|n| format!("{n}:{}", "x".repeat(900)))
            .collect();
        texts.push(long.clone());
        let entries = entries(&texts);
        // Backwards from the end, page by page.
        let mut before = None;
        let mut seen: Vec<u64> = Vec::new();
        loop {
            let text = page("Chat", &entries, before, None);
            assert!(text.chars().count() <= PAGE_CHARS + 200);
            let numbers: Vec<u64> = text
                .lines()
                .filter_map(|line| line.strip_prefix('#')?.split(' ').next()?.parse().ok())
                .collect();
            seen.extend(&numbers);
            if !text.contains("(there is more: before") {
                break;
            }
            before = Some(numbers[0]);
        }
        seen.sort_unstable();
        assert_eq!(seen, (1..=61).collect::<Vec<u64>>());
        // The long one in full, in two reads.
        let first = whole_entry(&entries, 61, 0).unwrap();
        assert!(first.contains(&format!("go on with offset {PAGE_CHARS}")));
        let rest = whole_entry(&entries, 61, PAGE_CHARS as u64).unwrap();
        assert!(rest.ends_with(&"é".repeat(10)) && !rest.contains("go on"));
        assert!(whole_entry(&entries, 62, 0).is_err());
    }

    /// A chat with the given tools, whose calls are noted and answered.
    #[derive(Default)]
    struct Chat {
        tools: Mutex<Vec<ToolDefinition>>,
        servers: Vec<(&'static str, &'static str)>,
        calls: Mutex<Vec<(HostCall, String, Value)>>,
    }

    #[async_trait::async_trait]
    impl ExternalTurnHost for Chat {
        async fn approve(
            &self,
            _request: haarness_core::ExternalApproval,
        ) -> haarness_core::ExternalApprovalAnswer {
            haarness_core::ExternalApprovalAnswer::Stop
        }
        async fn ask(
            &self,
            _request: haarness_core::ExternalQuestions,
        ) -> Option<std::collections::BTreeMap<String, Vec<String>>> {
            None
        }
        fn tools(&self) -> Vec<ToolDefinition> {
            self.tools.lock().clone()
        }
        fn tool_server(&self, name: &str) -> Option<String> {
            self.servers
                .iter()
                .find(|(tool, _)| *tool == name)
                .map(|(_, server)| (*server).to_owned())
        }
        async fn call_tool(
            &self,
            made: &HostCall,
            name: &str,
            arguments: Value,
        ) -> CoreResult<ToolOutput> {
            self.calls
                .lock()
                .push((made.clone(), name.to_owned(), arguments));
            Ok(ToolOutput {
                text: format!("{name} ran"),
                metadata: Value::Null,
            })
        }
    }

    fn tool(name: &str, description: &str) -> ToolDefinition {
        ToolDefinition {
            name: name.into(),
            description: description.into(),
            input_schema: json!({"type": "object", "properties": {"text": {"type": "string"}}}),
        }
    }

    fn chat(tools: &[(&str, &str)]) -> Chat {
        Chat {
            tools: Mutex::new(
                tools
                    .iter()
                    .map(|(name, description)| tool(name, description))
                    .collect(),
            ),
            ..Chat::default()
        }
    }

    fn names(tools: &[ToolDefinition]) -> Vec<&str> {
        tools.iter().map(|tool| tool.name.as_str()).collect()
    }

    /// A session's lease with `host` at work, and one call through it.
    fn seated(host: &Arc<Chat>) -> (Arc<TurnSeat>, Arc<Lease>) {
        let seat = Arc::new(TurnSeat::default());
        seat.seat(host.clone());
        let lease = Arc::new(Lease {
            thread: ThreadId::new(),
            seat: Arc::downgrade(&seat),
            told: Mutex::default(),
            calls: Mutex::default(),
            over: CancellationToken::new(),
        });
        (seat, lease)
    }

    async fn use_tool(host: &Arc<Chat>, name: &str, arguments: Value) -> CoreResult<String> {
        let (_seat, lease) = seated(host);
        let store = haarness_store::SqliteStore::in_memory()?;
        call(&HostBridge::new(Arc::new(store)), &lease, name, arguments)
            .await
            .map(|output| output.text)
    }

    #[test]
    fn engines_get_no_other_tool_of_pengbys() {
        for name in [
            "bash",
            "write",
            "edit",
            "read",
            "task",
            "skill",
            "memory_delete",
            "schedule",
            "mcp_manage",
            "mcp__docs__find",
        ] {
            assert!(!is_ours(name), "{name}");
            assert!(behind(name, json!({})).is_err(), "{name}");
        }
        let meant = |name: &str, arguments: Value| behind(name, arguments).unwrap().0;
        assert_eq!(meant("mac_click", json!({})), "mac_click");
        assert_eq!(meant("mobile_tap", json!({})), "mobile_tap");
        assert_eq!(meant(MEMORY_READ, json!({"name": " "})), "memory_list");
        assert_eq!(meant(MEMORY_READ, json!({"query": "a"})), "memory_search");
        assert_eq!(meant(SKILL, json!({"name": "release"})), "skill");
        assert_eq!(meant(DELEGATE_TOOL, json!({})), DELEGATE_TOOL);
    }

    #[test]
    fn a_call_to_any_tool_of_pengbys_asks_once() {
        for name in [
            SKILL,
            MCP_TOOLS,
            MCP_CALL,
            DELEGATE_TOOL,
            MEMORY_READ,
            MEMORY_WRITE,
            THREAD_READ,
            "browser_click",
            "mobile_tap",
        ] {
            assert!(is_ours(name), "{name}");
        }
    }

    #[test]
    fn a_skill_can_be_loaded_only_where_there_is_one() {
        let none = chat(&[("skill", "Load a skill. Available skills:")]);
        assert_eq!(names(&offered(&none)), [THREAD_READ]);
        assert_eq!(names(&offered(&chat(&[]))), [THREAD_READ]);

        let one = chat(&[(
            "skill",
            "Load a skill. Available skills: release (Ship a version).",
        )]);
        let tools = offered(&one);
        assert_eq!(names(&tools), [THREAD_READ, SKILL]);
        assert!(
            tools[1]
                .description
                .ends_with(" Available skills: release (Ship a version)."),
            "{}",
            tools[1].description
        );
        assert_eq!(tools[1].input_schema, one.tools()[0].input_schema);
    }

    #[test]
    fn servers_and_extensions_are_named_and_their_tools_kept_out_of_the_list() {
        let host = chat(&[
            ("bash", "Runs a command."),
            ("mcp__linear__list_issues", "Lists issues."),
            ("mcp__linear__get_issue", "Shows an issue."),
            ("ext__notes__add", "Adds a note."),
            ("mcp_resource_list", "Lists resources."),
            ("mcp_resource_read", "Reads a resource."),
        ]);
        let tools = offered(&host);
        assert_eq!(names(&tools), [THREAD_READ, MCP_TOOLS, MCP_CALL]);
        assert!(
            tools[1].description.ends_with(
                "Available: linear (2 tools: get_issue, list_issues), notes (1 tool: add), \
                 resources (mcp_resource_list, mcp_resource_read)."
            ),
            "{}",
            tools[1].description
        );
    }

    #[test]
    fn delegation_keeps_its_own_name_and_place() {
        let host = chat(&[(DELEGATE_TOOL, "Hands work over."), ("browser_open", "")]);
        assert_eq!(
            names(&offered(&host)),
            [THREAD_READ, "browser_open", DELEGATE_TOOL]
        );
    }

    #[tokio::test]
    async fn a_call_reaches_the_tool_behind_it() {
        let host = Arc::new(chat(&[
            ("skill", "Load one. Available skills: release (Ship)."),
            ("mcp__docs__find", "Finds a page."),
            ("ext__notes__add", "Adds a note."),
            ("mcp_resource_read", "Reads a resource."),
        ]));
        let text = use_tool(&host, SKILL, json!({"name": "release"})).await;
        assert_eq!(text.unwrap(), "skill ran");
        for name in ["mcp__docs__find", "ext__notes__add", "mcp_resource_read"] {
            let call = json!({"tool": name, "arguments": {"text": "a"}});
            let text = use_tool(&host, MCP_CALL, call.clone()).await;
            assert_eq!(text.unwrap(), format!("{name} ran"));
            let (made, tool, arguments) = host.calls.lock().pop().unwrap();
            assert_eq!((made.tool.as_str(), made.arguments), (MCP_CALL, call));
            assert_eq!((tool.as_str(), arguments), (name, json!({"text": "a"})));
        }
    }

    #[tokio::test]
    async fn only_servers_and_extensions_are_reached_by_name() {
        let own = [
            "bash",
            "write",
            "edit",
            "read",
            "task",
            "memory_delete",
            "schedule",
            "mcp_manage",
            "plugin_manage",
            "capability_manage",
            DELEGATE_TOOL,
            "browser_open",
            MCP_CALL,
            "MCP__docs__find",
            "xmcp__docs__find",
            "unheard_of",
        ];
        // In the chat or not.
        let tools: Vec<(&str, &str)> = own.iter().map(|name| (*name, "")).collect();
        for host in [Arc::new(chat(&tools)), Arc::new(chat(&[]))] {
            for name in own {
                let error = use_tool(&host, MCP_CALL, json!({"tool": name}))
                    .await
                    .unwrap_err();
                assert!(
                    matches!(&error, CoreError::PermissionDenied(words) if words.contains(name)),
                    "{name}: {error}"
                );
            }
            assert!(host.calls.lock().is_empty());
        }
        // Of a server, but not one this chat has.
        let host = Arc::new(chat(&[("mcp__docs__find", "")]));
        for name in ["mcp__docs__drop", "ext__docs__find", "mcp_resource_read"] {
            let error = use_tool(&host, MCP_CALL, json!({"tool": name}))
                .await
                .unwrap_err();
            assert!(error.to_string().contains(MCP_TOOLS), "{name}: {error}");
        }
        assert!(host.calls.lock().is_empty());
    }

    #[test]
    fn an_engine_is_told_of_every_change_once_it_has_asked() {
        let host = Arc::new(chat(&[(
            "skill",
            "Load one. Available skills: release (Ship).",
        )]));
        let (seat, lease) = seated(&host);
        assert_eq!(lease.news(), None);
        let known = offered(host.as_ref());
        *lease.told.lock() = Some(known);
        assert_eq!(lease.news(), None);

        // A skill more changes only what one tool says.
        host.tools.lock()[0].description =
            "Load one. Available skills: release (Ship). tidy (Tidy).".into();
        let news = lease.news().expect("the skills changed");
        assert_eq!(names(&news), [THREAD_READ, SKILL]);
        *lease.told.lock() = Some(news);
        host.tools.lock().push(tool("mcp__docs__find", ""));
        assert_eq!(
            names(&lease.news().expect("a server came")),
            [THREAD_READ, SKILL, MCP_TOOLS, MCP_CALL]
        );
        host.tools.lock().clear();
        assert_eq!(names(&lease.news().expect("both are gone")), [THREAD_READ]);
        seat.clear();
        assert_eq!(lease.news(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_long_call_shows_signs_of_life_to_an_engine_that_asks_for_them() {
        use futures::StreamExt as _;
        let work = || async {
            tokio::time::sleep(PROGRESS_EVERY * 2 + Duration::from_secs(1)).await;
            json!({"id": 7})
        };
        let said = answering(work(), json!("token")).count().await;
        assert_eq!(said, 3);
        let said = answering(work(), Value::Null).count().await;
        assert_eq!(said, 1);
    }
}
