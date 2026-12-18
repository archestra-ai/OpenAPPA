//! Single spawns whose children name them by their bindings, several waiting at once.

use super::*;

fn named() -> Option<SpawnKind> {
    Some(SpawnKind::Single(SpawnNaming::Named))
}

async fn declaring_named(
    runtime: &Runtime,
    spawn: ProposedCall,
    call_id: &str,
    declares: DeclaredReturn,
) -> Result<ToolCallDecision, EventError> {
    session(runtime)
        .on_spawn_declaring(spawn, Some(call_id.to_string()), SpawnNaming::Named, None, declares)
        .await
}

async fn named_as_spoken(runtime: &Runtime, a: i64, call_id: &str) -> SpawnBinding {
    binding(
        declaring_named(
            runtime,
            call("fetch", a),
            call_id,
            DeclaredReturn::Arguments(as_spoken()),
        )
        .await,
    )
}

fn child(name: &str) -> TrajectoryId {
    TrajectoryId(format!("cc:root:{name}"))
}

fn start(runtime: &Runtime, name: &str, spawn: SpawnRef) -> Result<(Session, Option<String>), EventError> {
    session(runtime).start_child(child(name), spawn)
}

fn bound(runtime: &Runtime) -> usize {
    facts(runtime, |fact| matches!(fact, Fact::ForkOpened { .. }))
}

#[tokio::test]
async fn named_spawns_wait_together_and_each_child_binds_its_own_fork_and_return() {
    let Deployed { runtime, .. } = deployed(true);
    let floored = RemedyArguments {
        label: Some(LabelSpelling {
            trust: Some("suspicious".to_string()),
            audience: None,
        }),
        ..as_spoken()
    };
    let suspicious = binding(
        declaring_named(
            &runtime,
            call("fetch", 1),
            "toolu-1",
            DeclaredReturn::Arguments(floored),
        )
        .await,
    );
    let attesting = binding(
        declaring_named(
            &runtime,
            call("fetch", 2),
            "toolu-2",
            DeclaredReturn::Arguments(attested()),
        )
        .await,
    );
    assert_eq!(
        forks(&runtime),
        2,
        "the second spawn was released while the first waits"
    );
    assert_eq!(spent(&runtime).len(), 2, "each release spent its own declaration");

    // Started in the other order than released: each binding names its own fork.
    let (_, attested_contract) =
        start(&runtime, "b", SpawnRef::Binding(attesting)).expect("the second fork binds its child");
    let (suspicious_child, spoken_contract) =
        start(&runtime, "a", SpawnRef::Binding(suspicious)).expect("the first fork binds its child");
    assert!(
        attested_contract.is_some(),
        "the attested fork's child is told its schema"
    );
    assert_eq!(spoken_contract, None, "the as-spoken fork's child is told nothing");
    assert_eq!(bound(&runtime), 2);

    // The first fork's floor admits a suspicious return; the parent's trusted label would not.
    tainted(&runtime, &suspicious_child, Accepted::AtBlock).await;
    assert!(matches!(
        suspicious_child.on_child_end(Some("from a".to_string())).await,
        Ok(ChildReturnDecision::Returned { value }) if value == "from a"
    ));
}

/// A refused binding never falls through to the named spawn still waiting.
#[tokio::test]
async fn a_refused_binding_does_not_bind_the_named_spawn_still_waiting() {
    let Deployed { runtime, .. } = deployed(false);
    let first = named_as_spoken(&runtime, 1, "toolu-1").await;
    let second = named_as_spoken(&runtime, 2, "toolu-2").await;
    start(&runtime, "a", SpawnRef::Binding(first.clone())).expect("the first fork binds its child");

    assert!(start(&runtime, "x", SpawnRef::Binding(first)).is_err());
    assert_eq!(bound(&runtime), 1, "the refused start bound no fork");
    start(&runtime, "b", SpawnRef::Binding(second)).expect("the waiting fork binds its own child");
    assert_eq!(bound(&runtime), 2);
}

