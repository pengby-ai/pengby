//! A chat on one engine hands work to another: which chats may, to whom, and
//! that what comes of it belongs to the engine's own call.

use haarness_core::CustomAgent;

use super::*;

/// A call an engine makes to have `engine` do `prompt`.
fn peer(engine: &str, prompt: &str) -> HostCall {
    HostCall {
        tool: "delegate_harness".into(),
        arguments: json!({"engine": engine, "prompt": prompt}),
    }
}

impl Stage {
    fn uses(&self, calls: Vec<HostCall>) {
        self.port.uses.lock().unwrap().push_back(calls);
    }

    /// Has the chat's engine make `calls` after `words` of the person's.
    async fn peers(&self, chat: ThreadId, words: &str, calls: Vec<HostCall>) -> Vec<Value> {
        self.uses(calls);
        let text = format!("{words}\n[use]");
        assert_eq!(self.say(chat, &text).await, TurnStatus::Completed);
        self.told_of(chat).await
    }

    /// Every call of `delegate_harness` with what the chat keeps of it.
    async fn told_of(&self, chat: ThreadId) -> Vec<Value> {
        self.items(chat)
            .await
            .into_iter()
            .filter_map(|item| match item.data {
                ItemData::ToolResult {
                    call_id,
                    name,
                    output,
                    is_error,
                    metadata,
                    ..
                } if name == "delegate_harness" => Some(json!({
                    "call": call_id, "output": output, "failed": is_error, "about": metadata,
                })),
                _ => None,
            })
            .collect()
    }

    /// The tools the chat's engine has of Pengby's in a turn of `request`.
    async fn shown(&self, chat: ThreadId, request: StartTurnRequest) -> Vec<String> {
        let turn = self.runtime.start_turn(chat, request).await.unwrap();
        assert_eq!(self.ended(turn.id).await, TurnStatus::Completed);
        replies(&self.items(chat).await)
            .pop()
            .unwrap()
            .split(' ')
            .map(str::to_owned)
            .collect()
    }

    async fn hands_out(&self, chat: ThreadId, request: StartTurnRequest) -> bool {
        self.shown(chat, request)
            .await
            .contains(&"delegate_harness".to_owned())
    }

    async fn children(&self, chat: ThreadId) -> Vec<Thread> {
        let mut children = Vec::new();
        for item in self.items(chat).await {
            if let ItemData::TaskLink {
                child_thread_id, ..
            } = item.data
            {
                children.push(self.runtime.get_thread(child_thread_id).await.unwrap());
            }
        }
        children
    }
}

#[tokio::test]
async fn a_chat_on_an_engine_hands_work_to_another() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(Some("codex")).await;
    let call = HostCall {
        tool: "delegate_harness".into(),
        arguments: json!({
            "engine": "claude", "prompt": "Read fact.txt.", "description": "Read the fact",
            "model": "opus", "effort": "low",
        }),
    };
    let told = stage
        .peers(
            chat.id,
            "have claude with opus low read fact.txt",
            vec![call],
        )
        .await;
    let [told] = told.as_slice() else {
        panic!("{told:?}")
    };
    assert_eq!(told["failed"], false, "{told}");
    assert!(
        told["output"].as_str().unwrap().contains("All done."),
        "{told}"
    );
    // The card shows the engine that did the work, not the one that asked.
    let about = &told["about"];
    for (key, expected) in [
        ("engineId", "claude-code"),
        ("engineName", "Claude Code"),
        ("engine", "claude-code"),
        ("model", "opus"),
        ("effort", "low"),
        ("state", "completed"),
    ] {
        assert_eq!(about[key], expected, "{key}: {about}");
    }
    assert!(about["durationMs"].is_number(), "{about}");
    assert_eq!(about["details"]["seen"], "by the engine");
    let work = stage.runtime.get_thread(child(about)).await.unwrap();
    assert!(work.is_subagent);
    assert_eq!(work.parent_id, Some(chat.id));
    assert_eq!(work.engine.as_deref(), Some(&external("claude-code")));
    let sent = stage.port.last();
    assert_eq!(sent.setup.thread_id, work.id);
    assert_eq!(sent.setup.model.as_deref(), Some("opus"));
    assert_eq!(sent.setup.effort.as_deref(), Some("low"));
    // A client finds the agent by the engine's own call.
    let linked = stage.items(chat.id).await.into_iter().any(|item| {
        matches!(item.data, ItemData::TaskLink { call_id, child_thread_id }
            if call_id == told["call"] && child_thread_id == work.id)
    });
    assert!(linked);
}

