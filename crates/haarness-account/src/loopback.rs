//! Loopback redirect listener for the PKCE flow (DESIGN.md §5.2, §8.1): a `tokio::net::TcpListener` on
//! `127.0.0.1:<random port>` that parses raw HTTP/1.1 request lines + headers by hand (no `hyper`),
//! answers with a static "You can close this tab" page and hands back `code` + `state`.

use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

use crate::{Error, Result};

/// The only path the listener accepts: `redirect_uri = http://127.0.0.1:{port}/callback`.
pub const CALLBACK_PATH: &str = "/callback";
/// The page's look: Pengby's palette in dark and light, with no external requests.
macro_rules! page_css {
    () => {
        ":root{color-scheme:dark;--page:#0b0e14;--surface:#161c2a;--raised:#1e2638;--text:#e8edf5;--muted:#9ba7ba;--line:#dbe8ff1a;--accent:#f59252;--danger:#f2857f}\
@media (prefers-color-scheme:light){:root{color-scheme:light;--page:#fafcff;--surface:#eaf0f8;--raised:#dee7f2;--text:#131924;--muted:#4f5b6d;--line:#1326421c;--accent:#a8420a;--danger:#b8322f}}\
*{box-sizing:border-box}html,body{margin:0}\
body{min-height:100vh;display:grid;place-items:center;padding:24px 16px;background:var(--page);color:var(--text);font:14px/1.5 -apple-system,BlinkMacSystemFont,\"Segoe UI\",Inter,Roboto,\"Helvetica Neue\",Arial,sans-serif;-webkit-font-smoothing:antialiased}\
main{width:min(380px,100%);padding:28px;border:1px solid var(--line);border-radius:20px;background:var(--surface);text-align:center}\
.mark{display:grid;place-items:center;width:44px;height:44px;margin:0 auto 18px;border-radius:12px;background:var(--raised);border:1px solid var(--line)}\
.mark svg{width:22px;height:22px}\
h1{margin:0 0 6px;font-size:19px;font-weight:600;letter-spacing:-0.012em}\
p{margin:0;color:var(--muted)}\
.reason{margin-top:16px;padding:10px 12px;border-radius:12px;border:1px solid color-mix(in srgb,var(--danger) 40%,transparent);background:color-mix(in srgb,var(--danger) 10%,transparent);color:var(--text);font-size:13px;text-align:start;overflow-wrap:anywhere}"
    };
}
/// The Pengby mark (`brand/svg/mark-mono.svg`), drawn inline.
macro_rules! mark {
    () => {
        "<div class=\"mark\"><svg viewBox=\"6 8.5 52 52\" fill=\"currentColor\" aria-hidden=\"true\"><path fill-rule=\"evenodd\" d=\"M18.2 43.2C14.7 39.4 13 34.2 13.2 28.4C13.5 17.6 21.4 10.6 32 10.6C42.6 10.6 50.5 17.6 50.8 28.4C51 34.2 49.3 39.4 45.8 43.2C39.6 46.4 24.4 46.4 18.2 43.2ZM32 25C30 20.6 23.6 19.6 19.8 23.4C16.2 27 16.6 34.2 20.4 38.4C23.6 41.8 27.8 43 32 43C36.2 43 40.4 41.8 43.6 38.4C47.4 34.2 47.8 27 44.2 23.4C40.4 19.6 34 20.6 32 25ZM22.1 30.6a2.7 2.7 0 1 0 5.4 0a2.7 2.7 0 1 0-5.4 0ZM36.5 30.6a2.7 2.7 0 1 0 5.4 0a2.7 2.7 0 1 0-5.4 0ZM28.1 33.4C28.9 31.6 30.5 30.9 32 30.9C33.5 30.9 35.1 31.6 35.9 33.4C36.2 34.1 35.7 35 34.8 35.5C33.9 36.1 32.9 36.4 32 36.4C31.1 36.4 30.1 36.1 29.2 35.5C28.3 35 27.8 34.1 28.1 33.4Z\"/><path d=\"M14.4 48.2C21.8 52.6 42.2 52.6 49.6 48.2C51.4 50.8 52.4 54 52.6 56.6C52.7 57.6 51.8 58.4 50.7 58.4L45.8 58.4C44.8 53.6 40.4 51.2 32 51.2C23.6 51.2 19.2 53.6 18.2 58.4L13.3 58.4C12.2 58.4 11.3 57.6 11.4 56.6C11.6 54 12.6 50.8 14.4 48.2ZM16.8 43.2C23.6 47.4 40.4 47.4 47.2 43.2C48.4 42.4 49.7 43.4 49.5 44.8C49.3 45.9 48.6 46.8 47.6 47.4C40.2 51.9 23.8 51.9 16.4 47.4C15.4 46.8 14.7 45.9 14.5 44.8C14.3 43.4 15.6 42.4 16.8 43.2Z\"/></svg></div>"
    };
}
/// Body of the response the browser receives after a successful sign-in.
pub const CLOSE_TAB_HTML: &str = concat!(
    "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">",
    "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">",
    "<meta name=\"color-scheme\" content=\"dark light\"><title>Signed in — Pengby</title>",
    "<style>",
    page_css!(),
    "</style></head><body><main>",
    mark!(),
    "<h1>You’re signed in</h1>",
    "<p>Return to Pengby to continue. You can close this tab.</p>",
    "</main></body></html>"
);

