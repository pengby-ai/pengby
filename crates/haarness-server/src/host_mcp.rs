//! Pengby's own tools for the engine that runs a chat, over MCP at
//! `POST /v1/threads/{id}/mcp`.
//!
//! Each session of an engine gets a token of its own ([`HostMcpSessionLease`]).
//! It opens this one route for this one chat, and it is dead the moment the
//! session closes: an engine may write it to disk, and its commands may read
//! it. The server's own token never reaches an engine.
//!
//! A call runs as one of Pengby's own agent would in that chat, under the
//! chat's rules and with Pengby's own approval cards, and only while a turn
//! runs there.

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
    routing::post,
};
use haarness_core::{
    CoreError, CoreResult, ExternalTurnHost, ThreadRepository, ToolDefinition, ToolOutput,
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
    told: Mutex<Option<Vec<String>>>,
    /// Calls under way, by the engine's id for each.
    calls: Mutex<HashMap<String, CancellationToken>>,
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
            .is_some_and(|told| *told != names(&offered(host)))
    }
}

impl Drop for HostMcpSessionLease {
    fn drop(&mut self) {
        if let Some(bridge) = self.bridge.upgrade() {
            bridge.leases.lock().remove(&self.key);
        }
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
        post(receive).layer(DefaultBodyLimit::max(8 * 1024 * 1024)),
    )
}

async fn receive(
    State(state): State<ServerState>,
    Path(thread): Path<ThreadId>,
    connection: crate::request_origin::Connection,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let refused =
        |status: StatusCode, why: &str| (status, axum::Json(json!({"error": why}))).into_response();
    // From a program on this computer, straight to this server: nothing
    // forwarded, and no web page.
    let elsewhere = connection
        .is_some_and(|axum::Extension(client)| !client.0.address.ip().to_canonical().is_loopback());
    let forwarded = crate::request_origin::SENDER_HEADERS
        .iter()
        .chain(&crate::request_origin::FORWARDER_HEADERS)
        .chain(&PROXY_HEADERS)
        .any(|name| headers.contains_key(*name));
    if elsewhere || forwarded || crate::auth::refuse_browser_request(&headers, true).is_some() {
        return refused(
            StatusCode::FORBIDDEN,
            "Only an engine on this computer can use this address.",
        );
    }
    let Some(bridge) = state.engines.as_ref().map(|engines| engines.bridge()) else {
        return refused(StatusCode::NOT_FOUND, "This server runs no other engines.");
    };
    let Some(lease) = bridge.admitted(thread, &headers) else {
        return refused(
            StatusCode::UNAUTHORIZED,
            "This token does not open the chat's tools, or its session is over.",
        );
    };
    let Ok(message) = serde_json::from_slice::<Value>(&body) else {
        return answer(&failure(&Value::Null, -32700, "This is not JSON."));
    };
    let Some(method) = message["method"].as_str() else {
        // The client answers something Pengby never asked: it asks nothing here.
        return if message.is_object() {
            StatusCode::ACCEPTED.into_response()
        } else {
            answer(&failure(
                &Value::Null,
                -32600,
                "Send one message at a time.",
            ))
        };
    };
    let params = &message["params"];
    let Some(id) = message.get("id").filter(|id| !id.is_null()).cloned() else {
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
                    "capabilities": {"tools": {}},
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
            let host = lease.seat.upgrade().and_then(|seat| seat.host());
            let tools = host.map_or_else(own_tools, |host| {
                let tools = offered(host.as_ref());
                *lease.told.lock() = Some(names(&tools));
                tools
            });
            let tools: Vec<Value> = tools
                .into_iter()
                .map(|tool| {
                    json!({
                        "name": tool.name,
                        "description": tool.description,
                        "inputSchema": tool.input_schema,
                    })
                })
                .collect();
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
            let work = respond(bridge, lease, id, name, arguments);
            if !streams {
                return answer(&work.await);
            }
            // The answer may wait for a person, longer than an HTTP client
            // waits for one: the stream opens now and stays awake.
            let events = futures::stream::once(async move {
                Ok::<_, Infallible>(
                    Event::default()
                        .event("message")
                        .data(work.await.to_string()),
                )
            });
            Sse::new(events)
                .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
                .into_response()
        }
        _ => answer(&failure(&id, -32601, "Pengby has no such method.")),
    }
}

const INSTRUCTIONS: &str = "Tools of Pengby, the app this chat runs in: its browser, previews, \
    project memory, this chat's history, and the person's Mac when they allow it. Pengby asks the \
    person itself where a call needs their approval.";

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
    let Some((tool, arguments)) = behind(name, arguments) else {
        return Err(CoreError::Invalid(format!(
            "Pengby offers no tool called {name}."
        )));
    };
    if !seated.host.tools().iter().any(|known| known.name == tool) {
        return Err(CoreError::Invalid(format!(
            "{name} cannot be used in this chat now."
        )));
    }
    tokio::select! {
        biased;
        () = seated.over.cancelled() => Err(CoreError::Cancelled),
        output = seated.host.call_tool(tool, arguments) => output,
    }
}

const MEMORY_READ: &str = "pengby_memory_read";
const MEMORY_WRITE: &str = "pengby_memory_write";
const THREAD_READ: &str = "pengby_thread_read";

/// Whether an engine gets Pengby's tool `name` under its own name.
fn bridged(name: &str) -> bool {
    name.starts_with("browser_")
        || name.starts_with("mac_")
        || name.starts_with("mobile_")
        || name == "preview"
        || name.starts_with("preview_")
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
    matches!(name, MEMORY_READ | MEMORY_WRITE | THREAD_READ) || bridged(name)
}

/// The tool of Pengby's a call by an engine runs, with its arguments.
fn behind(name: &str, arguments: Value) -> Option<(&str, Value)> {
    let given = |key: &str| {
        arguments[key]
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    match name {
        MEMORY_READ => Some(match (given("name"), given("query")) {
            (Some(entry), _) => ("memory_read", json!({"name": entry})),
            (None, Some(query)) => ("memory_search", json!({"query": query})),
            (None, None) => ("memory_list", json!({})),
        }),
        MEMORY_WRITE => Some(("memory_save", arguments)),
        name if bridged(name) => Some((name, arguments)),
        _ => None,
    }
}

fn names(tools: &[ToolDefinition]) -> Vec<String> {
    tools.iter().map(|tool| tool.name.clone()).collect()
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

    #[test]
    fn engines_get_no_other_tool_of_pengbys() {
        for name in [
            "bash",
            "write",
            "delegate_harness",
            "task",
            "memory_delete",
            "schedule",
        ] {
            assert!(behind(name, json!({})).is_none(), "{name}");
        }
        assert_eq!(behind("mac_click", json!({})).unwrap().0, "mac_click");
        assert_eq!(
            behind(MEMORY_READ, json!({"name": " "})).unwrap().0,
            "memory_list"
        );
        assert_eq!(
            behind(MEMORY_READ, json!({"query": "a"})).unwrap().0,
            "memory_search"
        );
    }
}
