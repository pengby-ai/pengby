//! What a server asks the person for while it runs a tool, brought to the
//! chat whose call it runs.
//!
//! MCP's `elicitation/create` names no call. Over Streamable HTTP rmcp says
//! which request's stream it came on; over stdio nothing does, so it belongs
//! to the calls in flight, which is one conversation's nearly always. While
//! several conversations have calls on one connection (a stopped call runs on,
//! so it counts), the request waits a moment for that to clear and is then
//! refused, with the reason, rather than shown in a chat that may not be its
//! own.
//!
//! The time the person takes is not the tool's: a call's clock stands still
//! while its server waits for them. And a call that asked is never sent a
//! second time by Pengby, whatever becomes of the connection, since the person
//! would be asked again for something the server may have acted on already.
use super::{CatalogClient, CoreError, RoleClient};
use haarness_core::{ElicitationRequest, Elicitor};
use haarness_protocol::{
    ElicitationKind, ElicitationReply, ThreadId, elicitation_form, elicitation_text,
    elicitation_url,
};
use rmcp::{
    ErrorData,
    model::{
        ElicitRequestParams, ElicitResult, ElicitationAction, ElicitationCapability,
        FormElicitationCapability, RequestId, UrlElicitationCapability,
    },
    service::{InboundStreamOrigin, RequestContext},
};
use serde_json::Value;
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::{
    sync::{Notify, watch},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

pub(super) const METHOD: &str = "elicitation/create";
/// The notification that a page the server sent the person to is done with.
const PAGE_DONE: &str = "notifications/elicitation/complete";
/// The error of a request the server serves only once the person has been to
/// the pages it names.
const PAGES_FIRST: i32 = -32042;

/// How long a request waits to be told whose it is, while calls of several
/// conversations run on its connection.
#[cfg(not(test))]
const SETTLES: Duration = Duration::from_secs(10);
#[cfg(test)]
const SETTLES: Duration = Duration::from_millis(400);

/// What Pengby tells servers it can ask people for.
pub(super) fn capability() -> ElicitationCapability {
    ElicitationCapability::new()
        .with_form(FormElicitationCapability::new())
        .with_url(UrlElicitationCapability::new())
}

/// A call's time, not counting what the person takes to answer its server.
#[derive(Clone, Copy, Default)]
struct Clock {
    /// Requests of the server the person has not answered yet.
    asking: usize,
    since: Option<Instant>,
    asked: Duration,
    ever: bool,
}

/// One tool call, for as long as its caller waits.
pub(super) struct Call {
    /// Who asks the person, until nobody waits for the call any more.
    elicitor: parking_lot::Mutex<Option<Arc<dyn Elicitor>>>,
    /// The conversation it is of; none for a call outside a chat, or of a run
    /// nobody attends.
    conversation: Option<ThreadId>,
    /// The id its request went out with.
    request: parking_lot::Mutex<Option<RequestId>>,
    tool: parking_lot::Mutex<String>,
    /// The call ended, or nobody waits for it.
    over: CancellationToken,
    clock: watch::Sender<Clock>,
}

impl Call {
    fn new(elicitor: Option<Arc<dyn Elicitor>>) -> Self {
        Self {
            conversation: elicitor.as_ref().map(|elicitor| elicitor.conversation()),
            elicitor: parking_lot::Mutex::new(elicitor),
            request: parking_lot::Mutex::default(),
            tool: parking_lot::Mutex::default(),
            over: CancellationToken::new(),
            clock: watch::Sender::new(Clock::default()),
        }
    }

    /// Whether the server asked the person anything during this call.
    pub fn asked(&self) -> bool {
        self.clock.borrow().ever
    }

    /// What is left of `limit` for a call that went out at `start`; none while
    /// the person is being asked.
    pub fn left(&self, start: Instant, limit: Duration) -> Option<Duration> {
        let clock = *self.clock.borrow();
        (clock.asking == 0).then(|| (limit + clock.asked).saturating_sub(Instant::now() - start))
    }

    /// Completes once a call that went out at `start` has run for `limit`.
    pub async fn past(&self, start: Instant, limit: Duration) {
        let mut clock = self.clock.subscribe();
        loop {
            clock.mark_unchanged();
            match self.left(start, limit) {
                Some(Duration::ZERO) => return,
                Some(left) => tokio::select! {
                    () = tokio::time::sleep(left) => {}
                    _ = clock.changed() => {}
                },
                None => {
                    let _ = clock.changed().await;
                }
            }
        }
    }

    fn pause(self: &Arc<Self>) -> Paused {
        self.clock.send_modify(|clock| {
            if clock.asking == 0 {
                clock.since = Some(Instant::now());
            }
            clock.asking += 1;
            clock.ever = true;
        });
        Paused(Arc::clone(self))
    }

    fn end(&self) {
        self.over.cancel();
        self.elicitor.lock().take();
    }
}

/// A call's clock standing still, until dropped.
struct Paused(Arc<Call>);

impl Drop for Paused {
    fn drop(&mut self) {
        self.0.clock.send_modify(|clock| {
            clock.asking -= 1;
            if clock.asking == 0
                && let Some(since) = clock.since.take()
            {
                clock.asked += since.elapsed();
            }
        });
    }
}

/// The caller's end of a [`Call`]. Dropped (an answer, Stop), the person is
/// asked nothing more for it.
pub(super) struct Caller(pub Arc<Call>);

impl Caller {
    pub fn new(elicitor: Option<Arc<dyn Elicitor>>) -> Self {
        Self(Arc::new(Call::new(elicitor)))
    }
}

impl Drop for Caller {
    fn drop(&mut self) {
        self.0.end();
    }
}

/// The tool calls in flight on one connection, and what the server asks the
/// person for them now.
#[derive(Default)]
pub(super) struct Calls {
    live: parking_lot::Mutex<Vec<Arc<Call>>>,
    /// A call was added, got its request id, or ended.
    changed: Notify,
    /// The server's requests being asked, by their JSON-RPC ids.
    requests: parking_lot::Mutex<HashMap<RequestId, CancellationToken>>,
    /// The pages the person is sent to, by the server's ids for them.
    pages: parking_lot::Mutex<HashMap<String, CancellationToken>>,
    /// The connection ended.
    pub lost: CancellationToken,
}

/// A call in flight, until dropped.
pub(super) struct InFlight {
    calls: Arc<Calls>,
    pub call: Arc<Call>,
}

impl InFlight {
    /// The request the call went out as.
    pub fn sent_as(&self, id: &RequestId) {
        *self.call.request.lock() = Some(id.clone());
        self.calls.changed.notify_waiters();
    }

    /// See [`Calls::pages_first`].
    pub async fn pages_first(&self, server: &str, error: ErrorData) -> ErrorData {
        self.calls.pages_first(&self.call, server, error).await
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.calls
            .live
            .lock()
            .retain(|call| !Arc::ptr_eq(call, &self.call));
        self.call.over.cancel();
        self.calls.changed.notify_waiters();
    }
}

/// Whose request it is.
enum Asker {
    /// One of these calls', newest first: more than one only within one
    /// conversation.
    Of(Vec<Arc<Call>>),
    Nobody,
    /// Not to be told yet.
    Unclear,
}

/// An entry of a map of tokens, gone when dropped.
struct Noted<'a, K: std::hash::Hash + Eq> {
    map: &'a parking_lot::Mutex<HashMap<K, CancellationToken>>,
    key: K,
    token: CancellationToken,
}

