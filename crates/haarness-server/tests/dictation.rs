//! Dictated words are tidied by a light model of the chat's provider, and
//! come back as they were whenever that does not work out.
use async_trait::async_trait;
use futures::{StreamExt, stream};
use haarness_core::{
    AgentRuntime, CoreError, CoreResult, DICTATION_PROMPT, EmptyToolRegistry, EventBus,
    ModelProvider, ProviderEvent, ProviderMessage, ProviderRequest, ProviderStream, RuntimeConfig,
    StaticProviderRegistry,
};
use haarness_protocol::{
    DICTATION_POLISH_LIMIT, DictationPolishRequest, DictationPolishResponse, ModelInfo,
    ProviderInfo,
};
use haarness_store::SqliteStore;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
enum Answer {
    Text(&'static str),
    /// Ends at the output limit after the text.
    Cut(&'static str),
    Fail,
    /// Nothing until the request is cancelled.
    Silent,
}

struct Speech {
    id: &'static str,
    authenticated: bool,
    /// By model; one not listed is not offered.
    answers: HashMap<&'static str, Answer>,
    requests: Mutex<Vec<(ProviderRequest, CancellationToken)>>,
}

impl Speech {
    fn new(id: &'static str, answers: &[(&'static str, Answer)]) -> Self {
        Self {
            id,
            authenticated: true,
            answers: answers.iter().cloned().collect(),
            requests: Mutex::default(),
        }
    }
    fn asked(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|(request, _)| request.model.clone())
            .collect()
    }
}

#[async_trait]
impl ModelProvider for Speech {
    fn id(&self) -> &str {
        self.id
    }
    fn info(&self) -> ProviderInfo {
        ProviderInfo {
            id: self.id.into(),
            name: self.id.into(),
            authenticated: self.authenticated,
            models: self
                .answers
                .keys()
                .map(|id| ModelInfo {
                    id: (*id).into(),
                    display_name: (*id).into(),
                    reasoning: true,
                    reasoning_efforts: vec!["minimal".into(), "high".into()],
                    images: false,
                    video: false,
                    tools: true,
                    context_window: None,
                    max_output_tokens: Some(64_000),
                    pricing: None,
                    ..ModelInfo::default()
                })
                .collect(),
        }
    }
    async fn stream(
        &self,
        request: ProviderRequest,
        cancel: CancellationToken,
    ) -> CoreResult<ProviderStream> {
        let answer = self.answers[request.model.as_str()].clone();
        self.requests
            .lock()
            .unwrap()
            .push((request, cancel.clone()));
        let (text, reason) = match answer {
            Answer::Text(text) => (text, "stop"),
            Answer::Cut(text) => (text, "length"),
            Answer::Fail => return Err(CoreError::Provider("overloaded".into())),
            Answer::Silent => {
                return Ok(stream::once(async move {
                    cancel.cancelled().await;
                    Err(CoreError::Cancelled)
                })
                .boxed());
            }
        };
        Ok(stream::iter(vec![
            Ok(ProviderEvent::TextDelta(text.into())),
            Ok(ProviderEvent::Finished {
                reason: reason.into(),
            }),
        ])
        .boxed())
    }
}

fn runtime(providers: &[Arc<Speech>], config: RuntimeConfig) -> AgentRuntime {
    AgentRuntime::with_config(
        Arc::new(SqliteStore::in_memory().unwrap()),
        Arc::new(StaticProviderRegistry::new(
            providers
                .iter()
                .map(|provider| provider.clone() as Arc<dyn ModelProvider>),
        )),
        Arc::new(EmptyToolRegistry),
        EventBus::new(16),
        std::env::temp_dir(),
        String::new(),
        config,
    )
}

fn request(text: &str) -> DictationPolishRequest {
    DictationPolishRequest {
        text: text.into(),
        provider: Some("speech".into()),
        model: Some("large".into()),
    }
}

fn answer(text: &str, polished: bool) -> DictationPolishResponse {
    DictationPolishResponse {
        text: text.into(),
        polished,
    }
}

const HEARD: &str = "their going too open src/main.rs tomorrow";
const WRITTEN: &str = "They're going to open src/main.rs tomorrow.";

#[tokio::test]
async fn the_light_model_tidies_the_words_in_one_bare_request() {
    let provider = Arc::new(Speech::new(
        "speech",
        &[
            ("large", Answer::Fail),
            ("small-mini", Answer::Text(WRITTEN)),
        ],
    ));
    let runtime = runtime(std::slice::from_ref(&provider), RuntimeConfig::default());
    assert_eq!(
        runtime.polish_dictation(request(HEARD)).await.unwrap(),
        answer(WRITTEN, true)
    );
    let requests = provider.requests.lock().unwrap();
    let [(sent, _)] = &requests[..] else {
        panic!("one request, not {}", requests.len());
    };
    assert_eq!(sent.model, "small-mini");
    assert_eq!(sent.system, DICTATION_PROMPT);
    assert!(sent.tools.is_empty());
    assert_eq!(sent.reasoning_effort.as_deref(), Some("minimal"));
    assert_eq!(sent.parameters.max_output_tokens, Some(4_096));
    // Quoted, so words that ask for something are copied, not answered.
    assert!(
        matches!(&sent.messages[..], [ProviderMessage::Text { role, content }]
        if role == "user" && *content == format!("<dictation>\n{HEARD}\n</dictation>"))
    );
}

