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
    tainted(&runtime, &suspicious_child).await;
    assert!(matches!(
        suspicious_child.on_child_end(Some("from a".to_string())).await,
        Ok(ChildReturnDecision::Returned { value }) if value == "from a"
    ));
}

#[tokio::test]
async fn a_bound_fork_s_binding_and_a_forged_one_bind_no_other_child() {
    let Deployed { runtime, .. } = deployed(false);
    let first = named_as_spoken(&runtime, 1, "toolu-1").await;
    let second = named_as_spoken(&runtime, 2, "toolu-2").await;
    start(&runtime, "a", SpawnRef::Binding(first.clone())).expect("the first fork binds its child");

    assert!(
        start(&runtime, "x", SpawnRef::Binding(first.clone())).is_err(),
        "a fork bound to one child binds no other"
    );
    let forged = SpawnBinding("not-a-binding".to_string());
    assert!(matches!(
        start(&runtime, "y", SpawnRef::Binding(forged)),
        Err(EventError::SpawnNotTaken)
    ));
    let (fork, _) = second.0.split_once('.').expect("a binding is a fork and a seal");
    let (_, seal) = first.0.split_once('.').expect("a binding is a fork and a seal");
    let reseal = SpawnBinding(format!("{fork}.{seal}"));
    assert!(
        matches!(
            start(&runtime, "z", SpawnRef::Binding(reseal)),
            Err(EventError::SpawnNotTaken)
        ),
        "another fork's seal does not open this fork"
    );
    assert_eq!(bound(&runtime), 1, "no refused start bound a fork");

    start(&runtime, "b", SpawnRef::Binding(second)).expect("the second fork binds its own child");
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
        tainted(&runtime, child).await;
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