impl<'a, K: std::hash::Hash + Eq + Clone> Noted<'a, K> {
    fn new(map: &'a parking_lot::Mutex<HashMap<K, CancellationToken>>, key: K) -> Self {
        let token = CancellationToken::new();
        map.lock().insert(key.clone(), token.clone());
        Self { map, key, token }
    }
}

impl<K: std::hash::Hash + Eq> Drop for Noted<'_, K> {
    fn drop(&mut self) {
        self.map.lock().remove(&self.key);
    }
}

impl Calls {
    /// Notes `call` of `tool` before its request goes out, so the server
    /// cannot ask before the call is known.
    pub fn begin(self: &Arc<Self>, call: Arc<Call>, tool: &str) -> InFlight {
        tool.clone_into(&mut call.tool.lock());
        self.live.lock().push(Arc::clone(&call));
        self.changed.notify_waiters();
        InFlight {
            calls: Arc::clone(self),
            call,
        }
    }

    /// Whether a call runs at the server now, waited for or not.
    pub fn running(&self) -> bool {
        !self.live.lock().is_empty()
    }

    fn numbered(&self, id: &RequestId) -> Option<Arc<Call>> {
        self.live
            .lock()
            .iter()
            .find(|call| call.request.lock().as_ref() == Some(id))
            .cloned()
    }

    /// Whether the server asked the person anything during the call that went
    /// out as `id`.
    pub fn asked(&self, id: &RequestId) -> bool {
        self.numbered(id).is_some_and(|call| call.asked())
    }

    /// Completes once the call that goes out as `id` now has run for `limit`.
    pub async fn past(&self, id: &RequestId, limit: Duration) {
        let start = Instant::now();
        tokio::time::sleep(limit).await;
        if let Some(call) = self.numbered(id) {
            call.past(start, limit).await;
        }
    }

