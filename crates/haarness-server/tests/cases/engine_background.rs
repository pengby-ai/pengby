//! Work a chat does not wait for: handed out that way, sent to the background
//! by the person, or moved there because they wrote while it went on. It is
//! never stopped for that, and its result comes back on its own.

use haarness_core::CustomAgent;
use haarness_protocol::{
    CommandInfo, DefinitionExecution, ShellCommandMovedBy, ShellCommandState, TurnId,
};

use super::*;

/// Long enough for a move that should not happen to have happened.
const QUIET: Duration = Duration::from_millis(600);

fn hand_over(engine: &str, prompt: &str, more: Value) -> (&'static str, Value) {
    let mut arguments = json!({"engine": engine, "prompt": prompt, "description": "The parser"});
    for (key, value) in more.as_object().unwrap() {
        arguments[key] = value.clone();
    }
    ("delegate_harness", arguments)
}

fn own(prompt: &str) -> (&'static str, Value) {
    (
        "task",
        json!({"agent": "general", "description": "The lexer", "prompt": prompt}),
    )
}

fn shell(command: &str) -> (&'static str, Value) {
    ("bash", json!({"command": command}))
}

/// An agent of the person's own that works on Codex.
fn reviewer() -> CustomAgent {
    CustomAgent {
        id: "reviewer".into(),
        description: "Reviews".into(),
        prompt: "You review.".into(),
        engine: Some("codex".into()),
        ..CustomAgent::default()
    }
}

/// A command that prints, and ends once `file` is there.
fn until_there(file: &str) -> String {
    format!("echo compiling; until [ -f {file} ]; do sleep 0.05; done; echo linked")
}

impl Stage {
    /// Starts a turn as the apps a person chats in do: they follow what goes
    /// on in the background.
    async fn begin(&self, chat: ThreadId, text: &str) -> TurnId {
        let mut request = message(text);
        request.follows_background = true;
        self.runtime.start_turn(chat, request).await.unwrap().id
    }

    async fn steer(&self, chat: ThreadId, text: &str) {
        self.runtime
            .queue_input(chat, queued(text, InputDelivery::Steer))
            .await
            .unwrap();
    }

