//! Portable, body-detached checkpointing for [`EngineView`] and family log prefixes.
//!
//! A checkpoint captures the derived [`EngineView`] at a durable log position after detaching
//! every eligible tool-result, provider-run, and confined-result [`ValueBody`] (`threshold = 0`),
//! so zero tool-output bytes are retained in checkpoint storage while SHA-256 digests, byte
//! lengths, and [`BodyAt`] positions stay intact for equality, transition validation, and
//! on-demand hydration from the authoritative event log.
//!
//! [`ValueBody`]'s public [`Serialize`] implementation deliberately continues to refuse detached
//! bodies so detached facts can never be appended to an event log by mistake; checkpoint encoding
//! converts explicitly through private record types here.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::LazyLock;

use appa_runtime_api::AutoApply;
use imbl::{OrdMap, OrdSet, Vector};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::audience::{AudienceEvidence, Roster, RosterDigest};
use crate::basis::{FamilyVersion, FlowVersion, PolicyBasis, SubjectGeneration, SubjectKey, Versions};
use crate::candidate::{ConfinedFrom, DerivedCandidate, SanitizerLineage};
use crate::check::Narrowing;
use crate::engine::StampedBatch;
use crate::execute::AuthorityEvidence;
use crate::fact::{EffectKind, EffectSet, Fact, ForkSnapshot, ObservedResult, ReleaseTerms, ReturnPolicy};
use crate::label::{Label, ReaderId};
use crate::names::{AuthorityName, SanitizerName};
use crate::plan::{ExecutableRemedyPlan, OutputRemedy, PlanId};
use crate::profile::PolicyRevision;
use crate::projection::{
    AdmittedValue, CloseKind, DecidedBatch, Deferral, DeferralStanding, OfferEnd, PinnedRelease, PreparedApproval,
    PreparedFork, Projection, RecordedCandidate, RecordedOffer, ReturnedChild,
};
use crate::registry::{LoadError, TrustChain};
use crate::transition::{EngineView, ProposalBatchId, SpawnKind, SpawnMark};
use crate::value::{
    BlockId, BodyAt, CallOccurrence, CanonicalDigest, ChildReturnId, DispatchId, ForkId, LabeledValue, OfferId,
    Provenance, RawResultDigest, ResolvedCall, TrajectoryId, ValueBody, ValueId,
};

static ENGINE_VERSION: LazyLock<String> = LazyLock::new(|| {
    let mut hasher = Sha256::new();
    hasher.update(b"appa-checkpoint-v1\0");
    hasher.update(env!("CARGO_PKG_VERSION").as_bytes());
    for source in [
        include_bytes!("admit.rs").as_slice(),
        include_bytes!("audience.rs").as_slice(),
        include_bytes!("authority.rs").as_slice(),
        include_bytes!("basis.rs").as_slice(),
        include_bytes!("branch.rs").as_slice(),
        include_bytes!("candidate.rs").as_slice(),
        include_bytes!("check.rs").as_slice(),
        include_bytes!("checkpoint.rs").as_slice(),
        include_bytes!("contract.rs").as_slice(),
        include_bytes!("engine.rs").as_slice(),
        include_bytes!("engine/compose.rs").as_slice(),
        include_bytes!("engine/fork.rs").as_slice(),
        include_bytes!("engine/offers.rs").as_slice(),
        include_bytes!("engine/outcome.rs").as_slice(),
        include_bytes!("engine/proposals.rs").as_slice(),
        include_bytes!("execute.rs").as_slice(),
        include_bytes!("fact.rs").as_slice(),
        include_bytes!("label.rs").as_slice(),
        include_bytes!("names.rs").as_slice(),
        include_bytes!("params.rs").as_slice(),
        include_bytes!("plan.rs").as_slice(),
        include_bytes!("profile.rs").as_slice(),
        include_bytes!("projection.rs").as_slice(),
        include_bytes!("registry.rs").as_slice(),
        include_bytes!("route.rs").as_slice(),
        include_bytes!("shape.rs").as_slice(),
        include_bytes!("transition.rs").as_slice(),
        include_bytes!("value.rs").as_slice(),
    ] {
        hasher.update((source.len() as u64).to_be_bytes());
        hasher.update(source);
    }
    let digest = crate::hex32::encode(&hasher.finalize().into());
    format!("appa-checkpoint-v1:{}:{}", env!("CARGO_PKG_VERSION"), &digest[..16])
});

