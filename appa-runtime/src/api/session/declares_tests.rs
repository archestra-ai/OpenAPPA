use super::super::Runtime;
use super::*;
use crate::api::host::AheadState;
use crate::api::{Actor, RemedyAttempt, RemedyOutcome, SpawnBinding, ToolCallDecision};
use crate::config::Config;
use crate::engine::LabelSpelling;
use appa_engine::fact::{Fact, ReturnPolicy};
use appa_eventlog::{AheadAttempt, AheadOutcome};

const TOOLS: &str = r#"
[policy]
version = 2

[[policy.tool]]
name = "fetch"
parameters = { type = "object", properties = { a = { type = "integer" } } }
delta = {}

[[policy.tool]]
name = "taint"
parameters = { type = "object", properties = { a = { type = "integer" } } }
delta = { trust = "suspicious" }
"#;

/// The reserved sanitizer a return declared with a schema crosses through.
const ATTEST: &str = r#"
[[policy.sanitizer]]
name = "attest-schema"
on = ["tool_output"]
[policy.sanitizer.permits]
trust = { from = "suspicious", to = "trusted" }
"#;

const DEPLOYMENT: &str = r#"
[policy.deployment]
context_control = true

[externals]
timeout_ms = 2000
max_body_bytes = 65536
"#;

/// A runtime whose root is open, serving a policy that does or does not register
/// `attest-schema`. The directory lives as long as the runtime.
struct Deployed {
    dir: tempfile::TempDir,
    runtime: Runtime,
}

impl Deployed {
    fn config(&self, text: &str) -> Config {
        let path = self.dir.path().join("appa.toml");
        std::fs::write(&path, text).expect("the fixture writes");
        Config::load(&path).expect("the fixture validates")
    }

    /// Another runtime process serving the same store, as a host's second replica does.
    fn replica(&self) -> Runtime {
        let config = Config::load(&self.dir.path().join("appa.toml")).expect("the fixture validates");
        Runtime::open(config, self.dir.path().join("appa.db"), None).expect("the replica opens")
    }
}

fn policy(attesting: bool) -> String {
    let attest = if attesting { ATTEST } else { "" };
    format!("{TOOLS}{attest}{DEPLOYMENT}")
}

fn deployed(attesting: bool) -> Deployed {
    deployed_serving(&policy(attesting))
}

fn deployed_serving(text: &str) -> Deployed {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let path = dir.path().join("appa.toml");
    std::fs::write(&path, text).expect("the fixture writes");
    let runtime = Runtime::open(
        Config::load(&path).expect("the fixture validates"),
        dir.path().join("appa.db"),
        None,
    )
    .expect("the runtime opens");
    runtime.create_session(root(), None).expect("a fresh root opens");
    Deployed { dir, runtime }
}

fn root() -> TrajectoryId {
    TrajectoryId("cc:root".to_string())
}

fn session(runtime: &Runtime) -> Session {
    runtime.session(&root(), &root()).expect("the session reattaches")
}

fn call(tool: &str, a: i64) -> ProposedCall {
    ProposedCall {
        tool: tool.to_string(),
        arguments: raw(serde_json::json!({ "a": a })),
        cwd: None,
    }
}

/// The bare declaration: the return crosses as spoken, floored at this session's label.
fn as_spoken() -> RemedyArguments {
    RemedyArguments {
        label: Some(LabelSpelling::default()),
        return_schema: None,
        no_return: false,
    }
}

fn attested() -> RemedyArguments {
    RemedyArguments {
        label: Some(LabelSpelling::default()),
        return_schema: Some(serde_json::json!({
            "type": "object",
            "properties": { "days": { "type": "integer", "minimum": 0, "maximum": 30 } },
            "required": ["days"],
        })),
        no_return: false,
    }
}

async fn declaring(
    runtime: &Runtime,
    spawn: ProposedCall,
    call_id: &str,
    declares: RemedyArguments,
) -> Result<ToolCallDecision, EventError> {
    session(runtime)
        .on_spawn_declaring(
            spawn,
            Some(call_id.to_string()),
            SpawnNaming::Unnamed,
            None,
            DeclaredReturn::Arguments(declares),
        )
        .await
}

fn facts(runtime: &Runtime, kind: impl Fn(&Fact) -> bool) -> usize {
    let log = runtime.inner.log(&root()).expect("the log reads");
    log.facts().iter().filter(|fact| kind(fact)).count()
}

fn dispatches(runtime: &Runtime) -> usize {
    facts(runtime, |fact| matches!(fact, Fact::DispatchOpened { .. }))
}

fn forks(runtime: &Runtime) -> usize {
    facts(runtime, |fact| matches!(fact, Fact::ForkPrepared { .. }))
}

fn approvals(runtime: &Runtime) -> usize {
    facts(runtime, |fact| matches!(fact, Fact::CallApproved { .. }))
}

fn declarations(runtime: &Runtime) -> usize {
    facts(runtime, |fact| {
        matches!(
            fact,
            Fact::CallApproved {
                acceptance: None,
                output: None,
                return_policy: Some(_),
                rulings,
                ..
            } if rulings.is_empty()
        )
    })
}

/// Every approval spent, by the offer that approved it: each one at most once.
fn spent(runtime: &Runtime) -> Vec<appa_engine::value::OfferId> {
    let log = runtime.inner.log(&root()).expect("the log reads");
    log.facts()
        .iter()
        .filter_map(|fact| match fact {
            Fact::CallApprovalConsumed { offer, .. } => Some(*offer),
            _ => None,
        })
        .collect()
}

/// The return policy each prepared fork carries.
fn fork_returns(runtime: &Runtime) -> Vec<ReturnPolicy> {
    let log = runtime.inner.log(&root()).expect("the log reads");
    log.facts()
        .iter()
        .filter_map(|fact| match fact {
            Fact::ForkPrepared { return_policy, .. } => Some(return_policy.clone()),
            _ => None,
        })
        .collect()
}

fn crossing_through(policy: &ReturnPolicy) -> Option<Option<String>> {
    match policy {
        ReturnPolicy::Crossing(crossing) => Some(
            crossing
                .sanitizer
                .as_ref()
                .map(|sanitizer| sanitizer.name().as_str().to_string()),
        ),
        ReturnPolicy::Void | ReturnPolicy::Deferred => None,
    }
}

fn declares_offered(decision: &ToolCallDecision) -> bool {
    matches!(decision, ToolCallDecision::Deny { offers, .. } if offers.iter().any(|offer| offer.returns.is_some()))
}

fn binding(decision: Result<ToolCallDecision, EventError>) -> SpawnBinding {
    match decision {
        Ok(ToolCallDecision::Allow {
            spawn: Some(binding), ..
        }) => binding,
        other => panic!("the spawn releases with its fork, got {other:?}"),
    }
}

#[tokio::test]
async fn a_spawn_with_nothing_else_to_settle_is_released_by_the_proposal_that_declares_its_return() {
    let Deployed { runtime, .. } = deployed(false);
    binding(declaring(&runtime, call("fetch", 1), "toolu-1", as_spoken()).await);
    assert_eq!(dispatches(&runtime), 1);
    assert_eq!(forks(&runtime), 1);
    assert_eq!(declarations(&runtime), 1, "the return was declared once");
    assert_eq!(spent(&runtime).len(), 1, "the declaration was spent by the release");
    assert_eq!(
        fork_returns(&runtime).iter().map(crossing_through).collect::<Vec<_>>(),
        vec![Some(None)],
        "the return crosses as spoken"
    );
}

