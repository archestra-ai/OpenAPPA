//! The engine's one mutation boundary: the sealed batch and the view it was computed against.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::audience::AudienceEvidence;
use crate::candidate::{ConfinedFrom, DerivedCandidate, SanitizerLineage};
use crate::check::{Gap, Narrowing};
use crate::engine::Engine;
use crate::execute::AuthorityEvidence;
use crate::fact::{
    BoundaryKind, CloseOutcome, EffectSet, Fact, ReturnDerivation, ReturnPolicy, ReturnSanitizer, TrajectoryOpening,
};
use crate::label::Label;
use crate::names::{AuthorityName, SanitizerName};
use crate::plan::PlannedBlock;
use crate::profile::PolicyRevision;
use crate::projection::{Projection, Views};
use crate::registry::TrustChain;
use crate::value::{
    ChildReturnId, DispatchId, ForkId, Provenance, RawResultDigest, ResolvedCall, TrajectoryId, ValueBody,
};

/// The identity of one complete policy-content payload for one trajectory. Runtime
/// supplies it as a nonce — it is the party that knows a delivery retry from a fresh response —
/// and the engine binds it to the payload, so repeating it returns the recorded decision and
/// reusing it for different content is refused.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ProposalBatchId(String);

impl ProposalBatchId {
    pub fn new(id: impl Into<String>) -> ProposalBatchId {
        ProposalBatchId(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The record a decided proposal batch answers a repeat from: the trajectory that decided
/// it, its proposals as the validator resolved them (annotation included, so a repeat is
/// judged on the payload that was decided, never a fresh consult), its spawn mark, and the
/// pinned audience evidence the decision consumed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedBatch {
    pub trajectory: TrajectoryId,
    pub proposals: Vec<ResolvedCall>,
    pub spawn: Option<SpawnMark>,
    pub evidence: AudienceEvidence,
}

/// One model response's complete policy content: every exposed provider-run
/// result, the ordered calls it proposed for one trajectory, and at most one spawn mark — under
/// the identity that makes the act repeatable. Nothing else in a response is policy content, and
/// a response carrying none of these is no engine event at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProposalBatch {
    pub id: ProposalBatchId,
    pub trajectory: TrajectoryId,
    /// The provider-run results this response exposed, in the order it exposed them.
    /// They are admitted before any sibling is checked, because the model has already read them.
    pub provider_results: Vec<ProviderResult>,
    pub proposals: Vec<ProposedCall>,
    /// Which proposal, if any, the runtime marks as the deployment's context-controlled spawn.
    /// Runtime names it — no configuration surface does — and the marked call is checked
    /// and released like any other. The engine refuses the mark where the deployment declares no
    /// context control.
    pub spawn: Option<SpawnMark>,
    /// The host's identity for the call this batch proposes, where it names one: an approval
    /// bound to another occurrence is not spent here.
    pub occurrence: Option<crate::value::CallOccurrence>,
    /// One fresh 256-bit random value for this act. The engine mixes it into every block
    /// and offer identity it derives here and keeps none of it: entropy is input data, never engine
    /// state. Runtime supplies it per act and allocates no offer identity of its own.
    pub offer_nonce: crate::value::OfferNonce,
    /// The typed evidence the runtime obtained for this act. A batch carrying none is the
    /// ordinary case; the engine asks only when a block turns on a fact.
    pub evidence: Vec<Evidence>,
    /// The pinned audience primitives the runtime gathered for this act: the source answers
    /// and member lookups that answer every atom the engine named in a `MembershipNeeded`
    /// refusal of this same act.
    pub audience: AudienceEvidence,
}

/// One model-directed call as the harness presents it for dispatch: a tool name and
/// untrusted argument bytes representing the value the harness would execute.
/// Only the engine turns this into a [`ResolvedCall`], so no caller can present a
/// payload under a schema the registry does not hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProposedCall {
    pub tool: crate::value::ToolName,
    pub arguments: Vec<u8>,
    /// The complete annotation the runtime obtained for this call where its declaration routes
    /// through an Annotator, with the mandate that authorized it. Payload, not decoration: the
    /// same tool and arguments under a different annotation is a different act. `None` proposes
    /// a statically declared call.
    pub annotation: Option<crate::contract::PinnedAnnotation>,
}

/// One provider-run result the response exposed: the tool the provider ran inside the
/// inference call, and the body the model has already read. There is no dispatch to name — the
/// engine never released it and cannot have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderResult {
    pub tool: crate::value::ToolName,
    pub body: ValueBody,
}

/// The one proposal of a batch that spawns children: its position among the
/// batch's proposals, and how many children it starts. At most one exists, which is what makes it
/// an `Option` rather than a flag per proposal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "MarkRecord", into = "MarkRecord")]
pub struct SpawnMark {
    index: usize,
    kind: SpawnKind,
    /// The host declared a deferred return on this proposal. Only a single spawn carries it.
    deferral: bool,
}

#[derive(Serialize, Deserialize)]
struct MarkRecord {
    index: usize,
    kind: SpawnKind,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    deferral: bool,
}

impl From<SpawnMark> for MarkRecord {
    fn from(mark: SpawnMark) -> MarkRecord {
        MarkRecord {
            index: mark.index,
            kind: mark.kind,
            deferral: mark.deferral,
        }
    }
}

impl TryFrom<MarkRecord> for SpawnMark {
    type Error = &'static str;

    fn try_from(record: MarkRecord) -> Result<SpawnMark, Self::Error> {
        Ok(SpawnMark {
            index: record.index,
            kind: record.kind,
            deferral: record.deferral,
        })
    }
}

/// How many children one spawn starts under its single return declaration. A single spawn binds
/// its fork to one child. A fan-out spawn binds none itself: each child it starts gets a member
/// fork of its own, prepared when that child starts, under the same return policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum SpawnKind {
    Single,
    FanOut,
}

impl SpawnMark {
    pub const fn at(index: usize) -> SpawnMark {
        SpawnMark {
            index,
            kind: SpawnKind::Single,
            deferral: false,
        }
    }

    /// A single spawn whose host declared a deferred return on this proposal.
    pub const fn deferred(index: usize) -> SpawnMark {
        SpawnMark {
            index,
            kind: SpawnKind::Single,
            deferral: true,
        }
    }

    pub const fn fan_out(index: usize) -> SpawnMark {
        SpawnMark {
            index,
            kind: SpawnKind::FanOut,
            deferral: false,
        }
    }

    /// A fan-out spawn whose host declared a deferred return on this proposal.
    pub const fn deferred_fan_out(index: usize) -> SpawnMark {
        SpawnMark {
            index,
            kind: SpawnKind::FanOut,
            deferral: true,
        }
    }

    pub const fn deferral(self) -> bool {
        self.deferral
    }

    pub const fn index(self) -> usize {
        self.index
    }

    pub const fn kind(self) -> SpawnKind {
        self.kind
    }
}

/// One act the engine decides. A closed enum: an external operational failure is not an
/// event, and neither is a request, user turn, transcript, or host run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineEvent {
    Proposals(ProposalBatch),
    Outcome(ToolReport),
    ChildReturn(ChildReport),
    BindFork(ForkBinding),
    ExecuteOffer(OfferExecution),
    SettleReturn(ReturnSettlement),
}

/// The parent's decision on one deferred return: `trajectory` is the parent that owns it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReturnSettlement {
    pub trajectory: TrajectoryId,
    pub id: ChildReturnId,
    pub decision: ReturnDecision,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReturnDecision {
    Accept,
    Discard,
}

/// How a deferred return stands after its settlement, decided now or read back from the log.
/// `Accepted` is the value the parent holds; a settled return answers its recorded outcome
/// whatever a repeat asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettlementFollowUp {
    Accepted { admitted: ValueBody },
    Discarded,
}

/// One offer the agent selected, and what the runtime got back from the authorities it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfferExecution {
    pub trajectory: TrajectoryId,
    pub offer: crate::value::OfferId,
    pub initiator: appa_runtime_api::Initiator,
    pub outcome: OfferOutcome,
    /// The child's return policy the parent declares for a marked spawn's plan: the floor it
    /// chose, and the schema where the plan attests. `None` for every other plan.
    pub return_policy: Option<ReturnPolicy>,
    /// The call occurrence whose own declaration this execution applies: the approval it
    /// records is spent by that occurrence alone. `None` for an offer the agent executes.
    pub occurrence: Option<crate::value::CallOccurrence>,
    /// Fresh entropy for the offers this act may surface: a denial re-plans the blocked
    /// call in the same decision, and those plans need identities of their own.
    pub offer_nonce: crate::value::OfferNonce,
    /// Audience primitives this act reads that the offer's record did not pin; an execution
    /// starts from the offer's own pinned evidence, so this is normally empty.
    pub audience: AudienceEvidence,
}

/// What the runtime must resolve before it can execute one live offer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OfferConsult {
    /// A plain acceptance: nobody is consulted. A call-stage settlement that binds an output
    /// sanitizer names it, so the runtime can say whom taking the offer involves.
    Accept {
        sanitizer: Option<SanitizerName>,
    },
    /// No external is consulted. The selected call runs, but its result does not cross into the
    /// trajectory.
    Withhold,
    Authorities {
        call: ResolvedCall,
        required: Vec<crate::plan::RequiredRuling>,
    },
    /// An input-substitution hop: the sanitizer rewrites the arguments of the call this offer
    /// stands on. The runtime derives the sanitizer's input from the call, and annotates the
    /// rewritten call afresh — under the ordered contract its rewritten arguments select —
    /// before executing.
    Rewrite {
        sanitizer: SanitizerName,
        call: ResolvedCall,
    },
    /// An output sanitizer over a value the host withholds: a confined tool result naming
    /// the tool that produced it, or a child return naming none.
    Sanitizer {
        sanitizer: SanitizerName,
        source: RawResultDigest,
        body: ValueBody,
        tool: Option<crate::value::ToolName>,
    },
    Replay(OfferOutcome),
    /// Nothing executes: the offer's basis moved, or its subject holds no stage to settle.
    Stale {
        subject: crate::basis::SubjectKey,
    },
}

/// What the runtime resolved for a selected offer. There is no "no answer" variant: a consult that
/// returns nothing does not resume the act at all, and the offer simply stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OfferOutcome {
    Approved(Vec<AuthorityEvidence>),
    Denied { authority: AuthorityName },
    Derived(Evidence),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OfferFollowUp {
    Approved { call: Box<ResolvedCall> },
    Denied { block: Box<Blocked> },
    Invalidated,
    Staged(Box<Confined>),
    Substituted { block: Box<Blocked> },
    Admitted { value: ValueBody },
}

/// One confined result and the ways to move it. Not a [`Blocked`]: no call is
/// refused here. The dispatch ran, its effects stand, and what waits is the derived value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Confined {
    pub dispatch: DispatchId,
    pub candidate: crate::value::LabeledValue,
    pub residual: Narrowing,
    /// The offer opened for each next-stage plan, paired with the plan it binds: acceptance of
    /// exactly `residual` where the floor admits it, and every sanitizer hop that strictly
    /// improves the candidate. Runtime renders these and routes `execute_remedy_plan` by them;
    /// it mints none of its own.
    pub offers: Vec<(crate::value::OfferId, crate::plan::ExecutableRemedyPlan)>,
}

impl Confined {
    /// The staged offers with the plans they bind: freshly opened over `stage`, or read back
    /// from the log where they already stand.
    pub(crate) fn binding(
        offers: Vec<(crate::value::OfferId, crate::plan::PlanId)>,
        plan: impl Fn(&crate::value::OfferId, crate::plan::PlanId) -> Option<crate::plan::ExecutableRemedyPlan>,
    ) -> Vec<(crate::value::OfferId, crate::plan::ExecutableRemedyPlan)> {
        offers
            .into_iter()
            .filter_map(|(offer, id)| plan(&offer, id).map(|plan| (offer, plan)))
            .collect()
    }
}

/// The host's child identity for one prepared fork. Idempotent: repeating the same pair
/// appends nothing and answers the same, while naming another child for the fork — or reusing the
/// child for another fork — is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForkBinding {
    pub fork: ForkId,
    pub child: TrajectoryId,
}

/// One child's return, addressed by the branch it ends and the exact fork that opened
/// it: a child answers only to its own `ForkId`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChildReport {
    pub child: TrajectoryId,
    pub fork: crate::value::ForkId,
    pub submission: ChildSubmission,
    /// Typed evidence the runtime resolved for this exact report: the fork's named
    /// sanitizer's derivation. An external that gave no answer contributes nothing here and
    /// resumes nothing.
    pub evidence: Vec<Evidence>,
    /// The pinned audience primitives the runtime gathered for this act: the fork's
    /// sanitizer's mandate reads them.
    pub audience: AudienceEvidence,
}

/// What the child submitted: one value, or none. The crossing path is derived from the
/// fork's own binding, never selected here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChildSubmission {
    Void,
    Value { body: ValueBody },
}

/// What one child's stop came to. `Merged` is the value the parent holds now — crossed by this
/// act, or crossed before and repeated. `Staged` is the fork's sanitizer's derivation, recorded
/// once and crossing when the child returns exactly it: a host that delivers the child's own
/// words to the parent holds the child until it says them. `Deferred` is a value frozen for
/// the parent's decision: the child's errand ended and nothing crossed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChildFollowUp {
    Merged { admitted: ValueBody },
    Staged { derived: ValueBody },
    Deferred,
    Ended,
    Resolve(EvidenceRequest),
}

/// One released dispatch's outcome, as the runtime observed it. The report names the
/// dispatch the release opened — the engine reads the call it reports on out of the log, so the
/// runtime never re-derives an identity the engine already handed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolReport {
    pub dispatch: DispatchId,
    pub outcome: ToolOutcome,
    /// Typed evidence the runtime resolved for this exact report. An external that gave
    /// no answer contributes nothing here: it is not an outcome, and it resumes no act.
    pub evidence: Vec<Evidence>,
    /// Fresh entropy for the offers this act may surface: a derivation that still narrows
    /// opens its confined stage in the same decision, and those plans need identities of their own.
    pub offer_nonce: crate::value::OfferNonce,
    /// Audience primitives this act reads that the dispatch's record did not pin.
    pub audience: AudienceEvidence,
}

/// How a tool run ended. `Failure` commits no effects; `Indeterminate` commits none and
/// leaves the reservation standing, because the call may have executed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolOutcome {
    Success { body: OutcomeBody },
    Failure,
    FailureWithBody { body: ValueBody },
    Indeterminate,
}

/// What a successful run carried. Effects commit either way; only an available body can
/// go on to admission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutcomeBody {
    Available(ValueBody),
    Unavailable,
}

/// Actual typed evidence from a registered external, bound to the subject it was resolved for.
/// No variant can say "no answer": an external that failed produces no evidence and no
/// engine event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Evidence {
    /// The held peer message the proposal at `position` in a proposal batch reads, pinned by the
    /// trusted runtime from its own store.
    Held {
        position: usize,
        message: crate::value::HeldMessage,
    },
    /// An output sanitizer's derivation of a withheld value.
    Sanitizer {
        sanitizer: SanitizerName,
        source: RawResultDigest,
        derived: ValueBody,
    },
    /// An input sanitizer's rewrite of a call's arguments, with the answers the runtime obtained
    /// for the rewritten call. Annotation evidence binds the exact canonical call, so a rewrite
    /// of an Annotator-declared tool is annotated afresh whatever declaration it selects; the
    /// act's pinned audience evidence rides the batch and judges the substituted call unchanged.
    Rewrite {
        sanitizer: SanitizerName,
        source: RawResultDigest,
        derived: ValueBody,
        annotation: Option<crate::contract::PinnedAnnotation>,
    },
}

/// What the engine needs before it can finish an act. The runtime resolves it through
/// the component's configured implementation and repeats the same event with the answer attached;
/// no other call resumes the act, and a failure to resolve leaves it exactly where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EvidenceRequest {
    Sanitizer {
        sanitizer: SanitizerName,
        source: RawResultDigest,
        body: ValueBody,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutcomeFollowUp {
    Closed {
        admitted: Option<ValueBody>,
        withheld: Option<Withheld>,
    },
    Resolve(EvidenceRequest),
    Staged(Box<Confined>),
}

/// Why a closed result stays out of its trajectory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Withheld {
    /// As its release settled it: a plan withheld the output, or a failure's body sits
    /// behind the output sanitizer it was released under.
    ByRelease,
    /// The output sanitizer its release bound is gone from this revision, or no longer
    /// derives this result: nothing left reaches it.
    ByRevision,
}

/// One released call: the dispatch the engine opened for it, and the canonical call to invoke.
/// The runtime never re-derives the identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Released {
    pub dispatch: DispatchId,
    pub call: ResolvedCall,
    /// The fork this release prepared, when the batch marked it as the spawn. The
    /// runtime carries it until the harness names the child, then binds the two.
    pub fork: Option<ForkId>,
}

/// One proposal of a repeated batch whose dispatch has already been invoked. It cannot be
/// re-released — that would run the tool a second time — so the repeat hears what the log records
/// for it instead of hearing nothing at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settled {
    pub dispatch: DispatchId,
    pub call: ResolvedCall,
    pub outcome: SettledOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettledOutcome {
    Closed { admitted: Option<ValueBody> },
    Confined,
}

/// One refused call and the remedies that would lift it. The engine owns the block and its plans;
/// rendering them for the model is runtime feedback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blocked {
    pub call: ResolvedCall,
    pub block: PlannedBlock,
    pub block_id: crate::value::BlockId,
    /// The kind of spawn a marked spawn's block holds, or `None` for an ordinary call.
    pub spawn: Option<SpawnKind>,
    /// The offer opened for each engine-side plan, paired with the plan it binds. Runtime renders
    /// these to the model and routes `execute_remedy_plan` by them; it mints none of its own.
    pub offers: Vec<(crate::value::OfferId, crate::plan::PlanId)>,
}

/// What the runtime does after appending the decision's batch. Delivery vocabulary —
/// transports, placeholders, transcript shape — stays outside the engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FollowUp {
    Outcome(OutcomeFollowUp),
    Child(ChildFollowUp),
    Settlement(SettlementFollowUp),
    Fork {
        child: TrajectoryId,
    },
    Offer(OfferFollowUp),
    Proposals {
        released: Vec<Released>,
        blocked: Vec<Blocked>,
        spent: Vec<ResolvedCall>,
        settled: Vec<Settled>,
    },
    Malformed {
        position: usize,
        error: crate::engine::EngineError,
    },
}

