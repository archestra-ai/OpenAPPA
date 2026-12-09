use super::*;
use crate::value::ImportSource;

fn session(name: &str) -> ImportSource {
    ImportSource::Session {
        root: TrajectoryId::new(name),
        trajectory: TrajectoryId::new(name),
    }
}

fn suspicious() -> Label {
    Label::new(SUSPICIOUS, Audience::public())
}

fn insiders() -> Label {
    Label::new(TRUSTED, Audience::restricted([ReaderId::new("insider")]))
}

fn label_of(e: &Engine, log: &[Fact], trajectory: &TrajectoryId) -> Label {
    viewing(e, log)
        .views(trajectory)
        .expect("the trajectory is opened")
        .current_label()
}

/// The records an import of `sources` into `trajectory` appends after `log`; `None` when it
/// decides nothing.
fn imported(
    e: &Engine,
    log: &[Fact],
    trajectory: &TrajectoryId,
    sources: Vec<(ImportSource, Label)>,
) -> Option<Vec<Fact>> {
    e.import_context(&viewing(e, log), trajectory, sources)
        .expect("the import decides")
        .map(|batch| batch.facts().to_vec())
}

/// An import joins each source's label into the trajectory's. The join is recorded, so a cold
/// replay of the log rebuilds the same label without reading any source. A pair already
/// imported, or a top label, admits nothing, so a repeated import appends nothing. A new source
/// is recorded even while the label covers it: a later chain may order ranks otherwise.
#[test]
fn an_import_joins_its_sources_labels_and_a_replay_rebuilds_the_join() {
    let e = batch_engine();
    let t = traj();
    let log = opening_log(&e);
    let before = label_of(&e, &log, &t);

    let facts = imported(
        &e,
        &log,
        &t,
        vec![(session("a"), suspicious()), (session("b"), insiders())],
    )
    .expect("two narrowing sources append");
    let log = [log, facts].concat();
    let joined = before.combine(&suspicious()).combine(&insiders());
    assert_eq!(label_of(&e, &log, &t), joined, "a cold replay rebuilds the join");

    assert_eq!(
        imported(
            &e,
            &log,
            &t,
            vec![(session("a"), suspicious()), (session("c"), Label::top())]
        ),
        None,
        "a repeated pair and a top label decide nothing"
    );
    let covered = imported(&e, &log, &t, vec![(session("d"), suspicious())]).expect("a new source is recorded");
    assert!(matches!(
        covered.as_slice(),
        [
            Fact::BasisAdvanced { .. },
            Fact::ValueAdmitted {
                provenance: Provenance::Imported { .. },
                ..
            }
        ]
    ));
    let log = [log, covered].concat();
    assert_eq!(label_of(&e, &log, &t), joined, "a covered source moves nothing");
}

/// A floor import narrows the trajectory to the bottom label. A replay refuses a floor at any
/// other label, an import that carries bytes, and one declared for another trajectory.
#[test]
fn a_floor_import_narrows_to_the_bottom_label_and_a_replay_checks_it() {
    let e = batch_engine();
    let t = traj();
    let log = opening_log(&e);
    let facts = imported(&e, &log, &t, vec![(ImportSource::Floor, Label::bottom())]).expect("the floor narrows");
    let floored = [log.clone(), facts.clone()].concat();
    assert_eq!(label_of(&e, &floored, &t), Label::bottom());

    let replayed = |mutate: &dyn Fn(&mut LabeledValue)| {
        let mut facts = facts.clone();
        if let Some(Fact::ValueAdmitted { value, .. }) = facts.last_mut() {
            mutate(value);
        }
        let log = [log.clone(), facts].concat();
        e.view(&t, log.clone(), log.len() as u64).map(|_| ())
    };
    assert_eq!(
        replayed(&|value| value.label = suspicious()),
        Err(TransitionRefusal::ForgedLabel)
    );
    assert_eq!(
        replayed(&|value| value.body = ValueBody::new("bytes")),
        Err(TransitionRefusal::ImportedBody)
    );
    let mut foreign = facts.clone();
    if let Some(Fact::BasisAdvanced { act, .. }) = foreign.first_mut() {
        *act = crate::basis::DecidedAct::Import(TrajectoryId::new("elsewhere"));
    }
    let foreign = [log.clone(), foreign].concat();
    assert_eq!(
        e.view(&t, foreign.clone(), foreign.len() as u64).map(|_| ()),
        Err(TransitionRefusal::UndeclaredImport),
        "an imported value stands only under an import into its own trajectory"
    );
}

/// An import releases nothing and leaves the family's opening, a root fork's origin among it,
/// as it was: the batch is its declaration and the imported values alone.
#[test]
fn an_import_releases_nothing_and_keeps_a_root_forks_origin() {
    let e = engine(vec![internal_read(), suspicious_read()]);
    let parent = traj();
    let mut log = vec![opened(&e)];
    reads(&e, &mut log, &parent, "read_internal");
    let parent_log = log.clone();
    let fork = TrajectoryId::new("fork");
    let origin = e
        .root_fork_origin(&viewing(&e, &log), &parent)
        .expect("the parent can be root-forked");
    let forked = e
        .open_root_fork(
            &fork,
            crate::profile::PolicyFileKey::of(b"policy"),
            origin,
            Default::default(),
        )
        .expect("the fork opens")
        .into_unsealed();
    let view = e.view(&fork, forked.clone(), 1).expect("the fork replays");
    let facts = e
        .import_context(&view, &fork, vec![(session("other"), suspicious())])
        .expect("the import decides")
        .expect("a narrowing source appends")
        .into_unsealed();
    match facts.as_slice() {
        [
            Fact::BasisAdvanced {
                act: crate::basis::DecidedAct::Import(act),
                ..
            },
            Fact::ValueAdmitted {
                trajectory,
                provenance: Provenance::Imported { source },
                ..
            },
        ] => {
            assert_eq!((act, trajectory), (&fork, &fork));
            assert_eq!(source, &session("other"));
        }
        other => panic!("an import appends its declaration and its values alone, got {other:?}"),
    }
    let log = [forked.clone(), facts].concat();
    let view = e
        .view(&fork, log.clone(), log.len() as u64)
        .expect("the import replays");
    assert_eq!(
        view.views(&fork).expect("the fork is opened").current_label(),
        label_of(&e, &parent_log, &parent).combine(&suspicious()),
    );
}

/// An imported value is a source of the trajectory's label like any other: a child forked
/// after the import starts under it.
#[test]
fn a_child_forked_after_an_import_inherits_it() {
    let e = batch_engine();
    let t = traj();
    let child = TrajectoryId::new("child");
    let log = opening_log(&e);
    let facts = imported(&e, &log, &t, vec![(session("a"), suspicious())]).expect("the source narrows");
    let log = [log, facts].concat();
    let log = [log.clone(), forked_child(&e, &log, &child)].concat();
    assert_eq!(label_of(&e, &log, &child), label_of(&e, &log, &t));
    assert_eq!(label_of(&e, &log, &child).trust, SUSPICIOUS);
}