/// The probe this replaces spent the approval a narrowing left standing and prepared a fork
/// nothing could take back. The declaring proposal stands at the narrowing's block instead,
/// and the call proposed again after it releases once.
#[tokio::test]
async fn a_spawn_that_also_narrows_declares_then_releases_once_after_its_narrowing_is_accepted() {
    let Deployed { runtime, .. } = deployed(false);
    let blocked = declaring(&runtime, call("taint", 1), "toolu-1", as_spoken())
        .await
        .expect("the spawn is judged");
    let ToolCallDecision::Deny { offers, .. } = &blocked else {
        panic!("the narrowing still blocks the spawn: {blocked:?}");
    };
    assert!(!offers.is_empty(), "the narrowing is offered");
    assert!(
        !declares_offered(&blocked),
        "the declaration stands, so no plan declares"
    );
    assert_eq!(declarations(&runtime), 1);
    assert_eq!(dispatches(&runtime), 0);

    let log = runtime.inner.log(&root()).expect("the log reads");
    let narrowing = crate::engine::resolve_rendered(&log, &OfferId(offers[0].id.clone())).expect("the offer resolves");
    assert!(matches!(
        session(&runtime)
            .on_remedy(narrowing, RemedyArguments::default(), None, None)
            .await,
        Ok(RemedyDecision::Authorized { .. })
    ));

    let child_binding = binding(declaring(&runtime, call("taint", 1), "toolu-2", as_spoken()).await);
    assert_eq!(dispatches(&runtime), 1);
    assert_eq!(forks(&runtime), 1);
    assert_eq!(declarations(&runtime), 1, "the retry declared nothing again");
    let spent = spent(&runtime);
    let distinct: std::collections::BTreeSet<_> = spent.iter().collect();
    assert_eq!(distinct.len(), spent.len(), "no approval was spent twice: {spent:?}");
    assert_eq!(spent.len(), 1, "the release spent the narrowing's approval once");

    let child = session(&runtime)
        .on_child_start(
            TrajectoryId("cc:root:child".to_string()),
            SpawnRef::Binding(child_binding),
        )
        .expect("the fork binds and the child opens");
    assert!(matches!(
        child.on_child_end(Some("done".to_string())).await,
        Ok(ChildReturnDecision::Returned { .. })
    ));
}

/// The probe this replaces was released while the first spawn waited to start, and failed
/// the second spawn's fork. The declaring proposal is refused as outstanding instead, spends
/// nothing, and the call releases once proposed again after the first child starts.
#[tokio::test]
async fn a_spawn_proposed_while_another_waits_spends_nothing_and_releases_when_proposed_again() {
    let Deployed { runtime, .. } = deployed(false);
    let first = binding(declaring(&runtime, call("fetch", 1), "toolu-1", as_spoken()).await);
    assert!(matches!(
        declaring(&runtime, call("fetch", 2), "toolu-2", as_spoken()).await,
        Err(EventError::SpawnOutstanding)
    ));
    assert_eq!(dispatches(&runtime), 1);
    assert_eq!(forks(&runtime), 1);
    assert_eq!(spent(&runtime).len(), 1, "only the first spawn spent its declaration");

    session(&runtime)
        .on_child_start(TrajectoryId("cc:root:first".to_string()), SpawnRef::Binding(first))
        .expect("the first child starts");
    binding(declaring(&runtime, call("fetch", 2), "toolu-2", as_spoken()).await);
    assert_eq!(dispatches(&runtime), 2);
    assert_eq!(forks(&runtime), 2);
    assert_eq!(declarations(&runtime), 2, "each spawn declared once");
    assert_eq!(spent(&runtime).len(), 2);
}

#[tokio::test]
async fn an_attested_declaration_releases_the_spawn_behind_attest_schema() {
    let Deployed { runtime, .. } = deployed(true);
    binding(declaring(&runtime, call("fetch", 1), "toolu-1", attested()).await);
    assert_eq!(
        fork_returns(&runtime).iter().map(crossing_through).collect::<Vec<_>>(),
        vec![Some(Some(appa_engine::names::SanitizerName::ATTEST_SCHEMA.to_string()))],
    );
}

#[tokio::test]
async fn an_attested_declaration_no_plan_fits_is_not_applied_and_the_spawn_stays_blocked() {
    let Deployed { runtime, .. } = deployed(false);
    let decision = declaring(&runtime, call("fetch", 1), "toolu-1", attested())
        .await
        .expect("the spawn is judged");
    assert!(
        declares_offered(&decision),
        "the block still offers its own declarations: {decision:?}"
    );
    assert_eq!(approvals(&runtime), 0, "nothing was applied");
    assert_eq!(dispatches(&runtime), 0);
}

#[tokio::test]
async fn a_repeat_of_a_released_spawn_answers_its_release_without_another_dispatch() {
    let Deployed { runtime, .. } = deployed(false);
    let released = declaring(&runtime, call("fetch", 1), "toolu-1", as_spoken())
        .await
        .expect("the spawn is judged");
    let repeated = declaring(&runtime, call("fetch", 1), "toolu-1", as_spoken())
        .await
        .expect("the repeat is answered");
    assert_eq!(released, repeated);
    assert_eq!(dispatches(&runtime), 1);
    assert_eq!(forks(&runtime), 1);
    assert_eq!(declarations(&runtime), 1);
}

#[tokio::test]
async fn a_repeat_of_a_spawn_still_blocked_declares_nothing_again() {
    let Deployed { runtime, .. } = deployed(false);
    let blocked = declaring(&runtime, call("taint", 1), "toolu-1", as_spoken())
        .await
        .expect("the spawn is judged");
    let repeated = declaring(&runtime, call("taint", 1), "toolu-1", as_spoken())
        .await
        .expect("the repeat is answered");
    assert_eq!(blocked, repeated, "the repeat stands at the same block");
    assert_eq!(declarations(&runtime), 1);
    assert_eq!(approvals(&runtime), 1);
    assert_eq!(dispatches(&runtime), 0);
}

#[tokio::test]
async fn a_return_declared_ahead_is_taken_before_the_one_the_proposal_declares() {
    let Deployed { runtime, .. } = deployed(true);
    let acting = Actor {
        root: root(),
        child: None,
    };
    assert!(matches!(
        runtime
            .declare_return_ahead(&acting, as_spoken(), RemedyAttempt("r1".to_string()))
            .await,
        RemedyOutcome::Returned { .. }
    ));
    binding(declaring(&runtime, call("fetch", 1), "toolu-1", attested()).await);
    let ahead = AheadState::fold(runtime.inner.log(&root()).expect("the log reads").host_records());
    assert_eq!(
        ahead.settlement(&root(), &AheadAttempt::Host("r1".to_string())),
        Some(AheadOutcome::Applied)
    );
    assert_eq!(
        fork_returns(&runtime).iter().map(crossing_through).collect::<Vec<_>>(),
        vec![Some(None)],
        "the return crosses as declared ahead, as spoken"
    );
    assert_eq!(declarations(&runtime), 1);
}

/// The canonical ids of the offers a block rendered.
fn canonical(runtime: &Runtime, offers: &[appa_runtime_api::OfferedRemedy]) -> Vec<String> {
    let log = runtime.inner.log(&root()).expect("the log reads");
    offers
        .iter()
        .filter_map(|offer| crate::engine::resolve_rendered(&log, &OfferId(offer.id.clone())))
        .map(|offer| offer.0)
        .collect()
}

/// The canonical ids of every offer the family accepted.
fn accepted(runtime: &Runtime) -> Vec<String> {
    let log = runtime.inner.log(&root()).expect("the log reads");
    log.facts()
        .iter()
        .filter_map(|fact| match fact {
            Fact::OfferAccepted { offer, .. } => Some(offer.to_hex()),
            _ => None,
        })
        .collect()
}

async fn undeclared(runtime: &Runtime, spawn: ProposedCall, call_id: &str) -> ToolCallDecision {
    session(runtime)
        .on_tool_call_identified(
            spawn,
            Some(call_id.to_string()),
            Some(SpawnKind::Single(SpawnNaming::Unnamed)),
            None,
        )
        .await
        .expect("the spawn is judged")
}

/// A reload and another call's denial leave the block the call stood at stale: the hook's
/// proposal is decided afresh and applies the fitting offer of the new block.
#[tokio::test]
async fn a_fitting_offer_gone_stale_is_replaced_and_applied_in_the_same_hook() {
    let deployed = deployed(true);
    let runtime = &deployed.runtime;
    let ToolCallDecision::Deny { offers, .. } = undeclared(runtime, call("fetch", 1), "toolu-x").await else {
        panic!("an undeclared spawn is blocked");
    };
    let first = canonical(runtime, &offers);
    runtime
        .reload(deployed.config(&policy(false)))
        .expect("the runtime reloads");
    assert!(matches!(
        session(runtime).on_tool_call(call("taint", 1), false).await,
        Ok(ToolCallDecision::Deny { .. })
    ));
    let stale = session(runtime)
        .with_view(|context| Ok(context.fitting_offer(&offers, &as_spoken())))
        .expect("the view reads");
    assert_eq!(stale, Fit::Stale);
    binding(declaring(runtime, call("fetch", 1), "toolu-x", as_spoken()).await);
    let applied = accepted(runtime);
    assert_eq!(applied.len(), 1, "{applied:?}");
    assert!(!first.contains(&applied[0]), "the stale offer was not applied");
    assert_eq!(dispatches(runtime), 1);
    assert_eq!(forks(runtime), 1);
    assert_eq!(declarations(runtime), 1);
}

