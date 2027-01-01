//! Read-only reuse of requests already prepared by the main turn.
use std::{collections::VecDeque, path::Path, sync::Arc};

use haarness_protocol::{BtwRequest, ThreadId, TurnId};

use crate::{ImageLimits, ModelProvider, ProviderMessage, ProviderRequest, ToolDefinition};

/// A side question [`crate::AgentRuntime::check_btw`] let through: whole, and
/// its images as every provider reads them.
#[derive(Debug, Clone)]
pub struct SideQuestion(pub(crate) BtwRequest);

#[derive(Default)]
pub(crate) struct PreparedPrompts(VecDeque<Snapshot>);

struct Snapshot {
    thread: ThreadId,
    turn: TurnId,
    provider: Arc<dyn ModelProvider>,
    source: Vec<ProviderMessage>,
    catalog: Vec<ToolDefinition>,
    request: ProviderRequest,
}

impl PreparedPrompts {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn remember(
        &mut self,
        thread: ThreadId,
        turn: TurnId,
        provider: Arc<dyn ModelProvider>,
        source: Vec<ProviderMessage>,
        mut catalog: Vec<ToolDefinition>,
        request: ProviderRequest,
    ) {
        self.0.retain(|snapshot| snapshot.thread != thread);
        // Bound both the number and size of retained requests. This is an
        // optimization; a cold/evicted session reconstructs its current context.
        let size = request.system.len()
            + serde_json::to_vec(&source).map_or(usize::MAX / 4, |value| value.len())
            + serde_json::to_vec(&request.messages).map_or(usize::MAX / 4, |value| value.len())
            + serde_json::to_vec(&request.tools).map_or(usize::MAX / 4, |value| value.len())
            + serde_json::to_vec(&catalog).map_or(usize::MAX / 4, |value| value.len());
        if size > 4 * 1024 * 1024 {
            return;
        }
        catalog.sort_by(|a, b| a.name.cmp(&b.name));
        self.0.push_back(Snapshot {
            thread,
            turn,
            provider,
            source,
            catalog,
            request,
        });
        while self.0.len() > 16 {
            self.0.pop_front();
        }
    }

    pub fn request(
        &self,
        thread: ThreadId,
        turn: Option<TurnId>,
        mut catalog: Vec<ToolDefinition>,
        messages: &[ProviderMessage],
        origins: &[crate::image_budget::Origin],
    ) -> Option<(Arc<dyn ModelProvider>, ProviderRequest)> {
        catalog.sort_by(|a, b| a.name.cmp(&b.name));
        let snapshot = self.0.iter().find(|snapshot| {
            snapshot.thread == thread
                && Some(snapshot.turn) == turn
                && snapshot.catalog == catalog
                && messages.starts_with(&snapshot.source)
        })?;
        // What came since the turn's request (a tool's screenshots) can pass
        // the provider's image limits and move the cut, which the prepared
        // request no longer matches: such a question is prepared afresh. The
        // cut replays the history, so only images it adds can move it.
        let limits = snapshot.provider.image_limits(&snapshot.request.model);
        let earlier = origins.get(..snapshot.source.len())?;
        if crate::image_budget::removed(messages, origins, limits)
            != crate::image_budget::removed(&snapshot.source, earlier, limits)
        {
            return None;
        }
        let mut request = snapshot.request.clone();
        request
            .messages
            .extend_from_slice(&messages[snapshot.source.len()..]);
        Some((snapshot.provider.clone(), request))
    }
}

pub(crate) fn settled(mut messages: Vec<ProviderMessage>) -> Vec<ProviderMessage> {
    let boundary = messages.iter().enumerate().find_map(|(index, message)| {
        let ProviderMessage::ToolCall { call_id, .. } = message else { return None };
        (!messages[index + 1..].iter().any(|message| {
            matches!(message, ProviderMessage::ToolResult { call_id: result, .. } if result == call_id)
        })).then_some(index)
    });
    if let Some(boundary) = boundary {
        messages.truncate(boundary);
    }
    messages
}

/// A side question as the model reads it. The first question of a side chat
/// carries the instructions; its follow-ups are the question alone, since the
/// instructions are already in the request before them.
pub(crate) fn prompt(question: &str, first: bool) -> String {
    let question = match question.trim() {
        "" => "(Asked with the attached image alone: say what in it matters to this conversation.)",
        words => words,
    };
    if !first {
        return format!("<btw-side-question>\n{question}\n</btw-side-question>");
    }
    format!(
        "<btw-side-question>\n{question}\n</btw-side-question>\n\nAnswer using the supplied conversation snapshot. This is an isolated read-only side question. Tool schemas describe the main task but every tool call here is refused. Do not invoke tools or continue the main task. Return only the answer, concise unless the question needs more. More side questions may follow; earlier ones and your answers are context for the next."
    )
}

