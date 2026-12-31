//! A published chat is a view of one conversation tree, not a machine-wide credential.
//! The connector supplies this scope over an authenticated loopback request.
use crate::api::ServerState;
use axum::{
    Json,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use haarness_core::AgentRuntime;
use haarness_protocol::{EventEnvelope, ThreadId};
use serde_json::{Value, json};
use std::collections::HashSet;
use uuid::Uuid;

/// The header that names the published chat, under both its names. A client
/// sends both, so a server of either version confines the request; this one
/// goes by either.
pub const HEADERS: [&str; 2] = haarness_protocol::brand::headers::REMOTE_THREAD;

/// What a request's headers confine it to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Nothing: it has neither header.
    Whole,
    /// The conversation tree of this chat.
    Chat(ThreadId),
    /// It says it is confined, but not to one chat that can be told: a header
    /// that is no chat id, or headers that name different chats. Never to be
    /// taken for [`Scope::Whole`].
    Untold,
}

/// What `headers` confine a request to: every value under either name must
/// name the same chat.
#[must_use]
pub fn scope(headers: &axum::http::HeaderMap) -> Scope {
    let mut found = Scope::Whole;
    for value in HEADERS.iter().flat_map(|name| headers.get_all(*name)) {
        let named = value
            .to_str()
            .ok()
            .and_then(|value| value.parse::<Uuid>().ok())
            .map(ThreadId);
        found = match (found, named) {
            (Scope::Whole, Some(chat)) => Scope::Chat(chat),
            (Scope::Chat(known), Some(chat)) if known == chat => found,
            _ => return Scope::Untold,
        };
    }
    found
}

/// Gives `headers` both names of whatever confines the request, before it is
/// passed on to a server that may know only one of them.
pub fn name_both(headers: &mut axum::http::HeaderMap) {
    for (name, other) in [(HEADERS[0], HEADERS[1]), (HEADERS[1], HEADERS[0])] {
        if !headers.contains_key(other)
            && let Some(value) = headers.get(name).cloned()
        {
            headers.insert(axum::http::HeaderName::from_static(other), value);
        }
    }
}