/// Another delivery of the call executed the fitting offer: the block it was rendered in reads
/// it as taken, not as a declaration no plan fits, and the call proposed again is released by
/// that declaration.
#[tokio::test]
async fn a_fitting_offer_another_delivery_took_is_not_unfit() {
    let Deployed { runtime, .. } = deployed(false);
    let ToolCallDecision::Deny { offers, .. } = undeclared(&runtime, call("fetch", 1), "toolu-x").await else {
        panic!("an undeclared spawn is blocked");
    };
    let log = runtime.inner.log(&root()).expect("the log reads");
    let as_spoken_offer = offers
        .iter()
        .find(|offer| offer.returns == Some(appa_runtime_api::OfferedReturn::AsSpoken))
        .and_then(|offer| crate::engine::resolve_rendered(&log, &OfferId(offer.id.clone())))
        .expect("the bare declaration is offered");
    assert!(matches!(
        session(&runtime)
            .on_remedy(as_spoken_offer, as_spoken(), None, None)
            .await,
        Ok(RemedyDecision::Authorized { .. })
    ));
    let fit = session(&runtime)
        .with_view(|context| Ok(context.fitting_offer(&offers, &as_spoken())))
        .expect("the view reads");
    assert_eq!(fit, Fit::Ended);
    binding(declaring(&runtime, call("fetch", 1), "toolu-x", as_spoken()).await);
    assert_eq!(declarations(&runtime), 1);
    assert_eq!(dispatches(&runtime), 1);
}

/// Two deliveries of one call, on two replicas at once: whichever applies the declaration,
/// the other reads the release, and the call is released once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_deliveries_of_one_declaring_spawn_release_it_once() {
    for _ in 0..8 {
        let deployed = deployed(false);
        let replica = deployed.replica();
        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
        let tasks: Vec<_> = [&deployed.runtime, &replica]
            .into_iter()
            .map(|runtime| {
                let session = session(runtime);
                let barrier = std::sync::Arc::clone(&barrier);
                tokio::spawn(async move {
                    barrier.wait().await;
                    session
                        .on_spawn_declaring(
                            call("fetch", 1),
                            Some("toolu-x".to_string()),
                            SpawnNaming::Unnamed,
                            None,
                            DeclaredReturn::Arguments(as_spoken()),
                        )
                        .await
                })
            })
            .collect();
        let mut decisions = Vec::new();
        for task in tasks {
            decisions.push(task.await.expect("the task joins"));
        }
        let [a, b] = <[_; 2]>::try_from(decisions).expect("two deliveries were decided");
        let shown = format!("{a:?} {b:?}");
        assert_eq!(binding(a), binding(b), "{shown}");
        assert_eq!(dispatches(&deployed.runtime), 1);
        assert_eq!(forks(&deployed.runtime), 1);
        assert_eq!(declarations(&deployed.runtime), 1);
    }
}

/// A refused schema does not change the block's offers or authorize another route.
#[tokio::test]
async fn a_declaration_no_plan_fits_adds_its_notice_to_the_undeclared_block() {
    let Deployed { runtime, .. } = deployed(false);
    let ToolCallDecision::Deny {
        feedback,
        outcomes,
        offers,
        display,
        review,
    } = undeclared(&runtime, call("fetch", 1), "toolu-x").await
    else {
        panic!("an undeclared spawn is blocked");
    };
    let decision = declaring(&runtime, call("fetch", 1), "toolu-x", attested())
        .await
        .expect("the spawn is judged");
    let ToolCallDecision::Deny { feedback: refused, .. } = &decision else {
        panic!("no attestation route was offered");
    };
    let (notice, rest) = refused.split_once("\n\n").expect("notice before the block");
    assert!(notice.contains("attest-schema"), "{notice}");
    assert!(notice.contains("return_schema"), "{notice}");
    assert!(notice.ends_with(super::call::APPLY_BELOW), "{notice}");
    assert_eq!(rest, feedback);
    assert_eq!(
        decision,
        ToolCallDecision::Deny {
            feedback: refused.clone(),
            outcomes,
            offers,
            display,
            review,
        }
    );
    assert_eq!(approvals(&runtime), 0);
}

#[tokio::test]
async fn inline_shape_errors_only_reach_the_model_when_attestation_is_offered() {
    for (enabled, kind) in [
        (false, SpawnKind::Single(SpawnNaming::Unnamed)),
        (true, SpawnKind::Single(SpawnNaming::Unnamed)),
        (true, SpawnKind::FanOut),
    ] {
        let Deployed { runtime, .. } = deployed(enabled);
        let malformed = RemedyArguments {
            return_schema: Some(serde_json::json!({"type": "boolean"})),
            ..as_spoken()
        };
        let ToolCallDecision::Deny { feedback, offers, .. } = session(&runtime)
            .on_spawn_declaring_as(
                call("fetch", 1),
                Some("call".to_string()),
                kind,
                Some(PromptKey("prompt".to_string())),
                DeclaredReturn::Arguments(malformed),
            )
            .await
            .expect("the spawn is judged")
        else {
            panic!("a bad shape cannot release a spawn");
        };
        let offered = offers.iter().any(|offer| {
            matches!(
                &offer.returns,
                Some(appa_runtime_api::OfferedReturn::Sanitized { sanitizer }) if sanitizer == "attest-schema"
            )
        });
        assert_eq!(offered, enabled && kind != SpawnKind::FanOut);
        let notice = feedback.lines().next().expect("a notice");
        assert_eq!(notice.contains("closed object"), offered, "{notice}");
        assert_eq!(notice.contains("attest-schema"), !offered, "{notice}");
        assert_eq!(approvals(&runtime), 0);
        assert_eq!(forks(&runtime), 0);
        assert_eq!(dispatches(&runtime), 0);
    }
}

#[tokio::test]
async fn the_prepared_fork_carries_the_declared_floor_and_the_attested_shape() {
    let Deployed { runtime, .. } = deployed(true);
    let schema = serde_json::json!({
        "type": "object",
        "properties": { "days": { "type": "integer", "minimum": 0, "maximum": 30 } },
        "required": ["days"],
    });
    let declares = RemedyArguments {
        label: Some(LabelSpelling {
            trust: Some("suspicious".to_string()),
            audience: None,
        }),
        return_schema: Some(schema.clone()),
        no_return: false,
    };
    binding(declaring(&runtime, call("fetch", 1), "toolu-1", declares).await);
    let suspicious = session(&runtime)
        .with_view(|context| Ok(context.engine().trust_chain().rank_of("suspicious")))
        .expect("the view reads")
        .expect("the chain names the rank");
    let expected = ReturnPolicy::Crossing(appa_engine::fact::CrossingReturn {
        floor: appa_engine::label::Label::new(suspicious, appa_engine::label::Audience::public()),
        sanitizer: Some(appa_engine::fact::ReturnSanitizer::Attest(
            appa_engine::shape::ReturnShape::compile(&schema).expect("the schema compiles"),
        )),
    });
    assert_eq!(fork_returns(&runtime), vec![expected]);
}

#[tokio::test]
async fn a_declaration_whose_application_fails_to_commit_refuses_and_leaves_no_approval() {
    let Deployed { runtime, .. } = deployed(false);
    // The proposal's denial commits; the application's commit fails.
    runtime.store().fail_commit_after(1);
    assert!(matches!(
        declaring(&runtime, call("fetch", 1), "toolu-1", as_spoken()).await,
        Err(EventError::Storage(_))
    ));
    assert_eq!(
        facts(&runtime, |fact| matches!(fact, Fact::ProposalBatchDecided { .. })),
        1,
        "the denial committed"
    );
    assert_eq!(approvals(&runtime), 0);
    assert_eq!(accepted(&runtime), Vec::<String>::new());
    assert_eq!(dispatches(&runtime), 0);
    binding(declaring(&runtime, call("fetch", 1), "toolu-1", as_spoken()).await);
    assert_eq!(declarations(&runtime), 1);
    assert_eq!(dispatches(&runtime), 1);
}

