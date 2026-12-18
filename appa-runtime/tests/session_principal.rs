use crate::common;
use common::{actor, includes, last_offer, no_remedy_cause, propose, ran, raw, root};

use std::sync::Arc;

use appa_engine::fact::Fact;
use appa_engine::label::ChainAudience;
use appa_engine::names::AuthorityName;
use appa_engine::plan::RemedyStep;
use appa_eventlog::{Backend, LogStore};
use appa_runtime::api::{RemedyOutcome, Runtime};
use appa_runtime::{config::Config, hooks};
use appa_runtime_api::{
    Actor, HookDecision, HookEvent, OutcomeBody, Outcomes, PrincipalSource, ProposedCall, ToolOutcome, TrajectoryId,
};

/// No audience source at all: `self` has members only when a session names its principal.
const POLICY: &str = r#"
[policy]
version = 2

[[policy.tool]]
name = "read_secret"
delta = { audience = ["self"] }

[[policy.tool]]
name = "send"
parameters = { type = "object", properties = { to = { type = "string" } }, required = ["to"] }
requires = { audience = { contains = ["$to"] } }
effects = ["egress"]
delta = {}

[externals]
timeout_ms = 1000
max_body_bytes = 4096
"#;

const ALICE: &str = "alice@corp.example";

fn open(dir: &tempfile::TempDir) -> Arc<Runtime> {
    open_with(dir, POLICY)
}

fn open_with(dir: &tempfile::TempDir, policy: &str) -> Arc<Runtime> {
    let path = dir.path().join("appa.toml");
    std::fs::write(&path, policy).expect("the fixture writes");
    let config = Config::load(&path).expect("the fixture validates");
    Arc::new(Runtime::open(config, dir.path().join("appa.db"), None).expect("the deployment opens"))
}

async fn start(runtime: &Arc<Runtime>, principal: Option<&str>) -> HookDecision {
    hooks::handle(
        runtime,
        HookEvent::SessionStart {
            root: root(),
            principal: principal.map(str::to_string),
            address: None,
            title: None,
            launch: None,
            start: None,
            settings: Default::default(),
        },
    )
    .await
}

fn read_secret() -> ProposedCall {
    ProposedCall {
        tool: "read_secret".to_string(),
        arguments: raw(serde_json::json!({})),
        cwd: None,
    }
}

fn send(to: &str) -> ProposedCall {
    ProposedCall {
        tool: "send".to_string(),
        arguments: raw(serde_json::json!({ "to": to })),
        cwd: None,
    }
}

/// Narrow the root to `self` through the accepted read.
async fn narrow_to_self(runtime: &Arc<Runtime>) {
    narrow_through(runtime, read_secret).await;
}

/// Narrow the root through `call`'s accepted delta.
async fn narrow_through(runtime: &Arc<Runtime>, call: fn() -> ProposedCall) {
    let HookDecision::DenyCall { feedback, .. } = propose(runtime, call()).await else {
        panic!("the narrowing read is offered for acceptance");
    };
    assert!(matches!(
        runtime.execute_remedy(&actor(), last_offer(&feedback)).await,
        RemedyOutcome::Authorized { .. }
    ));
    assert_eq!(propose(runtime, call()).await, HookDecision::AllowCall { spawn: None });
    ran(runtime, call()).await;
}

/// The facts the family's log holds, read back from the store the runtime writes.
fn recorded(dir: &tempfile::TempDir) -> Vec<Fact> {
    let store = LogStore::open(Backend::Sqlite {
        path: dir.path().join("appa.db"),
    })
    .expect("the family's store reopens");
    let log = store
        .log(&appa_eventlog::TrajectoryId::new(root().0))
        .expect("the family's log reads");
    log.facts().to_vec()
}

