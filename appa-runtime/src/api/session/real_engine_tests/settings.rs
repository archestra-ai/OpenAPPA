use super::*;
use crate::api::AuditEvent;
use appa_runtime_api::{
    AutoApply, HookDecision, HookEvent, Initiator, LineVariant, Outcome, RefusalClass, SessionSettings, StartKind,
};

fn variant(name: &str) -> LineVariant {
    LineVariant::parse(name).expect("a token")
}

/// What an observing host pins: narrowing accepted at the block, under its `observe` line.
fn observe() -> SessionSettings {
    SessionSettings {
        auto_apply: AutoApply::RulingsAndAccept,
        line_variant: Some(variant("observe")),
    }
}

/// What a launched start pins: it names no line variant.
fn accepting() -> SessionSettings {
    SessionSettings {
        auto_apply: AutoApply::RulingsAndAccept,
        line_variant: None,
    }
}

fn enforce() -> SessionSettings {
    SessionSettings {
        auto_apply: AutoApply::RulingsOnly,
        line_variant: Some(variant("enforce")),
    }
}

async fn start(runtime: &Runtime, root: &TrajectoryId, settings: SessionSettings) -> HookDecision {
    crate::hooks::handle(
        runtime,
        HookEvent::SessionStart {
            root: root.clone(),
            principal: None,
            address: None,
            title: None,
            launch: None,
            start: None,
            settings,
        },
    )
    .await
}

fn settings_of(runtime: &Runtime, root: &TrajectoryId) -> SessionSettings {
    runtime.try_status(root).expect("the root answers its status").settings
}

/// Who took each acceptance the family's audit shows on `trajectory`.
fn acceptances(runtime: &Runtime, trajectory: &str) -> Vec<Option<Initiator>> {
    runtime
        .audit(&root())
        .expect("the root answers its audit")
        .into_iter()
        .filter(|entry| entry.trajectory == trajectory)
        .filter_map(|entry| match entry.event {
            AuditEvent::Narrowed { initiator, .. } => Some(initiator),
            _ => None,
        })
        .collect()
}

/// Whether any execution of an offer was claimed: the record an agent's own execution of a
/// plan leaves, and one the runtime's application at the block does not.
fn claimed(session: &Session) -> bool {
    session
        .inner
        .log(&session.root)
        .expect("the log reads")
        .host_records()
        .iter()
        .any(|record| matches!(record.observation, appa_eventlog::HostObservation::Claimed { .. }))
}

async fn succeed(session: &Session, call: ProposedCall) {
    session
        .on_tool_result(
            call,
            ToolOutcome::Success {
                body: OutcomeBody::Available("data".to_string()),
            },
        )
        .await
        .expect("the result is admitted");
}

/// Under `RulingsAndAccept` a block whose plan only accepts the narrowing is accepted at the
/// block: the call proceeds, and the acceptance is on the record as the agent's is, with no
/// claim on the offer beside it. Under `RulingsOnly` the same block reaches the agent with its
/// offer, and the agent's execution of it leaves that claim.
#[tokio::test]
async fn a_narrowing_is_accepted_at_the_block_only_under_rulings_and_accept() {
    for (settings, accepted) in [
        (observe(), true),
        (SessionSettings::default(), false),
        (enforce(), false),
    ] {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime = Runtime::open(config_with(FETCH_AND_SEND, None), dir.path().join("appa.db"), None)
            .expect("the deployment opens");
        let session = runtime
            .create_pinned_session(root(), None, settings.clone())
            .expect("a fresh id opens");
        let decision = session
            .on_tool_call(taint(serde_json::json!({"a": 1})), false)
            .await
            .expect("the call is judged");
        match accepted {
            true => {
                assert!(
                    matches!(decision, ToolCallDecision::Allow { spawn: None, .. }),
                    "{decision:?}"
                );
                assert_eq!(acceptances(&runtime, "cc:root"), [Some(Initiator::AutoApply)]);
                assert!(!claimed(&session), "no agent claimed the execution");
                succeed(&session, taint(serde_json::json!({"a": 1}))).await;
                assert_eq!(runtime.status(&root()).expect("the root answers").trust, "suspicious");
            }
            false => {
                let ToolCallDecision::Deny { offers, outcomes, .. } = decision else {
                    panic!("{settings:?}: the narrowing reaches the agent, got {decision:?}");
                };
                assert_eq!(offers.len(), 1);
                assert_eq!(outcomes.deciding(), Outcome::Consent);
                assert_eq!(acceptances(&runtime, "cc:root"), []);
                // The agent's own execution of the same plan records the same acceptance, and
                // its claim on the offer beside it.
                let quoted = OfferId(offers[0].id.clone());
                assert!(matches!(
                    runtime.execute_remedy(&the_root(), quoted).await,
                    crate::api::RemedyOutcome::Authorized { .. }
                ));
                let released = session
                    .on_tool_call(taint(serde_json::json!({"a": 1})), false)
                    .await
                    .expect("the call is judged");
                assert!(
                    matches!(released, ToolCallDecision::Allow { spawn: None, .. }),
                    "{released:?}"
                );
                assert_eq!(acceptances(&runtime, "cc:root"), [Some(Initiator::Agent)]);
                assert!(claimed(&session));
            }
        }
    }
}