#[tokio::test]
async fn a_deployment_without_context_control_releases_a_declaring_spawn_unmarked_and_declares_nothing() {
    let Deployed { runtime, .. } = deployed_serving(&format!(
        "{TOOLS}{}",
        DEPLOYMENT.replace("context_control = true", "context_control = false")
    ));
    assert!(
        matches!(
            declaring(&runtime, call("fetch", 1), "toolu-1", as_spoken()).await,
            Ok(ToolCallDecision::Allow { spawn: None, .. })
        ),
        "the deployment releases the spawn unmarked, so there is no fork for a declaration to bind"
    );
    assert_eq!(declarations(&runtime), 0);
    assert_eq!(approvals(&runtime), 0);
    assert_eq!(forks(&runtime), 0);
    assert_eq!(dispatches(&runtime), 1);
}

async fn deferring(runtime: &Runtime, spawn: ProposedCall, call_id: &str) -> Result<ToolCallDecision, EventError> {
    session(runtime)
        .on_spawn_declaring(
            spawn,
            Some(call_id.to_string()),
            SpawnNaming::Unnamed,
            None,
            DeclaredReturn::Deferred,
        )
        .await
}

#[tokio::test]
async fn a_deferred_return_declared_on_a_spawn_without_a_call_id_is_refused_and_writes_nothing() {
    let Deployed { runtime, .. } = deployed(false);
    let refused = session(&runtime)
        .on_spawn_declaring(
            call("fetch", 1),
            None,
            SpawnNaming::Unnamed,
            None,
            DeclaredReturn::Deferred,
        )
        .await;
    assert!(matches!(refused, Err(EventError::DeferralUnkeyed)), "{refused:?}");
    assert_eq!(dispatches(&runtime), 0);
    assert_eq!(declarations(&runtime), 0);
}

#[tokio::test]
async fn a_declaring_spawn_with_an_empty_call_id_is_refused_and_writes_nothing() {
    let Deployed { runtime, .. } = deployed(false);
    let opened = runtime.inner.log(&root()).expect("the log reads");
    let refused = declaring(&runtime, call("fetch", 1), "", as_spoken()).await;
    assert!(matches!(refused, Err(EventError::CallIdReused)), "{refused:?}");
    let after = runtime.inner.log(&root()).expect("the log reads");
    assert_eq!(after.basis(), opened.basis());
    assert_eq!(after.host_records(), opened.host_records());
}

#[tokio::test]
async fn a_spawn_proposed_with_a_deferred_return_is_released_under_it() {
    let Deployed { runtime, .. } = deployed(false);
    binding(deferring(&runtime, call("fetch", 1), "toolu-1").await);
    assert_eq!(declarations(&runtime), 1, "the return was declared once");
    assert_eq!(spent(&runtime).len(), 1, "the declaration was spent by the release");
    assert_eq!(fork_returns(&runtime), vec![ReturnPolicy::Deferred]);
}

#[tokio::test]
async fn a_deferred_return_is_declared_for_its_own_proposal_and_not_for_the_same_call_without_it() {
    let Deployed { runtime, .. } = deployed(false);
    // The narrowing keeps the deferral declared and unspent.
    let blocked = deferring(&runtime, call("taint", 1), "toolu-1")
        .await
        .expect("the spawn is judged");
    assert!(matches!(blocked, ToolCallDecision::Deny { .. }));
    assert_eq!(declarations(&runtime), 1);

    // The same call proposed without the deferral declares for itself.
    let plain = declaring(&runtime, call("taint", 1), "toolu-2", as_spoken())
        .await
        .expect("the spawn is judged");
    assert!(matches!(plain, ToolCallDecision::Deny { .. }));
    assert_eq!(
        declarations(&runtime),
        2,
        "each class of proposal holds its own declaration"
    );
    assert_eq!(forks(&runtime), 0);
}

#[tokio::test]
async fn a_call_id_decided_without_the_deferral_is_not_answered_for_a_proposal_that_carries_it() {
    let Deployed { runtime, .. } = deployed(false);
    binding(declaring(&runtime, call("fetch", 1), "toolu-1", as_spoken()).await);
    assert!(matches!(
        deferring(&runtime, call("fetch", 1), "toolu-1").await,
        Err(EventError::CallIdReused)
    ));
}

#[tokio::test]
async fn a_deployment_that_does_not_control_context_releases_a_deferring_spawn_unmarked() {
    let Deployed { runtime, .. } =
        deployed_serving(&policy(false).replace("context_control = true", "context_control = false"));
    assert!(matches!(
        deferring(&runtime, call("fetch", 1), "toolu-1").await,
        Ok(ToolCallDecision::Allow { spawn: None, .. })
    ));
    assert_eq!(forks(&runtime), 0);
    assert_eq!(declarations(&runtime), 0);
}

/// A child opened under a deferred return.
async fn deferred_child(runtime: &Runtime) -> Session {
    let fork = binding(deferring(runtime, call("fetch", 1), "toolu-1").await);
    session(runtime)
        .on_child_start(TrajectoryId("cc:root:child".to_string()), SpawnRef::Binding(fork))
        .expect("the fork binds and the child opens")
}

/// Who accepts a narrowing: the agent, executing the offer its block shows, or the runtime at
/// the block, where a floor declared on the child's return holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Accepted {
    ByAgent,
    AtBlock,
}

/// Run `taint` in `child`, its narrowing accepted as `accepted` says it is.
async fn tainted(runtime: &Runtime, child: &Session, accepted: Accepted) {
    let taint = call("taint", 1);
    let released = match (
        accepted,
        child
            .on_tool_call_identified(taint.clone(), Some("toolu-c1".to_string()), None, None)
            .await
            .expect("the child's call is judged"),
    ) {
        (Accepted::AtBlock, ToolCallDecision::Allow { .. }) => "toolu-c1",
        (Accepted::ByAgent, ToolCallDecision::Deny { offers, .. }) => {
            let log = runtime.inner.log(&root()).expect("the log reads");
            let narrowing =
                crate::engine::resolve_rendered(&log, &OfferId(offers[0].id.clone())).expect("the offer resolves");
            assert!(matches!(
                child.on_remedy(narrowing, RemedyArguments::default(), None, None).await,
                Ok(RemedyDecision::Authorized { .. })
            ));
            assert!(matches!(
                child
                    .on_tool_call_identified(taint.clone(), Some("toolu-c2".to_string()), None, None)
                    .await,
                Ok(ToolCallDecision::Allow { .. })
            ));
            "toolu-c2"
        }
        (accepted, decision) => panic!("the narrowing is accepted {accepted:?}, got {decision:?}"),
    };
    child
        .on_tool_result_identified(
            taint,
            Some(released.to_string()),
            ToolOutcome::Success {
                body: OutcomeBody::Available("tainted".to_string()),
            },
        )
        .await
        .expect("the result is admitted");
}

fn deferred_returns(runtime: &Runtime) -> usize {
    facts(runtime, |fact| matches!(fact, Fact::ReturnDeferred { .. }))
}

fn crossings(runtime: &Runtime) -> usize {
    facts(runtime, |fact| matches!(fact, Fact::ChildReturn { .. }))
}

#[tokio::test]
async fn a_deferred_child_that_narrowed_is_answered_deferred_at_its_stop_and_nothing_crosses() {
    let Deployed { runtime, .. } = deployed(false);
    let child = deferred_child(&runtime).await;
    tainted(&runtime, &child, Accepted::ByAgent).await;
    assert!(matches!(
        child.on_child_end(Some("the answer".to_string())).await,
        Ok(ChildReturnDecision::Deferred)
    ));
    assert_eq!(deferred_returns(&runtime), 1);
    assert_eq!(crossings(&runtime), 0);
    assert!(
        matches!(
            child.on_child_end(Some("the answer".to_string())).await,
            Ok(ChildReturnDecision::Deferred)
        ),
        "a repeated stop is answered as the deferral that ended the errand"
    );
    assert!(
        matches!(
            child.on_child_return("the answer".to_string()).await,
            Ok(ChildReturnDecision::Deferred)
        ),
        "and so is a return made without ending"
    );
    assert!(matches!(
        child.on_child_end(None).await,
        Ok(ChildReturnDecision::NoValue)
    ));
    assert_eq!(deferred_returns(&runtime), 1);
    assert_eq!(crossings(&runtime), 0);
}

