//! Which model and effort an engine runs with: what was asked for, then the
//! agent's, then the person's settings, then the engine's own.

use haarness_core::CustomAgent;
use haarness_protocol::Turn;

use super::*;

impl Port {
    /// What the person's settings have for every engine here.
    fn set(&self, model: Option<&str>, effort: Option<&str>) {
        for engine in self.engines.lock().unwrap().iter_mut() {
            engine.default_model = model.map(str::to_owned);
            engine.default_effort = effort.map(str::to_owned);
        }
    }

    /// The model and effort the last session was opened with.
    fn ran(&self) -> (Option<String>, Option<String>) {
        let setup = self.last().setup;
        (setup.model, setup.effort)
    }
}

impl Stage {
    /// Says `text` in a new chat of Pengby's, whose model hands work over with
    /// `arguments`.
    async fn handed(&self, text: &str, arguments: Value) -> (String, bool, Value) {
        let chat = self.chat(None).await;
        self.hands(chat.id, text, arguments).await
    }

    async fn hands(
        &self,
        chat: ThreadId,
        text: &str,
        mut arguments: Value,
    ) -> (String, bool, Value) {
        arguments["prompt"] = json!("Check the parser.");
        self.plan(vec![("delegate_harness", arguments)]);
        assert_eq!(self.say(chat, text).await, TurnStatus::Completed);
        self.results(chat).await.pop().unwrap()
    }

    async fn asks_for(
        &self,
        chat: ThreadId,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> CoreResult<Turn> {
        let request = StartTurnRequest {
            model: model.map(str::to_owned),
            reasoning_effort: effort.map(str::to_owned),
            ..message("Hello")
        };
        let turn = self.runtime.start_turn(chat, request).await?;
        self.ended(turn.id).await;
        self.runtime.turn(turn.id).await
    }
}

fn pair(model: &str, effort: &str) -> (Option<String>, Option<String>) {
    let text = |text: &str| (!text.is_empty()).then(|| text.to_owned());
    (text(model), text(effort))
}

#[tokio::test]
async fn work_runs_with_the_model_and_effort_the_person_named() {
    for (text, call, model, name, effort) in [
        (
            "use antigravity with neon xhigh to check the parser",
            json!({"engine": "antigravity", "model": "neon", "effort": "xhigh"}),
            "gem-4-neon",
            "Gem Neon",
            "xhigh",
        ),
        (
            "ask claude code with opus high to check the parser",
            json!({"engine": "claude-code", "model": "opus high"}),
            "opus",
            "Opus 5.6",
            "high",
        ),
        (
            "have codex run with gpt-5.5 high and check the parser",
            json!({"engine": "codex", "model": "GPT-5.5", "effort": "High"}),
            "gpt-5.5",
            "GPT-5.5",
            "high",
        ),
    ] {
        let stage = stage(ApprovalMode::Yolo);
        // A setting is for work that names nothing.
        stage.port.set(Some("gem-4-carbon"), Some("low"));
        let (output, is_error, metadata) = stage.handed(text, call).await;
        assert!(!is_error, "{text}: {output}");
        assert_eq!(stage.port.ran(), pair(model, effort), "{text}");
        assert!(!stage.port.last().setup.effort_yields);
        assert_eq!(metadata["model"], model);
        assert_eq!(metadata["modelName"], name);
        assert_eq!(metadata["effort"], effort);
        for line in [format!("model: {model}\n"), format!("effort: {effort}\n")] {
            assert!(output.contains(&line), "{line:?} is not in {output}");
        }
        let work = stage.runtime.get_thread(child(&metadata)).await.unwrap();
        assert_eq!(work.model, model);
    }
}

#[tokio::test]
async fn work_that_goes_on_keeps_its_model_and_effort_until_others_are_named() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(None).await;
    let first = json!({"engine": "antigravity", "model": "neon", "effort": "xhigh"});
    let (_, _, metadata) = stage.hands(chat.id, "@antigravity neon xhigh", first).await;
    let work = child(&metadata);
    for (more, expected) in [
        (json!({}), pair("gem-4-neon", "xhigh")),
        (json!({"effort": "low"}), pair("gem-4-neon", "low")),
        (json!({}), pair("gem-4-neon", "low")),
        // The level of the model it leaves is not one this one takes.
        (json!({"effort": "xhigh"}), pair("gem-4-neon", "xhigh")),
        (json!({"model": "carbon"}), pair("gem-4-carbon", "")),
    ] {
        let mut call = more.clone();
        call["engine"] = json!("antigravity");
        call["session_id"] = json!(work);
        let (output, is_error, metadata) = stage.hands(chat.id, "@antigravity go on", call).await;
        assert!(!is_error, "{more}: {output}");
        assert_eq!(child(&metadata), work);
        assert_eq!(stage.port.ran(), expected, "{more}");
    }
}

