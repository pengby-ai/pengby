//! What servers ask the person for, over real connections.
use super::*;
use haarness_core::ElicitationRequest;
use haarness_protocol::{ElicitationInput, ElicitationKind, ElicitationReply, ThreadId};
use serde_json::json;

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/asks.py");

/// A person who answers each request of a chat's calls as told, after a while.
struct Person {
    chat: ThreadId,
    after: Duration,
    /// None: they never answer.
    reply: Option<ElicitationReply>,
    asked: parking_lot::Mutex<Vec<ElicitationRequest>>,
    /// Requests shown and not yet answered or withdrawn.
    open: Arc<AtomicUsize>,
}

use std::sync::atomic::AtomicUsize;

struct Open(Arc<AtomicUsize>);
impl Drop for Open {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Person {
    fn who(reply: Option<Value>, after: u64) -> Arc<Self> {
        Arc::new(Self {
            chat: ThreadId::new(),
            after: Duration::from_millis(after),
            reply: reply.map(|reply| serde_json::from_value(reply).unwrap()),
            asked: parking_lot::Mutex::default(),
            open: Arc::default(),
        })
    }
    fn accepts(content: &Value) -> Arc<Self> {
        Self::who(Some(json!({"action": "accept", "content": content})), 0)
    }
    fn messages(&self) -> Vec<String> {
        self.asked
            .lock()
            .iter()
            .map(|request| request.message.clone())
            .collect()
    }
    fn open(&self) -> usize {
        self.open.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl Elicitor for Person {
    fn conversation(&self) -> ThreadId {
        self.chat
    }
    async fn elicit(&self, request: ElicitationRequest) -> ElicitationReply {
        self.open.fetch_add(1, Ordering::SeqCst);
        let _open = Open(self.open.clone());
        let finished = request.finished.clone();
        self.asked.lock().push(request);
        let Some(reply) = &self.reply else {
            finished.cancelled().await;
            return ElicitationReply::Accept {
                content: BTreeMap::new(),
            };
        };
        tokio::time::sleep(self.after).await;
        reply.clone()
    }
}

/// One connected server, over stdio or HTTP, with the log of what it got.
struct Fixture {
    registry: Arc<NativeMcpRegistry>,
    folder: PathBuf,
    http: Option<std::process::Child>,
}

impl Fixture {
    async fn start(http: bool, more: Value) -> Self {
        let folder = std::env::temp_dir().join(format!("haarness-asks-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&folder).unwrap();
        let log = folder.join("log");
        let mut config = if http {
            json!({"transport": "streamable_http", "oauth": false})
        } else {
            json!({"transport": "stdio", "command": "python3", "args": [SCRIPT],
                   "env": {"CALL_LOG": log}})
        };
        let mut child = None;
        if http {
            let port = folder.join("port");
            child = Some(
                std::process::Command::new("python3")
                    .args([SCRIPT, "--http"])
                    .env("CALL_LOG", &log)
                    .env("PORT_FILE", &port)
                    .spawn()
                    .unwrap(),
            );
            until("the fixture's port", || port.exists()).await;
            let port = std::fs::read_to_string(port).unwrap();
            config["url"] = json!(format!("http://127.0.0.1:{port}/mcp"));
        }
        for (key, value) in more.as_object().unwrap() {
            config[key] = value.clone();
        }
        let registry = Arc::new(NativeMcpRegistry::default());
        registry
            .configure("hotel", serde_json::from_value(config).unwrap())
            .await
            .unwrap();
        Self {
            registry,
            folder,
            http: child,
        }
    }

    async fn call(&self, tool: &str, arguments: Value, person: &Arc<Person>) -> CoreResult<Value> {
        let elicitor: Arc<dyn Elicitor> = person.clone();
        self.registry
            .call_for("hotel", tool, arguments, Some(elicitor))
            .await
            .map(|output| serde_json::from_str(&output.text).unwrap())
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.folder.join("log")).unwrap_or_default()
    }
    fn calls(&self, tool: &str) -> usize {
        let line = format!("call {tool}");
        self.log().lines().filter(|logged| **logged == line).count()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(mut server) = self.http.take() {
            let _ = server.kill();
            let _ = server.wait();
        }
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

pub(super) async fn until(what: &str, mut met: impl FnMut() -> bool) {
    let started = std::time::Instant::now();
    while !met() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{what} did not happen in time"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn a_form_is_asked_for_the_call_that_needs_it_and_its_answer_returned() {
    for http in [false, true] {
        let hotel = Fixture::start(http, json!({})).await;
        assert!(
            hotel.log().contains(r#"client {"form": {}, "url": {}}"#),
            "{}",
            hotel.log()
        );
        let person = Person::accepts(&json!({"name": "Ada", "nights": 3}));
        let got = hotel.call("book", json!({}), &person).await.unwrap();
        assert_eq!(
            got,
            json!({"action": "accept", "content": {"name": "Ada", "nights": 3}})
        );
        let asked = person.asked.lock().pop().unwrap();
        assert_eq!(
            (asked.server_name.as_str(), asked.tool.as_str()),
            ("hotel", "book")
        );
        assert_eq!(asked.message, "Who stays?");
        let ElicitationKind::Form { fields } = asked.kind else {
            panic!("a form");
        };
        assert_eq!(fields.len(), 3);
        assert_eq!(fields[0].label(), "Guest");
        assert!(fields[1].required && !fields[2].required);

        for action in ["decline", "cancel"] {
            let person = Person::who(Some(json!({"action": action})), 0);
            let got = hotel.call("book", json!({}), &person).await.unwrap();
            assert_eq!(got, json!({"action": action}));
        }
    }
}

/// MCP names no format for secrets, so rmcp cannot read the schema: the
/// request is read as it came.
#[tokio::test]
async fn a_hidden_field_is_asked_for_as_one() {
    let hotel = Fixture::start(false, json!({})).await;
    let person = Person::accepts(&json!({"code": "0451"}));
    let got = hotel.call("unlock", json!({}), &person).await.unwrap();
    assert_eq!(got["content"]["code"], "0451");
    let asked = person.asked.lock().pop().unwrap();
    let ElicitationKind::Form { fields } = asked.kind else {
        panic!("a form");
    };
    assert!(fields[0].secret && fields[0].required);
    assert!(matches!(
        fields[0].input,
        ElicitationInput::Text {
            min_length: Some(4),
            ..
        }
    ));
}

#[tokio::test]
async fn what_cannot_be_shown_is_turned_down_without_asking() {
    let hotel = Fixture::start(false, json!({})).await;
    let person = Person::accepts(&json!({}));
    let got = hotel.call("nested", json!({}), &person).await.unwrap();
    assert!(
        got["message"]
            .as_str()
            .unwrap()
            .contains("field `where` has type `object`"),
        "{got}"
    );
    for url in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "data:text/html,x",
        "http://example.com/",
    ] {
        let got = hotel
            .call("page", json!({"url": url}), &person)
            .await
            .unwrap();
        assert_eq!(got["code"], -32602, "{url}: {got}");
    }
    assert!(person.messages().is_empty());
}

#[tokio::test]
async fn a_page_is_accepted_by_the_person_or_by_the_server_finishing_it() {
    let hotel = Fixture::start(false, json!({})).await;
    let person = Person::accepts(&json!({}));
    let url = "https://login.example.com/start?x=1";
    let got = hotel
        .call("page", json!({"url": url}), &person)
        .await
        .unwrap();
    assert_eq!(got, json!({"action": "accept"}), "a page has no content");
    let ElicitationKind::Url {
        origin,
        elicitation_id,
        ..
    } = person.asked.lock().pop().unwrap().kind
    else {
        panic!("a page");
    };
    assert_eq!(origin, "https://login.example.com");
    assert_eq!(elicitation_id, "visit-1");

    // They finish there and never come back to say so.
    let person = Person::who(None, 0);
    let got = hotel.call("page_done", json!({}), &person).await.unwrap();
    assert_eq!(got, json!({"action": "accept"}));
}

/// A server may refuse a call until the person has been to a page. They are
/// sent there, and the call is left to the model.
#[tokio::test]
async fn a_call_that_needs_a_page_first_asks_for_it_and_is_not_made_again() {
    let hotel = Fixture::start(false, json!({})).await;
    for (reply, words) in [
        ("accept", "call it again if it is still needed"),
        ("decline", "do not call the tool again"),
    ] {
        let person = Person::who(Some(json!({"action": reply})), 0);
        let error = hotel.call("page_first", json!({}), &person).await;
        let error = error.unwrap_err().to_string();
        assert!(
            error.contains("Sign in first.") && error.contains(words),
            "{error}"
        );
        assert_eq!(person.messages(), ["Sign in"]);
    }
    assert_eq!(hotel.calls("page_first"), 2);
}

/// The person takes longer than the call may run: that time is not the
/// tool's. What the tool itself then takes still is.
#[tokio::test]
async fn the_time_the_person_takes_is_not_the_tool_s() {
    for http in [false, true] {
        let hotel = Fixture::start(http, json!({"executionTimeoutMs": 500})).await;
        let answer = json!({"action": "accept", "content": {"name": "Ada", "nights": 1}});
        let person = Person::who(Some(answer), 1_200);
        let got = hotel.call("book", json!({}), &person).await.unwrap();
        assert_eq!(got["action"], "accept");
        let started = std::time::Instant::now();
        let error = hotel.call("hang_after", json!({}), &person).await;
        let error = error.unwrap_err().to_string();
        assert!(error.contains("gave no result within 500 ms"), "{error}");
        let took = started.elapsed();
        assert!(
            took > Duration::from_millis(1_600) && took < Duration::from_secs(4),
            "{took:?}"
        );
    }
}

/// The connection ends while the person is asked: the request goes at once,
/// the call fails, and the server that comes back is not sent it again.
#[tokio::test]
async fn a_lost_connection_withdraws_the_request_and_repeats_no_call() {
    for http in [false, true] {
        // A headers helper is what has Pengby repeat a call otherwise.
        let more = if http {
            json!({"headersHelper": "echo '{}'", "executionTimeoutMs": 4000})
        } else {
            json!({})
        };
        let hotel = Fixture::start(http, more).await;
        let person = Person::who(None, 0);
        let error = hotel.call("vanish", json!({}), &person).await;
        let error = error.unwrap_err().to_string();
        assert_eq!(person.messages(), ["Still there?"], "{error}");
        assert_eq!(person.open(), 0, "still shown after the call failed");
        assert_eq!(hotel.calls("vanish"), 1);
        if !http {
            assert!(
                error.contains("did not run the tool again"),
                "the model is told: {error}"
            );
            until("the server's return", || {
                hotel
                    .registry
                    .servers
                    .read()
                    .values()
                    .all(|entry| entry.info.status == "connected" && entry.worker.is_some())
            })
            .await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(hotel.calls("vanish"), 1);
        assert_eq!(person.messages().len(), 1);
    }
}

/// rmcp gives a closed connection's handlers five seconds. The person sees
/// the request go well before.
#[tokio::test]
async fn a_server_that_exits_is_noticed_at_once() {
    let hotel = Fixture::start(false, json!({})).await;
    let person = Person::who(None, 0);
    let call = hotel.call("vanish", json!({}), &person);
    let gone = async {
        until("the request", || person.open() == 1).await;
        let shown = std::time::Instant::now();
        until("its end", || person.open() == 0).await;
        shown.elapsed()
    };
    let (error, gone) = tokio::join!(call, gone);
    assert!(error.is_err());
    assert!(gone < Duration::from_secs(2), "{gone:?}");
}

#[tokio::test]
async fn stop_and_a_server_that_gives_up_withdraw_the_request() {
    let hotel = Fixture::start(false, json!({})).await;
    let person = Person::who(None, 0);
    {
        let call = hotel.call("book", json!({}), &person);
        tokio::pin!(call);
        tokio::select! {
            _ = &mut call => panic!("nobody answered"),
            () = until("the request", || person.open() == 1) => {}
        }
        // Stop drops the call.
    }
    until("the server's answer", || {
        hotel.log().contains(r#"answer {"action": "cancel"}"#)
    })
    .await;
    assert_eq!(person.open(), 0);

    let got = hotel.call("gives_up", json!({}), &person).await.unwrap();
    assert_eq!(got, json!("gave up"));
    assert_eq!(person.open(), 0);
}

/// Two chats use one connection: each is asked for its own call where the
/// connection tells them apart, and nobody is asked where it does not.
#[tokio::test]
async fn a_request_never_shows_in_another_chat() {
    let hotel = Fixture::start(true, json!({})).await;
    let ada = Person::who(
        Some(json!({"action": "accept", "content": {"name": "Ada", "nights": 1}})),
        100,
    );
    let bob = Person::who(
        Some(json!({"action": "accept", "content": {"code": "bobs"}})),
        0,
    );
    let (booked, unlocked) = tokio::join!(
        hotel.call("book", json!({}), &ada),
        hotel.call("unlock", json!({}), &bob)
    );
    assert_eq!(booked.unwrap()["content"]["name"], "Ada");
    assert_eq!(unlocked.unwrap()["content"]["code"], "bobs");
    assert_eq!(ada.messages(), ["Who stays?"]);
    assert_eq!(bob.messages(), ["Door code"]);

    let hotel = Fixture::start(false, json!({})).await;
    let busy = Person::who(None, 0);
    let (_, unclear) = tokio::join!(hotel.call("slow", json!({"seconds": 1.2}), &busy), async {
        until("the other chat's call", || hotel.calls("slow") == 1).await;
        hotel.call("book", json!({}), &ada).await
    });
    // The server is told why, not that the person said no.
    let refusal = unclear.unwrap()["message"].to_string();
    assert!(refusal.contains("did not ask the user"), "{refusal}");
    assert!(busy.messages().is_empty());
    assert_eq!(ada.messages().len(), 1);

    // Soon over, the other call holds the request up only that long.
    let (_, cleared) = tokio::join!(hotel.call("slow", json!({"seconds": 0.2}), &busy), async {
        until("the other chat's call", || hotel.calls("slow") == 2).await;
        hotel.call("book", json!({}), &ada).await
    });
    assert_eq!(cleared.unwrap()["action"], "accept");

    // Calls of one chat never stand in each other's way.
    let (_, same) = tokio::join!(hotel.call("slow", json!({"seconds": 1.0}), &ada), async {
        until("the chat's other call", || hotel.calls("slow") == 3).await;
        hotel.call("book", json!({}), &ada).await
    });
    assert_eq!(same.unwrap()["action"], "accept");
}

#[tokio::test]
async fn a_call_outside_a_chat_asks_nobody() {
    let hotel = Fixture::start(false, json!({})).await;
    let output = hotel
        .registry
        .call("hotel", "book", json!({}))
        .await
        .unwrap();
    assert!(output.text.contains("cancel"), "{}", output.text);
}
