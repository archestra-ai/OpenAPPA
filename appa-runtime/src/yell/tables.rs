//! The classification inventory: one table per aggregate a fact can reach.
//!
//! Every entry describes the **emitted JSON**, not the Rust struct. Where the two differ —
//! and several engine types make them differ deliberately — the comment says so. The rules
//! themselves, and why a missing table is safe rather than a leak, are in [`super::strip`].
//!
//! `Fact` is externally tagged, so a serialized fact is a one-key object whose key is the
//! variant name. [`FACT`] is that outer table; every value under it recurses into a table
//! below. Enums appear the same way, except that a *unit* variant is a bare string — those are
//! listed with [`Rule::Keep`], which is what the walk demands of them.

use serde_json::Value;

use super::strip::{Rule, Table};
use super::tokens::Class;

/// The harness's own session id, which names the machine and often the person.
const TRAJECTORY: Rule = Rule::Token(Class::Trajectory);
/// A content digest: the correlation key a reader reconstructs the decision sequence from.
///
/// Tokenized, not carried as it stands. Within one report a token correlates exactly as the
/// hex does; outside one, the hex is an unsalted SHA-256 of the very tool name, arguments and
/// output bytes this export promises not to carry, and a recipient who guesses them can
/// confirm the guess. The correlation is what a reader needs; the oracle is not.
const DIGEST: Rule = Rule::Token(Class::Digest);
/// The harness's id for one tool call: tokenized, so a reader still pairs an approval with
/// the proposal that spent it.
const CALL_OCCURRENCE: Rule = Rule::Token(Class::CallOccurrence);
/// A counter, a rank, a version, a boolean: engine arithmetic with no name in it.
const NUMBER: Rule = Rule::Keep;

// ---------------------------------------------------------------- labels and audiences

static CLAUSE: Table = Table {
    name: "Clause",
    entries: &[
        // A closed set the engine defines: `self`, `internal`.
        ("chain", Rule::Keep),
        // `GroupRef` serializes as one packed string, always `@`-marked.
        ("groups", Rule::Each(&Rule::PackedName)),
        // Reader ids are people: email addresses, account ids.
        ("readers", Rule::Elements(Class::Reader)),
    ],
};

static LABEL: Table = Table {
    name: "Label",
    entries: &[
        // `Trust` is a numeric rank on the wire; only the policy names the ranks.
        ("trust", NUMBER),
        // `Audience` is `#[serde(transparent)]` over its clause set, so the wrapper level does
        // not exist in the JSON: this is an array of clauses directly.
        ("audience", Rule::Each(&Rule::Table(&CLAUSE))),
    ],
};

static DECLARED_AUDIENCE: Table = Table {
    name: "DeclaredAudience",
    entries: &[("Public", Rule::Keep), ("Union", Rule::Table(&CLAUSE))],
};

static NARROWING: Table = Table {
    name: "Narrowing",
    entries: &[("from", Rule::Table(&LABEL)), ("to", Rule::Table(&LABEL))],
};

// ---------------------------------------------------------------- audience evidence

/// One selector's members as its source reported them: each one a person.
static SOURCE_CLAIMS: Table = Table {
    name: "SourceClaims",
    entries: &[
        ("provider", Rule::Token(Class::Source)),
        ("selector", Rule::Token(Class::Selector)),
        ("members", Rule::Elements(Class::Reader)),
    ],
};

/// One member's lookup: the member and the principal it maps to are the same person in
/// two spellings.
static MEMBER_LOOKUP: Table = Table {
    name: "MemberLookup",
    entries: &[
        ("provider", Rule::Token(Class::Source)),
        ("member", Rule::Token(Class::Reader)),
        ("principal", Rule::Token(Class::Reader)),
    ],
};

static EVIDENCE: Table = Table {
    name: "AudienceEvidence",
    entries: &[
        ("sources", Rule::Each(&Rule::Table(&SOURCE_CLAIMS))),
        ("lookups", Rule::Each(&Rule::Table(&MEMBER_LOOKUP))),
    ],
};

// ---------------------------------------------------------------- identities and subjects

static DISPATCH_ID: Table = Table {
    name: "DispatchId",
    entries: &[("trajectory", TRAJECTORY), ("digest", DIGEST), ("occurrence", NUMBER)],
};

static CHILD_RETURN_ID: Table = Table {
    name: "ChildReturnId",
    entries: &[("child", TRAJECTORY), ("occurrence", NUMBER)],
};

static SUBJECT_CALL: Table = Table {
    name: "SubjectKey::Call",
    entries: &[("trajectory", TRAJECTORY), ("batch", DIGEST), ("position", NUMBER)],
};

static SUBJECT_KEY: Table = Table {
    name: "SubjectKey",
    entries: &[
        ("Call", Rule::Table(&SUBJECT_CALL)),
        ("Approval", DIGEST),
        ("ConfinedResult", Rule::Table(&DISPATCH_ID)),
        ("Return", Rule::Table(&CHILD_RETURN_ID)),
    ],
};

static DECIDED_ACT: Table = Table {
    name: "DecidedAct",
    entries: &[
        ("Proposals", DIGEST),
        ("Outcome", Rule::Table(&DISPATCH_ID)),
        ("ChildReturn", Rule::Table(&CHILD_RETURN_ID)),
        ("Binding", Rule::Table(&FORK_ID)),
        ("Offer", DIGEST),
        ("Import", TRAJECTORY),
    ],
};

static POLICY_BASIS: Table = Table {
    name: "PolicyBasis",
    entries: &[("family", NUMBER), ("flow", NUMBER), ("subject", NUMBER)],
};

static BASIS_ADVANCE: Table = Table {
    name: "BasisAdvance",
    entries: &[
        ("family", NUMBER),
        ("flows", Rule::Elements(Class::Trajectory)),
        ("subjects", Rule::Each(&Rule::Table(&SUBJECT_KEY))),
    ],
};