/// Why the boundary refused an event outright. A policy block is a decision, not an error: this
/// means the event cannot be processed at all — a malformed call, a fork the branch rules refuse.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TransitionError {
    #[error(transparent)]
    Call(#[from] crate::engine::EngineError),
    #[error("the view stands at policy revision {view}, later than revision {engine} this engine decides at")]
    NewerRevision {
        view: PolicyRevision,
        engine: PolicyRevision,
    },
    #[error("the engine decides at no policy revision of a deployment")]
    NoRevision,
    #[error("the event names a trajectory this family has not opened")]
    UnopenedTrajectory,
    #[error("the decision does not pass the transition validator: {0}")]
    Invalid(#[from] TransitionRefusal),
    #[error("the act reads symbolic audiences without pinned answers: {}", needed.iter().map(ToString::to_string).collect::<Vec<_>>().join(", "))]
    MembershipNeeded { needed: Vec<crate::label::SymbolicAtom> },
    #[error("no registered audience source serves the ask: {0}")]
    UnroutableAudience(#[from] crate::audience::Unroutable),
    #[error("the act proposes Annotator-declared calls without annotations: {}", annotators.iter().map(|a| a.as_str()).collect::<Vec<_>>().join(", "))]
    AnnotationNeeded {
        annotators: Vec<crate::names::AnnotatorName>,
    },
    #[error("the pinned annotation is not this call's under its declaration: {reason}")]
    ForeignAnnotation { reason: String },
    #[error("the pinned annotation is outside its mandate: {reason}")]
    InvalidAnnotation { reason: String },
    #[error("the act's audience evidence is not admissible: {0}")]
    ForeignEvidence(#[from] crate::audience::EvidenceRefusal),
    #[error(transparent)]
    Plan(#[from] crate::execute::PlanError),
    #[error("no offer of this family carries that identity")]
    UnknownOffer,
    #[error("the offer belongs to another trajectory of this family")]
    OfferElsewhere,
    #[error("the offer's policy basis has moved, so it is stale")]
    StaleOffer,
    #[error("this offer already reached a different terminal outcome")]
    TerminalOffer,
    #[error("the offer's plan assigns no such authority")]
    UnassignedAuthority,
    #[error("the reported outcome is not one this plan's execution produces")]
    PlanOutcomeMismatch,
    #[error("the evidence does not derive this offer's candidate through the sanitizer its plan names")]
    EvidenceMismatch,
    /// A second approval for a call that already carries a current one. Proposing the call
    /// releases the approval that stands; approving it again would leave the release choosing
    /// between two plans the agent selected separately.
    #[error("this exact call already carries a current approval: propose it to release it")]
    ApprovalPending,
    /// The execution names a call occurrence other than the one whose block offered the plan.
    #[error("the offer was made to another call of this trajectory")]
    ForeignOccurrence,
    /// The batch identity is already bound to other policy content, or to another trajectory.
    /// Two different acts under one identity would make the log's decision boundaries
    /// unreadable, so neither is decided.
    #[error("this proposal batch id is already bound to different policy content")]
    BatchIdentityConflict,
    #[error("a proposal batch carries at least one proposal or exposed provider-run result")]
    EmptyBatch,
    #[error("no dispatch of this family was opened under that identity")]
    UnknownDispatch,
    #[error("the report contradicts the observation this dispatch already checkpointed")]
    ObservationMismatch,
    #[error("a failure carries a body only for a call that touches a tracked file")]
    FailureBodyOutsideHeld,
    #[error(
        "this dispatch closed as indeterminate and observed nothing, so a later report has no observation to check against"
    )]
    ClosedUnobserved,
    #[error("the dispatch recorded success: a failure or indeterminate outcome contradicts it")]
    ContradictedSuccess,
    #[error("the bound output sanitizer does not apply to this result")]
    SanitizerUnapplicable,
    #[error("this trajectory was never forked, so it has no return channel")]
    NotForked,
    #[error("this branch already ended its errand")]
    BranchEnded,
    #[error("no deferred return stands at this occurrence for this trajectory")]
    NoDeferredReturn,
    #[error("this deployment does not control child context, so no proposal can be marked as its spawn")]
    SpawnUncontrolled,
    #[error("the spawn mark names no proposal of this batch")]
    SpawnMarkOutOfRange,
    #[error("the binding names no live prepared fork")]
    UnbindableFork,
    #[error("the return does not address the fork that opened this child")]
    ReturnForkMismatch,
    #[error("a fork takes an unused child identity")]
    ChildAlreadyUsed,
    #[error("the submission does not fit the fork's return shape: {0}")]
    ReturnShapeMismatch(crate::shape::ReturnMismatch),
    /// The child's return stands below the floor its parent set: the parent will not receive
    /// it, so the child keeps it. Returning nothing is always open to the child.
    #[error("the return stands below the floor the parent set for this child")]
    ReturnBelowFloor { floor: Label },
    /// The parent declared that this child returns nothing: only an empty stop ends it.
    #[error("the parent declared that this child returns nothing")]
    ReturnVoid,
    #[error(transparent)]
    ReturnPolicy(#[from] crate::plan::ReturnPolicyRefusal),
    #[error(transparent)]
    BodyDetached(#[from] crate::value::BodyDetached),
}

impl From<crate::label::MembershipNeeded> for TransitionError {
    fn from(needed: crate::label::MembershipNeeded) -> TransitionError {
        TransitionError::MembershipNeeded { needed: needed.needed }
    }
}

/// One engine interaction's outcome: the sealed batch to append against its basis
/// revision, and the one typed follow-up package. The runtime appends the whole batch
/// before it performs any follow-up item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineDecision {
    pub append: Option<ValidatedFactBatch>,
    pub follow_up: FollowUp,
}

/// A batch the engine validated and sealed. The runtime treats it as opaque: it performs the
/// whole-batch append and advances its [`EngineView`] with it, and never reconstructs engine work
/// by reading the facts.
///
/// The batch is stamped with the policy revision that decided it, and carries that revision's
/// trust chain: the ranks its labels index. A batch holding no record decides nothing, and
/// carries no stamp, as the store derives none for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedFactBatch {
    facts: Vec<Fact>,
    basis: u64,
    revision: Option<PolicyRevision>,
    chain: TrustChain,
    family: TrajectoryId,
}

impl ValidatedFactBatch {
    /// Seal a validated batch. Crate-private on purpose: every call site is an engine transition
    /// that has already run the facts through the [`Sequence`] validator.
    pub(crate) fn seal(facts: Vec<Fact>, basis: u64, engine: &Engine, family: TrajectoryId) -> ValidatedFactBatch {
        // A batch holding no record carries no engine decision, so no revision judged it: the
        // store derives its stamp from its first record and a replay passes it unjudged.
        ValidatedFactBatch {
            basis,
            revision: engine.revision().filter(|_| !facts.is_empty()),
            chain: engine.registry().trust_chain().clone(),
            facts,
            family,
        }
    }

    /// The compare-and-swap basis: the count of accepted batches the decision was
    /// computed against.
    pub fn basis(&self) -> u64 {
        self.basis
    }

    /// The policy revision that decided this batch, and whose registry a replay reads it under;
    /// `None` for a batch holding no record.
    pub fn revision(&self) -> Option<PolicyRevision> {
        self.revision
    }

    pub(crate) fn family(&self) -> &TrajectoryId {
        &self.family
    }

    /// The facts to append, for the store that persists them. Reading them to reconstruct
    /// released work or feedback is forbidden; the decision's follow-up carries that.
    pub fn facts(&self) -> &[Fact] {
        &self.facts
    }

    /// Serialization removes the seal: what crosses to storage is the plain records,
    /// and what comes back is untrusted until it passes the validator again.
    pub fn into_unsealed(self) -> Vec<Fact> {
        self.facts
    }
}

#[derive(Clone, Debug, thiserror::Error, PartialEq, Eq)]
pub enum ViewMismatch {
    #[error("the batch was computed against revision {batch:?} but the view stands at {view:?}")]
    Stale { view: u64, batch: u64 },
    #[error("the batch belongs to another trajectory family")]
    ForeignFamily,
    #[error("the batch was decided at policy revision {batch}, earlier than revision {view} the view stands at")]
    RevisionRegressed {
        view: PolicyRevision,
        batch: PolicyRevision,
    },
    #[error("the batch names no policy revision, or the engine decides at none")]
    Unstamped,
}

/// Why [`crate::Engine::admit_batch`] did not advance a view: the batch's records failed the
/// validator, or the view is not one this engine built.
#[derive(Debug, thiserror::Error)]
pub enum BatchRefusal {
    #[error(transparent)]
    Transition(#[from] TransitionRefusal),
    #[error(transparent)]
    View(#[from] ViewMismatch),
}

/// The engine's derived working picture of one family log: the validated records and
/// the projection built from them. Opaque and disposable — the runtime stores it for the next
/// event, but every constructor and mutator here belongs to the engine.
///
/// Equality is equality of the derived picture: a view advanced batch by batch equals the view
/// a replay of the same log builds, because both reach the log through the one fold.
///
/// A view knows the policy revision of its last batch, its stamp, and the trust chain its labels
/// index. A batch decided at a later revision whose chain names other ranks crosses the view's
/// labels into that chain before its records fold ([`crate::label::TrustCrossing`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineView {
    pub(crate) projection: Projection,
    pub(crate) stamp: Option<PolicyRevision>,
    pub(crate) chain: TrustChain,
    pub(crate) family: TrajectoryId,
}

impl EngineView {
    /// Take the projection a [`Sequence`] validated under `engine`. Crate-private: the public
    /// entries are `Engine::view` and `Engine::replay`, which run that validation.
    pub(crate) fn validated(projection: Projection, engine: &Engine, family: TrajectoryId) -> EngineView {
        EngineView {
            projection,
            stamp: engine.revision(),
            chain: engine.registry().trust_chain().clone(),
            family,
        }
    }

    /// Estimated flat storage of the family's folded indexes, excluding variable-sized payloads.
    pub fn index_bytes(&self) -> usize {
        self.projection.index_bytes()
    }

    pub(crate) fn projection(&self) -> &Projection {
        &self.projection
    }

    /// The policy revision this view stands at: that of the last stamped batch it folded, or a
    /// later one an engine deciding at it crossed the view to.
    pub fn stamp(&self) -> Option<PolicyRevision> {
        self.stamp
    }

    /// Move past batches that fold nothing: host observations alone, or a stamp carried over. A
    /// later stamp crosses the family basis to its revision, as a folded batch's does.
    pub(crate) fn pass(&mut self, revision: Option<PolicyRevision>, position: u64) {
        if let (Some(revision), Some(stamp)) = (revision, self.stamp)
            && revision > stamp
        {
            self.projection.cross_revision();
        }
        self.stamp = revision.or(self.stamp);
        self.projection.set_position(position);
    }

    /// This view as `engine` decides on it, standing at the same position: its labels carried
    /// into `engine`'s trust chain, and — where `engine` decides at a later revision than the
    /// view stands at — its family basis advanced to that revision, so no offer or approval an
    /// earlier revision recorded is current. Borrowed unchanged when neither moves. A view never
    /// crosses back to an earlier revision; the engine refuses to decide on it instead.
    pub(crate) fn crossed_to<'v>(&'v self, engine: &Engine) -> std::borrow::Cow<'v, EngineView> {
        let arriving = engine.registry().trust_chain();
        let crossing = self.chain.crossing_to(arriving);
        let later = engine
            .revision()
            .filter(|revision| self.stamp.is_some_and(|stamp| stamp < *revision));
        if crossing.is_none() && later.is_none() {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut crossed = self.clone();
        if let Some(crossing) = crossing {
            crossed.projection.cross(&crossing);
            crossed.chain = arriving.clone();
        }
        if let Some(revision) = later {
            crossed.projection.cross_revision();
            crossed.stamp = Some(revision);
        }
        std::borrow::Cow::Owned(crossed)
    }

    /// The reader this family acts for, as its opening pinned it.
    pub fn principal(&self) -> Option<&crate::label::ReaderId> {
        self.projection.principal()
    }

    /// The validated views of one trajectory in this family, for the runtime's reads. `None` for a
    /// trajectory this family never opened — a root without its opening record, a child no fork
    /// bound — so a host-supplied id cannot read a fold nothing seeded.
    pub fn views<'a>(&'a self, trajectory: &'a TrajectoryId) -> Option<crate::projection::Views<'a>> {
        self.projection
            .is_opened(trajectory)
            .then(|| self.projection.view(trajectory))
    }

    /// Which trajectory surfaced this offer, anywhere in the family.
    pub fn offer_trajectory(&self, offer: &crate::value::OfferId) -> Option<&TrajectoryId> {
        self.projection.offer_trajectory(offer)
    }

    /// The root whose log this view was built from. Public because an outer layer
    /// mints identities that must name the log they belong to, and a view is where it learns
    /// which log it is holding.
    pub fn family(&self) -> &TrajectoryId {
        &self.family
    }

    /// How many batches of the family log this view has folded.
    pub fn position(&self) -> u64 {
        self.projection.position()
    }

    /// Advance the cache by a batch the store accepted: the runtime may advance only
    /// from a sealed batch, and only through the engine.
    ///
    /// The batch's facts fold forward through the one fold every build uses — they passed the
    /// transition validator when the engine sealed them, so admitting them a second time would
    /// re-decide a decision already made.
    ///
    /// The batch's basis must be exactly where this view stands, which is what the store's
    /// conditional append already proved before accepting it. A batch computed against
    /// any other position belongs to another view, and applying it would leave records and
    /// position describing different logs. Its revision may not be earlier than the view's stamp:
    /// a family's stamps never decrease. A batch holding no record decides nothing: the view's
    /// chain and stamp stay where they were, as a replay leaves them.
    pub fn advance(&mut self, batch: &ValidatedFactBatch) -> Result<(), ViewMismatch> {
        if batch.family() != &self.family {
            return Err(ViewMismatch::ForeignFamily);
        }
        if batch.basis() != self.position() {
            return Err(ViewMismatch::Stale {
                view: self.position(),
                batch: batch.basis(),
            });
        }
        if batch.facts().is_empty() {
            self.pass(None, batch.basis() + 1);
            return Ok(());
        }
        if let (Some(batch_revision), Some(view_revision)) = (batch.revision, self.stamp)
            && batch_revision < view_revision
        {
            return Err(ViewMismatch::RevisionRegressed {
                view: view_revision,
                batch: batch_revision,
            });
        }
        if batch.revision.is_none() {
            return Err(ViewMismatch::Unstamped);
        }
        if let Some(crossing) = self.chain.crossing_to(&batch.chain) {
            self.projection.cross(&crossing);
            self.chain = batch.chain.clone();
        }
        if let (Some(batch_revision), Some(view_revision)) = (batch.revision, self.stamp)
            && batch_revision > view_revision
        {
            self.projection.cross_revision();
        }
        self.projection.fold_all(batch.facts());
        self.projection.set_position(batch.basis() + 1);
        self.stamp = batch.revision.or(self.stamp);
        Ok(())
    }

    /// Attach verified inline text to any detached body in this view located at `at`.
    /// Intended for local, per-call hydration; callers must not write hydrated views back into
    /// shared caches.
    pub fn attach_body(
        &mut self,
        at: crate::value::BodyAt,
        text: std::sync::Arc<str>,
    ) -> Result<bool, crate::value::BodyMismatch> {
        self.projection.attach_body(at, text)
    }
}

/// Why a family log's durable opening record cannot be trusted: the validator refuses
/// an opening that is duplicated, names another root, or is inconsistent with the policy this
/// engine was opened under. A log that does not begin with an opening at all is refused as
/// [`TransitionRefusal::Unopened`].
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum OpeningTransitionRefusal {
    #[error("the family log carries more than one TrajectoryOpened record")]
    Duplicate,
    #[error("the opening record names trajectory {found}, not the root being replayed")]
    WrongTrajectory { found: String },
    #[error("the opening record's declaration does not match the supplied policy's validated profile")]
    ProfileMismatch,
    #[error("the opening record names a deployment and policy revision other than the engine judging it decides at")]
    DeploymentMismatch,
    #[error("the opening record forks the root from its own family")]
    SelfFork,
    #[error("the opening record's principal {found:?} is not an address")]
    MalformedPrincipal { found: String },
    #[error("the opening record's principal is not the one its fork origin carries")]
    ForkPrincipalMismatch,
}

/// Why the transition validator refused a record. One vocabulary for both directions: a
/// candidate batch the engine has just built and a persisted log being replayed pass the same
/// rules, so a refusal always says the same thing — this record cannot follow the ones before it.
/// None says a recorded decision would be decided otherwise now: that is not the validator's to ask.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TransitionRefusal {
    #[error("the family log does not open with its TrajectoryOpened record")]
    Unopened,
    #[error("the engine decides at no policy revision of a deployment")]
    NoRevision,
    #[error("the family log's opening record cannot be trusted: {0}")]
    Opening(#[from] OpeningTransitionRefusal),
    #[error("a record names a trajectory this family has not opened")]
    ForeignTrajectory,
    #[error("a batch is stamped at a policy revision other than the one judging it")]
    ForeignRevision,
    #[error("dispatched call names unregistered tool {0}")]
    UnknownTool(String),
    #[error("dispatched call digest does not match its persisted tool and arguments")]
    DigestMismatch,
    #[error("a dispatch identity opens twice")]
    DispatchReopened,
    #[error("the dispatch occurrence is not the next one for its call in this trajectory")]
    WrongOccurrence,
    #[error("the dispatch is not open")]
    DispatchNotOpen,
    #[error("the dispatch already recorded its success checkpoint")]
    RepeatCheckpoint,
    #[error("a close contradicts the dispatch's recorded success")]
    ContradictedSuccess,
    #[error("a record commits effects its contract does not declare")]
    EffectsMismatch,
    #[error("value admitted as a provider-run result of {0}, which this deployment does not run in the provider")]
    NotProviderRun(String),
    #[error("a provider-run admission follows the decision of its own batch")]
    AdmissionAfterDecision,
    #[error("a provider-run admission names a slot other than the next one of its batch")]
    WrongAdmissionPosition,
    #[error("a proposal batch identity admits or decides on two trajectories")]
    ForeignAdmission,
    #[error("a provider-run admission stands outside the declaration of the act that read it")]
    UndeclaredAdmission,
    #[error("one batch identity's exposed results are admitted across two decisions")]
    SplitAdmission,
    #[error("an admitted value does not carry the label its source derives")]
    ForgedLabel,
    #[error("an imported value stands outside an import into its own trajectory")]
    UndeclaredImport,
    #[error("an imported value carries a body: only its label enters")]
    ImportedBody,
    #[error("a record persists audience evidence or an annotation other than what its operation consumed")]
    ForgedEvidence,
    #[error("a second value is admitted for one dispatch or child return")]
    RepeatAdmission,
    #[error("admitted value names a dispatch not opened earlier in the log")]
    UnknownDispatch,
    #[error("admitted value names a dispatch of another trajectory")]
    ForeignDispatch,
    #[error("fork record's snapshot is not the parent's frozen basis at that point in the log")]
    ForkBasisMismatch,
    #[error("fork record names a child trajectory the log already used")]
    ChildActiveBeforeFork,
    #[error("a branch forks where the deployment declares no context control")]
    ContextUncontrolled,
    #[error("the spawn mark names no proposal of its batch")]
    SpawnMarkOutOfRange,
    #[error("one release prepares one fork: this identity is already prepared")]
    ForkReprepared,
    #[error("the binding names no prepared fork")]
    UnknownFork,
    #[error("this fork already opened a child")]
    ForkAlreadyBound,
    #[error("the spawn that prepared this fork recorded a failure, so it can open no child")]
    SpawnFailed,
    #[error("one proposal batch identity is bound to two different decisions")]
    BatchIdentityConflict,
    #[error("a decision record claims a release its log never opened")]
    UnbackedDecision,
    #[error("an approval's return policy is not one its plan declares, or a fork's is not the one its release spent")]
    UnbackedReturnPolicy,
    #[error("a return record crosses a fork whose parent declared no return")]
    ReturnVoid,
    #[error("a return or fork record names a branch that has already ended")]
    BranchEnded,
    #[error("a return record names a trajectory that was never forked")]
    NotForked,
    #[error("a return record's identity is not the next one for its child")]
    WrongReturnIdentity,
    #[error("a return is deferred under a fork whose parent did not declare a deferred return")]
    ReturnNotDeferred,
    #[error("a record settles a deferred return that is not pending")]
    NoDeferredReturn,
    #[error("a return lifecycle record is not one this state produces")]
    ReturnRecordMismatch,
    #[error("a recorded acceptance is not the narrowing its admission folds")]
    AcceptanceMismatch,
    #[error("a crossing ended its branch without being admitted and merged into the parent")]
    UnmergedCrossing,
    #[error("a derivation names other bytes than the dispatch's checkpoint observed")]
    ObservationMismatch,
    #[error("a record names a child return the log does not carry")]
    UnknownReturn,
    #[error("no authority registered as {0}")]
    UnknownAuthority(String),
    #[error("no sanitizer registered as {0}")]
    UnknownSanitizer(String),
    #[error("a derivation names a sanitizer this dispatch is not bound to, or one it cannot apply")]
    SanitizerUnapplicable,
    #[error("a ruling, acceptance or sanitizer binding names a dispatch that never opened")]
    DanglingRemedy,
    #[error("a sanitizer settled a result the log never admitted")]
    UnadmittedDerivation,
    #[error(
        "a staged confined result's dispatch closes only with the admission that takes its candidate, or abandoned"
    )]
    StagedClose,
    /// A record moved policy state its decision never declared. Replay would then reach
    /// a different basis than the decision stamped onto its own offers.
    #[error("the record advances a policy basis its decision did not declare")]
    UndeclaredAdvance,
    #[error("the offer identity is already open")]
    OfferReopened,
    #[error("the offer does not belong to the decision that surfaced it")]
    ForeignOffer,
    #[error("the offer is not one its act surfaces: another act, call or subject, or none that takes offers")]
    UnbackedOffer,
    #[error("the recorded policy basis is not the one its subject stands at")]
    ForgedBasis,
    #[error("a block offers one of its plans twice")]
    PlanReoffered,
    #[error("the offers of one surfacing name more than one block")]
    SplitBlock,
    #[error("a block identity is surfaced twice")]
    BlockReused,
    #[error("a declared policy-basis advance is not backed by the decision's records")]
    UnbackedAdvance,
    #[error("a record names an offer this log never opened")]
    UnknownOffer,
    #[error("a record ends or approves an offer that already ended")]
    OfferEnded,
    #[error("the approval does not realize the plan its offer bound")]
    UnbackedApproval,
    #[error("this offer already prepared its call approval")]
    ApprovalRepeated,
    #[error("an accepted offer's batch does not carry the record its plan promised")]
    UndischargedAcceptance,
    #[error("the denial record is not backed by a denial of this authority for this call")]
    UnbackedDenial,
    #[error("a record spends a call approval this log never prepared")]
    UnknownApproval,
    #[error("a record takes a call candidate this log never staged")]
    UnknownCandidate,
    #[error("the record spends an offer or approval that is no longer current")]
    StaleSpend,
}