/// A child whose parent attested its return.
async fn attested_child(runtime: &Runtime) -> Session {
    let declared = session(runtime)
        .on_spawn_declaring(
            call("fetch", 1),
            Some("toolu-1".to_string()),
            SpawnNaming::Unnamed,
            None,
            DeclaredReturn::Arguments(attested()),
        )
        .await;
    let (child, _) = session(runtime)
        .start_child(
            TrajectoryId("cc:root:child".to_string()),
            SpawnRef::Binding(binding(declared)),
        )
        .expect("the attested child opens");
    child
}

/// Only a raw floor is accepted at the block: under an attested return, a narrowing at any
/// label reaches the agent with its acceptance, whether or not the attestation could still
/// derive the return from it.
#[tokio::test]
async fn an_attested_childs_narrowing_reaches_the_agent_at_any_label() {
    let Deployed { runtime, .. } = deployed_serving(&format!(
        "[policy]\nversion = 2\ntrust_chain = [\"untrusted\", \"suspicious\", \"trusted\"]\n{}\n\
         [[policy.tool]]\nname = \"poison\"\nparameters = {{ type = \"object\", properties = {{ a = {{ type = \"integer\" }} }} }}\n\
         delta = {{ trust = \"untrusted\" }}\n{ATTEST}{DEPLOYMENT}",
        TOOLS.trim_start_matches("\n[policy]\nversion = 2\n")
    ));
    let child = attested_child(&runtime).await;
    for (read, call_id) in [("taint", "toolu-c1"), ("poison", "toolu-c2")] {
        let decided = child
            .on_tool_call_identified(call(read, 1), Some(call_id.to_string()), None, None)
            .await
            .expect("the child's call is judged");
        let ToolCallDecision::Deny { offers, outcomes, .. } = &decided else {
            panic!("{read}: the narrowing reaches the agent, got {decided:?}");
        };
        assert_eq!(offers.len(), 1, "{read}: the acceptance stays the agent's: {offers:?}");
        assert_eq!(outcomes.deciding(), appa_runtime_api::Outcome::Consent, "{read}");
    }
}

/// A return route the registry no longer resolves is still a named route, never a raw floor:
/// the narrowing reaches the agent.
#[tokio::test]
async fn a_narrowing_under_an_attestation_gone_from_the_registry_reaches_the_agent() {
    let deployed = deployed(true);
    let child = attested_child(&deployed.runtime).await;
    deployed
        .runtime
        .reload(deployed.config(&policy(false)))
        .expect("the runtime reloads");
    let decided = child
        .on_tool_call_identified(call("taint", 1), Some("toolu-c1".to_string()), None, None)
        .await
        .expect("the child's call is judged");
    assert!(
        matches!(decided, ToolCallDecision::Deny { .. }),
        "the narrowing reaches the agent, got {decided:?}"
    );
}

#[tokio::test]
async fn a_deferred_child_that_narrowed_nothing_returns_at_its_stop() {
    let Deployed { runtime, .. } = deployed(false);
    let child = deferred_child(&runtime).await;
    assert!(matches!(
        child.on_child_end(Some("done".to_string())).await,
        Ok(ChildReturnDecision::Returned { value }) if value == "done"
    ));
    assert_eq!(deferred_returns(&runtime), 0);
    assert_eq!(crossings(&runtime), 1);
}

/// A deferred return declares no floor: a grandchild opened under one stands under the floor
/// its own parent was declared, which that floor was set for, so under `RulingsOnly` a
/// narrowing within it still reaches the grandchild's agent. Its parent, under that declared
/// floor, has the same narrowing accepted at the block.
#[tokio::test]
async fn only_a_floor_declared_for_the_child_accepts_its_narrowing_at_the_block() {
    let Deployed { runtime, .. } = deployed(false);
    let suspicious = RemedyArguments {
        label: Some(LabelSpelling {
            trust: Some("suspicious".to_string()),
            audience: None,
        }),
        ..RemedyArguments::default()
    };
    let declared = session(&runtime)
        .on_spawn_declaring(
            call("fetch", 1),
            Some("toolu-1".to_string()),
            SpawnNaming::Unnamed,
            None,
            DeclaredReturn::Arguments(suspicious),
        )
        .await;
    let child = session(&runtime)
        .on_child_start(
            TrajectoryId("cc:root:child".to_string()),
            SpawnRef::Binding(binding(declared)),
        )
        .expect("the declared child opens");
    let deferring = child
        .on_spawn_declaring(
            call("fetch", 2),
            Some("toolu-2".to_string()),
            SpawnNaming::Unnamed,
            None,
            DeclaredReturn::Deferred,
        )
        .await;
    let grandchild = child
        .on_child_start(
            TrajectoryId("cc:root:child:grandchild".to_string()),
            SpawnRef::Binding(binding(deferring)),
        )
        .expect("the deferred grandchild opens");

    let blocked = grandchild
        .on_tool_call_identified(call("taint", 1), Some("toolu-g1".to_string()), None, None)
        .await
        .expect("the grandchild's call is judged");
    let ToolCallDecision::Deny { offers, outcomes, .. } = &blocked else {
        panic!("the narrowing reaches the grandchild's agent: {blocked:?}");
    };
    assert_eq!(offers.len(), 1, "{offers:?}");
    assert_eq!(outcomes.deciding(), appa_runtime_api::Outcome::Consent);

    assert!(matches!(
        child
            .on_tool_call_identified(call("taint", 1), Some("toolu-c1".to_string()), None, None)
            .await,
        Ok(ToolCallDecision::Allow { spawn: None, .. })
    ));
}

fn parent() -> Actor {
    Actor {
        root: root(),
        child: None,
    }
}

/// A child that narrowed and stopped under a deferred return, and what its parent is told.
async fn deferred_answer(runtime: &Runtime) -> (Session, crate::api::DeferredReturnNotice) {
    let child = deferred_child(runtime).await;
    tainted(runtime, &child, Accepted::ByAgent).await;
    assert!(matches!(
        child.on_child_end(Some("the answer".to_string())).await,
        Ok(ChildReturnDecision::Deferred)
    ));
    let notice = runtime
        .deferred_return(&parent(), "toolu-1", &EmbeddedPresentationOptions::default())
        .expect("the family reads")
        .expect("the spawn's return was deferred");
    (child, notice)
}

async fn settling(runtime: &Runtime, actor: &Actor, reference: &crate::api::ReturnReference) -> RemedyOutcome {
    let args =
        serde_json::from_value(serde_json::json!({ "offer_id": reference.as_str() })).expect("the arguments parse");
    runtime.execute_embedded_remedy(actor, args).await
}

#[tokio::test]
async fn accepting_a_deferred_return_crosses_it_once_as_the_control_calls_result() {
    let Deployed { runtime, .. } = deployed(false);
    let (_, notice) = deferred_answer(&runtime).await;
    assert!(runtime.owns_return(&parent(), &notice.accept));

    let accepted = settling(&runtime, &parent(), &notice.accept).await;
    assert_eq!(
        accepted,
        RemedyOutcome::Returned {
            value: "the answer".to_string()
        }
    );
    assert_eq!(crossings(&runtime), 1);

    // A settled return answers its recorded outcome, whichever decision the repeat names.
    assert_eq!(settling(&runtime, &parent(), &notice.accept).await, accepted);
    assert_eq!(settling(&runtime, &parent(), &notice.discard).await, accepted);
    assert_eq!(crossings(&runtime), 1);
    assert_eq!(
        runtime
            .deferred_return(&parent(), "toolu-1", &EmbeddedPresentationOptions::default())
            .expect("the family reads"),
        Some(notice),
        "the notice reads the same after the decision"
    );
}

#[tokio::test]
async fn discarding_a_deferred_return_crosses_nothing_and_cannot_be_undone() {
    let Deployed { runtime, .. } = deployed(false);
    let (_, notice) = deferred_answer(&runtime).await;

    let discarded = settling(&runtime, &parent(), &notice.discard).await;
    assert!(matches!(discarded, RemedyOutcome::Returned { .. }), "{discarded:?}");
    assert_eq!(facts(&runtime, |fact| matches!(fact, Fact::ReturnDiscarded { .. })), 1);
    assert_eq!(settling(&runtime, &parent(), &notice.accept).await, discarded);
    assert_eq!(crossings(&runtime), 0);
}