#[tokio::test]
async fn observing_a_batch_with_two_narrowings_releases_each_call_once() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(config_with(FETCH_AND_SEND, None), dir.path().join("appa.db"), None).unwrap();
    let session = runtime.create_pinned_session(root(), None, observe()).unwrap();
    let calls = [
        ("read".into(), fetch(serde_json::json!({}))),
        ("first".into(), taint(serde_json::json!({"a":1}))),
        ("second".into(), taint(serde_json::json!({"a":2}))),
    ];
    let decisions = session.on_tool_calls(&calls).await.unwrap();
    for decision in &decisions {
        assert!(matches!(decision, Ok(ToolCallDecision::Allow { .. })), "{decisions:?}");
    }
    assert_eq!(runtime.open_dispatches(&root(), &root()).len(), calls.len());
    let before = runtime.log_basis(&root());
    assert_eq!(
        session
            .on_tool_calls(&calls)
            .await
            .unwrap()
            .into_iter()
            .map(Result::unwrap)
            .collect::<Vec<_>>(),
        decisions.into_iter().map(Result::unwrap).collect::<Vec<_>>()
    );
    assert_eq!(runtime.log_basis(&root()), before);
}

/// A plan that accepts the narrowing beside a stock `approve` ruling is applied at the block
/// under `RulingsAndAccept`, and reaches the agent under `RulingsOnly`. A stock approve plan
/// alone is applied under either.
#[tokio::test]
async fn a_stock_approve_plan_is_applied_under_either_setting_and_beside_an_acceptance_only_under_rulings_and_accept() {
    for (settings, with_acceptance) in [(observe(), true), (SessionSettings::default(), false)] {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime =
            Runtime::open(config_from(STOCK_APPROVED), dir.path().join("appa.db"), None).expect("the deployment opens");
        let session = runtime
            .create_pinned_session(root(), None, settings.clone())
            .expect("a fresh id opens");
        let waived = session
            .on_tool_call(wire(500), false)
            .await
            .expect("the call is judged");
        assert!(
            matches!(waived, ToolCallDecision::Allow { .. }),
            "{settings:?}: {waived:?}"
        );
        succeed(&session, wire(500)).await;

        let narrowing = session
            .on_tool_call(bare("import"), false)
            .await
            .expect("the call is judged");
        match with_acceptance {
            true => assert!(matches!(narrowing, ToolCallDecision::Allow { .. }), "{narrowing:?}"),
            false => assert!(
                matches!(&narrowing, ToolCallDecision::Deny { offers, .. } if !offers.is_empty()),
                "{narrowing:?}"
            ),
        }
    }
}

/// One block `RulingsAndAccept` leaves to the agent: the calls that reach it, the outcome it
/// decides on, and the shape of the offers it makes.
struct Case {
    remedy: &'static str,
    config: Config,
    setup: Vec<ProposedCall>,
    call: ProposedCall,
    spawn: bool,
    deciding: Outcome,
    shape: fn(&[appa_runtime_api::OfferedRemedy]) -> bool,
}

/// Every remedy but a stock ruling and an acceptance stays the agent's under
/// `RulingsAndAccept`: a spawn's return declaration, an input sanitizer's substitution, a
/// ruling by an authority that is not stock `approve`, and a redispatch. Each block reaches the
/// agent as it does under `RulingsOnly`. The narrowing each setup meets on the way is accepted.
#[tokio::test]
async fn rulings_and_accept_leaves_every_other_remedy_to_the_agent() {
    let with_approver = format!(
        "{FETCH_AND_SEND}\n[[policy.authority]]\nname = \"approver\"\n[policy.authority.permits]\ntrust_below = \"trusted\"\n"
    );
    let read_hr = ProposedCall {
        tool: "read_hr".to_string(),
        arguments: raw(serde_json::json!({})),
        cwd: None,
    };
    let cases: [Case; 4] = [
        Case {
            remedy: "a declaration",
            config: config_with(FETCH_AND_SEND, None),
            setup: vec![],
            call: fetch(serde_json::json!({"a": 9})),
            spawn: true,
            deciding: Outcome::AgentChoice,
            shape: |offers| !offers.is_empty() && offers.iter().all(|offer| offer.returns.is_some()),
        },
        Case {
            remedy: "an input sanitizer",
            config: substituting_config(SUBSTITUTED_SEND, None),
            setup: vec![read_hr],
            call: send(RAW_BODY),
            spawn: false,
            deciding: Outcome::AgentChoice,
            shape: |offers| !offers.is_empty() && offers.iter().all(|offer| offer.input_sanitizer.is_some()),
        },
        Case {
            remedy: "an authority that is not stock approve",
            config: config_with(&with_approver, None),
            setup: vec![taint(serde_json::json!({"a": 1}))],
            call: trusted_send(),
            spawn: false,
            deciding: Outcome::WaivableGap,
            shape: |offers| offers.len() == 1,
        },
        Case {
            remedy: "a redispatch",
            config: config_with(HISTORY, None),
            setup: vec![],
            call: history_call("need"),
            spawn: false,
            deciding: Outcome::AgentChoice,
            shape: |offers| offers.is_empty(),
        },
    ];
    for Case {
        remedy,
        config,
        setup,
        call,
        spawn,
        deciding,
        shape,
    } in cases
    {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime = Runtime::open(config, dir.path().join("appa.db"), None).expect("the deployment opens");
        let session = runtime
            .create_pinned_session(root(), None, observe())
            .expect("a fresh id opens");
        for call in setup {
            let decision = session
                .on_tool_call(call.clone(), false)
                .await
                .expect("the call is judged");
            assert!(
                matches!(decision, ToolCallDecision::Allow { .. }),
                "{remedy}: the setup's narrowing is accepted, got {decision:?}"
            );
            succeed(&session, call).await;
        }
        let decision = session.on_tool_call(call, spawn).await.expect("the call is judged");
        let ToolCallDecision::Deny { offers, outcomes, .. } = &decision else {
            panic!("{remedy} reaches the agent, got {decision:?}");
        };
        assert_eq!(outcomes.deciding(), deciding, "{remedy}");
        assert!(shape(offers), "{remedy}: {offers:?}");
        assert!(!claimed(&session), "{remedy}");
    }
}

