//! The event log's records and the batch/version types.

use serde::{Deserialize, Serialize};

use crate::basis::SubjectKey;
use crate::candidate::{DerivedCandidate, SanitizerLineage};
use crate::check::{Gap, Narrowing};
use crate::execute::AuthorityReview;
use crate::label::{Label, ReaderId};
use crate::names::{AuthorityName, SanitizerName, TagName};
use crate::plan::PlanId;
use crate::profile::{DeploymentName, DeploymentProfile, PolicyFileKey, PolicyRevision};
use crate::value::{
    BodyAt, CanonicalDigest, ChildReturnId, DispatchId, LabeledValue, Provenance, RawResultDigest, ToolName,
    TrajectoryId, ValueId,
};

/// How a child bound at fork may return: the policy the parent declared when it approved the
/// spawn, recorded immutably on the fork. `Void` takes no return: nothing the child says crosses,
/// so the parent's label never changes through this child, and no floor bounds the child. A
/// `Crossing` return admits one value under its floor and sanitizer. The submission path is
/// **derived from this binding**, never selected by the child, so no engine client can route a
/// return through a sanitizer the fork did not declare — that would be a trust-laundering
/// selector. A `Deferred` return declares no floor: the parent decides when the child stops, and a
/// value that would narrow it is frozen until the parent accepts or discards it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReturnPolicy {
    Void,
    Crossing(CrossingReturn),
    Deferred,
}

/// A return that crosses. `floor` is the lowest label the parent accepts from the child — inside
/// the child, no remedy accepts a narrowing below it, and a return that stands below it is
/// refused at the child's stop. `sanitizer` names the derivation every return crosses through;
/// the dimension it raises is the one the floor does not bind, so the child may descend freely
/// there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrossingReturn {
    pub floor: Label,
    pub sanitizer: Option<ReturnSanitizer>,
}

/// The return a marked spawn's plan declares, compared step against record: the bare floor, a
/// floor behind the named sanitizer, or no return.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReturnRoute {
    Raw,
    Sanitized(SanitizerName),
    Void,
}

/// The derivation a fork's returns cross through: the reserved `attest-schema` sanitizer over
/// the shape the parent authored, or a registered untagged output sanitizer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReturnSanitizer {
    Attest(crate::shape::ReturnShape),
    Named(SanitizerName),
}

impl ReturnSanitizer {
    pub fn name(&self) -> SanitizerName {
        match self {
            ReturnSanitizer::Attest(_) => SanitizerName::new(SanitizerName::ATTEST_SCHEMA),
            ReturnSanitizer::Named(name) => name.clone(),
        }
    }

    pub fn shape(&self) -> Option<&crate::shape::ReturnShape> {
        match self {
            ReturnSanitizer::Attest(shape) => Some(shape),
            ReturnSanitizer::Named(_) => None,
        }
    }
}

impl ReturnPolicy {
    /// The route a plan step declares for this policy, compared step against record.
    pub fn route(&self) -> ReturnRoute {
        match self {
            ReturnPolicy::Void => ReturnRoute::Void,
            ReturnPolicy::Crossing(crossing) => match &crossing.sanitizer {
                None => ReturnRoute::Raw,
                Some(sanitizer) => ReturnRoute::Sanitized(sanitizer.name()),
            },
            ReturnPolicy::Deferred => ReturnRoute::Raw,
        }
    }

    pub fn crossing(&self) -> Option<&CrossingReturn> {
        match self {
            ReturnPolicy::Void | ReturnPolicy::Deferred => None,
            ReturnPolicy::Crossing(crossing) => Some(crossing),
        }
    }

    /// The policy under the trust chain a policy crossing arrives at. A crossing return's floor
    /// is a requirement, so a rank the arriving chain lacks rises rather than drops.
    pub(crate) fn cross(&mut self, crossing: &crate::label::TrustCrossing) {
        match self {
            ReturnPolicy::Crossing(CrossingReturn { floor, sanitizer: _ }) => floor.cross_floor(crossing),
            ReturnPolicy::Void | ReturnPolicy::Deferred => {}
        }
    }
}

/// How a child's returned value crossed to the parent — the audit half of [`Fact::ChildReturn`]. A
/// sanitized crossing records the sanitizer and the raw submission's digest; the transition it
/// applied is the registry's, and the raw text itself stays confined in the child.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReturnDerivation {
    Raw,
    Sanitized {
        sanitizer: SanitizerName,
        raw_digest: RawResultDigest,
    },
}

/// A configurable effect kind — the log's outer-world vocabulary (`egress`, `mutation`,
/// `finance.spend`, …). Declared by contracts as `emits`, appended when a call succeeds.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct EffectKind(String);