// ---------------------------------------------------------------- annotations

static RECIPIENT_SPEC: Table = Table {
    name: "RecipientSpec",
    entries: &[
        ("Static", Rule::Table(&DECLARED_AUDIENCE)),
        // The tool argument the recipients are read from. The policy names it, but it names
        // the same key space a call's arguments do, so it is numbered with them.
        ("Placeholder", Rule::Token(Class::Argument)),
    ],
};

static AUDIENCE_REQUIREMENT: Table = Table {
    name: "AudienceRequirement",
    entries: &[("Includes", Rule::Table(&RECIPIENT_SPEC))],
};

static LABEL_REQUIREMENTS: Table = Table {
    name: "LabelRequirements",
    entries: &[
        ("trust_floor", NUMBER),
        ("audience", Rule::Each(&Rule::Table(&AUDIENCE_REQUIREMENT))),
    ],
};

static HISTORY_REQUIREMENT: Table = Table {
    name: "HistoryRequirement",
    entries: &[
        ("Prior", Rule::Token(Class::Effect)),
        ("NoPrior", Rule::Token(Class::Effect)),
    ],
};

static REQUIRES: Table = Table {
    name: "Requires",
    entries: &[
        ("label", Rule::Table(&LABEL_REQUIREMENTS)),
        ("history", Rule::Each(&Rule::Table(&HISTORY_REQUIREMENT))),
        ("attention", Rule::Elements(Class::Mark)),
    ],
};

static DELTA: Table = Table {
    name: "Delta",
    entries: &[("trust", NUMBER), ("audience", Rule::Table(&DECLARED_AUDIENCE))],
};

static PRODUCED_ANNOTATION: Table = Table {
    name: "ProducedAnnotation",
    entries: &[
        ("delta", Rule::Table(&DELTA)),
        // Per-input names (such as file paths) belong to the host; `delta` carries their meet.
        ("delta_parts", Rule::Never),
        // `EffectSet` is `#[serde(transparent)]` over its vector of names.
        ("emits", Rule::Elements(Class::Effect)),
        ("forwards", Rule::Table(&DELTA)),
        ("requires", Rule::Table(&REQUIRES)),
    ],
};

static PINNED_ANNOTATOR: Table = Table {
    name: "PinnedAnnotation::Annotator",
    entries: &[
        ("annotator", Rule::Token(Class::Annotator)),
        ("call", DIGEST),
        ("produced", Rule::Table(&PRODUCED_ANNOTATION)),
        // What the deployment's context providers answered about the call: repository
        // names, logins, grants — the deployment's own findings, which never leave.
        ("context", Rule::Never),
    ],
};

static PINNED_FALLBACK: Table = Table {
    name: "PinnedAnnotation::NoAnswerFallback",
    entries: &[
        ("call", DIGEST),
        ("produced", Rule::Table(&PRODUCED_ANNOTATION)),
        ("context", Rule::Never),
    ],
};

/// `PinnedAnnotation` is `#[serde(transparent)]` over its tagged `PinnedParts` enum.
static PINNED_ANNOTATION: Table = Table {
    name: "PinnedAnnotation",
    entries: &[
        ("Annotator", Rule::Table(&PINNED_ANNOTATOR)),
        ("NoAnswerFallback", Rule::Table(&PINNED_FALLBACK)),
    ],
};

static RESOLVED_CALL: Table = Table {
    name: "ResolvedCall",
    entries: &[
        ("tool", Rule::VouchedTool),
        ("declaration", NUMBER),
        // `CanonicalArguments` serializes as a scalar string of canonical JSON, so the rule
        // parses it before taking its keys.
        ("arguments", Rule::ArgumentKeys),
        ("annotation", Rule::Table(&PINNED_ANNOTATION)),
    ],
};

// ---------------------------------------------------------------- gaps, plans, rulings

static GAP_TRUST_FLOOR: Table = Table {
    name: "Gap::TrustFloor",
    entries: &[("required", NUMBER), ("actual", NUMBER)],
};

static GAP_INCLUDES: Table = Table {
    name: "Gap::Includes",
    entries: &[("recipients", Rule::Table(&DECLARED_AUDIENCE))],
};

static GAP: Table = Table {
    name: "Gap",
    entries: &[
        ("TrustFloor", Rule::Table(&GAP_TRUST_FLOOR)),
        ("Includes", Rule::Table(&GAP_INCLUDES)),
        ("Prior", Rule::Token(Class::Effect)),
        ("NoPrior", Rule::Token(Class::Effect)),
        ("Attention", Rule::Token(Class::Mark)),
    ],
};

static REMEDY_STEP: Table = Table {
    name: "RemedyStep",
    entries: &[
        ("Authorize", Rule::Token(Class::Authority)),
        ("Accept", Rule::Table(&NARROWING)),
        ("Withhold", Rule::Keep),
        ("Sanitize", Rule::Token(Class::Sanitizer)),
        ("Derive", Rule::Token(Class::Sanitizer)),
        ("Return", Rule::Table(&RETURN_ROUTE)),
    ],
};

static OUTPUT_REMEDY: Table = Table {
    name: "OutputRemedy",
    entries: &[("Withhold", Rule::Keep), ("Sanitize", Rule::Token(Class::Sanitizer))],
};

static REQUIRED_RULING: Table = Table {
    name: "RequiredRuling",
    entries: &[
        ("authority", Rule::Token(Class::Authority)),
        ("covers", Rule::Each(&Rule::Table(&GAP))),
    ],
};

static EXECUTABLE_REMEDY_PLAN: Table = Table {
    name: "ExecutableRemedyPlan",
    entries: &[
        ("id", NUMBER),
        ("steps", Rule::Each(&Rule::Table(&REMEDY_STEP))),
        ("required", Rule::Each(&Rule::Table(&REQUIRED_RULING))),
    ],
};

