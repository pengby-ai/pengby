//! A run without a person (`pengby run`) offers no tool that needs one, and
//! neither does anything it starts: its agents, theirs, and the turn a
//! finished background agent brings.
use super::*;
use haarness_core::NeedsPerson;
use haarness_protocol::ItemData;
use serde_json::json;

/// A tool whose result is for the person to read later.
struct LeavesANote;

#[async_trait]
impl Tool for LeavesANote {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "note_fixture".into(),
            description: "Leaves the person a note".into(),
            input_schema: json!({"type": "object", "properties": {}}),
        }
    }
    fn side_effectful(&self) -> bool {
        false
    }
    fn needs_person(&self) -> NeedsPerson {
        NeedsPerson::ToRead
    }
    async fn execute(&self, _: Value, _: ToolContext) -> CoreResult<ToolOutput> {
        Ok(ToolOutput {
            text: "noted".into(),
            metadata: Value::Null,
        })
    }
}

struct WithNote(NativeToolRegistry);

impl ToolRegistry for WithNote {
    fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        if name == "note_fixture" {
            return Some(Arc::new(LeavesANote));
        }
        self.0.get(name)
    }
    fn list(&self) -> Vec<ToolDefinition> {
        let mut tools = self.0.list();
        tools.push(LeavesANote.definition());
        tools
    }
}

/// Of the tools that need a person, those each request offered.
fn offered(requests: &[ProviderRequest]) -> Vec<Vec<&str>> {
    requests
        .iter()
        .map(|request| {
            ["note_fixture", "present", "question"]
                .into_iter()
                .filter(|name| request.tools.iter().any(|tool| tool.name == *name))
                .collect()
        })
        .collect()
}

async fn settle(runtime: &AgentRuntime, chat: haarness_protocol::ThreadId) {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let busy = !runtime.background_tasks(chat).await.unwrap().is_empty()
                || runtime.active_turn(chat).await.unwrap().is_some();
            if !busy {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the chat never settled");
}

#[tokio::test]
async fn nothing_a_headless_run_starts_is_offered_a_tool_that_needs_a_person() {
    let workspace =
        std::env::temp_dir().join(format!("haarness-headless-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&workspace).unwrap();
    let provider = Arc::new(Capturing::default());
    let mut config = RuntimeConfig::default();
    config.execution.subagent_depth = 2;
    let runtime = AgentRuntime::with_config(
        Arc::new(SqliteStore::in_memory().unwrap()),
        Arc::new(StaticProviderRegistry::new(vec![
            provider.clone() as Arc<dyn ModelProvider>
        ])),
        Arc::new(WithNote(NativeToolRegistry::new(workspace.clone()))),
        EventBus::new(256),
        workspace.clone(),
        String::new(),
        config,
    );
    let task = |prompt: &str, background: bool| {
        let arguments = json!({"prompt": prompt, "agent": "general", "description": "look",
            "background": background});
        format!("!tool task {arguments}")
    };
    // An agent of the run, one of that agent's own, and one in the
    // background, whose end starts another turn in the chat.
    let nested = task("look closer", false);
    let scripts = [(task(&nested, false), 3), (task("look around", true), 2)];
    for headless in [true, false] {
        for (script, chats) in &scripts {
            provider.requests.lock().unwrap().clear();
            let chat = echo_thread(&runtime).await;
            let mut request = turn_request(script);
            request.headless = headless;
            let turn = runtime.start_turn(chat.id, request).await.unwrap();
            assert_eq!(
                wait_done(&runtime, &turn).await.status,
                TurnStatus::Completed
            );
            settle(&runtime, chat.id).await;
            let requests = provider.requests.lock().unwrap().clone();
            let tree = runtime.thread_tree_ids(chat.id).await.unwrap();
            assert_eq!(tree.len(), *chats, "{script}");
            // Each chat's requests, and those of the turn the background
            // agent's end started.
            assert!(requests.len() > *chats, "{}", requests.len());
            let offered = offered(&requests);
            if headless {
                assert!(offered.iter().all(Vec::is_empty), "{script}: {offered:?}");
            } else {
                assert_eq!(
                    offered[0],
                    ["note_fixture", "present", "question"],
                    "{script}"
                );
            }
        }
    }

    // One it calls anyway is refused at once: nothing waits for an answer.
    let chat = echo_thread(&runtime).await;
    let mut request = turn_request(&task(r#"!tool question {"question":"Which one?"}"#, false));
    request.headless = true;
    let turn = runtime.start_turn(chat.id, request).await.unwrap();
    assert_eq!(
        wait_done(&runtime, &turn).await.status,
        TurnStatus::Completed
    );
    assert!(runtime.pending_questions().is_empty());
    let child = runtime
        .thread_tree_ids(chat.id)
        .await
        .unwrap()
        .into_iter()
        .find(|id| *id != chat.id)
        .expect("the task started a child");
    let items = runtime.items(child, None).await.unwrap();
    assert!(
        items.iter().any(|item| matches!(&item.data,
            ItemData::ToolResult { name, is_error: true, .. } if name == "question")),
        "{items:?}"
    );

    // A schedule's run has nobody to answer, but people read what it leaves.
    provider.requests.lock().unwrap().clear();
    let chat = runtime
        .create_thread(CreateThreadRequest {
            schedule: Some(haarness_protocol::ScheduleOrigin {
                id: uuid::Uuid::now_v7(),
                name: "Nightly report".into(),
            }),
            provider: Some("echo".into()),
            model: Some("echo-1".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let mut request = turn_request(&task("look around", false));
    request.auto_approve = true;
    let turn = runtime.start_turn(chat.id, request).await.unwrap();
    assert_eq!(
        wait_done(&runtime, &turn).await.status,
        TurnStatus::Completed
    );
    let requests = provider.requests.lock().unwrap().clone();
    assert!(requests.len() > 2);
    assert!(
        offered(&requests)
            .iter()
            .all(|tools| *tools == ["note_fixture"]),
        "{:?}",
        offered(&requests)
    );
    let _ = std::fs::remove_dir_all(&workspace);
}
