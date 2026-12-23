//! Remedy planning: turning a raw block into the sound remedies the agent may act on.
//!
//! A [`PlannedBlock`] carries the block as found plus **executable plans** (atomic
//! `Authorize`/`Accept` compositions run through `execute_remedy_plan`) and **id-less redispatch
//! recommendations** (`Redispatch` — call another tool first, then re-propose; `Fork` — advisory
//! only). The security claim lives here: an **empty** set of executable plans *and* direct
//! redispatches is a *proof* that the block is unliftable — relative to the implemented remedy
//! subset, read at the current stage against registered configuration and recorded denials.
//! An empty list is a proof, not a shrug.
//!
//! **A redispatch clears its gap directly or is not offered**. A plan for a failed
//! `prior(k)` names a registered tool whose every declared variant `emits` `k`; an Annotated
//! variant's effects exist only per call, so it claims nothing at load. The named tool is
//! dispatched as an ordinary separately-checked call: its own requirements, denials, and reservations bite at its own block, when it is
//! actually proposed — a directly clearing tool is sound advice even when its own call would
//! block today.
//!
//! **Alternatives.** A clearable block offers **every sound alternative**: each unique grouped
//! authority assignment (per-gap choice among competent authorities) crossed with each way of
//! settling the narrowing — acceptance, withholding the result, or an applicable output sanitizer
//! with the residual it cannot shed. Enumeration is made total by the registry's load-time bound ([`crate::registry`]'s
//! `PlannerCap`), which spans both factors — no runtime truncation. A separate
//! assignment-set property checks the enumeration set-equal against an independent reference
//! enumerator, and the redispatch list is checked against an independent direct-set reference.
//!
//! **Implemented remedy subset (the honest bound).** `Authorize` (trust floor via `trust_ceiling`,
//! `includes` via `reader_ceiling`, `no_prior` via `waivers`, `prior` via `prior_waivers`,
//! attention via `attends`), `Accept`
//! (narrowing), `Withhold` (execution without admitting result output), `Sanitize` (an
//! output sanitizer's relabel standing in for the raw crossing),
//! `Derive` (an input sanitizer's substitution of the whole argument set), and `Redispatch` over direct `prior(k)` emitters, in
//! name order — the agent picks, and each redispatch is separately checked for real.
//! The empty-proof is complete over exactly this subset.
//!
//! **A sanitize step settles a narrowing and never a requirement gap**. The gaps are
//! evaluated on the raw committed label even in a plan that sanitizes: a requirement gates the
//! dispatch, and the dispatch happens before any derivation exists, so a promise to clean the
//! result afterwards cannot justify the release. That is the fail-closed direction, and it is why
//! adding the step leaves `is_curable` unchanged — acceptance was already always available for a
//! narrowing, so the sanitizer adds alternatives, never remedies for a requirement gap.
//!
//! **A marked spawn declares its child's return policy here.** The spawn is blocked until an
//! approval carries one, and every plan for it ends in a `Return` step: no return at all, or the
//! floor the parent supplies at execution and the sanitizer — none, the schema attestation, or
//! one registered untagged output sanitizer — the plan names. A child return itself is never planned: it
//! crosses at the child's stop, or is refused there, against the policy the fork recorded. A
//! deferred return that would narrow the parent is frozen there instead, for a decision the
//! parent makes outside any plan.
//!
//! **A fork's floor binds the child's remedies.** Inside a forked trajectory no plan accepts a
//! narrowing below the floor its parent set, on the dimensions the fork's sanitizer does not
//! raise: [`narrowing_remedies`] and [`confined_stage`] omit the acceptance, and the remaining
//! plans stand. A grandchild's floor is declared against the child's own, so the bound is
//! inherited down the family. A void return sets no floor: nothing its child holds crosses
//! back, so the child stands unbound, as a root does.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use appa_runtime_api::AutoApply;
use serde::{Deserialize, Serialize};

use crate::authority::{Attends, Authority, DeclaredTransition, Mandate, Sanitizer};
use crate::candidate::{CallStage, SanitizerLineage};
use crate::check::{self, CallRole, Gap, Narrowing, RawBlock};
use crate::contract::{StaticAnnotation, ToolAnnotation, ToolDeclaration};
use crate::fact::{CrossingReturn, EffectKind, EffectSet, ReturnPolicy, ReturnRoute, ReturnSanitizer};
use crate::label::{
    Audience, ChainAudience, Clause, DeclaredAudience, Evaluation, Expansions, Label, MembershipContext,
    MembershipNeeded, SymbolicAtom, WithinAssertions,
};
use crate::names::{AuthorityName, SanitizerName, TagName};
use crate::projection::Views;
use crate::registry::Registry;
use crate::value::{ResolvedCall, ToolName};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PlanId(u32);

impl PlanId {
    pub const fn new(id: u32) -> Self {
        PlanId(id)
    }

    pub const fn value(self) -> u32 {
        self.0
    }
}

/// One engine-side act in an executable plan. All are atomic: `Authorize` records a ruling
/// that admits the dispatch despite a gap; `Accept` records the agent's acceptance of the
/// narrowing; `Withhold` binds no-result delivery to the dispatch; `Sanitize` binds an output
/// sanitizer to the dispatch; `Return` declares the
/// child's return policy on a marked spawn — no return at all, or a floor that is the parent's
/// parameter at execution behind the plan's sanitizer (none, `attest-schema` over a schema the
/// parent also supplies, or a registered output sanitizer). None edits a trajectory label — `Sanitize` changes only
/// which value is admitted when the result comes back, and the fold does the rest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemedyStep {
    Authorize(AuthorityName),
    Accept(Narrowing),
    Withhold,
    Sanitize(SanitizerName),
    Derive(SanitizerName),
    Return(ReturnRoute),
}

/// The result treatment a selected call remedy binds to its eventual dispatch. `None` on an
/// approval means the raw result crosses normally.
///
/// `Withhold` is an engine remedy, not a sanitizer that returns a constant. The reasons:
///
/// - A sanitizer always admits a Value, labelled by its `permits`. A permit relabels either
///   audience or trust, and a plan binds one sanitizer, so a constant could not shed a
///   result's restriction on both dimensions. `Withhold` admits no Value, so the result leaves
///   the trajectory Label unchanged.
/// - A sanitizer's `permits` is a declassification grant that the engine trusts the external
///   implementation to earn. The engine enforces `Withhold` itself by never admitting the
///   result bytes, so no external implementation has to be trusted.
/// - `Withhold` is offered only for a confined tool that declares effects. Without effects,
///   running a tool and discarding its result achieves nothing. Sanitizer applicability reads
///   tags and `permits`, not effects.
/// - `Withhold` also covers failure output ([`crate::admit::ResultAdmission::FailureNoValue`]),
///   needs no consult, and cannot fail.
///
/// A reserved builtin sanitizer, as `attest-schema` is, would need the same engine special
/// cases under a sanitizer name. The cost of the engine remedy is that policies do not opt in:
/// every confined tool that declares effects gains a settlement, which the registry's planner
/// bound counts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutputRemedy {
    Withhold,
    Sanitize(SanitizerName),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutableRemedyPlan {
    pub id: PlanId,
    pub steps: Vec<RemedyStep>,
    pub required: Vec<RequiredRuling>,
}

impl ExecutableRemedyPlan {
    /// Does this plan only declare a marked spawn's return? Such a plan asks no authority.
    pub fn declares_only(&self) -> bool {
        matches!(self.steps.as_slice(), [RemedyStep::Return(_)])
    }

    /// May the runtime apply this plan at its block, under `auto_apply`, with rulings only by
    /// authorities `rules` accepts? Such a plan treats no result, rewrites no argument and
    /// declares no return. Under [`AutoApply::RulingsOnly`] it accepts a narrowing only within
    /// `declared`, the raw floor the parent declared on this trajectory's return ([`raw_floor`]):
    /// the parent already chose to receive that label as it stands, so the block would only
    /// stall a child, often a background one, on a choice made for it.
    pub(crate) fn auto_applies(
        &self,
        auto_apply: AutoApply,
        declared: Option<&Floor>,
        rules: impl Fn(&AuthorityName) -> bool,
    ) -> bool {
        !self.steps.is_empty()
            && self.steps.iter().all(|step| match step {
                RemedyStep::Authorize(authority) => rules(authority),
                RemedyStep::Accept(narrowing) => match auto_apply {
                    AutoApply::RulingsAndAccept => true,
                    AutoApply::RulingsOnly => declared.is_some_and(|floor| floor.holds(&narrowing.to)),
                },
                RemedyStep::Withhold | RemedyStep::Sanitize(_) | RemedyStep::Derive(_) | RemedyStep::Return(_) => false,
            })
    }

    /// The narrowing this plan asks the agent to accept, where its route carries one.
    /// A raw release path orders that acceptance before its rulings; an output-sanitizer path
    /// accepts no residual up front and has none here.
    pub fn narrowing(&self) -> Option<&Narrowing> {
        self.steps.iter().find_map(|step| match step {
            RemedyStep::Accept(narrowing) => Some(narrowing),
            RemedyStep::Authorize(_)
            | RemedyStep::Withhold
            | RemedyStep::Sanitize(_)
            | RemedyStep::Derive(_)
            | RemedyStep::Return(_) => None,
        })
    }

    pub fn withholds_output(&self) -> bool {
        self.steps.iter().any(|step| matches!(step, RemedyStep::Withhold))
    }

    pub fn output_remedy(&self) -> Option<OutputRemedy> {
        self.steps.iter().find_map(|step| match step {
            RemedyStep::Withhold => Some(OutputRemedy::Withhold),
            RemedyStep::Sanitize(sanitizer) => Some(OutputRemedy::Sanitize(sanitizer.clone())),
            RemedyStep::Authorize(_) | RemedyStep::Accept(_) | RemedyStep::Derive(_) | RemedyStep::Return(_) => None,
        })
    }

    pub fn sanitizer(&self) -> Option<&SanitizerName> {
        self.steps.iter().find_map(|step| match step {
            RemedyStep::Sanitize(sanitizer) => Some(sanitizer),
            RemedyStep::Authorize(_)
            | RemedyStep::Accept(_)
            | RemedyStep::Withhold
            | RemedyStep::Derive(_)
            | RemedyStep::Return(_) => None,
        })
    }

    /// The return route this plan declares for a marked spawn's child, or `None` for a plan on
    /// an ordinary call.
    pub fn return_step(&self) -> Option<&ReturnRoute> {
        self.steps.iter().find_map(|step| match step {
            RemedyStep::Return(route) => Some(route),
            RemedyStep::Authorize(_)
            | RemedyStep::Accept(_)
            | RemedyStep::Withhold
            | RemedyStep::Sanitize(_)
            | RemedyStep::Derive(_) => None,
        })
    }

    /// The sanitizer this plan runs on the offer's own candidate, if it is a progress hop.
    /// A hop is exactly one `Derive` step and nothing else: it clears no requirement
    /// gap and settles no narrowing, so a plan pairing it with anything is not one this engine
    /// enumerates.
    pub fn hop(&self) -> Option<&SanitizerName> {
        hop_of(&self.steps, &self.required)
    }

    /// Does this plan reach the same release as `other`, apart from who rules on it?
    pub fn differs_only_in_rulings(&self, other: &ExecutableRemedyPlan) -> bool {
        fn route(plan: &ExecutableRemedyPlan) -> impl Iterator<Item = &RemedyStep> {
            plan.steps
                .iter()
                .filter(|step| !matches!(step, RemedyStep::Authorize(_)))
        }
        route(self).eq(route(other))
    }

    /// Does executing this plan consult `authority`? The one home of the predicate: a
    /// denial consumes every offered plan naming the denying authority for this rendered call.
    pub fn names_authority(&self, authority: &AuthorityName) -> bool {
        self.required.iter().any(|required| &required.authority == authority)
    }
}

fn hop_of<'a>(steps: &'a [RemedyStep], required: &[RequiredRuling]) -> Option<&'a SanitizerName> {
    match steps {
        [RemedyStep::Derive(sanitizer)] if required.is_empty() => Some(sanitizer),
        _ => None,
    }
}

/// An id-less redispatch recommendation: the named tool and the displayed
/// gaps its own contribution clears. The validating constructor is the only way to build one, so
/// an empty claim or a gap species redispatch cannot clear is unrepresentable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RedispatchPlan {
    tool: ToolName,
    clears: Vec<Gap>,
}

impl RedispatchPlan {
    /// `None` unless at least one gap is claimed and every claimed gap is a `prior(k)`, the one
    /// redispatch shape.
    pub fn new(tool: ToolName, clears: Vec<Gap>) -> Option<RedispatchPlan> {
        let valid = !clears.is_empty() && clears.iter().all(|gap| matches!(gap, Gap::Prior(_)));
        valid.then_some(RedispatchPlan { tool, clears })
    }

    pub fn tool(&self) -> &ToolName {
        &self.tool
    }

    pub fn clears(&self) -> &[Gap] {
        &self.clears
    }
}

/// One way out of a block. A plan with an engine-side step is an executable object with
/// an id, run through `execute_remedy_plan`; one without names a call the agent makes for itself
/// and carries no id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemedyPlan {
    Executable(ExecutableRemedyPlan),
    Redispatch(RedispatchPlan),
}

impl RemedyPlan {
    pub fn executable(&self) -> Option<&ExecutableRemedyPlan> {
        match self {
            RemedyPlan::Executable(plan) => Some(plan),
            RemedyPlan::Redispatch(_) => None,
        }
    }
}

/// A block with its remedies attached: the raw gaps/narrowing, the one remedy list, and the
/// advisory fork hint. [`PlannedBlock::is_curable`] is the security-relevant verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedBlock {
    pub raw: RawBlock,
    pub plans: Vec<RemedyPlan>,
    /// Advice, never a remedy: a child begins at the same label, so a fork cures no requirement.
    /// Kept out of `plans` so the emptiness assertion stays about remedies.
    pub fork_advice: Option<ForkAdvice>,
    /// Advice, never a remedy: what accepting the block's narrowing does to the rest of the
    /// policy's argument-free tools. `None` when nothing narrows, or nothing gets worse and no tool is labeled per call.
    pub narrowing_impact: Option<NarrowingImpact>,
    /// The built-in levels the block's recipient comparisons read that no source and no
    /// principal answers in this session: each such comparison failed for want of members.
    pub unanswerable: Vec<ChainAudience>,
}

/// How a narrowing moves the policy's argument-free tools, judged on the current history and by
/// the rules a call can select, never by one behind a rule that matches every call:
/// `sign_off` names the tools that start needing an authority and `blocked` the tools that
/// lose every authority and input sanitizer that could clear them. `recipient_checked` names the tools
/// with a declared variant that checks recipients from its arguments against an audience this
/// narrowing reduces; they are not judged, since the verdict depends on the recipients.
/// `per_call` names each contract an Annotator labels per call, the wildcard `*` among them, once
/// each; they are not judged either, since their labels exist only per call.
/// `unanswerable` names each built-in level the narrowed audience brings in that no source and
/// no principal answers in this session: accepting is one-way, and every later check that
/// needs that level's members fails.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NarrowingImpact {
    pub sign_off: Vec<ToolName>,
    pub blocked: Vec<ToolName>,
    pub recipient_checked: Vec<ToolName>,
    pub per_call: Vec<ToolName>,
    pub unanswerable: Vec<ChainAudience>,
}

/// Advice, never a remedy, on delegating a blocked call to a child. The planner decides which
/// situation the block is in; the harness spells it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForkAdvice {
    /// Only requirement gaps: a child starts at the same label, so delegation clears nothing.
    SameLabel,
    /// The block narrows this trajectory. `sanitized_return` when a return sanitizer this
    /// trajectory may declare takes the narrowed value and hands back one this trajectory
    /// receives unchanged: it admits the narrowed label, and its derivation holds at the
    /// current label on every dimension.
    /// `preserving_output` when an output sanitizer this block offers derives a label this
    /// trajectory receives unchanged, so its plan clears the narrowing without accepting it.
    Narrowing {
        standing: FloorStanding,
        sanitized_return: bool,
        preserving_output: bool,
    },
}

/// Where a narrowing stands against the floor a fork set on this trajectory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FloorStanding {
    /// No floor bounds it — a root, or a child whose parent takes no return — and a child can
    /// take the change in its place.
    Unbound,
    /// The floor permits the change: the parent declared it to be accepted here, and a child
    /// under the same floor gains nothing.
    Within,
    /// The floor refuses the change here and in every child whose return crosses under it.
    /// `redeclare` is the floor the parent could declare instead so the change holds: the
    /// current floor met with the narrowed label, or `None` where the parent's own floor
    /// refuses that declaration. Advice to relay, never a remedy: the child cannot lower its floor.
    Below { redeclare: Option<Label> },
}

impl PlannedBlock {
    /// Is any remedy available? **Empty is a proof no plan exists** over the implemented remedy
    /// subset — the assertion concerns requirement gaps and narrowing. Fork
    /// advice is not a remedy and never enters this verdict.
    pub fn is_curable(&self) -> bool {
        !self.plans.is_empty()
    }
}

/// One refused call as planning receives it: the call, the contract its check resolved,
/// the block that check found, and the stage and role it was found at. The contract is
/// carried rather than looked up again — an empty plan set is read as a proof that the
/// block is unliftable, and a lookup that missed would have said the same thing.
pub(crate) struct BlockedCall<'a> {
    pub(crate) call: &'a ResolvedCall,
    pub(crate) contract: &'a ToolAnnotation,
    pub(crate) raw: &'a RawBlock,
    pub(crate) stage: &'a CallStage,
    pub(crate) role: CallRole,
    /// The host's call occurrence the blocked proposal was: which declarations stand for it.
    pub(crate) occurrence: Option<&'a crate::value::CallOccurrence>,
}

/// Plan the remedies for a raw block. Emits the executable plans when the block clears in one
/// atomic step, and every direct redispatch when only a prior tool call unlocks it. Both land in
/// the one `plans` list; fork advice is separate and never a remedy.
/// See the module docs for the direct-clearing model. A hard block plans nothing.
pub(crate) fn plan(
    registry: &Registry,
    views: &Views,
    blocked: BlockedCall<'_>,
    context: &MembershipContext<'_>,
) -> Result<PlannedBlock, MembershipNeeded> {
    plan_after(
        registry,
        views,
        blocked,
        &crate::basis::BasisAdvance::default(),
        context,
    )
}

/// [`plan`] where the deciding act lands, once `advance` has applied: a declaration that act
/// stales is offered again, as the spend that act makes no longer reads it as current.
pub(crate) fn plan_after(
    registry: &Registry,
    views: &Views,
    blocked: BlockedCall<'_>,
    advance: &crate::basis::BasisAdvance,
    context: &MembershipContext<'_>,
) -> Result<PlannedBlock, MembershipNeeded> {
    match blocked.raw.is_hard() {
        true => Ok(PlannedBlock {
            raw: blocked.raw.clone(),
            plans: Vec::new(),
            fork_advice: None,
            narrowing_impact: None,
            unanswerable: unanswerable_levels(&views.current_label(), blocked.raw, context),
        }),
        false => planned(registry, views, blocked, advance, context),
    }
}

/// The built-in levels the block's `includes` gaps compared that this session can never answer:
/// the recipients' level and the label's, when either is unmapped.
fn unanswerable_levels(current: &Label, raw: &RawBlock, context: &MembershipContext<'_>) -> Vec<ChainAudience> {
    let mut compared = raw
        .requirement_gaps
        .iter()
        .filter_map(|gap| match gap {
            Gap::Includes {
                recipients: DeclaredAudience::Union(clause),
            } => Some(clause.chain()),
            _ => None,
        })
        .peekable();
    if compared.peek().is_none() {
        return Vec::new();
    }
    let levels: BTreeSet<ChainAudience> = compared
        .flatten()
        .chain(current.audience.clauses().filter_map(Clause::chain))
        .filter(|level| context.expansions.unmapped().contains(level))
        .collect();
    levels.into_iter().collect()
}

