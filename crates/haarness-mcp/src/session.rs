//! Streamable HTTP servers that forget their sessions.
//!
//! A server that restarted, or ended a session, no longer knows the session
//! its client names. MCP has it answer 404, which rmcp takes for an expired
//! session: it opens a new session once and sends the request again. Servers
//! built on the TypeScript SDK's examples answer 400 instead: with a JSON-RPC
//! error that names no request (`Bad Request: No valid session ID
//! provided`), which rmcp let go since it answers no request it waits for,
//! so a tool call waited until the person stopped it; or with the same kind
//! of sentence as text (`Bad Request: Server not initialized`), which failed
//! every request until the server was reconnected by hand. [`SessionClient`]
//! reads both as the expired session they mean.
//!
//! The requests themselves go through [`PacedClient`], which gives each one
//! a deadline and keeps to the time a busy server names in `Retry-After`.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use futures::StreamExt as _;
use http::{HeaderName, HeaderValue, StatusCode, header};
use rmcp::{
    model::{ClientJsonRpcMessage, ClientRequest, RequestId, ServerJsonRpcMessage},
    transport::{
        common::client_side_sse::BoxedSseResponse,
        streamable_http_client::{
            AuthRequiredError, InsufficientScopeError, StreamableHttpClient, StreamableHttpError,
            StreamableHttpPostResponse,
        },
    },
};
use sse_stream::{Sse, SseStream};

use crate::{
    elicitation::Calls,
    pace::{Pause, WORTH_WAITING, describe_wait},
};

/// The HTTP client of a Streamable HTTP connection, which reads a server's
/// refusal of a session it forgot as rmcp's expired session, and an error
/// that names no request as the answer to the request it came back to.
#[derive(Clone)]
pub(super) struct SessionClient<C> {
    pub http: C,
    pub calls: Arc<Calls>,
}

impl<C> SessionClient<C> {
    /// `answer`, unless it would have rmcp send the call `request` a second
    /// time although the server already asked the person something for it.
    fn once<E: std::error::Error + Send + Sync + 'static>(
        &self,
        request: Option<&RequestId>,
        answer: Result<StreamableHttpPostResponse, StreamableHttpError<E>>,
    ) -> Result<StreamableHttpPostResponse, StreamableHttpError<E>> {
        match answer {
            Err(StreamableHttpError::SessionExpired)
                if request.is_some_and(|id| self.calls.asked(id)) =>
            {
                Err(StreamableHttpError::UnexpectedServerResponse(
                    "the server disconnected: it no longer knows its session".into(),
                ))
            }
            answer => answer,
        }
    }
}

impl<C: StreamableHttpClient + Sync> StreamableHttpClient for SessionClient<C> {
    type Error = C::Error;