    fn asker(&self, origin: Option<&InboundStreamOrigin>) -> Asker {
        let live = self.live.lock();
        if let Some(InboundStreamOrigin::OutboundRequest(id)) = origin {
            let of = |call: &&Arc<Call>| call.request.lock().as_ref() == Some(id);
            return match live.iter().find(of) {
                Some(call) => Asker::Of(vec![Arc::clone(call)]),
                None if live.iter().any(|call| call.request.lock().is_none()) => Asker::Unclear,
                None => Asker::Nobody,
            };
        }
        let mut wanted: Vec<_> = live
            .iter()
            .rev()
            .filter(|call| call.elicitor.lock().is_some())
            .cloned()
            .collect();
        let Some(newest) = wanted.first() else {
            return Asker::Nobody;
        };
        if live
            .iter()
            .any(|call| call.conversation != newest.conversation)
        {
            return Asker::Unclear;
        }
        wanted.retain(|call| !call.over.is_cancelled());
        Asker::Of(wanted)
    }

    /// The calls a request that came on `origin` may be of; none when nobody
    /// is there to ask, and an error when it could be of another chat's call.
    async fn asking(
        &self,
        origin: Option<&InboundStreamOrigin>,
    ) -> Result<Vec<Arc<Call>>, ErrorData> {
        let until = Instant::now() + SETTLES;
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            match self.asker(origin) {
                Asker::Of(calls) => return Ok(calls),
                Asker::Nobody => return Ok(Vec::new()),
                Asker::Unclear => {}
            }
            if tokio::time::timeout_at(until, changed).await.is_err() {
                // Not a cancel: the person was never asked, and what the
                // server tells the model should not say they were.
                return Err(ErrorData::internal_error(
                    "Pengby did not ask the user: calls from more than one chat are running on this server, and the request does not say which it is for. Try again once the other calls have finished.",
                    None,
                ));
            }
        }
    }

    /// Asks the person for `calls`' server, until they answer, the server
    /// takes its request back (`withdrawn`), or nothing is left to answer for.
    async fn ask(
        &self,
        calls: &[Arc<Call>],
        server: &str,
        message: &str,
        kind: ElicitationKind,
        withdrawn: &CancellationToken,
    ) -> ElicitationReply {
        let _paused: Vec<_> = calls.iter().map(Call::pause).collect();
        let Some((call, elicitor)) = calls
            .iter()
            .find_map(|call| Some((call, call.elicitor.lock().clone()?)))
        else {
            return ElicitationReply::Cancel;
        };
        let page = match &kind {
            ElicitationKind::Url { elicitation_id, .. } => {
                Some(Noted::new(&self.pages, elicitation_id.clone()))
            }
            ElicitationKind::Form { .. } => None,
        };
        let request = ElicitationRequest {
            server_name: server.to_owned(),
            tool: call.tool.lock().clone(),
            message: elicitation_text(message),
            kind,
            finished: page
                .as_ref()
                .map(|page| page.token.clone())
                .unwrap_or_default(),
        };
        let over = futures::future::join_all(calls.iter().map(|call| call.over.cancelled()));
        tokio::select! {
            biased;
            _ = over => ElicitationReply::Cancel,
            () = self.lost.cancelled() => ElicitationReply::Cancel,
            () = withdrawn.cancelled() => ElicitationReply::Cancel,
            reply = elicitor.elicit(request) => reply,
        }
    }

    /// The server took back its request `id`.
    pub fn withdraw(&self, id: &RequestId) {
        if let Some(request) = self.requests.lock().get(id) {
            request.cancel();
        }
    }

    /// Reads `method`, when it says a page the person was sent to is done.
    pub fn page_done(&self, method: &str, params: Option<&Value>) {
        if method == PAGE_DONE
            && let Some(id) = params.and_then(|params| params.get("elicitationId")?.as_str())
            && let Some(page) = self.pages.lock().get(id)
        {
            page.cancel();
        }
    }

    /// What `call` fails with when `error` says the person has to visit some
    /// pages first: they are asked to, one page after another, and the model
    /// is told how it went. The call is over; only the model may make another.
    async fn pages_first(&self, call: &Arc<Call>, server: &str, error: ErrorData) -> ErrorData {
        if error.code.0 != PAGES_FIRST {
            return error;
        }
        let pages: Vec<Value> = error
            .data
            .as_ref()
            .and_then(|data| data.get("elicitations")?.as_array().cloned())
            .unwrap_or_default();
        let told = |outcome: &str| {
            ErrorData::new(error.code, format!("{} {outcome}", error.message), None)
        };
        if pages.is_empty() {
            return error;
        }
        let calls = [Arc::clone(call)];
        for page in &pages {
            let text = |key: &str| page.get(key).and_then(Value::as_str).unwrap_or_default();
            let kind = match elicitation_url(text("url"), text("elicitationId")) {
                Ok(kind) => kind,
                Err(problem) => {
                    return told(&format!(
                        "(Pengby did not open the page the server asked for: {problem}.)"
                    ));
                }
            };
            let never = CancellationToken::new();
            let reply = self
                .ask(&calls, server, text("message"), kind, &never)
                .await;
            if !matches!(reply, ElicitationReply::Accept { .. }) {
                return told(
                    "(The person did not do this, so do not call the tool again unless they ask.)",
                );
            }
        }
        told(
            "(The person says this is done now. The tool did not run; call it again if it is still needed.)",
        )
    }
}