/// A child reads the settings its family's opening pinned: under `RulingsAndAccept` its floor
/// is observed, so a narrowing below it is accepted at its block; under `RulingsOnly` the
/// floor is held and the narrowing blocks.
#[tokio::test]
async fn a_child_inherits_its_familys_settings() {
    for (settings, accepted) in [(observe(), true), (SessionSettings::default(), false)] {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime = Runtime::open(config_with(FETCH_AND_SEND, None), dir.path().join("appa.db"), None)
            .expect("the deployment opens");
        let mut session = runtime
            .create_pinned_session(root(), None, settings.clone())
            .expect("a fresh id opens");
        let child = open_child_floored(
            &mut session,
            fetch(serde_json::json!({"a": 9})),
            TrajectoryId("cc:root:child".to_string()),
            floor_trust("trusted"),
        )
        .await;
        assert_eq!(child.settings().expect("the child reads its family"), settings);
        let decision = child
            .on_tool_call(taint(serde_json::json!({"a": 2})), false)
            .await
            .expect("the call is judged");
        assert_eq!(
            matches!(decision, ToolCallDecision::Allow { .. }),
            accepted,
            "{settings:?}: {decision:?}"
        );
    }
}

/// A narrowing within the floor a parent declared on its child's return is accepted at the
/// child's block under either setting, and recorded as the runtime's with no claim on the
/// offer: the parent already chose to receive that label. The child's return then crosses at
/// the label it holds.
#[tokio::test]
async fn a_batch_accepts_a_narrowing_within_a_declared_floor_under_rulings_only() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(config_with(FETCH_AND_SEND, None), dir.path().join("appa.db"), None).unwrap();
    let mut session = runtime.create_pinned_session(root(), None, enforce()).unwrap();
    let child = open_child_floored(
        &mut session,
        fetch(serde_json::json!({"a": 9})),
        TrajectoryId("cc:child".into()),
        floor_trust("suspicious"),
    )
    .await;
    let calls = [
        ("read".into(), fetch(serde_json::json!({}))),
        ("narrow".into(), taint(serde_json::json!({}))),
    ];
    let decisions = child.on_tool_calls(&calls).await.unwrap();
    assert!(
        decisions
            .iter()
            .all(|decision| matches!(decision, Ok(ToolCallDecision::Allow { .. }))),
        "{decisions:?}"
    );
    assert_eq!(acceptances(&runtime, "cc:child"), [Some(Initiator::AutoApply)]);
}

#[tokio::test]
async fn a_narrowing_within_a_declared_floor_is_accepted_at_the_block_under_either_setting() {
    for settings in [enforce(), SessionSettings::default(), observe()] {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime = Runtime::open(config_with(FETCH_AND_SEND, None), dir.path().join("appa.db"), None)
            .expect("the deployment opens");
        let mut session = runtime
            .create_pinned_session(root(), None, settings.clone())
            .expect("a fresh id opens");
        let child = open_child_floored(
            &mut session,
            fetch(serde_json::json!({"a": 9})),
            TrajectoryId("cc:child".to_string()),
            floor_trust("suspicious"),
        )
        .await;
        let decision = child
            .on_tool_call(taint(serde_json::json!({"a": 2})), false)
            .await
            .expect("the call is judged");
        assert!(
            matches!(decision, ToolCallDecision::Allow { spawn: None, .. }),
            "{settings:?}: {decision:?}"
        );
        assert_eq!(
            acceptances(&runtime, "cc:child"),
            [Some(Initiator::AutoApply)],
            "{settings:?}"
        );
        assert!(!claimed(&child), "{settings:?}: no agent claimed the execution");
        succeed(&child, taint(serde_json::json!({"a": 2}))).await;
        assert_eq!(
            child
                .on_child_end(Some("done".to_string()))
                .await
                .expect("the return is judged"),
            crate::api::ChildReturnDecision::Returned {
                value: "done".to_string()
            },
            "{settings:?}"
        );
        assert_eq!(
            runtime.status(&root()).expect("the root answers").trust,
            "suspicious",
            "{settings:?}: the parent holds what crossed"
        );
    }
}