/// Deterministic version stamp of this build's [`EngineView`] fold and checkpoint format.
///
/// Any edit to the engine's fold logic, domain types, projection, or checkpoint encoding
/// changes this identifier so rolling upgrades treat checkpoints from another engine build as
/// cache misses and rebuild from the event log.
pub fn checkpoint_engine_version() -> &'static str {
    ENGINE_VERSION.as_str()
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CheckpointError {
    #[error("checkpoint engine version mismatch: expected {expected}, found {found}")]
    UnsupportedVersion { expected: String, found: String },
    #[error("checkpoint batch count {batches} does not match view position {view_position}")]
    BatchCountMismatch { view_position: u64, batches: u64 },
    #[error("checkpoint admitted value count {log_values} in batches does not match projection count {view_values}")]
    ValueCountMismatch { log_values: usize, view_values: usize },
    #[error("checkpoint fact at seq {seq} index {fact} holds a detached body on an inline-only record")]
    UnexpectedDetachedFact { seq: u64, fact: u32 },
    #[error("checkpoint references an unresolved audience roster")]
    UnresolvedRoster,
    #[error("checkpoint trust chain is invalid: {0}")]
    InvalidTrustChain(#[from] LoadError),
    #[error("checkpoint encoding failed: {0}")]
    Malformed(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum CheckpointBody {
    Inline(String),
    Detached {
        at: BodyAt,
        len: u64,
        digest: RawResultDigest,
    },
}

impl CheckpointBody {
    fn from_detached_required(body: &ValueBody) -> Result<Self, CheckpointError> {
        let Some(at) = body.at() else {
            return Err(CheckpointError::Malformed(
                "eligible projection body remained inline during checkpoint encoding".to_owned(),
            ));
        };
        Ok(Self::Detached {
            at,
            len: body.len(),
            digest: body.digest(),
        })
    }

    fn into_body(self) -> ValueBody {
        match self {
            Self::Inline(text) => ValueBody::new(text),
            Self::Detached { at, len, digest } => ValueBody::from_detached(at, len, digest),
        }
    }
}

/// Checkpoint representation of a [`Fact`] with 100% of eligible tool-result, provider-run, and
/// confined-result bodies detached (`threshold = 0`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CheckpointFact {
    Fact(Fact),
    DetachedValueAdmitted {
        trajectory: TrajectoryId,
        label: Label,
        at: BodyAt,
        len: u64,
        digest: RawResultDigest,
        provenance: Provenance,
    },
    DetachedCandidateResult {
        trajectory: TrajectoryId,
        subject: SubjectKey,
        sanitizer: SanitizerName,
        dispatch: DispatchId,
        source: RawResultDigest,
        from: ConfinedFrom,
        label: Label,
        at: BodyAt,
        len: u64,
        digest: RawResultDigest,
        residual: Option<Narrowing>,
        lineage: SanitizerLineage,
        #[serde(default, skip_serializing_if = "AudienceEvidence::is_empty")]
        evidence: AudienceEvidence,
    },
}

impl CheckpointFact {
    /// Convert `fact` at `(seq, fact_index)` into its checkpoint record, detaching every eligible
    /// body regardless of size while keeping child-return and deferred-return bodies inline.
    pub fn from_fact_detached(fact: &Fact, seq: u64, fact_index: u32) -> Result<Self, CheckpointError> {
        let at = BodyAt { seq, fact: fact_index };
        match fact {
            Fact::ValueAdmitted {
                trajectory,
                value,
                provenance: provenance @ (Provenance::ToolResult { .. } | Provenance::ProviderRun { .. }),
            } => Ok(Self::DetachedValueAdmitted {
                trajectory: trajectory.clone(),
                label: value.label.clone(),
                at: value.body.at().unwrap_or(at),
                len: value.body.len(),
                digest: value.body.digest(),
                provenance: provenance.clone(),
            }),
            Fact::CandidateDerived {
                trajectory,
                subject,
                sanitizer,
                derived:
                    DerivedCandidate::Result {
                        dispatch,
                        source,
                        from,
                        value,
                        residual,
                    },
                lineage,
                evidence,
            } => Ok(Self::DetachedCandidateResult {
                trajectory: trajectory.clone(),
                subject: subject.clone(),
                sanitizer: sanitizer.clone(),
                dispatch: dispatch.clone(),
                source: *source,
                from: from.clone(),
                label: value.label.clone(),
                at: value.body.at().unwrap_or(at),
                len: value.body.len(),
                digest: value.body.digest(),
                residual: residual.clone(),
                lineage: lineage.clone(),
                evidence: evidence.clone(),
            }),
            other => {
                if other.has_detached() {
                    return Err(CheckpointError::UnexpectedDetachedFact { seq, fact: fact_index });
                }
                Ok(Self::Fact(other.clone()))
            }
        }
    }

    pub fn into_fact(self) -> Fact {
        match self {
            Self::Fact(fact) => fact,
            Self::DetachedValueAdmitted {
                trajectory,
                label,
                at,
                len,
                digest,
                provenance,
            } => Fact::ValueAdmitted {
                trajectory,
                value: LabeledValue::new(ValueBody::from_detached(at, len, digest), label),
                provenance,
            },
            Self::DetachedCandidateResult {
                trajectory,
                subject,
                sanitizer,
                dispatch,
                source,
                from,
                label,
                at,
                len,
                digest,
                residual,
                lineage,
                evidence,
            } => Fact::CandidateDerived {
                trajectory,
                subject,
                sanitizer,
                derived: DerivedCandidate::Result {
                    dispatch,
                    source,
                    from,
                    value: LabeledValue::new(ValueBody::from_detached(at, len, digest), label),
                    residual,
                },
                lineage,
                evidence,
            },
        }
    }

    /// Replace inline audience rosters on this record with digest-only references, collecting
    /// each unique resolved [`Roster`] into `rosters`.
    pub fn deflate_rosters(&mut self, rosters: &mut BTreeMap<RosterDigest, Roster>) -> Result<(), CheckpointError> {
        if let Some(evidence) = self.audience_evidence_mut() {
            deflate_evidence(evidence, rosters)?;
        }
        Ok(())
    }

    /// Re-attach resolved [`Roster`]s from `rosters` onto this record.
    pub fn inflate_rosters(&mut self, rosters: &HashMap<RosterDigest, Roster>) -> Result<(), CheckpointError> {
        if let Some(evidence) = self.audience_evidence_mut() {
            inflate_evidence(evidence, rosters)?;
        }
        Ok(())
    }

    fn audience_evidence_mut(&mut self) -> Option<&mut AudienceEvidence> {
        match self {
            Self::Fact(fact) => fact.audience_evidence_mut(),
            Self::DetachedValueAdmitted {
                provenance: Provenance::ProviderRun { evidence, .. },
                ..
            } => Some(evidence),
            Self::DetachedValueAdmitted { .. } => None,
            Self::DetachedCandidateResult { evidence, .. } => Some(evidence),
        }
    }
}

fn deflate_evidence(
    evidence: &mut AudienceEvidence,
    rosters: &mut BTreeMap<RosterDigest, Roster>,
) -> Result<(), CheckpointError> {
    for roster in evidence.rosters_mut() {
        let digest = roster.digest();
        if roster.readers().is_some() {
            rosters.entry(digest).or_insert_with(|| roster.clone());
        } else if !rosters.contains_key(&digest) {
            return Err(CheckpointError::UnresolvedRoster);
        }
        *roster = roster.by_digest();
    }
    Ok(())
}

fn inflate_evidence(
    evidence: &mut AudienceEvidence,
    rosters: &HashMap<RosterDigest, Roster>,
) -> Result<(), CheckpointError> {
    for roster in evidence.rosters_mut() {
        let Some(held) = rosters.get(&roster.digest()) else {
            return Err(CheckpointError::UnresolvedRoster);
        };
        if held.readers().is_none() {
            return Err(CheckpointError::UnresolvedRoster);
        }
        roster.share(held);
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct AdmittedValueRecord {
    trajectory: TrajectoryId,
    label: Label,
    provenance: Provenance,
    body: Option<CheckpointBody>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PreparedForkRecord {
    parent: TrajectoryId,
    snapshot: ForkSnapshot,
    return_policy: ReturnPolicy,
    kind: SpawnKind,
    denials: BTreeMap<CanonicalDigest, BTreeSet<AuthorityName>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct DecidedBatchRecord {
    trajectory: TrajectoryId,
    proposals: Vec<ResolvedCall>,
    spawn: Option<SpawnMark>,
    released: Vec<DispatchId>,
    #[serde(default, skip_serializing_if = "AudienceEvidence::is_empty")]
    evidence: AudienceEvidence,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    occurrence: Option<CallOccurrence>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct RecordedOfferRecord {
    trajectory: TrajectoryId,
    block: BlockId,
    call: CanonicalDigest,
    subject: SubjectKey,
    plan: ExecutableRemedyPlan,
    basis: PolicyBasis,
    #[serde(default, skip_serializing_if = "AudienceEvidence::is_empty")]
    evidence: AudienceEvidence,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    end: Option<OfferEnd>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
enum DerivedCandidateRecord {
    Call {
        source: RawResultDigest,
        from: OfferId,
        call: ResolvedCall,
        label: Label,
    },
    Result {
        dispatch: DispatchId,
        source: RawResultDigest,
        from: ConfinedFrom,
        label: Label,
        body: CheckpointBody,
        residual: Option<Narrowing>,
    },
    Return {
        source: RawResultDigest,
        value: LabeledValue,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct RecordedCandidateRecord {
    derived: DerivedCandidateRecord,
    lineage: SanitizerLineage,
    #[serde(default, skip_serializing_if = "AudienceEvidence::is_empty")]
    evidence: AudienceEvidence,
    generation: SubjectGeneration,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PreparedApprovalRecord {
    trajectory: TrajectoryId,
    call: ResolvedCall,
    plan: PlanId,
    acceptance: Option<Narrowing>,
    rulings: Vec<AuthorityEvidence>,
    output: Option<OutputRemedy>,
    return_policy: Option<ReturnPolicy>,
    deferral: bool,
    basis: PolicyBasis,
    #[serde(default, skip_serializing_if = "AudienceEvidence::is_empty")]
    evidence: AudienceEvidence,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    occurrence: Option<CallOccurrence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    carries: Option<OfferId>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
enum DeferralStandingRecord {
    Pending(ValueBody),
    Accepted,
    Discarded,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct DeferralRecord {
    label: Label,
    standing: DeferralStandingRecord,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PinnedReleaseRecord {
    terms: ReleaseTerms,
    emits: EffectSet,
    held: Option<Label>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct VersionsRecord {
    family: FamilyVersion,
    flows: Vec<(TrajectoryId, FlowVersion)>,
    generations: Vec<(SubjectKey, SubjectGeneration)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ProjectionRecord {
    position: u64,
    values: Vec<AdmittedValueRecord>,
    local: Vec<(TrajectoryId, Vec<ValueId>)>,
    local_label: Vec<(TrajectoryId, Label)>,
    effects: Vec<EffectKind>,
    open: Vec<DispatchId>,
    reservations: Vec<(DispatchId, EffectSet)>,
    origin_reservations: EffectSet,
    closed: Vec<(DispatchId, CloseKind)>,
    occurrences: Vec<((TrajectoryId, CanonicalDigest), u32)>,
    dispatch_calls: Vec<(DispatchId, ResolvedCall)>,
    receiving_bounds: Vec<(DispatchId, Label)>,
    sent_labels: Vec<(DispatchId, Label)>,
    pinned_releases: Vec<(DispatchId, PinnedReleaseRecord)>,
    dispatch_evidence: Vec<(DispatchId, AudienceEvidence)>,
    subject_dispatches: Vec<(SubjectKey, DispatchId)>,
    observations: Vec<(DispatchId, ObservedResult)>,
    prepared: Vec<(ForkId, PreparedForkRecord)>,
    bound: Vec<(ForkId, TrajectoryId)>,
    fork_of: Vec<(TrajectoryId, ForkId)>,
    child_returns: Vec<ReturnedChild>,
    returns_by: Vec<(TrajectoryId, u32)>,
    resumed_since_return: Vec<TrajectoryId>,
    resumed: Vec<(TrajectoryId, Label)>,
    ended: Vec<TrajectoryId>,
    deferrals: Vec<(ChildReturnId, DeferralRecord)>,
    bound_sanitizers: Vec<(DispatchId, SanitizerName)>,
    withheld_outputs: Vec<DispatchId>,
    admitted_results: Vec<DispatchId>,
    candidates: Vec<(SubjectKey, RecordedCandidateRecord)>,
    denials: Vec<(TrajectoryId, BTreeMap<CanonicalDigest, BTreeSet<AuthorityName>>)>,
    opening: Option<(TrajectoryId, Label)>,
    principal: Option<ReaderId>,
    auto_apply: AutoApply,
    decided: Vec<(ProposalBatchId, DecidedBatchRecord)>,
    admissions: Vec<(ProposalBatchId, Vec<ValueId>)>,
    offers: Vec<(OfferId, RecordedOfferRecord)>,
    approvals: Vec<(OfferId, PreparedApprovalRecord)>,
    unspent: Vec<OfferId>,
    versions: VersionsRecord,
}

/// Serializable checkpoint envelope for an [`EngineView`] whose eligible bodies have been detached
/// and whose audience rosters are deduplicated against a caller-supplied table.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EngineViewCheckpoint {
    projection: ProjectionRecord,
    stamp: Option<PolicyRevision>,
    chain: TrustChain,
    family: TrajectoryId,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StandaloneEngineViewCheckpoint {
    engine_version: String,
    rosters: Vec<Roster>,
    view: EngineViewCheckpoint,
}

fn map_to_vec<K: Clone + Ord, V: Clone>(map: &OrdMap<K, V>) -> Vec<(K, V)> {
    map.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
}

fn vec_to_map<K: Clone + Ord, V: Clone>(entries: Vec<(K, V)>) -> OrdMap<K, V> {
    entries.into_iter().collect()
}

fn set_to_vec<T: Clone + Ord>(set: &OrdSet<T>) -> Vec<T> {
    set.iter().cloned().collect()
}

fn vec_to_set<T: Clone + Ord>(entries: Vec<T>) -> OrdSet<T> {
    entries.into_iter().collect()
}

impl EngineViewCheckpoint {
    /// Build a body-detached checkpoint record from `view` and the `0..view.position()` batches
    /// that folded it, collecting deduplicated [`Roster`]s into `rosters`.
    pub fn from_view(
        view: &EngineView,
        batches: &[StampedBatch<'_>],
        rosters: &mut BTreeMap<RosterDigest, Roster>,
    ) -> Result<Self, CheckpointError> {
        let mut detached = view.clone();
        detached.detach_all_bodies(batches)?;

        let EngineView {
            projection,
            stamp,
            chain,
            family,
        } = detached;
        // Exhaustive destructuring: adding a field to `Projection` fails compilation here until
        // checkpoint encoding and decoding handle it explicitly.
        let Projection {
            position,
            values,
            local,
            local_label,
            effects,
            open,
            reservations,
            origin_reservations,
            closed,
            occurrences,
            dispatch_calls,
            receiving_bounds,
            sent_labels,
            pinned_releases,
            dispatch_evidence,
            subject_dispatches,
            observations,
            prepared,
            bound,
            fork_of,
            child_returns,
            returns_by,
            resumed_since_return,
            resumed,
            ended,
            deferrals,
            bound_sanitizers,
            withheld_outputs,
            admitted_results,
            candidates,
            denials,
            opening,
            principal,
            auto_apply,
            decided,
            admissions,
            offers,
            approvals,
            unspent,
            versions,
        } = projection;

        let mut encoded_values = Vec::with_capacity(values.len());
        for AdmittedValue {
            trajectory,
            label,
            mut provenance,
            body,
        } in values
        {
            if let Provenance::ProviderRun { evidence, .. } = &mut provenance {
                deflate_evidence(evidence, rosters)?;
            }
            let body = match body {
                Some(body) => Some(CheckpointBody::from_detached_required(&body)?),
                None => None,
            };
            encoded_values.push(AdmittedValueRecord {
                trajectory,
                label,
                provenance,
                body,
            });
        }

        let mut encoded_dispatch_evidence = Vec::with_capacity(dispatch_evidence.len());
        for (dispatch, mut evidence) in dispatch_evidence {
            deflate_evidence(&mut evidence, rosters)?;
            encoded_dispatch_evidence.push((dispatch, evidence));
        }

        let mut encoded_candidates = Vec::with_capacity(candidates.len());
        for (
            subject,
            RecordedCandidate {
                derived,
                lineage,
                mut evidence,
                generation,
            },
        ) in candidates
        {
            deflate_evidence(&mut evidence, rosters)?;
            let derived = match derived {
                DerivedCandidate::Call {
                    source,
                    from,
                    call,
                    label,
                } => DerivedCandidateRecord::Call {
                    source,
                    from,
                    call,
                    label,
                },
                DerivedCandidate::Result {
                    dispatch,
                    source,
                    from,
                    value,
                    residual,
                } => DerivedCandidateRecord::Result {
                    dispatch,
                    source,
                    from,
                    label: value.label,
                    body: CheckpointBody::from_detached_required(&value.body)?,
                    residual,
                },
                DerivedCandidate::Return { source, value } => {
                    if value.body.is_detached() {
                        return Err(CheckpointError::Malformed(
                            "return candidate body must remain inline".to_owned(),
                        ));
                    }
                    DerivedCandidateRecord::Return { source, value }
                }
            };
            encoded_candidates.push((
                subject,
                RecordedCandidateRecord {
                    derived,
                    lineage,
                    evidence,
                    generation,
                },
            ));
        }

        for returned in &child_returns {
            if returned.value.body.is_detached() {
                return Err(CheckpointError::Malformed(
                    "child return body must remain inline".to_owned(),
                ));
            }
        }

        let mut encoded_deferrals = Vec::with_capacity(deferrals.len());
        for (id, Deferral { label, standing }) in deferrals {
            let standing = match standing {
                DeferralStanding::Pending(body) => {
                    if body.is_detached() {
                        return Err(CheckpointError::Malformed(
                            "pending deferred return body must remain inline".to_owned(),
                        ));
                    }
                    DeferralStandingRecord::Pending(body)
                }
                DeferralStanding::Accepted => DeferralStandingRecord::Accepted,
                DeferralStanding::Discarded => DeferralStandingRecord::Discarded,
            };
            encoded_deferrals.push((id, DeferralRecord { label, standing }));
        }

        let mut encoded_decided = Vec::with_capacity(decided.len());
        for (
            batch_id,
            DecidedBatch {
                trajectory,
                payload: _,
                proposals,
                spawn,
                released,
                mut evidence,
                occurrence,
            },
        ) in decided
        {
            deflate_evidence(&mut evidence, rosters)?;
            encoded_decided.push((
                batch_id,
                DecidedBatchRecord {
                    trajectory,
                    proposals,
                    spawn,
                    released,
                    evidence,
                    occurrence,
                },
            ));
        }

        let mut encoded_offers = Vec::with_capacity(offers.len());
        for (
            offer_id,
            RecordedOffer {
                trajectory,
                block,
                call,
                subject,
                plan,
                basis,
                mut evidence,
                end,
            },
        ) in offers
        {
            deflate_evidence(&mut evidence, rosters)?;
            encoded_offers.push((
                offer_id,
                RecordedOfferRecord {
                    trajectory,
                    block,
                    call,
                    subject,
                    plan,
                    basis,
                    evidence,
                    end,
                },
            ));
        }

        let mut encoded_approvals = Vec::with_capacity(approvals.len());
        for (
            offer_id,
            PreparedApproval {
                trajectory,
                call,
                plan,
                acceptance,
                rulings,
                output,
                return_policy,
                deferral,
                basis,
                mut evidence,
                occurrence,
                carries,
            },
        ) in approvals
        {
            deflate_evidence(&mut evidence, rosters)?;
            encoded_approvals.push((
                offer_id,
                PreparedApprovalRecord {
                    trajectory,
                    call,
                    plan,
                    acceptance,
                    rulings,
                    output,
                    return_policy,
                    deferral,
                    basis,
                    evidence,
                    occurrence,
                    carries,
                },
            ));
        }

        let Versions {
            family: family_version,
            flows,
            generations,
        } = versions;

        Ok(EngineViewCheckpoint {
            projection: ProjectionRecord {
                position,
                values: encoded_values,
                local: local
                    .iter()
                    .map(|(k, v)| (k.clone(), v.iter().copied().collect()))
                    .collect(),
                local_label: map_to_vec(&local_label),
                effects: effects.into_iter().collect(),
                open: set_to_vec(&open),
                reservations: map_to_vec(&reservations),
                origin_reservations,
                closed: map_to_vec(&closed),
                occurrences: map_to_vec(&occurrences),
                dispatch_calls: map_to_vec(&dispatch_calls),
                receiving_bounds: map_to_vec(&receiving_bounds),
                sent_labels: map_to_vec(&sent_labels),
                pinned_releases: pinned_releases
                    .into_iter()
                    .map(|(id, PinnedRelease { terms, emits, held })| (id, PinnedReleaseRecord { terms, emits, held }))
                    .collect(),
                dispatch_evidence: encoded_dispatch_evidence,
                subject_dispatches: map_to_vec(&subject_dispatches),
                observations: map_to_vec(&observations),
                prepared: prepared
                    .into_iter()
                    .map(
                        |(
                            id,
                            PreparedFork {
                                parent,
                                snapshot,
                                return_policy,
                                kind,
                                denials,
                            },
                        )| {
                            (
                                id,
                                PreparedForkRecord {
                                    parent,
                                    snapshot,
                                    return_policy,
                                    kind,
                                    denials,
                                },
                            )
                        },
                    )
                    .collect(),
                bound: map_to_vec(&bound),
                fork_of: map_to_vec(&fork_of),
                child_returns: child_returns.into_iter().collect(),
                returns_by: map_to_vec(&returns_by),
                resumed_since_return: set_to_vec(&resumed_since_return),
                resumed: map_to_vec(&resumed),
                ended: set_to_vec(&ended),
                deferrals: encoded_deferrals,
                bound_sanitizers: map_to_vec(&bound_sanitizers),
                withheld_outputs: set_to_vec(&withheld_outputs),
                admitted_results: set_to_vec(&admitted_results),
                candidates: encoded_candidates,
                denials: map_to_vec(&denials),
                opening,
                principal,
                auto_apply,
                decided: encoded_decided,
                admissions: map_to_vec(&admissions),
                offers: encoded_offers,
                approvals: encoded_approvals,
                unspent: set_to_vec(&unspent),
                versions: VersionsRecord {
                    family: family_version,
                    flows: map_to_vec(&flows),
                    generations: map_to_vec(&generations),
                },
            },
            stamp,
            chain,
            family,
        })
    }

    /// Reconstruct the [`EngineView`], validating its trust chain and re-sharing resolved
    /// [`Roster`]s from `rosters`.
    pub fn into_view(self, rosters: &HashMap<RosterDigest, Roster>) -> Result<EngineView, CheckpointError> {
        let EngineViewCheckpoint {
            projection,
            stamp,
            chain,
            family,
        } = self;
        chain.validate()?;

        let ProjectionRecord {
            position,
            values,
            local,
            local_label,
            effects,
            open,
            reservations,
            origin_reservations,
            closed,
            occurrences,
            dispatch_calls,
            receiving_bounds,
            sent_labels,
            pinned_releases,
            dispatch_evidence,
            subject_dispatches,
            observations,
            prepared,
            bound,
            fork_of,
            child_returns,
            returns_by,
            resumed_since_return,
            resumed,
            ended,
            deferrals,
            bound_sanitizers,
            withheld_outputs,
            admitted_results,
            candidates,
            denials,
            opening,
            principal,
            auto_apply,
            decided,
            admissions,
            offers,
            approvals,
            unspent,
            versions,
        } = projection;

        let mut decoded_values = Vector::new();
        for AdmittedValueRecord {
            trajectory,
            label,
            mut provenance,
            body,
        } in values
        {
            if let Provenance::ProviderRun { evidence, .. } = &mut provenance {
                inflate_evidence(evidence, rosters)?;
            }
            decoded_values.push_back(AdmittedValue {
                trajectory,
                label,
                provenance,
                body: body.map(CheckpointBody::into_body),
            });
        }

        let mut decoded_dispatch_evidence = OrdMap::new();
        for (dispatch, mut evidence) in dispatch_evidence {
            inflate_evidence(&mut evidence, rosters)?;
            decoded_dispatch_evidence.insert(dispatch, evidence);
        }

        let mut decoded_candidates = OrdMap::new();
        for (
            subject,
            RecordedCandidateRecord {
                derived,
                lineage,
                mut evidence,
                generation,
            },
        ) in candidates
        {
            inflate_evidence(&mut evidence, rosters)?;
            let derived = match derived {
                DerivedCandidateRecord::Call {
                    source,
                    from,
                    call,
                    label,
                } => DerivedCandidate::Call {
                    source,
                    from,
                    call,
                    label,
                },
                DerivedCandidateRecord::Result {
                    dispatch,
                    source,
                    from,
                    label,
                    body,
                    residual,
                } => DerivedCandidate::Result {
                    dispatch,
                    source,
                    from,
                    value: LabeledValue::new(body.into_body(), label),
                    residual,
                },
                DerivedCandidateRecord::Return { source, value } => DerivedCandidate::Return { source, value },
            };
            decoded_candidates.insert(
                subject,
                RecordedCandidate {
                    derived,
                    lineage,
                    evidence,
                    generation,
                },
            );
        }

        let mut decoded_decided = OrdMap::new();
        for (
            batch_id,
            DecidedBatchRecord {
                trajectory,
                proposals,
                spawn,
                released,
                mut evidence,
                occurrence,
            },
        ) in decided
        {
            inflate_evidence(&mut evidence, rosters)?;
            let payload = CanonicalDigest::of_batch(&proposals, spawn);
            decoded_decided.insert(
                batch_id,
                DecidedBatch {
                    trajectory,
                    payload,
                    proposals,
                    spawn,
                    released,
                    evidence,
                    occurrence,
                },
            );
        }

        let mut decoded_offers = OrdMap::new();
        for (
            offer_id,
            RecordedOfferRecord {
                trajectory,
                block,
                call,
                subject,
                plan,
                basis,
                mut evidence,
                end,
            },
        ) in offers
        {
            inflate_evidence(&mut evidence, rosters)?;
            decoded_offers.insert(
                offer_id,
                RecordedOffer {
                    trajectory,
                    block,
                    call,
                    subject,
                    plan,
                    basis,
                    evidence,
                    end,
                },
            );
        }

        let mut decoded_approvals = OrdMap::new();
        for (
            offer_id,
            PreparedApprovalRecord {
                trajectory,
                call,
                plan,
                acceptance,
                rulings,
                output,
                return_policy,
                deferral,
                basis,
                mut evidence,
                occurrence,
                carries,
            },
        ) in approvals
        {
            inflate_evidence(&mut evidence, rosters)?;
            decoded_approvals.insert(
                offer_id,
                PreparedApproval {
                    trajectory,
                    call,
                    plan,
                    acceptance,
                    rulings,
                    output,
                    return_policy,
                    deferral,
                    basis,
                    evidence,
                    occurrence,
                    carries,
                },
            );
        }

        let VersionsRecord {
            family: family_version,
            flows,
            generations,
        } = versions;

        Ok(EngineView {
            projection: Projection {
                position,
                values: decoded_values,
                local: local
                    .into_iter()
                    .map(|(k, v)| (k, v.into_iter().collect::<Vector<ValueId>>()))
                    .collect(),
                local_label: vec_to_map(local_label),
                effects: effects.into_iter().collect(),
                open: vec_to_set(open),
                reservations: vec_to_map(reservations),
                origin_reservations,
                closed: vec_to_map(closed),
                occurrences: vec_to_map(occurrences),
                dispatch_calls: vec_to_map(dispatch_calls),
                receiving_bounds: vec_to_map(receiving_bounds),
                sent_labels: vec_to_map(sent_labels),
                pinned_releases: pinned_releases
                    .into_iter()
                    .map(|(id, PinnedReleaseRecord { terms, emits, held })| (id, PinnedRelease { terms, emits, held }))
                    .collect(),
                dispatch_evidence: decoded_dispatch_evidence,
                subject_dispatches: vec_to_map(subject_dispatches),
                observations: vec_to_map(observations),
                prepared: prepared
                    .into_iter()
                    .map(
                        |(
                            id,
                            PreparedForkRecord {
                                parent,
                                snapshot,
                                return_policy,
                                kind,
                                denials,
                            },
                        )| {
                            (
                                id,
                                PreparedFork {
                                    parent,
                                    snapshot,
                                    return_policy,
                                    kind,
                                    denials,
                                },
                            )
                        },
                    )
                    .collect(),
                bound: vec_to_map(bound),
                fork_of: vec_to_map(fork_of),
                child_returns: child_returns.into_iter().collect(),
                returns_by: vec_to_map(returns_by),
                resumed_since_return: vec_to_set(resumed_since_return),
                resumed: vec_to_map(resumed),
                ended: vec_to_set(ended),
                deferrals: deferrals
                    .into_iter()
                    .map(|(id, DeferralRecord { label, standing })| {
                        let standing = match standing {
                            DeferralStandingRecord::Pending(body) => DeferralStanding::Pending(body),
                            DeferralStandingRecord::Accepted => DeferralStanding::Accepted,
                            DeferralStandingRecord::Discarded => DeferralStanding::Discarded,
                        };
                        (id, Deferral { label, standing })
                    })
                    .collect(),
                bound_sanitizers: vec_to_map(bound_sanitizers),
                withheld_outputs: vec_to_set(withheld_outputs),
                admitted_results: vec_to_set(admitted_results),
                candidates: decoded_candidates,
                denials: vec_to_map(denials),
                opening,
                principal,
                auto_apply,
                decided: decoded_decided,
                admissions: vec_to_map(admissions),
                offers: decoded_offers,
                approvals: decoded_approvals,
                unspent: vec_to_set(unspent),
                versions: Versions {
                    family: family_version,
                    flows: vec_to_map(flows),
                    generations: vec_to_map(generations),
                },
            },
            stamp,
            chain,
            family,
        })
    }
}

impl EngineView {
    /// Detach every eligible tool-result, provider-run, and confined-result [`ValueBody`] in this
    /// view (`threshold = 0`) using each record's `(seq, fact)` position in `batches`.
    pub fn detach_all_bodies(&mut self, batches: &[StampedBatch<'_>]) -> Result<(), CheckpointError> {
        let batch_count = batches.len() as u64;
        if batch_count != self.position() {
            return Err(CheckpointError::BatchCountMismatch {
                view_position: self.position(),
                batches: batch_count,
            });
        }
        let mut value_idx = 0usize;
        let mut candidate_positions: BTreeMap<SubjectKey, BodyAt> = BTreeMap::new();
        for (seq, batch) in batches.iter().enumerate() {
            for (fact_idx, fact) in batch.facts.iter().enumerate() {
                let at = BodyAt {
                    seq: seq as u64,
                    fact: fact_idx as u32,
                };
                match fact {
                    Fact::ValueAdmitted { provenance, .. } => {
                        if matches!(
                            provenance,
                            Provenance::ToolResult { .. } | Provenance::ProviderRun { .. }
                        ) && let Some(admitted) = self.projection.values.get_mut(value_idx)
                            && let Some(body) = &mut admitted.body
                        {
                            body.detach(at);
                        }
                        value_idx += 1;
                    }
                    Fact::CandidateDerived {
                        subject,
                        derived: DerivedCandidate::Result { .. },
                        ..
                    } => {
                        candidate_positions.insert(subject.clone(), at);
                    }
                    _ => {}
                }
            }
        }
        if value_idx != self.projection.values.len() {
            return Err(CheckpointError::ValueCountMismatch {
                log_values: value_idx,
                view_values: self.projection.values.len(),
            });
        }
        for (subject, at) in candidate_positions {
            if let Some(candidate) = self.projection.candidates.get_mut(&subject)
                && let DerivedCandidate::Result { value, .. } = &mut candidate.derived
            {
                value.body.detach(at);
            }
        }
        Ok(())
    }

    /// Encode this view into standalone UTF-8 JSON checkpoint bytes with all eligible bodies
    /// detached at `threshold = 0`.
    pub fn to_checkpoint_bytes(&self, batches: &[StampedBatch<'_>]) -> Result<Vec<u8>, CheckpointError> {
        let mut rosters = BTreeMap::new();
        let view = EngineViewCheckpoint::from_view(self, batches, &mut rosters)?;
        let standalone = StandaloneEngineViewCheckpoint {
            engine_version: checkpoint_engine_version().to_owned(),
            rosters: rosters.into_values().collect(),
            view,
        };
        serde_json::to_vec(&standalone).map_err(|error| CheckpointError::Malformed(error.to_string()))
    }

    /// Decode an [`EngineView`] produced by [`EngineView::to_checkpoint_bytes`], refusing any
    /// version mismatch or invalid trust chain.
    pub fn from_checkpoint_bytes(bytes: &[u8]) -> Result<Self, CheckpointError> {
        let standalone: StandaloneEngineViewCheckpoint =
            serde_json::from_slice(bytes).map_err(|error| CheckpointError::Malformed(error.to_string()))?;
        let expected = checkpoint_engine_version();
        if standalone.engine_version != expected {
            return Err(CheckpointError::UnsupportedVersion {
                expected: expected.to_owned(),
                found: standalone.engine_version,
            });
        }
        let mut rosters = HashMap::with_capacity(standalone.rosters.len());
        for roster in standalone.rosters {
            if roster.readers().is_none() {
                return Err(CheckpointError::UnresolvedRoster);
            }
            rosters.insert(roster.digest(), roster);
        }
        standalone.view.into_view(&rosters)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authority::{Attends, Authority, DeclaredTransition, Mandate, Sanitizer, SanitizerPoints, Scope};
    use crate::contract::{
        AudienceRequirement, Delta, DeltaAudience, LabelRequirements, RecipientSpec, Requires, ToolAnnotation,
        ToolDeclaration,
    };
    use crate::engine::Engine;
    use crate::label::{Audience, DeclaredAudience};
    use crate::names::{MarkName, TagName};
    use crate::params::ToolParameters;
    use crate::profile::{
        BindingMode, DeploymentName, DeploymentPolicy, ExecutorClass, PolicyFileKey, ProfileDeclaration,
    };
    use crate::registry::RegistryConfig;
    use crate::transition::{
        ChildReport, ChildSubmission, EngineEvent, ForkBinding, OfferExecution, OfferOutcome, OutcomeBody,
        ProposalBatch, ProposedCall, ProviderResult, ReturnDecision, ReturnSettlement, ToolOutcome, ToolReport,
        ValidatedFactBatch,
    };
    use crate::value::{OfferNonce, ToolName};
    use proptest::prelude::*;

    fn nonce(seed: u8) -> OfferNonce {
        OfferNonce::new([seed; 32])
    }

    fn deployment() -> DeploymentName {
        DeploymentName::new("checkpoint-suite")
    }

    fn build_policy(ranks: Vec<&str>) -> DeploymentPolicy {
        let trust_chain = TrustChain::new(ranks.into_iter().map(str::to_owned).collect());
        let untrusted = trust_chain.rank_of("untrusted").expect("untrusted rank exists");
        let trusted = trust_chain.rank_of("trusted").expect("trusted rank exists");
        let mark = MarkName::new("review");
        let tag = TagName::new("external");

        let echo_tool = ToolDeclaration::Declared(ToolAnnotation {
            description: None,
            name: ToolName::new("echo_tool"),
            tags: vec![],
            delta: Delta::NONE,
            parameters: ToolParameters::open(),
            forwards: Delta::NONE,
            emits: EffectSet::new([EffectKind::new("echo.run")]).expect("unique effect"),
            requires: Requires::default(),
        });

        let read_secret = ToolDeclaration::Declared(ToolAnnotation {
            description: None,
            name: ToolName::new("read_secret"),
            tags: vec![],
            delta: Delta {
                trust: Some(trusted),
                audience: Some(DeltaAudience::Static(DeclaredAudience::restricted([ReaderId::new(
                    "alice@example.com",
                )]))),
            },
            parameters: ToolParameters::open(),
            forwards: Delta::NONE,
            emits: EffectSet::new([EffectKind::new("read.secret")]).expect("unique effect"),
            requires: Requires::default(),
        });

        let fetch_web = ToolDeclaration::Declared(ToolAnnotation {
            description: None,
            name: ToolName::new("fetch_web"),
            tags: vec![tag.clone()],
            delta: Delta {
                trust: Some(untrusted),
                audience: Some(DeltaAudience::Static(DeclaredAudience::restricted([ReaderId::new(
                    "bob@example.com",
                )]))),
            },
            parameters: ToolParameters::open(),
            forwards: Delta::NONE,
            emits: EffectSet::default(),
            requires: Requires::default(),
        });

        let send_note = ToolDeclaration::Declared(ToolAnnotation {
            description: None,
            name: ToolName::new("send_note"),
            tags: vec![],
            delta: Delta::NONE,
            parameters: ToolParameters::open(),
            forwards: Delta::NONE,
            emits: EffectSet::new([EffectKind::new("egress")]).expect("unique effect"),
            requires: Requires {
                label: LabelRequirements {
                    trust_floor: Some(trusted),
                    audience: vec![AudienceRequirement::Includes(RecipientSpec::Static(
                        DeclaredAudience::Public,
                    ))],
                },
                history: vec![],
                attention: vec![mark.clone()],
            },
        });

        let spawn_worker = ToolDeclaration::Declared(ToolAnnotation {
            description: None,
            name: ToolName::new("spawn_worker"),
            tags: vec![],
            delta: Delta::NONE,
            parameters: ToolParameters::open(),
            forwards: Delta::NONE,
            emits: EffectSet::default(),
            requires: Requires::default(),
        });

        let provider_search = ToolDeclaration::Declared(ToolAnnotation {
            description: None,
            name: ToolName::new("web_search"),
            tags: vec![],
            delta: Delta {
                trust: Some(trusted),
                audience: None,
            },
            parameters: ToolParameters::open(),
            forwards: Delta::NONE,
            emits: EffectSet::new([EffectKind::new("provider.search")]).expect("unique effect"),
            requires: Requires::default(),
        });

        let reviewer = Authority {
            name: AuthorityName::new("reviewer"),
            scope: Scope::default(),
            except: vec![],
            hint: None,
            mandate: Mandate {
                trust_ceiling: Some(untrusted),
                reader_ceiling: Some(DeclaredAudience::restricted([ReaderId::new("alice@example.com")])),
                waivers: vec![],
                prior_waivers: vec![],
                attends: Attends::Named(vec![mark]),
            },
        };

        let scrubber = Sanitizer {
            name: SanitizerName::new("scrubber"),
            on: SanitizerPoints {
                input: false,
                output: true,
            },
            scope: Scope { tags: vec![tag] },
            transition: DeclaredTransition::Trust {
                from_floor: untrusted,
                to: trusted,
            },
            hint: None,
        };

        DeploymentPolicy {
            registry: RegistryConfig {
                trust_chain,
                audience: Default::default(),
                tools: vec![
                    echo_tool,
                    read_secret,
                    fetch_web,
                    send_note,
                    spawn_worker,
                    provider_search,
                ],
                annotators: vec![],
                authorities: vec![reviewer],
                sanitizers: vec![scrubber],
                recorders: BTreeMap::new(),
            },
            planner_cap: crate::registry::PlannerCap::default(),
            profile: ProfileDeclaration {
                starting_label: Label::new(trusted, Audience::public()),
                context_control: true,
                dispatch: ExecutorClass::Enforced,
                executor_exceptions: BTreeMap::from([(ToolName::new("web_search"), ExecutorClass::ProviderRun)]),
                confined_results: BTreeSet::from([ToolName::new("fetch_web")]),
                provider_surfaces: BTreeMap::new(),
                binding: BindingMode::Harness,
            },
        }
    }

    struct LogHistory {
        batches: Vec<(Option<PolicyRevision>, Vec<Fact>)>,
    }

    impl LogHistory {
        fn new() -> Self {
            Self { batches: Vec::new() }
        }

        fn record(&mut self, view: &mut EngineView, batch: ValidatedFactBatch) {
            view.advance(&batch).expect("sealed batch advances view");
            self.batches.push((batch.revision(), batch.into_unsealed()));
        }

        fn stamped(&self) -> Vec<StampedBatch<'_>> {
            self.batches
                .iter()
                .map(|(revision, facts)| StampedBatch {
                    revision: *revision,
                    facts: facts.as_slice(),
                })
                .collect()
        }
    }

    #[test]
    fn checkpoint_detaches_all_tool_and_provider_outputs_and_extends_identically_to_replay() {
        let engine_v1 = Engine::open(build_policy(vec!["untrusted", "trusted"]))
            .expect("v1 policy compiles")
            .at(deployment(), PolicyRevision::new(1));
        let engine_v2 = Engine::open(build_policy(vec!["untrusted", "reviewed", "trusted"]))
            .expect("v2 policy with inserted rank compiles")
            .at(deployment(), PolicyRevision::new(2));

        let root = TrajectoryId::new("family-root");
        let opening = engine_v1
            .open_trajectory(
                &root,
                PolicyFileKey::of(b"policy-v1"),
                Some(ReaderId::new("owner@example.com")),
                Default::default(),
            )
            .expect("opening seals");

        let mut history = LogHistory::new();
        let mut view = EngineView::validated(Projection::empty(0), &engine_v1, root.clone());
        history.record(&mut view, opening);

        // 1. Provider-run result (< 4 KiB) + released tool call (`read_secret`) + blocked call (`send_note`).
        let small_provider_secret = "SMALL_PROVIDER_PAYLOAD_MARKER_7319";
        let small_tool_secret = "SMALL_TOOL_PAYLOAD_MARKER_9921";
        let large_tool_secret = format!("LARGE_TOOL_PAYLOAD_MARKER_{}", "X".repeat(6000));

        let step1 = engine_v1
            .handle(
                &view,
                EngineEvent::Proposals(ProposalBatch {
                    id: ProposalBatchId::new("b-1"),
                    trajectory: root.clone(),
                    provider_results: vec![ProviderResult {
                        tool: ToolName::new("web_search"),
                        body: ValueBody::new(small_provider_secret),
                    }],
                    proposals: vec![
                        ProposedCall {
                            tool: ToolName::new("echo_tool"),
                            arguments: br#"{"key":"alpha"}"#.to_vec(),
                            annotation: None,
                        },
                        ProposedCall {
                            tool: ToolName::new("read_secret"),
                            arguments: br#"{"secret":"vault"}"#.to_vec(),
                            annotation: None,
                        },
                        ProposedCall {
                            tool: ToolName::new("send_note"),
                            arguments: br#"{"to":"public"}"#.to_vec(),
                            annotation: None,
                        },
                    ],
                    spawn: None,
                    occurrence: None,
                    offer_nonce: nonce(1),
                    evidence: vec![],
                    audience: AudienceEvidence::default(),
                }),
            )
            .expect("proposals decide");
        let (echo_dispatch, secret_accept_offer) = match &step1.follow_up {
            crate::transition::FollowUp::Proposals { released, blocked, .. } => {
                assert_eq!(released.len(), 1);
                assert_eq!(blocked.len(), 2);
                (released[0].dispatch.clone(), blocked[0].offers[0].0)
            }
            other => panic!("expected proposals follow-up, got {other:?}"),
        };
        history.record(&mut view, step1.append.expect("batch appended"));

        // Prepare an unspent call approval on `read_secret` so `offers`, `approvals`, and `unspent`
        // all hold live records across the checkpoint!
        let prep_secret = engine_v1
            .handle(
                &view,
                EngineEvent::ExecuteOffer(OfferExecution {
                    trajectory: root.clone(),
                    offer: secret_accept_offer,
                    initiator: appa_runtime_api::Initiator::Agent,
                    outcome: OfferOutcome::Approved(vec![]),
                    return_policy: None,
                    occurrence: None,
                    offer_nonce: nonce(19),
                    audience: AudienceEvidence::default(),
                }),
            )
            .expect("read_secret narrowing approval prepares");
        history.record(&mut view, prep_secret.append.expect("approval batch appended"));

        // 2. Complete `echo_tool` with a SMALL (< 4 KiB) payload that stays inline in L1 memory
        //    but MUST be detached in the persisted checkpoint (`Option A`, threshold = 0).
        let step2 = engine_v1
            .handle(
                &view,
                EngineEvent::Outcome(ToolReport {
                    dispatch: echo_dispatch,
                    outcome: ToolOutcome::Success {
                        body: OutcomeBody::Available(ValueBody::new(small_tool_secret)),
                    },
                    evidence: vec![],
                    offer_nonce: nonce(2),
                    audience: AudienceEvidence::default(),
                }),
            )
            .expect("small tool outcome decides");
        history.record(&mut view, step2.append.expect("outcome batch appended"));

        // 3. Propose `fetch_web`, approve its `Sanitize(scrubber)` plan, release it alongside an
        //    in-flight `echo_tool`, and report a LARGE (>= 4 KiB) sanitized output that leaves an
        //    audience residual so a live `DerivedCandidate::Result` stands in `Projection.candidates`
        //    across the checkpoint!
        let fetch_block = engine_v1
            .handle(
                &view,
                EngineEvent::Proposals(ProposalBatch {
                    id: ProposalBatchId::new("b-2-block"),
                    trajectory: root.clone(),
                    provider_results: vec![],
                    proposals: vec![ProposedCall {
                        tool: ToolName::new("fetch_web"),
                        arguments: br#"{"url":"https://example.com/a"}"#.to_vec(),
                        annotation: None,
                    }],
                    spawn: None,
                    occurrence: None,
                    offer_nonce: nonce(3),
                    evidence: vec![],
                    audience: AudienceEvidence::default(),
                }),
            )
            .expect("fetch proposal blocks with remedies");
        let sanitize_offer = match &fetch_block.follow_up {
            crate::transition::FollowUp::Proposals { blocked, .. } => {
                blocked[0]
                    .offers
                    .iter()
                    .find(|(_, plan_id)| {
                        blocked[0]
                            .block
                            .plans
                            .iter()
                            .filter_map(crate::plan::RemedyPlan::executable)
                            .any(|plan| {
                                plan.id == *plan_id
                                    && plan
                                        .steps
                                        .contains(&crate::plan::RemedyStep::Sanitize(SanitizerName::new("scrubber")))
                            })
                    })
                    .expect("sanitize plan offered")
                    .0
            }
            other => panic!("expected blocked fetch call, got {other:?}"),
        };
        history.record(&mut view, fetch_block.append.expect("fetch block appended"));

        let approve_sanitize = engine_v1
            .handle(
                &view,
                EngineEvent::ExecuteOffer(OfferExecution {
                    trajectory: root.clone(),
                    offer: sanitize_offer,
                    initiator: appa_runtime_api::Initiator::Agent,
                    outcome: OfferOutcome::Approved(vec![]),
                    return_policy: None,
                    occurrence: None,
                    offer_nonce: nonce(31),
                    audience: AudienceEvidence::default(),
                }),
            )
            .expect("sanitize offer prepares approval");
        history.record(&mut view, approve_sanitize.append.expect("sanitize approval appended"));

        let step3_fetch = engine_v1
            .handle(
                &view,
                EngineEvent::Proposals(ProposalBatch {
                    id: ProposalBatchId::new("b-2-fetch"),
                    trajectory: root.clone(),
                    provider_results: vec![],
                    proposals: vec![ProposedCall {
                        tool: ToolName::new("fetch_web"),
                        arguments: br#"{"url":"https://example.com/a"}"#.to_vec(),
                        annotation: None,
                    }],
                    spawn: None,
                    occurrence: None,
                    offer_nonce: nonce(32),
                    evidence: vec![],
                    audience: AudienceEvidence::default(),
                }),
            )
            .expect("approved fetch decides");
        let fetch_done = match &step3_fetch.follow_up {
            crate::transition::FollowUp::Proposals { released, .. } => {
                assert_eq!(released.len(), 1, "fetch_web must release: {:?}", step3_fetch.follow_up);
                released[0].dispatch.clone()
            }
            other => panic!("expected released fetch, got {other:?}"),
        };
        history.record(&mut view, step3_fetch.append.expect("fetch opening appended"));

        let step3_inflight = engine_v1
            .handle(
                &view,
                EngineEvent::Proposals(ProposalBatch {
                    id: ProposalBatchId::new("b-2-inflight"),
                    trajectory: root.clone(),
                    provider_results: vec![],
                    proposals: vec![ProposedCall {
                        tool: ToolName::new("echo_tool"),
                        arguments: br#"{"inflight":true}"#.to_vec(),
                        annotation: None,
                    }],
                    spawn: None,
                    occurrence: None,
                    offer_nonce: nonce(33),
                    evidence: vec![],
                    audience: AudienceEvidence::default(),
                }),
            )
            .expect("inflight echo decides");
        let fetch_inflight = match &step3_inflight.follow_up {
            crate::transition::FollowUp::Proposals { released, .. } => {
                assert_eq!(
                    released.len(),
                    1,
                    "echo_tool must release: {:?}",
                    step3_inflight.follow_up
                );
                released[0].dispatch.clone()
            }
            other => panic!("expected released inflight echo, got {other:?}"),
        };
        history.record(&mut view, step3_inflight.append.expect("inflight opening appended"));

        let raw_large = ValueBody::new("RAW_UNTRUSTED_WEB_BODY");
        let step4 = engine_v1
            .handle(
                &view,
                EngineEvent::Outcome(ToolReport {
                    dispatch: fetch_done,
                    outcome: ToolOutcome::Success {
                        body: OutcomeBody::Available(raw_large.clone()),
                    },
                    evidence: vec![crate::transition::Evidence::Sanitizer {
                        sanitizer: SanitizerName::new("scrubber"),
                        source: raw_large.digest(),
                        derived: ValueBody::new(large_tool_secret.clone()),
                    }],
                    offer_nonce: nonce(4),
                    audience: AudienceEvidence::default(),
                }),
            )
            .expect("confined outcome stages candidate with audience residual");
        assert!(
            matches!(
                step4.follow_up,
                crate::transition::FollowUp::Outcome(crate::transition::OutcomeFollowUp::Staged(_))
            ),
            "expected staged DerivedCandidate::Result"
        );
        history.record(&mut view, step4.append.expect("confined stage appended"));

        // 4. Marked deferred single spawn -> execute return-declaration offer -> release -> bind child -> deferred return.
        let spawn_block = engine_v1
            .handle(
                &view,
                EngineEvent::Proposals(ProposalBatch {
                    id: ProposalBatchId::new("b-spawn-1"),
                    trajectory: root.clone(),
                    provider_results: vec![],
                    proposals: vec![ProposedCall {
                        tool: ToolName::new("spawn_worker"),
                        arguments: br#"{"task":"summarize"}"#.to_vec(),
                        annotation: None,
                    }],
                    spawn: Some(SpawnMark::deferred(0)),
                    occurrence: Some(CallOccurrence::new("call-spawn-1")),
                    offer_nonce: nonce(5),
                    evidence: vec![],
                    audience: AudienceEvidence::default(),
                }),
            )
            .expect("marked spawn blocks for return declaration");
        let decl_offer = match &spawn_block.follow_up {
            crate::transition::FollowUp::Proposals { blocked, .. } => blocked[0].offers[0].0,
            other => panic!("expected blocked spawn, got {other:?}"),
        };
        history.record(&mut view, spawn_block.append.expect("spawn block appended"));

        let approve_spawn = engine_v1
            .handle(
                &view,
                EngineEvent::ExecuteOffer(OfferExecution {
                    trajectory: root.clone(),
                    offer: decl_offer,
                    initiator: appa_runtime_api::Initiator::AutoApply,
                    outcome: OfferOutcome::Approved(vec![]),
                    return_policy: Some(ReturnPolicy::Deferred),
                    occurrence: Some(CallOccurrence::new("call-spawn-1")),
                    offer_nonce: nonce(6),
                    audience: AudienceEvidence::default(),
                }),
            )
            .expect("spawn declaration executes");
        history.record(&mut view, approve_spawn.append.expect("spawn approval appended"));

        let release_spawn = engine_v1
            .handle(
                &view,
                EngineEvent::Proposals(ProposalBatch {
                    id: ProposalBatchId::new("b-spawn-2"),
                    trajectory: root.clone(),
                    provider_results: vec![],
                    proposals: vec![ProposedCall {
                        tool: ToolName::new("spawn_worker"),
                        arguments: br#"{"task":"summarize"}"#.to_vec(),
                        annotation: None,
                    }],
                    spawn: Some(SpawnMark::deferred(0)),
                    occurrence: Some(CallOccurrence::new("call-spawn-1")),
                    offer_nonce: nonce(7),
                    evidence: vec![],
                    audience: AudienceEvidence::default(),
                }),
            )
            .expect("approved spawn releases");
        let fork_id = match &release_spawn.follow_up {
            crate::transition::FollowUp::Proposals { released, .. } => released[0].fork.clone().expect("fork id"),
            other => panic!("expected released spawn, got {other:?}"),
        };
        history.record(&mut view, release_spawn.append.expect("spawn release appended"));

        let child = TrajectoryId::new("child-1");
        let bind_child = engine_v1
            .handle(
                &view,
                EngineEvent::BindFork(ForkBinding {
                    fork: fork_id.clone(),
                    child: child.clone(),
                }),
            )
            .expect("child binds");
        history.record(&mut view, bind_child.append.expect("fork open appended"));

        // Child accepts `fetch_web`'s narrowing at proposal time so its return narrows the parent
        // and freezes as a pending Deferral (whose body MUST remain inline across checkpointing).
        let child_block = engine_v1
            .handle(
                &view,
                EngineEvent::Proposals(ProposalBatch {
                    id: ProposalBatchId::new("b-child-fetch-block"),
                    trajectory: child.clone(),
                    provider_results: vec![],
                    proposals: vec![ProposedCall {
                        tool: ToolName::new("fetch_web"),
                        arguments: br#"{"url":"https://untrusted.example/child"}"#.to_vec(),
                        annotation: None,
                    }],
                    spawn: None,
                    occurrence: None,
                    offer_nonce: nonce(8),
                    evidence: vec![],
                    audience: AudienceEvidence::default(),
                }),
            )
            .expect("child fetch blocks for narrowing");
        let child_accept_offer = match &child_block.follow_up {
            crate::transition::FollowUp::Proposals { blocked, .. } => {
                blocked[0]
                    .offers
                    .iter()
                    .find(|(_, plan_id)| {
                        blocked[0]
                            .block
                            .plans
                            .iter()
                            .filter_map(crate::plan::RemedyPlan::executable)
                            .any(|plan| {
                                plan.id == *plan_id
                                    && plan.required.is_empty()
                                    && plan
                                        .steps
                                        .iter()
                                        .all(|step| matches!(step, crate::plan::RemedyStep::Accept(_)))
                            })
                    })
                    .expect("plain accept plan offered")
                    .0
            }
            other => panic!("expected child blocked fetch, got {other:?}"),
        };
        history.record(&mut view, child_block.append.expect("child block appended"));

        let child_approve = engine_v1
            .handle(
                &view,
                EngineEvent::ExecuteOffer(OfferExecution {
                    trajectory: child.clone(),
                    offer: child_accept_offer,
                    initiator: appa_runtime_api::Initiator::Agent,
                    outcome: OfferOutcome::Approved(vec![]),
                    return_policy: None,
                    occurrence: None,
                    offer_nonce: nonce(81),
                    audience: AudienceEvidence::default(),
                }),
            )
            .expect("child approves narrowing");
        history.record(&mut view, child_approve.append.expect("child approval appended"));

        let child_fetch = engine_v1
            .handle(
                &view,
                EngineEvent::Proposals(ProposalBatch {
                    id: ProposalBatchId::new("b-child-fetch"),
                    trajectory: child.clone(),
                    provider_results: vec![],
                    proposals: vec![ProposedCall {
                        tool: ToolName::new("fetch_web"),
                        arguments: br#"{"url":"https://untrusted.example/child"}"#.to_vec(),
                        annotation: None,
                    }],
                    spawn: None,
                    occurrence: None,
                    offer_nonce: nonce(82),
                    evidence: vec![],
                    audience: AudienceEvidence::default(),
                }),
            )
            .expect("child fetch releases");
        let child_dispatch = match &child_fetch.follow_up {
            crate::transition::FollowUp::Proposals { released, .. } => released[0].dispatch.clone(),
            other => panic!("expected child release, got {other:?}"),
        };
        history.record(&mut view, child_fetch.append.expect("child fetch open appended"));

        let child_done = engine_v1
            .handle(
                &view,
                EngineEvent::Outcome(ToolReport {
                    dispatch: child_dispatch,
                    outcome: ToolOutcome::Success {
                        body: OutcomeBody::Available(ValueBody::new("CHILD_TOOL_BODY_SECRET_4412")),
                    },
                    evidence: vec![],
                    offer_nonce: nonce(9),
                    audience: AudienceEvidence::default(),
                }),
            )
            .expect("child outcome admits");
        history.record(&mut view, child_done.append.expect("child outcome appended"));

        let deferred_return_text = "DEFERRED_CHILD_SUMMARY_INLINE";
        let child_stop = engine_v1
            .handle(
                &view,
                EngineEvent::ChildReturn(ChildReport {
                    child: child.clone(),
                    fork: fork_id,
                    submission: ChildSubmission::Value {
                        body: ValueBody::new(deferred_return_text),
                    },
                    evidence: vec![],
                    audience: AudienceEvidence::default(),
                }),
            )
            .expect("child return freezes as deferred");
        assert_eq!(
            child_stop.follow_up,
            crate::transition::FollowUp::Child(crate::transition::ChildFollowUp::Deferred)
        );
        history.record(&mut view, child_stop.append.expect("deferred return appended"));

        // --- CHECKPOINT HERE (at v1, with open dispatch, confined candidate, pending offers, pending deferred return) ---
        let prefix_batches = history.stamped();
        let checkpoint_bytes = view
            .to_checkpoint_bytes(&prefix_batches)
            .expect("EngineView encodes to checkpoint bytes");
        let serialized_text = std::str::from_utf8(&checkpoint_bytes).expect("JSON checkpoint is UTF-8");

        // Zero tool/provider/confined result payloads (neither < 4 KiB nor >= 4 KiB) appear in the checkpoint!
        assert!(
            !serialized_text.contains(small_provider_secret),
            "small provider-run body must be detached from checkpoint"
        );
        assert!(
            !serialized_text.contains(small_tool_secret),
            "small (< 4 KiB) tool result body must be detached from checkpoint"
        );
        assert!(
            !serialized_text.contains("LARGE_TOOL_PAYLOAD_MARKER_"),
            "large (>= 4 KiB) confined candidate body must be detached from checkpoint"
        );
        assert!(
            !serialized_text.contains("CHILD_TOOL_BODY_SECRET_4412"),
            "child tool result body must be detached from checkpoint"
        );
        // Meanwhile, the pending deferred child return stays inline so parent settlement needs no body hydration.
        assert!(
            serialized_text.contains(deferred_return_text),
            "pending deferred child return stays inline"
        );

        // Also verify CheckpointFact detaches 100% of tool/provider/confined-result facts in the log prefix!
        let mut checkpoint_facts = Vec::new();
        for (seq, batch) in prefix_batches.iter().enumerate() {
            for (idx, fact) in batch.facts.iter().enumerate() {
                checkpoint_facts
                    .push(CheckpointFact::from_fact_detached(fact, seq as u64, idx as u32).expect("fact converts"));
            }
        }
        let facts_json = serde_json::to_string(&checkpoint_facts).expect("checkpoint facts serialize");
        assert!(!facts_json.contains(small_provider_secret));
        assert!(!facts_json.contains(small_tool_secret));
        assert!(!facts_json.contains("LARGE_TOOL_PAYLOAD_MARKER_"));
        assert!(!facts_json.contains("CHILD_TOOL_BODY_SECRET_4412"));

        let restored = EngineView::from_checkpoint_bytes(&checkpoint_bytes).expect("checkpoint decodes");
        assert_eq!(restored, view, "restored detached EngineView equals live EngineView");

        // Verify < 4 KiB detached bodies inside `restored` rehydrate cleanly via `attach_body` and reject mismatches.
        let small_tool_at = restored
            .projection
            .values
            .iter()
            .find_map(|admitted| {
                admitted
                    .body
                    .as_ref()
                    .filter(|body| body.digest() == RawResultDigest::of(small_tool_secret.as_bytes()))
                    .and_then(ValueBody::at)
            })
            .expect("small tool body is detached at its exact log position");
        let mut hydrated = restored.clone();
        assert!(
            hydrated
                .attach_body(small_tool_at, small_tool_secret.into())
                .expect("valid small body attaches")
        );
        assert!(
            restored
                .clone()
                .attach_body(small_tool_at, "wrong bytes".into())
                .is_err(),
            "tampered body text is refused by digest+len check"
        );

        // --- EXTEND ACROSS POLICY REVISION v2 (trust-chain crossing + settling in-flight dispatch + settling deferred return) ---
        let checkpoint_pos = history.batches.len();

        let close_inflight = engine_v2
            .handle(
                &engine_v2
                    .extend(view.clone(), &[], &[&engine_v1])
                    .expect("crosses to v2"),
                EngineEvent::Outcome(ToolReport {
                    dispatch: fetch_inflight,
                    outcome: ToolOutcome::Failure,
                    evidence: vec![],
                    offer_nonce: nonce(11),
                    audience: AudienceEvidence::default(),
                }),
            )
            .expect("in-flight dispatch closes under v2");
        let mut live_v2 = engine_v2.extend(view, &[], &[&engine_v1]).expect("crosses to v2");
        history.record(&mut live_v2, close_inflight.append.expect("close appended"));

        let settle_deferred = engine_v2
            .handle(
                &live_v2,
                EngineEvent::SettleReturn(ReturnSettlement {
                    trajectory: root.clone(),
                    id: ChildReturnId::new(child, 0),
                    decision: ReturnDecision::Accept,
                }),
            )
            .expect("pending deferred return settles under v2");
        history.record(&mut live_v2, settle_deferred.append.expect("settlement appended"));

        let all_stamped = history.stamped();
        let extended_from_checkpoint = engine_v2
            .extend(restored, &all_stamped[checkpoint_pos..], &[&engine_v1])
            .expect("checkpoint view extends across v2 tail batches");
        let full_replay = engine_v2
            .replay(&root, &all_stamped, &[&engine_v1])
            .expect("full Fact-0 replay succeeds");

        assert_eq!(
            extended_from_checkpoint, full_replay,
            "extending restored checkpoint across tail batches and policy crossing equals full Fact-0 replay"
        );
        assert_eq!(extended_from_checkpoint, live_v2);
    }

    #[test]
    fn checkpoint_refuses_mismatched_engine_version_and_invalid_trust_chain() {
        let engine = Engine::open(build_policy(vec!["untrusted", "trusted"]))
            .expect("policy compiles")
            .at(deployment(), PolicyRevision::new(1));
        let root = TrajectoryId::new("version-root");
        let opening = engine
            .open_trajectory(&root, PolicyFileKey::of(b"p"), None, Default::default())
            .expect("opening seals");
        let mut history = LogHistory::new();
        let mut view = EngineView::validated(Projection::empty(0), &engine, root);
        history.record(&mut view, opening);

        let bytes = view
            .to_checkpoint_bytes(&history.stamped())
            .expect("checkpoint serializes");

        let mut wrong_version: serde_json::Value = serde_json::from_slice(&bytes).expect("valid JSON");
        wrong_version["engine_version"] = serde_json::Value::String("appa-checkpoint-v1:0.0.0:deadbeef".to_owned());
        let err = EngineView::from_checkpoint_bytes(&serde_json::to_vec(&wrong_version).unwrap()).unwrap_err();
        assert!(matches!(err, CheckpointError::UnsupportedVersion { .. }));

        let mut empty_chain: serde_json::Value = serde_json::from_slice(&bytes).expect("valid JSON");
        empty_chain["view"]["chain"]["ranks"] = serde_json::json!([]);
        let err = EngineView::from_checkpoint_bytes(&serde_json::to_vec(&empty_chain).unwrap()).unwrap_err();
        assert!(matches!(err, CheckpointError::InvalidTrustChain(_)));
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(32))]
        #[test]
        fn prop_checkpoint_at_any_cut_point_extends_to_full_replay(
            payload_sizes in prop::collection::vec(0usize..6000, 2..12),
            cut_ratio in 1usize..100,
        ) {
            let engine = Engine::open(build_policy(vec!["untrusted", "trusted"]))
                .expect("policy compiles")
                .at(deployment(), PolicyRevision::new(1));
            let root = TrajectoryId::new("prop-root");
            let opening = engine
                .open_trajectory(&root, PolicyFileKey::of(b"prop-policy"), None, Default::default())
                .expect("opening seals");

            let mut history = LogHistory::new();
            let mut view = EngineView::validated(Projection::empty(0), &engine, root.clone());
            history.record(&mut view, opening);

            for (idx, size) in payload_sizes.iter().copied().enumerate() {
                let proposal = engine
                    .handle(
                        &view,
                        EngineEvent::Proposals(ProposalBatch {
                            id: ProposalBatchId::new(format!("batch-{idx}")),
                            trajectory: root.clone(),
                            provider_results: if idx % 3 == 0 {
                                vec![ProviderResult {
                                    tool: ToolName::new("web_search"),
                                    body: ValueBody::new("P".repeat(size / 2)),
                                }]
                            } else {
                                vec![]
                            },
                            proposals: vec![ProposedCall {
                                tool: ToolName::new("echo_tool"),
                                arguments: format!(r#"{{"step":{idx}}}"#).into_bytes(),
                                annotation: None,
                            }],
                            spawn: None,
                            occurrence: None,
                            offer_nonce: nonce((idx as u8).wrapping_add(1)),
                            evidence: vec![],
                            audience: AudienceEvidence::default(),
                        }),
                    )
                    .expect("proposal decides");
                let dispatch = match &proposal.follow_up {
                    crate::transition::FollowUp::Proposals { released, .. } => released[0].dispatch.clone(),
                    other => panic!("unexpected follow-up: {other:?}"),
                };
                history.record(&mut view, proposal.append.expect("proposal batch"));

                // Leave some dispatches open across intermediate cuts, close most of them.
                if idx + 1 < payload_sizes.len() || idx % 2 == 0 {
                    let body = "T".repeat(size);
                    let outcome = engine
                        .handle(
                            &view,
                            EngineEvent::Outcome(ToolReport {
                                dispatch,
                                outcome: ToolOutcome::Success {
                                    body: OutcomeBody::Available(ValueBody::new(body)),
                                },
                                evidence: vec![],
                                offer_nonce: nonce((idx as u8).wrapping_add(101)),
                                audience: AudienceEvidence::default(),
                            }),
                        )
                        .expect("outcome decides");
                    history.record(&mut view, outcome.append.expect("outcome batch"));
                }
            }

            let all_stamped = history.stamped();
            let cut = 1 + ((all_stamped.len() - 1) * cut_ratio / 100);
            let cut_view = engine
                .replay(&root, &all_stamped[..cut], &[])
                .expect("prefix replays");

            let bytes = cut_view
                .to_checkpoint_bytes(&all_stamped[..cut])
                .expect("prefix checkpoints");
            // Verify zero non-empty tool or provider payload runs ("TTTT" / "PPPP") appear in the checkpoint.
            let encoded = std::str::from_utf8(&bytes).expect("UTF-8");
            prop_assert!(!encoded.contains("TTTT"));
            prop_assert!(!encoded.contains("PPPP"));

            let restored = EngineView::from_checkpoint_bytes(&bytes).expect("checkpoint restores");
            prop_assert_eq!(&restored, &cut_view);

            let extended = engine
                .extend(restored, &all_stamped[cut..], &[])
                .expect("checkpoint extends across tail");
            let full = engine
                .replay(&root, &all_stamped, &[])
                .expect("full replay succeeds");
            prop_assert_eq!(extended, full);
        }
    }
}