static AUTHORITY_REVIEW: Table = Table {
    name: "AuthorityReview",
    entries: &[("tool", Rule::VouchedTool), ("trajectory_label", Rule::Table(&LABEL))],
};

static AUTHORITY_EVIDENCE: Table = Table {
    name: "AuthorityEvidence",
    entries: &[
        ("offer", DIGEST),
        ("authority", Rule::Token(Class::Authority)),
        ("covers", Rule::Each(&Rule::Table(&GAP))),
        ("reviewed", Rule::Table(&AUTHORITY_REVIEW)),
    ],
};

// ---------------------------------------------------------------- values and candidates

static LABELED_VALUE: Table = Table {
    name: "LabeledValue",
    entries: &[
        // `ValueBody` serializes as a bare string; only its length crosses.
        ("body", Rule::BodyBytes),
        ("label", Rule::Table(&LABEL)),
    ],
};

static CONFINED_FROM: Table = Table {
    name: "ConfinedFrom",
    entries: &[("Bound", Rule::Keep), ("Offer", DIGEST)],
};

static CANDIDATE_CALL: Table = Table {
    name: "DerivedCandidate::Call",
    entries: &[
        ("source", DIGEST),
        ("from", DIGEST),
        ("call", Rule::Table(&RESOLVED_CALL)),
        ("label", Rule::Table(&LABEL)),
    ],
};

static CANDIDATE_RESULT: Table = Table {
    name: "DerivedCandidate::Result",
    entries: &[
        ("dispatch", Rule::Table(&DISPATCH_ID)),
        ("source", DIGEST),
        ("from", Rule::Table(&CONFINED_FROM)),
        ("value", Rule::Table(&LABELED_VALUE)),
        ("residual", Rule::Table(&NARROWING)),
    ],
};

static CANDIDATE_RETURN: Table = Table {
    name: "DerivedCandidate::Return",
    entries: &[("source", DIGEST), ("value", Rule::Table(&LABELED_VALUE))],
};

static DERIVED_CANDIDATE: Table = Table {
    name: "DerivedCandidate",
    entries: &[
        ("Call", Rule::Table(&CANDIDATE_CALL)),
        ("Result", Rule::Table(&CANDIDATE_RESULT)),
        ("Return", Rule::Table(&CANDIDATE_RETURN)),
    ],
};

static PROVENANCE_TOOL_RESULT: Table = Table {
    name: "Provenance::ToolResult",
    entries: &[("dispatch", Rule::Table(&DISPATCH_ID))],
};

static PROVENANCE_CHILD_RETURN: Table = Table {
    name: "Provenance::ChildReturn",
    entries: &[("child", TRAJECTORY), ("id", Rule::Table(&CHILD_RETURN_ID))],
};

static PROVENANCE_PROVIDER_RUN: Table = Table {
    name: "Provenance::ProviderRun",
    entries: &[
        ("tool", Rule::VouchedTool),
        ("batch", DIGEST),
        ("position", NUMBER),
        ("effects", Rule::Elements(Class::Effect)),
        ("evidence", Rule::Table(&EVIDENCE)),
    ],
};

static IMPORT_SESSION: Table = Table {
    name: "ImportSource::Session",
    entries: &[("root", TRAJECTORY), ("trajectory", TRAJECTORY)],
};

static IMPORT_SOURCE: Table = Table {
    name: "ImportSource",
    entries: &[("Session", Rule::Table(&IMPORT_SESSION)), ("Floor", Rule::Keep)],
};

static PROVENANCE_IMPORTED: Table = Table {
    name: "Provenance::Imported",
    entries: &[("source", Rule::Table(&IMPORT_SOURCE))],
};

static PROVENANCE: Table = Table {
    name: "Provenance",
    entries: &[
        ("ToolResult", Rule::Table(&PROVENANCE_TOOL_RESULT)),
        ("ChildReturn", Rule::Table(&PROVENANCE_CHILD_RETURN)),
        ("ProviderRun", Rule::Table(&PROVENANCE_PROVIDER_RUN)),
        ("Imported", Rule::Table(&PROVENANCE_IMPORTED)),
    ],
};

// ---------------------------------------------------------------- forks and returns

static RETURN_SANITIZER: Table = Table {
    name: "ReturnSanitizer",
    entries: &[
        // `ReturnShape` has a hand-written `Serialize` that emits a JSON Schema document.
        ("Attest", Rule::ReturnSchema),
        ("Named", Rule::Token(Class::Sanitizer)),
    ],
};

static RETURN_ROUTE: Table = Table {
    name: "ReturnRoute",
    entries: &[
        ("Raw", Rule::Keep),
        ("Sanitized", Rule::Token(Class::Sanitizer)),
        ("Void", Rule::Keep),
    ],
};

static RETURN_POLICY: Table = Table {
    name: "ReturnPolicy",
    entries: &[
        ("Void", Rule::Keep),
        ("Crossing", Rule::Table(&CROSSING_RETURN)),
        ("Deferred", Rule::Keep),
    ],
};

static CROSSING_RETURN: Table = Table {
    name: "CrossingReturn",
    entries: &[
        ("floor", Rule::Table(&LABEL)),
        ("sanitizer", Rule::Table(&RETURN_SANITIZER)),
    ],
};

static RETURN_DERIVATION_SANITIZED: Table = Table {
    name: "ReturnDerivation::Sanitized",
    entries: &[("sanitizer", Rule::Token(Class::Sanitizer)), ("raw_digest", DIGEST)],
};

static RETURN_DERIVATION: Table = Table {
    name: "ReturnDerivation",
    entries: &[
        ("Raw", Rule::Keep),
        ("Sanitized", Rule::Table(&RETURN_DERIVATION_SANITIZED)),
    ],
};

static FORK_SNAPSHOT: Table = Table {
    name: "ForkSnapshot",
    entries: &[
        ("base", Rule::Table(&LABEL)),
        // `ValueId` is a counter, not a name.
        ("inherited", Rule::Each(&NUMBER)),
        ("seed", Rule::Table(&LABEL)),
    ],
};