/// No source answers `self` here and no principal stands for it, so a recipient check under a
/// `self` label fails: the call is decided and recorded like any failed requirement, and an
/// authority that permits the gap is offered for it.
#[tokio::test]
async fn without_a_principal_an_unsourced_self_fails_the_check_and_offers_the_authority() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let policy = POLICY.replace(
        "[externals]",
        "[[policy.authority]]\nname = \"reviewer\"\n[policy.authority.permits]\naudience_missing = [\"public\"]\n\n[externals]",
    );
    let runtime = open_with(&dir, &policy);
    assert_eq!(start(&runtime, None).await, HookDecision::Ack);
    narrow_to_self(&runtime).await;
    let before = recorded(&dir).len();

    let HookDecision::DenyCall { offers, outcomes, .. } = propose(&runtime, send(ALICE)).await else {
        panic!("the send is denied");
    };
    assert_ne!(outcomes, Some(Outcomes::Integrity));
    assert_eq!(offers.len(), 1);

    let facts = recorded(&dir);
    let decided = facts[before..].iter().find_map(|fact| match fact {
        Fact::ProposalBatchDecided {
            proposals, released, ..
        } => Some((proposals.len(), released.len())),
        _ => None,
    });
    assert_eq!(
        decided,
        Some((1, 0)),
        "the blocked proposal is decided and released nothing"
    );
    let authorities: Vec<&RemedyStep> = facts[before..]
        .iter()
        .filter_map(|fact| match fact {
            Fact::OfferOpened { plan, .. } => Some(plan.steps.iter()),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(
        authorities,
        vec![&RemedyStep::Authorize(AuthorityName::new("reviewer"))]
    );
}

/// The unanswerable level on the recipients' side fails the check too: an empty `self`
/// would let a requirement naming it pass under any label.
#[tokio::test]
async fn without_a_principal_a_requirement_naming_an_unsourced_self_is_not_met() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let policy = POLICY.replace(
        "[externals]",
        &format!("[[policy.tool]]\nname = \"read_alice\"\ndelta = {{ audience = [\"{ALICE}\"] }}\n\n[externals]"),
    );
    let runtime = open_with(&dir, &policy);
    assert_eq!(start(&runtime, None).await, HookDecision::Ack);
    narrow_through(&runtime, || ProposedCall {
        tool: "read_alice".to_string(),
        arguments: raw(serde_json::json!({})),
        cwd: None,
    })
    .await;

    let HookDecision::DenyCall { offers, outcomes, .. } = propose(&runtime, send("self")).await else {
        panic!("the send to `self` is denied");
    };
    assert!(offers.is_empty());
    assert_eq!(outcomes, Some(Outcomes::HardBlock));
}

#[tokio::test]
async fn the_session_principal_is_the_self_audience() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = open(&dir);
    assert_eq!(start(&runtime, Some(ALICE)).await, HookDecision::Ack);
    narrow_to_self(&runtime).await;

    assert_eq!(
        propose(&runtime, send(ALICE)).await,
        HookDecision::AllowCall { spawn: None }
    );
    assert!(matches!(
        propose(&runtime, send("bob@corp.example")).await,
        HookDecision::DenyCall { .. }
    ));
}

/// Without a principal the policy's own `self` sources answer, and this policy has none: the
/// same fail-closed gap as before principals existed.
#[tokio::test]
async fn without_a_principal_an_unsourced_self_denies_as_a_policy_gap() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = open(&dir);
    assert_eq!(start(&runtime, None).await, HookDecision::Ack);
    narrow_to_self(&runtime).await;

    let HookDecision::DenyCall { offers, outcomes, .. } = propose(&runtime, send(ALICE)).await else {
        panic!("the send is denied");
    };
    assert!(offers.is_empty());
    assert_eq!(outcomes, Some(Outcomes::HardBlock));
    let cause = no_remedy_cause(&runtime, &root());
    assert_eq!(cause.gaps, vec![includes(&[ALICE])]);
    assert_eq!(cause.unanswerable, vec![ChainAudience::Self_]);
}

#[tokio::test]
async fn a_principal_that_is_not_an_address_refuses_the_start() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = open(&dir);
    for malformed in ["alice", "self", "@team", "slack:U1"] {
        assert!(
            matches!(start(&runtime, Some(malformed)).await, HookDecision::Refuse { .. }),
            "{malformed:?}"
        );
    }
    assert_eq!(start(&runtime, Some(ALICE)).await, HookDecision::Ack);
}

/// A reopen keeps the principal the opening pinned: naming it again or naming none continues,
/// naming another refuses.
#[tokio::test]
async fn a_reopened_session_cannot_change_its_principal() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = open(&dir);
    assert_eq!(start(&runtime, Some(ALICE)).await, HookDecision::Ack);
    assert!(matches!(
        start(&runtime, Some("bob@corp.example")).await,
        HookDecision::Refuse { .. }
    ));
    assert_eq!(start(&runtime, None).await, HookDecision::Ack);
    assert_eq!(start(&runtime, Some("alice@CORP.example")).await, HookDecision::Ack);

    narrow_to_self(&runtime).await;
    assert_eq!(
        propose(&runtime, send(ALICE)).await,
        HookDecision::AllowCall { spawn: None }
    );
}

/// A session opened for no one cannot later be claimed for someone.
#[tokio::test]
async fn a_session_opened_without_a_principal_cannot_gain_one() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = open(&dir);
    assert_eq!(start(&runtime, None).await, HookDecision::Ack);
    assert!(matches!(
        start(&runtime, Some(ALICE)).await,
        HookDecision::Refuse { .. }
    ));

    narrow_to_self(&runtime).await;
    assert!(matches!(
        propose(&runtime, send(ALICE)).await,
        HookDecision::DenyCall { .. }
    ));
}