fn planned(
    registry: &Registry,
    views: &Views,
    blocked: BlockedCall<'_>,
    advance: &crate::basis::BasisAdvance,
    context: &MembershipContext<'_>,
) -> Result<PlannedBlock, MembershipNeeded> {
    let BlockedCall {
        call,
        contract,
        raw,
        stage,
        role,
        occurrence,
    } = blocked;
    let current = views.current_label();
    let no_denials = BTreeSet::new();
    let denied = views.denied_authorities(&call.digest()).unwrap_or(&no_denials);

    let has_committed = |kind: &EffectKind| views.has_effect(kind);
    let has_reserved = |kind: &EffectKind| views.has_reservation(kind);
    let floor = floor_of(registry, views);
    let mut plans: Vec<RemedyPlan> = enumerate_plans(
        registry,
        contract,
        &current,
        &has_committed,
        &has_reserved,
        call,
        stage,
        role,
        Declaring::of(role, views, call, occurrence, advance),
        denied,
        floor.as_ref(),
        context,
    )?
    .into_iter()
    .filter(|plan| !denied.iter().any(|authority| plan.names_authority(authority)))
    .map(RemedyPlan::Executable)
    .collect();

    let terminal = |plan: &RemedyPlan| plan.executable().is_some_and(|plan| plan.hop().is_none());
    if !plans.iter().any(terminal) && !raw.requirement_gaps.is_empty() {
        plans.extend(
            direct_redispatches(registry, raw)
                .into_iter()
                .map(RemedyPlan::Redispatch),
        );
    }
    let fork_advice = match (role, &raw.narrowing) {
        (CallRole::MarkedSpawn(_), _) => None,
        (_, None) => Some(ForkAdvice::SameLabel),
        (_, Some(narrowing)) => Some(ForkAdvice::Narrowing {
            standing: match &floor {
                None => FloorStanding::Unbound,
                Some(floor) if floor.holds(&narrowing.to) => FloorStanding::Within,
                Some(floor) => FloorStanding::Below {
                    redeclare: redeclared_floor(registry, views, floor, &narrowing.to),
                },
            },
            sanitized_return: preserving_return_exists(registry, &current, narrowing, floor.as_ref(), context),
            preserving_output: preserving_output_offered(
                registry,
                contract,
                &call.output_label(contract),
                &current,
                &plans,
                context,
            ),
        }),
    };
    let narrowing_impact = raw.narrowing.as_ref().and_then(|narrowing| {
        narrowing_impact(
            registry,
            narrowing,
            &contract.emits,
            floor.as_ref(),
            &has_committed,
            &has_reserved,
            context,
        )
    });
    Ok(PlannedBlock {
        raw: raw.clone(),
        plans,
        fork_advice,
        narrowing_impact,
        unanswerable: unanswerable_levels(&current, raw, context),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Standing {
    Clear,
    SignOff,
    Blocked,
}

/// Each argument-free variant judged by the planner's one-stage remedies before and after the narrowing;
/// a tool counts by its worst variant. Reads a fresh `Expansions` that keeps only the session's
/// unanswerable levels, so a membership not yet answered drops the variant instead of asking,
/// one never answerable fails the check, and the operation's evidence stays untouched.
fn narrowing_impact(
    registry: &Registry,
    narrowing: &Narrowing,
    emits: &EffectSet,
    floor: Option<&Floor>,
    has_committed: &impl Fn(&EffectKind) -> bool,
    has_reserved: &impl Fn(&EffectKind) -> bool,
    context: &MembershipContext<'_>,
) -> Option<NarrowingImpact> {
    let unmapped = context.expansions.unmapped();
    let levels = |audience: &Audience| audience.clauses().filter_map(Clause::chain).collect::<Vec<_>>();
    let before = levels(&narrowing.from.audience);
    let unanswerable: Vec<ChainAudience> = levels(&narrowing.to.audience)
        .into_iter()
        .filter(|level| !before.contains(level) && unmapped.contains(level))
        .collect();
    let unanswered = Expansions::default().with_unmapped(unmapped.iter().copied());
    let context = MembershipContext::new(context.within, context.providers, &unanswered);
    let accepted = |kind: &EffectKind| emits.contains(kind) || has_committed(kind);
    let standing = |tool: &StaticAnnotation<'_>, label: &Label, has_committed: &dyn Fn(&EffectKind) -> bool| {
        let annotation = tool.annotation();
        let block = match check::evaluate_static(tool, label, &has_committed, has_reserved, &context) {
            Ok(block) => block,
            // A recipient check on a label holding an unanswerable level fails outright, so
            // what is still asked here is a membership this session could answer.
            Err(_) => return None,
        };
        let gaps = &block.requirement_gaps;
        let mut needs = NeededAtoms::default();
        let settles = !narrowing_remedies(
            registry,
            label,
            annotation,
            &annotation.output_label(),
            block.narrowing.as_ref(),
            floor,
            &context,
            &mut needs,
        )
        .is_empty();
        let held = |gap: &Gap, needs: &mut NeededAtoms| {
            registry.authorities().iter().fold(false, |held, authority| {
                held | needs.holds(gap_cover(authority, gap, &annotation.tags, &context))
            })
        };
        let covered = |needs: &mut NeededAtoms| {
            // Every gap and authority is read, so an undecided cover drops the variant whatever the order.
            gaps.iter().fold(true, |all, gap| held(gap, needs) & all)
        };
        // An input hop, or another tool's call for a `prior` gap no authority waives, is a route
        // outside this one-stage view.
        let redispatch =
            |needs: &mut NeededAtoms| gaps.iter().any(|gap| matches!(gap, Gap::Prior(_)) && !held(gap, needs));
        let hops = |needs: &mut NeededAtoms| {
            !input_hops(
                registry,
                annotation,
                &CallStage::default(),
                CallRole::Ordinary,
                gaps,
                label,
                &context,
                needs,
            )
            .is_empty()
        };
        let standing = if settles && gaps.is_empty() {
            Some(Standing::Clear)
        } else if redispatch(&mut needs) || hops(&mut needs) {
            None
        } else if settles && covered(&mut needs) {
            Some(Standing::SignOff)
        } else {
            Some(Standing::Blocked)
        };
        needs.refuse_if_any().ok()?;
        standing
    };
    let mut impact = NarrowingImpact {
        sign_off: Vec::new(),
        blocked: Vec::new(),
        recipient_checked: Vec::new(),
        per_call: Vec::new(),
        unanswerable,
    };
    let audience_narrows = narrowing.to.audience != narrowing.from.audience;
    for name in registry.tool_names() {
        if audience_narrows
            && registry
                .reachable_variants(name)
                .filter_map(ToolDeclaration::declared)
                .any(ToolAnnotation::reads_recipients)
        {
            impact.recipient_checked.push(name.clone());
        }
        let Some((before, after)) = registry
            .reachable_variants(name)
            .filter_map(ToolDeclaration::declared)
            .filter_map(|tool| StaticAnnotation::of(tool).ok())
            .filter_map(|tool| {
                Some((
                    standing(&tool, &narrowing.from, has_committed)?,
                    standing(&tool, &narrowing.to, &accepted)?,
                ))
            })
            .reduce(|(before, after), (next_before, next_after)| (before.max(next_before), after.max(next_after)))
        else {
            continue;
        };
        match after {
            _ if after <= before => {}
            Standing::Blocked => impact.blocked.push(name.clone()),
            Standing::SignOff => impact.sign_off.push(name.clone()),
            Standing::Clear => {}
        }
    }
    for tool in registry.semantic_tools().map(|(_, tool)| tool) {
        if let ToolDeclaration::Annotated { name, .. } = tool
            && !impact.per_call.contains(name)
            // A name selector and the wildcard name no one tool, so no rule in front decides for them.
            && (!registry.declared(name)
                || registry.reachable_variants(name).any(|reached| std::ptr::eq(reached, tool)))
        {
            impact.per_call.push(name.clone());
        }
    }
    (!impact.sign_off.is_empty()
        || !impact.blocked.is_empty()
        || !impact.recipient_checked.is_empty()
        || !impact.per_call.is_empty()
        || !impact.unanswerable.is_empty())
    .then_some(impact)
}

/// How a call's return declaration enters its plans.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Declaring {
    /// An ordinary call, or a marked spawn whose declaration stands: no plan declares.
    No,
    /// A marked spawn with no declaration: each plan is one return route, with no authority
    /// and no settlement. The retry is planned on whatever else blocks it.
    Separately(crate::transition::SpawnKind),
}

impl Declaring {
    /// A declaration bound to another occurrence of the same call is that call's own: it does
    /// not stand for this one.
    pub(crate) fn of(
        role: CallRole,
        views: &Views,
        call: &ResolvedCall,
        occurrence: Option<&crate::value::CallOccurrence>,
        advance: &crate::basis::BasisAdvance,
    ) -> Declaring {
        match role {
            CallRole::MarkedSpawn(class)
                if views
                    .declaration_after(call, class.deferral, occurrence, advance)
                    .is_none() =>
            {
                Declaring::Separately(class.kind)
            }
            CallRole::MarkedSpawn(_) | CallRole::Ordinary => Declaring::No,
        }
    }
}

/// The executable plans of one stage over an explicit state: the branch's label and the
/// history predicates. The log supplies them for a live block; a recovery route supplies the
/// state it has reached (RMD-20). A membership read no pinned answer decides refuses the
/// whole enumeration with the union of every undecided atom, never a smaller menu.
///
/// A marked spawn's return declaration is never bundled with a gap's authority: an undeclared
/// spawn is offered the declarations alone, and once one stands its retry is planned on its
/// remaining gaps (see [`Declaring`]).
#[allow(clippy::too_many_arguments)]
pub(crate) fn enumerate_plans(
    registry: &Registry,
    contract: &ToolAnnotation,
    current: &Label,
    has_committed: &impl Fn(&EffectKind) -> bool,
    has_reserved: &impl Fn(&EffectKind) -> bool,
    call: &ResolvedCall,
    stage: &CallStage,
    role: CallRole,
    declaring: Declaring,
    denied: &BTreeSet<AuthorityName>,
    floor: Option<&Floor>,
    context: &MembershipContext<'_>,
) -> Result<Vec<ExecutableRemedyPlan>, MembershipNeeded> {
    let block = check::evaluate_state(
        contract,
        current,
        has_committed,
        has_reserved,
        check::CallReads::Resolved(call),
        stage,
        context,
    )?;
    if declaring == Declaring::No && block.requirement_gaps.is_empty() && block.narrowing.is_none() {
        return Ok(Vec::new());
    }

    let mut needs = NeededAtoms::default();
    let mut candidates: Vec<PlanCandidate> = input_hops(
        registry,
        contract,
        stage,
        role,
        &block.requirement_gaps,
        current,
        context,
        &mut needs,
    )
    .into_iter()
    .map(|sanitizer| PlanCandidate {
        steps: vec![RemedyStep::Derive(sanitizer)],
        required: Vec::new(),
    })
    .collect();
    if let Some(assignments) =
        enumerate_assignments(registry, &block.requirement_gaps, &contract.tags, context, &mut needs)
    {
        let settlements = narrowing_remedies(
            registry,
            current,
            contract,
            &call.output_label(contract),
            block.narrowing.as_ref(),
            floor,
            context,
            &mut needs,
        );
        for required in assignments {
            for settlement in &settlements {
                let mut steps: Vec<RemedyStep> = match settlement {
                    NarrowingSettlement::Accept(narrowing) => vec![RemedyStep::Accept(narrowing.clone())],
                    NarrowingSettlement::Withhold => vec![RemedyStep::Withhold],
                    NarrowingSettlement::Nothing | NarrowingSettlement::Sanitize(_) => Vec::new(),
                };
                steps.extend(required.iter().map(|r| RemedyStep::Authorize(r.authority.clone())));
                if let NarrowingSettlement::Sanitize(sanitizer) = settlement {
                    steps.push(RemedyStep::Sanitize(sanitizer.clone()));
                }
                candidates.push(PlanCandidate {
                    steps,
                    required: required.clone(),
                });
            }
        }
    }
    needs.refuse_if_any()?;
    // An undeclared spawn is offered its declarations alone, where its other gaps have a plan.
    // A plan naming an authority that denied this call does not count: the caller drops it.
    if let Declaring::Separately(kind) = declaring {
        let unblocked = block.requirement_gaps.is_empty() && block.narrowing.is_none();
        let planned = candidates.iter().any(|candidate| {
            !candidate
                .required
                .iter()
                .any(|ruling| denied.contains(&ruling.authority))
        });
        if !unblocked && !planned {
            return Ok(Vec::new());
        }
        candidates = return_options(registry, current, floor, kind)
            .into_iter()
            .map(|route| PlanCandidate {
                steps: vec![RemedyStep::Return(route)],
                required: Vec::new(),
            })
            .collect();
    }
    Ok(least_mandate_first(
        registry,
        &block.requirement_gaps,
        candidates,
        &check::forwarded_label(contract).audience,
        context,
    )
    .into_iter()
    .enumerate()
    .map(|(position, candidate)| ExecutableRemedyPlan {
        id: PlanId(position as u32),
        steps: candidate.steps,
        required: candidate.required,
    })
    .collect())
}

/// The membership atoms enumeration read without a pinned answer, aggregated across every
/// read actually performed. Enumeration never treats an undecided read as an inapplicable
/// remedy: the atoms collect here and the whole enumeration refuses with their union, so a
/// missing answer is an ask, never a silently smaller menu.
#[derive(Default)]
pub(crate) struct NeededAtoms(BTreeSet<SymbolicAtom>);

impl NeededAtoms {
    pub(crate) fn absorb(&mut self, needed: MembershipNeeded) {
        self.0.extend(needed.needed);
    }

    /// Does the read hold? An undecided read is absorbed and counts as not holding.
    fn holds(&mut self, evaluation: Evaluation) -> bool {
        match evaluation {
            Evaluation::Holds => true,
            Evaluation::Fails => false,
            Evaluation::Needs(needed) => {
                self.absorb(needed);
                false
            }
        }
    }

    /// The read's answer. An undecided read is absorbed and answers nothing.
    fn take<T>(&mut self, read: Result<Option<T>, MembershipNeeded>) -> Option<T> {
        read.unwrap_or_else(|needed| {
            self.absorb(needed);
            None
        })
    }

    pub(crate) fn refuse_if_any(self) -> Result<(), MembershipNeeded> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(MembershipNeeded {
                needed: self.0.into_iter().collect(),
            })
        }
    }
}

struct PlanCandidate {
    steps: Vec<RemedyStep>,
    required: Vec<RequiredRuling>,
}

impl PlanCandidate {
    fn hop(&self) -> Option<&SanitizerName> {
        hop_of(&self.steps, &self.required)
    }
}

fn least_mandate_first(
    registry: &Registry,
    gaps: &[Gap],
    candidates: Vec<PlanCandidate>,
    forwarded: &Audience,
    context: &MembershipContext<'_>,
) -> Vec<PlanCandidate> {
    let reads = RankingReads::resolve(registry, gaps, &candidates, forwarded);
    // Each candidate's power on each gap, computed once: the selection compares them many times.
    let powers: Vec<Vec<GapPower<'_>>> = candidates
        .iter()
        .map(|candidate| {
            gaps.iter()
                .map(|gap| assigned_power(registry, candidate, gap, &reads, context.within))
                .collect()
        })
        .collect();
    let mut ordered: Vec<usize> = Vec::with_capacity(candidates.len());
    let mut used = vec![false; candidates.len()];
    for _ in 0..candidates.len() {
        let next = (0..candidates.len())
            .filter(|&index| !used[index])
            .find(|&index| {
                (0..candidates.len())
                    .filter(|&other| !used[other] && other != index)
                    .all(|other| !plan_precedes(&powers[other], &powers[index], context.within))
            })
            .expect("a finite strict partial order has a minimal element");
        used[next] = true;
        ordered.push(next);
    }
    let mut slots: Vec<Option<PlanCandidate>> = candidates.into_iter().map(Some).collect();
    ordered
        .into_iter()
        .map(|index| slots[index].take().expect("each candidate is selected once"))
        .collect()
}

fn plan_precedes(a: &[GapPower<'_>], b: &[GapPower<'_>], within: &WithinAssertions) -> bool {
    let mut strictly_less = false;
    for (a, b) in a.iter().zip(b) {
        match gap_power_cmp(a, b, within) {
            Some(Ordering::Less) => strictly_less = true,
            Some(Ordering::Equal) => {}
            Some(Ordering::Greater) | None => return false,
        }
    }
    strictly_less
}

pub(crate) enum GapPower<'a> {
    None,
    Substitution(&'a Audience),
    Ruling(RulingPower<'a>),
}

/// The part of an assigned authority's mandate that ranks its ruling on one gap, resolved once
/// so that ranking compares it without re-reading the mandate.
pub(crate) enum RulingPower<'a> {
    Trust(crate::label::Trust),
    Readers(&'a Audience),
    Waivers(BTreeSet<&'a EffectKind>),
    Attention(&'a Attends),
}

impl<'a> RulingPower<'a> {
    /// `reader_ceiling` is the resolved ceiling, read only for an `includes` gap.
    pub(crate) fn of(gap: &Gap, mandate: &'a Mandate, reader_ceiling: Option<&'a Audience>) -> RulingPower<'a> {
        match gap {
            Gap::TrustFloor { .. } => RulingPower::Trust(
                mandate
                    .trust_ceiling
                    .expect("a competent trust-floor authority declares a trust ceiling"),
            ),
            Gap::Includes { .. } => {
                RulingPower::Readers(reader_ceiling.expect("a competent includes authority declares a reader ceiling"))
            }
            Gap::NoPrior(_) => RulingPower::Waivers(mandate.waivers.iter().collect()),
            Gap::Prior(_) => RulingPower::Waivers(mandate.prior_waivers.iter().collect()),
            Gap::Attention(_) => RulingPower::Attention(&mandate.attends),
        }
    }
}

struct RankingReads<'a> {
    ceilings: BTreeMap<&'a AuthorityName, Option<Audience>>,
    targets: BTreeMap<&'a SanitizerName, Audience>,
}

impl<'a> RankingReads<'a> {
    /// A substitution's power is its target met with what the call forwards: the hop replaces
    /// the arguments only, as the route ranking reads it.
    fn resolve(
        registry: &'a Registry,
        gaps: &[Gap],
        candidates: &'a [PlanCandidate],
        forwarded: &Audience,
    ) -> RankingReads<'a> {
        let mut reads = RankingReads {
            ceilings: BTreeMap::new(),
            targets: BTreeMap::new(),
        };
        if !gaps.iter().any(|gap| matches!(gap, Gap::Includes { .. })) {
            return reads;
        }
        for candidate in candidates {
            for required in &candidate.required {
                if required.covers.iter().any(|gap| matches!(gap, Gap::Includes { .. })) {
                    reads.ceilings.entry(&required.authority).or_insert_with(|| {
                        registry
                            .authority(&required.authority)
                            .expect("assignments name only registered authorities")
                            .mandate
                            .reader_ceiling
                            .as_ref()
                            .map(Audience::of_declared)
                    });
                }
            }
            if let Some(sanitizer) = candidate.hop() {
                let transition = &registry
                    .sanitizer(sanitizer)
                    .expect("hops name only registered sanitizers")
                    .transition;
                if let DeclaredTransition::Audience { to, .. } = transition {
                    reads
                        .targets
                        .entry(sanitizer)
                        .or_insert_with(|| Audience::of_declared(to).combine(forwarded));
                }
            }
        }
        reads
    }
}

fn assigned_power<'a>(
    registry: &'a Registry,
    candidate: &'a PlanCandidate,
    gap: &Gap,
    reads: &'a RankingReads<'a>,
    within: &WithinAssertions,
) -> GapPower<'a> {
    if let Some(required) = candidate.required.iter().find(|ruling| ruling.covers.contains(gap)) {
        let mandate = &registry
            .authority(&required.authority)
            .expect("assignments name only registered authorities")
            .mandate;
        let reader_ceiling = match gap {
            Gap::Includes { .. } => reads
                .ceilings
                .get(&required.authority)
                .expect("every authority assigned to an includes gap resolved its ceiling")
                .as_ref(),
            _ => None,
        };
        return GapPower::Ruling(RulingPower::of(gap, mandate, reader_ceiling));
    }
    let (Some(sanitizer), Gap::Includes { recipients }) = (candidate.hop(), gap) else {
        return GapPower::None;
    };
    match reads.targets.get(sanitizer) {
        // A trust hop clears no `includes` gap. The ranking derives from policy facts only,
        // so an underivable inclusion ranks as no power — order, never admission.
        None => GapPower::None,
        Some(to) if Audience::of_declared(recipients).derives_within_audience(to, within) => GapPower::Substitution(to),
        Some(_) => GapPower::None,
    }
}

pub(crate) fn gap_power_cmp(a: &GapPower<'_>, b: &GapPower<'_>, within: &WithinAssertions) -> Option<Ordering> {
    match (a, b) {
        (GapPower::None, GapPower::None) => Some(Ordering::Equal),
        (GapPower::None, _) => Some(Ordering::Less),
        (_, GapPower::None) => Some(Ordering::Greater),
        (GapPower::Substitution(a), GapPower::Substitution(b)) => inclusion_cmp(
            a.derives_within_audience(b, within),
            b.derives_within_audience(a, within),
        ),
        (GapPower::Substitution(_), GapPower::Ruling(_)) => Some(Ordering::Less),
        (GapPower::Ruling(_), GapPower::Substitution(_)) => Some(Ordering::Greater),
        (GapPower::Ruling(a), GapPower::Ruling(b)) => match (a, b) {
            (RulingPower::Trust(a), RulingPower::Trust(b)) => Some(a.cmp(b)),
            (RulingPower::Readers(a), RulingPower::Readers(b)) => inclusion_cmp(
                a.derives_within_audience(b, within),
                b.derives_within_audience(a, within),
            ),
            (RulingPower::Waivers(a), RulingPower::Waivers(b)) => inclusion_cmp(a.is_subset(b), b.is_subset(a)),
            (RulingPower::Attention(a), RulingPower::Attention(b)) => inclusion_cmp(a.within(b), b.within(a)),
            _ => unreachable!("two rulings compared on one gap resolve the same power"),
        },
    }
}

pub(crate) fn inclusion_cmp(a_in_b: bool, b_in_a: bool) -> Option<Ordering> {
    match (a_in_b, b_in_a) {
        (true, true) => Some(Ordering::Equal),
        (true, false) => Some(Ordering::Less),
        (false, true) => Some(Ordering::Greater),
        (false, false) => None,
    }
}

fn enumerate_assignments(
    registry: &Registry,
    gaps: &[Gap],
    tags: &[TagName],
    context: &MembershipContext<'_>,
    needs: &mut NeededAtoms,
) -> Option<Vec<Vec<RequiredRuling>>> {
    let mut choices: Vec<Vec<&AuthorityName>> = Vec::with_capacity(gaps.len());
    for gap in gaps {
        let competent: Vec<&AuthorityName> = registry
            .authorities()
            .iter()
            .filter(|authority| needs.holds(gap_cover(authority, gap, tags, context)))
            .map(|authority| &authority.name)
            .collect();
        if competent.is_empty() {
            return None;
        }
        choices.push(competent);
    }

    let mut assignments: Vec<Vec<RequiredRuling>> = Vec::new();
    let mut assignment = vec![0usize; choices.len()];
    loop {
        // Group this combination's per-gap choices into per-authority covers, in gap order.
        let mut required: Vec<RequiredRuling> = Vec::new();
        for (index, gap) in gaps.iter().enumerate() {
            let authority = choices[index][assignment[index]].clone();
            match required.iter_mut().find(|r| r.authority == authority) {
                Some(existing) => existing.covers.push(gap.clone()),
                None => required.push(RequiredRuling {
                    authority,
                    covers: vec![gap.clone()],
                }),
            }
        }
        if !assignments.contains(&required) {
            assignments.push(required);
        }
        // Odometer over the per-gap choice indices.
        let mut position = choices.len();
        loop {
            if position == 0 {
                return Some(assignments);
            }
            position -= 1;
            assignment[position] += 1;
            if assignment[position] < choices[position].len() {
                break;
            }
            assignment[position] = 0;
        }
    }
}

/// One way a block's narrowing settles: the agent accepts it, withholds the result, or binds an
/// output sanitizer. A sanitizer withholds the raw result, and the confined stage settles any
/// residual its relabel cannot shed. These choices are mutually exclusive. A block with no
/// narrowing settles nothing. The settlement carries *what* is settled; [`enumerate_plans`]
/// composes it into the canonical step order.
#[derive(PartialEq)]
enum NarrowingSettlement {
    Nothing,
    Accept(Narrowing),
    Withhold,
    Sanitize(SanitizerName),
}

/// The ways this block's narrowing can be settled: acceptance where the fork's floor permits it,
/// withholding when the integration confines the result, then one settlement per applicable
/// output sanitizer in registry name order. A block with no narrowing yields one empty settlement,
/// so the caller's cross product still produces the plain authority plans. A narrowing below the
/// floor keeps every other plan and loses only the acceptance: the child cannot take what its
/// parent will not receive. `output` is the label the call returns, which a sanitizer derives from.
#[allow(clippy::too_many_arguments)]
fn narrowing_remedies(
    registry: &Registry,
    current: &Label,
    contract: &ToolAnnotation,
    output: &Label,
    narrowing: Option<&Narrowing>,
    floor: Option<&Floor>,
    context: &MembershipContext<'_>,
    needs: &mut NeededAtoms,
) -> Vec<NarrowingSettlement> {
    let Some(narrowing) = narrowing else {
        return vec![NarrowingSettlement::Nothing];
    };
    let mut settlements = Vec::new();
    if floor.is_none_or(|floor| floor.holds(&narrowing.to)) {
        settlements.push(NarrowingSettlement::Accept(narrowing.clone()));
    }
    if !registry.profile().confines_result(&contract.name) {
        return settlements;
    }
    if !contract.emits.is_empty() {
        settlements.push(NarrowingSettlement::Withhold);
    }
    for (sanitizer, _) in output_derivations(registry.sanitizers(), &contract.tags, output, context, needs) {
        if sanitized_commit(current, output, sanitizer).is_none() {
            continue;
        }
        settlements.push(NarrowingSettlement::Sanitize(sanitizer.name.clone()));
    }
    settlements
}