    /// The chats of `count` agents at work for `chat`.
    async fn at_work(&self, chat: ThreadId, count: usize) -> Vec<ThreadId> {
        for _ in 0..1000 {
            let tasks = self.runtime.background_tasks(chat).await.unwrap();
            if tasks.len() == count {
                return tasks.iter().map(|task| task.child_thread_id).collect();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{count} agents did not start");
    }

    async fn in_background(&self, chat: ThreadId) -> Vec<bool> {
        let tasks = self.runtime.background_tasks(chat).await.unwrap();
        tasks.iter().map(|task| task.background).collect()
    }

    /// The hidden message that tells `chat` how the work of `work` ended,
    /// once a turn has read it.
    async fn reported(&self, chat: ThreadId, work: ThreadId) -> String {
        let opening = format!("<task id=\"{work}\" state=");
        self.hidden(chat, &opening).await
    }

    async fn hidden(&self, chat: ThreadId, opening: &str) -> String {
        for _ in 0..1500 {
            let told = self.items(chat).await.into_iter().find_map(|item| {
                let turn = item.turn_id;
                match item.data {
                    ItemData::UserMessage {
                        text,
                        synthetic: true,
                        ..
                    } if text.starts_with(opening) => Some((text, turn.unwrap())),
                    _ => None,
                }
            });
            if let Some((text, turn)) = told {
                assert_eq!(self.ended(turn).await, TurnStatus::Completed);
                return text;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("nothing came back: {:#?}", self.items(chat).await);
    }

    /// What Pengby's own model read in its request `number`, from the newest
    /// message back.
    fn read_in(&self, number: usize) -> Vec<String> {
        let requests = self.native.requests.lock().unwrap();
        requests[number]
            .messages
            .iter()
            .rev()
            .filter_map(|message| match message {
                ProviderMessage::Text { role, content } if role == "user" => Some(content.clone()),
                ProviderMessage::ToolResult { output, .. } => Some(output.clone()),
                _ => None,
            })
            .collect()
    }

    fn asked_model(&self) -> usize {
        self.native.requests.lock().unwrap().len()
    }

    async fn running_command(&self, chat: ThreadId) -> haarness_protocol::ShellCommandInfo {
        for _ in 0..1000 {
            let listed = self.runtime.shell_commands(chat).await.unwrap();
            if let Some(command) = listed.into_iter().next() {
                return command;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no command runs");
    }
}

// -------------------------------------------------------- handed out that way

#[tokio::test]
async fn work_handed_out_in_the_background_answers_at_once_and_reports_when_done() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(None).await;
    let asked = json!({"background": true, "model": "gpt-5.5", "effort": "high"});
    stage.plan(vec![hand_over("codex", "Check it. [edit][hold]", asked)]);
    assert_eq!(
        stage.say(chat.id, "@codex check the parser").await,
        TurnStatus::Completed
    );

    let (output, is_error, about) = stage.results(chat.id).await.remove(0);
    assert!(!is_error, "{output}");
    let work = child(&about);
    for (key, expected) in [
        ("state", json!("running")),
        ("background", json!(true)),
        ("stopped", json!(false)),
        ("engineId", json!("codex")),
        ("engineName", json!("Codex")),
        ("model", json!("gpt-5.5")),
        ("effort", json!("high")),
        ("refusedApprovals", json!(0)),
    ] {
        assert_eq!(about[key], expected, "{key}: {about}");
    }
    assert!(about["steps"].is_u64(), "{about}");
    for fact in [
        "engine: Codex",
        &format!("childThreadId: {work}"),
        "state: running",
        "Codex is working in the background. Its result will be delivered automatically",
    ] {
        assert!(output.contains(fact), "{fact}: {output}");
    }
    // The chat is free, and owed the result.
    assert!(stage.runtime.active_turn(work).await.unwrap().is_some());
    assert_eq!(stage.runtime.background_results_owed(chat.id), 1);

    stage.port.released.add_permits(1);
    let told = stage.reported(chat.id, work).await;
    assert!(
        told.starts_with(&format!("<task id=\"{work}\" state=\"completed\">")),
        "{told}"
    );
    for fact in [
        "<summary>The parser: completed</summary>",
        "engine: Codex",
        &format!("childThreadId: {work}"),
        "model: gpt-5.5",
        "effort: high",
        "externalSessionId: session-1",
        "state: completed",
        "steps: 1",
        "All done.",
    ] {
        assert!(told.contains(fact), "{fact}: {told}");
    }
    assert_eq!(stage.runtime.background_results_owed(chat.id), 0);
    assert_eq!(stage.port.sent().len(), 1, "it was started once");
}

#[tokio::test]
async fn work_that_fails_in_the_background_says_how_to_go_on_with_it() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(None).await;
    stage.plan(vec![hand_over(
        "codex",
        "Check it. [hold][limit]",
        json!({"background": true}),
    )]);
    stage.say(chat.id, "@codex check the parser").await;
    let work = child(&stage.results(chat.id).await[0].2);
    stage.port.released.add_permits(1);
    let told = stage.reported(chat.id, work).await;
    for fact in [
        &format!("<task id=\"{work}\" state=\"error\">"),
        "<task_error>",
        "engine: Codex",
        "state: failed",
        "externalSessionId: session-1",
        "The five hours are used up.",
        &format!("Codex kept its work so far: a call with session_id {work} goes on from there."),
    ] {
        assert!(told.contains(fact), "{fact}: {told}");
    }
}

/// An agent of the person's own whose file names an engine is started with
/// `task`, and is no different.
#[tokio::test]
async fn an_agent_on_an_engine_works_in_the_background_too() {
    let config = RuntimeConfig {
        custom_agents: vec![reviewer()],
        ..RuntimeConfig::default()
    };
    let stage = stage_with(ApprovalMode::Yolo, config);
    let chat = stage.chat(None).await;
    stage.plan(vec![(
        "task",
        json!({"agent": "reviewer", "description": "Look", "prompt": "Look. [hold][limit]", "background": true}),
    )]);
    stage.say(chat.id, "@reviewer look at it").await;
    let (output, is_error, about) = stage.results_of(chat.id, "task").await.remove(0);
    assert!(!is_error, "{output}");
    assert_eq!(
        (&about["state"], &about["agent"], &about["engineId"]),
        (&json!("running"), &json!("reviewer"), &json!("codex"))
    );
    let work = child(&about);
    stage.port.released.add_permits(1);
    let told = stage.reported(chat.id, work).await;
    assert!(told.contains("agent: reviewer\nengine: Codex"), "{told}");
    assert!(
        told.contains(&format!("a call with task_id {work} goes on")),
        "{told}"
    );
}

#[tokio::test]
async fn more_words_for_work_in_the_background_join_it() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(None).await;
    stage.plan(vec![hand_over(
        "codex",
        "Check it. [wait]",
        json!({"background": true}),
    )]);
    stage.say(chat.id, "@codex check the parser").await;
    let work = child(&stage.results(chat.id).await[0].2);
    stage.plan(vec![hand_over(
        "codex",
        "Use tabs",
        json!({"session_id": work}),
    )]);
    stage.say(chat.id, "@codex should use tabs").await;
    let (output, is_error, about) = stage.results(chat.id).await.remove(1);
    assert!(!is_error, "{output}");
    assert_eq!(child(&about), work);
    assert_eq!(about["engineName"], "Codex");
    assert_eq!(about["state"], "running");
    assert!(
        output.contains(&format!("childThreadId: {work}")),
        "{output}"
    );
    let told = stage.reported(chat.id, work).await;
    assert!(told.contains("Noted: Use tabs"), "{told}");
    assert_eq!(stage.port.sent().len(), 1);
}

/// The model reads that it need not wait, and that it need not say so to have
/// agents work side by side.
#[tokio::test]
async fn the_tool_offers_the_background() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(None).await;
    stage.say(chat.id, "@codex hello").await;
    let requests = stage.native.requests.lock().unwrap();
    let tools = &requests.last().unwrap().tools;
    let tool = tools
        .iter()
        .find(|tool| tool.name == "delegate_harness")
        .unwrap();
    let schema = &tool.input_schema;
    assert_eq!(schema["properties"]["background"]["type"], "boolean");
    assert_eq!(schema["properties"]["background"]["default"], false);
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(schema["required"], json!(["engine", "prompt"]));
    assert!(
        tool.description
            .contains("Calls made together already run at the same time"),
        "{}",
        tool.description
    );
}

// -------------------------------------------------- sent there by the person

#[tokio::test]
async fn the_person_sends_an_engines_work_to_the_background() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(None).await;
    stage.plan(vec![hand("codex", "Check it. [hold]")]);
    let turn = stage.begin(chat.id, "@codex check the parser").await;
    let work = stage.at_work(chat.id, 1).await[0];
    let moved = stage
        .runtime
        .promote_subagents(chat.id, Some(work))
        .await
        .unwrap();
    assert_eq!(moved.len(), 1);
    assert_eq!(stage.ended(turn).await, TurnStatus::Completed);
    let (output, is_error, about) = stage.results(chat.id).await.remove(0);
    assert!(!is_error, "{output}");
    assert_eq!(about["state"], "running");
    assert_eq!(about["background"], true);
    // Nobody wrote, so there is nobody to answer.
    assert!(!output.contains("Answer the person"), "{output}");
    assert!(stage.runtime.active_turn(work).await.unwrap().is_some());

    stage.port.released.add_permits(1);
    let told = stage.reported(chat.id, work).await;
    assert!(
        told.contains("engine: Codex") && told.contains("All done."),
        "{told}"
    );
}

// ------------------------------------------------------- the person writes

#[tokio::test]
async fn a_message_is_answered_while_an_engine_works_on() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(None).await;
    stage.plan(vec![hand("codex", "Check it. [edit][hold]")]);
    let turn = stage.begin(chat.id, "@codex check the parser").await;
    let work = stage.at_work(chat.id, 1).await[0];
    // Seen at work first, so there is something to tell.
    for _ in 0..1000 {
        if !stage.items(work).await.is_empty()
            && stage
                .items(work)
                .await
                .iter()
                .any(|item| matches!(item.data, ItemData::ToolCall { .. }))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    stage.steer(chat.id, "how is it going?").await;
    assert_eq!(stage.ended(turn).await, TurnStatus::Completed);

    // The turn that handed the work out read the message and the progress.
    assert_eq!(stage.asked_model(), 2);
    let read = stage.read_in(1);
    assert!(read[0].contains("how is it going?"), "{read:#?}");
    for fact in [
        "engine: Codex",
        "state: running",
        "steps: 1",
        "The person sent a message while this agent was working",
        "do not poll",
        "Progress so far:\n- working for: ",
        "- latest step: made.txt",
    ] {
        assert!(read[1].contains(fact), "{fact}: {}", read[1]);
    }
    assert_eq!(replies(&stage.items(chat.id).await), ["Pengby is done."]);
    let about = stage.results(chat.id).await.remove(0).2;
    assert_eq!(about["state"], "running");
    assert_eq!(about["background"], true);

    // It was not stopped, and what it found still comes.
    assert!(stage.runtime.active_turn(work).await.unwrap().is_some());
    stage.port.released.add_permits(1);
    let told = stage.reported(chat.id, work).await;
    assert!(told.contains("state: completed"), "{told}");
    let last = stage.store.last_turn(work).await.unwrap().unwrap();
    assert_eq!(last.status, TurnStatus::Completed);
    assert_eq!(stage.port.sent().len(), 1, "it was started once");
}

#[tokio::test]
async fn a_message_is_answered_while_a_subagent_of_pengbys_works_on() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(None).await;
    stage.plan(vec![own("Check the lexer. [ponder]")]);
    let turn = stage.begin(chat.id, "Check the lexer").await;
    let work = stage.at_work(chat.id, 1).await[0];
    stage.steer(chat.id, "how is it going?").await;
    assert_eq!(stage.ended(turn).await, TurnStatus::Completed);
    let read = stage.read_in(1);
    assert!(read[0].contains("how is it going?"), "{read:#?}");
    for fact in [
        &format!("<task id=\"{work}\" state=\"running\">"),
        "Answer the person now",
        "- agent: general",
        "- model: echo/echo-1",
        "- working for: ",
        "- steps: 0",
    ] {
        assert!(read[1].contains(fact), "{fact}: {}", read[1]);
    }
    assert!(stage.runtime.active_turn(work).await.unwrap().is_some());
    stage.native.released.add_permits(1);
    let told = stage.reported(chat.id, work).await;
    assert!(
        told.contains("state=\"completed\"") && told.contains("The lexer is fine."),
        "{told}"
    );
}