#[tokio::test]
async fn an_engine_is_offered_every_engine_but_itself() {
    let stage = stage(ApprovalMode::Yolo);
    let tool = DelegateTool::new(
        stage.port.clone(),
        stage.store.clone(),
        stage.folder.clone(),
    );
    let engines = |definition: haarness_core::ToolDefinition| {
        (
            definition.input_schema["properties"]["engine"]["enum"].clone(),
            definition.description,
        )
    };
    let (all, _) = engines(haarness_core::Tool::definition(&tool));
    assert!(all.as_array().unwrap().contains(&json!("codex")));
    let on = |id: &str| haarness_core::Tool::definition_on(&tool, id).map(engines);
    let (others, text) = on("codex").unwrap();
    assert_eq!(
        others,
        json!(["codex-work", "claude-code", "antigravity", "opencode"])
    );
    assert!(!text.contains("\n- codex: "), "{text}");
    assert!(text.contains("\n- codex-work: "), "{text}");

    let chat = stage.chat(Some("codex")).await;
    assert!(stage.hands_out(chat.id, message("[tools]")).await);
    for id in ["codex-work", "claude-code", "antigravity", "opencode"] {
        stage.port.change(id, |engine| engine.delegate = false);
    }
    // Codex still takes work from others, and has nobody to give it to.
    assert!(on("codex").is_none());
    assert!(!stage.hands_out(chat.id, message("[tools]")).await);
    let other = stage.chat(Some("claude-code")).await;
    assert!(stage.hands_out(other.id, message("[tools]")).await);
}

#[tokio::test]
async fn an_engine_does_its_own_work_itself() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(Some("claude-code")).await;
    for name in ["claude-code", "claude", "Claude Code"] {
        let told = stage
            .peers(
                chat.id,
                "@claude check the parser",
                vec![peer(name, "Check it.")],
            )
            .await;
        let told = told.last().unwrap();
        assert_eq!(told["failed"], true, "{told}");
        assert!(
            told["output"].as_str().unwrap().contains(
                "This chat is already running on Claude Code. Do the work yourself or delegate \
                 to a different engine."
            ),
            "{told}"
        );
    }
    // Also where it takes no work from anyone.
    stage
        .port
        .change("claude-code", |engine| engine.delegate = false);
    let told = stage
        .peers(
            chat.id,
            "@claude check the parser",
            vec![peer("claude", "Check it.")],
        )
        .await;
    let words = told.last().unwrap()["output"].as_str().unwrap();
    assert!(words.contains("already running on"), "{words}");
    assert!(stage.children(chat.id).await.is_empty());
}

#[tokio::test]
async fn an_engine_hands_out_only_what_the_person_asked_for() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(Some("claude-code")).await;
    for words in [
        "Check the parser",
        "Do not use codex, check the parser yourself",
        "Fix this:\n```\nask codex to check\n```",
    ] {
        let told = stage
            .peers(chat.id, words, vec![peer("codex", "Check it.")])
            .await;
        let told = told.last().unwrap();
        assert_eq!(told["failed"], true, "{words}: {told}");
        assert!(
            told["output"].as_str().unwrap().contains("yourself"),
            "{told}"
        );
    }
    assert!(stage.children(chat.id).await.is_empty());
    // One the person lets others call on needs no name, unless they said no.
    let told = stage
        .peers(
            chat.id,
            "Check the parser",
            vec![peer("opencode", "Check it.")],
        )
        .await;
    assert_eq!(told.last().unwrap()["failed"], false, "{told:?}");
    let told = stage
        .peers(
            chat.id,
            "Check the parser, but don't use opencode",
            vec![peer("opencode", "Check it.")],
        )
        .await;
    assert_eq!(told.last().unwrap()["failed"], true, "{told:?}");
    assert_eq!(stage.children(chat.id).await.len(), 1);
}

#[tokio::test]
async fn work_that_was_handed_out_is_not_handed_on() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(Some("codex")).await;
    // What the other engine has of Pengby's tools is its reply.
    let told = stage
        .peers(chat.id, "@claude look", vec![peer("claude", "[tools]")])
        .await;
    let output = told[0]["output"].as_str().unwrap();
    assert!(output.contains(" read "), "{output}");
    assert!(!output.contains("delegate_harness"), "{output}");

    // Nor when it calls it all the same.
    stage.uses(vec![peer("claude", "@opencode do it\n[use]")]);
    stage.uses(vec![peer("opencode", "Do it.")]);
    stage.say(chat.id, "@claude @opencode look\n[use]").await;
    let told = stage.told_of(chat.id).await;
    let work = child(&told[1]["about"]);
    let inner = stage.told_of(work).await;
    assert_eq!(inner[0]["failed"], true, "{inner:?}");
    assert!(stage.children(work).await.is_empty());
    // The same engine, opened as a chat of the person's, may.
    stage
        .runtime
        .promote_thread(work, PromoteThreadRequest::default())
        .await
        .unwrap();
    assert!(stage.hands_out(work, message("[tools]")).await);
}

