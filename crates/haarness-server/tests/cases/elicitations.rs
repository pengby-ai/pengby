//! What an MCP server asks the person while its tool runs: every client sees
//! it with the chat and turn it belongs to, an answer the form does not take
//! keeps it waiting, what the person filled in reaches that server and no
//! event, a published chat sees only its own, and Stop withdraws it.
use super::*;
use haarness_core::ElicitationRequest;
use haarness_protocol::{
    ElicitationKind, ElicitationReply, MCP_ELICITATION_CAPABILITY, PendingElicitationInfo,
    elicitation_form,
};
use serde_json::json;

const SECRET: &str = "door-code-7431";

/// The tool `enter` of a server `door`, which asks for a door code and tells
/// the model how that went.
struct Door;

#[async_trait]
impl Tool for Door {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "mcp__door__enter".into(),
            description: "Opens the door".into(),
            input_schema: json!({"type": "object"}),
        }
    }
    fn side_effectful(&self) -> bool {
        false
    }
    async fn execute(&self, _: Value, context: ToolContext) -> CoreResult<ToolOutput> {
        let reply = context
            .invoker
            .and_then(|invoker| invoker.elicitor("enter"))
            .ok_or_else(|| CoreError::Tool("nobody to ask".into()))?
            .elicit(ElicitationRequest {
                server_name: "door".into(),
                tool: "enter".into(),
                message: "Which code opens it?".into(),
                kind: elicitation_form(&json!({
                    "type": "object",
                    "required": ["code"],
                    "properties": {
                        "code": {"type": "string", "format": "password", "minLength": 4},
                    },
                }))
                .unwrap(),
                finished: CancellationToken::new(),
            })
            .await;
        let text = match &reply {
            ElicitationReply::Accept { content } if content["code"] == SECRET => "open",
            ElicitationReply::Accept { .. } => "wrong code",
            ElicitationReply::Decline => "declined",
            ElicitationReply::Cancel => "cancelled",
        };
        Ok(ToolOutput {
            text: text.into(),
            metadata: Value::Null,
        })
    }
}

impl ToolRegistry for Door {
    fn list(&self) -> Vec<ToolDefinition> {
        vec![self.definition()]
    }
    fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        (name == "mcp__door__enter").then(|| Arc::new(Door) as Arc<dyn Tool>)
    }
}

struct Fixture {
    base: String,
    runtime: Arc<AgentRuntime>,
    handle: haarness_server::ServerHandle,
}

impl Fixture {
    async fn new() -> Self {
        let workspace = std::env::temp_dir();
        let mut config = RuntimeConfig::default();
        config.base_rules.push(haarness_core::PermissionRule {
            pattern: "mcp__door__*".into(),
            decision: haarness_core::PermissionDecision::Allow,
        });
        let runtime = Arc::new(AgentRuntime::with_config(
            Arc::new(SqliteStore::in_memory().unwrap()),
            Arc::new(StaticProviderRegistry::new(vec![
                Arc::new(Capturing::default()) as Arc<dyn ModelProvider>,
            ])),
            Arc::new(Door),
            EventBus::new(2048),
            workspace.clone(),
            String::new(),
            config,
        ));
        let handle = activity_server(runtime.clone(), None, &workspace).await;
        // The server runs in this test's own process, which is its own client
        // here.
        haarness_server::request_origin::hear_this_process_as_a_person();
        Self {
            base: format!("http://{}/v1", handle.address),
            runtime,
            handle,
        }
    }