impl CatalogClient {
    /// Asks the person what the server wants to know.
    pub(super) async fn elicit(
        &self,
        request: ElicitRequestParams,
        context: &RequestContext<RoleClient>,
    ) -> Result<ElicitResult, ErrorData> {
        match request {
            ElicitRequestParams::FormElicitationParams {
                message,
                requested_schema,
                ..
            } => {
                let schema = serde_json::to_value(requested_schema)
                    .map_err(|error| ErrorData::invalid_params(error.to_string(), None))?;
                self.elicit_kind(&message, elicitation_form(&schema), context)
                    .await
            }
            ElicitRequestParams::UrlElicitationParams {
                message,
                url,
                elicitation_id,
                ..
            } => {
                self.elicit_kind(&message, elicitation_url(&url, &elicitation_id), context)
                    .await
            }
            _ => Ok(ElicitResult::new(ElicitationAction::Decline)),
        }
    }

    /// [`Self::elicit`] for a request rmcp could not read: its schema says
    /// more than MCP allows, such as `format: password` for a hidden field.
    pub(super) async fn elicit_raw(
        &self,
        params: Option<&Value>,
        context: &RequestContext<RoleClient>,
    ) -> Result<ElicitResult, ErrorData> {
        let params = params.unwrap_or(&Value::Null);
        let text = |key: &str| params.get(key).and_then(Value::as_str);
        let kind = match text("mode") {
            None | Some("form") => {
                elicitation_form(params.get("requestedSchema").unwrap_or(&Value::Null))
            }
            Some("url") => elicitation_url(
                text("url").unwrap_or_default(),
                text("elicitationId").unwrap_or_default(),
            ),
            Some(_) => Err("this kind of request is not known".into()),
        };
        self.elicit_kind(text("message").unwrap_or_default(), kind, context)
            .await
    }

    async fn elicit_kind(
        &self,
        message: &str,
        kind: Result<ElicitationKind, String>,
        context: &RequestContext<RoleClient>,
    ) -> Result<ElicitResult, ErrorData> {
        let kind = kind.map_err(|problem| {
            tracing::warn!(
                server = %self.name,
                %problem,
                "an MCP server asked the person for something Pengby does not show"
            );
            ErrorData::invalid_params(format!("Pengby cannot ask for this: {problem}"), None)
        })?;
        let form = matches!(kind, ElicitationKind::Form { .. });
        let request = Noted::new(&self.calls.requests, context.id.clone());
        let origin = context.extensions.get::<InboundStreamOrigin>();
        let calls = tokio::select! {
            () = context.ct.cancelled() => Vec::new(),
            calls = self.calls.asking(origin) => calls.inspect_err(|_| {
                tracing::warn!(
                    server = %self.name,
                    "an MCP server asked for input while calls of several chats ran on it; nobody was asked"
                );
            })?,
        };
        if calls.is_empty() {
            tracing::info!(
                server = %self.name,
                "an MCP server asked for input for a call nobody waits for; it was cancelled"
            );
        }
        let reply = tokio::select! {
            biased;
            () = context.ct.cancelled() => ElicitationReply::Cancel,
            reply = self
                .calls
                .ask(&calls, &self.name, message, kind, &request.token) => reply,
        };
        Ok(match reply {
            ElicitationReply::Accept { content } if form => {
                ElicitResult::new(ElicitationAction::Accept)
                    .with_content(Value::Object(content.into_iter().collect()))
            }
            ElicitationReply::Accept { .. } => ElicitResult::new(ElicitationAction::Accept),
            ElicitationReply::Decline => ElicitResult::new(ElicitationAction::Decline),
            ElicitationReply::Cancel => ElicitResult::new(ElicitationAction::Cancel),
        })
    }
}

/// What a call whose server asked the person something fails with when its
/// connection was lost: `error`, and that it was not made again.
pub(super) fn not_repeated(server: &str, error: &CoreError) -> CoreError {
    CoreError::Tool(format!(
        "{error}. The connection to MCP server \"{server}\" ended after it had asked the user for input. Pengby did not run the tool again, as it may have done part of its work and would ask the user twice. Check what it did, and ask the user, before calling it again."
    ))
}
