//! The `llm` builtin: the deployment's one API-key model profile, consulted in-process.
//! It receives the same [`ModelPrompt`] rendering the `claude-code` builtin does — the
//! declaration in the system prompt, the artifact as the user turn, the per-kind output
//! schema as the provider's native structured output — so a component switched between
//! the two transports sees the same question. Every failure the provider returns is no
//! answer; nothing about the trajectory reaches the model.

use std::sync::Arc;
use std::time::Duration;

use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use rig_agent::AgentBuilder;
use rig_agent::agent::OutputMode;
use rig_agent::completion::PromptError;
use rig_core::DynModel;
use rig_core::error::{ErrorKind, ProviderError};
use rig_core::operation::Completion;

use rig_core::providers::{anthropic, gemini, ollama, openai};

use super::consult_with_retries;
use crate::config::{Endpoint, EndpointHost, LlmProfile, LlmProvider, ProfileKey, Token};
use crate::consult::ModelPrompt;
use crate::external::{ConsultGates, NoAnswerReason, Transcript};
use appa_policy::AnnotatorBuiltin;

/// The answer budget: an answer restates at most the artifact (a sanitizer's rewritten
/// body) plus the schema's own overhead, and never less than a short ruling needs.
const MIN_ANSWER_TOKENS: u64 = 4096;
const MAX_ANSWER_TOKENS: u64 = 32_768;
const ANSWER_OVERHEAD_TOKENS: u64 = 1024;

/// The output tokens one consult may spend: sized from the input, and never more than
/// the deployment accepts as an answer body — a token is at least one byte, so an answer
/// within this budget always fits under `max_body_bytes`.
fn answer_budget(input: &str, max_body_bytes: usize) -> u64 {
    (input.len() as u64 / 2 + ANSWER_OVERHEAD_TOKENS)
        .clamp(MIN_ANSWER_TOKENS, MAX_ANSWER_TOKENS)
        .min(max_body_bytes as u64)
}

/// One provider client built from the `[externals.llm]` profile at open, shared by every
/// `builtin = "llm"` entry of the deployment. Its permit pool is the runtime's `llm` gate.
#[derive(Clone)]
pub struct LlmBackend {
    /// `None` for a deferred key: its configuration never serves, and no consult is sent.
    client: Option<LlmClient>,
    model: String,
    timeout: Duration,
    max_body_bytes: usize,
    gates: ConsultGates,
}

/// The providers the builtin speaks to, closed: each is compiled in and dispatched by
/// match. OpenAI goes through the chat-completions API so an OpenAI-compatible `url`
/// works unchanged.
#[derive(Clone)]
enum LlmClient {
    Anthropic(Arc<anthropic::Anthropic>),
    OpenAi(Arc<openai::OpenAI>),
    Gemini(Arc<gemini::Gemini>),
    Ollama(Arc<ollama::Ollama>),
}

#[derive(Debug, thiserror::Error)]
#[error("the [externals.llm] {provider} client cannot be built: {detail}")]
pub struct LlmClientError {
    provider: &'static str,
    detail: String,
}

impl LlmBackend {
    /// Build the provider client once. `max_body_bytes` is the deployment's cap on any
    /// answer, model answers included.
    pub(crate) fn new(
        profile: &LlmProfile,
        max_body_bytes: usize,
        gates: &ConsultGates,
    ) -> Result<LlmBackend, LlmClientError> {
        // Every provider client below builds a reqwest client of rig's own, so the
        // provider must be in place before the first of them is constructed.
        crate::tls::install_crypto_provider();
        let token = match &profile.key {
            Some(ProfileKey::Deferred) => None,
            Some(key) => Some(key.token().map(Token::reveal).unwrap_or_default()),
            None => Some(""),
        };
        let client = match token {
            None => None,
            Some(token) => {
                // A request to loopback must not leave this machine, so it never goes through
                // a proxy. Without a `url`, rig sends Ollama's to localhost.
                let host = match &profile.url {
                    Some(url) => Endpoint::new(url.clone(), None).host(),
                    None if profile.provider == LlmProvider::Ollama => EndpointHost::Loopback,
                    None => EndpointHost::Remote,
                };
                // A redirect would carry the prompt, and a key header reqwest does not know
                // to strip, to a host the profile never named.
                let builder = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
                let builder = match host {
                    EndpointHost::Loopback => builder.no_proxy(),
                    EndpointHost::Remote => builder,
                };
                let http = builder.build().map_err(|error| LlmClientError {
                    provider: profile.provider.as_str(),
                    detail: error.to_string(),
                })?;
                let http = rig_reqwest::ReqwestClient::from(http);
                macro_rules! client {
                    ($config:expr) => {{
                        let mut config = $config;
                        if let Some(url) = &profile.url {
                            config = config.with_base_url(url);
                        }
                        Arc::new(config.connect(http))
                    }};
                }
                Some(match profile.provider {
                    LlmProvider::Anthropic => LlmClient::Anthropic(client!(anthropic::AnthropicConfig::new(token))),
                    LlmProvider::OpenAi => LlmClient::OpenAi(client!(openai::OpenAIConfig::new(token))),
                    LlmProvider::Gemini => LlmClient::Gemini(client!(gemini::GeminiConfig::new(token))),
                    LlmProvider::Ollama => LlmClient::Ollama(client!(ollama::OllamaConfig::new().with_api_key(token))),
                })
            }
        };
        Ok(LlmBackend {
            client,
            model: profile.model.clone(),
            timeout: profile.limits.timeout,
            max_body_bytes,
            gates: gates.clone(),
        })
    }