struct PendingRelease {
    dispatch: DispatchId,
    /// The decision that released it, whose proposal its opening names.
    batch: ProposalBatchId,
    next: ReleasePart,
}

/// Where a recorded release stands in the records that open it: an optional take of a staged
/// derivation, then an optional approval spend with the remedy it lands, then the opening, then
/// a marked spawn's fork preparation.
#[derive(Clone, PartialEq, Eq)]
enum ReleasePart {
    Released,
    /// The candidate is taken; a take bound to an approval owes that approval's spend.
    Taken(Option<BoundTake>),
    Remedy(crate::value::OfferId),
    /// The marked spawn's fork, of the kind its mark names, under the return policy its spent
    /// approval declared.
    Fork {
        kind: SpawnKind,
        policy: ReturnPolicy,
    },
}

/// A take whose subject one offer acceptance has moved since the candidate landed: the spend
/// that follows must be of an approval bound to that candidate ([`Views::bound_to`]).
#[derive(Clone, PartialEq, Eq)]
struct BoundTake {
    subject: crate::basis::SubjectKey,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Obligation {
    Free,
    Decided,
    Consuming(crate::value::OfferId),
}

#[derive(Default, PartialEq, Eq)]
struct Remedy {
    rulings: Vec<(AuthorityName, Vec<Gap>)>,
    plans: BTreeSet<crate::plan::PlanId>,
    reviewed: Vec<crate::execute::AuthorityReview>,
    acceptance: Option<Narrowing>,
    output: Option<crate::plan::OutputRemedy>,
    evidence: Option<AudienceEvidence>,
}

impl Remedy {
    fn pin_evidence(&mut self, evidence: &AudienceEvidence) -> Result<(), TransitionRefusal> {
        match &self.evidence {
            None => self.evidence = Some(evidence.clone()),
            Some(pinned) if pinned == evidence => {}
            Some(_) => return Err(TransitionRefusal::ForgedEvidence),
        }
        Ok(())
    }
}

/// The one sequential transition validator. It admits records one at a time against the
/// state the records before them built, and folds each admitted record into that state through
/// [`Projection::fold`] — the same fold a held view advances by, so validation and projection can
/// never describe different logs.
///
/// It checks that the log is a legal sequence of records: each record follows the ones before
/// it, names what they opened, and discharges what they owe. It does not decide again what a
/// record says was decided — a release, a block's menu, a label, the effects, the audience
/// evidence an act pinned — so a log an earlier build wrote reads with the decisions that build
/// made, and the current build judges only what is proposed after it.
pub(crate) struct Sequence<'a> {
    engine: &'a Engine,
    family: TrajectoryId,
    projection: Projection,
    pending: std::collections::VecDeque<PendingRelease>,
    remedies: BTreeMap<DispatchId, Remedy>,
    derived: BTreeMap<DispatchId, crate::value::LabeledValue>,
    candidate_accepted: BTreeMap<DispatchId, Narrowing>,
    /// Crossings recorded and not yet admitted into the parent, and merges not yet made: a
    /// crossing ends the child, so a log that records one without folding it into the parent
    /// would leave the parent reading a label the crossing never restricted.
    crossed: BTreeMap<ChildReturnId, Crossing>,
    /// Deferred returns accepted in the open act, each owing the crossing of its frozen value.
    accepted: BTreeMap<ChildReturnId, crate::value::LabeledValue>,
    /// The return policy each marked spawn's spent approval declared, owed to the fork its
    /// release prepares next.
    surfacing: Option<Surfacing>,
    declared: Option<Declaration>,
    admitting: Option<ProposalBatchId>,
    deciding: Option<ProposalBatchId>,
    owing: Option<Owed>,
    /// The first proposal position of the deciding batch an opening may name next: its
    /// releases open in proposal order.
    releasing: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Owed {
    Approval(crate::value::OfferId),
    Derived(crate::value::OfferId),
    Accepted(crate::value::OfferId),
}

impl Owed {
    fn offer(self) -> crate::value::OfferId {
        match self {
            Owed::Approval(offer) | Owed::Derived(offer) | Owed::Accepted(offer) => offer,
        }
    }
}

struct Declaration {
    act: crate::basis::DecidedAct,
    declared: crate::basis::BasisAdvance,
    owed: crate::basis::BasisAdvance,
}

fn effect_advance(moved: bool) -> crate::basis::BasisAdvance {
    match moved {
        true => crate::basis::BasisAdvance::family(),
        false => crate::basis::BasisAdvance::default(),
    }
}

/// The offers one block surfaces, recorded together: one block, one call, one set of pinned
/// answers, each plan once.
struct Surfacing {
    subject: crate::basis::SubjectKey,
    block: crate::value::BlockId,
    call: crate::value::CanonicalDigest,
    offered: BTreeSet<crate::plan::PlanId>,
    evidence: AudienceEvidence,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Crossing {
    Recorded,
    Admitted,
    Merged,
}

impl<'a> Sequence<'a> {
    /// A validator over an empty log of `family` at `revision`. Nothing is a member yet: the
    /// family's opening record is what admits the root.
    pub(crate) fn empty(engine: &'a Engine, family: &TrajectoryId, revision: u64) -> Sequence<'a> {
        Sequence {
            engine,
            family: family.clone(),
            projection: Projection::empty(revision),
            pending: std::collections::VecDeque::new(),
            remedies: BTreeMap::new(),
            derived: BTreeMap::new(),
            candidate_accepted: BTreeMap::new(),
            crossed: BTreeMap::new(),
            accepted: BTreeMap::new(),
            declared: None,
            admitting: None,
            deciding: None,
            surfacing: None,
            owing: None,
            releasing: 0,
        }
    }

    /// A validator standing where `view` stands, for admitting the candidate records of one
    /// decision. The view's own records passed these rules already, so the state is resumed
    /// rather than read again.
    pub(crate) fn resuming(engine: &'a Engine, view: &EngineView) -> Sequence<'a> {
        Sequence {
            engine,
            family: view.family().clone(),
            projection: view.projection().clone(),
            pending: std::collections::VecDeque::new(),
            remedies: BTreeMap::new(),
            derived: BTreeMap::new(),
            candidate_accepted: BTreeMap::new(),
            crossed: BTreeMap::new(),
            accepted: BTreeMap::new(),
            declared: None,
            admitting: None,
            deciding: None,
            surfacing: None,
            owing: None,
            releasing: 0,
        }
    }

    pub(crate) fn admit(&mut self, fact: &Fact) -> Result<(), TransitionRefusal> {
        self.member(fact)?;
        let discharges_approval = self.discharge_owed(fact)?;
        let released = self.obliged(fact)?;
        if !matches!(fact, Fact::OfferOpened { .. }) {
            self.surfacing = None;
        }
        let implied = self.implied_advance(fact);
        match fact {
            // Judged in full by `member`, which admits it only as the family's first record.
            Fact::TrajectoryOpened(_) => {}
            Fact::BasisAdvanced {
                act, advance, revision, ..
            } => {
                // A batch is decided at the revision judging it.
                if *revision != self.engine.revision() {
                    return Err(TransitionRefusal::ForeignRevision);
                }
                self.declare(act, advance)?
            }
            Fact::OfferOpened {
                trajectory,
                offer,
                block,
                act,
                call,
                subject,
                plan,
                basis,
                evidence,
            } => self.offer_opened(trajectory, offer, block, act, call, subject, plan, basis, evidence)?,
            Fact::OfferAccepted { trajectory, offer, .. } => self.offer_accepted(trajectory, offer)?,
            Fact::CallApprovalConsumed { trajectory, offer, .. } => self.approval_consumed(trajectory, offer)?,
            Fact::CandidateConsumed {
                trajectory, subject, ..
            } => self.candidate_consumed(trajectory, subject)?,
            Fact::OfferDenied {
                trajectory,
                offer,
                authority,
            } => self.offer_denied(trajectory, offer, authority)?,
            Fact::OfferInvalidated { trajectory, offer } => {
                ending_offer(&self.projection.view(trajectory), trajectory, offer)?;
            }
            Fact::CallApproved {
                trajectory,
                offer,
                call,
                plan,
                acceptance,
                rulings,
                output,
                return_policy,
                basis,
                evidence,
                occurrence,
                carries,
            } => {
                self.call_approved(
                    trajectory,
                    offer,
                    call,
                    plan,
                    acceptance,
                    rulings,
                    output,
                    return_policy,
                    basis,
                    evidence,
                    occurrence.as_ref(),
                    carries.as_ref(),
                )?;
                // An approval stands only as what its accepted offer owes.
                if !discharges_approval {
                    return Err(TransitionRefusal::UnbackedApproval);
                }
            }
            Fact::ProposalBatchDecided {
                trajectory,
                batch,
                proposals,
                spawn,
                released,
                ..
            } => self.decided(trajectory, batch, proposals, *spawn, released)?,
            Fact::DispatchOpened {
                trajectory,
                dispatch,
                tool,
                arguments,
                annotation,
                held,
                evidence,
                receiving,
                ..
            } => {
                let call = crate::projection::opened_call(tool, arguments, annotation, held);
                self.opened(trajectory, dispatch, &call, released, evidence, receiving)?;
            }
            Fact::DispatchSucceeded {
                trajectory,
                dispatch,
                effects,
                observed: _,
            } => self.dispatch_succeeded(trajectory, dispatch, effects)?,
            Fact::DispatchClosed {
                trajectory,
                dispatch,
                outcome,
            } => self.dispatch_closed(trajectory, dispatch, outcome)?,
            Fact::ValueAdmitted {
                trajectory,
                value,
                provenance,
            } => self.value_admitted(trajectory, value, provenance)?,
            Fact::CandidateDerived {
                trajectory,
                subject,
                sanitizer,
                derived,
                lineage,
                ..
            } => self.candidate_derived(trajectory, subject, sanitizer, derived, lineage)?,
            Fact::CandidateAccepted {
                trajectory,
                subject,
                offer,
                narrowing,
            } => self.candidate_accepted(trajectory, subject, offer, narrowing)?,
            Fact::Ruling {
                trajectory,
                dispatch,
                plan,
                authority,
                covers,
                reviewed,
                evidence,
            } => {
                self.pending_dispatch(trajectory, dispatch)?;
                self.ruling(dispatch, plan, authority, covers, reviewed, evidence)?;
            }
            Fact::Acceptance {
                trajectory,
                dispatch,
                plan,
                narrowing,
            } => {
                self.pending_dispatch(trajectory, dispatch)?;
                self.land_remedy(dispatch, plan, None)?.acceptance = Some(narrowing.clone());
            }
            Fact::OutputSanitizerBound {
                trajectory,
                dispatch,
                plan,
                sanitizer,
                evidence,
                ..
            } => {
                self.pending_dispatch(trajectory, dispatch)?;
                self.output_sanitizer_bound(dispatch, plan, sanitizer, evidence)?;
            }
            Fact::OutputWithheld {
                trajectory,
                dispatch,
                plan,
            } => {
                self.pending_dispatch(trajectory, dispatch)?;
                self.land_remedy(dispatch, plan, None)?.output = Some(crate::plan::OutputRemedy::Withhold);
            }
            Fact::Denial {
                trajectory,
                digest,
                authority,
            } => self.denial(trajectory, digest, authority)?,
            Fact::ChildReturn {
                trajectory,
                id,
                value,
                derivation,
                ..
            } => {
                self.child_return(trajectory, id, value, derivation)?;
                self.crossed.insert(id.clone(), Crossing::Recorded);
            }
            Fact::ForkPrepared {
                trajectory,
                fork,
                snapshot,
                return_policy,
                kind,
            } => self.fork_prepared(trajectory, fork, snapshot, return_policy, kind, released)?,
            Fact::ForkOpened { trajectory, fork } => self.fork_opened(trajectory, fork)?,
            Fact::ReturnDeferred { trajectory, id, value } => self.return_deferred(trajectory, id, value)?,
            Fact::ReturnAccepted {
                trajectory,
                id,
                narrowing,
            } => {
                let frozen = self.return_accepted(trajectory, id, narrowing)?;
                self.accepted.insert(id.clone(), frozen);
            }
            Fact::ReturnDiscarded { trajectory, id } => {
                self.pending_deferral(trajectory, id)?;
            }
            Fact::Boundary { trajectory, kind } => self.boundary(trajectory, kind)?,
        }
        self.settle_advance(fact, &implied, released)?;
        self.projection.fold(fact);
        Ok(())
    }

    /// Discharges what an accepted offer owes, refusing any other record while it is owed.
    /// Returns whether this record is the approval the offer owed.
    fn discharge_owed(&mut self, fact: &Fact) -> Result<bool, TransitionRefusal> {
        let discharges_approval = matches!(
            (self.owing, fact),
            (Some(Owed::Approval(owed)), Fact::CallApproved { offer, .. }) if offer == &owed
        );
        if let Some(owed) = self.owing {
            match (owed, fact) {
                (_, Fact::OfferInvalidated { trajectory, offer }) => {
                    let views = self.projection.view(trajectory);
                    if let Some(ending) = views.offer(offer) {
                        let spent = views
                            .offer(&owed.offer())
                            .map(|recorded| (&recorded.subject, recorded.basis));
                        if Some((&ending.subject, ending.basis)) != spent {
                            return Err(TransitionRefusal::UndischargedAcceptance);
                        }
                    }
                }
                (Owed::Approval(owed), Fact::CallApproved { offer, .. }) if offer == &owed => self.owing = None,
                (
                    Owed::Derived(owed),
                    Fact::CandidateDerived {
                        derived:
                            DerivedCandidate::Result {
                                from: ConfinedFrom::Offer(offer),
                                ..
                            }
                            | DerivedCandidate::Call { from: offer, .. },
                        ..
                    },
                ) if offer == &owed => self.owing = None,
                (Owed::Accepted(owed), Fact::CandidateAccepted { offer, .. }) if offer == &owed => self.owing = None,
                _ => return Err(TransitionRefusal::UndischargedAcceptance),
            }
        }
        Ok(discharges_approval)
    }

    fn approval_consumed(
        &self,
        trajectory: &TrajectoryId,
        offer: &crate::value::OfferId,
    ) -> Result<(), TransitionRefusal> {
        let views = self.projection.view(trajectory);
        let approval = views.approval(offer).ok_or(TransitionRefusal::UnknownApproval)?;
        let (recorded, subject) = (approval.basis, crate::basis::SubjectKey::Approval(*offer));
        self.may_spend(trajectory, &subject, &recorded)
    }

    fn candidate_consumed(
        &self,
        trajectory: &TrajectoryId,
        subject: &crate::basis::SubjectKey,
    ) -> Result<(), TransitionRefusal> {
        self.may_take(trajectory, subject)
    }

    /// Whether the open decision may take `subject`'s staged candidate ([`Views::takeable`]):
    /// `None` where its subject stood still since it landed, a [`BoundTake`] the following
    /// spend must back where one move has, and stale otherwise.
    fn take_standing(
        &self,
        trajectory: &TrajectoryId,
        subject: &crate::basis::SubjectKey,
    ) -> Result<Option<BoundTake>, TransitionRefusal> {
        let staged = self
            .projection
            .view(trajectory)
            .recorded_candidate(subject)
            .ok_or(TransitionRefusal::UnknownCandidate)?
            .generation;
        match (
            self.stands(trajectory, subject, staged),
            self.stands(trajectory, subject, staged.next()),
        ) {
            (true, _) => Ok(None),
            (false, true) => Ok(Some(BoundTake {
                subject: subject.clone(),
            })),
            (false, false) => Err(TransitionRefusal::StaleSpend),
        }
    }

    fn dispatch_succeeded(
        &self,
        trajectory: &TrajectoryId,
        dispatch: &DispatchId,
        effects: &EffectSet,
    ) -> Result<(), TransitionRefusal> {
        self.declaring(&crate::basis::DecidedAct::Outcome(dispatch.clone()))?;
        let release = self.open_pinned_release(trajectory, dispatch)?;
        if self.projection.view(trajectory).is_succeeded(dispatch) {
            return Err(TransitionRefusal::RepeatCheckpoint);
        }
        if effects != &release.emits {
            return Err(TransitionRefusal::EffectsMismatch);
        }
        Ok(())
    }

    fn dispatch_closed(
        &self,
        trajectory: &TrajectoryId,
        dispatch: &DispatchId,
        outcome: &CloseOutcome,
    ) -> Result<(), TransitionRefusal> {
        self.closing_act(dispatch, outcome)?;
        let release = self.open_pinned_release(trajectory, dispatch)?;
        let views = self.projection.view(trajectory);
        let checkpointed = views.is_succeeded(dispatch);
        match (outcome, checkpointed) {
            (CloseOutcome::Failure | CloseOutcome::FailureWithBody { .. } | CloseOutcome::Indeterminate, true) => {
                Err(TransitionRefusal::ContradictedSuccess)
            }
            (CloseOutcome::FailureWithBody { .. }, false)
                if views.dispatch_call(dispatch).is_none_or(|call| call.held().is_none()) =>
            {
                Err(TransitionRefusal::ForgedEvidence)
            }
            (CloseOutcome::SuccessAbandoned, checkpointed)
                if !checkpointed || views.bound_sanitizer(dispatch).is_none() =>
            {
                Err(TransitionRefusal::ForgedEvidence)
            }
            (CloseOutcome::Success { effects }, true) if effects != &EffectSet::default() => {
                Err(TransitionRefusal::EffectsMismatch)
            }
            (CloseOutcome::Success { effects }, false) if effects != &release.emits => {
                Err(TransitionRefusal::EffectsMismatch)
            }
            _ => Ok(()),
        }
    }

    /// Lands one remedy record on its dispatch's pending remedy, pinning the evidence it carries.
    fn land_remedy(
        &mut self,
        dispatch: &DispatchId,
        plan: &crate::plan::PlanId,
        evidence: Option<&AudienceEvidence>,
    ) -> Result<&mut Remedy, TransitionRefusal> {
        let remedy = self.remedies.entry(dispatch.clone()).or_default();
        if let Some(evidence) = evidence {
            remedy.pin_evidence(evidence)?;
        }
        remedy.plans.insert(*plan);
        Ok(remedy)
    }

    fn known_authority(&self, authority: &AuthorityName) -> Result<(), TransitionRefusal> {
        match self.engine.registry().authority(authority) {
            Some(_) => Ok(()),
            None => Err(TransitionRefusal::UnknownAuthority(authority.as_str().to_string())),
        }
    }

    fn ruling(
        &mut self,
        dispatch: &DispatchId,
        plan: &crate::plan::PlanId,
        authority: &AuthorityName,
        covers: &[Gap],
        reviewed: &crate::execute::AuthorityReview,
        evidence: &AudienceEvidence,
    ) -> Result<(), TransitionRefusal> {
        self.known_authority(authority)?;
        let remedy = self.land_remedy(dispatch, plan, Some(evidence))?;
        remedy.reviewed.push(reviewed.clone());
        remedy.rulings.push((authority.clone(), covers.to_vec()));
        Ok(())
    }

    fn output_sanitizer_bound(
        &mut self,
        dispatch: &DispatchId,
        plan: &crate::plan::PlanId,
        sanitizer: &SanitizerName,
        evidence: &AudienceEvidence,
    ) -> Result<(), TransitionRefusal> {
        if self.engine.registry().sanitizer(sanitizer).is_none_or(|s| !s.on.output) {
            return Err(TransitionRefusal::UnknownSanitizer(sanitizer.as_str().to_string()));
        }
        let remedy = self.land_remedy(dispatch, plan, Some(evidence))?;
        remedy.output = Some(crate::plan::OutputRemedy::Sanitize(sanitizer.clone()));
        Ok(())
    }

    fn denial(
        &self,
        trajectory: &TrajectoryId,
        digest: &crate::value::CanonicalDigest,
        authority: &AuthorityName,
    ) -> Result<(), TransitionRefusal> {
        if let Some(open) = &self.declared
            && let crate::basis::DecidedAct::Offer(offer) = &open.act
        {
            let views = self.projection.view(trajectory);
            let selected = views.offer(offer).ok_or(TransitionRefusal::UnknownOffer)?;
            if &selected.call != digest || !selected.plan.names_authority(authority) {
                return Err(TransitionRefusal::UnbackedDenial);
            }
        }
        self.known_authority(authority)
    }

    fn fork_prepared(
        &mut self,
        trajectory: &TrajectoryId,
        fork: &ForkId,
        snapshot: &crate::fact::ForkSnapshot,
        return_policy: &ReturnPolicy,
        kind: &SpawnKind,
        released: Obligation,
    ) -> Result<(), TransitionRefusal> {
        // A member is backed by the fan-out fork its spawn's release prepared, not by a
        // release of its own: it is prepared when its child starts.
        if released == Obligation::Free && matches!(fork, ForkId::Spawn(_)) {
            return Err(TransitionRefusal::UnbackedDecision);
        }
        if !self.engine.registry().profile().context_control() {
            return Err(TransitionRefusal::ContextUncontrolled);
        }
        let views = self.projection.view(trajectory);
        if fork.dispatch().trajectory() != trajectory || views.dispatch_call(fork.dispatch()).is_none() {
            return Err(TransitionRefusal::UnknownDispatch);
        }
        if self.projection.prepared_fork(fork).is_some() {
            return Err(TransitionRefusal::ForkReprepared);
        }
        if views.has_ended(trajectory) {
            return Err(TransitionRefusal::BranchEnded);
        }
        if &views.freeze_basis() != snapshot {
            return Err(TransitionRefusal::ForkBasisMismatch);
        }
        match fork {
            // Its release's obligation held the policy to the one its spent approval declared.
            ForkId::Spawn(_) => {}
            ForkId::Member { spawn, .. } => {
                let backed = self
                    .projection
                    .prepared_fork(&ForkId::of(spawn))
                    .is_some_and(|fan_out| {
                        fan_out.kind == SpawnKind::FanOut
                            && &fan_out.parent == trajectory
                            && &fan_out.return_policy == return_policy
                    });
                if !backed || *kind != SpawnKind::Single {
                    return Err(TransitionRefusal::UnbackedReturnPolicy);
                }
            }
        }
        Ok(())
    }

    fn fork_opened(&self, trajectory: &TrajectoryId, fork: &ForkId) -> Result<(), TransitionRefusal> {
        let preparation = self
            .projection
            .prepared_fork(fork)
            .ok_or(TransitionRefusal::UnknownFork)?;
        // A fan-out fork binds no child itself, and a member binds only the child it names.
        let binds = match fork {
            ForkId::Spawn(_) => preparation.kind == SpawnKind::Single,
            ForkId::Member { child, .. } => child == trajectory,
        };
        if !binds {
            return Err(TransitionRefusal::UnknownFork);
        }
        let views = self.projection.view(trajectory);
        if self.projection.bound_child(fork).is_some() {
            return Err(TransitionRefusal::ForkAlreadyBound);
        }
        if self.projection.is_opened(trajectory) {
            return Err(TransitionRefusal::ChildActiveBeforeFork);
        }
        if views.has_ended(&preparation.parent) {
            return Err(TransitionRefusal::BranchEnded);
        }
        if views.dispatch_failed(fork.dispatch()) {
            return Err(TransitionRefusal::SpawnFailed);
        }
        // A member is seeded at the parent's label as the child starts, so nothing may
        // cross into the parent between its preparation and its binding.
        if matches!(fork, ForkId::Member { .. })
            && self.projection.view(&preparation.parent).freeze_basis() != preparation.snapshot
        {
            return Err(TransitionRefusal::ForkBasisMismatch);
        }
        Ok(())
    }

    /// One opened offer. The identity cannot be re-derived here — it mixes the
    /// act's runtime entropy, which is deliberately not in the log — so what the
    /// validator proves instead is what the identity stands for in the log: the offer is new, it
    /// belongs to the act that surfaced it, it stands on a subject that act could block, and it
    /// records the basis its subject stands at. Which plans the block offers is the surfacing
    /// act's decision, and the record carries it.
    ///
    /// The basis is the reason offers must be declared. An offer recording a basis its subject
    /// never stood at would be stale from birth or, worse, outlive a change that should have ended
    /// it.
    #[allow(clippy::too_many_arguments)]
    fn offer_opened(
        &mut self,
        trajectory: &TrajectoryId,
        offer: &crate::value::OfferId,
        block: &crate::value::BlockId,
        act: &crate::basis::DecidedAct,
        call: &crate::value::CanonicalDigest,
        subject: &crate::basis::SubjectKey,
        plan: &crate::plan::ExecutableRemedyPlan,
        basis: &crate::basis::PolicyBasis,
        evidence: &AudienceEvidence,
    ) -> Result<(), TransitionRefusal> {
        let views = self.projection.view(trajectory);
        if views.offer(offer).is_some() {
            return Err(TransitionRefusal::OfferReopened);
        }
        match &self.declared {
            Some(open) if &open.act == act => {}
            _ => return Err(TransitionRefusal::UnbackedOffer),
        }
        // The post-decision basis, which the declaration admitted just above already applied.
        if basis != &views.basis_for(subject) {
            return Err(TransitionRefusal::ForgedBasis);
        }
        if let Some(surfacing) = self
            .surfacing
            .as_mut()
            .filter(|surfacing| &surfacing.subject == subject)
        {
            if surfacing.block != *block {
                return Err(TransitionRefusal::SplitBlock);
            }
            if surfacing.call != *call {
                return Err(TransitionRefusal::UnbackedOffer);
            }
            // One surfacing reads under one set of pinned answers.
            if &surfacing.evidence != evidence {
                return Err(TransitionRefusal::ForgedEvidence);
            }
            return match surfacing.offered.insert(plan.id) {
                true => Ok(()),
                false => Err(TransitionRefusal::PlanReoffered),
            };
        }
        if views.block_surfaced(block) {
            return Err(TransitionRefusal::BlockReused);
        }
        offer_subject(&views, trajectory, act, call, subject)?;
        self.surfacing = Some(Surfacing {
            subject: subject.clone(),
            block: *block,
            call: *call,
            offered: BTreeSet::from([plan.id]),
            evidence: evidence.clone(),
        });
        Ok(())
    }

    fn offer_accepted(
        &mut self,
        trajectory: &TrajectoryId,
        offer: &crate::value::OfferId,
    ) -> Result<(), TransitionRefusal> {
        use crate::basis::SubjectKey;
        let views = self.projection.view(trajectory);
        let recorded = ending_offer(&views, trajectory, offer)?;
        let (basis, subject) = (recorded.basis, recorded.subject.clone());
        let owed = match (&subject, recorded.plan.hop().is_some()) {
            (SubjectKey::Call { .. }, false) => Owed::Approval(*offer),
            (SubjectKey::Call { .. } | SubjectKey::ConfinedResult(_), true) => Owed::Derived(*offer),
            (SubjectKey::ConfinedResult(_), false) => Owed::Accepted(*offer),
            // No offer ever stands on an approval — that subject exists to be spent by a release —
            // or on a child return, which crosses at the child's stop or is refused there.
            (SubjectKey::Approval(_) | SubjectKey::Return(_), _) => return Err(TransitionRefusal::UnbackedOffer),
        };
        self.may_spend(trajectory, &subject, &basis)?;
        match &self.declared {
            Some(open) if open.act == crate::basis::DecidedAct::Offer(*offer) => {
                self.owing = Some(owed);
                Ok(())
            }
            _ => Err(TransitionRefusal::UnbackedOffer),
        }
    }

    fn offer_denied(
        &mut self,
        trajectory: &TrajectoryId,
        offer: &crate::value::OfferId,
        authority: &AuthorityName,
    ) -> Result<(), TransitionRefusal> {
        let views = self.projection.view(trajectory);
        let recorded = ending_offer(&views, trajectory, offer)?;
        if !recorded.plan.names_authority(authority) {
            return Err(TransitionRefusal::UnbackedDenial);
        }
        if !views
            .denied_authorities(&recorded.call)
            .is_some_and(|denied| denied.contains(authority))
        {
            return Err(TransitionRefusal::UnbackedDenial);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn call_approved(
        &self,
        trajectory: &TrajectoryId,
        offer: &crate::value::OfferId,
        call: &ResolvedCall,
        plan: &crate::plan::PlanId,
        acceptance: &Option<Narrowing>,
        rulings: &[AuthorityEvidence],
        output: &Option<crate::plan::OutputRemedy>,
        return_policy: &Option<ReturnPolicy>,
        basis: &crate::basis::PolicyBasis,
        evidence: &AudienceEvidence,
        occurrence: Option<&crate::value::CallOccurrence>,
        carries: Option<&crate::value::OfferId>,
    ) -> Result<(), TransitionRefusal> {
        let views = self.projection.view(trajectory);
        let recorded = views.offer(offer).ok_or(TransitionRefusal::UnknownOffer)?;
        if recorded.trajectory != *trajectory {
            return Err(TransitionRefusal::ForeignOffer);
        }
        // An approval is owned only by the call whose block offered its plan.
        if occurrence.is_some() && occurrence != views.call_occurrence(&recorded.subject) {
            return Err(TransitionRefusal::UnbackedApproval);
        }
        if recorded.end != Some(crate::projection::OfferEnd::Accepted) {
            return Err(TransitionRefusal::OfferEnded);
        }
        // One approval per offer. Whether another approval of the call still stood beside it was
        // the approving act's judgment: one the rules deciding then no longer let stand did not.
        let offered = &recorded.plan;
        let role = views.call_role(&recorded.subject);
        if views.approval(offer).is_some() {
            return Err(TransitionRefusal::ApprovalRepeated);
        }
        if views.standing_call(&recorded.subject) != Some(call)
            || call.digest() != recorded.call
            || plan != &offered.id
            || acceptance.as_ref() != offered.narrowing()
            || output != &offered.output_remedy()
            || rulings.len() != offered.required.len()
        {
            return Err(TransitionRefusal::UnbackedApproval);
        }
        if rulings.iter().zip(&offered.required).any(|(given, required)| {
            given.offer != *offer || given.authority != required.authority || given.covers != required.covers
        }) {
            return Err(TransitionRefusal::UnbackedApproval);
        }
        let marked = matches!(role, crate::check::CallRole::MarkedSpawn(_));
        match (offered.return_step(), return_policy) {
            (None, None) if !marked && carries.is_none() => {}
            // The plan of a declared spawn's other gaps carries the declaration that stands,
            // named where the record names it.
            (None, Some(policy))
                if marked
                    && views
                        .declaration(call, role.deferral(), views.call_occurrence(&recorded.subject))
                        .is_some_and(|(declared, declaration)| {
                            declaration.return_policy.as_ref() == Some(policy)
                                && carries.is_none_or(|carried| *carried == declared)
                        }) => {}
            // Which return policies a plan's return step admits is the approving act's judgment.
            (Some(_), Some(_)) if carries.is_none() => {}
            _ => return Err(TransitionRefusal::UnbackedReturnPolicy),
        }
        let live = views.current_label();
        if rulings
            .iter()
            .any(|evidence| evidence.reviewed.tool != *call.tool() || evidence.reviewed.trajectory_label != live)
        {
            return Err(TransitionRefusal::UnbackedApproval);
        }
        if basis != &views.basis_for(&crate::basis::SubjectKey::Approval(*offer)) {
            return Err(TransitionRefusal::ForgedBasis);
        }
        // The approval extends what the offer pinned, never contradicts or drops it.
        if !evidence.contains(&recorded.evidence) {
            return Err(TransitionRefusal::ForgedEvidence);
        }
        Ok(())
    }

    fn declare(
        &mut self,
        act: &crate::basis::DecidedAct,
        advance: &crate::basis::BasisAdvance,
    ) -> Result<(), TransitionRefusal> {
        if self.declared.as_ref().is_some_and(|open| !open.owed.is_empty()) {
            return Err(TransitionRefusal::UnbackedAdvance);
        }
        // An accepted return crosses under the act that accepted it.
        if !self.accepted.is_empty() {
            return Err(TransitionRefusal::UnmergedCrossing);
        }
        if advance.flows.iter().any(|flow| !self.projection.is_opened(flow)) {
            return Err(TransitionRefusal::ForeignTrajectory);
        }
        self.declared = Some(Declaration {
            act: act.clone(),
            declared: advance.clone(),
            owed: advance.clone(),
        });
        self.admitting = None;
        Ok(())
    }

    fn settle_advance(
        &mut self,
        fact: &Fact,
        implied: &crate::basis::BasisAdvance,
        obligation: Obligation,
    ) -> Result<(), TransitionRefusal> {
        if implied.is_empty() {
            return Ok(());
        }
        let own_act = self.settles_its_own_declaration(fact, obligation);
        let belongs = self
            .declared
            .as_ref()
            .is_some_and(|open| belongs_to(self, &open.act, fact));
        let Some(declaration) = self.declared.as_mut().filter(|_| belongs) else {
            return Ok(());
        };
        if implied.family {
            if !(declaration.owed.family || own_act && declaration.declared.family) {
                return Err(TransitionRefusal::UndeclaredAdvance);
            }
            declaration.owed.family = false;
        }
        for flow in &implied.flows {
            if !(declaration.owed.flows.remove(flow) || own_act && declaration.declared.flows.contains(flow)) {
                return Err(TransitionRefusal::UndeclaredAdvance);
            }
        }
        for subject in &implied.subjects {
            let position = declaration
                .owed
                .subjects
                .iter()
                .position(|owed| owed == subject)
                .ok_or(TransitionRefusal::UndeclaredAdvance)?;
            declaration.owed.subjects.remove(position);
        }
        Ok(())
    }

    fn settles_its_own_declaration(&self, fact: &Fact, obligation: Obligation) -> bool {
        let Some(open) = &self.declared else {
            return false;
        };
        match (&open.act, fact) {
            (
                crate::basis::DecidedAct::Proposals(act),
                Fact::DispatchOpened { .. }
                | Fact::ForkPrepared { .. }
                | Fact::CallApprovalConsumed { .. }
                | Fact::CandidateConsumed { .. },
            ) => obligation != Obligation::Free && self.deciding.as_ref() == Some(act),
            // Everything else `belongs_to` admits names the act it belongs to.
            _ => true,
        }
    }

    fn may_spend(
        &self,
        trajectory: &TrajectoryId,
        subject: &crate::basis::SubjectKey,
        recorded: &crate::basis::PolicyBasis,
    ) -> Result<(), TransitionRefusal> {
        let Some(open) = &self.declared else {
            return Err(TransitionRefusal::UndeclaredAdvance);
        };
        if !open.declared.subjects.contains(subject) {
            return Err(TransitionRefusal::UndeclaredAdvance);
        }
        if recorded.advanced_by(&open.owed, trajectory, subject) != self.projection.view(trajectory).basis_for(subject)
        {
            return Err(TransitionRefusal::StaleSpend);
        }
        Ok(())
    }

    /// The declaration-only approvals current beside a covering approval that is spent: they
    /// declare the same return for the same call, and the covering one carried it.
    fn declarations_beside(
        &self,
        trajectory: &TrajectoryId,
        offer: &crate::value::OfferId,
    ) -> Vec<crate::value::OfferId> {
        let views = self.projection.view(trajectory);
        let Some(spent) = views
            .approval(offer)
            .filter(|spent| spent.return_policy.is_some() && !spent.declares_only())
        else {
            return Vec::new();
        };
        // The declaration the spent approval carries, where it names one, whoever owns it: an
        // approval the agent made on a call's answered block hands that call's declaration on.
        // A record that names none retires the unowned declarations it matches.
        let beside: Vec<(crate::value::OfferId, &crate::projection::PreparedApproval)> = match spent.carries {
            Some(carried) => views
                .unspent_approval(&carried)
                .map(|declaration| (carried, declaration))
                .into_iter()
                .collect(),
            None => views.approvals_for(&spent.call, spent.occurrence.as_ref()).collect(),
        };
        beside
            .into_iter()
            .filter(|(declared, approval)| {
                declared != offer
                    && &approval.trajectory == trajectory
                    && approval.call == spent.call
                    && approval.declares_only()
                    && approval.deferral == spent.deferral
                    && approval.return_policy == spent.return_policy
                    && self.stood(
                        trajectory,
                        &crate::basis::SubjectKey::Approval(*declared),
                        &approval.basis,
                    )
            })
            .map(|(declared, _)| declared)
            .collect()
    }

    /// Did a record at `recorded` stand where the act being decided began? The walk that
    /// derives the act's advance stands there itself; admission reads that point back through
    /// what the act still owes, as [`Self::may_spend`] does.
    fn stood(
        &self,
        trajectory: &TrajectoryId,
        subject: &crate::basis::SubjectKey,
        recorded: &crate::basis::PolicyBasis,
    ) -> bool {
        let now = self.projection.view(trajectory).basis_for(subject);
        match &self.declared {
            Some(open) => recorded.advanced_by(&open.owed, trajectory, subject) == now,
            None => *recorded == now,
        }
    }

    /// A staged candidate is taken the way an approval is spent, except that only its own
    /// subject is read, as [`Views::takeable`] reads it. The flow moves on every admitted value,
    /// and a narrowing must leave the derivation takeable: the proposal that takes it is judged
    /// against the narrowed label rather than refused here.
    fn may_take(&self, trajectory: &TrajectoryId, subject: &crate::basis::SubjectKey) -> Result<(), TransitionRefusal> {
        self.projection
            .view(trajectory)
            .recorded_candidate(subject)
            .ok_or(TransitionRefusal::UnknownCandidate)?;
        let Some(open) = &self.declared else {
            return Err(TransitionRefusal::UndeclaredAdvance);
        };
        if !open.declared.subjects.contains(subject) {
            return Err(TransitionRefusal::UndeclaredAdvance);
        }
        match self.take_standing(trajectory, subject)? {
            None => Ok(()),
            // One move since the candidate landed is an offer acceptance only where an approval
            // stands bound to it; a take's own move is not one. Which approval backs the take is
            // the following spend's to show.
            Some(_) => {
                let views = self.projection.view(trajectory);
                views
                    .approvals_on(subject)
                    .any(|offer| views.bound_to(&offer, subject))
                    .then_some(())
                    .ok_or(TransitionRefusal::StaleSpend)
            }
        }
    }

    /// Does `subject` stand at `recorded` against the open decision's basis, counting the moves
    /// the decision has declared but not yet recorded?
    fn stands(
        &self,
        trajectory: &TrajectoryId,
        subject: &crate::basis::SubjectKey,
        recorded: crate::basis::SubjectGeneration,
    ) -> bool {
        self.declared.as_ref().is_some_and(|open| {
            open.owed.generation_of(subject, recorded) == self.projection.view(trajectory).basis_for(subject).subject
        })
    }

    /// An abandoned close needs no acceptance: only a success admits a value, so nothing of the
    /// staged candidate crosses with it or after it.
    fn closing_act(&self, dispatch: &DispatchId, outcome: &CloseOutcome) -> Result<(), TransitionRefusal> {
        let subject = crate::basis::SubjectKey::ConfinedResult(dispatch.clone());
        if matches!(
            self.projection.view(dispatch.trajectory()).candidate(&subject),
            Some(DerivedCandidate::Result { residual: Some(_), .. })
        ) && !self.candidate_accepted.contains_key(dispatch)
            && !matches!(outcome, CloseOutcome::SuccessAbandoned)
        {
            return Err(TransitionRefusal::StagedClose);
        }
        if let Some(open) = &self.declared
            && let crate::basis::DecidedAct::Offer(offer) = &open.act
            && confines(self, offer, dispatch)
        {
            return Ok(());
        }
        self.declaring(&crate::basis::DecidedAct::Outcome(dispatch.clone()))
    }

    fn declaring(&self, act: &crate::basis::DecidedAct) -> Result<(), TransitionRefusal> {
        match &self.declared {
            Some(open) if &open.act != act && !open.owed.is_empty() => Err(TransitionRefusal::UnbackedAdvance),
            _ => Ok(()),
        }
    }

    /// What a candidate batch will move, derived by walking it exactly as [`Sequence::admit`]
    /// will. The decision declares this before appending the batch, so the declaration and the
    /// rule that checks it are one derivation and cannot drift.
    pub(crate) fn advance_of(engine: &'a Engine, view: &EngineView, facts: &[Fact]) -> crate::basis::BasisAdvance {
        if facts.is_empty() {
            return crate::basis::BasisAdvance::default();
        }
        let mut sequence = Sequence::resuming(engine, view);
        let mut total = crate::basis::BasisAdvance::default();
        for fact in facts {
            total.absorb(&sequence.implied_advance(fact));
            sequence.projection.fold(fact);
        }
        total
    }

    /// The flow moves exactly when the trajectory's label does. A block and its remedies are
    /// derived from that label, so a record that leaves it where it was — a release, a metadata
    /// read, a public file — changes nothing an open offer was derived from, and the offer stands.
    fn implied_advance(&self, fact: &Fact) -> crate::basis::BasisAdvance {
        let mut advance = self.unlabelled_advance(fact);
        if let Some((trajectory, label)) = fact.inflow()
            && self.projection.admission_moves_label(trajectory, label)
        {
            advance.absorb(&crate::basis::BasisAdvance::flow(trajectory));
        }
        advance
    }

    fn unlabelled_advance(&self, fact: &Fact) -> crate::basis::BasisAdvance {
        use crate::basis::BasisAdvance;
        match fact {
            // A release moves no label: its result is unseen until it is admitted. The
            // reservation moves the family.
            Fact::DispatchOpened { proposed_effects, .. } => effect_advance(!proposed_effects.is_empty()),
            // The reservation settles into committed effects.
            Fact::DispatchSucceeded { effects, .. } => effect_advance(!effects.is_empty()),
            Fact::DispatchClosed {
                trajectory,
                dispatch,
                outcome,
            } => match outcome {
                CloseOutcome::Success { effects } => effect_advance(!effects.is_empty()),
                CloseOutcome::Failure | CloseOutcome::FailureWithBody { .. } => {
                    effect_advance(self.projection.view(trajectory).reserves(dispatch))
                }
                CloseOutcome::Indeterminate | CloseOutcome::SuccessAbandoned => crate::basis::BasisAdvance::default(),
            },
            Fact::ValueAdmitted {
                provenance: Provenance::ProviderRun { effects, .. },
                ..
            } => effect_advance(!effects.is_empty()),
            // A denial changes what may be offered for that rendered call.
            Fact::Denial { trajectory, .. } => BasisAdvance::flow(trajectory),
            // A covering approval carried the declaration that stood beside it, so spending it
            // spends that declaration too: a declaration covers one spawn.
            Fact::CallApprovalConsumed { trajectory, offer, .. } => BasisAdvance {
                subjects: std::iter::once(*offer)
                    .chain(self.declarations_beside(trajectory, offer))
                    .map(crate::basis::SubjectKey::Approval)
                    .collect(),
                ..BasisAdvance::default()
            },
            Fact::OfferAccepted { trajectory, offer, .. } => match self.projection.view(trajectory).offer(offer) {
                Some(recorded) => BasisAdvance {
                    subjects: vec![recorded.subject.clone()],
                    ..BasisAdvance::default()
                },
                None => BasisAdvance::default(),
            },
            Fact::CandidateDerived { subject, .. } | Fact::CandidateConsumed { subject, .. } => BasisAdvance {
                subjects: vec![subject.clone()],
                ..BasisAdvance::default()
            },
            _ => BasisAdvance::default(),
        }
    }

    /// The validated projection, once every record has been admitted. A claim left standing —
    /// a release with no opening, a ruling with no dispatch — means the log stops mid-act.
    pub(crate) fn finish(self) -> Result<Projection, TransitionRefusal> {
        if !self.projection.is_opened(&self.family) {
            return Err(TransitionRefusal::Unopened);
        }
        if !self.pending.is_empty() {
            return Err(TransitionRefusal::UnbackedDecision);
        }
        if !self.remedies.is_empty() {
            return Err(TransitionRefusal::DanglingRemedy);
        }
        if !self.derived.is_empty() || !self.candidate_accepted.is_empty() {
            return Err(TransitionRefusal::UnadmittedDerivation);
        }
        if self.crossed.values().any(|crossing| crossing != &Crossing::Merged) || !self.accepted.is_empty() {
            return Err(TransitionRefusal::UnmergedCrossing);
        }
        if self.declared.as_ref().is_some_and(|open| !open.owed.is_empty()) {
            return Err(TransitionRefusal::UnbackedAdvance);
        }
        if self.owing.is_some() {
            return Err(TransitionRefusal::UndischargedAcceptance);
        }
        Ok(self.projection)
    }

    /// What the oldest recorded release still owes, met by `fact` or refused: a release records
    /// its take, its spend and the remedy that lands, its opening and a marked spawn's fork, in
    /// that order, before anything else.
    fn obliged(&mut self, fact: &Fact) -> Result<Obligation, TransitionRefusal> {
        let Some(next) = self.pending.front() else {
            // No obligation stands; a decision record is free to create one.
            return Ok(Obligation::Free);
        };
        match (next.next.clone(), fact) {
            // The take is recorded first, and takes a call derivation staged for these bytes.
            (ReleasePart::Released, Fact::CandidateConsumed { subject, dispatch, .. })
                if dispatch == &next.dispatch =>
            {
                match self
                    .projection
                    .view(dispatch.trajectory())
                    .recorded_candidate(subject)
                    .map(|recorded| &recorded.derived)
                {
                    Some(DerivedCandidate::Call { call, .. }) if call.digest() == *dispatch.digest() => {}
                    _ => return Err(TransitionRefusal::UnbackedDecision),
                }
                let bound = self.take_standing(dispatch.trajectory(), subject)?;
                self.pending.front_mut().expect("the front was read above").next = ReleasePart::Taken(bound);
                Ok(Obligation::Decided)
            }
            // Recorded in the dispatch's own trajectory: that is where its spend retires what
            // it carries.
            (
                ReleasePart::Released | ReleasePart::Taken(_),
                Fact::CallApprovalConsumed {
                    trajectory,
                    offer,
                    dispatch,
                },
            ) if dispatch == &next.dispatch && trajectory == dispatch.trajectory() => {
                // A take bound to an approval is backed only by spending that approval.
                if let ReleasePart::Taken(Some(bound)) = &next.next
                    && !self.projection.view(trajectory).bound_to(offer, &bound.subject)
                {
                    return Err(TransitionRefusal::UnbackedDecision);
                }
                let views = self.projection.view(trajectory);
                let approval = views.approval(offer).ok_or(TransitionRefusal::UnknownApproval)?;
                // An approval is spent only by the call it was prepared for.
                if approval.call.digest() != *dispatch.digest() {
                    return Err(TransitionRefusal::UnbackedDecision);
                }
                self.pending.front_mut().expect("the front was read above").next = ReleasePart::Remedy(*offer);
                Ok(Obligation::Consuming(*offer))
            }
            (
                ReleasePart::Remedy(owed),
                Fact::Acceptance { dispatch, .. }
                | Fact::Ruling { dispatch, .. }
                | Fact::OutputSanitizerBound { dispatch, .. }
                | Fact::OutputWithheld { dispatch, .. },
            ) if dispatch == &next.dispatch => Ok(Obligation::Consuming(owed)),
            (
                ReleasePart::Released | ReleasePart::Taken(None) | ReleasePart::Remedy(_),
                Fact::DispatchOpened {
                    dispatch,
                    tool,
                    arguments,
                    annotation,
                    subject,
                    held,
                    evidence,
                    ..
                },
            ) if dispatch == &next.dispatch => {
                let opened = crate::projection::opened_call(tool, arguments, annotation, held);
                let (position, prepares_fork) = self.released_proposal(next, subject, &opened, evidence)?;
                let views = self.projection.view(dispatch.trajectory());
                // A marked spawn spends an approval that declares its child's return policy;
                // an ordinary call spends one that declares none, or none at all.
                let (authorized, spent_policy) = match next.next {
                    ReleasePart::Remedy(owed) => {
                        let approval = views.approval(&owed).ok_or(TransitionRefusal::UnknownApproval)?;
                        if approval.call != opened {
                            return Err(TransitionRefusal::UnbackedDecision);
                        }
                        (Obligation::Consuming(owed), approval.return_policy.clone())
                    }
                    _ => (Obligation::Decided, None),
                };
                // The marked spawn's preparation is the next record; any other release is done.
                match (spent_policy, prepares_fork) {
                    (Some(policy), Some(kind)) => {
                        self.pending.front_mut().expect("the front was read above").next =
                            ReleasePart::Fork { kind, policy };
                    }
                    (None, None) => {
                        self.pending.pop_front();
                    }
                    _ => return Err(TransitionRefusal::UnbackedReturnPolicy),
                }
                self.releasing = position + 1;
                Ok(authorized)
            }
            (
                ReleasePart::Fork { kind: owed, policy },
                Fact::ForkPrepared {
                    fork,
                    kind,
                    return_policy,
                    ..
                },
            ) if fork == &ForkId::of(&next.dispatch) && *kind == owed => {
                // The policy is the one the release's spent approval declared, and nothing else.
                if return_policy != &policy {
                    return Err(TransitionRefusal::UnbackedReturnPolicy);
                }
                self.pending.pop_front();
                Ok(Obligation::Decided)
            }
            _ => Err(TransitionRefusal::UnbackedDecision),
        }
    }

    /// The proposal an opening names as the one its decision released: a proposal of that
    /// decision, after the one the batch's previous opening named, that is the call the opening
    /// carries. The opening persists the answers its decision pinned, never fewer. Returns its
    /// position and the fork a spawn mark on it prepares.
    fn released_proposal(
        &self,
        release: &PendingRelease,
        subject: &crate::basis::SubjectKey,
        opened: &ResolvedCall,
        evidence: &AudienceEvidence,
    ) -> Result<(usize, Option<SpawnKind>), TransitionRefusal> {
        let crate::basis::SubjectKey::Call {
            trajectory,
            batch,
            position,
        } = subject
        else {
            return Err(TransitionRefusal::UnbackedDecision);
        };
        if trajectory != release.dispatch.trajectory() || batch != &release.batch {
            return Err(TransitionRefusal::UnbackedDecision);
        }
        let position = *position as usize;
        let views = self.projection.view(trajectory);
        let decided = views.decided_batch(batch).ok_or(TransitionRefusal::UnbackedDecision)?;
        if position < self.releasing || decided.proposals.get(position) != Some(opened) {
            return Err(TransitionRefusal::UnbackedDecision);
        }
        if !evidence.contains(&decided.evidence) {
            return Err(TransitionRefusal::ForgedEvidence);
        }
        Ok((
            position,
            decided
                .spawn
                .filter(|mark| mark.index() == position)
                .map(SpawnMark::kind),
        ))
    }

    /// The strict judgment of the durable opening: the family's first record, naming
    /// the family, its validated declaration byte for byte — which subsumes re-running the
    /// coverage matrix over it — and the deployment and revision the engine judging it decides
    /// at. `policy_file_key` is deliberately not judged here: it names a
    /// stored file this engine never sees, and the outer layer re-hashes the file it loaded against
    /// the record on every event.
    fn root_opened(&self, opening: &TrajectoryOpening) -> Result<(), OpeningTransitionRefusal> {
        if self.projection.is_opened(&self.family) {
            return Err(OpeningTransitionRefusal::Duplicate);
        }
        if opening.trajectory != self.family {
            return Err(OpeningTransitionRefusal::WrongTrajectory {
                found: opening.trajectory.as_str().to_string(),
            });
        }
        if opening.profile != *self.engine.registry().profile() {
            return Err(OpeningTransitionRefusal::ProfileMismatch);
        }
        if Some(&opening.deployment) != self.engine.deployment() || Some(opening.revision) != self.engine.revision() {
            return Err(OpeningTransitionRefusal::DeploymentMismatch);
        }
        if let Some(principal) = &opening.principal
            && crate::audience::session_principal(principal.as_str()).as_ref() != Some(principal)
        {
            return Err(OpeningTransitionRefusal::MalformedPrincipal {
                found: principal.as_str().to_string(),
            });
        }
        if let Some(origin) = &opening.forked_from
            && origin.principal != opening.principal
        {
            return Err(OpeningTransitionRefusal::ForkPrincipalMismatch);
        }
        Ok(())
    }

    fn member(&self, fact: &Fact) -> Result<(), TransitionRefusal> {
        let trajectory = fact.trajectory();
        if let Fact::TrajectoryOpened(opening) = fact {
            self.root_opened(opening)?;
            if let Some(origin) = &opening.forked_from
                && (origin.parent_root == opening.trajectory || origin.parent == opening.trajectory)
            {
                return Err(OpeningTransitionRefusal::SelfFork.into());
            }
            return Ok(());
        }
        if !self.projection.is_opened(&self.family) {
            return Err(TransitionRefusal::Unopened);
        }
        let hangs_from = match fact {
            Fact::ForkOpened { fork, .. } => {
                &self
                    .projection
                    .prepared_fork(fork)
                    .ok_or(TransitionRefusal::UnknownFork)?
                    .parent
            }
            _ => trajectory,
        };
        if self.projection.is_opened(hangs_from) {
            Ok(())
        } else {
            Err(TransitionRefusal::ForeignTrajectory)
        }
    }

    fn decided(
        &mut self,
        trajectory: &TrajectoryId,
        batch: &ProposalBatchId,
        proposals: &[ResolvedCall],
        spawn: Option<SpawnMark>,
        released: &[DispatchId],
    ) -> Result<(), TransitionRefusal> {
        // A mark this deployment cannot make, or one naming no proposal.
        if let Some(mark) = spawn {
            if mark.index() >= proposals.len() {
                return Err(TransitionRefusal::SpawnMarkOutOfRange);
            }
            if !self.engine.registry().profile().context_control() {
                return Err(TransitionRefusal::ContextUncontrolled);
            }
        }
        // A declaration standing over this record must be this batch's own.
        self.declaring(&crate::basis::DecidedAct::Proposals(batch.clone()))?;
        if self.projection.view(trajectory).decided_batch(batch).is_some() {
            return Err(TransitionRefusal::BatchIdentityConflict);
        }
        // An ended branch decides nothing more.
        if self.projection.view(trajectory).has_ended(trajectory) {
            return Err(TransitionRefusal::BranchEnded);
        }
        // The identity's provider half, where it has one, fixed the trajectory before this record:
        // a decision elsewhere would be a second act under one identity.
        if self
            .projection
            .view(trajectory)
            .provider_admissions(batch)
            .next()
            .is_some_and(|(admitted, ..)| admitted != trajectory)
        {
            return Err(TransitionRefusal::ForeignAdmission);
        }
        if let Some(call) = proposals
            .iter()
            .find(|call| !self.engine.registry().contains_tool(call.tool()))
        {
            return Err(TransitionRefusal::UnknownTool(call.tool().as_str().to_string()));
        }
        // The record's releases are what the decision released: each names a later proposal of
        // its call than the release before it, and owes the records that open it. Proposals that
        // share a digest differ in what the opening carries, so the opening names which it was.
        let mut from = 0;
        for dispatch in released {
            let position = (from..proposals.len())
                .find(|at| dispatch.trajectory() == trajectory && proposals[*at].digest() == *dispatch.digest())
                .ok_or(TransitionRefusal::UnbackedDecision)?;
            self.pending.push_back(PendingRelease {
                dispatch: dispatch.clone(),
                batch: batch.clone(),
                next: ReleasePart::Released,
            });
            from = position + 1;
        }
        self.releasing = 0;
        self.deciding = Some(batch.clone());
        Ok(())
    }

    fn opened(
        &mut self,
        trajectory: &TrajectoryId,
        dispatch: &DispatchId,
        call: &ResolvedCall,
        authorized: Obligation,
        evidence: &AudienceEvidence,
        receiving: &Label,
    ) -> Result<(), TransitionRefusal> {
        if dispatch.trajectory() != trajectory {
            return Err(TransitionRefusal::ForeignDispatch);
        }
        if self.projection.view(trajectory).dispatch_tool(dispatch).is_some() {
            return Err(TransitionRefusal::DispatchReopened);
        }
        let digest = call.digest();
        if dispatch.digest() != &digest {
            return Err(TransitionRefusal::DigestMismatch);
        }
        let views = self.projection.view(trajectory);
        if dispatch.occurrence() != views.dispatch_count(&digest) {
            return Err(TransitionRefusal::WrongOccurrence);
        }
        if views.has_ended(trajectory) {
            return Err(TransitionRefusal::BranchEnded);
        }
        let remedy = self.remedies.remove(dispatch);
        if remedy
            .as_ref()
            .and_then(|landed| landed.evidence.as_ref())
            .is_some_and(|pinned| pinned != evidence)
        {
            return Err(TransitionRefusal::ForgedEvidence);
        }
        match authorized {
            Obligation::Decided => {
                if remedy.is_some() {
                    Err(TransitionRefusal::DanglingRemedy)
                } else {
                    Ok(())
                }
            }
            Obligation::Consuming(offer) => {
                let approval = views.approval(&offer).ok_or(TransitionRefusal::UnknownApproval)?;
                let lands = !approval.rulings.is_empty() || approval.acceptance.is_some() || approval.output.is_some();
                match (lands, remedy) {
                    // A plan of only a return declaration lands nothing on the dispatch: the fork
                    // preparation the obligation checked is what backs it.
                    (false, None) => {}
                    (false, Some(_)) => return Err(TransitionRefusal::DanglingRemedy),
                    // The remedy records land exactly what the spent approval prepared.
                    (true, landed) => {
                        let expected = Remedy {
                            rulings: approval
                                .rulings
                                .iter()
                                .map(|given| (given.authority.clone(), given.covers.clone()))
                                .collect(),
                            plans: BTreeSet::from([approval.plan]),
                            reviewed: approval.rulings.iter().map(|given| given.reviewed.clone()).collect(),
                            acceptance: approval.acceptance.clone(),
                            output: approval.output.clone(),
                            evidence: (!approval.rulings.is_empty()
                                || matches!(approval.output, Some(crate::plan::OutputRemedy::Sanitize(_))))
                            .then(|| evidence.clone()),
                        };
                        if landed.is_none_or(|landed| landed != expected) {
                            return Err(TransitionRefusal::UnbackedApproval);
                        }
                    }
                }
                Ok(())
            }
            // Every opening stands on a release a decision record made. Nothing opens a dispatch
            // on its own account: a hop stages a derivation and opens nothing.
            Obligation::Free => Err(TransitionRefusal::UnbackedDecision),
        }?;
        // The label the call receives restates the folded live label; what it proposes to
        // return was the releasing act's judgment.
        if receiving != &views.current_label() {
            return Err(TransitionRefusal::ForgedLabel);
        }
        Ok(())
    }

    /// One admitted value, read against the records it follows: the act that admits it, the
    /// dispatch or crossing it lands from, and the staged derivation or observation it restates.
    /// A label no earlier record carries is the record's: the admitting act derived it.
    fn value_admitted(
        &mut self,
        trajectory: &TrajectoryId,
        value: &crate::value::LabeledValue,
        provenance: &Provenance,
    ) -> Result<(), TransitionRefusal> {
        match provenance {
            // A session source's label was read from a log a replay does not read: it is trusted
            // log content, as a root fork's origin is. The floor is the engine's own.
            Provenance::Imported { source } => {
                if !self
                    .declared
                    .as_ref()
                    .is_some_and(|open| open.act == crate::basis::DecidedAct::Import(trajectory.clone()))
                {
                    return Err(TransitionRefusal::UndeclaredImport);
                }
                if self.projection.view(trajectory).has_ended(trajectory) {
                    return Err(TransitionRefusal::BranchEnded);
                }
                if !value.body.is_empty() {
                    return Err(TransitionRefusal::ImportedBody);
                }
                match source {
                    crate::value::ImportSource::Floor if value.label != crate::label::Label::bottom() => {
                        Err(TransitionRefusal::ForgedLabel)
                    }
                    crate::value::ImportSource::Floor | crate::value::ImportSource::Session { .. } => Ok(()),
                }
            }
            Provenance::ProviderRun {
                tool, batch, position, ..
            } => {
                if self.engine.registry().provider_run_annotation(tool).is_none() {
                    return Err(TransitionRefusal::NotProviderRun(tool.as_str().to_string()));
                }
                let views = self.projection.view(trajectory);
                if !self
                    .declared
                    .as_ref()
                    .is_some_and(|open| open.act == crate::basis::DecidedAct::Proposals(batch.clone()))
                {
                    return Err(TransitionRefusal::UndeclaredAdmission);
                }
                if views.has_ended(trajectory) {
                    return Err(TransitionRefusal::BranchEnded);
                }
                if views.decided_batch(batch).is_some() {
                    return Err(TransitionRefusal::AdmissionAfterDecision);
                }
                let mut admitted = views.provider_admissions(batch);
                if *position as usize != admitted.len() {
                    return Err(TransitionRefusal::WrongAdmissionPosition);
                }
                if *position > 0 && self.admitting.as_ref() != Some(batch) {
                    return Err(TransitionRefusal::SplitAdmission);
                }
                if admitted.next().is_some_and(|(first, ..)| first != trajectory) {
                    return Err(TransitionRefusal::ForeignAdmission);
                }
                self.admitting = Some(batch.clone());
                Ok(())
            }
            Provenance::ToolResult { dispatch } => {
                if dispatch.trajectory() != trajectory {
                    return Err(TransitionRefusal::ForeignDispatch);
                }
                self.projection
                    .dispatch_call_of(dispatch)
                    .ok_or(TransitionRefusal::UnknownDispatch)?;
                let views = self.projection.view(trajectory);
                // Admission lands with the close, and only a success admits anything.
                if !views.closed_successfully(dispatch) && !views.failed_with_body(dispatch) {
                    return Err(TransitionRefusal::DispatchNotOpen);
                }
                if self.projection.admitted_result(dispatch) {
                    return Err(TransitionRefusal::RepeatAdmission);
                }
                // A withheld result admits nothing, whatever a sanitizer derived from it.
                if views.withholds_output(dispatch) {
                    return Err(TransitionRefusal::ForgedLabel);
                }
                match self.derived.remove(dispatch) {
                    Some(candidate) if value != &candidate => Err(TransitionRefusal::ForgedLabel),
                    Some(_) => Ok(()),
                    None => match views.candidate(&crate::basis::SubjectKey::ConfinedResult(dispatch.clone())) {
                        Some(DerivedCandidate::Result {
                            value: candidate,
                            residual,
                            ..
                        }) => {
                            if value != candidate {
                                return Err(TransitionRefusal::ForgedLabel);
                            }
                            if self.candidate_accepted.remove(dispatch).as_ref() != residual.as_ref() {
                                return Err(TransitionRefusal::AcceptanceMismatch);
                            }
                            Ok(())
                        }
                        Some(DerivedCandidate::Call { .. } | DerivedCandidate::Return { .. }) => {
                            Err(TransitionRefusal::ForgedLabel)
                        }
                        None => {
                            // A bound sanitizer's result enters only through its derivation.
                            if views.bound_sanitizer(dispatch).is_some() {
                                return Err(TransitionRefusal::ForgedLabel);
                            }
                            let digest = value.body.digest();
                            if views.failed_with_body(dispatch) {
                                if views.failure_body_digest(dispatch) != Some(digest) {
                                    return Err(TransitionRefusal::ForgedLabel);
                                }
                            } else {
                                self.observed_as(trajectory, dispatch, &digest)?;
                            }
                            views
                                .receiving_bound(dispatch)
                                .ok_or(TransitionRefusal::UnknownDispatch)?;
                            Ok(())
                        }
                    },
                }
            }
            Provenance::ChildReturn { child, id } => {
                let views = self.projection.view(trajectory);
                if views.parent_of(child) != Some(trajectory) {
                    return Err(TransitionRefusal::ForeignTrajectory);
                }
                let crossed = views.child_return(id).ok_or(TransitionRefusal::UnknownReturn)?;
                if id.child() != child || crossed != value {
                    return Err(TransitionRefusal::ForgedLabel);
                }
                let crossing = self.crossed.get_mut(id).ok_or(TransitionRefusal::UnknownReturn)?;
                // One crossing, one admission — and never after the merge that consumed it.
                if *crossing != Crossing::Recorded {
                    return Err(TransitionRefusal::RepeatAdmission);
                }
                *crossing = Crossing::Admitted;
                Ok(())
            }
        }
    }

    /// One crossing, read against the fork's recorded return policy: an accepted deferred return
    /// crosses the value its stop froze; a raw crossing carries the child's fold; a sanitized one
    /// names the sanitizer its fork bound, and a named sanitizer's crossing is exactly the
    /// derivation the log staged for it. Whether the value may cross, and the label an attested
    /// body carries, were the crossing act's to judge.
    fn child_return(
        &mut self,
        child: &TrajectoryId,
        id: &ChildReturnId,
        value: &crate::value::LabeledValue,
        derivation: &ReturnDerivation,
    ) -> Result<(), TransitionRefusal> {
        // An accepted deferred return crosses the value its stop froze, whose label that stop
        // already derived: the child has ended, and nothing is read again.
        if let Some(frozen) = self.accepted.remove(id) {
            if id.child() != child || &frozen != value || *derivation != ReturnDerivation::Raw {
                return Err(TransitionRefusal::ReturnRecordMismatch);
            }
            return Ok(());
        }
        let parent = self
            .projection
            .view(child)
            .parent_of(child)
            .ok_or(TransitionRefusal::NotForked)?
            .clone();
        let views = self.projection.view(&parent);
        let policy = match standing_return(&views, child, id)?.clone() {
            ReturnPolicy::Void => return Err(TransitionRefusal::ReturnVoid),
            ReturnPolicy::Deferred => {
                if *derivation != ReturnDerivation::Raw {
                    return Err(TransitionRefusal::ReturnRecordMismatch);
                }
                if value.label != views.branch_label(child) {
                    return Err(TransitionRefusal::ForgedLabel);
                }
                return Ok(());
            }
            ReturnPolicy::Crossing(policy) => policy,
        };
        match (&policy.sanitizer, derivation) {
            (None, ReturnDerivation::Raw) => {
                if value.label != views.branch_label(child) {
                    return Err(TransitionRefusal::ForgedLabel);
                }
                Ok(())
            }
            (
                Some(sanitizer),
                ReturnDerivation::Sanitized {
                    sanitizer: named,
                    raw_digest,
                },
            ) => {
                if sanitizer.name() != *named {
                    return Err(TransitionRefusal::ReturnRecordMismatch);
                }
                if self.engine.registry().sanitizer(named).is_none() {
                    return Err(TransitionRefusal::UnknownSanitizer(named.as_str().to_string()));
                }
                match sanitizer {
                    ReturnSanitizer::Attest(_) => Ok(()),
                    // The staging act derived the label; the crossing carries that derivation.
                    ReturnSanitizer::Named(_) => match views.candidate(&crate::basis::SubjectKey::Return(id.clone())) {
                        Some(DerivedCandidate::Return { source, value: staged })
                            if staged == value && source == raw_digest =>
                        {
                            Ok(())
                        }
                        _ => Err(TransitionRefusal::ReturnRecordMismatch),
                    },
                }
            }
            _ => Err(TransitionRefusal::ReturnRecordMismatch),
        }
    }

    /// A deferral, read against the fork's recorded policy: the child is live under a deferred
    /// return, and the value carries its fold.
    fn return_deferred(
        &self,
        child: &TrajectoryId,
        id: &ChildReturnId,
        value: &crate::value::LabeledValue,
    ) -> Result<(), TransitionRefusal> {
        let parent = self
            .projection
            .view(child)
            .parent_of(child)
            .ok_or(TransitionRefusal::NotForked)?
            .clone();
        let views = self.projection.view(&parent);
        match standing_return(&views, child, id)? {
            ReturnPolicy::Deferred => {}
            ReturnPolicy::Void => return Err(TransitionRefusal::ReturnVoid),
            ReturnPolicy::Crossing(_) => return Err(TransitionRefusal::ReturnNotDeferred),
        }
        if value.label != views.branch_label(child) {
            return Err(TransitionRefusal::ForgedLabel);
        }
        Ok(())
    }

    /// The value a pending deferred return froze, for the parent that owns it.
    fn pending_deferral(
        &self,
        parent: &TrajectoryId,
        id: &ChildReturnId,
    ) -> Result<crate::value::LabeledValue, TransitionRefusal> {
        let views = self.projection.view(parent);
        if views.parent_of(id.child()) != Some(parent) {
            return Err(TransitionRefusal::ForeignTrajectory);
        }
        views
            .deferral(id)
            .and_then(crate::projection::Deferral::pending)
            .ok_or(TransitionRefusal::NoDeferredReturn)
    }

    /// An acceptance records exactly the narrowing the frozen value causes at the parent's
    /// label now.
    fn return_accepted(
        &self,
        parent: &TrajectoryId,
        id: &ChildReturnId,
        narrowing: &crate::check::Narrowing,
    ) -> Result<crate::value::LabeledValue, TransitionRefusal> {
        let frozen = self.pending_deferral(parent, id)?;
        let standing = self.projection.view(parent).branch_label(parent);
        if narrowing.from != standing || narrowing.to != standing.combine(&frozen.label) {
            return Err(TransitionRefusal::AcceptanceMismatch);
        }
        Ok(frozen)
    }

    fn boundary(&mut self, trajectory: &TrajectoryId, kind: &BoundaryKind) -> Result<(), TransitionRefusal> {
        match kind {
            BoundaryKind::Merge { child_return } => {
                let views = self.projection.view(trajectory);
                views
                    .child_return(child_return)
                    .ok_or(TransitionRefusal::UnknownReturn)?;
                if views.parent_of(child_return.child()) != Some(trajectory) {
                    return Err(TransitionRefusal::ForeignTrajectory);
                }
                let crossing = self
                    .crossed
                    .get_mut(child_return)
                    .ok_or(TransitionRefusal::UnknownReturn)?;
                // The parent folds the crossing before it punctuates the merge.
                if *crossing != Crossing::Admitted {
                    return Err(TransitionRefusal::RepeatAdmission);
                }
                *crossing = Crossing::Merged;
                Ok(())
            }
            BoundaryKind::VoidReturn => {
                let views = self.projection.view(trajectory);
                let parent = views.parent_of(trajectory).ok_or(TransitionRefusal::NotForked)?;
                if self.projection.view(parent).has_ended(trajectory) {
                    return Err(TransitionRefusal::BranchEnded);
                }
                Ok(())
            }
            // The seed is the parent's label as it stands: the record claims no other inflow.
            BoundaryKind::Resume { seed } => {
                let views = self.projection.view(trajectory);
                let parent = views.parent_of(trajectory).ok_or(TransitionRefusal::NotForked)?;
                let parent = self.projection.view(parent);
                if parent.has_ended(trajectory) {
                    return Err(TransitionRefusal::BranchEnded);
                }
                if seed != &parent.current_label() {
                    return Err(TransitionRefusal::ForgedLabel);
                }
                Ok(())
            }
        }
    }

    fn observed_as(
        &self,
        trajectory: &TrajectoryId,
        dispatch: &DispatchId,
        raw_digest: &RawResultDigest,
    ) -> Result<(), TransitionRefusal> {
        match self.projection.view(trajectory).observed_result(dispatch) {
            None => Ok(()),
            Some(crate::fact::ObservedResult::Available(observed)) if observed == raw_digest => Ok(()),
            Some(_) => Err(TransitionRefusal::ObservationMismatch),
        }
    }

    /// What a dispatch's release pinned: the records of its outcome read against it, never
    /// against the policy deciding now.
    fn pinned_release<'s>(
        &'s self,
        trajectory: &'s TrajectoryId,
        dispatch: &DispatchId,
    ) -> Result<&'s crate::projection::PinnedRelease, TransitionRefusal> {
        if dispatch.trajectory() != trajectory {
            return Err(TransitionRefusal::ForeignDispatch);
        }
        self.projection
            .view(trajectory)
            .pinned_release(dispatch)
            .ok_or(TransitionRefusal::UnknownDispatch)
    }

    fn open_pinned_release<'s>(
        &'s self,
        trajectory: &'s TrajectoryId,
        dispatch: &DispatchId,
    ) -> Result<&'s crate::projection::PinnedRelease, TransitionRefusal> {
        let release = self.pinned_release(trajectory, dispatch)?;
        if !self.projection.view(trajectory).is_open(dispatch) {
            return Err(TransitionRefusal::DispatchNotOpen);
        }
        Ok(release)
    }