impl EffectKind {
    pub fn new(kind: impl Into<String>) -> Self {
        EffectKind(kind.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The canonical set of effect kinds a contract declares, a dispatch commits or a fork origin
/// carries: unique and sorted, serialized as exactly that sorted sequence — so
/// permutation-equivalent declarations converge to one value, engine-produced facts are
/// byte-identical, and replayed histories agree.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct EffectSet(Vec<EffectKind>);

#[derive(Clone, Debug, thiserror::Error, PartialEq, Eq)]
#[error("duplicate declared effect {}", (self.0).as_str())]
pub struct DuplicateEffect(pub EffectKind);

impl EffectSet {
    pub fn new(kinds: impl IntoIterator<Item = EffectKind>) -> Result<EffectSet, DuplicateEffect> {
        let mut kinds: Vec<EffectKind> = kinds.into_iter().collect();
        kinds.sort();
        if let Some(pair) = kinds.windows(2).find(|pair| pair[0] == pair[1]) {
            return Err(DuplicateEffect(pair[0].clone()));
        }
        Ok(EffectSet(kinds))
    }

    /// The distinct kinds among `kinds`, however often each occurs: a family's history holds a
    /// kind once per commit, and a fork origin carries each kind once.
    pub(crate) fn distinct<'a>(kinds: impl IntoIterator<Item = &'a EffectKind>) -> EffectSet {
        let mut kinds: Vec<EffectKind> = kinds.into_iter().cloned().collect();
        kinds.sort();
        kinds.dedup();
        EffectSet(kinds)
    }

    pub fn iter(&self) -> impl Iterator<Item = &EffectKind> {
        self.0.iter()
    }

    pub fn contains(&self, kind: &EffectKind) -> bool {
        self.0.binary_search(kind).is_ok()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }
}

impl<'de> Deserialize<'de> for EffectSet {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let kinds = Vec::<EffectKind>::deserialize(deserializer)?;
        EffectSet::new(kinds).map_err(serde::de::Error::custom)
    }
}

/// The frozen basis of a same-family spawned child fork: the parent's base, the source values
/// that contributed to its label at that moment, and the label they derive. A
/// [`Fact::ForkPrepared`] records it and a [`Fact::ForkOpened`] binds it to the child. Its
/// inherited value IDs name values in that same family log; the child's start keeps the family's
/// root and may later return under the prepared return policy.
///
/// This is distinct from [`RootForkOrigin`], which opens an independent conversation-root fork.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForkSnapshot {
    base: Label,
    inherited: std::collections::BTreeSet<ValueId>,
    seed: Label,
}

impl ForkSnapshot {
    /// The snapshot under the trust chain a policy crossing arrives at.
    pub(crate) fn cross(&mut self, crossing: &crate::label::TrustCrossing) {
        let ForkSnapshot {
            base,
            inherited: _,
            seed,
        } = self;
        base.cross_value(crossing);
        seed.cross_value(crossing);
    }

    /// Freeze a basis: the base plus every contributing source with its label at this
    /// moment. Nested preparations pass their own flattened basis, so a snapshot never has to
    /// walk ancestry to be understood.
    pub fn freeze<'a>(base: Label, sources: impl IntoIterator<Item = (ValueId, &'a Label)>) -> ForkSnapshot {
        let sources: std::collections::BTreeMap<ValueId, &Label> = sources.into_iter().collect();
        let mut seed = base.clone();
        for label in sources.values() {
            seed.fold(label);
        }
        ForkSnapshot {
            base,
            inherited: sources.into_keys().collect(),
            seed,
        }
    }

    /// The label the child's fold starts from: the opening base of its family's root, carried
    /// down every fork. That base is the deployment's starting label, folded with the fork
    /// origin's label when the root itself opened as a fork of another family's trajectory.
    pub(crate) fn base(&self) -> &Label {
        &self.base
    }

    /// The frozen inherited source set: the values whose contributions the child inherits, and the
    /// ancestor values it MAY resolve.
    pub(crate) fn inherited(&self) -> &std::collections::BTreeSet<ValueId> {
        &self.inherited
    }

    pub fn seed(&self) -> &Label {
        &self.seed
    }
}

/// The origin of an independent conversation-root fork. It records where a new root was taken
/// from and what it carries over: that trajectory's label, its family's committed effects, the
/// effect kinds its family's unsettled reservations held, and that trajectory's authority
/// denials, all as they stood at the parent family's log position `basis`. The new root is a
/// family of its own after that point: nothing either side admits, emits, settles or denies later
/// reaches the other, so a reservation carried over never settles in the root fork.
///
/// [`crate::engine::Engine::root_fork_origin`] freezes one from the parent family's
/// validated view, its label expressed in the freezing engine's trust chain, and the runtime
/// records it on the new root's opening record. A root fork has no prepared spawn, child start,
/// or return contract; those belong to the same-family
/// [`ForkSnapshot`] flow. A replay of the root fork's log never reads the parent family's log, so
/// it takes the recorded origin as trusted log content and refuses only an origin that forks the
/// root from itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootForkOrigin {
    pub(crate) parent_root: TrajectoryId,
    pub(crate) parent: TrajectoryId,
    /// Provenance only: replay trusts this opening and does not validate the parent's log position.
    pub(crate) basis: u64,
    pub(crate) label: Label,
    pub(crate) effects: EffectSet,
    /// The kinds reserved by the parent family's released calls that had neither succeeded nor
    /// failed, an indeterminate close among them. Only `no_prior(k)` reads them.
    pub(crate) reservations: EffectSet,
    pub(crate) denials: std::collections::BTreeMap<CanonicalDigest, std::collections::BTreeSet<AuthorityName>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) principal: Option<ReaderId>,
}

impl RootForkOrigin {
    /// Does this origin name exactly this parent family and trajectory?
    pub fn is_from(&self, parent_root: &TrajectoryId, parent: &TrajectoryId) -> bool {
        self.parent_root == *parent_root && self.parent == *parent
    }
}