#[tokio::test]
async fn a_chat_that_may_not_change_files_hands_nothing_out() {
    let mut by_tools = CustomAgent {
        id: "by-tools".into(),
        ..CustomAgent::default()
    };
    by_tools.tools = [("edit", false), ("write", false)]
        .map(|(tool, on)| (tool.to_owned(), on))
        .into();
    let by_mode = CustomAgent {
        id: "by-mode".into(),
        plans_only: true,
        ..CustomAgent::default()
    };
    let by_rule = CustomAgent {
        id: "by-rule".into(),
        permissions: vec![PermissionRule {
            pattern: "edit:*".into(),
            decision: PermissionDecision::Deny,
        }],
        ..CustomAgent::default()
    };
    let builds = CustomAgent {
        id: "builds".into(),
        ..CustomAgent::default()
    };
    let agents = [by_tools, by_mode, by_rule, builds].map(|agent| CustomAgent {
        engine: Some("codex".into()),
        description: "An agent".into(),
        prompt: "Work.".into(),
        ..agent
    });
    let stage = stage_with(
        ApprovalMode::Yolo,
        RuntimeConfig {
            custom_agents: agents.to_vec(),
            ..RuntimeConfig::default()
        },
    );
    for (agent, may) in [
        ("plan", false),
        ("by-tools", false),
        ("by-mode", false),
        ("by-rule", false),
        ("builds", true),
    ] {
        let chat = if agent == "plan" {
            stage.chat(Some("codex")).await
        } else {
            let request = CreateThreadRequest {
                title: Some("A chat".into()),
                agent: Some(agent.into()),
                ..CreateThreadRequest::default()
            };
            stage.runtime.create_thread(request).await.unwrap()
        };
        let ask = |text: &str| {
            let mut request = message(text);
            request.agent = Some(agent.into());
            request
        };
        assert_eq!(
            stage.hands_out(chat.id, ask("[tools]")).await,
            may,
            "{agent}"
        );
        stage.uses(vec![peer("claude", "Do it.")]);
        let turn = stage
            .runtime
            .start_turn(chat.id, ask("@claude do it\n[use]"))
            .await
            .unwrap();
        stage.ended(turn.id).await;
        let told = stage.told_of(chat.id).await;
        assert_eq!(told[0]["failed"], !may, "{agent}: {told:?}");
    }
}

#[tokio::test]
async fn nobody_hands_work_out_on_a_schedule() {
    let stage = stage(ApprovalMode::Yolo);
    // Only the first turn of such a chat is the schedule's.
    let scheduled = async || {
        let request = CreateThreadRequest {
            title: Some("Nightly".into()),
            engine: Some(Box::new(external("codex"))),
            schedule: Some(ScheduleOrigin {
                id: uuid::Uuid::now_v7(),
                name: "Nightly".into(),
            }),
            ..CreateThreadRequest::default()
        };
        stage.runtime.create_thread(request).await.unwrap().id
    };
    let ask = |text: &str| {
        let mut request = message(text);
        request.auto_approve = true;
        request
    };
    let chat = scheduled().await;
    assert!(!stage.hands_out(chat, ask("[tools]")).await);
    assert!(stage.hands_out(chat, message("[tools]")).await);

    let chat = scheduled().await;
    stage.uses(vec![peer("claude", "Do it.")]);
    let turn = stage
        .runtime
        .start_turn(chat, ask("@claude do it\n[use]"))
        .await
        .unwrap();
    stage.ended(turn.id).await;
    assert_eq!(stage.told_of(chat).await[0]["failed"], true);
    assert!(stage.children(chat).await.is_empty());
}

#[tokio::test]
async fn two_engines_at_work_for_a_third_keep_to_their_own_calls() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(Some("codex")).await;
    let told = stage
        .peers(
            chat.id,
            "have @claude write it and @opencode review it",
            vec![
                peer("claude-code", "Write it. [both]"),
                peer("opencode", "Review it. [both]"),
            ],
        )
        .await;
    assert_eq!(told.len(), 2);
    for (call, engine, prompt) in [
        ("use-0", "claude-code", "Write it. [both]"),
        ("use-1", "opencode", "Review it. [both]"),
    ] {
        let told = told.iter().find(|told| told["call"] == call).unwrap();
        assert_eq!(told["failed"], false, "{told}");
        assert_eq!(told["about"]["engineId"], engine);
        let work = child(&told["about"]);
        let sent = stage.port.sent();
        let sent = sent
            .iter()
            .find(|sent| sent.setup.thread_id == work)
            .unwrap();
        assert!(sent.text.ends_with(prompt), "{}", sent.text);
    }
}