/// Is a prepared approval's settlement of the call's narrowing — its acceptance, or the output
/// remedy it binds — one the current rules offer for `narrowing` now? An offer that still awaits
/// membership answers asks for them.
#[allow(clippy::too_many_arguments)]
pub(crate) fn settles_narrowing(
    registry: &Registry,
    views: &Views,
    contract: &ToolAnnotation,
    call: &ResolvedCall,
    narrowing: Option<&Narrowing>,
    acceptance: Option<&Narrowing>,
    output: Option<&OutputRemedy>,
    context: &MembershipContext<'_>,
) -> Result<bool, MembershipNeeded> {
    let settlement = match (acceptance, output) {
        (None, None) => NarrowingSettlement::Nothing,
        (Some(accepted), None) => NarrowingSettlement::Accept(accepted.clone()),
        (None, Some(OutputRemedy::Withhold)) => NarrowingSettlement::Withhold,
        (None, Some(OutputRemedy::Sanitize(sanitizer))) => NarrowingSettlement::Sanitize(sanitizer.clone()),
        (Some(_), Some(_)) => return Ok(false),
    };
    let mut needs = NeededAtoms::default();
    let offered = narrowing_remedies(
        registry,
        &views.current_label(),
        contract,
        &call.output_label(contract),
        narrowing,
        floor_of(registry, views).as_ref(),
        context,
        &mut needs,
    );
    needs.refuse_if_any()?;
    Ok(offered.contains(&settlement))
}

/// Every input-substitution progress hop this call stage offers, in registry name order. A
/// substitution replaces the arguments only, so a hop is offered where its derived label, met
/// with what the call forwards, clears a recipient — exactly as the check reads it.
#[allow(clippy::too_many_arguments)]
fn input_hops(
    registry: &Registry,
    contract: &ToolAnnotation,
    stage: &CallStage,
    role: CallRole,
    gaps: &[Gap],
    current: &Label,
    context: &MembershipContext<'_>,
    needs: &mut NeededAtoms,
) -> Vec<SanitizerName> {
    if matches!(role, CallRole::MarkedSpawn(_)) {
        return Vec::new();
    }
    if !gaps.iter().any(|gap| matches!(gap, Gap::Includes { .. })) {
        return Vec::new();
    }
    let released = stage.released(current);
    let forwarded = check::forwarded_label(contract);
    registry
        .sanitizers()
        .filter(|sanitizer| !stage.lineage().contains(&sanitizer.name))
        .filter(|sanitizer| {
            // An undecided admission or clearing joins the aggregate refusal instead of
            // shrinking the menu.
            needs
                .take(sanitizer.derive_input(&released, &contract.tags, context))
                .is_some_and(|derived| clears_a_recipient(&derived.combine(&forwarded), gaps, context, needs))
        })
        .map(|sanitizer| sanitizer.name.clone())
        .collect()
}

/// Does a validated substitution strictly improve the call candidate it replaces?
pub(crate) fn substitution_helps(before: &RawBlock, after: &check::CheckOutcome) -> bool {
    let after = match after {
        check::CheckOutcome::Allow => return !before.requirement_gaps.is_empty(),
        check::CheckOutcome::Block(raw) => raw,
    };
    after.requirement_gaps.len() < before.requirement_gaps.len()
        && after
            .requirement_gaps
            .iter()
            .all(|gap| before.requirement_gaps.contains(gap))
}

fn clears_a_recipient(derived: &Label, gaps: &[Gap], context: &MembershipContext<'_>, needs: &mut NeededAtoms) -> bool {
    gaps.iter().any(|gap| match gap {
        Gap::Includes { recipients } => needs.holds(derived.covers(recipients, context)),
        _ => false,
    })
}

/// Each of `sanitizers` other than the reserved attestation that derives an output from
/// `label`, with that derivation. An undecided derivation is absorbed into `needs`.
fn output_derivations<'r>(
    sanitizers: impl Iterator<Item = &'r Sanitizer>,
    tags: &[TagName],
    label: &Label,
    context: &MembershipContext<'_>,
    needs: &mut NeededAtoms,
) -> impl Iterator<Item = (&'r Sanitizer, Label)> {
    sanitizers
        .filter(|sanitizer| !sanitizer.name.is_attest_schema())
        .filter_map(move |sanitizer| {
            needs
                .take(sanitizer.derive_output(label, tags, context))
                .map(|derived| (sanitizer, derived))
        })
}

/// The established bound a sanitized dispatch of `contract` would commit at `current`, when such
/// a plan would be offered at all. `None` when the tool does not narrow here (no narrowing, so no
/// block and no plan to attach the sanitizer to) or when the relabel lands exactly where the raw
/// crossing would (a sanitizer that changes nothing about the merged outcome is not
/// offered). The one home of this arithmetic.
fn sanitized_commit(current: &Label, output: &Label, sanitizer: &Sanitizer) -> Option<Label> {
    let raw = current.combine(output);
    if &raw == current {
        return None;
    }
    let sanitized = current.combine(&sanitizer.transition.applied().derive(output));
    (sanitized != raw).then_some(sanitized)
}

/// Is a further output sanitizer helpful on a confined candidate?
pub(crate) fn confined_hop_helps(receiving: &Label, candidate: &Label, derived: &Label) -> bool {
    candidate.combine(derived) == *candidate && receiving.combine(derived) != receiving.combine(candidate)
}

/// The next stage of one confined candidate: a progress hop for every registered output
/// sanitizer that still helps, then acceptance of exactly the residual this candidate leaves
/// where the fork's floor permits it.
///
/// Total by construction once every membership read is answered, outside a fork: acceptance
/// is always available there, so a confined candidate is never stuck whatever the catalogue
/// holds, and no chain is precomputed — each hop persists one candidate and this runs again
/// from it. Inside a fork a candidate below the floor with no helpful hop stays withheld: the
/// child cannot take what its parent will not receive. An undecided membership read refuses the
/// stage with the aggregate of missing atoms instead of dropping hops. The order is presentation
/// only; hops come first because a hop costs the trajectory nothing and acceptance costs exactly
/// the residual.
#[allow(clippy::too_many_arguments)]
pub(crate) fn confined_stage(
    registry: &Registry,
    tags: &[TagName],
    receiving: &Label,
    candidate: &Label,
    residual: &Narrowing,
    lineage: &SanitizerLineage,
    views: &Views,
    context: &MembershipContext<'_>,
) -> Result<Vec<ExecutableRemedyPlan>, MembershipNeeded> {
    let mut needs = NeededAtoms::default();
    let mut plans: Vec<ExecutableRemedyPlan> = Vec::new();
    let unspent = registry
        .sanitizers()
        .filter(|sanitizer| !lineage.contains(&sanitizer.name));
    let hops = output_derivations(unspent, tags, candidate, context, &mut needs)
        .filter(|(_, derived)| confined_hop_helps(receiving, candidate, derived));
    for (sanitizer, _) in hops {
        plans.push(ExecutableRemedyPlan {
            id: PlanId(plans.len() as u32),
            steps: vec![RemedyStep::Derive(sanitizer.name.clone())],
            required: Vec::new(),
        });
    }
    needs.refuse_if_any()?;
    if floor_of(registry, views).is_none_or(|floor| floor.holds(&residual.to)) {
        plans.push(ExecutableRemedyPlan {
            id: PlanId(plans.len() as u32),
            steps: vec![RemedyStep::Accept(residual.clone())],
            required: Vec::new(),
        });
    }
    Ok(plans)
}

/// The lowest label a forked trajectory may hold and still return: its fork's floor met with
/// its parent's current label — the parent accepts nothing cleaner than it is now — and the
/// dimension the fork's sanitizer raises, which the floor does not bind. In a family whose
/// runtime accepts narrowings itself the floor is observed, never held: it binds no dimension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Floor {
    label: Label,
    raised: Option<crate::authority::Transition>,
    observed: bool,
}

impl Floor {
    pub(crate) fn new(label: Label, raised: Option<crate::authority::Transition>) -> Floor {
        Floor {
            label,
            raised,
            observed: false,
        }
    }

    pub(crate) fn label(&self) -> &Label {
        &self.label
    }

    /// The lowest trust a return declaration made under this floor may set: the floor's own
    /// trust, or the chain's bottom where the fork's sanitizer raises trust and leaves that
    /// dimension unbound.
    pub(crate) fn lowest_trust(&self) -> crate::label::Trust {
        match self.raised {
            Some(crate::authority::Transition::Trust { .. }) => crate::label::Trust::new(0),
            _ => self.label.trust,
        }
    }

    /// Does `label` stay at or above the floor on every dimension the floor binds? A
    /// dimension the fork's sanitizer raises is unbound: the derivation replaces it wholesale.
    pub(crate) fn holds(&self, label: &Label) -> bool {
        if self.observed {
            return true;
        }
        let meet = label.combine(&self.label);
        let trust_holds =
            matches!(self.raised, Some(crate::authority::Transition::Trust { .. })) || meet.trust == self.label.trust;
        let audience_holds = matches!(self.raised, Some(crate::authority::Transition::Audience { .. }))
            || meet.audience == self.label.audience;
        trust_holds && audience_holds
    }
}

/// The floor that binds this trajectory, or `None` for a root or a child whose parent takes no
/// return, which no floor bounds. A deferred return sets no floor of its own, so its child
/// stands under whatever binds its parent.
pub(crate) fn floor_of(registry: &Registry, views: &Views) -> Option<Floor> {
    let trajectory = views.trajectory();
    let parent = views.parent_of(trajectory)?;
    match views.return_policy_of(trajectory)? {
        ReturnPolicy::Void => None,
        ReturnPolicy::Deferred => floor_of(registry, &views.beside(parent)),
        ReturnPolicy::Crossing(policy) => {
            let raised = policy
                .sanitizer
                .as_ref()
                .and_then(|sanitizer| registry.sanitizer(&sanitizer.name()))
                .map(|sanitizer| sanitizer.transition.applied());
            Some(Floor {
                observed: views.auto_apply() == AutoApply::RulingsAndAccept,
                ..Floor::new(policy.floor.combine(&views.branch_label(parent)), raised)
            })
        }
    }
}

/// The raw label floor this trajectory's parent declared on its return: a crossing that names
/// no sanitizer or attestation, read from the record alone. A named route stays the agent's
/// even where the registry no longer resolves it, since whether its derivation can deliver
/// the return is a judgment this floor does not carry. A deferred return declares none: the
/// floor it stands under was set for its parent.
pub(crate) fn raw_floor(views: &Views) -> Option<Floor> {
    match views.return_policy_of(views.trajectory())? {
        ReturnPolicy::Crossing(crate::fact::CrossingReturn { floor, sanitizer: None }) => {
            let parent = views.parent_of(views.trajectory())?;
            Some(Floor::new(floor.combine(&views.branch_label(parent)), None))
        }
        ReturnPolicy::Crossing(_) | ReturnPolicy::Void | ReturnPolicy::Deferred => None,
    }
}

/// The floor this trajectory's parent could declare so `narrowed` holds under it: the floor the
/// parent declared met with `narrowed` on every dimension the fork's sanitizer leaves bound. It
/// starts from the declaration, not the parent's live label, so the child learns nothing of the
/// parent after the fork. `None` under a deferred return, or where the parent's own floor would
/// refuse that declaration as [`ReturnPolicyRefusal::FloorBelowOwn`].
fn redeclared_floor(registry: &Registry, views: &Views, floor: &Floor, narrowed: &Label) -> Option<Label> {
    let trajectory = views.trajectory();
    let ReturnPolicy::Crossing(declared) = views.return_policy_of(trajectory)? else {
        return None;
    };
    let declared = &declared.floor;
    let met = declared.combine(narrowed);
    let lowered = match floor.raised {
        Some(crate::authority::Transition::Trust { .. }) => Label::new(declared.trust, met.audience),
        Some(crate::authority::Transition::Audience { .. }) => Label::new(met.trust, declared.audience.clone()),
        None => met,
    };
    let parent = views.parent_of(trajectory)?;
    floor_of(registry, &views.beside(parent))
        .is_none_or(|own| own.holds(&lowered))
        .then_some(lowered)
}

/// The return routes a marked spawn may declare here: the bare floor, then in registry name order
/// the reserved attestation when it is registered and every untagged output sanitizer, then no
/// return. Under a floor, a sanitizer whose mandate lands below it is not offered — the
/// grandchild's return could never cross the child. The attestation is offered only where
/// `current` covers its trust rank, the condition its declaration is checked against, so no
/// offered route is one the declaration then refuses. A fan-out spawn is not offered the
/// attestation: it holds only for a child started while the parent is trusted, which the
/// declaration checks once and a fan-out's later children need not meet.
pub(crate) fn return_options(
    registry: &Registry,
    current: &Label,
    floor: Option<&Floor>,
    kind: crate::transition::SpawnKind,
) -> Vec<ReturnRoute> {
    let mut options = vec![ReturnRoute::Raw];
    options.extend(
        registry
            .sanitizers()
            .filter(|sanitizer| sanitizer.on.output && sanitizer.applies_to(&[]))
            .filter(|sanitizer| {
                !sanitizer.name.is_attest_schema()
                    || (kind == crate::transition::SpawnKind::Single && attest_fits(&sanitizer.transition, current))
            })
            .filter(|sanitizer| {
                floor.is_none_or(|floor| {
                    Floor::new(floor.label().clone(), None).holds(&sanitizer.transition.applied().derive(floor.label()))
                })
            })
            .map(|sanitizer| ReturnRoute::Sanitized(sanitizer.name.clone())),
    );
    options.push(ReturnRoute::Void);
    options
}

/// Does an offered output-sanitizer plan derive, from the label its sanitizer binds over, one
/// `current` receives unchanged? Advice costs the block no directory read: an undecided
/// derivation counts as no such plan.
fn preserving_output_offered(
    registry: &Registry,
    contract: &ToolAnnotation,
    output: &Label,
    current: &Label,
    plans: &[RemedyPlan],
    context: &MembershipContext<'_>,
) -> bool {
    let unanswered = Expansions::default();
    let context = MembershipContext::new(context.within, context.providers, &unanswered);
    plans
        .iter()
        .filter_map(RemedyPlan::executable)
        .filter_map(|plan| match plan.output_remedy() {
            Some(OutputRemedy::Sanitize(name)) => registry.sanitizer(&name),
            Some(OutputRemedy::Withhold) | None => None,
        })
        .any(|sanitizer| {
            sanitizer
                .derive_output(output, &contract.tags, &context)
                .is_ok_and(|derived| derived.is_some_and(|derived| current.combine(&derived) == *current))
        })
}

/// Does a return sanitizer this trajectory may declare take the narrowed value and hand back
/// one `current` receives unchanged? The sanitizer must admit `narrowing.to` as its declared
/// `from`, the reserved attestation must fit a fork seeded at `current`, and the derivation
/// must hold at `current` on both dimensions. A route the child could declare but never
/// cross, or one whose return still lowers this trajectory, preserves nothing. Advice costs
/// the block no directory read: a sanitizer whose admission is undecided counts as no route,
/// and the crossing itself reads the directory when a parent declares it anyway.
fn preserving_return_exists(
    registry: &Registry,
    current: &Label,
    narrowing: &Narrowing,
    floor: Option<&Floor>,
    context: &MembershipContext<'_>,
) -> bool {
    let unchanged = Floor::new(current.clone(), None);
    return_options(registry, current, floor, crate::transition::SpawnKind::Single)
        .into_iter()
        .filter_map(|route| match route {
            ReturnRoute::Sanitized(name) => registry.sanitizer(&name),
            ReturnRoute::Raw | ReturnRoute::Void => None,
        })
        .any(|sanitizer| {
            sanitizer
                .derive_output(&narrowing.to, &[], context)
                .is_ok_and(|derived| derived.is_some_and(|derived| unchanged.holds(&derived)))
        })
}

/// Why a parent's declared return policy is not one its spawn's plan can carry.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ReturnPolicyRefusal {
    #[error("the declared return route is not the one the selected plan names")]
    RouteMismatch,
    #[error(
        "the floor stands above this trajectory's label: a child starts at that label and cannot rise to the floor"
    )]
    FloorAboveLabel,
    #[error("the floor stands below the floor this trajectory's own parent set")]
    FloorBelowOwn,
    #[error("the reserved attest-schema sanitizer is not registered, or its rank is above this trajectory's")]
    AttestUnavailable,
    #[error("the named sanitizer is not a registered untagged output sanitizer")]
    SanitizerUnavailable,
    #[error("a deferred return is declared only by the host, on a single spawn's own proposal")]
    DeferralUndeclared,
}

/// Is `policy` the declaration `step` asks for, at this trajectory's label? A void return
/// declares nothing to check: no value crosses it. The floor sits at or
/// below the label — a child starts there and only descends — and at or above the floor this
/// trajectory itself stands under, so a grandchild inherits the bound; an attestation needs the
/// reserved sanitizer registered at a rank this label covers; a named sanitizer is a registered
/// untagged output sanitizer, which is what the step offered. A deferred return is declared only
/// for a spawn whose own proposal carries the host's deferral.
pub(crate) fn declared_return_policy(
    registry: &Registry,
    views: &Views,
    step: &ReturnRoute,
    policy: &ReturnPolicy,
    declarer: CallRole,
) -> Result<(), ReturnPolicyRefusal> {
    if policy.route() != *step {
        return Err(ReturnPolicyRefusal::RouteMismatch);
    }
    match (policy, declarer) {
        (ReturnPolicy::Void, _) => Ok(()),
        (ReturnPolicy::Crossing(crossing), _) => declared_crossing(registry, views, crossing),
        (
            ReturnPolicy::Deferred,
            CallRole::MarkedSpawn(crate::check::SpawnClass {
                kind: crate::transition::SpawnKind::Single | crate::transition::SpawnKind::FanOut,
                deferral: true,
            }),
        ) => Ok(()),
        (ReturnPolicy::Deferred, _) => Err(ReturnPolicyRefusal::DeferralUndeclared),
    }
}

fn declared_crossing(registry: &Registry, views: &Views, policy: &CrossingReturn) -> Result<(), ReturnPolicyRefusal> {
    let current = views.current_label();
    if current.combine(&policy.floor) != policy.floor {
        return Err(ReturnPolicyRefusal::FloorAboveLabel);
    }
    if floor_of(registry, views).is_some_and(|own| !own.holds(&policy.floor)) {
        return Err(ReturnPolicyRefusal::FloorBelowOwn);
    }
    match &policy.sanitizer {
        None => Ok(()),
        Some(ReturnSanitizer::Attest(_)) => match registry.sanitizer(&SanitizerName::new(SanitizerName::ATTEST_SCHEMA))
        {
            Some(registered) if attest_fits(&registered.transition, &current) => Ok(()),
            _ => Err(ReturnPolicyRefusal::AttestUnavailable),
        },
        // The reserved route attests a shape: naming it without one would take the
        // generic sanitizer path, which validates nothing.
        Some(ReturnSanitizer::Named(name)) if name.is_attest_schema() => Err(ReturnPolicyRefusal::RouteMismatch),
        Some(ReturnSanitizer::Named(name)) => match registry.sanitizer(name) {
            Some(registered) if registered.on.output && registered.applies_to(&[]) => Ok(()),
            _ => Err(ReturnPolicyRefusal::SanitizerUnavailable),
        },
    }
}

/// Does `label` cover the trust rank the reserved `attest-schema` builtin, registered with
/// `transition`, raises a return to? Its precondition is a fork-time fact: the parent's label at
/// the fork covers this rank, because the answer cannot come back cleaner than the context that
/// asked. Load validation refuses an audience mandate on the reserved name, so an audience
/// transition here attests nothing.
pub(crate) fn attest_fits(transition: &DeclaredTransition, label: &Label) -> bool {
    match transition {
        DeclaredTransition::Trust { to, .. } => label.meets_floor(*to),
        DeclaredTransition::Audience { .. } => false,
    }
}

/// The established contribution a bound output sanitizer's first derivation would make from the
/// released call's `output` label, resolved here at dispatch. `None` where the sanitizer is
/// unregistered or does not apply to this output at all. Resolved rather than left to a later
/// registry read because a mandate group resolves at application time, so what the binding
/// promised is fixed now and recorded.
pub(crate) fn bound_contribution(
    registry: &Registry,
    contract: &ToolAnnotation,
    output: &Label,
    sanitizer: &SanitizerName,
    context: &MembershipContext<'_>,
) -> Result<Option<Label>, MembershipNeeded> {
    let Some(sanitizer) = registry.sanitizer(sanitizer) else {
        return Ok(None);
    };
    sanitizer.derive_output(output, &contract.tags, context)
}

/// The rulings a block's remedy plan needs gathered: for each authority the block routes to, the
/// gaps its ruling must cover. The mandate routing (which authority covers which gap) stays here
/// in the engine; the runtime only gathers a ruling from each named authority for its gaps and
/// executes the offer that named them. A gap no registered authority covers builds no assignment
/// at all, so the block offers no plan over it rather than offering one that cannot execute.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequiredRuling {
    pub authority: AuthorityName,
    pub covers: Vec<Gap>,
}

/// The three-valued cover: does this authority's mandate cover the gap, refutably not, or is
/// the inclusion still awaiting membership answers? Planning offers only a held cover; the
/// load-time planner-cap lint counts everything not refuted, so the runtime count never
/// exceeds what load bounded.
pub(crate) fn gap_cover(
    authority: &Authority,
    gap: &Gap,
    tags: &[TagName],
    context: &MembershipContext<'_>,
) -> Evaluation {
    let mandate = &authority.mandate;
    match gap {
        Gap::TrustFloor { required, .. } => Evaluation::of_exact(
            authority.in_scope(tags) && mandate.trust_ceiling.is_some_and(|ceiling| ceiling >= *required),
        ),
        Gap::Includes { recipients } => {
            if !authority.in_scope(tags) {
                return Evaluation::Fails;
            }
            match &mandate.reader_ceiling {
                None => Evaluation::Fails,
                Some(ceiling) => Audience::of_declared(ceiling).includes(recipients, context),
            }
        }
        Gap::NoPrior(kind) => Evaluation::of_exact(authority.in_scope(tags) && mandate.waivers.contains(kind)),
        Gap::Prior(kind) => Evaluation::of_exact(authority.in_scope(tags) && mandate.prior_waivers.contains(kind)),
        // Attention routes by its own currency — the attended mark — never by scope.
        Gap::Attention(mark) => Evaluation::of_exact(mandate.attends.covers(mark)),
    }
}

/// The structural cover predicate: held, and nothing else. Load-time counting is its only
/// caller — every runtime path reads [`gap_cover`] three-valued and treats an undecided
/// inclusion as a missing answer, never as a refuted cover.
pub(crate) fn covers_gap(authority: &Authority, gap: &Gap, tags: &[TagName], context: &MembershipContext<'_>) -> bool {
    matches!(gap_cover(authority, gap, tags, context), Evaluation::Holds)
}

/// The atoms the planning of one surfaced block reads, so the operation answers them
/// before [`plan`] runs — the deterministic second gathering stage, a pure function of the
/// block and the policy. Each read site of the enumeration is mirrored by its
/// gate here: an `includes` gap reads the mandate of every in-scope authority (`gap_cover`).
/// A sanitizer's transition is not gathered: its
/// admission derives from the value's label first and asks for members only where the
/// enumeration itself finds derivation short, so the gate would demand atoms the decision
/// never reads. The check's own reads — the call's contract — are the check stage's.
/// A hard block plans nothing, so it reads nothing.
pub(crate) fn block_atoms(registry: &Registry, contract: &ToolAnnotation, raw: &RawBlock) -> Vec<SymbolicAtom> {
    match raw.is_hard() {
        true => Vec::new(),
        false => gate_atoms(registry, contract, raw),
    }
}