    async fn post_message(
        &self,
        uri: Arc<str>,
        message: ClientJsonRpcMessage,
        session_id: Option<Arc<str>>,
        auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<StreamableHttpPostResponse, StreamableHttpError<Self::Error>> {
        let request = request_id(&message);
        let named = session_id.is_some();
        let answer = self
            .http
            .post_message(uri, message, session_id, auth_header, custom_headers)
            .await;
        self.once(request.as_ref(), read(answer, request.clone(), named))
    }

    async fn post_message_with_max_sse_event_size(
        &self,
        uri: Arc<str>,
        message: ClientJsonRpcMessage,
        session_id: Option<Arc<str>>,
        auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
        max_sse_event_size: usize,
    ) -> Result<StreamableHttpPostResponse, StreamableHttpError<Self::Error>> {
        let request = request_id(&message);
        let named = session_id.is_some();
        let answer = self
            .http
            .post_message_with_max_sse_event_size(
                uri,
                message,
                session_id,
                auth_header,
                custom_headers,
                max_sse_event_size,
            )
            .await;
        self.once(request.as_ref(), read(answer, request.clone(), named))
    }

    async fn delete_session(
        &self,
        uri: Arc<str>,
        session_id: Arc<str>,
        auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<(), StreamableHttpError<Self::Error>> {
        self.http
            .delete_session(uri, session_id, auth_header, custom_headers)
            .await
    }

    async fn get_stream(
        &self,
        uri: Arc<str>,
        session_id: Option<Arc<str>>,
        last_event_id: Option<String>,
        auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<BoxedSseResponse, StreamableHttpError<Self::Error>> {
        self.http
            .get_stream(uri, session_id, last_event_id, auth_header, custom_headers)
            .await
    }

    async fn get_stream_with_max_sse_event_size(
        &self,
        uri: Arc<str>,
        session_id: Option<Arc<str>>,
        last_event_id: Option<String>,
        auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
        max_sse_event_size: usize,
    ) -> Result<BoxedSseResponse, StreamableHttpError<Self::Error>> {
        self.http
            .get_stream_with_max_sse_event_size(
                uri,
                session_id,
                last_event_id,
                auth_header,
                custom_headers,
                max_sse_event_size,
            )
            .await
    }
}

fn request_id(message: &ClientJsonRpcMessage) -> Option<RequestId> {
    match message {
        ClientJsonRpcMessage::Request(request) => Some(request.id.clone()),
        _ => None,
    }
}

/// The server's `answer` to the request `request` (none for a notification
/// or a response), sent with a session id when `named`. A refusal that is
/// about the session or about the server not being initialized means the
/// server forgot the session, when its transport turned the request away
/// before running it: JSON that names no request with one of the codes the
/// SDKs' transports refuse a session with ([`TRANSPORT_REFUSALS`]; the HTTP
/// status does not reach this far), or a 400's text. rmcp may then open a new
/// session and send the request again. Without a session id the request was
/// the first of one, and such a refusal stays what it is. Any other error
/// that names no request is this request's, a tool's own failure that
/// mentions a session included: a server that cannot read a request's id
/// answers it without one.
fn read<E: std::error::Error + Send + Sync + 'static>(
    answer: Result<StreamableHttpPostResponse, StreamableHttpError<E>>,
    request: Option<RequestId>,
    named: bool,
) -> Result<StreamableHttpPostResponse, StreamableHttpError<E>> {
    match answer {
        Ok(StreamableHttpPostResponse::Json(ServerJsonRpcMessage::Error(mut error), session))
            if error.id.is_none() =>
        {
            if named
                && TRANSPORT_REFUSALS.contains(&error.error.code.0)
                && forgotten(&error.error.message)
            {
                return Err(StreamableHttpError::SessionExpired);
            }
            error.id = request;
            Ok(StreamableHttpPostResponse::Json(
                ServerJsonRpcMessage::Error(error),
                session,
            ))
        }
        Err(StreamableHttpError::UnexpectedServerResponse(text))
            if named && text.strip_prefix("HTTP 400 ").is_some_and(forgotten) =>
        {
            Err(StreamableHttpError::SessionExpired)
        }
        answer => answer,
    }
}

/// The most one event of a server's stream may hold, unless the caller says
/// otherwise.
const EVENT_LIMIT: usize = 16 * 1024 * 1024;
const EVENTS: &str = "text/event-stream";
const JSON: &str = "application/json";
const SESSION: &str = "mcp-session-id";
const LAST_EVENT: &str = "last-event-id";

type Refused = StreamableHttpError<reqwest::Error>;

/// The HTTP of a Streamable HTTP connection. rmcp's own client gives a
/// request no deadline and drops the headers of a refusal, which cost
/// Pengby two things. rmcp sends one message at a time and waits for each
/// answer's head: a server that answers a call only once its tool is done,
/// and never is, held up every later message, the one that cancels the call
/// included. And a server that answers 429 or 503 says in `Retry-After` when
/// to come back, which nobody could then read.
#[derive(Clone)]
pub(super) struct PacedClient {
    http: reqwest::Client,
    pause: Pause,
    limits: Limits,
    /// The calls in flight, whose time stands still while the person is asked.
    calls: Arc<Calls>,
    /// Set once the server's own stream sent an event past the limit: the
    /// stream is not opened again, since it would send that event again.
    flooded: Arc<AtomicBool>,
}

/// How long a request waits for its answer to begin.
#[derive(Clone, Copy)]
pub(super) struct Limits {
    /// A tool call.
    pub call: Duration,
    /// Any other message.
    pub other: Duration,
}

impl PacedClient {
    pub fn new(http: reqwest::Client, pause: Pause, limits: Limits, calls: Arc<Calls>) -> Self {
        Self {
            http,
            pause,
            limits,
            calls,
            flooded: Arc::default(),
        }
    }

    /// Waits out what is left of a pause the server asked for when that is
    /// short; otherwise the request fails now, saying when to try again.
    async fn hold(&self) -> Result<(), Refused> {
        let Some(left) = self.pause.left() else {
            return Ok(());
        };
        if left <= WORTH_WAITING {
            tokio::time::sleep(left).await;
            return Ok(());
        }
        Err(StreamableHttpError::UnexpectedServerResponse(
            format!(
                "the server is busy and asked for no requests for another {}",
                describe_wait(left)
            )
            .into(),
        ))
    }

    async fn post(
        &self,
        uri: &str,
        message: &ClientJsonRpcMessage,
        session: Option<Arc<str>>,
        token: Option<String>,
        headers: HashMap<HeaderName, HeaderValue>,
        event_limit: usize,
    ) -> Result<StreamableHttpPostResponse, Refused> {
        let named = session.is_some();
        let response = Self::request(self.http.post(uri), session, token, headers)?
            .json(message)
            .send()
            .await?;
        let status = response.status();
        self.pause.note(status, response.headers());
        if let Some(refusal) = sign_in_refusal(&response) {
            return Err(refusal);
        }
        if matches!(status, StatusCode::ACCEPTED | StatusCode::NO_CONTENT) {
            return Ok(StreamableHttpPostResponse::Accepted);
        }
        if status == StatusCode::NOT_FOUND && named {
            return Err(StreamableHttpError::SessionExpired);
        }
        let kind = content_type(&response);
        let given = response
            .headers()
            .get(SESSION)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        if !status.is_success() {
            let body = response
                .text()
                .await
                .unwrap_or_else(|_| "(its text could not be read)".into());
            // A JSON-RPC error is the answer to the request, whatever the
            // status it came with.
            if is(kind.as_deref(), JSON)
                && let Ok(error @ ServerJsonRpcMessage::Error(_)) =
                    serde_json::from_str::<ServerJsonRpcMessage>(&body)
            {
                return Ok(StreamableHttpPostResponse::Json(error, given));
            }
            return Err(StreamableHttpError::UnexpectedServerResponse(
                format!("HTTP {status}: {body}").into(),
            ));
        }
        let request = request_id(message);
        // A notification needs no answer: servers that send an empty or
        // unreadable 200 for one took it.
        if request.is_none() && response.content_length() == Some(0) {
            return Ok(StreamableHttpPostResponse::Accepted);
        }
        if is(kind.as_deref(), EVENTS) {
            return Ok(StreamableHttpPostResponse::Sse(
                events(response, event_limit, Overflow::Answers(request)),
                given,
            ));
        }
        if is(kind.as_deref(), JSON) {
            return Ok(match response.json::<ServerJsonRpcMessage>().await {
                Ok(message) => StreamableHttpPostResponse::Json(message, given),
                Err(error) if error.is_decode() => {
                    tracing::warn!("an MCP server answered with JSON that is no MCP message");
                    StreamableHttpPostResponse::Accepted
                }
                Err(error) => return Err(error.into()),
            });
        }
        Err(StreamableHttpError::UnexpectedContentType(kind))
    }

    /// `request` with what every request to the server carries. The
    /// connection sets some headers itself; a setting may not replace them.
    fn request(
        request: reqwest::RequestBuilder,
        session: Option<Arc<str>>,
        token: Option<String>,
        headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<reqwest::RequestBuilder, Refused> {
        let mut request = request.header(header::ACCEPT, format!("{EVENTS}, {JSON}"));
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        for (name, value) in headers {
            if name == header::ACCEPT || name == SESSION || name == LAST_EVENT {
                return Err(StreamableHttpError::ReservedHeaderConflict(
                    name.to_string(),
                ));
            }
            request = request.header(name, value);
        }
        if let Some(session) = session {
            request = request.header(SESSION, session.as_ref());
        }
        Ok(request)
    }
}

impl StreamableHttpClient for PacedClient {
    type Error = reqwest::Error;

    async fn post_message(
        &self,
        uri: Arc<str>,
        message: ClientJsonRpcMessage,
        session_id: Option<Arc<str>>,
        auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<StreamableHttpPostResponse, Refused> {
        self.post_message_with_max_sse_event_size(
            uri,
            message,
            session_id,
            auth_header,
            custom_headers,
            EVENT_LIMIT,
        )
        .await
    }

    async fn post_message_with_max_sse_event_size(
        &self,
        uri: Arc<str>,
        message: ClientJsonRpcMessage,
        session_id: Option<Arc<str>>,
        auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
        max_sse_event_size: usize,
    ) -> Result<StreamableHttpPostResponse, Refused> {
        let mut call = None;
        if let ClientJsonRpcMessage::Request(request) = &message {
            self.hold().await?;
            if matches!(&request.request, ClientRequest::CallToolRequest(_)) {
                call = Some(request.id.clone());
            }
        }
        // An answer to the server, or word that a call is over, goes out
        // all the same.
        let time_is_up = async {
            match &call {
                Some(call) => self.calls.past(call, self.limits.call).await,
                None => tokio::time::sleep(self.limits.other).await,
            }
        };
        let post = self.post(
            &uri,
            &message,
            session_id,
            auth_header,
            custom_headers,
            max_sse_event_size,
        );
        tokio::select! {
            biased;
            answer = post => answer,
            () = time_is_up => Err(StreamableHttpError::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "the server did not answer in time",
            ))),
        }
    }

    async fn delete_session(
        &self,
        uri: Arc<str>,
        session_id: Arc<str>,
        auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<(), Refused> {
        self.http
            .delete_session(uri, session_id, auth_header, custom_headers)
            .await
    }

    async fn get_stream(
        &self,
        uri: Arc<str>,
        session_id: Option<Arc<str>>,
        last_event_id: Option<String>,
        auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<BoxedSseResponse, Refused> {
        self.get_stream_with_max_sse_event_size(
            uri,
            session_id,
            last_event_id,
            auth_header,
            custom_headers,
            EVENT_LIMIT,
        )
        .await
    }

    async fn get_stream_with_max_sse_event_size(
        &self,
        uri: Arc<str>,
        session_id: Option<Arc<str>>,
        last_event_id: Option<String>,
        auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
        max_sse_event_size: usize,
    ) -> Result<BoxedSseResponse, Refused> {
        if self.flooded.load(Ordering::Acquire) {
            return Err(StreamableHttpError::UnexpectedServerResponse(
                "the server's stream sent an event past the size limit".into(),
            ));
        }
        // A stream is opened from a task of its own, which holds up nothing
        // else: it waits however long the server asked.
        if let Some(left) = self.pause.left() {
            tokio::time::sleep(left).await;
        }
        let mut request = Self::request(
            self.http.get(uri.as_ref()),
            session_id,
            auth_header,
            custom_headers,
        )?;
        if let Some(last) = last_event_id {
            request = request.header(LAST_EVENT, last);
        }
        let response = request.send().await?;
        let status = response.status();
        if status == StatusCode::METHOD_NOT_ALLOWED {
            return Err(StreamableHttpError::ServerDoesNotSupportSse);
        }
        // Only a time the server names is kept here. A server that merely
        // cannot open streams must not have its calls held up for it; rmcp
        // asks for the stream less and less often by itself.
        if response.headers().contains_key(header::RETRY_AFTER) {
            self.pause.note(status, response.headers());
        }
        if let Some(refusal) = sign_in_refusal(&response) {
            return Err(refusal);
        }
        let response = response.error_for_status()?;
        let kind = content_type(&response);
        if !is(kind.as_deref(), EVENTS) && !is(kind.as_deref(), JSON) {
            return Err(StreamableHttpError::UnexpectedContentType(kind));
        }
        Ok(events(
            response,
            max_sse_event_size,
            Overflow::Ends(self.flooded.clone()),
        ))
    }
}

/// A 401 or 403 with the challenge rmcp signs in by, when `response` is one.
fn sign_in_refusal(response: &reqwest::Response) -> Option<Refused> {
    let status = response.status();
    if !matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        return None;
    }
    let challenge = response.headers().get(header::WWW_AUTHENTICATE)?;
    let Ok(challenge) = challenge.to_str().map(str::to_owned) else {
        return Some(StreamableHttpError::UnexpectedServerResponse(
            format!("HTTP {status} with a sign-in challenge that is not text").into(),
        ));
    };
    Some(if status == StatusCode::UNAUTHORIZED {
        StreamableHttpError::AuthRequired(AuthRequiredError::new(challenge))
    } else {
        StreamableHttpError::InsufficientScope(InsufficientScopeError::new(challenge, None))
    })
}

fn content_type(response: &reqwest::Response) -> Option<String> {
    response
        .headers()
        .get(header::CONTENT_TYPE)
        .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
}

fn is(kind: Option<&str>, expected: &str) -> bool {
    kind.is_some_and(|kind| {
        kind.get(..expected.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(expected))
    })
}

/// What an event past the size limit comes to.
enum Overflow {
    /// It answered a request: the request fails, saying so.
    Answers(Option<RequestId>),
    /// It came on the server's own stream, which ends for good.
    Ends(Arc<AtomicBool>),
}

/// The events of `response`, none larger than `limit` bytes, so a server
/// that never ends one cannot fill memory.
fn events(response: reqwest::Response, limit: usize, overflow: Overflow) -> BoxedSseResponse {
    let passed = Arc::new(AtomicBool::new(false));
    let mark = passed.clone();
    let mut size = EventSize::default();
    let chunks = response.bytes_stream().map(move |chunk| {
        let chunk = chunk.map_err(std::io::Error::other)?;
        if size.add(&chunk) > limit {
            mark.store(true, Ordering::Release);
            return Err(std::io::Error::other("an event passed the size limit"));
        }
        Ok(chunk)
    });
    SseStream::from_bytes_stream(chunks)
        .map(move |event| {
            if event.is_ok() || !passed.load(Ordering::Acquire) {
                return event;
            }
            match &overflow {
                Overflow::Answers(Some(request)) => Ok(Sse::default().data(
                    serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": request,
                        "error": {
                            "code": -32603,
                            "message": format!(
                                "the server's answer was larger than {} MB",
                                limit / 1024 / 1024
                            ),
                        },
                    })
                    .to_string(),
                )),
                Overflow::Answers(None) => event,
                Overflow::Ends(flooded) => {
                    flooded.store(true, Ordering::Release);
                    event
                }
            }
        })
        .boxed()
}

/// How large the event being read is, fed chunk by chunk: a blank line ends
/// one.
#[derive(Default)]
struct EventSize {
    event: usize,
    line: usize,
}

impl EventSize {
    /// The largest size an event had while `chunk` was read.
    fn add(&mut self, chunk: &[u8]) -> usize {
        let mut largest = 0;
        for byte in chunk {
            match byte {
                b'\r' => {}
                b'\n' if self.line == 0 => self.event = 0,
                b'\n' => {
                    self.event += self.line + 1;
                    self.line = 0;
                }
                _ => self.line += 1,
            }
            largest = largest.max(self.event + self.line);
        }
        largest
    }
}

/// The JSON-RPC codes of a refusal by the server's transport, before the
/// request reached the server: -32000 for a request it cannot serve (no
/// valid session, not initialized), -32001 for a session it does not know.
const TRANSPORT_REFUSALS: [i32; 2] = [-32000, -32001];

/// Whether a refusal says the server does not know the session or was
/// never initialized for it.
fn forgotten(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    message.contains("session") || message.contains("not initialized")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::model::{ErrorCode, ErrorData, JsonRpcError, JsonRpcVersion2_0, NumberOrString};

    type Answer = Result<StreamableHttpPostResponse, StreamableHttpError<std::io::Error>>;

    fn refusal(message: &'static str, id: Option<RequestId>) -> StreamableHttpPostResponse {
        failure(-32000, message, id)
    }

    fn failure(
        code: i32,
        message: &'static str,
        id: Option<RequestId>,
    ) -> StreamableHttpPostResponse {
        StreamableHttpPostResponse::Json(
            ServerJsonRpcMessage::Error(JsonRpcError {
                jsonrpc: JsonRpcVersion2_0,
                id,
                error: ErrorData::new(ErrorCode(code), message, None),
            }),
            None,
        )
    }

    fn expired(answer: &Answer) -> bool {
        matches!(answer, Err(StreamableHttpError::SessionExpired))
    }

    /// The request an error answer names as the one it answers.
    fn answering(answer: &Answer) -> Option<RequestId> {
        match answer {
            Ok(StreamableHttpPostResponse::Json(ServerJsonRpcMessage::Error(error), _)) => {
                error.id.clone()
            }
            other => panic!("not an error answer: {other:?}"),
        }
    }

    #[test]
    fn an_event_s_size_counts_its_lines_until_a_blank_one() {
        let mut size = EventSize::default();
        assert_eq!(size.add(b"data: ab"), 8);
        assert_eq!(size.add(b"cd\ndata: e"), 18);
        // Ended by a blank line, with or without carriage returns.
        assert_eq!(size.add(b"\r\n\r\n"), 19);
        assert_eq!(size.add(b"id: 1\n\n"), 6);
        assert_eq!(size.add(b"x"), 1);
    }

    #[test]
    fn a_refused_session_reads_as_expired_only_when_the_request_named_one() {
        let id = RequestId::from(NumberOrString::Number(7));
        let forgot = "Bad Request: No valid session ID provided";
        assert!(expired(&read(
            Ok(refusal(forgot, None)),
            Some(id.clone()),
            true
        )));
        let text = || {
            Err(StreamableHttpError::UnexpectedServerResponse(
                "HTTP 400 Bad Request: Bad Request: Server not initialized".into(),
            ))
        };
        assert!(expired(&read(text(), Some(id.clone()), true)));
        // The first request of a session: what it is refused for stays.
        assert_eq!(
            answering(&read(Ok(refusal(forgot, None)), Some(id.clone()), false)),
            Some(id.clone())
        );
        assert!(!expired(&read(text(), Some(id.clone()), false)));
        // A 500 about a session is the server failing, not forgetting.
        let failed: Answer = Err(StreamableHttpError::UnexpectedServerResponse(
            "HTTP 500 Internal Server Error: session store unavailable".into(),
        ));
        assert!(!expired(&read(failed, Some(id.clone()), true)));
        // A tool's own failure that mentions a session is no refusal of
        // the session: it answers this request, which is not sent again.
        let answer = read(
            Ok(failure(-32603, "database session timed out", None)),
            Some(id.clone()),
            true,
        );
        assert_eq!(answering(&answer), Some(id.clone()));
        assert!(!expired(&read(
            Ok(failure(-32001, "Session not found", None)),
            Some(id.clone()),
            false
        )));
        assert!(expired(&read(
            Ok(failure(-32001, "Session not found", None)),
            Some(id.clone()),
            true
        )));
        // Any other refusal that names no request answers this one.
        assert_eq!(
            answering(&read(
                Ok(refusal("Invalid params: city is required", None)),
                Some(id.clone()),
                true
            )),
            Some(id.clone())
        );
        // One that names a request is left as it is.
        let other = RequestId::from(NumberOrString::Number(3));
        assert_eq!(
            answering(&read(
                Ok(refusal("Invalid params", Some(other.clone()))),
                Some(id),
                true
            )),
            Some(other)
        );
    }
}
