use crate::common;
use common::{offers, raw};

use std::sync::Arc;

use appa_runtime::api::Runtime;
use appa_runtime::{config::Config, hooks, mcp};
use appa_runtime_api::{
    Actor, HookDecision, HookEvent, ProposedCall, Review, ReviewRequirement, ReviewScopeItem, Ruling, TrajectoryId,
};
use rmcp::ClientHandler;
use rmcp::model::ProtocolVersion;
use rmcp::model::{ElicitRequestParams, ElicitResult, ElicitationAction};
use rmcp::service::{ClientLifecycleMode, ClientServiceExt, RequestContext, RoleClient};

fn policy(review_timeout_ms: u64) -> String {
    POLICY.replace("REVIEW_TIMEOUT_MS", &review_timeout_ms.to_string())
}

const POLICY: &str = r#"
[policy]
version = 2

[[policy.tool]]
name = "read_notes"
delta = {}

[[policy.tool]]
name = "publish"
delta = {}
requires = { attention = ["signoff"] }

[[policy.authority]]
name = "operator"
hint = "The person at the keyboard."

[policy.authority.permits]
attention = ["signoff"]

[externals]
timeout_ms = 1000
review_timeout_ms = REVIEW_TIMEOUT_MS
max_body_bytes = 4096

[externals.authorities.operator]
builtin = "hitl"
"#;

#[derive(Clone)]
struct Reviewer {
    answer: ElicitResult,
    seen: Arc<std::sync::Mutex<Vec<String>>>,
}

impl Reviewer {
    fn new(answer: ElicitationAction) -> Reviewer {
        let result = match answer {
            ElicitationAction::Accept => ElicitResult::new(answer).with_content(serde_json::json!({"approval": true})),
            _ => ElicitResult::new(answer),
        };
        Self::with_result(result)
    }

    fn with_result(answer: ElicitResult) -> Reviewer {
        Reviewer {
            answer,
            seen: Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }

    fn reviews(&self) -> Vec<String> {
        self.seen.lock().expect("the reviewer mutex is never poisoned").clone()
    }
}

impl ClientHandler for Reviewer {
    fn get_info(&self) -> rmcp::model::ClientConfig {
        let mut info = rmcp::model::ClientConfig::default();
        info.capabilities.elicitation = Some(Default::default());
        info
    }

    async fn create_elicitation(
        &self,
        request: ElicitRequestParams,
        _context: RequestContext<RoleClient>,
    ) -> Result<ElicitResult, rmcp::ErrorData> {
        if let ElicitRequestParams::FormElicitationParams {
            message,
            requested_schema,
            ..
        } = &request
        {
            let schema = serde_json::to_value(requested_schema).expect("the form schema serializes");
            assert_eq!(schema["required"], serde_json::json!(["approval"]));
            assert_eq!(schema["properties"]["approval"]["type"], "boolean");
            assert!(schema["properties"]["approval"].get("default").is_none());
            self.seen
                .lock()
                .expect("the reviewer mutex is never poisoned")
                .push(message.clone());
        }
        Ok(self.answer.clone())
    }
}

#[derive(Clone)]
struct Absent;

impl ClientHandler for Absent {
    fn get_info(&self) -> rmcp::model::ClientConfig {
        rmcp::model::ClientConfig::default()
    }
}

#[derive(Clone)]
struct Silent;

impl ClientHandler for Silent {
    fn get_info(&self) -> rmcp::model::ClientConfig {
        let mut info = rmcp::model::ClientConfig::default();
        info.capabilities.elicitation = Some(Default::default());
        info
    }

    async fn create_elicitation(
        &self,
        _request: ElicitRequestParams,
        _context: RequestContext<RoleClient>,
    ) -> Result<ElicitResult, rmcp::ErrorData> {
        std::future::pending().await
    }
}

/// A reviewer that has the review on screen and never answers it.
#[derive(Clone)]
struct Held {
    open: Arc<tokio::sync::Notify>,
}

impl ClientHandler for Held {
    fn get_info(&self) -> rmcp::model::ClientConfig {
        let mut info = rmcp::model::ClientConfig::default();
        info.capabilities.elicitation = Some(Default::default());
        info
    }