#[tokio::test]
async fn an_engines_settings_hold_for_chats_and_work_that_name_nothing() {
    let stage = stage(ApprovalMode::Yolo);
    let asked = json!({"engine": "antigravity"});

    // Nothing set: the engine decides, and what it runs is told as its own.
    let (output, _, metadata) = stage
        .handed("ask @antigravity to check the parser", asked.clone())
        .await;
    assert_eq!(stage.port.ran(), pair("", ""));
    assert!(
        output.contains("model: gem-4-neon (the engine's default)"),
        "{output}"
    );
    assert!(
        metadata.get("model").is_none() && metadata.get("effort").is_none(),
        "{metadata}"
    );
    let plain = stage.chat(Some("antigravity")).await;
    assert_eq!(plain.model, "default");

    stage.port.set(Some("gem-4-carbon"), Some("high"));
    let (output, _, metadata) = stage
        .handed("ask @antigravity to check the parser", asked)
        .await;
    assert_eq!(stage.port.ran(), pair("gem-4-carbon", "high"));
    assert_eq!(metadata["modelName"], "Gem Carbon");
    assert_eq!(metadata["effort"], "high");
    assert!(output.contains("model: gem-4-carbon\n"), "{output}");

    let chat = stage.chat(Some("antigravity")).await;
    assert_eq!(chat.model, "gem-4-carbon");
    stage.say(chat.id, "Hello").await;
    assert_eq!(stage.port.ran(), pair("gem-4-carbon", "high"));
    // A chat opened before keeps the model it was opened with.
    stage.say(plain.id, "Hello").await;
    assert_eq!(stage.port.ran().0, None);

    // A message's own words come first, in any spelling, and are noted as the
    // engine has them.
    let turn = stage
        .asks_for(chat.id, Some("neon"), Some("x-high"))
        .await
        .unwrap();
    assert_eq!(stage.port.ran(), pair("gem-4-neon", "xhigh"));
    assert_eq!(turn.model, "gem-4-neon");
    stage
        .asks_for(chat.id, Some("neon low"), None)
        .await
        .unwrap();
    assert_eq!(stage.port.ran(), pair("gem-4-neon", "low"));
    // So does leaving it to the engine, which needs its name by now.
    stage
        .asks_for(chat.id, Some("default"), Some("default"))
        .await
        .unwrap();
    assert_eq!(stage.port.ran(), pair("gem-4-neon", ""));

    // A set effort gives way to a model that was named and does not take it.
    stage.port.set(Some("gem-4-neon"), Some("xhigh"));
    let call = json!({"engine": "antigravity", "model": "carbon"});
    let (output, is_error, metadata) = stage.handed("@antigravity use carbon", call).await;
    assert!(!is_error, "{output}");
    assert_eq!(stage.port.ran(), pair("gem-4-carbon", ""));
    assert!(metadata.get("effort").is_none(), "{metadata}");
}

#[tokio::test]
async fn a_chat_goes_back_to_the_engines_own_model_and_effort() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(Some("antigravity")).await.id;
    let own = pair("gem-4-neon", "high");
    for (model, effort, expected) in [
        // Nothing to undo: the engine is left alone.
        (None, None, pair("", "")),
        (None, None, pair("", "")),
        // Only the effort was another one.
        (None, Some("xhigh"), pair("", "xhigh")),
        (None, None, pair("", "high")),
        // A session taken up again would go on with what it ran last.
        (Some("carbon"), Some("low"), pair("gem-4-carbon", "low")),
        (Some("default"), None, own.clone()),
        (None, None, own.clone()),
        (Some("opus"), None, pair("opus", "high")),
        (Some("default"), None, own),
    ] {
        stage.asks_for(chat, model, effort).await.unwrap();
        assert_eq!(stage.port.ran(), expected, "{model:?} {effort:?}");
        // It is the engine's own, so it may run another level instead.
        let yields = effort.is_none() && expected.1.is_some();
        assert_eq!(stage.port.last().setup.effort_yields, yields);
    }

    // One that began with a model goes to what the engine says it runs.
    let chat = stage.chat(Some("antigravity")).await.id;
    for (model, expected) in [("carbon", "gem-4-carbon"), ("default", "gem-4-neon")] {
        stage.asks_for(chat, Some(model), None).await.unwrap();
        assert_eq!(stage.port.ran(), pair(expected, ""));
    }
}