/// Puts a side chat after the chat's own `messages`: its earlier questions
/// and answers, oldest first, then the question asked now, each with its
/// images. Without images nothing before them changes. With them the request
/// is held to the provider's `limits` again, where the oldest pictures give
/// way first and those of the question asked now stay.
pub(crate) fn append(
    messages: &mut Vec<ProviderMessage>,
    request: BtwRequest,
    limits: ImageLimits,
    folder: &Path,
) {
    let mut origins = vec![crate::image_budget::Origin::default(); messages.len()];
    let mut images = false;
    let mut ask = |messages: &mut Vec<ProviderMessage>, question: &str, attachments, first| {
        // A file that went since it was checked is named, not sent.
        let (content, attachments) = crate::attachments::for_model(
            prompt(question, first),
            attachments,
            &std::collections::HashSet::<String>::new(),
        );
        let content = crate::attachments::with_image_names(content, &attachments, folder);
        images |= !attachments.is_empty();
        messages.push(if attachments.is_empty() {
            ProviderMessage::Text {
                role: "user".into(),
                content,
            }
        } else {
            ProviderMessage::Media {
                role: "user".into(),
                content,
                attachments,
            }
        });
        origins.push(crate::image_budget::Origin {
            turn: Some(TurnId::new()),
            person: true,
            ..Default::default()
        });
    };
    let alone = request.history.is_empty();
    let mut answers = Vec::with_capacity(request.history.len());
    for (index, turn) in request.history.into_iter().enumerate() {
        ask(messages, &turn.question, turn.attachments, index == 0);
        answers.push(messages.len());
        messages.push(ProviderMessage::Text {
            role: "assistant".into(),
            content: turn.answer.trim().to_owned(),
        });
    }
    ask(messages, &request.question, request.attachments, alone);
    for answer in answers {
        origins.insert(answer, crate::image_budget::Origin::default());
    }
    if images {
        crate::image_budget::bound(messages, &origins, limits);
    }
}

/// The system prompt: the agent's scaffold plus standing instructions, with
/// `ultracode` the Ultracode section of an Ultracode turn. The memory index
/// and hook context change between turns, so they reach the model as stored
/// turn reminders instead (see `turn_context`).
pub(crate) fn system(
    mut base: String,
    project: &str,
    ultracode: Option<&str>,
    structured: bool,
) -> String {
    if !project.is_empty() {
        base.push_str("\n\nProject and global instructions:\n");
        base.push_str(project);
    }
    if let Some(section) = ultracode {
        base.push_str("\n\n");
        base.push_str(section);
    }
    if structured {
        base.push_str("\n\nIMPORTANT: This turn requires structured output. Use the StructuredOutput tool for the final answer. Do not finish with plain text; other tools may be used first when needed.");
    }
    base
}