    /// One consult, retried as [`consult_with_retries`] retries a transient failure.
    pub(crate) async fn consult(
        &self,
        prompt: &ModelPrompt,
        name: &str,
        seen: Option<&mut Transcript>,
    ) -> Result<serde_json::Value, NoAnswerReason> {
        let Some(client) = &self.client else {
            return Err(NoAnswerReason::Unregistered);
        };
        let send = || self.prompt(client, prompt);
        consult_with_retries(
            &self.gates,
            AnnotatorBuiltin::Llm,
            self.timeout,
            self.max_body_bytes,
            name,
            seen,
            send,
        )
        .await
    }

    async fn prompt(&self, client: &LlmClient, prompt: &ModelPrompt) -> Result<String, NoAnswerReason> {
        let max_tokens = answer_budget(&prompt.input, self.max_body_bytes);
        match client {
            LlmClient::Anthropic(client) => run(client.completion(&self.model), prompt, max_tokens),
            LlmClient::OpenAi(client) => run(client.chat(&self.model), prompt, max_tokens),
            LlmClient::Gemini(client) => run(client.completion(&self.model), prompt, max_tokens),
            LlmClient::Ollama(client) => run(client.native_completion(&self.model), prompt, max_tokens),
        }
        .await
        .map_err(|error| {
            tracing::debug!(%error, "the llm consult failed");
            no_answer(error, self.max_body_bytes)
        })
    }
}

/// One fresh, memoryless agent per consult: the preamble and declaration as the system
/// prompt, the artifact as the only user turn, the schema enforced natively. No sampling
/// setting is sent, as `claude -p` sends none: the model's defaults hold, and a model
/// that refuses `temperature` (Anthropic's `claude-sonnet-5`) still answers.
fn run(
    model: impl Into<DynModel<Completion>>,
    prompt: &ModelPrompt,
    max_tokens: u64,
) -> BoxFuture<'_, Result<String, PromptError>> {
    let model = model.into();
    // Bound the provider future here so callers do not inherit Rig's deeply nested types.
    async move {
        let schema = schemars::Schema::try_from(prompt.schema.clone()).expect("every consult schema is a JSON object");
        AgentBuilder::new(model)
            .preamble(&prompt.system)
            .output_schema_raw(schema)
            .output_mode(OutputMode::Native)
            .max_tokens(max_tokens)
            .build()
            .prompt(prompt.input.as_str())
            .await
            .map(|response| response.output())
    }
    .boxed()
}