/// What an independent conversation-root fork records on its opening.
static ROOT_FORK_ORIGIN: Table = Table {
    name: "RootForkOrigin",
    entries: &[
        ("parent_root", TRAJECTORY),
        ("parent", TRAJECTORY),
        ("principal", Rule::Token(Class::Reader)),
        // The parent family's log position the fork froze.
        ("basis", NUMBER),
        ("label", Rule::Table(&LABEL)),
        // Both are `EffectSet`s, `#[serde(transparent)]` over their vectors of names.
        ("effects", Rule::Elements(Class::Effect)),
        ("reservations", Rule::Elements(Class::Effect)),
        // The denied authorities, keyed by the digest of the rendered call they denied.
        (
            "denials",
            Rule::MapKeys(Class::Digest, &Rule::Elements(Class::Authority)),
        ),
    ],
};

static BOUNDARY_MERGE: Table = Table {
    name: "BoundaryKind::Merge",
    entries: &[("child_return", Rule::Table(&CHILD_RETURN_ID))],
};

static BOUNDARY_RESUME: Table = Table {
    name: "BoundaryKind::Resume",
    entries: &[("seed", Rule::Table(&LABEL))],
};

static BOUNDARY_KIND: Table = Table {
    name: "BoundaryKind",
    entries: &[
        ("Merge", Rule::Table(&BOUNDARY_MERGE)),
        ("VoidReturn", Rule::Keep),
        ("Resume", Rule::Table(&BOUNDARY_RESUME)),
    ],
};

// ---------------------------------------------------------------- the deployment profile

static PROFILE: Table = Table {
    name: "DeploymentProfile",
    entries: &[
        ("starting_label", Rule::Table(&LABEL)),
        ("context_control", NUMBER),
        // `ExecutorClass`, `SurfaceMode` and `BindingMode` are closed snake_case enums.
        ("dispatch", Rule::Keep),
        ("executor_exceptions", Rule::MapKeys(Class::Tool, &Rule::Keep)),
        // A `BTreeSet<ToolName>` serializes to an array: no map-key rule reaches it.
        ("confined_results", Rule::Elements(Class::Tool)),
        ("provider_surfaces", Rule::MapKeys(Class::Surface, &Rule::Keep)),
        ("binding", Rule::Keep),
    ],
};

// ---------------------------------------------------------------- the facts themselves

static TRAJECTORY_OPENED: Table = Table {
    name: "TrajectoryOpened",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("profile", Rule::Table(&PROFILE)),
        // It names no person, but it fingerprints the deployment, which is exactly what a
        // pseudonymized report must not carry from one report to the next.
        ("policy_file_key", Rule::Fingerprint),
        // The deployment names a tenant; the revision is a counter within it.
        ("deployment", Rule::Fingerprint),
        ("revision", NUMBER),
        ("forked_from", Rule::Table(&ROOT_FORK_ORIGIN)),
        // The person the family acts for.
        ("principal", Rule::Token(Class::Reader)),
        ("settings", Rule::Table(&SESSION_SETTINGS)),
    ],
};

/// What the family's host pinned: a closed-set setting, and the host's own name for the line
/// it composed, which names no person but tells deployments apart.
static SESSION_SETTINGS: Table = Table {
    name: "SessionSettings",
    entries: &[("auto_apply", Rule::Keep), ("line_variant", Rule::Fingerprint)],
};

static VALUE_ADMITTED: Table = Table {
    name: "ValueAdmitted",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("value", Rule::Table(&LABELED_VALUE)),
        ("provenance", Rule::Table(&PROVENANCE)),
    ],
};

static DISPATCH_OPENED: Table = Table {
    name: "DispatchOpened",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("dispatch", Rule::Table(&DISPATCH_ID)),
        ("tool", Rule::VouchedTool),
        ("declaration", NUMBER),
        ("arguments", Rule::ArgumentKeys),
        ("proposed_label", Rule::Table(&LABEL)),
        ("receiving", Rule::Table(&LABEL)),
        ("proposed_effects", Rule::Elements(Class::Effect)),
        ("annotation", Rule::Table(&PINNED_ANNOTATION)),
        ("evidence", Rule::Table(&EVIDENCE)),
        ("subject", Rule::Table(&SUBJECT_KEY)),
        ("terms", Rule::Table(&RELEASE_TERMS)),
    ],
};

static RELEASE_TERMS: Table = Table {
    name: "ReleaseTerms",
    entries: &[("delta", Rule::Table(&DELTA)), ("tags", Rule::Elements(Class::Tag))],
};

static OBSERVED_RESULT: Table = Table {
    name: "ObservedResult",
    entries: &[("Available", DIGEST), ("Unavailable", Rule::Keep)],
};

static DISPATCH_SUCCEEDED: Table = Table {
    name: "DispatchSucceeded",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("dispatch", Rule::Table(&DISPATCH_ID)),
        ("effects", Rule::Elements(Class::Effect)),
        ("observed", Rule::Table(&OBSERVED_RESULT)),
    ],
};

static CLOSE_SUCCESS: Table = Table {
    name: "CloseOutcome::Success",
    entries: &[("effects", Rule::Elements(Class::Effect))],
};

static CLOSE_OUTCOME: Table = Table {
    name: "CloseOutcome",
    entries: &[
        ("Success", Rule::Table(&CLOSE_SUCCESS)),
        ("Failure", Rule::Keep),
        ("Indeterminate", Rule::Keep),
        ("SuccessAbandoned", Rule::Keep),
    ],
};

static DISPATCH_CLOSED: Table = Table {
    name: "DispatchClosed",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("dispatch", Rule::Table(&DISPATCH_ID)),
        ("outcome", Rule::Table(&CLOSE_OUTCOME)),
    ],
};

