use crate::common;
use common::{offers, raw};

use std::sync::Arc;

use appa_runtime::api::{
    AuditEntry, AuditEvent, AuditLabel, DispatchOutcome, LabelSpelling, OfferId, RemedyArguments, RemedyOutcome,
    Runtime,
};
use appa_runtime::{config::Config, hooks};
use appa_runtime_api::{
    Actor, HookDecision, HookEvent, OutcomeBody, ProposedCall, SpawnRef, ToolOutcome, TrajectoryId,
};

const POLICY: &str = r#"
[policy]
version = 2
trust_chain = ["suspicious", "internal"]

[[policy.tool]]
name = "publish"
requires = { audience = { contains = ["public"] } }
effects = ["egress"]
delta = {}

[[policy.tool]]
name = "read_hr"
delta = { audience = ["hr"] }

[[policy.tool]]
name = "delegate"
parameters = { type = "object", properties = { task = { type = "string" } } }

[[policy.sanitizer]]
name = "redactor"
on = ["tool_output"]
permits = { audience = { from = ["hr"], to = ["public"] } }

[policy.deployment]
context_control = true

[externals]
timeout_ms = 1000
max_body_bytes = 4096

[externals.sanitizers.redactor]
builtin = "redact-email"
"#;

fn call(tool: &str) -> ProposedCall {
    ProposedCall {
        tool: tool.to_string(),
        arguments: raw(serde_json::json!({"file": "alice.md"})),
        cwd: None,
    }
}

fn actor(child: Option<&TrajectoryId>) -> Actor {
    Actor {
        root: root(),
        child: child.cloned(),
    }
}

fn acting() -> Actor {
    Actor {
        root: root(),
        child: None,
    }
}

/// The bare declaration: the return crosses as spoken, floored at the parent's current label.
fn as_spoken() -> RemedyArguments {
    RemedyArguments {
        label: Some(LabelSpelling::default()),
        return_schema: None,
        no_return: false,
    }
}

fn acting_child() -> Actor {
    Actor {
        root: root(),
        child: Some(child()),
    }
}

fn root() -> TrajectoryId {
    TrajectoryId("audit-test".to_string())
}

fn child() -> TrajectoryId {
    TrajectoryId("audit-test:c1".to_string())
}

async fn deployment(dir: &tempfile::TempDir) -> Arc<Runtime> {
    let path = dir.path().join("appa.toml");
    std::fs::write(&path, POLICY).expect("the fixture writes");
    let config = Config::load(&path).expect("the fixture validates");
    let runtime = Arc::new(Runtime::open(config, dir.path().join("appa.db"), None).expect("the deployment opens"));
    let started = hooks::handle(
        &runtime,
        HookEvent::SessionStart {
            root: root(),
            principal: None,
            address: None,
            title: None,
            launch: None,
            start: None,
            settings: Default::default(),
        },
    )
    .await;
    assert_eq!(started, HookDecision::Ack);
    runtime
}

async fn propose(runtime: &Arc<Runtime>, within: Option<&TrajectoryId>, call: ProposedCall) -> HookDecision {
    hooks::handle(
        runtime,
        HookEvent::ToolCall {
            actor: actor(within),
            call,
            call_id: None,
            spawn: None,
            prompt: None,
            ruling: None,
            declares: None,
        },
    )
    .await
}

async fn released(runtime: &Arc<Runtime>, within: Option<&TrajectoryId>, tool: &str, body: &str) {
    let call = call(tool);
    let decision = propose(runtime, within, call.clone()).await;
    assert_eq!(
        decision,
        HookDecision::AllowCall { spawn: None },
        "{tool} must be released here"
    );
    hooks::handle(
        runtime,
        HookEvent::ToolResult {
            actor: actor(within),
            call,
            call_id: None,
            outcome: ToolOutcome::Success {
                body: OutcomeBody::Available(body.to_string()),
            },
        },
    )
    .await;
}