/// A boundary is punctuation, not a decision: it marks the log, never gates it — an offer stands
/// on its subject's basis rather than on any boundary, and executing one is re-validated against
/// the live state. A fork's branch structure lives on its own two records
/// (`ForkPrepared`, `ForkOpened`); `Merge` carries the consumed child return.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BoundaryKind {
    Merge {
        child_return: ChildReturnId,
    },
    VoidReturn,
    /// The parent addressed a bound child again: the parent's current label flows into the
    /// child, and a staged return derivation the child never echoed is dropped.
    Resume {
        seed: Label,
    },
}

/// What the runtime observed when a dispatch succeeded: a usable body, bound by its
/// digest, or none. Recorded on the success checkpoint before any external step runs, so the
/// derivation that comes back is bound to the bytes the tool actually returned and a repeat
/// carrying other bytes is a different observation, not a retry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ObservedResult {
    Available(RawResultDigest),
    Unavailable,
}

/// How a dispatch closed. Effects commit **only** on success — a call that dispatched but failed
/// appends nothing. A success that admits no value (e.g. an oversized body) still commits effects.
/// `Indeterminate` records a dispatch whose south outcome was never observed (a timeout or a
/// cancelled turn): like a failure it commits nothing, but the audit distinguishes "the tool said
/// no" from "no one knows whether the tool ran".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CloseOutcome {
    Success {
        effects: EffectSet,
    },
    Failure,
    FailureWithBody {
        observed: RawResultDigest,
    },
    Indeterminate,
    /// A checkpointed success the host gave up on while its bound sanitizer's derivation was
    /// never obtained: its effects committed with the checkpoint, and nothing of it crossed.
    SuccessAbandoned,
}

impl CloseOutcome {
    /// Does this close release the dispatch's effect reservation? Only an indeterminate close
    /// keeps it: the call may have executed.
    pub(crate) fn settles_reservation(&self) -> bool {
        match self {
            CloseOutcome::Success { .. }
            | CloseOutcome::SuccessAbandoned
            | CloseOutcome::Failure
            | CloseOutcome::FailureWithBody { .. } => true,
            CloseOutcome::Indeterminate => false,
        }
    }
}

/// What released a call, pinned on its `DispatchOpened`: the call's resolved delta, forwards and
/// tags under the policy revision that released it. The outcome reads them with the record's
/// `proposed_effects`, so a result arriving after a later revision was published is labelled by
/// the terms that released the call met with what the judging revision declares for it, and
/// commits the effects the release reserved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseTerms {
    /// The call's delta, its placeholders bound to the call's arguments.
    pub delta: crate::contract::Delta,
    /// What the call sends beyond its arguments, as the releasing revision declared it: the
    /// label it publishes keeps it after a reload changes the declaration.
    #[serde(default, skip_serializing_if = "crate::contract::Delta::is_none")]
    pub forwards: crate::contract::Delta,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<TagName>,
}

impl ReleaseTerms {
    /// The terms of `contract`, bound to the call it releases.
    pub(crate) fn of(contract: &crate::contract::ToolAnnotation) -> ReleaseTerms {
        ReleaseTerms {
            delta: contract.delta.clone(),
            forwards: contract.forwards.clone(),
            tags: contract.tags.clone(),
        }
    }

    /// Whether these are the terms `contract` releases a call under. A log written before a
    /// release pinned `forwards` records none, and the label that release publishes reads the
    /// `forwards` its record holds, so such a record answers for its delta and tags.
    pub(crate) fn release(&self, contract: &crate::contract::ToolAnnotation) -> bool {
        self.delta == contract.delta
            && self.tags == contract.tags
            && (self.forwards.is_none() || self.forwards == contract.forwards)
    }

    /// These terms under the chain `crossing` arrives at. Both deltas label values, so a rank
    /// the arriving chain lacks drops to its lowest; audience atoms and tags name no rank.
    pub(crate) fn cross(&mut self, crossing: &crate::label::TrustCrossing) {
        let ReleaseTerms {
            delta,
            forwards,
            tags: _,
        } = self;
        delta.cross(crossing);
        forwards.cross(crossing);
    }
}

#[cfg(test)]
impl ReleaseTerms {
    /// No delta and no tags: the terms a fixture dispatch of a plain tool pins.
    pub(crate) fn none() -> ReleaseTerms {
        ReleaseTerms {
            delta: crate::contract::Delta::NONE,
            forwards: crate::contract::Delta::NONE,
            tags: Vec::new(),
        }
    }
}

/// The fields that open a root trajectory family. The family follows the deployment its opening
/// names and decides at that deployment's head.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrajectoryOpening {
    pub trajectory: TrajectoryId,
    pub profile: DeploymentProfile,
    /// The file of the revision that opened the family.
    pub policy_file_key: PolicyFileKey,
    /// The deployment this family follows.
    pub deployment: DeploymentName,
    /// The policy revision that opened the family.
    pub revision: PolicyRevision,
    /// Set when the root opened as a fork of another family's trajectory. Its label starts
    /// from the deployment's starting label folded with the origin's, and its effects,
    /// unsettled reservations and denials start as the origin's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from: Option<RootForkOrigin>,
    /// The reader the host said this family acts for. It answers `self` for every trajectory
    /// in the family; a root fork carries its parent's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub principal: Option<ReaderId>,
    /// What the host pinned for the family at this opening. The engine decides nothing on
    /// them; every trajectory in the family reads them from here.
    #[serde(default, skip_serializing_if = "appa_runtime_api::SessionSettings::is_default")]
    pub settings: appa_runtime_api::SessionSettings,
}