    /// One staged derivation, read against the records it continues: the sanitizer is the one the
    /// dispatch bound or the taken hop offer names, it reads the bytes its predecessor holds, and
    /// its lineage extends the one that ran. The derived label is the record's: the staging act
    /// derived it.
    fn candidate_derived(
        &mut self,
        trajectory: &TrajectoryId,
        subject: &crate::basis::SubjectKey,
        sanitizer: &SanitizerName,
        derived: &DerivedCandidate,
        lineage: &SanitizerLineage,
    ) -> Result<(), TransitionRefusal> {
        if self.engine.registry().sanitizer(sanitizer).is_none() {
            return Err(TransitionRefusal::UnknownSanitizer(sanitizer.as_str().to_string()));
        }
        let (dispatch, source, from, value, residual) = match derived {
            DerivedCandidate::Call { source, from, call, .. } => {
                return self.substitution(trajectory, subject, sanitizer, source, from, call, lineage);
            }
            DerivedCandidate::Result {
                dispatch,
                source,
                from,
                value,
                residual,
            } => (dispatch, source, from, value, residual),
            DerivedCandidate::Return { .. } => return self.return_derived(trajectory, subject, sanitizer, lineage),
        };
        // The subject a confined candidate advances is its own dispatch's, never another's.
        if subject != &crate::basis::SubjectKey::ConfinedResult(dispatch.clone()) {
            return Err(TransitionRefusal::ForgedLabel);
        }
        self.pinned_release(trajectory, dispatch)?;
        self.deriving(trajectory, dispatch, residual.is_none())?;
        let views = self.projection.view(trajectory);
        views
            .receiving_bound(dispatch)
            .ok_or(TransitionRefusal::UnknownDispatch)?;
        let predecessor = match from {
            ConfinedFrom::Bound => {
                if views.bound_sanitizer(dispatch) != Some(sanitizer)
                    || views.candidate(subject).is_some()
                    || lineage.names() != [sanitizer.clone()]
                {
                    return Err(TransitionRefusal::SanitizerUnapplicable);
                }
                None
            }
            ConfinedFrom::Offer(offer) => {
                hop_offer(&views, offer, sanitizer, subject)?;
                let Some(DerivedCandidate::Result { value: predecessor, .. }) = views.candidate(subject) else {
                    return Err(TransitionRefusal::UnknownOffer);
                };
                extends_lineage(&views, subject, sanitizer, lineage)?;
                Some(predecessor)
            }
        };
        // The bytes this hop read are the predecessor's, whichever it was.
        match predecessor {
            None => self.observed_as(trajectory, dispatch, source)?,
            Some(body) if source == &body.body.digest() => {}
            Some(_) => return Err(TransitionRefusal::ObservationMismatch),
        }
        if residual.is_none() {
            self.derived.insert(dispatch.clone(), value.clone());
        }
        Ok(())
    }