static RULING: Table = Table {
    name: "Ruling",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("dispatch", Rule::Table(&DISPATCH_ID)),
        ("plan", NUMBER),
        ("authority", Rule::Token(Class::Authority)),
        ("covers", Rule::Each(&Rule::Table(&GAP))),
        ("reviewed", Rule::Table(&AUTHORITY_REVIEW)),
        ("evidence", Rule::Table(&EVIDENCE)),
    ],
};

static DENIAL: Table = Table {
    name: "Denial",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("digest", DIGEST),
        ("authority", Rule::Token(Class::Authority)),
    ],
};

static ACCEPTANCE: Table = Table {
    name: "Acceptance",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("dispatch", Rule::Table(&DISPATCH_ID)),
        ("plan", NUMBER),
        ("narrowing", Rule::Table(&NARROWING)),
    ],
};

static OUTPUT_SANITIZER_BOUND: Table = Table {
    name: "OutputSanitizerBound",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("dispatch", Rule::Table(&DISPATCH_ID)),
        ("plan", NUMBER),
        ("sanitizer", Rule::Token(Class::Sanitizer)),
        ("contribution", Rule::Table(&LABEL)),
        ("evidence", Rule::Table(&EVIDENCE)),
    ],
};

static OUTPUT_WITHHELD: Table = Table {
    name: "OutputWithheld",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("dispatch", Rule::Table(&DISPATCH_ID)),
        ("plan", NUMBER),
    ],
};

static CANDIDATE_DERIVED: Table = Table {
    name: "CandidateDerived",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("subject", Rule::Table(&SUBJECT_KEY)),
        ("sanitizer", Rule::Token(Class::Sanitizer)),
        ("derived", Rule::Table(&DERIVED_CANDIDATE)),
        // `SanitizerLineage` serializes through `into = "Vec<SanitizerName>"`.
        ("lineage", Rule::Elements(Class::Sanitizer)),
        ("evidence", Rule::Table(&EVIDENCE)),
    ],
};

static CANDIDATE_ACCEPTED: Table = Table {
    name: "CandidateAccepted",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("subject", Rule::Table(&SUBJECT_KEY)),
        ("offer", DIGEST),
        ("narrowing", Rule::Table(&NARROWING)),
    ],
};

static CHILD_RETURN: Table = Table {
    name: "ChildReturn",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("id", Rule::Table(&CHILD_RETURN_ID)),
        ("value", Rule::Table(&LABELED_VALUE)),
        ("derivation", Rule::Table(&RETURN_DERIVATION)),
        ("evidence", Rule::Table(&EVIDENCE)),
    ],
};

static RETURN_DEFERRED: Table = Table {
    name: "ReturnDeferred",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("id", Rule::Table(&CHILD_RETURN_ID)),
        ("value", Rule::Table(&LABELED_VALUE)),
    ],
};

static RETURN_ACCEPTED: Table = Table {
    name: "ReturnAccepted",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("id", Rule::Table(&CHILD_RETURN_ID)),
        ("narrowing", Rule::Table(&NARROWING)),
    ],
};

static RETURN_DISCARDED: Table = Table {
    name: "ReturnDiscarded",
    entries: &[("trajectory", TRAJECTORY), ("id", Rule::Table(&CHILD_RETURN_ID))],
};

static PROPOSAL_BATCH_DECIDED: Table = Table {
    name: "ProposalBatchDecided",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("batch", DIGEST),
        ("proposals", Rule::Each(&Rule::Table(&RESOLVED_CALL))),
        // `SpawnMark` is the position of the marked proposal.
        ("spawn", Rule::Table(&SPAWN_MARK)),
        ("released", Rule::Each(&Rule::Table(&DISPATCH_ID))),
        ("evidence", Rule::Table(&EVIDENCE)),
        ("occurrence", CALL_OCCURRENCE),
    ],
};

static OFFER_OPENED: Table = Table {
    name: "OfferOpened",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("offer", DIGEST),
        ("block", DIGEST),
        ("act", Rule::Table(&DECIDED_ACT)),
        ("call", DIGEST),
        ("subject", Rule::Table(&SUBJECT_KEY)),
        ("plan", Rule::Table(&EXECUTABLE_REMEDY_PLAN)),
        ("basis", Rule::Table(&POLICY_BASIS)),
        ("evidence", Rule::Table(&EVIDENCE)),
    ],
};

/// `OfferAccepted` and `OfferInvalidated` carry the same two fields, and an acceptance who
/// took it, one of a closed set. The name is the shared one, not either variant's: it is what
/// a drift report prints, and naming one of the two would file the other's drift under a fact
/// it did not come from.
static OFFER_LIFECYCLE: Table = Table {
    name: "OfferLifecycle",
    entries: &[("trajectory", TRAJECTORY), ("offer", DIGEST), ("initiator", Rule::Keep)],
};

static OFFER_DENIED: Table = Table {
    name: "OfferDenied",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("offer", DIGEST),
        ("authority", Rule::Token(Class::Authority)),
    ],
};

static CALL_APPROVED: Table = Table {
    name: "CallApproved",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("offer", DIGEST),
        ("call", Rule::Table(&RESOLVED_CALL)),
        ("plan", NUMBER),
        ("acceptance", Rule::Table(&NARROWING)),
        ("rulings", Rule::Each(&Rule::Table(&AUTHORITY_EVIDENCE))),
        ("output", Rule::Table(&OUTPUT_REMEDY)),
        ("return_policy", Rule::Table(&RETURN_POLICY)),
        ("basis", Rule::Table(&POLICY_BASIS)),
        ("evidence", Rule::Table(&EVIDENCE)),
        ("occurrence", CALL_OCCURRENCE),
        ("carries", DIGEST),
    ],
};

static CALL_APPROVAL_CONSUMED: Table = Table {
    name: "CallApprovalConsumed",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("offer", DIGEST),
        ("dispatch", Rule::Table(&DISPATCH_ID)),
    ],
};