/// One record in the log. New variants are added by the slice that both emits and consumes them
/// (`dead_code = "deny"` keeps the enum honest — no speculative records).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fact {
    TrajectoryOpened(TrajectoryOpening),
    ValueAdmitted {
        trajectory: TrajectoryId,
        value: LabeledValue,
        provenance: Provenance,
    },
    DispatchOpened {
        trajectory: TrajectoryId,
        dispatch: DispatchId,
        tool: ToolName,
        arguments: crate::params::CanonicalArguments,
        proposed_label: Label,
        /// The established bound this dispatch's result is received against, snapshotted here
        /// because the bound is pinned at dispatch: admissions between the opening and the result
        /// move the live fold, so a later comparison against that fold would be race-dependent.
        /// `proposed_label` is the *post*-delta committed bound `L ⊓ δ(c)`; this is the `L` it was
        /// computed from, and what a confined candidate's residual is measured against.
        receiving: Label,
        proposed_effects: EffectSet,
        /// The pin an Annotator produced for this exact call. A statically declared
        /// dispatch stores nothing: its annotation is the declaration itself, derived from
        /// the registry at replay, which the opening's policy identity already fixes
        /// byte-for-byte.
        annotation: Option<crate::contract::PinnedAnnotation>,
        /// The held peer message the call reads, where the runtime pinned one.
        #[serde(
            default,
            alias = "file_basis",
            deserialize_with = "crate::value::recorded_held",
            skip_serializing_if = "Option::is_none"
        )]
        held: Option<crate::value::HeldMessage>,
        #[serde(default, skip_serializing_if = "crate::audience::AudienceEvidence::is_empty")]
        evidence: crate::audience::AudienceEvidence,
        subject: crate::basis::SubjectKey,
        /// The terms that released the call.
        terms: ReleaseTerms,
    },
    DispatchSucceeded {
        trajectory: TrajectoryId,
        dispatch: DispatchId,
        effects: EffectSet,
        observed: ObservedResult,
    },
    DispatchClosed {
        trajectory: TrajectoryId,
        dispatch: DispatchId,
        outcome: CloseOutcome,
    },
    Ruling {
        trajectory: TrajectoryId,
        dispatch: DispatchId,
        plan: PlanId,
        authority: AuthorityName,
        covers: Vec<Gap>,
        reviewed: AuthorityReview,
        #[serde(default, skip_serializing_if = "crate::audience::AudienceEvidence::is_empty")]
        evidence: crate::audience::AudienceEvidence,
    },
    Denial {
        trajectory: TrajectoryId,
        digest: CanonicalDigest,
        authority: AuthorityName,
    },
    Acceptance {
        trajectory: TrajectoryId,
        dispatch: DispatchId,
        plan: PlanId,
        narrowing: Narrowing,
    },
    OutputSanitizerBound {
        trajectory: TrajectoryId,
        dispatch: DispatchId,
        plan: PlanId,
        sanitizer: SanitizerName,
        contribution: Label,
        #[serde(default, skip_serializing_if = "crate::audience::AudienceEvidence::is_empty")]
        evidence: crate::audience::AudienceEvidence,
    },
    OutputWithheld {
        trajectory: TrajectoryId,
        dispatch: DispatchId,
        plan: PlanId,
    },
    /// One sanitizer's derivation of a subject's value; the transition it applied is the
    /// registry's, recomputed at replay.
    CandidateDerived {
        trajectory: TrajectoryId,
        subject: SubjectKey,
        sanitizer: SanitizerName,
        derived: DerivedCandidate,
        lineage: SanitizerLineage,
        #[serde(default, skip_serializing_if = "crate::audience::AudienceEvidence::is_empty")]
        evidence: crate::audience::AudienceEvidence,
    },
    CandidateAccepted {
        trajectory: TrajectoryId,
        subject: SubjectKey,
        offer: crate::value::OfferId,
        narrowing: crate::check::Narrowing,
    },
    ChildReturn {
        trajectory: TrajectoryId,
        id: ChildReturnId,
        value: LabeledValue,
        derivation: ReturnDerivation,
        #[serde(default, skip_serializing_if = "crate::audience::AudienceEvidence::is_empty")]
        evidence: crate::audience::AudienceEvidence,
    },
    /// One proposal batch was decided: the identity the runtime supplied and the
    /// policy content it was bound to. This is the decision boundary itself, so replay reads it
    /// rather than inferring atomic acts from flattened facts. A repeat of the identity with this
    /// payload returns the recorded decision instead of deciding again; a repeat carrying other
    /// content is an identity conflict and is refused.
    ///
    /// The proposals are the payload, so the digest the identity binds is derived from them and
    /// never stored. A refused proposal persists nowhere else — without it the decision would be
    /// the one record replay cannot check, and a rewritten log could turn a refusal into a
    /// release with the payload still agreeing.
    ProposalBatchDecided {
        trajectory: TrajectoryId,
        batch: crate::transition::ProposalBatchId,
        proposals: Vec<crate::value::ResolvedCall>,
        spawn: Option<crate::transition::SpawnMark>,
        released: Vec<DispatchId>,
        #[serde(default, skip_serializing_if = "crate::audience::AudienceEvidence::is_empty")]
        evidence: crate::audience::AudienceEvidence,
        /// The host's call occurrence the batch proposed, where the host named one: which
        /// occurrence-bound approvals its proposals could spend.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        occurrence: Option<crate::value::CallOccurrence>,
    },
    /// One executable plan of one surfaced block, bound to the identity the model will name to
    /// execute it.
    ///
    /// Offers are durable lifecycle records, not an outer-layer pending collection: APPA has no
    /// turn and no clock to expire them on, so what makes one current is the `PolicyBasis` it
    /// records here. It stays pending while that basis still equals its subject's, and the moment
    /// one component differs it is stale — permanently, because a counter only moves forward.
    ///
    /// The plan is stored directly on the record. Without it the runtime would have to hold the offered
    /// plan in memory to execute it later, which is exactly the process-lifetime cache this record
    /// removes; with it, an offer survives a restart the way every other engine fact does.
    OfferOpened {
        trajectory: TrajectoryId,
        offer: crate::value::OfferId,
        block: crate::value::BlockId,
        act: crate::basis::DecidedAct,
        call: CanonicalDigest,
        subject: crate::basis::SubjectKey,
        plan: crate::plan::ExecutableRemedyPlan,
        basis: crate::basis::PolicyBasis,
        #[serde(default, skip_serializing_if = "crate::audience::AudienceEvidence::is_empty")]
        evidence: crate::audience::AudienceEvidence,
    },
    /// The agent selected this offer, and the engine prepared what its plan promised. Terminal: an offer is accepted once and never revives.
    ///
    /// For a terminal call plan it lands with the [`Fact::CallApproved`] it prepared. Accepting
    /// consumes the candidate the offer was about, which is why the decision that records this
    /// also advances that subject's generation — the sibling offers on the same candidate lose
    /// their basis in the same act that took it.
    OfferAccepted {
        trajectory: TrajectoryId,
        offer: crate::value::OfferId,
        /// Absent on an acceptance recorded before initiators were.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        initiator: Option<appa_runtime_api::Initiator>,
    },
    OfferDenied {
        trajectory: TrajectoryId,
        offer: crate::value::OfferId,
        authority: AuthorityName,
    },
    OfferInvalidated {
        trajectory: TrajectoryId,
        offer: crate::value::OfferId,
    },
    CallApproved {
        trajectory: TrajectoryId,
        offer: crate::value::OfferId,
        call: crate::value::ResolvedCall,
        plan: PlanId,
        acceptance: Option<Narrowing>,
        rulings: Vec<crate::execute::AuthorityEvidence>,
        output: Option<crate::plan::OutputRemedy>,
        /// The child's return policy a marked spawn's plan declared, carried to the fork the
        /// release prepares. `None` for every ordinary call.
        return_policy: Option<ReturnPolicy>,
        basis: crate::basis::PolicyBasis,
        #[serde(default, skip_serializing_if = "crate::audience::AudienceEvidence::is_empty")]
        evidence: crate::audience::AudienceEvidence,
        /// The call occurrence this approval was made for, where the host applied the
        /// occurrence's own declaration: only a proposal of that occurrence spends it. `None`
        /// for every approval the agent made by executing an offer, which any proposal of the
        /// exact call spends.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        occurrence: Option<crate::value::CallOccurrence>,
        /// The declaration whose return this approval of a spawn's other gaps carries: spending
        /// it retires that declaration. `None` for a declaration itself, for an approval that
        /// carries no return, and for every approval recorded before it was named.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        carries: Option<crate::value::OfferId>,
    },
    CallApprovalConsumed {
        trajectory: TrajectoryId,
        offer: crate::value::OfferId,
        dispatch: DispatchId,
    },
    /// The proposal that took a staged call candidate: an input sanitizer's rewrite, spent by
    /// the dispatch the proposal released. The candidate's subject advances, so a second
    /// proposal of the same bytes cannot take it again. The parallel of
    /// [`Fact::CallApprovalConsumed`] for a derivation rather than an approval, and what names
    /// the original call each substituted emission came from.
    CandidateConsumed {
        trajectory: TrajectoryId,
        subject: SubjectKey,
        dispatch: DispatchId,
    },
    BasisAdvanced {
        trajectory: TrajectoryId,
        act: crate::basis::DecidedAct,
        advance: crate::basis::BasisAdvance,
        /// The policy revision that decided this batch. Every engine writes it; a replay refuses a
        /// decided batch that carries none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<PolicyRevision>,
    },
    ForkPrepared {
        trajectory: TrajectoryId,
        fork: crate::value::ForkId,
        snapshot: ForkSnapshot,
        return_policy: ReturnPolicy,
        kind: crate::transition::SpawnKind,
    },
    ForkOpened {
        trajectory: TrajectoryId,
        fork: crate::value::ForkId,
    },
    /// A child under a deferred return stopped with a value that would narrow its parent. The
    /// value is frozen here and crosses nowhere; the stop ends the child's errand. `trajectory`
    /// is the child.
    ReturnDeferred {
        trajectory: TrajectoryId,
        id: ChildReturnId,
        value: LabeledValue,
    },
    /// The parent accepted a deferred return: the narrowing it consented to, in the batch that
    /// crosses the frozen value. `trajectory` is the parent.
    ReturnAccepted {
        trajectory: TrajectoryId,
        id: ChildReturnId,
        narrowing: crate::check::Narrowing,
    },
    /// The parent discarded a deferred return: nothing of it crosses. `trajectory` is the parent.
    ReturnDiscarded {
        trajectory: TrajectoryId,
        id: ChildReturnId,
    },
    Boundary {
        trajectory: TrajectoryId,
        kind: BoundaryKind,
    },
}