#[tokio::test]
async fn one_message_frees_the_chat_from_every_agent_it_waits_for() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(None).await;
    stage.plan(vec![
        own("Check the lexer. [ponder]"),
        hand("codex", "Check the parser. [hold]"),
        hand("claude-code", "Check the docs. [hold]"),
    ]);
    let turn = stage
        .begin(chat.id, "Check it all, with @codex and @claude-code")
        .await;
    let work = stage.at_work(chat.id, 3).await;
    stage.steer(chat.id, "how is it going?").await;
    assert_eq!(stage.ended(turn).await, TurnStatus::Completed);
    assert_eq!(stage.asked_model(), 2, "one answer, not one for each");
    assert_eq!(stage.in_background(chat.id).await, [true; 3]);

    stage.native.released.add_permits(1);
    stage.port.released.add_permits(2);
    for work in work {
        let told = stage.reported(chat.id, work).await;
        assert!(told.contains("state=\"completed\""), "{told}");
    }
}

/// Written before the work began, a message is still not read until the calls
/// have answered: the work does not hold it up either.
#[tokio::test]
async fn a_message_written_before_the_work_began_does_not_wait_for_it() {
    let stage = stage(ApprovalMode::Review);
    let chat = stage.chat(None).await;
    stage.plan(vec![hand("codex", "Check it. [hold]")]);
    let turn = stage.begin(chat.id, "@codex check the parser").await;
    let ask = stage.asks(1).await.remove(0);
    stage.steer(chat.id, "how is it going?").await;
    tokio::time::sleep(QUIET).await;
    // The person has not let the work begin.
    assert!(stage.port.sent().is_empty());
    assert!(stage.results(chat.id).await.is_empty());
    assert_eq!(stage.runtime.pending_permissions().len(), 1);

    stage.reply(&ask, PermissionReplyDecision::Once, None).await;
    assert_eq!(stage.ended(turn).await, TurnStatus::Completed);
    let about = stage.results(chat.id).await.remove(0).2;
    assert_eq!(about["state"], "running");
    stage.port.released.add_permits(1);
    stage.reported(chat.id, child(&about)).await;
}