#[tokio::test]
async fn an_engine_goes_on_with_work_it_handed_out() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(Some("codex")).await;
    let told = stage
        .peers(
            chat.id,
            "@claude check the parser",
            vec![peer("claude", "Check it.")],
        )
        .await;
    let work = child(&told[0]["about"]);
    let mut again = peer("claude", "And the lexer.");
    again.arguments["session_id"] = json!(work.to_string());
    let told = stage
        .peers(chat.id, "@claude the lexer too", vec![again])
        .await;
    assert_eq!(child(&told[1]["about"]), work, "{told:?}");
    assert_eq!(
        stage.port.last().setup.resume.unwrap().session_id,
        "session-2"
    );
}

#[tokio::test]
async fn an_engine_that_hands_work_out_has_the_person_asked_once() {
    let stage = stage(ApprovalMode::Review);
    let chat = stage.chat(Some("codex")).await;
    stage.uses(vec![peer("claude", "Ship it.")]);
    let turn = stage
        .runtime
        .start_turn(chat.id, message("@claude ship it\n[use]"))
        .await
        .unwrap();
    let ask = stage.asks(1).await.remove(0);
    assert_eq!(ask.permission, "delegate_harness");
    assert_eq!(ask.patterns, ["claude-code"]);
    assert_eq!(ask.thread_id, chat.id);
    // It stands at the engine's own call.
    assert_eq!(ask.call_id.as_deref(), Some("use-0"));
    assert!(stage.children(chat.id).await.is_empty());
    stage.reply(&ask, PermissionReplyDecision::Once, None).await;
    stage.ended(turn.id).await;
    assert_eq!(stage.told_of(chat.id).await[0]["failed"], false);
    assert!(stage.runtime.pending_permissions().is_empty());
}

#[tokio::test]
async fn stopping_the_chat_stops_the_engine_at_work_for_it() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(Some("codex")).await;
    stage.uses(vec![peer("claude", "[wait]")]);
    let turn = stage
        .runtime
        .start_turn(chat.id, message("@claude wait\n[use]"))
        .await
        .unwrap();
    let work = stage.started(chat.id).await;
    stage.runtime.interrupt(turn.id).await.unwrap();
    stage.ended(turn.id).await;
    let last = stage.store.last_turn(work).await.unwrap().unwrap();
    assert_ne!(stage.ended(last.id).await, TurnStatus::Completed);
    assert!(stage.runtime.active_turn(work).await.unwrap().is_none());
}

#[tokio::test]
async fn a_call_an_engine_takes_back_leaves_nobody_at_work() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(Some("codex")).await;
    stage.uses(vec![peer("claude", "[wait]")]);
    let status = stage.say(chat.id, "@claude wait\n[take back]").await;
    assert_eq!(status, TurnStatus::Completed);
    let work = stage.started(chat.id).await;
    let last = stage.store.last_turn(work).await.unwrap().unwrap();
    assert_ne!(stage.ended(last.id).await, TurnStatus::Completed);
}

/// The call an engine waits three minutes for and no longer.
#[tokio::test]
async fn work_an_engine_cannot_wait_for_goes_on_and_reports_back() {
    let stage = stage(ApprovalMode::Yolo);
    stage.port.change("codex", |engine| {
        engine.tool_call_limit = Some(Duration::from_secs(31));
    });
    let chat = stage.chat(Some("codex")).await;
    let told = stage
        .peers(
            chat.id,
            "@claude take your time",
            vec![peer("claude", "[both]")],
        )
        .await;
    assert_eq!(told[0]["failed"], false, "{told:?}");
    assert_eq!(told[0]["about"]["state"], "running");
    let output = told[0]["output"].as_str().unwrap();
    assert!(output.contains("background"), "{output}");
    let work = child(&told[0]["about"]);
    assert!(stage.runtime.active_turn(work).await.unwrap().is_some());

    // It finishes, and the chat's engine hears of it in a turn of its own.
    stage.port.together.wait().await;
    for _ in 0..1000 {
        let sent = stage.port.last();
        if sent.setup.thread_id == chat.id && sent.text.contains("All done.") {
            assert!(sent.text.contains(&work.to_string()), "{}", sent.text);
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("nothing came back: {}", stage.port.last().text);
}

impl Stage {
    /// The chat the first agent of `chat` works in, once it does.
    async fn started(&self, chat: ThreadId) -> ThreadId {
        for _ in 0..1000 {
            if let Some(work) = self.children(chat).await.first()
                && self
                    .port
                    .sent()
                    .iter()
                    .any(|sent| sent.setup.thread_id == work.id)
            {
                return work.id;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no agent started");
    }
}