pub(crate) const LAZY_INSTRUCTIONS: &str = "\n\nSome optional tool schemas are deferred to protect the model context. If a required capability is missing, call load_tool with exact ids, wildcard patterns, functional groups, or descriptive search terms; use the loaded tool on the following round.";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    fn text(value: &str) -> ProviderMessage {
        ProviderMessage::Text {
            role: "user".into(),
            content: value.into(),
        }
    }
    fn call(id: &str) -> ProviderMessage {
        ProviderMessage::ToolCall {
            call_id: id.into(),
            name: "fixture".into(),
            arguments: json!({}),
            provider_metadata: Value::Null,
        }
    }
    fn result(id: &str) -> ProviderMessage {
        ProviderMessage::ToolResult {
            call_id: id.into(),
            name: "fixture".into(),
            output: "done".into(),
            is_error: false,
            attachments: vec![],
        }
    }
    /// Takes two images in a request and is never asked anything.
    struct TwoImages;

    #[async_trait::async_trait]
    impl ModelProvider for TwoImages {
        fn id(&self) -> &str {
            "fixture"
        }
        fn info(&self) -> haarness_protocol::ProviderInfo {
            haarness_protocol::ProviderInfo {
                id: "fixture".into(),
                name: "Fixture".into(),
                authenticated: true,
                models: Vec::new(),
            }
        }
        fn image_limits(&self, _model: &str) -> crate::ImageLimits {
            crate::ImageLimits {
                count: Some(2),
                ..crate::ImageLimits::default()
            }
        }
        async fn stream(
            &self,
            _: ProviderRequest,
            _: tokio_util::sync::CancellationToken,
        ) -> crate::CoreResult<crate::ProviderStream> {
            unreachable!("a prepared request is only read")
        }
    }

    #[test]
    fn a_side_question_is_prepared_afresh_once_new_images_move_the_cut() {
        let shot = |id: &str| ProviderMessage::ToolResult {
            call_id: id.into(),
            name: "screenshot".into(),
            output: "Screenshot taken".into(),
            is_error: false,
            attachments: vec![format!("data:image/png;name={id}.png;base64,AAAA")],
        };
        let source = vec![text("Look"), call("a"), shot("a")];
        let request = ProviderRequest {
            model: "fixture".into(),
            system: String::new(),
            messages: source.clone(),
            tools: Vec::new(),
            reasoning_effort: None,
            output_schema: None,
            parameters: crate::RequestParameters::default(),
        };
        let (thread, turn) = (ThreadId::new(), TurnId::new());
        let origins = |count: usize| vec![crate::image_budget::Origin::default(); count];
        let mut prepared = PreparedPrompts::default();
        prepared.remember(
            thread,
            turn,
            Arc::new(TwoImages),
            source.clone(),
            Vec::new(),
            request,
        );
        // One more screenshot fits: the prepared request is reused.
        let mut messages = source;
        messages.extend([call("b"), shot("b")]);
        let (_, reused) = prepared
            .request(thread, Some(turn), Vec::new(), &messages, &origins(5))
            .expect("the prepared request is reused");
        assert_eq!(reused.messages, messages);
        // A third passes two images, and the cut would move.
        messages.extend([call("c"), shot("c")]);
        assert!(
            prepared
                .request(thread, Some(turn), Vec::new(), &messages, &origins(7))
                .is_none()
        );
    }

    #[test]
    fn only_a_side_chats_first_question_carries_the_instructions() {
        let first = prompt("  What changed?\n", true);
        assert!(first.starts_with("<btw-side-question>\nWhat changed?\n</btw-side-question>\n\n"));
        assert!(first.contains("every tool call here is refused"));
        assert_eq!(
            prompt("And why?", false),
            "<btw-side-question>\nAnd why?\n</btw-side-question>"
        );
    }

    fn png(name: &str, size: usize) -> String {
        format!("data:image/png;name={name}.png;base64,{}", "A".repeat(size))
    }

    fn turn(question: &str, attachments: Vec<String>, answer: &str) -> haarness_protocol::BtwTurn {
        haarness_protocol::BtwTurn {
            question: question.into(),
            attachments,
            answer: answer.into(),
        }
    }

    #[test]
    fn a_side_chat_puts_each_image_with_the_question_it_was_asked_with() {
        let mut messages = vec![text("Main")];
        append(
            &mut messages,
            BtwRequest {
                question: "And this?".into(),
                attachments: vec![png("second", 4)],
                history: vec![
                    turn("", vec![png("first", 4)], " A chart. "),
                    turn("Thanks", Vec::new(), "Sure."),
                ],
                ..BtwRequest::default()
            },
            ImageLimits::default(),
            Path::new(""),
        );
        assert_eq!(messages.len(), 6);
        assert_eq!(messages[0], text("Main"));
        assert!(
            matches!(&messages[1], ProviderMessage::Media { role, content, attachments }
            if role == "user" && content.contains("attached image alone")
                && content.contains("every tool call here is refused")
                && *attachments == [png("first", 4)])
        );
        assert!(
            matches!(&messages[2], ProviderMessage::Text { role, content }
            if role == "assistant" && content == "A chart.")
        );
        assert_eq!(
            messages[3],
            text("<btw-side-question>\nThanks\n</btw-side-question>")
        );
        assert!(
            matches!(&messages[5], ProviderMessage::Media { content, attachments, .. }
            if content == "<btw-side-question>\nAnd this?\n</btw-side-question>\n[Attached image: second.png, sent without a file path]"
                && *attachments == [png("second", 4)])
        );
    }

    #[test]
    fn the_newest_side_images_stay_when_a_request_holds_too_many() {
        let limits = ImageLimits {
            count: Some(2),
            ..ImageLimits::default()
        };
        let mut messages = vec![ProviderMessage::Media {
            role: "user".into(),
            content: "Main".into(),
            attachments: vec![png("main", 4)],
        }];
        let question = |history| BtwRequest {
            question: "This?".into(),
            attachments: vec![png("now", 4)],
            history,
            ..BtwRequest::default()
        };
        // Two fit, and the chat's own picture is left as it was.
        let mut two = messages.clone();
        append(&mut two, question(Vec::new()), limits, Path::new(""));
        assert_eq!(two[0], messages[0]);
        // A third does not: the oldest are named instead, the one asked about stays.
        append(
            &mut messages,
            question(vec![turn("Before?", vec![png("before", 4)], "Yes.")]),
            limits,
            Path::new(""),
        );
        assert!(matches!(&messages[0], ProviderMessage::Text { content, .. }
            if content.contains("main.png omitted")));
        assert!(
            matches!(&messages[3], ProviderMessage::Media { attachments, .. }
            if *attachments == [png("now", 4)])
        );
    }

    #[test]
    fn side_snapshot_stops_at_the_first_unfinished_call_and_retains_settled_pairs() {
        let settled_prefix = vec![text("User instruction"), call("done"), result("done")];
        let mut input = settled_prefix.clone();
        input.extend([
            call("running"),
            text("Queued instruction"),
            call("later"),
            result("later"),
        ]);
        assert_eq!(settled(input.clone()), settled_prefix);
        input.push(result("running"));
        assert_eq!(settled(input.clone()), input);
    }
}