/// The chat's engine takes the message in at once, but can only answer it
/// when its call to Pengby returns.
#[tokio::test]
async fn an_engines_chat_is_freed_by_a_message_too() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(Some("codex")).await;
    stage.port.uses.lock().unwrap().push_back(vec![HostCall {
        tool: "delegate_harness".into(),
        arguments: json!({"engine": "claude-code", "prompt": "Check it. [hold]"}),
    }]);
    let turn = stage.begin(chat.id, "@claude check it\n[use]").await;
    let work = stage.at_work(chat.id, 1).await[0];
    stage.steer(chat.id, "how is it going?").await;
    assert_eq!(stage.ended(turn).await, TurnStatus::Completed);
    let (output, is_error, _) = stage.results(chat.id).await.remove(0);
    assert!(!is_error, "{output}");
    assert!(output.contains("Answer the person now"), "{output}");
    assert!(stage.runtime.active_turn(work).await.unwrap().is_some());
    stage.port.released.add_permits(1);
    stage.reported(chat.id, work).await;
}

/// What a command that works on its own says is its agent's answer. Moved out
/// of the way it has none yet, and the chat answers the person instead.
#[tokio::test]
async fn a_command_that_works_on_its_own_makes_way_too() {
    let config = RuntimeConfig {
        custom_agents: vec![reviewer()],
        commands: vec![CommandInfo {
            execution: DefinitionExecution {
                fork: true,
                ..DefinitionExecution::default()
            },
            name: "check".into(),
            description: String::new(),
            source: None,
            agent: Some("reviewer".into()),
            model: None,
            argument_hint: None,
            template: "Check the parser. [hold]".into(),
            plugin: None,
        }],
        ..RuntimeConfig::default()
    };
    let stage = stage_with(ApprovalMode::Yolo, config);
    let chat = stage.chat(None).await;
    let mut request = message("");
    request.command = Some("check".into());
    let turn = stage.runtime.start_turn(chat.id, request).await.unwrap();
    let work = stage.at_work(chat.id, 1).await[0];
    stage.steer(chat.id, "how is it going?").await;
    assert_eq!(stage.ended(turn.id).await, TurnStatus::Completed);
    assert_eq!(replies(&stage.items(chat.id).await), ["Pengby is done."]);
    assert!(stage.read_in(0)[0].contains("how is it going?"));
    stage.port.released.add_permits(1);
    stage.reported(chat.id, work).await;
}