impl Fact {
    /// The pinned audience evidence a record carries in its own field. A provider-run
    /// [`Fact::ValueAdmitted`] carries evidence inside its provenance instead, and the
    /// batch that lands it is bound to its act already.
    pub(crate) fn audience_evidence(&self) -> Option<&crate::audience::AudienceEvidence> {
        match self {
            Fact::DispatchOpened { evidence, .. }
            | Fact::Ruling { evidence, .. }
            | Fact::OutputSanitizerBound { evidence, .. }
            | Fact::CandidateDerived { evidence, .. }
            | Fact::ChildReturn { evidence, .. }
            | Fact::ProposalBatchDecided { evidence, .. }
            | Fact::OfferOpened { evidence, .. }
            | Fact::CallApproved { evidence, .. } => Some(evidence),
            _ => None,
        }
    }

    /// Every audience evidence this record pins, its provenance's included.
    pub fn pinned_evidence(&self) -> Option<&crate::audience::AudienceEvidence> {
        match self {
            Fact::ValueAdmitted {
                provenance: Provenance::ProviderRun { evidence, .. },
                ..
            } => Some(evidence),
            other => other.audience_evidence(),
        }
    }

    /// Every audience evidence this record pins, its provenance's included.
    pub fn audience_evidence_mut(&mut self) -> Option<&mut crate::audience::AudienceEvidence> {
        match self {
            Fact::DispatchOpened { evidence, .. }
            | Fact::Ruling { evidence, .. }
            | Fact::OutputSanitizerBound { evidence, .. }
            | Fact::CandidateDerived { evidence, .. }
            | Fact::ChildReturn { evidence, .. }
            | Fact::ProposalBatchDecided { evidence, .. }
            | Fact::OfferOpened { evidence, .. }
            | Fact::CallApproved { evidence, .. }
            | Fact::ValueAdmitted {
                provenance: Provenance::ProviderRun { evidence, .. },
                ..
            } => Some(evidence),
            _ => None,
        }
    }