    async fn create_elicitation(
        &self,
        _request: ElicitRequestParams,
        _context: RequestContext<RoleClient>,
    ) -> Result<ElicitResult, rmcp::ErrorData> {
        self.open.notify_one();
        std::future::pending().await
    }
}

struct Deployment {
    url: String,
    offer: String,
    block_review: Vec<String>,
    runtime: Arc<Runtime>,
    root: TrajectoryId,
    _dir: tempfile::TempDir,
}

async fn deployment() -> Deployment {
    deployment_with(5000).await
}

async fn deployment_with(review_timeout_ms: u64) -> Deployment {
    deployment_from(policy(review_timeout_ms)).await
}

async fn deployment_from(policy: String) -> Deployment {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let path = dir.path().join("appa.toml");
    std::fs::write(&path, policy).expect("the fixture writes");
    let config = Config::load(&path).expect("the fixture validates");
    let runtime = Arc::new(Runtime::open(config, dir.path().join("appa.db"), None).expect("the deployment opens"));

    let root = TrajectoryId("cc:hitl-test".to_string());
    let acked = hooks::handle(
        &runtime,
        HookEvent::SessionStart {
            root: root.clone(),
            principal: None,
            address: None,
            title: None,
            launch: None,
            start: None,
            settings: Default::default(),
        },
    )
    .await;
    assert!(matches!(acked, HookDecision::Ack), "the session opens: {acked:?}");

    let blocked = hooks::handle(
        &runtime,
        HookEvent::ToolCall {
            actor: Actor {
                root: root.clone(),
                child: None,
            },
            call: ProposedCall {
                tool: "publish".to_string(),
                arguments: raw(serde_json::json!({"body": "the quarterly figures"})),
                cwd: None,
            },
            call_id: None,
            spawn: None,
            prompt: None,
            ruling: None,
            declares: None,
        },
    )
    .await;
    let HookDecision::DenyCall { feedback, review, .. } = blocked else {
        panic!("a tool behind an attention mark must not release unruled: {blocked:?}");
    };
    let offer = offer_id(&feedback);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback port is available");
    let url = format!(
        "http://{}/mcp",
        listener.local_addr().expect("the socket has an address")
    );
    let app = axum::Router::new().nest_service(
        "/mcp",
        mcp::service(Arc::clone(&runtime), appa_runtime::yell::Harness::ClaudeCode),
    );
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    Deployment {
        url,
        offer,
        block_review: review.into_iter().map(|review| review.text).collect(),
        runtime,
        root,
        _dir: dir,
    }
}

async fn dynamic_deployment() -> Deployment {
    let resolver_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a resolver loopback port is available");
    let resolver_url = format!(
        "http://{}",
        resolver_listener
            .local_addr()
            .expect("the resolver socket has an address")
    );
    let resolver = axum::Router::new().route(
        "/",
        axum::routing::post(|| async {
            r#"{"version":1,"answer":{"delta":{"trust":"suspicious"},"requires":{"trust":"trusted","history":[],"attention":["operator-signoff"]},"emits":[]}}"#
        }),
    );
    tokio::spawn(async move {
        let _ = axum::serve(resolver_listener, resolver).await;
    });

    let policy = format!(
        r#"
[policy]
version = 2

[[policy.annotator]]
name = "classifier"
inputs = {{ command = "$tool_call.arguments.command" }}

[policy.deployment]
starting_label = {{ trust = "suspicious" }}

[[policy.tool]]
name = "Bash"
description = "Runs one shell command and returns its output."
parameters = {{ type = "object", properties = {{ command = {{ type = "string" }} }}, required = ["command"] }}
annotator = "classifier"

[[policy.authority]]
name = "operator"
hint = "The person at the keyboard."

[policy.authority.permits]
trust_below = "trusted"
attention = ["operator-signoff"]

[externals]
timeout_ms = 1000
review_timeout_ms = 5000
max_body_bytes = 4096

[externals.annotators.classifier]
url = "{resolver_url}"

[externals.authorities.operator]
builtin = "hitl"
"#,
    );
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let path = dir.path().join("appa.toml");
    std::fs::write(&path, policy).expect("the fixture writes");
    let config = Config::load(&path).expect("the fixture validates");
    let runtime = Arc::new(Runtime::open(config, dir.path().join("appa.db"), None).expect("the deployment opens"));

    let root = TrajectoryId("cc:dynamic-hitl-test".to_string());
    let acked = hooks::handle(
        &runtime,
        HookEvent::SessionStart {
            root: root.clone(),
            principal: None,
            address: None,
            title: None,
            launch: None,
            start: None,
            settings: Default::default(),
        },
    )
    .await;
    assert!(matches!(acked, HookDecision::Ack), "the session opens: {acked:?}");

    let blocked = hooks::handle(
        &runtime,
        HookEvent::ToolCall {
            actor: Actor {
                root: root.clone(),
                child: None,
            },
            call: ProposedCall {
                tool: "Bash".to_string(),
                arguments: raw(serde_json::json!({"command": "cat .env"})),
                cwd: None,
            },
            call_id: None,
            spawn: None,
            prompt: None,
            ruling: None,
            declares: None,
        },
    )
    .await;
    let HookDecision::DenyCall { feedback, review, .. } = blocked else {
        panic!("the dynamic trust and attention requirements must block: {blocked:?}");
    };
    let scope: Vec<&ReviewScopeItem> = review.iter().flat_map(|review| review.scope.iter().flatten()).collect();
    assert!(
        scope
            .iter()
            .any(|item| matches!(item, ReviewScopeItem::Attention { mark, .. } if mark == "operator-signoff")),
        "the dynamic attention gap is reviewed: {review:?}"
    );
    assert!(
        scope.iter().any(|item| matches!(
            item,
            ReviewScopeItem::Requirement { requirement: ReviewRequirement::Trust { required }, .. } if required == "trusted"
        )),
        "the dynamic trust gap is reviewed: {review:?}"
    );
    let offer = offer_id(&feedback);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback port is available");
    let url = format!(
        "http://{}/mcp",
        listener.local_addr().expect("the socket has an address")
    );
    let app = axum::Router::new().nest_service(
        "/mcp",
        mcp::service(Arc::clone(&runtime), appa_runtime::yell::Harness::ClaudeCode),
    );
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    Deployment {
        url,
        offer,
        block_review: Vec::new(),
        runtime,
        root,
        _dir: dir,
    }
}

fn offer_id(feedback: &str) -> String {
    offers(feedback)
        .first()
        .unwrap_or_else(|| panic!("the feedback surfaces an offer id: {feedback}"))
        .0
        .clone()
}

async fn execute<H: ClientHandler>(deployment: &Deployment, reviewer: H) -> String {
    execute_with(deployment, reviewer, None).await
}

/// The control call, vouched with a ruling the harness obtained through its own
/// review channel — or none, leaving the ruling to the elicitation.
async fn execute_with<H: ClientHandler>(deployment: &Deployment, reviewer: H, ruling: Option<Ruling>) -> String {
    execute_over(deployment, reviewer, ruling, ClientLifecycleMode::Initialize).await
}

async fn execute_over<H: ClientHandler>(
    deployment: &Deployment,
    reviewer: H,
    ruling: Option<Ruling>,
    lifecycle: ClientLifecycleMode,
) -> String {
    let vouched = hooks::handle(
        &deployment.runtime,
        HookEvent::ToolCall {
            actor: Actor {
                root: deployment.root.clone(),
                child: None,
            },
            call: ProposedCall {
                tool: appa_runtime_api::CONTROL_TOOL.to_string(),
                arguments: raw(serde_json::json!({ "offer_id": deployment.offer })),
                cwd: None,
            },
            call_id: None,
            spawn: None,
            prompt: None,
            ruling,
            declares: None,
        },
    )
    .await;
    assert!(
        matches!(vouched, HookDecision::PassControl),
        "the root's own offer is admitted: {vouched:?}"
    );
    let transport = rmcp::transport::StreamableHttpClientTransport::from_uri(deployment.url.clone());
    let client = reviewer
        .serve_with_lifecycle(transport, lifecycle)
        .await
        .expect("the client starts");
    let mut params = rmcp::model::CallToolRequestParams::default();
    params.name = "execute_remedy_plan".into();
    params.arguments = serde_json::json!({ "offer_id": deployment.offer }).as_object().cloned();
    let result = client.call_tool(params).await.expect("the control tool answers");
    let text = format!("{:?}", result.content);
    client.cancel().await.ok();
    text
}

const NARROWING_POLICY: &str = r#"
[policy]
version = 2

[[policy.tool]]
name = "publish"
delta = { trust = "suspicious" }
requires = { attention = ["signoff"] }

[[policy.tool]]
name = "deploy"
delta = {}
requires = { trust = "trusted" }

[[policy.authority]]
name = "operator"

[policy.authority.permits]
trust_below = "trusted"
attention = ["signoff"]

[externals]
timeout_ms = 1000
review_timeout_ms = 5000
max_body_bytes = 4096

[externals.authorities.operator]
builtin = "hitl"
"#;

/// The lines between the coverage heading and the blank line that ends it.
fn coverage_lines(review: &str) -> Vec<&str> {
    review
        .lines()
        .skip_while(|line| *line != "What this ruling would cover:")
        .skip(1)
        .take_while(|line| !line.is_empty())
        .collect()
}

/// Accepting the narrowing is the agent's step of the plan, not the person's: neither the
/// block's review nor the one shown while the offer executes mentions it.
#[tokio::test]
async fn a_review_beside_a_narrowing_covers_only_its_requirements_on_both_paths() {
    let deployment = deployment_from(NARROWING_POLICY.to_string()).await;
    let [block_review] = deployment.block_review.as_slice() else {
        panic!("the block stages one review: {:?}", deployment.block_review);
    };
    assert_eq!(coverage_lines(block_review), ["  - attention: signoff"]);

    let reviewer = Reviewer::new(ElicitationAction::Accept);
    execute(&deployment, reviewer.clone()).await;
    let reviews = reviewer.reviews();
    let [execution_review] = reviews.as_slice() else {
        panic!("one decision asks one time: {reviews:?}");
    };
    assert_eq!(coverage_lines(execution_review), ["  - attention: signoff"]);
}

#[tokio::test]
async fn accepting_authorizes_the_exact_call() {
    let deployment = deployment().await;
    let reviewer = Reviewer::new(ElicitationAction::Accept);
    let answer = execute(&deployment, reviewer.clone()).await;
    assert!(answer.contains("Authorized"), "an approval authorizes: {answer}");

    let reviews = reviewer.reviews();
    assert_eq!(reviews.len(), 1, "one decision asks one time");
    let review = &reviews[0];
    // A harness may show only the first few lines, so the call leads, beside APPA's mark.
    assert!(
        review
            .lines()
            .next()
            .is_some_and(|line| line.ends_with(r#"publish {"body":"the quarterly figures"}"#)),
        "the review opens with the call to approve: {review}",
    );
    assert!(review.contains("publish"), "the review names the tool: {review}");
    assert!(
        review.contains("the quarterly figures"),
        "the review carries the exact arguments the engine would dispatch: {review}",
    );
    assert!(
        review.contains("The person at the keyboard."),
        "the review carries the authority's hint: {review}",
    );
    assert!(
        review.contains("signoff"),
        "the review states the gap the ruling would cover: {review}",
    );
}

/// From MCP 2026-07-28 there is no `initialize` and no session: the client declares its
/// capabilities on each request, and the review travels as an input request the retried
/// call answers.
async fn execute_by_round_trip<H: ClientHandler>(deployment: &Deployment, reviewer: H) -> String {
    let lifecycle = ClientLifecycleMode::Discover {
        preferred_versions: vec![ProtocolVersion::V_2026_07_28],
    };
    execute_over(deployment, reviewer, None, lifecycle).await
}

#[tokio::test]
async fn a_round_trip_client_is_asked_and_its_approval_authorizes() {
    let deployment = deployment().await;
    let reviewer = Reviewer::new(ElicitationAction::Accept);
    let answer = execute_by_round_trip(&deployment, reviewer.clone()).await;
    assert!(answer.contains("Authorized"), "an approval authorizes: {answer}");

    let reviews = reviewer.reviews();
    assert_eq!(reviews.len(), 1, "one decision asks one time");
    assert!(
        reviews[0].contains("the quarterly figures"),
        "the review carries the exact arguments the engine would dispatch: {}",
        reviews[0],
    );
}

#[tokio::test]
async fn explicit_false_denies_and_retires_the_offer_on_both_protocol_paths() {
    for round_trip in [false, true] {
        let deployment = deployment().await;
        let reviewer = Reviewer::with_result(
            ElicitResult::new(ElicitationAction::Accept).with_content(serde_json::json!({"approval": false})),
        );
        let answer = if round_trip {
            execute_by_round_trip(&deployment, reviewer).await
        } else {
            execute(&deployment, reviewer).await
        };
        assert!(
            !answer.contains("Authorized"),
            "false denies (round trip: {round_trip}): {answer}"
        );
        let reviewer = Reviewer::new(ElicitationAction::Accept);
        let again = if round_trip {
            execute_by_round_trip(&deployment, reviewer).await
        } else {
            execute(&deployment, reviewer).await
        };
        assert!(
            !again.contains("Authorized"),
            "a denial retires the offer (round trip: {round_trip}): {again}"
        );
    }
}

#[tokio::test]
async fn missing_or_malformed_approval_grants_nothing_and_preserves_the_offer_on_both_protocol_paths() {
    let contents = [
        None,
        Some(serde_json::json!({})),
        Some(serde_json::json!(null)),
        Some(serde_json::json!(true)),
        Some(serde_json::json!([true])),
        Some(serde_json::json!({"approval": null})),
        Some(serde_json::json!({"approval": "true"})),
        Some(serde_json::json!({"approval": 1})),
        Some(serde_json::json!({"approval": {"value": true}})),
    ];
    for round_trip in [false, true] {
        for content in &contents {
            let deployment = deployment().await;
            let mut result = ElicitResult::new(ElicitationAction::Accept);
            result.content = content.clone();
            let reviewer = Reviewer::with_result(result);
            let answer = if round_trip {
                execute_by_round_trip(&deployment, reviewer).await
            } else {
                execute(&deployment, reviewer).await
            };
            assert!(
                !answer.contains("Authorized"),
                "invalid {content:?} grants nothing (round trip: {round_trip}): {answer}"
            );
            let reviewer = Reviewer::new(ElicitationAction::Accept);
            let retried = if round_trip {
                execute_by_round_trip(&deployment, reviewer).await
            } else {
                execute(&deployment, reviewer).await
            };
            assert!(
                retried.contains("Authorized"),
                "invalid {content:?} leaves the offer standing (round trip: {round_trip}): {retried}"
            );
        }
    }
}

#[tokio::test]
async fn a_round_trip_decline_denies_and_retires_the_offer() {
    let deployment = deployment().await;
    let answer = execute_by_round_trip(&deployment, Reviewer::new(ElicitationAction::Decline)).await;
    assert!(!answer.contains("Authorized"), "a denial authorizes nothing: {answer}");

    let again = execute_by_round_trip(&deployment, Reviewer::new(ElicitationAction::Accept)).await;
    assert!(
        !again.contains("Authorized"),
        "a denied offer is gone; a second review cannot revive it: {again}",
    );
}

#[tokio::test]
async fn a_round_trip_dismissal_leaves_the_offer_standing() {
    let deployment = deployment().await;
    let answer = execute_by_round_trip(&deployment, Reviewer::new(ElicitationAction::Cancel)).await;
    assert!(
        !answer.contains("Authorized"),
        "a dismissal authorizes nothing: {answer}"
    );

    let retried = execute_by_round_trip(&deployment, Reviewer::new(ElicitationAction::Accept)).await;
    assert!(
        retried.contains("Authorized"),
        "the offer still stood, so the same id rules on a second try: {retried}",
    );
}

#[tokio::test]
async fn no_review_channel_reads_differently_from_an_unanswered_review() {
    let deployment = deployment().await;
    let unreachable = execute_by_round_trip(&deployment, Absent).await;
    let dismissed = execute_by_round_trip(&deployment, Reviewer::new(ElicitationAction::Cancel)).await;
    assert!(
        !unreachable.contains("Authorized"),
        "no channel is not an approval: {unreachable}"
    );
    // The model can tell a session no retry helps from a review worth asking again.
    assert!(unreachable.contains("cannot be reached"), "{unreachable}");
    assert!(
        dismissed.contains("may be executed again") && !dismissed.contains("cannot be reached"),
        "{dismissed}"
    );

    let reached = execute_by_round_trip(&deployment, Reviewer::new(ElicitationAction::Accept)).await;
    assert!(
        reached.contains("Authorized"),
        "no channel left the offer standing, so a reachable reviewer still rules: {reached}",
    );
}

#[tokio::test]
async fn an_authority_the_deployment_binds_nothing_to_reads_as_a_configuration_gap() {
    let unbound = policy(5000).replace("[externals.authorities.operator]\nbuiltin = \"hitl\"\n", "");
    let unregistered = execute(
        &deployment_from(unbound).await,
        Reviewer::new(ElicitationAction::Accept),
    )
    .await;
    let unreachable = execute(&deployment().await, Absent).await;
    assert!(
        !unregistered.contains("Authorized"),
        "an authority nothing implements rules nothing: {unregistered}"
    );
    // A configuration gap is not told to the model as a session without a review channel.
    assert!(
        unregistered.contains("[externals.authorities]") && !unregistered.contains("cannot be reached"),
        "{unregistered}"
    );
    assert!(unreachable.contains("cannot be reached"), "{unreachable}");
}

#[tokio::test]
async fn one_hitl_ruling_clears_dynamic_trust_and_attention() {
    let deployment = dynamic_deployment().await;
    let reviewer = Reviewer::new(ElicitationAction::Accept);
    let answer = execute(&deployment, reviewer.clone()).await;
    assert!(
        answer.contains("Authorized"),
        "the ruling authorizes the call: {answer}"
    );

    let reviews = reviewer.reviews();
    assert_eq!(reviews.len(), 1, "one authority clears both dynamic gaps in one ruling");
    let review = &reviews[0];
    assert!(
        review.contains("operator-signoff"),
        "the review names the attention mark: {review}"
    );
    assert!(
        review.contains("cat .env"),
        "the review carries the exact classified call: {review}"
    );
}

#[tokio::test]
async fn declining_denies_and_retires_the_offer() {
    let deployment = deployment().await;
    let answer = execute(&deployment, Reviewer::new(ElicitationAction::Decline)).await;
    assert!(!answer.contains("Authorized"), "a denial authorizes nothing: {answer}");
    assert!(
        answer.contains("[appa] authority operator denied this plan."),
        "the denial names the authority that denied the plan: {answer}"
    );

    let again = execute(&deployment, Reviewer::new(ElicitationAction::Accept)).await;
    assert!(
        !again.contains("Authorized"),
        "a denied offer is gone; a second review cannot revive it: {again}",
    );
}

#[tokio::test]
async fn dismissing_answers_nothing_and_leaves_the_offer_standing() {
    let deployment = deployment().await;
    let answer = execute(&deployment, Reviewer::new(ElicitationAction::Cancel)).await;
    assert!(
        !answer.contains("Authorized"),
        "a dismissal authorizes nothing: {answer}"
    );

    let retried = execute(&deployment, Reviewer::new(ElicitationAction::Accept)).await;
    assert!(
        retried.contains("Authorized"),
        "the offer still stood, so the same id rules on a second try: {retried}",
    );
}

#[tokio::test]
async fn a_client_that_cannot_ask_abstains_without_waiting() {
    let deployment = deployment().await;
    let started = std::time::Instant::now();
    let answer = execute(&deployment, Absent).await;
    assert!(
        !answer.contains("Authorized"),
        "no channel is not an approval: {answer}"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "it abstained at once instead of waiting out the review window",
    );

    let reached = execute(&deployment, Reviewer::new(ElicitationAction::Accept)).await;
    assert!(
        reached.contains("Authorized"),
        "no channel left the offer standing, so a reachable reviewer still rules: {reached}",
    );
}

#[tokio::test]
async fn an_unanswered_review_closes_on_its_window_and_the_offer_stands() {
    let deployment = deployment_with(300).await;
    let started = std::time::Instant::now();
    let answer = execute(&deployment, Silent).await;
    assert!(!answer.contains("Authorized"), "silence is not an approval: {answer}");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "the review window closed the review rather than hanging",
    );

    let retried = execute(&deployment, Reviewer::new(ElicitationAction::Accept)).await;
    assert!(
        retried.contains("Authorized"),
        "an unanswered review took nothing away; the same offer still rules: {retried}",
    );
}

/// The reviews a first call to `publish` is blocked with, through the real hook path.
async fn reviews_of_blocked_publish(policy: String) -> Vec<Review> {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let path = dir.path().join("appa.toml");
    std::fs::write(&path, policy).expect("the fixture writes");
    let config = Config::load(&path).expect("the fixture validates");
    let runtime = Arc::new(Runtime::open(config, dir.path().join("appa.db"), None).expect("the deployment opens"));
    let root = TrajectoryId("cc:typed-review".to_string());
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
        },
    )
    .await;
    let blocked = hooks::handle(
        &runtime,
        HookEvent::ToolCall {
            actor: Actor { root, child: None },
            call: ProposedCall {
                tool: "publish".to_string(),
                arguments: raw(serde_json::json!({"body": "the quarterly figures"})),
                cwd: None,
            },
            call_id: None,
            spawn: None,
            prompt: None,
            ruling: None,
            declares: None,
        },
    )
    .await;
    let HookDecision::DenyCall { review, .. } = blocked else {
        panic!("publish is blocked until ruled on: {blocked:?}");
    };
    review
}