// ------------------------------------------------------ what moves nothing

#[tokio::test]
async fn a_result_that_arrives_moves_no_other_agent() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(None).await;
    stage.plan(vec![hand("codex", "Check it. [hold]")]);
    let turn = stage.begin(chat.id, "@codex check the parser").await;
    stage.at_work(chat.id, 1).await;
    let handoff = stage.runtime.background_handoff(chat.id);
    stage
        .runtime
        .queue_background_result(chat.id, None, "<task>found it</task>".into(), &handoff)
        .await
        .unwrap();
    tokio::time::sleep(QUIET).await;
    assert_eq!(stage.in_background(chat.id).await, [false]);
    assert!(stage.results(chat.id).await.is_empty());

    stage.port.released.add_permits(1);
    assert_eq!(stage.ended(turn).await, TurnStatus::Completed);
    let about = stage.results(chat.id).await.remove(0).2;
    assert_eq!(about["state"], "completed");
    assert_eq!(about.get("background"), None);
}

#[tokio::test]
async fn a_message_left_in_the_queue_moves_nothing() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(None).await;
    stage.plan(vec![hand("codex", "Check it. [hold]")]);
    let turn = stage.begin(chat.id, "@codex check the parser").await;
    stage.at_work(chat.id, 1).await;
    stage
        .runtime
        .queue_input(chat.id, queued("Then the docs", InputDelivery::Queue))
        .await
        .unwrap();
    tokio::time::sleep(QUIET).await;
    assert_eq!(stage.in_background(chat.id).await, [false]);

    // Sent now from the queue, it is a message like any other.
    let queue = stage.runtime.input_queue(chat.id).await.unwrap();
    stage
        .runtime
        .change_input_queue(
            chat.id,
            haarness_protocol::InputQueueAction::Steer {
                revision: queue.revision,
                id: queue.items[0].id,
            },
        )
        .await
        .unwrap();
    assert_eq!(stage.ended(turn).await, TurnStatus::Completed);
    let about = stage.results(chat.id).await.remove(0).2;
    assert_eq!(about["state"], "running");
    stage.port.released.add_permits(1);
    stage.reported(chat.id, child(&about)).await;
}