#[tokio::test]
async fn a_child_naming_no_spawn_binds_only_when_one_named_spawn_waits() {
    let Deployed { runtime, .. } = deployed(false);
    let first = named_as_spoken(&runtime, 1, "toolu-1").await;
    named_as_spoken(&runtime, 2, "toolu-2").await;

    assert!(matches!(
        start(&runtime, "x", SpawnRef::InFlight),
        Err(EventError::SpawnAmbiguous)
    ));
    assert_eq!(bound(&runtime), 0);

    start(&runtime, "a", SpawnRef::Binding(first)).expect("the first fork binds its child");
    start(&runtime, "b", SpawnRef::InFlight).expect("the one named spawn still waiting binds");
    assert_eq!(bound(&runtime), 2);
}

#[tokio::test]
async fn a_named_spawn_waits_behind_an_unnamed_one_and_an_unnamed_one_behind_a_named_one() {
    let Deployed { runtime, .. } = deployed(false);
    binding(declaring(&runtime, call("fetch", 1), "toolu-1", as_spoken()).await);
    assert!(matches!(
        declaring_named(
            &runtime,
            call("fetch", 2),
            "toolu-2",
            DeclaredReturn::Arguments(as_spoken())
        )
        .await,
        Err(EventError::SpawnOutstanding)
    ));
    assert_eq!(
        (forks(&runtime), spent(&runtime).len()),
        (1, 1),
        "the refusal spent nothing"
    );

    start(&runtime, "a", SpawnRef::InFlight).expect("the unnamed spawn's child binds");
    named_as_spoken(&runtime, 2, "toolu-2").await;
    assert!(matches!(
        declaring(&runtime, call("fetch", 3), "toolu-3", as_spoken()).await,
        Err(EventError::SpawnOutstanding)
    ));
    assert_eq!(forks(&runtime), 2);
}

#[tokio::test]
async fn a_named_spawn_without_a_call_id_is_refused_and_writes_nothing() {
    let Deployed { runtime, .. } = deployed(false);
    let opened = runtime.inner.log(&root()).expect("the log reads");
    let plain = session(&runtime)
        .on_tool_call_identified(call("fetch", 1), None, named(), None)
        .await;
    assert!(matches!(plain, Err(EventError::NamedSpawnUnkeyed)), "{plain:?}");
    let declared = session(&runtime)
        .on_spawn_declaring(
            call("fetch", 1),
            None,
            SpawnNaming::Named,
            None,
            DeclaredReturn::Arguments(as_spoken()),
        )
        .await;
    assert!(matches!(declared, Err(EventError::NamedSpawnUnkeyed)), "{declared:?}");
    assert_eq!(
        runtime.inner.log(&root()).expect("the log reads").basis(),
        opened.basis()
    );
}

async fn deferring_named(runtime: &Runtime, a: i64, call_id: &str) -> SpawnBinding {
    binding(declaring_named(runtime, call("fetch", a), call_id, DeclaredReturn::Deferred).await)
}

#[tokio::test]
async fn two_named_spawns_defer_their_returns_apart() {
    let Deployed { runtime, .. } = deployed(false);
    let first = deferring_named(&runtime, 1, "toolu-1").await;
    let second = deferring_named(&runtime, 2, "toolu-2").await;
    let (second, _) = start(&runtime, "b", SpawnRef::Binding(second)).expect("the second fork binds its child");
    let (first, _) = start(&runtime, "a", SpawnRef::Binding(first)).expect("the first fork binds its child");
    for (child, said) in [(&first, "from a"), (&second, "from b")] {
        tainted(&runtime, child, Accepted::ByAgent).await;
        assert!(matches!(
            child.on_child_end(Some(said.to_string())).await,
            Ok(ChildReturnDecision::Deferred)
        ));
    }
    let notice = |call_id: &str| {
        runtime
            .deferred_return(&parent(), call_id, &EmbeddedPresentationOptions::default())
            .expect("the family reads")
            .expect("the spawn's return was deferred")
    };
    let (first_notice, second_notice) = (notice("toolu-1"), notice("toolu-2"));
    assert_ne!(first_notice.accept, second_notice.accept);

    assert_eq!(
        settling(&runtime, &parent(), &second_notice.accept).await,
        RemedyOutcome::Returned {
            value: "from b".to_string()
        }
    );
    assert_eq!(
        settling(&runtime, &parent(), &first_notice.accept).await,
        RemedyOutcome::Returned {
            value: "from a".to_string()
        }
    );
    assert_eq!(crossings(&runtime), 2);
}

