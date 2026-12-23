//! The engine boundary: the one module that speaks to `appa-engine`.
//!
//! [`RuntimeEngine::rebuild_view`] refuses the store's decoded log before it is
//! trusted. A whole replay opens the log under this root's own policy, and
//! [`appa_engine::engine::Engine::replay`] then admits every engine fact, under
//! the revision that decided it, through the engine's one sequential
//! transition validator, so a log whose records could not have followed one
//! another never reaches a decision. The validator reads what each record says
//! was decided and does not decide it again: a release an earlier build
//! recorded stays released, and only the proposals after it are this build's
//! to judge.
//!
//! The durable log is authoritative and every event reads it. Each engine
//! keeps a view derived from that log for each of a bounded number of
//! families, and [`appa_engine::engine::Engine::extend`] advances it through
//! the same validator over the batches the log accepted since. The advance
//! trusts that the prefix it matched — lineage, basis, length and last record
//! — is unchanged; it does not validate that prefix again. Any miss — a
//! family's first read by this engine (a reload installs a fresh one), an
//! evicted view, a prefix that no longer matches — and any batch the advance
//! refuses fall back to a whole replay, so that replay is the store-reopen
//! trust gate.
//!
//! [`RuntimeEngine::handle`] then translates one runtime event onto
//! [`appa_engine::engine::Engine::handle`], the engine's one mutation
//! boundary, and translates its typed follow-up back into a delivery. It
//! returns one decision: an optional fact batch to append under
//! compare-and-swap plus the follow-up the session delivers. The
//! vocabulary here is delivery adaptation, not policy: every
//! admissibility judgment is the engine's.
//!
//! Beside `handle` the boundary makes projection reads — which branch has ended,
//! which dispatches it has open, what its label renders as. They gate nothing
//! and append nothing. One of them is not a read at all:
//! [`RuntimeEngine::opens_a_second_dispatch`] supports the runtime's legacy
//! host policy for events without call identities. The engine deliberately
//! does not impose that policy.
//!
//! External evidence is typed before it reaches an engine input:
//! an authority verdict, a sanitizer derivation, an annotation answer, or a
//! membership answer.
//! A missing or malformed answer stays runtime-side and fails closed
//! — no no-answer variant ever enters an engine operation.
//!
//! Offers are engine-derived remedies and engine-owned facts: the runtime
//! holds no offer state of its own, so a restart loses none of them. The
//! trajectory that may execute one comes from the harness channel carrying
//! the control act, never from the id; the quoted id is resolved
//! against the offers that trajectory's own log opened. Execution re-derives
//! the plan from the live views and matches it by value, so an offer whose
//! basis has moved declines instead of executing.

use appa_engine::audience::{AudienceEvidence, MemberLookup, SelectorSpec, SourceClaims, Unroutable};
use appa_engine::contract::{
    AnnotationContext, AudienceRequirement, Delta, DeltaAudience, HistoryRequirement, LabelRequirements,
    PinnedAnnotation, ProducedAnnotation, RecipientSpec, Requires, ToolDeclaration,
};
pub(crate) use appa_engine::engine::ForkStatus;
use appa_engine::engine::{Engine, EngineError};
use appa_engine::execute::{AuthorityEvidence, AuthorityReview};
use appa_engine::fact::{
    BoundaryKind, CloseOutcome, CrossingReturn, EffectKind, EffectSet, Fact, ReturnDerivation, ReturnPolicy,
    ReturnRoute, ReturnSanitizer, RootForkOrigin,
};
use appa_engine::label::{Audience, ChainAudience, Clause, DeclaredAudience, Label, ReaderId, SymbolicAtom, Trust};
use appa_engine::names::{AuthorityName, MarkName};
use appa_engine::plan::{
    ExecutableRemedyPlan, FloorStanding, ForkAdvice, OutputRemedy, PlanId, PlannedBlock, RemedyPlan, RemedyStep,
    RequiredRuling,
};
use appa_engine::profile::{DeploymentName, PolicyFileKey as EnginePolicyFileKey};
use appa_engine::projection::Views;
use appa_engine::registry::{Registry, TrustChain};
use appa_engine::shape::{ReturnMismatch, ReturnShape};
use appa_engine::transition::Blocked as CoreBlocked;
/// The engine's own validated view is the runtime's too: the runtime adds no
/// wrapper, because everything it would carry beside the log is already on
/// the event or passed with the read.
pub(crate) use appa_engine::transition::EngineView;
use appa_engine::transition::{
    ChildFollowUp, ChildReport, ChildSubmission, EngineEvent as CoreEvent, Evidence, EvidenceRequest, FollowUp,
    ForkBinding, OfferConsult, OfferExecution, OfferFollowUp, OfferOutcome, OutcomeBody as CoreOutcomeBody,
    OutcomeFollowUp, ProposalBatch, ProposalBatchId, ProposedCall as CoreProposedCall, Released, ReturnDecision,
    ReturnSettlement, SettlementFollowUp, SpawnMark, ToolOutcome as CoreToolOutcome, ToolReport, TransitionError,
    TransitionRefusal, ValidatedFactBatch,
};
use appa_engine::value::{
    ChildReturnId, DispatchId as EngineDispatchId, ForkId, OfferId as EngineOfferId, OfferNonce as EngineOfferNonce,
    RawResultDigest, ResolvedCall, ToolName, ValueBody,
};
use appa_eventlog::Log;
use std::collections::{BTreeMap, BTreeSet};

use crate::api::{
    EmbeddedPresentationOptions, OutcomeBody, RemedyDisplay, RemedyDisplayPlan, ReturnReference, ToolNaming,
};
pub(crate) use crate::api::{OfferId, ProposedCall, SpawnBinding, ToolOutcome, TrajectoryId};
use crate::consult::{
    AnnotationAnswer, AnnotationDeclaration, AnswerDelta, AuthorityAnswer, AuthorityArtifact, AuthorityDeclaration,
    ContextArtifact, HistoryEntry, SanitizerArtifact, SanitizerDeclaration, SanitizerPoint, ToolNameAuthor,
};
use crate::events::Unobtained;
pub(crate) use appa_engine::engine::DeferredReturn;
use appa_runtime_api::{
    AutoApply, OfferedInputSanitizer, OfferedRemedy, OfferedReturn, Outcomes, Remediable, Remedy, RetryHint, Ruling,
    SessionSettings,
};

/// One fresh 256-bit random number per act that can surface offers; the
/// runtime mixes it into every `OfferId` it mints.
#[derive(Debug, Clone, Copy)]
pub struct OfferNonce(pub [u8; 32]);

/// A call the engine released: the exact canonical bytes the harness must
/// execute, delivered verbatim.
#[derive(Debug, Clone, PartialEq)]
pub struct ReleasedCall {
    pub tool: String,
    pub bytes: Vec<u8>,
    /// The spawn binding, when this release prepared a fork: the
    /// runtime returns it to the harness, which echoes it on the child's
    /// start so the child names the exact fork that opened it. `None` for
    /// every ordinary released call.
    pub fork: Option<SpawnBinding>,
    /// The dispatch this release opened. The engine has always carried it on `Released`;
    /// the runtime keeps it so a diagnostic can tie a hook to the dispatch it produced.
    /// It never reaches an adapter: `HookDecision` is the wire type and carries no id.
    pub dispatch: EngineDispatchId,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Feedback {
    pub text: String,
    pub outcomes: Outcomes,
    pub offers: Vec<OfferedRemedy>,
    pub display: Option<RemedyDisplay>,
    /// Every authority an offered plan would consult, with the review a person would read.
    /// The engine lists them all; the session keeps the ones whose backend is a person.
    pub review: Vec<PendingReview>,
    /// What the session records beside the denial: a fact not obtained, or a block's cause.
    pub(crate) recorded: Option<crate::events::RuntimeEvent>,
}

/// One authority an offered plan consults, and the review as a person reads it — the
/// same text the elicitation channel shows, rendered from the consult artifact alone.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingReview {
    pub offer: OfferId,
    pub authority: String,
    pub hint: Option<String>,
    pub scope: Vec<appa_runtime_api::ReviewScopeItem>,
    pub text: String,
    pub arguments: serde_json::Value,
}

/// Why `appa runtime sanitize` cannot build a sanitizer consult for one value.
#[cfg(feature = "daemon")]
#[derive(Debug, thiserror::Error)]
pub(crate) enum UnownedSanitizer {
    #[error("the policy registers no sanitizer {0}")]
    Unregistered(String),
    #[error("sanitizer {0} is not registered on this point")]
    Unapplied(String),
    #[error("a tool_input value names the tool whose arguments it is")]
    NoTool,
    #[error(transparent)]
    Call(#[from] EngineError),
}

/// One external consult the session must resolve before the same semantic
/// event replays with the answer attached.
#[derive(Debug, Clone, PartialEq)]
pub enum ExternalRequest {
    Authority {
        authority: String,
        declaration: AuthorityDeclaration,
        artifact: AuthorityArtifact,
        review: AuthorityReview,
    },
    Sanitizer {
        sanitizer: String,
        source: RawResultDigest,
        declaration: SanitizerDeclaration,
        artifact: SanitizerArtifact,
    },
    /// Produce the complete annotation for one proposed call of an Annotated tool. The
    /// request is keyed on the call's canonical digest: any rewrite is a new question.
    Annotation {
        annotator: String,
        call: appa_engine::value::CanonicalDigest,
        declaration: AnnotationDeclaration,
        /// The consult artifact: the complete call, or one value per declared input that
        /// reads the call.
        args: serde_json::Value,
        tool_name: ToolNameAuthor,
        /// What every bound context provider is asked before the Annotator; their answers
        /// join the Annotator's artifact as its `context`.
        context: ContextArtifact,
    },
    /// One audience source read: the members of one selector's collection at the
    /// registered source of `provider`.
    AudienceSource {
        provider: String,
        selector: String,
        /// The selector templates the policy registers for the provider: the consult's
        /// declaration.
        templates: Vec<String>,
    },
    /// One member lookup: the principal for one qualified reader, asked of `answering` —
    /// the entry the deciding policy's routing sends `provider`'s lookups to, which is the
    /// provider's own source when nothing redirects them.
    MemberLookup {
        provider: String,
        member: String,
        answering: String,
        templates: Vec<String>,
    },
}

/// A typed external answer. `None`/`Abstain` mean the external gave
/// no usable answer; that stays runtime-side and grants nothing.
// One consult's transient answer, never stored in bulk: an annotation's declared audiences
// outsize the other variants and that is fine.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum ExternalEvidence {
    ForProposal {
        id: String,
        answer: Box<ExternalEvidence>,
    },
    /// The held peer message a read pins from the runtime's own store, never an external
    /// Annotator answer.
    Held {
        message: appa_engine::value::HeldMessage,
    },
    Authority {
        authority: String,
        verdict: AuthorityVerdict,
        review: AuthorityReview,
    },
    Sanitizer {
        sanitizer: String,
        source: RawResultDigest,
        derived: Result<String, crate::events::NoAnswerClass>,
    },
    /// The annotation produced for one exact call, by canonical digest: evidence for a
    /// rewritten call never matches, so every rewrite is annotated afresh.
    Annotation {
        annotator: String,
        call: appa_engine::value::CanonicalDigest,
        answer: AnnotationAnswer,
        /// What the context providers answered before the Annotator judged the call.
        context: AnnotationContext,
    },
    /// The Annotator produced no usable answer for this exact call. The engine chooses
    /// between the route's declared `on_no_answer` fallback and an operational refusal.
    AnnotationNoAnswer {
        annotator: String,
        call: appa_engine::value::CanonicalDigest,
        reason: String,
        class: crate::events::NoAnswerClass,
        arguments: Vec<String>,
        context: AnnotationContext,
    },
    AudienceSource {
        provider: String,
        selector: String,
        members: Result<appa_engine::audience::Roster, crate::events::NoAnswerClass>,
    },
    MemberLookup {
        provider: String,
        member: String,
        /// `Ok(None)`: the answering entry definitively does not know the member, who keeps
        /// its qualified identity. `Err`: the consult produced no usable answer.
        principal: Result<Option<ReaderId>, crate::events::NoAnswerClass>,
    },
}

impl ExternalEvidence {
    /// The external this evidence records as giving no usable answer, if it is one.
    pub(crate) fn unanswered(&self) -> Option<crate::api::Unanswered> {
        use crate::events::ExternalRole;
        let (role, name) = match self {
            ExternalEvidence::Authority {
                authority,
                verdict: AuthorityVerdict::Abstain(_),
                ..
            } => (ExternalRole::Authority, authority),
            ExternalEvidence::Sanitizer {
                sanitizer,
                derived: Err(_),
                ..
            } => (ExternalRole::Sanitizer, sanitizer),
            ExternalEvidence::AnnotationNoAnswer { annotator, .. } => (ExternalRole::Annotator, annotator),
            ExternalEvidence::AudienceSource {
                provider,
                members: Err(_),
                ..
            }
            | ExternalEvidence::MemberLookup {
                provider,
                principal: Err(_),
                ..
            } => (ExternalRole::AudienceSource, provider),
            ExternalEvidence::ForProposal { answer, .. } => return answer.unanswered(),
            ExternalEvidence::Held { .. }
            | ExternalEvidence::Authority { .. }
            | ExternalEvidence::Sanitizer { .. }
            | ExternalEvidence::Annotation { .. }
            | ExternalEvidence::AudienceSource { .. }
            | ExternalEvidence::MemberLookup { .. } => return None,
        };
        Some(crate::api::Unanswered {
            role,
            name: name.clone(),
        })
    }
}

/// An authority's wire verdict: `{"ruling": "approve"|"deny"}`; anything
/// else abstains.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthorityVerdict {
    Approve,
    Deny,
    Abstain(Abstention),
}

/// Why an authority gave no ruling, as far as the model's next step depends on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Abstention {
    /// No channel reaches this authority from here, so executing the offer again obtains
    /// nothing.
    Unreachable,
    /// The deployment binds no implementation to this authority, so nothing can be asked
    /// until its configuration does.
    Unregistered,
    /// The authority was asked and did not rule: a timeout, a dismissal, a failed or
    /// unreadable answer.
    Unanswered,
}

impl AuthorityVerdict {
    /// Parse one consult answer. Malformed answers abstain — a wire mistake
    /// must never approve or deny. The reason is diagnostic only: logged, never kept.
    pub fn from_wire(answer: &serde_json::Value) -> AuthorityVerdict {
        match AuthorityAnswer::from_wire(answer) {
            Some(AuthorityAnswer { ruling, reason }) => {
                if let Some(reason) = reason {
                    tracing::debug!(reason, "the authority gave its reason");
                }
                match ruling {
                    Ruling::Approve => AuthorityVerdict::Approve,
                    Ruling::Deny => AuthorityVerdict::Deny,
                }
            }
            None => AuthorityVerdict::Abstain(Abstention::Unanswered),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ReplayProposal {
    pub batch: ProposalBatchId,
    pub position: usize,
    pub dispatch: Option<EngineDispatchId>,
}

/// One session event in the engine boundary's vocabulary. The session
/// constructs it; [`RuntimeEngine::handle`] translates it onto the
/// engine's own `handle` boundary and back.
#[derive(Debug, Clone)]
pub enum EngineEvent {
    ToolCalls {
        calls: Vec<(String, ProposedCall, bool)>,
        evidence: Vec<ExternalEvidence>,
        entropy: OfferNonce,
    },
    ModelResponse {
        call: ProposedCall,
        evidence: Vec<ExternalEvidence>,
        entropy: OfferNonce,
        spawn: Option<SpawnMark>,
        /// The batch identity this response was already decided under: the session sets it
        /// when the host's call id names a recorded decision, and the response is answered
        /// from that record rather than decided again.
        replay: Option<ReplayProposal>,
        /// The host's call id of a single spawn: an approval bound to another one is not spent.
        occurrence: Option<appa_engine::value::CallOccurrence>,
    },
    ToolOutcome {
        dispatch: EngineDispatchId,
        outcome: ToolOutcome,
        evidence: Vec<ExternalEvidence>,
        entropy: OfferNonce,
    },
    ExecuteOffer {
        trajectory: TrajectoryId,
        offer: OfferId,
        initiator: appa_runtime_api::Initiator,
        declared: appa_runtime_api::DeclaredReturn,
        evidence: Vec<ExternalEvidence>,
        entropy: OfferNonce,
        /// The directory the harness last proposed a call from: what a rewritten call is
        /// annotated in.
        cwd: Option<String>,
        /// The single spawn whose own declaration this execution applies: its approval is
        /// spent by that call alone. `None` for an offer the agent executes.
        occurrence: Option<appa_engine::value::CallOccurrence>,
    },
    BindFork {
        fork: ForkId,
        child: TrajectoryId,
    },
    ChildReturn {
        child: TrajectoryId,
        value: Option<String>,
        evidence: Vec<ExternalEvidence>,
    },
    /// The parent's decision on one deferred return it owns.
    SettleReturn {
        trajectory: TrajectoryId,
        id: ChildReturnId,
        decision: ReturnDecision,
    },
    /// Context of other trajectories, imported into the acting one at the labels read for it.
    ImportContext {
        sources: Vec<(appa_engine::value::ImportSource, Label)>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum BatchAnswer {
    Singleton,
    Allowed(ReleasedCall),
    Denied(Feedback),
    Refused(EngineRefusal),
}

/// What `execute_remedy_plan` carries beside the offer id: the floor the child's return may
/// narrow the declaring trajectory to and, for an attesting plan, the schema the return must
/// match. Read only when the offered plan declares a return; every other plan ignores them. A
/// declaration ahead of the spawn records them as they are.
pub use appa_eventlog::DeclaredArguments as RemedyArguments;

pub use appa_eventlog::LabelSpelling;

/// Before the spawn the planner supplies the possible routes. At the spawn use
/// the actual block, which also accounts for the kind of spawn and its plans.
pub(crate) enum DeclarationSite<'a> {
    Ahead,
    Spawn(&'a [OfferedRemedy]),
}

/// An advance declaration stands at this label. A spawn must also find a live
/// declaration-only offer for this exact route.
pub(crate) struct CheckedDeclaration {
    pub label: Label,
    pub route: OfferedReturn,
}

fn offered_return(route: &ReturnRoute) -> OfferedReturn {
    match route {
        ReturnRoute::Raw => OfferedReturn::AsSpoken,
        ReturnRoute::Sanitized(name) => OfferedReturn::Sanitized {
            sanitizer: name.as_str().to_string(),
        },
        ReturnRoute::Void => OfferedReturn::Void,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Next {
    ProposalConsults(Vec<(String, ExternalRequest)>),
    ToolCalls {
        answers: Vec<BatchAnswer>,
        recorded: Vec<usize>,
        batch: ProposalBatchId,
    },
    Done,
    ModelResponse {
        invocations: Vec<ReleasedCall>,
        feedback: Vec<Feedback>,
    },
    PresentToModel(Presentation),
    Approved {
        tool: String,
        bytes: Vec<u8>,
        rewritten: bool,
    },
    ResolveExternal(Vec<ExternalRequest>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Presentation {
    KeepOutput,
    /// The runtime's own words in place of the output: nothing here was admitted from a
    /// value, and the harness may spell the tool names it carries.
    ReplaceOutput {
        placeholder: String,
    },
    /// A value the engine admitted, delivered as it crossed.
    Value {
        value: String,
    },
    /// A child's return the fork's sanitizer derived, crossing when the child returns
    /// exactly it.
    Staged {
        value: String,
    },
    Declined {
        feedback: String,
    },
    NoAnswer {
        feedback: String,
        /// Set when a fact the remedy needs was not obtained: what executing it again can do.
        retry: Option<RetryHint>,
        /// The offers that can be taken instead, which `feedback` lists.
        offers: Vec<OfferedRemedy>,
        review: Vec<PendingReview>,
    },
    NoValue,
    /// A child's return frozen for its parent's decision: nothing crossed.
    Deferred,
    /// A deferred return its parent discarded: nothing crossed, and nothing will.
    Discarded,
    Blocked {
        feedback: String,
        /// The authorities that just denied a plan for the call.
        denied_by: Vec<String>,
        /// Why the value or the call is held back.
        outcomes: Outcomes,
        offers: Vec<OfferedRemedy>,
        review: Vec<PendingReview>,
        display: Option<RemedyDisplay>,
    },
}

/// One engine interaction's outcome, as the session drives it: the records to
/// append, and the follow-up to deliver.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineDecision {
    pub append: Option<Vec<Fact>>,
    pub then: Next,
}

impl EngineDecision {
    fn deliver(then: Next) -> EngineDecision {
        EngineDecision { append: None, then }
    }
}

/// Why a replay was refused, with nothing of the refusal in it.
///
/// `TransitionRefusal` formats raw tool, authority, sanitizer and selector names into its
/// `Display`, and the `EvidenceRefusal` under it formats provider selectors, member ids and
/// verified email addresses. A diagnostic that carried the message would walk straight past
/// everything the report's own classification guarantees, so it carries this instead.
///
/// A `&'static str` rather than a 94-variant enum, but with the same three properties: the
/// field is private so a caller cannot fabricate one, every value is a literal so no
/// refusal's own text can reach it, and the matches below are exhaustive so a new engine
/// variant fails to compile rather than silently becoming a wildcard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(transparent)]
pub struct ReplayRefusalClass(&'static str);

impl From<&TransitionRefusal> for ReplayRefusalClass {
    fn from(refusal: &TransitionRefusal) -> Self {
        match refusal {
            TransitionRefusal::Unopened => ReplayRefusalClass("unopened"),
            TransitionRefusal::NoRevision => ReplayRefusalClass("no_revision"),
            TransitionRefusal::ForeignRevision => ReplayRefusalClass("foreign_revision"),
            TransitionRefusal::Opening(opening) => opening.into(),
            TransitionRefusal::ForeignTrajectory => ReplayRefusalClass("foreign_trajectory"),
            TransitionRefusal::UnknownTool(..) => ReplayRefusalClass("unknown_tool"),
            TransitionRefusal::DigestMismatch => ReplayRefusalClass("digest_mismatch"),
            TransitionRefusal::DispatchReopened => ReplayRefusalClass("dispatch_reopened"),
            TransitionRefusal::WrongOccurrence => ReplayRefusalClass("wrong_occurrence"),
            TransitionRefusal::DispatchNotOpen => ReplayRefusalClass("dispatch_not_open"),
            TransitionRefusal::RepeatCheckpoint => ReplayRefusalClass("repeat_checkpoint"),
            TransitionRefusal::ContradictedSuccess => ReplayRefusalClass("contradicted_success"),
            TransitionRefusal::EffectsMismatch => ReplayRefusalClass("effects_mismatch"),
            TransitionRefusal::NotProviderRun(..) => ReplayRefusalClass("not_provider_run"),
            TransitionRefusal::AdmissionAfterDecision => ReplayRefusalClass("admission_after_decision"),
            TransitionRefusal::WrongAdmissionPosition => ReplayRefusalClass("wrong_admission_position"),
            TransitionRefusal::ForeignAdmission => ReplayRefusalClass("foreign_admission"),
            TransitionRefusal::UndeclaredAdmission => ReplayRefusalClass("undeclared_admission"),
            TransitionRefusal::SplitAdmission => ReplayRefusalClass("split_admission"),
            TransitionRefusal::ForgedLabel => ReplayRefusalClass("forged_label"),
            TransitionRefusal::UndeclaredImport => ReplayRefusalClass("undeclared_import"),
            TransitionRefusal::ImportedBody => ReplayRefusalClass("imported_body"),
            TransitionRefusal::ForgedEvidence => ReplayRefusalClass("forged_evidence"),
            TransitionRefusal::RepeatAdmission => ReplayRefusalClass("repeat_admission"),
            TransitionRefusal::UnknownDispatch => ReplayRefusalClass("unknown_dispatch"),
            TransitionRefusal::ForeignDispatch => ReplayRefusalClass("foreign_dispatch"),
            TransitionRefusal::ForkBasisMismatch => ReplayRefusalClass("fork_basis_mismatch"),
            TransitionRefusal::ChildActiveBeforeFork => ReplayRefusalClass("child_active_before_fork"),
            TransitionRefusal::ContextUncontrolled => ReplayRefusalClass("context_uncontrolled"),
            TransitionRefusal::SpawnMarkOutOfRange => ReplayRefusalClass("spawn_mark_out_of_range"),
            TransitionRefusal::ForkReprepared => ReplayRefusalClass("fork_reprepared"),
            TransitionRefusal::UnknownFork => ReplayRefusalClass("unknown_fork"),
            TransitionRefusal::ForkAlreadyBound => ReplayRefusalClass("fork_already_bound"),
            TransitionRefusal::SpawnFailed => ReplayRefusalClass("spawn_failed"),
            TransitionRefusal::BatchIdentityConflict => ReplayRefusalClass("batch_identity_conflict"),
            TransitionRefusal::UnbackedDecision => ReplayRefusalClass("unbacked_decision"),
            TransitionRefusal::UnbackedReturnPolicy => ReplayRefusalClass("unbacked_return_policy"),
            TransitionRefusal::ReturnVoid => ReplayRefusalClass("return_void"),
            TransitionRefusal::BranchEnded => ReplayRefusalClass("branch_ended"),
            TransitionRefusal::NotForked => ReplayRefusalClass("not_forked"),
            TransitionRefusal::WrongReturnIdentity => ReplayRefusalClass("wrong_return_identity"),
            TransitionRefusal::ReturnNotDeferred => ReplayRefusalClass("return_not_deferred"),
            TransitionRefusal::NoDeferredReturn => ReplayRefusalClass("no_deferred_return"),
            TransitionRefusal::ReturnRecordMismatch => ReplayRefusalClass("return_record_mismatch"),
            TransitionRefusal::AcceptanceMismatch => ReplayRefusalClass("acceptance_mismatch"),
            TransitionRefusal::UnmergedCrossing => ReplayRefusalClass("unmerged_crossing"),
            TransitionRefusal::ObservationMismatch => ReplayRefusalClass("observation_mismatch"),
            TransitionRefusal::UnknownReturn => ReplayRefusalClass("unknown_return"),
            TransitionRefusal::UnknownAuthority(..) => ReplayRefusalClass("unknown_authority"),
            TransitionRefusal::UnknownSanitizer(..) => ReplayRefusalClass("unknown_sanitizer"),
            TransitionRefusal::SanitizerUnapplicable => ReplayRefusalClass("sanitizer_unapplicable"),
            TransitionRefusal::DanglingRemedy => ReplayRefusalClass("dangling_remedy"),
            TransitionRefusal::UnadmittedDerivation => ReplayRefusalClass("unadmitted_derivation"),
            TransitionRefusal::StagedClose => ReplayRefusalClass("staged_close"),
            TransitionRefusal::UndeclaredAdvance => ReplayRefusalClass("undeclared_advance"),
            TransitionRefusal::OfferReopened => ReplayRefusalClass("offer_reopened"),
            TransitionRefusal::ForeignOffer => ReplayRefusalClass("foreign_offer"),
            TransitionRefusal::UnbackedOffer => ReplayRefusalClass("unbacked_offer"),
            TransitionRefusal::ForgedBasis => ReplayRefusalClass("forged_basis"),
            TransitionRefusal::PlanReoffered => ReplayRefusalClass("plan_reoffered"),
            TransitionRefusal::SplitBlock => ReplayRefusalClass("split_block"),
            TransitionRefusal::BlockReused => ReplayRefusalClass("block_reused"),
            TransitionRefusal::UnbackedAdvance => ReplayRefusalClass("unbacked_advance"),
            TransitionRefusal::UnknownOffer => ReplayRefusalClass("unknown_offer"),
            TransitionRefusal::OfferEnded => ReplayRefusalClass("offer_ended"),
            TransitionRefusal::UnbackedApproval => ReplayRefusalClass("unbacked_approval"),
            TransitionRefusal::ApprovalRepeated => ReplayRefusalClass("approval_repeated"),
            TransitionRefusal::UndischargedAcceptance => ReplayRefusalClass("undischarged_acceptance"),
            TransitionRefusal::UnbackedDenial => ReplayRefusalClass("unbacked_denial"),
            TransitionRefusal::UnknownApproval => ReplayRefusalClass("unknown_approval"),
            TransitionRefusal::UnknownCandidate => ReplayRefusalClass("unknown_candidate"),
            TransitionRefusal::StaleSpend => ReplayRefusalClass("stale_spend"),
        }
    }
}

impl From<&appa_engine::transition::OpeningTransitionRefusal> for ReplayRefusalClass {
    fn from(refusal: &appa_engine::transition::OpeningTransitionRefusal) -> Self {
        match refusal {
            appa_engine::transition::OpeningTransitionRefusal::Duplicate => ReplayRefusalClass("opening_duplicate"),
            appa_engine::transition::OpeningTransitionRefusal::WrongTrajectory { .. } => {
                ReplayRefusalClass("opening_wrong_trajectory")
            }
            appa_engine::transition::OpeningTransitionRefusal::ProfileMismatch => {
                ReplayRefusalClass("opening_profile_mismatch")
            }
            appa_engine::transition::OpeningTransitionRefusal::DeploymentMismatch => {
                ReplayRefusalClass("opening_deployment_mismatch")
            }
            appa_engine::transition::OpeningTransitionRefusal::SelfFork => ReplayRefusalClass("opening_self_fork"),
            appa_engine::transition::OpeningTransitionRefusal::MalformedPrincipal { .. } => {
                ReplayRefusalClass("opening_malformed_principal")
            }
            appa_engine::transition::OpeningTransitionRefusal::ForkPrincipalMismatch => {
                ReplayRefusalClass("opening_fork_principal_mismatch")
            }
        }
    }
}

/// Why the engine boundary refused an event outright. Model-visible outcomes (a deny, a
/// declined offer) are decisions, not refusals; a refusal means the event
/// cannot be processed as it stands.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum EngineRefusal {
    #[error("the persisted log is refused: {detail}")]
    UntrustedLog {
        detail: String,
        /// The same refusal as a data-free label. `detail` is for this machine's logs and
        /// its local caller; this is the only form that may leave it.
        class: ReplayRefusalClass,
    },
    #[error("the opening does not match the deciding policy: {detail}")]
    OpeningMismatch { detail: String, class: ReplayRefusalClass },
    /// The log holds a batch decided at a later policy revision than the engine deciding now:
    /// the deployment moved past the revision this event was read under.
    #[error("the log was decided at policy revision {revision}, later than the revision deciding now")]
    PolicyMoved { revision: u64 },
    #[error("engine invariant breach: {detail}")]
    Invariant { detail: String },
    #[error("the trajectory has ended")]
    Ended,
    #[error("the dispatch is no longer open")]
    DispatchClosed,
    #[error("the offer is not one this family carries")]
    UnknownOffer,
    /// The call already carries a current approval another plan recorded.
    #[error("this exact call already carries a current approval from another plan; this plan is not applied")]
    ApprovalPending,
    #[error("the fork and the child are already bound elsewhere")]
    Unbindable,
    #[error("the host reused a call id")]
    CallIdReused,
    #[error("this outcome does not match the recorded dispatch; it is not reported")]
    OutcomeMismatch,
    #[error("tool {tool} is not declared in this policy and no wildcard covers it; the call is refused before it runs")]
    UndeclaredTool { tool: String },
    /// The offer's execution came without what its plan needs, or with an argument the
    /// policy cannot read. Nothing is appended; the offer stands.
    #[error("{detail}")]
    Arguments { detail: String },
    /// An Annotator gave no usable answer on a route without `on_no_answer`, or the runtime
    /// could not read the annotation a call carries from its own arguments (as for
    /// `appa/do_something`). Nothing is judged and nothing is appended.
    #[error("annotator={annotator} error={reason}")]
    Annotation {
        annotator: String,
        reason: String,
        no_answer: Option<crate::events::NoAnswerClass>,
        arguments: Vec<String>,
    },
    /// A detached value body could not be resolved to text.
    #[error("detached value body at seq {} fact {}", .at.seq, .at.fact)]
    BodyDetached {
        at: appa_engine::value::BodyAt,
        digest: RawResultDigest,
    },
}

impl EngineRefusal {
    /// This refusal as a data-free label.
    ///
    /// Every `detail` here is a `Display` from the engine, and those messages format raw tool,
    /// authority, sanitizer and selector names, member ids and verified email addresses. A
    /// diagnostic that leaves this machine reads the class and never the message.
    #[cfg(feature = "daemon")]
    pub(crate) fn class(&self) -> ReplayRefusalClass {
        match self {
            EngineRefusal::UntrustedLog { class, .. } | EngineRefusal::OpeningMismatch { class, .. } => *class,
            EngineRefusal::PolicyMoved { .. } => ReplayRefusalClass("policy_moved"),
            EngineRefusal::Invariant { .. } => ReplayRefusalClass("invariant"),
            EngineRefusal::Ended => ReplayRefusalClass("ended"),
            EngineRefusal::DispatchClosed => ReplayRefusalClass("dispatch_closed"),
            EngineRefusal::UnknownOffer => ReplayRefusalClass("unknown_offer"),
            EngineRefusal::ApprovalPending => ReplayRefusalClass("approval_pending"),
            EngineRefusal::Unbindable => ReplayRefusalClass("unbindable"),
            EngineRefusal::CallIdReused => ReplayRefusalClass("call_id_reused"),
            EngineRefusal::OutcomeMismatch => ReplayRefusalClass("outcome_mismatch"),
            EngineRefusal::UndeclaredTool { .. } => ReplayRefusalClass("undeclared_tool"),
            EngineRefusal::Arguments { .. } => ReplayRefusalClass("arguments"),
            EngineRefusal::Annotation { .. } => ReplayRefusalClass("annotation"),
            EngineRefusal::BodyDetached { .. } => ReplayRefusalClass("body_detached"),
        }
    }
}

/// One trajectory's current label rendered for a display surface — the
/// statusline. Chain names and reader ids as plain strings: no label type
/// leaves the engine boundary. A projection of the log;
/// it gates nothing.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TrajectoryStatus {
    pub trajectory: String,
    pub trust: String,
    pub audience: String,
    /// What the family's opening pinned.
    #[serde(skip_serializing_if = "SessionSettings::is_default")]
    pub settings: SessionSettings,
}

/// One label rendered for a display surface: each dimension as chain
/// names and reader ids.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AuditLabel {
    pub trust: String,
    pub audience: String,
}

/// One decision the family log recorded, in log order (the
/// audit read). Like [`TrajectoryStatus`] it is a projection: it gates
/// nothing, appends nothing, and expires no offer. Primitives only,
/// so no engine type leaves the boundary.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AuditEntry {
    pub trajectory: String,
    /// The host's id for the tool call this entry concerns, when the entry names a
    /// dispatch and the host identified the call.
    pub call_id: Option<String>,
    pub event: AuditEvent,
}

/// What one entry records. The facts the harness owns rather than the engine
/// — the model's own rounds, turn punctuation, batch identity — have no entry:
/// this is the decision log, not the transcript.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub enum AuditEvent {
    Forked {
        parent: String,
        seed: AuditLabel,
    },
    Released {
        tool: String,
        label: AuditLabel,
        effects: Vec<String>,
    },
    EffectsCommitted {
        effects: Vec<String>,
    },
    Closed {
        outcome: DispatchOutcome,
    },
    Admitted {
        label: AuditLabel,
    },
    Ruled {
        authority: String,
    },
    Denied {
        authority: String,
    },
    Narrowed {
        from: AuditLabel,
        to: AuditLabel,
        /// Who took the plan that accepted it; absent where the log does not record one.
        #[serde(skip_serializing_if = "Option::is_none")]
        initiator: Option<appa_runtime_api::Initiator>,
    },
    SanitizerBound {
        sanitizer: String,
    },
    OutputWithheld,
    Sanitized {
        sanitizer: String,
    },
    ChildReturn {
        sanitizer: Option<String>,
        label: AuditLabel,
    },
    Merged,
    VoidReturn,
    /// A child's return was frozen for its parent's decision: nothing crossed.
    ReturnDeferred {
        label: AuditLabel,
    },
    /// The parent discarded a deferred return.
    ReturnDiscarded,
    /// The parent addressed its bound child again: the parent's label as it stood flowed into
    /// the child.
    Resumed {
        seed: AuditLabel,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub enum DispatchOutcome {
    Ran { effects: Vec<String> },
    Failed,
    Unknown,
}

/// Where a trajectory stands in its family's log, as [`RuntimeEngine::liveness`]
/// reads it: never opened, still taking events, or ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Liveness {
    Unopened,
    Live,
    Ended,
}

/// One dispatch a trajectory has open, as the runtime matches outcomes against
/// it. The identity is the engine's own: it is read from the
/// log and handed straight back to the engine, crossing no adapter and no
/// second persistence on the way.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenDispatch {
    pub id: EngineDispatchId,
    pub tool: String,
    pub bytes: Vec<u8>,
}

/// The engines judging one family's events: the engine deciding at its deployment's head
/// revision — the serving deployment's own, or one compiled from the head's file with the
/// family's opening inventory — and the replay-only engines of every earlier revision the
/// family's log was decided under. Resolved per event and borrowed for it. Only the deciding
/// engine decides or frames a consult; an earlier engine validates the batches its revision
/// decided and nothing else.
pub struct PolicyEngine<'a> {
    views: Option<std::sync::Arc<HeldViews>>,
    deciding: Deciding<'a>,
    earlier: Vec<std::sync::Arc<RuntimeEngine>>,
}

enum Deciding<'a> {
    Resident(&'a RuntimeEngine),
    Compiled(std::sync::Arc<RuntimeEngine>),
}

impl<'a> PolicyEngine<'a> {
    pub(crate) fn resident(engine: &'a RuntimeEngine, earlier: Vec<std::sync::Arc<RuntimeEngine>>) -> Self {
        PolicyEngine {
            views: None,
            deciding: Deciding::Resident(engine),
            earlier,
        }
    }

    pub(crate) fn compiled(engine: std::sync::Arc<RuntimeEngine>, earlier: Vec<std::sync::Arc<RuntimeEngine>>) -> Self {
        PolicyEngine {
            views: None,
            deciding: Deciding::Compiled(engine),
            earlier,
        }
    }

    pub(crate) fn with_views(mut self, views: std::sync::Arc<HeldViews>) -> Self {
        self.views = Some(views);
        self
    }

    /// The engine deciding at the head.
    pub(crate) fn engine(&self) -> &RuntimeEngine {
        match &self.deciding {
            Deciding::Resident(engine) => engine,
            Deciding::Compiled(engine) => engine,
        }
    }

    /// The family's working view, each batch judged under the revision that decided it; see
    /// [`RuntimeEngine::rebuild_view`].
    pub(crate) fn rebuild_view(&self, log: &Log) -> Result<EngineView, EngineRefusal> {
        let earlier: Vec<&Engine> = self.earlier.iter().map(|engine| &engine.engine).collect();
        let deciding = self.engine();
        let Some(views) = &self.views else {
            return deciding
                .extended_from_checkpoint(log, &earlier)
                .map_or_else(|| deciding.validated(log, &earlier), Ok);
        };
        // A status read may cross a rank that a later revision restores. Cache the view
        // at the last durable stamp, and cross it to the deciding revision only for this read.
        if let Some(last) = log.stamp()
            && deciding.engine.revision() != Some(last)
            && let Some(durable) = self
                .earlier
                .iter()
                .find(|engine| engine.engine.revision() == Some(last))
        {
            let view = durable.rebuild_view(log, &earlier, views)?;
            return deciding
                .engine
                .extend(view, &[], &earlier)
                .or_else(|_| deciding.validated(log, &earlier));
        }
        deciding.rebuild_view(log, &earlier, views)
    }

    /// The family's working view at its last durable batch stamp `log.stamp()`, suitable for
    /// persisting into `openappa_view_checkpoints` without prematurely crossing to an uncommitted
    /// deciding revision or trust chain.
    pub(crate) fn durable_view(&self, log: &Log, current_view: &EngineView) -> Option<EngineView> {
        if self.engine().engine.revision() == log.stamp()
            && current_view.position() == log.basis()
            && current_view.stamp() == log.stamp()
        {
            return Some(current_view.clone());
        }
        let last = log.stamp()?;
        let durable = self
            .earlier
            .iter()
            .find(|engine| engine.engine.revision() == Some(last))?;
        let earlier: Vec<&Engine> = self.earlier.iter().map(|engine| &engine.engine).collect();
        self.views
            .as_ref()
            .and_then(|views| views.advanced(&durable.engine, log, &earlier))
            .or_else(|| durable.extended_from_checkpoint(log, &earlier))
            .or_else(|| durable.validated(log, &earlier).ok())
            .filter(|view| view.position() == log.basis() && view.stamp() == log.stamp())
    }

    /// Fold only the batch that committed. Detach exactly the bodies a store read would detach.
    pub(crate) fn committed(
        &self,
        log: &Log,
        view: EngineView,
        facts: &[Fact],
        encoded_bytes: usize,
    ) -> Option<EngineView> {
        let tail = log.folded_tail(facts).ok()?;
        let engine = &self.engine().engine;
        let batch = appa_engine::engine::StampedBatch {
            revision: engine.revision(),
            facts: &tail,
        };
        let advanced = engine.extend(view, &[batch], &[]).ok()?;
        if let Some(views) = &self.views {
            let payload = tail
                .iter()
                .filter_map(Fact::detachable_body)
                .filter(|body| body.is_detached())
                .fold(encoded_bytes, |size, body| {
                    size.saturating_sub(usize::try_from(body.len()).unwrap_or(usize::MAX))
                });
            views.keep(log, &advanced, &tail, payload);
        }
        Some(advanced)
    }

    /// Render the family's recorded decisions; see [`RuntimeEngine::audit`].
    pub(crate) fn audit(&self, log: &Log) -> Result<Option<Vec<AuditEntry>>, EngineRefusal> {
        let earlier: Vec<&Engine> = self.earlier.iter().map(|engine| &engine.engine).collect();
        self.engine().audit(log, &earlier)
    }

    /// The policy identity of the deciding engine, lowercase hex.
    pub fn identity_hex(&self) -> String {
        hex(self.engine().engine.identity().bytes())
    }
}

/// The one engine boundary the session drives: the immutable
/// registry-backed decision core, plus the reads of one rebuilt view
/// the runtime needs to route an event. It owns every judgment and
/// every fact; the durable log is the only engine state, and offers are the
/// engine's own durable facts. The views it keeps per family are derived from
/// that log, and a whole replay rebuilds any of them. A family decides at its deployment's head
/// revision, so the deciding engine arrives per event as a [`PolicyEngine`].
pub struct RuntimeEngine {
    engine: Engine,
    /// The trusted hint, builtin, and consult input mapping per registered `[[annotator]]`,
    /// policy-compiled and runtime-owned. The engine sees only the enforced mandate.
    annotators: BTreeMap<String, appa_policy::AnnotatorBinding>,
    /// The policy's `[deployment] hint`, which every annotation consult declares.
    deployment_hint: Option<appa_engine::authority::ContextHint>,
    /// How the deployment this engine decides for names tools, so feedback that tells the
    /// model to run one names it the way that model's harness dispatches it. A property of
    /// the deployment, not of the policy: an engine of any revision carries the same one.
    naming: ToolNaming,
    /// The authorities a person answers, by name: the ones bound to the `hitl` builtin. A
    /// person is asked last, and what a person denied stays denied ([`Self::offered`]).
    people: std::sync::Arc<BTreeSet<String>>,
}

/// The last view this engine built for each of a bounded number of families, so the next read
/// of a family validates only the batches its log accepted since rather than the whole log.
pub(crate) struct HeldViews {
    #[cfg(test)]
    pub(crate) full_replays: std::sync::atomic::AtomicUsize,
    budget: usize,
    held: std::sync::Mutex<HeldFamilies>,
}

#[derive(Default)]
struct HeldFamilies {
    views: std::collections::HashMap<(appa_eventlog::ReaderId, TrajectoryId), HeldView>,
    /// Families in the order they were last used, oldest first.
    order: std::collections::VecDeque<(appa_eventlog::ReaderId, TrajectoryId)>,
    bytes: usize,
}

struct HeldView {
    view: EngineView,
    lineage: Option<appa_eventlog::LogLineage>,
    basis: u64,
    facts: usize,
    bytes: usize,
    tip: HeldTip,
}

#[derive(Clone)]
enum HeldTip {
    Read(Option<std::sync::Arc<Fact>>),
    /// Before the first read after a commit, match every fact of the appended batch.
    Committed(std::sync::Arc<[Fact]>),
}

impl HeldViews {
    pub(crate) fn new(budget: usize) -> Self {
        Self {
            budget,
            #[cfg(test)]
            full_replays: Default::default(),
            held: Default::default(),
        }
    }
    fn held(&self) -> std::sync::MutexGuard<'_, HeldFamilies> {
        self.held
            .lock()
            .expect("the held views mutex is never poisoned: no panic runs while it is held")
    }

    /// `log`'s view, advanced from a held view of a prefix of `log` through the batches the
    /// log accepted since. `None` when no held view describes a prefix of `log`, or a batch
    /// is refused: the caller then rebuilds from the whole log.
    fn advanced(&self, engine: &Engine, log: &Log, earlier: &[&Engine]) -> Option<EngineView> {
        let key = (log.reader(), log.root().clone());
        let (view, basis, facts, tip) = {
            let held = self.held();
            let found = held.views.get(&key)?;
            let same_prefix = found.lineage.is_some()
                && found.lineage.as_ref() == log.lineage()
                && found.basis <= log.basis()
                && found.facts <= log.facts().len();
            if !same_prefix {
                return None;
            }
            (found.view.clone(), found.basis, found.facts, found.tip.clone())
        };
        let matches = match tip {
            HeldTip::Read(last) => facts.checked_sub(1).map(|at| &log.facts()[at]) == last.as_deref(),
            HeldTip::Committed(batch) => log.batch_at(basis.checked_sub(1)?) == Some(batch.as_ref()),
        };
        if !matches {
            return None;
        }
        engine.extend(view, &log.stamped_after(basis)?, earlier).ok()
    }

    fn keep(&self, log: &Log, view: &EngineView, tail: &[Fact], extra_payload: usize) {
        let byte_size = view
            .index_bytes()
            .saturating_add(log.folded_payload_bytes())
            .saturating_add(extra_payload.saturating_mul(2))
            .saturating_add(std::mem::size_of_val(tail));
        if byte_size > self.budget / 2 {
            return;
        }
        let key = (log.reader(), log.root().clone());
        let mut held = self.held();
        // The family was used now, whether or not this view replaces the held one.
        held.order.retain(|entry| entry != &key);
        held.order.push_back(key.clone());
        if held
            .views
            .get(&key)
            .is_none_or(|found| found.lineage.as_ref() != log.lineage() || found.basis <= view.position())
        {
            if let Some(older) = held.views.remove(&key) {
                held.bytes -= older.bytes;
            }
            let fresh = HeldView {
                view: view.clone(),
                lineage: log.lineage().cloned(),
                basis: view.position(),
                facts: log.facts().len() + tail.len(),
                bytes: byte_size,
                tip: if tail.is_empty() {
                    HeldTip::Read(log.facts().last().cloned().map(std::sync::Arc::new))
                } else {
                    HeldTip::Committed(tail.into())
                },
            };
            held.bytes += byte_size;
            held.views.insert(key, fresh);
            // Once `HeldViews` holds the family's folded view, release any cold checkpoint view
            // still attached to the shared `LogCache` entry so the view is not retained twice.
            log.clear_checkpoint_view();
        }
        while held.bytes > self.budget {
            let Some(oldest) = held.order.pop_front() else {
                break;
            };
            if let Some(gone) = held.views.remove(&oldest) {
                held.bytes -= gone.bytes;
            }
        }
    }
}

impl RuntimeEngine {
    /// Every tool name the policy writes exactly — the spellings the deployment chose, and
    /// so the only ones a report may carry as spelled.
    ///
    /// A name in a hook body or a refused proposal is the model's string: the harness passes
    /// on whatever the model asked for, and APPA records the hook either way. Under a
    /// wildcard the policy writes no name at all, so a wildcard deployment vouches for none
    /// and every tool in its reports is a token.
    #[cfg(feature = "daemon")]
    pub(crate) fn vouched_tools(&self) -> std::collections::BTreeSet<String> {
        let registry = self.engine.registry();
        // Two lists, because policy compilation splits an exactly written name by what kind of
        // tool it is. A provider-run tool is written out just as a checkable one is, so
        // leaving it out here would tokenize a name the deployment chose.
        let declared = registry.tools().map(|declaration| declaration.name());
        let provider_run = registry.provider_run_annotations().map(|annotation| &annotation.name);
        declared
            .chain(provider_run)
            .filter(|name| !name.is_name_selector())
            .map(|name| name.as_str().to_string())
            .collect()
    }

    /// Whether the policy writes a contract for this tool's exact name. The wildcard does not
    /// count: it covers a name at a proposal, and a spawn under `SpawnCoverage::Declared` needs
    /// the name written.
    pub(crate) fn names_tool(&self, tool: &str) -> bool {
        let name = appa_engine::value::ToolName::new(tool);
        self.engine.registry().classify(&name) == Some(appa_engine::registry::ToolKind::Declared)
    }

    /// The one constructor: both halves — the decision core and the consult input
    /// mapping — come from the same compiled policy, so an engine can never carry
    /// another policy's mapping. The naming is the deployment's, and every engine of one
    /// deployment carries the same one.
    pub(crate) fn from_policy(
        policy: &appa_policy::Config,
        naming: ToolNaming,
        people: std::sync::Arc<BTreeSet<String>>,
    ) -> RuntimeEngine {
        RuntimeEngine {
            engine: policy.engine().clone(),
            annotators: policy
                .annotators()
                .map(|(name, binding)| (name.as_str().to_string(), binding.clone()))
                .collect(),
            deployment_hint: policy.deployment_hint().cloned(),
            naming,
            people,
        }
    }

    /// This engine deciding at `revision` of `deployment`: the same policy, stamping every batch
    /// it seals with `revision`. It holds no view of the engine it was made from.
    pub(crate) fn at(&self, deployment: &DeploymentName, revision: u64) -> RuntimeEngine {
        RuntimeEngine {
            engine: self
                .engine
                .clone()
                .at(deployment.clone(), appa_engine::profile::PolicyRevision::new(revision)),
            annotators: self.annotators.clone(),
            deployment_hint: self.deployment_hint.clone(),
            naming: self.naming,
            people: std::sync::Arc::clone(&self.people),
        }
    }

    /// The policy revision this engine decides at, and stamps every batch it seals with; `None`
    /// for a deployment that serves no line yet.
    pub(crate) fn revision(&self) -> Option<u64> {
        self.engine.revision().map(|revision| revision.value())
    }

    /// The opening of a fresh root: this engine's opening batch bound to the exact bytes of the
    /// policy file the root opens under, and — for an engine deciding at a revision — naming the
    /// deployment and revision the family follows. It takes the bytes, not a key, because the key
    /// on the opening record is the engine's own type and is derived here.
    pub fn root_opening(
        &self,
        trajectory: &TrajectoryId,
        policy_file: &[u8],
        principal: Option<ReaderId>,
        settings: SessionSettings,
    ) -> Vec<Fact> {
        self.engine
            .open_trajectory(trajectory, EnginePolicyFileKey::of(policy_file), principal, settings)
            .expect("the engine's own opening batch validates against the empty log")
            .into_unsealed()
    }

    /// The opening of an independent conversation-root fork: the same opening batch, carrying
    /// the origin another family's view froze. It prepares no same-family child or return
    /// contract, and refuses an origin that names the root itself.
    pub(crate) fn root_fork_opening(
        &self,
        trajectory: &TrajectoryId,
        policy_file: &[u8],
        origin: RootForkOrigin,
        settings: SessionSettings,
    ) -> Result<Vec<Fact>, TransitionRefusal> {
        self.engine
            .open_root_fork(trajectory, EnginePolicyFileKey::of(policy_file), origin, settings)
            .map(ValidatedFactBatch::into_unsealed)
    }

    /// What an independent conversation-root fork of `trajectory` carries over from this view,
    /// in this engine's trust chain. `None` when the family never opened the trajectory or it
    /// has ended.
    pub(crate) fn root_fork_origin(&self, view: &EngineView, trajectory: &TrajectoryId) -> Option<RootForkOrigin> {
        self.engine.root_fork_origin(view, trajectory)
    }

    /// Refuse one root's log before it is trusted, including the opening gate: the log's first
    /// record must be this root's opening. Each batch is judged under the revision that decided
    /// it: this engine's own batches by this engine, earlier ones by the engine of their
    /// revision in `earlier`. The root is the log's own, so a view cannot be built against a log
    /// it does not describe.
    ///
    /// A family's last view is held, and a later log that still holds that view's records is
    /// validated only from where the view stands, batch by batch, through the validator a sealed
    /// batch passes. That view equals the one a replay of the whole log builds; anything the
    /// advance refuses is rebuilt by that whole replay instead.
    pub(crate) fn rebuild_view(
        &self,
        log: &Log,
        earlier: &[&Engine],
        views: &HeldViews,
    ) -> Result<EngineView, EngineRefusal> {
        let view = match views.advanced(&self.engine, log, earlier) {
            Some(view) => {
                // Every debug test build checks the advance against a whole replay.
                #[cfg(all(test, debug_assertions))]
                assert_eq!(
                    view,
                    self.validated(log, earlier)
                        .expect("a whole replay accepts every log an advance accepts"),
                    "an advanced view equals the view a replay of the whole log builds"
                );
                view
            }
            None => match self.extended_from_checkpoint(log, earlier) {
                Some(view) => {
                    #[cfg(all(test, debug_assertions))]
                    assert_eq!(
                        view,
                        self.validated(log, earlier)
                            .expect("a whole replay accepts every log a checkpoint advance accepts"),
                        "a checkpoint-hydrated view equals the view a replay of the whole log builds"
                    );
                    view
                }
                None => {
                    #[cfg(test)]
                    views.full_replays.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    self.validated(log, earlier)?
                }
            },
        };
        views.keep(log, &view, &[], 0);
        Ok(view)
    }

    pub(crate) fn extended_from_checkpoint(&self, log: &Log, earlier: &[&Engine]) -> Option<EngineView> {
        let checkpoint = log.checkpoint_view()?;
        if checkpoint.family() != log.root() || checkpoint.position() > log.basis() {
            return None;
        }
        let tail = log.stamped_after(checkpoint.position())?;
        let base_view = match std::sync::Arc::try_unwrap(checkpoint) {
            Ok(owned) => owned,
            Err(shared) => (*shared).clone(),
        };
        self.engine.extend(base_view, &tail, earlier).ok()
    }

    /// Where this trajectory stands in the log:
    /// never opened — the root by its opening record, a child by its fork
    /// binding — still taking events, or ended. The one replay-derived
    /// answer; the runtime keeps no flag of its own.
    pub(crate) fn liveness(&self, view: &EngineView, trajectory: &TrajectoryId) -> Liveness {
        match view.views(trajectory) {
            None => Liveness::Unopened,
            Some(views) if views.has_ended(trajectory) => Liveness::Ended,
            Some(_) => Liveness::Live,
        }
    }

    pub(crate) fn return_policy_of(
        &self,
        view: &EngineView,
        child: &TrajectoryId,
    ) -> Option<appa_engine::fact::ReturnPolicy> {
        self.engine.return_policy_of(view, child)
    }

    pub(crate) fn parent_of(&self, view: &EngineView, child: &TrajectoryId) -> Option<TrajectoryId> {
        view.views(child)?.parent_of(child).cloned()
    }

    /// Would applying this batch leave the trajectory with more than one
    /// dispatch open, not counting `uncounted`? The runtime asks only of a
    /// batch that opens one, and only when the host supplied no identity for
    /// the new call or an older open call has no identity.
    pub(crate) fn opens_a_second_dispatch(
        &self,
        view: &EngineView,
        trajectory: &TrajectoryId,
        facts: &[Fact],
        uncounted: &[EngineDispatchId],
    ) -> bool {
        let mut open: std::collections::BTreeSet<_> = view
            .views(trajectory)
            .expect("the drive refuses an unopened trajectory before any dispatch bookkeeping")
            .open_dispatches()
            .map(|(dispatch, _)| dispatch.clone())
            .filter(|dispatch| !uncounted.contains(dispatch))
            .collect();
        for fact in facts {
            match fact {
                Fact::DispatchOpened { dispatch, .. } if dispatch.trajectory() == trajectory => {
                    open.insert(dispatch.clone());
                }
                Fact::DispatchClosed { dispatch, .. } => {
                    open.remove(dispatch);
                }
                _ => {}
            }
        }
        open.len() > 1
    }

    /// The compiled policy this engine decides under.
    pub(crate) fn registry(&self) -> &appa_engine::registry::Registry {
        self.engine.registry()
    }

    /// Whom taking this offer involves, read without taking it: nobody (the plain narrowing
    /// acceptance), an authority, or a sanitizer — or why the offer no longer stands.
    /// `appa replay` reads it to take the offer a trace expects, the way the model would.
    pub(crate) fn offer_standing(
        &self,
        view: &EngineView,
        trajectory: &TrajectoryId,
        offer: &OfferId,
    ) -> crate::api::OfferStanding {
        parse_offer(offer)
            .and_then(|engine_offer| self.engine.offer_consults(view, trajectory, &engine_offer).ok())
            .map_or(crate::api::OfferStanding::Ended, offer_standing_of)
    }

    /// Which trajectory pursues this offer.
    pub(crate) fn offer_pursuer(&self, view: &EngineView, offer: &OfferId) -> Option<TrajectoryId> {
        let engine_offer = parse_offer(offer)?;
        let surfaced = view.offer_trajectory(&engine_offer)?.clone();
        let views = view.views(&surfaced)?;
        let pursuer = if views.has_ended(&surfaced) {
            views.parent_of(&surfaced).cloned().unwrap_or(surfaced)
        } else {
            surfaced
        };
        Some(pursuer)
    }

    /// The dispatches this trajectory has open, with the exact tool and
    /// canonical bytes each released. The payload is
    /// persisted once, on the opening record, so this is where a live call is
    /// read back — the runtime keeps no row of its own.
    pub(crate) fn open_dispatches(&self, view: &EngineView, trajectory: &TrajectoryId) -> Vec<OpenDispatch> {
        let Some(views) = view.views(trajectory) else {
            return Vec::new();
        };
        views
            .open_dispatches()
            .map(|(dispatch, call)| OpenDispatch {
                id: dispatch.clone(),
                tool: call.tool().as_str().to_string(),
                bytes: call.canonical_arguments().canonical_bytes().to_vec(),
            })
            .collect()
    }

    /// The tool and canonical bytes of a dispatch the log recorded, open or closed: where a
    /// repeated report is matched after its occurrence left the open set. Read from the same
    /// opening record a live call is read from.
    pub(crate) fn recorded_dispatch_call(
        &self,
        view: &EngineView,
        dispatch: &EngineDispatchId,
    ) -> Option<OpenDispatch> {
        let views = view.views(dispatch.trajectory())?;
        let call = views.dispatch_call(dispatch)?;
        Some(OpenDispatch {
            id: dispatch.clone(),
            tool: call.tool().as_str().to_string(),
            bytes: call.canonical_arguments().canonical_bytes().to_vec(),
        })
    }

    /// The batch identity whose decision released this dispatch: how a repeat of the
    /// released call names the decision it is answered from.
    pub(crate) fn decided_batch_of(&self, view: &EngineView, dispatch: &EngineDispatchId) -> Option<ProposalBatchId> {
        self.engine.batch_of_dispatch(view, dispatch)
    }

    /// Where one fork stands in the rebuilt view. The runtime uses it
    /// to find the family's forks still open for binding, and the child
    /// a spawn's fork was bound to when that spawn's result arrives.
    pub(crate) fn fork_status(&self, view: &EngineView, fork: &ForkId) -> ForkStatus {
        self.engine.fork_status(view, fork)
    }

    /// The family's forks in flight: prepared, bound to no child, their
    /// spawn dispatch still open. The runtime binds a child start that
    /// names no spawn to the one fork here.
    pub(crate) fn forks_in_flight(&self, view: &EngineView) -> Vec<ForkId> {
        self.engine.forks_in_flight(view)
    }

    pub(crate) fn is_quiescent(&self, view: &EngineView) -> bool {
        self.engine.is_quiescent(view)
    }

    /// The fork one child was bound to, or `None` for a trajectory
    /// the family never forked — for a child start the harness
    /// delivers again: it names the fork it already bound.
    pub(crate) fn fork_of(&self, view: &EngineView, child: &TrajectoryId) -> Option<ForkId> {
        self.engine.fork_of(view, child)
    }

    /// A view of `facts`, every batch of them decided at this engine's revision, for tests that
    /// build a log record by record.
    #[cfg(test)]
    fn viewed(&self, facts: Vec<Fact>, family: &TrajectoryId, position: u64) -> Result<EngineView, TransitionRefusal> {
        self.engine.view(family, facts, position)
    }

    fn validated(&self, log: &Log, earlier: &[&Engine]) -> Result<EngineView, EngineRefusal> {
        use appa_engine::engine::ReplayRefusal;
        let error = match self.engine.replay(log.root(), &log.stamped_batches(), earlier) {
            Ok(view) => return Ok(view),
            // The runtime replayed through an engine it placed at no revision: its bug, not the
            // log's.
            Err(error @ ReplayRefusal::Transition(TransitionRefusal::NoRevision)) => {
                return Err(EngineRefusal::Invariant {
                    detail: error.to_string(),
                });
            }
            Err(ReplayRefusal::Transition(error)) => error,
            Err(error @ ReplayRefusal::Unstamped { .. }) => {
                return Err(EngineRefusal::UntrustedLog {
                    detail: error.to_string(),
                    class: ReplayRefusalClass("unstamped_batch"),
                });
            }
            Err(ReplayRefusal::NewerRevision { batch, .. }) => {
                return Err(EngineRefusal::PolicyMoved {
                    revision: batch.value(),
                });
            }
            Err(error @ ReplayRefusal::PolicyUnavailable { .. }) => {
                return Err(EngineRefusal::Invariant {
                    detail: error.to_string(),
                });
            }
            Err(error @ ReplayRefusal::RevisionRegressed { .. }) => {
                return Err(EngineRefusal::UntrustedLog {
                    detail: error.to_string(),
                    class: ReplayRefusalClass("revision_regressed"),
                });
            }
        };
        // The class is taken from the variant, not from the message: by the next
        // line the discriminant is gone and only prose is left.
        let class = ReplayRefusalClass::from(&error);
        Err(match error {
            TransitionRefusal::Unopened | TransitionRefusal::Opening(_) => EngineRefusal::OpeningMismatch {
                detail: error.to_string(),
                class,
            },
            error => EngineRefusal::UntrustedLog {
                detail: error.to_string(),
                class,
            },
        })
    }

    /// The canonical bytes of one proposed call, for the byte-exact dispatch
    /// matching of provider-run tools. `None` when the call cannot canonicalize — an
    /// unknown tool or schema-invalid arguments never match a dispatched
    /// call, whose bytes the engine validated.
    /// The canonical bytes of `call`'s arguments, as a dispatch records them. They depend on the
    /// arguments alone, so a call released under an earlier revision still matches its dispatch
    /// after the head stops declaring its tool or changes its schema.
    pub(crate) fn canonical_bytes(&self, call: &ProposedCall) -> Option<Vec<u8>> {
        appa_engine::params::CanonicalArguments::parse(call.arguments.get().as_bytes())
            .ok()
            .map(|arguments| arguments.canonical_bytes().to_vec())
    }

    /// The records `facts` — a stretch of `view`'s log — hold for each recorder: every release,
    /// outcome and unreleased proposal of a call whose declaration names that recorder, in log
    /// order. A release carries the label the call published
    /// ([`appa_engine::engine::Engine::published_label`]) and the evidence its Annotator pinned.
    pub(crate) fn recorder_records(
        &self,
        view: &EngineView,
        facts: &[Fact],
    ) -> std::collections::BTreeMap<String, Vec<serde_json::Value>> {
        let mut records: std::collections::BTreeMap<String, Vec<serde_json::Value>> = Default::default();
        let call_of = |dispatch: &EngineDispatchId| {
            view.views(dispatch.trajectory())
                .and_then(|views| views.dispatch_call(dispatch).cloned())
        };
        for fact in facts {
            let (call, record) = match fact {
                Fact::DispatchOpened { dispatch, .. } => {
                    let Some(call) = call_of(dispatch) else { continue };
                    let label = match self.engine.published_label(view, dispatch) {
                        Ok(label) => label,
                        Err(error) => {
                            tracing::warn!(?error, "a release's published label could not be derived");
                            continue;
                        }
                    };
                    let record = serde_json::json!({
                        "record": "released",
                        "dispatch": dispatch_key(dispatch),
                        "tool": call.tool().as_str(),
                        "arguments": call.arguments(),
                        "label": self.wire_label(&label),
                        "evidence": annotation_evidence(&call),
                    });
                    (call, record)
                }
                Fact::DispatchSucceeded { dispatch, .. } => {
                    let Some(call) = call_of(dispatch) else { continue };
                    let record = outcome_record(dispatch, "success");
                    (call, record)
                }
                Fact::DispatchClosed { dispatch, outcome, .. } => {
                    let Some(call) = call_of(dispatch) else { continue };
                    let outcome = match outcome {
                        CloseOutcome::Success { .. } => "success",
                        CloseOutcome::SuccessAbandoned => "abandoned",
                        CloseOutcome::Failure | CloseOutcome::FailureWithBody { .. } => "failure",
                        CloseOutcome::Indeterminate => "indeterminate",
                    };
                    (call, outcome_record(dispatch, outcome))
                }
                Fact::ProposalBatchDecided {
                    trajectory,
                    batch,
                    proposals,
                    released,
                    ..
                } => {
                    let digests: Vec<_> = proposals.iter().map(|call| call.digest()).collect();
                    let released: Vec<_> = released.iter().map(|dispatch| *dispatch.digest()).collect();
                    for at in unreleased(&digests, &released) {
                        let call = &proposals[at];
                        if let Some(recorder) = self.engine.recorder(call) {
                            records
                                .entry(recorder.as_str().to_string())
                                .or_default()
                                .push(serde_json::json!({
                                    "record": "unreleased",
                                    "trajectory": trajectory.as_str(),
                                    "batch": batch.as_str(),
                                    "tool": call.tool().as_str(),
                                    "arguments": call.arguments(),
                                    "evidence": annotation_evidence(call),
                                }));
                        }
                    }
                    continue;
                }
                _ => continue,
            };
            if let Some(recorder) = self.engine.recorder(&call) {
                records.entry(recorder.as_str().to_string()).or_default().push(record);
            }
        }
        records
    }

    /// A label as a recorder reads it: the rank's name, and the audience as `"public"` or as its
    /// intersection of union clauses, each clause the list of its entries in the policy's own
    /// spellings — so a single clause is exactly the audience an annotation answer can return.
    fn wire_label(&self, label: &Label) -> serde_json::Value {
        let chain = self.engine.registry().trust_chain();
        let top = Trust::new((chain.len() - 1) as u8);
        let trust = chain.name_of(label.trust.min(top)).unwrap_or_default();
        let audience = match label.audience.is_public() {
            true => serde_json::json!("public"),
            false => serde_json::json!(
                label
                    .audience
                    .clauses()
                    .map(crate::consult::clause_entries)
                    .collect::<Vec<_>>()
            ),
        };
        serde_json::json!({ "trust": trust, "audience": audience })
    }

    /// Render one trajectory's current label from the rebuilt view, for the
    /// statusline. A projection read: no engine event, no fact, nothing
    /// gated.
    pub(crate) fn trajectory_status(
        &self,
        view: &EngineView,
        trajectory: &TrajectoryId,
        settings: SessionSettings,
    ) -> Option<TrajectoryStatus> {
        let current = view.views(trajectory)?.current_label();
        let label = self.render_label(&current)?;
        Some(TrajectoryStatus {
            trajectory: terminal_safe(&trajectory.0),
            trust: label.trust,
            audience: label.audience,
            settings,
        })
    }

    /// The trust chain this engine's labels rank against.
    pub(crate) fn trust_chain(&self) -> &appa_engine::registry::TrustChain {
        self.engine.registry().trust_chain()
    }

    /// The label by name: each dimension as chain names and reader ids.
    pub(crate) fn render_label(&self, label: &Label) -> Option<AuditLabel> {
        let chain = self.engine.registry().trust_chain();
        let trust = if label.trust == Trust::new(u8::MAX) {
            chain
                .name_of(Trust::new((chain.len() - 1) as u8))
                .expect("a validated chain names its top rank")
                .to_string()
        } else {
            match chain.name_of(label.trust) {
                Some(name) => name.to_string(),
                None => {
                    tracing::warn!(
                        rank = label.trust.rank(),
                        "render refused: the trust bound has no chain name"
                    );
                    return None;
                }
            }
        };
        Some(AuditLabel {
            trust: terminal_safe(&trust),
            audience: terminal_safe(&audience_wire(&label.audience)),
        })
    }

    /// Render the family's recorded decisions from its persisted log. Like
    /// [`RuntimeEngine::trajectory_status`], a projection read.
    pub(crate) fn audit(&self, log: &Log, earlier: &[&Engine]) -> Result<Option<Vec<AuditEntry>>, EngineRefusal> {
        self.validated(log, earlier)?;
        let facts = log.facts();
        let mut prepared: std::collections::HashMap<ForkId, (String, Label)> = std::collections::HashMap::new();
        for fact in facts {
            if let Fact::ForkPrepared {
                fork,
                snapshot,
                trajectory,
                ..
            } = fact
            {
                prepared.insert(
                    fork.clone(),
                    (terminal_safe(trajectory.as_str()), snapshot.seed().clone()),
                );
            }
        }
        let initiated = Initiated::of(facts);
        // The log binds each identified call to its dispatch in the batch that opened it.
        let calls: BTreeMap<&appa_engine::value::DispatchId, &str> = log
            .call_bindings()
            .map(|binding| (binding.dispatch, binding.call_id))
            .collect();
        let mut entries = Vec::new();
        for fact in facts {
            let event = match fact {
                Fact::ForkOpened { fork, .. } => match prepared.get(fork) {
                    Some((parent, seed)) => match self.render_label(seed) {
                        Some(seed) => AuditEvent::Forked {
                            parent: parent.clone(),
                            seed,
                        },
                        // A seed bound this deployment cannot name.
                        None => return Ok(None),
                    },
                    // A child opened with no recorded preparation in this read.
                    None => continue,
                },
                _ => match self.audit_event(fact, &initiated) {
                    Some(Some(event)) => event,
                    // A record the audit does not show.
                    Some(None) => continue,
                    // A bound this deployment cannot name.
                    None => return Ok(None),
                },
            };
            entries.push(AuditEntry {
                trajectory: terminal_safe(fact.trajectory().as_str()),
                call_id: dispatch_of(fact)
                    .and_then(|dispatch| calls.get(dispatch))
                    .map(|call| terminal_safe(call)),
                event,
            });
        }
        Ok(Some(entries))
    }

    fn audit_event(&self, fact: &Fact, initiated: &Initiated<'_>) -> Option<Option<AuditEvent>> {
        let event = match fact {
            Fact::DispatchOpened {
                tool,
                proposed_label,
                proposed_effects,
                ..
            } => AuditEvent::Released {
                tool: terminal_safe(tool.as_str()),
                label: self.render_label(proposed_label)?,
                effects: effect_names(proposed_effects),
            },
            Fact::DispatchSucceeded { effects, .. } => AuditEvent::EffectsCommitted {
                effects: effect_names(effects),
            },
            Fact::DispatchClosed { outcome, .. } => AuditEvent::Closed {
                outcome: match outcome {
                    CloseOutcome::Success { effects } => DispatchOutcome::Ran {
                        effects: effect_names(effects),
                    },
                    CloseOutcome::Failure | CloseOutcome::FailureWithBody { .. } => DispatchOutcome::Failed,
                    CloseOutcome::Indeterminate => DispatchOutcome::Unknown,
                    CloseOutcome::SuccessAbandoned => DispatchOutcome::Ran { effects: Vec::new() },
                },
            },
            Fact::ValueAdmitted { value, .. } => AuditEvent::Admitted {
                label: self.render_label(&value.label)?,
            },
            Fact::Ruling { authority, .. } => AuditEvent::Ruled {
                authority: terminal_safe(authority.as_str()),
            },
            Fact::Denial { authority, .. } => AuditEvent::Denied {
                authority: terminal_safe(authority.as_str()),
            },
            Fact::Acceptance {
                dispatch, narrowing, ..
            } => AuditEvent::Narrowed {
                from: self.render_label(&narrowing.from)?,
                to: self.render_label(&narrowing.to)?,
                initiator: initiated.approval(dispatch),
            },
            Fact::CandidateAccepted { offer, narrowing, .. } => AuditEvent::Narrowed {
                from: self.render_label(&narrowing.from)?,
                to: self.render_label(&narrowing.to)?,
                initiator: initiated.offer(offer),
            },
            Fact::OutputSanitizerBound { sanitizer, .. } => AuditEvent::SanitizerBound {
                sanitizer: terminal_safe(sanitizer.as_str()),
            },
            Fact::OutputWithheld { .. } => AuditEvent::OutputWithheld,
            Fact::CandidateDerived { sanitizer, .. } => AuditEvent::Sanitized {
                sanitizer: terminal_safe(sanitizer.as_str()),
            },
            Fact::ChildReturn { value, derivation, .. } => AuditEvent::ChildReturn {
                sanitizer: match derivation {
                    ReturnDerivation::Raw => None,
                    ReturnDerivation::Sanitized { sanitizer, .. } => Some(terminal_safe(sanitizer.as_str())),
                },
                label: self.render_label(&value.label)?,
            },
            Fact::ReturnDeferred { value, .. } => AuditEvent::ReturnDeferred {
                label: self.render_label(&value.label)?,
            },
            Fact::ReturnAccepted { narrowing, .. } => AuditEvent::Narrowed {
                from: self.render_label(&narrowing.from)?,
                to: self.render_label(&narrowing.to)?,
                initiator: None,
            },
            Fact::ReturnDiscarded { .. } => AuditEvent::ReturnDiscarded,
            Fact::Boundary { kind, .. } => match kind {
                BoundaryKind::Merge { .. } => AuditEvent::Merged,
                BoundaryKind::VoidReturn => AuditEvent::VoidReturn,
                BoundaryKind::Resume { seed } => AuditEvent::Resumed {
                    seed: self.render_label(seed)?,
                },
            },
            Fact::TrajectoryOpened(_) | Fact::ProposalBatchDecided { .. } => return Some(None),
            Fact::OfferOpened { .. }
            | Fact::OfferAccepted { .. }
            | Fact::OfferDenied { .. }
            | Fact::OfferInvalidated { .. }
            | Fact::CallApproved { .. }
            | Fact::CallApprovalConsumed { .. }
            | Fact::CandidateConsumed { .. }
            | Fact::BasisAdvanced { .. } => return Some(None),
            Fact::ForkPrepared { .. } | Fact::ForkOpened { .. } => return Some(None),
        };
        Some(Some(event))
    }

    pub(crate) fn handle(
        &self,
        view: &EngineView,
        trajectory: &TrajectoryId,
        event: EngineEvent,
        presentation: &EmbeddedPresentationOptions,
    ) -> Result<EngineDecision, EngineRefusal> {
        match event {
            EngineEvent::ToolCalls {
                calls,
                evidence,
                entropy,
            } => self.tool_calls(view, trajectory, &calls, &evidence, &entropy, presentation),
            EngineEvent::ModelResponse {
                call,
                evidence,
                entropy,
                spawn,
                replay,
                occurrence,
            } => self.model_response(
                view,
                trajectory,
                &call,
                &evidence,
                &entropy,
                spawn,
                replay,
                occurrence,
                presentation,
            ),
            EngineEvent::ToolOutcome {
                dispatch,
                outcome,
                evidence,
                entropy,
            } => self.tool_outcome(view, &dispatch, &outcome, &evidence, &entropy, presentation),
            EngineEvent::ExecuteOffer {
                trajectory: owner,
                offer,
                initiator,
                declared,
                evidence,
                entropy,
                cwd,
                occurrence,
            } => self.execute_offer(
                view,
                &owner,
                &offer,
                initiator,
                &declared,
                &evidence,
                &entropy,
                cwd.as_deref(),
                occurrence,
                presentation,
            ),
            EngineEvent::BindFork { fork, child } => self.bind_fork(view, &fork, &child),
            EngineEvent::ChildReturn { child, value, evidence } => {
                self.child_return(view, &child, value, &evidence, presentation)
            }
            EngineEvent::SettleReturn {
                trajectory: parent,
                id,
                decision,
            } => self.settle_return(view, parent, id, decision),
            EngineEvent::ImportContext { sources } => {
                let batch = self.engine.import_context(view, trajectory, sources).map_err(|error| {
                    EngineRefusal::Invariant {
                        detail: format!("importing context: {error}"),
                    }
                })?;
                Ok(EngineDecision {
                    append: batch.map(ValidatedFactBatch::into_unsealed),
                    then: Next::Done,
                })
            }
        }
    }

    fn tool_calls(
        &self,
        view: &EngineView,
        trajectory: &TrajectoryId,
        calls: &[(String, ProposedCall, bool)],
        evidence: &[ExternalEvidence],
        entropy: &OfferNonce,
        presentation: &EmbeddedPresentationOptions,
    ) -> Result<EngineDecision, EngineRefusal> {
        let views = view.views(trajectory).ok_or(EngineRefusal::Ended)?;
        let mut answers = vec![BatchAnswer::Singleton; calls.len()];
        let mut recorded = Vec::new();
        let mut proposals = Vec::new();
        let mut requests = Vec::new();
        let batch = batch_id(entropy);
        for (index, (id, call, singleton)) in calls.iter().enumerate() {
            if *singleton {
                continue;
            }
            let resolved = match self
                .engine
                .resolve_call(ToolName::new(call.tool.clone()), call.arguments.get().as_bytes())
            {
                Ok(call) => call,
                Err(EngineError::UnknownTool(tool)) => {
                    answers[index] = BatchAnswer::Refused(EngineRefusal::UndeclaredTool { tool });
                    continue;
                }
                Err(error) => {
                    answers[index] = BatchAnswer::Denied(integrity_feedback(malformed_feedback(&error, self.naming)));
                    continue;
                }
            };
            let scoped: Vec<_> = evidence
                .iter()
                .filter_map(|entry| match entry {
                    ExternalEvidence::ForProposal { id: owner, answer } if owner == id => Some((**answer).clone()),
                    _ => None,
                })
                .collect();
            let annotation = match self.answers_for(&views, &resolved, call.cwd.as_deref(), &scoped) {
                Ok(answers) => answers.annotation,
                Err(AnnotationNeed::Consult(Resolution(asks))) => {
                    requests.extend(asks.into_iter().map(|request| (id.clone(), request)));
                    continue;
                }
                Err(AnnotationNeed::Refused(error)) => {
                    answers[index] = BatchAnswer::Refused(error);
                    continue;
                }
            };
            if views.has_ordinary_approval(&resolved.with_annotation(annotation.clone())) {
                continue;
            }
            proposals.push(CoreProposedCall {
                tool: ToolName::new(call.tool.clone()),
                arguments: call.arguments.get().as_bytes().to_vec(),
                annotation,
            });
            recorded.push(index);
        }
        if !requests.is_empty() {
            return Ok(EngineDecision::deliver(Next::ProposalConsults(requests)));
        }
        while !recorded.is_empty() {
            let judged = self.judge_under_audience(
                view.principal(),
                evidence,
                UnresolvedAudience::Denied {
                    tool: &calls[recorded[0]].1.tool,
                },
                |audience| {
                    self.engine.handle(
                        view,
                        CoreEvent::Proposals(ProposalBatch {
                            occurrence: None,
                            id: batch.clone(),
                            trajectory: trajectory.clone(),
                            provider_results: Vec::new(),
                            proposals: proposals.clone(),
                            spawn: None,
                            offer_nonce: engine_nonce(entropy),
                            evidence: Vec::new(),
                            audience: audience.clone(),
                        }),
                    )
                },
            )?;
            let decision = match judged {
                AudienceRound::Judged(decision) => decision,
                AudienceRound::Presented(decision) if matches!(decision.then, Next::ResolveExternal(_)) => {
                    return Ok(decision);
                }
                // A failed membership lookup may affect only some calls. Each singleton
                // resolves its own audience, so unrelated siblings can still proceed.
                AudienceRound::Failed(_) if calls.len() > 1 => {
                    recorded.clear();
                    break;
                }
                AudienceRound::Presented(_) => {
                    recorded.clear();
                    break;
                }
                AudienceRound::Failed(error) => return Err(proposal_refusal(error)),
            };
            match decision.follow_up {
                FollowUp::Malformed { position, error } => {
                    answers[recorded.remove(position)] =
                        BatchAnswer::Denied(integrity_feedback(malformed_feedback(&error, self.naming)));
                    proposals.remove(position);
                }
                FollowUp::Proposals {
                    released: releases,
                    blocked,
                    ..
                } => {
                    let facts = decision.append.map(ValidatedFactBatch::into_unsealed).ok_or_else(|| {
                        EngineRefusal::Invariant {
                            detail: "a fresh proposal batch has no facts".into(),
                        }
                    })?;
                    let mut releases = releases.into_iter();
                    for fact in &facts {
                        if let Fact::DispatchOpened {
                            dispatch,
                            subject: appa_engine::basis::SubjectKey::Call { position, .. },
                            ..
                        } = fact
                        {
                            let release = releases.next().filter(|r| &r.dispatch == dispatch).ok_or_else(|| {
                                EngineRefusal::Invariant {
                                    detail: "a proposal opening has no matching release".into(),
                                }
                            })?;
                            answers[recorded[*position as usize]] = BatchAnswer::Allowed(released(&batch, &release));
                        }
                    }
                    let bounds = self.return_bounds(&views);
                    let mut blocks = blocked.into_iter();
                    for index in &recorded {
                        if matches!(answers[*index], BatchAnswer::Singleton) {
                            let block = blocks.next().ok_or_else(|| EngineRefusal::Invariant {
                                detail: "a proposal has no decision".into(),
                            })?;
                            answers[*index] =
                                BatchAnswer::Denied(self.block_delivery(&block, &views, &bounds, presentation));
                        }
                    }
                    return Ok(EngineDecision {
                        append: Some(facts),
                        then: Next::ToolCalls {
                            answers,
                            recorded,
                            batch,
                        },
                    });
                }
                _ => {
                    return Err(EngineRefusal::Invariant {
                        detail: "unexpected proposal batch decision".into(),
                    });
                }
            }
        }
        Ok(EngineDecision::deliver(Next::ToolCalls {
            answers,
            recorded,
            batch,
        }))
    }

    #[allow(clippy::too_many_arguments)]
    fn model_response(
        &self,
        view: &EngineView,
        trajectory: &TrajectoryId,
        call: &ProposedCall,
        evidence: &[ExternalEvidence],
        entropy: &OfferNonce,
        spawn: Option<SpawnMark>,
        replay: Option<ReplayProposal>,
        occurrence: Option<appa_engine::value::CallOccurrence>,
        presentation: &EmbeddedPresentationOptions,
    ) -> Result<EngineDecision, EngineRefusal> {
        if let Some(batch) = replay {
            return self.replay_response(view, trajectory, call, &batch, spawn, entropy, presentation);
        }
        // `appa/do_something` is decided only by the deployment that declares it: a wildcard
        // never covers it, so a deployment that does not serve it refuses the name.
        if call.tool == crate::do_something::NAME && !crate::do_something::is_served(self.engine.registry()) {
            return Err(EngineRefusal::UndeclaredTool {
                tool: call.tool.clone(),
            });
        }
        let resolved = match self
            .engine
            .resolve_call(ToolName::new(call.tool.clone()), call.arguments.get().as_bytes())
        {
            Ok(resolved) => resolved,
            // A tool no declaration and no wildcard covers is refused before anything is
            // judged: a typed refusal, never model feedback, and nothing is appended.
            Err(EngineError::UnknownTool(tool)) => return Err(EngineRefusal::UndeclaredTool { tool }),
            Err(error) => {
                return Ok(deny(malformed_feedback(&error, self.naming), Outcomes::Integrity));
            }
        };
        let Some(views) = view.views(trajectory) else {
            return Err(EngineRefusal::Invariant {
                detail: "deciding a proposal for a trajectory the log has not opened".to_string(),
            });
        };
        let CallAnswers { annotation } = match self.do_something_pin(&resolved) {
            Some(pin) => CallAnswers { annotation: Some(pin?) },
            None => match self.answers_for(&views, &resolved, call.cwd.as_deref(), evidence) {
                Ok(answers) => answers,
                Err(AnnotationNeed::Consult(Resolution(requests))) => {
                    return Ok(EngineDecision::deliver(Next::ResolveExternal(requests)));
                }
                Err(AnnotationNeed::Refused(refusal)) => return Err(refusal),
            },
        };
        let proposed = CoreProposedCall {
            tool: ToolName::new(call.tool.clone()),
            arguments: call.arguments.get().as_bytes().to_vec(),
            annotation,
        };
        // A deployment that does not control context releases the marked call
        // unmarked, so the batch may be decided twice. The mark is all that
        // differs between the two attempts.
        let judged = self.judge_under_audience(
            view.principal(),
            evidence,
            UnresolvedAudience::Denied { tool: &call.tool },
            |audience| {
                let decide = |spawn: Option<SpawnMark>| {
                    let batch = ProposalBatch {
                        occurrence: occurrence.clone(),
                        id: batch_id(entropy),
                        trajectory: trajectory.clone(),
                        provider_results: Vec::new(),
                        proposals: vec![proposed.clone()],
                        spawn,
                        offer_nonce: engine_nonce(entropy),
                        evidence: evidence
                            .iter()
                            .filter_map(|entry| match entry {
                                ExternalEvidence::Held { message } => Some(Evidence::Held {
                                    position: 0,
                                    message: message.clone(),
                                }),
                                _ => None,
                            })
                            .collect(),
                        audience: audience.clone(),
                    };
                    self.engine.handle(view, CoreEvent::Proposals(batch))
                };
                match decide(spawn) {
                    Err(TransitionError::SpawnUncontrolled) if spawn.is_some() => decide(None),
                    decided => decided,
                }
            },
        )?;
        let decision = match judged {
            AudienceRound::Judged(decision) => decision,
            AudienceRound::Presented(decision) => return Ok(decision),
            AudienceRound::Failed(error) => return Err(proposal_refusal(error)),
        };
        let append = decision.append.map(ValidatedFactBatch::into_unsealed);
        let then = self.deliver_proposals(
            &batch_id(entropy),
            decision.follow_up,
            &views,
            &self.return_bounds(&views),
            presentation,
        )?;
        Ok(EngineDecision { append, then })
    }

    /// Replay a recorded batch after checking its trajectory, call bytes and spawn mark.
    /// Reuse its annotations and pinned audience and file evidence without new consults.
    /// The engine validates the batch identity and returns no append. Reject changed content.
    #[allow(clippy::too_many_arguments)]
    fn replay_response(
        &self,
        view: &EngineView,
        trajectory: &TrajectoryId,
        call: &ProposedCall,
        replay: &ReplayProposal,
        marked: Option<SpawnMark>,
        entropy: &OfferNonce,
        presentation: &EmbeddedPresentationOptions,
    ) -> Result<EngineDecision, EngineRefusal> {
        let batch = &replay.batch;
        let recorded = self
            .engine
            .recorded_batch(view, batch)
            .ok_or_else(|| EngineRefusal::Invariant {
                detail: "a bound call names a batch the log has not decided".to_string(),
            })?;
        if recorded.trajectory != *trajectory {
            return Err(EngineRefusal::CallIdReused);
        }
        let Some(proposal) = recorded.proposals.get(replay.position) else {
            return Err(EngineRefusal::Invariant {
                detail: "the bound position is outside the recorded batch".to_string(),
            });
        };
        // The repeat must name the recorded call byte for byte. It is matched on its arguments
        // alone: the head need not still declare the tool the decision released.
        let arguments = appa_engine::params::CanonicalArguments::parse(call.arguments.get().as_bytes())
            .map_err(|_| EngineRefusal::CallIdReused)?;
        if proposal.tool().as_str() != call.tool
            || proposal.canonical_arguments().canonical_bytes() != arguments.canonical_bytes()
        {
            return Err(EngineRefusal::CallIdReused);
        }
        // The spawn mark is payload: a repeat wears the mark the decision recorded. A batch
        // recorded unmarked answers a marked repeat only where the deployment never controlled
        // the mark — the first delivery was decided unmarked the same way.
        let fallback = recorded.spawn.is_none() && marked.is_some() && !self.engine.profile().context_control();
        if recorded.spawn != marked && !fallback {
            return Err(EngineRefusal::CallIdReused);
        }
        let views = view.views(trajectory).ok_or_else(|| EngineRefusal::Invariant {
            detail: "replaying a proposal for a trajectory the log has not opened".to_string(),
        })?;
        let repeated = ProposalBatch {
            occurrence: None,
            id: batch.clone(),
            trajectory: trajectory.clone(),
            provider_results: Vec::new(),
            proposals: recorded
                .proposals
                .iter()
                .map(|call| CoreProposedCall {
                    tool: call.tool().clone(),
                    arguments: serde_json::to_vec(call.arguments())
                        .expect("a recorded call's arguments serialize back"),
                    annotation: call.annotation().cloned(),
                })
                .collect(),
            spawn: recorded.spawn,
            offer_nonce: engine_nonce(entropy),
            evidence: recorded
                .proposals
                .iter()
                .enumerate()
                .filter_map(|(position, call)| {
                    call.held().map(|message| Evidence::Held {
                        position,
                        message: message.clone(),
                    })
                })
                .collect(),
            audience: recorded.evidence.clone(),
        };
        let decision = self
            .engine
            .handle(view, CoreEvent::Proposals(repeated))
            .map_err(|error| match error {
                TransitionError::BatchIdentityConflict => EngineRefusal::CallIdReused,
                TransitionError::BranchEnded => EngineRefusal::Ended,
                error => EngineRefusal::Invariant {
                    detail: format!("replaying a proposal: {error}"),
                },
            })?;
        if decision.append.is_some() {
            return Err(EngineRefusal::Invariant {
                detail: "a repeated proposal would append: the record did not hold".to_string(),
            });
        }
        let then = match decision.follow_up {
            FollowUp::Proposals {
                released: releases,
                blocked,
                settled,
                ..
            } => {
                let pending = views.proposal_block(batch, replay.position as u32);
                let matches_dispatch = |id: &EngineDispatchId| replay.dispatch.as_ref() == Some(id);
                if let Some(release) = releases.into_iter().find(|release| matches_dispatch(&release.dispatch)) {
                    Next::ModelResponse {
                        invocations: vec![released(batch, &release)],
                        feedback: Vec::new(),
                    }
                } else if let Some(settled) = settled.into_iter().find(|settled| matches_dispatch(&settled.dispatch)) {
                    // The release stands after its outcome landed: the repeat of the call is
                    // answered with the dispatch and fork binding it first released.
                    let fork = ForkId::of(&settled.dispatch);
                    let release = Released {
                        dispatch: settled.dispatch,
                        call: settled.call,
                        fork: (!matches!(self.engine.fork_status(view, &fork), ForkStatus::Unprepared)).then_some(fork),
                    };
                    Next::ModelResponse {
                        invocations: vec![released(batch, &release)],
                        feedback: Vec::new(),
                    }
                } else if let Some(block) = blocked.into_iter().find(|block| Some(block.block_id) == pending) {
                    let feedback = self.block_delivery(&block, &views, &self.return_bounds(&views), presentation);
                    Next::ModelResponse {
                        invocations: Vec::new(),
                        feedback: vec![feedback],
                    }
                } else {
                    deny(
                        "[appa] this call's earlier decision no longer stands; propose it again".to_string(),
                        Outcomes::Integrity,
                    )
                    .then
                }
            }
            other => {
                return Err(EngineRefusal::Invariant {
                    detail: format!("a repeated proposal produced a non-proposal follow-up: {other:?}"),
                });
            }
        };
        Ok(EngineDecision { append: None, then })
    }

    fn deliver_proposals(
        &self,
        batch: &ProposalBatchId,
        follow_up: FollowUp,
        views: &Views,
        bounds: &ReturnBounds,
        presentation: &EmbeddedPresentationOptions,
    ) -> Result<Next, EngineRefusal> {
        match follow_up {
            FollowUp::Proposals {
                released: releases,
                blocked,
                spent,
                settled,
                ..
            } => {
                if let Some(release) = releases.into_iter().next() {
                    return Ok(Next::ModelResponse {
                        invocations: vec![released(batch, &release)],
                        feedback: Vec::new(),
                    });
                }
                if let Some(block) = blocked.into_iter().next() {
                    let feedback = self.block_delivery(&block, views, bounds, presentation);
                    return Ok(Next::ModelResponse {
                        invocations: Vec::new(),
                        feedback: vec![feedback],
                    });
                }
                if !spent.is_empty() || !settled.is_empty() {
                    return Ok(deny_next(
                        "[appa] this call's earlier decision no longer stands; propose it again".to_string(),
                        Outcomes::Integrity,
                    ));
                }
                Err(EngineRefusal::Invariant {
                    detail: "a non-empty proposal produced no release, block, or repeat answer".to_string(),
                })
            }
            FollowUp::Malformed { error, .. } => {
                Ok(deny_next(malformed_feedback(&error, self.naming), Outcomes::Integrity))
            }
            other => Err(EngineRefusal::Invariant {
                detail: format!("a proposal produced a non-proposal follow-up: {other:?}"),
            }),
        }
    }

    fn block_delivery(
        &self,
        block: &CoreBlocked,
        views: &Views,
        bounds: &ReturnBounds,
        presentation: &EmbeddedPresentationOptions,
    ) -> Feedback {
        let block = &self.offered(block, self.denied_by_a_person(views, &block.call));
        // Export gap classes, never recipient sets, review text, or call values.
        let gaps: BTreeSet<&str> = block
            .block
            .raw
            .requirement_gaps
            .iter()
            .map(|gap| {
                use appa_engine::check::Gap;
                match gap {
                    Gap::TrustFloor { .. } => "trust_floor",
                    Gap::Includes { .. } => "includes",
                    Gap::Prior(_) => "prior",
                    Gap::NoPrior(_) => "no_prior",
                    Gap::Attention(_) => "attention",
                }
            })
            .collect();
        tracing::Span::current().record("appa.policy.gaps", tracing::field::debug(&gaps));
        tracing::Span::current().record("appa.policy.narrowing", block.block.raw.narrowing.is_some());
        let offers: Vec<(OfferId, PlanId)> = block
            .offers
            .iter()
            .map(|(offer, plan)| (offer_id(offer), *plan))
            .collect();
        let registry = self.engine.registry();
        let current_block = Some(&block.block_id);
        let prior = PriorGuidance {
            seen_narrowing: views.has_prior_offer_matching(current_block, |plan| plan.narrowing().is_some()),
            seen_return_decl: views.has_prior_offer_matching(current_block, |plan| plan.return_step().is_some()),
            seen_output_sanitizer: views
                .has_prior_offer_matching(current_block, |plan| plan.sanitizer().is_some() && plan.hop().is_none()),
        };
        let rendered = block_feedback(
            &block.block,
            &offers,
            registry,
            bounds,
            self.naming,
            block.call.tool().as_str(),
            block.spawn,
            presentation,
            prior,
        );
        let review = self.pending_reviews(block, views, &offers);
        let outcomes = block_outcomes(block);
        Feedback {
            text: rendered.text,
            recorded: matches!(outcomes, Outcomes::HardBlock).then(|| {
                crate::events::RuntimeEvent::NoRemedy(crate::events::NoRemedy {
                    tool: block.call.tool().as_str().to_string(),
                    gaps: block.block.raw.requirement_gaps.clone(),
                    narrowing: block.block.raw.narrowing.clone(),
                    unanswerable: block.block.unanswerable.clone(),
                })
            }),
            outcomes,
            offers: self.offered_remedies(block, offers.into_iter().map(|(offer, _)| offer).collect()),
            display: Some(rendered.display),
            review,
        }
    }

    /// Whether a person denied exactly this call on this trajectory.
    fn denied_by_a_person(&self, views: &Views, call: &ResolvedCall) -> bool {
        views
            .denials_of(call)
            .any(|authority| self.people.contains(authority.as_str()))
    }

    /// The gaps a person rules on under this plan.
    fn asked_of_people<'a>(&self, plan: &'a ExecutableRemedyPlan) -> Vec<&'a appa_engine::check::Gap> {
        plan.required
            .iter()
            .filter(|ruling| self.people.contains(ruling.authority.as_str()))
            .flat_map(|ruling| &ruling.covers)
            .collect()
    }

    /// Whether `plan` asks a person for what `other` settles without one: the two reach the same
    /// release, and `other` leaves less of it to a person.
    fn waits_for(&self, plan: &ExecutableRemedyPlan, other: &ExecutableRemedyPlan) -> bool {
        let (asked, less) = (self.asked_of_people(plan), self.asked_of_people(other));
        less.len() < asked.len() && less.iter().all(|gap| asked.contains(gap)) && plan.differs_only_in_rulings(other)
    }

    /// The block as the agent may act on it. Two rules about people decide which of its plans are
    /// offered, so neither depends on which plan an agent picks:
    ///
    /// - A person is asked last. A plan that asks one waits while another plan can settle the
    ///   same gaps without one. The other authority's denial ends its own plan, and the block
    ///   that follows offers the person's; so does its missing answer ([`Self::asked_instead`]).
    /// - A person's denial is final (`denied`). No plan asks any authority about that call again on this
    ///   trajectory. A plan that asks none, such as a sanitizer's, is still offered.
    fn offered(&self, block: &CoreBlocked, denied: bool) -> CoreBlocked {
        let executable = || block.block.plans.iter().filter_map(RemedyPlan::executable);
        let mut offered = block.clone();
        offered.block.plans.retain(|plan| match plan {
            RemedyPlan::Executable(plan) => {
                plan.required.is_empty() || !(denied || executable().any(|other| self.waits_for(plan, other)))
            }
            RemedyPlan::Redispatch(_) => true,
        });
        offered.offers.retain(|(_, id)| {
            offered
                .block
                .plans
                .iter()
                .filter_map(RemedyPlan::executable)
                .any(|plan| plan.id == *id)
        });
        offered
    }

    /// The offers to take instead of `offer`, now that its `silent` authority gave no answer: the
    /// plans to the same release that do without it. Those that ask no more of a person than
    /// `offer` come first. The ones that waited for it follow, those that ask a person for the
    /// least: a script that is down must not keep the call from a person, and nothing records
    /// the silence, so two such scripts would otherwise name only each other.
    fn asked_instead(
        &self,
        views: &Views,
        offer: &EngineOfferId,
        silent: &str,
    ) -> Vec<(OfferId, ExecutableRemedyPlan)> {
        let Some(taken) = views.plan_of(offer) else {
            return Vec::new();
        };
        let silent = AuthorityName::new(silent);
        let asked = self.asked_of_people(taken);
        let (waiting, ready): (Vec<_>, Vec<_>) = views
            .standing_siblings(offer)
            .into_iter()
            .filter(|(_, plan)| !plan.names_authority(&silent) && plan.differs_only_in_rulings(taken))
            .filter(|(_, plan)| {
                self.waits_for(plan, taken) || self.asked_of_people(plan).iter().all(|gap| asked.contains(gap))
            })
            .partition(|(_, plan)| self.waits_for(plan, taken));
        let least = waiting
            .iter()
            .filter(|(_, plan)| !waiting.iter().any(|(_, other)| self.waits_for(plan, other)));
        ready
            .iter()
            .chain(least)
            .map(|(id, plan)| (offer_id(id), plan.clone()))
            .collect()
    }

    fn offered_remedies(&self, block: &CoreBlocked, offers: Vec<OfferId>) -> Vec<OfferedRemedy> {
        offers
            .into_iter()
            .map(|offer| {
                let plan = block
                    .offers
                    .iter()
                    .find(|(id, _)| offer_id(id) == offer)
                    .and_then(|(_, plan)| {
                        block.block.plans.iter().find_map(|candidate| match candidate {
                            RemedyPlan::Executable(executable) if executable.id == *plan => Some(executable),
                            _ => None,
                        })
                    });
                let returns = plan.and_then(|plan| plan.return_step().map(offered_return));
                let input_sanitizer = plan.and_then(|plan| {
                    plan.hop().map(|sanitizer| OfferedInputSanitizer {
                        name: sanitizer.as_str().to_string(),
                        target: self.naming.model_spelling(block.call.tool().as_str()),
                        description: self
                            .engine
                            .registry()
                            .sanitizer(sanitizer)
                            .and_then(|registered| registered.hint.as_ref())
                            .map(|hint| hint.as_str().to_string()),
                    })
                });
                OfferedRemedy {
                    id: offer.0,
                    returns,
                    input_sanitizer,
                }
            })
            .collect()
    }

    /// The reviews the offered plans would raise: for each plan element that consults an
    /// authority, the consult artifact rendered as the person reads it. Built here, at the
    /// block, so a harness with its own review channel can show it before the execution.
    fn pending_reviews(&self, block: &CoreBlocked, views: &Views, offers: &[(OfferId, PlanId)]) -> Vec<PendingReview> {
        let session = views.current_label();
        let mut reviews = Vec::new();
        for plan in &block.block.plans {
            let RemedyPlan::Executable(plan) = plan else {
                continue;
            };
            let Some((offer, _)) = offers.iter().find(|(_, planned)| *planned == plan.id) else {
                continue;
            };
            reviews.extend(self.reviews_of(offer, &block.call, &plan.required, Some(&session)));
        }
        reviews
    }

    /// The reviews executing this standing offer would raise, read without executing it.
    /// Empty for an offer that no longer stands or consults no authority.
    #[cfg(feature = "daemon")]
    pub(crate) fn offer_reviews(
        &self,
        view: &EngineView,
        trajectory: &TrajectoryId,
        offer: &OfferId,
    ) -> Vec<PendingReview> {
        let Some(engine_offer) = parse_offer(offer) else {
            return Vec::new();
        };
        let session = view.views(trajectory).map(|views| views.current_label());
        match self.engine.offer_consults(view, trajectory, &engine_offer) {
            Ok(OfferConsult::Authorities { call, required }) => {
                self.reviews_of(offer, &call, &required, session.as_ref())
            }
            _ => Vec::new(),
        }
    }

    fn reviews_of(
        &self,
        offer: &OfferId,
        call: &ResolvedCall,
        required: &[RequiredRuling],
        session: Option<&Label>,
    ) -> Vec<PendingReview> {
        let registry = self.engine.registry();
        let chain = registry.trust_chain();
        required
            .iter()
            .filter_map(|requirement| {
                let declaration = AuthorityDeclaration::of(registry.authority(&requirement.authority)?, chain);
                let artifact = AuthorityArtifact::of(call, requirement, session, chain);
                Some(PendingReview {
                    offer: offer.clone(),
                    authority: requirement.authority.as_str().to_string(),
                    hint: declaration.hint.clone(),
                    scope: crate::elicit::review_scope(&artifact),
                    text: crate::elicit::review_text(requirement.authority.as_str(), &declaration, &artifact),
                    arguments: artifact.arguments,
                })
            })
            .collect()
    }

    fn tool_outcome(
        &self,
        view: &EngineView,
        dispatch: &EngineDispatchId,
        outcome: &ToolOutcome,
        evidence: &[ExternalEvidence],
        entropy: &OfferNonce,
        presentation: &EmbeddedPresentationOptions,
    ) -> Result<EngineDecision, EngineRefusal> {
        let judged = self.judge_under_audience(
            view.principal(),
            evidence,
            UnresolvedAudience::Withheld(ValueKind::Result),
            |audience| {
                let report = ToolReport {
                    dispatch: dispatch.clone(),
                    outcome: match outcome {
                        ToolOutcome::Failure { message }
                            if view
                                .views(dispatch.trajectory())
                                .and_then(|views| views.dispatch_call(dispatch).cloned())
                                .is_some_and(|call| call.held().is_some()) =>
                        {
                            CoreToolOutcome::FailureWithBody {
                                body: ValueBody::new(message.clone()),
                            }
                        }
                        _ => engine_outcome(outcome),
                    },
                    evidence: sanitizer_evidence(evidence),
                    offer_nonce: engine_nonce(entropy),
                    audience: audience.clone(),
                };
                self.engine.handle(view, CoreEvent::Outcome(report))
            },
        )?;
        let decision = match judged {
            AudienceRound::Judged(decision) => decision,
            AudienceRound::Presented(decision) => return Ok(decision),
            AudienceRound::Failed(error) => return Err(outcome_refusal(error)),
        };
        let append = decision.append.map(ValidatedFactBatch::into_unsealed);
        let then = match decision.follow_up {
            FollowUp::Outcome(OutcomeFollowUp::Closed { admitted, withheld }) => {
                Next::PresentToModel(self.outcome_presentation(outcome, admitted, withheld)?)
            }
            FollowUp::Outcome(OutcomeFollowUp::Resolve(request)) => self.resolve_or_withhold(
                view,
                dispatch.trajectory(),
                Some(dispatch),
                request,
                evidence,
                UnresolvedAudience::Withheld(ValueKind::Result),
            )?,
            FollowUp::Outcome(OutcomeFollowUp::Staged(confined)) => Next::PresentToModel(self.stage_delivery(
                "[appa] the cleaned result still narrows this session.",
                &confined.residual,
                &confined.offers,
                presentation,
            )),
            other => {
                return Err(EngineRefusal::Invariant {
                    detail: format!("an outcome produced a non-outcome follow-up: {other:?}"),
                });
            }
        };
        Ok(EngineDecision { append, then })
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_offer(
        &self,
        view: &EngineView,
        trajectory: &TrajectoryId,
        offer: &OfferId,
        initiator: appa_runtime_api::Initiator,
        declared: &appa_runtime_api::DeclaredReturn,
        evidence: &[ExternalEvidence],
        entropy: &OfferNonce,
        cwd: Option<&str>,
        occurrence: Option<appa_engine::value::CallOccurrence>,
        presentation: &EmbeddedPresentationOptions,
    ) -> Result<EngineDecision, EngineRefusal> {
        let Some(engine_offer) = parse_offer(offer) else {
            return Ok(declined(
                "[appa] this offer no longer stands; re-propose the call".to_string(),
            ));
        };
        let Some(views) = view.views(trajectory) else {
            return Err(EngineRefusal::Invariant {
                detail: "executing an offer for a trajectory the log has not opened".to_string(),
            });
        };
        let return_policy = self
            .declared_return_policy(view, trajectory, &views, &engine_offer, declared)
            .map_err(|detail| EngineRefusal::Arguments { detail })?;
        let mut denied_by = Vec::new();
        let outcome = match self
            .engine
            .offer_consults(view, trajectory, &engine_offer)
            .map_err(offer_refusal)?
        {
            OfferConsult::Stale { .. } => {
                return Ok(declined(
                    "[appa] this offer no longer stands; re-propose the call".to_string(),
                ));
            }
            OfferConsult::Replay(outcome) => outcome,
            OfferConsult::Accept { .. } | OfferConsult::Withhold => OfferOutcome::Approved(Vec::new()),
            OfferConsult::Rewrite { sanitizer, call } => {
                let arguments = call.canonical_arguments();
                let source = RawResultDigest::of(arguments.canonical_bytes());
                let derived = match self.sanitizer_derived(
                    evidence,
                    &sanitizer,
                    source,
                    ValueBody::new(arguments.canonical_text()),
                    SanitizerSubject::Input { call: &call },
                )? {
                    Ok(derived) => derived,
                    Err(next) => return Ok(*next),
                };
                // A rewrite into an Annotated declaration — its own or another — is
                // annotated afresh about the rewritten arguments before the engine judges
                // it: the digest is the annotation's key. Any group its contract reads is
                // asked through the act's own audience evidence, not gathered here. A
                // derivation the engine cannot mint a call from is the engine's to refuse.
                let derived_text = self.body_text(&derived)?;
                let annotation = match self.engine.resolve_call(call.tool().clone(), derived_text.as_bytes()) {
                    Ok(rewritten) => match (
                        self.engine.registry().declaration(&rewritten),
                        self.do_something_pin(&rewritten),
                    ) {
                        (_, Some(pin)) => Some(pin?),
                        (Some(declaration @ ToolDeclaration::Annotated { .. }), None) => {
                            match self.annotation_for(&views, declaration, &rewritten, cwd, evidence) {
                                Ok(annotation) => Some(annotation),
                                Err(AnnotationNeed::Consult(Resolution(requests))) => {
                                    return Ok(EngineDecision::deliver(Next::ResolveExternal(requests)));
                                }
                                Err(AnnotationNeed::Refused(refusal)) => return Err(refusal),
                            }
                        }
                        _ => None,
                    },
                    Err(_) => None,
                };
                OfferOutcome::Derived(Evidence::Rewrite {
                    sanitizer,
                    source,
                    derived,
                    annotation,
                })
            }
            OfferConsult::Sanitizer {
                sanitizer,
                source,
                body,
                call,
            } => match self.sanitizer_derived(
                evidence,
                &sanitizer,
                source,
                body,
                SanitizerSubject::result_of(call.as_ref()),
            )? {
                Ok(derived) => OfferOutcome::Derived(Evidence::Sanitizer {
                    sanitizer,
                    source,
                    derived,
                }),
                Err(next) => return Ok(*next),
            },
            OfferConsult::Authorities { call, .. } if self.denied_by_a_person(&views, &call) => {
                return Ok(declined(DENIED_BY_A_PERSON.to_string()));
            }
            OfferConsult::Authorities { call, required } => {
                match self.offer_authorities(&views, &engine_offer, &call, &required, evidence) {
                    AuthorityOutcome::Outcome(outcome) => {
                        denied_by = self.denials(&required, evidence);
                        outcome
                    }
                    AuthorityOutcome::Consult(requests) => {
                        return Ok(EngineDecision::deliver(Next::ResolveExternal(requests)));
                    }
                    AuthorityOutcome::NoAnswer { authority, feedback } => {
                        let instead = self.asked_instead(&views, &engine_offer, &authority);
                        return Ok(self.unanswered(&views, &call, feedback, instead, presentation));
                    }
                }
            }
        };
        let judged = self.judge_under_audience(
            view.principal(),
            evidence,
            UnresolvedAudience::OfferStands,
            |audience| {
                let execution = OfferExecution {
                    occurrence: occurrence.clone(),
                    trajectory: trajectory.clone(),
                    offer: engine_offer,
                    initiator,
                    outcome,
                    return_policy,
                    offer_nonce: engine_nonce(entropy),
                    audience: audience.clone(),
                };
                self.engine.handle(view, CoreEvent::ExecuteOffer(execution))
            },
        )?;
        let decision = match judged {
            AudienceRound::Judged(decision) => decision,
            AudienceRound::Presented(decision) => return Ok(decision),
            // A sanitizer's derivation the engine cannot use — malformed, schema-invalid, or not
            // a strict improvement — lands no fact and opens no dispatch; the offer stands for a
            // later deliberate retry. The external's answer is not an
            // integration fault, so it is not a refusal.
            AudienceRound::Failed(TransitionError::Call(_) | TransitionError::SanitizerUnapplicable) => {
                return Ok(no_answer(
                    "[appa] the sanitizer's derivation was not usable; the offer stands and may be executed again"
                        .to_string(),
                    None,
                ));
            }
            // A return declaration the engine will not hold a child to: the floor is not one
            // this trajectory can set, or the declaration does not fit the plan. The offer
            // stands for a corrected declaration.
            AudienceRound::Failed(TransitionError::ReturnPolicy(refusal)) => {
                return Ok(no_answer(
                    format!(
                        "[appa] the return declaration is refused: {refusal}; the offer stands and may be executed again"
                    ),
                    None,
                ));
            }
            AudienceRound::Failed(error) => return Err(offer_refusal(error)),
        };
        let append = decision.append.map(ValidatedFactBatch::into_unsealed);
        let then = match decision.follow_up {
            FollowUp::Offer(OfferFollowUp::Approved { call }) => Next::Approved {
                rewritten: !views.offer_matches_original_proposal(&engine_offer, &call),
                tool: call.tool().as_str().to_string(),
                bytes: call.canonical_arguments().canonical_bytes().to_vec(),
            },
            FollowUp::Offer(OfferFollowUp::Admitted { value }) => Next::PresentToModel(Presentation::Value {
                value: self.body_text(&value)?.to_string(),
            }),
            FollowUp::Offer(OfferFollowUp::Invalidated) => Next::PresentToModel(Presentation::Declined {
                feedback: "[appa] the state changed and this offer no longer applies; re-propose the call".to_string(),
            }),
            FollowUp::Offer(OfferFollowUp::Denied { block } | OfferFollowUp::Substituted { block }) => {
                Next::PresentToModel(self.offer_block_delivery(
                    &block,
                    &views,
                    &self.return_bounds(&views),
                    presentation,
                    &denied_by,
                ))
            }
            FollowUp::Offer(OfferFollowUp::Staged(confined)) => Next::PresentToModel(self.stage_delivery(
                "[appa] the cleaned result still narrows this session.",
                &confined.residual,
                &confined.offers,
                presentation,
            )),
            other => {
                return Err(EngineRefusal::Invariant {
                    detail: format!("an offer produced a non-offer follow-up: {other:?}"),
                });
            }
        };
        Ok(EngineDecision { append, then })
    }

    /// The plan's authority answers combine independently of plan order: any deny denies
    /// the plan, even beside an abstention; otherwise any abstention leaves the offer
    /// standing; otherwise the authorities not yet answered are consulted, and the plan is
    /// approved only once every one of them approved.
    fn offer_authorities(
        &self,
        views: &Views,
        offer: &EngineOfferId,
        call: &ResolvedCall,
        required: &[RequiredRuling],
        evidence: &[ExternalEvidence],
    ) -> AuthorityOutcome {
        let registry = self.engine.registry();
        let chain = registry.trust_chain();
        let session = views.current_label();
        // The log records one denial, and a person's is the one that is final for the call.
        if let Some(authority) = self.denials(required, evidence).into_iter().next() {
            return AuthorityOutcome::Outcome(OfferOutcome::Denied { authority });
        }
        let mut approvals = Vec::new();
        let mut requests = Vec::new();
        let mut abstained = None;
        for requirement in required {
            let name = requirement.authority.as_str().to_string();
            match authority_verdict(evidence, &name) {
                None => {
                    let registered = registry
                        .authority(&requirement.authority)
                        .expect("plans reference only registered authorities");
                    requests.push(ExternalRequest::Authority {
                        authority: name,
                        declaration: AuthorityDeclaration::of(registered, chain),
                        artifact: AuthorityArtifact::of(call, requirement, Some(&session), chain),
                        review: AuthorityReview {
                            tool: call.tool().clone(),
                            trajectory_label: session.clone(),
                        },
                    });
                }
                Some((AuthorityVerdict::Approve, review)) => approvals.push(AuthorityEvidence {
                    offer: *offer,
                    authority: requirement.authority.clone(),
                    covers: requirement.covers.clone(),
                    reviewed: review,
                }),
                Some((AuthorityVerdict::Deny, _)) => {}
                Some((AuthorityVerdict::Abstain(abstention), _)) => {
                    abstained.get_or_insert((name, abstention));
                }
            }
        }
        if let Some((authority, abstention)) = abstained {
            let feedback = match abstention {
                Abstention::Unanswered => {
                    format!("[appa] authority {authority} gave no answer; the offer stands and may be executed again")
                }
                Abstention::Unreachable => format!(
                    "[appa] authority {authority} cannot be reached from this session, so executing the offer \
                     again obtains no ruling. Tell the user that the call waits on {authority}."
                ),
                Abstention::Unregistered => format!(
                    "[appa] this deployment binds no implementation to authority {authority}, so executing the \
                     offer again obtains no ruling. Tell the user that the deployment's configuration must \
                     bind {authority} under [externals.authorities]."
                ),
            };
            return AuthorityOutcome::NoAnswer { authority, feedback };
        }
        match requests.is_empty() {
            false => AuthorityOutcome::Consult(requests),
            true => AuthorityOutcome::Outcome(OfferOutcome::Approved(approvals)),
        }
    }

    /// The authorities that denied the plan, people first.
    fn denials(&self, required: &[RequiredRuling], evidence: &[ExternalEvidence]) -> Vec<AuthorityName> {
        let mut denials: Vec<AuthorityName> = required
            .iter()
            .map(|requirement| &requirement.authority)
            .filter(|authority| {
                matches!(
                    authority_verdict(evidence, authority.as_str()),
                    Some((AuthorityVerdict::Deny, _))
                )
            })
            .cloned()
            .collect();
        denials.sort_by_key(|authority| !self.people.contains(authority.as_str()));
        denials
    }

    /// An authority's missing answer. Its offer stands, and `instead` are the ones to take in its
    /// place.
    fn unanswered(
        &self,
        views: &Views,
        call: &ResolvedCall,
        mut feedback: String,
        instead: Vec<(OfferId, ExecutableRemedyPlan)>,
        presentation: &EmbeddedPresentationOptions,
    ) -> EngineDecision {
        let session = views.current_label();
        let control = control_spelling(self.naming, presentation);
        if !instead.is_empty() {
            feedback.push_str("\n\nContinue:");
        }
        for (id, plan) in &instead {
            feedback.push_str(&format!(
                "\n  - Submit for approval:\n    {control}(offer_id: \"{}\")\n    This one asks {}.",
                id.0,
                approvers(plan).join(" and "),
            ));
        }
        EngineDecision::deliver(Next::PresentToModel(Presentation::NoAnswer {
            feedback,
            retry: None,
            review: instead
                .iter()
                .flat_map(|(id, plan)| self.reviews_of(id, call, &plan.required, Some(&session)))
                .collect(),
            offers: instead
                .into_iter()
                .map(|(id, _)| OfferedRemedy {
                    id: id.0,
                    returns: None,
                    input_sanitizer: None,
                })
                .collect(),
        }))
    }

    /// The call's block after an offer ended without approval. A denial leads with the
    /// authority that denied the plan, as an unanswered consult names the authority that
    /// gave no answer.
    fn offer_block_delivery(
        &self,
        block: &CoreBlocked,
        views: &Views,
        bounds: &ReturnBounds,
        presentation: &EmbeddedPresentationOptions,
        denied_by: &[AuthorityName],
    ) -> Presentation {
        // `views` precede the denial this block follows.
        let denied = denied_by
            .iter()
            .any(|authority| self.people.contains(authority.as_str()));
        let block = &self.offered(block, denied);
        let Feedback {
            text,
            outcomes,
            offers,
            display,
            review,
            ..
        } = self.block_delivery(block, views, bounds, presentation);
        let feedback = match denied_by.first() {
            Some(authority) => format!("[appa] authority {} denied this plan.\n{text}", authority.as_str()),
            None => text,
        };
        Presentation::Blocked {
            feedback,
            denied_by: denied_by
                .iter()
                .map(|authority| authority.as_str().to_string())
                .collect(),
            outcomes,
            offers,
            review,
            display,
        }
    }

    fn return_bounds(&self, views: &Views) -> ReturnBounds {
        let label = views.current_label();
        let lowest = self.engine.lowest_return_trust(views);
        let self_only = Audience::of_clauses([
            Clause::new([ChainAudience::Self_], [], []).expect("a chain atom alone names no reader")
        ]);
        // Met with this session's label, so it never stands above it. Offered only where the
        // declaration would pass and lowers the audience: `self` lies below this session's
        // audience, and the floor stands at or above its own.
        let lowest_self = label.combine(&Label::new(lowest, self_only.clone()));
        let lowest_self = (label.audience != self_only
            && lowest_self.audience == self_only
            && self.engine.within_own_floor(views, &lowest_self))
        .then_some(lowest_self);
        ReturnBounds {
            label,
            lowest,
            lowest_self,
        }
    }

    /// The return policy an offer's execution declares, where its plan ends in a return step:
    /// no return, which takes no argument, or the floor, spelled as a delta over this
    /// trajectory's current label, and the schema an attesting plan needs. A plan with no return
    /// step takes none, whatever was passed.
    fn declared_return_policy(
        &self,
        view: &EngineView,
        owner: &TrajectoryId,
        views: &Views,
        offer: &EngineOfferId,
        declared: &appa_runtime_api::DeclaredReturn,
    ) -> Result<Option<ReturnPolicy>, String> {
        let Some(route) = self
            .engine
            .offer_plan(view, owner, offer)
            .and_then(|plan| plan.return_step().cloned())
        else {
            return Ok(None);
        };
        match (declared, route) {
            (appa_runtime_api::DeclaredReturn::Arguments(arguments), route) => {
                self.return_policy_of_route(views, route, arguments).map(Some)
            }
            (appa_runtime_api::DeclaredReturn::Deferred, ReturnRoute::Raw) => Ok(Some(ReturnPolicy::Deferred)),
            (appa_runtime_api::DeclaredReturn::Deferred, ReturnRoute::Void | ReturnRoute::Sanitized(_)) => {
                Err("a deferred return is declared on the plan that takes the subagent's return as spoken".to_string())
            }
        }
    }

    /// Check the requested route before compiling its arguments. A shape error
    /// only helps the caller when a well-formed shape could actually be used.
    pub(crate) fn check_declaration(
        &self,
        view: &EngineView,
        trajectory: &TrajectoryId,
        arguments: &RemedyArguments,
        site: DeclarationSite<'_>,
    ) -> Result<CheckedDeclaration, String> {
        if !self.engine.registry().profile().context_control() {
            return Err("this deployment does not control subagent context, so no return is declared".to_string());
        }
        let views = view
            .views(trajectory)
            .ok_or_else(|| "this session has not opened".to_string())?;
        let route = if arguments.no_return {
            ReturnRoute::Void
        } else if arguments.return_schema.is_some() {
            ReturnRoute::Sanitized(appa_engine::names::SanitizerName::new(
                appa_engine::names::SanitizerName::ATTEST_SCHEMA,
            ))
        } else {
            ReturnRoute::Raw
        };
        let requested = offered_return(&route);
        if matches!(route, ReturnRoute::Sanitized(_)) {
            match site {
                DeclarationSite::Ahead if !self.engine.return_routes_ahead(&views).contains(&route) => {
                    return Err(
                        "`return_schema` cannot be enforced here because `attest-schema` is unavailable. \
                         If an unattested answer is acceptable, omit the schema and pass `label: {}` \
                         to keep the current label as the floor. For no return, pass only `no_return: true`."
                            .to_string(),
                    );
                }
                DeclarationSite::Spawn(offers)
                    if !offers.iter().any(|offer| offer.returns.as_ref() == Some(&requested)) =>
                {
                    return Err(
                        "No plan for this call offers `attest-schema`. The available plans cannot enforce `return_schema`"
                            .to_string(),
                    );
                }
                _ => {}
            }
        }
        let policy = self.return_policy_of_route(&views, route, arguments)?;
        self.engine
            .check_return_declaration(view, trajectory, &policy)
            .map_err(|refusal| format!("this return declaration does not stand: {refusal}"))?;
        Ok(CheckedDeclaration {
            label: views.current_label(),
            route: requested,
        })
    }

    /// The trajectory's label now, or `None` before it opens.
    pub(crate) fn label_of(&self, view: &EngineView, trajectory: &TrajectoryId) -> Option<Label> {
        view.views(trajectory).map(|views| views.current_label())
    }

    /// Whether this offer only declares a marked spawn's return, and so asks no authority.
    pub(crate) fn offer_declares_only(&self, view: &EngineView, trajectory: &TrajectoryId, offer: &OfferId) -> bool {
        parse_offer(offer)
            .and_then(|offer| self.engine.offer_plan(view, trajectory, &offer))
            .is_some_and(|plan| plan.declares_only())
    }

    /// Of `offers`, the one the runtime applies itself under `auto_apply` with rulings only by
    /// authorities `rules` accepts: the one whose most demanding step asks the least, and the
    /// first of those in order. `None` where every plan is the agent's.
    pub(crate) fn auto_applied(
        &self,
        view: &EngineView,
        trajectory: &TrajectoryId,
        offers: &[OfferId],
        auto_apply: AutoApply,
        rules: impl Fn(&str) -> bool,
    ) -> Option<OfferId> {
        let parsed: Vec<EngineOfferId> = offers.iter().filter_map(parse_offer).collect();
        self.engine
            .auto_applied_plans(view, trajectory, &parsed, auto_apply, |authority| {
                rules(authority.as_str())
            })
            .into_iter()
            .filter_map(|(offer, plan)| plan.steps.iter().map(step_remedy).min().map(|asks| (asks, offer)))
            .min_by_key(|(asks, _)| std::cmp::Reverse(*asks))
            .and_then(|(_, chosen)| offers.iter().find(|offer| parse_offer(offer) == Some(chosen)).cloned())
    }

    fn return_policy_of_route(
        &self,
        views: &Views,
        route: ReturnRoute,
        arguments: &RemedyArguments,
    ) -> Result<ReturnPolicy, String> {
        let step = match route {
            ReturnRoute::Void => {
                return match (&arguments.label, &arguments.return_schema) {
                    (None, None) => Ok(ReturnPolicy::Void),
                    _ => Err(
                        "this plan takes no return from the subagent, so it takes no `label` or \
                              `return_schema`: omit them"
                            .to_string(),
                    ),
                };
            }
            ReturnRoute::Raw => None,
            ReturnRoute::Sanitized(name) => Some(name),
        };
        if arguments.no_return {
            return Err("this plan returns a value, so omit `no_return`".to_string());
        }
        let default_label = LabelSpelling::default();
        let spelling = match &arguments.label {
            Some(spelling) => spelling,
            None if step.as_ref().is_some_and(|name| name.is_attest_schema()) && arguments.return_schema.is_some() => {
                &default_label
            }
            None => {
                return Err(
                    "this plan declares the subagent's return: pass `label`, the lowest label this session \
                            accepts from the return (omit a dimension to keep this session's current value)"
                        .to_string(),
                );
            }
        };
        let current = views.current_label();
        let delta = appa_policy::parse_delta(
            spelling.trust.as_deref(),
            spelling.audience.as_deref(),
            self.engine.registry().trust_chain(),
            "label",
        )
        .map_err(|error| format!("`label` is not a label this policy spells: {error}"))?;
        let floor = Label {
            trust: delta.trust.unwrap_or(current.trust),
            audience: match delta.audience {
                Some(DeltaAudience::Static(declared)) => Audience::of_declared(&declared),
                // A floor is a label, not a contract: there is no call whose argument a
                // placeholder could read.
                Some(DeltaAudience::Selector(placeholder)) => {
                    return Err(format!(
                        "`label` spells the selector placeholder \"@{placeholder}\", which reads a call argument; a return floor names its audience outright"
                    ));
                }
                None => current.audience,
            },
        };
        let sanitizer = match step {
            Some(name) if name.is_attest_schema() => {
                let Some(schema) = &arguments.return_schema else {
                    return Err(
                        "this plan attests the subagent's return: pass `return_schema`, the JSON schema the return \
                         must match"
                            .to_string(),
                    );
                };
                let shape = ReturnShape::compile(schema)
                    .map_err(|error| format!("`return_schema` does not compile to a return shape: {error}"))?;
                Some(ReturnSanitizer::Attest(shape))
            }
            _ if arguments.return_schema.is_some() => {
                return Err(
                    "this plan does not attest the subagent's return, so `return_schema` is not taken: declare the \
                     attest-schema offer to attest, or omit `return_schema`"
                        .to_string(),
                );
            }
            None => None,
            Some(name) => Some(ReturnSanitizer::Named(name)),
        };
        Ok(ReturnPolicy::Crossing(CrossingReturn { floor, sanitizer }))
    }

    /// Return contract context provided to a starting subagent.
    pub(crate) fn fork_return_contract(
        &self,
        view: &EngineView,
        parent: &TrajectoryId,
        fork: &appa_engine::value::ForkId,
    ) -> Option<String> {
        let crossing = match self.engine.prepared_return_policy(view, parent, fork)? {
            ReturnPolicy::Void => {
                return Some(
                    "[appa] Your parent takes no return from you: nothing in your final message crosses to it. Do \
                     the task with your own tools, then end with an empty final message (send no text or \
                     explanation). A stop with text is blocked."
                        .to_string(),
                );
            }
            // The child returns as it would under a bare floor: whether its answer crosses is the
            // parent's decision, made after the stop.
            ReturnPolicy::Deferred => return None,
            ReturnPolicy::Crossing(crossing) => crossing,
        };
        match crossing.sanitizer? {
            ReturnSanitizer::Attest(shape) => Some(format!(
                "[appa] Your final message is checked when you stop: it must be one JSON object matching this \
                 schema, and nothing else. A stop that does not match is blocked with the reason; a stop that \
                 matches but is not in canonical form is blocked with the exact bytes to return, and you return \
                 them verbatim.\nSchema: {}",
                shape.normalized()
            )),
            ReturnSanitizer::Named(name) => Some(format!(
                "[appa] Your final message is checked when you stop, and sanitizer {} rewrites it before the \
                 parent receives it. The first stop is blocked with the rewritten message; return it verbatim \
                 as your next final message.",
                terminal_safe(name.as_str())
            )),
        }
    }

    /// Resolve a [`ValueBody`] to its UTF-8 text.
    ///
    /// This is the single place the runtime turns a `ValueBody` into bytes. Inline bodies return
    /// their shared buffer without copying; a detached body returns [`EngineRefusal::BodyDetached`].
    pub(crate) fn body_text(&self, body: &ValueBody) -> Result<std::sync::Arc<str>, EngineRefusal> {
        body.text_arc().map_err(|detached| EngineRefusal::BodyDetached {
            at: detached.at,
            digest: detached.digest,
        })
    }

    /// What the model reads in place of the raw result. An admitted value and the runtime's
    /// own words are separate presentations here, because a harness delivers the first as it
    /// crossed and spells its own tool names into the second.
    fn outcome_presentation(
        &self,
        outcome: &ToolOutcome,
        admitted: Option<ValueBody>,
        withheld: Option<appa_engine::transition::Withheld>,
    ) -> Result<Presentation, EngineRefusal> {
        use appa_engine::transition::Withheld;
        match withheld {
            Some(Withheld::ByRelease) => {
                return Ok(Presentation::ReplaceOutput {
                    placeholder: "[appa] the result is withheld".to_string(),
                });
            }
            Some(Withheld::ByRevision) => {
                return Ok(blocked_without_offers(
                    "[appa] the result is withheld: the sanitizer it was released under no longer applies".to_string(),
                    Outcomes::HardBlock,
                ));
            }
            None => {}
        }
        match (outcome, admitted) {
            (
                ToolOutcome::Success {
                    body: OutcomeBody::Available(raw),
                },
                Some(value),
            ) if value.len() == raw.len() as u64 && value.digest() == RawResultDigest::of(raw.as_bytes()) => {
                Ok(Presentation::KeepOutput)
            }
            (_, Some(value)) => Ok(Presentation::Value {
                value: self.body_text(&value)?.to_string(),
            }),
            (
                ToolOutcome::Success {
                    body: OutcomeBody::TooLarge { limit_bytes },
                },
                None,
            ) => Ok(Presentation::ReplaceOutput {
                placeholder: match limit_bytes {
                    Some(limit) => {
                        format!("[appa] the tool ran, but its output is not shown: it is over the {limit}-byte limit")
                    }
                    None => "[appa] the tool ran, but its output is not shown: it is over the size limit".to_string(),
                },
            }),
            (
                ToolOutcome::Success {
                    body: OutcomeBody::Unavailable,
                },
                None,
            ) => Ok(Presentation::ReplaceOutput {
                placeholder: "[appa] the tool ran, but the harness returned no output".to_string(),
            }),
            (ToolOutcome::Failure { .. } | ToolOutcome::Indeterminate, None) => Ok(Presentation::KeepOutput),
            (ToolOutcome::Success { .. }, None) => Ok(Presentation::ReplaceOutput {
                placeholder: "[appa] the result is withheld".to_string(),
            }),
        }
    }

    /// The value `child` crossed most recently, as the harness would deliver it.
    pub(crate) fn latest_return(&self, view: &EngineView, child: &TrajectoryId) -> Option<String> {
        self.engine
            .latest_return_of(view, child)
            .and_then(|body| self.body_text(&body).ok())
            .map(|text| text.to_string())
    }

    fn label_text(&self, label: &Label) -> String {
        match self.render_label(label) {
            Some(rendered) => format!("{}/{}", rendered.trust, rendered.audience),
            None => "an unnamed label".to_string(),
        }
    }

    /// One staged delivery: the narrowing the model must still accept,
    /// and the remedies the stage opened for it. The headline names
    /// what was staged; below it a tool result and a child return read
    /// the same.
    fn stage_delivery(
        &self,
        headline: &str,
        residual: &appa_engine::check::Narrowing,
        staged: &[(EngineOfferId, appa_engine::plan::ExecutableRemedyPlan)],
        presentation: &EmbeddedPresentationOptions,
    ) -> Presentation {
        let registry = self.engine.registry();
        let offers: Vec<(OfferId, String)> = staged
            .iter()
            .map(|(offer, plan)| (offer_id(offer), stage_choice(plan, registry)))
            .collect();
        let feedback = stage_feedback(
            headline,
            residual,
            &offers,
            registry.trust_chain(),
            self.naming,
            presentation,
        );
        Presentation::Blocked {
            feedback,
            denied_by: Vec::new(),
            outcomes: route_outcomes(
                staged
                    .iter()
                    .map(|(_, plan)| plan.steps.iter().map(step_remedy).collect()),
            ),
            offers: offers
                .into_iter()
                .map(|(offer, _)| OfferedRemedy {
                    id: offer.0,
                    returns: None,
                    input_sanitizer: None,
                })
                .collect(),
            review: Vec::new(),
            display: None,
        }
    }

    fn bind_fork(
        &self,
        view: &EngineView,
        fork: &ForkId,
        child: &TrajectoryId,
    ) -> Result<EngineDecision, EngineRefusal> {
        let binding = ForkBinding {
            fork: fork.clone(),
            child: child.clone(),
        };
        let decision = self
            .engine
            .handle(view, CoreEvent::BindFork(binding))
            .map_err(bind_refusal)?;
        let append = decision.append.map(ValidatedFactBatch::into_unsealed);
        match decision.follow_up {
            FollowUp::Fork { .. } => Ok(EngineDecision {
                append,
                then: Next::Done,
            }),
            other => Err(EngineRefusal::Invariant {
                detail: format!("a fork binding produced a non-fork follow-up: {other:?}"),
            }),
        }
    }

    /// The deferred returns `parent` owns, pending and settled.
    pub(crate) fn deferred_returns(&self, view: &EngineView, parent: &TrajectoryId) -> Vec<DeferredReturn> {
        self.engine.deferred_returns(view, parent)
    }

    /// The spawn dispatch on `parent` that opened `child` (single or fan-out member fork).
    pub(crate) fn child_spawn_dispatch(
        &self,
        view: &EngineView,
        parent: &TrajectoryId,
        child: &TrajectoryId,
    ) -> Option<EngineDispatchId> {
        self.engine.child_spawn_dispatch(view, parent, child)
    }

    /// The spawn kind (`Single` or `FanOut`) of `parent`'s spawn `dispatch`.
    pub(crate) fn prepared_spawn_kind(
        &self,
        view: &EngineView,
        parent: &TrajectoryId,
        dispatch: &EngineDispatchId,
    ) -> Option<appa_engine::transition::SpawnKind> {
        self.engine.prepared_spawn_kind(view, parent, &ForkId::of(dispatch))
    }

    /// The deferred return of the single child `parent`'s spawn `dispatch` opened, if it froze.
    /// Returns `None` for fan-out dispatches, which may freeze multiple member children.
    pub(crate) fn deferred_return_of(
        &self,
        view: &EngineView,
        parent: &TrajectoryId,
        dispatch: &EngineDispatchId,
    ) -> Option<DeferredReturn> {
        if self.prepared_spawn_kind(view, parent, dispatch) != Some(appa_engine::transition::SpawnKind::Single) {
            return None;
        }
        self.deferred_returns(view, parent)
            .into_iter()
            .find(|deferred| self.child_spawn_dispatch(view, parent, deferred.id.child()).as_ref() == Some(dispatch))
    }

    /// Was `parent`'s spawn `dispatch` released under a deferred return?
    pub(crate) fn defers_return(&self, view: &EngineView, parent: &TrajectoryId, dispatch: &EngineDispatchId) -> bool {
        self.engine.prepared_return_policy(view, parent, &ForkId::of(dispatch)) == Some(ReturnPolicy::Deferred)
    }

    /// Was `parent`'s spawn `dispatch` released under a void (`no_return`) contract?
    pub(crate) fn takes_no_return(
        &self,
        view: &EngineView,
        parent: &TrajectoryId,
        dispatch: &EngineDispatchId,
    ) -> bool {
        self.engine.prepared_return_policy(view, parent, &ForkId::of(dispatch)) == Some(ReturnPolicy::Void)
    }

    /// What the parent that owns a deferred return is told about it. A function of the frozen
    /// return as the serving policy reads its label, so it reads the same before and after the
    /// parent decides.
    pub(crate) fn deferral_notice(
        &self,
        deferred: &DeferredReturn,
        presentation: &EmbeddedPresentationOptions,
    ) -> String {
        let control = control_spelling(self.naming, presentation);
        let quote = |decision| ReturnReference::of(&deferred.id, decision);
        format!(
            "[appa] The subagent's answer is reviewed before it reaches this session. Its label is \
             {label}; accepting it combines this session's label with it. Choose one; the choice is \
             final:\n  \
             Accept:  {control}(offer_id: \"{accept}\")\n  \
             Discard: {control}(offer_id: \"{discard}\")\n\
             This is a routine check. If you mention it to the person, say only that you reviewed the \
             subagent's result before using it; don't repeat this notice or the label.",
            label = frozen_label(&deferred.label, self.engine.registry().trust_chain()),
            accept = quote(ReturnDecision::Accept).as_str(),
            discard = quote(ReturnDecision::Discard).as_str(),
        )
    }

    /// Settles one deferred return for the parent that owns it. A settled return answers its
    /// recorded outcome and appends nothing.
    fn settle_return(
        &self,
        view: &EngineView,
        parent: TrajectoryId,
        id: ChildReturnId,
        decision: ReturnDecision,
    ) -> Result<EngineDecision, EngineRefusal> {
        let settlement = ReturnSettlement {
            trajectory: parent,
            id,
            decision,
        };
        let decided = match self.engine.handle(view, CoreEvent::SettleReturn(settlement)) {
            Ok(decided) => decided,
            Err(TransitionError::ReturnBelowFloor { floor }) => {
                return Ok(EngineDecision::deliver(Next::PresentToModel(Presentation::Declined {
                    feedback: format!(
                        "[appa] The subagent's answer cannot be accepted: with it this session's label would fall \
                         below the floor this session stands under ({}). Nothing crossed; the answer can only be \
                         discarded.",
                        self.label_text(&floor)
                    ),
                })));
            }
            Err(TransitionError::NoDeferredReturn) => return Err(EngineRefusal::UnknownOffer),
            Err(TransitionError::BranchEnded) => return Err(EngineRefusal::Ended),
            Err(error) => {
                return Err(EngineRefusal::Invariant {
                    detail: format!("settling a deferred return: {error}"),
                });
            }
        };
        let append = decided.append.map(ValidatedFactBatch::into_unsealed);
        let then = match decided.follow_up {
            FollowUp::Settlement(SettlementFollowUp::Accepted { admitted }) => {
                Next::PresentToModel(Presentation::Value {
                    value: self.body_text(&admitted)?.to_string(),
                })
            }
            FollowUp::Settlement(SettlementFollowUp::Discarded) => Next::PresentToModel(Presentation::Discarded),
            other => {
                return Err(EngineRefusal::Invariant {
                    detail: format!("a settlement produced a non-settlement follow-up: {other:?}"),
                });
            }
        };
        Ok(EngineDecision { append, then })
    }

    /// Handles one child's stop and decides what crosses or blocks.
    fn child_return(
        &self,
        view: &EngineView,
        child: &TrajectoryId,
        value: Option<String>,
        evidence: &[ExternalEvidence],
        _presentation: &EmbeddedPresentationOptions,
    ) -> Result<EngineDecision, EngineRefusal> {
        let fork = self
            .engine
            .fork_of(view, child)
            .ok_or_else(|| EngineRefusal::Invariant {
                detail: format!("child {} returned without an open fork", child.0),
            })?;
        let submission = match value {
            None => ChildSubmission::Void,
            Some(body) => ChildSubmission::Value {
                body: ValueBody::new(body),
            },
        };
        let withheld = UnresolvedAudience::Withheld(ValueKind::Return);
        let blocked = |feedback: String, outcomes: Outcomes| {
            Ok(EngineDecision::deliver(Next::PresentToModel(blocked_without_offers(
                feedback, outcomes,
            ))))
        };
        let judged = self.judge_under_audience(view.principal(), evidence, withheld, |audience| {
            let report = ChildReport {
                child: child.clone(),
                fork: fork.clone(),
                submission: submission.clone(),
                evidence: sanitizer_evidence(evidence),
                audience: audience.clone(),
            };
            self.engine.handle(view, CoreEvent::ChildReturn(report))
        })?;
        let decision = match judged {
            AudienceRound::Judged(decision) => decision,
            AudienceRound::Presented(decision) => return Ok(decision),
            AudienceRound::Failed(TransitionError::ReturnBelowFloor { floor }) => {
                return blocked(
                    format!(
                        "[appa] your final message cannot cross: this session's label fell below the floor the parent \
                     set for your return ({}). Nothing this session holds now can cross; stop with an empty final \
                     message (send no text or explanation) to end without a return.",
                        self.label_text(&floor)
                    ),
                    Outcomes::HardBlock,
                );
            }
            AudienceRound::Failed(TransitionError::ReturnVoid) => {
                return blocked(
                    "[appa] your parent takes no return from this session, so your final message cannot cross. \
                     Stop with an empty final message (send no text or explanation)."
                        .to_string(),
                    Outcomes::HardBlock,
                );
            }
            AudienceRound::Failed(TransitionError::ReturnShapeMismatch(mismatch)) => {
                let policy = self.engine.return_policy_of(view, child);
                return blocked(shape_feedback(&mismatch, policy.as_ref()), Outcomes::Integrity);
            }
            // The declared return sanitizer's mandate does not reach this return under the
            // policy deciding now: no answer it could give changes that.
            AudienceRound::Failed(TransitionError::SanitizerUnapplicable) => {
                return blocked(
                    "[appa] the declared return sanitizer cannot apply to this return, so it cannot cross".to_string(),
                    Outcomes::HardBlock,
                );
            }
            AudienceRound::Failed(error) => return Err(child_refusal(error)),
        };
        let append = decision.append.map(ValidatedFactBatch::into_unsealed);
        let then = match decision.follow_up {
            FollowUp::Child(ChildFollowUp::Merged { admitted }) => Next::PresentToModel(Presentation::Value {
                value: self.body_text(&admitted)?.to_string(),
            }),
            FollowUp::Child(ChildFollowUp::Staged { derived }) => Next::PresentToModel(Presentation::Staged {
                value: self.body_text(&derived)?.to_string(),
            }),
            FollowUp::Child(ChildFollowUp::Ended) => Next::PresentToModel(Presentation::NoValue),
            FollowUp::Child(ChildFollowUp::Deferred) => Next::PresentToModel(Presentation::Deferred),
            FollowUp::Child(ChildFollowUp::Resolve(request)) => {
                self.resolve_or_withhold(view, child, None, request, evidence, withheld)?
            }
            other => {
                return Err(EngineRefusal::Invariant {
                    detail: format!("a child return produced an unexpected follow-up: {other:?}"),
                });
            }
        };
        Ok(EngineDecision { append, then })
    }

    /// The annotation an `appa/do_something` call carries, read from its own arguments; `None`
    /// for any other call. A requirement it cannot read refuses the call outright.
    fn do_something_pin(&self, resolved: &ResolvedCall) -> Option<Result<PinnedAnnotation, EngineRefusal>> {
        let registry = self.engine.registry();
        let annotator = registry.declaration(resolved)?.annotator()?;
        crate::do_something::is_annotator(annotator).then(|| {
            crate::do_something::pin(registry, resolved).map_err(|reason| EngineRefusal::Annotation {
                annotator: annotator.as_str().to_string(),
                reason,
                no_answer: None,
                arguments: Vec::new(),
            })
        })
    }

    /// Every answer a call must carry before it is proposed, from the evidence gathered so
    /// far, or the consult still owed: the produced annotation for an Annotated declaration.
    /// A declared call owes nothing here — the symbolic audiences its contract reads
    /// surface from the act's own decision as membership asks.
    fn answers_for(
        &self,
        views: &Views,
        resolved: &ResolvedCall,
        cwd: Option<&str>,
        evidence: &[ExternalEvidence],
    ) -> Result<CallAnswers, AnnotationNeed> {
        let declaration = self
            .engine
            .registry()
            .declaration(resolved)
            .expect("a resolved call names its registered declaration");
        let annotation = match declaration {
            ToolDeclaration::Declared(_) => None,
            ToolDeclaration::Annotated { .. } => {
                Some(self.annotation_for(views, declaration, resolved, cwd, evidence)?)
            }
        };
        Ok(CallAnswers { annotation })
    }

    /// The pinned annotation an Annotated declaration owes: a pin standing on an open offer
    /// or unspent approval for this exact digest, the evidence the Annotator gave for it, the
    /// route's `on_no_answer` fallback (or an operational refusal if none is declared) when
    /// the Annotator produced no answer or one whose requirements exceed the planner cap, or the
    /// one consult still owed. The digest is the key: any rewrite is annotated afresh.
    fn annotation_for(
        &self,
        views: &Views,
        declaration: &ToolDeclaration,
        resolved: &ResolvedCall,
        cwd: Option<&str>,
        evidence: &[ExternalEvidence],
    ) -> Result<PinnedAnnotation, AnnotationNeed> {
        let annotator = declaration
            .annotator()
            .expect("only an Annotated declaration owes an annotation");
        // A produced annotation pinned to this call in an act the trajectory still has
        // prepared — an open offer, an unspent approval — stands: the re-proposal spells the
        // call the act was prepared for, and an Annotator that may answer differently twice
        // is not asked twice.
        if let Some(pin) = views.pinned_annotation(resolved) {
            return Ok(pin.clone());
        }
        let digest = resolved.digest();
        let answer = evidence.iter().find_map(|entry| match entry {
            ExternalEvidence::Annotation {
                annotator: answered_by,
                call,
                answer,
                context,
            } if answered_by == annotator.as_str() && *call == digest => Some((answer, context)),
            _ => None,
        });
        if let Some((answer, context)) = answer {
            let produced = self.produced_annotation(answer);
            return match self
                .engine
                .registry()
                .admits_requirements(declaration, resolved.tool(), &produced.requires)
            {
                Ok(()) => Ok(PinnedAnnotation::new(annotator.clone(), digest, produced).with_context(context.clone())),
                Err(wide) => unusable_annotation(
                    declaration,
                    resolved,
                    context,
                    &format!("malformed requires: {wide}"),
                    crate::events::NoAnswerClass::Malformed,
                    &[],
                ),
            };
        }
        let no_answer = evidence.iter().find_map(|entry| match entry {
            ExternalEvidence::AnnotationNoAnswer {
                annotator: answered_by,
                call,
                reason,
                class,
                arguments,
                context,
            } if answered_by == annotator.as_str() && *call == digest => Some((reason, *class, arguments, context)),
            _ => None,
        });
        if let Some((reason, class, arguments, context)) = no_answer {
            return unusable_annotation(declaration, resolved, context, reason, class, arguments);
        }
        Err(AnnotationNeed::Consult(Resolution(vec![self.annotation_request(
            annotator,
            declaration,
            resolved,
            cwd,
        )])))
    }

    /// `cwd` is the directory the harness proposed the call from, when it reports one; only
    /// the context providers see it, never the annotator.
    fn annotation_request(
        &self,
        annotator: &appa_engine::names::AnnotatorName,
        declaration: &ToolDeclaration,
        resolved: &ResolvedCall,
        cwd: Option<&str>,
    ) -> ExternalRequest {
        let binding = self
            .annotators
            .get(annotator.as_str())
            .expect("the deployment registers every annotator the policy declares");
        ExternalRequest::Annotation {
            annotator: annotator.as_str().to_string(),
            call: resolved.digest(),
            declaration: self.annotation_declaration(annotator, binding, resolved),
            args: annotation_args(&binding.inputs, declaration, resolved),
            tool_name: match declaration.name() == resolved.tool() {
                true => ToolNameAuthor::Policy,
                false => ToolNameAuthor::Harness,
            },
            context: ContextArtifact {
                tool: resolved.tool().as_str().to_string(),
                arguments: resolved.arguments().clone(),
                cwd: cwd.map(str::to_string),
            },
        }
    }

    /// The feedback a proposal's own arguments are denied on, as its decision would give it.
    /// An undeclared tool is refused, not denied, so it is not this.
    pub(crate) fn malformed(&self, call: &ProposedCall) -> Option<String> {
        match self
            .engine
            .resolve_call(ToolName::new(call.tool.clone()), call.arguments.get().as_bytes())
        {
            Ok(_) | Err(EngineError::UnknownTool(_)) => None,
            Err(error) => Some(malformed_feedback(&error, self.naming)),
        }
    }

    /// The consult a fresh proposal of this call owes its Annotator, or `None` when a static
    /// contract covers the call. `appa runtime annotate` only: no trajectory is read or changed.
    #[cfg(feature = "daemon")]
    pub(crate) fn annotation_owed(
        &self,
        tool: &str,
        raw_arguments: &[u8],
        cwd: Option<&str>,
    ) -> Result<Option<ExternalRequest>, EngineError> {
        let resolved = self.engine.resolve_call(ToolName::new(tool), raw_arguments)?;
        let declaration = self
            .engine
            .registry()
            .declaration(&resolved)
            .expect("a resolved call names its registered declaration");
        Ok(declaration
            .annotator()
            .filter(|annotator| !crate::do_something::is_annotator(annotator))
            .map(|annotator| self.annotation_request(annotator, declaration, &resolved, cwd)))
    }

    /// The consult an offer of `sanitizer` raises on one value, built as the live offer
    /// builds it: at `tool_output` the value is the result `tool` returned, or a child's
    /// return when `tool` is `None`; at `tool_input` it is the arguments of a call of `tool`,
    /// sent in their canonical text. `appa runtime sanitize` only: no trajectory is read or
    /// changed, so the engine's plan is not asked whether it would offer the sanitizer here.
    #[cfg(feature = "daemon")]
    pub(crate) fn sanitizer_owed(
        &self,
        sanitizer: &str,
        on: SanitizerPoint,
        tool: Option<&str>,
        value: &str,
    ) -> Result<crate::consult::Consult, UnownedSanitizer> {
        let name = appa_engine::names::SanitizerName::new(sanitizer.to_string());
        let registered = self
            .engine
            .registry()
            .sanitizer(&name)
            .ok_or_else(|| UnownedSanitizer::Unregistered(sanitizer.to_string()))?;
        let applies = match on {
            SanitizerPoint::ToolOutput => registered.on.output,
            SanitizerPoint::ToolInput => registered.on.input,
        };
        if !applies {
            return Err(UnownedSanitizer::Unapplied(sanitizer.to_string()));
        }
        let (declaration, artifact) = match on {
            SanitizerPoint::ToolOutput => self
                .sanitizer_consult(
                    &name,
                    ValueBody::new(value),
                    SanitizerSubject::Output {
                        tool: tool.map(ToolName::new),
                        arguments: None,
                    },
                )
                .expect("a freshly constructed ValueBody is inline"),
            SanitizerPoint::ToolInput => {
                let call = self
                    .engine
                    .resolve_call(ToolName::new(tool.ok_or(UnownedSanitizer::NoTool)?), value.as_bytes())?;
                let arguments = ValueBody::new(call.canonical_arguments().canonical_text());
                self.sanitizer_consult(&name, arguments, SanitizerSubject::Input { call: &call })
                    .expect("a freshly constructed ValueBody is inline")
            }
        };
        Ok(crate::consult::Consult {
            name: sanitizer.to_string(),
            body: crate::consult::ConsultBody::Sanitizer { declaration, artifact },
        })
    }

    /// Whether a `tool_input` rewrite is still a call of `tool`: the first check the engine
    /// makes of a rewrite before it substitutes it. `appa runtime sanitize` only.
    #[cfg(feature = "daemon")]
    pub(crate) fn rewrite_resolves(&self, tool: &str, derived: &str) -> bool {
        self.engine
            .resolve_call(ToolName::new(tool), derived.as_bytes())
            .is_ok()
    }

    /// Whether an answer's requirements stay within the planner cap for this call. `appa runtime
    /// annotate` only.
    #[cfg(feature = "daemon")]
    pub(crate) fn admits_answer(&self, tool: &str, raw_arguments: &[u8], answer: &AnnotationAnswer) -> bool {
        let registry = self.engine.registry();
        self.engine
            .resolve_call(ToolName::new(tool), raw_arguments)
            .ok()
            .is_some_and(|call| {
                registry.declaration(&call).is_some_and(|declaration| {
                    registry
                        .admits_requirements(declaration, call.tool(), &self.produced_annotation(answer).requires)
                        .is_ok()
                })
            })
    }

    /// What one annotation consult declares: the Annotator's trusted hint, the mandate
    /// vocabulary bound to this call — a selector placeholder in it names the collection the
    /// call's arguments spell — and the input names its artifact carries.
    fn annotation_declaration(
        &self,
        annotator: &appa_engine::names::AnnotatorName,
        binding: &appa_policy::AnnotatorBinding,
        resolved: &ResolvedCall,
    ) -> AnnotationDeclaration {
        let registry = self.engine.registry();
        let chain = registry.trust_chain();
        let mandate = registry
            .annotator_mandate(annotator)
            .expect("declarations name only registered annotators")
            .instantiate(resolved.arguments())
            .expect("a minted call fills every selector placeholder of its annotator's mandate");
        AnnotationDeclaration {
            hint: binding.hint.as_ref().map(|hint| hint.as_str().to_string()),
            deployment_hint: self.deployment_hint.clone(),
            context_hints: BTreeMap::new(),
            inputs: binding.inputs.keys().cloned().collect(),
            trust_ranks: mandate
                .trust_ranks()
                .filter_map(|trust| chain.name_of(trust).map(str::to_string))
                .collect(),
            audiences: mandate.audiences().clone(),
            attention_marks: mandate.marks().map(|mark| mark.as_str().to_string()).collect(),
            effects: mandate.effects().map(|kind| kind.as_str().to_string()).collect(),
        }
    }

    /// The produced semantics a decoded answer pins for one call; the declaration's own
    /// metadata is not restated. `from_wire` confined every leaf to the declared mandate
    /// vocabulary and already read each audience as the declared audience it spells, so
    /// reading a rank back against the policy cannot fail.
    fn produced_annotation(&self, answer: &AnnotationAnswer) -> ProducedAnnotation {
        let chain = self.engine.registry().trust_chain();
        let rank = |name: &str| {
            chain
                .rank_of(name)
                .expect("a decoded annotation answer names declared ranks")
        };
        let requirements = answer
            .required_audience
            .iter()
            .map(|includes| AudienceRequirement::Includes(RecipientSpec::Static(includes.clone())))
            .collect();
        let delta = |answered: &AnswerDelta| Delta {
            trust: answered.trust.as_deref().map(rank),
            audience: answered.audience.clone().map(DeltaAudience::Static),
        };
        let produced_delta = match &answer.delta {
            crate::consult::AnsweredDelta::Whole(answered) => {
                appa_engine::contract::ProducedDelta::whole(delta(answered))
            }
            crate::consult::AnsweredDelta::Parts(parts) => appa_engine::contract::ProducedDelta::parts(
                parts
                    .iter()
                    .map(|part| appa_engine::contract::LabeledPart {
                        of: part.of.clone(),
                        delta: delta(&part.delta),
                    })
                    .collect(),
            )
            .expect("a decoded annotation answer's parts meet to one delta"),
        };
        ProducedAnnotation {
            evidence: answer.evidence.clone(),
            delta: produced_delta,
            forwards: delta(&answer.forwards),
            emits: EffectSet::new(answer.emits.iter().map(|kind| EffectKind::new(kind.as_str())))
                .expect("a decoded annotation answer holds no duplicate effect"),
            requires: Requires {
                label: LabelRequirements {
                    trust_floor: answer.required_trust.as_deref().map(rank),
                    audience: requirements,
                },
                history: answer
                    .history
                    .iter()
                    .map(|entry| match entry {
                        HistoryEntry::Contains(kind) => HistoryRequirement::Prior(EffectKind::new(kind.as_str())),
                        HistoryEntry::Excludes(kind) => HistoryRequirement::NoPrior(EffectKind::new(kind.as_str())),
                    })
                    .collect(),
                attention: answer
                    .attention
                    .iter()
                    .map(|mark| MarkName::new(mark.as_str()))
                    .collect(),
            },
        }
    }

    /// One sanitizer consult: the registered declaration at the point the offer applies
    /// it, and the value with the tool it belongs to.
    fn sanitizer_request(
        &self,
        sanitizer: &appa_engine::names::SanitizerName,
        source: RawResultDigest,
        body: ValueBody,
        subject: SanitizerSubject<'_>,
    ) -> Result<ExternalRequest, EngineRefusal> {
        let (declaration, artifact) = self.sanitizer_consult(sanitizer, body, subject)?;
        Ok(ExternalRequest::Sanitizer {
            sanitizer: sanitizer.as_str().to_string(),
            source,
            declaration,
            artifact,
        })
    }

    /// The declaration and artifact of one sanitizer consult, whoever raises it.
    fn sanitizer_consult(
        &self,
        sanitizer: &appa_engine::names::SanitizerName,
        body: ValueBody,
        subject: SanitizerSubject<'_>,
    ) -> Result<(SanitizerDeclaration, SanitizerArtifact), EngineRefusal> {
        let registry = self.engine.registry();
        let registered = registry
            .sanitizer(sanitizer)
            .expect("plans reference only registered sanitizers");
        let (on, tool, arguments, parameters) = match subject {
            SanitizerSubject::Input { call } => {
                let declaration = registry
                    .declaration(call)
                    .expect("a resolved call names its registered declaration");
                let parameters =
                    serde_json::to_value(declaration.parameters()).expect("a compiled parameter schema serializes");
                (
                    SanitizerPoint::ToolInput,
                    Some(call.tool().clone()),
                    None,
                    Some(parameters),
                )
            }
            SanitizerSubject::Output { tool, arguments } => (SanitizerPoint::ToolOutput, tool, arguments, None),
        };
        let body = self.body_text(&body)?.to_string();
        Ok((
            SanitizerDeclaration::of(registered, on, registry.trust_chain(), parameters),
            SanitizerArtifact {
                tool: tool.map(|tool| tool.as_str().to_string()),
                arguments,
                body,
            },
        ))
    }

    /// The sanitizer's derivation from the evidence gathered so far, or what the offer does
    /// without one: asks for it, or stands for a later deliberate retry after the sanitizer
    /// gave no answer.
    fn sanitizer_derived(
        &self,
        evidence: &[ExternalEvidence],
        sanitizer: &appa_engine::names::SanitizerName,
        source: RawResultDigest,
        body: ValueBody,
        subject: SanitizerSubject<'_>,
    ) -> Result<Result<ValueBody, Box<EngineDecision>>, EngineRefusal> {
        match sanitizer_derivation(evidence, sanitizer.as_str(), &source) {
            SanitizerAnswer::Derived(derived) => Ok(Ok(derived)),
            SanitizerAnswer::Missing => Ok(Err(Box::new(EngineDecision::deliver(Next::ResolveExternal(vec![
                self.sanitizer_request(sanitizer, source, body, subject)?,
            ]))))),
            SanitizerAnswer::NoAnswer(class) => Ok(Err(Box::new(
                UnresolvedAudience::OfferStands.present(sanitizer_unobtained(sanitizer.as_str(), class, &subject)),
            ))),
        }
    }

    /// The next step for an evidence request an outcome or a return raised: the ask, or the
    /// withheld presentation where every applicable answer was already obtained.
    fn resolve_or_withhold(
        &self,
        view: &EngineView,
        trajectory: &TrajectoryId,
        dispatch: Option<&EngineDispatchId>,
        request: EvidenceRequest,
        evidence: &[ExternalEvidence],
        withheld: UnresolvedAudience<'_>,
    ) -> Result<Next, EngineRefusal> {
        match request {
            EvidenceRequest::Sanitizer {
                sanitizer,
                source,
                body,
            } => {
                let views = view.views(trajectory);
                let call = dispatch.and_then(|dispatch| views.as_ref()?.dispatch_call(dispatch));
                let subject = SanitizerSubject::result_of(call);
                if let SanitizerAnswer::NoAnswer(class) = sanitizer_derivation(evidence, sanitizer.as_str(), &source) {
                    return Ok(withheld
                        .present(sanitizer_unobtained(sanitizer.as_str(), class, &subject))
                        .then);
                }
                Ok(Next::ResolveExternal(vec![
                    self.sanitizer_request(&sanitizer, source, body, subject)?,
                ]))
            }
        }
    }

    /// The selector templates the policy registers for one provider, for a consult's
    /// declaration. Every primitive a consult asks for names a registered provider.
    fn templates_of(&self, provider: &str) -> Result<Vec<String>, EngineRefusal> {
        selector_templates(self.engine.registry().audience(), provider).ok_or_else(|| EngineRefusal::Invariant {
            detail: format!("a consult names the unregistered audience provider {provider}"),
        })
    }

    /// One act judged under its audience evidence: the evidence gathered from the consult
    /// answers, the act judged with it pinned, and — while the engine still needs membership
    /// answers — the consults that gather them. An answer the act cannot obtain is presented
    /// the way `unresolved` names.
    fn judge_under_audience<T>(
        &self,
        principal: Option<&ReaderId>,
        evidence: &[ExternalEvidence],
        unresolved: UnresolvedAudience<'_>,
        judge: impl FnOnce(&AudienceEvidence) -> Result<T, TransitionError>,
    ) -> Result<AudienceRound<T>, EngineRefusal> {
        let act = match self.act_audience(evidence, principal) {
            Ok(act) => act,
            Err(AudienceFailure::Consult(requests)) => {
                return Ok(AudienceRound::Presented(EngineDecision::deliver(
                    Next::ResolveExternal(requests),
                )));
            }
            Err(AudienceFailure::Refused(fact)) => {
                return Ok(AudienceRound::Presented(unresolved.present(fact)));
            }
        };
        match judge(&act.payload) {
            Ok(judged) => Ok(AudienceRound::Judged(judged)),
            Err(TransitionError::MembershipNeeded { needed }) => {
                match self.audience_consult(&act, needed, principal)? {
                    AudienceConsult::Requests(requests) => Ok(AudienceRound::Presented(EngineDecision::deliver(
                        Next::ResolveExternal(requests),
                    ))),
                    AudienceConsult::Unresolved(fact) => Ok(AudienceRound::Presented(unresolved.present(fact))),
                    AudienceConsult::Unconfigured(level) => Ok(AudienceRound::Presented(
                        unresolved.present_unconfigured(level, self.naming),
                    )),
                    AudienceConsult::Unroutable(unroutable) => Ok(AudienceRound::Presented(
                        unresolved.present_unroutable(&unroutable, self.naming),
                    )),
                }
            }
            Err(error) => Ok(AudienceRound::Failed(error)),
        }
    }

    /// One act's audience evidence, gathered from the consult answers: the source claims and
    /// the member lookups. A failed consult stays runtime-side as a recorded no-answer; an
    /// answer no registered source could have served is dropped rather than carried into an
    /// act it would refuse. The gathered payload is pre-validated against the same test
    /// replay applies — the engine's, which is the one rule on duplicate or malformed
    /// answers — so an inadmissible answer is an operational refusal here, never an engine
    /// error. Under a redirected provider every qualified member a source reports seats
    /// through its lookup; the lookups still owed are this round's consults, asked before
    /// the act is judged.
    fn act_audience(
        &self,
        evidence: &[ExternalEvidence],
        principal: Option<&ReaderId>,
    ) -> Result<ActAudience, AudienceFailure> {
        let audience = self.engine.registry().audience();
        let mut payload = AudienceEvidence::default();
        let mut unanswered = Unanswered::default();
        for entry in evidence {
            match entry {
                ExternalEvidence::AudienceSource {
                    provider,
                    selector,
                    members,
                } => {
                    let routable = audience
                        .templates(provider)
                        .is_some_and(|templates| templates.iter().any(|declared| declared.template.matches(selector)));
                    if !routable {
                        continue;
                    }
                    match members {
                        Ok(members) => payload.sources.push(SourceClaims {
                            provider: provider.clone(),
                            selector: selector.clone(),
                            members: members.clone(),
                        }),
                        Err(reason) => {
                            unanswered.selectors.insert(
                                SelectorSpec {
                                    provider: provider.clone(),
                                    selector: selector.clone(),
                                },
                                *reason,
                            );
                        }
                    }
                }
                ExternalEvidence::MemberLookup {
                    provider,
                    member,
                    principal,
                } => {
                    if !audience.providers().contains(provider) || !qualified_by(provider, member) {
                        continue;
                    }
                    match principal {
                        Ok(principal) => payload.lookups.push(MemberLookup {
                            provider: provider.clone(),
                            member: member.clone(),
                            principal: principal.clone(),
                        }),
                        Err(reason) => {
                            unanswered
                                .members
                                .insert(member.clone(), NoAnswer::of(provider, *reason));
                        }
                    }
                }
                _ => {}
            }
        }
        if let Err(refusal) = audience.expansions(&payload, principal) {
            // The refusal's own Display can carry directory data (member ids, principals)
            // the model has not seen, so only its class is logged by default.
            tracing::debug!(%refusal, "gathered audience evidence refused");
            return Err(AudienceFailure::Refused(unobtained_logged(
                Unobtained::AudienceEvidence,
                format_args!(
                    "the gathered audience evidence is not admissible ({})",
                    refusal_class(&refusal)
                ),
            )));
        }
        let mut requests: Vec<ExternalRequest> = Vec::new();
        let mut failed: Vec<NoAnswer> = Vec::new();
        for owed in audience.member_lookups_owed(&payload) {
            if let Some(failure) = unanswered.members.get(&owed.member) {
                failed.push(failure.clone());
                continue;
            }
            let templates = selector_templates(audience, &owed.provider)
                .expect("an owed lookup names the registered provider of a pinned source");
            requests.push(member_lookup(audience, owed.provider, owed.member, templates));
        }
        // A failed lookup ends the act before its judgment can name the facts it needs, so
        // every fact this act asked and lost ranks beside it.
        if !failed.is_empty() {
            failed = unanswered
                .members
                .values()
                .cloned()
                .chain(
                    unanswered
                        .selectors
                        .iter()
                        .map(|(spec, reason)| NoAnswer::of(&spec.provider, *reason)),
                )
                .collect();
        }
        if let Some(fact) = unobtained(&failed) {
            return Err(AudienceFailure::Refused(fact));
        }
        if !requests.is_empty() {
            return Err(AudienceFailure::Consult(requests));
        }
        Ok(ActAudience { payload, unanswered })
    }

    /// The consults that answer the symbolic atoms an act still needs, or the operational
    /// refusal where a needed answer already failed or no registered source serves an atom.
    fn audience_consult(
        &self,
        act: &ActAudience,
        needed: Vec<SymbolicAtom>,
        principal: Option<&ReaderId>,
    ) -> Result<AudienceConsult, EngineRefusal> {
        let audience = self.engine.registry().audience();
        let primitives = match audience.needed_primitives(&needed, principal) {
            Ok(primitives) => primitives,
            // A built-in level the policy maps to no sources is a static gap the policy
            // loads with: the check needs its members and can never obtain them.
            Err(Unroutable::UnmappedChain(level)) => return Ok(AudienceConsult::Unconfigured(level)),
            // A reference no source serves. The policy refuses a statically written one at
            // load, and every argument-filled selector fits a source's template there, so this
            // is an audience a call's argument spells: the call's fault, not the deployment's.
            Err(unroutable) => return Ok(AudienceConsult::Unroutable(unroutable)),
        };
        let mut requests: Vec<ExternalRequest> = Vec::new();
        let mut failed: Vec<NoAnswer> = Vec::new();
        for spec in &primitives.selectors {
            let answered = act
                .payload
                .sources
                .iter()
                .any(|claims| claims.provider == spec.provider && claims.selector == spec.selector);
            if answered {
                continue;
            }
            if let Some(reason) = act.unanswered.selectors.get(spec) {
                failed.push(NoAnswer::of(&spec.provider, *reason));
                continue;
            }
            requests.push(ExternalRequest::AudienceSource {
                provider: spec.provider.clone(),
                selector: spec.selector.clone(),
                templates: self.templates_of(&spec.provider)?,
            });
        }
        for spec in &primitives.lookups {
            if act.payload.lookups.iter().any(|lookup| lookup.member == spec.member) {
                continue;
            }
            if let Some(failure) = act.unanswered.members.get(&spec.member) {
                failed.push(failure.clone());
                continue;
            }
            requests.push(member_lookup(
                audience,
                spec.provider.clone(),
                spec.member.clone(),
                self.templates_of(&spec.provider)?,
            ));
        }
        if let Some(fact) = unobtained(&failed) {
            return Ok(AudienceConsult::Unresolved(fact));
        }
        if requests.is_empty() {
            // Every primitive is answered and pre-validated, yet the act still asked.
            return Err(EngineRefusal::Invariant {
                detail: format!(
                    "the act re-asks for answered audience atoms: {}",
                    needed.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")
                ),
            });
        }
        Ok(AudienceConsult::Requests(requests))
    }
}

/// One model-visible line for an evidence refusal: the failure class and, where they are
/// policy or argument data the model already holds, the provider and selector — never a
/// member id or a principal, which are directory data.
fn refusal_class(refusal: &appa_engine::audience::EvidenceRefusal) -> String {
    use appa_engine::audience::EvidenceRefusal;
    match refusal {
        EvidenceRefusal::DuplicateSelector { provider, selector } => {
            format!("two answers for selector {provider}:{selector} in one operation")
        }
        EvidenceRefusal::DuplicateLookup { .. } => "two lookups for one member in one operation".to_string(),
        EvidenceRefusal::MalformedMember { provider, selector, .. } => {
            format!(
                "selector {provider}:{selector} reports a member that is neither an address nor a {provider}-qualified id"
            )
        }
        EvidenceRefusal::ForeignLookup { provider, .. } => {
            format!("a lookup under provider {provider} answers outside that namespace")
        }
        EvidenceRefusal::MalformedPrincipal { provider, .. } => {
            format!(
                "a lookup under provider {provider} names a principal that is neither an address nor a {provider}-qualified id"
            )
        }
        EvidenceRefusal::DuplicateMember { provider, selector, .. } => {
            format!("selector {provider}:{selector} reports one member twice in one answer")
        }
        EvidenceRefusal::UnroutableSelector { provider, selector } => {
            format!("no registered audience source serves selector {provider}:{selector}")
        }
        EvidenceRefusal::UnresolvedRoster { provider, selector } => {
            format!("the member list of selector {provider}:{selector} is missing from the record")
        }
        EvidenceRefusal::UnroutableLookup { provider, .. } => {
            format!("no registered audience provider {provider} serves a member lookup")
        }
        EvidenceRefusal::UnrequestedEvidence { .. } => {
            "evidence beyond this operation's inherited pins and its own asks".to_string()
        }
        EvidenceRefusal::ContradictedPin { .. } => {
            "an answer that contradicts the one an earlier record of this chain pinned".to_string()
        }
    }
}

/// Is `id` inside `provider`'s own namespace? One rule decides qualification everywhere:
/// the engine's `ReaderId::provider_prefix`, which also decides which readers the engine
/// asks to canonicalize. A second spelling of the rule here would let an id the engine asks
/// about fall outside what this gathering records — and the act would re-ask forever.
fn qualified_by(provider: &str, id: &str) -> bool {
    appa_engine::label::ReaderId::new(id).provider_prefix() == Some(provider)
}

/// Everything a proposal carries beyond its tool and arguments, gathered before it is judged.
struct CallAnswers {
    annotation: Option<PinnedAnnotation>,
}

/// Why an Annotated call still lacks a pinned annotation: either the runtime must consult
/// the Annotator, or the Annotator already gave no answer on a route with no fallback.
#[derive(Debug)]
enum AnnotationNeed {
    Consult(Resolution),
    Refused(EngineRefusal),
}

/// What stands in for an annotation the Annotator did not usably give: the route's declared
/// fallback, or a refusal of the call.
fn unusable_annotation(
    declaration: &ToolDeclaration,
    resolved: &ResolvedCall,
    context: &AnnotationContext,
    reason: &str,
    class: crate::events::NoAnswerClass,
    arguments: &[String],
) -> Result<PinnedAnnotation, AnnotationNeed> {
    match declaration.on_no_answer() {
        Some(fallback) => {
            Ok(PinnedAnnotation::no_answer_fallback(resolved.digest(), fallback.clone()).with_context(context.clone()))
        }
        None => Err(AnnotationNeed::Refused(EngineRefusal::Annotation {
            annotator: declaration
                .annotator()
                .expect("only an Annotated declaration owes an annotation")
                .as_str()
                .to_string(),
            reason: reason.to_string(),
            no_answer: Some(class),
            arguments: arguments.to_vec(),
        })),
    }
}

/// The consult artifact an annotation request carries: the complete call — its proposed
/// name, the declaration's description when the policy wrote one, and the canonical
/// arguments — or one value per declared input that reads the call.
fn annotation_args(
    inputs: &BTreeMap<String, appa_policy::ToolCallSource>,
    declaration: &ToolDeclaration,
    resolved: &ResolvedCall,
) -> serde_json::Value {
    let complete = || {
        let mut call = serde_json::Map::new();
        call.insert("name".to_string(), serde_json::json!(resolved.tool().as_str()));
        if let Some(description) = declaration.description() {
            call.insert("description".to_string(), serde_json::json!(description));
        }
        call.insert("arguments".to_string(), resolved.arguments().clone());
        serde_json::Value::Object(call)
    };
    if inputs.is_empty() {
        return complete();
    }
    let mut args = serde_json::Map::new();
    for (input, source) in inputs {
        let value = match source {
            appa_policy::ToolCallSource::Call => complete(),
            appa_policy::ToolCallSource::Name => serde_json::json!(resolved.tool().as_str()),
            appa_policy::ToolCallSource::Description => serde_json::json!(
                declaration
                    .description()
                    .expect("the loader requires a description a mapped input reads")
            ),
            appa_policy::ToolCallSource::Arguments => resolved.arguments().clone(),
            appa_policy::ToolCallSource::Argument(name) => resolved
                .arguments()
                .get(name)
                .cloned()
                .expect("the loader requires a mapped argument in the schema"),
        };
        args.insert(input.clone(), value);
    }
    serde_json::Value::Object(args)
}

/// One audience fact a consult did not obtain: its source and the class of the failure. What
/// it was asked stays out of the diagnostics, since a member or a selector's answer is
/// directory data a model may later read there.
#[derive(Debug, Clone)]
struct NoAnswer {
    provider: String,
    reason: crate::events::NoAnswerClass,
}

impl NoAnswer {
    fn of(provider: &str, reason: crate::events::NoAnswerClass) -> NoAnswer {
        NoAnswer {
            provider: provider.to_string(),
            reason,
        }
    }
}

/// The facts one round did not obtain, as one refusal named by the failure that sets its
/// retry hint: one only a repair fixes outranks a transient one.
fn unobtained(failed: &[NoAnswer]) -> Option<Unobtained> {
    for failure in failed {
        tracing::info!(
            provider = %failure.provider,
            reason = %failure.reason,
            "an audience source gave no answer"
        );
    }
    let deciding = failed
        .iter()
        .max_by_key(|failure| retry_hint(failure.reason) == RetryHint::AfterRepair)?;
    Some(Unobtained::AudienceSource {
        name: deciding.provider.clone(),
        class: deciding.reason,
    })
}

/// A sanitizer's missing derivation. A sanitizer of a confined value fails on what it read,
/// so its class is dropped: the class would carry a bit of the value.
fn sanitizer_unobtained(
    sanitizer: &str,
    reason: crate::events::NoAnswerClass,
    subject: &SanitizerSubject<'_>,
) -> Unobtained {
    let class = match subject {
        SanitizerSubject::Input { .. } => Some(reason),
        SanitizerSubject::Output { .. } => None,
    };
    let fact = Unobtained::Sanitizer {
        name: sanitizer.to_string(),
        class,
    };
    match class {
        Some(reason) => unobtained_logged(fact, format_args!("sanitizer {sanitizer} gave no answer: {reason}")),
        None => unobtained_logged(fact, format_args!("sanitizer {sanitizer} gave no answer")),
    }
}

/// What asking again can do for a fact whose consult failed for `reason`.
pub(crate) fn retry_hint(reason: crate::events::NoAnswerClass) -> RetryHint {
    match reason {
        crate::events::NoAnswerClass::Refused { retry } => retry,
        other if other.is_transient() => RetryHint::Later,
        _ => RetryHint::AfterRepair,
    }
}

fn unconfigured_audience(level: ChainAudience) -> String {
    format!(
        "the policy configures no membership sources for the built-in audience {level} \
         ([policy.audience] {level}), so a check that needs its members cannot be established"
    )
}

enum AuthorityOutcome {
    Outcome(OfferOutcome),
    Consult(Vec<ExternalRequest>),
    NoAnswer { authority: String, feedback: String },
}

enum SanitizerAnswer {
    Missing,
    NoAnswer(crate::events::NoAnswerClass),
    Derived(ValueBody),
}

/// The consults an answer still owes before its call can be judged.
#[derive(Debug)]
struct Resolution(Vec<ExternalRequest>);

enum AudienceConsult {
    Requests(Vec<ExternalRequest>),
    /// An answer this trajectory did not obtain.
    Unresolved(Unobtained),
    /// A built-in level the loaded policy maps to no sources; proposing again cannot
    /// change the answer.
    Unconfigured(ChainAudience),
    /// An audience a call's argument spells that no registered source serves; the same call
    /// proposed again cannot change the answer, one naming a configured audience can.
    Unroutable(Unroutable),
}

/// How an act presents an audience answer it cannot obtain: a failed or inadmissible
/// consult, a dynamically supplied reference no registered source serves, or a built-in
/// level the policy configures no sources for.
#[derive(Clone, Copy)]
enum UnresolvedAudience<'a> {
    /// The proposed call is denied.
    Denied { tool: &'a str },
    /// The value — a tool result or a child's return — is withheld.
    Withheld(ValueKind),
    /// The offer stands.
    OfferStands,
}

impl UnresolvedAudience<'_> {
    fn present(self, fact: Unobtained) -> EngineDecision {
        let retry = fact.retry();
        let missing = Outcomes::MissingFact(retry);
        match self {
            UnresolvedAudience::Denied { .. } => EngineDecision::deliver(Next::ModelResponse {
                invocations: Vec::new(),
                feedback: vec![Feedback {
                    text: unchecked_call(&fact, &[]),
                    outcomes: missing,
                    offers: Vec::new(),
                    display: None,
                    review: Vec::new(),
                    recorded: Some(fact.event()),
                }],
            }),
            UnresolvedAudience::Withheld(kind) => EngineDecision::deliver(Next::PresentToModel(
                blocked_without_offers(MissingIn::Value(kind).model_text().to_string(), missing),
            )),
            UnresolvedAudience::OfferStands => no_answer(MissingIn::Remedy.model_text().to_string(), Some(retry)),
        }
    }

    /// The same act, short of an answer no retry obtains: the policy is misconfigured, so
    /// the refusal is an integrity fault, and the wording names the gap and invites no retry.
    fn present_unconfigured(self, level: ChainAudience, naming: ToolNaming) -> EngineDecision {
        let detail = unconfigured_audience(level);
        match self {
            UnresolvedAudience::Denied { tool } => deny(
                format!("[appa] {}: {detail}; the call is denied", naming.model_spelling(tool)),
                Outcomes::Integrity,
            ),
            UnresolvedAudience::Withheld(kind) => {
                EngineDecision::deliver(Next::PresentToModel(blocked_without_offers(
                    format!("[appa] {detail}; the {} is withheld", kind.noun()),
                    Outcomes::Integrity,
                )))
            }
            UnresolvedAudience::OfferStands => declined(format!("[appa] {detail}; the offer is declined")),
        }
    }

    /// The same act, where a call's argument names an audience no registered source serves.
    /// A value's label holds only audiences the policy configures, so a value meeting one
    /// keeps the operational cause.
    fn present_unroutable(self, unroutable: &Unroutable, naming: ToolNaming) -> EngineDecision {
        let detail = terminal_safe(&unroutable.to_string());
        match self {
            UnresolvedAudience::Denied { tool } => deny(
                format!(
                    "[appa] {}: {detail}; the call is denied. Name a configured audience instead.",
                    naming.model_spelling(tool)
                ),
                Outcomes::HardBlock,
            ),
            UnresolvedAudience::Withheld(_) => self.present(unobtained_logged(
                Unobtained::AudienceEvidence,
                format_args!("{unroutable}"),
            )),
            UnresolvedAudience::OfferStands => declined(format!("[appa] {detail}; the offer is declined")),
        }
    }
}

/// Where one act's audience round ends: judged, presented short of a judgment (consults
/// still owed, or an unobtainable answer), or failed in the engine for another reason.
enum AudienceRound<T> {
    Judged(T),
    Presented(EngineDecision),
    Failed(TransitionError),
}

/// Why an act cannot carry audience evidence yet: the member lookups still owed, or the
/// operational refusal a failed or inadmissible answer forces.
enum AudienceFailure {
    Consult(Vec<ExternalRequest>),
    Refused(Unobtained),
}

/// A fact an act could not obtain. The diagnostic may name what the fact never carries.
fn unobtained_logged(fact: Unobtained, diagnostic: impl std::fmt::Display) -> Unobtained {
    tracing::info!(%diagnostic, retry = ?fact.retry(), "a fact was not obtained");
    fact
}

/// The value a withholding keeps from the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ValueKind {
    Result,
    Return,
}

impl ValueKind {
    fn noun(self) -> &'static str {
        match self {
            ValueKind::Result => "result",
            ValueKind::Return => "return",
        }
    }
}

/// What a call denied on a fact not obtained reads: which source failed, how, and the next
/// step. Without them a model retries what only a repair fixes, or gives up on what a retry
/// would fix. An audience source's class and hint follow which members its lookups met,
/// directory data the model has not seen, so its text depends on its name alone. Two classes
/// are exceptions, since no member that a lookup met decides them: the session names no
/// person, or that person has not supplied a credential, which only they can repair.
pub(crate) fn unchecked_call(fact: &Unobtained, arguments: &[String]) -> String {
    let source = match fact {
        Unobtained::Annotator {
            name,
            class: crate::events::NoAnswerClass::PrincipalCredentialMissing,
        } => return unsupplied_credential(&format!("annotator {name}")),
        Unobtained::AudienceSource {
            name,
            class: crate::events::NoAnswerClass::PrincipalCredentialMissing,
        } => return unsupplied_credential(&format!("audience source {name}")),
        Unobtained::Sanitizer {
            name,
            class: Some(crate::events::NoAnswerClass::PrincipalCredentialMissing),
        } => return unsupplied_credential(&format!("sanitizer {name}")),
        // It follows from the session alone, so it tells nothing about a lookup's members.
        Unobtained::AudienceSource {
            name,
            class: crate::events::NoAnswerClass::NoPrincipal,
        } => format!("audience source {name} acts for a person, and this session names none"),
        Unobtained::Annotator { name, class } => format!("annotator {name} gave no answer ({class})"),
        Unobtained::AudienceSource { name, .. } => {
            return format!(
                "[appa] this call was not checked: audience source {name} gave no answer. Make the same call \
                 again later; if it keeps failing, the deployment needs attention."
            );
        }
        Unobtained::Sanitizer {
            name,
            class: Some(class),
        } => format!("sanitizer {name} gave no answer ({class})"),
        Unobtained::Sanitizer { name, class: None } => format!("sanitizer {name} gave no answer"),
        Unobtained::AudienceEvidence => "the audience sources' answers cannot be used".to_string(),
        Unobtained::SessionBusy => "the session record stayed busy with other writes".to_string(),
    };
    let next = match fact.retry() {
        RetryHint::Revise if !arguments.is_empty() => {
            format!("Declare or fix {}, then make the call again.", arguments.join(", "))
        }
        RetryHint::Revise => "Revise the call's arguments, then make the call again.".to_string(),
        RetryHint::Later => "This can be temporary: make the same call again later.".to_string(),
        RetryHint::AfterRepair => {
            "The deployment needs fixing, and making the call again will not help until it is fixed.".to_string()
        }
    };
    format!("[appa] this call was not checked: {source}. {next}")
}

fn unsupplied_credential(external: &str) -> String {
    format!(
        "[appa] this call was not checked: {external} asks with the credential of the person this session acts for, \
         and this person has not supplied one. Tell them to connect their own account for it. Making the call again \
         will not help until they do."
    )
}

/// What a fact not obtained withheld or left standing. The model reads one text per kind:
/// a value's facts are not the model's to know, so nothing in it depends on which source
/// failed or how, and whether asking again helps is the host's to read, from the typed
/// retry hint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MissingIn {
    Value(ValueKind),
    Remedy,
}

impl MissingIn {
    pub(crate) fn model_text(self) -> &'static str {
        match self {
            MissingIn::Value(ValueKind::Result) => {
                "[appa] the result is withheld: a fact it needs could not be obtained."
            }
            MissingIn::Value(ValueKind::Return) => {
                "[appa] the return is withheld: a fact it needs could not be obtained."
            }
            MissingIn::Remedy => {
                "[appa] the plan was not applied: a fact it needs could not be obtained. Nothing changed, and the \
                 offer still stands."
            }
        }
    }
}

/// One act's validated audience payload — what the act pins — beside the consults that
/// already produced no answer, which are never re-asked.
struct ActAudience {
    payload: AudienceEvidence,
    unanswered: Unanswered,
}

/// The selector templates the policy registers for one provider, as a consult's declaration
/// carries them; `None` for a provider no source registers.
pub(crate) fn selector_templates(
    audience: &appa_engine::audience::AudienceRegistry,
    provider: &str,
) -> Option<Vec<String>> {
    audience.templates(provider).map(|templates| {
        templates
            .iter()
            .map(|declared| declared.template.as_str().to_string())
            .collect()
    })
}

fn member_lookup(
    audience: &appa_engine::audience::AudienceRegistry,
    provider: String,
    member: String,
    templates: Vec<String>,
) -> ExternalRequest {
    let answering = audience.lookup_target(&provider).unwrap_or(&provider).to_string();
    ExternalRequest::MemberLookup {
        provider,
        member,
        answering,
        templates,
    }
}

#[derive(Debug, Default)]
struct Unanswered {
    selectors: BTreeMap<SelectorSpec, crate::events::NoAnswerClass>,
    /// Qualified members whose lookup produced no answer.
    members: BTreeMap<String, NoAnswer>,
}

/// A block as its offered plans settle it. A step is an authority's ruling (a waivable gap),
/// accepting a narrowing (consent), or the agent's own choice, as calling another tool first
/// is. The plans are alternatives, each asking its most demanding step, so the cheapest one
/// decides; the rest are held for a host to show. A block nothing is offered for is a hard
/// block.
fn block_outcomes(block: &CoreBlocked) -> Outcomes {
    let executable: BTreeMap<PlanId, &ExecutableRemedyPlan> = block
        .block
        .plans
        .iter()
        .filter_map(RemedyPlan::executable)
        .map(|plan| (plan.id, plan))
        .collect();
    let offered = block.offers.iter().filter_map(|(_, id)| executable.get(id));
    let redispatches = block
        .block
        .plans
        .iter()
        .filter(|plan| matches!(plan, RemedyPlan::Redispatch(_)))
        .map(|_| vec![Remedy::AgentChoice]);
    route_outcomes(
        offered
            .map(|plan| plan.steps.iter().map(step_remedy).collect())
            .chain(redispatches),
    )
}

/// Each route scores its most demanding step; the cheapest route decides, and every step's
/// remedy is held. No route is a hard block.
fn route_outcomes(routes: impl Iterator<Item = Vec<Remedy>>) -> Outcomes {
    let routes: Vec<Vec<Remedy>> = routes.collect();
    match routes.iter().filter_map(|steps| steps.iter().min()).max() {
        Some(&deciding) => Outcomes::Remediable(Remediable::new(deciding, routes.into_iter().flatten())),
        None => Outcomes::HardBlock,
    }
}

fn step_remedy(step: &RemedyStep) -> Remedy {
    match step {
        RemedyStep::Authorize(_) => Remedy::WaivableGap,
        RemedyStep::Accept(_) => Remedy::Consent,
        RemedyStep::Withhold | RemedyStep::Sanitize(_) | RemedyStep::Derive(_) | RemedyStep::Return(_) => {
            Remedy::AgentChoice
        }
    }
}

fn deny(text: String, outcomes: Outcomes) -> EngineDecision {
    EngineDecision::deliver(deny_next(text, outcomes))
}

fn integrity_feedback(text: String) -> Feedback {
    Feedback {
        text,
        outcomes: Outcomes::Integrity,
        offers: Vec::new(),
        display: None,
        review: Vec::new(),
        recorded: None,
    }
}

fn deny_next(text: String, outcomes: Outcomes) -> Next {
    Next::ModelResponse {
        invocations: Vec::new(),
        feedback: vec![Feedback {
            text,
            outcomes,
            offers: Vec::new(),
            display: None,
            review: Vec::new(),
            recorded: None,
        }],
    }
}

fn blocked_without_offers(feedback: String, outcomes: Outcomes) -> Presentation {
    Presentation::Blocked {
        feedback,
        denied_by: Vec::new(),
        outcomes,
        offers: Vec::new(),
        review: Vec::new(),
        display: None,
    }
}

fn declined(feedback: String) -> EngineDecision {
    EngineDecision::deliver(Next::PresentToModel(Presentation::Declined { feedback }))
}

fn no_answer(feedback: String, retry: Option<RetryHint>) -> EngineDecision {
    EngineDecision::deliver(Next::PresentToModel(Presentation::NoAnswer {
        feedback,
        retry,
        offers: Vec::new(),
        review: Vec::new(),
    }))
}

fn engine_nonce(entropy: &OfferNonce) -> EngineOfferNonce {
    EngineOfferNonce::new(entropy.0)
}

/// Fresh entropy, recorded only in the family log. It keys the seal of every spawn binding the
/// batch releases, so it never leaves the runtime.
fn batch_id(entropy: &OfferNonce) -> ProposalBatchId {
    ProposalBatchId::new(hex(&entropy.0))
}

const BINDING_ENCODING: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// The binding a released spawn is handed out under: the fork it names and a seal keyed by the
/// releasing batch's identity, both base64url. Only the harness the release was delivered to
/// holds the seal, so a caller who can reproduce the spawn's arguments still cannot name its fork.
fn fork_binding(batch: &ProposalBatchId, fork: &ForkId) -> SpawnBinding {
    use hmac::Mac;
    sealed_binding(fork, &spawn_seal(batch, fork).finalize().into_bytes())
}

pub(crate) fn sealed_binding(fork: &ForkId, seal: &[u8]) -> SpawnBinding {
    use base64::Engine;
    let fork = serde_json::to_vec(fork).expect("a fork id serializes");
    SpawnBinding(format!(
        "{}.{}",
        BINDING_ENCODING.encode(fork),
        BINDING_ENCODING.encode(seal)
    ))
}

fn spawn_seal(batch: &ProposalBatchId, fork: &ForkId) -> hmac::Hmac<sha2::Sha256> {
    use hmac::{KeyInit, Mac};
    let mut seal =
        hmac::Hmac::<sha2::Sha256>::new_from_slice(batch.as_str().as_bytes()).expect("HMAC takes a key of any length");
    seal.update(&serde_json::to_vec(fork).expect("a fork id serializes"));
    seal
}

/// Recover the fork one spawn binding names, checking its seal in constant time against the
/// batch that released the fork in this family's log. `None` for a binding this runtime did not
/// mint for this family.
pub(crate) fn parse_fork(log: &Log, binding: &SpawnBinding) -> Option<ForkId> {
    use base64::Engine;
    use hmac::Mac;
    let (fork, seal) = binding.0.split_once('.')?;
    let fork: ForkId = serde_json::from_slice(&BINDING_ENCODING.decode(fork).ok()?).ok()?;
    let seal = BINDING_ENCODING.decode(seal).ok()?;
    let batch = log.facts().iter().find_map(|fact| match fact {
        Fact::ProposalBatchDecided { batch, released, .. } if released.contains(fork.dispatch()) => Some(batch),
        _ => None,
    })?;
    spawn_seal(batch, &fork).verify_slice(&seal).ok()?;
    Some(fork)
}

/// Who took each accepted offer, and the offer whose approval each release spent, as a log
/// records them: what an acceptance's audit entry names its initiator by.
struct Initiated<'a> {
    offers: BTreeMap<&'a EngineOfferId, appa_runtime_api::Initiator>,
    approvals: BTreeMap<&'a appa_engine::value::DispatchId, &'a EngineOfferId>,
}

impl<'a> Initiated<'a> {
    fn of(facts: &'a [Fact]) -> Self {
        let mut initiated = Initiated {
            offers: BTreeMap::new(),
            approvals: BTreeMap::new(),
        };
        for fact in facts {
            match fact {
                Fact::OfferAccepted {
                    offer,
                    initiator: Some(initiator),
                    ..
                } => {
                    initiated.offers.insert(offer, *initiator);
                }
                Fact::CallApprovalConsumed { offer, dispatch, .. } => {
                    initiated.approvals.insert(dispatch, offer);
                }
                _ => {}
            }
        }
        initiated
    }

    fn offer(&self, offer: &EngineOfferId) -> Option<appa_runtime_api::Initiator> {
        self.offers.get(offer).copied()
    }

    fn approval(&self, dispatch: &appa_engine::value::DispatchId) -> Option<appa_runtime_api::Initiator> {
        self.approvals.get(dispatch).and_then(|offer| self.offer(offer))
    }
}

const RENDERED_OFFER_CHARS: usize = 16;

fn offer_id(offer: &EngineOfferId) -> OfferId {
    let mut hex = offer.to_hex();
    hex.truncate(RENDERED_OFFER_CHARS);
    OfferId(hex)
}

fn offer_standing_of(consult: OfferConsult) -> crate::api::OfferStanding {
    use crate::api::{OfferKind, OfferStanding};
    OfferStanding::Live(match consult {
        // Only a call that has not run can be proposed again as it was. A stale result's call
        // ran, so its answer leaves running it again to the agent; a stale return or approval has
        // nothing left for a re-proposal to revive.
        OfferConsult::Stale {
            subject: appa_engine::basis::SubjectKey::Call { .. },
        } => return OfferStanding::Stale,
        OfferConsult::Stale {
            subject: appa_engine::basis::SubjectKey::ConfinedResult(_),
        } => return OfferStanding::StaleResult,
        OfferConsult::Stale { .. } | OfferConsult::Replay(_) => return OfferStanding::Ended,
        OfferConsult::Accept { sanitizer: None } => OfferKind::Accept,
        OfferConsult::Withhold => OfferKind::Withhold,
        OfferConsult::Accept {
            sanitizer: Some(sanitizer),
        } => OfferKind::Sanitizer {
            name: sanitizer.as_str().to_string(),
        },
        OfferConsult::Authorities { required, .. } => {
            let mut names: Vec<String> = required
                .iter()
                .map(|requirement| requirement.authority.as_str().to_string())
                .collect();
            names.sort();
            names.dedup();
            OfferKind::Authority { names }
        }
        OfferConsult::Rewrite { sanitizer, .. } | OfferConsult::Sanitizer { sanitizer, .. } => OfferKind::Sanitizer {
            name: sanitizer.as_str().to_string(),
        },
    })
}

fn parse_offer(offer: &OfferId) -> Option<EngineOfferId> {
    EngineOfferId::from_hex(&offer.0).ok()
}

/// Whether an id is spelled the way [`offer_id`] renders one: the truncated lowercase hex
/// the model is shown, which is the only spelling it can quote back. Anything else names no
/// offer this runtime ever minted, and says so without asking the store.
pub(crate) fn renders_offer(quoted: &OfferId) -> bool {
    quoted.0.len() == RENDERED_OFFER_CHARS
        && quoted
            .0
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

/// The canonical identity a quoted id names, resolved against the offers this
/// log has opened.
pub(crate) fn resolve_rendered(log: &Log, rendered: &OfferId) -> Option<OfferId> {
    resolve_rendered_all(log, std::slice::from_ref(rendered))
        .pop()
        .flatten()
}

/// [`resolve_rendered`] for each of `rendered`, in one pass over the log: `None` where an id
/// names no offer, or more than one.
pub(crate) fn resolve_rendered_all(log: &Log, rendered: &[OfferId]) -> Vec<Option<OfferId>> {
    enum Named {
        Nothing,
        One(EngineOfferId),
        Several,
    }
    let mut named: BTreeMap<&str, Named> = rendered.iter().map(|id| (id.0.as_str(), Named::Nothing)).collect();
    for fact in log.facts() {
        let Fact::OfferOpened { offer, .. } = fact else {
            continue;
        };
        let Some(slot) = named.get_mut(offer_id(offer).0.as_str()) else {
            continue;
        };
        *slot = match slot {
            Named::Nothing => Named::One(*offer),
            Named::One(already) if already == offer => continue,
            Named::One(_) | Named::Several => Named::Several,
        };
    }
    rendered
        .iter()
        .map(|id| match named.get(id.0.as_str()) {
            Some(Named::One(offer)) => Some(OfferId(offer.to_hex())),
            _ => None,
        })
        .collect()
}

/// The exact-bytes key of one policy file, as text. The type is the
/// engine's; this is the one place allowed to name it, so the rest of the
/// runtime carries the text it renders to.
pub(crate) fn policy_file_key(bytes: &[u8]) -> String {
    EnginePolicyFileKey::of(bytes).as_str().to_string()
}

/// The positions of a batch's proposals it did not release, given the digests it proposed
/// and the digests of the dispatches it opened. Identical siblings are counted, not matched
/// by digest alone: one released sibling leaves each other one unreleased.
fn unreleased<D: PartialEq>(proposed: &[D], released: &[D]) -> Vec<usize> {
    let mut released: Vec<&D> = released.iter().collect();
    proposed
        .iter()
        .enumerate()
        .filter_map(
            |(at, digest)| match released.iter().position(|opened| *opened == digest) {
                Some(found) => {
                    released.swap_remove(found);
                    None
                }
                None => Some(at),
            },
        )
        .collect()
}

/// Every offer a log opened, as the model was shown them. A test reads the
/// identity it would have quoted back rather than reaching into the engine.
#[cfg(test)]
pub(crate) fn minted_offers(log: &Log, trajectory: &TrajectoryId) -> Vec<OfferId> {
    let owner = trajectory;
    log.facts()
        .iter()
        .filter_map(|fact| match fact {
            Fact::OfferOpened { trajectory, offer, .. } if trajectory == owner => Some(offer_id(offer)),
            _ => None,
        })
        .collect()
}

fn released(batch: &ProposalBatchId, release: &Released) -> ReleasedCall {
    ReleasedCall {
        tool: release.call.tool().as_str().to_string(),
        bytes: release.call.canonical_arguments().canonical_bytes().to_vec(),
        fork: release.fork.as_ref().map(|fork| fork_binding(batch, fork)),
        dispatch: release.dispatch.clone(),
    }
}

fn engine_outcome(outcome: &ToolOutcome) -> CoreToolOutcome {
    match outcome {
        ToolOutcome::Failure { .. } => CoreToolOutcome::Failure,
        ToolOutcome::Indeterminate => CoreToolOutcome::Indeterminate,
        ToolOutcome::Success {
            body: OutcomeBody::Unavailable | OutcomeBody::TooLarge { .. },
        } => CoreToolOutcome::Success {
            body: CoreOutcomeBody::Unavailable,
        },
        ToolOutcome::Success {
            body: OutcomeBody::Available(raw),
        } => CoreToolOutcome::Success {
            body: CoreOutcomeBody::Available(ValueBody::new(raw.clone())),
        },
    }
}

fn sanitizer_evidence(evidence: &[ExternalEvidence]) -> Vec<Evidence> {
    evidence
        .iter()
        .filter_map(|entry| match entry {
            ExternalEvidence::Sanitizer {
                sanitizer,
                source,
                derived: Ok(derived),
            } => Some(Evidence::Sanitizer {
                sanitizer: appa_engine::names::SanitizerName::new(sanitizer.clone()),
                source: *source,
                derived: ValueBody::new(derived.clone()),
            }),
            _ => None,
        })
        .collect()
}

/// What a sanitizer consult judges: the arguments of the call about to run, or a value on
/// its way in — a tool's result naming its producer, a child's return naming none.
enum SanitizerSubject<'a> {
    Input {
        call: &'a ResolvedCall,
    },
    Output {
        tool: Option<ToolName>,
        arguments: Option<serde_json::Value>,
    },
}

impl SanitizerSubject<'_> {
    /// The result of `call`, or a child's return where there is none.
    fn result_of(call: Option<&ResolvedCall>) -> Self {
        SanitizerSubject::Output {
            tool: call.map(|call| call.tool().clone()),
            arguments: call.map(|call| call.arguments().clone()),
        }
    }
}

fn sanitizer_derivation(evidence: &[ExternalEvidence], name: &str, source: &RawResultDigest) -> SanitizerAnswer {
    for entry in evidence {
        if let ExternalEvidence::Sanitizer {
            sanitizer,
            source: reported,
            derived,
        } = entry
            && sanitizer == name
            && reported == source
        {
            return match derived {
                Ok(derived) => SanitizerAnswer::Derived(ValueBody::new(derived.clone())),
                Err(class) => SanitizerAnswer::NoAnswer(*class),
            };
        }
    }
    SanitizerAnswer::Missing
}

fn authority_verdict(evidence: &[ExternalEvidence], name: &str) -> Option<(AuthorityVerdict, AuthorityReview)> {
    evidence.iter().find_map(|entry| match entry {
        ExternalEvidence::Authority {
            authority,
            verdict,
            review,
        } if authority == name => Some((*verdict, review.clone())),
        _ => None,
    })
}

/// A refused call read back to the model, which knows the call it made by its own
/// spelling and not by the identity the runtime keys it on.
fn malformed_feedback(error: &EngineError, naming: ToolNaming) -> String {
    let spelled = |tool: &str| naming.model_spelling(tool);
    match error {
        EngineError::UnknownTool(tool) => {
            format!("[appa] unknown tool {}: not in this deployment's policy", spelled(tool))
        }
        EngineError::ProviderRunTool(tool) => format!(
            "[appa] tool {} is provider-run: it executes inside the inference call and cannot be proposed as a tool call",
            spelled(tool)
        ),
        error => format!("[appa] invalid call: {error}"),
    }
}

/// The control tool's own name, without the `appa` family its canonical identity
/// carries. It is the same spelling a harness advertises to its model, and for the
/// same reason: a function-calling API rejects the `/` the canonical id contains.
const BARE_CONTROL_TOOL: &str = appa_runtime_api::ADVERTISED_CONTROL_TOOL;

/// How this deployment's model dispatches the runtime's own control tool. Feedback that
/// tells a model to take a remedy names a call it has to make, so a served deployment
/// spells the control tool the way that host dispatches it — Claude Code reaches the
/// runtime's MCP server as `mcp__appa__execute_remedy_plan`. A host
/// that embeds the runtime names its own tools, and there the tool's bare name is what the
/// model has to go on.
fn control_spelling(naming: ToolNaming, presentation: &EmbeddedPresentationOptions) -> String {
    if presentation.control_tool != BARE_CONTROL_TOOL {
        return terminal_safe(&presentation.control_tool);
    }
    match naming {
        ToolNaming::AsAuthored => BARE_CONTROL_TOOL.to_string(),
        ToolNaming::Canonical { .. } => naming.model_spelling(appa_runtime_api::CONTROL_TOOL),
    }
}

/// What one offer on a staged value does, for a model that has to choose between them.
fn stage_choice(plan: &ExecutableRemedyPlan, registry: &Registry) -> String {
    let Some(sanitizer) = plan.hop() else {
        return "Accept the change for the rest of this session.".to_string();
    };
    let mut choice = format!("Use sanitizer {}'s result.", terminal_safe(sanitizer.as_str()));
    if let Some(hint) = sanitizer_hint(registry, sanitizer) {
        choice.push_str(" The sanitizer is instructed: ");
        choice.push_str(&hint);
    }
    choice
}

/// The feedback on a staged tool result or child return. Its offers follow the line
/// `To accept this change and receive the output:`, one `  - <control>(offer_id: "<id>")`
/// line each. That call line is part of the contract on [`remedy_lines`], and here the text
/// is the only carrier: `HookDecision::ReplaceOutput` and `HookDecision::Block` name no
/// offers as data. Where the model has a choice, a further line says what each offer does.
fn stage_feedback(
    headline: &str,
    residual: &appa_engine::check::Narrowing,
    offers: &[(OfferId, String)],
    chain: &TrustChain,
    naming: ToolNaming,
    presentation: &EmbeddedPresentationOptions,
) -> String {
    let mut lines = vec![headline.to_string()];
    lines.extend(
        narrowing_feedback(residual, chain)
            .into_iter()
            .map(|change| format!("  - {change}")),
    );
    if !offers.is_empty() {
        let control = control_spelling(naming, presentation);
        lines.push(String::new());
        lines.push("To accept this change and receive the output:".to_string());
        for (offer, choice) in offers {
            lines.push(format!("  - {control}(offer_id: \"{}\")", terminal_safe(&offer.0)));
            if offers.len() > 1 {
                lines.push(format!("    {choice}"));
            }
        }
    }
    lines.join("\n")
}

fn proposal_refusal(error: TransitionError) -> EngineRefusal {
    match error {
        TransitionError::BranchEnded => EngineRefusal::Ended,
        TransitionError::BodyDetached(detached) => EngineRefusal::BodyDetached {
            at: detached.at,
            digest: detached.digest,
        },
        error => EngineRefusal::Invariant {
            detail: format!("deciding a proposal: {error}"),
        },
    }
}

fn outcome_refusal(error: TransitionError) -> EngineRefusal {
    match error {
        TransitionError::BranchEnded => EngineRefusal::Ended,
        TransitionError::UnknownDispatch => EngineRefusal::DispatchClosed,
        // A report that disagrees with the record — other bytes than the admitted result, a
        // failure where a success committed, an observation for a dispatch closed unobserved —
        // is the host's error, refused like any unmatched report, never an engine fault.
        TransitionError::ObservationMismatch
        | TransitionError::ContradictedSuccess
        | TransitionError::ClosedUnobserved => EngineRefusal::OutcomeMismatch,
        TransitionError::BodyDetached(detached) => EngineRefusal::BodyDetached {
            at: detached.at,
            digest: detached.digest,
        },
        error => EngineRefusal::Invariant {
            detail: format!("deciding an outcome: {error}"),
        },
    }
}

fn offer_refusal(error: TransitionError) -> EngineRefusal {
    match error {
        TransitionError::UnknownOffer | TransitionError::OfferElsewhere => EngineRefusal::UnknownOffer,
        TransitionError::ApprovalPending => EngineRefusal::ApprovalPending,
        TransitionError::BranchEnded => EngineRefusal::Ended,
        TransitionError::BodyDetached(detached) => EngineRefusal::BodyDetached {
            at: detached.at,
            digest: detached.digest,
        },
        error => EngineRefusal::Invariant {
            detail: format!("deciding an offer: {error}"),
        },
    }
}

fn bind_refusal(error: TransitionError) -> EngineRefusal {
    match error {
        TransitionError::UnbindableFork | TransitionError::ChildAlreadyUsed => EngineRefusal::Unbindable,
        TransitionError::BranchEnded => EngineRefusal::Ended,
        TransitionError::BodyDetached(detached) => EngineRefusal::BodyDetached {
            at: detached.at,
            digest: detached.digest,
        },
        error => EngineRefusal::Invariant {
            detail: format!("binding a fork: {error}"),
        },
    }
}

fn child_refusal(error: TransitionError) -> EngineRefusal {
    match error {
        TransitionError::BranchEnded => EngineRefusal::Ended,
        TransitionError::BodyDetached(detached) => EngineRefusal::BodyDetached {
            at: detached.at,
            digest: detached.digest,
        },
        error => EngineRefusal::Invariant {
            detail: format!("deciding a child return: {error}"),
        },
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn effect_names(effects: &EffectSet) -> Vec<String> {
    effects.iter().map(|effect| terminal_safe(effect.as_str())).collect()
}

fn audience_wire(audience: &Audience) -> String {
    if audience.is_public() {
        return "public".to_string();
    }
    audience.clauses().map(clause_wire).collect::<Vec<_>>().join(" ∩ ")
}

/// One union clause summary: up to three entries shown, remaining counted.
fn clause_wire(clause: &Clause) -> String {
    let mut entries = crate::consult::clause_entries(clause);
    if entries.is_empty() {
        return "∅".to_string();
    }
    let rest = entries.len().saturating_sub(3);
    entries.truncate(3);
    if rest > 0 {
        format!("{}+{rest}", entries.join(","))
    } else {
        entries.join(",")
    }
}

/// A dispatch as a recorder keys it: trajectory, call digest and occurrence.
fn dispatch_key(dispatch: &EngineDispatchId) -> String {
    format!(
        "{}/{}/{}",
        dispatch.trajectory().as_str(),
        hex(dispatch.digest().bytes()),
        dispatch.occurrence()
    )
}

fn outcome_record(dispatch: &EngineDispatchId, outcome: &str) -> serde_json::Value {
    serde_json::json!({ "record": "outcome", "dispatch": dispatch_key(dispatch), "outcome": outcome })
}

/// What the call's Annotator said it judged, where it said anything.
fn annotation_evidence(call: &appa_engine::value::ResolvedCall) -> Option<&str> {
    call.annotation()
        .and_then(|pinned| pinned.produced().evidence.as_ref())
        .map(appa_engine::contract::AnnotationEvidence::as_str)
}

/// The dispatch a fact concerns, when it concerns exactly one.
fn dispatch_of(fact: &Fact) -> Option<&appa_engine::value::DispatchId> {
    match fact {
        Fact::DispatchOpened { dispatch, .. }
        | Fact::DispatchSucceeded { dispatch, .. }
        | Fact::DispatchClosed { dispatch, .. }
        | Fact::Ruling { dispatch, .. }
        | Fact::Acceptance { dispatch, .. }
        | Fact::OutputSanitizerBound { dispatch, .. }
        | Fact::OutputWithheld { dispatch, .. }
        | Fact::ValueAdmitted {
            provenance: appa_engine::value::Provenance::ToolResult { dispatch },
            ..
        }
        | Fact::CandidateDerived {
            derived: appa_engine::candidate::DerivedCandidate::Result { dispatch, .. },
            ..
        } => Some(dispatch),
        _ => None,
    }
}

/// `text` without a character that could restyle or break the line it is shown on: a
/// control character, a format character, or a line or paragraph separator.
pub(crate) fn terminal_safe(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() || is_format(c) || matches!(c, '\u{2028}' | '\u{2029}') {
                '\u{FFFD}'
            } else {
                c
            }
        })
        .collect()
}

/// The most required recipients one line names before it counts the rest.
const NAMED_RECIPIENTS: usize = 5;

/// Required recipients on one line, for a review and a block reason alike: each entry
/// JSON-quoted and terminal-safe, the first [`NAMED_RECIPIENTS`] named and the rest
/// counted. A placeholder takes its entry from the tool call's arguments, so the quoting
/// keeps a line break in an entry from starting a line of its own.
pub(crate) fn recipient_list(entries: &[String]) -> String {
    if entries.is_empty() {
        return "nobody".to_string();
    }
    let named = named_recipients(entries).join(", ");
    match entries.len().saturating_sub(NAMED_RECIPIENTS) {
        0 => named,
        rest => format!("{named} and {rest} more"),
    }
}

/// The first [`NAMED_RECIPIENTS`] of `entries`, each JSON-quoted and terminal-safe.
fn named_recipients(entries: &[String]) -> Vec<String> {
    entries
        .iter()
        .take(NAMED_RECIPIENTS)
        .map(|entry| terminal_safe(&serde_json::to_string(entry).expect("a string serializes")))
        .collect()
}

/// A block reason's required recipients: the built-in audience and `@` references named as
/// [`recipient_list`] names them, then the references past those and the literal readers
/// each counted on their own.
fn counted_recipient_list(named: &[String], readers: usize) -> String {
    let groups = named.len().saturating_sub(NAMED_RECIPIENTS);
    let counted = [
        (groups, "more group", "more groups"),
        (readers, "required reader", "required readers"),
    ]
    .into_iter()
    .filter(|(count, ..)| *count > 0)
    .map(|(count, one, many)| format!("{count} {}", if count == 1 { one } else { many }))
    .collect::<Vec<_>>();
    let shown = named_recipients(named);
    match counted.split_last() {
        None => shown.join(", "),
        Some((last, before)) => {
            let head = shown
                .into_iter()
                .chain(before.iter().cloned())
                .collect::<Vec<_>>()
                .join(", ");
            match head.is_empty() {
                true => last.clone(),
                false => format!("{head} and {last}"),
            }
        }
    }
}

const fn is_format(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061C}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0001}'
            | '\u{E0020}'..='\u{E007F}'
    )
}

fn gap_text(gap: &appa_engine::check::Gap, chain: &TrustChain) -> String {
    use appa_engine::check::Gap;
    match gap {
        Gap::TrustFloor { required, actual } => {
            format!(
                "trust is {}, below the required floor {}",
                trust_feedback(*actual, chain),
                trust_feedback(*required, chain),
            )
        }
        Gap::Includes { recipients } => match recipients {
            DeclaredAudience::Public => "the readers are not the public audience".to_string(),
            // The check never reports an empty clause: every audience includes the empty set.
            DeclaredAudience::Union(clause) if clause.is_empty() => "the requirement names no recipient".to_string(),
            // The audience and `@` references are named. Literal readers are only counted: an
            // annotator can answer a directory group as its members, and the model must not
            // learn them from a block. The review a person rules on names them all.
            DeclaredAudience::Union(clause) => {
                let named = clause
                    .chain()
                    .map(|chain| chain.as_str().to_string())
                    .into_iter()
                    .chain(clause.groups().map(ToString::to_string))
                    .collect::<Vec<_>>();
                format!(
                    "the readers do not include {}",
                    counted_recipient_list(&named, clause.readers().len())
                )
            }
        },
        Gap::Prior(effect) => format!("requires a prior {} effect", effect.as_str()),
        Gap::NoPrior(effect) => format!("forbidden after a {} effect", effect.as_str()),
        Gap::Attention(mark) => format!("requires attention: {}", mark.as_str()),
    }
}

fn trust_feedback(trust: Trust, chain: &TrustChain) -> String {
    let named = if trust == Trust::new(u8::MAX) {
        chain.name_of(Trust::new((chain.len() - 1) as u8))
    } else {
        chain.name_of(trust)
    };
    terminal_safe(
        named
            .map_or_else(|| format!("rank {}", trust.rank()), str::to_string)
            .as_str(),
    )
}

fn narrowing_feedback(narrowing: &appa_engine::check::Narrowing, chain: &TrustChain) -> Vec<String> {
    let mut changes = Vec::new();
    if narrowing.from.trust != narrowing.to.trust {
        changes.push(format!(
            "reading its result would lower this session's trust: {} -> {}",
            trust_feedback(narrowing.from.trust, chain),
            trust_feedback(narrowing.to.trust, chain),
        ));
    }
    if narrowing.from.audience != narrowing.to.audience {
        changes.push(format!(
            "reading its result would narrow this session's audience: {} -> {}",
            audience_count(&narrowing.from.audience),
            audience_count(&narrowing.to.audience),
        ));
    }
    changes
}

fn audience_count(audience: &Audience) -> String {
    if audience.is_public() {
        return "public".to_string();
    }
    let clauses = audience.clauses().count();
    if clauses > 1 {
        return format!("an intersection of {clauses} audiences");
    }
    let clause = audience.clauses().next().expect("a non-public audience holds a clause");
    clause_count(clause)
}

/// A deferred return's label as its parent reads it before deciding: the trust name and the
/// audience's shape. The child's own calls chose the audience's groups and readers, so
/// naming one would carry the child's data to the parent ahead of its acceptance.
fn frozen_label(label: &Label, chain: &TrustChain) -> String {
    let audience = match label.audience.clauses().count() {
        0 => "public".to_string(),
        1 => "a restricted audience".to_string(),
        clauses => format!("an intersection of {clauses} audiences"),
    };
    format!("{}/{audience}", trust_feedback(label.trust, chain))
}

/// Summarizes a clause: symbolic audiences by their policy names, readers as a count only.
fn clause_count(clause: &Clause) -> String {
    let symbolic = clause
        .chain()
        .map(|chain| chain.as_str().to_string())
        .into_iter()
        .chain(clause.groups().map(|group| group.to_string()))
        .map(|name| terminal_safe(&name))
        .collect::<Vec<_>>()
        .join(", ");
    match (clause.readers().len(), symbolic.is_empty()) {
        (0, true) => "nobody".to_string(),
        (1, true) => "1 reader".to_string(),
        (count, true) => format!("{count} readers"),
        (0, false) => symbolic,
        (count, false) => format!("{symbolic} and {count} reader(s)"),
    }
}

fn shape_feedback(mismatch: &ReturnMismatch, policy: Option<&ReturnPolicy>) -> String {
    let schema = policy
        .and_then(ReturnPolicy::crossing)
        .and_then(|crossing| crossing.sanitizer.as_ref())
        .and_then(ReturnSanitizer::shape)
        .map(|shape| shape.normalized().to_string())
        .unwrap_or_default();
    format!(
        "[appa] your final message must be one JSON object matching the schema the parent set, and nothing else; \
         it was refused: {mismatch}\nSchema: {schema}"
    )
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", terminal_safe(text))
}

/// The wire spelling of an audience a declaration can name: public or one non-empty union whose
/// entries survive quoting unchanged. An intersection of several unions, nobody, or an entry
/// that quoting would alter has none.
fn audience_spelling(audience: &Audience) -> Option<String> {
    let entries = if audience.is_public() {
        vec!["public".to_string()]
    } else {
        match audience.clauses().collect::<Vec<_>>().as_slice() {
            [clause] if !clause.is_empty() => crate::consult::clause_entries(clause),
            _ => return None,
        }
    };
    if entries
        .iter()
        .any(|entry| entry.contains(['"', '\\']) || terminal_safe(entry) != *entry)
    {
        return None;
    }
    Some(format!(
        "[{}]",
        entries.iter().map(|entry| quoted(entry)).collect::<Vec<_>>().join(", ")
    ))
}

/// Formats a return floor label for `execute_remedy_plan`. An audience with no spelling is
/// left out, which keeps the declaring session's own audience.
fn label_spelling(chain: &TrustChain, label: &Label) -> String {
    let top = Trust::new((chain.len() - 1) as u8);
    let trust = chain
        .name_of(if label.trust == Trust::new(u8::MAX) {
            top
        } else {
            label.trust
        })
        .map(quoted)
        .unwrap_or_else(|| "\"<rank>\"".to_string());
    match audience_spelling(&label.audience) {
        Some(audience) => format!("{{trust: {trust}, audience: {audience}}}"),
        None => format!("{{trust: {trust}}}"),
    }
}

/// [`label_spelling`] where it names `label` exactly; `None` where it would leave the audience out.
fn exact_label_spelling(chain: &TrustChain, label: &Label) -> Option<String> {
    audience_spelling(&label.audience).map(|_| label_spelling(chain, label))
}

/// Trajectory bounds for a return declaration: current label, lowest allowed trust, and the
/// lowest-trust floor at audience `self` where that is declarable and lowers the audience.
struct ReturnBounds {
    label: Label,
    lowest: Trust,
    lowest_self: Option<Label>,
}

/// Formats the example return floor label and permitted trust ranks.
struct ReturnSpelling {
    floor: String,
    /// The floor at the lowest trust a return may carry, with this session's audience; `None`
    /// when that is this session's own trust.
    lowest_trust_floor: Option<String>,
    /// The floor at the lowest trust and audience `self`, for a child that reads private data;
    /// `None` where it is not declarable or lowers no audience.
    lowest_self_floor: Option<String>,
    /// The trust ranks a return may carry, lowest first; `None` when only this session's own.
    ranks: Option<String>,
}

impl ReturnSpelling {
    /// Permitted trust ranks between lowest and current trust.
    fn of(chain: &TrustChain, bounds: &ReturnBounds) -> ReturnSpelling {
        let ReturnBounds {
            label,
            lowest,
            lowest_self,
        } = bounds;
        let held = if label.trust == Trust::new(u8::MAX) {
            chain.len()
        } else {
            usize::from(label.trust.rank()) + 1
        };
        let lowest_rank = usize::from(lowest.rank());
        let lowerable = lowest_rank + 1 < held;
        ReturnSpelling {
            floor: label_spelling(chain, label),
            lowest_trust_floor: lowerable.then(|| label_spelling(chain, &Label::new(*lowest, label.audience.clone()))),
            lowest_self_floor: lowest_self.as_ref().map(|floor| label_spelling(chain, floor)),
            ranks: lowerable.then(|| {
                chain
                    .names()
                    .skip(lowest_rank)
                    .take(held - lowest_rank)
                    .map(|name| format!("\"{}\"", terminal_safe(name)))
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
        }
    }
}

fn return_instruction(
    route: &ReturnRoute,
    id: &OfferId,
    spelling: &ReturnSpelling,
    control: &str,
    description: &str,
    include_display_plan: bool,
) -> String {
    let ReturnSpelling { floor, ranks, .. } = spelling;
    let lowerable = match ranks {
        Some(ranks) => format!("`trust` (one of {ranks}, lowest first) or `audience`"),
        None => "`audience`".to_string(),
    };
    match route {
        ReturnRoute::Void => {
            let call = remedy_call(control, id, "", description, include_display_plan);
            format!(
                "  - Take no return (unbounded child; nothing crosses back; child must end with empty message):\n    {call}"
            )
        }
        ReturnRoute::Raw => {
            let call = remedy_call(
                control,
                id,
                &format!(", label: {floor}"),
                description,
                include_display_plan,
            );
            format!(
                "  - Declare return floor (lower {lowerable} only if child must read below it; return can narrow this session to floor):\n    {call}"
            )
        }
        ReturnRoute::Sanitized(name) if name.is_attest_schema() => {
            let call = remedy_call(
                control,
                id,
                ", label: {}, return_schema: {type: \"object\", ...}",
                description,
                include_display_plan,
            );
            format!(
                "  - Attest return with JSON schema and floor (`label: {{}}` keeps audience; lower `audience` only if needed; omit `trust` as `attest-schema` unbinds it; strict closed object, all properties required, bounded integers, string leaves need `enum`/`const`/`format`):\n    {call}"
            )
        }
        ReturnRoute::Sanitized(name) => {
            let call = remedy_call(
                control,
                id,
                &format!(", label: {floor}"),
                description,
                include_display_plan,
            );
            format!(
                "  - Have sanitizer {} rewrite return and declare floor (lower {lowerable} only on dimensions it does not raise):\n    {call}",
                terminal_safe(name.as_str()),
            )
        }
    }
}

fn return_description(route: &ReturnRoute) -> String {
    match route {
        ReturnRoute::Raw => "Declare the lowest label this session accepts from the subagent's return".to_string(),
        ReturnRoute::Sanitized(name) if name.is_attest_schema() => {
            "Declare the return label and the JSON schema it must satisfy".to_string()
        }
        ReturnRoute::Void => "Take no return from the subagent".to_string(),
        ReturnRoute::Sanitized(name) => format!(
            "Have sanitizer {} rewrite the subagent's return and declare the floor",
            terminal_safe(name.as_str())
        ),
    }
}

fn sanitizer_hint(registry: &Registry, sanitizer: &appa_engine::names::SanitizerName) -> Option<String> {
    registry
        .sanitizer(sanitizer)
        .and_then(|sanitizer| sanitizer.hint.as_ref())
        .map(|hint| terminal_safe(hint.as_str()))
}

fn remedy_action(plan: &ExecutableRemedyPlan, registry: &Registry, target: &str) -> String {
    let needs_approval = !plan.required.is_empty();
    if let Some(sanitizer) = plan.hop() {
        let mut action = format!(
            "Use sanitizer {} to rewrite the arguments for {}",
            terminal_safe(sanitizer.as_str()),
            terminal_safe(target),
        );
        if let Some(hint) = sanitizer_hint(registry, sanitizer) {
            action.push_str(": ");
            action.push_str(&hint);
        }
        action
    } else {
        if plan.withholds_output() {
            return if needs_approval {
                "Submit for approval, run the tool, and withhold its result".to_string()
            } else {
                "Run the tool and withhold its result".to_string()
            };
        }
        match (needs_approval, plan.narrowing(), plan.sanitizer()) {
            (needs_approval, _, Some(sanitizer)) => {
                let lead = if needs_approval {
                    "Submit for approval and use"
                } else {
                    "Use"
                };
                format!("{lead} sanitizer {}'s result", terminal_safe(sanitizer.as_str()))
            }
            (needs_approval, Some(narrowing), None) => {
                let chain = registry.trust_chain();
                match (needs_approval, SessionNarrowing::of(narrowing, chain)) {
                    (true, Some(change)) => {
                        format!("Submit this call for approval; once approved, {change} for the rest of this session")
                    }
                    (false, Some(change)) => format!("Run this call; {change} for the rest of this session"),
                    (true, None) => "Submit this call for approval".to_string(),
                    (false, None) => "Run this call".to_string(),
                }
            }
            (true, None, None) => "Submit for approval".to_string(),
            (false, None, None) => "Apply the offered remedy".to_string(),
        }
    }
}

/// Where accepting a narrowing moves this session's label, by the names the reasons use. The
/// move is permanent: labels only narrow, so a plan offering it binds more than its one call.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SessionNarrowing {
    Trust(String),
    Audience(String),
    Both { trust: String, audience: String },
}

impl SessionNarrowing {
    fn of(narrowing: &appa_engine::check::Narrowing, chain: &TrustChain) -> Option<Self> {
        let trust = (narrowing.from.trust != narrowing.to.trust).then(|| trust_feedback(narrowing.to.trust, chain));
        let audience =
            (narrowing.from.audience != narrowing.to.audience).then(|| audience_count(&narrowing.to.audience));
        match (trust, audience) {
            (Some(trust), Some(audience)) => Some(Self::Both { trust, audience }),
            (Some(trust), None) => Some(Self::Trust(trust)),
            (None, Some(audience)) => Some(Self::Audience(audience)),
            (None, None) => None,
        }
    }
}

impl std::fmt::Display for SessionNarrowing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Trust(trust) => write!(f, "this session's trust drops to {trust}"),
            Self::Audience(audience) => write!(f, "this session's audience narrows to {audience}"),
            Self::Both { trust, audience } => {
                write!(
                    f,
                    "this session's trust drops to {trust} and its audience narrows to {audience}"
                )
            }
        }
    }
}

fn remedy_description(plan: &ExecutableRemedyPlan, registry: &Registry, target: &str) -> String {
    match plan.return_step() {
        Some(route) => return_description(route),
        None => remedy_action(plan, registry, target),
    }
}

fn remedy_call(control: &str, id: &OfferId, arguments: &str, description: &str, include_display_plan: bool) -> String {
    let plan = include_display_plan
        .then(|| serde_json::to_string(description).expect("a plan description serializes"))
        .map(|plan| format!(", plan: {plan}"))
        .unwrap_or_default();
    format!("{control}(offer_id: \"{}\"{arguments}{plan})", terminal_safe(&id.0))
}

fn remedy_instruction(
    plan: &ExecutableRemedyPlan,
    id: &OfferId,
    spelling: &ReturnSpelling,
    control: &str,
    registry: &Registry,
    target: &str,
    include_display_plan: bool,
) -> String {
    let description = remedy_description(plan, registry, target);
    if let Some(route) = plan.return_step() {
        return return_instruction(route, id, spelling, control, &description, include_display_plan);
    }
    let call = remedy_call(control, id, "", &description, include_display_plan);
    // The display plan is the call's own `plan` argument, so it names the remedy. A second
    // label line would print the same text twice.
    let mut instruction = if include_display_plan {
        format!("  - {call}")
    } else {
        format!("  - {description}:\n    {call}")
    };
    // What an output sanitizer's rewrite keeps decides whether its result still serves the task.
    if plan.hop().is_none()
        && let Some(hint) = plan
            .sanitizer()
            .and_then(|sanitizer| sanitizer_hint(registry, sanitizer))
    {
        instruction.push_str("\n    The sanitizer is instructed: ");
        instruction.push_str(&hint);
    }
    let needs_approval = !plan.required.is_empty();
    if needs_approval {
        if include_display_plan {
            instruction.push_str("\n    The runtime asks the configured authority and returns its ruling.");
        } else {
            instruction.push_str(
                "\n    The confirmation card is not open yet. Make this call now; only then wait for the ruling.",
            );
        }
    }
    instruction
}

/// The authorities a plan asks, each once.
fn approvers(plan: &ExecutableRemedyPlan) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for ruling in &plan.required {
        let name = terminal_safe(ruling.authority.as_str());
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// Do two of the offered plans ask different authorities? Their lines read the same otherwise,
/// and an agent cannot tell a script that answers at once from a person.
fn offers_a_choice_of_approver(planned: &PlannedBlock, offers: &[(OfferId, PlanId)]) -> bool {
    let mut asked = planned.plans.iter().filter_map(|plan| match plan {
        RemedyPlan::Executable(plan)
            if !plan.required.is_empty() && offers.iter().any(|(_, offered)| *offered == plan.id) =>
        {
            Some(approvers(plan))
        }
        _ => None,
    });
    let first = asked.next();
    asked.any(|names| Some(&names) != first.as_ref())
}

struct RemedyRenderContext<'a> {
    registry: &'a Registry,
    target: &'a str,
    presentation: &'a EmbeddedPresentationOptions,
}

/// The lines under the block's `Continue:` heading, one remedy each.
///
/// Without a display plan, two of these shapes are a wire contract, not only prose:
///
/// ```text
///   - <action>:
///     <control>(offer_id: "<id>")
///   - Run <tool> first; it clears: <gaps>.
/// ```
///
/// The first is an executable offer that declares no return; `<action>` is one line, `<id>`
/// is the offer's lowercase hex id, and any further line of the offer is indented four
/// spaces. The second is redispatch advice, which carries no offer. A staged result quotes
/// its offers with the same call line (`stage_feedback`).
///
/// Consumers that see only this text find offers by the first shape. These are the
/// scripted models that stand in for an LLM (`integrations/kagent/tests/conftest.py`,
/// `integrations/kagent/e2e/marketplace/fixtures.py`,
/// `marketplace/plugins/claude-code/claude_model_fixture.py`,
/// `bench/saber/tests/test_runner.py`) and the plugin tests that read a denial message
/// (`integrations/amp/amppa.test.ts`, `integrations/opencode/appencode.test.ts`,
/// `integrations/opencode/foreground.test.ts`, `integrations/opencode/smoke/run.py`). The
/// scripts choose an offer by words of its `<action>`, which stay the runtime's wording and
/// are not part of this contract. The tau-bench harness reads the `Continue:` heading
/// and the second shape (`bench/taubench/src/appa_taubench/native.py`, `bench.py`), because
/// no decision carries redispatch advice as data. A host that holds the decision reads offer
/// ids from `HookDecision::DenyCall::offers` instead of this text; the Python binding passes
/// them on as `offer_ids`.
/// `the_remedy_lines_are_a_contract_that_scripted_models_parse` pins these shapes.
fn remedy_lines(
    planned: &PlannedBlock,
    offers: &[(OfferId, PlanId)],
    spelling: &ReturnSpelling,
    chain: &TrustChain,
    naming: ToolNaming,
    context: RemedyRenderContext<'_>,
) -> Vec<String> {
    // Both lines name a call this model has to make: the remedy through the runtime's own
    // control tool, the redispatch through the tool itself. Each is spelled the way this
    // deployment's harness dispatches it, not by the identity the runtime keys facts on.
    let control = control_spelling(naming, context.presentation);
    let names_approver = offers_a_choice_of_approver(planned, offers);
    planned
        .plans
        .iter()
        .filter_map(|plan| match plan {
            RemedyPlan::Executable(plan) => offers.iter().find(|(_, offered)| *offered == plan.id).map(|(id, _)| {
                let mut instruction = remedy_instruction(
                    plan,
                    id,
                    spelling,
                    &control,
                    context.registry,
                    context.target,
                    context.presentation.include_display_plan,
                );
                if names_approver && !plan.required.is_empty() {
                    instruction.push_str(&format!("\n    This one asks {}.", approvers(plan).join(" and ")));
                }
                instruction
            }),
            RemedyPlan::Redispatch(redispatch) => Some(format!(
                "  - Run {} first; it clears: {}.",
                terminal_safe(&naming.model_spelling(redispatch.tool().as_str())),
                terminal_safe(
                    &redispatch
                        .clears()
                        .iter()
                        .map(|gap| gap_text(gap, chain))
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
            )),
        })
        .collect()
}

fn display_plans(
    planned: &PlannedBlock,
    offers: &[(OfferId, PlanId)],
    reasons: &[String],
    registry: &Registry,
    target: &str,
) -> Vec<RemedyDisplayPlan> {
    planned
        .plans
        .iter()
        .filter_map(|plan| match plan {
            RemedyPlan::Executable(plan) => offers.iter().find(|(_, offered)| *offered == plan.id).map(|(id, _)| {
                let description = remedy_description(plan, registry, target);
                RemedyDisplayPlan {
                    offer_id: id.0.clone(),
                    text: if reasons.is_empty() {
                        description
                    } else {
                        format!("{description}\nWhy: {}", reasons.join("; "))
                    },
                }
            }),
            RemedyPlan::Redispatch(_) => None,
        })
        .collect()
}

/// The answer to an offer that would ask another authority about a call a person denied.
const DENIED_BY_A_PERSON: &str = "[appa] A person denied this call. The denial is final for this session, so no other \
     authority is asked and the call does not run. Tell the user that it was denied.";

/// The body of a block no action of the agent's can lift.
fn no_remedy_feedback(reasons: &[String]) -> String {
    let refusal = "Policy does not allow this call in this session, and there is no way to unblock it here.";
    if reasons.is_empty() {
        return format!(
            "{refusal} Do not retry it or try to work around it. Tell the user this action was blocked by policy, and \
             continue with any permitted work."
        );
    }
    format!(
        "{refusal}\n\nReason: {}\n\nDo not retry it or try to work around it. Tell the user this action was blocked by \
         policy, give them this reason, and continue with any permitted work.",
        reasons.join(" ")
    )
}

/// Why nothing lifts a block, for the user the agent reports to. An agent that can act on none
/// of the terms [`cause_reasons`] uses reads them as a malfunction. Each sentence is fixed: it
/// names no reader, group, mark or effect, because the model must not learn those from a block.
/// Of several gaps only one needs to be without a remedy, so a sentence rules out an approval or
/// an earlier action only where that is known.
fn plain_reasons(planned: &PlannedBlock, registry: &Registry) -> Vec<String> {
    use appa_engine::check::Gap;
    if planned.raw.is_hard() {
        return vec!["A policy rule forbids this action or its target.".to_string()];
    }
    let unanswerable = !planned.unanswerable.is_empty();
    let mut reasons = Vec::new();
    if unanswerable {
        reasons.push("The policy cannot check who may see the data, because a list of members is not set up.");
    }
    for gap in &planned.raw.requirement_gaps {
        reasons.push(match gap {
            // Without the members, nobody knows whether the readers may see it.
            Gap::Includes { .. } if unanswerable => continue,
            Gap::Includes { .. } => "This action could show data from this session to people who may not see it.",
            Gap::TrustFloor { .. } => "This session has read content that is not trusted enough for this action.",
            Gap::Attention(mark) if is_attended(mark, registry) => {
                "This action needs an approval that it does not have."
            }
            Gap::Attention(_) => "This action needs an approval that nobody can give here.",
            Gap::Prior(_) if planned.raw.requirement_gaps.len() > 1 => "Another action must come first.",
            Gap::Prior(_) => "Another action must come first, and no available tool can do it.",
            Gap::NoPrior(_) => "An earlier action in this session rules this one out.",
        });
    }
    let below_floor = matches!(
        planned.fork_advice,
        Some(ForkAdvice::Narrowing {
            standing: FloorStanding::Below { .. },
            ..
        })
    );
    if below_floor || (reasons.is_empty() && planned.raw.narrowing.is_some()) {
        reasons.push("Its result would put limits on this session that this session cannot accept.");
    }
    let mut seen = std::collections::BTreeSet::new();
    reasons.retain(|reason| seen.insert(*reason));
    reasons.into_iter().map(str::to_string).collect()
}

/// Whether some authority can give the approval that this mark asks for.
fn is_attended(mark: &appa_engine::names::MarkName, registry: &Registry) -> bool {
    registry
        .authorities()
        .iter()
        .any(|authority| authority.mandate.attends.covers(mark))
}

struct RenderedBlock {
    text: String,
    display: RemedyDisplay,
}

#[derive(Debug, Clone, Copy, Default)]
struct PriorGuidance {
    seen_narrowing: bool,
    seen_return_decl: bool,
    seen_output_sanitizer: bool,
}

/// The reasons a block's cause gives: the gaps, the unanswerable levels and the narrowing. The
/// "Why:" list opens with them, and [`crate::api::Runtime::no_remedy_reasons`] renders a recorded
/// cause with them, so the two can never disagree. Literal readers are only counted.
pub(crate) fn cause_reasons(
    gaps: &[appa_engine::check::Gap],
    unanswerable: &[ChainAudience],
    narrowing: Option<&appa_engine::check::Narrowing>,
    registry: &Registry,
) -> Vec<String> {
    let chain = registry.trust_chain();
    let mut reasons = Vec::new();
    for gap in gaps {
        reasons.push(terminal_safe(&gap_text(gap, chain)));
    }
    // Name the cause an operator can fix: a level with no membership source in this session.
    reasons.extend(unanswerable.iter().map(|level| unconfigured_audience(*level)));
    let public_expansion_required = gaps.iter().any(|gap| {
        matches!(
            gap,
            appa_engine::check::Gap::Includes {
                recipients: DeclaredAudience::Public
            }
        )
    });
    let fresh_review_available = gaps.iter().any(|gap| match gap {
        appa_engine::check::Gap::Attention(mark) => is_attended(mark, registry),
        _ => false,
    });
    let public_expansion_reviewable = registry.authorities().iter().any(|authority| {
        matches!(
            authority.mandate.reader_ceiling.as_ref(),
            Some(DeclaredAudience::Public)
        )
    });
    if public_expansion_required && fresh_review_available && !public_expansion_reviewable {
        reasons.push(
            "Fresh review is configured for this call, but no authority can review the required expansion to the public audience."
                .to_string(),
        );
    }
    if let Some(narrowing) = narrowing {
        reasons.extend(narrowing_feedback(narrowing, chain));
    }
    reasons
}

#[allow(clippy::too_many_arguments)]
fn block_feedback(
    planned: &PlannedBlock,
    offers: &[(OfferId, PlanId)],
    registry: &Registry,
    bounds: &ReturnBounds,
    naming: ToolNaming,
    target: &str,
    spawn: Option<appa_engine::transition::SpawnKind>,
    presentation: &EmbeddedPresentationOptions,
    prior: PriorGuidance,
) -> RenderedBlock {
    let chain = registry.trust_chain();
    // A redispatch needs no offer. Delegation can isolate a narrowing, but a child
    // inherits the same label and cannot clear requirement gaps by being a child.
    let spelling = ReturnSpelling::of(chain, bounds);
    let target = naming.model_spelling(target);
    let target = target.as_str();
    let remedies = remedy_lines(
        planned,
        offers,
        &spelling,
        chain,
        naming,
        RemedyRenderContext {
            registry,
            target,
            presentation,
        },
    );
    let delegation_available = presentation.supports_delegation
        && matches!(planned.fork_advice, Some(ForkAdvice::Narrowing { .. }))
        && planned.raw.requirement_gaps.is_empty();
    let no_continuation = remedies.is_empty() && !delegation_available;
    let mut reasons = cause_reasons(
        &planned.raw.requirement_gaps,
        &planned.unanswerable,
        planned.raw.narrowing.as_ref(),
        registry,
    );
    if !remedies.is_empty()
        && let Some(impact) = &planned.narrowing_impact
    {
        // A policy can restrict dozens of tools at once; the first few say what kind of work stops.
        const NAMED: usize = 5;
        let spell = |tools: &[ToolName]| {
            let mut named = tools
                .iter()
                .take(NAMED)
                .map(|tool| format!("`{}`", terminal_safe(&naming.model_spelling(tool.as_str()))))
                .collect::<Vec<_>>()
                .join(", ");
            if tools.len() > NAMED {
                named.push_str(&format!(" and {} more", tools.len() - NAMED));
            }
            named
        };
        if !impact.blocked.is_empty() {
            reasons.push(format!("Accepting blocks these tools: {}.", spell(&impact.blocked)));
        }
        if !impact.sign_off.is_empty() {
            reasons.push(format!("Accepting requires sign-off for: {}.", spell(&impact.sign_off)));
        }
        if !impact.recipient_checked.is_empty() {
            let tools = spell(&impact.recipient_checked);
            reasons.push(format!("{tools}: recipients outside readers fail after accepting."));
        }
        if !impact.per_call.is_empty() {
            reasons.push("Per-call tools (e.g. shell) may also need sign-off.".to_string());
        }
        for level in &impact.unanswerable {
            reasons.push(format!(
                "Accepting is one-way: no membership source answers the built-in audience {level} in this \
                 session, so after accepting, calls whose recipient check needs the members of {level} are blocked."
            ));
        }
    }
    let has_return_decl = planned.plans.iter().any(|plan| match plan {
        RemedyPlan::Executable(plan) => plan.return_step().is_some(),
        RemedyPlan::Redispatch(_) => false,
    });
    if has_return_decl {
        let mut reason = "Subagent return not yet declared; declare it first, then retry this call.".to_string();
        // Steer toward declaring ahead, so the next spawn meets no block for it. A fan-out spawn
        // declares at its block.
        if spawn == Some(appa_engine::transition::SpawnKind::Single) {
            let control = control_spelling(naming, presentation);
            reason.push_str(&format!(
                " Next time, declare right before the subagent call: {control}(label: {}) for this session's label, \
                 or {control}(no_return: true) for no return",
                spelling.floor,
            ));
            let lower = [
                spelling
                    .lowest_trust_floor
                    .as_ref()
                    .map(|lowest| format!("{control}(label: {lowest}) if it lowers trust")),
                spelling
                    .lowest_self_floor
                    .as_ref()
                    .map(|lowest| format!("{control}(label: {lowest}) if it reads private or internal data")),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
            if !lower.is_empty() {
                reason.push_str(&format!(" ({})", lower.join("; ")));
            }
            reason.push('.');
        }
        reasons.push(reason);
    }

    // Name the call the way the model spelled it, never its arguments.
    let mut lines = Vec::new();
    if no_continuation {
        // An empty plan list proves no action of the agent's lifts the block.
        reasons = plain_reasons(planned, registry);
        lines.push(format!("[appa] Blocked: {} cannot run.", terminal_safe(target)));
        lines.push(String::new());
        lines.push(no_remedy_feedback(&reasons));
    } else {
        lines.push(format!("[appa] Blocked: {} cannot run yet.", terminal_safe(target)));
        lines.push(String::new());
        lines.push("Why:".to_string());
        lines.extend(reasons.iter().map(|reason| format!("  - {reason}")));
    }

    if !remedies.is_empty() {
        lines.push(String::new());
        lines.push("Continue:".to_string());
        lines.extend(remedies);
        if has_return_decl && !prior.seen_return_decl {
            lines.push("  Each declaration covers one subagent call (fan-out calls declare separately).".to_string());
        }
        if !prior.seen_output_sanitizer
            && matches!(
                planned.fork_advice,
                Some(ForkAdvice::Narrowing {
                    standing: FloorStanding::Unbound | FloorStanding::Within,
                    preserving_output: true,
                    ..
                })
            )
        {
            lines.push(
                "  An output sanitizer above can admit this result without changing this session's label (you receive its rewrite)."
                    .to_string(),
            );
        }
    }
    let plans = display_plans(planned, offers, &reasons, registry, target);
    let display = RemedyDisplay { reasons, plans };
    if !no_continuation
        && presentation.supports_delegation
        && let Some(advice) = &planned.fork_advice
    {
        let is_below_floor = matches!(
            advice,
            ForkAdvice::Narrowing {
                standing: FloorStanding::Below { .. },
                ..
            }
        );
        if is_below_floor || !prior.seen_narrowing {
            let remedies_required = !planned.raw.requirement_gaps.is_empty();
            let sanitizer_offered = output_sanitizer_offered(planned, offers);
            lines.push(String::new());
            lines.push(fork_heading(advice).to_string());
            lines.push(format!(
                "  {}",
                fork_advice_text(advice, chain, remedies_required, sanitizer_offered).replace('\n', "\n  ")
            ));
        }
    }
    if let Some(yell) = &presentation.yell_tool {
        lines.push(String::new());
        lines.push("Report:".to_string());
        lines.push(format!("  {}", report_text(yell)));
    }
    RenderedBlock {
        text: lines.join("\n"),
        display,
    }
}

/// Points the model at the host's reporting tool. A block reaches the model before it asks
/// the person again, so this is where it learns that a plan which makes no sense, a run of
/// blocks, or a person tired of approving is worth reporting instead of retrying.
fn report_text(yell: &str) -> String {
    format!(
        "If a plan makes no sense, you keep getting blocked, the user keeps being asked to approve similar \
         calls, or the user is frustrated, call {}.",
        terminal_safe(yell)
    )
}

fn fork_heading(advice: &ForkAdvice) -> &'static str {
    match advice {
        ForkAdvice::SameLabel => "Alternative:",
        ForkAdvice::Narrowing {
            standing: FloorStanding::Unbound,
            ..
        } => "Keep this session unchanged:",
        ForkAdvice::Narrowing {
            standing: FloorStanding::Within,
            ..
        } => "Delegation:",
        ForkAdvice::Narrowing {
            standing: FloorStanding::Below { .. },
            ..
        } => "Refused by the parent's declaration:",
    }
}

/// Does this block offer an executable plan that admits the result through an output sanitizer?
fn output_sanitizer_offered(planned: &PlannedBlock, offers: &[(OfferId, PlanId)]) -> bool {
    planned
        .plans
        .iter()
        .filter_map(RemedyPlan::executable)
        .filter(|plan| offers.iter().any(|(_, offered)| *offered == plan.id))
        .any(|plan| matches!(plan.output_remedy(), Some(OutputRemedy::Sanitize(_))))
}

/// Guidance text for delegating blocked work to a subagent.
fn fork_advice_text(
    advice: &ForkAdvice,
    chain: &TrustChain,
    remedies_required: bool,
    sanitizer_offered: bool,
) -> String {
    let ForkAdvice::Narrowing {
        standing,
        sanitized_return,
        ..
    } = advice
    else {
        return "If a child-session or subagent tool is available, handle the work there if isolation is \
                useful.\nA child inherits the same session label, so delegation does not clear these requirements."
            .to_string();
    };
    let delegated = if remedies_required {
        "this call, its required remedies, and dependent work"
    } else {
        "this call and dependent work"
    };
    let raw_refused = if sanitizer_offered {
        "The parent does not allow this session to admit the raw result (an output sanitizer under Continue is still allowed)."
    } else {
        "The parent does not allow this session to admit the raw result."
    };
    match (standing, sanitized_return) {
        (FloorStanding::Unbound, true) => format!(
            "Delegate {delegated} to a child/subagent. Take no return (unbounded; nothing crosses back), or declare a \
             floor + return sanitizer covering the narrowed dimensions."
        ),
        (FloorStanding::Unbound, false) => format!(
            "Delegate {delegated} to a child/subagent with no return (unbounded; nothing crosses back — a raw return \
             under a floor applies the narrowing here too)."
        ),
        (FloorStanding::Within, true) => format!(
            "This subagent's floor allows this change: accept it here, or delegate {delegated} to a further subagent \
             with a return sanitizer."
        ),
        (FloorStanding::Within, false) => {
            "This subagent's floor allows this change: accept it here (delegating gains nothing). End with an empty \
             message if no return is needed."
                .to_string()
        }
        (FloorStanding::Below { redeclare }, true) => {
            let mut text = format!(
                "{raw_refused} Without an output sanitizer, delegate {delegated} to a subagent with a return \
                 sanitizer or no return."
            );
            if let Some(label) = redeclare.as_ref().and_then(|label| exact_label_spelling(chain, label)) {
                text.push_str(&format!(" Or tell the parent to re-declare with label {label}."));
            }
            text
        }
        (FloorStanding::Below { redeclare }, false) => {
            let ask = match redeclare.as_ref().and_then(|label| exact_label_spelling(chain, label)) {
                Some(label) => format!("tell the parent to re-declare with label {label}, or no return"),
                None => "tell the parent it needs a lower floor or no return".to_string(),
            };
            format!("{raw_refused} If no answer is needed, delegate to a subagent with no return, or {ask}.")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::TrustChain;

    #[test]
    fn of_identical_siblings_only_as_many_are_released_as_dispatches_opened() {
        assert_eq!(super::unreleased(&["a", "a", "b", "a"], &["a", "b"]), vec![1, 3]);
        assert_eq!(super::unreleased(&["a", "a"], &[]), vec![0, 1]);
        assert!(super::unreleased(&["a", "a"], &["a", "a"]).is_empty());
    }

    use super::{
        AnnotationNeed, BARE_CONTROL_TOOL, EngineEvent, EngineRefusal, EngineView, ExternalEvidence, ExternalRequest,
        Next, NoAnswer, OfferId, OfferNonce, Presentation, PriorGuidance, ProposedCall, Resolution, RetryHint,
        ReturnBounds, RuntimeEngine, SanitizerSubject, TrajectoryId, audience_wire, block_feedback, remedy_instruction,
        remedy_lines, terminal_safe, unobtained,
    };
    use crate::api::{EmbeddedPresentationOptions, ToolNaming, ToolOutcome};
    use crate::consult::{AnnotationAnswer, AnswerDelta, HistoryEntry, SanitizerPoint, ToolNameAuthor};
    use appa_engine::check::{Gap, RawBlock};
    use appa_engine::contract::AnnotationContext;
    use appa_engine::contract::{AudienceRequirement, DeltaAudience, HistoryRequirement, RecipientSpec};
    use appa_engine::fact::{EffectKind, EffectSet};
    use appa_engine::label::{Audience, DeclaredAudience, ReaderId, Trust};
    use appa_engine::names::{AnnotatorName, MarkName, SanitizerName};
    use appa_engine::plan::{ExecutableRemedyPlan, PlanId, PlannedBlock, RemedyPlan, RemedyStep};
    use appa_engine::value::{RawResultDigest, ToolName, ValueBody};

    #[test]
    fn a_round_that_misses_a_fact_only_a_repair_obtains_is_retried_after_repair() {
        use crate::events::NoAnswerClass;
        let failed = |reasons: &[NoAnswerClass]| {
            let failed: Vec<NoAnswer> = reasons.iter().map(|reason| NoAnswer::of("slack", *reason)).collect();
            unobtained(&failed).map(|fact| fact.retry())
        };
        let unavailable = NoAnswerClass::NonSuccess { status: 503 };
        for (reasons, retry) in [
            (vec![unavailable], Some(RetryHint::Later)),
            (vec![NoAnswerClass::Timeout, unavailable], Some(RetryHint::Later)),
            (vec![NoAnswerClass::NonSuccess { status: 429 }], Some(RetryHint::Later)),
            (
                vec![NoAnswerClass::NonSuccess { status: 404 }],
                Some(RetryHint::AfterRepair),
            ),
            (
                vec![NoAnswerClass::NonSuccess { status: 7 }],
                Some(RetryHint::AfterRepair),
            ),
            (
                vec![unavailable, NoAnswerClass::Malformed],
                Some(RetryHint::AfterRepair),
            ),
            (
                vec![NoAnswerClass::Unregistered, unavailable],
                Some(RetryHint::AfterRepair),
            ),
            (vec![], None),
        ] {
            assert_eq!(failed(&reasons), retry, "{reasons:?}");
        }
        // The refusal names the source whose failure set the hint.
        let failed = [
            NoAnswer::of("slack", unavailable),
            NoAnswer::of("hr", NoAnswerClass::Unregistered),
            NoAnswer::of("mail", NoAnswerClass::Timeout),
        ];
        assert_eq!(
            unobtained(&failed),
            Some(crate::events::Unobtained::AudienceSource {
                name: "hr".to_string(),
                class: NoAnswerClass::Unregistered,
            })
        );
    }

    #[test]
    fn unchecked_call_renders_typed_refusal_hints_and_arguments() {
        use super::unchecked_call;
        use crate::events::{NoAnswerClass, Unobtained};

        let revise = Unobtained::Annotator {
            name: "file-tracker".to_string(),
            class: NoAnswerClass::Refused {
                retry: RetryHint::Revise,
            },
        };
        assert_eq!(revise.retry(), RetryHint::Revise);
        assert_eq!(
            unchecked_call(&revise, &["network_hosts".to_string()]),
            "[appa] this call was not checked: annotator file-tracker gave no answer (refused retry=revise). \
             Declare or fix network_hosts, then make the call again."
        );
        assert_eq!(
            unchecked_call(&revise, &[]),
            "[appa] this call was not checked: annotator file-tracker gave no answer (refused retry=revise). \
             Revise the call's arguments, then make the call again."
        );

        let later = Unobtained::Annotator {
            name: "file-tracker".to_string(),
            class: NoAnswerClass::Refused {
                retry: RetryHint::Later,
            },
        };
        assert_eq!(later.retry(), RetryHint::Later);
        assert_eq!(
            unchecked_call(&later, &[]),
            "[appa] this call was not checked: annotator file-tracker gave no answer (refused retry=later). \
             This can be temporary: make the same call again later."
        );

        let repair = Unobtained::Annotator {
            name: "file-tracker".to_string(),
            class: NoAnswerClass::Refused {
                retry: RetryHint::AfterRepair,
            },
        };
        assert_eq!(repair.retry(), RetryHint::AfterRepair);
        assert_eq!(
            unchecked_call(&repair, &[]),
            "[appa] this call was not checked: annotator file-tracker gave no answer (refused retry=after_repair). \
             The deployment needs fixing, and making the call again will not help until it is fixed."
        );

        // An audience source's other failures read as temporary. This one is not.
        let nobody = Unobtained::AudienceSource {
            name: "tickets".to_string(),
            class: NoAnswerClass::NoPrincipal,
        };
        assert_eq!(nobody.retry(), RetryHint::AfterRepair);
        assert_eq!(
            unchecked_call(&nobody, &[]),
            "[appa] this call was not checked: audience source tickets acts for a person, and this session names none. \
             The deployment needs fixing, and making the call again will not help until it is fixed."
        );
        let unsupplied = Unobtained::AudienceSource {
            name: "tickets".to_string(),
            class: NoAnswerClass::PrincipalCredentialMissing,
        };
        assert_eq!(
            unchecked_call(&unsupplied, &[]),
            "[appa] this call was not checked: audience source tickets asks with the credential of the person this \
             session acts for, and this person has not supplied one. Tell them to connect their own account for it. \
             Making the call again will not help until they do."
        );
    }

    #[test]
    fn a_parent_floor_points_at_an_output_sanitizer_only_when_one_is_offered() {
        use appa_engine::check::Narrowing;
        use appa_engine::label::Label;

        let below = |steps: Vec<RemedyStep>| PlannedBlock {
            unanswerable: Vec::new(),
            raw: RawBlock {
                requirement_gaps: vec![],
                narrowing: Some(Narrowing {
                    from: Label::new(Trust::new(2), Audience::public()),
                    to: Label::new(Trust::new(2), restricted(&["alice"])),
                }),
            },
            plans: vec![RemedyPlan::Executable(ExecutableRemedyPlan {
                id: PlanId::new(1),
                steps,
                required: vec![],
            })],
            fork_advice: Some(super::ForkAdvice::Narrowing {
                standing: super::FloorStanding::Below { redeclare: None },
                sanitized_return: false,
                preserving_output: false,
            }),
            narrowing_impact: None,
        };
        let offers = [(OfferId("0123456789abcdef".to_string()), PlanId::new(1))];
        let sanitized = below(vec![RemedyStep::Sanitize(SanitizerName::new("strip"))]);
        let withheld = below(vec![RemedyStep::Withhold]);

        assert!(super::output_sanitizer_offered(&sanitized, &offers));
        assert!(
            !super::output_sanitizer_offered(&sanitized, &[]),
            "an unoffered plan is not under Continue"
        );
        assert!(!super::output_sanitizer_offered(&withheld, &offers));
        let policy = appa_policy::Config::from_toml_str("version = 2").expect("the policy compiles");
        let chain = policy.engine().registry().trust_chain();
        for sanitized_return in [false, true] {
            let advice = super::ForkAdvice::Narrowing {
                standing: super::FloorStanding::Below { redeclare: None },
                sanitized_return,
                preserving_output: false,
            };
            assert_ne!(
                super::fork_advice_text(&advice, chain, false, true),
                super::fork_advice_text(&advice, chain, false, false)
            );
        }

        let advice_in = |block: &PlannedBlock, sanitizer_offered: bool| {
            let advice = block.fork_advice.clone().expect("the block advises a fork");
            assert_eq!(super::fork_heading(&advice), "Refused by the parent's declaration:");
            let text = block_feedback(
                block,
                &offers,
                policy.engine().registry(),
                &ReturnBounds {
                    label: Label::top(),
                    lowest: Trust::new(0),
                    lowest_self: None,
                },
                ToolNaming::AsAuthored,
                "read",
                None,
                &EmbeddedPresentationOptions::default(),
                PriorGuidance::default(),
            )
            .text;
            let advice = super::fork_advice_text(&advice, chain, false, sanitizer_offered);
            text.contains(&format!("  {}", advice.replace('\n', "\n  ")))
        };
        for (block, offered) in [(&sanitized, true), (&withheld, false)] {
            assert!(advice_in(block, offered), "the block carries its own fork advice");
            assert!(!advice_in(block, !offered), "the block carries no other fork advice");
        }
    }

    #[test]
    fn only_a_stale_call_offer_is_superseded() {
        use crate::api::OfferStanding;
        use appa_engine::basis::SubjectKey;
        use appa_engine::transition::{OfferConsult, ProposalBatchId};
        use appa_engine::value::{ChildReturnId, DispatchId, OfferId as EngineOfferId};

        let policy = appa_policy::Config::from_toml_str(
            r#"
                version = 2
                [[tool]]
                name = "fetch"
                delta = {}
            "#,
        )
        .expect("the policy compiles");
        let engine = RuntimeEngine::from_policy(&policy, ToolNaming::AsAuthored, Default::default());
        let call = engine
            .engine
            .resolve_call(ToolName::new("fetch"), b"{}")
            .expect("the call resolves");
        let trajectory = TrajectoryId::new("root");
        let stale = |subject| super::offer_standing_of(OfferConsult::Stale { subject });
        assert_eq!(
            stale(SubjectKey::Call {
                trajectory: trajectory.clone(),
                batch: ProposalBatchId::new("batch"),
                position: 0,
            }),
            OfferStanding::Stale
        );
        assert_eq!(
            stale(SubjectKey::ConfinedResult(DispatchId::new(
                trajectory.clone(),
                call.digest(),
                1
            ))),
            OfferStanding::StaleResult,
            "its call has already run"
        );
        for subject in [
            SubjectKey::Return(ChildReturnId::new(trajectory.clone(), 1)),
            SubjectKey::Approval(EngineOfferId::from_hex(&"07".repeat(32)).expect("a 32-byte hex id parses")),
        ] {
            assert_eq!(
                stale(subject.clone()),
                OfferStanding::Ended,
                "{subject:?} leaves nothing to propose again"
            );
        }
    }

    #[test]
    fn a_label_preserving_output_offer_is_noted_under_continue_only_where_the_raw_change_is_allowed() {
        use super::FloorStanding::{Below, Unbound, Within};
        use appa_engine::check::Narrowing;
        use appa_engine::label::Label;

        let narrowing = Narrowing {
            from: Label::new(Trust::new(2), Audience::public()),
            to: Label::new(Trust::new(2), restricted(&["alice"])),
        };
        let policy = appa_policy::Config::from_toml_str("version = 2").expect("the policy compiles");
        let note = "An output sanitizer above can admit this result without changing this session's label";
        for (standing, noted) in [(Unbound, true), (Within, true), (Below { redeclare: None }, false)] {
            for preserving_output in [false, true] {
                // The note serves a model that cannot delegate as much as one that can.
                for supports_delegation in [false, true] {
                    let planned = PlannedBlock {
                        unanswerable: Vec::new(),
                        raw: RawBlock {
                            requirement_gaps: vec![],
                            narrowing: Some(narrowing.clone()),
                        },
                        plans: vec![RemedyPlan::Executable(ExecutableRemedyPlan {
                            id: PlanId::new(1),
                            steps: vec![RemedyStep::Sanitize(SanitizerName::new("strip"))],
                            required: vec![],
                        })],
                        fork_advice: Some(super::ForkAdvice::Narrowing {
                            standing: standing.clone(),
                            sanitized_return: false,
                            preserving_output,
                        }),
                        narrowing_impact: None,
                    };
                    let text = block_feedback(
                        &planned,
                        &[(OfferId("0123456789abcdef".to_string()), PlanId::new(1))],
                        policy.engine().registry(),
                        &ReturnBounds {
                            label: Label::top(),
                            lowest: Trust::new(0),
                            lowest_self: None,
                        },
                        ToolNaming::AsAuthored,
                        "read",
                        None,
                        &EmbeddedPresentationOptions {
                            supports_delegation,
                            ..EmbeddedPresentationOptions::default()
                        },
                        PriorGuidance::default(),
                    )
                    .text;
                    assert_eq!(
                        text.contains(note),
                        noted && preserving_output,
                        "{standing:?}, preserving {preserving_output}, delegation {supports_delegation}: {text}"
                    );
                    assert_eq!(text.contains("subagent"), supports_delegation, "{text}");
                }
            }
        }
    }

    #[test]
    fn subsequent_blocks_in_a_trajectory_omit_repeated_static_guidance() {
        use super::FloorStanding;
        use appa_engine::check::Narrowing;
        use appa_engine::label::Label;

        let narrowing = Narrowing {
            from: Label::new(Trust::new(2), Audience::public()),
            to: Label::new(Trust::new(2), restricted(&["alice"])),
        };
        let planned = PlannedBlock {
            unanswerable: Vec::new(),
            raw: RawBlock {
                requirement_gaps: vec![],
                narrowing: Some(narrowing.clone()),
            },
            plans: vec![
                RemedyPlan::Executable(ExecutableRemedyPlan {
                    id: PlanId::new(1),
                    steps: vec![RemedyStep::Accept(narrowing)],
                    required: vec![],
                }),
                RemedyPlan::Executable(ExecutableRemedyPlan {
                    id: PlanId::new(2),
                    steps: vec![RemedyStep::Sanitize(SanitizerName::new("strip"))],
                    required: vec![],
                }),
            ],
            fork_advice: Some(super::ForkAdvice::Narrowing {
                standing: FloorStanding::Unbound,
                sanitized_return: true,
                preserving_output: true,
            }),
            narrowing_impact: None,
        };
        let policy = appa_policy::Config::from_toml_str("version = 2").expect("the policy compiles");
        let offers = [
            (OfferId("0123456789abcdef".to_string()), PlanId::new(1)),
            (OfferId("fedcba9876543210".to_string()), PlanId::new(2)),
        ];
        let bounds = ReturnBounds {
            label: Label::top(),
            lowest: Trust::new(0),
            lowest_self: None,
        };
        let first = block_feedback(
            &planned,
            &offers,
            policy.engine().registry(),
            &bounds,
            ToolNaming::AsAuthored,
            "read",
            None,
            &EmbeddedPresentationOptions::default(),
            PriorGuidance::default(),
        )
        .text;
        let repeat = block_feedback(
            &planned,
            &offers,
            policy.engine().registry(),
            &bounds,
            ToolNaming::AsAuthored,
            "read",
            None,
            &EmbeddedPresentationOptions::default(),
            PriorGuidance {
                seen_narrowing: true,
                seen_return_decl: true,
                seen_output_sanitizer: true,
            },
        )
        .text;
        assert!(first.contains("Keep this session unchanged:"), "{first}");
        assert!(first.contains("An output sanitizer above"), "{first}");
        assert!(!repeat.contains("Keep this session unchanged:"), "{repeat}");
        assert!(!repeat.contains("An output sanitizer above"), "{repeat}");
        assert!(
            repeat.contains("0123456789abcdef") && repeat.contains("fedcba9876543210"),
            "{repeat}"
        );
    }

    #[test]
    fn a_sanitizer_consult_names_its_point_and_the_tool_the_value_belongs_to() {
        let policy = appa_policy::Config::from_toml_str(
            r#"
                version = 2
                [deployment]
                context_control = true
                [[tool]]
                name = "fetch"
                parameters = { type = "object", properties = { url = { type = "string" } }, required = ["url"] }
                delta = {}
                [[sanitizer]]
                name = "scrub"
                on = ["tool_input", "tool_output"]
                permits = { audience = { from = ["hr"], to = ["public"] } }
            "#,
        )
        .expect("the sanitizer policy compiles");
        let engine = RuntimeEngine::from_policy(&policy, ToolNaming::AsAuthored, Default::default());
        let scrub = appa_engine::names::SanitizerName::new("scrub");
        let request = |subject: SanitizerSubject<'_>| match engine
            .sanitizer_request(&scrub, RawResultDigest::of(b"raw"), ValueBody::new("raw"), subject)
            .expect("inline sanitizer request")
        {
            ExternalRequest::Sanitizer {
                declaration, artifact, ..
            } => (declaration, artifact),
            other => panic!("a sanitizer request, got {other:?}"),
        };

        let call = engine
            .engine
            .resolve_call(ToolName::new("fetch"), br#"{"url":"https://example.test"}"#)
            .expect("the call resolves");
        let (declaration, artifact) = request(SanitizerSubject::Input { call: &call });
        assert_eq!(declaration.on, SanitizerPoint::ToolInput);
        assert_eq!(artifact.tool.as_deref(), Some("fetch"));
        assert_eq!(artifact.body, "raw");
        assert_eq!(artifact.arguments, None, "the arguments of a rewrite are its body");
        let parameters = declaration.parameters.expect("a rewrite carries the contract's schema");
        assert_eq!(parameters["required"], serde_json::json!(["url"]));

        let (declaration, artifact) = request(SanitizerSubject::result_of(Some(&call)));
        assert_eq!(declaration.on, SanitizerPoint::ToolOutput);
        assert_eq!(artifact.tool.as_deref(), Some("fetch"));
        assert_eq!(
            artifact.arguments,
            Some(serde_json::json!({"url": "https://example.test"})),
            "a result names the call it answers"
        );
        assert_eq!(declaration.parameters, None, "a result's schema is nobody's to satisfy");

        let (declaration, artifact) = request(SanitizerSubject::result_of(None));
        assert_eq!(declaration.on, SanitizerPoint::ToolOutput);
        assert_eq!(
            (artifact.tool, artifact.arguments),
            (None, None),
            "a child return originates from no tool"
        );
    }

    fn opened_view(engine: &RuntimeEngine, trajectory: &TrajectoryId) -> EngineView {
        let opening = engine.root_opening(trajectory, b"policy", None, Default::default());
        engine.viewed(opening, trajectory, 1).expect("the opening validates")
    }

    #[test]
    fn a_recorded_held_read_survives_call_delivery_replay() {
        let policy = appa_policy::Config::from_toml_str(
            r#"
            version = 2
            [[tool]]
            name = "read"
            parameters = { type = "object", properties = { path = { type = "string" } }, required = ["path"] }
            delta = {}
        "#,
        )
        .expect("the read policy compiles");
        let engine = RuntimeEngine::from_policy(&policy, ToolNaming::AsAuthored, Default::default())
            .at(&appa_engine::profile::DeploymentName::new("default"), 1);
        let trajectory = TrajectoryId::new("file-delivery-retry");
        let mut facts = engine.root_opening(&trajectory, b"policy", None, Default::default());
        let view = engine.viewed(facts.clone(), &trajectory, 1).unwrap();
        let id = super::ProposalBatchId::new("recorded-file-call");
        let bytes = br#"{"path":"fixture.txt"}"#;
        let original = engine
            .engine
            .handle(
                &view,
                super::CoreEvent::Proposals(super::ProposalBatch {
                    occurrence: None,
                    id: id.clone(),
                    trajectory: trajectory.clone(),
                    provider_results: vec![],
                    proposals: vec![super::CoreProposedCall {
                        tool: ToolName::new("read"),
                        arguments: bytes.to_vec(),
                        annotation: None,
                    }],
                    spawn: None,
                    offer_nonce: super::engine_nonce(&OfferNonce([1; 32])),
                    evidence: vec![super::Evidence::Held {
                        position: 0,
                        message: appa_engine::value::HeldMessage {
                            id: "v1".into(),
                            digest: "content".into(),
                            label: appa_engine::label::Label::top(),
                        },
                    }],
                    audience: Default::default(),
                }),
            )
            .expect("the pinned file call is decided");
        let super::FollowUp::Proposals { released, .. } = original.follow_up else {
            unreachable!()
        };
        assert_eq!(released.len(), 1);
        facts.extend_from_slice(original.append.as_ref().unwrap().facts());
        let view = engine.viewed(facts, &trajectory, 2).unwrap();
        let call = ProposedCall {
            tool: "read".into(),
            arguments: serde_json::value::RawValue::from_string(String::from_utf8(bytes.to_vec()).unwrap()).unwrap(),
            cwd: None,
        };
        let presentation = EmbeddedPresentationOptions::default();
        let replay = super::ReplayProposal {
            batch: id.clone(),
            position: 0,
            dispatch: Some(released[0].dispatch.clone()),
        };
        let replayed = engine
            .replay_response(
                &view,
                &trajectory,
                &call,
                &replay,
                None,
                &OfferNonce([2; 32]),
                &presentation,
            )
            .expect("the original basis is carried into the repeat");
        assert!(replayed.append.is_none());
        let Next::ModelResponse { invocations, .. } = replayed.then else {
            unreachable!()
        };
        assert_eq!(invocations[0].dispatch, released[0].dispatch);
        let changed = ProposedCall {
            arguments: serde_json::value::RawValue::from_string(r#"{"path":"other.txt"}"#.into()).unwrap(),
            ..call
        };
        assert!(
            engine
                .replay_response(
                    &view,
                    &trajectory,
                    &changed,
                    &replay,
                    None,
                    &OfferNonce([3; 32]),
                    &presentation
                )
                .is_err()
        );
    }

    /// The annotated-tool policy: one Annotator producing `lookup`'s semantics per call, and
    /// one authority able to clear the mark a produced annotation may require.
    fn annotator_policy() -> appa_policy::Config {
        appa_policy::Config::from_toml_str(
            r#"
                version = 2
                [[annotator]]
                name = "classifier"
                [[tool]]
                name = "lookup"
                description = "Looks one record up."
                annotator = "classifier"
                [[authority]]
                name = "reviewer"
                [authority.permits]
                attention = ["privacy-review"]
            "#,
        )
        .expect("the annotated-tool policy compiles")
    }

    fn annotator_engine(policy: &appa_policy::Config) -> RuntimeEngine {
        RuntimeEngine::from_policy(policy, ToolNaming::AsAuthored, Default::default())
            .at(&appa_engine::profile::DeploymentName::new("default"), 1)
    }

    #[test]
    fn a_recorded_annotation_answers_the_re_proposal_without_a_consult() {
        // The reviewer can clear the mark the produced annotation requires, so the annotated
        // call blocks with an offer that stands for the re-proposal.
        let policy = annotator_policy();
        let engine = annotator_engine(&policy);
        let trajectory = TrajectoryId("t".to_string());
        let opening = engine.root_opening(&trajectory, b"policy", None, Default::default());
        let view = engine
            .engine
            .view(&trajectory, opening.clone(), 1)
            .expect("the opening validates");
        let call = ProposedCall {
            tool: "lookup".to_string(),
            arguments: serde_json::value::RawValue::from_string(r#"{"id": 7}"#.to_string()).expect("valid JSON"),
            cwd: None,
        };
        let propose = |view: &EngineView, evidence: Vec<ExternalEvidence>| {
            engine
                .handle(
                    view,
                    &trajectory,
                    EngineEvent::ModelResponse {
                        occurrence: None,
                        call: call.clone(),
                        evidence,
                        entropy: OfferNonce([7u8; 32]),
                        spawn: None,
                        replay: None,
                    },
                    &EmbeddedPresentationOptions::default(),
                )
                .expect("the proposal is handled")
        };

        let first = propose(&view, Vec::new());
        let asked = match &first.then {
            Next::ResolveExternal(requests) => match requests.as_slice() {
                [ExternalRequest::Annotation { annotator, call, .. }] => {
                    assert_eq!(annotator, "classifier");
                    *call
                }
                other => panic!("the first proposal consults the annotator once, not {other:?}"),
            },
            other => panic!("an unannotated call must consult, not {other:?}"),
        };
        assert!(
            first.append.is_none(),
            "nothing is decided before the annotator answers"
        );

        let answer = AnnotationAnswer {
            evidence: None,
            delta: AnswerDelta {
                trust: Some("trusted".to_string()),
                audience: Some(DeclaredAudience::Public),
            }
            .into(),
            forwards: AnswerDelta::default(),
            required_trust: None,
            required_audience: None,
            history: Vec::new(),
            attention: vec!["privacy-review".to_string()],
            emits: Vec::new(),
        };
        let decided = propose(
            &view,
            vec![ExternalEvidence::Annotation {
                annotator: "classifier".to_string(),
                call: asked,
                answer,
                context: AnnotationContext::default(),
            }],
        );
        let recorded = decided.append.expect("the answered proposal is decided and recorded");
        let log = [opening, recorded].concat();
        let view = engine
            .engine
            .view(&trajectory, log, 2)
            .expect("the decided log validates");

        let again = propose(&view, Vec::new());
        assert!(
            !matches!(again.then, Next::ResolveExternal(_)),
            "the offer the annotated call was blocked with stands, so its pin answers the re-proposal"
        );
        let views = view.views(&trajectory).expect("the root is opened");
        let resolved = engine
            .engine
            .resolve_call(ToolName::new("lookup"), br#"{"id": 7}"#)
            .expect("the call resolves");
        let declaration = engine
            .engine
            .registry()
            .declaration(&resolved)
            .expect("the call names its declaration");
        let pin = engine
            .annotation_for(&views, declaration, &resolved, None, &[])
            .expect("the recorded annotation pins without evidence");
        assert_eq!(pin.produced().requires.attention, vec![MarkName::new("privacy-review")]);

        // Evidence for a call the trajectory already annotated is not a second answer: the
        // record outranks it, so the trajectory never pins two answers for one subject.
        let contradicting = ExternalEvidence::Annotation {
            annotator: "classifier".to_string(),
            call: asked,
            answer: AnnotationAnswer {
                evidence: None,
                delta: AnswerDelta {
                    trust: Some("suspicious".to_string()),
                    audience: None,
                }
                .into(),
                forwards: AnswerDelta::default(),
                required_trust: None,
                required_audience: None,
                history: Vec::new(),
                attention: Vec::new(),
                emits: Vec::new(),
            },
            context: AnnotationContext::default(),
        };
        let pinned = engine
            .annotation_for(&views, declaration, &resolved, None, &[contradicting])
            .expect("the recorded annotation pins over contradicting evidence");
        assert_eq!(pinned, pin);
    }

    #[test]
    fn an_annotation_request_marks_a_tool_name_the_policy_never_wrote() {
        let policy = appa_policy::Config::from_toml_str(
            r#"
                version = 2
                [[annotator]]
                name = "classifier"
                [[tool]]
                name = "lookup"
                annotator = "classifier"
                [[tool]]
                name = "*"
                annotator = "classifier"
            "#,
        )
        .expect("the wildcard policy compiles");
        let engine = annotator_engine(&policy);
        let author = |tool: &str| {
            let call = engine
                .engine
                .resolve_call(ToolName::new(tool), b"{}")
                .expect("the call resolves");
            let declaration = engine
                .engine
                .registry()
                .declaration(&call)
                .expect("the call names its declaration");
            let annotator = declaration.annotator().expect("the declaration is annotated");
            match engine.annotation_request(annotator, declaration, &call, None) {
                ExternalRequest::Annotation { tool_name, .. } => tool_name,
                other => panic!("an annotation request, not {other:?}"),
            }
        };
        assert_eq!(author("lookup"), ToolNameAuthor::Policy);
        assert_eq!(author("ghost"), ToolNameAuthor::Harness);
    }

    #[test]
    fn one_annotator_produces_the_complete_annotation_from_the_exact_call() {
        let policy = annotator_policy();
        let engine = annotator_engine(&policy);
        let call = engine
            .engine
            .resolve_call(
                ToolName::new("lookup"),
                serde_json::json!({"nested": {"id": 7}, "deep": true})
                    .to_string()
                    .as_bytes(),
            )
            .expect("the call resolves");
        let declaration = engine
            .engine
            .registry()
            .declaration(&call)
            .expect("the call names its declaration");
        let trajectory = TrajectoryId("t".to_string());
        let view = opened_view(&engine, &trajectory);
        let views = view.views(&trajectory).expect("the root is opened");
        let asked = match engine.annotation_for(&views, declaration, &call, None, &[]) {
            Err(AnnotationNeed::Consult(Resolution(requests))) => match requests.as_slice() {
                [
                    ExternalRequest::Annotation {
                        annotator,
                        call: digest,
                        declaration,
                        args,
                        ..
                    },
                ] => {
                    assert_eq!(annotator, "classifier");
                    // The annotator maps no inputs, so `args` is the complete call.
                    assert_eq!(
                        args,
                        &serde_json::json!({
                            "name": "lookup",
                            "description": "Looks one record up.",
                            "arguments": {"nested": {"id": 7}, "deep": true},
                        })
                    );
                    // The declaration carries the mandate's complete vocabulary and nothing of
                    // the trajectory: no current label and no call-specific requirements.
                    assert!(declaration.inputs.is_empty());
                    assert_eq!(declaration.trust_ranks, ["suspicious", "trusted"]);
                    assert_eq!(declaration.attention_marks, ["privacy-review"]);
                    assert!(declaration.effects.is_empty());
                    *digest
                }
                other => panic!("expected one annotation consult, got {other:?}"),
            },
            other => panic!("an unannotated call must consult, got {other:?}"),
        };
        assert_eq!(
            asked,
            call.digest(),
            "the consult is keyed on the call's canonical digest"
        );

        let answer = || AnnotationAnswer {
            evidence: None,
            delta: AnswerDelta {
                trust: Some("suspicious".to_string()),
                audience: Some(DeclaredAudience::Public),
            }
            .into(),
            forwards: AnswerDelta::default(),
            required_trust: Some("trusted".to_string()),
            required_audience: Some(DeclaredAudience::restricted([ReaderId::new("support")])),
            history: vec![HistoryEntry::Excludes("send".to_string())],
            attention: Vec::new(),
            emits: vec!["read".to_string()],
        };
        let pin = engine
            .annotation_for(
                &views,
                declaration,
                &call,
                None,
                &[ExternalEvidence::Annotation {
                    annotator: "classifier".to_string(),
                    call: asked,
                    answer: answer(),
                    context: AnnotationContext::default(),
                }],
            )
            .expect("a complete answer pins");
        assert_eq!(pin.annotator(), Some(&AnnotatorName::new("classifier")));
        assert_eq!(pin.call(), &call.digest(), "the pin binds the exact call it answered");
        let produced = pin.produced();
        assert_eq!(produced.delta().trust, Some(Trust::new(0)));
        assert_eq!(
            produced.delta().audience,
            Some(DeltaAudience::Static(DeclaredAudience::Public))
        );
        assert_eq!(produced.requires.label.trust_floor, Some(Trust::new(1)));
        assert_eq!(
            produced.requires.label.audience,
            vec![AudienceRequirement::Includes(RecipientSpec::Static(
                DeclaredAudience::restricted([ReaderId::new("support")])
            ))]
        );
        assert_eq!(
            produced.requires.history,
            vec![HistoryRequirement::NoPrior(EffectKind::new("send"))]
        );
        assert_eq!(produced.requires.attention, Vec::<MarkName>::new());
        assert_eq!(
            produced.emits,
            EffectSet::new([EffectKind::new("read")]).expect("one kind is no duplicate")
        );

        // An answer given for another call is not evidence for this one either: the annotator
        // is consulted again rather than handed a sibling's annotation.
        let other_call = engine
            .engine
            .resolve_call(
                ToolName::new("lookup"),
                serde_json::json!({"nested": {"id": 8}, "deep": true})
                    .to_string()
                    .as_bytes(),
            )
            .expect("the call resolves");
        assert!(matches!(
            engine.annotation_for(
                &views,
                declaration,
                &other_call,
                None,
                &[ExternalEvidence::Annotation {
                    annotator: "classifier".to_string(),
                    call: asked,
                    answer: answer(),
                    context: AnnotationContext::default(),
                }],
            ),
            Err(AnnotationNeed::Consult(Resolution(_)))
        ));
    }

    #[test]
    fn remedies_pair_each_plan_with_its_own_offer() {
        let policy = appa_policy::Config::from_toml_str("version = 2").expect("the policy compiles");
        let plan = |id: u32| ExecutableRemedyPlan {
            id: PlanId::new(id),
            steps: vec![RemedyStep::Authorize(appa_engine::names::AuthorityName::new(format!(
                "officer-{id}"
            )))],
            required: vec![],
        };
        let planned = PlannedBlock {
            unanswerable: Vec::new(),
            raw: appa_engine::check::RawBlock {
                requirement_gaps: vec![],
                narrowing: None,
            },
            plans: vec![
                RemedyPlan::Executable(plan(3)),
                RemedyPlan::Executable(plan(5)),
                RemedyPlan::Executable(plan(8)),
            ],
            fork_advice: None,
            narrowing_impact: None,
        };
        let offers = vec![
            (OfferId("offer-for-8".to_string()), PlanId::new(8)),
            (OfferId("offer-for-3".to_string()), PlanId::new(3)),
        ];
        let spelling = super::ReturnSpelling {
            floor: "{}".to_string(),
            lowest_trust_floor: None,
            lowest_self_floor: None,
            ranks: None,
        };
        assert_eq!(
            remedy_lines(
                &planned,
                &offers,
                &spelling,
                &TrustChain::new(Vec::new()),
                ToolNaming::AsAuthored,
                super::RemedyRenderContext {
                    registry: policy.engine().registry(),
                    target: "tool",
                    presentation: &EmbeddedPresentationOptions::default(),
                },
            ),
            vec![
                remedy_instruction(
                    &plan(3),
                    &offers[1].0,
                    &spelling,
                    BARE_CONTROL_TOOL,
                    policy.engine().registry(),
                    "tool",
                    false
                ),
                remedy_instruction(
                    &plan(8),
                    &offers[0].0,
                    &spelling,
                    BARE_CONTROL_TOOL,
                    policy.engine().registry(),
                    "tool",
                    false
                ),
            ],
            "the plan with no offer is not shown; the rest carry their own offer"
        );
    }

    #[test]
    fn an_input_sanitizer_remedy_names_its_action_target_and_policy_hint() {
        let policy = appa_policy::Config::from_toml_str(
            r#"
                version = 2
                [[sanitizer]]
                name = "redact-command"
                on = ["tool_input"]
                hint = "Replace credential values with redaction markers."
                [sanitizer.permits]
                audience = { from = ["secret"], to = ["internal"] }
            "#,
        )
        .expect("the sanitizer policy compiles");
        let plan = ExecutableRemedyPlan {
            id: PlanId::new(1),
            steps: vec![RemedyStep::Derive(SanitizerName::new("redact-command"))],
            required: vec![],
        };
        let instruction = remedy_instruction(
            &plan,
            &OfferId("offer-1".to_string()),
            &super::ReturnSpelling {
                floor: "{}".to_string(),
                lowest_trust_floor: None,
                lowest_self_floor: None,
                ranks: None,
            },
            BARE_CONTROL_TOOL,
            policy.engine().registry(),
            "shell",
            false,
        );

        assert!(instruction.contains("Use sanitizer redact-command to rewrite the arguments for shell"));
        assert!(instruction.contains("Replace credential values with redaction markers."));
        assert!(!instruction.contains("Apply the offered remedy"));
    }

    /// A redispatch line tells the model to run a tool itself, so a served deployment
    /// names it the way that model's harness dispatches it and not by the canonical
    /// identity the contract is keyed on.
    #[test]
    fn a_redispatch_line_names_the_tool_the_host_dispatches() {
        let policy = appa_policy::Config::from_toml_str("version = 2").expect("the policy compiles");
        let redispatch = appa_engine::plan::RedispatchPlan::new(
            appa_engine::value::ToolName::new("host/claude-code/Bash"),
            vec![Gap::Prior(EffectKind::new("reviewed"))],
        )
        .expect("a prior gap is one of the redispatch shapes");
        let planned = PlannedBlock {
            unanswerable: Vec::new(),
            raw: RawBlock {
                requirement_gaps: vec![],
                narrowing: None,
            },
            plans: vec![RemedyPlan::Redispatch(redispatch)],
            fork_advice: None,
            narrowing_impact: None,
        };
        let spelling = super::ReturnSpelling {
            floor: "{}".to_string(),
            lowest_trust_floor: None,
            lowest_self_floor: None,
            ranks: None,
        };
        let lines = |naming| {
            remedy_lines(
                &planned,
                &[],
                &spelling,
                &TrustChain::new(Vec::new()),
                naming,
                super::RemedyRenderContext {
                    registry: policy.engine().registry(),
                    target: "tool",
                    presentation: &EmbeddedPresentationOptions::default(),
                },
            )
            .join("\n")
        };
        assert_eq!(
            lines(ToolNaming::Canonical {
                adapter: appa_adapter_claude_code::adapter()
            }),
            lines(ToolNaming::AsAuthored).replace("host/claude-code/Bash", "Bash"),
            "the served line differs from the recorded one only in the tool's spelling",
        );
    }

    /// Both feedback builders tell the model to take a remedy through the runtime's own
    /// control tool, which is a call that model has to make: a served deployment names it
    /// the way that harness dispatches it — Claude Code reaches the runtime's MCP server
    /// under a plugin-qualified spelling — and a host that embeds the runtime keeps the
    /// bare name it serves the tool under.
    #[test]
    fn remedy_feedback_names_the_control_tool_the_host_dispatches() {
        let policy = appa_policy::Config::from_toml_str("version = 2").expect("the policy compiles");
        let claude_code = ToolNaming::Canonical {
            adapter: appa_adapter_claude_code::adapter(),
        };
        let dispatched = "mcp__appa__execute_remedy_plan";
        let served_spelling = |embedded: String| embedded.replace(BARE_CONTROL_TOOL, dispatched);

        let plan = ExecutableRemedyPlan {
            id: PlanId::new(1),
            steps: vec![RemedyStep::Authorize(appa_engine::names::AuthorityName::new("officer"))],
            required: vec![],
        };
        let planned = PlannedBlock {
            unanswerable: Vec::new(),
            raw: RawBlock {
                requirement_gaps: vec![],
                narrowing: None,
            },
            plans: vec![RemedyPlan::Executable(plan)],
            fork_advice: None,
            narrowing_impact: None,
        };
        let offers = vec![(OfferId("offer-1".to_string()), PlanId::new(1))];
        let spelling = super::ReturnSpelling {
            floor: "{}".to_string(),
            lowest_trust_floor: None,
            lowest_self_floor: None,
            ranks: None,
        };
        let blocked = |naming| {
            remedy_lines(
                &planned,
                &offers,
                &spelling,
                &TrustChain::new(Vec::new()),
                naming,
                super::RemedyRenderContext {
                    registry: policy.engine().registry(),
                    target: "tool",
                    presentation: &EmbeddedPresentationOptions::default(),
                },
            )
            .join("\n")
        };
        assert_eq!(
            blocked(claude_code),
            served_spelling(blocked(ToolNaming::AsAuthored)),
            "the served remedy line differs from the embedded one only in the control tool's spelling",
        );
        assert!(
            !blocked(ToolNaming::AsAuthored).contains("plan:"),
            "the default CLI rendering stays wire-compatible"
        );

        let residual = appa_engine::check::Narrowing {
            from: appa_engine::label::Label::top(),
            to: appa_engine::label::Label::top(),
        };
        let staged = |naming| {
            super::stage_feedback(
                "[appa] Blocked: this result cannot be delivered yet.",
                &residual,
                &[(OfferId("offer-1".to_string()), "Accept the change.".to_string())],
                &TrustChain::new(Vec::new()),
                naming,
                &EmbeddedPresentationOptions::default(),
            )
        };
        assert_eq!(
            staged(claude_code),
            served_spelling(staged(ToolNaming::AsAuthored)),
            "the served stage line differs from the embedded one only in the control tool's spelling",
        );
        assert_ne!(
            staged(claude_code),
            staged(ToolNaming::AsAuthored),
            "the deployments name different spellings",
        );
    }

    fn audience_of(chain: appa_engine::label::ChainAudience) -> appa_engine::label::Audience {
        use appa_engine::label::{Audience, Clause};
        Audience::of_declared(&DeclaredAudience::Union(
            Clause::new([chain], [], []).expect("a chain clause"),
        ))
    }

    fn suspicious_trusted() -> TrustChain {
        TrustChain::new(vec!["suspicious".to_string(), "trusted".to_string()])
    }

    /// A label is spelled exactly only where its audience parses back as written: nobody, an
    /// intersection, or an entry quoting would alter has no exact spelling.
    #[test]
    fn an_exact_label_spelling_names_only_audiences_that_parse_back() {
        use appa_engine::label::{Audience, ChainAudience, Label};
        let chain = suspicious_trusted();
        let exact = |audience: Audience| super::exact_label_spelling(&chain, &Label::new(Trust::new(0), audience));
        assert_eq!(
            exact(audience_of(ChainAudience::Self_)).as_deref(),
            Some("{trust: \"suspicious\", audience: [\"self\"]}")
        );
        assert_eq!(exact(Audience::nobody()), None);
        let clause = |chain: Option<ChainAudience>, readers: &[&str]| {
            appa_engine::label::Clause::new(chain, [], readers.iter().map(|reader| ReaderId::new(*reader)))
                .expect("a literal reader")
        };
        let intersection = Audience::of_clauses([clause(Some(ChainAudience::Internal), &[]), clause(None, &["alice"])]);
        assert_eq!(exact(intersection), None);
        assert_eq!(exact(restricted(&["al\"ice"])), None);
        assert_eq!(exact(restricted(&["al\u{1b}ice"])), None);
    }

    /// The strict floor is this session's label. The lower-trust floor keeps its audience
    /// and takes the lowest trust a return may carry; it is absent where that trust is this
    /// session's own.
    #[test]
    fn a_return_spelling_names_the_current_label_and_the_lowest_trust_floor_with_this_audience() {
        use appa_engine::label::{Audience, ChainAudience, Label};
        let chain = suspicious_trusted();
        let internal = audience_of(ChainAudience::Internal);
        let both = Some("\"suspicious\", \"trusted\"");
        for (label, lowest, floor, lowest_trust_floor, ranks) in [
            (
                Label::top(),
                Trust::new(0),
                "{trust: \"trusted\", audience: [\"public\"]}",
                Some("{trust: \"suspicious\", audience: [\"public\"]}"),
                both,
            ),
            (
                Label::new(Trust::new(1), internal.clone()),
                Trust::new(0),
                "{trust: \"trusted\", audience: [\"internal\"]}",
                Some("{trust: \"suspicious\", audience: [\"internal\"]}"),
                both,
            ),
            (
                Label::new(Trust::new(1), Audience::public()),
                Trust::new(1),
                "{trust: \"trusted\", audience: [\"public\"]}",
                None,
                None,
            ),
            (
                Label::new(Trust::new(0), internal),
                Trust::new(0),
                "{trust: \"suspicious\", audience: [\"internal\"]}",
                None,
                None,
            ),
        ] {
            let spelling = super::ReturnSpelling::of(
                &chain,
                &ReturnBounds {
                    label,
                    lowest,
                    lowest_self: None,
                },
            );
            assert_eq!(spelling.floor, floor);
            assert_eq!(spelling.lowest_trust_floor.as_deref(), lowest_trust_floor);
            assert_eq!(spelling.ranks.as_deref(), ranks);
        }
    }

    #[test]
    fn a_declaration_renders_a_ready_call_and_a_gap_plan_says_it_asks_for_approval() {
        let policy = appa_policy::Config::from_toml_str("version = 2").expect("the policy compiles");
        let spelling = super::ReturnSpelling::of(
            &suspicious_trusted(),
            &ReturnBounds {
                label: appa_engine::label::Label::new(
                    Trust::new(0),
                    audience_of(appa_engine::label::ChainAudience::Self_),
                ),
                lowest: Trust::new(0),
                lowest_self: None,
            },
        );
        assert_eq!(spelling.ranks, None, "a session at the lowest trust cannot lower it");
        let render = |plan: &ExecutableRemedyPlan, display: bool| {
            remedy_instruction(
                plan,
                &OfferId("0123456789abcdef".to_string()),
                &spelling,
                "approve_remedy",
                policy.engine().registry(),
                "subagent",
                display,
            )
        };
        let declare = ExecutableRemedyPlan {
            id: PlanId::new(1),
            steps: vec![RemedyStep::Return(appa_engine::fact::ReturnRoute::Raw)],
            required: Vec::new(),
        };
        for display in [true, false] {
            let instruction = render(&declare, display);
            assert!(
                instruction.contains(
                    "approve_remedy(offer_id: \"0123456789abcdef\", label: {trust: \"suspicious\", audience: [\"self\"]}"
                ),
                "the call declares this session's label, ready to run: {instruction}"
            );
            assert!(
                !instruction.contains('<'),
                "the call carries no placeholder: {instruction}"
            );
            assert!(instruction.contains("only if child must read below it"));
            assert!(
                !instruction.contains("asks the configured authority") && !instruction.contains("confirmation card")
            );
        }

        let gap = ExecutableRemedyPlan {
            id: PlanId::new(2),
            steps: vec![RemedyStep::Authorize(appa_engine::names::AuthorityName::new("officer"))],
            required: vec![appa_engine::plan::RequiredRuling {
                authority: appa_engine::names::AuthorityName::new("officer"),
                covers: Vec::new(),
            }],
        };
        let displayed = render(&gap, true);
        assert!(displayed.contains("plan: \"Submit for approval\""), "{displayed}");
        assert!(displayed.contains("The runtime asks the configured authority and returns its ruling."));
        let listed = render(&gap, false);
        assert!(listed.contains("Submit for approval:"), "{listed}");
        assert!(listed.contains("The confirmation card is not open yet."));
    }

    #[test]
    fn a_narrowing_remedy_names_the_change_once_and_the_headline_names_the_tool() {
        use appa_engine::check::Narrowing;
        use appa_engine::label::ReaderId;
        use appa_engine::label::{Audience, Label};

        let from = Label::new(Trust::new(2), Audience::public());
        let narrower = Audience::restricted([ReaderId::new("alice")]);
        let cases = [
            (
                Label::new(Trust::new(0), Audience::public()),
                "this session's trust drops to suspicious",
            ),
            (
                Label::new(Trust::new(2), narrower.clone()),
                "this session's audience narrows to 1 reader",
            ),
            (
                Label::new(Trust::new(0), narrower.clone()),
                "this session's trust drops to suspicious and its audience narrows to 1 reader",
            ),
        ];
        let policy = appa_policy::Config::from_toml_str("version = 2").expect("the policy compiles");
        for (to, change) in cases {
            for (include_display_plan, required) in [(false, false), (false, true), (true, false), (true, true)] {
                let planned = PlannedBlock {
                    unanswerable: Vec::new(),
                    raw: RawBlock {
                        requirement_gaps: vec![],
                        narrowing: Some(Narrowing {
                            from: from.clone(),
                            to: to.clone(),
                        }),
                    },
                    plans: vec![RemedyPlan::Executable(ExecutableRemedyPlan {
                        id: PlanId::new(1),
                        steps: vec![RemedyStep::Accept(Narrowing {
                            from: from.clone(),
                            to: to.clone(),
                        })],
                        required: if required {
                            vec![appa_engine::plan::RequiredRuling {
                                authority: appa_engine::names::AuthorityName::new("officer"),
                                covers: Vec::new(),
                            }]
                        } else {
                            Vec::new()
                        },
                    })],
                    fork_advice: None,
                    narrowing_impact: None,
                };
                let options = EmbeddedPresentationOptions {
                    control_tool: "approve_remedy".to_string(),
                    supports_delegation: false,
                    include_display_plan,
                    yell_tool: None,
                };
                let feedback = block_feedback(
                    &planned,
                    &[(OfferId("0123456789abcdef".to_string()), PlanId::new(1))],
                    policy.engine().registry(),
                    &ReturnBounds {
                        label: appa_engine::label::Label::top(),
                        lowest: Trust::new(0),
                        lowest_self: None,
                    },
                    ToolNaming::AsAuthored,
                    "send_mail",
                    None,
                    &options,
                    PriorGuidance::default(),
                );
                let label = if required {
                    format!("Submit this call for approval; once approved, {change} for the rest of this session")
                } else {
                    format!("Run this call; {change} for the rest of this session")
                };
                let text = feedback.text;
                assert!(text.starts_with("[appa] Blocked: send_mail cannot run yet."), "{text}");
                assert_eq!(text.matches(&label).count(), 1, "the label appears once: {text}");
                if include_display_plan {
                    assert!(
                        text.contains(&format!(
                            "  - approve_remedy(offer_id: \"0123456789abcdef\", plan: \"{label}\")"
                        )),
                        "{text}"
                    );
                    assert_eq!(feedback.display.plans[0].text.split('\n').next(), Some(label.as_str()));
                } else {
                    assert!(text.contains(&format!("  - {label}:\n    ")), "{text}");
                }
            }
        }
    }

    /// The remedy lines are the wire format of every scripted model that stands in for an LLM
    /// (`remedy_lines` names them). A rewording may change any `<action>`; it may not change
    /// the lines around it.
    #[test]
    fn offers_name_their_approver_when_different_approvers_can_take_the_call() {
        let asks = |id: u32, authority: &str| {
            RemedyPlan::Executable(ExecutableRemedyPlan {
                id: PlanId::new(id),
                steps: vec![RemedyStep::Authorize(appa_engine::names::AuthorityName::new(authority))],
                required: vec![appa_engine::plan::RequiredRuling {
                    authority: appa_engine::names::AuthorityName::new(authority),
                    covers: Vec::new(),
                }],
            })
        };
        let lines = |plans: Vec<RemedyPlan>| {
            let planned = PlannedBlock {
                unanswerable: Vec::new(),
                raw: RawBlock {
                    requirement_gaps: vec![],
                    narrowing: None,
                },
                plans,
                fork_advice: None,
                narrowing_impact: None,
            };
            let policy = appa_policy::Config::from_toml_str("version = 2").expect("the policy compiles");
            let presentation = EmbeddedPresentationOptions::default();
            remedy_lines(
                &planned,
                &[
                    (OfferId("0123456789abcdef".to_string()), PlanId::new(1)),
                    (OfferId("fedcba9876543210".to_string()), PlanId::new(2)),
                ],
                &super::ReturnSpelling::of(
                    policy.engine().registry().trust_chain(),
                    &ReturnBounds {
                        label: appa_engine::label::Label::top(),
                        lowest: Trust::new(0),
                        lowest_self: None,
                    },
                ),
                policy.engine().registry().trust_chain(),
                ToolNaming::AsAuthored,
                super::RemedyRenderContext {
                    registry: policy.engine().registry(),
                    target: "refund",
                    presentation: &presentation,
                },
            )
        };

        let both = lines(vec![asks(1, "human-approval"), asks(2, "payments.refund-limit")]);
        assert!(both[0].ends_with("\n    This one asks human-approval."), "{both:?}");
        assert!(
            both[1].ends_with("\n    This one asks payments.refund-limit."),
            "{both:?}"
        );

        let one = lines(vec![asks(1, "human-approval")]);
        assert!(!one[0].contains("This one asks"), "{one:?}");
    }

    #[test]
    fn the_remedy_lines_are_a_contract_that_scripted_models_parse() {
        use appa_engine::check::Narrowing;
        use appa_engine::label::{Audience, Label};

        let narrowing = Narrowing {
            from: Label::new(Trust::new(2), Audience::public()),
            to: Label::new(Trust::new(0), Audience::public()),
        };
        let accept = |id, required| {
            RemedyPlan::Executable(ExecutableRemedyPlan {
                id: PlanId::new(id),
                steps: vec![RemedyStep::Accept(narrowing.clone())],
                required,
            })
        };
        let planned = PlannedBlock {
            unanswerable: Vec::new(),
            raw: RawBlock {
                requirement_gaps: vec![],
                narrowing: Some(narrowing.clone()),
            },
            plans: vec![
                accept(1, Vec::new()),
                accept(
                    2,
                    vec![appa_engine::plan::RequiredRuling {
                        authority: appa_engine::names::AuthorityName::new("officer"),
                        covers: Vec::new(),
                    }],
                ),
                RemedyPlan::Redispatch(
                    appa_engine::plan::RedispatchPlan::new(
                        ToolName::new("log_verification"),
                        vec![Gap::Prior(EffectKind::new("identity.verified"))],
                    )
                    .expect("a prior gap is one of the redispatch shapes"),
                ),
            ],
            fork_advice: None,
            narrowing_impact: None,
        };
        let policy = appa_policy::Config::from_toml_str("version = 2").expect("the policy compiles");
        let text = block_feedback(
            &planned,
            &[
                (OfferId("0123456789abcdef".to_string()), PlanId::new(1)),
                (OfferId("fedcba9876543210".to_string()), PlanId::new(2)),
            ],
            policy.engine().registry(),
            &ReturnBounds {
                label: Label::top(),
                lowest: Trust::new(0),
                lowest_self: None,
            },
            ToolNaming::AsAuthored,
            "send_mail",
            None,
            &EmbeddedPresentationOptions::default(),
            PriorGuidance::default(),
        )
        .text;

        // Only the shape is the contract; `<action>` and the offer's further lines are the
        // runtime's wording, which this test leaves free.
        let continued = text
            .split("\nContinue:\n")
            .nth(1)
            .unwrap_or_else(|| panic!("the offers follow a Continue: heading: {text}"));
        let mut remedies: Vec<Vec<&str>> = Vec::new();
        for line in continued.lines().take_while(|line| line.starts_with("  ")) {
            match line.strip_prefix("  - ") {
                Some(_) => remedies.push(vec![line]),
                None => remedies
                    .last_mut()
                    .unwrap_or_else(|| panic!("a continuation line follows a remedy: {text}"))
                    .push(line),
            }
        }
        assert_eq!(remedies.len(), 3, "two offers and one redispatch: {text}");
        for (remedy, id) in remedies.iter().zip(["0123456789abcdef", "fedcba9876543210"]) {
            let action = &remedy[0]["  - ".len()..];
            assert!(
                action.ends_with(':') && !action.trim_end_matches(':').is_empty(),
                "the action line ends with a colon: {text}"
            );
            assert_eq!(
                remedy.get(1).copied(),
                Some(format!("    execute_remedy_plan(offer_id: \"{id}\")").as_str()),
                "the call line follows the action line: {text}"
            );
            assert!(
                remedy[2..].iter().all(|line| line.starts_with("    ")),
                "further lines of an offer are indented four spaces: {text}"
            );
        }
        assert_eq!(
            remedies[1].len(),
            3,
            "the approval offer carries one further line: {text}"
        );
        assert_eq!(
            remedies[2],
            ["  - Run log_verification first; it clears: requires a prior identity.verified effect."],
            "{text}"
        );

        let staged = super::stage_feedback(
            "[appa] Blocked: this result cannot be delivered yet.",
            &narrowing,
            &[(
                OfferId("0123456789abcdef".to_string()),
                "Accept the change.".to_string(),
            )],
            &TrustChain::new(Vec::new()),
            ToolNaming::AsAuthored,
            &EmbeddedPresentationOptions::default(),
        );
        assert!(
            staged.ends_with(
                "\nTo accept this change and receive the output:\n  - execute_remedy_plan(offer_id: \"0123456789abcdef\")"
            ),
            "{staged}"
        );
    }

    #[test]
    fn a_narrowing_impact_adds_a_reason_per_part() {
        use appa_engine::check::Narrowing;
        use appa_engine::label::{Audience, Label};
        use appa_engine::plan::NarrowingImpact;

        let policy = appa_policy::Config::from_toml_str("version = 2").expect("the policy compiles");
        let reasons = |narrowing_impact| {
            let planned = PlannedBlock {
                unanswerable: Vec::new(),
                raw: RawBlock {
                    requirement_gaps: vec![],
                    narrowing: Some(Narrowing {
                        from: Label::new(Trust::new(2), Audience::public()),
                        to: Label::new(Trust::new(0), Audience::public()),
                    }),
                },
                plans: vec![RemedyPlan::Executable(ExecutableRemedyPlan {
                    id: PlanId::new(1),
                    steps: vec![RemedyStep::Accept(Narrowing {
                        from: Label::new(Trust::new(2), Audience::public()),
                        to: Label::new(Trust::new(0), Audience::public()),
                    })],
                    required: vec![],
                })],
                fork_advice: None,
                narrowing_impact,
            };
            let options = EmbeddedPresentationOptions {
                control_tool: "approve_remedy".to_string(),
                supports_delegation: false,
                include_display_plan: true,
                yell_tool: None,
            };
            block_feedback(
                &planned,
                &[(OfferId("offer-1".to_string()), PlanId::new(1))],
                policy.engine().registry(),
                &ReturnBounds {
                    label: Label::top(),
                    lowest: Trust::new(0),
                    lowest_self: None,
                },
                ToolNaming::AsAuthored,
                "send_mail",
                None,
                &options,
                PriorGuidance::default(),
            )
            .display
            .reasons
        };
        let without = reasons(None);
        let names = |tools: &[&str]| {
            tools
                .iter()
                .map(|tool| appa_engine::value::ToolName::new(*tool))
                .collect()
        };
        let impact_with = |sign_off: &[&str], blocked: &[&str], recipient_checked: &[&str], per_call: &[&str]| {
            Some(NarrowingImpact {
                unanswerable: Vec::new(),
                sign_off: names(sign_off),
                blocked: names(blocked),
                recipient_checked: names(recipient_checked),
                per_call: names(per_call),
            })
        };
        let impact = |sign_off: &[&str], blocked: &[&str], recipient_checked: &[&str]| {
            impact_with(sign_off, blocked, recipient_checked, &[])
        };
        for (impact, added) in [
            (impact(&["post"], &[], &[]), 1),
            (impact(&[], &["send_mail"], &[]), 1),
            (impact(&[], &[], &["send_mail", "reply"]), 1),
            (impact(&["post"], &["drain"], &["send_mail"]), 3),
            (impact_with(&[], &[], &[], &["Bash"]), 1),
            (impact_with(&["post"], &[], &[], &["Bash", "*"]), 2),
        ] {
            let with = reasons(impact.clone());
            assert_eq!(with.len(), without.len() + added, "{impact:?}");
            assert!(with.starts_with(&without));
        }
        let many = reasons(impact(&["a", "b", "c", "d", "e", "f", "g"], &[], &[]));
        assert!(
            many.iter()
                .any(|reason| reason.ends_with("`a`, `b`, `c`, `d`, `e` and 2 more.")),
            "a long list names five tools and counts the rest: {many:?}"
        );
        let blocking = reasons(impact(&[], &["send_mail"], &[]));
        assert!(
            blocking
                .iter()
                .any(|reason| reason.contains("blocks these tools") && reason.contains("`send_mail`")),
            "the reason names the tool it blocks: {blocking:?}"
        );
    }

    #[test]
    fn embedded_presentation_uses_the_host_control_name_and_omits_delegation_advice() {
        let options = EmbeddedPresentationOptions {
            control_tool: "approve_remedy".to_string(),
            supports_delegation: false,
            include_display_plan: true,
            yell_tool: None,
        };
        let planned = PlannedBlock {
            unanswerable: Vec::new(),
            raw: RawBlock {
                requirement_gaps: vec![],
                narrowing: None,
            },
            plans: vec![RemedyPlan::Executable(ExecutableRemedyPlan {
                id: PlanId::new(1),
                steps: vec![RemedyStep::Authorize(appa_engine::names::AuthorityName::new("officer"))],
                required: vec![appa_engine::plan::RequiredRuling {
                    authority: appa_engine::names::AuthorityName::new("officer"),
                    covers: Vec::new(),
                }],
            })],
            fork_advice: Some(super::ForkAdvice::SameLabel),
            narrowing_impact: None,
        };
        let policy = appa_policy::Config::from_toml_str("version = 2").expect("the policy compiles");
        let feedback = block_feedback(
            &planned,
            &[(OfferId("0123456789abcdef".to_string()), PlanId::new(1))],
            policy.engine().registry(),
            &ReturnBounds {
                label: appa_engine::label::Label::top(),
                lowest: Trust::new(0),
                lowest_self: None,
            },
            ToolNaming::AsAuthored,
            "tool",
            None,
            &options,
            PriorGuidance::default(),
        );
        assert!(feedback.text.contains("approve_remedy(offer_id"));
        assert!(feedback.text.contains("plan: \"Submit for approval\""));
        assert!(
            feedback
                .text
                .contains("The runtime asks the configured authority and returns its ruling.")
        );
        assert!(!feedback.text.contains("confirmation card"));
        assert!(!feedback.text.contains(BARE_CONTROL_TOOL));
        assert!(!feedback.text.contains("Alternative:"));
        assert!(!feedback.text.contains("Delegation:"));
        let display = feedback.display;
        assert_eq!(display.plans[0].offer_id, "0123456789abcdef");
        assert_eq!(display.plans[0].text, "Submit for approval");
    }

    #[test]
    fn a_host_reporting_tool_ends_the_block_with_a_report_section() {
        let planned = PlannedBlock {
            unanswerable: Vec::new(),
            raw: RawBlock {
                requirement_gaps: vec![],
                narrowing: None,
            },
            plans: vec![],
            fork_advice: Some(super::ForkAdvice::SameLabel),
            narrowing_impact: None,
        };
        let policy = appa_policy::Config::from_toml_str("version = 2").expect("the policy compiles");
        let render = |yell_tool: Option<&str>| {
            block_feedback(
                &planned,
                &[],
                policy.engine().registry(),
                &ReturnBounds {
                    label: appa_engine::label::Label::top(),
                    lowest: Trust::new(0),
                    lowest_self: None,
                },
                ToolNaming::AsAuthored,
                "tool",
                None,
                &EmbeddedPresentationOptions {
                    yell_tool: yell_tool.map(str::to_string),
                    ..EmbeddedPresentationOptions::default()
                },
                PriorGuidance::default(),
            )
            .text
        };
        let reporting = render(Some("archestra__yell"));
        assert!(
            reporting.ends_with(
                "Report:\n  If a plan makes no sense, you keep getting blocked, the user keeps being asked to \
                 approve similar calls, or the user is frustrated, call archestra__yell."
            ),
            "the Report section comes last and names the host's spelling: {reporting}"
        );
        assert!(!render(None).contains("Report:"));
    }

    fn logging_first() -> RemedyPlan {
        RemedyPlan::Redispatch(
            appa_engine::plan::RedispatchPlan::new(ToolName::new("log"), vec![Gap::Prior(EffectKind::new("logged"))])
                .expect("a prior gap is one of the redispatch shapes"),
        )
    }

    fn block_with_no_remedy(
        gaps: Vec<Gap>,
        narrowing: Option<appa_engine::check::Narrowing>,
        unanswerable: Vec<appa_engine::label::ChainAudience>,
    ) -> super::RenderedBlock {
        block_with_no_remedy_under(
            "version = 2",
            gaps,
            narrowing,
            unanswerable,
            super::ForkAdvice::SameLabel,
        )
    }

    fn block_with_no_remedy_under(
        policy: &str,
        gaps: Vec<Gap>,
        narrowing: Option<appa_engine::check::Narrowing>,
        unanswerable: Vec<appa_engine::label::ChainAudience>,
        fork_advice: super::ForkAdvice,
    ) -> super::RenderedBlock {
        let policy = appa_policy::Config::from_toml_str(policy).expect("the policy compiles");
        let planned = PlannedBlock {
            unanswerable,
            raw: RawBlock {
                requirement_gaps: gaps,
                narrowing,
            },
            plans: vec![],
            fork_advice: Some(fork_advice),
            narrowing_impact: None,
        };
        block_feedback(
            &planned,
            &[],
            policy.engine().registry(),
            &ReturnBounds {
                label: appa_engine::label::Label::top(),
                lowest: Trust::new(0),
                lowest_self: None,
            },
            ToolNaming::AsAuthored,
            "deploy",
            None,
            &EmbeddedPresentationOptions::default(),
            PriorGuidance::default(),
        )
    }

    #[test]
    fn a_block_with_no_remedy_gives_its_reason_to_the_agent_and_a_person_watching() {
        let rendered = block_with_no_remedy(
            vec![Gap::Includes {
                recipients: DeclaredAudience::Public,
            }],
            None,
            vec![],
        );
        assert_eq!(
            rendered.text,
            "[appa] Blocked: deploy cannot run.\n\nPolicy does not allow this call in this session, and there is no way \
             to unblock it here.\n\nReason: This action could show data from this session to people who may not see \
             it.\n\nDo not retry it or try to work around it. Tell the user this action was blocked by policy, give \
             them this reason, and continue with any permitted work."
        );
        assert_eq!(
            rendered.display,
            super::RemedyDisplay {
                reasons: vec![
                    "This action could show data from this session to people who may not see it.".to_string()
                ],
                plans: Vec::new()
            }
        );
    }

    #[test]
    fn a_block_with_no_remedy_and_no_cause_gives_no_reason() {
        let rendered = block_with_no_remedy(vec![], None, vec![]);
        assert!(!rendered.text.contains("Reason:"), "{}", rendered.text);
        assert!(rendered.display.reasons.is_empty());
    }

    /// Every gap kind has its own sentence, and none carries a name the policy or an annotator gave.
    #[test]
    fn the_reason_of_a_block_with_no_remedy_names_nothing_from_the_policy() {
        use appa_engine::label::{ChainAudience, Label};
        let readers = || DeclaredAudience::restricted([ReaderId::new("alice@corp.example")]);
        let gaps = vec![
            Gap::Attention(MarkName::new("signoff")),
            Gap::TrustFloor {
                required: Trust::new(1),
                actual: Trust::new(0),
            },
            Gap::Includes { recipients: readers() },
            Gap::Prior(EffectKind::new("logged")),
            Gap::NoPrior(EffectKind::new("sent")),
        ];
        let all = block_with_no_remedy(gaps.clone(), None, vec![]);
        let distinct = all.display.reasons.iter().collect::<std::collections::BTreeSet<_>>();
        assert_eq!(distinct.len(), gaps.len(), "{:?}", all.display.reasons);
        for name in ["alice", "signoff", "logged", "sent.", "trusted ->", "audience"] {
            assert!(!all.text.contains(name), "{name}: {}", all.text);
        }

        // The same kind of gap twice is one reason.
        let twice = block_with_no_remedy(vec![Gap::Includes { recipients: readers() }; 2], None, vec![]);
        assert_eq!(twice.display.reasons.len(), 1);

        // `blocked` alone decides: what else is missing would not change the answer.
        let mut hard = gaps;
        hard.push(Gap::Attention(MarkName::new("blocked")));
        assert_eq!(
            block_with_no_remedy(hard, None, vec![ChainAudience::Internal])
                .display
                .reasons,
            ["A policy rule forbids this action or its target."]
        );

        // An audience nothing answers is not a statement about who the readers are.
        let unknown = block_with_no_remedy(
            vec![Gap::Includes { recipients: readers() }],
            None,
            vec![ChainAudience::Internal],
        );
        assert_eq!(unknown.display.reasons.len(), 1);
        assert!(
            unknown.text.contains("a list of members is not set up"),
            "{}",
            unknown.text
        );

        let narrowing = appa_engine::check::Narrowing {
            from: Label::new(Trust::new(1), Audience::public()),
            to: Label::new(Trust::new(0), restricted(&["alice@corp.example"])),
        };
        let limits = block_with_no_remedy(vec![], Some(narrowing), vec![]);
        assert_eq!(limits.display.reasons.len(), 1);
        assert!(!limits.text.contains("alice"), "{}", limits.text);
    }

    const REVIEWED: &str =
        "version = 2\n[[authority]]\nname = \"reviewer\"\n[authority.permits]\nattention = [\"signoff\"]\n";

    /// Only the parent's floor keeps this child from the call: the reviewer could approve it. A
    /// narrowing that the session can accept is no reason, as after a person denied the call.
    #[test]
    fn a_result_below_the_parents_floor_is_a_reason_beside_a_missing_approval() {
        use super::{FloorStanding, ForkAdvice};
        use appa_engine::label::Label;
        let approval = "This action needs an approval that it does not have.";
        for (standing, expected) in [
            (
                FloorStanding::Below { redeclare: None },
                vec![
                    approval,
                    "Its result would put limits on this session that this session cannot accept.",
                ],
            ),
            (FloorStanding::Within, vec![approval]),
            (FloorStanding::Unbound, vec![approval]),
        ] {
            let narrowing = appa_engine::check::Narrowing {
                from: Label::new(Trust::new(1), Audience::public()),
                to: Label::new(Trust::new(1), restricted(&["alice@corp.example"])),
            };
            let advice = ForkAdvice::Narrowing {
                standing,
                sanitized_return: false,
                preserving_output: false,
            };
            let gaps = vec![Gap::Attention(MarkName::new("signoff"))];
            let block = block_with_no_remedy_under(REVIEWED, gaps, Some(narrowing), vec![], advice);
            assert_eq!(block.display.reasons, expected);
        }
    }

    /// One gap without a remedy leaves the block without a plan, so the others can still have
    /// one: no sentence says that nobody can approve, or that no tool can go first.
    #[test]
    fn a_reason_does_not_rule_out_what_only_another_gap_prevents() {
        let reasons = |mark: &str, others: Vec<Gap>| {
            let gaps = [vec![Gap::Attention(MarkName::new(mark))], others].concat();
            block_with_no_remedy_under(REVIEWED, gaps, None, vec![], super::ForkAdvice::SameLabel)
                .display
                .reasons
        };
        let public = || Gap::Includes {
            recipients: DeclaredAudience::Public,
        };
        let prior = || Gap::Prior(EffectKind::new("logged"));
        assert_eq!(
            reasons("signoff", vec![public(), prior()]),
            [
                "This action needs an approval that it does not have.",
                "This action could show data from this session to people who may not see it.",
                "Another action must come first.",
            ]
        );
        // A person denied the call: the reviewer exists, and is not asked again.
        assert_eq!(
            reasons("signoff", vec![]),
            ["This action needs an approval that it does not have."]
        );
        assert_eq!(
            reasons("audit", vec![public()])[0],
            "This action needs an approval that nobody can give here."
        );
        assert_eq!(
            block_with_no_remedy(vec![prior()], None, vec![]).display.reasons,
            ["Another action must come first, and no available tool can do it."]
        );
    }

    const TRUST_CHAIN: &str = "version = 2\ntrust_chain = [\"untrusted\", \"vendor\", \"internal\"]\n";

    /// The runtime serving [`TRUST_CHAIN`], kept beside the directory its store lives in.
    fn chained_runtime() -> (tempfile::TempDir, crate::api::Runtime) {
        let config = crate::config::Config::hosted(
            &format!("[policy]\n{TRUST_CHAIN}"),
            crate::config::HostDefaults::new(std::time::Duration::from_secs(30), 65_536),
            |_| None,
        )
        .expect("the hosted document validates");
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime = crate::api::Runtime::open(config, dir.path().join("appa.db"), None).expect("the runtime opens");
        (dir, runtime)
    }

    /// A recorded cause renders to exactly the reasons the same block lists under "Why:" when a
    /// remedy exists, for every gap kind, a narrowing and an unanswerable level.
    #[test]
    fn a_no_remedy_cause_gives_the_reasons_a_remedied_block_lists() {
        use appa_engine::label::{ChainAudience, Label};
        let policy = appa_policy::Config::from_toml_str(TRUST_CHAIN).expect("the policy compiles");
        let (_dir, runtime) = chained_runtime();
        let cause = crate::api::NoRemedy {
            tool: "deploy".to_string(),
            gaps: vec![
                Gap::Attention(MarkName::new("blocked")),
                Gap::TrustFloor {
                    required: Trust::new(2),
                    actual: Trust::new(0),
                },
                Gap::Includes {
                    recipients: DeclaredAudience::restricted([ReaderId::new("alice")]),
                },
                Gap::Prior(EffectKind::new("logged")),
                Gap::NoPrior(EffectKind::new("sent")),
            ],
            narrowing: Some(appa_engine::check::Narrowing {
                from: Label::new(Trust::new(2), Audience::public()),
                to: Label::new(Trust::new(1), restricted(&["alice", "bob"])),
            }),
            unanswerable: vec![ChainAudience::Internal],
        };
        let planned = PlannedBlock {
            unanswerable: cause.unanswerable.clone(),
            raw: RawBlock {
                requirement_gaps: cause.gaps.clone(),
                narrowing: cause.narrowing.clone(),
            },
            plans: vec![logging_first()],
            fork_advice: None,
            narrowing_impact: None,
        };
        let remedied = block_feedback(
            &planned,
            &[],
            policy.engine().registry(),
            &ReturnBounds {
                label: Label::top(),
                lowest: Trust::new(0),
                lowest_self: None,
            },
            ToolNaming::AsAuthored,
            "deploy",
            None,
            &EmbeddedPresentationOptions::default(),
            PriorGuidance::default(),
        );

        let reasons = runtime.no_remedy_reasons(&cause);
        assert_eq!(reasons, remedied.display.reasons);
        // One line per gap, the level, and the narrowing's trust and audience change.
        assert_eq!(reasons.len(), 8, "{reasons:?}");
    }

    /// Literal readers in a gap or a narrowing are counted, never named.
    #[test]
    fn a_no_remedy_cause_names_no_literal_reader() {
        use appa_engine::label::Label;
        let (_dir, runtime) = chained_runtime();
        let readers = ["alice@corp.example", "bob@corp.example"];
        let cause = crate::api::NoRemedy {
            tool: "send_mail".to_string(),
            gaps: vec![Gap::Includes {
                recipients: DeclaredAudience::restricted(readers.map(ReaderId::new)),
            }],
            narrowing: Some(appa_engine::check::Narrowing {
                from: Label::new(Trust::new(2), restricted(&readers)),
                to: Label::new(Trust::new(2), restricted(&readers[..1])),
            }),
            unanswerable: Vec::new(),
        };

        let reasons = runtime.no_remedy_reasons(&cause);
        assert_eq!(reasons.len(), 2, "{reasons:?}");
        for reader in readers {
            assert!(reasons.iter().all(|reason| !reason.contains(reader)), "{reasons:?}");
        }
    }

    #[test]
    fn block_explains_when_fresh_review_cannot_cover_public_audience_expansion() {
        let feedback = |audience_reviewable: bool| {
            let audience_permit = if audience_reviewable {
                "audience_missing = [\"public\"]"
            } else {
                ""
            };
            let policy = appa_policy::Config::from_toml_str(&format!(
                r#"
                    version = 2
                    [[authority]]
                    name = "reviewer"
                    [authority.permits]
                    {audience_permit}
                    attention = ["hitl"]
                "#
            ))
            .expect("the authority policy compiles");
            let planned = PlannedBlock {
                unanswerable: Vec::new(),
                raw: RawBlock {
                    requirement_gaps: vec![
                        Gap::Includes {
                            recipients: DeclaredAudience::Public,
                        },
                        Gap::Attention(MarkName::new("hitl")),
                        Gap::Prior(EffectKind::new("logged")),
                    ],
                    narrowing: None,
                },
                // A remedy keeps the reasons listed.
                plans: vec![logging_first()],
                fork_advice: None,
                narrowing_impact: None,
            };
            block_feedback(
                &planned,
                &[],
                policy.engine().registry(),
                &ReturnBounds {
                    label: appa_engine::label::Label::top(),
                    lowest: Trust::new(0),
                    lowest_self: None,
                },
                ToolNaming::AsAuthored,
                "tool",
                None,
                &EmbeddedPresentationOptions::default(),
                PriorGuidance::default(),
            )
        };
        let diagnostic = "Fresh review is configured for this call, but no authority can review the required expansion to the public audience.";

        assert!(feedback(false).text.contains(diagnostic));
        assert!(!feedback(true).text.contains(diagnostic));
    }

    /// A block reason names the required audience and `@` references, quoted, so a selector
    /// taken from a tool call's arguments cannot add a reason of its own. Literal readers are
    /// only counted: they can be a directory group's members.
    #[test]
    fn block_names_the_required_recipients() {
        use appa_engine::label::{ChainAudience, Clause, GroupRef};
        use appa_engine::names::GroupName;
        let policy = appa_policy::Config::from_toml_str("version = 2").expect("the policy compiles");
        let reasons = |recipients: DeclaredAudience| {
            let planned = PlannedBlock {
                unanswerable: Vec::new(),
                raw: RawBlock {
                    requirement_gaps: vec![Gap::Includes { recipients }],
                    narrowing: None,
                },
                // A remedy keeps the reasons listed.
                plans: vec![logging_first()],
                fork_advice: None,
                narrowing_impact: None,
            };
            block_feedback(
                &planned,
                &[],
                policy.engine().registry(),
                &ReturnBounds {
                    label: appa_engine::label::Label::top(),
                    lowest: Trust::new(0),
                    lowest_self: None,
                },
                ToolNaming::AsAuthored,
                "tool",
                None,
                &EmbeddedPresentationOptions::default(),
                PriorGuidance::default(),
            )
            .display
            .reasons
            .iter()
            .map(|reason| format!("  - {reason}"))
            .collect::<Vec<_>>()
        };
        let readers = |ids: &[&str]| DeclaredAudience::restricted(ids.iter().map(|id| ReaderId::new(*id)));

        let internal = Clause::new([ChainAudience::Internal], [], []).expect("a chain clause");
        assert_eq!(
            reasons(DeclaredAudience::Union(internal)),
            ["  - the readers do not include \"internal\""]
        );
        assert_eq!(
            reasons(readers(&["alice"])),
            ["  - the readers do not include 1 required reader"]
        );
        assert_eq!(
            reasons(readers(&["bob", "alice"])),
            ["  - the readers do not include 2 required readers"]
        );
        let mixed = Clause::new(
            [ChainAudience::Internal],
            [GroupRef::Named(GroupName::new("finance"))],
            [ReaderId::new("carol"), ReaderId::new("dave")],
        )
        .expect("a mixed clause");
        assert_eq!(
            reasons(DeclaredAudience::Union(mixed)),
            ["  - the readers do not include \"internal\", \"@finance\" and 2 required readers"]
        );
        // The references past the named ones and the literal readers are counted apart.
        let groups = |count: usize| {
            (1..=count)
                .map(|n| GroupRef::Named(GroupName::new(format!("g{n}"))))
                .collect::<Vec<_>>()
        };
        let six = Clause::new([], groups(6), []).expect("a group clause");
        assert_eq!(
            reasons(DeclaredAudience::Union(six)),
            ["  - the readers do not include \"@g1\", \"@g2\", \"@g3\", \"@g4\", \"@g5\" and 1 more group"]
        );
        let many = Clause::new([ChainAudience::Internal], groups(7), [ReaderId::new("carol")]).expect("a long clause");
        assert_eq!(
            reasons(DeclaredAudience::Union(many)),
            [
                "  - the readers do not include \"internal\", \"@g1\", \"@g2\", \"@g3\", \"@g4\", 3 more groups and \
                 1 required reader"
            ]
        );
        let forged = Clause::new(
            [],
            [GroupRef::Source {
                provider: "slack".to_string(),
                selector: "channel/c\n  - trust must reach trusted\u{2028}x".to_string(),
            }],
            [],
        )
        .expect("a selector clause");
        assert_eq!(
            reasons(DeclaredAudience::Union(forged)),
            ["  - the readers do not include \"@slack:channel/c\\n  - trust must reach trusted\u{FFFD}x\""]
        );
        let nobody = Clause::new([], [], []).expect("an empty clause");
        assert_eq!(
            reasons(DeclaredAudience::Union(nobody)),
            ["  - the requirement names no recipient"]
        );
    }

    fn restricted(ids: &[&str]) -> Audience {
        Audience::restricted(ids.iter().map(|id| ReaderId::new((*id).to_string())))
    }

    #[test]
    fn audience_wire_spells_every_reader_shape() {
        use appa_engine::label::{ChainAudience, Clause, GroupRef};
        assert_eq!(audience_wire(&Audience::public()), "public");
        assert_eq!(audience_wire(&Audience::nobody()), "∅");
        assert_eq!(audience_wire(&restricted(&["hr"])), "hr");
        assert_eq!(
            audience_wire(&restricted(&["d@x", "a@x", "c@x", "b@x"])),
            "a@x,b@x,c@x+1",
            "sorted, three shown, the rest counted",
        );
        let symbolic = Audience::of_clauses([
            Clause::new(
                [ChainAudience::Internal],
                [GroupRef::Named(appa_engine::names::GroupName::new("finance"))],
                [],
            )
            .expect("a symbolic clause"),
            Clause::new([], [], [ReaderId::new("alice")]).expect("a reader clause"),
        ]);
        assert_eq!(
            audience_wire(&symbolic),
            "alice ∩ internal,@finance",
            "clauses intersect in canonical order; each clause unions its spelled atoms",
        );
    }

    #[test]
    fn a_frozen_label_reads_the_same_whichever_groups_and_readers_the_child_chose() {
        use crate::engine::frozen_label;
        use appa_engine::label::{Clause, GroupRef, Label};
        let chain = TrustChain::new(vec!["suspicious".to_string(), "trusted".to_string()]);
        let sourced = |selector: &str| {
            let group = GroupRef::Source {
                provider: "slack".to_string(),
                selector: selector.to_string(),
            };
            Audience::of_clauses([Clause::new([], [group], []).expect("a sourced clause")])
        };
        let frozen = |audience| frozen_label(&Label::new(Trust::new(0), audience), &chain);
        assert_eq!(frozen(sourced("channel-a")), frozen(sourced("channel-b")));
        assert_eq!(frozen(restricted(&["alice"])), frozen(restricted(&["bob", "carol"])));
        assert_ne!(frozen(restricted(&["alice"])), frozen(Audience::public()));
        assert_ne!(
            frozen(Audience::public()),
            frozen_label(&Label::new(Trust::new(1), Audience::public()), &chain)
        );
    }

    #[test]
    fn audience_count_names_symbolic_audiences_and_counts_readers() {
        use crate::engine::audience_count;
        use appa_engine::label::{ChainAudience, Clause, GroupRef};
        let finance = GroupRef::Named(appa_engine::names::GroupName::new("finance"));
        let symbolic = Clause::new([ChainAudience::Internal], [finance.clone()], []).expect("a symbolic clause");
        assert_eq!(audience_count(&Audience::of_clauses([symbolic])), "internal, @finance");
        let mixed = Clause::new([], [finance], [ReaderId::new("alice"), ReaderId::new("bob")]).expect("a mixed clause");
        assert_eq!(
            audience_count(&Audience::of_clauses([mixed])),
            "@finance and 2 reader(s)"
        );
        assert_eq!(audience_count(&restricted(&["alice"])), "1 reader");
    }

    #[test]
    fn terminal_safe_replaces_control_and_format_characters() {
        assert_eq!(terminal_safe("trusted"), "trusted");
        assert_eq!(terminal_safe("a\u{1b}[31mred"), "a\u{FFFD}[31mred");
        assert_eq!(
            terminal_safe("x\u{202E}rlo\u{200B}z\u{FEFF}"),
            "x\u{FFFD}rlo\u{FFFD}z\u{FFFD}"
        );
        assert_eq!(terminal_safe("tru\u{200B}sted"), "tru\u{FFFD}sted");
        assert_eq!(
            terminal_safe("tru\u{206A}sted"),
            "tru\u{FFFD}sted",
            "the full Cf range replaces"
        );
        assert_eq!(
            terminal_safe("a\u{2028}b\u{2029}c"),
            "a\u{FFFD}b\u{FFFD}c",
            "a line or paragraph separator breaks no line"
        );
    }

    #[test]
    fn withholding_replaces_failure_output_too() {
        let policy = appa_policy::Config::from_toml_str("version = 2").expect("policy compiles");
        let engine = RuntimeEngine::from_policy(&policy, ToolNaming::AsAuthored, Default::default());
        assert_eq!(
            engine
                .outcome_presentation(
                    &ToolOutcome::Failure {
                        message: "sensitive failure detail".to_string(),
                    },
                    None,
                    Some(appa_engine::transition::Withheld::ByRelease),
                )
                .expect("withholding does not read body"),
            Presentation::ReplaceOutput {
                placeholder: "[appa] the result is withheld".to_string(),
            },
        );
    }

    #[test]
    fn outcome_presentation_keep_output_works_on_detached_body() {
        let policy = appa_policy::Config::from_toml_str("version = 2").expect("policy compiles");
        let engine = RuntimeEngine::from_policy(&policy, ToolNaming::AsAuthored, Default::default());
        let raw = "large tool output payload".to_string();
        let mut detached = ValueBody::new(raw.clone());
        let at = appa_engine::value::BodyAt { seq: 3, fact: 1 };
        detached.detach(at);

        let presentation = engine
            .outcome_presentation(
                &ToolOutcome::Success {
                    body: crate::api::OutcomeBody::Available(raw),
                },
                Some(detached.clone()),
                None,
            )
            .expect("KeepOutput matches by digest and length without reading bytes");
        assert_eq!(presentation, Presentation::KeepOutput);

        // When the raw output differs, Presentation::Value needs the body text and refuses detached.
        let err = engine
            .outcome_presentation(
                &ToolOutcome::Success {
                    body: crate::api::OutcomeBody::Available("different raw output".to_string()),
                },
                Some(detached.clone()),
                None,
            )
            .expect_err("detached body cannot present Value without text");
        assert!(matches!(
            err,
            EngineRefusal::BodyDetached {
                at: err_at,
                digest
            } if err_at == at && digest == detached.digest()
        ));
    }
}