/// The atoms the gate asks for a block that is not hard: each in-scope authority's mandate
/// over its gaps.
fn gate_atoms(registry: &Registry, contract: &ToolAnnotation, raw: &RawBlock) -> Vec<SymbolicAtom> {
    let providers = registry.audience().providers();
    let mut atoms: Vec<SymbolicAtom> = Vec::new();
    let has = |wanted: fn(&Gap) -> bool| raw.requirement_gaps.iter().any(wanted);
    if has(|gap| matches!(gap, Gap::Includes { .. })) {
        for authority in registry.authorities() {
            if authority.in_scope(&contract.tags) {
                atoms.extend(authority.mandate.needed_atoms(providers));
            }
        }
    }
    atoms
}

/// The atoms executing one offered plan reads beyond the call check: the mandate of
/// every assigned authority as far as the gaps it covers consult it. The call check
/// requests membership only when a comparison cannot be established symbolically.
/// A step's sanitizer reads its transition when it applies, as [`block_atoms`] explains.
pub(crate) fn plan_atoms(registry: &Registry, plan: &ExecutableRemedyPlan) -> Vec<SymbolicAtom> {
    let providers = registry.audience().providers();
    let mut atoms: Vec<SymbolicAtom> = Vec::new();
    for required in &plan.required {
        if let Some(authority) = registry.authority(&required.authority) {
            atoms.extend(authority.mandate.reads(&required.covers, providers));
        }
    }
    atoms
}

fn direct_redispatches(registry: &Registry, raw: &RawBlock) -> Vec<RedispatchPlan> {
    let mut direct = Vec::new();
    // A redispatch names the tool, not one ordered contract, so it clears a gap only when every
    // variant of that tool clears it.
    for name in registry.tool_names() {
        let variant_clears: Vec<Vec<Gap>> = registry
            .variants(name)
            .map(|declaration| match declaration.declared() {
                Some(tool) => direct_clears(tool, &raw.requirement_gaps),
                // An Annotated variant's requirements exist only per call: it provably clears
                // nothing at load, so the tool never qualifies as a redispatch.
                None => Vec::new(),
            })
            .collect();
        let Some((first, rest)) = variant_clears.split_first() else {
            continue;
        };
        let clears: Vec<Gap> = first
            .iter()
            .filter(|gap| rest.iter().all(|other| other.contains(gap)))
            .cloned()
            .collect();
        // The constructor is also the emptiness filter: a tool clearing nothing yields `None`.
        direct.extend(RedispatchPlan::new(name.clone(), clears));
    }
    direct
}