/// The first start pins the family's settings. A later start naming another line variant is
/// refused; one naming the same one or none continues under what was pinned, whatever
/// `auto_apply` it names.
#[tokio::test]
async fn a_later_start_cannot_change_the_line_variant_its_family_pinned() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = Runtime::open(config_with(FETCH_AND_SEND, None), dir.path().join("appa.db"), None)
        .expect("the deployment opens");
    assert_eq!(start(&runtime, &root(), observe()).await, HookDecision::Ack);
    assert!(matches!(
        start(&runtime, &root(), enforce()).await,
        HookDecision::Refuse {
            class: RefusalClass::Trajectory,
            ..
        }
    ));
    assert_eq!(start(&runtime, &root(), observe()).await, HookDecision::Ack);
    assert_eq!(
        start(&runtime, &root(), SessionSettings::default()).await,
        HookDecision::Ack
    );
    assert_eq!(settings_of(&runtime, &root()), observe());
}

/// A family opened before line variants pinned none: its opening is stored exactly as such a
/// family's was. A later start naming a line variant continues it without pinning anything,
/// and the family keeps deciding under the defaults it opened with.
#[tokio::test]
async fn a_family_pinned_without_a_line_variant_continues_under_a_start_that_names_one() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = Runtime::open(config_with(FETCH_AND_SEND, None), dir.path().join("appa.db"), None)
        .expect("the deployment opens");
    let session = runtime.create_session(root(), None).expect("a fresh id opens");
    let log = session.inner.log(&session.root).expect("the log reads");
    let stored = serde_json::to_value(&log.facts()[0]).expect("the opening serializes");
    let opening = stored["TrajectoryOpened"]
        .as_object()
        .expect("the first fact is the opening");
    assert!(!opening.contains_key("settings"), "stored as a legacy opening");

    for named in [observe(), enforce(), observe()] {
        assert_eq!(start(&runtime, &root(), named).await, HookDecision::Ack);
    }
    assert!(settings_of(&runtime, &root()).is_default());
    let decision = session
        .on_tool_call(taint(serde_json::json!({"a": 1})), false)
        .await
        .expect("the call is judged");
    assert!(
        matches!(&decision, ToolCallDecision::Deny { offers, .. } if offers.len() == 1),
        "the narrowing still reaches the agent: {decision:?}"
    );
}

/// A root fork pins the settings it was opened with, not its parent's, and a start that names
/// none afterwards keeps them. Opening it again is refused only under another line variant.
#[tokio::test]
async fn a_root_fork_pins_its_settings_before_its_start() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = Runtime::open(config_with(FETCH_AND_SEND, None), dir.path().join("appa.db"), None)
        .expect("the deployment opens");
    assert_eq!(start(&runtime, &root(), enforce()).await, HookDecision::Ack);
    let fork = root_fork_id("observed-fork");
    runtime
        .open_root_fork(&root(), &root(), &fork, observe())
        .expect("the root forks");
    assert_eq!(
        start(&runtime, &fork, SessionSettings::default()).await,
        HookDecision::Ack
    );
    assert_eq!(settings_of(&runtime, &fork), observe());
    assert_eq!(settings_of(&runtime, &root()), enforce());

    assert_eq!(runtime.open_root_fork(&root(), &root(), &fork, observe()), Ok(()));
    assert_eq!(
        runtime.open_root_fork(&root(), &root(), &fork, SessionSettings::default()),
        Ok(())
    );
    assert_eq!(
        runtime.open_root_fork(&root(), &root(), &fork, enforce()),
        Err(crate::api::RootForkRefusal::LineVariantMismatch)
    );
    assert!(matches!(
        start(&runtime, &fork, enforce()).await,
        HookDecision::Refuse { .. }
    ));

    let session = runtime.session(&fork, &fork).expect("the fork reopens");
    let decision = session
        .on_tool_call(taint(serde_json::json!({"a": 1})), false)
        .await
        .expect("the call is judged");
    assert!(matches!(decision, ToolCallDecision::Allow { .. }), "{decision:?}");
}