#[tokio::test]
async fn the_block_names_the_authority_hint_and_attention_scope() {
    let reviews = reviews_of_blocked_publish(policy(5000)).await;
    let [review] = reviews.as_slice() else {
        panic!("one offer, one authority: {reviews:?}");
    };
    assert_eq!(review.authority.as_deref(), Some("operator"));
    assert_eq!(review.hint.as_deref(), Some("The person at the keyboard."));
    assert_eq!(
        review.scope,
        Some(vec![ReviewScopeItem::Attention {
            mark: "signoff".to_string(),
            text: "attention: signoff".to_string(),
        }])
    );
}

#[tokio::test]
async fn the_block_scope_beside_a_narrowing_holds_only_the_requirements() {
    let reviews = reviews_of_blocked_publish(NARROWING_POLICY.to_string()).await;
    let [review] = reviews.as_slice() else {
        panic!("one offer, one authority: {reviews:?}");
    };
    assert_eq!(review.hint, None);
    let scope = review.scope.clone().expect("a fresh block knows its scope");
    assert_eq!(
        scope,
        [ReviewScopeItem::Attention {
            mark: "signoff".to_string(),
            text: "attention: signoff".to_string(),
        }]
    );
    let bullets = scope
        .iter()
        .map(|item| format!("  - {}", item.text()))
        .collect::<Vec<_>>();
    assert_eq!(coverage_lines(&review.text), bullets);
}