    /// The label this record folds into a trajectory's own: an admitted value's, or the
    /// parent's as a resume hands it to the child. No other record moves a label.
    pub(crate) fn inflow(&self) -> Option<(&TrajectoryId, &Label)> {
        match self {
            Fact::ValueAdmitted { trajectory, value, .. } => Some((trajectory, &value.label)),
            Fact::Boundary {
                trajectory,
                kind: BoundaryKind::Resume { seed },
            } => Some((trajectory, seed)),
            _ => None,
        }
    }

    /// Detach eligible bodies in this fact whose byte length is at least `threshold`.
    ///
    /// Only tool-result and provider-run admissions and confined-result candidates detach.
    /// Child-return crossings, deferred returns, and return candidates stay inline because
    /// `attest-schema` validates their text on replay.
    pub fn detach_bodies(&mut self, seq: u64, fact_index: u32, threshold: usize) {
        let at = BodyAt { seq, fact: fact_index };
        let threshold = threshold as u64;
        match self {
            Fact::ValueAdmitted {
                value,
                provenance: Provenance::ToolResult { .. } | Provenance::ProviderRun { .. },
                ..
            } if value.body.len() >= threshold => {
                value.body.detach(at);
            }
            Fact::CandidateDerived {
                derived: DerivedCandidate::Result { value, .. },
                ..
            } if value.body.len() >= threshold => {
                value.body.detach(at);
            }
            _ => {}
        }
    }

    /// Whether any [`crate::value::ValueBody`] inside this fact is detached.
    pub fn has_detached(&self) -> bool {
        match self {
            Fact::ValueAdmitted { value, .. }
            | Fact::ChildReturn { value, .. }
            | Fact::ReturnDeferred { value, .. } => value.body.is_detached(),
            Fact::CandidateDerived { derived, .. } => match derived {
                DerivedCandidate::Result { value, .. } | DerivedCandidate::Return { value, .. } => {
                    value.body.is_detached()
                }
                DerivedCandidate::Call { .. } => false,
            },
            _ => false,
        }
    }

    /// The detachable [`crate::value::ValueBody`] carried by this fact, if any.
    pub fn detachable_body(&self) -> Option<&crate::value::ValueBody> {
        match self {
            Fact::ValueAdmitted {
                value,
                provenance: Provenance::ToolResult { .. } | Provenance::ProviderRun { .. },
                ..
            } => Some(&value.body),
            Fact::CandidateDerived {
                derived: DerivedCandidate::Result { value, .. },
                ..
            } => Some(&value.body),
            _ => None,
        }
    }