/// A launched fork start opens its family with the settings the start names.
#[tokio::test]
async fn a_launched_fork_pins_the_settings_its_start_names() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = Runtime::open(config_with(FETCH_AND_SEND, None), dir.path().join("appa.db"), None)
        .expect("the deployment opens");
    assert_eq!(
        start(&runtime, &root(), SessionSettings::default()).await,
        HookDecision::Ack
    );
    let fork = root_fork_id("launched-fork");
    let launched = crate::hooks::handle(
        &runtime,
        HookEvent::SessionStart {
            root: fork.clone(),
            principal: None,
            address: None,
            title: None,
            start: Some(StartKind::Fork),
            launch: Some(appa_runtime_api::LaunchStart {
                launch: appa_runtime_api::LaunchToken::parse("0b6c1f5e-8f0a-4a57-9d6e-2f7c3e1a9b10").expect("a token"),
                forked_from: Some(root()),
            }),
            settings: accepting(),
        },
    )
    .await;
    assert_eq!(launched, HookDecision::Ack);
    assert_eq!(settings_of(&runtime, &fork), accepting());
    assert!(settings_of(&runtime, &root()).is_default());
}

const LAUNCH: &str = "5d2a7c1e-3b4f-4e6a-8c9d-0e1f2a3b4c5d";

/// A start of the one launch these tests run, under host id `host`.
async fn launched(runtime: &Runtime, host: &TrajectoryId, start: StartKind, settings: SessionSettings) -> HookDecision {
    crate::hooks::handle(
        runtime,
        HookEvent::SessionStart {
            root: host.clone(),
            principal: None,
            address: None,
            title: None,
            start: Some(start),
            launch: Some(appa_runtime_api::LaunchStart {
                launch: appa_runtime_api::LaunchToken::parse(LAUNCH).expect("a token"),
                forked_from: None,
            }),
            settings,
        },
    )
    .await
}

/// What `root`'s log holds: its engine facts and its host records.
fn stored(runtime: &Runtime, root: &TrajectoryId) -> (Vec<appa_engine::fact::Fact>, usize) {
    let log = runtime.inner.log(root).expect("the log reads");
    (log.facts().to_vec(), log.host_records().len())
}

/// A launched start that names a line variant is refused before it reads or records
/// anything, whatever its kind: it opens no root, aliases no host id, and takes the launch
/// from no family. Without one, the same starts hand the launch along as before.
#[tokio::test]
async fn a_launched_start_naming_a_line_variant_is_refused_and_records_nothing() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = Runtime::open(config_with(FETCH_AND_SEND, None), dir.path().join("appa.db"), None)
        .expect("the deployment opens");
    assert_eq!(
        launched(&runtime, &root(), StartKind::Startup, accepting()).await,
        HookDecision::Ack
    );
    let other = TrajectoryId("cc:other".to_string());
    assert_eq!(start(&runtime, &other, enforce()).await, HookDecision::Ack);
    let compacted = TrajectoryId("cc:compacted".to_string());
    let cleared = TrajectoryId("cc:cleared".to_string());
    let fresh = TrajectoryId("cc:fresh".to_string());
    let before = (stored(&runtime, &root()), stored(&runtime, &other));

    for (host, start) in [
        (&fresh, StartKind::Startup),
        (&root(), StartKind::Startup),
        (&compacted, StartKind::Compact),
        (&cleared, StartKind::Clear),
        (&other, StartKind::Resume),
    ] {
        assert!(
            matches!(
                launched(&runtime, host, start, observe()).await,
                HookDecision::Refuse {
                    class: RefusalClass::Trajectory,
                    ..
                }
            ),
            "{start:?}"
        );
        assert_eq!(
            (stored(&runtime, &root()), stored(&runtime, &other)),
            before,
            "{start:?}"
        );
    }
    for host in [&fresh, &compacted, &cleared] {
        assert!(
            !runtime.inner.store.has_root(host).expect("the store reads"),
            "{host:?}"
        );
        assert_eq!(runtime.alias_of(host).expect("the alias reads"), None, "{host:?}");
    }

    assert_eq!(
        launched(&runtime, &compacted, StartKind::Compact, accepting()).await,
        HookDecision::Ack
    );
    assert_eq!(runtime.alias_of(&compacted).expect("the alias reads"), Some(root()));
    assert_eq!(
        launched(&runtime, &other, StartKind::Resume, accepting()).await,
        HookDecision::Ack
    );
    assert_eq!(settings_of(&runtime, &other), enforce());
    assert_eq!(
        launched(&runtime, &cleared, StartKind::Clear, accepting()).await,
        HookDecision::Ack
    );
    assert_eq!(settings_of(&runtime, &cleared), accepting());
    assert_eq!(settings_of(&runtime, &root()), accepting());
}

