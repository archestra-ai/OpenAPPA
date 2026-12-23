//! The check: the pure evaluation of a proposed call against the trajectory. Its outcome is
//! allow or block — or, before either, a membership ask: the symbolic atoms the audience
//! comparisons need extensional answers for. The ask is not a decision and appends nothing;
//! the operation gathers the pinned evidence and the same check runs again, decided. A call
//! that meets the reserved `blocked` mark asks nothing: it is blocked whatever the answers.

use serde::{Deserialize, Serialize};

use crate::candidate::CallStage;
use crate::contract::{
    AudienceRequirement, DeltaAudience, HistoryRequirement, RecipientSpec, StaticAnnotation, ToolAnnotation,
    ToolDeclaration,
};
use crate::fact::EffectKind;
use crate::label::{
    Clause, DeclaredAudience, Evaluation, Label, MembershipContext, MembershipNeeded, ReaderId, SymbolicAtom, Trust,
};
use crate::names::{AnnotatorName, AudienceArgument, MarkName};
use crate::projection::Views;
use crate::value::ResolvedCall;

/// One requirement the checked label misses. The audience payloads are the declared,
/// symbolic recipient sets — feedback renders `internal` or `@finance` as written, never a
/// membership snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Gap {
    TrustFloor { required: Trust, actual: Trust },
    Includes { recipients: DeclaredAudience },
    Prior(EffectKind),
    NoPrior(EffectKind),
    Attention(MarkName),
}

impl Gap {
    /// The reserved `blocked` mark: no authority permits it.
    pub fn is_blocked(&self) -> bool {
        matches!(self, Gap::Attention(mark) if mark.is_blocked())
    }
}

/// A voluntary narrowing of the release frontier: committing this call moves the trajectory's
/// label down. The comparison and the recorded acceptance read exactly these two labels.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Narrowing {
    pub from: Label,
    pub to: Label,
}

/// The block as the check finds it — the gaps and/or a narrowing — before remedy planning.
/// The slots are independent and may coexist. A marked spawn is blocked with both empty
/// until its approval declares the child's return policy: that block has no gap to clear and
/// no narrowing to settle, only the declaration to make.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawBlock {
    pub requirement_gaps: Vec<Gap>,
    pub narrowing: Option<Narrowing>,
}

impl RawBlock {
    /// Does a `blocked` gap make this a hard block? No remedy can lift it, so planning
    /// gathers nothing and offers nothing.
    pub fn is_hard(&self) -> bool {
        self.requirement_gaps.iter().any(Gap::is_blocked)
    }
}

/// What the checked call is to its deployment: an ordinary tool call, or the one proposal the
/// runtime marked as the context-controlled spawn. The mark is a property of the
/// subject, fixed when its batch was decided, so a substituted successor keeps its predecessor's
/// role. A marked spawn never checks to `Allow` on its own: its release spends an approval
/// carrying the child's return policy, and until one stands it is blocked with the plans that
/// declare one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallRole {
    Ordinary,
    MarkedSpawn(SpawnClass),
}

/// What a marked spawn's proposal is: how many children it starts, and whether its host declared
/// a deferred return on it. A return declaration made for one class covers no proposal of the
/// other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SpawnClass {
    pub(crate) kind: crate::transition::SpawnKind,
    pub(crate) deferral: bool,
}

impl CallRole {
    /// The role of the proposal at `position` in a batch its decision marked with `mark`.
    pub(crate) fn of(mark: Option<crate::transition::SpawnMark>, position: usize) -> CallRole {
        match mark {
            Some(mark) if mark.index() == position => CallRole::MarkedSpawn(SpawnClass {
                kind: mark.kind(),
                deferral: mark.deferral(),
            }),
            Some(_) | None => CallRole::Ordinary,
        }
    }

    /// The kind of spawn a marked spawn starts, or `None` for an ordinary call.
    pub(crate) fn spawn(self) -> Option<crate::transition::SpawnKind> {
        match self {
            CallRole::MarkedSpawn(class) => Some(class.kind),
            CallRole::Ordinary => None,
        }
    }