/// The gaps a successful call to `tool` clears by itself (RMD-13): each `prior` it emits.
pub(crate) fn direct_clears(tool: &ToolAnnotation, gaps: &[Gap]) -> Vec<Gap> {
    gaps.iter()
        .filter(|gap| match gap {
            Gap::Prior(kind) => tool.emits.contains(kind),
            Gap::TrustFloor { .. } | Gap::Includes { .. } | Gap::NoPrior(_) | Gap::Attention(_) => false,
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authority::{Attends, Hint, Mandate, Sanitizer, SanitizerPoints, Scope};
    use crate::check::CheckOutcome;
    use crate::contract::{
        AudienceRequirement, Delta, DeltaAudience, HistoryRequirement, LabelRequirements, PinnedAnnotation,
        ProducedAnnotation, RecipientSpec, Requires, ToolAnnotation, ToolDeclaration,
    };
    use crate::fact::{EffectSet, Fact};
    use crate::label::DeclaredAudience;
    use crate::label::{Audience, ReaderId, Trust};
    use crate::names::MarkName;
    use crate::projection::Projection;
    use crate::registry::{RegistryConfig, TrustChain};
    use crate::value::{ToolName, TrajectoryId};
    use proptest::prelude::*;
    use serde_json::json;

    fn exec(plan: &RemedyPlan) -> &ExecutableRemedyPlan {
        plan.executable().expect("an executable plan")
    }

    const SUSPICIOUS: Trust = Trust::new(0);
    const TRUSTED: Trust = Trust::new(1);

    fn traj() -> TrajectoryId {
        TrajectoryId::new("t")
    }

    fn chain() -> TrustChain {
        TrustChain::new(vec!["suspicious".into(), "trusted".into()])
    }

    fn build(config: RegistryConfig) -> Registry {
        Registry::build_covered(config).unwrap()
    }

    fn declared(tools: Vec<ToolAnnotation>) -> Vec<ToolDeclaration> {
        tools.into_iter().map(ToolDeclaration::Declared).collect()
    }

    fn plain_tool(name: &str) -> ToolAnnotation {
        ToolAnnotation {
            description: Some("A test tool.".to_string()),
            name: ToolName::new(name),
            tags: vec![],
            delta: Delta::NONE,
            parameters: crate::params::ToolParameters::open(),
            forwards: Delta::NONE,
            emits: EffectSet::default(),
            requires: Requires::default(),
        }
    }

    fn config(tools: Vec<ToolAnnotation>) -> RegistryConfig {
        RegistryConfig {
            recorders: Default::default(),
            annotators: vec![],
            trust_chain: chain(),
            tools: declared(tools),
            authorities: vec![],
            sanitizers: vec![],
            audience: crate::audience::AudienceConfig::default(),
        }
    }

    fn requiring(name: &str, requires: Requires) -> ToolAnnotation {
        ToolAnnotation {
            requires,
            ..plain_tool(name)
        }
    }

    fn gated(name: &str, label: LabelRequirements) -> ToolAnnotation {
        requiring(
            name,
            Requires {
                label,
                ..Requires::default()
            },
        )
    }

    fn floor(trust: Trust) -> LabelRequirements {
        LabelRequirements {
            trust_floor: Some(trust),
            audience: vec![],
        }
    }

    fn mandated(name: &str, mandate: Mandate) -> Authority {
        Authority {
            except: Vec::new(),
            name: AuthorityName::new(name),
            mandate,
            scope: Scope::default(),
            hint: None,
        }
    }

    fn trusted_up_to(name: &str, ceiling: Trust) -> Authority {
        mandated(
            name,
            Mandate {
                trust_ceiling: Some(ceiling),
                ..Mandate::default()
            },
        )
    }

    fn registry(tools: Vec<ToolAnnotation>, authorities: Vec<Authority>, sanitizers: Vec<Sanitizer>) -> Registry {
        build(RegistryConfig {
            recorders: Default::default(),
            authorities,
            sanitizers,
            ..config(tools)
        })
    }

    fn opened(label: Label) -> Fact {
        crate::profile::opening_at(traj(), label)
    }

    fn plan_of(registry: &Registry, log: &[Fact], call: &ResolvedCall) -> PlannedBlock {
        plan_under(registry, log, call, &crate::label::TestContext::default())
    }

    fn plan_under(
        registry: &Registry,
        log: &[Fact],
        call: &ResolvedCall,
        parts: &crate::label::TestContext,
    ) -> PlannedBlock {
        let projection = Projection::build(log, log.len() as u64);
        let trajectory = traj();
        let views = projection.view(&trajectory);
        let contract = registry
            .annotation_of(call)
            .expect("a test call resolves its annotation");
        let raw = match check::evaluate(
            &contract,
            &views,
            call,
            &CallStage::default(),
            CallRole::Ordinary,
            &parts.context(),
        ) {
            Ok(CheckOutcome::Block(raw)) => raw,
            other => panic!("expected a block, got {other:?}"),
        };
        plan(
            registry,
            &views,
            BlockedCall {
                occurrence: None,
                call,
                contract: &contract,
                raw: &raw,
                stage: &CallStage::default(),
                role: CallRole::Ordinary,
            },
            &parts.context(),
        )
        .expect("test planning reads no undecided symbolic audience")
    }

    fn call(tool: &str, args: serde_json::Value) -> ResolvedCall {
        ResolvedCall::new(ToolName::new(tool), crate::params::test_arguments(&args))
    }

    #[test]
    fn an_input_hop_does_not_stand_in_for_the_redispatch_that_clears_a_prior_gap() {
        let emitter = ToolAnnotation {
            emits: EffectSet::new([EffectKind::new("backup")]).unwrap(),
            ..plain_tool("backup")
        };
        let partner = Audience::restricted([ReaderId::new("partner")]);
        let wipe = requiring(
            "wipe",
            Requires {
                label: LabelRequirements {
                    trust_floor: None,
                    audience: vec![AudienceRequirement::Includes(RecipientSpec::Static(
                        DeclaredAudience::literal(partner.clone()),
                    ))],
                },
                history: vec![HistoryRequirement::Prior(EffectKind::new("backup"))],
                ..Requires::default()
            },
        );
        let internal = Audience::restricted([ReaderId::new("insider")]);
        let registry = registry(
            vec![emitter, wipe],
            vec![],
            vec![input_sanitizer(
                "redact",
                DeclaredTransition::Audience {
                    from_includes: DeclaredAudience::literal(internal.clone()),
                    to: DeclaredAudience::restricted([ReaderId::new("insider"), ReaderId::new("partner")]),
                },
            )],
        );
        let log = vec![opened(Label::new(TRUSTED, internal))];

        let planned = plan_of(&registry, &log, &call("wipe", json!({})));
        assert!(
            planned.plans.iter().any(
                |plan| plan.executable().and_then(ExecutableRemedyPlan::hop) == Some(&SanitizerName::new("redact"))
            ),
            "the substitution clears the recipient gap and is offered"
        );
        assert!(
            planned.plans.iter().any(|plan| matches!(
                plan,
                RemedyPlan::Redispatch(r)
                    if r.tool().as_str() == "backup" && r.clears() == [Gap::Prior(EffectKind::new("backup"))]
            )),
            "the prior gap keeps the redispatch that clears it"
        );
    }

    /// A substitution replaces the arguments only. Where the call forwards content the
    /// recipient may not read, derived arguments the recipient may read clear nothing: the
    /// check keeps the gap, and the planner offers no hop the check would refuse.
    #[test]
    fn an_input_hop_never_clears_what_the_call_forwards() {
        let internal = Audience::restricted([ReaderId::new("insider")]);
        let widened = Audience::restricted([ReaderId::new("insider"), ReaderId::new("partner")]);
        let partner = DeclaredAudience::restricted([ReaderId::new("partner")]);
        let share = |forwards: Delta| ToolAnnotation {
            forwards,
            requires: Requires {
                label: LabelRequirements {
                    trust_floor: None,
                    audience: vec![AudienceRequirement::Includes(RecipientSpec::Static(partner.clone()))],
                },
                ..Requires::default()
            },
            ..plain_tool("share")
        };
        let registry_with = |tool: ToolAnnotation| {
            registry(
                vec![tool],
                vec![],
                vec![input_sanitizer(
                    "redact",
                    DeclaredTransition::Audience {
                        from_includes: DeclaredAudience::literal(internal.clone()),
                        to: DeclaredAudience::literal(widened.clone()),
                    },
                )],
            )
        };
        let insider_only = Delta {
            trust: None,
            audience: Some(DeltaAudience::Static(DeclaredAudience::literal(internal.clone()))),
        };
        let log = vec![opened(Label::new(TRUSTED, internal.clone()))];
        let offers_redact = |registry: &Registry| {
            plan_of(registry, &log, &call("share", json!({})))
                .plans
                .iter()
                .any(|plan| {
                    plan.executable().and_then(ExecutableRemedyPlan::hop) == Some(&SanitizerName::new("redact"))
                })
        };
        assert!(
            offers_redact(&registry_with(share(Delta::NONE))),
            "a call that forwards nothing is cleared by its derived arguments"
        );
        assert!(!offers_redact(&registry_with(share(insider_only.clone()))));

        let parts = crate::label::TestContext::default();
        let substituted = check::evaluate_state(
            &share(insider_only),
            &Label::new(TRUSTED, internal),
            &|_| false,
            &|_| false,
            check::CallReads::Resolved(&call("share", json!({}))),
            &CallStage::substituting(
                Label::new(TRUSTED, widened),
                crate::candidate::SanitizerLineage::default(),
            ),
            &parts.context(),
        )
        .expect("the check reads no symbolic audience");
        assert_eq!(
            substituted.requirement_gaps,
            vec![Gap::Includes { recipients: partner }]
        );
    }

    #[test]
    fn an_annotated_tool_keeps_its_input_substitution_hops() {
        let partner = Audience::restricted([ReaderId::new("partner")]);
        let internal = Audience::restricted([ReaderId::new("insider")]);
        let annotation = ToolAnnotation {
            parameters: crate::params::test_string_argument_schema("to"),
            requires: Requires {
                label: LabelRequirements {
                    trust_floor: None,
                    audience: vec![AudienceRequirement::Includes(RecipientSpec::Static(
                        DeclaredAudience::literal(partner.clone()),
                    ))],
                },
                ..Requires::default()
            },
            ..plain_tool("wire")
        };
        let redact = input_sanitizer(
            "redact",
            DeclaredTransition::Audience {
                from_includes: DeclaredAudience::literal(internal.clone()),
                to: DeclaredAudience::restricted([ReaderId::new("insider"), ReaderId::new("partner")]),
            },
        );
        let log = vec![opened(Label::new(TRUSTED, internal))];
        let registry = build(RegistryConfig {
            recorders: Default::default(),
            tools: vec![ToolDeclaration::Annotated {
                name: ToolName::new("wire"),
                tags: vec![],
                description: Some("A test tool.".to_string()),
                parameters: crate::params::test_string_argument_schema("to"),
                annotator: crate::names::AnnotatorName::new("classifier"),
                requires: Default::default(),
                delta_trust: None,
                on_no_answer: None,
            }],
            sanitizers: vec![redact],
            annotators: vec![crate::registry::AnnotatorDeclaration {
                name: crate::names::AnnotatorName::new("classifier"),
                trust: None,
                audiences: None,
                marks: None,
                effects: None,
            }],
            ..config(vec![])
        });
        let unpinned = call("wire", json!({ "to": "insider" }));
        let call = unpinned.clone().with_annotation(Some(PinnedAnnotation::new(
            crate::names::AnnotatorName::new("classifier"),
            unpinned.digest(),
            ProducedAnnotation {
                evidence: None,
                delta: annotation.delta.into(),
                forwards: annotation.forwards,
                emits: annotation.emits,
                requires: annotation.requires,
            },
        )));

        assert!(
            plan_of(&registry, &log, &call).plans.iter().any(|plan| {
                plan.executable().and_then(ExecutableRemedyPlan::hop) == Some(&SanitizerName::new("redact"))
            }),
            "a pinned annotation reads like a declared one, so the input hop is offered"
        );
    }

    fn output_sanitizer(name: &str, transition: DeclaredTransition) -> Sanitizer {
        Sanitizer {
            name: SanitizerName::new(name),
            on: SanitizerPoints {
                input: false,
                output: true,
            },
            transition,
            scope: Scope::default(),
            hint: None,
        }
    }

    fn input_sanitizer(name: &str, transition: DeclaredTransition) -> Sanitizer {
        Sanitizer {
            on: SanitizerPoints {
                input: true,
                output: false,
            },
            ..output_sanitizer(name, transition)
        }
    }

    fn reader(name: &str, delta: Delta) -> ToolAnnotation {
        ToolAnnotation {
            delta,
            ..plain_tool(name)
        }
    }

    fn internal() -> Audience {
        Audience::restricted([ReaderId::new("insider")])
    }

    fn sanitize_offers(planned: &PlannedBlock) -> Vec<String> {
        planned
            .plans
            .iter()
            .filter_map(RemedyPlan::executable)
            .filter_map(|plan| Some(plan.sanitizer()?.as_str().to_string()))
            .collect()
    }

    fn any_prebundled_residual(planned: &PlannedBlock) -> bool {
        planned
            .plans
            .iter()
            .filter_map(RemedyPlan::executable)
            .any(|plan| plan.sanitizer().is_some() && plan.narrowing().is_some())
    }

    #[test]
    fn a_narrowing_block_offers_each_applicable_output_sanitizer() {
        let crm = reader(
            "crm",
            Delta {
                trust: None,
                audience: Some(DeltaAudience::Static(DeclaredAudience::literal(internal()))),
            },
        );
        let tracker = reader(
            "tracker",
            Delta {
                trust: Some(SUSPICIOUS),
                audience: Some(DeltaAudience::Static(DeclaredAudience::literal(internal()))),
            },
        );
        let registry = registry(
            vec![crm, tracker],
            vec![],
            vec![
                output_sanitizer(
                    "declassify",
                    DeclaredTransition::Audience {
                        from_includes: DeclaredAudience::literal(internal()),
                        to: DeclaredAudience::literal(Audience::public()),
                    },
                ),
                output_sanitizer(
                    "scrub",
                    DeclaredTransition::Trust {
                        from_floor: SUSPICIOUS,
                        to: TRUSTED,
                    },
                ),
            ],
        );
        let log = vec![opened(Label::new(TRUSTED, Audience::public()))];

        let planned = plan_of(&registry, &log, &call("crm", json!({})));
        assert_eq!(sanitize_offers(&planned), ["declassify".to_string()]);
        assert!(!any_prebundled_residual(&planned));

        let planned = plan_of(&registry, &log, &call("tracker", json!({})));
        assert_eq!(
            sanitize_offers(&planned),
            ["declassify".to_string(), "scrub".to_string()],
            "both mandates apply, and each leaves the dimension it does not transition"
        );
        assert!(!any_prebundled_residual(&planned));
        assert!(
            planned
                .plans
                .iter()
                .filter_map(RemedyPlan::executable)
                .any(|plan| plan.steps == vec![RemedyStep::Accept(planned.raw.narrowing.clone().unwrap())])
        );
    }

    #[test]
    fn a_pinned_annotation_uses_its_audience_for_sanitizer_plans() {
        let mut pinned = reader(
            "lookup",
            Delta {
                trust: None,
                audience: Some(DeltaAudience::Static(DeclaredAudience::literal(internal()))),
            },
        );
        pinned.parameters = crate::params::test_string_argument_schema("room");
        let finance = Audience::restricted([ReaderId::new("finance")]);
        let registry = build(RegistryConfig {
            recorders: Default::default(),
            tools: vec![ToolDeclaration::Annotated {
                name: ToolName::new("lookup"),
                tags: vec![],
                description: Some("A test tool.".to_string()),
                parameters: crate::params::test_string_argument_schema("room"),
                annotator: crate::names::AnnotatorName::new("directory"),
                requires: Default::default(),
                delta_trust: None,
                on_no_answer: None,
            }],
            sanitizers: vec![
                output_sanitizer(
                    "declassify",
                    DeclaredTransition::Audience {
                        from_includes: DeclaredAudience::literal(internal()),
                        to: DeclaredAudience::literal(Audience::public()),
                    },
                ),
                output_sanitizer(
                    "finance-only",
                    DeclaredTransition::Audience {
                        from_includes: DeclaredAudience::literal(internal()),
                        to: DeclaredAudience::literal(finance.clone()),
                    },
                ),
            ],
            annotators: vec![crate::registry::AnnotatorDeclaration {
                name: crate::names::AnnotatorName::new("directory"),
                trust: None,
                audiences: None,
                marks: None,
                effects: None,
            }],
            ..config(vec![])
        });
        let log = vec![opened(Label::new(TRUSTED, Audience::public()))];
        let unpinned = call("lookup", json!({ "room": "insider" }));
        let call = unpinned.clone().with_annotation(Some(PinnedAnnotation::new(
            crate::names::AnnotatorName::new("directory"),
            unpinned.digest(),
            ProducedAnnotation {
                evidence: None,
                delta: pinned.delta.into(),
                forwards: pinned.forwards,
                emits: pinned.emits,
                requires: pinned.requires,
            },
        )));

        let planned = plan_of(&registry, &log, &call);
        assert_eq!(
            sanitize_offers(&planned),
            ["declassify".to_string(), "finance-only".to_string()]
        );
        assert!(!any_prebundled_residual(&planned));
    }

    #[test]
    fn a_sanitize_plan_still_carries_every_requirement_ruling() {
        let mut publish = reader(
            "publish",
            Delta {
                trust: None,
                audience: Some(DeltaAudience::Static(DeclaredAudience::literal(internal()))),
            },
        );
        publish.requires.attention = vec![MarkName::new("signoff")];
        let steward = mandated(
            "steward",
            Mandate {
                attends: Attends::Named(vec![MarkName::new("signoff")]),
                ..Mandate::default()
            },
        );
        let registry = registry(
            vec![publish],
            vec![steward],
            vec![output_sanitizer(
                "declassify",
                DeclaredTransition::Audience {
                    from_includes: DeclaredAudience::literal(internal()),
                    to: DeclaredAudience::literal(Audience::public()),
                },
            )],
        );
        let log = vec![opened(Label::new(TRUSTED, Audience::public()))];
        let planned = plan_of(&registry, &log, &call("publish", json!({})));

        let executables: Vec<_> = planned.plans.iter().filter_map(RemedyPlan::executable).collect();
        assert_eq!(executables.len(), 2, "one assignment crossed with accept and sanitize");
        for plan in &executables {
            assert_eq!(
                plan.required[0].covers,
                vec![Gap::Attention(MarkName::new("signoff"))],
                "the sanitizer covers no gap: the ruling is still required"
            );
        }
        let accept = executables
            .iter()
            .find(|plan| plan.narrowing().is_some())
            .expect("an accept plan is offered");
        let sanitize = executables
            .iter()
            .find(|plan| plan.sanitizer().is_some())
            .expect("a sanitize plan is offered");
        assert!(
            sanitize
                .steps
                .contains(&RemedyStep::Authorize(AuthorityName::new("steward")))
        );
        assert_eq!(executables[0].id, PlanId::new(0));
        assert_eq!(executables[1].id, PlanId::new(1));
        assert_eq!(
            accept.steps,
            vec![
                RemedyStep::Accept(planned.raw.narrowing.clone().expect("the block narrows")),
                RemedyStep::Authorize(AuthorityName::new("steward")),
            ]
        );
        assert_eq!(
            sanitize.steps,
            vec![
                RemedyStep::Authorize(AuthorityName::new("steward")),
                RemedyStep::Sanitize(SanitizerName::new("declassify")),
            ]
        );
    }

    #[test]
    fn a_direct_emitter_is_offered_without_path_verification() {
        let backup = ToolAnnotation {
            delta: Delta {
                trust: Some(SUSPICIOUS),
                audience: None,
            },
            emits: EffectSet::new([EffectKind::new("backup.done")]).unwrap(),
            ..plain_tool("backup")
        };
        let wipe = requiring(
            "wipe",
            Requires {
                label: floor(TRUSTED),
                history: vec![HistoryRequirement::Prior(EffectKind::new("backup.done"))],
                ..Requires::default()
            },
        );
        let scrub = output_sanitizer(
            "scrub",
            DeclaredTransition::Trust {
                from_floor: SUSPICIOUS,
                to: TRUSTED,
            },
        );
        let log = vec![opened(Label::new(TRUSTED, Audience::public()))];

        let expected = vec![redispatch("backup", vec![Gap::Prior(EffectKind::new("backup.done"))])];
        let without = registry(vec![backup.clone(), wipe.clone()], vec![], vec![]);
        let planned = plan_of(&without, &log, &call("wipe", json!({})));
        assert!(
            planned.is_curable(),
            "the direct emitter is named on its own contribution"
        );
        assert_eq!(planned.plans, expected);

        let with = registry(vec![backup, wipe], vec![], vec![scrub]);
        assert_eq!(
            plan_of(&with, &log, &call("wipe", json!({}))).plans,
            expected,
            "a sanitizer at the prerequisite's block changes nothing about the direct offer"
        );
    }

    #[test]
    fn one_tool_clearing_several_gaps_is_one_offer_with_the_complete_claim() {
        let a = Audience::restricted([ReaderId::new("a")]);
        let send = requiring(
            "send",
            Requires {
                history: vec![
                    HistoryRequirement::Prior(EffectKind::new("backup.done")),
                    HistoryRequirement::Prior(EffectKind::new("receipt")),
                ],
                ..Requires::default()
            },
        );
        let fixer = ToolAnnotation {
            delta: Delta {
                trust: None,
                audience: Some(DeltaAudience::Static(DeclaredAudience::literal(a))),
            },
            emits: EffectSet::new([EffectKind::new("backup.done"), EffectKind::new("receipt")]).unwrap(),
            ..plain_tool("fixer")
        };
        let registry = registry(vec![send, fixer], vec![], vec![]);
        let log = vec![opened(Label::new(TRUSTED, Audience::public()))];
        let planned = plan_of(&registry, &log, &call("send", json!({})));
        assert_eq!(
            planned.plans,
            vec![redispatch(
                "fixer",
                vec![
                    Gap::Prior(EffectKind::new("backup.done")),
                    Gap::Prior(EffectKind::new("receipt")),
                ],
            )]
        );
    }

    #[test]
    fn authorize_plan_clears_a_trust_floor_gap() {
        let tool = gated("wire", floor(TRUSTED));
        let officer = trusted_up_to("officer", TRUSTED);
        let registry = registry(vec![tool], vec![officer], vec![]);
        let log = vec![opened(Label::new(SUSPICIOUS, Audience::public()))];
        let planned = plan_of(&registry, &log, &call("wire", json!({})));
        assert!(planned.is_curable());
        assert_eq!(
            exec(&planned.plans[0]).steps,
            vec![RemedyStep::Authorize(AuthorityName::new("officer"))]
        );
    }

    #[test]
    fn alternative_authorities_yield_one_plan_per_assignment() {
        let tool = requiring(
            "wire",
            Requires {
                label: floor(TRUSTED),
                attention: vec![MarkName::new("signoff")],
                ..Requires::default()
            },
        );
        let officer = |name: &str| trusted_up_to(name, TRUSTED);
        let attester = mandated(
            "attester",
            Mandate {
                attends: Attends::Named(vec![MarkName::new("signoff")]),
                ..Mandate::default()
            },
        );
        let registry = registry(
            vec![tool],
            vec![officer("officer-a"), officer("officer-b"), attester],
            vec![],
        );
        let log = vec![opened(Label::new(SUSPICIOUS, Audience::public()))];
        let planned = plan_of(&registry, &log, &call("wire", json!({})));
        let floor = Gap::TrustFloor {
            required: TRUSTED,
            actual: SUSPICIOUS,
        };
        let mark = Gap::Attention(MarkName::new("signoff"));
        assert_eq!(planned.plans.len(), 2);
        assert_eq!(exec(&planned.plans[0]).id, PlanId::new(0));
        assert_eq!(
            exec(&planned.plans[0]).required,
            vec![
                RequiredRuling {
                    authority: AuthorityName::new("officer-a"),
                    covers: vec![floor.clone()],
                },
                RequiredRuling {
                    authority: AuthorityName::new("attester"),
                    covers: vec![mark.clone()],
                },
            ]
        );
        assert_eq!(exec(&planned.plans[1]).id, PlanId::new(1));
        assert_eq!(
            exec(&planned.plans[1]).required,
            vec![
                RequiredRuling {
                    authority: AuthorityName::new("officer-b"),
                    covers: vec![floor],
                },
                RequiredRuling {
                    authority: AuthorityName::new("attester"),
                    covers: vec![mark],
                },
            ]
        );
    }

    fn assigned(planned: &PlannedBlock) -> Vec<Vec<&str>> {
        planned
            .plans
            .iter()
            .filter_map(RemedyPlan::executable)
            .map(|plan| plan.required.iter().map(|r| r.authority.as_str()).collect())
            .collect()
    }

    #[test]
    fn a_weaker_authority_registered_later_still_leads_the_menu() {
        let tool = gated("wire", floor(TRUSTED));
        let officer = |name: &str, ceiling: Trust| trusted_up_to(name, ceiling);
        let registry = build(RegistryConfig {
            recorders: Default::default(),
            trust_chain: TrustChain::new(vec!["suspicious".into(), "trusted".into(), "executive".into()]),
            authorities: vec![officer("executive", Trust::new(2)), officer("officer", TRUSTED)],
            ..config(vec![tool])
        });
        let log = vec![opened(Label::new(SUSPICIOUS, Audience::public()))];
        let planned = plan_of(&registry, &log, &call("wire", json!({})));
        assert_eq!(assigned(&planned), vec![vec!["officer"], vec!["executive"]]);
        assert_eq!(exec(&planned.plans[0]).id, PlanId::new(0));
        assert_eq!(exec(&planned.plans[1]).id, PlanId::new(1));
    }

    #[test]
    fn reader_ceilings_order_by_inclusion_and_public_is_maximal() {
        let tool = gated(
            "send",
            LabelRequirements {
                trust_floor: None,
                audience: vec![AudienceRequirement::Includes(RecipientSpec::Static(
                    DeclaredAudience::restricted([ReaderId::new("hr")]),
                ))],
            },
        );
        let desk = |name: &str, ceiling: Audience| {
            mandated(
                name,
                Mandate {
                    reader_ceiling: Some(DeclaredAudience::literal(ceiling)),
                    ..Mandate::default()
                },
            )
        };
        let registry = registry(
            vec![tool],
            vec![
                desk("global", Audience::public()),
                desk(
                    "wide",
                    Audience::restricted([ReaderId::new("hr"), ReaderId::new("finance")]),
                ),
                desk("exact", Audience::restricted([ReaderId::new("hr")])),
            ],
            vec![],
        );
        let log = vec![opened(Label::new(
            TRUSTED,
            Audience::restricted([ReaderId::new("intern")]),
        ))];
        let planned = plan_of(&registry, &log, &call("send", json!({})));
        assert_eq!(assigned(&planned), vec![vec!["exact"], vec!["wide"], vec!["global"]]);
    }

    #[test]
    fn a_trust_floor_block_reads_no_group_a_reader_ceiling_writes() {
        let tool = gated("send", floor(TRUSTED));
        let desk = |name: &str, trust: Trust| {
            mandated(
                name,
                Mandate {
                    trust_ceiling: Some(trust),
                    reader_ceiling: Some(DeclaredAudience::Union(
                        crate::label::Clause::new(
                            [],
                            [crate::label::GroupRef::Named(crate::names::GroupName::new("team"))],
                            [],
                        )
                        .expect("a group clause"),
                    )),
                    ..Mandate::default()
                },
            )
        };
        let registry = build(RegistryConfig {
            recorders: Default::default(),
            authorities: vec![desk("desk", TRUSTED)],
            audience: crate::audience::AudienceConfig {
                sources: vec![crate::audience::SourceRegistration {
                    provider: crate::names::ProviderName::new("slack"),
                    templates: vec![
                        crate::audience::DeclaredTemplate::named("user-group/<handle>")
                            .expect("a well-formed template"),
                    ],
                }],
                groups: vec![crate::audience::NamedAudience {
                    name: crate::names::GroupName::new("team"),
                    within: None,
                    from: vec![crate::audience::SelectorSpec {
                        provider: "slack".to_string(),
                        selector: "user-group/team".to_string(),
                    }],
                }],
                ..crate::audience::AudienceConfig::default()
            },
            ..config(vec![tool])
        });
        let log = vec![opened(Label::new(Trust::new(0), Audience::public()))];
        let planned = plan_of(&registry, &log, &call("send", json!({})));
        assert_eq!(assigned(&planned), vec![vec!["desk"]]);
        assert!(plan_atoms(&registry, exec(&planned.plans[0])).is_empty());
    }

    /// The four gathering collectors, each against the scope rule its enumeration mirrors:
    /// three named groups, each read by exactly one kind of component, so every set below
    /// names which rule admitted it.
    mod gathering {
        use super::*;
        use crate::authority::DeclaredTransition;
        use crate::check::{Gap, Narrowing, RawBlock};
        use crate::label::{Clause, GroupRef};
        use crate::names::{GroupName, SanitizerName, TagName};
        use crate::profile::{DeploymentProfile, ProfileDeclaration};
        use crate::registry::PlannerCap;
        use std::collections::BTreeSet;

        fn group(name: &str) -> DeclaredAudience {
            DeclaredAudience::Union(
                Clause::new([], [GroupRef::Named(GroupName::new(name))], []).expect("a group clause"),
            )
        }

        fn atoms(names: &[&str]) -> BTreeSet<SymbolicAtom> {
            names
                .iter()
                .map(|name| SymbolicAtom::Group(GroupRef::Named(GroupName::new(*name))))
                .collect()
        }

        fn tags(tags: &[&str]) -> Vec<TagName> {
            tags.iter().map(|tag| TagName::new(*tag)).collect()
        }

        fn tool(name: &str, tool_tags: &[&str], delta: Delta) -> ToolAnnotation {
            ToolAnnotation {
                tags: tags(tool_tags),
                delta,
                ..plain_tool(name)
            }
        }

        fn authority(name: &str, ceiling: &str, scope: &[&str]) -> Authority {
            Authority {
                except: Vec::new(),
                name: AuthorityName::new(name),
                mandate: Mandate {
                    reader_ceiling: Some(group(ceiling)),
                    ..Mandate::default()
                },
                scope: Scope { tags: tags(scope) },
                hint: None,
            }
        }

        fn sanitizer(name: &str, on: SanitizerPoints, from: &str, scope: &[&str]) -> Sanitizer {
            Sanitizer {
                name: SanitizerName::new(name),
                on,
                transition: DeclaredTransition::Audience {
                    from_includes: group(from),
                    to: DeclaredAudience::restricted([ReaderId::new("insider")]),
                },
                scope: Scope { tags: tags(scope) },
                hint: None,
            }
        }

        const INPUT: SanitizerPoints = SanitizerPoints {
            input: true,
            output: false,
        };
        const OUTPUT: SanitizerPoints = SanitizerPoints {
            input: false,
            output: true,
        };

        /// `desk` (authority, tag `mail`) reads `team`; `scrub` (input) and `redact` (output,
        /// unscoped) read `legal`; `far` (authority, tag `unrelated`), `aside` (output, tag
        /// `unrelated`) and the `note` tool's delta read `press`.
        fn registry(confined_results: &[&str]) -> Registry {
            registry_of(confined_results, authority("desk", "team", &["mail"]), &["mail"])
        }

        /// The gathering registry with `desk` and the tags `send` carries as given.
        fn registry_of(confined_results: &[&str], desk: Authority, send_tags: &[&str]) -> Registry {
            let named = |name: &str| crate::audience::NamedAudience {
                name: GroupName::new(name),
                within: None,
                from: vec![crate::audience::SelectorSpec {
                    provider: "slack".to_string(),
                    selector: format!("user-group/{name}"),
                }],
            };
            let config = RegistryConfig {
                recorders: Default::default(),
                authorities: vec![desk, authority("far", "press", &["unrelated"])],
                sanitizers: vec![
                    sanitizer("scrub", INPUT, "legal", &[]),
                    sanitizer("redact", OUTPUT, "legal", &[]),
                    sanitizer("aside", OUTPUT, "press", &["unrelated"]),
                ],
                audience: crate::audience::AudienceConfig {
                    sources: vec![crate::audience::SourceRegistration {
                        provider: crate::names::ProviderName::new("slack"),
                        templates: vec![
                            crate::audience::DeclaredTemplate::named("user-group/<handle>")
                                .expect("a well-formed template"),
                        ],
                    }],
                    groups: vec![named("team"), named("legal"), named("press")],
                    ..crate::audience::AudienceConfig::default()
                },
                ..config(vec![
                    tool("send", send_tags, Delta::NONE),
                    tool(
                        "note",
                        &[],
                        Delta {
                            trust: None,
                            audience: Some(DeltaAudience::Static(group("press"))),
                        },
                    ),
                ])
            };
            let profile = DeploymentProfile::declare(ProfileDeclaration {
                confined_results: confined_results.iter().map(|name| ToolName::new(*name)).collect(),
                ..crate::profile::covering_declaration(&config)
            })
            .expect("the gathering profile declares");
            Registry::build(config, PlannerCap::default(), profile).expect("the gathering registry builds")
        }

        fn send(registry: &Registry) -> ToolAnnotation {
            registry
                .tool(&ToolName::new("send"))
                .and_then(ToolDeclaration::declared)
                .cloned()
                .expect("send is declared")
        }

        fn raw(gaps: Vec<Gap>, narrowing: bool) -> RawBlock {
            RawBlock {
                requirement_gaps: gaps,
                narrowing: narrowing.then(|| Narrowing {
                    from: Label::new(TRUSTED, Audience::public()),
                    to: Label::new(TRUSTED, Audience::restricted([ReaderId::new("insider")])),
                }),
            }
        }

        fn includes() -> Gap {
            Gap::Includes {
                recipients: group("team"),
            }
        }

        /// An authority that excepts one of the tool's tags rules on none of its label gaps, so
        /// the block asks no directory for that authority's mandate.
        #[test]
        fn a_block_reads_no_authority_that_excepts_the_tool() {
            let desk = Authority {
                except: tags(&["kept"]),
                ..authority("desk", "team", &["mail"])
            };
            let registry = registry_of(&[], desk, &["mail", "kept"]);
            assert!(block_atoms(&registry, &send(&registry), &raw(vec![includes()], false)).is_empty());
        }

        #[test]
        fn a_block_reads_each_component_the_gap_it_carries_consults() {
            let unconfined = registry(&[]);
            let confined = registry(&["send"]);
            let contract = send(&unconfined);
            let collect = |registry: &Registry, raw: &RawBlock| -> BTreeSet<SymbolicAtom> {
                block_atoms(registry, &contract, raw).into_iter().collect()
            };
            assert_eq!(
                collect(&unconfined, &raw(vec![includes()], false)),
                atoms(&["team"]),
                "an includes gap reads the in-scope authority; the input sanitizer reads its transition against the value"
            );
            assert_eq!(
                collect(
                    &unconfined,
                    &raw(
                        vec![Gap::TrustFloor {
                            required: TRUSTED,
                            actual: SUSPICIOUS
                        }],
                        false
                    ),
                ),
                atoms(&[]),
                "a trust-floor gap consults no reader ceiling"
            );
            assert_eq!(
                collect(&confined, &raw(vec![], true)),
                atoms(&[]),
                "a narrowing at a confined result point gathers nothing: the output sanitizers derive from the value"
            );
        }

        #[test]
        fn a_plan_reads_its_rulings_as_far_as_their_gaps_consult_the_mandate() {
            let registry = registry(&[]);
            let collect = |required: Vec<RequiredRuling>, steps: Vec<RemedyStep>| -> BTreeSet<SymbolicAtom> {
                let plan = ExecutableRemedyPlan {
                    id: PlanId::new(0),
                    steps,
                    required,
                };
                plan_atoms(&registry, &plan).into_iter().collect()
            };
            let desk = |covers: Vec<Gap>| RequiredRuling {
                authority: AuthorityName::new("desk"),
                covers,
            };
            assert_eq!(
                collect(
                    vec![desk(vec![includes()])],
                    vec![
                        RemedyStep::Authorize(AuthorityName::new("desk")),
                        RemedyStep::Sanitize(SanitizerName::new("redact")),
                    ]
                ),
                atoms(&["team"]),
                "a ruling over an includes gap reads the ceiling; a sanitize step reads its transition against the value"
            );
            assert_eq!(
                collect(
                    vec![desk(vec![Gap::TrustFloor {
                        required: TRUSTED,
                        actual: SUSPICIOUS
                    }])],
                    vec![RemedyStep::Accept(raw(vec![], true).narrowing.expect("a narrowing"))]
                ),
                atoms(&[]),
                "a ruling over no includes gap reads no ceiling; accepting reads nothing"
            );
        }
    }

    #[test]
    fn an_undecided_mandate_refuses_enumeration_with_its_atom_never_a_smaller_menu() {
        let tool = gated(
            "send",
            LabelRequirements {
                trust_floor: None,
                audience: vec![AudienceRequirement::Includes(RecipientSpec::Static(
                    DeclaredAudience::restricted([ReaderId::new("hr")]),
                ))],
            },
        );
        let team_desk = mandated(
            "desk",
            Mandate {
                reader_ceiling: Some(DeclaredAudience::Union(
                    crate::label::Clause::new(
                        [],
                        [crate::label::GroupRef::Named(crate::names::GroupName::new("team"))],
                        [],
                    )
                    .expect("a group clause"),
                )),
                ..Mandate::default()
            },
        );
        let global = mandated(
            "global",
            Mandate {
                reader_ceiling: Some(DeclaredAudience::literal(Audience::public())),
                ..Mandate::default()
            },
        );
        let registry = build(RegistryConfig {
            recorders: Default::default(),
            authorities: vec![team_desk, global],
            audience: crate::audience::AudienceConfig {
                sources: vec![crate::audience::SourceRegistration {
                    provider: crate::names::ProviderName::new("slack"),
                    templates: vec![
                        crate::audience::DeclaredTemplate::named("user-group/<handle>")
                            .expect("a well-formed template"),
                    ],
                }],
                groups: vec![crate::audience::NamedAudience {
                    name: crate::names::GroupName::new("team"),
                    within: None,
                    from: vec![crate::audience::SelectorSpec {
                        provider: "slack".to_string(),
                        selector: "user-group/team".to_string(),
                    }],
                }],
                ..crate::audience::AudienceConfig::default()
            },
            ..config(vec![tool])
        });
        let log = vec![opened(Label::new(
            TRUSTED,
            Audience::restricted([ReaderId::new("intern")]),
        ))];
        let proposal = call("send", json!({}));
        let projection = Projection::build(&log, log.len() as u64);
        let trajectory = traj();
        let views = projection.view(&trajectory);
        let contract = registry
            .annotation_of(&proposal)
            .expect("a test call resolves its annotation");
        let atom = SymbolicAtom::Group(crate::label::GroupRef::Named(crate::names::GroupName::new("team")));
        let unanswered = crate::label::TestContext::default();
        let raw = match check::evaluate(
            &contract,
            &views,
            &proposal,
            &CallStage::default(),
            CallRole::Ordinary,
            &unanswered.context(),
        ) {
            Ok(CheckOutcome::Block(raw)) => raw,
            other => panic!("expected a block, got {other:?}"),
        };
        let stage = CallStage::default();
        let blocked = || BlockedCall {
            occurrence: None,
            call: &proposal,
            contract: &contract,
            raw: &raw,
            stage: &stage,
            role: CallRole::Ordinary,
        };

        // The public-ceiling authority alone could cover the gap, yet the menu is not quietly
        // reconstructed around the undecided mandate: the enumeration refuses with the atom.
        assert_eq!(
            plan(&registry, &views, blocked(), &unanswered.context()),
            Err(MembershipNeeded {
                needed: vec![atom.clone()]
            }),
        );

        let answered = crate::label::TestContext {
            expansions: crate::label::Expansions::new([(atom, BTreeSet::from([ReaderId::new("hr")]))], []),
            ..Default::default()
        };
        let planned = plan(&registry, &views, blocked(), &answered.context()).expect("every atom is answered");
        assert_eq!(assigned(&planned), vec![vec!["desk"], vec!["global"]]);
    }

    #[test]
    fn waiver_sets_order_by_inclusion_ignoring_vector_order_and_duplicates() {
        let tool = requiring(
            "wire",
            Requires {
                history: vec![HistoryRequirement::NoPrior(EffectKind::new("spend"))],
                ..Requires::default()
            },
        );
        let waiver = |name: &str, kinds: Vec<&str>| {
            mandated(
                name,
                Mandate {
                    waivers: kinds.into_iter().map(EffectKind::new).collect(),
                    ..Mandate::default()
                },
            )
        };
        let registry = registry(
            vec![tool],
            vec![
                waiver("broad", vec!["notify", "spend"]),
                waiver("narrow", vec!["spend", "spend"]),
            ],
            vec![],
        );
        let log = vec![
            opened(Label::new(TRUSTED, Audience::public())),
            committed_effect(EffectKind::new("spend")),
        ];
        let planned = plan_of(&registry, &log, &call("wire", json!({})));
        assert_eq!(assigned(&planned), vec![vec!["narrow"], vec!["broad"]]);
    }

    fn open_reservation(tool: &str, kinds: &[&str]) -> Fact {
        let seed = ResolvedCall::new(ToolName::new(tool), crate::params::test_arguments(&json!({})));
        let annotation = ToolAnnotation {
            name: seed.tool().clone(),
            tags: vec![],
            description: None,
            parameters: crate::params::ToolParameters::open(),
            delta: Delta::NONE,
            forwards: Delta::NONE,
            emits: EffectSet::new(kinds.iter().copied().map(EffectKind::new)).expect("distinct generated effect kinds"),
            requires: Requires::default(),
        };
        Fact::DispatchOpened {
            trajectory: traj(),
            dispatch: crate::value::DispatchId::new(traj(), seed.digest(), 0),
            tool: seed.tool().clone(),
            arguments: seed.canonical_arguments().clone(),
            proposed_label: Label::new(TRUSTED, Audience::public()),
            receiving: Label::new(TRUSTED, Audience::public()),
            proposed_effects: annotation.emits.clone(),
            annotation: None,
            held: None,
            subject: crate::basis::fixture_subject(&traj()),
            evidence: crate::audience::AudienceEvidence::default(),
            terms: crate::fact::ReleaseTerms::none(),
        }
    }

    #[test]
    fn a_reservation_caused_no_prior_gap_enumerates_its_waiver_plans() {
        let guard = requiring(
            "guard",
            Requires {
                history: vec![HistoryRequirement::NoPrior(EffectKind::new("email.sent"))],
                ..Requires::default()
            },
        );
        let keeper = mandated(
            "keeper",
            Mandate {
                waivers: vec![EffectKind::new("email.sent")],
                ..Mandate::default()
            },
        );
        let registry = registry(vec![guard], vec![keeper], vec![]);
        let log = vec![
            opened(Label::new(TRUSTED, Audience::public())),
            open_reservation("send", &["email.sent"]),
        ];
        let planned = plan_of(&registry, &log, &call("guard", json!({})));
        assert!(planned.is_curable());
        assert_eq!(assigned(&planned), vec![vec!["keeper"]]);
    }

    #[test]
    fn a_prior_gap_is_waived_only_by_a_matching_prior_waiver() {
        let history = |requirement: HistoryRequirement| {
            requiring(
                "deploy",
                Requires {
                    history: vec![requirement],
                    ..Requires::default()
                },
            )
        };
        let waiving = |waivers: &[&str], prior_waivers: &[&str]| {
            mandated(
                "desk",
                Mandate {
                    waivers: waivers.iter().copied().map(EffectKind::new).collect(),
                    prior_waivers: prior_waivers.iter().copied().map(EffectKind::new).collect(),
                    ..Mandate::default()
                },
            )
        };
        let planned = |tool: ToolAnnotation, desk: Authority, log: &[Fact]| {
            plan_of(
                &registry(vec![tool], vec![desk], vec![]),
                log,
                &call("deploy", json!({})),
            )
        };
        let clean = vec![opened(Label::new(TRUSTED, Audience::public()))];
        let reviewed = EffectKind::new("reviewed");
        let after_review = vec![clean[0].clone(), committed_effect(reviewed.clone())];
        let prior = HistoryRequirement::Prior(reviewed.clone());
        let no_prior = HistoryRequirement::NoPrior(reviewed.clone());

        let waived = planned(history(prior.clone()), waiving(&[], &["reviewed"]), &clean);
        assert_eq!(waived.raw.requirement_gaps, [Gap::Prior(reviewed.clone())]);
        let [RemedyPlan::Executable(plan)] = waived.plans.as_slice() else {
            panic!("one ruling plan: {:?}", waived.plans);
        };
        assert_eq!(plan.steps, [RemedyStep::Authorize(AuthorityName::new("desk"))]);
        assert_eq!(
            plan.required,
            [RequiredRuling {
                authority: AuthorityName::new("desk"),
                covers: vec![Gap::Prior(reviewed.clone())],
            }]
        );

        for desk in [waiving(&["reviewed"], &[]), waiving(&[], &["approved"])] {
            let refused = planned(history(prior.clone()), desk, &clean);
            assert_eq!(refused.raw.requirement_gaps, [Gap::Prior(reviewed.clone())]);
            assert!(!refused.is_curable(), "{:?}", refused.plans);
        }

        let forbidden = planned(history(no_prior), waiving(&[], &["reviewed"]), &after_review);
        assert_eq!(forbidden.raw.requirement_gaps, [Gap::NoPrior(reviewed)]);
        assert!(!forbidden.is_curable(), "{:?}", forbidden.plans);
    }

    #[test]
    fn a_prior_waiver_binds_only_in_scope() {
        let tool = ToolAnnotation {
            tags: vec![TagName::new("prod")],
            ..requiring(
                "deploy",
                Requires {
                    history: vec![HistoryRequirement::Prior(EffectKind::new("reviewed"))],
                    ..Requires::default()
                },
            )
        };
        let desk = Authority {
            scope: Scope {
                tags: vec![TagName::new("staging")],
            },
            ..mandated(
                "desk",
                Mandate {
                    prior_waivers: vec![EffectKind::new("reviewed")],
                    ..Mandate::default()
                },
            )
        };
        let registry = registry(vec![tool], vec![desk], vec![]);
        let log = vec![opened(Label::new(TRUSTED, Audience::public()))];
        assert!(!plan_of(&registry, &log, &call("deploy", json!({}))).is_curable());
    }

    #[test]
    fn a_reservation_at_the_emitters_own_block_does_not_suppress_the_offer() {
        let delete = requiring(
            "delete_db",
            Requires {
                history: vec![HistoryRequirement::Prior(EffectKind::new("backup.done"))],
                ..Requires::default()
            },
        );
        let backup = ToolAnnotation {
            emits: EffectSet::new([EffectKind::new("backup.done")]).unwrap(),
            requires: Requires {
                history: vec![HistoryRequirement::NoPrior(EffectKind::new("lock"))],
                ..Requires::default()
            },
            ..plain_tool("backup")
        };
        let registry = registry(vec![delete, backup], vec![], vec![]);
        let expected = vec![redispatch("backup", vec![Gap::Prior(EffectKind::new("backup.done"))])];
        let clear = vec![opened(Label::new(TRUSTED, Audience::public()))];
        assert_eq!(
            plan_of(&registry, &clear, &call("delete_db", json!({}))).plans,
            expected
        );

        let reserved = vec![
            opened(Label::new(TRUSTED, Audience::public())),
            open_reservation("locker", &["lock"]),
        ];
        assert_eq!(
            plan_of(&registry, &reserved, &call("delete_db", json!({}))).plans,
            expected
        );
    }

    #[test]
    fn crossing_ceilings_are_incomparable_and_keep_enumeration_order() {
        let tool = gated(
            "send",
            LabelRequirements {
                trust_floor: None,
                audience: vec![AudienceRequirement::Includes(RecipientSpec::Static(
                    DeclaredAudience::restricted([ReaderId::new("hr")]),
                ))],
            },
        );
        let desk = |name: &str, ceiling: Audience| {
            mandated(
                name,
                Mandate {
                    reader_ceiling: Some(DeclaredAudience::literal(ceiling)),
                    ..Mandate::default()
                },
            )
        };
        let registry = registry(
            vec![tool],
            vec![
                desk(
                    "legal",
                    Audience::restricted([ReaderId::new("hr"), ReaderId::new("legal")]),
                ),
                desk(
                    "audit",
                    Audience::restricted([ReaderId::new("hr"), ReaderId::new("audit")]),
                ),
            ],
            vec![],
        );
        let log = vec![opened(Label::new(
            TRUSTED,
            Audience::restricted([ReaderId::new("intern")]),
        ))];
        let planned = plan_of(&registry, &log, &call("send", json!({})));
        assert_eq!(assigned(&planned), vec![vec!["legal"], vec!["audit"]]);
    }

    #[test]
    fn multi_gap_dominance_orders_the_menu_and_crossing_assignments_keep_enumeration_order() {
        let tool = gated(
            "send",
            LabelRequirements {
                trust_floor: Some(TRUSTED),
                audience: vec![AudienceRequirement::Includes(RecipientSpec::Static(
                    DeclaredAudience::restricted([ReaderId::new("hr")]),
                ))],
            },
        );
        let officer = |name: &str, ceiling: Trust, readers: Audience| {
            mandated(
                name,
                Mandate {
                    trust_ceiling: Some(ceiling),
                    reader_ceiling: Some(DeclaredAudience::literal(readers)),
                    ..Mandate::default()
                },
            )
        };
        let registry = build(RegistryConfig {
            recorders: Default::default(),
            trust_chain: TrustChain::new(vec!["suspicious".into(), "trusted".into(), "executive".into()]),
            authorities: vec![
                officer("strong", Trust::new(2), Audience::public()),
                officer("weak", TRUSTED, Audience::restricted([ReaderId::new("hr")])),
            ],
            ..config(vec![tool])
        });
        let log = vec![opened(Label::new(
            SUSPICIOUS,
            Audience::restricted([ReaderId::new("intern")]),
        ))];
        let planned = plan_of(&registry, &log, &call("send", json!({})));
        assert_eq!(
            assigned(&planned),
            vec![
                vec!["weak"],
                vec!["strong", "weak"],
                vec!["weak", "strong"],
                vec!["strong"],
            ]
        );
    }

    #[test]
    fn an_approver_of_one_mark_precedes_the_catch_all_whatever_order_declares_them() {
        let refund = ToolAnnotation {
            requires: Requires {
                attention: vec![MarkName::new("refund")],
                ..Requires::default()
            },
            ..plain_tool("refund_order")
        };
        let attending = |name: &str, attends: Attends| {
            mandated(
                name,
                Mandate {
                    attends,
                    ..Mandate::default()
                },
            )
        };
        let anyone = || attending("human-approval", Attends::Any);
        let desk = || {
            attending(
                "refund-desk",
                Attends::Named(vec![MarkName::new("refund"), MarkName::new("discount")]),
            )
        };
        let limit = || attending("refund-limit", Attends::Named(vec![MarkName::new("refund")]));
        let log = vec![opened(Label::new(TRUSTED, Audience::public()))];
        for authorities in [
            vec![anyone(), desk(), limit()],
            vec![limit(), anyone(), desk()],
            vec![desk(), limit(), anyone()],
        ] {
            let registry = registry(vec![refund.clone()], authorities, vec![]);
            let planned = plan_of(&registry, &log, &call("refund_order", json!({})));
            assert_eq!(
                assigned(&planned),
                vec![vec!["refund-limit"], vec!["refund-desk"], vec!["human-approval"]]
            );
        }
    }

    #[test]
    fn a_hint_never_changes_the_presented_order() {
        let tool = || gated("wire", floor(TRUSTED));
        let officer = |name: &str, hint: Option<Hint>| Authority {
            hint,
            ..trusted_up_to(name, TRUSTED)
        };
        let plain = registry(vec![tool()], vec![officer("a", None), officer("b", None)], vec![]);
        let hinted = registry(
            vec![tool()],
            vec![
                officer("a", None),
                officer(
                    "b",
                    Some(Hint::new("the fast lane — prefer this desk").expect("a short hint")),
                ),
            ],
            vec![],
        );
        let log = vec![opened(Label::new(SUSPICIOUS, Audience::public()))];
        let call = call("wire", json!({}));
        assert_eq!(
            assigned(&plan_of(&plain, &log, &call)),
            assigned(&plan_of(&hinted, &log, &call))
        );
    }

    fn denial(call: &ResolvedCall, authority: &str) -> Fact {
        Fact::Denial {
            trajectory: traj(),
            digest: call.digest(),
            authority: AuthorityName::new(authority),
        }
    }

    fn two_officer_registry() -> Registry {
        let tool = gated("wire", floor(TRUSTED));
        let officer = |name: &str| trusted_up_to(name, TRUSTED);
        registry(vec![tool], vec![officer("officer-a"), officer("officer-b")], vec![])
    }

    #[test]
    fn a_denied_authority_is_excluded_and_the_surviving_sibling_keeps_its_id() {
        let registry = two_officer_registry();
        let wire = call("wire", json!({"amount": 5}));
        let log = vec![opened(Label::new(SUSPICIOUS, Audience::public()))];
        let offered = plan_of(&registry, &log, &wire);
        assert_eq!(assigned(&offered), vec![vec!["officer-a"], vec!["officer-b"]]);
        let sibling = exec(&offered.plans[1]).clone();

        let log = vec![
            opened(Label::new(SUSPICIOUS, Audience::public())),
            denial(&wire, "officer-a"),
        ];
        let filtered = plan_of(&registry, &log, &wire);
        assert_eq!(assigned(&filtered), vec![vec!["officer-b"]]);
        assert_eq!(exec(&filtered.plans[0]), &sibling);
        assert_eq!(exec(&filtered.plans[0]).id, PlanId::new(1));
    }

    #[test]
    fn a_denial_binds_the_exact_rendered_call() {
        let registry = two_officer_registry();
        let denied_call = call("wire", json!({"amount": 5}));
        let log = vec![
            opened(Label::new(SUSPICIOUS, Audience::public())),
            denial(&denied_call, "officer-a"),
        ];
        assert_eq!(
            assigned(&plan_of(&registry, &log, &call("wire", json!({"amount": 6})))),
            vec![vec!["officer-a"], vec!["officer-b"]]
        );
        assert_eq!(
            assigned(&plan_of(&registry, &log, &denied_call)),
            vec![vec!["officer-b"]]
        );
    }

    #[test]
    fn a_sole_denied_authority_makes_the_block_terminally_planless() {
        let tool = gated("wire", floor(TRUSTED));
        let officer = trusted_up_to("officer", TRUSTED);
        let registry = registry(vec![tool], vec![officer], vec![]);
        let wire = call("wire", json!({}));
        let log = vec![
            opened(Label::new(SUSPICIOUS, Audience::public())),
            denial(&wire, "officer"),
        ];
        let planned = plan_of(&registry, &log, &wire);
        assert!(planned.plans.is_empty());
        assert!(!planned.is_curable());
    }

    #[test]
    fn a_target_denial_does_not_suppress_the_direct_redispatch() {
        let target = requiring(
            "send",
            Requires {
                label: floor(TRUSTED),
                history: vec![HistoryRequirement::Prior(EffectKind::new("receipt"))],
                ..Requires::default()
            },
        );
        let emitter = ToolAnnotation {
            emits: EffectSet::new([EffectKind::new("receipt")]).unwrap(),
            ..plain_tool("emitter")
        };
        let officer = trusted_up_to("officer", TRUSTED);
        let registry = registry(vec![target, emitter], vec![officer], vec![]);
        let send = call("send", json!({}));
        let expected = vec![redispatch("emitter", vec![Gap::Prior(EffectKind::new("receipt"))])];
        let log = vec![opened(Label::new(SUSPICIOUS, Audience::public()))];
        assert_eq!(plan_of(&registry, &log, &send).plans, expected);

        let log = vec![
            opened(Label::new(SUSPICIOUS, Audience::public())),
            denial(&send, "officer"),
        ];
        assert_eq!(plan_of(&registry, &log, &send).plans, expected);
    }

    #[test]
    fn a_denial_recorded_for_the_named_tools_own_call_does_not_remove_the_offer() {
        let target = requiring(
            "send",
            Requires {
                history: vec![HistoryRequirement::Prior(EffectKind::new("receipt"))],
                ..Requires::default()
            },
        );
        let emitter = ToolAnnotation {
            emits: EffectSet::new([EffectKind::new("receipt")]).unwrap(),
            requires: Requires {
                label: floor(TRUSTED),
                ..Requires::default()
            },
            ..plain_tool("emitter")
        };
        let gate = trusted_up_to("gate", TRUSTED);
        let registry = registry(vec![target, emitter], vec![gate], vec![]);
        let send = call("send", json!({}));
        let null_rendering = ResolvedCall::new(ToolName::new("emitter"), crate::params::test_arguments(&json!({})));
        let log = vec![
            opened(Label::new(SUSPICIOUS, Audience::public())),
            denial(&null_rendering, "gate"),
        ];
        let planned = plan_of(&registry, &log, &send);
        assert!(planned.plans.iter().any(|plan| matches!(
            plan,
            RemedyPlan::Redispatch(r) if r.tool() == &ToolName::new("emitter")
        )));
    }

    #[test]
    fn a_duplicated_requirement_entry_is_one_gap_and_mints_no_permuted_duplicates() {
        let tool = requiring(
            "wire",
            Requires {
                attention: vec![MarkName::new("signoff"), MarkName::new("signoff")],
                ..Requires::default()
            },
        );
        let attester = |name: &str| {
            mandated(
                name,
                Mandate {
                    attends: Attends::Named(vec![MarkName::new("signoff")]),
                    ..Mandate::default()
                },
            )
        };
        let registry = registry(vec![tool], vec![attester("a"), attester("b")], vec![]);
        let log = vec![opened(Label::new(TRUSTED, Audience::public()))];
        let planned = plan_of(&registry, &log, &call("wire", json!({})));
        assert_eq!(planned.plans.len(), 2);
        for plan in &planned.plans {
            assert_eq!(exec(plan).required.len(), 1);
            assert_eq!(
                exec(plan).required[0].covers,
                vec![Gap::Attention(MarkName::new("signoff"))]
            );
        }
    }

    #[test]
    fn one_authority_covering_both_gaps_is_one_grouped_ruling() {
        let tool = requiring(
            "wire",
            Requires {
                label: floor(TRUSTED),
                attention: vec![MarkName::new("signoff")],
                ..Requires::default()
            },
        );
        let officer = mandated(
            "officer",
            Mandate {
                trust_ceiling: Some(TRUSTED),
                attends: Attends::Named(vec![MarkName::new("signoff")]),
                ..Mandate::default()
            },
        );
        let registry = registry(vec![tool], vec![officer], vec![]);
        let log = vec![opened(Label::new(SUSPICIOUS, Audience::public()))];
        let planned = plan_of(&registry, &log, &call("wire", json!({})));
        assert_eq!(planned.plans.len(), 1);
        assert_eq!(exec(&planned.plans[0]).required.len(), 1);
        assert_eq!(
            exec(&planned.plans[0]).required[0].authority,
            AuthorityName::new("officer")
        );
        assert_eq!(exec(&planned.plans[0]).required[0].covers.len(), 2);
    }

    #[test]
    fn no_competent_authority_is_terminal() {
        let tool = gated("wire", floor(TRUSTED));
        let registry = registry(vec![tool], vec![], vec![]);
        let log = vec![opened(Label::new(SUSPICIOUS, Audience::public()))];
        let planned = plan_of(&registry, &log, &call("wire", json!({})));
        assert!(!planned.is_curable());
        assert!(planned.plans.is_empty());
        assert_eq!(planned.fork_advice, Some(ForkAdvice::SameLabel));
    }

    #[test]
    fn a_narrowing_marks_the_tools_an_annotator_labels_per_call() {
        let fetch = ToolAnnotation {
            delta: Delta {
                trust: None,
                audience: Some(DeltaAudience::Static(DeclaredAudience::restricted([ReaderId::new(
                    "insider",
                )]))),
            },
            ..plain_tool("fetch")
        };
        let annotated = |name: &str| ToolDeclaration::Annotated {
            name: ToolName::new(name),
            tags: vec![],
            description: None,
            parameters: crate::params::ToolParameters::open(),
            annotator: crate::names::AnnotatorName::new("classifier"),
            requires: Default::default(),
            delta_trust: None,
            on_no_answer: None,
        };
        let with = |others: Vec<ToolDeclaration>| {
            build(RegistryConfig {
                tools: std::iter::once(ToolDeclaration::Declared(fetch.clone()))
                    .chain(others)
                    .collect(),
                annotators: vec![crate::registry::AnnotatorDeclaration {
                    name: crate::names::AnnotatorName::new("classifier"),
                    trust: None,
                    audiences: None,
                    marks: None,
                    effects: None,
                }],
                ..config(vec![])
            })
        };
        let log = vec![opened(Label::new(TRUSTED, Audience::public()))];
        assert_eq!(
            plan_of(&with(vec![]), &log, &call("fetch", json!({}))).narrowing_impact,
            None,
            "a policy of fixed labels only has nothing the narrowing leaves unjudged"
        );
        assert_eq!(
            plan_of(
                &with(vec![annotated("shell"), annotated("mcp/*/search"), annotated("*")]),
                &log,
                &call("fetch", json!({}))
            )
            .narrowing_impact,
            Some(NarrowingImpact {
                unanswerable: vec![],
                sign_off: vec![],
                blocked: vec![],
                recipient_checked: vec![],
                per_call: vec![
                    ToolName::new("shell"),
                    ToolName::new("mcp/*/search"),
                    ToolName::new("*")
                ],
            }),
            "the annotated tool, the annotated name selector and the wildcard are labeled per call, so the impact marks them unjudged"
        );
    }

    /// A narrowing into a level this session can never answer stays on offer, and its impact
    /// says the step is one-way: a recipient check after it fails rather than going unjudged.
    #[test]
    fn a_narrowing_into_an_unanswerable_level_is_marked_one_way() {
        let level = |name: &str| DeclaredAudience::parse_entries(&[name.to_string()]).expect("a built-in level parses");
        let read_secret = ToolAnnotation {
            delta: Delta {
                trust: None,
                audience: Some(DeltaAudience::Static(level("self"))),
            },
            ..plain_tool("read_secret")
        };
        let send_internal = gated(
            "send_internal",
            LabelRequirements {
                trust_floor: None,
                audience: vec![AudienceRequirement::Includes(RecipientSpec::Static(level("internal")))],
            },
        );
        let registry = build(config(vec![read_secret, send_internal]));
        let log = vec![opened(Label::new(TRUSTED, Audience::of_declared(&level("internal"))))];
        let read = call("read_secret", json!({}));
        let unanswerable = crate::label::TestContext {
            expansions: Expansions::default().with_unmapped([ChainAudience::Self_]),
            ..Default::default()
        };

        let planned = plan_under(&registry, &log, &read, &unanswerable);
        assert!(
            planned
                .plans
                .iter()
                .filter_map(RemedyPlan::executable)
                .any(|plan| plan.narrowing().is_some()),
            "the acceptance stays on offer"
        );
        let impact = planned.narrowing_impact.expect("the narrowing has an impact");
        assert_eq!(impact.unanswerable, vec![ChainAudience::Self_]);
        assert_eq!(impact.blocked, vec![ToolName::new("send_internal")]);

        let mapped = plan_of(&registry, &log, &read).narrowing_impact;
        assert!(mapped.is_none_or(|impact| impact.unanswerable.is_empty()));
    }

    /// A recipient check after a narrowing into an unanswerable level fails outright, so an
    /// authority whose reader ceiling covers the recipients can still sign the call off.
    #[test]
    fn a_recipient_check_failing_on_an_unanswerable_level_counts_its_sign_off() {
        let audience = |name: &str| DeclaredAudience::parse_entries(&[name.to_string()]).expect("an audience parses");
        let read_secret = ToolAnnotation {
            delta: Delta {
                trust: None,
                audience: Some(DeltaAudience::Static(audience("self"))),
            },
            ..plain_tool("read_secret")
        };
        let send_team = gated(
            "send_team",
            LabelRequirements {
                trust_floor: None,
                audience: vec![AudienceRequirement::Includes(RecipientSpec::Static(audience("@team")))],
            },
        );
        let desk = mandated(
            "desk",
            Mandate {
                reader_ceiling: Some(audience("@team")),
                ..Mandate::default()
            },
        );
        let registry = build(RegistryConfig {
            authorities: vec![desk],
            audience: crate::audience::AudienceConfig {
                sources: vec![crate::audience::SourceRegistration {
                    provider: crate::names::ProviderName::new("slack"),
                    templates: vec![
                        crate::audience::DeclaredTemplate::named("user-group/<handle>")
                            .expect("a well-formed template"),
                    ],
                }],
                groups: vec![crate::audience::NamedAudience {
                    name: crate::names::GroupName::new("team"),
                    within: None,
                    from: vec![crate::audience::SelectorSpec {
                        provider: "slack".to_string(),
                        selector: "user-group/team".to_string(),
                    }],
                }],
                ..crate::audience::AudienceConfig::default()
            },
            ..config(vec![read_secret, send_team])
        });
        let log = vec![opened(Label::new(TRUSTED, Audience::public()))];
        let unanswerable = crate::label::TestContext {
            expansions: Expansions::default().with_unmapped([ChainAudience::Self_]),
            ..Default::default()
        };
        let impact = plan_under(&registry, &log, &call("read_secret", json!({})), &unanswerable)
            .narrowing_impact
            .expect("the narrowing has an impact");
        assert_eq!(
            (impact.sign_off, impact.blocked),
            (vec![ToolName::new("send_team")], vec![])
        );
    }

    #[test]
    fn a_narrowing_judges_a_tool_whose_prior_an_authority_waives() {
        let fetch = ToolAnnotation {
            delta: Delta {
                trust: Some(SUSPICIOUS),
                audience: None,
            },
            ..plain_tool("fetch")
        };
        let deploy = requiring(
            "deploy",
            Requires {
                label: floor(TRUSTED),
                history: vec![HistoryRequirement::Prior(EffectKind::new("reviewed"))],
                ..Requires::default()
            },
        );
        let desk = mandated(
            "desk",
            Mandate {
                prior_waivers: vec![EffectKind::new("reviewed")],
                ..Mandate::default()
            },
        );
        let registry = registry(vec![fetch, deploy], vec![desk], vec![]);
        let log = vec![opened(Label::new(TRUSTED, Audience::public()))];
        assert_eq!(
            plan_of(&registry, &log, &call("fetch", json!({}))).narrowing_impact,
            Some(NarrowingImpact {
                unanswerable: vec![],
                sign_off: vec![],
                blocked: vec![ToolName::new("deploy")],
                recipient_checked: vec![],
                per_call: vec![],
            })
        );
    }

    #[test]
    fn a_narrowing_names_the_tools_it_moves_to_sign_off_or_blocked() {
        let alice = || DeclaredAudience::restricted([ReaderId::new("alice")]);
        let insider = || DeclaredAudience::restricted([ReaderId::new("insider")]);
        let tool = |name: &str, tags: &[&str], recipients: Vec<RecipientSpec>| ToolAnnotation {
            tags: tags.iter().map(|tag| TagName::new(*tag)).collect(),
            requires: Requires {
                label: LabelRequirements {
                    trust_floor: None,
                    audience: recipients.into_iter().map(AudienceRequirement::Includes).collect(),
                },
                ..Requires::default()
            },
            ..plain_tool(name)
        };
        let to_alice = || vec![RecipientSpec::Static(alice())];
        let emitting = |mut tool: ToolAnnotation, effect: &str| {
            tool.emits = EffectSet::new([EffectKind::new(effect)]).expect("one effect");
            tool
        };
        let registry = registry(
            vec![
                {
                    let mut fetch = emitting(tool("fetch", &[], vec![]), "consumed");
                    fetch.delta.audience = Some(DeltaAudience::Static(insider()));
                    fetch
                },
                emitting(tool("approve", &[], vec![]), "approved"),
                tool("read(scope:org)", &[], to_alice()),
                tool("read", &[], vec![]),
                tool(
                    "post(scope:any)",
                    &["mail"],
                    vec![RecipientSpec::Placeholder("to".to_string())],
                ),
                tool("post", &["mail"], to_alice()),
                tool("share", &["docs"], to_alice()),
                tool("notify", &["docs", "mail"], to_alice()),
                {
                    let mut drain = tool("drain", &["mail"], to_alice());
                    drain.requires.history = vec![HistoryRequirement::NoPrior(EffectKind::new("consumed"))];
                    drain
                },
                {
                    let mut gated = tool("gated", &[], vec![]);
                    gated.requires.history = vec![HistoryRequirement::Prior(EffectKind::new("approved"))];
                    gated
                },
                tool("reply", &[], vec![RecipientSpec::Placeholder("to".to_string())]),
            ],
            vec![Authority {
                except: Vec::new(),
                name: AuthorityName::new("desk"),
                mandate: Mandate {
                    reader_ceiling: Some(alice()),
                    ..Mandate::default()
                },
                scope: Scope {
                    tags: vec![TagName::new("mail")],
                },
                hint: None,
            }],
            vec![Sanitizer {
                name: SanitizerName::new("scrub"),
                on: SanitizerPoints {
                    input: true,
                    output: false,
                },
                transition: DeclaredTransition::Audience {
                    from_includes: insider(),
                    to: DeclaredAudience::Public,
                },
                scope: Scope {
                    tags: vec![TagName::new("docs")],
                },
                hint: None,
            }],
        );
        let log = vec![opened(Label::new(TRUSTED, Audience::public()))];
        assert_eq!(
            plan_of(&registry, &log, &call("fetch", json!({}))).narrowing_impact,
            Some(NarrowingImpact {
                unanswerable: vec![],
                sign_off: vec![ToolName::new("post")],
                blocked: vec![ToolName::new("drain"), ToolName::new("read")],
                recipient_checked: vec![ToolName::new("post"), ToolName::new("reply")],
                per_call: vec![],
            }),
            "post needs desk; read's org variant has no remedy, and drain's consumed is committed by accepting \
             fetch; share and notify (an input hop through scrub), gated (a call to approve) and reply (its arguments) are \
             not analysed; post's argument-named variant and reply check recipients the narrowed audience reduces"
        );
        let parts = crate::label::TestContext::default();
        let trust_only = Narrowing {
            from: Label::new(TRUSTED, Audience::public()),
            to: Label::new(SUSPICIOUS, Audience::public()),
        };
        assert!(
            narrowing_impact(
                &registry,
                &trust_only,
                &EffectSet::default(),
                None,
                &|_| false,
                &|_| false,
                &parts.context(),
            )
            .is_none_or(|impact| impact.recipient_checked.is_empty()),
            "a narrowing that keeps the audience moves no recipient check"
        );
        let narrowed = vec![opened(Label::new(
            TRUSTED,
            Audience::restricted([ReaderId::new("insider")]),
        ))];
        assert_eq!(
            plan_of(&registry, &narrowed, &call("post", json!({}))).narrowing_impact,
            None,
            "a block that narrows nothing has no impact"
        );
    }

    /// The first matching rule decides a call, so a rule behind one that matches every call never
    /// does, and says nothing about what accepting costs. A battery's rules for several people
    /// stand before its own this way.
    #[test]
    fn a_rule_no_call_can_reach_is_not_part_of_the_impact() {
        let insider = || DeclaredAudience::restricted([ReaderId::new("insider")]);
        let to = |name: &str, recipients: DeclaredAudience| {
            ToolDeclaration::Declared(gated(
                name,
                LabelRequirements {
                    trust_floor: None,
                    audience: vec![AudienceRequirement::Includes(RecipientSpec::Static(recipients))],
                },
            ))
        };
        let per_call = |name: &str| ToolDeclaration::Annotated {
            name: ToolName::new(name),
            tags: vec![],
            description: None,
            parameters: crate::params::ToolParameters::open(),
            annotator: crate::names::AnnotatorName::new("classifier"),
            requires: Default::default(),
            delta_trust: None,
            on_no_answer: None,
        };
        let impact = |rules: Vec<ToolDeclaration>| {
            let fetch = ToolAnnotation {
                delta: Delta {
                    trust: None,
                    audience: Some(DeltaAudience::Static(insider())),
                },
                ..plain_tool("fetch")
            };
            let registry = build(RegistryConfig {
                tools: std::iter::once(ToolDeclaration::Declared(fetch)).chain(rules).collect(),
                annotators: vec![crate::registry::AnnotatorDeclaration {
                    name: crate::names::AnnotatorName::new("classifier"),
                    trust: None,
                    audiences: None,
                    marks: None,
                    effects: None,
                }],
                authorities: vec![mandated(
                    "desk",
                    Mandate {
                        reader_ceiling: Some(DeclaredAudience::Public),
                        ..Mandate::default()
                    },
                )],
                ..config(vec![])
            });
            let log = vec![opened(Label::new(TRUSTED, Audience::public()))];
            plan_of(&registry, &log, &call("fetch", json!({}))).narrowing_impact
        };
        let signed_off = |rules| impact(rules).map(|impact| (impact.sign_off, impact.per_call));
        let public = || DeclaredAudience::Public;
        let book = || vec![ToolName::new("book")];

        assert_eq!(impact(vec![to("book", insider()), to("book", public())]), None);
        assert_eq!(impact(vec![to("book", insider()), per_call("book")]), None);
        assert_eq!(
            signed_off(vec![to("book", public()), to("book", insider())]),
            Some((book(), vec![])),
            "the rule in front decides"
        );
        assert_eq!(
            signed_off(vec![to("book(room:oak)", insider()), to("book", public())]),
            Some((book(), vec![])),
            "a rule for some arguments leaves the next one within reach"
        );
        assert_eq!(
            signed_off(vec![to("book(room:oak)", insider()), per_call("book")]),
            Some((vec![], book()))
        );
    }

    #[test]
    fn a_tool_whose_own_narrowing_the_floor_refuses_is_not_promised_sign_off() {
        let alice = || DeclaredAudience::restricted([ReaderId::new("alice")]);
        let insider = || Audience::restricted([ReaderId::new("insider")]);
        let tool = |name: &str, trust: Option<Trust>| ToolAnnotation {
            tags: vec![TagName::new("mail")],
            delta: Delta { trust, audience: None },
            requires: Requires {
                label: LabelRequirements {
                    trust_floor: None,
                    audience: vec![AudienceRequirement::Includes(RecipientSpec::Static(alice()))],
                },
                ..Requires::default()
            },
            ..plain_tool(name)
        };
        let registry = registry(
            vec![
                tool("post", None),
                tool("lookup", Some(SUSPICIOUS)),
                {
                    let mut spent = tool("audit(scope:org)", None);
                    spent.requires.history = vec![HistoryRequirement::NoPrior(EffectKind::new("spent"))];
                    spent
                },
                tool("audit", None),
            ],
            vec![Authority {
                except: Vec::new(),
                name: AuthorityName::new("desk"),
                mandate: Mandate {
                    reader_ceiling: Some(alice()),
                    ..Mandate::default()
                },
                scope: Scope {
                    tags: vec![TagName::new("mail")],
                },
                hint: None,
            }],
            vec![],
        );
        let narrowing = Narrowing {
            from: Label::new(TRUSTED, Audience::public()),
            to: Label::new(TRUSTED, insider()),
        };
        let parts = crate::label::TestContext::default();
        let impact = |floor: Option<&Floor>| {
            narrowing_impact(
                &registry,
                &narrowing,
                &EffectSet::default(),
                floor,
                &|kind| kind == &EffectKind::new("spent"),
                &|_| false,
                &parts.context(),
            )
        };
        assert_eq!(
            impact(None),
            Some(NarrowingImpact {
                unanswerable: vec![],
                sign_off: vec![ToolName::new("lookup"), ToolName::new("post")],
                blocked: vec![],
                recipient_checked: vec![],
                per_call: vec![],
            }),
            "audit's org variant is blocked before and after, so its other variant's move is no news"
        );
        assert_eq!(
            impact(Some(&Floor::new(Label::new(TRUSTED, insider()), None))),
            Some(NarrowingImpact {
                unanswerable: vec![],
                sign_off: vec![ToolName::new("post")],
                blocked: vec![],
                recipient_checked: vec![],
                per_call: vec![],
            }),
            "under a trusted floor lookup's drop to suspicious never settles, before or after"
        );
    }

    #[test]
    fn acceptance_plan_for_pure_narrowing() {
        let tool = ToolAnnotation {
            delta: Delta {
                trust: None,
                audience: Some(DeltaAudience::Static(DeclaredAudience::restricted([ReaderId::new(
                    "insider",
                )]))),
            },
            ..plain_tool("get")
        };
        let registry = registry(vec![tool], vec![], vec![]);
        let log = vec![opened(Label::new(TRUSTED, Audience::public()))];
        let planned = plan_of(&registry, &log, &call("get", json!({})));
        assert!(planned.is_curable());
        assert_eq!(
            exec(&planned.plans[0]).steps,
            vec![RemedyStep::Accept(Narrowing {
                from: Label::new(TRUSTED, Audience::public()),
                to: Label::new(TRUSTED, Audience::restricted([ReaderId::new("insider")])),
            })]
        );
        assert_eq!(
            planned.fork_advice,
            Some(ForkAdvice::Narrowing {
                standing: FloorStanding::Unbound,
                sanitized_return: false,
                preserving_output: false,
            }),
            "a root with no return sanitizer registered is told a child can take the change, unsanitized"
        );
    }

    #[test]
    fn prior_gap_cured_by_a_redispatch() {
        let delete = ToolAnnotation {
            emits: EffectSet::new([EffectKind::new("db.deleted")]).unwrap(),
            requires: Requires {
                history: vec![HistoryRequirement::Prior(EffectKind::new("backup.done"))],
                ..Requires::default()
            },
            ..plain_tool("delete_db")
        };
        let backup = ToolAnnotation {
            emits: EffectSet::new([EffectKind::new("backup.done")]).unwrap(),
            ..plain_tool("backup")
        };
        let registry = registry(vec![delete, backup], vec![], vec![]);
        let log = vec![opened(Label::new(TRUSTED, Audience::public()))];
        let planned = plan_of(&registry, &log, &call("delete_db", json!({})));
        assert!(planned.is_curable());
        assert!(matches!(
            planned.plans.as_slice(),
            [RemedyPlan::Redispatch(r)] if r.tool() == &ToolName::new("backup")
        ));
    }

    #[test]
    fn prior_gap_with_multiple_emitters_surfaces_every_curative_redispatch() {
        let delete = requiring(
            "delete_db",
            Requires {
                history: vec![HistoryRequirement::Prior(EffectKind::new("backup.done"))],
                ..Requires::default()
            },
        );
        let backup = |name: &str| ToolAnnotation {
            emits: EffectSet::new([EffectKind::new("backup.done")]).unwrap(),
            ..plain_tool(name)
        };
        let registry = registry(
            vec![delete, backup("backup_full"), backup("backup_fast")],
            vec![],
            vec![],
        );
        let log = vec![opened(Label::new(TRUSTED, Audience::public()))];
        let planned = plan_of(&registry, &log, &call("delete_db", json!({})));
        assert!(planned.is_curable());
        let curative: Vec<&ToolName> = planned
            .plans
            .iter()
            .filter_map(|plan| match plan {
                RemedyPlan::Redispatch(r) => Some(r.tool()),
                RemedyPlan::Executable(_) => None,
            })
            .collect();
        assert_eq!(
            curative,
            vec![&ToolName::new("backup_fast"), &ToolName::new("backup_full")]
        );
    }

    #[test]
    fn an_emitters_own_unmet_static_includes_does_not_gate_the_offer() {
        let delete = requiring(
            "delete_db",
            Requires {
                history: vec![HistoryRequirement::Prior(EffectKind::new("backup.done"))],
                ..Requires::default()
            },
        );
        let backup = ToolAnnotation {
            emits: EffectSet::new([EffectKind::new("backup.done")]).unwrap(),
            requires: Requires {
                label: LabelRequirements {
                    trust_floor: None,
                    audience: vec![AudienceRequirement::Includes(RecipientSpec::Static(
                        DeclaredAudience::restricted([ReaderId::new("auditor")]),
                    ))],
                },
                ..Requires::default()
            },
            ..plain_tool("backup")
        };
        let registry = registry(vec![delete, backup], vec![], vec![]);
        let log = vec![opened(Label::new(
            TRUSTED,
            Audience::restricted([ReaderId::new("insider")]),
        ))];
        let planned = plan_of(&registry, &log, &call("delete_db", json!({})));
        assert_eq!(
            planned.plans,
            vec![redispatch("backup", vec![Gap::Prior(EffectKind::new("backup.done"))])]
        );
    }

    #[test]
    fn a_placeholder_bearing_emitter_is_advertised_like_any_other() {
        let archive = requiring(
            "archive",
            Requires {
                history: vec![HistoryRequirement::Prior(EffectKind::new("email.sent"))],
                ..Requires::default()
            },
        );
        let send = ToolAnnotation {
            parameters: crate::params::test_string_argument_schema("to"),
            emits: EffectSet::new([EffectKind::new("email.sent")]).unwrap(),
            requires: Requires {
                label: LabelRequirements {
                    trust_floor: None,
                    audience: vec![AudienceRequirement::Includes(RecipientSpec::Placeholder("to".into()))],
                },
                ..Requires::default()
            },
            ..plain_tool("send")
        };
        let registry = registry(vec![archive, send], vec![], vec![]);
        let log = vec![opened(Label::new(TRUSTED, Audience::public()))];
        let planned = plan_of(&registry, &log, &call("archive", json!({})));
        assert!(planned.is_curable());
        assert!(matches!(
            planned.plans.first(),
            Some(RemedyPlan::Redispatch(r)) if r.tool() == &ToolName::new("send")
        ));
    }

    #[test]
    fn prior_gap_without_emitter_is_terminal() {
        let delete = requiring(
            "delete_db",
            Requires {
                history: vec![HistoryRequirement::Prior(EffectKind::new("backup.done"))],
                ..Requires::default()
            },
        );
        let registry = registry(vec![delete], vec![], vec![]);
        let log = vec![opened(Label::new(TRUSTED, Audience::public()))];
        let planned = plan_of(&registry, &log, &call("delete_db", json!({})));
        assert!(!planned.is_curable());
    }

    #[test]
    fn attention_gap_routes_by_mark_not_scope() {
        let tool = ToolAnnotation {
            tags: vec![TagName::new("payments")],
            requires: Requires {
                attention: vec![MarkName::new("signoff")],
                ..Requires::default()
            },
            ..plain_tool("wire")
        };
        let officer = Authority {
            except: Vec::new(),
            name: AuthorityName::new("officer"),
            mandate: Mandate {
                attends: Attends::Named(vec![MarkName::new("signoff")]),
                ..Mandate::default()
            },
            scope: Scope {
                tags: vec![TagName::new("unrelated")],
            },
            hint: None,
        };
        let registry = registry(vec![tool], vec![officer], vec![]);
        let log = vec![opened(Label::new(TRUSTED, Audience::public()))];
        let planned = plan_of(&registry, &log, &call("wire", json!({})));
        assert_eq!(
            exec(&planned.plans[0]).steps,
            vec![RemedyStep::Authorize(AuthorityName::new("officer"))]
        );
    }

    /// An excepted tag takes a tool out of an authority's jurisdiction for its label gaps and
    /// leaves the authority's attention routing alone.
    #[test]
    fn an_excepted_tag_leaves_a_label_gap_terminal_and_an_attention_gap_routed() {
        let legacy = TagName::new("legacy");
        let signoff = Requires {
            attention: vec![MarkName::new("signoff")],
            ..Requires::default()
        };
        let rollout = Authority {
            except: vec![legacy.clone()],
            ..mandated(
                "rollout",
                Mandate {
                    trust_ceiling: Some(TRUSTED),
                    attends: Attends::Named(vec![MarkName::new("signoff")]),
                    ..Mandate::default()
                },
            )
        };
        let kept = ToolAnnotation {
            tags: vec![legacy.clone()],
            ..gated("send", floor(TRUSTED))
        };
        let marked = ToolAnnotation {
            tags: vec![legacy],
            ..requiring("wire", signoff)
        };
        let registry = registry(vec![kept, gated("post", floor(TRUSTED)), marked], vec![rollout], vec![]);
        let log = vec![opened(Label::new(SUSPICIOUS, Audience::public()))];
        let steps = |tool: &str| {
            let planned = plan_of(&registry, &log, &call(tool, json!({})));
            planned.plans.first().map(|plan| exec(plan).steps.clone())
        };
        let authorized = Some(vec![RemedyStep::Authorize(AuthorityName::new("rollout"))]);
        assert_eq!(steps("send"), None, "no authority covers the excepted tool's trust gap");
        assert_eq!(steps("post"), authorized, "the same gap on an untagged tool is covered");
        assert_eq!(steps("wire"), authorized, "an attention gap routes by its mark");
    }

    #[test]
    fn attention_with_wrong_mark_is_terminal() {
        let tool = requiring(
            "wire",
            Requires {
                attention: vec![MarkName::new("signoff")],
                ..Requires::default()
            },
        );
        let officer = mandated(
            "officer",
            Mandate {
                attends: Attends::Named(vec![MarkName::new("other")]),
                ..Mandate::default()
            },
        );
        let registry = registry(vec![tool], vec![officer], vec![]);
        let log = vec![opened(Label::new(TRUSTED, Audience::public()))];
        let planned = plan_of(&registry, &log, &call("wire", json!({})));
        assert!(!planned.is_curable());
    }

    #[test]
    fn a_catch_all_authority_remedies_any_mark_but_leaves_blocked_terminal() {
        let wire = requiring(
            "wire",
            Requires {
                attention: vec![MarkName::new("sentry-review")],
                ..Requires::default()
            },
        );
        let denied = requiring(
            "denied",
            Requires {
                attention: vec![MarkName::new(MarkName::BLOCKED)],
                ..Requires::default()
            },
        );
        let anyone = mandated(
            "anyone",
            Mandate {
                attends: Attends::Any,
                ..Mandate::default()
            },
        );
        let registry = registry(vec![wire, denied], vec![anyone], vec![]);
        let log = vec![opened(Label::new(TRUSTED, Audience::public()))];
        let reviewed = plan_of(&registry, &log, &call("wire", json!({})));
        assert_eq!(
            exec(&reviewed.plans[0]).steps,
            vec![RemedyStep::Authorize(AuthorityName::new("anyone"))]
        );
        let blocked = plan_of(&registry, &log, &call("denied", json!({})));
        assert!(!blocked.is_curable());
    }

    #[test]
    fn a_mutual_prerequisite_cycle_does_not_gate_the_direct_offer() {
        let a = ToolAnnotation {
            emits: EffectSet::new([EffectKind::new("ka")]).unwrap(),
            requires: Requires {
                history: vec![HistoryRequirement::Prior(EffectKind::new("kb"))],
                ..Requires::default()
            },
            ..plain_tool("a")
        };
        let b = ToolAnnotation {
            emits: EffectSet::new([EffectKind::new("kb")]).unwrap(),
            requires: Requires {
                history: vec![HistoryRequirement::Prior(EffectKind::new("ka"))],
                ..Requires::default()
            },
            ..plain_tool("b")
        };
        let registry = registry(vec![a, b], vec![], vec![]);
        let log = vec![opened(Label::new(TRUSTED, Audience::public()))];
        let planned = plan_of(&registry, &log, &call("a", json!({})));
        assert_eq!(
            planned.plans,
            vec![redispatch("b", vec![Gap::Prior(EffectKind::new("kb"))])]
        );
    }

    mod reference {
        use super::*;

        fn readers(audience: &Audience) -> Option<BTreeSet<ReaderId>> {
            if audience.is_public() {
                return None;
            }
            let mut clauses = audience.clauses();
            let clause = clauses.next().expect("a non-public literal audience holds a clause");
            assert!(clauses.next().is_none(), "reference audiences are literal");
            assert!(clause.chain().is_none() && clause.groups().next().is_none());
            Some(clause.readers().clone())
        }

        fn within(audience: &Audience, outer: &Audience) -> bool {
            match (readers(audience), readers(outer)) {
                (_, None) => true,
                (None, Some(_)) => false,
                (Some(a), Some(c)) => a.is_subset(&c),
            }
        }

        pub(super) fn coverable(authorities: &[Authority], gap: &Gap) -> bool {
            authorities.iter().any(|authority| match gap {
                Gap::TrustFloor { required, .. } => authority
                    .mandate
                    .trust_ceiling
                    .is_some_and(|ceiling| ceiling >= *required),
                Gap::Includes { recipients } => {
                    authority.mandate.reader_ceiling.as_ref().is_some_and(|ceiling| {
                        within(&Audience::of_declared(recipients), &Audience::of_declared(ceiling))
                    })
                }
                Gap::NoPrior(kind) => authority.mandate.waivers.contains(kind),
                Gap::Prior(kind) => authority.mandate.prior_waivers.contains(kind),
                Gap::Attention(mark) => authority.mandate.attends.covers(mark),
            })
        }

        pub(super) fn direct_set(registry: &Registry, raw: &RawBlock) -> Vec<(ToolName, Vec<Gap>)> {
            let mut expected = Vec::new();
            for tool in registry.tools().filter_map(crate::contract::ToolDeclaration::declared) {
                let clears: Vec<Gap> = raw
                    .requirement_gaps
                    .iter()
                    .filter(|gap| match gap {
                        Gap::Prior(kind) => tool.emits.contains(kind),
                        _ => false,
                    })
                    .cloned()
                    .collect();
                if !clears.is_empty() {
                    expected.push((tool.name.clone(), clears));
                }
            }
            expected
        }
    }

    fn decided(evaluation: crate::label::Evaluation) -> bool {
        match evaluation {
            crate::label::Evaluation::Holds => true,
            crate::label::Evaluation::Fails => false,
            crate::label::Evaluation::Needs(needed) => {
                panic!("literal audiences leave nothing undecided: {needed:?}")
            }
        }
    }

    fn redispatch(tool: &str, clears: Vec<Gap>) -> RemedyPlan {
        let plan = RedispatchPlan::new(ToolName::new(tool), clears).expect("a test claim is a valid redispatch");
        RemedyPlan::Redispatch(plan)
    }

    #[derive(Clone, Debug)]
    struct State {
        label: Label,
        effects: BTreeSet<EffectKind>,
        reservations: BTreeSet<EffectKind>,
    }

    impl State {
        fn partial(&self) -> Label {
            self.label.clone()
        }
    }

    fn effect(name: &str) -> EffectKind {
        EffectKind::new(name)
    }

    fn small_effect() -> impl Strategy<Value = EffectKind> {
        prop_oneof![Just(effect("e0")), Just(effect("e1"))]
    }

    fn small_audience() -> impl Strategy<Value = Audience> {
        prop_oneof![
            Just(Audience::public()),
            Just(Audience::restricted([ReaderId::new("r0")])),
            Just(Audience::restricted([ReaderId::new("r0"), ReaderId::new("r1")])),
        ]
    }

    fn a_delta() -> impl Strategy<Value = Delta> {
        (
            prop::option::of((0u8..2).prop_map(Trust::new)),
            prop::option::of(small_audience().prop_map(DeclaredAudience::literal)),
        )
            .prop_map(|(trust, audience)| Delta {
                trust,
                audience: audience.map(DeltaAudience::Static),
            })
    }

    fn an_includes() -> impl Strategy<Value = Option<AudienceRequirement>> {
        prop_oneof![
            Just(None),
            small_audience().prop_map(|a| Some(AudienceRequirement::Includes(RecipientSpec::Static(
                DeclaredAudience::literal(a)
            )))),
            Just(Some(AudienceRequirement::Includes(RecipientSpec::Placeholder(
                "to".into()
            )))),
        ]
    }

    fn a_requires() -> impl Strategy<Value = Requires> {
        (
            prop::option::of((0u8..2).prop_map(Trust::new)),
            an_includes(),
            prop::collection::vec(small_effect().prop_map(HistoryRequirement::Prior), 0..2),
            prop::collection::vec(small_effect().prop_map(HistoryRequirement::NoPrior), 0..2),
            prop::bool::ANY,
        )
            .prop_map(|(floor, includes, prior, no_prior, attend)| {
                let mut history = prior;
                history.extend(no_prior);
                Requires {
                    label: LabelRequirements {
                        trust_floor: floor,
                        audience: includes.into_iter().collect(),
                    },
                    history,
                    attention: if attend { vec![MarkName::new("m0")] } else { vec![] },
                }
            })
    }

    fn a_tool(index: usize) -> impl Strategy<Value = ToolAnnotation> {
        let name = ToolName::new(format!("t{index}"));
        (
            a_delta(),
            prop::collection::btree_set(small_effect(), 0..2),
            a_requires(),
        )
            .prop_map(move |(delta, emits, requires)| ToolAnnotation {
                description: Some("A test tool.".to_string()),
                name: name.clone(),
                tags: vec![],
                delta,
                parameters: crate::params::test_string_argument_schema("to"),
                forwards: Delta::NONE,
                emits: EffectSet::new(emits).expect("a btree_set draw is distinct"),
                requires,
            })
    }

    fn an_authority(index: usize) -> impl Strategy<Value = Authority> {
        let name = AuthorityName::new(format!("a{index}"));
        (
            prop::option::of((0u8..2).prop_map(Trust::new)),
            prop::option::of(small_audience()),
            prop::collection::vec(small_effect(), 0..2),
            prop::collection::vec(small_effect(), 0..2),
            prop_oneof![
                Just(Attends::Named(vec![])),
                Just(Attends::Named(vec![MarkName::new("m0")])),
                Just(Attends::Any),
            ],
        )
            .prop_map(
                move |(trust_ceiling, reader_ceiling, waivers, prior_waivers, attends)| Authority {
                    except: Vec::new(),
                    name: name.clone(),
                    mandate: Mandate {
                        trust_ceiling,
                        reader_ceiling: reader_ceiling.map(DeclaredAudience::literal),
                        waivers,
                        prior_waivers,
                        attends,
                    },
                    scope: Scope::default(),
                    hint: None,
                },
            )
    }

    fn a_state() -> impl Strategy<Value = State> {
        (
            (0u8..2).prop_map(Trust::new),
            small_audience(),
            prop::collection::btree_set(small_effect(), 0..2),
        )
            .prop_map(|(trust, audience, effects)| State {
                label: Label::new(trust, audience),
                effects,
                reservations: BTreeSet::new(),
            })
    }

    fn synthetic_call(tool: &ToolAnnotation) -> ResolvedCall {
        ResolvedCall::new(tool.name.clone(), crate::params::test_arguments(&json!({})))
    }

    fn a_sanitizer(index: usize) -> impl Strategy<Value = Sanitizer> {
        let name = SanitizerName::new(format!("s{index}"));
        prop_oneof![
            (small_audience(), small_audience()).prop_map(|(from_includes, to)| DeclaredTransition::Audience {
                from_includes: DeclaredAudience::literal(from_includes),
                to: DeclaredAudience::literal(to)
            }),
            ((0u8..2).prop_map(Trust::new), (0u8..2).prop_map(Trust::new))
                .prop_map(|(from_floor, to)| DeclaredTransition::Trust { from_floor, to }),
        ]
        .prop_map(move |transition| Sanitizer {
            name: name.clone(),
            on: SanitizerPoints {
                input: false,
                output: true,
            },
            transition,
            scope: Scope::default(),
            hint: None,
        })
    }

    fn rekeyed(
        tools: Vec<ToolAnnotation>,
        authorities: Vec<Authority>,
        sanitizers: Vec<Sanitizer>,
    ) -> (Vec<ToolAnnotation>, Vec<Authority>, Vec<Sanitizer>) {
        let tools = tools
            .into_iter()
            .enumerate()
            .map(|(i, mut t)| {
                t.name = ToolName::new(format!("t{i}"));
                t
            })
            .collect();
        let authorities = authorities
            .into_iter()
            .enumerate()
            .filter_map(|(i, mut a)| {
                a.name = AuthorityName::new(format!("a{i}"));
                if a.mandate.is_empty() { None } else { Some(a) }
            })
            .collect();
        let sanitizers = sanitizers
            .into_iter()
            .enumerate()
            .map(|(i, mut s)| {
                s.name = SanitizerName::new(format!("s{i}"));
                s
            })
            .collect();
        (tools, authorities, sanitizers)
    }

    /// `None` when the draw exceeds the planner cap.
    fn loaded(
        tools: Vec<ToolAnnotation>,
        authorities: Vec<Authority>,
        sanitizers: Vec<Sanitizer>,
    ) -> Result<Option<Registry>, TestCaseError> {
        let built = Registry::build_covered(RegistryConfig {
            recorders: Default::default(),
            authorities,
            sanitizers,
            ..config(tools)
        });
        if matches!(built, Err(crate::registry::LoadError::TooManyPlanAlternatives { .. })) {
            return Ok(None);
        }
        prop_assert!(built.is_ok(), "generated config must load: {:?}", built.err());
        Ok(built.ok())
    }

    struct GeneratedBlock<'r> {
        contract: &'r ToolAnnotation,
        raw: RawBlock,
        planned: PlannedBlock,
    }

    /// The plan for the `target`-th generated tool's call in `state`; `None` when the call does not block.
    fn planned_block<'r>(registry: &'r Registry, state: &State, target: usize) -> Option<GeneratedBlock<'r>> {
        let target = ToolName::new(format!("t{}", target % registry.tools().count().max(1)));
        let contract = registry
            .tool(&target)
            .expect("target is modulo the re-keyed tool count")
            .declared()
            .expect("generated tools are declared");
        let call = synthetic_call(contract);
        let has_committed = |kind: &EffectKind| state.effects.contains(kind);
        let has_reserved = |kind: &EffectKind| state.reservations.contains(kind);
        let parts = crate::label::TestContext::default();
        let raw = check::evaluate_state(
            contract,
            &state.partial(),
            &has_committed,
            &has_reserved,
            check::CallReads::Resolved(&call),
            &CallStage::default(),
            &parts.context(),
        )
        .expect("literal audiences leave nothing undecided");
        if raw.requirement_gaps.is_empty() && raw.narrowing.is_none() {
            return None;
        }
        let mut log = vec![opened(state.label.clone())];
        for kind in &state.effects {
            log.push(committed_effect(kind.clone()));
        }
        let projection = Projection::build(&log, log.len() as u64);
        let trajectory = traj();
        let views = projection.view(&trajectory);
        let planned = plan(
            registry,
            &views,
            BlockedCall {
                occurrence: None,
                call: &call,
                contract,
                raw: &raw,
                stage: &CallStage::default(),
                role: CallRole::Ordinary,
            },
            &parts.context(),
        )
        .expect("literal audiences leave nothing undecided");
        Some(GeneratedBlock { contract, raw, planned })
    }

    proptest! {
        #[test]
        fn planner_agrees_with_reference_oracle(
            tools in prop::collection::vec(a_tool(0), 1..4),
            authorities in prop::collection::vec(an_authority(0), 0..3),
            sanitizers in prop::collection::vec(a_sanitizer(0), 0..2),
            state in a_state(),
            target in 0usize..3,
        ) {
            let (tools, authorities, sanitizers) = rekeyed(tools, authorities, sanitizers);
            let Some(registry) = loaded(tools, authorities, sanitizers)? else {
                return Ok(());
            };
            let Some(GeneratedBlock { raw, planned, .. }) = planned_block(&registry, &state, target) else {
                return Ok(());
            };

            let coverable = raw
                .requirement_gaps
                .iter()
                .all(|gap| reference::coverable(registry.authorities(), gap));
            let has_executable = planned.plans.iter().any(|plan| plan.executable().is_some());
            prop_assert_eq!(has_executable, coverable);

            let offered: Vec<(ToolName, Vec<Gap>)> = planned
                .plans
                .iter()
                .filter_map(|plan| match plan {
                    RemedyPlan::Redispatch(redispatch) => {
                        Some((redispatch.tool().clone(), redispatch.clears().to_vec()))
                    }
                    RemedyPlan::Executable(_) => None,
                })
                .collect();
            let expected = match coverable || raw.requirement_gaps.is_empty() {
                true => Vec::new(),
                false => reference::direct_set(&registry, &raw),
            };
            prop_assert_eq!(offered, expected);
        }

        #[test]
        fn every_call_stage_menu_fits_the_recomputed_bound(
            tools in prop::collection::vec(a_tool(0), 1..4),
            authorities in prop::collection::vec(an_authority(0), 0..3),
            sanitizers in prop::collection::vec(a_sanitizer(0), 0..2),
            state in a_state(),
            target in 0usize..3,
        ) {
            let (tools, authorities, sanitizers) = rekeyed(tools, authorities, sanitizers);
            let Some(registry) = loaded(tools, authorities, sanitizers)? else {
                return Ok(());
            };
            let Some(GeneratedBlock { contract, planned, .. }) = planned_block(&registry, &state, target) else {
                return Ok(());
            };

            let authorities = registry.authorities();
            let mut bound: u128 = 1;
            let mut multiply = |competent: usize| bound = bound.saturating_mul(competent.max(1) as u128);
            if let Some(floor) = contract.requires.trust_floor() {
                multiply(
                    authorities
                        .iter()
                        .filter(|a| a.mandate.trust_ceiling.is_some_and(|ceiling| ceiling >= floor))
                        .count(),
                );
            }
            let mut seen_includes: Vec<&AudienceRequirement> = Vec::new();
            for requirement in contract.requires.audience_requirements() {
                if matches!(requirement, AudienceRequirement::Includes(_)) && !seen_includes.contains(&requirement) {
                    seen_includes.push(requirement);
                }
            }
            let includes_entries = seen_includes.len();
            for _ in 0..includes_entries {
                multiply(
                    authorities
                        .iter()
                        .filter(|a| a.mandate.reader_ceiling.is_some())
                        .count(),
                );
            }
            let no_priors: BTreeSet<&EffectKind> = contract
                .requires
                .history
                .iter()
                .filter_map(|requirement| match requirement {
                    HistoryRequirement::NoPrior(kind) => Some(kind),
                    HistoryRequirement::Prior(_) => None,
                })
                .collect();
            for kind in &no_priors {
                multiply(authorities.iter().filter(|a| a.mandate.waivers.contains(kind)).count());
            }
            let priors: BTreeSet<&EffectKind> = contract
                .requires
                .history
                .iter()
                .filter_map(|requirement| match requirement {
                    HistoryRequirement::Prior(kind) => Some(kind),
                    HistoryRequirement::NoPrior(_) => None,
                })
                .collect();
            for kind in &priors {
                multiply(authorities.iter().filter(|a| a.mandate.prior_waivers.contains(kind)).count());
            }
            let marks: BTreeSet<_> = contract.requires.attention_marks().iter().collect();
            for mark in &marks {
                multiply(authorities.iter().filter(|a| a.mandate.attends.covers(mark)).count());
            }
            let output_sanitizers = registry.sanitizers().filter(|sanitizer| sanitizer.on.output).count();
            let withhold = u128::from(
                registry.profile().confines_result(&contract.name) && !contract.emits.is_empty(),
            );
            bound = bound.saturating_mul(1 + withhold + output_sanitizers as u128);
            let redispatches = registry
                .tools()
                .filter_map(ToolDeclaration::declared)
                .filter(|candidate| candidate.emits.iter().any(|kind| priors.contains(kind)))
                .count() as u128;
            bound = bound.saturating_add(redispatches);

            prop_assert!(
                (planned.plans.len() as u128) <= bound,
                "menu of {} exceeds the recomputed bound {}",
                planned.plans.len(),
                bound
            );
        }

        #[test]
        fn planner_enumerates_exactly_the_sound_assignments(
            tools in prop::collection::vec(a_tool(0), 1..3),
            authorities in prop::collection::vec(an_authority(0), 0..3),
            state in a_state(),
            target in 0usize..3,
        ) {
            let (tools, authorities, _) = rekeyed(tools, authorities, Vec::new());
            let Some(registry) = loaded(tools, authorities.clone(), Vec::new())? else {
                return Ok(());
            };
            let Some(GeneratedBlock { contract, raw, planned }) = planned_block(&registry, &state, target) else {
                return Ok(());
            };
            let parts = crate::label::TestContext::default();

            let competent = |authority: &Authority, gap: &Gap| -> bool {
                let scoped = authority.in_scope(&contract.tags);
                match gap {
                    Gap::TrustFloor { required, .. } =>
                        scoped && authority.mandate.trust_ceiling.is_some_and(|c| c >= *required),
                    Gap::Includes { recipients } => scoped && authority.mandate.reader_ceiling.as_ref()
                        .is_some_and(|c| decided(Audience::of_declared(c).includes(recipients, &parts.context()))),
                    Gap::NoPrior(kind) => scoped && authority.mandate.waivers.contains(kind),
                    Gap::Prior(kind) => scoped && authority.mandate.prior_waivers.contains(kind),
                    Gap::Attention(mark) => authority.mandate.attends.covers(mark),
                }
            };
            let per_gap: Vec<Vec<&Authority>> = raw.requirement_gaps.iter()
                .map(|gap| authorities.iter().filter(|a| competent(a, gap)).collect())
                .collect();
            let enumerated: Vec<Vec<(AuthorityName, Vec<Gap>)>> = if per_gap.iter().any(Vec::is_empty) {
                Vec::new()
            } else {
                let mut combos: Vec<Vec<(AuthorityName, Vec<Gap>)>> = vec![Vec::new()];
                for (gap, options) in raw.requirement_gaps.iter().zip(&per_gap) {
                    let mut next = Vec::new();
                    for combo in &combos {
                        for option in options {
                            let mut grouped = combo.clone();
                            match grouped.iter_mut().find(|(name, _)| name == &option.name) {
                                Some((_, covers)) => covers.push(gap.clone()),
                                None => grouped.push((option.name.clone(), vec![gap.clone()])),
                            }
                            next.push(grouped);
                        }
                    }
                    combos = next;
                }
                let mut unique = Vec::new();
                for combo in combos {
                    if !unique.contains(&combo) {
                        unique.push(combo);
                    }
                }
                unique
            };

            let mandate_of = |name: &AuthorityName| {
                &authorities.iter().find(|a| &a.name == name).expect("assignments name generated authorities").mandate
            };
            let power_cmp = |gap: &Gap, a: &AuthorityName, b: &AuthorityName| -> Option<std::cmp::Ordering> {
                use std::cmp::Ordering as O;
                let inclusion = |a_in_b: bool, b_in_a: bool| match (a_in_b, b_in_a) {
                    (true, true) => Some(O::Equal),
                    (true, false) => Some(O::Less),
                    (false, true) => Some(O::Greater),
                    (false, false) => None,
                };
                let (a, b) = (mandate_of(a), mandate_of(b));
                match gap {
                    Gap::TrustFloor { .. } => Some(a.trust_ceiling.unwrap().cmp(&b.trust_ceiling.unwrap())),
                    Gap::Includes { .. } => {
                        let ceiling = |mandate: &Mandate| mandate.reader_ceiling.clone().unwrap();
                        let (ca, cb) = (ceiling(a), ceiling(b));
                        let covers = |outer: &DeclaredAudience, inner: &DeclaredAudience| {
                            decided(Audience::of_declared(outer).includes(inner, &parts.context()))
                        };
                        inclusion(covers(&cb, &ca), covers(&ca, &cb))
                    }
                    Gap::NoPrior(_) => {
                        let sa: std::collections::BTreeSet<_> = a.waivers.iter().collect();
                        let sb: std::collections::BTreeSet<_> = b.waivers.iter().collect();
                        inclusion(sa.is_subset(&sb), sb.is_subset(&sa))
                    }
                    Gap::Prior(_) => {
                        let sa: std::collections::BTreeSet<_> = a.prior_waivers.iter().collect();
                        let sb: std::collections::BTreeSet<_> = b.prior_waivers.iter().collect();
                        inclusion(sa.is_subset(&sb), sb.is_subset(&sa))
                    }
                    Gap::Attention(_) => {
                        let marks = |attends: &Attends| match attends {
                            Attends::Any => None,
                            Attends::Named(marks) => Some(marks.iter().cloned().collect::<std::collections::BTreeSet<_>>()),
                        };
                        match (marks(&a.attends), marks(&b.attends)) {
                            (None, None) => Some(O::Equal),
                            (Some(_), None) => Some(O::Less),
                            (None, Some(_)) => Some(O::Greater),
                            (Some(a), Some(b)) => inclusion(a.is_subset(&b), b.is_subset(&a)),
                        }
                    }
                }
            };
            let precedes = |a: &Vec<(AuthorityName, Vec<Gap>)>, b: &Vec<(AuthorityName, Vec<Gap>)>| -> bool {
                let assigned = |combo: &Vec<(AuthorityName, Vec<Gap>)>, gap: &Gap| {
                    combo.iter().find(|(_, covers)| covers.contains(gap)).expect("every gap is covered").0.clone()
                };
                let mut strictly_less = false;
                for gap in &raw.requirement_gaps {
                    match power_cmp(gap, &assigned(a, gap), &assigned(b, gap)) {
                        Some(std::cmp::Ordering::Less) => strictly_less = true,
                        Some(std::cmp::Ordering::Equal) => {}
                        Some(std::cmp::Ordering::Greater) | None => return false,
                    }
                }
                strictly_less
            };
            let mut expected = enumerated;
            if raw.narrowing.is_some() && !contract.emits.is_empty() {
                expected = expected.into_iter().flat_map(|assignment| [assignment.clone(), assignment]).collect();
            }

            let mut actual: Vec<Vec<(AuthorityName, Vec<Gap>)>> = planned.plans.iter()
                .filter_map(RemedyPlan::executable)
                .map(|p| p.required.iter().map(|r| (r.authority.clone(), r.covers.clone())).collect())
                .collect();
            for i in 0..actual.len() {
                for j in (i + 1)..actual.len() {
                    prop_assert!(!precedes(&actual[j], &actual[i]),
                        "presented order inverts a dominance edge: {:?} precedes {:?}", actual[j], actual[i]);
                }
            }
            // The menu is checked as a multiset: presentation order is constrained only by the
            // dominance loop above, not by the reference's enumeration order.
            actual.sort_by_cached_key(|assignment| format!("{assignment:?}"));
            expected.sort_by_cached_key(|assignment| format!("{assignment:?}"));
            prop_assert_eq!(actual, expected);
        }
    }

    fn committed_effect(kind: EffectKind) -> Fact {
        let dispatch = crate::value::DispatchId::new(
            traj(),
            ResolvedCall::new(
                ToolName::new("seed"),
                crate::params::test_arguments(&json!({ "k": kind.as_str() })),
            )
            .digest(),
            0,
        );
        Fact::DispatchClosed {
            trajectory: traj(),
            dispatch,
            outcome: crate::fact::CloseOutcome::Success {
                effects: EffectSet::new([kind]).unwrap(),
            },
        }
    }

    /// The runtime applies a plan at its block only when every step is a ruling by an
    /// authority it accepts, or the acceptance of a narrowing where the family allows any or the
    /// parent's declared floor holds its target. A floor below the target accepts nothing.
    #[test]
    fn a_plan_auto_applies_only_as_rulings_and_the_acceptances_its_family_allows() {
        let narrowing = Narrowing {
            from: Label::new(TRUSTED, Audience::public()),
            to: Label::new(SUSPICIOUS, Audience::public()),
        };
        let stock = || RemedyStep::Authorize(AuthorityName::new("stock"));
        let other = || RemedyStep::Authorize(AuthorityName::new("other"));
        let accept = || RemedyStep::Accept(narrowing.clone());
        let output = || RemedyStep::Sanitize(SanitizerName::new("scrub"));
        let input = || RemedyStep::Derive(SanitizerName::new("redact"));
        let declare = || RemedyStep::Return(ReturnRoute::Raw);
        let within = Floor::new(Label::new(SUSPICIOUS, Audience::public()), None);
        let above = Floor::new(Label::new(TRUSTED, Audience::public()), None);
        // (steps, under rulings only, under rulings only within a declared floor, under rulings
        // and accept)
        let table = [
            (vec![stock()], true, true, true),
            (vec![stock(), stock()], true, true, true),
            (vec![accept()], false, true, true),
            (vec![accept(), stock()], false, true, true),
            (vec![other()], false, false, false),
            (vec![accept(), other()], false, false, false),
            (vec![RemedyStep::Withhold], false, false, false),
            (vec![accept(), output()], false, false, false),
            (vec![output()], false, false, false),
            (vec![input()], false, false, false),
            (vec![stock(), input()], false, false, false),
            (vec![declare()], false, false, false),
            (
                vec![accept(), RemedyStep::Return(ReturnRoute::Void)],
                false,
                false,
                false,
            ),
            (vec![], false, false, false),
        ];
        for (steps, rulings_only, rulings_only_within, rulings_and_accept) in table {
            let plan = ExecutableRemedyPlan {
                id: PlanId::new(0),
                steps: steps.clone(),
                required: Vec::new(),
            };
            let rules = |authority: &AuthorityName| authority.as_str() == "stock";
            assert_eq!(
                plan.auto_applies(AutoApply::RulingsOnly, None, rules),
                rulings_only,
                "{steps:?} under rulings only"
            );
            assert_eq!(
                plan.auto_applies(AutoApply::RulingsOnly, Some(&above), rules),
                rulings_only,
                "{steps:?} under rulings only, below the declared floor"
            );
            assert_eq!(
                plan.auto_applies(AutoApply::RulingsOnly, Some(&within), rules),
                rulings_only_within,
                "{steps:?} under rulings only, within the declared floor"
            );
            assert_eq!(
                plan.auto_applies(AutoApply::RulingsAndAccept, None, rules),
                rulings_and_accept,
                "{steps:?} under rulings and accept"
            );
        }
    }
}