    /// Byte length of inline [`crate::value::ValueBody`] payloads retained in memory by this fact.
    pub fn retained_body_bytes(&self) -> usize {
        let inline_len = |body: &crate::value::ValueBody| {
            if body.is_detached() {
                0
            } else {
                usize::try_from(body.len()).unwrap_or(usize::MAX)
            }
        };
        match self {
            Fact::ValueAdmitted { value, .. }
            | Fact::ChildReturn { value, .. }
            | Fact::ReturnDeferred { value, .. } => inline_len(&value.body),
            Fact::CandidateDerived { derived, .. } => match derived {
                DerivedCandidate::Result { value, .. } | DerivedCandidate::Return { value, .. } => {
                    inline_len(&value.body)
                }
                DerivedCandidate::Call { .. } => 0,
            },
            _ => 0,
        }
    }

    pub fn trajectory(&self) -> &TrajectoryId {
        match self {
            Fact::TrajectoryOpened(TrajectoryOpening { trajectory, .. })
            | Fact::ProposalBatchDecided { trajectory, .. }
            | Fact::ValueAdmitted { trajectory, .. }
            | Fact::DispatchOpened { trajectory, .. }
            | Fact::DispatchSucceeded { trajectory, .. }
            | Fact::DispatchClosed { trajectory, .. }
            | Fact::Ruling { trajectory, .. }
            | Fact::Denial { trajectory, .. }
            | Fact::Acceptance { trajectory, .. }
            | Fact::OutputSanitizerBound { trajectory, .. }
            | Fact::OutputWithheld { trajectory, .. }
            | Fact::CandidateDerived { trajectory, .. }
            | Fact::CandidateAccepted { trajectory, .. }
            | Fact::ChildReturn { trajectory, .. }
            | Fact::OfferOpened { trajectory, .. }
            | Fact::OfferAccepted { trajectory, .. }
            | Fact::OfferDenied { trajectory, .. }
            | Fact::OfferInvalidated { trajectory, .. }
            | Fact::CallApproved { trajectory, .. }
            | Fact::CallApprovalConsumed { trajectory, .. }
            | Fact::CandidateConsumed { trajectory, .. }
            | Fact::BasisAdvanced { trajectory, .. }
            | Fact::ForkPrepared { trajectory, .. }
            | Fact::ForkOpened { trajectory, .. }
            | Fact::ReturnDeferred { trajectory, .. }
            | Fact::ReturnAccepted { trajectory, .. }
            | Fact::ReturnDiscarded { trajectory, .. }
            | Fact::Boundary { trajectory, .. } => trajectory,
        }
    }
}

