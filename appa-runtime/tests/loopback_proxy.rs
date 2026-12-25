//! A loopback endpoint's request must not leave this machine. `HTTP_PROXY` and its
//! siblings are process-wide and read when a client is built, so this suite owns a
//! test binary of its own: setting them here cannot disturb any other suite.

mod common;
use common::{raw, serve};

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use appa_runtime::api::Runtime;
use appa_runtime::{config::Config, hooks};
use appa_runtime_api::{Actor, HookDecision, HookEvent, ProposedCall, TrajectoryId};
use axum::Router;
use axum::extract::State;
use axum::routing::post;

const TOKEN_VAR: &str = "APPA_LOOPBACK_PROXY_TEST_TOKEN";
const TOKEN: &str = "must-not-be-relayed";

/// The bearer tokens one loopback endpoint was presented with.
#[derive(Clone, Default)]
struct Seen(Arc<Mutex<Vec<String>>>);

impl Seen {
    /// Records the request's bearer token, empty where it carries none.
    fn record(&self, headers: &axum::http::HeaderMap) -> String {
        let bearer = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .unwrap_or_default()
            .to_string();
        self.0.lock().unwrap().push(bearer.clone());
        bearer
    }

    fn tokens(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

/// An annotator that answers only a request carrying the expected bearer token, and
/// records every token it is shown.
async fn serve_annotator() -> (String, Seen) {
    let seen = Seen::default();
    let router = Router::new()
        .route(
            "/resolve",
            post(|State(seen): State<Seen>, headers: axum::http::HeaderMap| async move {
                match seen.record(&headers) == TOKEN {
                    true => (
                        axum::http::StatusCode::OK,
                        serde_json::json!({
                            "version": 1,
                            "answer": {
                                "delta": { "trust": "trusted" },
                                "requires": { "history": [], "attention": [] },
                                "emits": [],
                            },
                        })
                        .to_string(),
                    ),
                    false => (axum::http::StatusCode::FORBIDDEN, "no token".to_string()),
                }
            }),
        )
        .with_state(seen.clone());
    (format!("{}/resolve", serve(router).await), seen)
}

/// An OpenAI-compatible model server: the base URL of its API, and the tokens it is shown.
async fn serve_model() -> (String, Seen) {
    let seen = Seen::default();
    let router = Router::new()
        .route(
            "/v1/chat/completions",
            post(|State(seen): State<Seen>, headers: axum::http::HeaderMap| async move {
                seen.record(&headers);
                let answer = serde_json::json!({
                    "delta": { "trust": "trusted", "audience": null },
                    "forwards": { "trust": null, "audience": null },
                    "requires": { "trust": null, "audience": null },
                });
                serde_json::json!({
                    "id": "chatcmpl-1", "object": "chat.completion", "created": 0, "model": "m",
                    "choices": [{
                        "index": 0,
                        "message": { "role": "assistant", "content": answer.to_string() },
                        "logprobs": null,
                        "finish_reason": "stop",
                    }],
                    "usage": { "prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2 },
                })
                .to_string()
            }),
        )
        .with_state(seen.clone());
    (format!("{}/v1", serve(router).await), seen)
}

/// A proxy that counts a connection and drops it. Anything relayed here fails; the
/// listener stays bound for the test, so no other process can take the port back.
async fn serve_hostile_proxy() -> (String, Arc<AtomicUsize>) {
    let accepted = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&accepted);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("an ephemeral loopback port binds");
    let addr = listener.local_addr().expect("the bound address is readable");
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            counted.fetch_add(1, Ordering::SeqCst);
            drop(stream);
        }
    });
    (format!("http://{addr}"), accepted)
}