    /// One staged return derivation: the fork's named sanitizer, applied once, before any
    /// crossing of this occurrence. The source digest is the record's own claim over bytes the log
    /// deliberately never stores.
    fn return_derived(
        &mut self,
        trajectory: &TrajectoryId,
        subject: &crate::basis::SubjectKey,
        sanitizer: &SanitizerName,
        lineage: &SanitizerLineage,
    ) -> Result<(), TransitionRefusal> {
        let crate::basis::SubjectKey::Return(id) = subject else {
            return Err(TransitionRefusal::ForgedLabel);
        };
        let child = id.child();
        let views = self.projection.view(trajectory);
        // The candidate is the parent's, like the crossing it stages.
        if views.parent_of(child) != Some(trajectory) {
            return Err(TransitionRefusal::ForeignTrajectory);
        }
        let policy = standing_return(&views, child, id)?;
        match policy.crossing().and_then(|crossing| crossing.sanitizer.as_ref()) {
            Some(ReturnSanitizer::Named(bound)) if bound == sanitizer => {}
            _ => return Err(TransitionRefusal::SanitizerUnapplicable),
        }
        if views.candidate(subject).is_some() || lineage.names() != [sanitizer.clone()] {
            return Err(TransitionRefusal::SanitizerUnapplicable);
        }
        Ok(())
    }