/// The parent's spawn blocks on the return menu; it declares the return through
/// `route` (none: as spoken) with `arguments`, proposes the spawn again, and the child
/// starts on the released fork.
async fn open_child(
    runtime: &Arc<Runtime>,
    spawn: ProposedCall,
    route: Option<&str>,
    arguments: RemedyArguments,
) -> HookDecision {
    let propose = |call: ProposedCall| {
        hooks::handle(
            runtime,
            HookEvent::ToolCall {
                actor: actor(None),
                call,
                call_id: None,
                spawn: Some(appa_runtime_api::SpawnKind::Single(
                    appa_runtime_api::SpawnNaming::Unnamed,
                )),
                prompt: None,
                ruling: None,
                declares: None,
            },
        )
    };
    let blocked = propose(spawn).await;
    let HookDecision::DenyCall { offers, .. } = blocked else {
        panic!("a marked spawn blocks until its return is declared, got {blocked:?}");
    };
    let offer = offers
        .iter()
        .find(|offer| {
            offer.returns.as_ref()
                == Some(&match route {
                    None => appa_runtime_api::OfferedReturn::AsSpoken,
                    Some(sanitizer) => appa_runtime_api::OfferedReturn::Sanitized {
                        sanitizer: sanitizer.to_string(),
                    },
                })
        })
        .expect("the menu offers the requested return route");
    let declared = runtime
        .execute_remedy_with(&acting(), OfferId(offer.id.clone()), arguments)
        .await;
    let RemedyOutcome::Authorized { call, .. } = declared else {
        panic!("the declaration approves the spawn, got {declared:?}");
    };
    let released = propose(call).await;
    let HookDecision::AllowCall { spawn: Some(binding) } = released else {
        panic!("a context-controlled spawn releases a fork binding, got {released:?}");
    };
    hooks::handle(
        runtime,
        HookEvent::ChildStart {
            root: root(),
            child: child(),
            spawn: SpawnRef::Binding(binding),
        },
    )
    .await
}

fn first_offer(feedback: &str) -> OfferId {
    offers(feedback)
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("no offer id in feedback: {feedback}"))
}

fn feedback_of(decision: &HookDecision) -> String {
    match decision {
        HookDecision::DenyCall { feedback, .. } | HookDecision::Block { reason: feedback, .. } => feedback.clone(),
        other => panic!("expected a refusal carrying feedback, got {other:?}"),
    }
}

fn events(entries: &[AuditEntry]) -> Vec<&AuditEvent> {
    entries.iter().map(|entry| &entry.event).collect()
}

fn label(trust: &str, audience: &str) -> AuditLabel {
    AuditLabel {
        trust: trust.to_string(),
        audience: audience.to_string(),
    }
}

#[tokio::test]
async fn a_released_call_records_its_label_its_effects_and_what_it_admitted() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = deployment(&dir).await;

    released(&runtime, None, "publish", "posted").await;

    let entries = runtime.audit(&root()).expect("the audit reads");
    assert!(
        entries.iter().all(|entry| entry.trajectory == "audit-test"),
        "a root-only run records under the root: {entries:?}",
    );
    assert_eq!(
        events(&entries),
        vec![
            &AuditEvent::Released {
                tool: "publish".to_string(),
                label: label("internal", "public"),
                effects: vec!["egress".to_string()],
            },
            &AuditEvent::Closed {
                outcome: DispatchOutcome::Ran {
                    effects: vec!["egress".to_string()],
                },
            },
            &AuditEvent::Admitted {
                label: label("internal", "public"),
            },
        ],
    );
}

#[tokio::test]
async fn each_entry_names_the_host_call_its_dispatch_ran_for() {
    // Two calls to one tool are open at once and report out of order: only the
    // host's call id tells their entries apart.
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = deployment(&dir).await;
    for id in ["call-a", "call-b"] {
        let decision = hooks::handle(
            &runtime,
            HookEvent::ToolCall {
                actor: actor(None),
                call: call("publish"),
                call_id: Some(id.to_string()),
                spawn: None,
                prompt: None,
                ruling: None,
                declares: None,
            },
        )
        .await;
        assert_eq!(decision, HookDecision::AllowCall { spawn: None }, "{id} is released");
    }
    for id in ["call-b", "call-a"] {
        hooks::handle(
            &runtime,
            HookEvent::ToolResult {
                actor: actor(None),
                call: call("publish"),
                call_id: Some(id.to_string()),
                outcome: ToolOutcome::Success {
                    body: OutcomeBody::Available(format!("posted by {id}")),
                },
            },
        )
        .await;
    }

    let entries = runtime.audit(&root()).expect("the audit reads");
    let named = |kind: fn(&AuditEvent) -> bool| -> Vec<Option<&str>> {
        entries
            .iter()
            .filter(|entry| kind(&entry.event))
            .map(|entry| entry.call_id.as_deref())
            .collect()
    };
    assert_eq!(
        named(|event| matches!(event, AuditEvent::Released { .. })),
        [Some("call-a"), Some("call-b")],
        "{entries:?}",
    );
    assert_eq!(
        named(|event| matches!(event, AuditEvent::Closed { .. })),
        [Some("call-b"), Some("call-a")],
        "each close names the call that reported, not the oldest open one: {entries:?}",
    );
    assert_eq!(
        named(|event| matches!(event, AuditEvent::Admitted { .. })),
        [Some("call-b"), Some("call-a")],
        "{entries:?}",
    );
}