#[tokio::test]
async fn the_chats_own_model_answers_when_the_light_one_cannot() {
    let provider = Arc::new(Speech::new(
        "speech",
        &[
            ("large", Answer::Text(WRITTEN)),
            ("small-mini", Answer::Fail),
        ],
    ));
    let runtime = runtime(std::slice::from_ref(&provider), RuntimeConfig::default());
    assert_eq!(
        runtime.polish_dictation(request(HEARD)).await.unwrap(),
        answer(WRITTEN, true)
    );
    assert_eq!(provider.asked(), ["small-mini", "large"]);
}

#[tokio::test]
async fn a_small_model_of_another_provider_never_hears_the_words() {
    let chat = Arc::new(Speech::new("speech", &[("large", Answer::Text(WRITTEN))]));
    let other = Arc::new(Speech::new("other", &[("tiny", Answer::Text(WRITTEN))]));
    let config = RuntimeConfig {
        small_model: Some("other/tiny".into()),
        ..Default::default()
    };
    let runtime = runtime(&[chat.clone(), other.clone()], config);
    assert!(
        runtime
            .polish_dictation(request(HEARD))
            .await
            .unwrap()
            .polished
    );
    assert_eq!(chat.asked(), ["large"]);
    assert!(other.asked().is_empty());
}

#[tokio::test]
async fn a_failure_or_an_answer_that_says_something_else_keeps_the_words() {
    for reply in [
        Answer::Fail,
        Answer::Text(""),
        Answer::Text("Sure! Which file should I open tomorrow?"),
        Answer::Text("They're going to open the main file tomorrow."),
        Answer::Cut(WRITTEN),
    ] {
        let provider = Arc::new(Speech::new("speech", &[("large", reply)]));
        let runtime = runtime(&[provider], RuntimeConfig::default());
        assert_eq!(
            runtime.polish_dictation(request(HEARD)).await.unwrap(),
            answer(HEARD, false)
        );
    }
}

#[tokio::test]
async fn without_a_provider_to_ask_the_words_come_back_at_once() {
    let signed_out = Arc::new(Speech {
        authenticated: false,
        ..Speech::new("speech", &[("large", Answer::Text(WRITTEN))])
    });
    let runtime = runtime(std::slice::from_ref(&signed_out), RuntimeConfig::default());
    assert_eq!(
        runtime.polish_dictation(request(HEARD)).await.unwrap(),
        answer(HEARD, false)
    );
    for provider in [None, Some("missing".to_owned())] {
        let request = DictationPolishRequest {
            provider,
            model: None,
            text: HEARD.into(),
        };
        assert_eq!(
            runtime.polish_dictation(request).await.unwrap(),
            answer(HEARD, false)
        );
    }
    assert!(signed_out.asked().is_empty());
}

#[tokio::test]
async fn a_chat_that_names_no_provider_uses_the_default_one() {
    let provider = Arc::new(Speech::new("speech", &[("large", Answer::Text(WRITTEN))]));
    let config = RuntimeConfig {
        default_provider: Some("speech".into()),
        default_model: Some("large".into()),
        ..Default::default()
    };
    let runtime = runtime(std::slice::from_ref(&provider), config);
    let request = DictationPolishRequest {
        text: HEARD.into(),
        ..Default::default()
    };
    assert!(runtime.polish_dictation(request).await.unwrap().polished);
    assert_eq!(provider.asked(), ["large"]);
}

#[tokio::test]
async fn a_silent_provider_is_given_up_within_seconds_and_its_request_ends() {
    let provider = Arc::new(Speech::new("speech", &[("large", Answer::Silent)]));
    let runtime = runtime(std::slice::from_ref(&provider), RuntimeConfig::default());
    let started = Instant::now();
    assert_eq!(
        runtime.polish_dictation(request(HEARD)).await.unwrap(),
        answer(HEARD, false)
    );
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_secs(3) && waited < Duration::from_secs(20),
        "{waited:?}"
    );
    assert!(provider.requests.lock().unwrap()[0].1.is_cancelled());
}

#[tokio::test]
async fn only_words_that_can_be_answered_are_taken() {
    let provider = Arc::new(Speech::new("speech", &[("large", Answer::Text(WRITTEN))]));
    let runtime = runtime(std::slice::from_ref(&provider), RuntimeConfig::default());
    for text in ["", "  \n", &"a".repeat(DICTATION_POLISH_LIMIT + 1)] {
        let error = runtime.polish_dictation(request(text)).await.unwrap_err();
        assert!(matches!(error, CoreError::Invalid(_)), "{error}");
    }
    assert!(provider.asked().is_empty());
}
