//! Every way a client starts a turn records which part of Pengby asked.
use super::*;
use serde_json::json;

fn stored(database: &std::path::Path, text: &str) -> Vec<Option<String>> {
    let connection = rusqlite::Connection::open(database).unwrap();
    let mut statement = connection
        .prepare(
            "SELECT t.client_surface FROM turns t JOIN items i ON i.turn_id=t.id
             WHERE json_extract(i.data_json,'$.type')='user_message'
               AND json_extract(i.data_json,'$.text')=?1",
        )
        .unwrap();
    let rows = statement.query_map([text], |row| row.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

#[tokio::test]
async fn a_turn_records_the_surface_its_client_names() {
    let workspace = std::env::temp_dir().join(format!("haarness-surface-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&workspace).unwrap();
    let database = workspace.join("sessions.db");
    let mut config = RuntimeConfig {
        approval_mode: haarness_protocol::ApprovalMode::Review,
        ..RuntimeConfig::default()
    };
    config.commands.push(haarness_protocol::CommandInfo {
        execution: haarness_protocol::DefinitionExecution::default(),
        name: "prompt".into(),
        description: "configured prompt".into(),
        source: None,
        agent: None,
        model: None,
        argument_hint: None,
        template: "$ARGUMENTS".into(),
        plugin: None,
    });
    let runtime = Arc::new(AgentRuntime::with_config(
        Arc::new(SqliteStore::open(&database).unwrap()),
        Arc::new(StaticProviderRegistry::new(vec![
            Arc::new(Capturing::default()) as Arc<dyn ModelProvider>,
        ])),
        Arc::new(EmptyToolRegistry),
        EventBus::new(256),
        workspace.clone(),
        String::new(),
        config,
    ));
    let server = activity_server(runtime.clone(), None, &workspace).await;
    let thread = echo_thread(&runtime).await;
    let scope = thread.id.to_string();
    let post = async |path: &str, headers: &[(&str, &str)], mut body: Value| {
        body["requestId"] = json!(RequestId::new());
        let mut request = reqwest::Client::new()
            .post(format!(
                "http://{}/v1/threads/{}/{path}",
                server.address, thread.id
            ))
            .bearer_auth("activity-token")
            .json(&body);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = request.send().await.unwrap();
        let status = response.status();
        assert!(
            status.is_success(),
            "{path} {headers:?}: {status} {}",
            response.text().await.unwrap()
        );
        wait_drained(&runtime, thread.id).await;
    };

    let cases: &[(&[(&str, &str)], &str)] = &[
        (&[("x-pengby-surface", "desktop")], "desktop"),
        (&[("X-Pengby-Surface", "tui")], "tui"),
        (&[("x-pengby-surface", "cli")], "cli"),
        (&[("x-pengby-surface", "editor")], "editor"),
        (&[("x-pengby-surface", "schedule")], "schedule"),
        (&[("x-pengby-surface", "remote")], "remote"),
        (&[("x-haarness-surface", "desktop")], "desktop"),
        (&[("x-pengby-surface", "a-watch")], "api"),
        (&[], "api"),
        // A published chat's visitor, as the relay marks them.
        (&[("x-haarness-remote-thread", &scope)], "remote"),
    ];
    for (index, (headers, expected)) in cases.iter().enumerate() {
        let text = format!("turn {index}");
        post("turns", headers, json!({"text": text})).await;
        assert_eq!(
            stored(&database, &text),
            [Some((*expected).to_owned())],
            "{headers:?}"
        );
    }
    // A body cannot say it.
    post(
        "turns",
        &[],
        json!({"text": "said in the body", "surface": "desktop"}),
    )
    .await;
    assert_eq!(
        stored(&database, "said in the body"),
        [Some("api".to_owned())]
    );

    let editor: &[(&str, &str)] = &[("x-pengby-surface", "editor")];
    for delivery in ["steer", "queue"] {
        let text = format!("input {delivery}");
        post("input", editor, json!({"text": text, "delivery": delivery})).await;
        assert_eq!(stored(&database, &text), [Some("editor".to_owned())]);
    }
    post(
        "commands",
        &[("x-pengby-surface", "tui")],
        json!({"name": "prompt", "arguments": "by command"}),
    )
    .await;
    assert_eq!(stored(&database, "by command"), [Some("tui".to_owned())]);

    drop(server);
    let _ = std::fs::remove_dir_all(&workspace);
}
