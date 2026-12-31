//! Pengby Model Runner as a provider: found by itself while it runs, with
//! what it knows of each of its models.
//!
//! Its OpenAI-style list names the models and nothing more. Its own list
//! (`/api/v1/models`) says whether one calls tools, thinks, reads images or
//! only makes embeddings, and how long a context it takes.

use crate::{
    CompatibleInstance, CompatibleModelDefaults, ProviderHeaders, accepts_connections,
    openai_compatible::{SMALL_MODEL_BILLIONS, billions_of_parameters},
};
use haarness_protocol::{ModelInfo, ModelPricing, RUNNER_NAME, RUNNER_PROVIDER, RunnerAddress};
use reqwest::header::HeaderMap;
use serde_json::Value;
use std::{collections::HashSet, time::Duration};

/// The runner at `address`, when it runs there and lists its models.
pub(crate) async fn detect(
    client: &reqwest::Client,
    address: &RunnerAddress,
) -> Option<CompatibleInstance> {
    let root = &address.url;
    if !accepts_connections(root).await {
        return None;
    }
    let token = address.token();
    let mut request = client.get(format!("{root}/v1/models"));
    if let Some(token) = &token {
        request = request.bearer_auth(token);
    }
    let body: Value = request
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()?;
    let models = body["data"]
        .as_array()?
        .iter()
        .filter_map(|entry| entry["id"].as_str())
        .map(str::to_owned)
        .collect();
    Some(CompatibleInstance {
        id: RUNNER_PROVIDER.into(),
        name: RUNNER_NAME.into(),
        base_url: format!("{root}/v1"),
        api_key: token,
        models,
        discover_models: true,
        server_output_limit: false,
        replay_observed_reasoning: true,
        model_defaults: CompatibleModelDefaults::default(),
        assume_authenticated: true,
        headers: ProviderHeaders::default(),
    })
}

/// The runner's own list of its models, asked with `headers`, which sign in.
/// Empty from a runner that does not answer it.
pub(crate) async fn own_list(
    client: &reqwest::Client,
    root: &str,
    headers: HeaderMap,
) -> Vec<Value> {
    let answer = async {
        client
            .get(format!("{root}/api/v1/models"))
            .headers(headers)
            .timeout(Duration::from_secs(3))
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .json::<Value>()
            .await
            .ok()
    };
    match answer.await {
        Some(Value::Array(models)) => models,
        Some(mut body) => match body["models"].take() {
            Value::Array(models) => models,
            _ => Vec::new(),
        },
        None => Vec::new(),
    }
}

/// `models` with what `details`, the runner's own list, knows of them. A
/// model that only makes embeddings can't chat and is left out. They run on
/// the person's computers, so they cost nothing. Also the models too small
/// to follow an agent's instructions.
pub(crate) fn with_details(
    models: Vec<ModelInfo>,
    details: &[Value],
) -> (Vec<ModelInfo>, HashSet<String>) {
    let mut weak = HashSet::new();
    let models = models
        .into_iter()
        .filter_map(|mut model| {
            // Of a model here in two formats, the one in memory answers.
            let copies = || {
                details
                    .iter()
                    .filter(|entry| entry["id"] == model.id.as_str())
            };
            let entry = copies()
                .find(|entry| entry["loaded"].is_object())
                .or_else(|| copies().next());
            if let Some(entry) = entry {
                if able(entry, "embeddings") == Some(true) {
                    return None;
                }
                apply(&mut model, entry);
            }
            if billions(&model.id, entry).is_some_and(|billions| billions < SMALL_MODEL_BILLIONS) {
                weak.insert(model.id.clone());
            }
            model.pricing.get_or_insert(ModelPricing {
                input: 0.0,
                output: 0.0,
                cache_read: 0.0,
                cache_write: 0.0,
                long_context: None,
            });
            Some(model)
        })
        .collect();
    (models, weak)
}