#[tokio::test]
async fn a_blocked_call_leaves_no_entry() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = deployment(&dir).await;

    released(&runtime, None, "publish", "posted").await;
    let before = runtime.audit(&root()).expect("the audit reads").len();

    let blocked = propose(&runtime, None, call("read_hr")).await;
    assert!(
        matches!(blocked, HookDecision::DenyCall { .. }),
        "the fixture depends on this call blocking, got {blocked:?}",
    );

    let after = runtime.audit(&root()).expect("the audit reads");
    assert_eq!(after.len(), before, "a refused call adds no entry: {after:?}");
}

#[tokio::test]
async fn an_accepted_narrowing_records_where_the_label_moved() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = deployment(&dir).await;

    let blocked = propose(&runtime, None, call("read_hr")).await;
    let offer = first_offer(&feedback_of(&blocked));
    assert!(matches!(
        runtime.execute_remedy(&acting(), offer).await,
        RemedyOutcome::Authorized { .. }
    ));
    released(&runtime, None, "read_hr", "Alice Chen, alice@corp.example").await;

    let entries = runtime.audit(&root()).expect("the audit reads");
    assert_eq!(
        entries.first().map(|entry| &entry.event),
        Some(&AuditEvent::Narrowed {
            from: label("internal", "public"),
            to: label("internal", "hr"),
            initiator: Some(appa_runtime_api::Initiator::Agent),
        }),
        "the acceptance is the first thing recorded: {entries:?}",
    );
    assert!(
        entries.iter().any(|entry| entry.event
            == AuditEvent::Admitted {
                label: label("internal", "hr"),
            }),
        "the value enters at the narrowed label: {entries:?}",
    );
}

#[tokio::test]
async fn a_branch_records_its_seed_its_own_flows_and_how_its_return_crossed() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = deployment(&dir).await;

    let spawn = ProposedCall {
        tool: "delegate".to_string(),
        arguments: raw(serde_json::json!({"task": "look Alice up"})),
        cwd: None,
    };
    assert!(
        matches!(
            open_child(&runtime, spawn, Some("redactor"), as_spoken()).await,
            HookDecision::Context { .. }
        ),
        "a sanitized route tells the starting child what its return goes through"
    );

    let blocked = propose(&runtime, Some(&child()), call("read_hr")).await;
    let offer = first_offer(&feedback_of(&blocked));
    assert!(matches!(
        runtime.execute_remedy(&acting_child(), offer).await,
        RemedyOutcome::Authorized { .. }
    ));
    released(&runtime, Some(&child()), "read_hr", "Alice Chen, alice@corp.example").await;

    let end = HookEvent::ChildEnd {
        root: root(),
        child: child(),
        value: Some("Alice Chen, alice@corp.example".to_string()),
        open_calls: appa_runtime_api::OpenCalls::Abandon,
    };
    let stopped = hooks::handle(&runtime, end).await;
    let HookDecision::ChildReturn { value } = stopped else {
        panic!("the redacted derivation is handed back for the child to echo, got {stopped:?}");
    };
    assert!(
        !value.contains("alice@corp.example"),
        "the derivation carries no raw address: {value}"
    );
    let echoed = HookEvent::ChildEnd {
        root: root(),
        child: child(),
        value: Some(value),
        open_calls: appa_runtime_api::OpenCalls::Abandon,
    };
    assert_eq!(hooks::handle(&runtime, echoed).await, HookDecision::Ack);

    let entries = runtime.audit(&root()).expect("the audit reads");
    assert_eq!(
        entries
            .iter()
            .find(|entry| matches!(entry.event, AuditEvent::Forked { .. })),
        Some(&AuditEntry {
            trajectory: "audit-test:c1".to_string(),
            call_id: None,
            event: AuditEvent::Forked {
                parent: "audit-test".to_string(),
                seed: label("internal", "public"),
            },
        }),
        "the child inherits the parent's label at the fork",
    );
    assert!(
        entries.iter().any(|entry| {
            entry.trajectory == "audit-test:c1"
                && matches!(&entry.event, AuditEvent::Released { tool, .. } if tool == "read_hr")
        }),
        "the child's own flows record under the child: {entries:?}",
    );
    assert!(
        entries.iter().any(|entry| entry.event
            == AuditEvent::ChildReturn {
                sanitizer: Some("redactor".to_string()),
                label: label("internal", "public"),
            }),
        "the crossing names the derivation that carried it: {entries:?}",
    );
}