    /// One staged rewrite of a blocked call: the taken hop offer's sanitizer, reading the bytes
    /// the harness would have dispatched, rewriting the arguments of the same tool.
    #[allow(clippy::too_many_arguments)]
    fn substitution(
        &mut self,
        trajectory: &TrajectoryId,
        subject: &crate::basis::SubjectKey,
        sanitizer: &SanitizerName,
        source: &RawResultDigest,
        from: &crate::value::OfferId,
        call: &ResolvedCall,
        lineage: &SanitizerLineage,
    ) -> Result<(), TransitionRefusal> {
        if !matches!(subject, crate::basis::SubjectKey::Call { .. }) {
            return Err(TransitionRefusal::ForgedLabel);
        }
        let views = self.projection.view(trajectory);
        let recorded = hop_offer(&views, from, sanitizer, subject)?;
        let predecessor = views.standing_call(subject).ok_or(TransitionRefusal::UnbackedOffer)?;
        if predecessor.digest() != recorded.call {
            return Err(TransitionRefusal::UnbackedOffer);
        }
        if source != &RawResultDigest::of(predecessor.canonical_arguments().canonical_bytes()) {
            return Err(TransitionRefusal::ObservationMismatch);
        }
        extends_lineage(&views, subject, sanitizer, lineage)?;
        // A sanitizer rewrites arguments; the tool is never replaced.
        if call.tool() != predecessor.tool() {
            return Err(TransitionRefusal::ForgedLabel);
        }
        Ok(())
    }