/// A model's parameters in billions: as its entry counts them, else as its
/// name says after the colon (`qwen3:0.6b`).
fn billions(id: &str, entry: Option<&Value>) -> Option<f64> {
    entry
        .and_then(|entry| entry["parameters"].as_u64())
        .map(|count| count.to_string())
        .or_else(|| id.rsplit_once(':').map(|(_, size)| size.to_owned()))
        .and_then(|size| billions_of_parameters(&size))
}

/// Whether a model can do `what`, as its entry says under `capabilities` or
/// as `supports_<what>`.
fn able(entry: &Value, what: &str) -> Option<bool> {
    entry["capabilities"][what]
        .as_bool()
        .or_else(|| entry[format!("supports_{what}")].as_bool())
}

fn apply(model: &mut ModelInfo, entry: &Value) {
    if let Some(name) = entry["name"].as_str().filter(|name| !name.is_empty()) {
        name.clone_into(&mut model.display_name);
    }
    if let Some(tools) = able(entry, "tools") {
        model.tools = tools;
    }
    if let Some(images) = able(entry, "vision") {
        model.images = images;
    }
    if let Some(reasoning) = able(entry, "reasoning") {
        model.reasoning = reasoning;
        // It thinks as its template has it: the runner names no levels.
        model.reasoning_efforts.clear();
        if let Some(levels) = entry["reasoning_efforts"].as_array().filter(|_| reasoning) {
            model.reasoning_efforts = levels
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
        }
    }
    // What it is loaded with, when that is less than it could take.
    let window = entry["loaded"]["context_length"]
        .as_u64()
        .or_else(|| entry["context_length"].as_u64())
        .filter(|tokens| *tokens > 0);
    if window.is_some() {
        model.context_window = window;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OpenAiCompatibleProvider;
    use axum::{Json, Router, http::StatusCode, response::IntoResponse, routing::get};
    use haarness_core::ModelProvider;
    use serde_json::json;

    /// A runner that wants `token` and knows its models as `details` says.
    async fn runner(token: Option<&'static str>, details: Option<Value>) -> String {
        let signed_in = move |headers: &HeaderMap| {
            let sent = headers
                .get("authorization")
                .and_then(|value| value.to_str().ok());
            sent.map(str::to_owned) == token.map(|token| format!("Bearer {token}"))
        };
        let app = Router::new()
            .route(
                "/v1/models",
                get(move |headers: HeaderMap| async move {
                    if !signed_in(&headers) {
                        return StatusCode::UNAUTHORIZED.into_response();
                    }
                    Json(json!({"object": "list", "data": [
                        {"id": "nomic-embed:v1.5", "object": "model"},
                        {"id": "qwen3:0.6b", "object": "model"},
                        {"id": "qwen3:8b", "object": "model"},
                    ]}))
                    .into_response()
                }),
            )
            .route(
                "/api/v1/models",
                get(move |headers: HeaderMap| async move {
                    match details {
                        Some(details) if signed_in(&headers) => Json(details).into_response(),
                        Some(_) => StatusCode::UNAUTHORIZED.into_response(),
                        None => StatusCode::NOT_FOUND.into_response(),
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let root = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        root
    }

    fn details() -> Value {
        json!([
            {
                "id": "qwen3:8b", "format": "mlx", "engine": "mlx", "context_length": 40_960,
                "parameters": 8_190_735_360_u64,
                "capabilities": {"tools": true, "reasoning": true, "vision": false, "embeddings": false},
            },
            {
                "id": "qwen3:0.6b", "format": "gguf", "engine": "ggml", "context_length": 32_768,
                "parameters": 596_049_920, "supports_tools": true, "supports_reasoning": false,
            },
            {
                "id": "nomic-embed:v1.5", "format": "gguf", "context_length": 2_048,
                "capabilities": {"tools": false, "reasoning": false, "vision": false, "embeddings": true},
            },
        ])
    }

    fn at(url: String, token: Option<&str>) -> (RunnerAddress, tempfile::TempDir) {
        let home = tempfile::tempdir().unwrap();
        if let Some(token) = token {
            std::fs::write(home.path().join("token"), format!("{token}\n")).unwrap();
        }
        let address = RunnerAddress {
            url,
            home: Some(home.path().to_owned()),
        };
        (address, home)
    }

    async fn listed(address: &RunnerAddress) -> Vec<ModelInfo> {
        let instance = detect(&reqwest::Client::new(), address).await.unwrap();
        assert_eq!(instance.id, "pengby-runner");
        assert_eq!(instance.base_url, format!("{}/v1", address.url));
        assert_eq!(instance.api_key, address.token());
        let provider = OpenAiCompatibleProvider::new(instance)
            .discover_models()
            .await;
        let info = provider.info();
        assert!(info.authenticated, "nothing to sign in to");
        assert_eq!(info.name, "Pengby Model Runner");
        info.models
    }

    /// Its token comes from its home folder, and each model says what the
    /// runner's own list knows, wrapped in an object or not.
    #[tokio::test]
    async fn a_running_runner_is_found_with_its_token_and_what_its_models_can_do() {
        for details in [details(), json!({"models": details()})] {
            let (address, _home) = at(runner(Some("s3cret"), Some(details)).await, Some("s3cret"));
            let models = listed(&address).await;
            let ids: Vec<_> = models.iter().map(|model| model.id.as_str()).collect();
            // No embeddings, and a new chat starts on one that can work.
            assert_eq!(ids, ["qwen3:8b", "qwen3:0.6b"]);
            let (large, small) = (&models[0], &models[1]);
            assert!(large.tools && large.reasoning && !large.images);
            assert_eq!(large.context_window, Some(40_960));
            assert!(large.pricing.is_some_and(|price| price.input == 0.0));
            assert!(small.tools && !small.reasoning);
            assert!(small.reasoning_efforts.is_empty());
            assert_eq!(small.context_window, Some(32_768));
        }
    }

    #[tokio::test]
    async fn models_are_listed_though_the_runner_says_nothing_more_of_them() {
        let (address, _home) = at(runner(None, None).await, None);
        let ids: Vec<_> = listed(&address)
            .await
            .into_iter()
            .map(|model| model.id)
            .collect();
        assert!(ids.contains(&"qwen3:8b".to_owned()), "{ids:?}");
    }

    #[tokio::test]
    async fn no_runner_and_one_that_refuses_the_token_are_no_provider() {
        let client = reqwest::Client::new();
        // A port nothing listens on any more.
        let gone = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://{}", listener.local_addr().unwrap())
        };
        let (address, _home) = at(gone, Some("s3cret"));
        assert!(detect(&client, &address).await.is_none());
        let (address, _home) = at(runner(Some("s3cret"), None).await, Some("old"));
        assert!(detect(&client, &address).await.is_none());
    }

    fn bare() -> ModelInfo {
        ModelInfo {
            id: "qwen3:8b".into(),
            display_name: "qwen3:8b".into(),
            reasoning: false,
            reasoning_efforts: Vec::new(),
            images: false,
            video: false,
            tools: true,
            context_window: None,
            max_output_tokens: None,
            pricing: None,
            ..ModelInfo::default()
        }
    }

    #[test]
    fn a_model_in_two_formats_has_the_room_of_the_one_in_memory() {
        let copies = [
            json!({"id": "qwen3:8b", "format": "gguf", "context_length": 40_960, "loaded": null}),
            json!({"id": "qwen3:8b", "format": "mlx", "context_length": 40_960,
                   "loaded": {"context_length": 16_384}}),
        ];
        let (models, _) = with_details(vec![bare()], &copies);
        assert_eq!(models[0].context_window, Some(16_384));
        let (models, _) = with_details(vec![bare()], &copies[..1]);
        assert_eq!(models[0].context_window, Some(40_960));
    }

    #[test]
    fn a_model_loaded_with_less_room_is_compacted_against_that() {
        let mut model = bare();
        apply(
            &mut model,
            &json!({"context_length": 40_960, "loaded": {"context_length": 16_384}}),
        );
        assert_eq!(model.context_window, Some(16_384));
    }
}