#[tokio::test]
async fn a_return_declared_ahead_covers_one_named_spawn_and_the_next_is_decided_on_its_own() {
    let Deployed { runtime, .. } = deployed(false);
    assert!(matches!(
        runtime
            .declare_return_ahead(&parent(), as_spoken(), RemedyAttempt("r1".to_string()))
            .await,
        RemedyOutcome::Returned { .. }
    ));
    let first = session(&runtime)
        .on_tool_call_identified(call("fetch", 1), Some("toolu-1".to_string()), named(), None)
        .await;
    binding(first);
    let log = runtime.inner.log(&root()).expect("the log reads");
    let approved: Vec<_> = log
        .facts()
        .iter()
        .filter_map(|fact| match fact {
            Fact::CallApproved { occurrence, .. } => Some(occurrence.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        approved,
        vec![Some(appa_engine::value::CallOccurrence::new("toolu-1"))],
        "the declaration ahead is kept for the call that took it"
    );
    let second = session(&runtime)
        .on_tool_call_identified(call("fetch", 2), Some("toolu-2".to_string()), named(), None)
        .await
        .expect("the second spawn is decided");
    assert!(
        declares_offered(&second),
        "the second spawn stands at its own block: {second:?}"
    );

    let ahead = AheadState::fold(runtime.inner.log(&root()).expect("the log reads").host_records());
    let r1 = AheadAttempt::Host("r1".to_string());
    assert_eq!(ahead.settlement(&root(), &r1), Some(AheadOutcome::Applied));
    assert_eq!(ahead.assignment(&root(), "toolu-1"), Some(Some(&r1)));
    assert_eq!(
        ahead.assignment(&root(), "toolu-2"),
        Some(None),
        "the second took nothing"
    );
    assert_eq!(declarations(&runtime), 1);

    binding(
        declaring_named(
            &runtime,
            call("fetch", 2),
            "toolu-3",
            DeclaredReturn::Arguments(as_spoken()),
        )
        .await,
    );
    assert_eq!(forks(&runtime), 2);
}

#[tokio::test]
async fn named_spawns_are_decided_from_their_records_after_a_restart() {
    let deployed = deployed(false);
    let runtime = &deployed.runtime;
    named_as_spoken(runtime, 1, "toolu-1").await;
    let released = declaring_named(
        runtime,
        call("fetch", 2),
        "toolu-2",
        DeclaredReturn::Arguments(as_spoken()),
    )
    .await
    .expect("the second spawn is released");

    let restarted = deployed.replica();
    let repeated = declaring_named(
        &restarted,
        call("fetch", 2),
        "toolu-2",
        DeclaredReturn::Arguments(as_spoken()),
    )
    .await
    .expect("the repeat is answered");
    assert_eq!(repeated, released, "the repeat is answered from the record");
    assert_eq!(forks(&restarted), 2);

    named_as_spoken(&restarted, 3, "toolu-3").await;
    assert!(
        matches!(
            declaring(&restarted, call("fetch", 4), "toolu-4", as_spoken()).await,
            Err(EventError::SpawnOutstanding)
        ),
        "an unnamed spawn still waits behind the recorded named ones"
    );
    assert_eq!(forks(&restarted), 3);
}

/// A named spawn of `fetch(1)` proposed with no declaration: it stands at its own block.
async fn blocked_named(runtime: &Runtime, call_id: &str) -> ToolCallDecision {
    let decision = session(runtime)
        .on_tool_call_identified(call("fetch", 1), Some(call_id.to_string()), named(), None)
        .await
        .expect("the spawn is judged");
    assert!(
        declares_offered(&decision),
        "the spawn stands at its own block: {decision:?}"
    );
    decision
}

/// The declaration plan of `blocked` that takes `arguments`.
fn declaration_offer(runtime: &Runtime, blocked: &ToolCallDecision, arguments: &RemedyArguments) -> OfferId {
    let ToolCallDecision::Deny { offers, .. } = blocked else {
        panic!("the spawn is blocked: {blocked:?}");
    };
    match session(runtime).with_view(|context| Ok(context.fitting_offer(offers, arguments))) {
        Ok(Fit::Live(offer)) => offer,
        other => panic!("the block's declaration plan stands: {other:?}"),
    }
}

/// Apply a named spawn's own declaration through its block, as its proposal does before the
/// release.
async fn applied_for(runtime: &Runtime, blocked: &ToolCallDecision, call_id: &str, arguments: RemedyArguments) {
    let offer = declaration_offer(runtime, blocked, &arguments);
    let applying = Applying {
        occurrence: Some(appa_engine::value::CallOccurrence::new(call_id)),
        spawn: SpawnKind::Single(SpawnNaming::Named),
        prompt: None,
    };
    let applied = session(runtime)
        .apply_declared_return(&offer, DeclaredReturn::Arguments(arguments), applying)
        .await;
    assert!(
        matches!(applied, Ok(RemedyDecision::Authorized { .. })),
        "the declaration is applied: {applied:?}"
    );
}

async fn released_named(runtime: &Runtime, call_id: &str) -> SpawnBinding {
    binding(
        session(runtime)
            .on_tool_call_identified(call("fetch", 1), Some(call_id.to_string()), named(), None)
            .await,
    )
}

/// Two identical named spawns declare different returns, and the later declaration's call is
/// released first: each release spends the declaration made for its own call.
#[tokio::test]
async fn identical_named_spawns_declaring_apart_each_release_their_own_return() {
    let Deployed { runtime, .. } = deployed(true);
    let first = blocked_named(&runtime, "toolu-a").await;
    let second = blocked_named(&runtime, "toolu-b").await;
    applied_for(&runtime, &first, "toolu-a", as_spoken()).await;
    applied_for(&runtime, &second, "toolu-b", attested()).await;
    assert_eq!(declarations(&runtime), 2, "each call's declaration stands");

    let attesting = released_named(&runtime, "toolu-b").await;
    let spoken = released_named(&runtime, "toolu-a").await;
    assert_eq!(spent(&runtime).len(), 2);
    let (_, spoken_contract) = start(&runtime, "a", SpawnRef::Binding(spoken)).expect("the first fork binds");
    let (_, attested_contract) = start(&runtime, "b", SpawnRef::Binding(attesting)).expect("the second fork binds");
    assert_eq!(spoken_contract, None, "the as-spoken call's child is told nothing");
    assert!(
        attested_contract.is_some(),
        "the attesting call's child is told its schema"
    );
}

/// A named spawn that would wait is refused before its declaration is applied, so nothing it
/// declared stands for an identical call to spend.
#[tokio::test]
async fn a_named_spawn_refused_as_outstanding_leaves_no_approval_behind() {
    let Deployed { runtime, .. } = deployed(false);
    binding(declaring(&runtime, call("fetch", 2), "toolu-1", as_spoken()).await);
    let before = approvals(&runtime);
    assert!(matches!(
        declaring_named(
            &runtime,
            call("fetch", 1),
            "toolu-2",
            DeclaredReturn::Arguments(as_spoken())
        )
        .await,
        Err(EventError::SpawnOutstanding)
    ));
    assert_eq!(approvals(&runtime), before, "the refused spawn approved nothing");
}

/// A declaration the agent applies by executing an offer is bound to no call: the call
/// proposed again under a new id spends it by its bytes.
#[tokio::test]
async fn a_declaration_the_agent_applies_is_spent_by_the_call_proposed_again() {
    let Deployed { runtime, .. } = deployed(false);
    let blocked = blocked_named(&runtime, "toolu-1").await;
    let offer = declaration_offer(&runtime, &blocked, &as_spoken());
    assert!(matches!(
        session(&runtime).on_remedy(offer, as_spoken(), None, None).await,
        Ok(RemedyDecision::Authorized { .. })
    ));
    released_named(&runtime, "toolu-2").await;
    assert_eq!((declarations(&runtime), spent(&runtime).len()), (1, 1));
}

/// Accept the narrowing `blocked` offers first, as the agent does on a block it was shown.
async fn accept_narrowing(runtime: &Runtime, blocked: &ToolCallDecision) {
    let ToolCallDecision::Deny { offers, .. } = blocked else {
        panic!("the spawn is blocked: {blocked:?}");
    };
    let log = runtime.inner.log(&root()).expect("the log reads");
    let narrowing = crate::engine::resolve_rendered(&log, &OfferId(offers[0].id.clone())).expect("the offer resolves");
    let accepted = session(runtime)
        .on_remedy(narrowing, RemedyArguments::default(), None, None)
        .await;
    assert!(
        matches!(accepted, Ok(RemedyDecision::Authorized { .. })),
        "the narrowing is accepted: {accepted:?}"
    );
}

async fn proposed_named(runtime: &Runtime, tool: &str, call_id: &str) -> Result<ToolCallDecision, EventError> {
    session(runtime)
        .on_tool_call_identified(call(tool, 1), Some(call_id.to_string()), named(), None)
        .await
}

/// A named spawn that declares its own return while the agent accepts an identical call's
/// narrowing is not released under the return that narrowing carries; each call releases
/// under its own.
#[tokio::test]
async fn a_spawn_owning_its_declaration_is_not_released_under_another_calls_narrowing() {
    let Deployed { runtime, .. } = deployed(true);
    let second = proposed_named(&runtime, "taint", "toolu-b")
        .await
        .expect("the second spawn is judged");
    let first = declaring_named(
        &runtime,
        call("taint", 1),
        "toolu-a",
        DeclaredReturn::Arguments(as_spoken()),
    )
    .await
    .expect("the first spawn is judged");
    accept_narrowing(&runtime, &first).await;
    applied_for(&runtime, &second, "toolu-b", attested()).await;

    let second = proposed_named(&runtime, "taint", "toolu-b")
        .await
        .expect("the second spawn is judged");
    assert!(
        matches!(second, ToolCallDecision::Deny { .. }),
        "the narrowing carries the first call's return, not the second's: {second:?}"
    );
    let spoken = binding(proposed_named(&runtime, "taint", "toolu-a").await);
    accept_narrowing(&runtime, &second).await;
    let attesting = binding(proposed_named(&runtime, "taint", "toolu-b").await);
    let (_, spoken_contract) = start(&runtime, "a", SpawnRef::Binding(spoken)).expect("the first fork binds");
    let (_, attested_contract) = start(&runtime, "b", SpawnRef::Binding(attesting)).expect("the second fork binds");
    assert_eq!(spoken_contract, None, "the as-spoken call's child is told nothing");
    assert!(
        attested_contract.is_some(),
        "the attesting call's child is told its schema"
    );
}

/// A narrowing the runtime accepts in a spawn's own hook is that call's: an identical call
/// under another id does not release on it, and the call it was made for does.
#[tokio::test]
async fn a_narrowing_applied_in_a_spawns_own_hook_is_kept_for_that_call() {
    let Deployed { runtime, .. } = deployed(false);
    let first = declaring_named(
        &runtime,
        call("taint", 1),
        "toolu-a",
        DeclaredReturn::Arguments(as_spoken()),
    )
    .await
    .expect("the spawn is judged");
    let ToolCallDecision::Deny { offers, .. } = &first else {
        panic!("the narrowing still blocks the spawn: {first:?}");
    };
    let log = runtime.inner.log(&root()).expect("the log reads");
    let narrowing = crate::engine::resolve_rendered(&log, &OfferId(offers[0].id.clone())).expect("the offer resolves");
    let applying = Applying {
        occurrence: Some(appa_engine::value::CallOccurrence::new("toolu-a")),
        spawn: SpawnKind::Single(SpawnNaming::Named),
        prompt: None,
    };
    assert!(matches!(
        session(&runtime).auto_apply(narrowing, Some(applying)).await,
        Ok(RemedyDecision::Authorized { .. })
    ));

    let other = proposed_named(&runtime, "taint", "toolu-c")
        .await
        .expect("the other spawn is judged");
    assert!(
        matches!(other, ToolCallDecision::Deny { .. }),
        "the other call does not release on the first call's narrowing: {other:?}"
    );
    binding(proposed_named(&runtime, "taint", "toolu-a").await);
}

/// The approvals whose subjects the log's decisions advanced.
fn advanced(runtime: &Runtime) -> Vec<appa_engine::value::OfferId> {
    let log = runtime.inner.log(&root()).expect("the log reads");
    log.facts()
        .iter()
        .filter_map(|fact| match fact {
            Fact::BasisAdvanced { advance, .. } => Some(advance.subjects.iter()),
            _ => None,
        })
        .flatten()
        .filter_map(|subject| match subject {
            appa_engine::basis::SubjectKey::Approval(offer) => Some(*offer),
            _ => None,
        })
        .collect()
}

fn declared_offers(runtime: &Runtime) -> Vec<appa_engine::value::OfferId> {
    let log = runtime.inner.log(&root()).expect("the log reads");
    log.facts()
        .iter()
        .filter_map(|fact| match fact {
            Fact::CallApproved {
                offer,
                acceptance: None,
                output: None,
                return_policy: Some(_),
                ..
            } => Some(*offer),
            _ => None,
        })
        .collect()
}

/// The narrowing the agent accepts on a call's answered block carries that call's
/// declaration on: the call proposed again under a fresh id releases on it, and the
/// declaration it carried stops standing.
#[tokio::test]
async fn a_carried_declaration_is_retired_by_the_release_that_spends_its_carrier() {
    let Deployed { runtime, .. } = deployed(false);
    let blocked = declaring_named(
        &runtime,
        call("taint", 1),
        "toolu-1",
        DeclaredReturn::Arguments(as_spoken()),
    )
    .await
    .expect("the spawn is judged");
    let [declared] = <[_; 1]>::try_from(declared_offers(&runtime)).expect("one declaration");
    accept_narrowing(&runtime, &blocked).await;
    binding(proposed_named(&runtime, "taint", "toolu-2").await);
    assert!(
        advanced(&runtime).contains(&declared),
        "the release retired the declaration its narrowing carried"
    );
}

/// An execution that names another call than the one whose block offered the plan is refused,
/// and records nothing.
#[tokio::test]
async fn a_declaration_applied_for_another_call_is_refused() {
    let Deployed { runtime, .. } = deployed(false);
    let blocked = blocked_named(&runtime, "toolu-a").await;
    let offer = declaration_offer(&runtime, &blocked, &as_spoken());
    let applying = Applying {
        occurrence: Some(appa_engine::value::CallOccurrence::new("toolu-b")),
        spawn: SpawnKind::Single(SpawnNaming::Named),
        prompt: None,
    };
    let applied = session(&runtime)
        .apply_declared_return(&offer, DeclaredReturn::Arguments(as_spoken()), applying)
        .await;
    assert!(applied.is_err(), "{applied:?}");
    assert_eq!(declarations(&runtime), 0);
}

/// An approval that carries a call's declaration is classified for export, the link included.
#[cfg(feature = "daemon")]
#[tokio::test]
async fn a_carrying_approval_is_classified_for_export() {
    let Deployed { runtime, .. } = deployed(false);
    let blocked = declaring_named(
        &runtime,
        call("taint", 1),
        "toolu-1",
        DeclaredReturn::Arguments(as_spoken()),
    )
    .await
    .expect("the spawn is judged");
    accept_narrowing(&runtime, &blocked).await;
    let projection = runtime.projection(
        crate::yell::Selection::Vouched(root()),
        crate::yell::Mode::Pseudonymized,
        crate::yell::diagnostic::Budget::default(),
    );
    assert!(
        projection.unclassified.is_empty(),
        "the inventory does not cover {:?}",
        projection.unclassified
    );
}

/// A call owning a declaration with the same return as another call's is still released only
/// on its own: the narrowing accepted for the other call stays that call's, and neither has to
/// declare again.
#[tokio::test]
async fn a_spawn_owning_an_equal_declaration_does_not_take_another_calls_narrowing() {
    let Deployed { runtime, .. } = deployed(false);
    let second = proposed_named(&runtime, "taint", "toolu-b")
        .await
        .expect("the second spawn is judged");
    let first = declaring_named(
        &runtime,
        call("taint", 1),
        "toolu-a",
        DeclaredReturn::Arguments(as_spoken()),
    )
    .await
    .expect("the first spawn is judged");
    accept_narrowing(&runtime, &first).await;
    applied_for(&runtime, &second, "toolu-b", as_spoken()).await;

    let second = proposed_named(&runtime, "taint", "toolu-b")
        .await
        .expect("the second spawn is judged");
    assert!(
        matches!(second, ToolCallDecision::Deny { .. }),
        "the narrowing stays the first call's: {second:?}"
    );
    binding(proposed_named(&runtime, "taint", "toolu-a").await);
    accept_narrowing(&runtime, &second).await;
    binding(proposed_named(&runtime, "taint", "toolu-b").await);
    assert_eq!(declarations(&runtime), 2, "neither call declared again");
}