pub(crate) fn denied() -> Response {
    (StatusCode::FORBIDDEN,Json(json!({"error":{"code":"remote_scope","message":"This operation is outside the published chat","retryable":false}}))).into_response()
}
/// The published chat a request is confined to. Read behind [`enforce`], which
/// refuses a request whose chat cannot be told ([`Scope::Untold`]).
pub fn root(headers: &axum::http::HeaderMap) -> Option<ThreadId> {
    match scope(headers) {
        Scope::Chat(root) => Some(root),
        Scope::Whole | Scope::Untold => None,
    }
}
/// Which events one stream of a published chat may see: those of the chat's
/// conversation tree. The tree is read once and again only for a chat the
/// stream has not met yet (a subagent started meanwhile), so the events of
/// other chats on this computer cost no lookup each.
pub struct EventScope {
    root: Option<ThreadId>,
    tree: Option<HashSet<ThreadId>>,
    outside: HashSet<ThreadId>,
    /// How often the tree was read.
    reads: usize,
}
impl EventScope {
    #[must_use]
    pub fn new(root: Option<ThreadId>) -> Self {
        Self {
            root,
            tree: None,
            outside: HashSet::new(),
            reads: 0,
        }
    }
    /// Whether `event` reaches this stream's client, when that is known
    /// without reading the chat tree again (`None` when it is not).
    #[must_use]
    pub fn decided(&self, event: &EventEnvelope) -> Option<bool> {
        let Some(root) = self.root else {
            return Some(true);
        };
        // Published chats explicitly share project files and readable capability catalogs.
        // Their invalidations carry no unrelated conversation content.
        if event.thread_id.is_none()
            && matches!(
                event.event_type.as_str(),
                "files.updated" | "assets.updated"
            )
        {
            return Some(true);
        }
        if event.root_thread_id == Some(root) || event.thread_id == Some(root) {
            return Some(true);
        }
        let Some(thread) = event.thread_id else {
            return Some(false);
        };
        if self.outside.contains(&thread) {
            return Some(false);
        }
        self.tree
            .as_ref()
            .is_some_and(|tree| tree.contains(&thread))
            .then_some(true)
    }
    pub async fn allows(&mut self, event: &EventEnvelope, runtime: &AgentRuntime) -> bool {
        if let Some(decided) = self.decided(event) {
            return decided;
        }
        let (Some(root), Some(thread)) = (self.root, event.thread_id) else {
            return false;
        };
        // A chat never changes its parent, so one that is outside the tree
        // now stays outside; a new subagent joins at its first event.
        self.reads += 1;
        match runtime.thread_tree_ids(root).await {
            Ok(tree) => {
                let inside = tree.contains(&thread);
                self.tree = Some(tree);
                if !inside {
                    self.outside.insert(thread);
                }
                inside
            }
            Err(_) => false,
        }
    }
}
pub async fn enforce(State(state): State<ServerState>, request: Request, next: Next) -> Response {
    let root = match scope(request.headers()) {
        Scope::Whole => return next.run(request).await,
        Scope::Untold => return denied(),
        Scope::Chat(root) => root,
    };
    let Ok(allowed) = state.runtime.thread_tree_ids(root).await else {
        return denied();
    };
    haarness_core::shared_chats::mark(root);
    let path = request.uri().path().trim_start_matches("/v1").to_owned();
    let parts = path.trim_start_matches('/').split('/').collect::<Vec<_>>();
    let get = request.method() == Method::GET;
    let visible = |id: &str| {
        id.parse::<Uuid>()
            .ok()
            .map(ThreadId)
            .is_some_and(|id| allowed.contains(&id))
    };
    // A list asked for one chat (`?threadId=`: commands with that chat's
    // workflows, its tools, its MCP servers) is of a chat of the tree.
    if url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
        .any(|(key, value)| key == "threadId" && !visible(&value))
    {
        return denied();
    }
    let permitted = match parts.as_slice() {
        [
            "threads" | "permissions" | "questions" | "elicitations" | "info" | "events"
            | "providers" | "agents" | "commands" | "plugins" | "tools",
        ]
        | ["turns" | "commands", "active"]
        | ["skills" | "mcp", ..] => get,
        ["threads", id, rest @ ..] => {
            visible(id)
                && !["fork", "handoff", "promote"]
                    .iter()
                    .any(|step| rest.contains(step))
        }
        ["turns", id, ..] => {
            if let Ok(id) = id.parse::<Uuid>() {
                state
                    .runtime
                    .turn(haarness_protocol::TurnId(id))
                    .await
                    .is_ok_and(|turn| allowed.contains(&turn.thread_id))
            } else {
                false
            }
        }
        ["permissions", id] => state
            .runtime
            .pending_permissions()
            .iter()
            .any(|p| p.permission_id == *id && allowed.contains(&p.thread_id)),
        ["questions", id] => state
            .runtime
            .pending_questions()
            .iter()
            .any(|q| q.question_id == *id && allowed.contains(&q.thread_id)),
        ["elicitations", id] => state
            .runtime
            .pending_elicitations()
            .iter()
            .any(|asked| asked.id == *id && allowed.contains(&asked.thread_id)),
        // The review of the changes, not the repository around them: a guest
        // neither lists its branches nor puts the folder on another one.
        ["files", ..] | ["vcs", "diff"] => true,
        _ => false,
    };
    if !permitted {
        return denied();
    }
    let response = next.run(request).await;
    // Events are filtered at their source below; large file bodies remain streaming.
    if !response.status().is_success()
        || !matches!(
            path.as_str(),
            "/threads"
                | "/permissions"
                | "/questions"
                | "/elicitations"
                | "/turns/active"
                | "/commands/active"
                | "/info"
        )
    {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let Ok(body) = to_bytes(body, 16 * 1024 * 1024).await else {
        return denied();
    };
    let Ok(mut body) = serde_json::from_slice::<Value>(&body) else {
        return denied();
    };
    if let Some(rows) = body.as_array_mut() {
        rows.retain(|row| {
            row[if path == "/threads" { "id" } else { "threadId" }]
                .as_str()
                .is_some_and(visible)
        });
    }
    if path == "/info" {
        if let Some(capabilities) = body["capabilities"].as_array_mut() {
            capabilities.retain(|c| {
                !c.as_str().is_some_and(|c| {
                    c.starts_with("pty")
                        || c.starts_with("workspace")
                        || c.starts_with("mcp-resource-mentions")
                        || c.starts_with("session.archive")
                        || c.starts_with("browser-extension")
                        || c.starts_with("engines")
                        || c.starts_with("dictation")
                        || c.starts_with("vcs-branches")
                        || c.starts_with("prompt-enhance")
                })
            });
        }
        // The process id serves local Chrome discovery only.
        if let Some(info) = body.as_object_mut() {
            info.remove("pid");
        }
    }
    parts.headers.remove("content-length");
    Response::from_parts(parts, Body::from(body.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use haarness_core::{EventBus, StaticProviderRegistry};
    use haarness_protocol::CreateThreadRequest;
    use std::sync::Arc;

    /// The header that confines a request counts under either name, so a
    /// client and a server of different versions never lose it between them.
    #[test]
    fn either_name_of_the_header_confines_a_request() {
        use axum::http::{HeaderMap, HeaderName, HeaderValue};
        let (chat, other) = (Uuid::now_v7(), Uuid::now_v7());
        let headers = |pairs: &[(&'static str, String)]| {
            let mut headers = HeaderMap::new();
            for (name, value) in pairs {
                headers.append(
                    HeaderName::from_static(name),
                    HeaderValue::from_str(value).unwrap(),
                );
            }
            headers
        };
        let (new, former) = ("x-pengby-remote-thread", "x-haarness-remote-thread");
        assert_eq!(HEADERS, [new, former]);
        let named = Scope::Chat(ThreadId(chat));
        for (pairs, expected) in [
            (vec![], Scope::Whole),
            (vec![(new, chat.to_string())], named),
            (vec![(former, chat.to_string())], named),
            (
                vec![(new, chat.to_string()), (former, chat.to_string())],
                named,
            ),
            // Whatever cannot be told is refused, not taken for no scope.
            (vec![(new, String::new())], Scope::Untold),
            (vec![(former, "everything".into())], Scope::Untold),
            (
                vec![(new, chat.to_string()), (former, other.to_string())],
                Scope::Untold,
            ),
            (
                vec![(new, "nonsense".into()), (former, chat.to_string())],
                Scope::Untold,
            ),
            (
                vec![(former, chat.to_string()), (former, other.to_string())],
                Scope::Untold,
            ),
        ] {
            let mut headers = headers(&pairs);
            assert_eq!(scope(&headers), expected, "{pairs:?}");
            assert_eq!(root(&headers).is_some(), expected == named, "{pairs:?}");
            // Passed on, a server that knows one name still sees it.
            name_both(&mut headers);
            assert_eq!(scope(&headers), expected, "{pairs:?}");
            for name in HEADERS {
                assert_eq!(headers.contains_key(name), !pairs.is_empty(), "{pairs:?}");
            }
        }
    }

    #[tokio::test]
    async fn a_published_chats_stream_reads_its_tree_once_per_chat_it_meets() {
        let events = EventBus::new(16);
        let runtime = AgentRuntime::new(
            Arc::new(haarness_store::SqliteStore::in_memory().unwrap()),
            Arc::new(StaticProviderRegistry::new(Vec::new())),
            Arc::new(crate::NativeToolRegistry::new(std::env::temp_dir())),
            events.clone(),
        );
        let create = |parent| {
            runtime.create_thread(CreateThreadRequest {
                parent_id: parent,
                provider: Some("echo".into()),
                model: Some("echo-1".into()),
                ..Default::default()
            })
        };
        let root = create(None).await.unwrap().id;
        let child = create(Some(root)).await.unwrap().id;
        let other = create(None).await.unwrap().id;
        let event = |thread: ThreadId| {
            events.publish(
                "turn.text_delta",
                Some(thread),
                None,
                None,
                json!({"delta": "x"}),
            )
        };
        let mut scope = EventScope::new(Some(root));
        for _ in 0..50 {
            assert!(!scope.allows(&event(other), &runtime).await);
            assert!(scope.allows(&event(child), &runtime).await);
            assert!(scope.allows(&event(root), &runtime).await);
        }
        assert_eq!(
            scope.reads, 1,
            "another chat's events cost one read, not one each"
        );
        // A subagent started after the stream opened joins at its first event.
        let late = create(Some(child)).await.unwrap().id;
        assert!(scope.allows(&event(late), &runtime).await);
        assert!(!scope.allows(&event(other), &runtime).await);
        assert_eq!(scope.reads, 2);
        let mut unscoped = EventScope::new(None);
        assert!(unscoped.allows(&event(other), &runtime).await);
    }
}