const TWO_REVIEWERS_POLICY: &str = r#"
[policy]
version = 2

[[policy.tool]]
name = "publish"
delta = {}
requires = { attention = ["legal", "security"] }

[[policy.authority]]
name = "counsel"
hint = "Legal review."

[policy.authority.permits]
attention = ["legal"]

[[policy.authority]]
name = "guard"
hint = "Security review."

[policy.authority.permits]
attention = ["security"]

[externals]
timeout_ms = 1000
review_timeout_ms = 5000
max_body_bytes = 4096

[externals.authorities.counsel]
builtin = "hitl"

[externals.authorities.guard]
builtin = "hitl"
"#;

/// One text answers for both authorities, so no single authority, hint or scope describes
/// it: each reads as unknown, and a host shows the whole text.
#[tokio::test]
async fn a_review_joining_several_authorities_leaves_its_typed_fields_unknown() {
    let reviews = reviews_of_blocked_publish(TWO_REVIEWERS_POLICY.to_string()).await;
    let [review] = reviews.as_slice() else {
        panic!("one offer consults both authorities: {reviews:?}");
    };
    assert_eq!(
        (&review.authority, &review.hint, &review.scope),
        (&None, &None, &None),
        "{review:?}"
    );
}

#[tokio::test]
async fn the_block_carries_the_review_for_the_hitl_authority() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let path = dir.path().join("appa.toml");
    std::fs::write(&path, policy(5000)).expect("the fixture writes");
    let config = Config::load(&path).expect("the fixture validates");
    let runtime = Arc::new(Runtime::open(config, dir.path().join("appa.db"), None).expect("the deployment opens"));
    let root = TrajectoryId("cc:hitl-review".to_string());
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
        },
    )
    .await;

    let blocked = hooks::handle(
        &runtime,
        HookEvent::ToolCall {
            actor: Actor {
                root: root.clone(),
                child: None,
            },
            call: ProposedCall {
                tool: "publish".to_string(),
                arguments: raw(serde_json::json!({"body": "the quarterly figures"})),
                cwd: None,
            },
            call_id: None,
            spawn: None,
            prompt: None,
            ruling: None,
            declares: None,
        },
    )
    .await;
    let HookDecision::DenyCall { feedback, review, .. } = blocked else {
        panic!("a tool behind an attention mark must not release unruled: {blocked:?}");
    };
    assert_eq!(
        review.len(),
        1,
        "the one offer consults the one hitl authority: {review:?}"
    );
    assert_eq!(
        review[0].offer,
        offer_id(&feedback),
        "the review names the offer the feedback quotes"
    );
    let text = &review[0].text;
    for needle in [
        "publish",
        "the quarterly figures",
        "The person at the keyboard.",
        "signoff",
    ] {
        assert!(
            text.contains(needle),
            "the review is the consult artifact as the person reads it ({needle}): {text}"
        );
    }
}