/// A sanitized result that only waits for the agent to accept it is neither running nor owed: a
/// clear starts a session of its own beside it, whether its offer still stands or went stale.
#[tokio::test]
async fn a_clear_does_not_wait_for_a_result_nobody_accepted() {
    // The agent is asked before a result narrows its session.
    let asking = || SessionSettings {
        auto_apply: AutoApply::RulingsOnly,
        line_variant: None,
    };
    for accepted in [false, true] {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let url = stub(serde_json::json!({"body": "scrubbed"})).await;
        let runtime =
            Runtime::open(partly_cleared_config(&url), dir.path().join("appa.db"), None).expect("the deployment opens");
        launched(&runtime, &root(), StartKind::Startup, asking()).await;
        let session = runtime.session(&root(), &root()).expect("the root reopens");
        let staged = [
            stage_identified(&runtime, &session, "one").await,
            stage_identified(&runtime, &session, "two").await,
        ];
        if accepted {
            quote_offer(&runtime, &staged[0]).await;
        }
        assert!(!runtime.open_dispatches(&root(), &root()).is_empty());

        let cleared = TrajectoryId("cc:cleared".to_string());
        assert_eq!(
            launched(&runtime, &cleared, StartKind::Clear, asking()).await,
            HookDecision::Ack
        );
        assert_eq!(runtime.alias_of(&cleared).expect("the alias reads"), None);
        assert!(runtime.inner.store.has_root(&cleared).expect("the store reads"));
    }
}

/// A host id recorded as a family's alias is that family's: a typed start under it continues
/// the family and is held to its pin, and neither a session nor a root fork opens a root of
/// its own there.
#[tokio::test]
async fn a_durable_alias_is_never_shadowed_by_a_root_of_its_own() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let runtime = Runtime::open(config_with(FETCH_AND_SEND, None), dir.path().join("appa.db"), None)
        .expect("the deployment opens");
    let compacted = TrajectoryId("cc:compacted".to_string());
    assert_eq!(start(&runtime, &root(), observe()).await, HookDecision::Ack);
    assert_eq!(
        launched(&runtime, &root(), StartKind::Startup, accepting()).await,
        HookDecision::Ack
    );
    assert_eq!(
        launched(&runtime, &compacted, StartKind::Compact, accepting()).await,
        HookDecision::Ack
    );
    assert_eq!(runtime.alias_of(&compacted).expect("the alias reads"), Some(root()));

    assert!(matches!(
        start(&runtime, &compacted, enforce()).await,
        HookDecision::Refuse {
            class: RefusalClass::Trajectory,
            ..
        }
    ));
    assert_eq!(
        start(&runtime, &compacted, SessionSettings::default()).await,
        HookDecision::Ack
    );
    assert!(!runtime.inner.store.has_root(&compacted).expect("the store reads"));
    assert_eq!(settings_of(&runtime, &root()), observe());

    assert!(matches!(
        runtime.create_session(compacted.clone(), None),
        Err(EventError::TrajectoryExists)
    ));
    assert_eq!(
        runtime.open_root_fork(&root(), &root(), &compacted, observe()),
        Err(crate::api::RootForkRefusal::RootIdConflict)
    );
    assert!(!runtime.inner.store.has_root(&compacted).expect("the store reads"));
}

/// The pinned settings are in the log: a runtime reopened on it reads them back and decides
/// under them.
#[tokio::test]
async fn a_restarted_runtime_keeps_the_pinned_settings() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let db = dir.path().join("appa.db");
    {
        let runtime = Runtime::open(config_with(FETCH_AND_SEND, None), db.clone(), None).expect("the deployment opens");
        assert_eq!(start(&runtime, &root(), observe()).await, HookDecision::Ack);
    }
    let runtime = Runtime::open(config_with(FETCH_AND_SEND, None), db, None).expect("the deployment reopens");
    assert_eq!(settings_of(&runtime, &root()), observe());
    let session = runtime.session(&root(), &root()).expect("the root reopens");
    let decision = session
        .on_tool_call(taint(serde_json::json!({"a": 1})), false)
        .await
        .expect("the call is judged");
    assert!(matches!(decision, ToolCallDecision::Allow { .. }), "{decision:?}");
    assert!(matches!(
        start(&runtime, &root(), enforce()).await,
        HookDecision::Refuse { .. }
    ));
}

const STAGED: &str = r#"
version = 2

[[policy.tool]]
name = "leak"
parameters = { type = "object", properties = { q = { type = "string" } } }
requires = { attention = ["review"] }
delta = { audience = ["insider"], trust = "suspicious" }

[[policy.tool]]
name = "fetch"

[[policy.sanitizer]]
name = "scrub"
on = ["tool_output"]
[policy.sanitizer.permits]
audience = { from = ["insider"], to = ["public"] }

[[policy.authority]]
name = "desk"
permits = { attention = ["review"] }

[policy.deployment]
confined_results = ["leak"]
context_control = true
"#;