    fn deriving(
        &self,
        trajectory: &TrajectoryId,
        dispatch: &DispatchId,
        settles: bool,
    ) -> Result<(), TransitionRefusal> {
        let views = self.projection.view(trajectory);
        if self.projection.admitted_result(dispatch) || self.derived.contains_key(dispatch) {
            return Err(TransitionRefusal::RepeatAdmission);
        }
        let confined = views.is_succeeded(dispatch);
        let admissible = match settles {
            true => confined || views.closed_successfully(dispatch),
            false => confined,
        };
        match admissible {
            true => Ok(()),
            false => Err(TransitionRefusal::DispatchNotOpen),
        }
    }

    fn candidate_accepted(
        &mut self,
        trajectory: &TrajectoryId,
        subject: &crate::basis::SubjectKey,
        offer: &crate::value::OfferId,
        narrowing: &Narrowing,
    ) -> Result<(), TransitionRefusal> {
        let crate::basis::SubjectKey::ConfinedResult(dispatch) = subject else {
            return Err(TransitionRefusal::ForgedLabel);
        };
        self.pinned_release(trajectory, dispatch)?;
        let views = self.projection.view(trajectory);
        let recorded = taken_offer(&views, offer)?;
        if &recorded.subject != subject || recorded.plan.narrowing() != Some(narrowing) {
            return Err(TransitionRefusal::UnbackedOffer);
        }
        let Some(DerivedCandidate::Result {
            residual: Some(owed), ..
        }) = views.candidate(subject)
        else {
            return Err(TransitionRefusal::AcceptanceMismatch);
        };
        if owed != narrowing || self.candidate_accepted.contains_key(dispatch) {
            return Err(TransitionRefusal::AcceptanceMismatch);
        }
        self.candidate_accepted.insert(dispatch.clone(), narrowing.clone());
        Ok(())
    }

    fn pending_dispatch(&self, trajectory: &TrajectoryId, dispatch: &DispatchId) -> Result<(), TransitionRefusal> {
        if dispatch.trajectory() != trajectory {
            return Err(TransitionRefusal::ForeignDispatch);
        }
        if self.projection.view(trajectory).dispatch_tool(dispatch).is_some() {
            return Err(TransitionRefusal::DanglingRemedy);
        }
        Ok(())
    }
}

fn ending_offer<'v>(
    views: &'v Views<'_>,
    trajectory: &TrajectoryId,
    offer: &crate::value::OfferId,
) -> Result<&'v crate::projection::RecordedOffer, TransitionRefusal> {
    let recorded = views.offer(offer).ok_or(TransitionRefusal::UnknownOffer)?;
    if recorded.trajectory != *trajectory {
        return Err(TransitionRefusal::ForeignOffer);
    }
    if recorded.end.is_some() {
        return Err(TransitionRefusal::OfferEnded);
    }
    Ok(recorded)
}

/// The subject an opened offer stands on is one its surfacing act could block: a call of that
/// act's batch, or of an offer's continuation, or a confined result its outcome staged with a
/// residual still owed.
fn offer_subject(
    views: &Views<'_>,
    trajectory: &TrajectoryId,
    act: &crate::basis::DecidedAct,
    call: &crate::value::CanonicalDigest,
    subject: &crate::basis::SubjectKey,
) -> Result<(), TransitionRefusal> {
    use crate::basis::{DecidedAct, SubjectKey};
    match subject {
        SubjectKey::Call {
            trajectory: subject_trajectory,
            batch,
            ..
        } => {
            if subject_trajectory != trajectory {
                return Err(TransitionRefusal::ForeignOffer);
            }
            match act {
                DecidedAct::Proposals(decided) if decided == batch => {}
                DecidedAct::Offer(_) => {}
                _ => return Err(TransitionRefusal::ForeignOffer),
            }
            match views.standing_call(subject) {
                Some(candidate) if candidate.digest() == *call => Ok(()),
                _ => Err(TransitionRefusal::UnbackedOffer),
            }
        }
        SubjectKey::ConfinedResult(dispatch) => {
            if dispatch.trajectory() != trajectory || dispatch.digest() != call {
                return Err(TransitionRefusal::ForeignOffer);
            }
            match act {
                DecidedAct::Outcome(decided) if decided == dispatch => {}
                DecidedAct::Offer(_) => {}
                _ => return Err(TransitionRefusal::ForeignOffer),
            }
            views
                .receiving_bound(dispatch)
                .ok_or(TransitionRefusal::UnknownDispatch)?;
            match views.candidate(subject) {
                Some(DerivedCandidate::Result { residual: Some(_), .. }) => Ok(()),
                _ => Err(TransitionRefusal::UnbackedOffer),
            }
        }
        // A child return is never planned: it crosses at the child's stop, is refused there, or is
        // frozen there for the parent's settlement, which no offer carries.
        SubjectKey::Return(_) | SubjectKey::Approval(_) => Err(TransitionRefusal::ForeignOffer),
    }
}

fn taken_offer<'v>(
    views: &'v Views<'_>,
    offer: &crate::value::OfferId,
) -> Result<&'v crate::projection::RecordedOffer, TransitionRefusal> {
    let recorded = views.offer(offer).ok_or(TransitionRefusal::UnknownOffer)?;
    if recorded.end != Some(crate::projection::OfferEnd::Accepted) {
        return Err(TransitionRefusal::OfferEnded);
    }
    Ok(recorded)
}

/// The offer an accepted hop record names: taken, planned as this sanitizer's hop, and standing
/// on this record's subject.
fn hop_offer<'v>(
    views: &'v Views<'_>,
    offer: &crate::value::OfferId,
    sanitizer: &SanitizerName,
    subject: &crate::basis::SubjectKey,
) -> Result<&'v crate::projection::RecordedOffer, TransitionRefusal> {
    let recorded = taken_offer(views, offer)?;
    if recorded.plan.hop() != Some(sanitizer) || &recorded.subject != subject {
        return Err(TransitionRefusal::UnbackedOffer);
    }
    Ok(recorded)
}

/// One name per lineage, and the chain a record claims is the chain that ran.
fn extends_lineage(
    views: &Views<'_>,
    subject: &crate::basis::SubjectKey,
    sanitizer: &SanitizerName,
    lineage: &SanitizerLineage,
) -> Result<(), TransitionRefusal> {
    match views.lineage(subject).extend(sanitizer.clone()) {
        Some(expected) if &expected == lineage => Ok(()),
        _ => Err(TransitionRefusal::SanitizerUnapplicable),
    }
}

/// The return policy of a live child's next return occurrence, which `id` must name.
fn standing_return<'v>(
    views: &'v Views<'_>,
    child: &TrajectoryId,
    id: &ChildReturnId,
) -> Result<&'v ReturnPolicy, TransitionRefusal> {
    if views.has_ended(child) {
        return Err(TransitionRefusal::BranchEnded);
    }
    if id.child() != child || id.occurrence() != views.returns_by(child) {
        return Err(TransitionRefusal::WrongReturnIdentity);
    }
    views.return_policy_of(child).ok_or(TransitionRefusal::NotForked)
}

fn confines(sequence: &Sequence<'_>, offer: &crate::value::OfferId, dispatch: &DispatchId) -> bool {
    sequence
        .projection
        .view(dispatch.trajectory())
        .offer(offer)
        .is_some_and(|recorded| recorded.subject == crate::basis::SubjectKey::ConfinedResult(dispatch.clone()))
}