    /// A new chat whose turn waits for the door's code.
    async fn asking(&self) -> (Turn, PendingElicitationInfo) {
        let thread = self
            .runtime
            .create_thread(CreateThreadRequest {
                provider: Some("echo".into()),
                model: Some("echo-1".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        let turn = self
            .runtime
            .start_turn(thread.id, turn_request("!tool mcp__door__enter {}"))
            .await
            .unwrap();
        for _ in 0..500 {
            if let Some(asked) = self
                .listed(None)
                .await
                .into_iter()
                .find(|asked| asked.thread_id == thread.id)
            {
                return (turn, asked);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the server's request never waited for the person");
    }

    /// What waits, as the client of the published chat `chat` reads it, or a
    /// client of the whole server.
    async fn listed(
        &self,
        chat: Option<haarness_protocol::ThreadId>,
    ) -> Vec<PendingElicitationInfo> {
        self.request(reqwest::Method::GET, "/elicitations", chat)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        chat: Option<haarness_protocol::ThreadId>,
    ) -> reqwest::RequestBuilder {
        let request = reqwest::Client::new()
            .request(method, format!("{}{path}", self.base))
            .bearer_auth("activity-token");
        match chat {
            Some(chat) => request.header("x-haarness-remote-thread", chat.to_string()),
            None => request,
        }
    }

    async fn answer(
        &self,
        id: &str,
        reply: Value,
        chat: Option<haarness_protocol::ThreadId>,
    ) -> (reqwest::StatusCode, String) {
        let answer = self
            .request(reqwest::Method::POST, &format!("/elicitations/{id}"), chat)
            .json(&reply)
            .send()
            .await
            .unwrap();
        (answer.status(), answer.text().await.unwrap())
    }

    /// What the tool of `turn` answered, once the turn is over.
    async fn result(&self, turn: &Turn) -> String {
        wait_done(&self.runtime, turn).await;
        self.runtime
            .items(turn.thread_id, None)
            .await
            .unwrap()
            .into_iter()
            .find_map(|item| match item.data {
                haarness_protocol::ItemData::ToolResult { output, .. } => Some(output),
                _ => None,
            })
            .unwrap_or_default()
    }

    fn events(&self) -> Vec<haarness_protocol::EventEnvelope> {
        self.runtime.events().subscribe(None).replay
    }
}

#[tokio::test]
async fn an_mcp_servers_form_is_answered_over_rest_and_no_event_says_what_was_filled_in() {
    let fixture = Fixture::new().await;
    let info: ServerInfo = fixture
        .request(reqwest::Method::GET, "/info", None)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        info.capabilities
            .iter()
            .any(|capability| capability == MCP_ELICITATION_CAPABILITY)
    );

    let (turn, asked) = fixture.asking().await;
    assert_eq!(asked.server_name, "door");
    assert_eq!(asked.message, "Which code opens it?");
    assert_eq!(asked.turn_id, Some(turn.id));
    assert_eq!(asked.root_thread_id, Some(turn.thread_id));
    assert!(asked.call_id.is_some());
    let ElicitationKind::Form { fields } = &asked.request else {
        panic!("a form: {asked:?}");
    };
    assert!(fields[0].secret && fields[0].required);

    // A value the form does not take is refused by name only, and the server
    // still waits.
    for (content, problem) in [
        (json!({}), "code"),
        (json!({"code": "abc"}), "code"),
        (json!({"code": SECRET, "colour": "crimson"}), "colour"),
    ] {
        let (status, said) = fixture
            .answer(
                &asked.id,
                json!({"action": "accept", "content": content}),
                None,
            )
            .await;
        assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{said}");
        assert!(said.contains(problem), "{said}");
        assert!(
            !said.contains("abc") && !said.contains(SECRET) && !said.contains("crimson"),
            "{said}"
        );
    }
    assert_eq!(fixture.listed(None).await.len(), 1);

    let accept = json!({"action": "accept", "content": {"code": SECRET}});
    let (status, said) = fixture.answer(&asked.id, accept.clone(), None).await;
    assert_eq!(status, reqwest::StatusCode::NO_CONTENT, "{said}");
    assert!(fixture.result(&turn).await.contains("open"));
    assert!(fixture.listed(None).await.is_empty());
    // One answer is all it takes.
    assert_eq!(
        fixture.answer(&asked.id, accept, None).await.0,
        reqwest::StatusCode::NOT_FOUND
    );

    let events = fixture.events();
    let resolved: Vec<_> = events
        .iter()
        .filter(|event| event.event_type == "elicitation.resolved")
        .collect();
    assert_eq!(resolved.len(), 1);
    assert_eq!(
        resolved[0].payload,
        json!({"id": asked.id, "threadId": turn.thread_id, "action": "accept"})
    );
    assert_eq!(resolved[0].thread_id, Some(turn.thread_id));
    assert_eq!(
        events
            .iter()
            .filter(|event| event.event_type == "elicitation.requested")
            .count(),
        1
    );
    assert!(
        !serde_json::to_string(&events).unwrap().contains(SECRET),
        "an event says what the person filled in"
    );
    fixture.handle.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_published_chat_reads_and_answers_only_what_is_asked_in_it() {
    let fixture = Fixture::new().await;
    let (turn, asked) = fixture.asking().await;
    let (other_turn, other) = fixture.asking().await;
    assert_eq!(fixture.listed(None).await.len(), 2);

    let own = fixture.listed(Some(turn.thread_id)).await;
    assert_eq!(own.len(), 1);
    assert_eq!(own[0].id, asked.id);
    let decline = json!({"action": "decline"});
    assert_eq!(
        fixture
            .answer(&other.id, decline.clone(), Some(turn.thread_id))
            .await
            .0,
        reqwest::StatusCode::FORBIDDEN
    );
    assert_eq!(
        fixture
            .answer(&asked.id, decline, Some(turn.thread_id))
            .await
            .0,
        reqwest::StatusCode::NO_CONTENT
    );
    assert!(fixture.result(&turn).await.contains("declined"));

    // Stop withdraws the other one, which every client hears.
    fixture.runtime.interrupt(other_turn.id).await.unwrap();
    wait_done(&fixture.runtime, &other_turn).await;
    assert!(fixture.listed(None).await.is_empty());
    let resolved: Vec<_> = fixture
        .events()
        .into_iter()
        .filter(|event| event.event_type == "elicitation.resolved")
        .map(|event| event.payload["action"].clone())
        .collect();
    assert_eq!(resolved, [json!("decline"), json!("cancel")]);
    fixture.handle.shutdown().await.unwrap();
}