/// A subagent's answer is made of what its own agents find, so it waits.
#[tokio::test]
async fn a_subagent_keeps_waiting_for_its_own_agents() {
    let mut config = RuntimeConfig::default();
    config.execution.subagent_depth = 2;
    let stage = stage_with(ApprovalMode::Yolo, config);
    let chat = stage.chat(None).await;
    stage.plan(vec![own("Check it all.")]);
    stage.plan(vec![own("Check the lexer. [ponder]")]);
    let turn = stage.begin(chat.id, "Check it all").await;
    let middle = stage.at_work(chat.id, 1).await[0];
    stage.at_work(middle, 1).await;
    stage.steer(middle, "how is it going?").await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(stage.in_background(middle).await, [false]);
    assert_eq!(stage.in_background(chat.id).await, [false]);

    stage.native.released.add_permits(1);
    assert_eq!(stage.ended(turn).await, TurnStatus::Completed);
    let (output, _, _) = stage.results_of(chat.id, "task").await.remove(0);
    assert!(output.contains("state=\"completed\""), "{output}");
}

/// The agent waits for the person already: their answer to its card comes
/// before one to their message.
#[tokio::test]
async fn work_that_waits_for_an_approval_stays_until_it_is_given() {
    let stage = stage(ApprovalMode::Review);
    let chat = stage.chat(None).await;
    stage.plan(vec![hand("codex", "Ship it. [ask][hold]")]);
    let turn = stage.begin(chat.id, "@codex ship it").await;
    let ask = stage.asks(1).await.remove(0);
    stage.reply(&ask, PermissionReplyDecision::Once, None).await;
    let work = stage.at_work(chat.id, 1).await[0];
    let ask = stage.asks(1).await.remove(0);
    assert_eq!(ask.thread_id, work);
    stage.steer(chat.id, "how is it going?").await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(stage.in_background(chat.id).await, [false]);
    assert!(stage.results(chat.id).await.is_empty());

    stage
        .reply(&ask, PermissionReplyDecision::Once, Some("yes"))
        .await;
    assert_eq!(stage.ended(turn).await, TurnStatus::Completed);
    let about = stage.results(chat.id).await.remove(0).2;
    assert_eq!(about["state"], "running");
    stage.port.released.add_permits(1);
    stage.reported(chat.id, work).await;
}

// -------------------------------------------------------- shell commands

#[cfg(unix)]
#[tokio::test]
async fn a_message_is_answered_while_a_long_command_runs_on() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(None).await;
    stage.plan(vec![shell(&until_there("go"))]);
    let turn = stage.begin(chat.id, "Build it").await;
    stage.running_command(chat.id).await;
    stage.steer(chat.id, "how is it going?").await;
    assert_eq!(stage.ended(turn).await, TurnStatus::Completed);

    let read = stage.read_in(1);
    assert!(read[0].contains("how is it going?"), "{read:#?}");
    for fact in [
        "the person sent a message meanwhile, so it moved to the background",
        "Answer the person now",
        "Output so far:\ncompiling",
    ] {
        assert!(read[1].contains(fact), "{fact}: {}", read[1]);
    }
    let command = stage.running_command(chat.id).await;
    assert_eq!(command.state, ShellCommandState::Running);
    assert!(command.background && command.delivers_notice);
    assert_eq!(command.moved_by, Some(ShellCommandMovedBy::Person));
    let ran = command.background_at.unwrap() - command.started_at;
    assert!(ran >= chrono::Duration::seconds(2), "{ran}");

    std::fs::write(stage.folder.join("go"), "").unwrap();
    let opening = format!("<command id=\"{}\"", command.id);
    let told = stage.hidden(chat.id, &opening).await;
    assert!(told.contains("linked"), "{told}");
}