fn belongs_to(sequence: &Sequence<'_>, act: &crate::basis::DecidedAct, fact: &Fact) -> bool {
    use crate::basis::DecidedAct;
    match (act, fact) {
        (DecidedAct::Proposals(act), Fact::ProposalBatchDecided { batch, .. }) => batch == act,
        // An offer names the act that surfaced its stage, so membership is what the record says.
        (act, Fact::OfferOpened { act: surfaced, .. }) => surfaced == act,
        (
            DecidedAct::Proposals(act),
            Fact::ValueAdmitted {
                provenance: crate::value::Provenance::ProviderRun { batch, .. },
                ..
            },
        ) => batch == act,
        (
            DecidedAct::Proposals(_),
            Fact::DispatchOpened { .. }
            | Fact::ForkPrepared {
                fork: ForkId::Spawn(_), ..
            }
            | Fact::CallApprovalConsumed { .. }
            | Fact::CandidateConsumed { .. },
        ) => true,
        (
            DecidedAct::Outcome(act),
            Fact::DispatchSucceeded { dispatch, .. } | Fact::DispatchClosed { dispatch, .. },
        ) => dispatch == act,
        // A confined hop belongs to the act that reported the outcome it derives from.
        (
            DecidedAct::Outcome(act),
            Fact::CandidateDerived {
                derived: DerivedCandidate::Result { dispatch, .. },
                ..
            },
        ) => dispatch == act,
        (
            DecidedAct::Outcome(act),
            Fact::ValueAdmitted {
                provenance: crate::value::Provenance::ToolResult { dispatch },
                ..
            },
        ) => dispatch == act,
        (DecidedAct::ChildReturn(act), Fact::ChildReturn { id, .. } | Fact::ReturnDeferred { id, .. }) => id == act,
        (
            DecidedAct::Settlement(act),
            Fact::ReturnAccepted { id, .. }
            | Fact::ReturnDiscarded { id, .. }
            | Fact::ChildReturn { id, .. }
            | Fact::ValueAdmitted {
                provenance: crate::value::Provenance::ChildReturn { id, .. },
                ..
            },
        ) => id == act,
        (
            DecidedAct::Settlement(act),
            Fact::Boundary {
                kind: BoundaryKind::Merge { child_return },
                ..
            },
        ) => child_return == act,
        (
            DecidedAct::ChildReturn(act),
            Fact::ValueAdmitted {
                provenance: crate::value::Provenance::ChildReturn { id, .. },
                ..
            },
        ) => id == act,
        (
            DecidedAct::ChildReturn(_),
            Fact::Boundary {
                kind: BoundaryKind::Merge { .. } | BoundaryKind::VoidReturn,
                ..
            },
        ) => true,
        (
            DecidedAct::ChildReturn(act),
            Fact::CandidateDerived {
                subject: crate::basis::SubjectKey::Return(id),
                ..
            },
        ) => id == act,
        (DecidedAct::Binding(act), Fact::ForkOpened { fork, .. }) => fork == act,
        (
            DecidedAct::Binding(act),
            Fact::ForkPrepared {
                fork: fork @ ForkId::Member { .. },
                ..
            },
        ) => fork == act,
        (
            DecidedAct::Binding(act),
            Fact::Boundary {
                trajectory,
                kind: BoundaryKind::Resume { .. },
            },
        ) => sequence.projection.view(trajectory).fork_of(trajectory) == Some(act),
        (DecidedAct::Offer(act), Fact::OfferAccepted { offer, .. }) => offer == act,
        // A hop's successor names the offer it was derived under, at any point.
        (
            DecidedAct::Offer(act),
            Fact::CandidateDerived {
                derived:
                    DerivedCandidate::Result {
                        from: ConfinedFrom::Offer(offer),
                        ..
                    }
                    | DerivedCandidate::Call { from: offer, .. },
                ..
            },
        ) => offer == act,
        (
            DecidedAct::Offer(act),
            Fact::DispatchClosed { dispatch, .. }
            | Fact::ValueAdmitted {
                provenance: crate::value::Provenance::ToolResult { dispatch },
                ..
            },
        ) => confines(sequence, act, dispatch),
        (DecidedAct::Offer(_), Fact::Denial { .. }) => true,
        (
            DecidedAct::Import(act),
            Fact::ValueAdmitted {
                trajectory,
                provenance: crate::value::Provenance::Imported { .. },
                ..
            },
        ) => trajectory == act,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{LabelRequirements, Requires, ToolAnnotation};
    use crate::label::{Audience, ReaderId, Trust};
    use crate::value::{LabeledValue, OfferNonce, ToolName, ValueBody, ValueId};

    fn traj() -> TrajectoryId {
        TrajectoryId::new("t")
    }

    fn note_tool() -> ToolAnnotation {
        ToolAnnotation {
            description: Some("A test tool.".to_string()),
            name: ToolName::new("note"),
            tags: vec![],
            delta: crate::contract::Delta::NONE,
            forwards: crate::contract::Delta::NONE,
            parameters: crate::params::ToolParameters::open(),
            emits: EffectSet::default(),
            requires: Requires {
                label: LabelRequirements {
                    trust_floor: Some(Trust::new(1)),
                    audience: vec![],
                },
                ..Requires::default()
            },
        }
    }

    fn engine() -> Engine {
        engine_over(&["suspicious", "trusted"])
    }

    /// The test policy over the trust chain `ranks`, lowest first.
    fn engine_over(ranks: &[&str]) -> Engine {
        let config = crate::registry::RegistryConfig {
            recorders: Default::default(),
            trust_chain: crate::registry::TrustChain::new(ranks.iter().map(|rank| rank.to_string()).collect()),
            tools: vec![crate::contract::ToolDeclaration::Declared(note_tool())],
            annotators: vec![],
            authorities: vec![],
            sanitizers: vec![],
            audience: crate::audience::AudienceConfig::default(),
        };
        let profile = crate::profile::covering_declaration(&config);
        Engine::open(crate::profile::DeploymentPolicy {
            registry: config,
            planner_cap: crate::registry::PlannerCap::default(),
            profile,
        })
        .expect("the test policy opens")
        .at(line(), PolicyRevision::FIRST)
    }

    fn starting() -> Label {
        Label::new(Trust::new(1), Audience::public())
    }

    fn line() -> crate::profile::DeploymentName {
        crate::profile::DeploymentName::new("default")
    }

    fn opening(engine: &Engine, family: &TrajectoryId) -> Fact {
        engine
            .open_trajectory(
                family,
                crate::profile::PolicyFileKey::of(b"policy"),
                None,
                Default::default(),
            )
            .expect("the opening validates against the empty log")
            .into_unsealed()
            .remove(0)
    }

    /// One `note` call proposed on `view`'s family and decided by `engine`.
    fn noted(engine: &Engine, view: &EngineView, id: &str) -> EngineDecision {
        let call = engine
            .resolve_call(ToolName::new("note"), b"{}")
            .expect("the call resolves");
        engine
            .handle(
                view,
                EngineEvent::Proposals(ProposalBatch {
                    occurrence: None,
                    id: ProposalBatchId::new(id),
                    trajectory: view.family().clone(),
                    provider_results: Vec::new(),
                    proposals: vec![ProposedCall {
                        tool: call.tool().clone(),
                        arguments: call.canonical_arguments().canonical_bytes().to_vec(),
                        annotation: None,
                    }],
                    spawn: None,
                    offer_nonce: nonce(),
                    evidence: Vec::new(),
                    audience: crate::audience::AudienceEvidence::default(),
                }),
            )
            .expect("the batch decides")
    }

    fn nonce() -> OfferNonce {
        OfferNonce::new([7u8; 32])
    }

    #[test]
    fn advancing_a_view_matches_rebuilding_it_from_the_records() {
        let engine = engine();
        let first = vec![opening(&engine, &traj())];
        let mut held = engine.view(&traj(), first.clone(), 1).expect("the log validates");

        let call = engine
            .resolve_call(ToolName::new("note"), b"{}")
            .expect("the call resolves");
        let decision = engine
            .handle(
                &held,
                EngineEvent::Proposals(ProposalBatch {
                    occurrence: None,
                    id: ProposalBatchId::new("b1"),
                    trajectory: traj(),
                    provider_results: Vec::new(),
                    proposals: vec![ProposedCall {
                        tool: call.tool().clone(),
                        arguments: call.canonical_arguments().canonical_bytes().to_vec(),
                        annotation: None,
                    }],
                    spawn: None,
                    offer_nonce: nonce(),
                    evidence: Vec::new(),
                    audience: crate::audience::AudienceEvidence::default(),
                }),
            )
            .expect("the batch decides");
        let dispatch = match &decision.follow_up {
            FollowUp::Proposals { released, .. } => released[0].dispatch.clone(),
            other => panic!("expected a release, got {other:?}"),
        };
        let released = decision.append.expect("a release appends");
        held.advance(&released).unwrap();
        let closed = engine
            .handle(
                &held,
                EngineEvent::Outcome(ToolReport {
                    dispatch: dispatch.clone(),
                    outcome: ToolOutcome::Success {
                        body: OutcomeBody::Available(ValueBody::new("the note")),
                    },
                    evidence: Vec::new(),
                    offer_nonce: nonce(),
                    audience: crate::audience::AudienceEvidence::default(),
                }),
            )
            .expect("the outcome closes the dispatch")
            .append
            .expect("the close appends");
        held.advance(&closed).unwrap();

        let whole = [first, released.facts().to_vec(), closed.facts().to_vec()].concat();
        let rebuilt = engine.view(&traj(), whole, 3).expect("the log validates");

        assert_eq!(held.position(), rebuilt.position());
        assert_eq!(held.projection(), rebuilt.projection());
        let family = traj();
        let views = held.projection().view(&family);
        assert!(!views.is_open(&dispatch));
        assert!(matches!(
            views.value_provenance(ValueId::new(0)),
            Some(Provenance::ToolResult { dispatch: produced }) if produced == &dispatch
        ));
        assert_eq!(views.current_label(), starting());

        assert_eq!(held.advance(&closed), Err(ViewMismatch::Stale { view: 3, batch: 2 }));
    }

    #[test]
    fn pinned_held_changes_batch_authorization() {
        let engine = engine();
        let first = vec![opening(&engine, &traj())];
        let call = engine.resolve_call(ToolName::new("note"), b"{}").unwrap();
        let proposal = ProposedCall {
            tool: call.tool().clone(),
            arguments: call.canonical_arguments().canonical_bytes().to_vec(),
            annotation: None,
        };
        let basis = crate::value::HeldMessage {
            id: "v1".into(),
            digest: "content".into(),
            label: Label::new(Trust::new(0), Audience::restricted([ReaderId::new("insider")])),
        };
        let event = EngineEvent::Proposals(ProposalBatch {
            occurrence: None,
            id: ProposalBatchId::new("file-read"),
            trajectory: traj(),
            provider_results: Vec::new(),
            proposals: vec![proposal],
            spawn: None,
            offer_nonce: nonce(),
            evidence: vec![Evidence::Held {
                position: 0,
                message: basis.clone(),
            }],
            audience: crate::audience::AudienceEvidence::default(),
        });
        let decision = engine
            .handle(&engine.view(&traj(), first.clone(), 1).unwrap(), event)
            .unwrap();
        assert!(matches!(
            &decision.follow_up,
            FollowUp::Proposals { released, blocked, .. } if released.is_empty() && blocked.len() == 1
        ));
    }

    #[test]
    fn a_view_takes_no_batch_from_another_family_or_an_earlier_revision() {
        let earlier = engine().at(line(), PolicyRevision::FIRST);
        let engine = engine().at(line(), PolicyRevision::new(2));
        let opened = earlier
            .view(&traj(), vec![opening(&earlier, &traj())], 1)
            .expect("the log validates");
        let other_family = TrajectoryId::new("other");
        let elsewhere = engine
            .view(&other_family, vec![opening(&engine, &other_family)], 1)
            .expect("the log validates");
        let foreign = noted(&engine, &elsewhere, "f").append.expect("a release appends");
        // The view stands at the later revision, as the engine deciding there reads it; a batch the
        // earlier revision decided at the same position is a regression.
        let mut view = opened.crossed_to(&engine).into_owned();
        assert_eq!(view.advance(&foreign), Err(ViewMismatch::ForeignFamily));

        let regressed = noted(&earlier, &opened, "r").append.expect("a release appends");
        assert_eq!(
            view.advance(&regressed),
            Err(ViewMismatch::RevisionRegressed {
                view: PolicyRevision::new(2),
                batch: PolicyRevision::FIRST,
            })
        );
        assert!(
            matches!(
                earlier.admit_batch(&mut view, vec![]),
                Err(BatchRefusal::View(ViewMismatch::RevisionRegressed { .. }))
            ),
            "an earlier revision admits nothing after a later one"
        );
    }

    /// A batch decided at a revision whose trust chain names other ranks carries the view's labels
    /// across by rank name: a rank the new chain keeps keeps its name wherever it now sits, and the
    /// view advanced batch by batch equals a replay that reads each batch under its own revision.
    #[test]
    fn a_later_revision_carries_trust_across_by_rank_name() {
        let first = engine_over(&["suspicious", "trusted"]).at(line(), PolicyRevision::FIRST);
        let second = engine_over(&["untrusted", "suspicious", "trusted"]).at(line(), PolicyRevision::new(2));
        let opened = vec![opening(&first, &traj())];
        let mut held = first.view(&traj(), opened.clone(), 1).expect("the log validates");
        let trust = |view: &EngineView| view.views(&traj()).expect("the root is opened").current_label().trust;
        assert_eq!(trust(&held), Trust::new(1), "trusted is the first chain's top");

        let later = noted(&second, &held, "later").append.expect("a release appends");
        assert_eq!(later.revision(), Some(PolicyRevision::new(2)));
        held.advance(&later).expect("a later revision follows an earlier one");
        assert_eq!(held.stamp(), Some(PolicyRevision::new(2)));
        assert_eq!(
            trust(&held),
            Trust::new(2),
            "trusted keeps its name in the second chain"
        );

        let batches = [
            crate::engine::StampedBatch {
                revision: Some(PolicyRevision::FIRST),
                facts: &opened,
            },
            crate::engine::StampedBatch {
                revision: Some(PolicyRevision::new(2)),
                facts: later.facts(),
            },
        ];
        let replayed = second.replay(&traj(), &batches, &[&first]).expect("the log replays");
        assert_eq!(replayed, held, "replay across revisions equals the advanced view");

        assert_eq!(
            second.replay(&traj(), &batches, &[]),
            Err(crate::engine::ReplayRefusal::PolicyUnavailable {
                position: 0,
                revision: PolicyRevision::FIRST,
            }),
            "a batch is judged under its own revision or not at all"
        );
        assert_eq!(
            first.replay(&traj(), &batches, &[]),
            Err(crate::engine::ReplayRefusal::NewerRevision {
                position: 1,
                engine: PolicyRevision::FIRST,
                batch: PolicyRevision::new(2),
            })
        );
        let reversed = [batches[1], batches[0]];
        assert!(matches!(
            second.replay(&traj(), &reversed, &[&first]),
            Err(crate::engine::ReplayRefusal::RevisionRegressed { .. } | crate::engine::ReplayRefusal::Transition(_))
        ));
        let regressed = [
            batches[0],
            batches[1],
            crate::engine::StampedBatch {
                revision: Some(PolicyRevision::FIRST),
                facts: &[],
            },
        ];
        assert_eq!(
            second.replay(&traj(), &regressed, &[&first]),
            Err(crate::engine::ReplayRefusal::RevisionRegressed {
                position: 2,
                before: PolicyRevision::new(2),
                batch: PolicyRevision::FIRST,
            })
        );
    }

    /// Only a batch of host observations alone carries no stamp: it decides nothing and leaves
    /// the stamp where it was, after a publish too. A batch that holds engine records and names
    /// no revision is refused, wherever it stands.
    #[test]
    fn only_a_batch_that_decides_nothing_replays_without_a_stamp() {
        let first = engine_noting(Some(noting(None)), 1);
        let second = engine_noting(Some(noting(None)), 2);
        let (released, _, release) = released_note(&first);
        let unstamped: Vec<Fact> = release
            .iter()
            .cloned()
            .map(|fact| match fact {
                Fact::BasisAdvanced {
                    trajectory,
                    act,
                    advance,
                    ..
                } => Fact::BasisAdvanced {
                    trajectory,
                    act,
                    advance,
                    revision: None,
                },
                other => other,
            })
            .collect();
        let opened = vec![opening(&first, &traj())];
        let batch = |revision: Option<u64>, facts| crate::engine::StampedBatch {
            revision: revision.map(PolicyRevision::new),
            facts,
        };

        assert_eq!(
            second.replay(&traj(), &[batch(Some(1), &opened), batch(None, &unstamped)], &[&first]),
            Err(crate::engine::ReplayRefusal::Unstamped { position: 1 }),
            "an unstamped decision is refused"
        );
        let replayed = second
            .replay(&traj(), &[batch(Some(1), &opened), batch(Some(1), &release)], &[&first])
            .expect("the same decision, stamped, replays under its revision");
        assert_eq!(
            replayed,
            *released.crossed_to(&second),
            "the decision is the first revision's, and the view stands at the deciding one"
        );
        assert_eq!(replayed.stamp(), Some(PolicyRevision::new(2)));

        let after_a_publish = second
            .replay(
                &traj(),
                &[batch(Some(1), &opened), batch(Some(2), &[]), batch(None, &[])],
                &[&first],
            )
            .expect("a host observation after a publish decides nothing");
        assert_eq!(after_a_publish.stamp(), Some(PolicyRevision::new(2)));
        assert_eq!(after_a_publish.position(), 3);

        assert_eq!(
            second.replay(
                &traj(),
                &[batch(Some(1), &opened), batch(Some(2), &[]), batch(None, &unstamped)],
                &[&first],
            ),
            Err(crate::engine::ReplayRefusal::Unstamped { position: 2 }),
            "an unstamped decision after a publish is refused too"
        );
    }

    /// The test policy over two ranks with `note` declared as `note`, at `revision`.
    fn engine_noting(note: Option<ToolAnnotation>, revision: u64) -> Engine {
        let config = crate::registry::RegistryConfig {
            recorders: Default::default(),
            trust_chain: crate::registry::TrustChain::new(vec!["suspicious".into(), "trusted".into()]),
            tools: note
                .into_iter()
                .map(crate::contract::ToolDeclaration::Declared)
                .collect(),
            annotators: vec![],
            authorities: vec![],
            sanitizers: vec![],
            audience: crate::audience::AudienceConfig::default(),
        };
        // The family starts suspicious, so a suspicious result narrows nothing and every
        // variant of `note` releases alike: only the result's label tells them apart.
        let profile = crate::profile::ProfileDeclaration {
            starting_label: Label::new(Trust::new(0), Audience::public()),
            ..crate::profile::covering_declaration(&config)
        };
        Engine::open(crate::profile::DeploymentPolicy {
            registry: config,
            planner_cap: crate::registry::PlannerCap::default(),
            profile,
        })
        .expect("the test policy opens")
        .at(line(), PolicyRevision::FIRST)
        .at(line(), PolicyRevision::new(revision))
    }

    /// Release one `note` call on a freshly opened family under `first`, and return the view
    /// after the release with the dispatch it opened and the batch that released it.
    fn released_note(first: &Engine) -> (EngineView, DispatchId, Vec<Fact>) {
        let mut held = first
            .view(&traj(), vec![opening(first, &traj())], 1)
            .expect("the log validates");
        let decision = noted(first, &held, "b1");
        let dispatch = match &decision.follow_up {
            FollowUp::Proposals { released, .. } => released[0].dispatch.clone(),
            other => panic!("expected a release, got {other:?}"),
        };
        let batch = decision.append.expect("a release appends");
        held.advance(&batch).unwrap();
        (held, dispatch, batch.facts().to_vec())
    }

    /// Report `dispatch`'s success under `judge`, and return the label its result was admitted at
    /// once the batch replays under the revision that decided it.
    fn admitted_under(judge: &Engine, earlier: &Engine, held: &EngineView, dispatch: &DispatchId) -> Label {
        let decision = judge
            .handle(
                held,
                EngineEvent::Outcome(ToolReport {
                    dispatch: dispatch.clone(),
                    outcome: ToolOutcome::Success {
                        body: OutcomeBody::Available(ValueBody::new("the note")),
                    },
                    evidence: Vec::new(),
                    offer_nonce: nonce(),
                    audience: crate::audience::AudienceEvidence::default(),
                }),
            )
            .expect("the outcome decides");
        let batch = decision.append.expect("the close appends");
        let replayed = judge
            .extend(
                held.clone(),
                &[crate::engine::StampedBatch {
                    revision: batch.revision(),
                    facts: batch.facts(),
                }],
                &[earlier],
            )
            .expect("the outcome replays under the revision that decided it");
        assert!(!replayed.projection().view(&traj()).is_open(dispatch));
        batch
            .facts()
            .iter()
            .find_map(|fact| match fact {
                Fact::ValueAdmitted { value, .. } => Some(value.label.clone()),
                _ => None,
            })
            .expect("a success admits its result")
    }

    /// `note` with the delta `trust` and no requirement of its own.
    fn noting(trust: Option<u8>) -> ToolAnnotation {
        ToolAnnotation {
            delta: crate::contract::Delta {
                trust: trust.map(Trust::new),
                audience: None,
            },
            requires: Requires::default(),
            ..note_tool()
        }
    }

    /// A result reported after a later revision dropped its tool is admitted under the terms its
    /// release pinned: the revision judging it has no declaration of the call, and the release's
    /// own terms are what the call ran under.
    #[test]
    fn a_result_after_its_tool_is_dropped_is_admitted_under_its_release_terms() {
        let first = engine_noting(Some(noting(Some(0))), 1);
        let (held, dispatch, _) = released_note(&first);
        let second = engine_noting(None, 2);
        assert_eq!(
            admitted_under(&second, &first, &held, &dispatch),
            Label::new(Trust::new(0), Audience::public()),
            "the release's delta labels the result"
        );
    }

    /// A result reported after a later revision redeclared its tool is labelled by the meet of the
    /// release's terms and the judging revision's: a revision can tighten what a running call
    /// returns, and never loosen what its release promised.
    #[test]
    fn a_result_after_a_revision_is_labelled_by_release_terms_met_with_the_heads() {
        // Released as trusted output; the next revision says the tool returns suspicious data.
        let first = engine_noting(Some(noting(None)), 1);
        let (held, dispatch, _) = released_note(&first);
        let tightened = engine_noting(Some(noting(Some(0))), 2);
        assert_eq!(
            admitted_under(&tightened, &first, &held, &dispatch),
            Label::new(Trust::new(0), Audience::public()),
            "the head tightens a running call's result"
        );

        // Released as suspicious output; the next revision forgets the restriction.
        let first = engine_noting(Some(noting(Some(0))), 1);
        let (held, dispatch, _) = released_note(&first);
        let loosened = engine_noting(Some(noting(None)), 2);
        assert_eq!(
            admitted_under(&loosened, &first, &held, &dispatch),
            Label::new(Trust::new(0), Audience::public()),
            "the head never loosens what the release pinned"
        );
    }

    /// What a released call forwards crosses with the rest of its release terms: forwarded at
    /// a rank the arriving chain drops, the call publishes at the lowest rank, never at
    /// whichever rank took the dropped one's ordinal.
    #[test]
    fn a_released_calls_forwards_crosses_to_the_arriving_chain() {
        let over = |ranks: &[&str], forwards: Option<u8>, revision: u64| {
            let config = crate::registry::RegistryConfig {
                recorders: Default::default(),
                trust_chain: crate::registry::TrustChain::new(ranks.iter().map(|rank| rank.to_string()).collect()),
                tools: vec![crate::contract::ToolDeclaration::Declared(ToolAnnotation {
                    forwards: crate::contract::Delta {
                        trust: forwards.map(Trust::new),
                        audience: None,
                    },
                    requires: Requires::default(),
                    ..note_tool()
                })],
                annotators: vec![],
                authorities: vec![],
                sanitizers: vec![],
                audience: crate::audience::AudienceConfig::default(),
            };
            let profile = crate::profile::covering_declaration(&config);
            Engine::open(crate::profile::DeploymentPolicy {
                registry: config,
                planner_cap: crate::registry::PlannerCap::default(),
                profile,
            })
            .expect("the test policy opens")
            .at(line(), PolicyRevision::new(revision))
        };
        let first = over(&["untrusted", "low", "high"], Some(1), 1);
        let (held, dispatch, release) = released_note(&first);
        assert_eq!(
            first.published_label(&held, &dispatch).map(|label| label.trust),
            Ok(Trust::new(1)),
            "forwarded at `low` under the chain that released it"
        );

        let second = over(&["untrusted", "high"], None, 2);
        let opened = vec![opening(&first, &traj())];
        let stamped = |facts| crate::engine::StampedBatch {
            revision: Some(PolicyRevision::new(1)),
            facts,
        };
        let view = second
            .replay(&traj(), &[stamped(&opened), stamped(&release)], &[&first])
            .expect("the release replays under the revision that decided it");
        assert_eq!(
            second.published_label(&view, &dispatch).map(|label| label.trust),
            Ok(Trust::new(0)),
            "`low` is gone, so what the call forwarded is at the lowest rank"
        );
    }

    /// A rank the arriving chain drops crosses a value to its lowest rank and a floor to its
    /// highest: a crossing never loosens.
    #[test]
    fn a_dropped_rank_crosses_values_down_and_floors_up() {
        let leaving = crate::registry::TrustChain::new(vec!["low".into(), "mid".into(), "high".into()]);
        let arriving = crate::registry::TrustChain::new(vec!["low".into(), "high".into()]);
        assert!(
            leaving.crossing_to(&leaving).is_none(),
            "the same chain crosses as the identity"
        );
        let crossing = leaving.crossing_to(&arriving).expect("the chains differ");
        let crossed = |trust: u8, floor: bool| {
            let mut label = Label::new(Trust::new(trust), Audience::public());
            if floor {
                label.cross_floor(&crossing);
            } else {
                label.cross_value(&crossing);
            }
            label.trust
        };
        assert_eq!(crossed(0, false), Trust::new(0));
        assert_eq!(crossed(2, false), Trust::new(1), "high keeps its name");
        assert_eq!(
            crossed(1, false),
            Trust::new(0),
            "a value at a dropped rank drops to the lowest"
        );
        assert_eq!(
            crossed(1, true),
            Trust::new(1),
            "a floor at a dropped rank rises to the highest"
        );
        assert_eq!(
            crossed(u8::MAX, false),
            Trust::new(u8::MAX),
            "top trust is above every chain"
        );
    }

    #[test]
    fn a_record_on_an_unopened_trajectory_is_refused() {
        let engine = engine();
        let punctuation = |trajectory: TrajectoryId| Fact::Boundary {
            trajectory,
            kind: BoundaryKind::VoidReturn,
        };
        assert_eq!(
            engine.view(&traj(), vec![punctuation(traj())], 1).err(),
            Some(TransitionRefusal::Unopened)
        );
        assert_eq!(engine.view(&traj(), vec![], 0).err(), Some(TransitionRefusal::Unopened));
        let stranger = TrajectoryId::new("stranger");
        let on_stranger = Fact::ValueAdmitted {
            trajectory: stranger.clone(),
            value: LabeledValue::new(ValueBody::new("body"), Label::new(Trust::new(1), Audience::public())),
            provenance: Provenance::ChildReturn {
                child: TrajectoryId::new("kid"),
                id: crate::value::ChildReturnId::new(TrajectoryId::new("kid"), 0),
            },
        };
        assert_eq!(
            engine
                .view(&traj(), vec![opening(&engine, &traj()), on_stranger], 2)
                .err(),
            Some(TransitionRefusal::ForeignTrajectory)
        );
        assert_eq!(
            engine
                .view(&traj(), vec![opening(&engine, &traj()), punctuation(stranger)], 2)
                .err(),
            Some(TransitionRefusal::ForeignTrajectory)
        );
    }
}