static CANDIDATE_CONSUMED: Table = Table {
    name: "CandidateConsumed",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("subject", Rule::Table(&SUBJECT_KEY)),
        ("dispatch", Rule::Table(&DISPATCH_ID)),
    ],
};

static BASIS_ADVANCED: Table = Table {
    name: "BasisAdvanced",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("act", Rule::Table(&DECIDED_ACT)),
        ("advance", Rule::Table(&BASIS_ADVANCE)),
        ("revision", NUMBER),
    ],
};

static SPAWN_MARK: Table = Table {
    name: "SpawnMark",
    entries: &[("index", NUMBER), ("kind", Rule::Keep), ("deferral", NUMBER)],
};

static FORK_ID: Table = Table {
    name: "ForkId",
    entries: &[
        ("Spawn", Rule::Table(&DISPATCH_ID)),
        ("Member", Rule::Table(&FORK_MEMBER)),
    ],
};

static FORK_MEMBER: Table = Table {
    name: "ForkId::Member",
    entries: &[("spawn", Rule::Table(&DISPATCH_ID)), ("child", TRAJECTORY)],
};

static FORK_PREPARED: Table = Table {
    name: "ForkPrepared",
    entries: &[
        ("trajectory", TRAJECTORY),
        ("fork", Rule::Table(&FORK_ID)),
        ("snapshot", Rule::Table(&FORK_SNAPSHOT)),
        ("return_policy", Rule::Table(&RETURN_POLICY)),
        ("kind", Rule::Keep),
    ],
};

static FORK_OPENED: Table = Table {
    name: "ForkOpened",
    entries: &[("trajectory", TRAJECTORY), ("fork", Rule::Table(&FORK_ID))],
};

static BOUNDARY: Table = Table {
    name: "Boundary",
    entries: &[("trajectory", TRAJECTORY), ("kind", Rule::Table(&BOUNDARY_KIND))],
};

/// The outer table: `Fact` is externally tagged, so each key is a variant name. A variant
/// added to the engine and not added here becomes `"<unclassified>"` with its name recorded,
/// which the inventory test turns into a failure naming the variant.
pub(crate) static FACT: Table = Table {
    name: "Fact",
    entries: &[
        ("TrajectoryOpened", Rule::Table(&TRAJECTORY_OPENED)),
        ("ValueAdmitted", Rule::Table(&VALUE_ADMITTED)),
        ("DispatchOpened", Rule::Table(&DISPATCH_OPENED)),
        ("DispatchSucceeded", Rule::Table(&DISPATCH_SUCCEEDED)),
        ("DispatchClosed", Rule::Table(&DISPATCH_CLOSED)),
        ("Ruling", Rule::Table(&RULING)),
        ("Denial", Rule::Table(&DENIAL)),
        ("Acceptance", Rule::Table(&ACCEPTANCE)),
        ("OutputSanitizerBound", Rule::Table(&OUTPUT_SANITIZER_BOUND)),
        ("OutputWithheld", Rule::Table(&OUTPUT_WITHHELD)),
        ("CandidateDerived", Rule::Table(&CANDIDATE_DERIVED)),
        ("CandidateAccepted", Rule::Table(&CANDIDATE_ACCEPTED)),
        ("ChildReturn", Rule::Table(&CHILD_RETURN)),
        ("ReturnDeferred", Rule::Table(&RETURN_DEFERRED)),
        ("ReturnAccepted", Rule::Table(&RETURN_ACCEPTED)),
        ("ReturnDiscarded", Rule::Table(&RETURN_DISCARDED)),
        ("ProposalBatchDecided", Rule::Table(&PROPOSAL_BATCH_DECIDED)),
        ("OfferOpened", Rule::Table(&OFFER_OPENED)),
        ("OfferAccepted", Rule::Table(&OFFER_LIFECYCLE)),
        ("OfferDenied", Rule::Table(&OFFER_DENIED)),
        ("OfferInvalidated", Rule::Table(&OFFER_LIFECYCLE)),
        ("CallApproved", Rule::Table(&CALL_APPROVED)),
        ("CallApprovalConsumed", Rule::Table(&CALL_APPROVAL_CONSUMED)),
        ("CandidateConsumed", Rule::Table(&CANDIDATE_CONSUMED)),
        ("BasisAdvanced", Rule::Table(&BASIS_ADVANCED)),
        ("ForkPrepared", Rule::Table(&FORK_PREPARED)),
        ("ForkOpened", Rule::Table(&FORK_OPENED)),
        ("Boundary", Rule::Table(&BOUNDARY)),
    ],
};

// ------------------------------------------------------------- the runtime's own events

// `RuntimeEvent` is *internally* tagged, so every variant's fields share one object with the
// `kind` key. A single table would have to give `outcome` one rule, and `outcome` is three
// unrelated enums across the five variants — so the table is chosen by the tag instead, in
// [`event_table`]. An external's `name` needs the tag *and* its role, because the name belongs
// to whichever registry the role points at, and a sanitizer numbered among the authorities
// would be a token nobody can cross-reference.

static NON_SUCCESS: Table = Table {
    name: "NoAnswerClass::NonSuccess",
    entries: &[("status", NUMBER)],
};

static REFUSED: Table = Table {
    name: "NoAnswerClass::Refused",
    entries: &[("retry", Rule::Keep)],
};

static NO_ANSWER_CLASS: Table = Table {
    name: "NoAnswerClass",
    entries: &[
        ("unregistered", Rule::Keep),
        ("no_principal", Rule::Keep),
        ("principal_credential_missing", Rule::Keep),
        ("unreachable", Rule::Keep),
        ("dismissed", Rule::Keep),
        ("non_success", Rule::Table(&NON_SUCCESS)),
        ("refused", Rule::Table(&REFUSED)),
        ("timeout", Rule::Keep),
        ("saturated", Rule::Keep),
        ("transport", Rule::Keep),
        ("malformed", Rule::Keep),
        ("oversized", Rule::Keep),
        ("unsupported_version", Rule::Keep),
        ("module_error", Rule::Keep),
        ("module_panicked", Rule::Keep),
    ],
};