#[tokio::test]
async fn a_return_reference_settles_nothing_for_a_trajectory_that_does_not_own_the_return() {
    let Deployed { runtime, .. } = deployed(false);
    let (child, notice) = deferred_answer(&runtime).await;
    let stranger = Actor {
        root: root(),
        child: Some(child.trajectory.clone()),
    };
    let unknown = RemedyOutcome::Refused {
        reason: crate::api::RemedyRefusal::UnknownOffer,
    };
    assert!(!runtime.owns_return(&stranger, &notice.accept));
    let refused = settling(&runtime, &stranger, &notice.accept).await;
    assert!(matches!(refused, RemedyOutcome::Refused { .. }), "{refused:?}");

    let unminted = crate::api::ReturnReference::parse("ret-0123456789abcdef").expect("the spelling is a reference");
    assert!(!runtime.owns_return(&parent(), &unminted));
    assert_eq!(settling(&runtime, &parent(), &unminted).await, unknown);
    assert_eq!(crossings(&runtime), 0);
    assert_eq!(deferred_returns(&runtime), 1);
}

#[tokio::test]
async fn a_spawn_whose_return_crossed_at_the_stop_has_no_deferral_notice() {
    let Deployed { runtime, .. } = deployed(false);
    let child = deferred_child(&runtime).await;
    assert!(matches!(
        child.on_child_end(Some("done".to_string())).await,
        Ok(ChildReturnDecision::Returned { .. })
    ));
    assert_eq!(
        runtime
            .deferred_return(&parent(), "toolu-1", &EmbeddedPresentationOptions::default())
            .expect("the family reads"),
        None
    );
    assert!(runtime.defers_return(&parent(), "toolu-1").expect("the family reads"));
    assert!(
        !runtime
            .defers_return(&parent(), "toolu-unknown")
            .expect("the family reads")
    );
}

fn admitted(runtime: &Runtime) -> usize {
    facts(runtime, |fact| matches!(fact, Fact::ValueAdmitted { .. }))
}

fn spoken(body: &str) -> ToolOutcome {
    ToolOutcome::Success {
        body: OutcomeBody::Available(body.to_string()),
    }
}

#[tokio::test]
async fn a_deferred_spawns_result_carries_the_notice_and_admits_nothing_the_host_reports() {
    let Deployed { runtime, .. } = deployed(false);
    let (child, notice) = deferred_answer(&runtime).await;
    let before = admitted(&runtime);
    let decided = session(&runtime)
        .on_spawn_result_identified(
            call("fetch", 1),
            Some("toolu-1".to_string()),
            spoken("the answer"),
            Some(child.trajectory.clone()),
            Some("the answer".to_string()),
        )
        .await
        .expect("the spawn's result is decided");
    assert_eq!(
        decided,
        SpawnResultDecision::Outcome(ToolResultDecision::Replace {
            placeholder: notice.feedback.clone(),
            presentation: None,
        })
    );
    assert_eq!(admitted(&runtime), before);
    assert_eq!(crossings(&runtime), 0);
    assert_eq!(
        settling(&runtime, &parent(), &notice.accept).await,
        RemedyOutcome::Returned {
            value: "the answer".to_string()
        },
        "the closed dispatch leaves the decision open"
    );
}

#[tokio::test]
async fn a_deferred_spawns_result_reported_as_an_ordinary_result_is_withheld() {
    let Deployed { runtime, .. } = deployed(false);
    let (_, notice) = deferred_answer(&runtime).await;
    let before = admitted(&runtime);
    let decided = session(&runtime)
        .on_tool_result_identified(call("fetch", 1), Some("toolu-1".to_string()), spoken("the answer"))
        .await
        .expect("the result is decided");
    assert_eq!(
        decided,
        ToolResultDecision::Replace {
            placeholder: notice.feedback,
            presentation: None,
        }
    );
    assert_eq!(admitted(&runtime), before);
}

#[tokio::test]
async fn a_deferred_spawns_result_before_its_childs_stop_is_withheld() {
    let Deployed { runtime, .. } = deployed(false);
    let _child = deferred_child(&runtime).await;
    let decided = session(&runtime)
        .on_tool_result_identified(call("fetch", 1), Some("toolu-1".to_string()), spoken("early words"))
        .await
        .expect("the result is decided");
    assert!(matches!(decided, ToolResultDecision::Replace { .. }), "{decided:?}");
    assert_eq!(admitted(&runtime), 0);
}

#[tokio::test]
async fn a_deferred_spawns_result_reported_after_its_acceptance_still_carries_the_notice() {
    let Deployed { runtime, .. } = deployed(false);
    let (child, notice) = deferred_answer(&runtime).await;
    settling(&runtime, &parent(), &notice.accept).await;
    let before = admitted(&runtime);
    let decided = session(&runtime)
        .on_spawn_result_identified(
            call("fetch", 1),
            Some("toolu-1".to_string()),
            spoken("the answer"),
            Some(child.trajectory.clone()),
            Some("the answer".to_string()),
        )
        .await
        .expect("the spawn's result is decided");
    assert_eq!(
        decided,
        SpawnResultDecision::Outcome(ToolResultDecision::Replace {
            placeholder: notice.feedback,
            presentation: None,
        })
    );
    assert_eq!(admitted(&runtime), before);
}

#[tokio::test]
async fn a_deferred_spawns_reported_failure_closes_its_dispatch_as_failed() {
    let Deployed { runtime, .. } = deployed(false);
    let (child, notice) = deferred_answer(&runtime).await;
    let before = admitted(&runtime);
    let failed = || ToolOutcome::Failure {
        message: "boom".to_string(),
    };
    let decided = session(&runtime)
        .on_spawn_result_identified(
            call("fetch", 1),
            Some("toolu-1".to_string()),
            failed(),
            Some(child.trajectory.clone()),
            Some("the answer".to_string()),
        )
        .await
        .expect("the spawn's result is decided");
    assert_eq!(
        decided,
        SpawnResultDecision::Outcome(ToolResultDecision::Replace {
            placeholder: notice.feedback,
            presentation: None,
        })
    );
    assert_eq!(
        facts(&runtime, |fact| matches!(
            fact,
            Fact::DispatchClosed {
                outcome: appa_engine::fact::CloseOutcome::Failure
                    | appa_engine::fact::CloseOutcome::FailureWithBody { .. },
                ..
            }
        )),
        1
    );
    session(&runtime)
        .on_tool_result_identified(call("fetch", 1), Some("toolu-1".to_string()), failed())
        .await
        .expect("the same failure reported again does not contradict the close");
    assert_eq!(admitted(&runtime), before);
}

mod named;