/// A provider's non-success status is a non-success, however rig carried it; a
/// response rig could not read is malformed; everything else is a transport failure.
fn no_answer(error: PromptError, max_body_bytes: usize) -> NoAnswerReason {
    if let Some(status) = error.provider_response_status() {
        return NoAnswerReason::NonSuccess {
            status: status.as_u16(),
            detail: None,
        };
    }
    match error {
        // Rig validates native output before returning it. Preserve the byte cap
        // and classify a schema refusal as malformed, never a retryable transport error.
        PromptError::OutputSchemaMismatch { output, .. } if output.len() > max_body_bytes => NoAnswerReason::Oversized,
        PromptError::OutputSchemaMismatch { .. } => NoAnswerReason::Malformed,
        PromptError::Provider(ProviderError::Json(_) | ProviderError::Response(_)) => NoAnswerReason::Malformed,
        PromptError::Report(report) if matches!(report.kind, ErrorKind::Json | ErrorKind::Response) => {
            NoAnswerReason::Malformed
        }
        _ => NoAnswerReason::Transport,
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use axum::Router;
    use axum::extract::State;
    use axum::http::HeaderMap;
    use axum::response::IntoResponse;
    use axum::routing::post;

    use super::*;
    use crate::model::{MAX_ATTEMPTS, MIN_ATTEMPT, RETRY_BACKOFF};

    #[derive(Clone)]
    enum StubAnswer {
        Text(String),
        Status(u16),
        /// A 307 to this URL.
        Redirect(String),
        Stall,
    }

    #[derive(Clone)]
    struct Stub {
        answer: Arc<Mutex<StubAnswer>>,
        /// Answered first, one per request, before `answer`.
        script: Arc<Mutex<std::collections::VecDeque<StubAnswer>>>,
        requests: Arc<Mutex<Vec<(HeaderMap, serde_json::Value)>>>,
        in_flight: Arc<AtomicUsize>,
        max_in_flight: Arc<AtomicUsize>,
        delay: Duration,
    }

    impl Stub {
        fn answering(&self, answer: StubAnswer) {
            *self.answer.lock().unwrap() = answer;
        }

        fn requests(&self) -> Vec<(HeaderMap, serde_json::Value)> {
            self.requests.lock().unwrap().clone()
        }
    }

    fn anthropic_reply(text: &str) -> String {
        serde_json::json!({
            "id": "msg_1", "type": "message", "role": "assistant", "model": "test-model",
            "content": [{ "type": "text", "text": text }],
            "stop_reason": "end_turn", "stop_sequence": null,
            "usage": { "input_tokens": 1, "output_tokens": 1 },
        })
        .to_string()
    }

    fn openai_reply(text: &str) -> String {
        serde_json::json!({
            "id": "chatcmpl-1", "object": "chat.completion", "created": 0, "model": "test-model",
            "choices": [{ "index": 0, "message": { "role": "assistant", "content": text }, "logprobs": null, "finish_reason": "stop" }],
            "usage": { "prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2 },
        })
        .to_string()
    }

    fn ollama_reply(text: &str) -> String {
        serde_json::json!({
            "model": "test-model",
            "message": { "role": "assistant", "content": text },
            "done": true,
            "done_reason": "stop",
            "prompt_eval_count": 1,
            "eval_count": 1,
        })
        .to_string()
    }

    fn gemini_reply(text: &str) -> String {
        serde_json::json!({
            "candidates": [{
                "content": { "role": "model", "parts": [{ "text": text }] },
                "finishReason": "STOP",
                "index": 0,
            }],
            "usageMetadata": { "promptTokenCount": 1, "candidatesTokenCount": 1, "totalTokenCount": 2 },
        })
        .to_string()
    }

    /// One provider stub on a loopback port: `reply` renders the answer text in the
    /// provider's own response shape.
    async fn serve(path: &'static str, reply: fn(&str) -> String, delay: Duration) -> (SocketAddr, Stub) {
        let stub = Stub {
            answer: Arc::new(Mutex::new(StubAnswer::Text(String::new()))),
            script: Arc::default(),
            requests: Arc::new(Mutex::new(Vec::new())),
            in_flight: Arc::new(AtomicUsize::new(0)),
            max_in_flight: Arc::new(AtomicUsize::new(0)),
            delay,
        };
        let router = Router::new()
            .route(
                path,
                post(
                    move |State(stub): State<Stub>, headers: HeaderMap, body: String| async move {
                        let flying = stub.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                        stub.max_in_flight.fetch_max(flying, Ordering::SeqCst);
                        let request: serde_json::Value = serde_json::from_str(&body).expect("the request is JSON");
                        stub.requests.lock().unwrap().push((headers, request));
                        tokio::time::sleep(stub.delay).await;
                        let scripted = stub.script.lock().unwrap().pop_front();
                        let answer = scripted.unwrap_or_else(|| stub.answer.lock().unwrap().clone());
                        let response = match answer {
                            StubAnswer::Text(text) => (axum::http::StatusCode::OK, reply(&text)).into_response(),
                            StubAnswer::Status(status) => (
                                axum::http::StatusCode::from_u16(status).expect("a valid status"),
                                "boom".to_string(),
                            )
                                .into_response(),
                            StubAnswer::Redirect(location) => {
                                axum::response::Redirect::temporary(&location).into_response()
                            }
                            StubAnswer::Stall => {
                                tokio::time::sleep(Duration::from_secs(5)).await;
                                (axum::http::StatusCode::OK, reply("{}")).into_response()
                            }
                        };
                        stub.in_flight.fetch_sub(1, Ordering::SeqCst);
                        response
                    },
                ),
            )
            .with_state(stub.clone());
        (crate::test_support::serve(router).await, stub)
    }

    fn profile(provider: LlmProvider, url: Option<String>, token: Option<&str>, max_concurrent: usize) -> LlmProfile {
        LlmProfile {
            provider,
            model: "test-model".to_string(),
            url,
            key: token.map(|token| ProfileKey::Set(Token::new(token.to_string()))),
            limits: crate::config::ModelLimits {
                timeout: Duration::from_millis(1500),
                max_concurrent,
            },
        }
    }

    fn built(provider: LlmProvider, url: String, max_concurrent: usize) -> LlmBackend {
        built_under(provider, url, max_concurrent, 65_536)
    }

    fn built_under(provider: LlmProvider, url: String, max_concurrent: usize, max_body_bytes: usize) -> LlmBackend {
        let gates = ConsultGates::per_runtime();
        gates.resize(AnnotatorBuiltin::Llm, max_concurrent);
        LlmBackend::new(
            &profile(provider, Some(url), Some("sekret"), max_concurrent),
            max_body_bytes,
            &gates,
        )
        .expect("the backend builds")
    }

    fn prompt() -> ModelPrompt {
        ModelPrompt {
            system: "You rule on one call.\n{\"hint\":\"only reads\",\"permits\":{}}".to_string(),
            input: "{\"tool\":\"read\",\"arguments\":{\"path\":\"a\"},\"requirements\":[]}".to_string(),
            schema: serde_json::json!({
                "type": "object",
                "properties": { "ruling": { "type": "string", "enum": ["approve", "deny"] } },
                "required": ["ruling"],
                "additionalProperties": false,
            }),
        }
    }

    /// A message body as the provider spells it: a string, or text blocks.
    fn text_of(content: &serde_json::Value) -> String {
        match content {
            serde_json::Value::String(text) => text.clone(),
            serde_json::Value::Array(blocks) => blocks
                .iter()
                .map(|block| block["text"].as_str().unwrap_or_default())
                .collect::<Vec<_>>()
                .join(""),
            other => panic!("content is neither text nor blocks: {other}"),
        }
    }

    fn property_names(schema: &serde_json::Value) -> Vec<String> {
        schema["properties"]
            .as_object()
            .expect("the schema has properties")
            .keys()
            .cloned()
            .collect()
    }

    /// A backend built from a deferred key sends nothing: its configuration never serves,
    /// and a consult that reaches it anyway has no answer.
    #[tokio::test]
    async fn a_deferred_key_sends_no_consult() {
        let (addr, stub) = serve("/v1/messages", anthropic_reply, Duration::ZERO).await;
        let mut deferred = profile(LlmProvider::Anthropic, Some(format!("http://{addr}")), None, 4);
        deferred.key = Some(ProfileKey::Deferred);
        let backend = LlmBackend::new(&deferred, 65_536, &ConsultGates::per_runtime()).expect("the backend builds");

        assert_eq!(
            backend.consult(&prompt(), "judge", None).await,
            Err(NoAnswerReason::Unregistered)
        );
        assert!(stub.requests().is_empty());
    }

    #[tokio::test]
    async fn an_anthropic_consult_carries_the_prompt_the_schema_and_the_key() {
        let (addr, stub) = serve("/v1/messages", anthropic_reply, Duration::ZERO).await;
        stub.answering(StubAnswer::Text("{\"ruling\":\"approve\"}".to_string()));
        let backend = built(LlmProvider::Anthropic, format!("http://{addr}"), 4);

        let answer = backend.consult(&prompt(), "judge", None).await;
        assert_eq!(answer, Ok(serde_json::json!({ "ruling": "approve" })));

        let requests = stub.requests();
        assert_eq!(requests.len(), 1);
        let (headers, body) = &requests[0];
        assert_eq!(headers["x-api-key"], "sekret");
        assert_eq!(body["model"], "test-model");
        assert_eq!(text_of(&body["system"]), prompt().system);
        assert_eq!(body["messages"].as_array().map(Vec::len), Some(1));
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(text_of(&body["messages"][0]["content"]), prompt().input);
        assert_eq!(body["output_config"]["format"]["type"], "json_schema");
        assert_eq!(
            property_names(&body["output_config"]["format"]["schema"]),
            property_names(&prompt().schema)
        );
        assert!(body["max_tokens"].as_u64().is_some_and(|n| n >= MIN_ANSWER_TOKENS));
        assert!(body.get("temperature").is_none(), "some models refuse any temperature");
        assert!(
            body.get("tools")
                .is_none_or(|tools| tools.as_array().is_none_or(Vec::is_empty))
        );
    }

    #[tokio::test]
    async fn an_openai_consult_uses_chat_completions_with_a_response_format() {
        let (addr, stub) = serve("/v1/chat/completions", openai_reply, Duration::ZERO).await;
        stub.answering(StubAnswer::Text("{\"ruling\":\"deny\"}".to_string()));
        let backend = built(LlmProvider::OpenAi, format!("http://{addr}/v1"), 4);

        let answer = backend.consult(&prompt(), "judge", None).await;
        assert_eq!(answer, Ok(serde_json::json!({ "ruling": "deny" })));

        let requests = stub.requests();
        assert_eq!(requests.len(), 1);
        let (headers, body) = &requests[0];
        assert_eq!(headers["authorization"], "Bearer sekret");
        assert_eq!(body["model"], "test-model");
        let messages = body["messages"].as_array().expect("messages");
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(text_of(&messages[0]["content"]), prompt().system);
        assert_eq!(messages[1]["role"], "user");
        assert_eq!(text_of(&messages[1]["content"]), prompt().input);
        assert!(body.get("temperature").is_none(), "some models refuse any temperature");
        assert_eq!(body["response_format"]["type"], "json_schema");
        assert_eq!(
            property_names(&body["response_format"]["json_schema"]["schema"]),
            property_names(&prompt().schema)
        );
    }

    #[tokio::test]
    async fn an_ollama_consult_keeps_the_native_route_and_output_schema() {
        let (addr, stub) = serve("/api/chat", ollama_reply, Duration::ZERO).await;
        stub.answering(StubAnswer::Text(APPROVE.to_string()));
        let backend = built(LlmProvider::Ollama, format!("http://{addr}"), 4);

        assert_eq!(
            backend.consult(&prompt(), "judge", None).await,
            Ok(serde_json::json!({ "ruling": "approve" }))
        );
        let requests = stub.requests();
        assert_eq!(requests.len(), 1);
        let (headers, body) = &requests[0];
        assert_eq!(headers["authorization"], "Bearer sekret");
        assert_eq!(body["model"], "test-model");
        assert_eq!(body["messages"][0]["content"], prompt().system);
        assert_eq!(body["messages"][1]["content"], prompt().input);
        assert_eq!(property_names(&body["format"]), property_names(&prompt().schema));
        assert!(
            body["options"]["num_predict"]
                .as_u64()
                .is_some_and(|n| n >= MIN_ANSWER_TOKENS)
        );
    }

    #[tokio::test]
    async fn a_gemini_consult_keeps_generate_content_and_native_structured_output() {
        let (addr, stub) = serve(
            "/v1beta/models/test-model:generateContent",
            gemini_reply,
            Duration::ZERO,
        )
        .await;
        stub.answering(StubAnswer::Text(APPROVE.to_string()));
        let backend = built(LlmProvider::Gemini, format!("http://{addr}"), 4);

        assert_eq!(
            backend.consult(&prompt(), "judge", None).await,
            Ok(serde_json::json!({ "ruling": "approve" }))
        );
        let requests = stub.requests();
        assert_eq!(requests.len(), 1);
        let (_, body) = &requests[0];
        assert_eq!(text_of(&body["systemInstruction"]["parts"]), prompt().system);
        assert_eq!(text_of(&body["contents"][0]["parts"]), prompt().input);
        assert_eq!(body["generationConfig"]["responseMimeType"], "application/json");
        assert_eq!(
            property_names(&body["generationConfig"]["responseJsonSchema"]),
            property_names(&prompt().schema)
        );
        assert!(
            body["generationConfig"]["maxOutputTokens"]
                .as_u64()
                .is_some_and(|n| n >= MIN_ANSWER_TOKENS)
        );
    }

    #[test]
    fn gemini_and_ollama_profiles_build_without_a_network() {
        let gemini = profile(LlmProvider::Gemini, None, Some("sekret"), 2);
        assert!(LlmBackend::new(&gemini, 65_536, &ConsultGates::per_runtime()).is_ok());
        let ollama = profile(LlmProvider::Ollama, None, None, 2);
        assert!(LlmBackend::new(&ollama, 65_536, &ConsultGates::per_runtime()).is_ok());
        let pinned = profile(LlmProvider::Ollama, Some("http://127.0.0.1:11434".to_string()), None, 2);
        assert!(LlmBackend::new(&pinned, 65_536, &ConsultGates::per_runtime()).is_ok());
    }

    #[tokio::test]
    async fn stalled_and_unreachable_providers_give_no_answer() {
        // Retry exhaustion is covered by the status table. Keep this budget below a retry.
        let (backend, _) = scripted(vec![StubAnswer::Stall], RETRY_BACKOFF).await;
        let started = std::time::Instant::now();
        assert_eq!(
            backend.consult(&prompt(), "judge", None).await,
            Err(NoAnswerReason::Timeout)
        );
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "the profile's own budget bounds the consult"
        );

        let closed = std::net::TcpListener::bind("127.0.0.1:0").expect("a port binds");
        let unreachable = format!("http://{}", closed.local_addr().expect("the address reads"));
        drop(closed);
        let mut backend = built(LlmProvider::Anthropic, unreachable, 4);
        backend.timeout = RETRY_BACKOFF;
        assert_eq!(
            backend.consult(&prompt(), "judge", None).await,
            Err(NoAnswerReason::Transport)
        );
    }

    #[tokio::test]
    async fn invalid_native_output_is_not_retried_and_its_limit_counts_bytes() {
        let (addr, stub) = serve("/v1/messages", anthropic_reply, Duration::ZERO).await;
        let backend = built_under(LlmProvider::Anthropic, format!("http://{addr}"), 4, 48);

        stub.answering(StubAnswer::Text("{\"ruling\":\"approve\"}".to_string()));
        assert_eq!(
            backend.consult(&prompt(), "judge", None).await,
            Ok(serde_json::json!({ "ruling": "approve" }))
        );
        assert_eq!(stub.requests()[0].1["max_tokens"], 48, "a token is at least a byte");

        for text in ["not json", r#"{"ruling":"unknown"}"#] {
            stub.answering(StubAnswer::Text(text.to_string()));
            let before = stub.requests().len();
            assert_eq!(
                backend.consult(&prompt(), "judge", None).await,
                Err(NoAnswerReason::Malformed)
            );
            assert_eq!(stub.requests().len(), before + 1, "invalid output is not transient");
        }

        let text = format!("{{\"ruling\":\"approve\",\"reason\":\"{}\"}}", "é".repeat(12));
        assert!(text.chars().count() < 48 && text.len() > 48);
        stub.answering(StubAnswer::Text(text));
        let before = stub.requests().len();
        assert_eq!(
            backend.consult(&prompt(), "judge", None).await,
            Err(NoAnswerReason::Oversized)
        );
        assert_eq!(stub.requests().len(), before + 1, "oversized output is not transient");
    }

    /// Each runtime's `llm` gate bounds its backend's consults: a runtime allowing one consult
    /// at a time is not widened by another allowing two, nor narrows it.
    #[tokio::test]
    async fn each_runtime_bounds_its_llm_consults_by_its_own_gate() {
        let (narrow_addr, narrow_stub) = serve("/v1/messages", anthropic_reply, Duration::from_millis(100)).await;
        let (wide_addr, wide_stub) = serve("/v1/messages", anthropic_reply, Duration::from_millis(100)).await;
        for stub in [&narrow_stub, &wide_stub] {
            stub.answering(StubAnswer::Text("{\"ruling\":\"approve\"}".to_string()));
        }
        let narrow = built(LlmProvider::Anthropic, format!("http://{narrow_addr}"), 1);
        let wide = built(LlmProvider::Anthropic, format!("http://{wide_addr}"), 2);

        let ask = prompt();
        let answers = futures_util::future::join_all([
            narrow.consult(&ask, "judge", None),
            wide.consult(&ask, "judge", None),
            narrow.consult(&ask, "judge", None),
            wide.consult(&ask, "judge", None),
            narrow.consult(&ask, "judge", None),
            wide.consult(&ask, "judge", None),
        ])
        .await;
        assert!(answers.iter().all(Result::is_ok), "{answers:?}");
        assert_eq!(narrow_stub.max_in_flight.load(Ordering::SeqCst), 1);
        assert_eq!(wide_stub.max_in_flight.load(Ordering::SeqCst), 2);
    }

    const APPROVE: &str = "{\"ruling\":\"approve\"}";

    /// A backend over a fresh stub that answers `script` in order, then approves.
    async fn scripted(script: Vec<StubAnswer>, timeout: Duration) -> (LlmBackend, Stub) {
        let (addr, stub) = serve("/v1/messages", anthropic_reply, Duration::ZERO).await;
        stub.answering(StubAnswer::Text(APPROVE.to_string()));
        stub.script.lock().unwrap().extend(script);
        let mut backend = built(LlmProvider::Anthropic, format!("http://{addr}"), 1);
        backend.timeout = timeout;
        (backend, stub)
    }

    /// A 429 or a 5xx is retried, at most [`MAX_ATTEMPTS`] attempts in all, and
    /// only while the budget leaves room for another attempt; any other failure is not.
    #[tokio::test]
    async fn only_a_transient_failure_is_retried_within_the_budget() {
        let failed = |status| Err(NoAnswerReason::NonSuccess { status, detail: None });
        let ample = Duration::from_secs(5);
        for (script, timeout, answered, requests) in [
            (
                vec![StubAnswer::Status(502)],
                ample,
                Ok(serde_json::json!({ "ruling": "approve" })),
                2,
            ),
            (
                vec![StubAnswer::Status(429)],
                ample,
                Ok(serde_json::json!({ "ruling": "approve" })),
                2,
            ),
            (vec![StubAnswer::Status(400)], ample, failed(400), 1),
            (
                vec![StubAnswer::Status(500); MAX_ATTEMPTS],
                ample,
                failed(500),
                MAX_ATTEMPTS,
            ),
            (
                vec![StubAnswer::Status(503)],
                RETRY_BACKOFF + MIN_ATTEMPT / 2,
                failed(503),
                1,
            ),
        ] {
            let (backend, stub) = scripted(script, timeout).await;
            assert_eq!(
                backend.consult(&prompt(), "judge", None).await,
                answered,
                "{answered:?}"
            );
            assert_eq!(stub.requests().len(), requests, "{answered:?}");
        }
    }

    /// The key and the prompt go only to the configured endpoint: a redirect is a failed
    /// consult, and the host it names is never asked.
    #[tokio::test]
    async fn a_redirect_is_not_followed() {
        let (elsewhere, other) = serve("/v1/messages", anthropic_reply, Duration::ZERO).await;
        other.answering(StubAnswer::Text(APPROVE.to_string()));
        let redirect = StubAnswer::Redirect(format!("http://{elsewhere}/v1/messages"));
        let (backend, stub) = scripted(vec![redirect], Duration::from_secs(5)).await;

        let answered = backend.consult(&prompt(), "judge", None).await;
        assert_eq!(other.requests().len(), 0, "the redirect target received the consult");
        assert_eq!(
            answered,
            Err(NoAnswerReason::NonSuccess {
                status: 307,
                detail: None
            })
        );
        assert_eq!(stub.requests().len(), 1);
    }

    /// With one permit, a consult waiting out its backoff does not hold it: another consult
    /// answers before the retry starts.
    #[tokio::test]
    async fn the_backoff_holds_no_permit() {
        let (backend, stub) = scripted(vec![StubAnswer::Status(503)], Duration::from_secs(5)).await;
        let ask = prompt();
        let other = async {
            tokio::time::sleep(RETRY_BACKOFF / 5).await;
            let started = tokio::time::Instant::now();
            let answered = backend.consult(&ask, "judge", None).await;
            (answered, started.elapsed())
        };
        let (retried, (answered, waited)) = tokio::join!(backend.consult(&ask, "judge", None), other);
        assert_eq!(retried, Ok(serde_json::json!({ "ruling": "approve" })));
        assert_eq!(answered, Ok(serde_json::json!({ "ruling": "approve" })));
        assert!(waited < RETRY_BACKOFF / 2, "{waited:?}");
        assert_eq!(stub.requests().len(), 3);
    }
}