/// Maximum bytes of request head the parser reads before giving up.
pub const MAX_HEAD_BYTES: usize = 16 * 1024;
/// How long [`Loopback::wait_for_callback`] waits for the browser before giving up.
pub const CALLBACK_TIMEOUT: Duration = Duration::from_secs(300);
/// How long one connection may take to send its request head.
pub const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Query parameters of the successful callback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallbackParams {
    /// `hcc_…` authorization code.
    pub code: String,
    /// Echoed `state`; the listener already verified it equals the expected one.
    pub state: String,
}

/// The listener and the port to embed in `redirect_uri`.
#[derive(Debug)]
pub struct Loopback {
    pub listener: TcpListener,
    pub port: u16,
}

/// What one request head means to the listener.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Callback {
    /// A valid `/callback?code=…&state=…`.
    Accepted(CallbackParams),
    /// A request the browser sent that is not the callback (`/favicon.ico`, a probe): answer 404, keep waiting.
    Ignored(&'static str),
    /// The callback path without this sign-in's `state`, which a web page that found the port can send:
    /// answer 400 with a fixed page and keep waiting, so it can neither end the sign-in nor word its error.
    Foreign,
    /// This sign-in's callback failed (`error=…`, no code): answer 400 and give up.
    Rejected(String),
}

impl Loopback {
    /// Binds `127.0.0.1:0` (random port).
    pub async fn bind() -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        Ok(Loopback { listener, port })
    }

    /// `http://127.0.0.1:{port}/callback`.
    pub fn redirect_uri(&self) -> String {
        format!("http://127.0.0.1:{}{CALLBACK_PATH}", self.port)
    }

    /// Accepts connections until one carries this sign-in's `state` with a code (or with an `error=`,
    /// reported as [`Error::Other`]); every other request is answered and the wait goes on.
    pub async fn wait_for_callback(self, expected_state: &str) -> Result<CallbackParams> {
        let failures = AcceptFailures::default();
        tokio::time::timeout(
            CALLBACK_TIMEOUT,
            self.accept_loop(expected_state, &failures),
        )
        .await
        .map_err(|_| Error::Other(failures.explain("timed out waiting for the browser redirect")))?
    }

    async fn accept_loop(
        self,
        expected_state: &str,
        failures: &AcceptFailures,
    ) -> Result<CallbackParams> {
        let listener = &self.listener;
        answer_until_callback(move || listener.accept(), expected_state, failures).await
    }
}

/// Why a sign-in's callback listener could not take connections, for the message a sign-in that
/// timed out ends with: the last failed accept that was not one connection's own.
#[derive(Debug, Default)]
pub struct AcceptFailures {
    last: std::sync::Mutex<Option<String>>,
}