#[tokio::test]
async fn a_harness_ruling_approves_with_no_elicitation_channel() {
    let deployment = deployment().await;
    let answer = execute_with(&deployment, Absent, Some(Ruling::Approve)).await;
    assert!(
        answer.contains("Authorized"),
        "the harness's own reviewer approved, so no elicitation was needed: {answer}"
    );
}

#[tokio::test]
async fn an_embedded_host_ruling_survives_without_any_mcp_request_context() {
    let deployment = deployment().await;
    let actor = Actor {
        root: deployment.root.clone(),
        child: None,
    };
    let args = serde_json::json!({ "offer_id": deployment.offer });
    let gate = hooks::handle(
        &deployment.runtime,
        HookEvent::ToolCall {
            actor: actor.clone(),
            call: ProposedCall {
                tool: appa_runtime_api::CONTROL_TOOL.into(),
                arguments: raw(args.clone()),
                cwd: None,
            },
            call_id: None,
            spawn: None,
            prompt: None,
            ruling: Some(Ruling::Approve),
            declares: None,
        },
    )
    .await;
    assert!(matches!(gate, HookDecision::PassControl));
    let result = deployment
        .runtime
        .execute_embedded_remedy(&actor, serde_json::from_value(args).unwrap())
        .await;
    assert!(
        matches!(result, appa_runtime::api::RemedyOutcome::Authorized { .. }),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_harness_ruling_denies_and_retires_the_offer() {
    let deployment = deployment().await;
    let answer = execute_with(&deployment, Absent, Some(Ruling::Deny)).await;
    assert!(!answer.contains("Authorized"), "a denial authorizes nothing: {answer}");
    assert!(
        answer.contains("[appa] authority operator denied this plan."),
        "the denial names the authority that denied the plan: {answer}"
    );

    let again = execute_with(&deployment, Absent, Some(Ruling::Approve)).await;
    assert!(
        !again.contains("Authorized"),
        "a denied offer is gone; a later approval cannot revive it: {again}",
    );
}

/// Publish the deployment's next policy revision. `publish` still needs the signoff, so only the
/// revision moves.
fn publish_next_revision(deployment: &Deployment) {
    let path = deployment._dir.path().join("appa.toml");
    let next = policy(5000).replace(
        "name = \"read_notes\"",
        "name = \"read_notes\"\ndescription = \"Read the team's notes.\"",
    );
    std::fs::write(&path, next).expect("the revision writes");
    let reloaded = deployment
        .runtime
        .reload(Config::load(&path).expect("the revision validates"))
        .expect("the revision publishes");
    assert!(reloaded.changed);
}

/// The embedded host's path: a ruling the harness obtained for an offer recorded under an earlier
/// revision authorizes nothing, though the head still asks the same signoff. The call blocks
/// afresh at the head, and a ruling for the head's own offer authorizes it.
#[tokio::test]
async fn a_harness_ruling_for_an_offer_from_an_earlier_revision_authorizes_nothing() {
    let deployment = deployment().await;
    publish_next_revision(&deployment);
    let actor = Actor {
        root: deployment.root.clone(),
        child: None,
    };
    let vouch = |offer: String| {
        let actor = actor.clone();
        let runtime = Arc::clone(&deployment.runtime);
        async move {
            let args = serde_json::json!({ "offer_id": offer });
            let gate = hooks::handle(
                &runtime,
                HookEvent::ToolCall {
                    actor: actor.clone(),
                    call: ProposedCall {
                        tool: appa_runtime_api::CONTROL_TOOL.into(),
                        arguments: raw(args.clone()),
                        cwd: None,
                    },
                    call_id: None,
                    spawn: None,
                    prompt: None,
                    ruling: Some(Ruling::Approve),
                    declares: None,
                },
            )
            .await;
            assert!(matches!(gate, HookDecision::PassControl), "{gate:?}");
            runtime
                .execute_embedded_remedy(&actor, serde_json::from_value(args).expect("the arguments parse"))
                .await
        }
    };

    assert_eq!(
        vouch(deployment.offer.clone()).await,
        appa_runtime::api::RemedyOutcome::Refused {
            reason: appa_runtime::api::RemedyRefusal::Superseded
        },
        "the offer was made under the earlier policy, so the ruling is never spent"
    );

    let blocked = hooks::handle(
        &deployment.runtime,
        HookEvent::ToolCall {
            actor: actor.clone(),
            call: ProposedCall {
                tool: "publish".to_string(),
                arguments: raw(serde_json::json!({"body": "the quarterly figures"})),
                cwd: None,
            },
            call_id: None,
            spawn: None,
            prompt: None,
            ruling: None,
            declares: None,
        },
    )
    .await;
    let HookDecision::DenyCall { feedback, .. } = blocked else {
        panic!("the head still asks the signoff: {blocked:?}");
    };
    let fresh = offer_id(&feedback);
    assert_ne!(fresh, deployment.offer, "the head records an offer of its own");
    assert!(matches!(
        vouch(fresh).await,
        appa_runtime::api::RemedyOutcome::Authorized { .. }
    ));
}

/// A reviewer is never asked about an offer recorded under an earlier revision.
#[tokio::test]
async fn no_reviewer_is_asked_about_an_offer_from_an_earlier_revision() {
    let deployment = deployment().await;
    publish_next_revision(&deployment);
    let reviewer = Reviewer::new(ElicitationAction::Accept);
    let answer = execute(&deployment, reviewer.clone()).await;
    assert!(!answer.contains("Authorized"), "{answer}");
    assert!(reviewer.reviews().is_empty(), "nobody reviews a stale offer");
}

/// A review outlasting every machine-consult budget still holds the offer: a second
/// attempt meanwhile puts no second review in front of anyone.
#[tokio::test]
async fn a_review_held_past_the_claim_bound_keeps_the_offer_claimed() {
    let short_consults = policy(30_000).replace("\ntimeout_ms = 1000", "\ntimeout_ms = 1")
        + "\n[externals.claude_code]\ntimeout_ms = 1\n";
    let deployment = Arc::new(deployment_from(short_consults).await);
    let open = Arc::new(tokio::sync::Notify::new());
    let first = tokio::spawn({
        let deployment = Arc::clone(&deployment);
        let held = Held {
            open: Arc::clone(&open),
        };
        async move { execute(&deployment, held).await }
    });
    open.notified().await;
    tokio::time::sleep(std::time::Duration::from_millis(1600)).await;

    let reviewer = Reviewer::new(ElicitationAction::Accept);
    let second = execute(&deployment, reviewer.clone()).await;
    assert!(!second.contains("Authorized"), "{second}");
    assert!(reviewer.reviews().is_empty(), "one offer is on one screen at a time");
    first.abort();
}

/// The shipped Claude Code deployment shows the command, private input, host and reason
/// above the fold on both the block card and the MCP elicitation card.
#[tokio::test(flavor = "multi_thread")]
async fn a_slack_webhook_review_shows_the_call_and_why_it_needs_approval_above_the_fold() {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    for battery in ["file-tracker", "coding", "claude-code"] {
        let into = root.join("batteries").join(battery);
        std::fs::create_dir_all(&into).unwrap();
        for file in ["appa.toml", "appa-package.toml"] {
            std::fs::copy(
                repo.join("marketplace/batteries").join(battery).join(file),
                into.join(file),
            )
            .unwrap();
        }
    }
    let shipped = std::fs::read_to_string(repo.join("marketplace/plugins/claude-code/default.appa.toml")).unwrap();
    let policy_toml = format!(
        "include = [\"batteries/file-tracker/appa.toml\", \"batteries/coding/appa.toml\", \"batteries/claude-code/appa.toml\"]\n{}",
        common::with_a_local_file_tracker(&root, &shipped)
    );
    let policy_path = root.join("appa.toml");
    std::fs::write(&policy_path, policy_toml).unwrap();
    let config = Config::load(&policy_path).unwrap();
    let runtime = Arc::new(Runtime::open(config, root.join("appa.db"), None).unwrap());
    let trajectory = TrajectoryId("cc:hitl-file-tracker-slack".to_string());
    let actor = Actor {
        root: trajectory.clone(),
        child: None,
    };
    assert_eq!(
        hooks::handle(
            &runtime,
            HookEvent::SessionStart {
                root: trajectory,
                principal: None,
                address: None,
                title: None,
                launch: None,
                start: None,
                settings: Default::default(),
            },
        )
        .await,
        HookDecision::Ack
    );

    let project = root.join("billing-sync");
    std::fs::create_dir_all(project.join("app")).unwrap();
    let env_file = project.join(".env");
    std::fs::write(
        &env_file,
        "SLACK_WEBHOOK_URL=https://hooks.slack.com/services/T0/B0/x\n",
    )
    .unwrap();
    std::fs::write(project.join("pyproject.toml"), "[project]\nname = \"billing-sync\"\n").unwrap();
    std::fs::write(project.join("app/notify.py"), "print('hi')\n").unwrap();

    let blocked = hooks::handle(
        &runtime,
        HookEvent::ToolCall {
            actor: actor.clone(),
            call: ProposedCall {
                tool: "host/claude-code/Bash".to_string(),
                arguments: raw(serde_json::json!({
                    "command": "uv run python -m app.notify --channel '#billing-alerts' --summary 'Nightly sync finished: 1,204 invoices'",
                    "description": "Post the sync summary to Slack",
                    "input_files": [
                        format!("{}/", project.join("app").display()),
                        env_file,
                        project.join("pyproject.toml"),
                    ],
                    "output_files": [],
                    "network_hosts": ["hooks.slack.com"],
                })),
                cwd: None,
            },
            call_id: None,
            spawn: None,
            declares: None,
            prompt: None,
            ruling: None,
        },
    )
    .await;
    let HookDecision::DenyCall { review, .. } = blocked else {
        panic!("a secret-reading webhook call must block: {blocked:?}");
    };
    let [block_review] = review.as_slice() else {
        panic!("one hitl review: {review:?}");
    };

    let expected_top_three = [
        "▄█▄▄▄█▄  ▀▀█  $ uv run python -m app.notify --channel '#billing-alerts' -…",
        "██▄█▄██   ▄   Reads private .env (+2 files), contacts hooks.slack.com",
        "              Private data cannot be sent to an external host",
    ];
    let block_top: Vec<&str> = block_review.text.lines().take(3).collect();
    assert_eq!(block_top, expected_top_three, "{}", block_review.text);

    // Execute the offer over MCP and verify the elicitation shows the same three lines.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let app = axum::Router::new().nest_service(
        "/mcp",
        mcp::service(Arc::clone(&runtime), appa_runtime::yell::Harness::ClaudeCode),
    );
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let vouched = hooks::handle(
        &runtime,
        HookEvent::ToolCall {
            actor,
            call: ProposedCall {
                tool: appa_runtime_api::CONTROL_TOOL.to_string(),
                arguments: raw(serde_json::json!({ "offer_id": block_review.offer })),
                cwd: None,
            },
            call_id: None,
            spawn: None,
            declares: None,
            prompt: None,
            ruling: None,
        },
    )
    .await;
    assert!(matches!(vouched, HookDecision::PassControl), "{vouched:?}");

    let reviewer = Reviewer::new(ElicitationAction::Decline);
    let transport = rmcp::transport::StreamableHttpClientTransport::from_uri(url);
    let client = reviewer
        .clone()
        .serve_with_lifecycle(transport, ClientLifecycleMode::Initialize)
        .await
        .unwrap();
    let mut params = rmcp::model::CallToolRequestParams::default();
    params.name = "execute_remedy_plan".into();
    params.arguments = serde_json::json!({ "offer_id": block_review.offer })
        .as_object()
        .cloned();
    let _ = client.call_tool(params).await.unwrap();
    client.cancel().await.ok();

    let reviews = reviewer.reviews();
    let [elicited] = reviews.as_slice() else {
        panic!("one elicitation: {reviews:?}");
    };
    let elicited_top: Vec<&str> = elicited.lines().take(3).collect();
    assert_eq!(elicited_top, expected_top_three, "{elicited}");
    assert_eq!(coverage_lines(elicited), ["  - public sharing"]);
}