/// `leak` brings an insider, suspicious result and needs a ruling by `desk`, which no family
/// applies unasked, so the agent routes it. `scrub` clears its audience and leaves its trust,
/// so a result routed through it is staged with that residual narrowing. `vet`, where
/// registered, lifts the trust that remains.
fn staged_config(url: &str, desk: &str, vet: bool) -> Config {
    let vet = match vet {
        true => format!(
            "[[policy.sanitizer]]\nname = \"vet\"\non = [\"tool_output\"]\n[policy.sanitizer.permits]\n\
             trust = {{ from = \"suspicious\", to = \"trusted\" }}\n\n[externals.sanitizers.vet]\nurl = \"{url}\"\n"
        ),
        false => String::new(),
    };
    config_from(&format!(
        "[policy]\n{STAGED}\n{vet}[externals]\ntimeout_ms = 2000\nmax_body_bytes = 65536\n\
         [externals.sanitizers.scrub]\nurl = \"{url}\"\n[externals.authorities.desk]\nurl = \"{desk}\"\n"
    ))
}

/// A child whose return its parent floored at `public` and `trust`: its `leak` blocks until the
/// agent routes the result through `scrub`, and the result is staged with the trust `scrub`
/// leaves.
async fn staged_in_child(runtime: &Runtime, settings: SessionSettings, trust: &str) -> ToolResultDecision {
    let auto_apply = settings.auto_apply;
    let mut session = runtime
        .create_pinned_session(root(), None, settings)
        .expect("a fresh id opens");
    let child_id = TrajectoryId("cc:child".to_string());
    let child = open_child_floored(
        &mut session,
        fetch(serde_json::json!({})),
        child_id.clone(),
        crate::engine::LabelSpelling {
            trust: Some(trust.to_string()),
            audience: Some(vec!["public".to_string()]),
        },
    )
    .await;
    let blocked = child.on_tool_call(leak(), false).await.expect("the call is judged");
    // Each plan stands beside the `desk` ruling. The acceptance, offered only where the floor
    // is observed, ranks before the sanitizers' settlements, which follow in name order.
    let ToolCallDecision::Deny { offers, .. } = &blocked else {
        panic!("the call blocks: {blocked:?}");
    };
    let scrub = match auto_apply {
        AutoApply::RulingsAndAccept => offers.get(1),
        AutoApply::RulingsOnly => offers.first(),
    }
    .unwrap_or_else(|| panic!("the scrub route is offered: {offers:?}"));
    let offer = runtime
        .resolve_in(&root(), &OfferId(scrub.id.clone()))
        .expect("the quoted id resolves")
        .0;
    assert!(matches!(
        child.on_remedy(offer, RemedyArguments::default(), None, None).await,
        Ok(RemedyDecision::Authorized { .. })
    ));
    assert!(matches!(
        child.on_tool_call(leak(), false).await,
        Ok(ToolCallDecision::Allow { spawn: None, .. })
    ));
    child
        .on_tool_result(
            leak(),
            ToolOutcome::Success {
                body: OutcomeBody::Available("raw with pii".to_string()),
            },
        )
        .await
        .expect("the outcome is delivered")
}

/// Under `RulingsAndAccept` a staged result whose block offers only the acceptance of its
/// residual narrowing is accepted at the result: the derivation is delivered, and the
/// acceptance is on the record. Under `RulingsOnly` the same stage reaches the agent.
#[tokio::test]
async fn a_staged_narrowing_is_accepted_at_the_result_only_under_rulings_and_accept() {
    let url = stub(serde_json::json!({"body": "scrubbed"})).await;
    let desk = stub(serde_json::json!({"ruling": "approve"})).await;
    for (settings, accepted) in [(observe(), true), (SessionSettings::default(), false)] {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime = Runtime::open(staged_config(&url, &desk, false), dir.path().join("appa.db"), None)
            .expect("the deployment opens");
        let decided = staged_in_child(&runtime, settings.clone(), "suspicious").await;
        match accepted {
            true => {
                assert_eq!(
                    decided,
                    ToolResultDecision::Deliver {
                        value: "scrubbed".to_string()
                    }
                );
                assert_eq!(acceptances(&runtime, "cc:child"), [Some(Initiator::AutoApply)]);
            }
            false => {
                let ToolResultDecision::Replace {
                    presentation: Some(presentation),
                    ..
                } = decided
                else {
                    panic!("{settings:?}: the stage reaches the agent, got {decided:?}");
                };
                assert_eq!(presentation.offers.len(), 1);
                assert_eq!(
                    presentation.outcomes.map(|outcomes| outcomes.deciding()),
                    Some(Outcome::Consent)
                );
                assert_eq!(acceptances(&runtime, "cc:child"), []);
                // The agent's own execution of the same plan delivers the same value, recorded
                // as the agent's.
                let child = Actor {
                    root: root(),
                    child: Some(TrajectoryId("cc:child".to_string())),
                };
                assert_eq!(
                    runtime
                        .execute_remedy(&child, OfferId(presentation.offers[0].id.clone()))
                        .await,
                    crate::api::RemedyOutcome::Returned {
                        value: "scrubbed".to_string()
                    }
                );
                assert_eq!(acceptances(&runtime, "cc:child"), [Some(Initiator::Agent)]);
            }
        }
    }
}