#[tokio::test]
async fn a_fan_out_spawn_with_deferred_return_crosses_clean_children_and_freezes_narrowing_ones() {
    let Deployed { runtime, .. } = deployed(false);
    let prompt = PromptKey("wf-prompt-1".to_string());
    let released = session(&runtime)
        .on_spawn_declaring_as(
            call("fetch", 1),
            Some("wf-1".to_string()),
            SpawnKind::FanOut,
            Some(prompt.clone()),
            DeclaredReturn::Deferred,
        )
        .await;
    assert!(
        matches!(released, Ok(ToolCallDecision::Allow { .. })),
        "fan-out spawn with deferred return releases: {released:?}"
    );
    assert_eq!(fork_returns(&runtime), vec![ReturnPolicy::Deferred]);
    assert!(runtime.defers_return(&parent(), "wf-1").expect("defers_return reads"));
    assert!(
        !runtime
            .takes_no_return(&parent(), "wf-1")
            .expect("takes_no_return reads")
    );
    assert_eq!(
        runtime
            .open_fan_out_call_id(&parent(), &prompt)
            .expect("open fan-out call reads"),
        Some("wf-1".to_string())
    );

    let clean_child = session(&runtime)
        .on_child_start(
            TrajectoryId("cc:root:wf-clean".to_string()),
            SpawnRef::FanOut(prompt.clone()),
        )
        .expect("clean fan-out child opens");
    let first_narrowing = session(&runtime)
        .on_child_start(
            TrajectoryId("cc:root:wf-narrow-1".to_string()),
            SpawnRef::FanOut(prompt.clone()),
        )
        .expect("first narrowing fan-out child opens");
    let second_narrowing = session(&runtime)
        .on_child_start(
            TrajectoryId("cc:root:wf-narrow-2".to_string()),
            SpawnRef::FanOut(prompt.clone()),
        )
        .expect("second narrowing fan-out child opens");

    assert_eq!(
        clean_child
            .on_child_end(Some("clean output".to_string()))
            .await
            .expect("clean fan-out child finishes"),
        ChildReturnDecision::Returned {
            value: "clean output".to_string(),
        }
    );
    assert_eq!(crossings(&runtime), 1);

    tainted(&runtime, &first_narrowing, Accepted::ByAgent).await;
    assert_eq!(
        first_narrowing
            .on_child_end(Some("first tainted output".to_string()))
            .await
            .expect("first narrowing fan-out child finishes"),
        ChildReturnDecision::Deferred
    );
    tainted(&runtime, &second_narrowing, Accepted::ByAgent).await;
    assert_eq!(
        second_narrowing
            .on_child_end(Some("second tainted output".to_string()))
            .await
            .expect("second narrowing fan-out child finishes"),
        ChildReturnDecision::Deferred
    );

    let owned = runtime
        .deferred_returns(&parent(), &EmbeddedPresentationOptions::default())
        .expect("parent deferred returns read");
    assert_eq!(owned.len(), 2);
    assert_eq!(owned[0].call_id.as_deref(), Some("wf-1"));
    assert_eq!(owned[0].child.0, "cc:root:wf-narrow-1");
    assert_eq!(owned[1].call_id.as_deref(), Some("wf-1"));
    assert_eq!(owned[1].child.0, "cc:root:wf-narrow-2");
    assert_ne!(owned[0].accept, owned[1].accept);
    assert_ne!(owned[0].discard, owned[1].discard);

    let by_call = runtime.deferred_return(&parent(), "wf-1", &EmbeddedPresentationOptions::default());
    assert!(
        matches!(
            by_call,
            Err(crate::api::EmbeddedPeerError::Refused(ref message))
                if message.contains("Runtime::deferred_returns")
        ),
        "single-spawn deferred_return refuses a fan-out call_id: {by_call:?}"
    );

    let launch_receipt = session(&runtime)
        .on_tool_result_identified(call("fetch", 1), Some("wf-1".to_string()), spoken("launched"))
        .await
        .expect("fan-out launch receipt reports cleanly");
    assert_eq!(launch_receipt, ToolResultDecision::Keep);

    let discarded = settling(&runtime, &parent(), &owned[0].discard).await;
    assert!(
        matches!(discarded, RemedyOutcome::Returned { ref value } if !value.contains("first tainted output")),
        "discarding the first fan-out child's return leaves its value out: {discarded:?}"
    );
    assert_eq!(crossings(&runtime), 1, "only the clean child has crossed");

    let accepted = settling(&runtime, &parent(), &owned[1].accept).await;
    assert!(
        matches!(accepted, RemedyOutcome::Returned { ref value } if value == "second tainted output"),
        "accepting the second fan-out child's deferred return delivers its value: {accepted:?}"
    );
    assert_eq!(crossings(&runtime), 2);

    runtime
        .settle_call(&parent(), "wf-1".to_string())
        .expect("fan-out call settles cleanly");
    assert_eq!(
        runtime
            .open_fan_out_call_id(&parent(), &prompt)
            .expect("open fan-out call reads after settlement"),
        None
    );
}

#[tokio::test]
async fn clearing_ahead_lets_the_next_spawn_defer_and_void_spawns_report_takes_no_return() {
    let Deployed { runtime, .. } = deployed(false);
    let ahead = runtime
        .declare_return_ahead(&parent(), as_spoken(), RemedyAttempt("r-ahead".to_string()))
        .await;
    assert!(matches!(ahead, RemedyOutcome::Returned { .. }), "{ahead:?}");

    runtime.clear_return_ahead(&parent()).expect("ahead declaration clears");

    let deferred_release = session(&runtime)
        .on_spawn_declaring(
            call("fetch", 1),
            Some("toolu-deferred".to_string()),
            SpawnNaming::Named,
            None,
            DeclaredReturn::Deferred,
        )
        .await;
    assert!(matches!(deferred_release, Ok(ToolCallDecision::Allow { .. })));
    assert!(
        runtime
            .defers_return(&parent(), "toolu-deferred")
            .expect("defers_return reads")
    );
    assert!(
        !runtime
            .takes_no_return(&parent(), "toolu-deferred")
            .expect("takes_no_return reads")
    );

    let void_release = session(&runtime)
        .on_spawn_declaring(
            call("fetch", 2),
            Some("toolu-void".to_string()),
            SpawnNaming::Named,
            None,
            DeclaredReturn::Arguments(RemedyArguments {
                label: None,
                return_schema: None,
                no_return: true,
            }),
        )
        .await;
    assert!(matches!(void_release, Ok(ToolCallDecision::Allow { .. })));
    assert!(
        runtime
            .takes_no_return(&parent(), "toolu-void")
            .expect("takes_no_return reads")
    );
}