const ATTEST_POLICY: &str = r#"
[policy]
version = 2

[[policy.tool]]
name = "spawn"
delta = {}

[[policy.tool]]
name = "read_untrusted"
delta = { trust = "suspicious" }

[[policy.sanitizer]]
name = "attest-schema"
on = ["tool_output"]
[policy.sanitizer.permits]
trust = { from = "suspicious", to = "trusted" }

[policy.deployment]
context_control = true

[externals]
timeout_ms = 1000
max_body_bytes = 4096
"#;

async fn attest_deployment(dir: &tempfile::TempDir) -> Arc<Runtime> {
    let path = dir.path().join("appa.toml");
    std::fs::write(&path, ATTEST_POLICY).expect("the fixture writes");
    let config = Config::load(&path).expect("the fixture validates");
    let runtime = Arc::new(Runtime::open(config, dir.path().join("appa.db"), None).expect("the deployment opens"));
    let started = hooks::handle(
        &runtime,
        HookEvent::SessionStart {
            root: root(),
            principal: None,
            address: None,
            title: None,
            launch: None,
            start: None,
            settings: Default::default(),
        },
    )
    .await;
    assert_eq!(started, HookDecision::Ack);
    runtime
}

#[tokio::test]
async fn a_child_bound_attest_schema_return_crosses_in_engine() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = attest_deployment(&dir).await;

    let spawn = ProposedCall {
        tool: "spawn".to_string(),
        arguments: raw(serde_json::json!({"task": "judge the notes"})),
        cwd: None,
    };
    let attested = RemedyArguments {
        label: Some(LabelSpelling::default()),
        return_schema: Some(serde_json::json!({
            "type": "object",
            "properties": { "verdict": { "type": "string", "enum": ["allow", "deny"] } },
            "required": ["verdict"],
        })),
        no_return: false,
    };
    assert!(
        matches!(
            open_child(&runtime, spawn, Some("attest-schema"), attested).await,
            HookDecision::Context { .. }
        ),
        "an attesting fork tells the starting child its schema"
    );

    let blocked = propose(&runtime, Some(&child()), call("read_untrusted")).await;
    let accept = first_offer(&feedback_of(&blocked));
    assert!(matches!(
        runtime.execute_remedy(&acting_child(), accept).await,
        RemedyOutcome::Authorized { .. }
    ));
    released(&runtime, Some(&child()), "read_untrusted", "raw notes").await;

    let end = HookEvent::ChildEnd {
        root: root(),
        child: child(),
        value: Some(r#"{"verdict":"allow"}"#.to_string()),
        open_calls: appa_runtime_api::OpenCalls::Abandon,
    };
    assert_eq!(hooks::handle(&runtime, end).await, HookDecision::Ack);

    let entries = runtime.audit(&root()).expect("the audit reads");
    assert!(
        entries.iter().any(|entry| entry.event
            == AuditEvent::ChildReturn {
                sanitizer: Some("attest-schema".to_string()),
                label: label("trusted", "public"),
            }),
        "the reserved builtin carried the crossing in-engine: {entries:?}",
    );
}

#[tokio::test]
async fn only_a_root_names_the_audit() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = deployment(&dir).await;
    let spawn = ProposedCall {
        tool: "delegate".to_string(),
        arguments: raw(serde_json::json!({"task": "look Alice up"})),
        cwd: None,
    };
    assert_eq!(open_child(&runtime, spawn, None, as_spoken()).await, HookDecision::Ack);

    assert!(runtime.audit(&root()).is_some());
    assert!(runtime.audit(&child()).is_none(), "a child shares its family's log");
    assert!(runtime.audit(&TrajectoryId("nobody".to_string())).is_none());
}