impl AcceptFailures {
    /// The last failure, if there was one.
    pub fn last(&self) -> Option<String> {
        self.last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// `message`, followed by why the port could not take connections when it could not.
    pub fn explain(&self, message: &str) -> String {
        match self.last() {
            Some(error) => format!(
                "{message}; the sign-in's port on this computer could not accept connections ({error})"
            ),
            None => message.to_owned(),
        }
    }

    fn record(&self, error: &std::io::Error) {
        let mut last = self
            .last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if last.is_none() {
            tracing::warn!(
                %error,
                "the sign-in's port on this computer could not accept a connection; still waiting"
            );
        }
        *last = Some(error.to_string());
    }

    /// The port took a connection again: an earlier failure no longer explains a timeout.
    fn clear(&self) {
        *self
            .last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }
}

/// The next connection `accept` hands over. A failed accept belongs to one connection, not to the
/// listener: a client that reset before it was accepted (`ECONNABORTED`), or a moment with no file
/// descriptor left (`EMFILE`), is skipped and the wait goes on, so it cannot end a sign-in the
/// browser has yet to return to. Other failures than a connection's own are retried after a short
/// pause, within the caller's overall timeout, and kept in `failures` (the first is logged as a
/// warning) until a connection is accepted again, so a sign-in that times out can say why.
pub async fn next_connection<F, A, S>(mut accept: F, failures: &AcceptFailures) -> S
where
    F: FnMut() -> A,
    A: Future<Output = std::io::Result<S>>,
{
    loop {
        match accept().await {
            Ok(accepted) => {
                failures.clear();
                return accepted;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::ConnectionRefused
                ) =>
            {
                tracing::debug!(%error, "a sign-in callback connection failed before it was read");
            }
            Err(error) => {
                failures.record(&error);
                tokio::time::sleep(ACCEPT_RETRY).await;
            }
        }
    }
}

/// How long a failed accept that is not one connection's own waits before the next one.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

async fn answer_until_callback<F, A>(
    mut accept: F,
    expected_state: &str,
    failures: &AcceptFailures,
) -> Result<CallbackParams>
where
    F: FnMut() -> A,
    A: Future<Output = std::io::Result<(TcpStream, std::net::SocketAddr)>>,
{
    // Each connection is read in a task of its own while the listener keeps accepting, so idle
    // ones (a browser's spare socket, a page's preconnect) never hold up the real return.
    let mut connections = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            (mut stream, peer) = next_connection(&mut accept, failures) => {
                if !peer.ip().is_loopback() {
                    let _ = stream.shutdown().await;
                    continue;
                }
                connections.spawn(answer(stream, expected_state.to_owned()));
            }
            // Every finished connection is taken, so one that ended the sign-in is never left
            // behind one that did not (a pattern that fails disables its branch for the rest
            // of the `select!`).
            Some(joined) = connections.join_next(), if !connections.is_empty() => {
                if let Ok(Some(outcome)) = joined {
                    return outcome;
                }
            }
        }
    }
}

/// Reads one connection and answers it; `Some` when it ends the sign-in. A browser that closes the
/// tab early loses only its page.
async fn answer(mut stream: TcpStream, expected_state: String) -> Option<Result<CallbackParams>> {
    let Ok(Ok(head)) = tokio::time::timeout(READ_TIMEOUT, read_head(&mut stream)).await else {
        let _ = stream.shutdown().await;
        return None;
    };
    match classify(&head, &expected_state) {
        Callback::Accepted(params) => {
            let _ = respond(&mut stream, "200 OK", CLOSE_TAB_HTML).await;
            Some(Ok(params))
        }
        Callback::Ignored(_) => {
            let _ = respond(&mut stream, "404 Not Found", "not found").await;
            None
        }
        Callback::Foreign => {
            let page = error_page("This is not the sign-in Pengby started.");
            let _ = respond(&mut stream, "400 Bad Request", &page).await;
            None
        }
        Callback::Rejected(reason) => {
            let _ = respond(&mut stream, "400 Bad Request", &error_page(&reason)).await;
            Some(Err(Error::Other(reason)))
        }
    }
}