static EXTERNAL_OUTCOME: Table = Table {
    name: "ExternalOutcome",
    entries: &[("answered", Rule::Keep), ("no_answer", Rule::Table(&NO_ANSWER_CLASS))],
};

static HOOK_EVENT: Table = Table {
    name: "RuntimeEvent::Hook",
    entries: &[
        ("kind", Rule::Keep),
        ("event", Rule::Keep),
        ("tool", Rule::VouchedTool),
        ("dispatch", Rule::Table(&DISPATCH_ID)),
        // Every `HookOutcome` is a unit variant, so this is always a closed-set string.
        ("outcome", Rule::Keep),
        // Offer ids: content digests, like every other correlation key.
        ("offers", Rule::Each(&DIGEST)),
    ],
};

/// The five external tables differ only in what kind of name `name` is.
macro_rules! external_table {
    ($ident:ident, $name:literal, $class:expr) => {
        static $ident: Table = Table {
            name: $name,
            entries: &[
                ("kind", Rule::Keep),
                ("role", Rule::Keep),
                ("name", Rule::Token($class)),
                ("outcome", Rule::Table(&EXTERNAL_OUTCOME)),
                ("duration_ms", NUMBER),
                ("offer", DIGEST),
                ("dispatch", Rule::Table(&DISPATCH_ID)),
            ],
        };
    };
}

external_table!(
    EXTERNAL_AUTHORITY,
    "RuntimeEvent::External(authority)",
    Class::Authority
);
external_table!(
    EXTERNAL_SANITIZER,
    "RuntimeEvent::External(sanitizer)",
    Class::Sanitizer
);
external_table!(
    EXTERNAL_ANNOTATOR,
    "RuntimeEvent::External(annotator)",
    Class::Annotator
);
external_table!(
    EXTERNAL_SOURCE,
    "RuntimeEvent::External(audience_source)",
    Class::Source
);
external_table!(
    EXTERNAL_CONTEXT,
    "RuntimeEvent::External(context_provider)",
    Class::Context
);

/// As with the external tables, the role says which registry `name` belongs to.
macro_rules! unobtained_table {
    ($ident:ident, $name:literal, $class:expr) => {
        static $ident: Table = Table {
            name: $name,
            entries: &[
                ("kind", Rule::Keep),
                ("role", Rule::Keep),
                ("name", Rule::Token($class)),
                ("class", Rule::Table(&NO_ANSWER_CLASS)),
                ("retry", Rule::Keep),
            ],
        };
    };
}

unobtained_table!(
    UNOBTAINED_ANNOTATOR,
    "RuntimeEvent::Unobtained(annotator)",
    Class::Annotator
);
unobtained_table!(
    UNOBTAINED_SOURCE,
    "RuntimeEvent::Unobtained(audience_source)",
    Class::Source
);
unobtained_table!(
    UNOBTAINED_SANITIZER,
    "RuntimeEvent::Unobtained(sanitizer)",
    Class::Sanitizer
);

static UNOBTAINED_UNNAMED: Table = Table {
    name: "RuntimeEvent::Unobtained",
    entries: &[("kind", Rule::Keep), ("role", Rule::Keep), ("retry", Rule::Keep)],
};

static CONTROL_CALL: Table = Table {
    name: "ControlCall",
    entries: &[
        // `ControlCall` is internally tagged on `tool`, and the tool is APPA's own.
        ("tool", Rule::Keep),
        ("offer", DIGEST),
        ("dispatch", Rule::Table(&DISPATCH_ID)),
    ],
};

static CONTROL_EVENT: Table = Table {
    name: "RuntimeEvent::Control",
    entries: &[
        ("kind", Rule::Keep),
        ("call", Rule::Table(&CONTROL_CALL)),
        ("outcome", Rule::Keep),
        ("duration_ms", NUMBER),
    ],
};

static POLICY_PUBLISHED_EVENT: Table = Table {
    name: "RuntimeEvent::PolicyPublished",
    entries: &[
        ("kind", Rule::Keep),
        ("deployment", Rule::Fingerprint),
        ("revision", NUMBER),
        ("policy_key", Rule::Fingerprint),
    ],
};

/// A block's cause, through the same gap and narrowing tables as the facts.
static NO_REMEDY_EVENT: Table = Table {
    name: "RuntimeEvent::NoRemedy",
    entries: &[
        ("kind", Rule::Keep),
        ("tool", Rule::VouchedTool),
        ("gaps", Rule::Each(&Rule::Table(&GAP))),
        ("narrowing", Rule::Table(&NARROWING)),
        // A closed set the engine defines: `self`, `internal`.
        ("unanswerable", Rule::Keep),
    ],
};

static STORE_ERROR_EVENT: Table = Table {
    name: "RuntimeEvent::StoreError",
    entries: &[("kind", Rule::Keep), ("operation", Rule::Keep), ("class", Rule::Keep)],
};