    /// Did the host declare a deferred return on this proposal?
    pub(crate) fn deferral(self) -> bool {
        match self {
            CallRole::MarkedSpawn(class) => class.deferral,
            CallRole::Ordinary => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckOutcome {
    Allow,
    Block(RawBlock),
}

/// The label the trajectory would hold after this call commits, on the check's clock: the
/// current fold narrowed by the delta. Expansion-free — symbolic audience atoms fold as
/// themselves.
pub(crate) fn committed_label(annotation: &ToolAnnotation, current: &Label) -> Label {
    current.combine(&annotation.delta.output_label())
}

/// What the check reads from the call it evaluates: the arguments its placeholders spell.
/// `Static` is the argument-independent case — a [`StaticAnnotation`] evaluated with no call at
/// hand, which by construction reads nothing.
#[derive(Clone, Copy)]
pub(crate) enum CallReads<'a> {
    Resolved(&'a ResolvedCall),
    Static,
}

/// How a check meets the comparisons its membership context leaves undecided.
#[derive(Clone, Copy)]
enum Undecided {
    /// A `blocked` mark decides the call whatever they answer, so the check closes without them.
    ClosedByBlocked,
    /// Each is asked: an advisory reading, and the check before a `blocked` mark closed it.
    Asked,
}

/// The state-only evaluation of an argument-independent annotation — the one path a recovery
/// route may check a tool over before any call to it exists (RMD-20). Same gap logic as
/// [`evaluate_state`], at the origin stage, reading no call. Advisory, so it asks every
/// undecided comparison.
pub(crate) fn evaluate_static(
    annotation: &StaticAnnotation<'_>,
    current: &Label,
    has_committed: &impl Fn(&EffectKind) -> bool,
    has_reserved: &impl Fn(&EffectKind) -> bool,
    context: &MembershipContext<'_>,
) -> Result<RawBlock, MembershipNeeded> {
    evaluate_state_under(
        annotation.annotation(),
        current,
        has_committed,
        has_reserved,
        CallReads::Static,
        &CallStage::default(),
        context,
        Undecided::Asked,
    )
}

/// Evaluate one call against the branch views. Pure: a function of the annotation, the views,
/// the resolved arguments, and the membership context. The block carries every slot at once:
/// the gaps and the narrowing. `Err` is the membership ask — the union of every atom the
/// audience comparisons still need, deterministic in the call and the context.
pub(crate) fn evaluate(
    annotation: &ToolAnnotation,
    views: &Views,
    call: &ResolvedCall,
    stage: &CallStage,
    role: CallRole,
    context: &MembershipContext<'_>,
) -> Result<CheckOutcome, MembershipNeeded> {
    let current = views.current_label();
    let eval = evaluate_state(
        annotation,
        &current,
        &|kind| views.has_effect(kind),
        &|kind| views.has_reservation(kind),
        CallReads::Resolved(call),
        stage,
        context,
    )?;
    if role == CallRole::Ordinary && eval.requirement_gaps.is_empty() && eval.narrowing.is_none() {
        return Ok(CheckOutcome::Allow);
    }
    Ok(CheckOutcome::Block(eval))
}

/// The gap logic on an abstract `(current label, history predicates)` state — the one place the
/// two clocks live, shared by [`evaluate`] and remedy enumeration (`plan`). History
/// reads two predicates: `has_committed` answers for appended effects, `has_reserved`
/// for unsettled reservations — `prior(k)` consults only the first, `no_prior(k)`
/// fails on either, and the two are never merged.
pub(crate) fn evaluate_state(
    annotation: &ToolAnnotation,
    current: &Label,
    has_committed: &impl Fn(&EffectKind) -> bool,
    has_reserved: &impl Fn(&EffectKind) -> bool,
    reads: CallReads<'_>,
    stage: &CallStage,
    context: &MembershipContext<'_>,
) -> Result<RawBlock, MembershipNeeded> {
    evaluate_state_under(
        annotation,
        current,
        has_committed,
        has_reserved,
        reads,
        stage,
        context,
        Undecided::ClosedByBlocked,
    )
}

#[allow(clippy::too_many_arguments)]
fn evaluate_state_under(
    annotation: &ToolAnnotation,
    current: &Label,
    has_committed: &impl Fn(&EffectKind) -> bool,
    has_reserved: &impl Fn(&EffectKind) -> bool,
    reads: CallReads<'_>,
    stage: &CallStage,
    context: &MembershipContext<'_>,
    undecided: Undecided,
) -> Result<RawBlock, MembershipNeeded> {
    let committed = match reads {
        CallReads::Resolved(call) => current.combine(&call.output_label(annotation)),
        CallReads::Static => committed_label(annotation, current),
    };

    let narrowing = (&committed != current).then(|| Narrowing {
        from: current.clone(),
        to: committed.clone(),
    });

    // Requirements check what the call sends: the current label, which the agent's arguments
    // carry, met with what the call forwards. A substitution replaces the arguments, so it
    // replaces the current label in the `contains` check; the trust floor never reads it.
    let forwarded = forwarded_label(annotation);
    let checked = current.combine(&forwarded);
    let released = stage
        .substituted()
        .map_or_else(|| checked.clone(), |substituted| substituted.combine(&forwarded));

    let mut gaps = Vec::new();
    let mut needed = Vec::new();
    label_gaps(annotation, &checked, &released, reads, context, &mut gaps, &mut needed);
    history_gaps(annotation, has_committed, has_reserved, &mut gaps);
    for mark in annotation.requires.attention_marks() {
        gaps.push(Gap::Attention(mark.clone()));
    }
    // An undecided comparison keeps the check open, because a requirement that is neither held
    // nor refuted cannot be planned over yet. A `blocked` mark decides the call whatever the
    // comparison answers, so a live check closes without it.
    let closed = match undecided {
        Undecided::ClosedByBlocked => gaps.iter().any(Gap::is_blocked),
        Undecided::Asked => false,
    };
    if !needed.is_empty() && !closed {
        needed.sort();
        needed.dedup();
        return Err(MembershipNeeded { needed });
    }
    let mut seen = Vec::with_capacity(gaps.len());
    for gap in gaps {
        if !seen.contains(&gap) {
            seen.push(gap);
        }
    }

    Ok(RawBlock {
        requirement_gaps: seen,
        narrowing,
    })
}

/// What the call sends beyond the agent's arguments: the annotation's `forwards`. The sink
/// receives it whatever the arguments say, so every requirement reads it, and no substitution of
/// the arguments removes it. The call's `delta` labels its result and never enters here.
pub(crate) fn forwarded_label(annotation: &ToolAnnotation) -> Label {
    annotation.forwards.output_label()
}

fn label_gaps(
    annotation: &ToolAnnotation,
    checked: &Label,
    released: &Label,
    reads: CallReads<'_>,
    context: &MembershipContext<'_>,
    gaps: &mut Vec<Gap>,
    needed: &mut Vec<SymbolicAtom>,
) {
    if let Some(floor) = annotation.requires.trust_floor()
        && !checked.meets_floor(floor)
    {
        gaps.push(Gap::TrustFloor {
            required: floor,
            actual: checked.trust,
        });
    }
    for requirement in annotation.requires.audience_requirements() {
        match requirement {
            AudienceRequirement::Includes(spec) => match resolve_recipients(spec, reads) {
                Some(recipients) => match released.covers(&recipients, context) {
                    Evaluation::Holds => {}
                    Evaluation::Fails => gaps.push(Gap::Includes { recipients }),
                    Evaluation::Needs(mut ask) => needed.append(&mut ask.needed),
                },
                None => match spec {
                    // An argument that spells no recipients resolves to nothing a released
                    // value could cover — the gap names the unresolved placeholder, closed.
                    RecipientSpec::Placeholder(key) => {
                        gaps.push(Gap::Includes {
                            recipients: unresolved_recipient(key),
                        });
                    }
                    RecipientSpec::Selector(placeholder) => {
                        gaps.push(Gap::Includes {
                            recipients: unresolved_recipient(&placeholder.to_string()),
                        });
                    }
                    RecipientSpec::Static(_) => {
                        unreachable!("a static includes spec always resolves to its declared audience")
                    }
                },
            },
        }
    }
}

fn history_gaps(
    annotation: &ToolAnnotation,
    has_committed: &impl Fn(&EffectKind) -> bool,
    has_reserved: &impl Fn(&EffectKind) -> bool,
    gaps: &mut Vec<Gap>,
) {
    for requirement in &annotation.requires.history {
        match requirement {
            HistoryRequirement::Prior(kind) => {
                if !has_committed(kind) {
                    gaps.push(Gap::Prior(kind.clone()));
                }
            }
            HistoryRequirement::NoPrior(kind) => {
                if has_committed(kind) || has_reserved(kind) {
                    gaps.push(Gap::NoPrior(kind.clone()));
                }
            }
        }
    }
}

/// The declared recipient set one includes-requirement compares against: the static
/// declaration itself, or the symbolic audience its placeholder argument spells. A chain
/// word, a group reference, and a literal reader all stay symbolic here — membership, if the
/// comparison needs it, is the evaluation's question, never this parse's.
fn resolve_recipients(spec: &RecipientSpec, reads: CallReads<'_>) -> Option<DeclaredAudience> {
    match (spec, reads) {
        (RecipientSpec::Static(declared), _) => Some(declared.clone()),
        (RecipientSpec::Placeholder(_) | RecipientSpec::Selector(_), CallReads::Static) => {
            unreachable!("`StaticAnnotation::of` refuses a placeholder, so a static read never meets one")
        }
        (RecipientSpec::Placeholder(key), CallReads::Resolved(call)) => {
            placeholder_argument(key, call).and_then(|argument| match argument {
                AudienceArgument::Public => Some(DeclaredAudience::Public),
                AudienceArgument::Chain(chain) => Some(DeclaredAudience::Union(
                    Clause::new([chain], [], []).expect("a chain clause names no reader"),
                )),
                AudienceArgument::Group(group) => Some(DeclaredAudience::Union(
                    Clause::new([], [group], []).expect("a group clause names no reader"),
                )),
                // An actual that spells a placeholder names no collection.
                AudienceArgument::Placeholder(_) => None,
                AudienceArgument::Reader(reader) => Some(DeclaredAudience::restricted([reader])),
            })
        }
        (RecipientSpec::Selector(placeholder), CallReads::Resolved(call)) => {
            placeholder.instantiate(call.arguments()).ok().map(|groups| {
                DeclaredAudience::Union(Clause::new([], groups, []).expect("a group clause names no reader"))
            })
        }
    }
}

fn placeholder_argument(key: &str, call: &ResolvedCall) -> Option<AudienceArgument> {
    call.arguments()
        .get(key)
        .and_then(|value| value.as_str())
        .and_then(AudienceArgument::parse)
}

/// Why a call's annotation evidence is not admissible, or what it still owes.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum AnnotationRefusal {
    #[error("the call needs an annotation from annotator {}", .0.as_str())]
    Needed(AnnotatorName),
    #[error("the pinned annotation is not this call's under its declaration: {0}")]
    Foreign(String),
    #[error("the pinned annotation is outside its mandate: {0}")]
    OutsidePolicy(String),
}

/// Hold a call's annotation evidence to its declaration: a static declaration is its own
/// annotation and takes no pin; an Annotated declaration requires a pin its annotator
/// produced for this exact rendered call — the pin binds the call's canonical digest —
/// whose every produced value is complete and within the annotator's compiled mandate, and whose
/// requirements together keep the plan menu within the planner cap; a
/// symbolic audience it names stays symbolic, exactly as a declaration writing it would.
/// The live check's: replay reads the pin a release recorded.
pub(crate) fn validate_annotation(
    registry: &crate::registry::Registry,
    declaration: &ToolDeclaration,
    call: &ResolvedCall,
) -> Result<(), AnnotationRefusal> {
    let foreign = |what: &str| AnnotationRefusal::Foreign(what.to_string());
    let (annotator, pinned) = match (declaration.annotator(), call.annotation()) {
        (None, None) => return Ok(()),
        (None, Some(_)) => {
            return Err(foreign("a static declaration is its own annotation and takes no pin"));
        }
        (Some(annotator), None) => return Err(AnnotationRefusal::Needed(annotator.clone())),
        (Some(annotator), Some(pinned)) => (annotator, pinned),
    };
    if pinned.call() != &call.digest() {
        return Err(foreign("the pin binds another call"));
    }
    let Some(pinned_annotator) = pinned.annotator() else {
        return match declaration.on_no_answer() {
            Some(fallback) if pinned.produced() == fallback => Ok(()),
            Some(_) => Err(foreign("the no-answer fallback differs from the declaration")),
            None => Err(foreign("the declaration has no no-answer fallback")),
        };
    };
    if pinned_annotator != annotator {
        return Err(foreign("the pin is not this declaration's annotator's"));
    }
    let annotation = pinned.produced();
    let outside = |what: &str| AnnotationRefusal::OutsidePolicy(what.to_string());
    // The mandate is read per call: a selector placeholder in it admits exactly the collection
    // this call's arguments spell.
    let mandate = registry
        .annotator_mandate(annotator)
        .expect("declarations name only registered annotators")
        .instantiate(call.arguments())
        .map_err(|unfilled| outside(&format!("the call does not fill the mandate's placeholder: {unfilled}")))?;
    let permits_declared = |declared: &DeclaredAudience| match declared {
        DeclaredAudience::Public => true,
        DeclaredAudience::Union(clause) => mandate.permits_clause(clause),
    };
    for (field, delta) in annotation
        .delta
        .deltas()
        .map(|delta| ("delta", delta))
        .chain(std::iter::once(("forwards", &annotation.forwards)))
    {
        if delta.trust.is_some_and(|trust| !mandate.permits_trust(trust)) {
            return Err(outside(&format!("the produced {field} trust is outside the mandate")));
        }
        match delta.audience.as_ref() {
            Some(DeltaAudience::Static(audience)) if !permits_declared(audience) => {
                return Err(outside(&format!(
                    "the produced {field} audience is outside the mandate"
                )));
            }
            Some(DeltaAudience::Selector(_)) => return Err(outside("a produced annotation reads a placeholder")),
            Some(DeltaAudience::Static(_)) | None => {}
        }
    }
    if annotation
        .requires
        .trust_floor()
        .is_some_and(|floor| !mandate.permits_trust(floor))
    {
        return Err(outside("the produced trust floor is outside the mandate"));
    }
    for requirement in annotation.requires.audience_requirements() {
        let permitted = match requirement {
            AudienceRequirement::Includes(RecipientSpec::Static(recipients)) => permits_declared(recipients),
            // A produced annotation never reads a call argument: a placeholder belongs to a
            // static declaration, which resolves it per call; an annotation already is the
            // judgment of one exact call.
            AudienceRequirement::Includes(RecipientSpec::Placeholder(_) | RecipientSpec::Selector(_)) => {
                return Err(outside("a produced annotation reads a placeholder"));
            }
        };
        if !permitted {
            return Err(outside("a produced audience requirement is outside the mandate"));
        }
    }
    if annotation
        .requires
        .attention_marks()
        .iter()
        .any(|mark| !mandate.permits_mark(mark))
    {
        return Err(outside("a produced attention mark is outside the mandate"));
    }
    let history_within = annotation.requires.history.iter().all(|requirement| match requirement {
        HistoryRequirement::Prior(kind) | HistoryRequirement::NoPrior(kind) => mandate.permits_effect(kind),
    });
    if !history_within {
        return Err(outside("a produced history requirement is outside the mandate"));
    }
    if annotation.emits.iter().any(|kind| !mandate.permits_effect(kind)) {
        return Err(outside("a produced effect is outside the mandate"));
    }
    registry
        .admits_requirements(declaration, call.tool(), &annotation.requires)
        .map_err(|wide| outside(&wide.to_string()))
}

fn unresolved_recipient(key: &str) -> DeclaredAudience {
    DeclaredAudience::restricted([ReaderId::new(format!("<unresolved:{key}>"))])
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::contract::{Delta, LabelRequirements, PinnedAnnotation, ProducedAnnotation, Requires, ToolAnnotation};
    use crate::fact::{EffectKind, EffectSet};
    use crate::label::GroupRef;
    use crate::names::GroupName;
    use crate::params::ToolParameters;
    use crate::registry::{AnnotatorDeclaration, AudienceVocabulary, Registry, RegistryConfig, TrustChain};
    use crate::value::ToolName;

    fn annotation(name: &str) -> ToolAnnotation {
        ToolAnnotation {
            name: ToolName::new(name),
            tags: vec![],
            description: None,
            parameters: ToolParameters::open(),
            delta: Delta::NONE,
            forwards: Delta::NONE,
            emits: EffectSet::default(),
            requires: Requires::default(),
        }
    }

    fn classifier() -> AnnotatorDeclaration {
        AnnotatorDeclaration {
            name: AnnotatorName::new("classifier"),
            trust: None,
            audiences: None,
            marks: None,
            effects: None,
        }
    }

    fn vocabulary(entries: &[&str]) -> AudienceVocabulary {
        AudienceVocabulary::parse_entries(&entries.iter().map(|entry| entry.to_string()).collect::<Vec<_>>())
            .expect("a fixture vocabulary parses")
    }

    fn group(handle: &str) -> DeclaredAudience {
        DeclaredAudience::Union(Clause::new([], [GroupRef::Named(GroupName::new(handle))], []).unwrap())
    }

    fn chain(level: crate::label::ChainAudience) -> DeclaredAudience {
        DeclaredAudience::Union(Clause::new([level], [], []).unwrap())
    }

    /// A policy with one static tool (whose declarations feed the vocabulary an omitted mandate
    /// bound resolves to), one configured named audience `@team`, and one tool annotated per
    /// call by `classifier`.
    fn registry(annotators: Vec<AnnotatorDeclaration>) -> Registry {
        Registry::build_covered(config(annotators)).expect("the fixture registers a valid catalogue")
    }

    fn config(annotators: Vec<AnnotatorDeclaration>) -> RegistryConfig {
        RegistryConfig {
            recorders: Default::default(),
            trust_chain: TrustChain::new(vec!["suspicious".into(), "trusted".into()]),
            tools: vec![
                ToolDeclaration::Declared(ToolAnnotation {
                    description: Some("Reads one file.".to_string()),
                    delta: Delta {
                        trust: Some(Trust::new(1)),
                        audience: Some(DeltaAudience::Static(DeclaredAudience::restricted([ReaderId::new(
                            "support",
                        )]))),
                    },
                    emits: EffectSet::new([EffectKind::new("mail.sent")]).unwrap(),
                    requires: Requires {
                        attention: vec![MarkName::new("reviewed")],
                        ..Requires::default()
                    },
                    ..annotation("read")
                }),
                ToolDeclaration::Annotated {
                    name: ToolName::new("lookup"),
                    tags: vec![],
                    description: None,
                    parameters: ToolParameters::open(),
                    annotator: AnnotatorName::new("classifier"),
                    requires: Default::default(),
                    delta_trust: None,
                    on_no_answer: Some(ProducedAnnotation {
                        evidence: None,
                        delta: Delta {
                            trust: Some(Trust::new(0)),
                            audience: None,
                        }
                        .into(),
                        forwards: Delta::NONE,
                        emits: EffectSet::default(),
                        requires: Requires {
                            attention: vec![MarkName::new("reviewed")],
                            ..Requires::default()
                        },
                    }),
                },
                ToolDeclaration::Annotated {
                    name: ToolName::new("strict_lookup"),
                    tags: vec![],
                    description: None,
                    parameters: ToolParameters::open(),
                    annotator: AnnotatorName::new("classifier"),
                    requires: Default::default(),
                    delta_trust: None,
                    on_no_answer: None,
                },
            ],
            annotators,
            authorities: vec![],
            sanitizers: vec![],
            audience: crate::audience::AudienceConfig {
                sources: vec![crate::audience::SourceRegistration {
                    provider: crate::names::ProviderName::new("slack"),
                    templates: vec![
                        crate::audience::DeclaredTemplate::named("user-group/<handle>")
                            .expect("a well-formed template"),
                    ],
                }],
                groups: vec![crate::audience::NamedAudience {
                    name: GroupName::new("team"),
                    within: None,
                    from: vec![crate::audience::SelectorSpec {
                        provider: "slack".to_string(),
                        selector: "user-group/team".to_string(),
                    }],
                }],
                ..crate::audience::AudienceConfig::default()
            },
        }
    }

    fn call(tool: &str) -> ResolvedCall {
        ResolvedCall::new(
            ToolName::new(tool),
            crate::params::test_arguments(&serde_json::json!({ "id": 7 })),
        )
    }

    fn produced_of(annotation: ToolAnnotation) -> ProducedAnnotation {
        ProducedAnnotation {
            evidence: None,
            delta: annotation.delta.into(),
            forwards: annotation.forwards,
            emits: annotation.emits,
            requires: annotation.requires,
        }
    }

    fn pinned_by_classifier(produced: ToolAnnotation) -> ResolvedCall {
        let unpinned = call("lookup");
        let pin = PinnedAnnotation::new(
            AnnotatorName::new("classifier"),
            unpinned.digest(),
            produced_of(produced),
        );
        unpinned.with_annotation(Some(pin))
    }

    #[test]
    fn a_static_declaration_is_its_own_annotation_and_takes_no_pin() {
        let registry = registry(vec![classifier()]);
        let declaration = registry.tool(&ToolName::new("read")).expect("read is registered");
        let compiled = declaration.declared().expect("read is static").clone();

        assert_eq!(validate_annotation(&registry, declaration, &call("read")), Ok(()));

        let unpinned = call("read");
        let restated = unpinned.clone().with_annotation(Some(PinnedAnnotation::new(
            AnnotatorName::new("classifier"),
            unpinned.digest(),
            produced_of(compiled),
        )));
        assert!(
            matches!(
                validate_annotation(&registry, declaration, &restated),
                Err(AnnotationRefusal::Foreign(_))
            ),
            "a static declaration is its own annotation: even a faithful restatement is a foreign pin"
        );
    }

    #[test]
    fn an_annotated_declaration_requires_its_annotators_pin() {
        let registry = registry(vec![classifier()]);
        let declaration = registry.tool(&ToolName::new("lookup")).expect("lookup is registered");

        assert!(matches!(
            validate_annotation(&registry, declaration, &call("lookup")),
            Err(AnnotationRefusal::Needed(name)) if name.as_str() == "classifier"
        ));

        assert_eq!(
            validate_annotation(&registry, declaration, &pinned_by_classifier(annotation("lookup"))),
            Ok(())
        );

        let unpinned = call("lookup");
        let foreign = unpinned.clone().with_annotation(Some(PinnedAnnotation::new(
            AnnotatorName::new("other"),
            unpinned.digest(),
            produced_of(annotation("lookup")),
        )));
        assert!(
            matches!(
                validate_annotation(&registry, declaration, &foreign),
                Err(AnnotationRefusal::Foreign(_))
            ),
            "the pin must be the declaration's own annotator's"
        );

        let sibling = ResolvedCall::new(
            ToolName::new("lookup"),
            crate::params::test_arguments(&serde_json::json!({ "id": 8 })),
        );
        let reused = call("lookup").with_annotation(Some(PinnedAnnotation::new(
            AnnotatorName::new("classifier"),
            sibling.digest(),
            produced_of(annotation("lookup")),
        )));
        assert!(
            matches!(
                validate_annotation(&registry, declaration, &reused),
                Err(AnnotationRefusal::Foreign(_))
            ),
            "a pin produced for one call cannot ride a sibling call under the same declaration"
        );
    }

    /// The engine refuses a pin the planner could not enumerate whole, whoever proposes it.
    #[test]
    fn a_produced_annotation_is_held_to_the_planner_cap() {
        let marks: Vec<MarkName> = (0..13).map(|index| MarkName::new(format!("m{index}"))).collect();
        let mut config = config(vec![AnnotatorDeclaration {
            marks: Some(marks.iter().cloned().collect()),
            ..classifier()
        }]);
        config.authorities = ["person", "observer"]
            .map(|name| crate::authority::Authority {
                except: Vec::new(),
                name: crate::names::AuthorityName::new(name),
                mandate: crate::authority::Mandate {
                    attends: crate::authority::Attends::Any,
                    ..Default::default()
                },
                scope: Default::default(),
                hint: None,
            })
            .into();
        let registry = Registry::build_covered(config).expect("the marks do not add up at load");
        let declaration = registry.tool(&ToolName::new("lookup")).expect("lookup is registered");
        let asking = |marks: &[MarkName]| {
            pinned_by_classifier(ToolAnnotation {
                requires: Requires {
                    attention: marks.to_vec(),
                    ..Requires::default()
                },
                ..annotation("lookup")
            })
        };
        assert_eq!(
            validate_annotation(&registry, declaration, &asking(&marks[..2])),
            Ok(())
        );
        assert!(matches!(
            validate_annotation(&registry, declaration, &asking(&marks)),
            Err(AnnotationRefusal::OutsidePolicy(_))
        ));
    }

    #[test]
    fn a_produced_annotation_never_reads_a_placeholder() {
        let registry = registry(vec![classifier()]);
        let declaration = registry.tool(&ToolName::new("lookup")).expect("lookup is registered");
        let placeholder = ToolAnnotation {
            requires: Requires {
                label: LabelRequirements {
                    trust_floor: None,
                    audience: vec![AudienceRequirement::Includes(RecipientSpec::Placeholder("to".into()))],
                },
                ..Requires::default()
            },
            ..annotation("lookup")
        };
        assert!(matches!(
            validate_annotation(&registry, declaration, &pinned_by_classifier(placeholder)),
            Err(AnnotationRefusal::OutsidePolicy(_))
        ));
    }

    /// A symbolic audience an annotation names is admitted exactly when the mandate lists it,
    /// atom by atom: the chain word, each group, each reader. It then stays symbolic in the
    /// label, as a declaration writing it would.
    #[test]
    fn a_produced_symbolic_audience_is_admitted_inside_its_mandate() {
        use crate::label::ChainAudience;
        let with_delta = |audience: DeclaredAudience| ToolAnnotation {
            delta: Delta {
                trust: None,
                audience: Some(DeltaAudience::Static(audience)),
            },
            ..annotation("lookup")
        };
        let with_includes = |audience: DeclaredAudience| ToolAnnotation {
            requires: Requires {
                label: LabelRequirements {
                    trust_floor: None,
                    audience: vec![AudienceRequirement::Includes(RecipientSpec::Static(audience))],
                },
                ..Requires::default()
            },
            ..annotation("lookup")
        };
        let mixed = DeclaredAudience::Union(
            Clause::new(
                [ChainAudience::Internal],
                [GroupRef::Named(GroupName::new("team"))],
                [ReaderId::new("support")],
            )
            .unwrap(),
        );

        let bounded = registry(vec![AnnotatorDeclaration {
            audiences: Some(vocabulary(&["internal", "@team", "support"])),
            ..classifier()
        }]);
        let declaration = bounded.tool(&ToolName::new("lookup")).expect("lookup is registered");
        for admitted in [
            with_delta(chain(ChainAudience::Internal)),
            with_delta(group("team")),
            with_delta(mixed.clone()),
            with_includes(group("team")),
            with_includes(chain(ChainAudience::Internal)),
        ] {
            assert_eq!(
                validate_annotation(&bounded, declaration, &pinned_by_classifier(admitted.clone())),
                Ok(()),
                "{admitted:?}"
            );
        }
        for refused in [
            with_delta(chain(ChainAudience::Self_)),
            with_delta(DeclaredAudience::Union(
                Clause::new([ChainAudience::Self_], [], [ReaderId::new("support")]).unwrap(),
            )),
            with_includes(chain(ChainAudience::Self_)),
        ] {
            assert!(
                matches!(
                    validate_annotation(&bounded, declaration, &pinned_by_classifier(refused.clone())),
                    Err(AnnotationRefusal::OutsidePolicy(_))
                ),
                "{refused:?}"
            );
        }

        // An omitted bound is the whole policy vocabulary: the chain and the configured group
        // included. An empty bound admits `public` alone.
        let open = registry(vec![classifier()]);
        let declaration = open.tool(&ToolName::new("lookup")).expect("lookup is registered");
        assert_eq!(
            validate_annotation(&open, declaration, &pinned_by_classifier(with_delta(mixed.clone()))),
            Ok(())
        );
        let closed = registry(vec![AnnotatorDeclaration {
            audiences: Some(AudienceVocabulary::default()),
            ..classifier()
        }]);
        let declaration = closed.tool(&ToolName::new("lookup")).expect("lookup is registered");
        assert!(matches!(
            validate_annotation(
                &closed,
                declaration,
                &pinned_by_classifier(with_delta(chain(ChainAudience::Internal)))
            ),
            Err(AnnotationRefusal::OutsidePolicy(_))
        ));
    }

    #[test]
    fn a_no_answer_fallback_pin_must_equal_the_routes_declared_fallback() {
        let registry = registry(vec![classifier()]);
        let declaration = registry.tool(&ToolName::new("lookup")).expect("lookup is registered");
        let fallback = declaration.on_no_answer().expect("lookup declares a fallback").clone();
        let unpinned = call("lookup");
        let accepted = unpinned
            .clone()
            .with_annotation(Some(PinnedAnnotation::no_answer_fallback(
                unpinned.digest(),
                fallback.clone(),
            )));
        assert_eq!(validate_annotation(&registry, declaration, &accepted), Ok(()));

        let forged = unpinned
            .clone()
            .with_annotation(Some(PinnedAnnotation::no_answer_fallback(
                unpinned.digest(),
                ProducedAnnotation {
                    evidence: None,
                    delta: Delta::NONE.into(),
                    forwards: Delta::NONE,
                    emits: EffectSet::default(),
                    requires: Requires::default(),
                },
            )));
        assert!(matches!(
            validate_annotation(&registry, declaration, &forged),
            Err(AnnotationRefusal::Foreign(_))
        ));

        let no_fallback_decl = registry
            .tool(&ToolName::new("strict_lookup"))
            .expect("strict_lookup is registered");
        let strict_call = call("strict_lookup");
        let rejected = strict_call
            .clone()
            .with_annotation(Some(PinnedAnnotation::no_answer_fallback(
                strict_call.digest(),
                fallback,
            )));
        assert!(matches!(
            validate_annotation(&registry, no_fallback_decl, &rejected),
            Err(AnnotationRefusal::Foreign(_))
        ));
    }

    #[test]
    fn a_produced_annotation_stays_within_its_mandate() {
        let bounded = AnnotatorDeclaration {
            name: AnnotatorName::new("classifier"),
            trust: Some(BTreeSet::from([Trust::new(0)])),
            audiences: Some(vocabulary(&["support"])),
            marks: Some(BTreeSet::from([MarkName::new("reviewed")])),
            effects: Some(BTreeSet::from([EffectKind::new("mail.sent")])),
        };
        let registry = registry(vec![bounded]);
        let declaration = registry.tool(&ToolName::new("lookup")).expect("lookup is registered");

        let within = ToolAnnotation {
            delta: Delta {
                trust: Some(Trust::new(0)),
                audience: Some(DeltaAudience::Static(DeclaredAudience::restricted([ReaderId::new(
                    "support",
                )]))),
            },
            forwards: Delta {
                trust: Some(Trust::new(0)),
                audience: Some(DeltaAudience::Static(DeclaredAudience::restricted([ReaderId::new(
                    "support",
                )]))),
            },
            emits: EffectSet::new([EffectKind::new("mail.sent")]).unwrap(),
            requires: Requires {
                label: LabelRequirements {
                    trust_floor: Some(Trust::new(0)),
                    audience: vec![AudienceRequirement::Includes(RecipientSpec::Static(
                        DeclaredAudience::restricted([ReaderId::new("support")]),
                    ))],
                },
                history: vec![HistoryRequirement::NoPrior(EffectKind::new("mail.sent"))],
                attention: vec![MarkName::new("reviewed")],
            },
            ..annotation("lookup")
        };
        assert_eq!(
            validate_annotation(&registry, declaration, &pinned_by_classifier(within)),
            Ok(())
        );

        let outside = [
            ToolAnnotation {
                delta: Delta {
                    trust: Some(Trust::new(1)),
                    audience: None,
                },
                ..annotation("lookup")
            },
            ToolAnnotation {
                delta: Delta {
                    trust: None,
                    audience: Some(DeltaAudience::Static(DeclaredAudience::restricted([ReaderId::new(
                        "stranger",
                    )]))),
                },
                ..annotation("lookup")
            },
            ToolAnnotation {
                forwards: Delta {
                    trust: Some(Trust::new(1)),
                    audience: None,
                },
                ..annotation("lookup")
            },
            ToolAnnotation {
                forwards: Delta {
                    trust: None,
                    audience: Some(DeltaAudience::Static(DeclaredAudience::restricted([ReaderId::new(
                        "stranger",
                    )]))),
                },
                ..annotation("lookup")
            },
            ToolAnnotation {
                requires: Requires {
                    label: LabelRequirements {
                        trust_floor: Some(Trust::new(1)),
                        audience: vec![],
                    },
                    ..Requires::default()
                },
                ..annotation("lookup")
            },
            ToolAnnotation {
                requires: Requires {
                    label: LabelRequirements {
                        trust_floor: None,
                        audience: vec![AudienceRequirement::Includes(RecipientSpec::Static(
                            DeclaredAudience::restricted([ReaderId::new("stranger")]),
                        ))],
                    },
                    ..Requires::default()
                },
                ..annotation("lookup")
            },
            ToolAnnotation {
                requires: Requires {
                    attention: vec![MarkName::new("invented")],
                    ..Requires::default()
                },
                ..annotation("lookup")
            },
            ToolAnnotation {
                requires: Requires {
                    history: vec![HistoryRequirement::Prior(EffectKind::new("wire.sent"))],
                    ..Requires::default()
                },
                ..annotation("lookup")
            },
            ToolAnnotation {
                emits: EffectSet::new([EffectKind::new("wire.sent")]).unwrap(),
                ..annotation("lookup")
            },
        ];
        for produced in outside {
            assert!(matches!(
                validate_annotation(&registry, declaration, &pinned_by_classifier(produced.clone())),
                Err(AnnotationRefusal::OutsidePolicy(_))
            ));
        }
    }

    /// An internal trajectory sending to a literal reader needs the members of `internal`. With
    /// no answer pinned the check asks for them, unless the call meets `blocked`: then it is
    /// blocked on the gaps already known, with the undecided comparison left out.
    #[test]
    fn a_blocked_call_is_decided_before_membership_is_known() {
        use crate::label::{Audience, ChainAudience, TestContext};
        let internal = Label::new(
            Trust::new(1),
            Audience::of_clauses([Clause::new([ChainAudience::Internal], [], []).unwrap()]),
        );
        let sending = |attention: Vec<MarkName>| ToolAnnotation {
            requires: Requires {
                label: LabelRequirements {
                    trust_floor: Some(Trust::new(2)),
                    audience: vec![AudienceRequirement::Includes(RecipientSpec::Static(
                        DeclaredAudience::restricted([ReaderId::new("alice@corp.com")]),
                    ))],
                },
                history: vec![HistoryRequirement::Prior(EffectKind::new("reviewed"))],
                attention,
            },
            ..annotation("send")
        };
        let unanswered = TestContext::default();
        let state = |annotation: &ToolAnnotation| {
            evaluate_state(
                annotation,
                &internal,
                &|_| false,
                &|_| false,
                CallReads::Resolved(&call("send")),
                &CallStage::default(),
                &unanswered.context(),
            )
        };

        assert_eq!(
            state(&sending(vec![MarkName::new("signoff")])),
            Err(MembershipNeeded {
                needed: vec![SymbolicAtom::Chain(ChainAudience::Internal)]
            })
        );
        let blocked = state(&sending(vec![MarkName::new(MarkName::BLOCKED)])).expect("blocked asks nothing");
        assert_eq!(
            blocked.requirement_gaps,
            vec![
                Gap::TrustFloor {
                    required: Trust::new(2),
                    actual: Trust::new(1),
                },
                Gap::Prior(EffectKind::new("reviewed")),
                Gap::Attention(MarkName::new(MarkName::BLOCKED)),
            ]
        );
        assert_eq!(blocked.narrowing, None);
    }

    /// A produced annotation is public policy vocabulary; `public` itself is always an
    /// admissible audience state, whatever the reader bound says.
    #[test]
    fn public_is_always_within_an_audience_mandate() {
        let bounded = AnnotatorDeclaration {
            audiences: Some(AudienceVocabulary::default()),
            ..classifier()
        };
        let registry = registry(vec![bounded]);
        let declaration = registry.tool(&ToolName::new("lookup")).expect("lookup is registered");
        let produced = ToolAnnotation {
            delta: Delta {
                trust: None,
                audience: Some(DeltaAudience::Static(DeclaredAudience::Public)),
            },
            ..annotation("lookup")
        };
        assert_eq!(
            validate_annotation(&registry, declaration, &pinned_by_classifier(produced)),
            Ok(())
        );
        let restricted = ToolAnnotation {
            delta: Delta {
                trust: None,
                audience: Some(DeltaAudience::Static(DeclaredAudience::restricted([ReaderId::new(
                    "support",
                )]))),
            },
            ..annotation("lookup")
        };
        assert!(matches!(
            validate_annotation(&registry, declaration, &pinned_by_classifier(restricted)),
            Err(AnnotationRefusal::OutsidePolicy(_))
        ));
    }

    /// Mandate validation checks every part of a `ProducedDelta::Parts` pin, so an
    /// out-of-mandate part is refused even when another part dominates the derived meet.
    #[test]
    fn mandate_validation_checks_every_part_of_a_parts_delta() {
        use crate::contract::{LabeledPart, ProducedDelta};

        let bounded = AnnotatorDeclaration {
            trust: Some(std::collections::BTreeSet::from([Trust::new(0)])),
            audiences: Some(AudienceVocabulary::parse_entries(&["self".to_string()]).expect("valid")),
            ..classifier()
        };
        let registry = registry(vec![bounded]);
        let declaration = registry.tool(&ToolName::new("lookup")).expect("lookup is registered");
        let self_only = DeclaredAudience::parse_entries(&["self".to_string()]).unwrap();
        let internal = DeclaredAudience::parse_entries(&["internal".to_string()]).unwrap();
        let base = call("lookup");

        // `self` ⊆ `internal` meets to `self` (which IS in the mandate), yet `internal` is NOT in the mandate.
        let bad_audience = base.clone().with_annotation(Some(PinnedAnnotation::new(
            AnnotatorName::new("classifier"),
            base.digest(),
            ProducedAnnotation {
                evidence: None,
                delta: ProducedDelta::parts(vec![
                    LabeledPart {
                        of: ".env".to_string(),
                        delta: Delta {
                            trust: None,
                            audience: Some(DeltaAudience::Static(self_only.clone())),
                        },
                    },
                    LabeledPart {
                        of: "notes.md".to_string(),
                        delta: Delta {
                            trust: None,
                            audience: Some(DeltaAudience::Static(internal)),
                        },
                    },
                ])
                .expect("meets to self"),
                forwards: Delta::NONE,
                emits: EffectSet::default(),
                requires: Requires::default(),
            },
        )));
        assert!(matches!(
            validate_annotation(&registry, declaration, &bad_audience),
            Err(AnnotationRefusal::OutsidePolicy(_))
        ));

        // Rank 0 dominates min(0, 1) = 0 (which IS in the mandate), yet rank 1 is NOT in the mandate.
        let bad_trust = base.clone().with_annotation(Some(PinnedAnnotation::new(
            AnnotatorName::new("classifier"),
            base.digest(),
            ProducedAnnotation {
                evidence: None,
                delta: ProducedDelta::parts(vec![
                    LabeledPart {
                        of: "a".to_string(),
                        delta: Delta {
                            trust: Some(Trust::new(0)),
                            audience: None,
                        },
                    },
                    LabeledPart {
                        of: "b".to_string(),
                        delta: Delta {
                            trust: Some(Trust::new(1)),
                            audience: None,
                        },
                    },
                ])
                .expect("meets to rank 0"),
                forwards: Delta::NONE,
                emits: EffectSet::default(),
                requires: Requires::default(),
            },
        )));
        assert!(matches!(
            validate_annotation(&registry, declaration, &bad_trust),
            Err(AnnotationRefusal::OutsidePolicy(_))
        ));

        // Every part inside the mandate passes.
        let good = base.clone().with_annotation(Some(PinnedAnnotation::new(
            AnnotatorName::new("classifier"),
            base.digest(),
            ProducedAnnotation {
                evidence: None,
                delta: ProducedDelta::parts(vec![
                    LabeledPart {
                        of: ".env".to_string(),
                        delta: Delta {
                            trust: Some(Trust::new(0)),
                            audience: Some(DeltaAudience::Static(self_only)),
                        },
                    },
                    LabeledPart {
                        of: "README.md".to_string(),
                        delta: Delta::NONE,
                    },
                ])
                .expect("meets to self"),
                forwards: Delta::NONE,
                emits: EffectSet::default(),
                requires: Requires::default(),
            },
        )));
        assert_eq!(validate_annotation(&registry, declaration, &good), Ok(()));
    }
}