/// Sorts one raw HTTP/1.1 request head (`GET /callback?code=…&state=… HTTP/1.1\r\nHost: …\r\n\r\n`).
/// Any method but GET or any path but [`CALLBACK_PATH`] is ignored, and a `state` that is missing or
/// differs from `expected_state` is foreign; with this sign-in's state, `error=<code>` or a missing
/// `code` rejects the sign-in.
fn classify(head: &str, expected_state: &str) -> Callback {
    let Some(request_line) = head.split("\r\n").next().filter(|line| !line.is_empty()) else {
        return Callback::Ignored("empty request");
    };
    let mut parts = request_line.split(' ');
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return Callback::Ignored("malformed request line");
    };
    if method != "GET" {
        return Callback::Ignored("only GET is answered");
    }
    // The request target is origin-form ("/callback?…"); resolve it against a dummy authority to split it.
    let Ok(url) = url::Url::options()
        .base_url(Some(
            &url::Url::parse("http://127.0.0.1/").expect("static base url"),
        ))
        .parse(target)
    else {
        return Callback::Ignored("unparseable request target");
    };
    if url.path() != CALLBACK_PATH {
        return Callback::Ignored("not the callback path");
    }

    let mut code = None;
    let mut state = None;
    let mut error = None;
    let mut description = None;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "code" => code = Some(value.into_owned()),
            "state" => state = Some(value.into_owned()),
            "error" => error = Some(value.into_owned()),
            "error_description" => description = Some(value.into_owned()),
            _ => {}
        }
    }

    let Some(state) = state.filter(|state| state == expected_state) else {
        return Callback::Foreign;
    };
    if let Some(error) = error {
        let detail = description.map_or_else(String::new, |text| format!(": {text}"));
        return Callback::Rejected(format!("authorization failed ({error}){detail}"));
    }
    let Some(code) = code.filter(|code| !code.is_empty()) else {
        return Callback::Rejected("the redirect carried no code".to_owned());
    };
    Callback::Accepted(CallbackParams { code, state })
}

/// Reads up to [`MAX_HEAD_BYTES`] until the end of the request head (`\r\n\r\n`).
async fn read_head(stream: &mut TcpStream) -> std::io::Result<String> {
    let mut buffer = Vec::with_capacity(1024);
    let mut chunk = [0_u8; 1024];
    loop {
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(end) = find_head_end(&buffer) {
            buffer.truncate(end);
            break;
        }
        if buffer.len() >= MAX_HEAD_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "request head is too large",
            ));
        }
    }
    Ok(String::from_utf8_lossy(&buffer).into_owned())
}

fn find_head_end(buffer: &[u8]) -> Option<usize> {
    buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|start| start + 2)
}

async fn respond(stream: &mut TcpStream, status: &str, body: &str) -> Result<()> {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await?;
    stream.flush().await?;
    let _ = stream.shutdown().await;
    Ok(())
}