/// Detach eligible bodies across one batch's facts at `seq` when their byte length is at least
/// `threshold`.
pub fn detach_batch_bodies(facts: &mut [Fact], seq: u64, threshold: usize) {
    for (index, fact) in facts.iter_mut().enumerate() {
        let Ok(fact_index) = u32::try_from(index) else {
            break;
        };
        fact.detach_bodies(seq, fact_index, threshold);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::value::ResolvedCall;

    #[test]
    fn an_effect_set_is_canonical_and_refuses_duplicates() {
        let ab = EffectSet::new([EffectKind::new("b"), EffectKind::new("a")]).unwrap();
        let ba = EffectSet::new([EffectKind::new("a"), EffectKind::new("b")]).unwrap();
        assert_eq!(ab, ba);
        assert_eq!(serde_json::to_string(&ab).unwrap(), r#"["a","b"]"#);
        assert_eq!(
            EffectSet::new([EffectKind::new("a"), EffectKind::new("a")]),
            Err(DuplicateEffect(EffectKind::new("a")))
        );
        assert!(serde_json::from_str::<EffectSet>(r#"["a","a"]"#).is_err());
        let normalized: EffectSet = serde_json::from_str(r#"["b","a"]"#).unwrap();
        assert_eq!(normalized, ab);
    }

    #[test]
    fn a_denial_fact_round_trips_through_serde() {
        let call = ResolvedCall::new(
            ToolName::new("wire"),
            crate::params::test_arguments(&json!({"to": "hr"})),
        );
        let fact = Fact::Denial {
            trajectory: TrajectoryId::new("t"),
            digest: call.digest(),
            authority: AuthorityName::new("officer"),
        };
        let wire = serde_json::to_string(&fact).expect("a fact serializes");
        assert_eq!(serde_json::from_str::<Fact>(&wire).expect("a fact deserializes"), fact);
    }

    /// A decision recorded before proposals carried their host's call occurrence decodes as
    /// naming none and encodes back to the same bytes; one that names it says so.
    #[test]
    fn a_batch_decision_names_its_call_occurrence_only_when_it_has_one() {
        let call = ResolvedCall::new(ToolName::new("wire"), crate::params::test_arguments(&json!({})));
        let decided = |occurrence: Option<crate::value::CallOccurrence>| Fact::ProposalBatchDecided {
            trajectory: TrajectoryId::new("t"),
            batch: crate::transition::ProposalBatchId::new("b1"),
            proposals: vec![call.clone()],
            spawn: None,
            released: Vec::new(),
            evidence: crate::audience::AudienceEvidence::default(),
            occurrence,
        };
        let legacy = r#"{"ProposalBatchDecided":{"trajectory":"t","batch":"b1","proposals":[{"tool":"wire","arguments":"{}","annotation":null}],"spawn":null,"released":[]}}"#;
        let decoded = serde_json::from_str::<Fact>(legacy).expect("a legacy decision decodes");
        assert_eq!(decoded, decided(None));
        assert_eq!(serde_json::to_string(&decoded).expect("a fact serializes"), legacy);

        let named = decided(Some(crate::value::CallOccurrence::new("toolu-1")));
        let wire = serde_json::to_value(&named).expect("a fact serializes");
        assert_eq!(
            wire.as_object()
                .and_then(|fact| fact.values().next())
                .and_then(|fields| fields.get("occurrence")),
            Some(&json!("toolu-1"))
        );
        assert_eq!(
            serde_json::from_value::<Fact>(wire).expect("a fact deserializes"),
            named
        );
    }

    #[test]
    fn detach_batch_bodies_detaches_only_large_eligible_bodies() {
        use crate::candidate::{ConfinedFrom, DerivedCandidate, SanitizerLineage};
        use crate::label::{Audience, Label, Trust};
        use crate::value::{BodyAt, ChildReturnId, DispatchId, LabeledValue, Provenance, ValueBody};

        let label = Label::new(Trust::new(1), Audience::public());
        let call = ResolvedCall::new(ToolName::new("read"), crate::params::test_arguments(&json!({})));
        let dispatch = DispatchId::new(TrajectoryId::new("t"), call.digest(), 0);
        let big = "x".repeat(128);
        let small = "tiny";

        let mut batch = vec![
            // 0: large tool result -> detaches
            Fact::ValueAdmitted {
                trajectory: TrajectoryId::new("t"),
                value: LabeledValue::new(ValueBody::new(big.clone()), label.clone()),
                provenance: Provenance::ToolResult {
                    dispatch: dispatch.clone(),
                },
            },
            // 1: small tool result -> stays inline
            Fact::ValueAdmitted {
                trajectory: TrajectoryId::new("t"),
                value: LabeledValue::new(ValueBody::new(small), label.clone()),
                provenance: Provenance::ToolResult {
                    dispatch: dispatch.clone(),
                },
            },
            // 2: large child-return ValueAdmitted -> stays inline (R8)
            Fact::ValueAdmitted {
                trajectory: TrajectoryId::new("t"),
                value: LabeledValue::new(ValueBody::new(big.clone()), label.clone()),
                provenance: Provenance::ChildReturn {
                    child: TrajectoryId::new("c"),
                    id: ChildReturnId::new(TrajectoryId::new("c"), 0),
                },
            },
            // 3: large DerivedCandidate::Result -> detaches
            Fact::CandidateDerived {
                trajectory: TrajectoryId::new("t"),
                subject: SubjectKey::ConfinedResult(dispatch.clone()),
                sanitizer: SanitizerName::new("redactor"),
                derived: DerivedCandidate::Result {
                    dispatch: dispatch.clone(),
                    source: RawResultDigest::of(big.as_bytes()),
                    from: ConfinedFrom::Bound,
                    value: LabeledValue::new(ValueBody::new(big.clone()), label.clone()),
                    residual: None,
                },
                lineage: SanitizerLineage::default(),
                evidence: Default::default(),
            },
            // 4: large DerivedCandidate::Return -> stays inline
            Fact::CandidateDerived {
                trajectory: TrajectoryId::new("t"),
                subject: SubjectKey::Return(ChildReturnId::new(TrajectoryId::new("c"), 0)),
                sanitizer: SanitizerName::new("redactor"),
                derived: DerivedCandidate::Return {
                    source: RawResultDigest::of(big.as_bytes()),
                    value: LabeledValue::new(ValueBody::new(big.clone()), label.clone()),
                },
                lineage: SanitizerLineage::default(),
                evidence: Default::default(),
            },
            // 5: large ChildReturn -> stays inline
            Fact::ChildReturn {
                trajectory: TrajectoryId::new("t"),
                id: ChildReturnId::new(TrajectoryId::new("c"), 0),
                value: LabeledValue::new(ValueBody::new(big.clone()), label.clone()),
                derivation: ReturnDerivation::Raw,
                evidence: Default::default(),
            },
            // 6: large ReturnDeferred -> stays inline
            Fact::ReturnDeferred {
                trajectory: TrajectoryId::new("c"),
                id: ChildReturnId::new(TrajectoryId::new("c"), 1),
                value: LabeledValue::new(ValueBody::new(big), label),
            },
        ];

        detach_batch_bodies(&mut batch, 7, 64);

        assert!(batch[0].has_detached());
        if let Fact::ValueAdmitted { value, .. } = &batch[0] {
            assert_eq!(value.body.at(), Some(BodyAt { seq: 7, fact: 0 }));
        }
        assert!(!batch[1].has_detached(), "below-threshold tool result stays inline");
        assert!(!batch[2].has_detached(), "child-return admission stays inline");
        assert!(batch[3].has_detached(), "large DerivedCandidate::Result detaches");
        if let Fact::CandidateDerived {
            derived: DerivedCandidate::Result { value, .. },
            ..
        } = &batch[3]
        {
            assert_eq!(value.body.at(), Some(BodyAt { seq: 7, fact: 3 }));
        }
        assert!(!batch[4].has_detached(), "DerivedCandidate::Return stays inline");
        assert!(!batch[5].has_detached(), "ChildReturn stays inline");
        assert!(!batch[6].has_detached(), "ReturnDeferred stays inline");
    }
}