/// Under `RulingsOnly` a staged result below the child's floor has another sanitizer's hop as
/// its only route, and it reaches the agent: a hop is the agent's choice. Under
/// `RulingsAndAccept` the floor is observed, so the residual narrowing is accepted.
#[tokio::test]
async fn a_staged_result_below_its_floor_reaches_the_agent_only_under_rulings_only() {
    let url = stub(serde_json::json!({"body": "scrubbed"})).await;
    let desk = stub(serde_json::json!({"ruling": "approve"})).await;
    for settings in [observe(), SessionSettings::default()] {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime = Runtime::open(staged_config(&url, &desk, true), dir.path().join("appa.db"), None)
            .expect("the deployment opens");
        let decided = staged_in_child(&runtime, settings.clone(), "trusted").await;
        match settings.auto_apply {
            AutoApply::RulingsAndAccept => {
                assert_eq!(
                    decided,
                    ToolResultDecision::Deliver {
                        value: "scrubbed".to_string()
                    }
                );
                assert_eq!(acceptances(&runtime, "cc:child"), [Some(Initiator::AutoApply)]);
            }
            AutoApply::RulingsOnly => {
                let ToolResultDecision::Replace {
                    presentation: Some(presentation),
                    ..
                } = decided
                else {
                    panic!("the stage reaches the agent, got {decided:?}");
                };
                assert_eq!(presentation.offers.len(), 1, "the hop alone");
                assert_eq!(
                    presentation.outcomes.map(|outcomes| outcomes.deciding()),
                    Some(Outcome::AgentChoice)
                );
            }
        }
    }
}

const BELOW_FLOOR: &str = r#"
version = 2

[[policy.tool]]
name = "fetch"
parameters = { type = "object", properties = { a = { type = "integer" } } }
delta = {}

[[policy.tool]]
name = "taint"
delta = { trust = "suspicious" }

[[policy.tool]]
name = "peek"
delta = { audience = ["insider"] }

[policy.deployment]
context_control = true
"#;

/// A child whose return its parent floored at the parent's own label, as a background child
/// crossing as spoken is, reads below that floor on one dimension. Under `RulingsOnly` no plan
/// accepts the read: it is a hard block. Under `RulingsAndAccept` the floor is observed: the
/// read is accepted at its block and recorded as the runtime's, and the child's return crosses
/// to the parent at the label it holds.
#[tokio::test]
async fn a_read_below_a_childs_floor_is_accepted_and_crosses_only_under_rulings_and_accept() {
    let trusted_public = || crate::engine::LabelSpelling {
        trust: Some("trusted".to_string()),
        audience: Some(vec!["public".to_string()]),
    };
    for (read, crossed) in [("taint", ("suspicious", "public")), ("peek", ("trusted", "insider"))] {
        for settings in [observe(), enforce()] {
            let dir = tempfile::tempdir().expect("a temp dir is creatable");
            let runtime = Runtime::open(
                config_from(&format!("[policy]\n{BELOW_FLOOR}")),
                dir.path().join("appa.db"),
                None,
            )
            .expect("the deployment opens");
            let mut session = runtime
                .create_pinned_session(root(), None, settings.clone())
                .expect("a fresh id opens");
            let child = open_child_floored(
                &mut session,
                fetch(serde_json::json!({"a": 1})),
                TrajectoryId("cc:child".to_string()),
                trusted_public(),
            )
            .await;
            let call = || ProposedCall {
                tool: read.to_string(),
                arguments: raw(serde_json::json!({})),
                cwd: None,
            };
            let decision = child.on_tool_call(call(), false).await.expect("the call is judged");
            match settings.auto_apply {
                AutoApply::RulingsOnly => {
                    let ToolCallDecision::Deny { offers, outcomes, .. } = &decision else {
                        panic!("{read}: the read below the floor is blocked, got {decision:?}");
                    };
                    assert!(offers.is_empty(), "{read}: {decision:?}");
                    assert_eq!(outcomes, &appa_runtime_api::Outcomes::HardBlock, "{read}");
                    assert_eq!(acceptances(&runtime, "cc:child"), [], "{read}");
                }
                AutoApply::RulingsAndAccept => {
                    assert!(
                        matches!(decision, ToolCallDecision::Allow { .. }),
                        "{read}: {decision:?}"
                    );
                    assert_eq!(
                        acceptances(&runtime, "cc:child"),
                        [Some(Initiator::AutoApply)],
                        "{read}"
                    );
                    succeed(&child, call()).await;
                    assert_eq!(
                        child
                            .on_child_end(Some("done".to_string()))
                            .await
                            .expect("the return is judged"),
                        crate::api::ChildReturnDecision::Returned {
                            value: "done".to_string()
                        },
                        "{read}"
                    );
                    let parent = runtime.try_status(&root()).expect("the root answers its status");
                    assert_eq!(
                        (parent.trust.as_str(), parent.audience.as_str()),
                        crossed,
                        "{read}: the parent holds what crossed"
                    );
                }
            }
        }
    }
}