#[tokio::test]
async fn what_an_engine_does_not_have_is_answered_with_what_it_has() {
    let stage = stage(ApprovalMode::Yolo);
    for (call, expected) in [
        (
            json!({"engine": "antigravity", "model": "nonexistent-model"}),
            ["nonexistent-model", "gem-4-neon (Gem Neon)"],
        ),
        (
            json!({"engine": "antigravity", "model": "gem"}),
            ["gem-4-neon (Gem Neon)", "gem-4-carbon (Gem Carbon)"],
        ),
        (
            json!({"engine": "antigravity", "model": "carbon", "effort": "xhigh"}),
            ["Gem Carbon", "low, high"],
        ),
    ] {
        let (output, is_error, _) = stage.handed("@antigravity look", call.clone()).await;
        assert!(is_error, "{call}: {output}");
        for words in expected {
            assert!(output.contains(words), "{words:?} is not in {output}");
        }
    }
    // It was asked whether it has new ones before the answer was no.
    let learned = stage.port.learned.lock().unwrap().clone();
    assert_eq!(
        learned[..2],
        ["learn antigravity", "learn again antigravity"]
    );

    // A chat says no before there is a turn, or a chat.
    let chat = stage.chat(Some("codex")).await;
    for (model, effort) in [
        (Some("nope"), None),
        (Some("gpt-5.5"), Some("xhigh")),
        (Some("echo xhigh"), None),
    ] {
        let refused = stage.asks_for(chat.id, model, effort).await;
        assert!(
            matches!(refused, Err(CoreError::Invalid(_))),
            "{model:?} {effort:?}: {refused:?}"
        );
    }
    assert!(stage.items(chat.id).await.is_empty());
    let request = CreateThreadRequest {
        engine: Some(Box::new(external("codex"))),
        model: Some("nope".into()),
        ..CreateThreadRequest::default()
    };
    assert!(stage.runtime.create_thread(request).await.is_err());
    assert!(stage.port.sent().is_empty());
}

#[tokio::test]
async fn an_agents_own_model_and_effort_come_before_the_settings() {
    let agent = |id: &str, model: Option<&str>, effort: Option<&str>| CustomAgent {
        id: id.into(),
        prompt: "Look.".into(),
        engine: Some("antigravity".into()),
        model: model.map(str::to_owned),
        variant: effort.map(str::to_owned),
        ..CustomAgent::default()
    };
    let stage = stage_with(
        ApprovalMode::Yolo,
        RuntimeConfig {
            custom_agents: vec![
                agent("whole", Some("Gem Neon"), Some("extra high")),
                agent("brief", None, Some("low")),
                agent("silent", None, None),
                agent("wrong", Some("carbon"), Some("xhigh")),
            ],
            ..RuntimeConfig::default()
        },
    );
    stage.port.set(Some("gem-4-carbon"), Some("high"));
    for (id, expected) in [
        ("whole", pair("gem-4-neon", "xhigh")),
        ("brief", pair("gem-4-carbon", "low")),
        ("silent", pair("gem-4-carbon", "high")),
    ] {
        // Handed work by name, and as the agent of a chat.
        let chat = stage.chat(None).await;
        stage.plan(vec![(
            "task",
            json!({"subagent_type": id, "description": "Look", "prompt": "Look"}),
        )]);
        stage.say(chat.id, &format!("@{id} look")).await;
        let (output, is_error, metadata) = stage.results_of(chat.id, "task").await.pop().unwrap();
        assert!(!is_error, "{id}: {output}");
        assert_eq!(stage.port.ran(), expected, "{id}");
        assert_eq!(metadata["model"], expected.0.clone().unwrap());
        assert_eq!(metadata["effort"], expected.1.clone().unwrap());

        let request = CreateThreadRequest {
            agent: Some(id.into()),
            ..CreateThreadRequest::default()
        };
        let chat = stage.runtime.create_thread(request).await.unwrap();
        stage.say(chat.id, "Hello").await;
        assert_eq!(stage.port.ran(), expected, "a chat as {id}");
        // The message still decides.
        stage.asks_for(chat.id, None, Some("high")).await.unwrap();
        assert_eq!(stage.port.ran().1.as_deref(), Some("high"));
    }
    let profiles = stage.runtime.agent_profiles();
    let whole = profiles.iter().find(|agent| agent.id == "whole").unwrap();
    assert_eq!(whole.effort.as_deref(), Some("extra high"));

    // A file that asks for both has to ask for what there is.
    let chat = stage.chat(None).await;
    stage.plan(vec![(
        "task",
        json!({"subagent_type": "wrong", "description": "Look", "prompt": "Look"}),
    )]);
    stage.say(chat.id, "@wrong look").await;
    let (output, is_error, _) = stage.results_of(chat.id, "task").await.pop().unwrap();
    assert!(is_error && output.contains("low, high"), "{output}");
}

#[tokio::test]
async fn the_request_to_hand_work_over_says_what_it_will_run_with() {
    let stage = stage(ApprovalMode::Review);
    let chat = stage.chat(None).await;
    stage.plan(vec![(
        "delegate_harness",
        json!({"engine": "antigravity", "prompt": "Look.", "model": "neon xhigh"}),
    )]);
    let turn = stage
        .runtime
        .start_turn(chat.id, message("@antigravity with neon xhigh, look"))
        .await
        .unwrap();
    let ask = stage.asks(1).await.remove(0);
    assert_eq!(ask.detail["model"], "gem-4-neon", "{}", ask.detail);
    assert_eq!(ask.detail["modelName"], "Gem Neon");
    assert_eq!(ask.detail["effort"], "xhigh");
    stage.reply(&ask, PermissionReplyDecision::Once, None).await;
    stage.ended(turn.id).await;
    assert_eq!(stage.port.ran(), pair("gem-4-neon", "xhigh"));
}