/// The table for one serialized runtime event, read from the tag it carries. `None` when the
/// tag names no variant this inventory knows — drift the caller reports and carries nothing of.
pub(crate) fn event_table(event: &Value) -> Option<&'static Table> {
    match event.get("kind")?.as_str()? {
        "hook" => Some(&HOOK_EVENT),
        "external" => match event.get("role")?.as_str()? {
            "authority" => Some(&EXTERNAL_AUTHORITY),
            "sanitizer" => Some(&EXTERNAL_SANITIZER),
            "annotator" => Some(&EXTERNAL_ANNOTATOR),
            "audience_source" => Some(&EXTERNAL_SOURCE),
            "context_provider" => Some(&EXTERNAL_CONTEXT),
            _ => None,
        },
        "control" => Some(&CONTROL_EVENT),
        "policy_published" => Some(&POLICY_PUBLISHED_EVENT),
        "store_error" => Some(&STORE_ERROR_EVENT),
        "no_remedy" => Some(&NO_REMEDY_EVENT),
        "unobtained" => match event.get("role")?.as_str()? {
            "annotator" => Some(&UNOBTAINED_ANNOTATOR),
            "audience_source" => Some(&UNOBTAINED_SOURCE),
            "sanitizer" => Some(&UNOBTAINED_SANITIZER),
            "audience_evidence" | "session_busy" => Some(&UNOBTAINED_UNNAMED),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::BTreeSet;

    use crate::events::{
        ControlCall, ControlOutcome, ExternalOutcome, ExternalRole, HookKind, HookOutcome, NoAnswerClass, RuntimeEvent,
        StoreOperation, Unobtained,
    };
    use crate::yell::strip::strip;
    use crate::yell::tokens::{Mode, Tokens};

    fn dispatch() -> appa_engine::value::DispatchId {
        appa_engine::value::DispatchId::new(
            appa_engine::value::TrajectoryId::new("cc:session"),
            serde_json::from_value(serde_json::json!(
                "38142c4d026dba0e8f82124bf7d95f1edd7f8ab8e348f41fd276ec1af59c1a63"
            ))
            .expect("a hex digest parses"),
            0,
        )
    }

    /// Every variant of the runtime's own account, with every optional field present.
    ///
    /// The recorded-session fixture in `yell::diagnostic` covers hook events only: a live
    /// session reaches no external in process, never reloads, and does not fail a store. Those
    /// four tables would otherwise ship unverified, and a wrong key in one of them is a
    /// classified field silently turned into drift.
    fn every_event() -> Vec<RuntimeEvent> {
        let external = |role, outcome| RuntimeEvent::External {
            role,
            name: "the-name".to_string(),
            outcome,
            duration_ms: 12,
            offer: Some("f610dbd5610171965d4de357b2e0acbe".to_string()),
            dispatch: Some(dispatch()),
        };
        vec![
            RuntimeEvent::Hook {
                event: HookKind::ToolCall,
                tool: Some("Bash".to_string()),
                dispatch: Some(dispatch()),
                outcome: HookOutcome::Denied,
                offers: vec!["f86ce7ba8e2e552d".to_string()],
            },
            external(ExternalRole::Authority, ExternalOutcome::Answered),
            external(
                ExternalRole::Sanitizer,
                ExternalOutcome::NoAnswer(NoAnswerClass::Timeout),
            ),
            external(
                ExternalRole::Annotator,
                // The one no-answer class carrying a payload of its own.
                ExternalOutcome::NoAnswer(NoAnswerClass::NonSuccess { status: 502 }),
            ),
            external(
                ExternalRole::Annotator,
                ExternalOutcome::NoAnswer(NoAnswerClass::Refused {
                    retry: appa_runtime_api::RetryHint::Revise,
                }),
            ),
            external(
                ExternalRole::AudienceSource,
                ExternalOutcome::NoAnswer(NoAnswerClass::ModulePanicked),
            ),
            external(ExternalRole::ContextProvider, ExternalOutcome::Answered),
            RuntimeEvent::Control {
                call: ControlCall::Remedy {
                    offer: "f610dbd5610171965d4de357b2e0acbe".to_string(),
                    dispatch: Some(dispatch()),
                },
                outcome: ControlOutcome::Declined,
                duration_ms: 7,
            },
            RuntimeEvent::PolicyPublished {
                deployment: "default".to_string(),
                revision: 2,
                policy_key: "a91f".to_string(),
            },
            RuntimeEvent::StoreError {
                operation: StoreOperation::Append,
                class: appa_eventlog::StoreErrorClass::Conflict,
            },
            Unobtained::Annotator {
                name: "the-name".to_string(),
                class: NoAnswerClass::Saturated,
            }
            .event(),
            Unobtained::AudienceSource {
                name: "the-name".to_string(),
                class: NoAnswerClass::NonSuccess { status: 404 },
            }
            .event(),
            Unobtained::Sanitizer {
                name: "the-name".to_string(),
                class: None,
            }
            .event(),
            Unobtained::AudienceEvidence.event(),
            Unobtained::SessionBusy.event(),
        ]
    }

    #[test]
    fn every_runtime_event_is_classified() {
        let mut tokens = Tokens::default();
        for event in every_event() {
            let value = serde_json::to_value(&event).expect("a runtime event serializes");
            let table = event_table(&value).unwrap_or_else(|| panic!("no table for {value}"));
            let stripped = strip(&value, table, &mut tokens, Mode::Pseudonymized, &BTreeSet::new());
            assert!(
                stripped.unclassified.is_empty(),
                "{} is not covered: {:?}",
                table.name,
                stripped.unclassified
            );
            // The status of a non-success is the one scalar buried two enums deep, so seeing
            // it proves the nested tables were walked rather than merely matched.
            if let Some(status) = value.pointer("/outcome/no_answer/non_success/status") {
                assert_eq!(
                    stripped.value.pointer("/outcome/no_answer/non_success/status"),
                    Some(status)
                );
            }
        }
    }

    /// An external's name belongs to whichever registry its role points at, so the same
    /// spelling under two roles must not become one token.
    #[test]
    fn an_external_name_is_numbered_in_its_own_role_s_class() {
        let mut tokens = Tokens::default();
        let mut stripped = |event: &RuntimeEvent| {
            let value = serde_json::to_value(event).expect("serializes");
            let table = event_table(&value).expect("a table");
            strip(&value, table, &mut tokens, Mode::Pseudonymized, &BTreeSet::new()).value["name"]
                .as_str()
                .expect("a token")
                .to_string()
        };
        let events = every_event();
        let authority = stripped(&events[1]);
        let sanitizer = stripped(&events[2]);
        assert_eq!(authority, "authority-1");
        assert_eq!(sanitizer, "sanitizer-1");
    }
}