#[tokio::test]
async fn a_root_fork_acts_for_its_parents_principal() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = open(&dir);
    assert_eq!(start(&runtime, Some(ALICE)).await, HookDecision::Ack);
    narrow_to_self(&runtime).await;

    let fork = TrajectoryId("test-fork".to_string());
    runtime
        .open_root_fork(&root(), &root(), &fork, Default::default())
        .expect("the root forks");
    let on_fork = |call: ProposedCall| {
        hooks::handle(
            &runtime,
            HookEvent::ToolCall {
                actor: Actor {
                    root: fork.clone(),
                    child: None,
                },
                call,
                call_id: None,
                spawn: None,
                prompt: None,
                ruling: None,
                declares: None,
            },
        )
    };
    assert_eq!(on_fork(send(ALICE)).await, HookDecision::AllowCall { spawn: None });
    assert!(matches!(
        on_fork(send("bob@corp.example")).await,
        HookDecision::DenyCall { .. }
    ));
}

/// A kagent `session_start` posted to `/hook` with the runtime opted into the wire principal.
async fn wire_start(runtime: &Arc<Runtime>, principal: &str, inventory: Option<serde_json::Value>) -> u16 {
    let mut body = serde_json::json!({
        "protocol": 1,
        "adapter": "kagent",
        "event": "session_start",
        "root_id": "s1",
        "principal": principal,
    });
    if let Some(inventory) = inventory {
        body["inventory"] = inventory;
    }
    let body = serde_json::to_vec(&body).expect("the event serializes");
    hooks::answer(runtime, &appa_adapter_kagent::adapter(), PrincipalSource::Wire, &body)
        .await
        .0
}

/// A kagent inventory observing the one tool `name` on MCP `server`.
fn inventory(server: &str, name: &str) -> serde_json::Value {
    serde_json::json!({
        "tools": [{ "name": name, "tool": format!("mcp:{server}/{name}") }],
        "sources": [{ "server": server, "status": "complete", "dynamic": false }],
    })
}

#[tokio::test]
async fn a_wire_principal_is_the_self_audience() {
    for inventory in [None, Some(inventory("demo-tools", "k8s_scale"))] {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime = open(&dir);
        assert_eq!(wire_start(&runtime, ALICE, inventory).await, 200);
        acts_for_alice(&runtime).await;
    }
}

/// The wire-started root narrows to `self` and then reaches exactly Alice.
async fn acts_for_alice(runtime: &Arc<Runtime>) {
    let actor = Actor {
        root: TrajectoryId("kagent:s1".to_string()),
        child: None,
    };
    let call = |call: ProposedCall| {
        hooks::handle(
            runtime,
            HookEvent::ToolCall {
                actor: actor.clone(),
                call,
                call_id: None,
                spawn: None,
                prompt: None,
                ruling: None,
                declares: None,
            },
        )
    };
    let HookDecision::DenyCall { feedback, .. } = call(read_secret()).await else {
        panic!("the narrowing read is offered for acceptance");
    };
    assert!(matches!(
        runtime.execute_remedy(&actor, last_offer(&feedback)).await,
        RemedyOutcome::Authorized { .. }
    ));
    assert_eq!(call(read_secret()).await, HookDecision::AllowCall { spawn: None });
    let result = HookEvent::ToolResult {
        actor: actor.clone(),
        call: read_secret(),
        call_id: None,
        outcome: ToolOutcome::Success {
            body: OutcomeBody::Available("done".to_string()),
        },
    };
    assert_eq!(hooks::handle(runtime, result).await, HookDecision::Ack);

    assert_eq!(call(send(ALICE)).await, HookDecision::AllowCall { spawn: None });
    assert!(matches!(
        call(send("bob@corp.example")).await,
        HookDecision::DenyCall { .. }
    ));
}

#[tokio::test]
async fn a_wire_principal_that_is_not_an_address_refuses_the_start() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = open(&dir);
    assert_eq!(wire_start(&runtime, "alice", None).await, 409);
    assert_eq!(wire_start(&runtime, ALICE, None).await, 200);
}

/// A refused principal opens no root before its inventory lands, so the corrected retry
/// opens the root for its own principal.
#[tokio::test]
async fn a_refused_principal_with_an_inventory_leaves_no_root_behind() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = open(&dir);
    let observed = || Some(inventory("demo-tools", "k8s_scale"));
    assert_eq!(wire_start(&runtime, "alice", observed()).await, 409);
    assert_eq!(wire_start(&runtime, ALICE, observed()).await, 200);
    acts_for_alice(&runtime).await;
}

/// A reopen naming another principal is refused before its inventory is observed: the name
/// it would have bound stays free for another server.
#[tokio::test]
async fn a_mismatched_reopen_with_an_inventory_changes_no_stored_inventory() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = open(&dir);
    let start = |principal, server, name| wire_start(&runtime, principal, Some(inventory(server, name)));
    assert_eq!(start(ALICE, "demo-tools", "k8s_scale").await, 200);
    assert_eq!(
        start(ALICE, "other-tools", "k8s_scale").await,
        409,
        "a stored name cannot be bound to another server"
    );
    assert_eq!(start("bob@corp.example", "demo-tools", "k8s_delete").await, 409);
    assert_eq!(
        start(ALICE, "other-tools", "k8s_delete").await,
        200,
        "the refused reopen bound nothing"
    );
}