#[tokio::test]
async fn fan_out_declarations_bind_to_their_call_id_and_refused_launches_leave_no_approval() {
    let Deployed { runtime, .. } = deployed(false);
    let prompt_p = PromptKey("wf-prompt-p".to_string());
    let prompt_q = PromptKey("wf-prompt-q".to_string());
    let suspicious_floor = RemedyArguments {
        label: Some(LabelSpelling {
            trust: Some("suspicious".to_string()),
            audience: None,
        }),
        ..as_spoken()
    };

    // 1. Keep workflow A open under prompt_p with call("fetch", 1), then propose workflow B under
    // prompt_p with the exact same bytes call("fetch", 1), a different call_id, and a suspicious
    // floor. B fails with FanOutOutstanding before recording any block or declaration approval.
    // After A settles, workflow C with the same bytes call("fetch", 1) under prompt_q and
    // declares.label = {} releases under its own trusted floor, never B's suspicious floor.
    let wf_a = session(&runtime)
        .on_spawn_declaring_as(
            call("fetch", 1),
            Some("wf-a".to_string()),
            SpawnKind::FanOut,
            Some(prompt_p.clone()),
            DeclaredReturn::Arguments(as_spoken()),
        )
        .await;
    assert!(matches!(wf_a, Ok(ToolCallDecision::Allow { .. })));
    let facts_before = runtime.inner.log(&root()).expect("log reads").facts().len();
    let approvals_before = approvals(&runtime);

    let wf_b = session(&runtime)
        .on_spawn_declaring_as(
            call("fetch", 1),
            Some("wf-b".to_string()),
            SpawnKind::FanOut,
            Some(prompt_p.clone()),
            DeclaredReturn::Arguments(suspicious_floor.clone()),
        )
        .await;
    assert!(
        matches!(wf_b, Err(EventError::FanOutOutstanding)),
        "concurrent fan-out under the same prompt is refused: {wf_b:?}"
    );
    assert_eq!(
        approvals(&runtime),
        approvals_before,
        "refused fan-out launch leaves no declaration approval behind"
    );
    assert_eq!(
        runtime.inner.log(&root()).expect("log reads").facts().len(),
        facts_before,
        "refused fan-out launch appends no facts to the log"
    );

    runtime
        .settle_call(&parent(), "wf-a".to_string())
        .expect("wf-a settles");

    let wf_c = session(&runtime)
        .on_spawn_declaring_as(
            call("fetch", 1),
            Some("wf-c".to_string()),
            SpawnKind::FanOut,
            Some(prompt_q.clone()),
            DeclaredReturn::Arguments(as_spoken()),
        )
        .await;
    assert!(matches!(wf_c, Ok(ToolCallDecision::Allow { .. })));
    let wf_c_child = session(&runtime)
        .on_child_start(
            TrajectoryId("cc:root:wf-c-child".to_string()),
            SpawnRef::FanOut(prompt_q.clone()),
        )
        .expect("wf-c child opens");
    let taint_attempt = wf_c_child
        .on_tool_call_identified(call("taint", 1), Some("c-taint".to_string()), None, None)
        .await
        .expect("taint judged under wf-c trusted floor");
    let ToolCallDecision::Deny { offers, .. } = taint_attempt else {
        panic!("taint should block first: {taint_attempt:?}");
    };
    assert!(
        offers.is_empty(),
        "wf-c kept its own trusted floor rather than wf-b's suspicious floor: {offers:?}"
    );

    // 2. Interleave two same-byte fan-out proposals with distinct call IDs and distinct return
    // floors before either releases; releasing in reverse order honors each call's own floor.
    let prompt_x = PromptKey("wf-prompt-x".to_string());
    let prompt_y = PromptKey("wf-prompt-y".to_string());
    let blocked_x = session(&runtime)
        .on_tool_call_identified(
            call("fetch", 42),
            Some("wf-x".to_string()),
            Some(SpawnKind::FanOut),
            Some(prompt_x.clone()),
        )
        .await
        .expect("wf-x block");
    let blocked_y = session(&runtime)
        .on_tool_call_identified(
            call("fetch", 42),
            Some("wf-y".to_string()),
            Some(SpawnKind::FanOut),
            Some(prompt_y.clone()),
        )
        .await
        .expect("wf-y block");
    let ToolCallDecision::Deny { offers: offers_x, .. } = &blocked_x else {
        panic!("expected wf-x block: {blocked_x:?}");
    };
    let ToolCallDecision::Deny { offers: offers_y, .. } = &blocked_y else {
        panic!("expected wf-y block: {blocked_y:?}");
    };
    let offer_x = match session(&runtime).with_view(|ctx| Ok(ctx.fitting_offer(offers_x, &suspicious_floor))) {
        Ok(Fit::Live(offer)) => offer,
        other => panic!("expected live offer for wf-x: {other:?}"),
    };
    let offer_y = match session(&runtime).with_view(|ctx| Ok(ctx.fitting_offer(offers_y, &as_spoken()))) {
        Ok(Fit::Live(offer)) => offer,
        other => panic!("expected live offer for wf-y: {other:?}"),
    };
    session(&runtime)
        .apply_declared_return(
            &offer_x,
            DeclaredReturn::Arguments(suspicious_floor),
            Applying {
                occurrence: Some(appa_engine::value::CallOccurrence::new("wf-x")),
                spawn: SpawnKind::FanOut,
                prompt: Some(prompt_x.clone()),
            },
        )
        .await
        .expect("wf-x declaration applies");
    session(&runtime)
        .apply_declared_return(
            &offer_y,
            DeclaredReturn::Arguments(as_spoken()),
            Applying {
                occurrence: Some(appa_engine::value::CallOccurrence::new("wf-y")),
                spawn: SpawnKind::FanOut,
                prompt: Some(prompt_y.clone()),
            },
        )
        .await
        .expect("wf-y declaration applies");

    let released_y = session(&runtime)
        .on_tool_call_identified(
            call("fetch", 42),
            Some("wf-y".to_string()),
            Some(SpawnKind::FanOut),
            Some(prompt_y.clone()),
        )
        .await;
    assert!(matches!(released_y, Ok(ToolCallDecision::Allow { .. })));
    let released_x = session(&runtime)
        .on_tool_call_identified(
            call("fetch", 42),
            Some("wf-x".to_string()),
            Some(SpawnKind::FanOut),
            Some(prompt_x.clone()),
        )
        .await;
    assert!(matches!(released_x, Ok(ToolCallDecision::Allow { .. })));

    let child_y = session(&runtime)
        .on_child_start(
            TrajectoryId("cc:root:wf-y-child".to_string()),
            SpawnRef::FanOut(prompt_y),
        )
        .expect("wf-y child opens");
    let ToolCallDecision::Deny { offers: y_offers, .. } = child_y
        .on_tool_call_identified(call("taint", 1), Some("y-taint".to_string()), None, None)
        .await
        .expect("wf-y taint judged")
    else {
        panic!("wf-y taint should deny");
    };
    assert!(y_offers.is_empty(), "wf-y kept its trusted floor");

    // 3. Exercise the pre-ExecuteOffer race gate directly: wf-race-2 obtains a live block under
    // prompt_r before wf-race-1 opens prompt_r, and applying wf-race-2's declaration once
    // prompt_r is open fails with FanOutOutstanding without committing CallApproved.
    let prompt_r = PromptKey("wf-prompt-r".to_string());
    let suspicious_race = RemedyArguments {
        label: Some(LabelSpelling {
            trust: Some("suspicious".to_string()),
            audience: None,
        }),
        ..as_spoken()
    };
    let blocked_race = session(&runtime)
        .on_tool_call_identified(
            call("fetch", 88),
            Some("wf-race-2".to_string()),
            Some(SpawnKind::FanOut),
            Some(prompt_r.clone()),
        )
        .await
        .expect("wf-race-2 block");
    let ToolCallDecision::Deny {
        offers: race_offers, ..
    } = &blocked_race
    else {
        panic!("expected wf-race-2 block: {blocked_race:?}");
    };
    let race_offer = match session(&runtime).with_view(|ctx| Ok(ctx.fitting_offer(race_offers, &suspicious_race))) {
        Ok(Fit::Live(offer)) => offer,
        other => panic!("expected live race offer: {other:?}"),
    };
    let wf_race_1 = session(&runtime)
        .on_spawn_declaring_as(
            call("fetch", 88),
            Some("wf-race-1".to_string()),
            SpawnKind::FanOut,
            Some(prompt_r.clone()),
            DeclaredReturn::Arguments(as_spoken()),
        )
        .await;
    assert!(matches!(wf_race_1, Ok(ToolCallDecision::Allow { .. })));
    let approvals_after_race_1 = approvals(&runtime);
    let raced_apply = session(&runtime)
        .apply_declared_return(
            &race_offer,
            DeclaredReturn::Arguments(suspicious_race.clone()),
            Applying {
                occurrence: Some(appa_engine::value::CallOccurrence::new("wf-race-2")),
                spawn: SpawnKind::FanOut,
                prompt: Some(prompt_r.clone()),
            },
        )
        .await;
    assert!(
        matches!(raced_apply, Err(EventError::FanOutOutstanding)),
        "pre-ExecuteOffer gate refuses FanOutOutstanding: {raced_apply:?}"
    );
    assert_eq!(
        approvals(&runtime),
        approvals_after_race_1,
        "pre-ExecuteOffer refusal appends no CallApproved"
    );

    // 4. Exercise concurrent automatic on_spawn_declaring_as calls with identical bytes and
    // distinct call IDs / prompts / return floors while root is still trusted.
    let prompt_m = PromptKey("wf-prompt-m".to_string());
    let prompt_n = PromptKey("wf-prompt-n".to_string());
    let session_m = session(&runtime);
    let session_n = session(&runtime);
    let (auto_suspicious, auto_trusted) = tokio::join!(
        session_m.on_spawn_declaring_as(
            call("fetch", 77),
            Some("wf-auto-m".to_string()),
            SpawnKind::FanOut,
            Some(prompt_m.clone()),
            DeclaredReturn::Arguments(suspicious_race),
        ),
        session_n.on_spawn_declaring_as(
            call("fetch", 77),
            Some("wf-auto-n".to_string()),
            SpawnKind::FanOut,
            Some(prompt_n.clone()),
            DeclaredReturn::Arguments(as_spoken()),
        ),
    );
    assert!(matches!(auto_suspicious, Ok(ToolCallDecision::Allow { .. })));
    assert!(matches!(auto_trusted, Ok(ToolCallDecision::Allow { .. })));
    let child_n = session(&runtime)
        .on_child_start(
            TrajectoryId("cc:root:wf-auto-n-child".to_string()),
            SpawnRef::FanOut(prompt_n),
        )
        .expect("wf-auto-n child opens");
    let ToolCallDecision::Deny { offers: n_offers, .. } = child_n
        .on_tool_call_identified(call("taint", 1), Some("n-taint".to_string()), None, None)
        .await
        .expect("wf-auto-n taint judged")
    else {
        panic!("wf-auto-n taint should deny");
    };
    assert!(n_offers.is_empty(), "wf-auto-n kept its trusted floor");

    // Finally, verify wf-x's child can taint and return suspicious output under wf-x's floor.
    let child_x = session(&runtime)
        .on_child_start(
            TrajectoryId("cc:root:wf-x-child".to_string()),
            SpawnRef::FanOut(prompt_x),
        )
        .expect("wf-x child opens");
    tainted(&runtime, &child_x, Accepted::AtBlock).await;
    assert_eq!(
        child_x
            .on_child_end(Some("suspicious result".to_string()))
            .await
            .expect("wf-x child returns under suspicious floor"),
        ChildReturnDecision::Returned {
            value: "suspicious result".to_string(),
        }
    );
}