fn error_page(reason: &str) -> String {
    // The stylesheet has braces, so this is assembled rather than `format!`ted.
    let mut page = String::from(concat!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">",
        "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">",
        "<meta name=\"color-scheme\" content=\"dark light\"><title>Sign-in did not finish — Pengby</title>",
        "<style>",
        page_css!(),
        "</style></head><body><main>",
        mark!(),
        "<h1>Sign-in did not finish</h1>",
        "<p>Close this tab and try again from Pengby.</p>",
        "<p class=\"reason\">"
    ));
    page.push_str(&reason.replace('&', "&amp;").replace('<', "&lt;"));
    page.push_str("</p></main></body></html>");
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(target: &str) -> String {
        format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:1234\r\nUser-Agent: test\r\n")
    }

    #[test]
    fn result_pages_are_branded_and_escape_the_reason() {
        assert!(CLOSE_TAB_HTML.contains("<h1>You’re signed in</h1>"));
        assert!(CLOSE_TAB_HTML.contains("prefers-color-scheme:light"));
        let page = error_page("denied <script>&");
        assert!(page.contains("<h1>Sign-in did not finish</h1>"));
        assert!(page.contains("denied &lt;script>&amp;"));
        assert!(!page.contains("<script>"));
    }

    #[test]
    fn accepts_the_callback() {
        assert_eq!(
            classify(&head("/callback?code=hcc_abc&state=st-1"), "st-1"),
            Callback::Accepted(CallbackParams {
                code: "hcc_abc".to_owned(),
                state: "st-1".to_owned()
            })
        );
    }

    #[test]
    fn rejects_this_sign_ins_missing_code_and_errors() {
        for (target, needle) in [
            ("/callback?state=st-1", "no code"),
            (
                "/callback?error=access_denied&error_description=user%20said%20no&state=st-1",
                "access_denied",
            ),
        ] {
            let Callback::Rejected(error) = classify(&head(target), "st-1") else {
                panic!("{target} was not rejected");
            };
            assert!(error.contains(needle), "{target}: {error}");
        }
    }

    /// A web page that finds the port can send the callback path, but not this sign-in's state.
    #[test]
    fn a_callback_without_this_sign_ins_state_is_foreign() {
        for target in [
            "/callback?code=hcc_abc&state=other",
            "/callback?code=hcc_abc",
            "/callback?error=access_denied&error_description=PAGE_TEXT",
            "/callback?error=access_denied&state=other",
        ] {
            assert_eq!(
                classify(&head(target), "st-1"),
                Callback::Foreign,
                "{target}"
            );
        }
    }

    /// Foreign requests and probes are answered while the listener keeps waiting for the real return.
    #[tokio::test]
    async fn the_listener_waits_past_foreign_requests() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let loopback = Loopback::bind().await.unwrap();
        let port = loopback.port;
        let waiting = tokio::spawn(loopback.wait_for_callback("st-1"));
        let send = |target: &'static str| async move {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            stream
                .write_all(format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").as_bytes())
                .await
                .unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).await.unwrap();
            response
        };
        let response = send("/callback?error=access_denied&error_description=PAGE_TEXT").await;
        assert!(response.starts_with("HTTP/1.1 400"), "{response}");
        assert!(!response.contains("PAGE_TEXT"), "{response}");
        assert!(send("/favicon.ico").await.starts_with("HTTP/1.1 404"));
        assert!(!waiting.is_finished());
        assert!(
            send("/callback?code=hcc_abc&state=st-1")
                .await
                .starts_with("HTTP/1.1 200")
        );
        assert_eq!(waiting.await.unwrap().unwrap().code, "hcc_abc");
    }

    #[test]
    fn ignores_other_requests() {
        for target in ["/favicon.ico", "/callback/../x", "/"] {
            assert!(
                matches!(classify(&head(target), "st-1"), Callback::Ignored(_)),
                "{target}"
            );
        }
        assert!(matches!(
            classify("POST /callback?code=a&state=st-1 HTTP/1.1\r\n", "st-1"),
            Callback::Ignored(reason) if reason.contains("only GET")
        ));
        assert!(matches!(classify("", "st-1"), Callback::Ignored(_)));
    }

    /// An idle connection (a browser's spare socket, a page's preconnect) does not hold up the
    /// real return for its read timeout.
    #[tokio::test]
    async fn idle_connections_do_not_delay_the_callback() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let loopback = Loopback::bind().await.unwrap();
        let port = loopback.port;
        let waiting = tokio::spawn(loopback.wait_for_callback("st-1"));
        let _idle = [
            TcpStream::connect(("127.0.0.1", port)).await.unwrap(),
            TcpStream::connect(("127.0.0.1", port)).await.unwrap(),
        ];
        tokio::time::sleep(Duration::from_millis(50)).await;
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        stream
            .write_all(b"GET /callback?code=hcc_abc&state=st-1 HTTP/1.1\r\nHost: x\r\n\r\n")
            .await
            .unwrap();
        let mut response = String::new();
        tokio::time::timeout(Duration::from_secs(3), stream.read_to_string(&mut response))
            .await
            .expect("answered while idle connections wait")
            .unwrap();
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        let params = tokio::time::timeout(Duration::from_secs(3), waiting)
            .await
            .expect("the sign-in ends while idle connections wait")
            .unwrap()
            .unwrap();
        assert_eq!(params.code, "hcc_abc");
    }

    /// Two connections that end without the callback, finishing together, leave the real return
    /// to be taken at once rather than when some later connection arrives.
    #[tokio::test]
    async fn the_callback_is_taken_after_connections_that_ended_without_one() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let loopback = Loopback::bind().await.unwrap();
        let port = loopback.port;
        let waiting = tokio::spawn(loopback.wait_for_callback("st-1"));
        let mut probes = [
            TcpStream::connect(("127.0.0.1", port)).await.unwrap(),
            TcpStream::connect(("127.0.0.1", port)).await.unwrap(),
        ];
        tokio::time::sleep(Duration::from_millis(50)).await;
        for probe in &mut probes {
            probe
                .write_all(b"GET /favicon.ico HTTP/1.1\r\nHost: x\r\n\r\n")
                .await
                .unwrap();
        }
        for probe in &mut probes {
            let mut response = String::new();
            probe.read_to_string(&mut response).await.unwrap();
            assert!(response.starts_with("HTTP/1.1 404"), "{response}");
        }
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        stream
            .write_all(b"GET /callback?code=hcc_abc&state=st-1 HTTP/1.1\r\nHost: x\r\n\r\n")
            .await
            .unwrap();
        let params = tokio::time::timeout(Duration::from_secs(3), waiting)
            .await
            .expect("the callback is taken without waiting for another connection")
            .unwrap()
            .unwrap();
        assert_eq!(params.code, "hcc_abc");
    }

    /// A connection that failed before it was accepted (reset by its client, or no file descriptor
    /// left for it) does not end the sign-in: the browser's return is still taken.
    #[tokio::test]
    async fn a_failed_accept_does_not_end_the_sign_in() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let loopback = Loopback::bind().await.unwrap();
        let port = loopback.port;
        let listener = &loopback.listener;
        let mut failures = vec![
            std::io::Error::other("Too many open files"),
            std::io::Error::from(std::io::ErrorKind::ConnectionAborted),
        ];
        let accept = move || {
            let failure = failures.pop();
            async move {
                match failure {
                    Some(error) => Err(error),
                    None => listener.accept().await,
                }
            }
        };
        let failures = AcceptFailures::default();
        let browser = async {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            stream
                .write_all(b"GET /callback?code=hcc_abc&state=st-1 HTTP/1.1\r\nHost: x\r\n\r\n")
                .await
                .unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).await.unwrap();
            response
        };
        let (params, response) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(answer_until_callback(accept, "st-1", &failures), browser)
        })
        .await
        .expect("the browser's return is taken after the failed accepts");
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert_eq!(params.unwrap().code, "hcc_abc");
    }

    /// A listener that cannot take connections at all still waits out the sign-in, and the sign-in
    /// that times out says why; a client that reset its own connection is not the reason.
    #[tokio::test]
    async fn a_sign_in_that_times_out_names_why_its_port_took_no_connection() {
        let failures = AcceptFailures::default();
        let mut aborted = true;
        let accept = move || {
            let error = if std::mem::take(&mut aborted) {
                std::io::Error::from(std::io::ErrorKind::ConnectionAborted)
            } else {
                std::io::Error::other("Too many open files")
            };
            async move { Err::<(TcpStream, std::net::SocketAddr), _>(error) }
        };
        let waited = tokio::time::timeout(
            Duration::from_millis(300),
            answer_until_callback(accept, "st-1", &failures),
        )
        .await;
        assert!(waited.is_err(), "the sign-in keeps waiting");
        assert_eq!(
            failures.explain("timed out waiting for the browser redirect"),
            "timed out waiting for the browser redirect; the sign-in's port on this computer could \
             not accept connections (Too many open files)"
        );
        assert_eq!(
            AcceptFailures::default().explain("timed out waiting for the browser redirect"),
            "timed out waiting for the browser redirect"
        );
    }

    /// A port that took connections again after a failure is not blamed for a sign-in the
    /// browser never came back to.
    #[tokio::test]
    async fn a_port_that_accepts_again_is_not_blamed_for_a_timeout() {
        let failures = AcceptFailures::default();
        let mut results = vec![Ok(7), Err(std::io::Error::other("Too many open files"))];
        let accepted = next_connection(
            move || {
                let result = results.pop().unwrap();
                async move { result }
            },
            &failures,
        )
        .await;
        assert_eq!(accepted, 7);
        assert_eq!(failures.last(), None);
        assert_eq!(
            failures.explain("timed out waiting for the browser redirect"),
            "timed out waiting for the browser redirect"
        );
    }

    #[test]
    fn head_end_is_the_blank_line() {
        assert_eq!(find_head_end(b"GET / HTTP/1.1\r\n\r\nbody"), Some(16));
        assert_eq!(find_head_end(b"GET / HTTP/1.1\r\n"), None);
    }
}