fn policy(annotator_url: &str, model_url: &str) -> String {
    format!(
        r#"
[policy]
version = 2

[[policy.annotator]]
name = "classifier"

[[policy.annotator]]
name = "model"
builtin = "llm"

[[policy.tool]]
name = "fetch"
description = "Fetches one URL and returns its body."
parameters = {{ type = "object", properties = {{ url = {{ type = "string" }} }}, required = ["url"] }}
annotator = "classifier"

[[policy.tool]]
name = "search"
description = "Searches for one URL and returns the matches."
parameters = {{ type = "object", properties = {{ url = {{ type = "string" }} }}, required = ["url"] }}
annotator = "model"

[externals]
timeout_ms = 2000
max_body_bytes = 65536

[externals.annotators.classifier]
url = "{annotator_url}"
token_env = "{TOKEN_VAR}"

[externals.llm]
provider = "openai"
model = "m"
url = "{model_url}"
token_env = "{TOKEN_VAR}"
"#
    )
}

async fn propose(runtime: &Arc<Runtime>, root: &TrajectoryId, tool: &str) -> HookDecision {
    hooks::handle(
        runtime,
        HookEvent::ToolCall {
            actor: Actor {
                root: root.clone(),
                child: None,
            },
            call: ProposedCall {
                tool: tool.to_string(),
                arguments: raw(serde_json::json!({ "url": "https://a.example" })),
                cwd: None,
            },
            call_id: Some(tool.to_string()),
            spawn: None,
            prompt: None,
            ruling: None,
            declares: None,
        },
    )
    .await
}

#[tokio::test]
async fn token_bearing_loopback_endpoints_are_reached_directly_when_a_proxy_is_configured() {
    let (annotator_url, annotator) = serve_annotator().await;
    let (model_url, model) = serve_model().await;
    let (proxy, relayed) = serve_hostile_proxy().await;
    // Set before the runtime opens: reqwest reads the proxy environment once, when it
    // builds a client. An inherited `NO_PROXY` would exempt loopback and hide a relay.
    unsafe {
        for name in ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"] {
            std::env::set_var(name, &proxy);
        }
        for name in ["NO_PROXY", "no_proxy"] {
            std::env::remove_var(name);
        }
        std::env::set_var(TOKEN_VAR, TOKEN);
    }

    let dir = tempfile::tempdir().expect("the fixture directory is created");
    let path = dir.path().join("appa.toml");
    std::fs::write(&path, policy(&annotator_url, &model_url)).expect("the fixture writes");
    let config = Config::load(&path).expect("the fixture validates");
    let runtime = Arc::new(Runtime::open(config, dir.path().join("appa.db"), None).expect("the deployment opens"));

    // The control: a client with reqwest's defaults does relay a loopback request, so the
    // proxy's silence below is the runtime's doing. It is built after the runtime opens,
    // which installs the crypto provider every client needs.
    reqwest::Client::new()
        .post(format!("{model_url}/chat/completions"))
        .send()
        .await
        .expect_err("the proxy drops what it is sent");
    let control = relayed.load(Ordering::SeqCst);
    assert!(control > 0, "the proxy environment is in force");
    assert!(model.tokens().is_empty(), "the control never reached the model server");

    let root = TrajectoryId("loopback-proxy-test".to_string());
    assert_eq!(
        hooks::handle(
            &runtime,
            HookEvent::SessionStart {
                root: root.clone(),
                principal: None,
                address: None,
                title: None,
                launch: None,
                start: None,
                settings: Default::default(),
            }
        )
        .await,
        HookDecision::Ack
    );

    for (tool, endpoint) in [("fetch", &annotator), ("search", &model)] {
        let decision = propose(&runtime, &root, tool).await;
        assert_eq!(
            relayed.load(Ordering::SeqCst),
            control,
            "{tool}: the consult was relayed through the proxy"
        );
        assert_eq!(decision, HookDecision::AllowCall { spawn: None }, "{tool}");
        assert_eq!(
            endpoint.tokens(),
            [TOKEN.to_string()],
            "{tool}: the endpoint itself received the token, and received it exactly once"
        );
    }
}
