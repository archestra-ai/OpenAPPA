use super::*;

fn return_steps(facts: &[Fact]) -> Vec<crate::fact::ReturnRoute> {
    opened_offers(facts)
        .iter()
        .map(|(_, plan)| {
            plan.return_step()
                .expect("a marked spawn's plan ends in a return declaration")
                .clone()
        })
        .collect()
}

fn named(sanitizer: &str) -> Option<ReturnSanitizer> {
    Some(ReturnSanitizer::Named(SanitizerName::new(sanitizer)))
}

fn report_with(log: &[Fact], child: &TrajectoryId, body: &str, evidence: Vec<Evidence>) -> EngineEvent {
    EngineEvent::ChildReturn(ChildReport {
        child: child.clone(),
        fork: fork_in(log, child),
        submission: ChildSubmission::Value {
            body: ValueBody::new(body),
        },
        evidence,
        audience: crate::audience::AudienceEvidence::default(),
    })
}

fn derived_by(sanitizer: &str, source: &str, derived: &str) -> Vec<Evidence> {
    vec![Evidence::Sanitizer {
        sanitizer: SanitizerName::new(sanitizer),
        source: RawResultDigest::of(source.as_bytes()),
        derived: ValueBody::new(derived),
    }]
}

fn child_returns(log: &[Fact], child: &TrajectoryId) -> Vec<LabeledValue> {
    log.iter()
        .filter_map(|fact| match fact {
            Fact::ChildReturn { id, value, .. } if id.child() == child => Some(value.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_marked_spawn_blocks_with_one_return_declaration_per_untagged_output_sanitizer() {
    let mut scoped = lifting_sanitizer("scoped");
    scoped.scope = crate::authority::Scope {
        tags: vec![crate::names::TagName::new("outbound")],
    };
    let mut tagged = plain_tool("post");
    tagged.tags = vec![crate::names::TagName::new("outbound")];
    let mut cfg = returning_registry(vec![lifting_sanitizer("redactor"), scoped]);
    cfg.tools.push(crate::contract::ToolDeclaration::Declared(tagged));
    let e = open_engine(cfg);
    let log = vec![opened(&e)];

    let blocked = e
        .handle(
            &viewing(&e, &log),
            spawn_batch("marked", Some(crate::transition::SpawnMark::at(0))),
        )
        .expect("a marked spawn blocks");
    let ([], [block]) = answered(&blocked) else {
        panic!("a marked spawn blocks alone, got {:?}", answered(&blocked))
    };
    assert!(
        block.block.raw.requirement_gaps.is_empty() && block.block.raw.narrowing.is_none(),
        "nothing but the declaration stands between the spawn and its release"
    );
    let facts = appended_facts(blocked);
    assert_eq!(
        return_steps(&facts),
        vec![
            crate::fact::ReturnRoute::Raw,
            crate::fact::ReturnRoute::Sanitized(SanitizerName::new("redactor")),
            crate::fact::ReturnRoute::Void,
        ],
        "the bare floor, each untagged output sanitizer, then no return; a scoped sanitizer never reaches a \
         return"
    );
    assert_eq!(e.validate_replay(&[log.clone(), facts].concat()), Ok(()));

    let released = e
        .handle(&viewing(&e, &log), spawn_batch("unmarked", None))
        .expect("an unmarked spawn is an ordinary call");
    assert!(matches!(answered(&released), ([release], []) if release.fork.is_none()));
}

#[test]
fn a_return_declaration_is_held_to_its_plan_and_to_the_parents_label() {
    let internal = Audience::restricted([ReaderId::new("insider")]);
    let e = open_engine_at(
        returning_registry(vec![lifting_sanitizer("redactor")]),
        Label::new(SUSPICIOUS, internal.clone()),
    );
    let log = vec![opened(&e)];
    let blocked = e
        .handle(
            &viewing(&e, &log),
            spawn_batch("marked", Some(crate::transition::SpawnMark::at(0))),
        )
        .expect("a marked spawn blocks");
    let log = [log, appended_facts(blocked)].concat();
    let offer_for = |route: crate::fact::ReturnRoute| {
        opened_offers(&log)
            .into_iter()
            .find_map(|(offer, plan)| (plan.return_step() == Some(&route)).then_some(offer))
            .expect("the declaration is offered")
    };
    let execute = |offer, return_policy| {
        e.handle(
            &viewing(&e, &log),
            EngineEvent::ExecuteOffer(OfferExecution {
                occurrence: None,
                initiator: appa_runtime_api::Initiator::Agent,
                trajectory: traj(),
                offer,
                outcome: OfferOutcome::Approved(Vec::new()),
                return_policy,
                offer_nonce: nonce(),
                audience: crate::audience::AudienceEvidence::default(),
            }),
        )
    };
    let bare = offer_for(crate::fact::ReturnRoute::Raw);
    let redacting = offer_for(crate::fact::ReturnRoute::Sanitized(SanitizerName::new("redactor")));
    let floor = Label::new(SUSPICIOUS, internal.clone());

    assert!(matches!(
        execute(bare, None),
        Err(crate::transition::TransitionError::PlanOutcomeMismatch)
    ));
    assert!(matches!(
        execute(
            bare,
            Some(ReturnPolicy::Crossing(crate::fact::CrossingReturn {
                floor: floor.clone(),
                sanitizer: named("redactor"),
            }))
        ),
        Err(crate::transition::TransitionError::ReturnPolicy(
            plan::ReturnPolicyRefusal::RouteMismatch
        ))
    ));
    assert!(matches!(
        execute(
            redacting,
            Some(ReturnPolicy::Crossing(crate::fact::CrossingReturn {
                floor: floor.clone(),
                sanitizer: None,
            }))
        ),
        Err(crate::transition::TransitionError::ReturnPolicy(
            plan::ReturnPolicyRefusal::RouteMismatch
        ))
    ));
    assert!(
        matches!(
            execute(
                bare,
                Some(ReturnPolicy::Crossing(crate::fact::CrossingReturn {
                    floor: Label::new(TRUSTED, internal.clone()),
                    sanitizer: None,
                }))
            ),
            Err(crate::transition::TransitionError::ReturnPolicy(
                plan::ReturnPolicyRefusal::FloorAboveLabel
            ))
        ),
        "a child starts at its parent's label and cannot rise to a floor above it"
    );
    assert!(
        matches!(
            execute(
                bare,
                Some(ReturnPolicy::Crossing(crate::fact::CrossingReturn {
                    floor: Label::new(SUSPICIOUS, Audience::public()),
                    sanitizer: None,
                }))
            ),
            Err(crate::transition::TransitionError::ReturnPolicy(
                plan::ReturnPolicyRefusal::FloorAboveLabel
            ))
        ),
        "the audience dimension is held to the parent's label too"
    );
    let approved = execute(
        bare,
        Some(ReturnPolicy::Crossing(crate::fact::CrossingReturn {
            floor: Label::new(SUSPICIOUS, internal),
            sanitizer: None,
        })),
    )
    .expect("a floor at the parent's label approves the spawn");
    assert!(matches!(
        approved.follow_up,
        FollowUp::Offer(OfferFollowUp::Approved { .. })
    ));
    let log = [log, appended_facts(approved)].concat();
    assert_eq!(e.validate_replay(&log), Ok(()));
}

#[test]
fn an_approval_declaring_a_return_policy_spends_only_at_the_marked_spawn() {
    let e = open_engine(returning_registry(vec![]));
    let log = vec![opened(&e)];
    let blocked = e
        .handle(
            &viewing(&e, &log),
            spawn_batch("marked", Some(crate::transition::SpawnMark::at(0))),
        )
        .expect("a marked spawn blocks");
    let log = [log, appended_facts(blocked)].concat();
    let (offer, _) = opened_offers(&log)
        .into_iter()
        .next()
        .expect("the bare declaration is offered");
    let approved = e
        .handle(
            &viewing(&e, &log),
            EngineEvent::ExecuteOffer(OfferExecution {
                occurrence: None,
                initiator: appa_runtime_api::Initiator::Agent,
                trajectory: traj(),
                offer,
                outcome: OfferOutcome::Approved(Vec::new()),
                return_policy: Some(floor_policy(&e, &log)),
                offer_nonce: nonce(),
                audience: crate::audience::AudienceEvidence::default(),
            }),
        )
        .expect("the declaration approves");
    let log = [log, appended_facts(approved)].concat();

    let unmarked = e
        .handle(&viewing(&e, &log), spawn_batch("unmarked", None))
        .expect("an ordinary spawn releases on its own");
    assert!(matches!(answered(&unmarked), ([release], []) if release.fork.is_none()));
    let facts = appended_facts(unmarked);
    assert!(
        !facts.iter().any(|fact| matches!(fact, Fact::ForkPrepared { .. })),
        "an ordinary release prepares no fork"
    );
    let log = [log, facts].concat();

    let marked = e
        .handle(
            &viewing(&e, &log),
            spawn_batch("marked-again", Some(crate::transition::SpawnMark::at(0))),
        )
        .expect("the approval still stands for the marked spawn");
    assert!(matches!(answered(&marked), ([release], []) if release.fork.is_some()));
    let log = [log, appended_facts(marked)].concat();
    assert_eq!(e.validate_replay(&log), Ok(()));

    let again = e
        .handle(
            &viewing(&e, &log),
            spawn_batch("marked-spent", Some(crate::transition::SpawnMark::at(0))),
        )
        .expect("a spent approval leaves the next marked spawn blocked");
    assert!(matches!(answered(&again), ([], [_])));
}

#[test]
fn the_floor_removes_acceptances_below_it_from_the_childs_menu() {
    let e = open_engine(returning_registry(vec![lifting_sanitizer("redactor")]));
    let child = TrajectoryId::new("child");
    let log = spawn_family(&e, &child);
    let read = call("read_suspicious", json!({ "who": "someone" }));
    let blocked = e
        .handle(
            &viewing(&e, &log),
            batch_on(&child, "read", Vec::new(), vec![raw(&read)], None),
        )
        .expect("a narrowing read blocks");
    let ([], [block]) = answered(&blocked) else {
        panic!("the read blocks, got {:?}", answered(&blocked))
    };
    assert!(
        block
            .block
            .plans
            .iter()
            .all(|plan| plan.executable().is_none_or(|plan| plan.narrowing().is_none())),
        "under a floor at the parent's rank no plan accepts the drop to suspicious"
    );
    assert_eq!(
        block.block.fork_advice,
        Some(crate::plan::ForkAdvice::Narrowing {
            standing: crate::plan::FloorStanding::Below {
                redeclare: Some(Label::new(SUSPICIOUS, Audience::public())),
            },
            sanitized_return: true,
            preserving_output: true,
        }),
        "the child is told a grandchild under the bare floor cannot take the drop either, but one with a \
         return sanitizer can, and which floor its parent could declare instead"
    );

    // Under a sanitizer that raises trust, the trust dimension is unbound: the child may
    // descend there, because the return climbs back through the sanitizer.
    let parent = vec![opened(&e)];
    let lifted = ReturnPolicy::Crossing(crate::fact::CrossingReturn {
        sanitizer: named("redactor"),
        ..floor_crossing(&e, &parent)
    });
    let log = [parent.clone(), spawn_family_at(&e, &parent, &child, lifted)].concat();
    let blocked = e
        .handle(
            &viewing(&e, &log),
            batch_on(&child, "read", Vec::new(), vec![raw(&read)], None),
        )
        .expect("a narrowing read blocks");
    let ([], [block]) = answered(&blocked) else {
        panic!("the read blocks, got {:?}", answered(&blocked))
    };
    assert!(
        block
            .block
            .plans
            .iter()
            .filter_map(crate::plan::RemedyPlan::executable)
            .any(|plan| plan.narrowing().is_some() && plan.sanitizer().is_none()),
        "the acceptance is offered again"
    );
    assert_eq!(
        block.block.fork_advice,
        Some(crate::plan::ForkAdvice::Narrowing {
            standing: crate::plan::FloorStanding::Within,
            sanitized_return: true,
            preserving_output: true,
        }),
        "a drop the floor permits is to be accepted here, not delegated again, unless the offered output \
         sanitizer keeps this trajectory's label"
    );
    let internal = call("read_internal", json!({ "who": "someone" }));
    let blocked = e
        .handle(
            &viewing(&e, &log),
            batch_on(&child, "read-internal", Vec::new(), vec![raw(&internal)], None),
        )
        .expect("a narrowing read blocks");
    let ([], [block]) = answered(&blocked) else {
        panic!("the read blocks, got {:?}", answered(&blocked))
    };
    assert!(
        block
            .block
            .plans
            .iter()
            .all(|plan| plan.executable().is_none_or(|plan| plan.narrowing().is_none())),
        "the audience dimension stays bound: no plan accepts the drop to internal"
    );
    assert_eq!(
        block.block.fork_advice,
        Some(crate::plan::ForkAdvice::Narrowing {
            standing: crate::plan::FloorStanding::Below {
                redeclare: Some(Label::new(TRUSTED, Audience::restricted([ReaderId::new("insider")]))),
            },
            sanitized_return: false,
            preserving_output: false,
        }),
        "a trust-raising sanitizer lifts no audience drop, so no sanitized delegation is advised; a floor \
         at the narrowed audience would hold"
    );
}

#[test]
fn a_void_child_accepts_any_narrowing_and_ends_only_with_an_empty_stop() {
    let e = open_engine(returning_registry(vec![]));
    let child = TrajectoryId::new("child");
    let parent = vec![opened(&e)];
    let log = [parent.clone(), spawn_family_at(&e, &parent, &child, ReturnPolicy::Void)].concat();
    let read = call("read_suspicious", json!({ "who": "someone" }));
    let blocked = e
        .handle(
            &viewing(&e, &log),
            batch_on(&child, "read", Vec::new(), vec![raw(&read)], None),
        )
        .expect("a narrowing read blocks");
    let ([], [block]) = answered(&blocked) else {
        panic!("the read blocks, got {:?}", answered(&blocked))
    };
    assert!(
        block
            .block
            .plans
            .iter()
            .filter_map(crate::plan::RemedyPlan::executable)
            .any(|plan| plan.narrowing().is_some()),
        "no floor bounds a child whose parent takes no return, so the drop is offered"
    );
    let log = [log, appended_facts(blocked)].concat();
    let parent_label = viewing(&e, &log)
        .views(&traj())
        .expect("the parent is opened")
        .current_label();

    assert_eq!(
        e.handle(
            &viewing(&e, &log),
            child_report(
                &log,
                &child,
                ChildSubmission::Value {
                    body: ValueBody::new("Done.")
                }
            )
        )
        .map(|_| ()),
        Err(TransitionError::ReturnVoid)
    );
    let ended = e
        .handle(&viewing(&e, &log), child_report(&log, &child, ChildSubmission::Void))
        .expect("an empty stop ends the child");
    assert!(matches!(ended.follow_up, FollowUp::Child(ChildFollowUp::Ended)));
    let log = [log, appended_facts(ended)].concat();
    assert_eq!(e.validate_replay(&log), Ok(()));
    assert_eq!(
        viewing(&e, &log)
            .views(&traj())
            .expect("the parent is opened")
            .current_label(),
        parent_label
    );
}

#[test]
fn a_crossing_recorded_under_a_void_fork_does_not_replay() {
    let e = open_engine(returning_registry(vec![]));
    let child = TrajectoryId::new("child");
    let parent = vec![opened(&e)];
    let floored = spawn_family(&e, &child);
    let crossing = crossed_report(&e, &floored, &child, "Done.");
    let void = [parent.clone(), spawn_family_at(&e, &parent, &child, ReturnPolicy::Void)].concat();
    assert_eq!(
        e.validate_replay(&[void, crossing].concat()),
        Err(TransitionRefusal::ReturnVoid)
    );
}

#[test]
fn a_void_declaration_answers_only_the_void_plan() {
    let e = open_engine(returning_registry(vec![]));
    let log = vec![opened(&e)];
    let blocked = e
        .handle(
            &viewing(&e, &log),
            spawn_batch("marked", Some(crate::transition::SpawnMark::at(0))),
        )
        .expect("a marked spawn blocks");
    let log = [log, appended_facts(blocked)].concat();
    let offer_for = |route: crate::fact::ReturnRoute| {
        opened_offers(&log)
            .into_iter()
            .find_map(|(offer, plan)| (plan.return_step() == Some(&route)).then_some(offer))
            .expect("the declaration is offered")
    };
    let execute = |offer, return_policy| {
        e.handle(
            &viewing(&e, &log),
            EngineEvent::ExecuteOffer(OfferExecution {
                occurrence: None,
                initiator: appa_runtime_api::Initiator::Agent,
                trajectory: traj(),
                offer,
                outcome: OfferOutcome::Approved(Vec::new()),
                return_policy: Some(return_policy),
                offer_nonce: nonce(),
                audience: crate::audience::AudienceEvidence::default(),
            }),
        )
        .map(|_| ())
    };
    let mismatch = Err(crate::transition::TransitionError::ReturnPolicy(
        plan::ReturnPolicyRefusal::RouteMismatch,
    ));
    assert_eq!(
        execute(offer_for(crate::fact::ReturnRoute::Void), floor_policy(&e, &log)),
        mismatch
    );
    assert_eq!(
        execute(offer_for(crate::fact::ReturnRoute::Raw), ReturnPolicy::Void),
        mismatch
    );
    assert!(execute(offer_for(crate::fact::ReturnRoute::Void), ReturnPolicy::Void).is_ok());
}

#[test]
fn a_child_boxed_by_its_floor_with_no_return_sanitizer_is_told_not_to_delegate() {
    let e = open_engine(returning_registry(vec![]));
    let child = TrajectoryId::new("child");
    let log = spawn_family(&e, &child);
    let read = call("read_suspicious", json!({ "who": "someone" }));
    let blocked = e
        .handle(
            &viewing(&e, &log),
            batch_on(&child, "read", Vec::new(), vec![raw(&read)], None),
        )
        .expect("a narrowing read blocks");
    let ([], [block]) = answered(&blocked) else {
        panic!("the read blocks, got {:?}", answered(&blocked))
    };
    assert!(block.block.plans.is_empty(), "nothing lifts a drop below the floor");
    assert_eq!(
        block.block.fork_advice,
        Some(crate::plan::ForkAdvice::Narrowing {
            standing: crate::plan::FloorStanding::Below {
                redeclare: Some(Label::new(SUSPICIOUS, Audience::public())),
            },
            sanitized_return: false,
            preserving_output: false,
        }),
        "with no return sanitizer registered, no grandchild can take the drop either"
    );

    // A grandchild's parent stands under its own floor, which refuses the lower declaration:
    // there is no floor to name.
    let grandchild = TrajectoryId::new("grandchild");
    let log = [
        log.clone(),
        spawn_family_marked(
            &e,
            &log,
            &child,
            &grandchild,
            floor_policy(&e, &log),
            crate::transition::SpawnMark::at(0),
        ),
    ]
    .concat();
    let blocked = e
        .handle(
            &viewing(&e, &log),
            batch_on(&grandchild, "read", Vec::new(), vec![raw(&read)], None),
        )
        .expect("a narrowing read blocks");
    let ([], [block]) = answered(&blocked) else {
        panic!("the read blocks, got {:?}", answered(&blocked))
    };
    assert_eq!(
        block.block.fork_advice,
        Some(crate::plan::ForkAdvice::Narrowing {
            standing: crate::plan::FloorStanding::Below { redeclare: None },
            sanitized_return: false,
            preserving_output: false,
        }),
        "the child's own floor refuses a lower declaration, so none is advised"
    );
}

#[test]
fn a_return_sanitizer_that_does_not_admit_the_narrowed_value_is_no_sanitized_route() {
    let closed_to_suspicious = crate::authority::Sanitizer {
        transition: crate::authority::DeclaredTransition::Trust {
            from_floor: TRUSTED,
            to: TRUSTED,
        },
        ..lifting_sanitizer("trusted-only")
    };
    let e = open_engine(returning_registry(vec![closed_to_suspicious]));
    let log = vec![opened(&e)];
    let read = call("read_suspicious", json!({ "who": "someone" }));
    let blocked = e
        .handle(
            &viewing(&e, &log),
            batch_on(&traj(), "read", Vec::new(), vec![raw(&read)], None),
        )
        .expect("a narrowing read blocks");
    let ([], [block]) = answered(&blocked) else {
        panic!("the read blocks, got {:?}", answered(&blocked))
    };
    assert_eq!(
        block.block.fork_advice,
        Some(crate::plan::ForkAdvice::Narrowing {
            standing: crate::plan::FloorStanding::Unbound,
            sanitized_return: false,
            preserving_output: false,
        }),
        "a sanitizer whose `from` the suspicious value fails would refuse the child's return"
    );

    let e = open_engine(returning_registry(vec![lifting_sanitizer("redactor")]));
    let log = vec![opened(&e)];
    let blocked = e
        .handle(
            &viewing(&e, &log),
            batch_on(&traj(), "read", Vec::new(), vec![raw(&read)], None),
        )
        .expect("a narrowing read blocks");
    let ([], [block]) = answered(&blocked) else {
        panic!("the read blocks, got {:?}", answered(&blocked))
    };
    assert_eq!(
        block.block.fork_advice,
        Some(crate::plan::ForkAdvice::Narrowing {
            standing: crate::plan::FloorStanding::Unbound,
            sanitized_return: true,
            preserving_output: true,
        }),
        "a sanitizer admitting the suspicious value and raising it back to trusted is the sanitized route, \
         and offered on the read's output it keeps this trajectory's label"
    );
}

#[test]
fn an_output_sanitizer_that_leaves_a_narrowing_does_not_preserve_the_label() {
    let e = open_engine(returning_registry(vec![lifting_sanitizer("redactor")]));
    let log = vec![opened(&e)];
    let read = call("read_suspicious_internal", json!({ "who": "someone" }));
    let blocked = e
        .handle(
            &viewing(&e, &log),
            batch_on(&traj(), "read", Vec::new(), vec![raw(&read)], None),
        )
        .expect("a narrowing read blocks");
    let ([], [block]) = answered(&blocked) else {
        panic!("the read blocks, got {:?}", answered(&blocked))
    };
    assert!(
        block
            .block
            .plans
            .iter()
            .filter_map(crate::plan::RemedyPlan::executable)
            .any(|plan| plan.sanitizer().is_some()),
        "the trust-lifting sanitizer is offered on the read's output"
    );
    assert!(
        matches!(
            block.block.fork_advice,
            Some(crate::plan::ForkAdvice::Narrowing {
                preserving_output: false,
                ..
            })
        ),
        "the offer still narrows the audience, so it keeps no label: {:?}",
        block.block.fork_advice
    );
}

#[test]
fn the_lowest_declarable_return_trust_is_the_own_floors_unless_its_sanitizer_raises_trust() {
    let e = open_engine(returning_registry(vec![lifting_sanitizer("redactor")]));
    let root_log = vec![opened(&e)];
    assert_eq!(
        e.lowest_return_trust(&viewing(&e, &root_log).views(&traj()).expect("the root is opened")),
        SUSPICIOUS,
        "a root is bound by no floor"
    );

    let bare = TrajectoryId::new("bare");
    let log = [root_log.clone(), forked_child(&e, &root_log, &bare)].concat();
    assert_eq!(
        e.lowest_return_trust(&viewing(&e, &log).views(&bare).expect("the child is opened")),
        TRUSTED,
        "under the bare floor the child declares nothing below its parent's trust"
    );

    let lifted = TrajectoryId::new("lifted");
    let policy = ReturnPolicy::Crossing(crate::fact::CrossingReturn {
        sanitizer: named("redactor"),
        ..floor_crossing(&e, &root_log)
    });
    let log = [root_log.clone(), spawn_family_at(&e, &root_log, &lifted, policy)].concat();
    assert_eq!(
        e.lowest_return_trust(&viewing(&e, &log).views(&lifted).expect("the child is opened")),
        SUSPICIOUS,
        "a trust-raising return sanitizer leaves the trust dimension unbound"
    );
}

#[test]
fn a_raw_return_crosses_at_the_fold_and_the_child_may_return_again() {
    let e = open_engine(returning_registry(vec![]));
    let child = TrajectoryId::new("child");
    let log = spawn_family(&e, &child);

    let first = e
        .handle(&viewing(&e, &log), report_with(&log, &child, "done", vec![]))
        .expect("a return at the fold crosses");
    assert_eq!(
        first.follow_up,
        FollowUp::Child(ChildFollowUp::Merged {
            admitted: ValueBody::new("done")
        })
    );
    let facts = appended_facts(first);
    assert!(matches!(
        declared_records(&facts),
        [
            Fact::ChildReturn {
                derivation: ReturnDerivation::Raw,
                ..
            },
            Fact::ValueAdmitted { .. },
            Fact::Boundary {
                kind: crate::fact::BoundaryKind::Merge { .. },
                ..
            }
        ]
    ));
    let log = [log, facts].concat();
    assert_eq!(e.validate_replay(&log), Ok(()));
    let views = viewing(&e, &log);
    let root = traj();
    let parent = views.views(&root).expect("the parent is opened");
    assert!(!parent.has_ended(&child), "a crossing ends nothing");
    assert_eq!(parent.returns_by(&child), 1);

    let replay = e
        .handle(&viewing(&e, &log), report_with(&log, &child, "done", vec![]))
        .expect("a repeat of the latest crossing answers from the record");
    assert_eq!(replay.append, None);
    assert_eq!(
        replay.follow_up,
        FollowUp::Child(ChildFollowUp::Merged {
            admitted: ValueBody::new("done")
        })
    );

    let second = e
        .handle(&viewing(&e, &log), report_with(&log, &child, "more", vec![]))
        .expect("a later return crosses at the next occurrence");
    assert!(matches!(
        second.follow_up,
        FollowUp::Child(ChildFollowUp::Merged { .. })
    ));
    let log = [log, appended_facts(second)].concat();
    assert_eq!(e.validate_replay(&log), Ok(()));
    assert_eq!(
        child_returns(&log, &child)
            .iter()
            .map(|value| value.body.text().expect("inline").to_string())
            .collect::<Vec<_>>(),
        vec!["done", "more"]
    );

    let ended = e
        .handle(&viewing(&e, &log), child_report(&log, &child, ChildSubmission::Void))
        .expect("a void return ends the branch");
    assert_eq!(ended.follow_up, FollowUp::Child(ChildFollowUp::Ended));
    let log = [log, appended_facts(ended)].concat();
    assert_eq!(e.validate_replay(&log), Ok(()));
    assert_eq!(
        e.handle(&viewing(&e, &log), report_with(&log, &child, "late", vec![])),
        Err(crate::transition::TransitionError::BranchEnded)
    );
    assert_eq!(
        e.handle(&viewing(&e, &log), child_report(&log, &child, ChildSubmission::Void)),
        Err(crate::transition::TransitionError::BranchEnded)
    );
}

#[test]
fn a_fan_out_spawn_is_offered_every_return_route_but_the_attestation() {
    use crate::fact::ReturnRoute;
    let e = open_engine(returning_registry(vec![
        lifting_sanitizer("attest-schema"),
        lifting_sanitizer("scrub"),
    ]));
    let log = vec![opened(&e)];
    let routes = |mark| {
        let blocked = e
            .handle(&viewing(&e, &log), spawn_batch("marked", Some(mark)))
            .expect("a marked spawn blocks");
        return_steps(&appended_facts(blocked))
    };
    let sanitized = |name: &str| ReturnRoute::Sanitized(SanitizerName::new(name));
    assert_eq!(
        routes(crate::transition::SpawnMark::at(0)),
        vec![
            ReturnRoute::Raw,
            sanitized("attest-schema"),
            sanitized("scrub"),
            ReturnRoute::Void
        ]
    );
    assert_eq!(
        routes(crate::transition::SpawnMark::fan_out(0)),
        vec![ReturnRoute::Raw, sanitized("scrub"), ReturnRoute::Void]
    );
}

#[test]
fn the_attestation_is_offered_only_where_the_parent_covers_its_rank() {
    use crate::fact::ReturnRoute;
    let e = open_engine(returning_registry(vec![lifting_sanitizer("attest-schema")]));
    let attest = ReturnRoute::Sanitized(SanitizerName::new(SanitizerName::ATTEST_SCHEMA));
    let routes = |log: &[Fact]| {
        let view = viewing(&e, log);
        let blocked = e
            .handle(&view, spawn_batch("marked", Some(crate::transition::SpawnMark::at(0))))
            .expect("a marked spawn blocks");
        let offered = return_steps(&appended_facts(blocked));
        assert_eq!(e.return_routes_ahead(&view.views(&traj()).unwrap()), offered);
        offered
    };
    let mut log = vec![opened(&e)];
    assert!(
        routes(&log).contains(&attest),
        "a trusted parent is offered the attestation"
    );

    // A suspicious parent cannot attest a return up to trusted: the declaration would be
    // refused, so the route is not offered.
    reads(&e, &mut log, &traj(), "read_suspicious");
    assert_eq!(
        viewing(&e, &log)
            .views(&traj())
            .expect("the parent is opened")
            .current_label()
            .trust,
        SUSPICIOUS
    );
    let offered = routes(&log);
    assert!(!offered.contains(&attest), "offered {offered:?}");
    assert!(offered.contains(&ReturnRoute::Raw));
}

#[test]
fn the_reserved_route_is_declared_only_with_its_shape() {
    let e = open_engine(returning_registry(vec![lifting_sanitizer("attest-schema")]));
    let log = vec![opened(&e)];
    let blocked = e
        .handle(
            &viewing(&e, &log),
            spawn_batch("marked", Some(crate::transition::SpawnMark::at(0))),
        )
        .expect("a marked spawn blocks");
    let log = [log, appended_facts(blocked)].concat();
    let attest = SanitizerName::new(SanitizerName::ATTEST_SCHEMA);
    let offer = opened_offers(&log)
        .into_iter()
        .find_map(|(offer, plan)| {
            (plan.return_step() == Some(&crate::fact::ReturnRoute::Sanitized(attest.clone()))).then_some(offer)
        })
        .expect("the attestation is offered");
    let execute = |sanitizer| {
        e.handle(
            &viewing(&e, &log),
            EngineEvent::ExecuteOffer(OfferExecution {
                occurrence: None,
                initiator: appa_runtime_api::Initiator::Agent,
                trajectory: traj(),
                offer,
                outcome: OfferOutcome::Approved(Vec::new()),
                return_policy: Some(ReturnPolicy::Crossing(crate::fact::CrossingReturn {
                    sanitizer,
                    ..floor_crossing(&e, &log)
                })),
                offer_nonce: nonce(),
                audience: crate::audience::AudienceEvidence::default(),
            }),
        )
    };

    assert!(matches!(
        execute(named("attest-schema")),
        Err(crate::transition::TransitionError::ReturnPolicy(
            plan::ReturnPolicyRefusal::RouteMismatch
        ))
    ));
    assert!(execute(Some(ReturnSanitizer::Attest(attest_shape()))).is_ok());
}

#[test]
fn an_attested_return_crosses_in_canonical_form_at_the_raised_rank() {
    let e = open_engine(returning_registry(vec![lifting_sanitizer("attest-schema")]));
    let child = TrajectoryId::new("child");
    let parent = vec![opened(&e)];
    let policy = ReturnPolicy::Crossing(crate::fact::CrossingReturn {
        sanitizer: Some(ReturnSanitizer::Attest(attest_shape())),
        ..floor_crossing(&e, &parent)
    });
    let mut log = [parent.clone(), spawn_family_at(&e, &parent, &child, policy)].concat();
    assert_eq!(e.validate_replay(&log), Ok(()));
    // The attestation raises trust, so the child may descend there.
    reads(&e, &mut log, &child, "read_suspicious");
    assert_eq!(
        viewing(&e, &log)
            .views(&child)
            .expect("the child is opened")
            .current_label()
            .trust,
        SUSPICIOUS
    );

    assert!(matches!(
        e.handle(&viewing(&e, &log), report_with(&log, &child, "free text", vec![])),
        Err(crate::transition::TransitionError::ReturnShapeMismatch(_))
    ));
    assert!(matches!(
        e.handle(
            &viewing(&e, &log),
            report_with(&log, &child, r#"{"verdict":"allow","confidence":101}"#, vec![])
        ),
        Err(crate::transition::TransitionError::ReturnShapeMismatch(_))
    ));

    let canonical = ValueBody::new(r#"{"confidence":97,"verdict":"allow"}"#);
    let merged = e
        .handle(
            &viewing(&e, &log),
            report_with(&log, &child, "{ \"verdict\": \"allow\",  \"confidence\": 97 }", vec![]),
        )
        .expect("a conforming submission crosses");
    assert_eq!(
        merged.follow_up,
        FollowUp::Child(ChildFollowUp::Merged {
            admitted: canonical.clone()
        })
    );
    let facts = appended_facts(merged);
    assert!(matches!(
        &declared_records(&facts)[0],
        Fact::ChildReturn {
            value,
            derivation: ReturnDerivation::Sanitized { sanitizer, .. },
            ..
        } if value.body == canonical && value.label.trust == TRUSTED && sanitizer.is_attest_schema()
    ));
    let log = [log, facts].concat();
    assert_eq!(e.validate_replay(&log), Ok(()));

    let replay = e
        .handle(
            &viewing(&e, &log),
            report_with(&log, &child, r#"{"verdict": "allow", "confidence": 97}"#, vec![]),
        )
        .expect("a repeat of the crossing answers from the record");
    assert_eq!(replay.append, None);
    assert_eq!(
        replay.follow_up,
        FollowUp::Child(ChildFollowUp::Merged { admitted: canonical })
    );
}

#[test]
fn a_named_sanitizer_stages_its_derivation_until_the_child_echoes_it() {
    let e = open_engine(returning_registry(vec![lifting_sanitizer("redactor")]));
    let child = TrajectoryId::new("child");
    let parent = vec![opened(&e)];
    let policy = ReturnPolicy::Crossing(crate::fact::CrossingReturn {
        sanitizer: named("redactor"),
        ..floor_crossing(&e, &parent)
    });
    let mut log = [parent.clone(), spawn_family_at(&e, &parent, &child, policy)].concat();
    reads(&e, &mut log, &child, "read_suspicious");

    let asked = e
        .handle(&viewing(&e, &log), report_with(&log, &child, "raw", vec![]))
        .expect("an underived submission asks for the derivation");
    assert_eq!(asked.append, None);
    assert!(matches!(
        asked.follow_up,
        FollowUp::Child(ChildFollowUp::Resolve(EvidenceRequest::Sanitizer { ref sanitizer, ref body, .. }))
            if sanitizer.as_str() == "redactor" && body == &ValueBody::new("raw")
    ));

    let staged = e
        .handle(
            &viewing(&e, &log),
            report_with(&log, &child, "raw", derived_by("redactor", "raw", "clean")),
        )
        .expect("the derivation stages");
    assert_eq!(
        staged.follow_up,
        FollowUp::Child(ChildFollowUp::Staged {
            derived: ValueBody::new("clean")
        })
    );
    let facts = appended_facts(staged);
    assert!(facts.iter().any(|fact| matches!(
        fact,
        Fact::CandidateDerived {
            subject: crate::basis::SubjectKey::Return(_),
            derived: DerivedCandidate::Return { value, .. },
            ..
        } if value.body == ValueBody::new("clean") && value.label.trust == TRUSTED
    )));
    assert!(
        !facts.iter().any(|fact| matches!(fact, Fact::ChildReturn { .. })),
        "a derivation the child has not echoed crosses nothing"
    );
    let log = [log, facts].concat();
    assert_eq!(e.validate_replay(&log), Ok(()));
    assert!(child_returns(&log, &child).is_empty(), "nothing crossed yet");

    let other = e
        .handle(&viewing(&e, &log), report_with(&log, &child, "raw again", vec![]))
        .expect("a different stop is answered with the standing derivation");
    assert_eq!(other.append, None);
    assert_eq!(
        other.follow_up,
        FollowUp::Child(ChildFollowUp::Staged {
            derived: ValueBody::new("clean")
        })
    );

    let echoed = e
        .handle(&viewing(&e, &log), report_with(&log, &child, "clean", vec![]))
        .expect("the echo crosses the derivation");
    assert_eq!(
        echoed.follow_up,
        FollowUp::Child(ChildFollowUp::Merged {
            admitted: ValueBody::new("clean")
        })
    );
    let facts = appended_facts(echoed);
    assert!(matches!(
        &declared_records(&facts)[0],
        Fact::ChildReturn {
            value,
            derivation: ReturnDerivation::Sanitized { sanitizer, raw_digest, .. },
            ..
        } if value.body == ValueBody::new("clean")
            && value.label.trust == TRUSTED
            && sanitizer.as_str() == "redactor"
            && *raw_digest == RawResultDigest::of(b"raw")
    ));
    let log = [log, facts].concat();
    assert_eq!(e.validate_replay(&log), Ok(()));

    // A derivation equal to its submission needs no echo.
    let unchanged = e
        .handle(
            &viewing(&e, &log),
            report_with(&log, &child, "fine", derived_by("redactor", "fine", "fine")),
        )
        .expect("an unchanged derivation crosses at once");
    assert_eq!(
        unchanged.follow_up,
        FollowUp::Child(ChildFollowUp::Merged {
            admitted: ValueBody::new("fine")
        })
    );
    let log = [log, appended_facts(unchanged)].concat();
    assert_eq!(e.validate_replay(&log), Ok(()));
    assert_eq!(
        viewing(&e, &log)
            .views(&traj())
            .expect("the parent is opened")
            .returns_by(&child),
        2
    );
}

#[test]
fn a_return_after_a_resume_is_a_new_crossing_even_when_its_bytes_repeat() {
    let e = open_engine(returning_registry(vec![]));
    let child = TrajectoryId::new("child");
    let log = spawn_family(&e, &child);
    let first = e
        .handle(&viewing(&e, &log), report_with(&log, &child, "done", vec![]))
        .expect("the first return crosses");
    let log = [log, appended_facts(first)].concat();
    let fork = fork_in(&log, &child);
    let resumed = e
        .handle(
            &viewing(&e, &log),
            EngineEvent::BindFork(crate::transition::ForkBinding {
                fork,
                child: child.clone(),
            }),
        )
        .expect("the same pair binds again as a resume");
    let log = [log, appended_facts(resumed)].concat();

    let again = e
        .handle(&viewing(&e, &log), report_with(&log, &child, "done", vec![]))
        .expect("the resumed child's return crosses");
    let facts = appended_facts(again);
    assert!(
        matches!(
            declared_records(&facts),
            [
                Fact::ChildReturn { .. },
                Fact::ValueAdmitted { .. },
                Fact::Boundary {
                    kind: crate::fact::BoundaryKind::Merge { .. },
                    ..
                }
            ]
        ),
        "a return after a resume is no replay: {facts:?}"
    );
    let log = [log, facts].concat();
    assert_eq!(e.validate_replay(&log), Ok(()));
    let views = viewing(&e, &log);
    assert_eq!(
        views.views(&traj()).expect("the parent is opened").returns_by(&child),
        2
    );
}

#[test]
fn a_resume_folds_the_parents_label_into_the_child_and_drops_its_staged_derivation() {
    let e = open_engine(returning_registry(vec![lifting_sanitizer("redactor")]));
    let child = TrajectoryId::new("child");
    let parent = vec![opened(&e)];
    let policy = ReturnPolicy::Crossing(crate::fact::CrossingReturn {
        sanitizer: named("redactor"),
        ..floor_crossing(&e, &parent)
    });
    let mut log = [parent.clone(), spawn_family_at(&e, &parent, &child, policy)].concat();
    let staged = e
        .handle(
            &viewing(&e, &log),
            report_with(&log, &child, "raw", derived_by("redactor", "raw", "clean")),
        )
        .expect("the derivation stages");
    log.extend(appended_facts(staged));

    // The parent narrows itself after the spawn, then addresses the child again.
    reads(&e, &mut log, &traj(), "read_internal");
    let internal = Audience::restricted([ReaderId::new("insider")]);
    let fork = fork_in(&log, &child);
    let resumed = e
        .handle(
            &viewing(&e, &log),
            EngineEvent::BindFork(crate::transition::ForkBinding {
                fork: fork.clone(),
                child: child.clone(),
            }),
        )
        .expect("the same pair binds again as a resume");
    assert_eq!(resumed.follow_up, FollowUp::Fork { child: child.clone() });
    let facts = appended_facts(resumed);
    assert!(matches!(
        facts.last(),
        Some(Fact::Boundary {
            kind: crate::fact::BoundaryKind::Resume { seed },
            ..
        }) if seed.audience == internal
    ));
    let log = [log, facts].concat();
    assert_eq!(e.validate_replay(&log), Ok(()));
    assert_eq!(
        viewing(&e, &log)
            .views(&child)
            .expect("the child is opened")
            .current_label()
            .audience,
        internal,
        "the parent's label as it stands now flows into the child"
    );

    let echoed = e
        .handle(&viewing(&e, &log), report_with(&log, &child, "clean", vec![]))
        .expect("the old derivation no longer stands");
    assert_eq!(echoed.append, None);
    assert!(matches!(
        echoed.follow_up,
        FollowUp::Child(ChildFollowUp::Resolve(EvidenceRequest::Sanitizer { .. }))
    ));

    assert_eq!(
        e.handle(
            &viewing(&e, &log),
            EngineEvent::BindFork(crate::transition::ForkBinding {
                fork,
                child: TrajectoryId::new("stranger"),
            }),
        ),
        Err(crate::transition::TransitionError::UnbindableFork)
    );
}

/// A child blocked on `get_ticket`, its parent then lowered below the tool's trust floor by a
/// read, and the child resumed.
fn resumed_under_a_narrowed_parent(approve_first: bool) -> (Engine, Vec<Fact>, TrajectoryId, crate::value::OfferId) {
    let mut cfg = returning_registry(vec![]);
    cfg.tools.push(crate::contract::ToolDeclaration::Declared(crm_tool()));
    let e = open_engine(cfg);
    let child = TrajectoryId::new("child");
    let parent = vec![opened(&e)];
    let mut policy = floor_crossing(&e, &parent);
    policy.floor.audience = Audience::restricted([ReaderId::new("insider")]);
    let mut log = [
        parent.clone(),
        spawn_family_at(&e, &parent, &child, ReturnPolicy::Crossing(policy)),
    ]
    .concat();
    let blocked = e
        .handle(
            &viewing(&e, &log),
            batch_on(
                &child,
                "c1",
                Vec::new(),
                vec![raw(&call("get_ticket", json!({})))],
                None,
            ),
        )
        .expect("the child's batch decides");
    let facts = appended_facts(blocked);
    let offer = opened_offers(&facts)[0].0;
    log.extend(facts);
    if approve_first {
        let approved =
            executed_by(&e, &log, &child, offer).expect("the offer executes under the label it was opened on");
        log.extend(appended_facts(approved));
    }

    reads(&e, &mut log, &traj(), "read_suspicious");
    let resumed = e
        .handle(
            &viewing(&e, &log),
            EngineEvent::BindFork(crate::transition::ForkBinding {
                fork: fork_in(&log, &child),
                child: child.clone(),
            }),
        )
        .expect("the same pair binds again as a resume");
    log.extend(appended_facts(resumed));
    assert_eq!(e.validate_replay(&log), Ok(()));
    (e, log, child, offer)
}

fn executed_by(
    e: &Engine,
    log: &[Fact],
    trajectory: &TrajectoryId,
    offer: crate::value::OfferId,
) -> Result<EngineDecision, TransitionError> {
    e.handle(
        &viewing(e, log),
        EngineEvent::ExecuteOffer(OfferExecution {
            occurrence: None,
            initiator: appa_runtime_api::Initiator::Agent,
            trajectory: trajectory.clone(),
            offer,
            outcome: OfferOutcome::Approved(Vec::new()),
            return_policy: None,
            offer_nonce: crate::value::OfferNonce::new([11u8; 32]),
            audience: crate::audience::AudienceEvidence::default(),
        }),
    )
}

#[test]
fn a_resume_that_moves_the_childs_label_ends_the_offers_opened_under_the_old_one() {
    let (e, log, child, offer) = resumed_under_a_narrowed_parent(false);
    assert_eq!(
        executed_by(&e, &log, &child, offer).map(|_| ()),
        Err(TransitionError::StaleOffer)
    );
}

#[test]
fn a_resume_that_moves_the_childs_label_ends_the_approvals_granted_under_the_old_one() {
    let (e, log, child, _) = resumed_under_a_narrowed_parent(true);
    let again = e
        .handle(
            &viewing(&e, &log),
            batch_on(
                &child,
                "c2",
                Vec::new(),
                vec![raw(&call("get_ticket", json!({})))],
                None,
            ),
        )
        .expect("the child's batch decides");
    assert!(
        matches!(answered(&again), ([], [_])),
        "the approval stood on the label the resume replaced"
    );
}

#[test]
fn a_child_stop_carries_its_parents_declared_floor_to_a_grandchild() {
    let e = open_engine(returning_registry(vec![]));
    let child = TrajectoryId::new("child");
    let log = spawn_family(&e, &child);
    let floor = floor_crossing(&e, &log).floor;
    let views = viewing(&e, &log);
    assert_eq!(
        e.return_policy_of(&views, &child),
        Some(ReturnPolicy::Crossing(floor_crossing(&e, &log)))
    );
    // The child spawning its own child may declare no floor below the one it stands under.
    let batch = EngineEvent::Proposals(ProposalBatch {
        occurrence: None,
        id: crate::transition::ProposalBatchId::new("grandchild"),
        trajectory: child.clone(),
        provider_results: Vec::new(),
        proposals: vec![raw(&call("spawn", json!({})))],
        spawn: Some(crate::transition::SpawnMark::at(0)),
        offer_nonce: nonce(),
        evidence: Vec::new(),
        audience: crate::audience::AudienceEvidence::default(),
    });
    let blocked = e.handle(&views, batch).expect("the child's marked spawn blocks");
    let facts = appended_facts(blocked);
    let (offer, _) = opened_offers(&facts)
        .into_iter()
        .find(|(_, plan)| plan.return_step() == Some(&crate::fact::ReturnRoute::Raw))
        .expect("the bare declaration is offered");
    let log = [log, facts].concat();
    let execute = |floor: Label| {
        e.handle(
            &viewing(&e, &log),
            EngineEvent::ExecuteOffer(OfferExecution {
                occurrence: None,
                initiator: appa_runtime_api::Initiator::Agent,
                trajectory: child.clone(),
                offer,
                outcome: OfferOutcome::Approved(Vec::new()),
                return_policy: Some(ReturnPolicy::Crossing(crate::fact::CrossingReturn {
                    floor,
                    sanitizer: None,
                })),
                offer_nonce: nonce(),
                audience: crate::audience::AudienceEvidence::default(),
            }),
        )
    };
    let below = execute(Label::new(SUSPICIOUS, floor.audience.clone()));
    assert!(
        matches!(
            below,
            Err(crate::transition::TransitionError::ReturnPolicy(
                plan::ReturnPolicyRefusal::FloorBelowOwn
            ))
        ),
        "got {below:?}"
    );
    assert!(execute(floor).is_ok());
}

/// `spawn` requires `partner` among its readers, which `officer` may approve, while the session
/// holds `insider`; `open_spawn` has no gap. The replay fixture was recorded under this engine.
pub(super) fn gapped_spawn_engine() -> Engine {
    let mut spawn = plain_tool("spawn");
    spawn.requires = Requires {
        label: LabelRequirements {
            trust_floor: None,
            audience: vec![AudienceRequirement::Includes(RecipientSpec::Static(
                DeclaredAudience::restricted([ReaderId::new("partner")]),
            ))],
        },
        ..Requires::default()
    };
    let mut cfg = returning_registry(vec![]);
    cfg.tools = declared(vec![spawn, plain_tool("open_spawn")]);
    cfg.authorities = vec![crate::authority::Authority {
        except: Vec::new(),
        name: AuthorityName::new("officer"),
        mandate: crate::authority::Mandate {
            reader_ceiling: Some(DeclaredAudience::literal(Audience::restricted([ReaderId::new(
                "partner",
            )]))),
            ..crate::authority::Mandate::default()
        },
        scope: crate::authority::Scope::default(),
        hint: None,
    }];
    open_engine_at(
        cfg,
        Label::new(SUSPICIOUS, Audience::restricted([ReaderId::new("insider")])),
    )
}

fn marked(id: &str, tool: &str) -> EngineEvent {
    EngineEvent::Proposals(ProposalBatch {
        occurrence: None,
        id: crate::transition::ProposalBatchId::new(id),
        trajectory: traj(),
        provider_results: Vec::new(),
        proposals: vec![raw(&call(tool, json!({})))],
        spawn: Some(crate::transition::SpawnMark::at(0)),
        offer_nonce: nonce(),
        evidence: Vec::new(),
        audience: crate::audience::AudienceEvidence::default(),
    })
}

/// Execute the bare declaration a marked spawn's block offered, at the parent's label.
fn declare_bare(
    e: &Engine,
    log: &[Fact],
    offered: &[(crate::value::OfferId, plan::ExecutableRemedyPlan)],
) -> Vec<Fact> {
    let (offer, _) = offered
        .iter()
        .find(|(_, plan)| plan.return_step() == Some(&crate::fact::ReturnRoute::Raw))
        .expect("the bare declaration is offered");
    appended_facts(
        execute_offer_declaring(
            e,
            log,
            *offer,
            OfferOutcome::Approved(Vec::new()),
            Some(floor_policy(e, log)),
        )
        .expect("the declaration is approved without a ruling"),
    )
}

pub(super) fn execute_offer_declaring(
    e: &Engine,
    log: &[Fact],
    offer: crate::value::OfferId,
    outcome: OfferOutcome,
    return_policy: Option<ReturnPolicy>,
) -> Result<EngineDecision, TransitionError> {
    e.handle(
        &viewing(e, log),
        EngineEvent::ExecuteOffer(OfferExecution {
            occurrence: None,
            initiator: appa_runtime_api::Initiator::Agent,
            trajectory: traj(),
            offer,
            outcome,
            return_policy,
            offer_nonce: nonce(),
            audience: crate::audience::AudienceEvidence::default(),
        }),
    )
}

/// Offers accepted before acceptances named who took them read with no initiator, and the log
/// writes back exactly as stored and replays.
#[test]
fn an_acceptance_stored_before_initiators_reads_with_none_and_writes_back_unchanged() {
    let stored = include_str!("fixtures/bundled-spawn-log.json");
    let log: Vec<Fact> = serde_json::from_str(stored).expect("a log recorded at the base commit decodes");
    let initiators: Vec<_> = log
        .iter()
        .filter_map(|fact| match fact {
            Fact::OfferAccepted { initiator, .. } => Some(*initiator),
            _ => None,
        })
        .collect();
    assert_eq!(initiators, vec![None, None]);
    assert_eq!(
        serde_json::to_value(&log).expect("the log serializes"),
        serde_json::from_str::<serde_json::Value>(stored).expect("the stored log is JSON"),
    );
    assert_eq!(gapped_spawn_engine().validate_replay(&log), Ok(()));
}

#[test]
fn a_log_the_bundled_planner_recorded_replays_and_continues() {
    let e = gapped_spawn_engine();
    let log: Vec<Fact> = serde_json::from_str(include_str!("fixtures/bundled-spawn-log.json"))
        .expect("a log recorded at the base commit decodes");
    let approvals: Vec<(usize, bool)> = log
        .iter()
        .filter_map(|fact| match fact {
            Fact::CallApproved {
                rulings, return_policy, ..
            } => Some((rulings.len(), return_policy.is_some())),
            _ => None,
        })
        .collect();
    assert_eq!(
        approvals,
        vec![(0, true), (1, true)],
        "the fixture releases one spawn by its declaration alone and one by a bundled ruling"
    );
    assert_eq!(e.validate_replay(&log), Ok(()), "the recorded log replays");

    let blocked = e
        .handle(&viewing(&e, &log), marked("after-upgrade", "spawn"))
        .expect("a later spawn decides on the replayed log");
    let offered = opened_offers(&appended_facts(blocked));
    assert!(
        !offered.is_empty() && offered.iter().all(|(_, plan)| plan.declares_only()),
        "a later block is planned without bundling: {offered:?}"
    );
}

#[test]
fn a_spawn_with_no_other_gap_declares_without_a_ruling_and_releases_on_retry() {
    let e = gapped_spawn_engine();
    let log = vec![opened(&e)];
    let blocked = appended_facts(e.handle(&viewing(&e, &log), marked("open-1", "open_spawn")).unwrap());
    let offered = opened_offers(&blocked);
    assert!(
        offered
            .iter()
            .all(|(_, plan)| plan.declares_only() && plan.required.is_empty()),
        "every plan is one declaration and names no authority: {offered:?}"
    );
    let log = [log, blocked].concat();
    let log = [log.clone(), declare_bare(&e, &log, &offered)].concat();
    let released = e.handle(&viewing(&e, &log), marked("open-2", "open_spawn")).unwrap();
    assert!(matches!(answered(&released), ([release], []) if release.fork.is_some()));
    let log = [log, appended_facts(released)].concat();
    assert_eq!(e.validate_replay(&log), Ok(()));
}

#[test]
fn a_gapped_spawn_declares_first_and_its_retry_asks_the_authority_for_the_gap_alone() {
    let e = gapped_spawn_engine();
    let log = vec![opened(&e)];
    let blocked = e.handle(&viewing(&e, &log), marked("gap-1", "spawn")).unwrap();
    let ([], [block]) = answered(&blocked) else {
        panic!("the spawn blocks alone, got {:?}", answered(&blocked))
    };
    assert!(matches!(
        block.block.raw.requirement_gaps.as_slice(),
        [Gap::Includes { .. }]
    ));
    let blocked = appended_facts(blocked);
    let offered = opened_offers(&blocked);
    assert!(
        !offered.is_empty()
            && offered
                .iter()
                .all(|(_, plan)| plan.declares_only() && plan.required.is_empty()),
        "the declaration is offered alone, with no authority: {offered:?}"
    );
    let log = [log, blocked].concat();
    let declared = declare_bare(&e, &log, &offered);
    assert!(declared.iter().any(|fact| matches!(
        fact,
        Fact::CallApproved { rulings, return_policy: Some(_), .. } if rulings.is_empty()
    )));
    let log = [log, declared].concat();

    let retried = e.handle(&viewing(&e, &log), marked("gap-2", "spawn")).unwrap();
    assert!(
        matches!(answered(&retried), ([], [_])),
        "the declaration alone does not cover the gap"
    );
    let retried = appended_facts(retried);
    let (offer, plan) = match opened_offers(&retried).as_slice() {
        [(offer, plan)] => (*offer, plan.clone()),
        other => panic!("the gap alone is planned, got {other:?}"),
    };
    assert_eq!(plan.required.len(), 1, "the gap's plan names its authority");
    assert_eq!(plan.return_step(), None, "the declaration already stands");
    let log = [log, retried].concat();
    let label = viewing(&e, &log).views(&traj()).unwrap().current_label();
    let approved = appended_facts(
        execute_offer_declaring(
            &e,
            &log,
            offer,
            OfferOutcome::Approved(evidence_for(offer, &plan, "spawn", label)),
            None,
        )
        .expect("the officer's ruling covers the gap"),
    );
    assert!(
        approved.iter().any(|fact| matches!(
            fact,
            Fact::CallApproved { rulings, return_policy, .. }
                if rulings.len() == 1 && *return_policy == Some(floor_policy(&e, &log))
        )),
        "the gap's approval carries the standing declaration"
    );
    let log = [log, approved].concat();
    let released = e.handle(&viewing(&e, &log), marked("gap-3", "spawn")).unwrap();
    assert!(matches!(answered(&released), ([release], []) if release.fork.is_some()));
    let released = appended_facts(released);
    assert!(released.iter().any(|fact| matches!(
        fact,
        Fact::ForkPrepared { return_policy, .. } if *return_policy == floor_policy(&e, &log)
    )));
    assert_eq!(e.validate_replay(&[log, released].concat()), Ok(()));
}

/// A spawn whose gap is `@team`'s readers, which an officer may admit, beside an unrelated
/// `note` and `seen`, which commits an effect.
fn team_gapped_config() -> RegistryConfig {
    let mut spawn = plain_tool("spawn");
    spawn.requires.label.audience = vec![AudienceRequirement::Includes(RecipientSpec::Static(group_audience(
        "team",
    )))];
    let mut cfg = returning_registry(vec![]);
    let mut seen = plain_tool("seen");
    seen.emits = EffectSet::new([EffectKind::new("k")]).unwrap();
    cfg.tools = declared(vec![spawn, plain_tool("note"), seen]);
    cfg.audience = slack_groups(&["team"]);
    cfg.authorities = vec![crate::authority::Authority {
        except: Vec::new(),
        name: AuthorityName::new("officer"),
        mandate: crate::authority::Mandate {
            reader_ceiling: Some(DeclaredAudience::literal(Audience::restricted([
                corp_reader("partner"),
                corp_reader("carol"),
            ]))),
            ..crate::authority::Mandate::default()
        },
        scope: crate::authority::Scope::default(),
        hint: None,
    }];
    cfg
}

fn team_starting_label() -> Label {
    Label::new(SUSPICIOUS, Audience::restricted([ReaderId::new("insider")]))
}

fn team_gapped_spawn_engine() -> Engine {
    open_engine_at(team_gapped_config(), team_starting_label())
}

fn marked_under(id: &str, audience: crate::audience::AudienceEvidence) -> EngineEvent {
    match marked(id, "spawn") {
        EngineEvent::Proposals(batch) => EngineEvent::Proposals(ProposalBatch { audience, ..batch }),
        _ => unreachable!("a marked spawn is a proposal batch"),
    }
}

fn team_answered(member: &str) -> crate::audience::AudienceEvidence {
    source_evidence(vec![user_group("team", vec![corp_reader(member)])])
}

/// A marked spawn declared bare while `@team` answered as partner.
fn declared_under_partner(e: &Engine) -> Vec<Fact> {
    let log = vec![opened(e)];
    let blocked = appended_facts(
        e.handle(&viewing(e, &log), marked_under("team-1", team_answered("partner")))
            .expect("the spawn decides under its answer"),
    );
    let offered = opened_offers(&blocked);
    let log = [log, blocked].concat();
    [log.clone(), declare_bare(e, &log, &offered)].concat()
}

/// The declaration approved first pinned `@team`. While it is current it frames the spawn's
/// remaining block: the retry, carrying `retry`, asks nothing fresh for `@team` and plans the
/// gap under the declaration's pins, so the gap's approval, spent with it, releases the spawn.
fn released_within_the_declarations_frame(retry: crate::audience::AudienceEvidence) {
    let e = team_gapped_spawn_engine();
    let log = declared_under_partner(&e);
    let retried = e
        .handle(&viewing(&e, &log), marked_under("team-2", retry))
        .expect("the retry is judged under the declaration's pins, asking nothing");
    let ([], [block]) = answered(&retried) else {
        panic!(
            "the declaration alone does not cover the gap, got {:?}",
            answered(&retried)
        )
    };
    assert_eq!(
        block.block.raw.requirement_gaps,
        [Gap::Includes {
            recipients: group_audience("team")
        }]
    );
    let retried = appended_facts(retried);
    let (offer, plan) = match opened_offers(&retried).as_slice() {
        [(offer, plan)] => (*offer, plan.clone()),
        other => panic!("the gap alone is planned, got {other:?}"),
    };
    assert_eq!(plan.return_step(), None, "the declaration already stands");
    let log = [log, retried].concat();
    let label = viewing(&e, &log).views(&traj()).unwrap().current_label();
    let approved = appended_facts(
        execute_offer_declaring(
            &e,
            &log,
            offer,
            OfferOutcome::Approved(evidence_for(offer, &plan, "spawn", label)),
            None,
        )
        .expect("the officer's ruling covers the gap"),
    );
    let log = [log, approved].concat();

    let position = log.len() as u64;
    let mut held = viewing(&e, &log);
    let released = e.handle(&held, marked("team-3", "spawn")).unwrap();
    assert!(matches!(answered(&released), ([release], []) if release.fork.is_some()));
    held.advance(released.append.as_ref().expect("the release appends"))
        .expect("the held view advances");
    let log = [log, appended_facts(released)].concat();
    assert_eq!(Ok(held), e.view(&traj(), log, position + 1));
}

/// The provider would now answer `@team` otherwise, but nothing asks it while the declaration
/// frames the spawn: the retry carries no answer. One that held a contradicting answer anyway,
/// which no ask produces, is refused rather than judged under two rosters.
#[test]
fn a_standing_declaration_plans_the_spawns_remaining_gap_without_asking_its_pinned_group() {
    released_within_the_declarations_frame(Default::default());
    let e = team_gapped_spawn_engine();
    let log = declared_under_partner(&e);
    assert!(matches!(
        e.handle(&viewing(&e, &log), marked_under("team-2", team_answered("carol"))),
        Err(TransitionError::ForeignEvidence(
            crate::audience::EvidenceRefusal::ContradictedPin { .. }
        ))
    ));
}

#[test]
fn a_standing_declaration_plans_the_spawns_remaining_gap_beside_an_agreeing_answer() {
    released_within_the_declarations_frame(team_answered("partner"));
}

/// A later revision that no longer routes the selector a gap offer pinned reads that record
/// without it: the key is open again, and the spawn, no longer needing `@team`, is left only its
/// return, on a repeat of its batch and in its recovery routes.
#[test]
fn a_recorded_frame_drops_the_pins_a_later_revision_no_longer_routes() {
    let first = team_gapped_spawn_engine();
    let log = declared_under_partner(&first);
    let retried = appended_facts(
        first
            .handle(&viewing(&first, &log), marked_under("team-2", Default::default()))
            .expect("the retry plans the gap under the declaration's pins"),
    );
    assert!(
        !opened_offers(&retried).is_empty(),
        "the gap offer records the declaration's roster"
    );
    let log = [log, retried].concat();

    let mut cfg = team_gapped_config();
    cfg.audience = Default::default();
    cfg.tools = declared(vec![plain_tool("spawn"), plain_tool("note")]);
    let second = open_engine_at(cfg, team_starting_label()).at(
        crate::profile::DeploymentName::new("default"),
        crate::profile::PolicyRevision::new(2),
    );
    let view = second
        .replay(
            &traj(),
            &[StampedBatch {
                revision: Some(crate::profile::PolicyRevision::FIRST),
                facts: &log,
            }],
            &[&first],
        )
        .expect("the log replays under the later revision");

    let repeated = second
        .handle(&view, marked_under("team-2", Default::default()))
        .expect("the repeat reads its record without the retired selector");
    assert!(repeated.append.is_none(), "the repeat asks nothing");
    assert!(
        matches!(answered(&repeated), ([], [blocked]) if blocked.block.raw.requirement_gaps.is_empty()),
        "only the return remains, no gap the retired selector answered"
    );
    let routes = second
        .recovery_routes(
            &view,
            &crate::basis::SubjectKey::Call {
                trajectory: traj(),
                batch: crate::transition::ProposalBatchId::new("team-2"),
                position: 0,
            },
            &Default::default(),
            crate::route::RouteDepth::ONE,
        )
        .expect("recovery reads the record without the retired selector");
    assert!(!routes.is_empty());
}

/// A repeat of the framed retry answers as the first run did: under the declaration's pins,
/// asking nothing, with the gap offer still pending.
#[test]
fn a_repeated_framed_retry_answers_with_its_pending_offer_and_asks_nothing() {
    let e = team_gapped_spawn_engine();
    let log = declared_under_partner(&e);
    let first = e
        .handle(&viewing(&e, &log), marked("team-2", "spawn"))
        .expect("the retry is judged under the declaration's pins");
    let offers = match answered(&first) {
        ([], [blocked]) => blocked.offers.clone(),
        other => panic!("the retry blocks, got {other:?}"),
    };
    assert!(!offers.is_empty());
    let log = [log, appended_facts(first)].concat();
    let repeated = e
        .handle(&viewing(&e, &log), marked("team-2", "spawn"))
        .expect("the repeat answers without asking");
    assert!(repeated.append.is_none());
    match answered(&repeated) {
        ([], [blocked]) => assert_eq!(blocked.offers, offers),
        other => panic!("the repeat answers with the block, got {other:?}"),
    }
}

/// A marked spawn cannot clear plainly, so beside a sibling it is refused without a plain check:
/// nothing asks for the group its declaration pins, the sibling releases on its own, and the
/// spawn's block is planned within the declaration's frame.
#[test]
fn a_declared_spawn_beside_a_sibling_asks_nothing_its_declaration_pins() {
    let e = team_gapped_spawn_engine();
    let log = declared_under_partner(&e);
    let pair = EngineEvent::Proposals(ProposalBatch {
        occurrence: None,
        id: crate::transition::ProposalBatchId::new("with-note"),
        trajectory: traj(),
        provider_results: Vec::new(),
        proposals: vec![raw(&call("spawn", json!({}))), raw(&call("note", json!({})))],
        spawn: Some(crate::transition::SpawnMark::at(0)),
        offer_nonce: nonce(),
        evidence: Vec::new(),
        audience: Default::default(),
    });
    let decided = e
        .handle(&viewing(&e, &log), pair)
        .expect("the pair decides without asking for the pinned group");
    let ([released], [blocked]) = answered(&decided) else {
        panic!("the note releases and the spawn blocks, got {:?}", answered(&decided))
    };
    assert_eq!(released.call.tool().as_str(), "note");
    assert!(!blocked.offers.is_empty(), "the spawn's gap is planned");
}

/// The team-gapped spawn where partner already reads: declared under `@team` as partner, it owes
/// nothing beyond its declaration.
fn team_covered_spawn_engine() -> Engine {
    open_engine_at(
        team_gapped_config(),
        Label::new(SUSPICIOUS, Audience::restricted([corp_reader("partner")])),
    )
}

/// `[marked spawn, note]` with no membership answers: composition spends nothing, so the
/// declaration frames the spawn but no offer is opened on it.
fn spawn_beside_note(id: &str, occurrence: Option<&str>) -> EngineEvent {
    EngineEvent::Proposals(ProposalBatch {
        occurrence: occurrence.map(crate::value::CallOccurrence::new),
        id: crate::transition::ProposalBatchId::new(id),
        trajectory: traj(),
        provider_results: Vec::new(),
        proposals: vec![raw(&call("spawn", json!({}))), raw(&call("note", json!({})))],
        spawn: Some(crate::transition::SpawnMark::at(0)),
        offer_nonce: nonce(),
        evidence: Vec::new(),
        audience: Default::default(),
    })
}

/// The covered spawn declared bare under partner, bound to `occurrence`.
fn covered_and_declared(e: &Engine, occurrence: Option<&str>) -> Vec<Fact> {
    let log = vec![opened(e)];
    let blocked = appended_facts(
        e.handle(
            &viewing(e, &log),
            marked_in("cover-1", occurrence, team_answered("partner")),
        )
        .expect("the spawn decides under its answer"),
    );
    let (offer, _) = opened_offers(&blocked)
        .into_iter()
        .find(|(_, plan)| plan.return_step() == Some(&crate::fact::ReturnRoute::Raw))
        .expect("the bare declaration is offered");
    let log = [log, blocked].concat();
    let declared = appended_facts(
        execute_in(
            e,
            &log,
            offer,
            OfferOutcome::Approved(Vec::new()),
            Some(floor_policy(e, &log)),
            occurrence,
        )
        .expect("the declaration is approved"),
    );
    [log, declared].concat()
}

/// A repeat reads the frame of the occurrence the decision recorded, not the one it carries:
/// beside `note` no offer records the frame, so the declaration bound to the recorded occurrence
/// answers `@team`, which the repeat, carrying none, never asks.
#[test]
fn a_repeat_is_framed_by_the_occurrence_its_decision_recorded() {
    let e = team_covered_spawn_engine();
    let log = covered_and_declared(&e, Some("turn-1"));
    let retried = e
        .handle(&viewing(&e, &log), spawn_beside_note("pair-1", Some("turn-1")))
        .expect("the retry is framed by the occurrence's declaration");
    let retried = appended_facts(retried);
    assert!(opened_offers(&retried).is_empty(), "no offer records the frame");
    let log = [log, retried].concat();
    e.handle(&viewing(&e, &log), spawn_beside_note("pair-1", None))
        .expect("the repeat is framed by the recorded occurrence, asking nothing");
}

/// Recovery routes for a framed position no offer records read the declaration that stands
/// for it, so they ask nothing it pins.
#[test]
fn recovery_routes_for_an_unsurfaced_framed_position_read_its_declaration() {
    let e = team_covered_spawn_engine();
    let log = covered_and_declared(&e, None);
    let decided = appended_facts(
        e.handle(&viewing(&e, &log), spawn_beside_note("pair-1", None))
            .expect("the pair decides"),
    );
    let log = [log, decided].concat();
    let subject = crate::basis::SubjectKey::Call {
        trajectory: traj(),
        batch: crate::transition::ProposalBatchId::new("pair-1"),
        position: 0,
    };
    assert!(
        e.recovery_routes(
            &viewing(&e, &log),
            &subject,
            &Default::default(),
            crate::route::RouteDepth::ONE,
        )
        .is_ok(),
        "the declaration answers what the position reads"
    );
}

/// Beside an unmarked sibling the marked spawn is still framed by its declaration: its gap is
/// planned under the declaration's roster while the sibling reads the batch's own, so the gap's
/// approval, which carries the declaration, pins what the declaration does, and a later retry
/// spends the two together.
#[test]
fn a_declaration_frames_its_marked_spawn_beside_a_sibling() {
    let e = team_gapped_spawn_engine();
    let log = declared_under_partner(&e);
    let carol = team_answered("carol");
    let pair = EngineEvent::Proposals(ProposalBatch {
        occurrence: None,
        id: crate::transition::ProposalBatchId::new("pair"),
        trajectory: traj(),
        provider_results: Vec::new(),
        proposals: vec![raw(&call("spawn", json!({}))); 2],
        spawn: Some(crate::transition::SpawnMark::at(0)),
        offer_nonce: nonce(),
        evidence: Vec::new(),
        audience: carol.clone(),
    });
    let facts = appended_facts(e.handle(&viewing(&e, &log), pair).expect("the pair decides"));
    let offered_at = |at: u32| {
        facts
            .iter()
            .find_map(|fact| match fact {
                Fact::OfferOpened {
                    offer,
                    plan,
                    evidence,
                    subject: crate::basis::SubjectKey::Call { position, .. },
                    ..
                } if *position == at => Some((*offer, plan.clone(), evidence.clone())),
                _ => None,
            })
            .expect("the position is offered")
    };
    let (offer, plan, marked_pins) = offered_at(0);
    assert_eq!(
        marked_pins,
        team_answered("partner"),
        "the marked spawn reads the declaration's roster"
    );
    assert_eq!(offered_at(1).2, carol, "the sibling reads the batch's own");
    assert_eq!(plan.return_step(), None, "the declaration already stands");

    let log = [log, facts].concat();
    let label = viewing(&e, &log).views(&traj()).unwrap().current_label();
    let approved = appended_facts(
        execute_offer_declaring(
            &e,
            &log,
            offer,
            OfferOutcome::Approved(evidence_for(offer, &plan, "spawn", label)),
            None,
        )
        .expect("the officer's ruling covers the gap"),
    );
    let log = [log, approved].concat();
    let released = e.handle(&viewing(&e, &log), marked("team-3", "spawn")).unwrap();
    assert!(matches!(answered(&released), ([release], []) if release.fork.is_some()));
    assert_eq!(e.validate_replay(&[log, appended_facts(released)].concat()), Ok(()));
}

#[test]
fn a_declaration_lapses_when_the_label_moves_before_the_spawn() {
    let e = open_engine(returning_registry(vec![]));
    let log = vec![opened(&e)];
    let blocked = appended_facts(e.handle(&viewing(&e, &log), marked("first", "spawn")).unwrap());
    let offered = opened_offers(&blocked);
    let log = [log, blocked].concat();
    let mut log = [log.clone(), declare_bare(&e, &log, &offered)].concat();
    reads(&e, &mut log, &traj(), "read_internal");
    let retried = e.handle(&viewing(&e, &log), marked("retry", "spawn")).unwrap();
    assert!(
        matches!(answered(&retried), ([], [_])),
        "the narrowed parent declares again"
    );
    assert!(
        opened_offers(&appended_facts(retried))
            .iter()
            .all(|(_, plan)| plan.declares_only()),
        "the lapsed declaration is offered again"
    );
}

/// The team-gapped spawn with `seen` run by the provider.
fn team_engine_with_provider_run() -> Engine {
    let cfg = team_gapped_config();
    let mut profile = crate::profile::ProfileDeclaration {
        starting_label: team_starting_label(),
        ..crate::profile::covering_declaration(&cfg)
    };
    profile
        .executor_exceptions
        .insert(ToolName::new("seen"), crate::profile::ExecutorClass::ProviderRun);
    profile.confined_results.remove(&ToolName::new("seen"));
    placed(
        Engine::open(DeploymentPolicy {
            registry: cfg,
            planner_cap: crate::registry::PlannerCap::default(),
            profile,
        })
        .unwrap(),
    )
}

fn marked_in(id: &str, occurrence: Option<&str>, audience: crate::audience::AudienceEvidence) -> EngineEvent {
    match marked_under(id, audience) {
        EngineEvent::Proposals(batch) => EngineEvent::Proposals(ProposalBatch {
            occurrence: occurrence.map(crate::value::CallOccurrence::new),
            ..batch
        }),
        _ => unreachable!("a marked spawn is a proposal batch"),
    }
}

fn execute_in(
    e: &Engine,
    log: &[Fact],
    offer: crate::value::OfferId,
    outcome: OfferOutcome,
    return_policy: Option<ReturnPolicy>,
    occurrence: Option<&str>,
) -> Result<EngineDecision, TransitionError> {
    e.handle(
        &viewing(e, log),
        EngineEvent::ExecuteOffer(OfferExecution {
            occurrence: occurrence.map(crate::value::CallOccurrence::new),
            initiator: appa_runtime_api::Initiator::Agent,
            trajectory: traj(),
            offer,
            outcome,
            return_policy,
            offer_nonce: nonce(),
            audience: crate::audience::AudienceEvidence::default(),
        }),
    )
}

/// The one gap offer a declared spawn's retry opens, appended to `log`.
fn gap_offered(
    e: &Engine,
    log: Vec<Fact>,
    retry: EngineEvent,
) -> (Vec<Fact>, crate::value::OfferId, plan::ExecutableRemedyPlan) {
    let retried = appended_facts(e.handle(&viewing(e, &log), retry).expect("the retry decides"));
    let (offer, plan) = match opened_offers(&retried).as_slice() {
        [(offer, plan)] => (*offer, plan.clone()),
        other => panic!("the gap alone is planned, got {other:?}"),
    };
    assert_eq!(plan.return_step(), None, "the declaration stands");
    ([log, retried].concat(), offer, plan)
}

/// The officer's ruling on a gap offer, for `occurrence`.
fn gap_approved(
    e: &Engine,
    log: Vec<Fact>,
    offer: crate::value::OfferId,
    plan: &plan::ExecutableRemedyPlan,
    occurrence: Option<&str>,
) -> Vec<Fact> {
    let label = viewing(e, &log).views(&traj()).unwrap().current_label();
    let approved = appended_facts(
        execute_in(
            e,
            &log,
            offer,
            OfferOutcome::Approved(evidence_for(offer, plan, "spawn", label)),
            None,
            occurrence,
        )
        .expect("the officer's ruling covers the gap"),
    );
    [log, approved].concat()
}

/// A framed retry is read from its record: an unrelated admission that lapses its declaration
/// before the identical batch repeats leaves the repeat answering under the pins its block
/// recorded, asking nothing. The admission moved the family, so the gap offer itself is stale
/// and the repeat holds no live offer.
#[test]
fn a_framed_repeat_after_its_declaration_lapses_answers_from_its_record() {
    let e = team_engine_with_provider_run();
    let log = declared_under_partner(&e);
    let first = e
        .handle(&viewing(&e, &log), marked("team-2", "spawn"))
        .expect("the retry is framed");
    assert!(matches!(answered(&first), ([], [blocked]) if !blocked.offers.is_empty()));
    let log = [log, appended_facts(first)].concat();
    let admitted = appended_facts(
        e.handle(
            &viewing(&e, &log),
            batch("seen-1", vec![exposed("seen", "result")], Vec::new()),
        )
        .expect("the admission decides"),
    );
    let log = [log, admitted].concat();
    let repeated = e
        .handle(&viewing(&e, &log), marked("team-2", "spawn"))
        .expect("the repeat answers from its record, asking nothing");
    assert!(repeated.append.is_none());
    assert!(matches!(answered(&repeated), ([], [blocked]) if blocked.offers.is_empty()));
}

/// Recovery routes for a framed position read its offer's pins over its batch's: the sibling's
/// roster in the batch evidence, outside the officer's ceiling, neither contradicts them nor
/// decides the route. Once the declaration is spent the offer alone still pins `@team`, so a
/// caller's other roster contradicts it.
#[test]
fn recovery_routes_for_a_framed_position_read_its_offers_pins() {
    let e = team_gapped_spawn_engine();
    let log = declared_under_partner(&e);
    let pair = EngineEvent::Proposals(ProposalBatch {
        occurrence: None,
        id: crate::transition::ProposalBatchId::new("pair"),
        trajectory: traj(),
        provider_results: Vec::new(),
        proposals: vec![raw(&call("spawn", json!({}))); 2],
        spawn: Some(crate::transition::SpawnMark::at(0)),
        offer_nonce: nonce(),
        evidence: Vec::new(),
        audience: team_answered("dave"),
    });
    let decided = appended_facts(e.handle(&viewing(&e, &log), pair).unwrap());
    let (offer, plan) = decided
        .iter()
        .find_map(|fact| match fact {
            Fact::OfferOpened {
                offer,
                plan,
                subject: crate::basis::SubjectKey::Call { position: 0, .. },
                ..
            } => Some((*offer, plan.clone())),
            _ => None,
        })
        .expect("the marked position is offered");
    let log = [log, decided].concat();
    let subject = crate::basis::SubjectKey::Call {
        trajectory: traj(),
        batch: crate::transition::ProposalBatchId::new("pair"),
        position: 0,
    };
    let routes = |log: &[Fact], answers: crate::audience::AudienceEvidence| {
        e.recovery_routes(&viewing(&e, log), &subject, &answers, crate::route::RouteDepth::ONE)
    };
    let found = routes(&log, Default::default()).expect("the position's records answer its membership");
    assert!(!found.is_empty(), "the surfaced plan is a route");

    let log = gap_approved(&e, log, offer, &plan, None);
    let released = e.handle(&viewing(&e, &log), marked("pair-2", "spawn")).unwrap();
    assert!(matches!(answered(&released), ([release], []) if release.fork.is_some()));
    let log = [log, appended_facts(released)].concat();
    assert!(matches!(
        routes(&log, team_answered("dave")),
        Err(crate::route::RouteError::Evidence(
            crate::audience::EvidenceRefusal::ContradictedPin { .. }
        ))
    ));
}

/// One unbound declaration beside two occurrences' gap approvals: spending the first consumes
/// the declaration, so the second, which carries it, no longer stands and its retry is judged
/// plainly, offered a declaration again.
#[test]
fn a_gap_approval_lapses_once_the_declaration_it_carries_is_spent() {
    let e = gapped_spawn_engine();
    let log = vec![opened(&e)];
    let blocked = appended_facts(e.handle(&viewing(&e, &log), marked("first", "spawn")).unwrap());
    let offered = opened_offers(&blocked);
    let log = [log, blocked].concat();
    let log = [log.clone(), declare_bare(&e, &log, &offered)].concat();
    let none = crate::audience::AudienceEvidence::default;
    let (log, one, one_plan) = gap_offered(&e, log, marked_in("one-1", Some("one"), none()));
    let (log, two, two_plan) = gap_offered(&e, log, marked_in("two-1", Some("two"), none()));
    let log = gap_approved(&e, log, one, &one_plan, Some("one"));
    let log = gap_approved(&e, log, two, &two_plan, Some("two"));
    let released = e
        .handle(&viewing(&e, &log), marked_in("one-2", Some("one"), none()))
        .unwrap();
    assert!(matches!(answered(&released), ([release], []) if release.fork.is_some()));
    let log = [log, appended_facts(released)].concat();

    let retried = e
        .handle(&viewing(&e, &log), marked_in("two-2", Some("two"), none()))
        .expect("the second occurrence's retry decides");
    assert!(
        matches!(answered(&retried), ([], [_])),
        "the second approval carries a spent declaration"
    );
    let retried = appended_facts(retried);
    assert!(
        !retried
            .iter()
            .any(|fact| matches!(fact, Fact::CallApprovalConsumed { .. }))
    );
    assert!(
        opened_offers(&retried)
            .iter()
            .any(|(_, plan)| plan.return_step().is_some()),
        "a declaration is offered again"
    );
    assert_eq!(e.validate_replay(&[log, retried].concat()), Ok(()));
}

/// A gap offer opened beside one declaration is stale once its spawn is declared anew under
/// another roster: executing it is refused rather than approved with the new declaration and
/// the old pins. Until then a repeat of its batch answers from its record, though the
/// declaration it was framed by is spent.
#[test]
fn a_gap_offer_opened_beside_a_spent_declaration_is_stale_under_a_new_one() {
    let e = team_gapped_spawn_engine();
    let log = declared_under_partner(&e);
    let none = crate::audience::AudienceEvidence::default;
    let (log, first, first_plan) = gap_offered(&e, log, marked_under("gap-a", none()));
    let (log, second, _) = gap_offered(&e, log, marked_under("gap-b", none()));
    let log = gap_approved(&e, log, first, &first_plan, None);
    let released = e.handle(&viewing(&e, &log), marked("gap-c", "spawn")).unwrap();
    assert!(matches!(answered(&released), ([release], []) if release.fork.is_some()));
    let log = [log, appended_facts(released)].concat();

    let repeated = e
        .handle(&viewing(&e, &log), marked_under("gap-b", none()))
        .expect("the repeat answers from its record");
    assert!(matches!(answered(&repeated), ([], [blocked]) if blocked.offers.iter().any(|(offer, _)| *offer == second)));

    let blocked = appended_facts(
        e.handle(&viewing(&e, &log), marked_under("carol-1", team_answered("carol")))
            .expect("the spawn decides under carol"),
    );
    let offered = opened_offers(&blocked);
    let log = [log, blocked].concat();
    let log = [log.clone(), declare_bare(&e, &log, &offered)].concat();
    // The offer's recorded frame, not the newer declaration under carol, still frames the position.
    assert!(matches!(
        e.recovery_routes(
            &viewing(&e, &log),
            &crate::basis::SubjectKey::Call {
                trajectory: traj(),
                batch: crate::transition::ProposalBatchId::new("gap-b"),
                position: 0,
            },
            &team_answered("carol"),
            crate::route::RouteDepth::ONE,
        ),
        Err(crate::route::RouteError::Evidence(
            crate::audience::EvidenceRefusal::ContradictedPin { .. }
        ))
    ));
    assert!(matches!(
        e.offer_consults(&viewing(&e, &log), &traj(), &second),
        Ok(crate::transition::OfferConsult::Stale { .. })
    ));
    let label = viewing(&e, &log).views(&traj()).unwrap().current_label();
    let (_, second_plan) = opened_offers(&log)
        .into_iter()
        .find(|(offer, _)| *offer == second)
        .expect("the second gap offer was opened");
    assert_eq!(
        execute_in(
            &e,
            &log,
            second,
            OfferOutcome::Approved(evidence_for(second, &second_plan, "spawn", label)),
            None,
            None,
        )
        .map(|decision| decision.follow_up),
        Err(TransitionError::StaleOffer)
    );
}

/// A provider-run result committing an effect in the spawn's own retry stales its declaration
/// as the batch lands. The spend already judges the declaration at that basis; the menu judges
/// it there too, so the retry offers the declaration again rather than nothing.
#[test]
fn a_declaration_a_same_batch_admission_stales_is_offered_again() {
    let mut cfg = returning_registry(vec![]);
    let mut seen = plain_tool("seen");
    seen.emits = EffectSet::new([EffectKind::new("k")]).unwrap();
    cfg.tools = declared(vec![plain_tool("spawn"), seen]);
    let e = provider_run_engine(cfg, &["seen"]);
    let log = vec![opened(&e)];
    let blocked = appended_facts(e.handle(&viewing(&e, &log), marked("first", "spawn")).unwrap());
    let offered = opened_offers(&blocked);
    let log = [log, blocked].concat();
    let log = [log.clone(), declare_bare(&e, &log, &offered)].concat();

    let retry = match marked("retry", "spawn") {
        EngineEvent::Proposals(batch) => EngineEvent::Proposals(ProposalBatch {
            provider_results: vec![exposed("seen", "result")],
            ..batch
        }),
        _ => unreachable!("a marked spawn is a proposal batch"),
    };
    let retried = e.handle(&viewing(&e, &log), retry).unwrap();
    assert!(
        matches!(answered(&retried), ([], [_])),
        "the stale declaration is not spent"
    );
    let retried = appended_facts(retried);
    let offered = opened_offers(&retried);
    assert!(
        !offered.is_empty() && offered.iter().all(|(_, plan)| plan.declares_only()),
        "the declaration is offered again: {offered:?}"
    );
    let log = [log, retried].concat();
    let log = [log.clone(), declare_bare(&e, &log, &offered)].concat();
    let released = e.handle(&viewing(&e, &log), marked("again", "spawn")).unwrap();
    assert!(matches!(answered(&released), ([release], []) if release.fork.is_some()));
    assert_eq!(e.validate_replay(&[log, appended_facts(released)].concat()), Ok(()));
}

#[test]
fn a_declaration_ahead_of_the_spawn_is_held_to_the_label_and_the_own_floor() {
    let e = open_engine_at(returning_registry(vec![]), Label::new(SUSPICIOUS, Audience::public()));
    let log = vec![opened(&e)];
    let label = floor_crossing(&e, &log).floor;
    let at = |log: &[Fact], trajectory: &TrajectoryId, floor: Label| {
        e.check_return_declaration(
            &viewing(&e, log),
            trajectory,
            &ReturnPolicy::Crossing(crate::fact::CrossingReturn { floor, sanitizer: None }),
        )
    };
    assert_eq!(
        at(&log, &traj(), label.clone()),
        Ok(()),
        "the parent's own label stands"
    );
    assert_eq!(
        at(&log, &traj(), Label::new(TRUSTED, label.audience.clone())),
        Err(crate::plan::ReturnPolicyRefusal::FloorAboveLabel),
        "a floor above the label is refused"
    );

    let child = TrajectoryId::new("child");
    let log = [log.clone(), forked_child(&e, &log, &child)].concat();
    assert_eq!(
        at(
            &log,
            &child,
            Label::new(label.trust, Audience::restricted([ReaderId::new("insider")]))
        ),
        Err(crate::plan::ReturnPolicyRefusal::FloorBelowOwn),
        "a floor below the child's own floor is refused"
    );
    assert_eq!(at(&log, &child, label), Ok(()), "the child's own floor stands");
}

/// The gapped spawn declared at its first block and blocked again for its gap alone: the log,
/// and the gap's one offer with its plan.
fn declared_with_gap_offer(e: &Engine) -> (Vec<Fact>, crate::value::OfferId, plan::ExecutableRemedyPlan) {
    let log = vec![opened(e)];
    let blocked = appended_facts(e.handle(&viewing(e, &log), marked("gap-1", "spawn")).unwrap());
    let offered = opened_offers(&blocked);
    let log = [log, blocked].concat();
    let log = [log.clone(), declare_bare(e, &log, &offered)].concat();
    let retried = appended_facts(e.handle(&viewing(e, &log), marked("gap-2", "spawn")).unwrap());
    let (offer, plan) = match opened_offers(&retried).as_slice() {
        [(offer, plan)] => (*offer, plan.clone()),
        other => panic!("the gap alone is planned, got {other:?}"),
    };
    ([log, retried].concat(), offer, plan)
}

#[test]
fn the_release_that_spends_the_gap_approval_spends_the_declaration_beside_it() {
    let e = gapped_spawn_engine();
    let (log, offer, plan) = declared_with_gap_offer(&e);
    let label = viewing(&e, &log).views(&traj()).unwrap().current_label();
    let approved = appended_facts(
        execute_offer_declaring(
            &e,
            &log,
            offer,
            OfferOutcome::Approved(evidence_for(offer, &plan, "spawn", label)),
            None,
        )
        .expect("the officer's ruling covers the gap"),
    );
    let log = [log, approved].concat();
    let released = e.handle(&viewing(&e, &log), marked("gap-3", "spawn")).unwrap();
    assert!(matches!(answered(&released), ([release], []) if release.fork.is_some()));
    let log = [log, appended_facts(released)].concat();
    assert_eq!(e.validate_replay(&log), Ok(()));

    let again = appended_facts(e.handle(&viewing(&e, &log), marked("gap-4", "spawn")).unwrap());
    let offered = opened_offers(&again);
    assert!(
        !offered.is_empty() && offered.iter().all(|(_, plan)| plan.declares_only()),
        "the identical spawn declares again: {offered:?}"
    );
    assert_eq!(e.validate_replay(&[log, again].concat()), Ok(()));
}

#[test]
fn a_spawn_its_only_authority_denied_is_offered_no_declaration() {
    let e = gapped_spawn_engine();
    let (log, offer, plan) = declared_with_gap_offer(&e);
    let denied = appended_facts(
        execute_offer_declaring(
            &e,
            &log,
            offer,
            OfferOutcome::Denied {
                authority: plan.required[0].authority.clone(),
            },
            None,
        )
        .expect("the denial records"),
    );
    let log = [log, denied].concat();
    let blocked = e.handle(&viewing(&e, &log), marked("gap-3", "spawn")).unwrap();
    let ([], [block]) = answered(&blocked) else {
        panic!("the spawn blocks, got {:?}", answered(&blocked))
    };
    assert!(
        block.offers.is_empty(),
        "no declaration leads to a plan once the only authority denied the spawn: {:?}",
        block.offers
    );
}

#[test]
fn a_pending_offer_the_bundled_planner_recorded_shows_its_own_plan() {
    let e = gapped_spawn_engine();
    let log: Vec<Fact> = serde_json::from_str(include_str!("fixtures/bundled-spawn-log.json"))
        .expect("a log recorded at the base commit decodes");
    // The fixture up to the bundled block of `spawn`, whose offers still stand.
    let end = log
        .iter()
        .rposition(|fact| matches!(fact, Fact::OfferOpened { .. }))
        .expect("the fixture opens offers")
        + 1;
    let log = &log[..end];
    let bundled: Vec<_> = opened_offers(log)
        .into_iter()
        .filter(|(_, plan)| !plan.required.is_empty())
        .collect();
    assert!(
        !bundled.is_empty() && bundled.iter().all(|(_, plan)| plan.return_step().is_some()),
        "the bundled block asks the authority and declares together: {bundled:?}"
    );

    let repeated = e
        .handle(&viewing(&e, log), marked("gap-1", "spawn"))
        .expect("the recorded batch repeats");
    let ([], [block]) = answered(&repeated) else {
        panic!("the repeat reports its block, got {:?}", answered(&repeated))
    };
    let shown: Vec<_> = block
        .offers
        .iter()
        .map(|(offer, id)| {
            let plan = block
                .block
                .plans
                .iter()
                .filter_map(plan::RemedyPlan::executable)
                .find(|plan| plan.id == *id)
                .expect("each pending offer has a plan in its block");
            (*offer, plan.clone())
        })
        .collect();
    assert_eq!(shown, bundled, "each pending offer shows the plan it recorded");
}

/// A bundled menu recorded for a proposal marked to defer reads as recorded: which plans the
/// block offered was the blocking act's judgment.
#[test]
fn a_bundled_menu_reads_as_recorded_for_a_proposal_that_carries_the_deferral() {
    let e = gapped_spawn_engine();
    let mut log: Vec<Fact> = serde_json::from_str(include_str!("fixtures/bundled-spawn-log.json"))
        .expect("a log recorded at the base commit decodes");
    let end = log
        .iter()
        .rposition(|fact| matches!(fact, Fact::OfferOpened { .. }))
        .expect("the fixture opens offers")
        + 1;
    log.truncate(end);
    let Some(Fact::ProposalBatchDecided { spawn, .. }) = log
        .iter_mut()
        .rfind(|fact| matches!(fact, Fact::ProposalBatchDecided { .. }))
    else {
        panic!("the bundled block decides a batch");
    };
    *spawn = Some(crate::transition::SpawnMark::deferred(0));
    assert_eq!(e.validate_replay(&log), Ok(()));
}

/// `redactor` restates the audience at revision 1, so the floor leaves audience unbound and a
/// derivation below the parent's audience stages. Revision 2 makes `redactor` a trust lift: the
/// floor binds audience, and the child's echo of the staged derivation is refused as a fresh
/// return below it would be.
#[test]
fn an_echo_of_a_staged_derivation_is_held_to_the_floor_in_force_now() {
    let insider = || DeclaredAudience::restricted([ReaderId::new("insider")]);
    let restating = crate::authority::Sanitizer {
        transition: crate::authority::DeclaredTransition::Audience {
            from_includes: insider(),
            to: insider(),
        },
        ..lifting_sanitizer("redactor")
    };
    let first = open_engine(returning_registry(vec![restating]));
    let second = open_engine(returning_registry(vec![lifting_sanitizer("redactor")]))
        .at(DeploymentName::new("default"), PolicyRevision::new(2));
    let child = TrajectoryId::new("child");
    let parent = vec![opened(&first)];
    let policy = ReturnPolicy::Crossing(crate::fact::CrossingReturn {
        sanitizer: named("redactor"),
        ..floor_crossing(&first, &parent)
    });
    let mut log = [parent.clone(), spawn_family_at(&first, &parent, &child, policy)].concat();
    reads(&first, &mut log, &child, "read_internal");
    let staged = first
        .handle(
            &viewing(&first, &log),
            report_with(&log, &child, "raw", derived_by("redactor", "raw", "clean")),
        )
        .expect("the derivation stages under the unbound audience");
    assert_eq!(
        staged.follow_up,
        FollowUp::Child(ChildFollowUp::Staged {
            derived: ValueBody::new("clean")
        })
    );
    let log = [log, appended_facts(staged)].concat();

    let recorded = StampedBatch {
        revision: Some(PolicyRevision::FIRST),
        facts: &log,
    };
    let view = second.replay(&traj(), &[recorded], &[&first]).expect("the log replays");
    let echoed = second.handle(&view, report_with(&log, &child, "clean", vec![]));
    assert!(
        matches!(echoed, Err(TransitionError::ReturnBelowFloor { .. })),
        "{:?}",
        echoed.map(|decision| decision.follow_up)
    );
}