/// A command about to end answers for itself, and the message is read right
/// after.
#[cfg(unix)]
#[tokio::test]
async fn a_short_command_ends_before_a_message_moves_it() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(None).await;
    stage.plan(vec![shell("sleep 0.8; echo quick")]);
    let turn = stage.begin(chat.id, "Build it").await;
    stage.running_command(chat.id).await;
    stage.steer(chat.id, "how is it going?").await;
    assert_eq!(stage.ended(turn).await, TurnStatus::Completed);
    let (output, is_error, _) = stage.results_of(chat.id, "bash").await.remove(0);
    assert!(!is_error && output.contains("quick"), "{output}");
    assert!(!output.contains("background"), "{output}");
    assert!(stage.read_in(1)[0].contains("how is it going?"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_long_command_nobody_writes_during_stays_where_it_is() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(None).await;
    stage.plan(vec![shell("sleep 2.6; echo quiet")]);
    let turn = stage.begin(chat.id, "Build it").await;
    assert_eq!(stage.ended(turn).await, TurnStatus::Completed);
    let (output, _, _) = stage.results_of(chat.id, "bash").await.remove(0);
    assert!(
        output.contains("quiet") && !output.contains("background"),
        "{output}"
    );
    assert_eq!(stage.asked_model(), 2);
}

/// A script or an editor that started the turn shows nothing of what goes on
/// after it: a command there never leaves the foreground by itself.
#[cfg(unix)]
#[tokio::test]
async fn a_command_stays_where_nothing_follows_the_background() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(None).await;
    stage.plan(vec![shell("sleep 2.8; echo whole")]);
    let turn = stage.runtime.start_turn(chat.id, message("Build it"));
    let turn = turn.await.unwrap().id;
    stage.running_command(chat.id).await;
    stage.steer(chat.id, "how is it going?").await;
    assert_eq!(stage.ended(turn).await, TurnStatus::Completed);
    let (output, _, _) = stage.results_of(chat.id, "bash").await.remove(0);
    assert!(
        output.contains("whole") && !output.contains("background"),
        "{output}"
    );
    assert!(stage.read_in(1)[0].contains("how is it going?"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_command_that_waits_for_an_approval_is_not_moved() {
    let stage = stage(ApprovalMode::Review);
    let chat = stage.chat(None).await;
    stage.plan(vec![shell("echo allowed")]);
    let turn = stage.begin(chat.id, "Build it").await;
    let ask = stage.asks(1).await.remove(0);
    stage.steer(chat.id, "how is it going?").await;
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    assert_eq!(stage.runtime.pending_permissions().len(), 1);
    assert!(stage.results_of(chat.id, "bash").await.is_empty());
    stage.reply(&ask, PermissionReplyDecision::Once, None).await;
    assert_eq!(stage.ended(turn).await, TurnStatus::Completed);
    let (output, _, _) = stage.results_of(chat.id, "bash").await.remove(0);
    assert!(
        output.contains("allowed") && !output.contains("background"),
        "{output}"
    );
}

/// The next command may need what this one makes, so they keep their order.
#[cfg(unix)]
#[tokio::test]
async fn a_command_another_waits_behind_is_not_moved() {
    let stage = stage(ApprovalMode::Yolo);
    let chat = stage.chat(None).await;
    stage.plan(vec![
        shell("sleep 2.8; echo made > made"),
        shell("cat made; until [ -f go ]; do sleep 0.05; done"),
    ]);
    let turn = stage.begin(chat.id, "Build it, then look").await;
    stage.running_command(chat.id).await;
    stage.steer(chat.id, "how is it going?").await;
    assert_eq!(stage.ended(turn).await, TurnStatus::Completed);
    let results = stage.results_of(chat.id, "bash").await;
    assert!(!results[0].0.contains("background"), "{}", results[0].0);
    // Nothing waits behind the last one.
    assert!(
        results[1].0.contains("the person sent a message")
            && results[1].0.contains("Output so far:\nmade"),
        "{}",
        results[1].0
    );
    std::fs::write(stage.folder.join("go"), "").unwrap();
    stage.hidden(chat.id, "<command id=").await;
}
