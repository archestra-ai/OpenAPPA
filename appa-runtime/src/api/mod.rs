//! The runtime API: `Runtime` and `Session` — the harness-agnostic
//! event model this crate declares.

mod analysis;
mod embedded;
mod host;
mod launch;
pub(crate) mod peer;
mod recorders;
mod session;
mod spawn_hold;

/// The fixture-only `Value` → raw-bytes helper, shared with the other
/// modules' test suites.
#[cfg(test)]
pub(crate) use session::raw;

use std::path::PathBuf;
use std::sync::Arc;

pub use crate::engine::{
    AuditEntry, AuditEvent, AuditLabel, DispatchOutcome, LabelSpelling, RemedyArguments, TrajectoryStatus,
};
pub use crate::events::{ExternalOutcome, ExternalRole, NoAnswerClass, NoRemedy};
pub use crate::external::Diagnostics;
pub use crate::transcriber::{ConsultBackend, ConsultContext, ConsultRecord, ConsultTranscriber};
pub use appa_engine::value::ImportSource;
pub use appa_runtime_api::{
    Actor, OfferedRemedy, OutcomeBody, PromptKey, ProposedCall, Review, SpawnBinding, SpawnKind, SpawnNaming, SpawnRef,
    ToolOutcome, TrajectoryId,
};
pub use embedded::{EmbeddedPeerArrival, EmbeddedPeerError, EmbeddedPeerId, EmbeddedPeerNotice, PeerReceive};
pub(crate) use launch::{Deciding, LaunchedStart};
pub use session::ImportRefusal;
pub(crate) use session::{LateOpen, Session, Stop, is_control_tool};

/// Why a host could not read a root's current status.
#[derive(Debug, thiserror::Error)]
pub enum StatusReadError {
    #[error("no log for root {root} exists")]
    UnknownRoot { root: String },
    #[error("the trajectory log could not be read: {0}")]
    Read(appa_eventlog::ReadError),
    #[error("the trajectory's opening policy could not be resolved: {0}")]
    Policy(String),
    #[error("the trajectory log could not be replayed: {0}")]
    Replay(String),
}

use crate::config::Config;
use crate::do_something::DoSomething;
use crate::elicit::Elicitation;
use crate::engine::{EngineRefusal, Liveness, PolicyEngine, RuntimeEngine};
use crate::external::{ConsultGates, ExternalServices};
#[cfg(feature = "daemon")]
use crate::yell;
use appa_engine::label::ReaderId;
use appa_engine::profile::PolicyFileKey;
use appa_engine::transition::ReturnDecision;
use appa_eventlog::{
    AheadAttempt, Backend, DeploymentName, EndKind, HostObservation, Log, LogStore, PolicyHead, PublishError,
    StoredLabel,
};
use appa_runtime_api::{Adapter, SessionSettings};
use host::{AheadState, Declared, HostState, host_actor, inventory_at};

/// One remedy offer as it is quoted and carried.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OfferId(pub String);

impl OfferId {
    /// Parses the fixed-width lowercase hexadecimal spelling the runtime renders in feedback.
    pub fn parse(value: &str) -> Result<Self, OfferIdRefusal> {
        if value.len() != 16 {
            return Err(OfferIdRefusal::WrongLength);
        }
        if !value.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(OfferIdRefusal::NotLowercaseHex);
        }
        Ok(Self(value.to_owned()))
    }
}

/// One decision on one deferred return, as the runtime quotes it to the parent that owns the
/// return: `ret-` and 16 lowercase hexadecimal characters, a spelling no offer id has. It
/// locates the decision and authorizes nothing; the owning trajectory's own call does.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReturnReference(String);

impl ReturnReference {
    const PREFIX: &'static str = "ret-";

    pub fn parse(value: &str) -> Option<Self> {
        OfferId::parse(value.strip_prefix(Self::PREFIX)?).ok()?;
        Some(Self(value.to_owned()))
    }

    /// A function of the return and the decision alone, so every replica and every replay
    /// spells it alike.
    pub(crate) fn of(id: &appa_engine::value::ChildReturnId, decision: ReturnDecision) -> Self {
        use sha2::Digest as _;
        let mut hasher = sha2::Sha256::new();
        hasher.update(b"appa/deferred-return\0");
        hasher.update(id.child().as_str().as_bytes());
        hasher.update([0]);
        hasher.update(id.occurrence().to_be_bytes());
        hasher.update([match decision {
            ReturnDecision::Accept => 1,
            ReturnDecision::Discard => 0,
        }]);
        Self(format!(
            "{}{}",
            Self::PREFIX,
            crate::engine::hex(&hasher.finalize()[..8])
        ))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What a control call quotes in `offer_id`: an offer, or a decision on a deferred return.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Quoted {
    Offer(OfferId),
    Return(ReturnReference),
}

impl Quoted {
    pub(crate) fn parse(value: &str) -> Result<Self, OfferIdRefusal> {
        match ReturnReference::parse(value) {
            Some(reference) => Ok(Self::Return(reference)),
            None => OfferId::parse(value).map(Self::Offer),
        }
    }
}

/// What the parent that owns a deferred return is told about it, and the two references its
/// control call may quote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeferredReturnNotice {
    pub feedback: String,
    pub accept: ReturnReference,
    pub discard: ReturnReference,
}

/// One deferred return owned by a parent trajectory, paired with its child trajectory and the
/// parent's spawn `call_id` (if bound).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedDeferredReturn {
    pub call_id: Option<String>,
    pub child: TrajectoryId,
    pub feedback: String,
    pub accept: ReturnReference,
    pub discard: ReturnReference,
}

/// Why an externally supplied rendered offer id cannot identify an offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum OfferIdRefusal {
    #[error("an offer id must contain exactly 16 characters")]
    WrongLength,
    #[error("an offer id must use lowercase hexadecimal characters")]
    NotLowercaseHex,
}

/// The exact call the harness must now propose: the engine's canonical
/// bytes, never re-rendered and never edited.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ExactCall {
    pub tool: String,
    pub bytes: Vec<u8>,
}

impl ExactCall {
    fn proposed(self) -> ProposedCall {
        let text = String::from_utf8(self.bytes).expect("canonical argument bytes are UTF-8 JSON");
        ProposedCall {
            tool: self.tool,
            arguments: serde_json::value::RawValue::from_string(text)
                .expect("canonical argument bytes are one JSON value"),
            cwd: None,
        }
    }
}

/// What a vouch is *about*, and the reason a runtime-provided tool can trust the trajectory
/// it is told it belongs to.
///
/// An MCP request carries no session, so a tool this runtime serves cannot know which
/// trajectory called it. The hook that preceded the call does know — it is the one place the
/// harness names the actor — so it records the standing here and the tool spends it. The two
/// variants are the two things a hook can key that record by, and they are separate variants
/// because they can never mean each other: an offer id is a name the engine minted and the
/// model quotes back, and a call key is the call itself.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum PermitKey {
    /// The offer id `execute_remedy_plan` quotes.
    Offer(String),
    /// One call to a tool this runtime serves, by the tool's bare name and its arguments:
    /// the tool takes no id, and the arguments are the only thing both the hook and the
    /// tool see. A digest, so nothing a person wrote is a map key.
    Call(String),
}

impl PermitKey {
    pub(crate) fn offer(quoted: &OfferId) -> Self {
        Self::Offer(quoted.0.clone())
    }

    /// RFC 8785 over the parsed arguments, not over the bytes either side received: the
    /// harness and the MCP client serialize the same call differently, and the digest has
    /// to survive that.
    pub(crate) fn call(tool: &str, arguments: &serde_json::Value) -> Self {
        use sha2::Digest as _;
        let mut hasher = sha2::Sha256::new();
        hasher.update(tool.as_bytes());
        hasher.update([0]);
        hasher.update(appa_engine::params::canonical_bytes(arguments));
        Self::Call(crate::engine::hex(&hasher.finalize()))
    }

    /// How a record spells this key. The two variants can never mean each other, so the
    /// spelling carries which one it is.
    pub(crate) fn wire(&self) -> String {
        match self {
            PermitKey::Offer(id) => format!("{OFFER_KEY}{id}"),
            PermitKey::Call(digest) => format!("{CALL_KEY}{digest}"),
        }
    }

    /// The key a recorded spelling names, or `None` for a spelling this build cannot read.
    ///
    /// An offer id is the one part of a key that reaches this runtime as a caller wrote it,
    /// so the shape the runtime itself renders is the whole of what it will read: this is
    /// the single place that rule is spelled, and a spelling that fails it names no offer
    /// wherever it came from.
    pub(crate) fn parse(recorded: &str) -> Option<PermitKey> {
        if let Some(id) = recorded.strip_prefix(OFFER_KEY) {
            let quoted = OfferId(id.to_string());
            return crate::engine::renders_offer(&quoted).then_some(PermitKey::Offer(quoted.0));
        }
        recorded
            .strip_prefix(CALL_KEY)
            .map(|digest| PermitKey::Call(digest.to_string()))
    }
}

const OFFER_KEY: &str = "offer:";
const CALL_KEY: &str = "call:";

/// The key a proposed call to a tool this runtime serves is vouched under, or `None` when
/// the call is not one: a tool on another server under a matching name, or a shape the tool
/// itself would not read as its call.
pub(crate) fn call_key(call: &ProposedCall) -> Option<PermitKey> {
    const MANAGEMENT_TOOLS: [&str; 6] = [
        "appa_get_runtime_state",
        "appa_include_battery",
        "appa_match_batteries",
        "appa_reload_policy",
        "appa_refresh_batteries",
        "appa_update_policy",
    ];
    let bare = bare_runtime_tool(&call.tool);
    if bare == "yell" {
        return crate::yell::YellArgs::parse(&call.arguments).map(|args| args.ticket());
    }
    if !MANAGEMENT_TOOLS.contains(&bare) && bare != peer::READ_PEER_MESSAGE {
        return None;
    }
    let mut arguments = serde_json::from_str::<serde_json::Value>(call.arguments.get()).ok()?;
    if arguments.is_null() {
        arguments = serde_json::json!({});
    }
    Some(PermitKey::call(bare, &arguments))
}

/// The tool's own name, under whichever prefix a harness's MCP client spells this runtime's
/// server as.
fn bare_runtime_tool(tool: &str) -> &str {
    tool.strip_prefix("mcp__appa__")
        .or_else(|| tool.strip_prefix("mcp/appa/"))
        .or_else(|| tool.strip_prefix("mcp/appa-guide/"))
        .unwrap_or(tool)
}

/// Why a runtime-provided tool has no trajectory to act for. The two are different things to
/// tell a caller: one says no hook saw this call, the other says the call does not identify
/// which of two sessions made it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unvouched {
    Nobody,
    Ambiguous,
}

/// A standing the store could not read or record is a standing this call does not have. The
/// tool then answers as it does when no hook ran, which is the closed end.
impl From<EventError> for Unvouched {
    fn from(_: EventError) -> Unvouched {
        Unvouched::Nobody
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ToolCallDecision {
    Allow {
        spawn: Option<SpawnBinding>,
        /// The dispatch this release opened. Never reaches an adapter — `HookDecision` is
        /// the wire type and carries no id — but the hook dispatcher needs it to tie a
        /// recorded event to the fact the same call produced.
        dispatch: appa_engine::value::DispatchId,
    },
    Deny {
        feedback: String,
        outcomes: appa_runtime_api::Outcomes,
        offers: Vec<OfferedRemedy>,
        display: Vec<RemedyDisplay>,
        review: Vec<appa_runtime_api::Review>,
    },
}

impl ToolCallDecision {
    /// The denial a proposal gets when judging it met a fact it could not obtain, as every
    /// proposal exit classifies it; `None` for any other error.
    pub(crate) fn missing_fact(error: &EventError) -> Option<ToolCallDecision> {
        error.missing_fact().map(|fact| ToolCallDecision::Deny {
            feedback: crate::engine::unchecked_call(&fact, error.refusal_arguments()),
            outcomes: appa_runtime_api::Outcomes::MissingFact(fact.retry()),
            offers: Vec::new(),
            display: Vec::new(),
            review: Vec::new(),
        })
    }
}

/// What the adapter gives the harness as the tool output. `Keep`: use
/// the output as it is. `Deliver`: use this admitted value — a confined
/// result the check let through, or a sanitizer's derivation — as it
/// crossed. `Replace`: use the runtime's own words instead, a short note
/// saying the real output was not accepted or the narrowing it causes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ToolResultDecision {
    Keep,
    Deliver {
        value: String,
    },
    Replace {
        placeholder: String,
        presentation: Option<RemedyPresentation>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RemedyDecision {
    Authorized {
        call: ExactCall,
        rewritten: bool,
    },
    Returned {
        value: String,
    },
    Declined {
        presentation: RemedyPresentation,
        denied_by: Vec<String>,
    },
    NoAnswer {
        feedback: String,
        retry: Option<appa_runtime_api::RetryHint>,
        offers: Vec<OfferedRemedy>,
        review: Vec<Review>,
    },
}

/// How a deferred return stands after its parent's control call: decided now, or read back
/// from the log. `Unacceptable` appended nothing and leaves the return pending.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SettlementDecision {
    Accepted { value: String },
    Discarded,
    Unacceptable { feedback: String },
}

/// Structured presentation for policy decisions offering remedies.
#[derive(Debug, Clone, PartialEq)]
pub struct RemedyPresentation {
    /// Model-facing explanation in plain text.
    pub feedback: String,
    /// Why the call or the value is held back; `None` where nothing new is refused: a
    /// declined offer, a settlement not taken.
    pub outcomes: Option<appa_runtime_api::Outcomes>,
    /// Machine-readable remedy offers available for this block.
    pub offers: Vec<OfferedRemedy>,
    /// Active human-in-the-loop reviews associated with this block.
    pub review: Vec<Review>,
    /// Optional display plans formatted for embedded client presentation.
    pub display: Vec<RemedyDisplay>,
}

/// Formatted policy reasons and display plans for a blocked call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemedyDisplay {
    pub reasons: Vec<String>,
    pub plans: Vec<RemedyDisplayPlan>,
}

/// Human-readable description paired with its corresponding offer ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemedyDisplayPlan {
    pub offer_id: String,
    pub text: String,
}

/// Display configuration for an embedded host.
/// Configures control tool names and formats without altering policy engine state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddedPresentationOptions {
    pub control_tool: String,
    pub supports_delegation: bool,
    /// Formats remedy call lines with an explicit plan parameter.
    pub include_display_plan: bool,
    /// The host's reporting tool, spelled the way the model calls it. When set, every block
    /// ends with a Report section that names it; when unset, blocks do not mention reporting.
    pub yell_tool: Option<String>,
}

impl Default for EmbeddedPresentationOptions {
    fn default() -> Self {
        Self {
            control_tool: appa_runtime_api::ADVERTISED_CONTROL_TOOL.to_owned(),
            supports_delegation: true,
            include_display_plan: false,
            yell_tool: None,
        }
    }
}

/// A hook outcome for an embedded host.
/// Returns the standard wire decision alongside optional structured remedy presentations.
#[derive(Debug, Clone, PartialEq)]
pub struct EmbeddedHookOutcome {
    pub decision: appa_runtime_api::HookDecision,
    pub presentation: Option<RemedyPresentation>,
}

/// Explains why a remedy call was refused execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemedyRefusal {
    /// The offer ID does not match the 16-character lowercase hex format.
    InvalidOfferId(OfferIdRefusal),
    /// No preceding control hook vouched for this offer.
    Unvouched,
    /// No preceding control hook vouched for this declaration ahead of the spawn, under the
    /// call the request names.
    UnvouchedDeclaration,
    /// The attempt already declared, with other arguments.
    AttemptReused,
    /// A declaration ahead of the spawn names no host attempt, so a retry could not be told
    /// from a second declaration.
    UnidentifiedDeclaration,
    /// More than one actor declared under this attempt, and the request does not say which.
    AmbiguousReplay,
    /// The offer belongs to a different session or actor.
    ActorMismatch,
    /// The offer no longer stands (expired, or already terminal, or a stale offer on a return or
    /// approval), or is from another trajectory.
    UnknownOffer,
    /// The session or its policy changed after this offer on a call was made, so the call is
    /// checked anew when proposed again.
    Superseded,
    /// The offer accepts a tool result that no longer waits for it: the turn ended, or the
    /// session changed, first. The tool ran, so whether to call it again is the agent's to judge.
    StaleResult,
    /// The offer is currently being executed by another caller.
    AlreadyExecuting,
    /// Another plan's approval for this exact call still stands, so this plan was not
    /// applied. Nothing is appended; the call proposed again is checked anew.
    ApprovalPending,
    /// An annotator the plan consults gave no answer. This attempt committed no engine facts,
    /// did not authorize the call, and did not consume the offer; a retry needs a fresh vouch,
    /// which a control hook writes.
    Unanswered { annotator: String, class: NoAnswerClass },
    /// Runtime storage or execution failure.
    Runtime { detail: String },
}

impl RemedyRefusal {
    pub fn detail(&self) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Borrowed(match self {
            Self::InvalidOfferId(_) => "the offer id must be exactly 16 lowercase hexadecimal characters",
            Self::Unvouched | Self::UnknownOffer => "no live offer with this id exists",
            Self::Superseded => {
                "[appa] This session or its policy changed after this offer was made, so the offer no longer \
                 applies. Call the blocked tool again with the same arguments; it will be checked again."
            }
            Self::StaleResult => {
                "[appa] Not refused, only out of date: the turn ended, or this session changed, before you accepted \
                 this tool result. To get the result, call the same tool again now with the same arguments, then use \
                 the plans it offers. Do this only for a call that reads: the tool already ran once, so a call that \
                 changes something would change it twice."
            }
            Self::UnvouchedDeclaration => {
                "[appa] This declaration was not tied to your session, so nothing was declared. Call the subagent \
                 tool now, and apply the declaration plan its block offers."
            }
            Self::AttemptReused => "this attempt already declared a different return",
            Self::UnidentifiedDeclaration => "a declaration ahead of the spawn needs the host attempt it is made under",
            Self::AmbiguousReplay => "more than one session declared under this attempt",
            Self::ActorMismatch => "offer belongs to a different session",
            Self::AlreadyExecuting => "this offer is already being executed",
            Self::ApprovalPending => {
                "[appa] Another plan already approved this exact call, so this plan was not applied. Call the \
                 blocked tool again with the same arguments; it will be checked again."
            }
            // Which annotator failed, and how, is the host's to read from the fields.
            Self::Unanswered { .. } => crate::engine::MissingIn::Remedy.model_text(),
            Self::Runtime { detail } => detail,
        })
    }

    /// What executing the offer again can do, when the refusal is on a fact not obtained.
    pub fn retry(&self) -> Option<appa_runtime_api::RetryHint> {
        match self {
            Self::Unanswered { class, .. } => Some(crate::engine::retry_hint(*class)),
            _ => None,
        }
    }
}

/// The host operation an embedding host executes a declaration ahead of the spawn under. A
/// retry of the operation replays the declaration it made, and one operation declares once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemedyAttempt(pub String);

impl RemedyAttempt {
    /// An attempt no other operation shares, for a host that does not retry its own calls.
    pub fn fresh() -> RemedyAttempt {
        RemedyAttempt(format!("{:032x}", rand::random::<u128>()))
    }
}

/// What one whole `execute_remedy_plan` act produced: the engine's
/// answer, or the control channel's own refusal. `Refused` covers a
/// quote this trajectory pursues no offer for, an offer already
/// executing, an annotator that gave no answer, and a storage failure —
/// never an engine decision.
#[derive(Debug, Clone, PartialEq)]
pub enum RemedyOutcome {
    Authorized {
        call: ProposedCall,
        rewritten: bool,
    },
    Returned {
        value: String,
    },
    /// The offer released nothing. `denied_by` names the authorities that denied it now; it is
    /// empty when the offer ended for another reason.
    Declined {
        presentation: RemedyPresentation,
        denied_by: Vec<String>,
    },
    /// The offer stands. `retry` is set when a fact the remedy needs was not obtained: what
    /// executing it again can do. `offers` can be taken instead, and `feedback` lists them in this
    /// order: approvals that ask no more of a person, then a person's approval that waited for
    /// the authority that gave no answer.
    NoAnswer {
        feedback: String,
        retry: Option<appa_runtime_api::RetryHint>,
        offers: Vec<OfferedRemedy>,
        review: Vec<Review>,
    },
    Refused {
        reason: RemedyRefusal,
    },
}

impl From<EventError> for Box<RemedyOutcome> {
    fn from(error: EventError) -> Self {
        Box::new(error.into())
    }
}

impl From<EventError> for RemedyOutcome {
    fn from(error: EventError) -> RemedyOutcome {
        let reason = match error {
            // Contention leaves the offer standing, as a consult with no answer does.
            EventError::Contended { .. } => {
                return RemedyOutcome::NoAnswer {
                    feedback: crate::engine::MissingIn::Remedy.model_text().to_string(),
                    retry: Some(appa_runtime_api::RetryHint::Later),
                    offers: Vec::new(),
                    review: Vec::new(),
                };
            }
            EventError::AnnotationRefused {
                annotator,
                no_answer: Some(class),
                ..
            } => RemedyRefusal::Unanswered { annotator, class },
            EventError::ApprovalPending => RemedyRefusal::ApprovalPending,
            error => RemedyRefusal::Runtime {
                detail: error.to_string(),
            },
        };
        RemedyOutcome::Refused { reason }
    }
}

/// Who answers the authorities and sanitizers a remedy consults in an in-memory deployment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remedies {
    /// An in-process stand-in answers each one, whatever the configuration binds: every
    /// authority approves, and every sanitizer returns the body unchanged. Nothing leaves
    /// the process and nobody is asked.
    StandIn,
    /// The programs the configuration binds answer — a `command`, a `url`, a module — and the
    /// stand-in answers the rest: a person, a model, a stock builtin, or an authority nothing
    /// binds. Nobody is asked, no model is paid, and a battery's own script rules for itself.
    Programs,
    /// The parties the configuration binds answer, exactly as a served deployment consults
    /// them. A `hitl` authority has nobody to ask and abstains.
    Live,
}

/// Whom taking an offer involves: nobody but the model (the plain narrowing acceptance), the
/// named authorities' rulings, or the named sanitizer's rewrite of the value.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum OfferKind {
    Accept,
    Withhold,
    Authority { names: Vec<String> },
    Sanitizer { name: String },
}

/// Where a quoted offer stands: executable, outrun by a change to the session it was made in,
/// left on a result that no longer waits for it, or ended (or never this family's).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OfferStanding {
    Live(OfferKind),
    Stale,
    StaleResult,
    Ended,
}

/// One offer that still stands, with what reading it needs: the engine and view of the
/// policy its log resolves to, its canonical identity, and the trajectory that may execute it.
struct StandingOffer<'a> {
    engine: &'a crate::engine::RuntimeEngine,
    view: &'a crate::engine::EngineView,
    #[cfg(feature = "daemon")]
    externals: &'a crate::external::ExternalServices,
    offer: OfferId,
    pursuer: TrajectoryId,
}

/// What happens to the child's final message: delivered to the parent,
/// nothing returned, or delivery stopped. The child
/// is finished, so `feedback` goes to the parent as the spawn call's
/// outcome and names the options by `OfferId`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ChildReturnDecision {
    Returned {
        value: String,
    },
    /// The fork's sanitizer derived `value`; it crosses when the child returns exactly it.
    Staged {
        value: String,
    },
    NoValue,
    /// The return is frozen for the parent's decision and the child's errand is over.
    Deferred,
    Blocked {
        feedback: String,
        outcomes: appa_runtime_api::Outcomes,
    },
}

/// What a spawn call's result produced: the child's return, when
/// this call branched and the child the harness names is the one bound to
/// its fork; or an ordinary tool result, when the deployment did not
/// branch on this call.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SpawnResultDecision {
    Return(ChildReturnDecision),
    Outcome(ToolResultDecision),
}

#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error("configuration refused: {0}")]
    Config(#[from] crate::config::ConfigError),
    #[error("builtin modules refused: {0}")]
    Modules(String),
    #[error("policy refused: {0}")]
    Policy(Box<appa_policy::ConfigError>),
    #[error("unsupported policy: {0}")]
    UnsupportedPolicy(String),
    #[error("policy declares reserved tool name {0}")]
    ReservedTool(String),
    #[error("policy declares reserved annotator name {0}")]
    ReservedAnnotator(String),
    #[error("the adapter spells no name for the control tool, which every remedy tells the model to call")]
    UnspelledControlTool,
    #[error("the configuration was parsed without its keys: it validates and never serves")]
    KeysDeferred,
    #[error("the policy names tool {name} in {field}, which a served deployment cannot name: {detail}")]
    NonCanonicalTool {
        field: &'static str,
        name: String,
        detail: String,
    },
    #[error("policy names {kind} {name}, which has no [externals] binding")]
    UnboundExternal { kind: &'static str, name: String },
    #[error("[externals] binds {kind} {name}, which the policy does not declare")]
    UndeclaredExternal { kind: &'static str, name: String },
    #[error(
        "{kind} {name} names a builtin on its declaration and takes no [externals.{kind}s] binding — remove the binding"
    )]
    BoundBuiltin { kind: &'static str, name: String },
    #[error("{kind} {name} names the builtin \"llm\", but the deployment declares no [externals.llm]")]
    LlmNotConfigured { kind: &'static str, name: String },
    #[error(
        "{kind} {name} names the builtin \"{builtin}\", but [externals.{builtin}] cannot serve it: {missing}; set the key and reload"
    )]
    ModelKeyMissing {
        kind: &'static str,
        name: String,
        builtin: &'static str,
        missing: crate::config::MissingKey,
    },
    #[error("annotator {0} names the builtin \"jev\", but the deployment declares no [externals.jev]")]
    JevNotConfigured(String),
    #[error("{kind} {name} names the builtin \"archestra\", but the host supplies no archestra endpoint")]
    #[cfg(feature = "archestra")]
    ArchestraNotConfigured { kind: &'static str, name: String },
    #[error("annotator {0} names the builtin \"jev\", which judges the complete call and takes no inputs")]
    JevInputs(String),
    #[error("annotator {0} names the builtin \"jev\", whose mandate must admit at least two trust ranks")]
    JevTrustRanks(String),
    #[error("the database is damaged: {0}")]
    Damaged(String),
    #[error("{0}")]
    Schema(String),
    #[error("storage failure: {0}")]
    Storage(String),
    #[error("the policy cannot be published: {0}")]
    Publish(String),
    #[error(
        "deployment {deployment} moved to policy revision {head}; read the policy again before publishing",
        head = .head.map_or_else(|| "none".to_owned(), |revision| revision.to_string())
    )]
    PolicyHeadMoved {
        deployment: DeploymentName,
        head: Option<appa_engine::profile::PolicyRevision>,
    },
    #[error("the prepared policy does not match deployment {deployment} revision {revision}")]
    PolicyRevisionMismatch {
        deployment: DeploymentName,
        revision: appa_engine::profile::PolicyRevision,
    },
}

/// Why a deployment refused to serve after loading: a source the policy references gave no
/// answer or an answer outside the reader shape rule, for a selector or for a member lookup
/// its selectors owe.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProbeError {
    #[error("audience source {provider} failed the probe of selector {selector}: {reason}")]
    Selector {
        provider: String,
        selector: String,
        reason: String,
    },
    #[error("audience source {provider} failed the probe of member lookup {member}: {reason}")]
    Lookup {
        provider: String,
        member: String,
        reason: String,
    },
}

/// Every lifecycle misuse is one typed error; the adapter renders it
/// as a deny.
#[derive(Debug, thiserror::Error)]
pub(crate) enum EventError {
    #[error("a call without a host id is already outstanding; this host must propose one unidentified call at a time")]
    CallOutstanding,
    #[error(
        "an earlier subagent spawn is still waiting for its subagent to start; this spawn consumed nothing and can \
         be proposed again once that subagent has started"
    )]
    SpawnOutstanding,
    #[error("a fan-out spawn released under this prompt still starts subagents; wait for it to finish")]
    FanOutOutstanding,
    #[error("a fan-out spawn needs the host's call id and prompt id: its subagents bind to it by prompt")]
    FanOutUnkeyed,
    /// The host carried a return declaration on a call that starts no subagent.
    #[error("only a call that starts a subagent declares its return; this call starts none")]
    DeclaresOffSpawn,
    /// A fan-out spawn may freeze more than one member child, so the single-spawn lookup cannot
    /// represent its references.
    #[error("a fan-out spawn may own multiple deferred returns; read them with Runtime::deferred_returns")]
    FanOutDeferredReturn,
    /// The host declared a deferred return on a spawn it gave no call id: the parent finds
    /// the answer it decides on by that id.
    #[error("a spawn that declares a deferred return carries the host's call id; this one carries none")]
    DeferralUnkeyed,
    /// The host proposed a spawn whose child names it by its binding without a call id: the
    /// spawn's record binds its naming to that id.
    #[error("a spawn whose subagent names it by its binding carries the host's call id; this one carries none")]
    NamedSpawnUnkeyed,
    #[error("the host reused a call id")]
    CallIdReused,
    #[error("the trajectory has ended")]
    TrajectoryEnded,
    #[error("the child has a call still open; report its outcome before the child ends")]
    ChildDispatchOpen,
    #[error("no trajectory with this id exists")]
    UnknownTrajectory,
    #[error("a trajectory with this id already exists")]
    TrajectoryExists,
    #[error(
        "this session started under an APPA version whose database could not be upgraded, so its label is unknown; start a new session"
    )]
    RootArchived,
    #[error("this trajectory family was opened before live policy revisions; open a new one")]
    LegacyFamily,
    #[error("the session principal {0:?} is not an address")]
    MalformedPrincipal(String),
    #[error("the session already acts for another principal")]
    PrincipalMismatch,
    #[error("the session was opened under another line variant")]
    LineVariantMismatch,
    /// A start that carries a launch named a line variant; no host sends both.
    #[error("a start that carries a launch names no line variant; this one names one")]
    LaunchedLineVariant,
    #[error("no open dispatch with this id exists")]
    UnknownDispatch,
    #[error("this outcome does not match the open dispatch; it is not reported")]
    OutcomeMismatch,
    #[error("no live offer with this id exists")]
    UnknownOffer,
    /// The call already carries a current approval another plan recorded. Nothing is appended.
    #[error("this exact call already carries a current approval from another plan; this plan is not applied")]
    ApprovalPending,
    /// The declaration ahead an application was for was settled, or no longer applies through
    /// this offer, where the application would commit. Nothing is appended.
    #[error("the return declared ahead was settled or changed while it was applied")]
    AheadMoved,
    #[error("only a child trajectory submits a return")]
    NotAChild,
    #[error("the spawn did not take: no prepared fork to open this child")]
    SpawnNotTaken,
    #[error(
        "the family has more than one spawn waiting for its subagent and this child names none of them; it cannot be tied to one"
    )]
    SpawnAmbiguous,
    #[error("the fork and the child are already bound elsewhere")]
    BindingMismatch,
    /// The harness reported the spawn call as failed and named no child: the subagent ended
    /// before it returned. The spawn closes, so the parent can spawn again. The text is the
    /// model's next step.
    #[error(
        "the subagent stopped before it returned a result. This subagent call is closed. You can start the subagent again. If it stops again, tell the user that the subagent could not finish."
    )]
    SpawnStopped,
    /// The harness reported the spawn call as failed, named no child, and no child ever bound
    /// to its fork: the subagent failed before it started, such as on a provider error at its
    /// first request. The spawn closes, so the parent can spawn again. The text is the model's
    /// next step.
    #[error(
        "the subagent did not start, so it returned no result. This subagent call is closed. You can start the subagent again. If it does not start again, tell the user that the subagent could not start."
    )]
    SpawnNeverStarted,
    #[error("the family log stayed contended after {attempts} replays")]
    Contended { attempts: u32 },
    /// Another start of the same launch was deciding its family; this start read nothing.
    #[error("another start of this launch is in progress; start again once it is done")]
    LaunchDeciding,
    #[error("external resolution did not settle after {rounds} rounds")]
    ResolutionDiverged { rounds: u32 },
    #[error("the engine returned a follow-up this event cannot deliver")]
    UnexpectedDecision,
    #[error("the persisted log is refused: {0}")]
    UntrustedLog(String),
    #[error("the policy is unavailable: {0}")]
    PolicyUnavailable(String),
    /// The deployment published a revision this event was not read under. Nothing is appended;
    /// the event decides again once this view serves the head.
    #[error("deployment {deployment} moved to policy revision {head} while this event was decided; retry it")]
    PolicyMoved { deployment: String, head: String },
    #[error("host tool inventory is invalid: {0}")]
    InventoryRefused(String),
    #[error("engine invariant breach: {0}")]
    EngineInvariant(String),
    #[error("annotator={annotator} error={reason}{next_action}")]
    AnnotationRefused {
        annotator: String,
        reason: String,
        next_action: &'static str,
        /// Why the external Annotator gave no answer; `None` when the runtime refused an
        /// answer it had.
        no_answer: Option<NoAnswerClass>,
        /// Validated argument names carried by a typed `revise` refusal.
        arguments: Vec<String>,
    },
    #[error("tool {tool} is not declared in this policy and no wildcard covers it; the call is refused before it runs")]
    UndeclaredTool { tool: String },
    /// `execute_remedy_plan` came without what the offered plan needs, or with an
    /// argument the policy cannot read. Nothing is appended and the offer stands.
    #[error("{detail}")]
    RemedyArguments { detail: String },
    #[error(
        "delegation to {tool} is not declared by the policy: an agent runs as a child only under a contract that names it, and the wildcard covers no spawn"
    )]
    UndeclaredSpawn { tool: String },
    #[error("a peer message of {bytes} bytes exceeds the {limit} bytes a session takes in")]
    PeerMessageTooLarge { bytes: usize, limit: usize },
    #[error("storage failure: {0}")]
    Storage(String),
}

impl EventError {
    fn annotation(annotator: String, reason: String, no_answer: Option<NoAnswerClass>, arguments: Vec<String>) -> Self {
        let next_action = if annotator == "claude-code.undeclared-tool" {
            "; this tool has no exact policy contract; run /appa-guide to write rules for this tool"
        } else {
            ""
        };
        Self::AnnotationRefused {
            annotator,
            reason,
            next_action,
            no_answer,
            arguments,
        }
    }

    /// Validated argument names carried by a typed `revise` annotator refusal, if any.
    pub(crate) fn refusal_arguments(&self) -> &[String] {
        match self {
            EventError::AnnotationRefused { arguments, .. } => arguments,
            _ => &[],
        }
    }

    /// The fact the check reads and could not obtain, where that is the failure: an
    /// Annotator that gave no answer, or a family log other writers kept contended.
    pub(crate) fn missing_fact(&self) -> Option<crate::events::Unobtained> {
        match self {
            EventError::AnnotationRefused {
                annotator,
                no_answer: Some(class),
                ..
            } => Some(crate::events::Unobtained::Annotator {
                name: annotator.clone(),
                class: *class,
            }),
            EventError::Contended { .. } => Some(crate::events::Unobtained::SessionBusy),
            _ => None,
        }
    }

    /// The closed class a host routes this failure on, and the one telemetry counts it under.
    pub(crate) fn class(&self) -> appa_runtime_api::RefusalClass {
        use appa_runtime_api::RefusalClass;
        match self {
            EventError::Storage(_) => RefusalClass::Storage,
            EventError::UntrustedLog(_) => RefusalClass::UntrustedLog,
            EventError::PolicyUnavailable(_) => RefusalClass::PolicyUnavailable,
            EventError::PolicyMoved { .. } => RefusalClass::PolicyMoved,
            EventError::LegacyFamily => RefusalClass::LegacyFamily,
            EventError::InventoryRefused(_) => RefusalClass::InventoryRefused,
            EventError::EngineInvariant(_) | EventError::UnexpectedDecision => RefusalClass::EngineInvariant,
            EventError::Contended { .. } => RefusalClass::Contended,
            EventError::LaunchDeciding => RefusalClass::LaunchDeciding,
            EventError::ResolutionDiverged { .. } => RefusalClass::ResolutionDiverged,
            EventError::AnnotationRefused { .. } => RefusalClass::AnnotationRefused,
            EventError::UndeclaredTool { .. } => RefusalClass::UndeclaredTool,
            EventError::UndeclaredSpawn { .. } => RefusalClass::UndeclaredSpawn,
            EventError::PeerMessageTooLarge { .. } => RefusalClass::PeerMessage,
            EventError::MalformedPrincipal(_) | EventError::PrincipalMismatch => RefusalClass::Principal,
            EventError::CallOutstanding
            | EventError::SpawnOutstanding
            | EventError::FanOutOutstanding
            | EventError::ChildDispatchOpen => RefusalClass::OutstandingCall,
            EventError::CallIdReused => RefusalClass::CallIdReused,
            EventError::TrajectoryEnded => RefusalClass::TrajectoryEnded,
            // A start under another line variant names a family its id does not hold, as a
            // reused id does.
            EventError::UnknownTrajectory
            | EventError::TrajectoryExists
            | EventError::RootArchived
            | EventError::LineVariantMismatch
            | EventError::LaunchedLineVariant => RefusalClass::Trajectory,
            EventError::UnknownDispatch | EventError::OutcomeMismatch => RefusalClass::Dispatch,
            EventError::UnknownOffer
            | EventError::ApprovalPending
            | EventError::AheadMoved
            | EventError::RemedyArguments { .. } => RefusalClass::Remedy,
            EventError::SpawnNotTaken => RefusalClass::SpawnNotTaken,
            EventError::NotAChild
            | EventError::FanOutUnkeyed
            | EventError::SpawnAmbiguous
            | EventError::BindingMismatch
            | EventError::SpawnStopped
            | EventError::SpawnNeverStarted
            | EventError::DeclaresOffSpawn
            | EventError::FanOutDeferredReturn
            | EventError::DeferralUnkeyed
            | EventError::NamedSpawnUnkeyed => RefusalClass::Spawn,
        }
    }

    /// Whether this failure is the deployment's problem rather than
    /// something the model or the harness can act on. An operational
    /// failure refuses wherever it happens, so the harness fails closed
    /// and an integration fault never reaches the model
    /// dressed as policy feedback. The match is exhaustive on purpose:
    /// a new variant has to pick a side.
    pub(crate) fn is_operational(&self) -> bool {
        match self {
            EventError::Storage(_)
            | EventError::UntrustedLog(_)
            | EventError::PolicyUnavailable(_)
            | EventError::PolicyMoved { .. }
            | EventError::LegacyFamily
            | EventError::InventoryRefused(_)
            | EventError::EngineInvariant(_)
            | EventError::Contended { .. }
            | EventError::LaunchDeciding
            | EventError::ResolutionDiverged { .. }
            | EventError::AnnotationRefused { .. }
            | EventError::UndeclaredTool { .. }
            | EventError::MalformedPrincipal(_)
            | EventError::PrincipalMismatch
            | EventError::LineVariantMismatch
            | EventError::LaunchedLineVariant
            | EventError::DeclaresOffSpawn
            | EventError::DeferralUnkeyed
            | EventError::NamedSpawnUnkeyed
            | EventError::UnexpectedDecision => true,
            EventError::CallOutstanding
            | EventError::SpawnOutstanding
            | EventError::FanOutOutstanding
            | EventError::FanOutUnkeyed
            | EventError::FanOutDeferredReturn
            | EventError::CallIdReused
            | EventError::TrajectoryEnded
            | EventError::ChildDispatchOpen
            | EventError::RemedyArguments { .. }
            | EventError::UnknownTrajectory
            | EventError::TrajectoryExists
            | EventError::RootArchived
            | EventError::UnknownDispatch
            | EventError::OutcomeMismatch
            | EventError::UnknownOffer
            | EventError::ApprovalPending
            | EventError::AheadMoved
            | EventError::NotAChild
            | EventError::SpawnNotTaken
            | EventError::SpawnAmbiguous
            | EventError::UndeclaredSpawn { .. }
            | EventError::PeerMessageTooLarge { .. }
            | EventError::BindingMismatch
            | EventError::SpawnStopped
            | EventError::SpawnNeverStarted => false,
        }
    }
}

impl From<EngineRefusal> for EventError {
    fn from(refusal: EngineRefusal) -> EventError {
        match refusal {
            // The class is for a report; this conversion is the local error path, which
            // keeps the operator-facing detail.
            EngineRefusal::UntrustedLog { detail, .. } => EventError::UntrustedLog(detail),
            EngineRefusal::OpeningMismatch { detail, .. } => EventError::PolicyUnavailable(detail),
            // The engine knows the revision that moved under it, not the line's name; the
            // message reads "deployment of this family moved to policy revision N".
            EngineRefusal::PolicyMoved { revision } => EventError::PolicyMoved {
                deployment: "of this family".to_string(),
                head: revision.to_string(),
            },
            EngineRefusal::Invariant { detail } => EventError::EngineInvariant(detail),
            EngineRefusal::Ended => EventError::TrajectoryEnded,
            EngineRefusal::DispatchClosed => EventError::UnknownDispatch,
            EngineRefusal::UnknownOffer => EventError::UnknownOffer,
            EngineRefusal::ApprovalPending => EventError::ApprovalPending,
            EngineRefusal::Unbindable => EventError::BindingMismatch,
            EngineRefusal::CallIdReused => EventError::CallIdReused,
            EngineRefusal::OutcomeMismatch => EventError::OutcomeMismatch,
            EngineRefusal::UndeclaredTool { tool } => EventError::UndeclaredTool { tool },
            EngineRefusal::Arguments { detail } => EventError::RemedyArguments { detail },
            EngineRefusal::Annotation {
                annotator,
                reason,
                no_answer,
                arguments,
            } => EventError::annotation(annotator, reason, no_answer, arguments),
            EngineRefusal::BodyDetached { at, .. } => {
                EventError::UntrustedLog(format!("detached value body at seq {} fact {}", at.seq, at.fact))
            }
        }
    }
}

/// Everything one policy file settles: the file itself, the engine
/// compiled from it, and the implementations its `[externals]` bind.
/// A reload replaces the whole value; no field ever changes alone. A deployment
/// that serves decides at one policy revision of its line, the revision its
/// engine stamps every batch with; the same file published again is another
/// deployment value sharing these externals.
pub(crate) struct Deployment {
    config: Config,
    resident: RuntimeEngine,
    externals: Arc<ExternalServices>,
}

/// One Annotator's answer to one call, as `appa runtime annotate` reports it. `admitted`
/// says whether the answer stays inside the Annotator's declared mandate and the planner cap:
/// an answer that does not refuses the call in a session.
#[cfg(feature = "daemon")]
pub(crate) struct AnnotationConsult {
    pub(crate) annotator: String,
    pub(crate) outcome: crate::external::ConsultOutcome,
    pub(crate) admitted: bool,
}

/// One sanitizer's answer to one value, as `appa runtime sanitize` reports it. `derived` is
/// the body a session would take from the answer: `None` beside an answer that does not read
/// as a sanitizer's, or a `tool_input` rewrite that is no call of its tool, which a session
/// treats as no answer.
#[cfg(feature = "daemon")]
pub(crate) struct SanitizerConsult {
    pub(crate) outcome: crate::external::ConsultOutcome,
    pub(crate) derived: Option<String>,
}

/// Which deployment this is, and with it every rule the harness fixes rather than the
/// policy: how the policy names tools, how a recorded name is spelled back when the runtime
/// addresses the model, and which contracts may release a spawn.
///
/// A served deployment answers exactly one host, and carries that host's adapter: the
/// adapter identifies every call's canonical identity, so the policy names tools that way,
/// and its inverse gives the host spelling the model can dispatch. A host that embeds the
/// runtime, and `appa replay`, name tools their own way: what the runtime records is already
/// the name their model calls.
#[derive(Clone, Copy)]
pub(crate) enum ToolNaming {
    Canonical { adapter: Adapter },
    AsAuthored,
}

impl ToolNaming {
    /// The spelling of one recorded or authored tool name the model can act on. A
    /// contract's `(selector)` is the policy's own discriminator and no part of what the
    /// model calls, so the host spells the bare name. A canonical id outside the served
    /// adapter's range — one no call under this host can name — stays as recorded.
    pub(crate) fn model_spelling(self, recorded: &str) -> String {
        match self {
            ToolNaming::AsAuthored => recorded.to_string(),
            ToolNaming::Canonical { adapter } => appa_runtime_api::CanonicalTool::parse(bare_tool_name(recorded))
                .ok()
                .and_then(|tool| (adapter.spell)(&tool))
                .unwrap_or_else(|| recorded.to_string()),
        }
    }

    /// Which contracts may release a spawn here. The adapter settles it, so a deployment
    /// cannot run one host under another's rule: a host whose spawns are other agents
    /// called as tools declares the wildcard does not cover them, since a child trajectory
    /// is not something a per-call annotation can stand for. A host whose spawn is its own
    /// delegation keeps the wildcard's cover, as does a runtime naming tools as authored.
    pub(crate) fn spawn_coverage(self) -> SpawnCoverage {
        match self {
            ToolNaming::Canonical { adapter } if !adapter.wildcard_covers_spawn => SpawnCoverage::Declared,
            ToolNaming::Canonical { .. } | ToolNaming::AsAuthored => SpawnCoverage::Wildcard,
        }
    }
}

impl Deployment {
    /// The deployment a configuration serves. A configuration parsed without its keys never
    /// becomes one: [`Runtime::check_hosted`] is the only path that assembles it, and it
    /// keeps nothing.
    fn load(
        config: Config,
        modules: &crate::builtins::ModuleRegistry,
        gates: ConsultGates,
        naming: ToolNaming,
    ) -> Result<Deployment, OpenError> {
        if config.keys_deferred() {
            return Err(OpenError::KeysDeferred);
        }
        Deployment::assemble(config, modules, gates, naming)
    }

    fn assemble(
        config: Config,
        modules: &crate::builtins::ModuleRegistry,
        gates: ConsultGates,
        naming: ToolNaming,
    ) -> Result<Deployment, OpenError> {
        let policy = compile_policy(&config, naming)?;
        // A sanitizer binding no declaration names is idle: a root binds the sanitizers of a
        // battery it may install later. It stays in the composed config, but nothing here
        // validates or builds it, so it cannot stop this deployment from opening.
        // A binding of the reserved `attest-schema` is never idle: validation refuses it.
        let declared: std::collections::BTreeSet<String> = policy
            .registry_config()
            .sanitizers
            .iter()
            .map(|sanitizer| sanitizer.name.as_str().to_string())
            .collect();
        let mut in_use = config.externals.clone();
        let people = Arc::new(in_use.people());
        in_use
            .sanitizers
            .retain(|name, _| declared.contains(name) || name == appa_engine::names::SanitizerName::ATTEST_SCHEMA);
        validate_deployment(&policy, &in_use)?;
        let policy = match config.do_something {
            DoSomething::Refused => policy,
            DoSomething::Served => {
                let (tool, annotator) = crate::do_something::declarations();
                policy
                    .with_annotated_tool(tool, annotator)
                    .map_err(|error| OpenError::Policy(Box::new(error)))?
            }
        };
        let annotator_builtins = policy
            .annotators()
            .filter_map(|(name, binding)| binding.builtin.map(|builtin| (name.as_str().to_string(), builtin)))
            .collect();
        // A Sanitizer naming a model builtin on its declaration is served by the same backend
        // a binding naming that builtin resolves to.
        let mut bindings = in_use;
        bindings
            .sanitizers
            .extend(policy.sanitizer_builtins().map(|(name, builtin)| {
                (
                    name.as_str().to_string(),
                    crate::config::Implementation::Builtin(builtin.wire_name().to_string()),
                )
            }));
        let mut externals = ExternalServices::new(bindings, modules, annotator_builtins, gates)
            .map_err(|error| OpenError::Modules(error.to_string()))?;
        externals.credential_store = config.credential_store.clone();
        externals.environment_principal = config.environment_principal.clone();
        Ok(Deployment {
            config,
            resident: RuntimeEngine::from_policy(&policy, naming, people),
            externals: Arc::new(externals),
        })
    }

    /// This deployment serving `revision` of `line`: the same file and externals, with an
    /// engine that stamps what it decides with `revision`.
    fn at(&self, line: &DeploymentName, revision: u64) -> Deployment {
        Deployment {
            config: self.config.clone(),
            resident: self.resident.at(line, revision),
            externals: Arc::clone(&self.externals),
        }
    }

    /// The policy revision this deployment decides at; `None` before it serves a line.
    pub(crate) fn revision(&self) -> Option<u64> {
        self.resident.revision()
    }

    /// The policy revision this deployment decides at. A view serves only a deployment published
    /// on its line, so one at no revision is the runtime's own fault.
    fn serving_revision(&self) -> Result<u64, EventError> {
        self.revision()
            .ok_or_else(|| EventError::EngineInvariant("the serving deployment decides at no policy revision".into()))
    }

    /// The content key of this deployment's policy file.
    fn key(&self) -> String {
        crate::engine::policy_file_key(self.config.policy_file().bytes())
    }

    /// Answer the authorities and sanitizers `remedies` keeps from their bound parties in
    /// process: approve, and the body unchanged. A program that ran out of time is asked once
    /// more. An in-memory deployment only.
    fn answer_remedies(&mut self, remedies: Remedies) {
        let spares_programs = match remedies {
            Remedies::Live => return,
            Remedies::Programs => true,
            Remedies::StandIn => false,
        };
        let registry = self.resident.registry();
        let externals = Arc::get_mut(&mut self.externals)
            .expect("a deployment stands in for its remedies before anything shares its externals");
        externals.ask_late_programs_again();
        externals.stand_in_for_remedies(
            spares_programs,
            registry
                .authorities()
                .iter()
                .map(|authority| authority.name.as_str().to_string()),
            registry
                .sanitizers()
                .map(|sanitizer| sanitizer.name.as_str().to_string()),
        );
    }

    fn resident(&self) -> PolicyEngine<'_> {
        PolicyEngine::resident(&self.resident, Vec::new())
    }

    /// Read every selector the policy references once, through the bound sources, and ask
    /// each lookup entry for one member those answers owe; hold each answer to the reader
    /// shape rule. A source that fails or reports a malformed reader is a misconfiguration to
    /// refuse before this deployment serves, not a no-answer to discover under an agent. One
    /// lookup per provider proves the entry answers in shape at a cost that does not grow
    /// with the directory; a member it later answers badly refuses that act. A source that
    /// acts for the session principal is left out: no person has a session yet. Replay never
    /// runs this: it reads pins.
    async fn probe_sources(&self) -> Result<(), ProbeError> {
        use crate::external::settle_batch;
        use appa_engine::audience::AudienceEvidence;

        let audience = self.resident.registry().audience();
        // Both batches are built before they settle: a future borrowing its spec does not
        // type-check through the stream adapter as a lazy map.
        let selectors: Vec<_> = audience
            .referenced_selectors()
            .into_iter()
            .filter(|spec| !self.externals.source_acts_for_principal(&spec.provider))
            .map(|spec| self.probe_selector(audience, spec))
            .collect();
        let evidence = AudienceEvidence {
            sources: settle_batch(selectors).await.into_iter().collect::<Result<_, _>>()?,
            lookups: Vec::new(),
        };
        let owed = audience.member_lookups_owed(&evidence);
        let mut probed: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        let lookups: Vec<_> = owed
            .iter()
            .filter(|spec| {
                let answering = audience.lookup_target(&spec.provider).unwrap_or(&spec.provider);
                !self.externals.source_acts_for_principal(answering)
            })
            .filter(|spec| probed.insert(spec.provider.as_str()))
            .map(|spec| self.probe_lookup(audience, spec))
            .collect();
        for lookup in settle_batch(lookups).await {
            lookup?;
        }
        Ok(())
    }

    async fn probe_selector(
        &self,
        audience: &appa_engine::audience::AudienceRegistry,
        spec: &appa_engine::audience::SelectorSpec,
    ) -> Result<appa_engine::audience::SourceClaims, ProbeError> {
        use crate::consult::{Consult, MembersAnswer};
        use crate::external::ConsultOutcome;
        use appa_engine::audience::{AudienceEvidence, SourceClaims};

        let refused = |reason: String| ProbeError::Selector {
            provider: spec.provider.clone(),
            selector: spec.selector.clone(),
            reason,
        };
        let consult = Consult::audience_selector(
            &spec.provider,
            &spec.selector,
            self.templates_of(audience, &spec.provider),
        );
        let answer = match self.externals.consult(&consult, None, None).await {
            ConsultOutcome::Answer(answer) => MembersAnswer::from_wire(&answer)
                .ok_or_else(|| refused("the answer is not {\"members\": [\"<reader>\", ...]}".to_string()))?,
            ConsultOutcome::NoAnswer(reason) => return Err(refused(reason.diagnostic())),
        };
        let claims = SourceClaims {
            provider: spec.provider.clone(),
            selector: spec.selector.clone(),
            members: answer.members.into_iter().map(ReaderId::new).collect(),
        };
        let evidence = AudienceEvidence {
            sources: vec![claims.clone()],
            lookups: Vec::new(),
        };
        audience
            .expansions(&evidence, None)
            .map_err(|refusal| refused(refusal.to_string()))?;
        Ok(claims)
    }

    /// One owed lookup, asked of the entry the member's provider names; its principal is
    /// held to the same shape rule the live pin applies.
    async fn probe_lookup(
        &self,
        audience: &appa_engine::audience::AudienceRegistry,
        spec: &appa_engine::audience::LookupSpec,
    ) -> Result<(), ProbeError> {
        use crate::consult::{Consult, LookupAnswer};
        use crate::external::ConsultOutcome;
        use appa_engine::audience::well_formed_reader;

        let refused = |reason: String| ProbeError::Lookup {
            provider: spec.provider.clone(),
            member: spec.member.clone(),
            reason,
        };
        let answering = audience.lookup_target(&spec.provider).unwrap_or(&spec.provider);
        let consult = Consult::member_lookup(answering, &spec.member, self.templates_of(audience, &spec.provider));
        let principal = match self.externals.consult(&consult, None, None).await {
            ConsultOutcome::Answer(answer) => LookupAnswer::from_wire(&answer)
                .ok_or_else(|| refused("the answer is not {\"principal\": \"<reader>\" | null}".to_string()))?
                .principal
                .map(ReaderId::new),
            ConsultOutcome::NoAnswer(reason) => return Err(refused(reason.diagnostic())),
        };
        match principal {
            Some(principal) if !well_formed_reader(&spec.provider, &principal) => Err(refused(format!(
                "the answer names principal {:?}, which is neither an address nor a {}-qualified id",
                principal.as_str(),
                spec.provider
            ))),
            _ => Ok(()),
        }
    }

    /// A probed selector or owed lookup names a provider the policy registered.
    fn templates_of(&self, audience: &appa_engine::audience::AudienceRegistry, provider: &str) -> Vec<String> {
        crate::engine::selector_templates(audience, provider).expect("the probe reads only registered providers")
    }

    fn root_opening(
        &self,
        trajectory: &TrajectoryId,
        principal: Option<ReaderId>,
        settings: SessionSettings,
    ) -> Vec<appa_engine::fact::Fact> {
        self.resident
            .root_opening(trajectory, self.config.policy_file().bytes(), principal, settings)
    }
}

/// What a reload installed. The key identifies the exact file bytes, the identity the compiled
/// policy, and the revision where the file stands in this runtime's deployment line.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Reloaded {
    pub policy_key: String,
    pub policy_identity: String,
    pub policy_revision: u64,
    /// `true` when the installed revision differs from the one this runtime served before the
    /// swap, whether or not this reload published it. `false` when the serving revision did not
    /// move: the reload still ran every gate and swapped the deployment in, whose externals and
    /// reporting may differ.
    pub changed: bool,
}

/// A deployment loaded and not serving: [`Runtime::install`] makes it the runtime's serving
/// one, and [`Runtime::pinned`] serves it to one view alone. A failed probe here leaves the
/// serving deployment untouched. Cloning shares the loaded deployment.
#[derive(Clone)]
pub struct PreparedDeployment {
    /// The runtime that prepared it, the one [`Runtime::install`] and [`Runtime::pinned`]
    /// accept it from.
    runtime: std::sync::Weak<Shared>,
    deployment: Arc<Deployment>,
}

impl PreparedDeployment {
    /// [`Runtime::probe_sources`] over the prepared deployment.
    pub async fn probe_sources(&self) -> Result<(), ProbeError> {
        self.deployment.probe_sources().await
    }
}

/// A prepared deployment serving a published revision of a deployment line: what
/// [`Runtime::publish`] or [`Runtime::at_revision`] returns and [`Runtime::pinned`] serves.
/// It decides at the revision it was published as, and
/// a view serving it refuses with a retryable error once the line moves past that revision.
#[derive(Clone)]
pub struct PublishedDeployment {
    runtime: std::sync::Weak<Shared>,
    line: DeploymentName,
    deployment: Arc<Deployment>,
}

impl PublishedDeployment {
    /// The policy revision this deployment decides at.
    pub fn revision(&self) -> u64 {
        self.deployment
            .revision()
            .expect("a published deployment decides at a revision of its line")
    }
}

pub struct Runtime {
    inner: Arc<Inner>,
}

/// Which contract may release a spawn — a call that opens a child trajectory.
///
/// `Declared`: only a contract written for the tool's name; the wildcard, which covers
/// every ordinary call the policy does not write, covers no spawn. An agent the policy never
/// names is denied before it runs, with the reason as the model's feedback. `Wildcard`: the
/// wildcard covers a spawn as it covers any call. No caller chooses: the deployment reads it
/// off [`ToolNaming`], which carries the adapter a served runtime answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpawnCoverage {
    Declared,
    Wildcard,
}

/// Everything `open` and `open_in_memory` share before the log is chosen: the modules, the
/// consult gates, and the deployment compiled from the configuration.
struct Prepared {
    modules: crate::builtins::ModuleRegistry,
    gates: ConsultGates,
    deployment: Deployment,
    naming: ToolNaming,
}

impl Prepared {
    fn new(config: Config, modules: Option<PathBuf>, naming: ToolNaming) -> Result<Prepared, OpenError> {
        if config.keys_deferred() {
            return Err(OpenError::KeysDeferred);
        }
        let modules =
            crate::builtins::load(modules.as_deref()).map_err(|error| OpenError::Modules(error.to_string()))?;
        let gates = ConsultGates::per_runtime();
        let deployment = Deployment::load(config, &modules, gates.clone(), naming)?;
        gates.size_by(&deployment.config.externals);
        Ok(Prepared {
            modules,
            gates,
            deployment,
            naming,
        })
    }

    fn assemble(self, backend: Backend) -> Result<Runtime, OpenError> {
        let opened = match backend {
            Backend::Sqlite { path } => LogStore::open_archiving(&path),
            backend => LogStore::open(backend).map(|store| (store, None)),
        };
        let (store, archive) = opened.map_err(|error| match error {
            appa_eventlog::OpenError::Damaged { path, detail } => OpenError::Damaged(format!("{path}: {detail}")),
            error @ (appa_eventlog::OpenError::Newer { .. } | appa_eventlog::OpenError::Incompatible { .. }) => {
                OpenError::Schema(error.to_string())
            }
            error => OpenError::Storage(error.to_string()),
        })?;
        if let Some(archive) = archive {
            tracing::warn!(
                archive = %archive.display(),
                "the database was too old to upgrade; it was moved aside and its sessions cannot resume"
            );
        }
        self.with_store(Arc::new(store), DeploymentName::new(SERVING_LINE))
    }

    fn with_store(self, store: Arc<LogStore>, line: DeploymentName) -> Result<Runtime, OpenError> {
        let (deployment, new) = serve(&store, &line, &self.deployment)?;
        if new {
            trace_published(&line, &deployment);
        }
        Ok(Runtime {
            inner: Arc::new(Inner {
                shared: Arc::new(Shared {
                    views: Arc::new(crate::engine::HeldViews::new(store.view_cache_bytes())),
                    recorder_cursors: recorders::Cursors::default(),
                    deployment: std::sync::RwLock::new(Arc::new(deployment)),
                    line,
                    revisions: std::sync::Mutex::new(std::collections::BTreeMap::new()),
                    modules: self.modules,
                    events: std::sync::Mutex::new(crate::events::EventLog::default()),
                    gates: self.gates,
                    naming: self.naming,
                    working_directories: std::sync::Mutex::new(std::collections::HashMap::new()),
                    spawn_holds: spawn_hold::SpawnHolds::default(),
                    launches: launch::Launches::default(),
                    installing: std::sync::Mutex::new(()),
                }),
                store,
                transcriber: None,
                unanswered: None,
                #[cfg(feature = "archestra")]
                archestra_context: None,
                pinned: None,
            }),
        })
    }
}

/// The deployment line a runtime serves when no view pins another: the one line of a
/// standalone runtime.
const SERVING_LINE: &str = "default";

/// How many times serving a deployment reads the head again after another publisher moved it.
const PUBLISH_ATTEMPTS: u32 = 8;

/// Serve the revision that names this deployment's policy file, retrying if the head moves.
fn serve(store: &LogStore, line: &DeploymentName, deployment: &Deployment) -> Result<(Deployment, bool), OpenError> {
    let mut key = None;
    for _ in 0..PUBLISH_ATTEMPTS {
        let head = store
            .head(line)
            .map_err(|error| OpenError::Publish(error.to_string()))?;
        match publish_at_head(store, line, deployment, head, &mut key) {
            Ok(result) => return Ok(result),
            Err(PublishError::Moved { .. }) => continue,
            Err(error) => return Err(OpenError::Publish(error.to_string())),
        }
    }
    Err(OpenError::Publish(format!(
        "the head of deployment {line} moved under {PUBLISH_ATTEMPTS} publishes in a row"
    )))
}

/// Reuse the observed head when it names this policy file, or publish a new head.
/// The flag indicates whether a revision was published. The caller can reuse the key on retries.
fn publish_at_head(
    store: &LogStore,
    line: &DeploymentName,
    deployment: &Deployment,
    head: Option<PolicyHead>,
    key: &mut Option<PolicyFileKey>,
) -> Result<(Deployment, bool), PublishError> {
    let bytes = deployment.config.policy_file().bytes();
    if let Some(head) = &head
        && head.key == *key.get_or_insert_with(|| PolicyFileKey::of(bytes))
    {
        return Ok((deployment.at(line, head.revision.value()), false));
    }
    let published = store.publish(line, head.map(|head| head.revision), bytes)?;
    Ok((deployment.at(line, published.revision.value()), true))
}

/// Traced by the caller once it holds nothing, so a subscriber may call back into the runtime.
fn trace_published(line: &DeploymentName, published: &Deployment) {
    tracing::info!(
        deployment = %line,
        policy_revision = published
            .revision()
            .expect("a served deployment decides at a revision of its line"),
        policy_key = %published.key(),
        "published the policy as the deployment's head"
    );
}

/// An external a step consulted that gave no usable answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unanswered {
    pub role: ExternalRole,
    pub name: String,
}

/// The externals one trace's consults left without a usable answer, since the last step took
/// them.
#[derive(Default)]
pub(crate) struct UnansweredConsults(std::sync::Mutex<Vec<Unanswered>>);

impl UnansweredConsults {
    pub(crate) fn note(&self, unanswered: Unanswered) {
        let mut asked = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if !asked.contains(&unanswered) {
            asked.push(unanswered);
        }
    }

    #[cfg(feature = "daemon")]
    pub(crate) fn take(&self) -> Vec<Unanswered> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }
}

struct Inner {
    shared: Arc<Shared>,
    store: Arc<LogStore>,
    /// Where this view's sessions hand a record of every consult they make.
    transcriber: Option<Arc<dyn ConsultTranscriber>>,
    /// Where this view's sessions note each external a consult left without a usable answer.
    unanswered: Option<Arc<UnansweredConsults>>,
    #[cfg(feature = "archestra")]
    archestra_context: Option<String>,
    /// The deployment this view serves in place of the shared one; see [`Runtime::pinned`].
    pinned: Option<Pinned>,
}

/// A view's own deployment line, and the deployment serving its head.
#[derive(Clone)]
struct Pinned {
    line: DeploymentName,
    deployment: Arc<Deployment>,
}

/// One engine this process compiled beside the serving deployment's own: the content key of
/// the policy file, the revision it stamps, and the digest of the inventory it compiles with.
/// The file is named by its content and not by its line, so views over different stores whose
/// lines share a name never share an engine.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct RevisionKey {
    /// The line the engine decides for. A cached engine carries its line and revision, and a
    /// family's opening is judged against both, so two lines that published the same bytes at
    /// the same revision number never share one engine.
    line: String,
    file: String,
    revision: u64,
    inventory: Option<String>,
}

/// Everything of a runtime but its store: one object, held by the runtime and by every
/// view [`Runtime::on`] makes of it, so a reload through any of them serves every view
/// that pins no deployment.
struct Shared {
    views: Arc<crate::engine::HeldViews>,
    /// How far each recorder has read each family.
    recorder_cursors: recorders::Cursors,
    deployment: std::sync::RwLock<Arc<Deployment>>,
    /// The deployment line the shared deployment serves the head of.
    line: DeploymentName,
    /// Engines compiled from stored revisions: the replay-only engines of revisions a family's
    /// log was decided under, and the head's engine compiled with a family's opening inventory.
    /// Each successful [`Runtime::install`] clears the map. A resolution already made keeps its
    /// engines' `Arc`s and decides without recompiling. A later resolution that misses the map
    /// compiles again: a replay-only engine from the file the store holds for its revision, the
    /// deciding engine from the serving deployment's file.
    revisions: std::sync::Mutex<std::collections::BTreeMap<RevisionKey, Arc<RuntimeEngine>>>,
    modules: crate::builtins::ModuleRegistry,
    /// What this runtime did, as opposed to what the engine decided: bounded, in this
    /// process, and gone on restart. A diagnostic only — see [`crate::events`].
    events: std::sync::Mutex<crate::events::EventLog>,
    /// The gates every process-costing consult of this runtime passes; deployment reloads
    /// clone them, so old and new snapshots contend on the same permits.
    gates: ConsultGates,
    /// Which deployment this is: how its policy names tools, the spelling the model can
    /// dispatch, and which contracts release a spawn. Settled at open and unchanged by a
    /// reload — it is the deployment kind, not the policy.
    naming: ToolNaming,
    /// The directory each root's harness last proposed a call from: a session's property,
    /// not a call's, so a remedy's rewritten call is annotated in it too. In this process
    /// only; after a restart the next proposal reports it again.
    working_directories: std::sync::Mutex<std::collections::HashMap<TrajectoryId, String>>,
    spawn_holds: spawn_hold::SpawnHolds,
    launches: launch::Launches,
    /// Taken by [`Runtime::install`] from its publish through its swap, gate sizing and cache
    /// clear, so concurrent installs on this runtime swap in their deployments in the order
    /// they publish.
    installing: std::sync::Mutex<()>,
}

/// The trajectory an actor's events belong to: the child when the harness names one.
pub(crate) fn acting_trajectory(actor: &Actor) -> &TrajectoryId {
    actor.child.as_ref().unwrap_or(&actor.root)
}

fn inventory_refused(error: appa_runtime_api::ParseRefusal) -> EventError {
    EventError::InventoryRefused(refusal_detail(error))
}

/// What a refused parse says, whichever way it was refused.
pub(crate) fn refusal_detail(refusal: appa_runtime_api::ParseRefusal) -> String {
    let (appa_runtime_api::ParseRefusal::Unreadable { detail } | appa_runtime_api::ParseRefusal::Malformed { detail }) =
        refusal;
    detail
}

impl Runtime {
    /// Embed the existing runtime over host-managed storage without changing
    /// policy naming, hook semantics, or starting an HTTP server.
    pub fn open_with_store(
        config: Config,
        store: Arc<LogStore>,
        modules: Option<PathBuf>,
    ) -> Result<Runtime, OpenError> {
        Prepared::new(config, modules, ToolNaming::AsAuthored)?.with_store(store, DeploymentName::new(SERVING_LINE))
    }

    /// [`Runtime::open_with_store`] serving `line` in place of the default one, for tests that
    /// share one database: two runtimes serving different policies on one line fence each
    /// other's decisions, as two processes would.
    #[cfg(all(test, feature = "postgres"))]
    pub(crate) fn open_with_store_on(
        config: Config,
        store: Arc<LogStore>,
        line: DeploymentName,
    ) -> Result<Runtime, OpenError> {
        Prepared::new(config, None, ToolNaming::AsAuthored)?.with_store(store, line)
    }

    /// [`Runtime::open_with_store`] for a host that names tools through an adapter of its
    /// own, under [`AdapterName::Embedded`]: the policy is resolved the way a served
    /// deployment resolves it, so canonical rules, `aliases` and the adapter's
    /// spelling of a tool to the model all apply. The host identifies every call through the
    /// same adapter before it hands the event over.
    pub fn open_with_store_as(
        config: Config,
        store: Arc<LogStore>,
        modules: Option<PathBuf>,
        adapter: Adapter,
    ) -> Result<Runtime, OpenError> {
        if (adapter.spell)(&appa_runtime_api::CanonicalTool::control()).is_none() {
            return Err(OpenError::UnspelledControlTool);
        }
        Prepared::new(config, modules, ToolNaming::Canonical { adapter })?
            .with_store(store, DeploymentName::new(SERVING_LINE))
    }

    /// This runtime over another store: the same deployment, consult gates and diagnostics,
    /// with every log read and write going to `store`. A host that leases a connection for
    /// one dispatch ([`LogStore::lease`]) handles that dispatch through such a view, so the
    /// engine's records land in the transaction the lease holds.
    pub fn on(&self, store: Arc<LogStore>) -> Runtime {
        self.view(|view| {
            view.store = store;
            view.transcriber = None;
        })
    }

    /// Override the number of committed batches between PostgreSQL view checkpoints (default 64).
    /// Shared across every leased and encrypted view of this runtime's underlying PostgreSQL store.
    pub fn set_checkpoint_interval(&self, interval: std::num::NonZeroU64) {
        self.inner.store.set_checkpoint_interval(interval);
    }

    #[cfg(all(test, feature = "postgres"))]
    pub(crate) fn full_replays(&self) -> usize {
        self.inner
            .shared
            .views
            .full_replays
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// This view with every consult its sessions make handed to `transcriber`, once the
    /// consult's outcome is known. Deployment probes and [`Runtime::on`] views of it
    /// transcribe nothing.
    pub fn transcribing(&self, transcriber: Arc<dyn ConsultTranscriber>) -> Runtime {
        self.view(|view| view.transcriber = Some(transcriber))
    }

    /// This view with every external its sessions' consults leave without a usable answer
    /// noted in `unanswered`.
    #[cfg(feature = "daemon")]
    pub(crate) fn noting_unanswered(&self, unanswered: Arc<UnansweredConsults>) -> Runtime {
        self.view(|view| view.unanswered = Some(unanswered))
    }

    /// A request-scoped opaque context returned only to the host's archestra
    /// endpoint. It is never part of a consult artifact, record, or trajectory.
    #[cfg(feature = "archestra")]
    pub fn with_archestra_context(&self, context: String) -> Runtime {
        self.view(|view| view.archestra_context = Some(context))
    }

    /// This view serving `deployment`'s line instead of the runtime's serving one: every root it
    /// opens belongs to that line, and every event it decides and consult it makes reads this
    /// deployment, whatever a concurrent [`Runtime::install`] swaps in. A host that serves many
    /// policies from one runtime publishes each to its own line and dispatches each through a
    /// view pinned to that line's head. Once the line moves past the revision the deployment
    /// was published as, the view refuses with a retryable error until the host pins the new
    /// head. A family of another line is refused. [`Runtime::on`] and [`Runtime::transcribing`]
    /// views of this one keep the pin.
    ///
    /// A pin selects the policy and its externals, not whose trajectories a view reaches.
    /// A host serving several tenants from one runtime gives each dispatch its tenant's
    /// store through [`Runtime::on`], a store that reads and writes that tenant's logs
    /// alone, and names roots uniquely across the whole runtime: the runtime's in-process
    /// diagnostics and each root's last working directory are keyed by root id alone.
    ///
    /// The `command` gate, each model builtin's gate and the `jev` connection pool are the
    /// runtime's, shared by every deployment it serves or pins. The serving deployment's
    /// `max_concurrent` sizes each model gate; a pinned one's does not. The jev pool is keyed
    /// by endpoint and each request carries its own deployment's key.
    ///
    /// # Panics
    ///
    /// On a deployment another runtime prepared.
    pub fn pinned(&self, deployment: &PublishedDeployment) -> Runtime {
        assert!(
            std::ptr::eq(deployment.runtime.as_ptr(), Arc::as_ptr(&self.inner.shared)),
            "the deployment was published by another runtime"
        );
        let pinned = Pinned {
            line: deployment.line.clone(),
            deployment: Arc::clone(&deployment.deployment),
        };
        self.view(|view| view.pinned = Some(pinned))
    }

    /// Serve an existing revision with `prepared`'s externals, without publishing anything.
    /// The prepared policy file must match the file stored for that revision.
    ///
    /// A host that freezes publishing reads the head, prepares its stored file with current
    /// credentials, and pins this handle through [`Runtime::pinned`]. A concurrent publish
    /// cannot make this operation publish the old file again. If the line has moved past
    /// `revision`, the pinned view refuses retryably at dispatch and commits nothing.
    ///
    /// # Panics
    ///
    /// On a deployment another runtime prepared.
    pub fn at_revision(
        &self,
        line: &DeploymentName,
        prepared: &PreparedDeployment,
        revision: appa_engine::profile::PolicyRevision,
    ) -> Result<PublishedDeployment, OpenError> {
        let deployment = self.own(prepared);
        let stored = self
            .inner
            .store
            .policy_file(line, revision)
            .map_err(|error| OpenError::Storage(error.to_string()))?;
        let key = appa_engine::profile::PolicyFileKey::of(deployment.config.policy_file().bytes());
        if appa_engine::profile::PolicyFileKey::of(&stored) != key {
            return Err(OpenError::PolicyRevisionMismatch {
                deployment: line.clone(),
                revision,
            });
        }
        Ok(PublishedDeployment {
            runtime: Arc::downgrade(&self.inner.shared),
            line: line.clone(),
            deployment: Arc::new(deployment.at(line, revision.value())),
        })
    }

    /// Publish a prepared deployment as the head of `line`: the head's own revision when the
    /// head already names its policy file, or the line's next revision. Every family of `line`
    /// decides at that revision from then on: a decision made at an earlier revision no longer
    /// commits, and is made again at the head.
    ///
    /// # Panics
    ///
    /// On a deployment another runtime prepared.
    pub fn publish(
        &self,
        line: &DeploymentName,
        prepared: &PreparedDeployment,
    ) -> Result<PublishedDeployment, OpenError> {
        let deployment = self.own(prepared);
        let (published, new) = serve(&self.inner.store, line, &deployment)?;
        Ok(self.published(line, published, new))
    }

    /// Publish only while `line` stands at `expected`, or `None` before its first revision.
    /// Hosts read the head before validating their current policy inputs, then pass that
    /// revision here. A competing publish returns [`OpenError::PolicyHeadMoved`]; this call
    /// never retries against a newer head. The host must read and validate its inputs again.
    ///
    /// Matching policy bytes reuse the expected revision without publishing. A later publish
    /// can fence the returned view at dispatch, as with [`Runtime::at_revision`].
    /// New revisions record the same publication diagnostic as [`Runtime::publish`].
    ///
    /// # Panics
    ///
    /// On a deployment another runtime prepared.
    pub fn publish_if_head(
        &self,
        line: &DeploymentName,
        prepared: &PreparedDeployment,
        expected: Option<appa_engine::profile::PolicyRevision>,
    ) -> Result<PublishedDeployment, OpenError> {
        let deployment = self.own(prepared);
        let moved = |head| OpenError::PolicyHeadMoved {
            deployment: line.clone(),
            head,
        };
        let head = self
            .inner
            .store
            .head(line)
            .map_err(|error| OpenError::Storage(error.to_string()))?;
        if head.as_ref().map(|head| head.revision) != expected {
            return Err(moved(head.map(|head| head.revision)));
        }
        let (published, new) =
            publish_at_head(&self.inner.store, line, &deployment, head, &mut None).map_err(|error| match error {
                PublishError::Moved { head } => moved(head),
                error => OpenError::Publish(error.to_string()),
            })?;
        Ok(self.published(line, published, new))
    }

    fn published(&self, line: &DeploymentName, published: Deployment, new: bool) -> PublishedDeployment {
        if new {
            trace_published(line, &published);
            self.record(
                None,
                crate::events::RuntimeEvent::PolicyPublished {
                    deployment: line.to_string(),
                    revision: published
                        .revision()
                        .expect("a served deployment decides at a revision of its line"),
                    policy_key: published.key(),
                },
            );
        }
        PublishedDeployment {
            runtime: Arc::downgrade(&self.inner.shared),
            line: line.clone(),
            deployment: Arc::new(published),
        }
    }

    /// Another view of this runtime's shared state: this view's store, transcriber and pin,
    /// with what `vary` changes.
    fn view(&self, vary: impl FnOnce(&mut Inner)) -> Runtime {
        let mut inner = Inner {
            shared: Arc::clone(&self.inner.shared),
            store: Arc::clone(&self.inner.store),
            transcriber: self.inner.transcriber.clone(),
            unanswered: self.inner.unanswered.clone(),
            #[cfg(feature = "archestra")]
            archestra_context: self.inner.archestra_context.clone(),
            pinned: self.inner.pinned.clone(),
        };
        vary(&mut inner);
        Runtime { inner: Arc::new(inner) }
    }

    /// Run every check an open over `modules` under `adapter` runs, without a store, a network
    /// request or a deployment kept: for a host that validates a document it will serve later,
    /// with or without its keys ([`Config::hosted_included_deferred`]).
    pub fn check_hosted(config: Config, modules: Option<PathBuf>, adapter: Adapter) -> Result<(), OpenError> {
        if (adapter.spell)(&appa_runtime_api::CanonicalTool::control()).is_none() {
            return Err(OpenError::UnspelledControlTool);
        }
        let modules =
            crate::builtins::load(modules.as_deref()).map_err(|error| OpenError::Modules(error.to_string()))?;
        Deployment::assemble(
            config,
            &modules,
            ConsultGates::per_runtime(),
            ToolNaming::Canonical { adapter },
        )
        .map(drop)
    }

    /// Run the serving load checks without opening a store, making network requests,
    /// or activating a deployment. Unknown inventory is reported, not rejected.
    pub(crate) fn validate_served(
        config: Config,
        adapter: Adapter,
    ) -> Result<crate::tool_validation::ValidationReport, OpenError> {
        let report = crate::tool_validation::resolve(
            config.policy_file().value(),
            adapter,
            &config.inventory,
            &config.aliases,
        )
        .report;
        Prepared::new(config, None, ToolNaming::Canonical { adapter })?;
        Ok(report)
    }

    /// Note one thing this runtime did. Infallible and best-effort by construction: a
    /// diagnostic must never fail a decision the engine has already made, and the lock is
    /// held only for the insert.
    ///
    /// `root` is the family's root, never the acting trajectory. The log is keyed by family
    /// because that is the unit a report is about and the unit the per-list bound applies to;
    /// filing a subagent's event under the subagent would put it outside its own family's
    /// account and leave [`crate::events::EventLog::recent_root`] naming an id no log reads
    /// for. `None` is for what happens before any family is known.
    pub(crate) fn record(&self, root: Option<&TrajectoryId>, event: crate::events::RuntimeEvent) {
        self.inner.record(root, event);
    }
}

impl Inner {
    fn note_working_directory(&self, root: &TrajectoryId, cwd: Option<&str>) {
        if let Some(cwd) = cwd {
            self.shared
                .working_directories
                .lock()
                .expect("the working-directory mutex is never poisoned: no panic runs while it is held")
                .insert(root.clone(), cwd.to_string());
        }
    }

    fn working_directory(&self, root: &TrajectoryId) -> Option<String> {
        self.shared
            .working_directories
            .lock()
            .expect("the working-directory mutex is never poisoned: no panic runs while it is held")
            .get(root)
            .cloned()
    }

    /// Note a failed store operation as a closed class.
    ///
    /// Takes the *typed* error, deliberately. Every one of these errors carries free text —
    /// a root id, a path, a `rusqlite` message — and the call sites below convert them to
    /// strings a line later. Classifying after that conversion would mean reading prose, so
    /// the class is taken here, where the variant is still a variant.
    fn note_store_error<'a>(
        &self,
        root: Option<&TrajectoryId>,
        operation: crate::events::StoreOperation,
        error: impl Into<appa_eventlog::StoreErrorClass> + 'a,
    ) {
        self.record(
            root,
            crate::events::RuntimeEvent::StoreError {
                operation,
                class: error.into(),
            },
        );
    }

    /// See [`Runtime::record`]. Lives here because a `Session` holds the `Inner`, not the
    /// `Runtime`, and the consults worth timing happen inside a session.
    pub(crate) fn record(&self, root: Option<&TrajectoryId>, event: crate::events::RuntimeEvent) {
        crate::telemetry::runtime_event(root, &event);
        self.insert_event(root, event);
    }

    /// [`Inner::record`] without its telemetry, for a caller that emits that only once it
    /// holds no lock.
    fn insert_event(&self, root: Option<&TrajectoryId>, event: crate::events::RuntimeEvent) {
        self.shared
            .events
            .lock()
            .expect("the event mutex is never poisoned: no panic runs while it is held")
            .record(root, event);
    }

    /// See [`crate::events::EventLog::no_remedy_causes`].
    fn no_remedy_causes(&self, root: &TrajectoryId) -> Vec<NoRemedy> {
        self.shared
            .events
            .lock()
            .expect("the event mutex is never poisoned: no panic runs while it is held")
            .no_remedy_causes(root)
    }

    /// See [`crate::events::EventLog::events`].
    #[cfg(feature = "daemon")]
    pub(crate) fn events(&self, root: &TrajectoryId) -> crate::events::Events {
        self.shared
            .events
            .lock()
            .expect("the event mutex is never poisoned: no panic runs while it is held")
            .events(root)
    }

    /// See [`crate::events::EventLog::recent_root`].
    #[cfg(feature = "daemon")]
    pub(crate) fn recent_root(
        &self,
        window: std::time::Duration,
        selected: Option<&TrajectoryId>,
    ) -> crate::events::Recent {
        self.shared
            .events
            .lock()
            .expect("the event mutex is never poisoned: no panic runs while it is held")
            .recent_root(window, selected)
    }

    /// The deployment line this view serves.
    pub(crate) fn line(&self) -> &DeploymentName {
        match &self.pinned {
            Some(pinned) => &pinned.line,
            None => &self.shared.line,
        }
    }

    fn deployment(&self) -> Arc<Deployment> {
        match &self.pinned {
            Some(pinned) => Arc::clone(&pinned.deployment),
            None => Arc::clone(
                &self
                    .shared
                    .deployment
                    .read()
                    .expect("the deployment lock is never poisoned: no panic runs while it is held"),
            ),
        }
    }

    /// The trust chain `log`'s family is judged under: the chain a label it stores outside the
    /// log is named in, and resolved by when read back.
    pub(super) fn trust_chain(
        &self,
        deployment: &Deployment,
        log: &Log,
    ) -> Result<appa_engine::registry::TrustChain, EventError> {
        Ok(self.resolve_policy(deployment, log)?.engine().trust_chain().clone())
    }

    /// The engines that judge `log`'s family while `deployment` serves this view's line.
    ///
    /// A family that follows the line is judged at the deployment's revision — by the
    /// deployment's own engine, or by that revision's file compiled with the family's opening
    /// inventory — with a replay-only engine for every earlier revision the log is stamped with.
    /// A family of another line, or a log stamped later than this deployment's revision, is
    /// refused: the second is retryable once this view serves the newer head.
    pub(super) fn resolve_policy<'a>(
        &self,
        deployment: &'a Deployment,
        log: &Log,
    ) -> Result<PolicyEngine<'a>, EventError> {
        let line = self.line();
        let followed = log.deployment();
        if followed != line {
            return Err(EventError::PolicyUnavailable(format!(
                "the family of {} follows deployment {followed}, not {line}",
                log.root().as_str()
            )));
        }
        let revision = deployment.serving_revision()?;
        if let Some(stamp) = log.stamp().map(|stamp| stamp.value())
            && stamp > revision
        {
            return Err(EventError::PolicyMoved {
                deployment: line.to_string(),
                head: stamp.to_string(),
            });
        }
        let inventory = stored_inventory(log.policy_file())?;
        let earlier = log
            .revisions()
            .into_iter()
            .map(|earlier| earlier.value())
            .filter(|earlier| *earlier < revision)
            .map(|earlier| self.replay_engine(earlier, inventory.as_ref()))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(match inventory {
            None => PolicyEngine::resident(&deployment.resident, earlier),
            Some(inventory) => PolicyEngine::compiled(self.inventory_engine(deployment, &inventory)?, earlier),
        }
        .with_views(Arc::clone(&self.shared.views)))
    }

    /// The replay-only engine of `revision` of this view's line, compiled once from the file the
    /// store holds for it with no externals: it validates the batches that revision decided and
    /// consults nothing.
    fn replay_engine(
        &self,
        revision: u64,
        inventory: Option<&appa_runtime_api::inventory::ToolInventory>,
    ) -> Result<Arc<RuntimeEngine>, EventError> {
        let line = self.line();
        let stamp = appa_engine::profile::PolicyRevision::new(revision);
        let file = self.store.policy_key(line, stamp).map_err(read_refused)?;
        let key = RevisionKey {
            line: line.to_string(),
            file: file.as_str().to_string(),
            revision,
            inventory: inventory.map(inventory_digest),
        };
        self.compiled(key, || {
            let bytes = self
                .store
                .policy_file(line, appa_engine::profile::PolicyRevision::new(revision))
                .map_err(read_refused)?;
            compile_stored_with_inventory(&bytes, inventory, self.shared.naming).map_err(EventError::PolicyUnavailable)
        })
    }

    /// `deployment`'s file compiled with a family's opening inventory, deciding at the
    /// deployment's revision beside the deployment's own externals.
    fn inventory_engine(
        &self,
        deployment: &Deployment,
        inventory: &appa_runtime_api::inventory::ToolInventory,
    ) -> Result<Arc<RuntimeEngine>, EventError> {
        let key = RevisionKey {
            line: self.line().to_string(),
            file: deployment.key(),
            revision: deployment.serving_revision()?,
            inventory: Some(inventory_digest(inventory)),
        };
        self.compiled(key, || {
            let compiled = compile_stored_with_inventory(
                deployment.config.policy_file().bytes(),
                Some(inventory),
                self.shared.naming,
            )
            .map_err(EventError::PolicyUnavailable)?;
            validate_deployment(&compiled, &deployment.config.externals)
                .map_err(|error| EventError::PolicyUnavailable(error.to_string()))?;
            Ok(compiled)
        })
    }

    /// The engine `key` names, compiled once. The compile stays outside the lock — it is the
    /// expensive step, and the mutex's "no panic runs while it is held" reading must keep
    /// holding — so a race can still compile twice, but only one result is ever cached and
    /// handed out.
    fn compiled(
        &self,
        key: RevisionKey,
        compile: impl FnOnce() -> Result<appa_policy::Config, EventError>,
    ) -> Result<Arc<RuntimeEngine>, EventError> {
        let cache = || {
            self.shared
                .revisions
                .lock()
                .expect("the revision-engine mutex is never poisoned: no panic runs while it is held")
        };
        if let Some(engine) = cache().get(&key) {
            return Ok(Arc::clone(engine));
        }
        let naming = self.shared.naming;
        let people = Arc::new(self.deployment().config.externals.people());
        let engine = Arc::new(RuntimeEngine::from_policy(&compile()?, naming, people).at(self.line(), key.revision));
        Ok(Arc::clone(cache().entry(key).or_insert(engine)))
    }

    pub(super) fn log(&self, root: &TrajectoryId) -> Result<Log, EventError> {
        self.store
            .log(root)
            .inspect_err(|error| self.note_store_error(Some(root), crate::events::StoreOperation::Read, error))
            .map_err(read_refused)
    }

    /// Begin one read-decide-append step on `root`'s log; see [`LogStore::step`].
    pub(super) fn step(&self, root: &TrajectoryId) -> Result<appa_eventlog::Step<'_>, EventError> {
        self.store
            .step(root)
            .inspect_err(|error| self.note_store_error(Some(root), crate::events::StoreOperation::Read, error))
            .map_err(read_refused)
    }

    /// `root`'s log as it stands within `step`.
    pub(super) fn step_log(&self, step: &appa_eventlog::Step<'_>, root: &TrajectoryId) -> Result<Log, EventError> {
        step.log()
            .inspect_err(|error| self.note_store_error(Some(root), crate::events::StoreOperation::Read, error))
            .map_err(read_refused)
    }

    pub(super) fn step_body(
        &self,
        step: &appa_eventlog::Step<'_>,
        root: &TrajectoryId,
        at: appa_engine::value::BodyAt,
        digest: appa_engine::value::RawResultDigest,
    ) -> Result<std::sync::Arc<str>, EventError> {
        step.body(at, digest)
            .inspect_err(|error| self.note_store_error(Some(root), crate::events::StoreOperation::Read, error))
            .map_err(read_refused)
    }

    /// Record one host observation in this root's log, at the position the append is tried
    /// at, unconditionally. A write that depends on what stands at that position derives it
    /// through [`Inner::append_host_with`] instead.
    fn append_host(&self, root: &TrajectoryId, observation: &HostObservation) -> Result<(), EventError> {
        self.append_host_with(root, |_| Ok((Some(observation.clone()), ())))
    }

    /// [`Inner::write_host`] for a record no policy revision judged, which no publish fences.
    fn append_host_with<Refusal: From<EventError>, Answer>(
        &self,
        root: &TrajectoryId,
        derive: impl Fn(&Log) -> Result<(Option<HostObservation>, Answer), Refusal>,
    ) -> Result<Answer, Refusal> {
        self.write_host(root, |log| {
            let (observation, answer) = derive(log)?;
            Ok((observation.map(HostWrite::unfenced), answer))
        })
    }

    /// Record one host observation derived from the very position it will be written at, so
    /// a writer that loses the compare-and-swap decides again against what won rather than
    /// replaying a decision the log has moved past. `None` means there is nothing left to
    /// record.
    ///
    /// The derivation is the enforcement point for every rule the host records carry: it
    /// sees only what is durable at the position it writes at, so a standing another writer
    /// ended between the read and the write is ended for this writer too.
    ///
    /// The error is the caller's, so a derivation that refuses — an offer already executing,
    /// a standing that is no longer the one being spent — says so in its own vocabulary
    /// instead of through this one.
    ///
    /// Read, derive, append; on a lost compare-and-swap, read again and derive again. The
    /// answer handed back is the one the derivation that landed produced, so a caller learns
    /// what was true where its record went and not what an earlier read showed it.
    ///
    /// A write judged under a policy revision commits only while that revision is the head: a
    /// publish between the judgment and the append writes nothing and answers
    /// [`EventError::PolicyMoved`].
    pub(super) fn write_host<Refusal: From<EventError>, Answer>(
        &self,
        root: &TrajectoryId,
        derive: impl Fn(&Log) -> Result<(Option<HostWrite>, Answer), Refusal>,
    ) -> Result<Answer, Refusal> {
        for _ in 0..HOST_ATTEMPTS {
            let step = self.step(root)?;
            let log = self.step_log(&step, root)?;
            let (write, answer) = derive(&log)?;
            let Some(HostWrite { observation, fence }) = write else {
                return Ok(answer);
            };
            let appended = match fence {
                None => step.append_host(&log, &observation),
                Some(revision) => step.append_host_fenced(&log, &observation, revision),
            };
            match appended {
                Ok(()) => return Ok(answer),
                Err(appa_eventlog::AppendError::Conflict { .. }) => continue,
                Err(appa_eventlog::AppendError::PolicyMoved { head }) => {
                    return Err(EventError::PolicyMoved {
                        deployment: self.line().to_string(),
                        head: head.map_or_else(|| "none".to_string(), |head| head.to_string()),
                    }
                    .into());
                }
                Err(error) => {
                    self.note_store_error(Some(root), crate::events::StoreOperation::Append, &error);
                    return Err(EventError::Storage(error.to_string()).into());
                }
            }
        }
        Err(EventError::Contended {
            attempts: HOST_ATTEMPTS,
        }
        .into())
    }
}

/// One host record on its way to the log, and the policy revision it was judged under where
/// a revision judged it.
pub(super) struct HostWrite {
    observation: HostObservation,
    fence: Option<appa_engine::profile::PolicyRevision>,
}

impl HostWrite {
    fn unfenced(observation: HostObservation) -> HostWrite {
        HostWrite {
            observation,
            fence: None,
        }
    }

    pub(super) fn judged(observation: HostObservation, revision: appa_engine::profile::PolicyRevision) -> HostWrite {
        HostWrite {
            observation,
            fence: Some(revision),
        }
    }
}

/// How many times a host write re-derives against a position another writer took before it
/// gives up. Every contender records one observation, so a family loses this many races only
/// when it is being written by far more than it has actors.
const HOST_ATTEMPTS: u32 = 8;

/// What this family's records say right now. Read at the position the answer is about: a
/// claim's bound and a turn's end are both about when, so a reduction is only true of the
/// moment it was taken at.
fn reduced(log: &Log) -> HostState {
    HostState::fold(log.host_records(), std::time::SystemTime::now())
}

/// The one live vouch this family holds behind `key`.
#[cfg(any(test, feature = "daemon"))]
fn standing_in(log: &Log, key: &PermitKey) -> Result<host::LiveVouch, Unvouched> {
    reduced(log).standing(key)
}

/// Which family stands behind a key, as a read that may not fail quietly answers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Holder {
    One(TrajectoryId),
    Nobody,
    Ambiguous,
}

/// Why [`Runtime::open_root_fork`] opened no independent conversation-root fork.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RootForkRefusal {
    #[error("the parent trajectory is not open in its family")]
    ParentUnavailable,
    #[error("the new root ID names its source family, source trajectory, or an unrelated existing root")]
    RootIdConflict,
    #[error("the root fork is already open under another line variant")]
    LineVariantMismatch,
    #[error("the root fork could not be opened: {0}")]
    Refused(String),
}

/// The settings the family's opening pinned: the log's first record is its opening.
fn pinned_settings(log: &Log) -> &SessionSettings {
    const UNPINNED: &SessionSettings = &SessionSettings {
        auto_apply: appa_runtime_api::AutoApply::RulingsOnly,
        line_variant: None,
    };
    match log.facts().first() {
        Some(appa_engine::fact::Fact::TrajectoryOpened(opening)) => &opening.settings,
        _ => UNPINNED,
    }
}

fn read_refused(error: appa_eventlog::ReadError) -> EventError {
    match error {
        appa_eventlog::ReadError::UnknownRoot { .. } => EventError::UnknownTrajectory,
        appa_eventlog::ReadError::LegacyFamily { .. } => EventError::LegacyFamily,
        error @ (appa_eventlog::ReadError::Undecodable { .. }
        | appa_eventlog::ReadError::UndecodableKey { .. }
        | appa_eventlog::ReadError::DetachedBody { .. }) => EventError::UntrustedLog(error.to_string()),
        error @ (appa_eventlog::ReadError::PolicyFileMissing { .. }
        | appa_eventlog::ReadError::PolicyFileMismatch { .. }
        | appa_eventlog::ReadError::UnknownRevision { .. }) => EventError::PolicyUnavailable(error.to_string()),
        error => EventError::Storage(error.to_string()),
    }
}

impl Runtime {
    /// Opens the modules, the engine, and the store. The `[policy]`
    /// table compiles through the documented dialect into the engine's
    /// registry — every surface and algebraic load lint runs here, and
    /// a policy this deployment cannot honor is refused before
    /// anything opens.
    pub fn open(config: Config, db: PathBuf, modules: Option<PathBuf>) -> Result<Runtime, OpenError> {
        let prepared = Prepared::new(config, modules, ToolNaming::AsAuthored)?;
        prepared.assemble(Backend::Sqlite { path: db })
    }

    /// The deployment `appa runtime` serves: [`Runtime::open`], plus the served-deployment
    /// normalization of native policy names to internal identities. One compile answers both. The
    /// served adapter comes in because a served deployment answers exactly one host: its
    /// spelling of a tool is what the runtime says where it addresses that host's model,
    /// and its rule is which contracts release a spawn.
    #[cfg(feature = "daemon")]
    pub(crate) fn open_served(
        config: Config,
        db: PathBuf,
        modules: Option<PathBuf>,
        adapter: Adapter,
    ) -> Result<Runtime, OpenError> {
        let prepared = Prepared::new(config, modules, ToolNaming::Canonical { adapter })?;
        prepared.assemble(Backend::Sqlite { path: db })
    }

    /// The spelling of a recorded tool name this deployment's model can dispatch: the
    /// served host's own, or — where the host embeds the runtime and names its own tools —
    /// the recorded name itself. Every text the runtime addresses to the model names a
    /// tool this way.
    pub(crate) fn model_spelling(&self, recorded: &str) -> String {
        self.inner.shared.naming.model_spelling(recorded)
    }

    /// The deployment `appa replay` runs: the same session and engine over a log that lives
    /// only as long as this value, with the authorities and sanitizers answered as `remedies`
    /// says. Annotators, audience sources, and lookups stay bound as configured. Nothing of
    /// the run survives the process.
    pub fn open_in_memory(config: Config, modules: Option<PathBuf>, remedies: Remedies) -> Result<Runtime, OpenError> {
        let mut prepared = Prepared::new(config, modules, ToolNaming::AsAuthored)?;
        prepared.deployment.answer_remedies(remedies);
        prepared.assemble(Backend::Memory)
    }

    /// Which of the parties an offer involves the stand-in answers for here.
    #[cfg(feature = "daemon")]
    pub(crate) fn stood_in(&self, offer: &OfferKind) -> Vec<String> {
        let externals = &self.inner.deployment().externals;
        let stood_in = |kind, name: &String| externals.stands_in(kind, name).then(|| name.clone());
        match offer {
            OfferKind::Accept | OfferKind::Withhold => Vec::new(),
            OfferKind::Authority { names } => names
                .iter()
                .filter_map(|name| stood_in(crate::consult::ConsultKind::Authority, name))
                .collect(),
            OfferKind::Sanitizer { name } => stood_in(crate::consult::ConsultKind::Sanitizer, name)
                .into_iter()
                .collect(),
        }
    }

    /// [`Runtime::open_in_memory`] for a host that names tools through an adapter of its
    /// own, as [`Runtime::open_with_store_as`] resolves them: the deployment a host's replay
    /// runs.
    pub fn open_in_memory_as(
        config: Config,
        modules: Option<PathBuf>,
        adapter: Adapter,
        remedies: Remedies,
    ) -> Result<Runtime, OpenError> {
        if (adapter.spell)(&appa_runtime_api::CanonicalTool::control()).is_none() {
            return Err(OpenError::UnspelledControlTool);
        }
        let mut prepared = Prepared::new(config, modules, ToolNaming::Canonical { adapter })?;
        prepared.deployment.answer_remedies(remedies);
        prepared.assemble(Backend::Memory)
    }

    /// `appa runtime annotate`: the serving deployment's Annotator asked afresh about one
    /// call, or `None` when a static contract covers it. No trajectory is opened and nothing
    /// is appended.
    #[cfg(feature = "daemon")]
    pub(crate) async fn annotate(
        &self,
        tool: &str,
        raw_arguments: &[u8],
        cwd: Option<&str>,
    ) -> Result<Option<AnnotationConsult>, appa_engine::engine::EngineError> {
        let deployment = self.inner.deployment();
        let Some(crate::engine::ExternalRequest::Annotation {
            annotator,
            declaration,
            args,
            context,
            tool_name,
            ..
        }) = deployment.resident.annotation_owed(tool, raw_arguments, cwd)?
        else {
            return Ok(None);
        };
        let consults = deployment.externals.context_consults(&context);
        let context =
            session::gather_context(&consults, |consult| deployment.externals.consult(consult, None, None)).await;
        let declaration = declaration.with_context_hints(&context, &deployment.config.externals.context_hints);
        let consult = crate::consult::Consult {
            name: annotator.clone(),
            body: crate::consult::ConsultBody::Annotation {
                declaration: declaration.clone(),
                artifact: crate::consult::AnnotationArtifact {
                    args,
                    context,
                    tool_name,
                },
            },
        };
        let outcome = deployment.externals.consult_afresh(&consult).await;
        let admitted = matches!(
            &outcome,
            crate::external::ConsultOutcome::Answer(answer)
                if crate::consult::AnnotationAnswer::from_wire(answer, &declaration)
                    .is_ok_and(|answer| deployment.resident.admits_answer(tool, raw_arguments, &answer))
        );
        Ok(Some(AnnotationConsult {
            annotator,
            outcome,
            admitted,
        }))
    }

    /// `appa runtime sanitize`: the serving deployment's sanitizer asked afresh about one
    /// value through the production consult path. No trajectory is opened and nothing is
    /// appended.
    #[cfg(feature = "daemon")]
    pub(crate) async fn sanitize(
        &self,
        sanitizer: &str,
        on: crate::consult::SanitizerPoint,
        tool: Option<&str>,
        value: &str,
    ) -> Result<SanitizerConsult, crate::engine::UnownedSanitizer> {
        let deployment = self.inner.deployment();
        let consult = deployment.resident.sanitizer_owed(sanitizer, on, tool, value)?;
        let outcome = deployment.externals.consult(&consult, None, None).await;
        let derived = match &outcome {
            crate::external::ConsultOutcome::Answer(answer) => crate::consult::SanitizerAnswer::from_wire(answer)
                .map(|answer| answer.body)
                .filter(|body| match (on, tool) {
                    (crate::consult::SanitizerPoint::ToolInput, Some(tool)) => {
                        deployment.resident.rewrite_resolves(tool, body)
                    }
                    _ => true,
                }),
            crate::external::ConsultOutcome::NoAnswer(_) => None,
        };
        Ok(SanitizerConsult { outcome, derived })
    }

    /// The batteries the serving deployment includes.
    #[cfg(feature = "daemon")]
    pub(crate) fn included_batteries(&self) -> Vec<String> {
        self.inner.deployment().config.included_batteries().to_vec()
    }

    /// The policy file key the serving deployment answers under. An install compares it
    /// against the key of the configuration it just validated: a process that kept
    /// running across the install serves the policy it loaded at startup, and only a
    /// difference here is worth reloading.
    #[cfg(feature = "daemon")]
    pub(crate) fn serving_policy_key(&self) -> String {
        let serving = self
            .inner
            .shared
            .deployment
            .read()
            .expect("the deployment lock is never poisoned: no panic runs while it is held");
        crate::engine::policy_file_key(serving.config.policy_file().bytes())
    }

    /// Consult every selector the serving policy references once, and refuse on the first
    /// source that fails or answers outside the reader shape rule. `serve` runs this after
    /// [`Runtime::open`] and before it binds a listener, so a broken source stops the start.
    pub async fn probe_sources(&self) -> Result<(), ProbeError> {
        self.inner.deployment().probe_sources().await
    }

    /// Replace the serving deployment with the one this configuration
    /// declares, without stopping the process (
    /// reloading a policy). The caller reads the file; the runtime never
    /// learns where a configuration came from, so an embedding host
    /// reloads a composed policy the same way. A host that probes the new
    /// sources first prepares, probes, then installs.
    ///
    /// How this deployment names tools is its own state and no caller's choice, so the
    /// reload holds the naming it opened with: a served deployment's rule that the policy
    /// names every tool canonically survives the reload, and a refused candidate changes
    /// nothing — the deployment that was serving keeps serving.
    pub fn reload(&self, config: Config) -> Result<Reloaded, OpenError> {
        self.install(self.prepare_deployment(config)?)
    }

    /// Load the deployment a configuration declares without installing it: every open-time
    /// gate runs, and the result is held for a probe before [`Runtime::install`] swaps it in
    /// or [`Runtime::pinned`] serves it to one view. It shares this runtime's modules,
    /// consult gates and tool naming.
    pub fn prepare_deployment(&self, config: Config) -> Result<PreparedDeployment, OpenError> {
        let deployment = Deployment::load(
            config,
            &self.inner.shared.modules,
            self.inner.shared.gates.clone(),
            self.inner.shared.naming,
        )?;
        Ok(PreparedDeployment {
            runtime: Arc::downgrade(&self.inner.shared),
            deployment: Arc::new(deployment),
        })
    }

    /// The prepared deployment, which must be one this runtime prepared: another runtime's
    /// modules, consult gates and tool naming are not this one's.
    ///
    /// # Panics
    ///
    /// On a deployment another runtime prepared, a host's programming error.
    fn own(&self, prepared: &PreparedDeployment) -> Arc<Deployment> {
        assert!(
            std::ptr::eq(prepared.runtime.as_ptr(), Arc::as_ptr(&self.inner.shared)),
            "the deployment was prepared by another runtime"
        );
        Arc::clone(&prepared.deployment)
    }

    /// Publish a prepared deployment as the head of this runtime's line and swap it in as the
    /// serving one. Every family of the line decides at its revision from then on; a decision
    /// already made at the revision before it no longer commits, and is made again here.
    ///
    /// # Panics
    ///
    /// On a deployment another runtime prepared.
    pub fn install(&self, prepared: PreparedDeployment) -> Result<Reloaded, OpenError> {
        let prepared = self.own(&prepared);
        let key = prepared.key();
        // Held from the publish to the cache clear, so a concurrent install cannot swap in an
        // older publish after this one's. It guards no data: a panic under it leaves nothing
        // to recover.
        let installing = self
            .inner
            .shared
            .installing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (deployment, new) = serve(&self.inner.store, &self.inner.shared.line, &prepared)?;
        let deployment = Arc::new(deployment);
        let identity = deployment.resident().identity_hex();
        let previous = std::mem::replace(
            &mut *self
                .inner
                .shared
                .deployment
                .write()
                .expect("the deployment lock is never poisoned: no panic runs while it is held"),
            Arc::clone(&deployment),
        );
        self.inner.shared.gates.size_by(&deployment.config.externals);
        // Every reload publishes at most one more revision, so clearing here bounds the
        // cache by the reloads since the last one instead of by the life of the
        // process. A family still replaying under a dropped entry recompiles it.
        self.inner
            .shared
            .revisions
            .lock()
            .expect("the revision-engine mutex is never poisoned: no panic runs while it is held")
            .clear();
        let revision = deployment
            .revision()
            .expect("a served deployment decides at a revision of its line");
        // Deployment-wide: a publish belongs to no trajectory, and every trajectory alive
        // across it needs to see that its policy moved under it. Installing bytes the head
        // already names publishes nothing. Inserted under the lock, so reports read publishes
        // in swap order; its telemetry waits for the release.
        let publication = new.then(|| crate::events::RuntimeEvent::PolicyPublished {
            deployment: self.inner.shared.line.to_string(),
            revision,
            policy_key: key.clone(),
        });
        if let Some(publication) = &publication {
            self.inner.insert_event(None, publication.clone());
        }
        drop(installing);
        if let Some(publication) = &publication {
            trace_published(&self.inner.shared.line, &deployment);
            crate::telemetry::runtime_event(None, publication);
        }

        let changed = previous.revision() != Some(revision);
        tracing::info!(
            deployment = %self.inner.shared.line,
            policy_revision = revision,
            policy_key = %key,
            policy_identity = %identity,
            changed,
            "reloaded the serving deployment"
        );
        Ok(Reloaded {
            policy_key: key,
            policy_identity: identity,
            policy_revision: revision,
            changed,
        })
    }

    /// Opens a fresh root in this view's deployment line, decided at the revision its
    /// deployment serves, with no settings pinned.
    #[cfg(test)]
    pub(crate) fn create_session(&self, id: TrajectoryId, principal: Option<ReaderId>) -> Result<Session, EventError> {
        self.create_pinned_session(id, principal, SessionSettings::default())
    }

    /// Opens a fresh root in this view's deployment line, decided at the revision its
    /// deployment serves, pinning `settings` for the family. Refuses an id whose log already
    /// exists: a reused harness id MUST NOT continue another trajectory's history.
    pub(crate) fn create_pinned_session(
        &self,
        id: TrajectoryId,
        principal: Option<ReaderId>,
        settings: SessionSettings,
    ) -> Result<Session, EventError> {
        let deployment = self.inner.deployment();
        self.create_session_under(id, deployment, principal, settings, None)
    }

    pub(crate) fn create_session_with_inventory(
        &self,
        id: TrajectoryId,
        inventory: appa_runtime_api::inventory::ToolInventory,
        principal: Option<ReaderId>,
        settings: SessionSettings,
    ) -> Result<Session, EventError> {
        let deployment = self.inner.deployment();
        // A root opens with an inventory only when the policy it opens under covers every tool
        // that inventory reports, as a deployment's own inventory must when it loads. A later
        // revision that stops covering one refuses that tool's calls instead.
        resolve_served_policy(
            deployment.config.policy_file().value(),
            self.inner.shared.naming,
            &inventory,
            &deployment.config.aliases,
            Coverage::Required,
        )
        .map_err(EventError::PolicyUnavailable)?;
        self.inner.inventory_engine(&deployment, &inventory)?;
        self.create_session_under(id, deployment, principal, settings, Some(inventory))
    }

    /// Reserve identities in the actor's own scope, independently of the immutable
    /// policy registry. The same log CAS as tool admission makes a concurrent
    /// discovery retry before it can authorize a call under stale evidence.
    pub(crate) fn observe_inventory(
        &self,
        actor: &appa_runtime_api::Actor,
        adapter: appa_runtime_api::Adapter,
        candidate: &appa_runtime_api::inventory::ToolInventory,
    ) -> Result<(), EventError> {
        use appa_runtime_api::inventory::ToolInventory;
        candidate.validate(adapter).map_err(inventory_refused)?;
        let scope = acting_trajectory(actor);
        self.inner.append_host_with(&actor.root, |log| {
            let previous = inventory_at(log, actor, adapter)?;
            let combined = previous.extending(candidate, adapter).map_err(inventory_refused)?;
            let previous_tools: std::collections::BTreeMap<_, _> =
                previous.tools.iter().map(|tool| (&tool.name, &tool.tool)).collect();
            let previous_sources: std::collections::BTreeMap<_, _> =
                previous.sources.iter().map(|source| (&source.server, source)).collect();
            let delta = ToolInventory {
                tools: combined
                    .tools
                    .iter()
                    .filter(|tool| previous_tools.get(&tool.name).copied() != Some(&tool.tool))
                    .cloned()
                    .collect(),
                sources: combined
                    .sources
                    .iter()
                    .filter(|source| previous_sources.get(&source.server).copied() != Some(*source))
                    .cloned()
                    .collect(),
            };
            if delta.tools.is_empty() && delta.sources.is_empty() {
                return Ok((None, ()));
            }
            Ok((
                Some(HostObservation::Inventory {
                    actor: scope.clone(),
                    adapter: adapter.name,
                    // Persist only the new evidence, not another full copy of history.
                    inventory: delta,
                }),
                (),
            ))
        })
    }

    /// Read-only preflight against the policy this family opened under. Another
    /// actor's complete inventory does not make absent policy tools invalid.
    pub(crate) fn preflight_inventory(
        &self,
        actor: Option<&Actor>,
        adapter: Adapter,
        inventory: &appa_runtime_api::inventory::ToolInventory,
    ) -> Result<crate::tool_validation::ValidationReport, EventError> {
        match actor {
            Some(actor) => {
                let log = self.inner.log(&actor.root)?;
                let mut report = self.check_inventory_at(&log, adapter, inventory)?;
                let scope = acting_trajectory(actor);
                report.actor_opened = log.facts().iter().any(|fact| {
                    matches!(
                        fact,
                        appa_engine::fact::Fact::TrajectoryOpened(appa_engine::fact::TrajectoryOpening { trajectory, .. })
                        | appa_engine::fact::Fact::ForkOpened { trajectory, .. } if trajectory == scope
                    )
                });
                let previous = inventory_at(&log, actor, adapter)?;
                let accepted = previous.identities(adapter).map_err(inventory_refused)?;
                let names: std::collections::BTreeMap<_, _> =
                    accepted.iter().map(|(name, id, _)| (name.as_str(), id)).collect();
                let identities: std::collections::BTreeMap<_, _> =
                    accepted.iter().map(|(name, id, _)| (id, name.as_str())).collect();
                let mut conflicts = std::collections::BTreeSet::new();
                for observed in &inventory.tools {
                    if let Ok(id) = (adapter.identify_tool)(&observed.tool)
                        && (names
                            .get(observed.name.as_str())
                            .is_some_and(|previous| **previous != id.canonical)
                            || identities
                                .get(&id.canonical)
                                .is_some_and(|previous| *previous != observed.name))
                    {
                        conflicts.insert(observed.name.as_str());
                    }
                }
                for check in &mut report.tools {
                    if conflicts.contains(check.tool.as_str()) {
                        check.status = crate::tool_validation::ToolStatus::Invalid {
                            reason: "tool identity conflicts with an earlier observation in this actor".into(),
                        };
                    }
                }
                report.accepted_tools = previous.tools;
                Ok(report)
            }
            None => {
                let serving = self.inner.deployment();
                Ok(crate::tool_validation::resolve(
                    serving.config.policy_file().value(),
                    adapter,
                    inventory,
                    &serving.config.aliases,
                )
                .report)
            }
        }
    }

    /// Read-only preflight under the family's policy, including child startup.
    pub(crate) fn check_inventory(
        &self,
        root: &TrajectoryId,
        adapter: Adapter,
        inventory: &appa_runtime_api::inventory::ToolInventory,
    ) -> Result<crate::tool_validation::ValidationReport, EventError> {
        let log = self.inner.log(root)?;
        self.check_inventory_at(&log, adapter, inventory)
    }

    fn check_inventory_at(
        &self,
        log: &Log,
        adapter: Adapter,
        inventory: &appa_runtime_api::inventory::ToolInventory,
    ) -> Result<crate::tool_validation::ValidationReport, EventError> {
        let deployment = self.inner.deployment();
        self.inner.resolve_policy(&deployment, log)?;
        let undecodable = || EventError::PolicyUnavailable("stored validation rules do not decode".into());
        // A family is decided under its deployment's head rules.
        let rules = deployment.config.policy_file().bytes();
        let source = std::str::from_utf8(rules)
            .map_err(|_| EventError::PolicyUnavailable("stored policy is not UTF-8".into()))?;
        let document: toml::Value = toml::from_str(source).map_err(|_| undecodable())?;
        let policy = document.get("policy").ok_or_else(undecodable)?;
        let aliases = crate::config::aliases::of_document(&document).map_err(|_| undecodable())?;
        Ok(crate::tool_validation::resolve(policy, adapter, inventory, &aliases).report)
    }

    /// Open `new_root` as an independent conversation-root fork of `parent`, a trajectory in the
    /// family rooted at `parent_root`. The new root starts from the parent's current label, its
    /// family's committed effects and unsettled effect reservations, and the parent's denials,
    /// in the parent family's deployment line, with the inventory the parent family's policy
    /// compiles with. After that the two families share
    /// nothing: what either admits, emits, settles or is denied never reaches the other, and each
    /// keeps its own dispatches, offers and turns. This creates no same-family spawned child: it
    /// has no prepared spawn, `ChildStart`/`ChildEnd`, or return contract. The embedding integration
    /// identifies the source trajectory; an ordinary `SessionStart` does not infer that
    /// relationship. Opening the same root fork again is not an error, even once the parent has
    /// ended: a root already open is recognized before the parent is read, and keeps the
    /// settings its first opening pinned. The new root pins `settings`, not its parent's. A
    /// host id another family continues under is that family's, and refused as a conflict.
    pub fn open_root_fork(
        &self,
        parent_root: &TrajectoryId,
        parent: &TrajectoryId,
        new_root: &TrajectoryId,
        settings: SessionSettings,
    ) -> Result<(), RootForkRefusal> {
        if new_root == parent_root || new_root == parent {
            return Err(RootForkRefusal::RootIdConflict);
        }
        if self
            .aliased(new_root)
            .map_err(|error| RootForkRefusal::Refused(error.to_string()))?
        {
            return Err(RootForkRefusal::RootIdConflict);
        }
        let standing = self
            .inner
            .store
            .has_root(new_root)
            .inspect_err(|error| {
                self.inner
                    .note_store_error(Some(new_root), crate::events::StoreOperation::Read, error)
            })
            .map_err(|error| RootForkRefusal::Refused(error.to_string()))?;
        if standing {
            return self.root_fork_already_open(new_root, parent_root, parent, &settings);
        }
        let refused = |error: EventError| RootForkRefusal::Refused(error.to_string());
        let deployment = self.inner.deployment();
        let log = self.inner.log(parent_root).map_err(|error| match error {
            EventError::UnknownTrajectory => RootForkRefusal::ParentUnavailable,
            error => refused(error),
        })?;
        let policy = self.inner.resolve_policy(&deployment, &log).map_err(refused)?;
        let view = policy
            .rebuild_view(&log)
            .map_err(|refusal| refused(EventError::from(refusal)))?;
        let origin = policy
            .engine()
            .root_fork_origin(&view, parent)
            .ok_or(RootForkRefusal::ParentUnavailable)?;
        // The fork opens under its parent's stored file: the same composed file, so the same
        // inventory. It follows the parent's deployment at the head.
        let opening = policy
            .engine()
            .root_fork_opening(new_root, log.policy_file(), origin, settings.clone())
            .map_err(|refusal| RootForkRefusal::Refused(refusal.to_string()))?;
        match self.inner.store.create_root(opening, log.policy_file()) {
            Ok(_) => Ok(()),
            // A concurrent caller created this root ID after the check above.
            Err(appa_eventlog::CreateError::AlreadyExists { .. }) => {
                self.root_fork_already_open(new_root, parent_root, parent, &settings)
            }
            Err(error) => {
                self.inner
                    .note_store_error(Some(new_root), crate::events::StoreOperation::Open, &error);
                Err(RootForkRefusal::Refused(error.to_string()))
            }
        }
    }

    /// A repeat [`Runtime::open_root_fork`]: `fork_root` exists, which is the same root fork
    /// only when its opening record forked this parent, and continues it unless that opening
    /// pinned another line variant.
    fn root_fork_already_open(
        &self,
        fork_root: &TrajectoryId,
        parent_root: &TrajectoryId,
        parent: &TrajectoryId,
        settings: &SessionSettings,
    ) -> Result<(), RootForkRefusal> {
        let log = self
            .inner
            .log(fork_root)
            .map_err(|error| RootForkRefusal::Refused(error.to_string()))?;
        match log.facts().first() {
            Some(appa_engine::fact::Fact::TrajectoryOpened(appa_engine::fact::TrajectoryOpening {
                forked_from: Some(origin),
                settings: pinned,
                ..
            })) if origin.is_from(parent_root, parent) => match pinned.continued_by(settings.line_variant.as_ref()) {
                true => Ok(()),
                false => Err(RootForkRefusal::LineVariantMismatch),
            },
            _ => Err(RootForkRefusal::RootIdConflict),
        }
    }

    fn create_session_under(
        &self,
        id: TrajectoryId,
        deployment: Arc<Deployment>,
        principal: Option<ReaderId>,
        settings: SessionSettings,
        inventory: Option<appa_runtime_api::inventory::ToolInventory>,
    ) -> Result<Session, EventError> {
        // A host id another family continues under is that family's: opening a root there
        // would shadow it.
        if self.aliased(&id)? {
            return Err(EventError::TrajectoryExists);
        }
        // A root with an inventory is bound to the composed file — the serving policy with the
        // inventory embedded — so every revision the family follows compiles with it, and the
        // previous version reads the family as pinned to that file.
        let (opening, policy_file) = match inventory {
            None => (
                deployment.root_opening(&id, principal, settings),
                deployment.config.policy_file().bytes().to_vec(),
            ),
            Some(inventory) => {
                let composed = deployment
                    .config
                    .with_inventory(inventory.clone())
                    .map_err(EventError::PolicyUnavailable)?;
                let bytes = composed.policy_file().bytes().to_vec();
                let engine = self.inner.inventory_engine(&deployment, &inventory)?;
                (engine.root_opening(&id, &bytes, principal, settings), bytes)
            }
        };
        let line = self.inner.line();
        let root = self
            .inner
            .store
            .create_root(opening, &policy_file)
            .inspect_err(|error| {
                self.inner
                    .note_store_error(Some(&id), crate::events::StoreOperation::Open, error)
            })
            .map_err(|error| match error {
                appa_eventlog::CreateError::AlreadyExists { .. } => EventError::TrajectoryExists,
                appa_eventlog::CreateError::Archived { .. } => EventError::RootArchived,
                appa_eventlog::CreateError::PolicyMoved { head } => EventError::PolicyMoved {
                    deployment: line.to_string(),
                    head: head.map_or_else(|| "none".to_string(), |head| head.to_string()),
                },
                error => EventError::Storage(error.to_string()),
            })?;
        Ok(Session::attach(
            Arc::clone(&self.inner),
            deployment,
            root.clone(),
            root,
            EmbeddedPresentationOptions::default(),
        ))
    }

    /// Reopens a persisted trajectory. There is no stored view: the next
    /// event rebuilds the engine's picture from the log.
    pub(crate) fn session(&self, root: &TrajectoryId, trajectory: &TrajectoryId) -> Result<Session, EventError> {
        self.session_with_presentation(root, trajectory, EmbeddedPresentationOptions::default())
    }

    pub(crate) fn session_with_presentation(
        &self,
        root: &TrajectoryId,
        trajectory: &TrajectoryId,
        presentation: EmbeddedPresentationOptions,
    ) -> Result<Session, EventError> {
        let known = self
            .inner
            .store
            .has_root(root)
            .inspect_err(|error| {
                self.inner
                    .note_store_error(Some(root), crate::events::StoreOperation::Read, error)
            })
            .map_err(|error| EventError::Storage(error.to_string()))?;
        if !known {
            return Err(EventError::UnknownTrajectory);
        }
        Ok(Session::attach(
            Arc::clone(&self.inner),
            self.inner.deployment(),
            trajectory.clone(),
            root.clone(),
            presentation,
        ))
    }

    /// Whether this trajectory still accepts events. One view
    /// rebuild, for the two callers that have no following engine event to
    /// carry the refusal: the session-start hook, and the start-after-lazy-open
    /// race. Every other path refuses inside the event it is already deciding.
    pub(crate) fn live(&self, root: &TrajectoryId, trajectory: &TrajectoryId) -> Result<(), EventError> {
        let log = self.inner.log(root)?;
        let deployment = self.inner.deployment();
        let policy = self.inner.resolve_policy(&deployment, &log)?;
        let view = policy.rebuild_view(&log).map_err(EventError::from)?;
        match policy.engine().liveness(&view, trajectory) {
            Liveness::Unopened => Err(EventError::UnknownTrajectory),
            Liveness::Ended => Err(EventError::TrajectoryEnded),
            Liveness::Live => Ok(()),
        }
    }

    /// The first of `candidates` this family has opened, live or ended, from
    /// one view rebuild; `None` when it opened none of them.
    pub(crate) fn opened_among(
        &self,
        root: &TrajectoryId,
        candidates: &[TrajectoryId],
    ) -> Result<Option<TrajectoryId>, EventError> {
        if candidates.is_empty() {
            return Ok(None);
        }
        let log = self.inner.log(root)?;
        let deployment = self.inner.deployment();
        let policy = self.inner.resolve_policy(&deployment, &log)?;
        let view = policy.rebuild_view(&log).map_err(EventError::from)?;
        Ok(candidates
            .iter()
            .find(|candidate| policy.engine().liveness(&view, candidate) != Liveness::Unopened)
            .cloned())
    }

    /// The feedback refusing a proposal on its own shape, judged under the family's policy:
    /// what no state can change outranks what state decides.
    pub(crate) fn malformed_proposal(
        &self,
        root: &TrajectoryId,
        call: &ProposedCall,
    ) -> Result<Option<String>, EventError> {
        if call.tool == peer::SEND_MESSAGE
            && let Err(feedback) = peer::send_arguments(call)
        {
            return Ok(Some(format!("[appa] {feedback}")));
        }
        let log = self.inner.log(root)?;
        let deployment = self.inner.deployment();
        let policy = self.inner.resolve_policy(&deployment, &log)?;
        Ok(policy.engine().malformed(call))
    }

    pub fn status(&self, id: &TrajectoryId) -> Option<TrajectoryStatus> {
        match self.try_status(id) {
            Ok(status) => Some(status),
            Err(StatusReadError::UnknownRoot { .. }) => match self.alias_of(id) {
                Ok(Some(family)) => self.status(&family),
                Ok(None) | Err(_) => None,
            },
            Err(error) => {
                tracing::warn!(trajectory = %id.0, %error, "status read refused the persisted log");
                None
            }
        }
    }

    /// Read a root's current label for an embedded host. Unlike [`Runtime::status`],
    /// this reports an unopened root separately from a failed store, policy, or replay read.
    /// It appends nothing to the trajectory log.
    pub fn try_status(&self, id: &TrajectoryId) -> Result<TrajectoryStatus, StatusReadError> {
        let log = match self.inner.store.log(id) {
            Ok(log) => log,
            Err(appa_eventlog::ReadError::UnknownRoot { root }) => return Err(StatusReadError::UnknownRoot { root }),
            Err(error) => {
                self.inner
                    .note_store_error(Some(id), crate::events::StoreOperation::Read, &error);
                return Err(StatusReadError::Read(error));
            }
        };
        let deployment = self.inner.deployment();
        let policy = self
            .inner
            .resolve_policy(&deployment, &log)
            .map_err(|error| StatusReadError::Policy(error.to_string()))?;
        let view = policy
            .rebuild_view(&log)
            .map_err(|error| StatusReadError::Replay(error.to_string()))?;
        policy
            .engine()
            .trajectory_status(&view, id, pinned_settings(&log).clone())
            .ok_or_else(|| StatusReadError::Replay("the root has no status projection".to_string()))
    }

    /// Every decision this family's log recorded, in log order.
    /// A projection like
    /// [`Runtime::status`]: it gates nothing, appends nothing, and
    /// expires no offer, and it answers for an ended
    /// trajectory because an audit is read after the run.
    pub fn audit(&self, id: &TrajectoryId) -> Option<Vec<AuditEntry>> {
        let deployment = self.inner.deployment();
        let (policy, log) = self.root_log(&deployment, id, "audit")?;
        match policy.audit(&log) {
            Ok(entries) => entries,
            Err(refusal) => {
                tracing::warn!(trajectory = %id.0, %refusal, "audit read refused the persisted log");
                None
            }
        }
    }

    fn root_log<'a>(
        &self,
        deployment: &'a Deployment,
        id: &TrajectoryId,
        read: &str,
    ) -> Option<(PolicyEngine<'a>, Log)> {
        let log = match self.inner.log(id) {
            Ok(log) => log,
            Err(error) => {
                tracing::debug!(trajectory = %id.0, read, %error, "read refused: no log for this root");
                return None;
            }
        };
        match self.inner.resolve_policy(deployment, &log) {
            Ok(policy) => Some((policy, log)),
            Err(error) => {
                tracing::warn!(trajectory = %id.0, read, %error, "read refused: the opening policy is unavailable");
                None
            }
        }
    }

    /// [`Runtime::report`], off the async workers.
    ///
    /// Stripping, serializing and gzipping a long trajectory is seconds of CPU over as much
    /// as [`crate::yell::report::MAX_PLAIN_BYTES`], and the same runtime serves the hooks that gate
    /// an agent's every tool call. A report is never worth stalling the sessions it is about,
    /// so every async caller goes through here and the synchronous builder stays synchronous.
    #[cfg(feature = "daemon")]
    pub(crate) async fn report_off_thread(
        self: &Arc<Self>,
        request: yell::ReportRequest,
    ) -> Result<yell::Finished, yell::Oversize> {
        let runtime = Arc::clone(self);
        tokio::task::spawn_blocking(move || runtime.report(request))
            .await
            .expect("building a report does not panic")
    }

    /// One finished `openappa.yell.v1` document, ready to write and to send.
    ///
    /// Assembling here rather than in the CLI is what keeps the size loop honest: only a
    /// finished, gzipped document can be measured against the receiver's limits, and only this
    /// process can rebuild a smaller export. So an oversized report is built again from the
    /// source under half the counts — never trimmed as a document, which would leave its token
    /// numbering full of holes — until it fits.
    #[cfg(feature = "daemon")]
    pub(crate) fn report(&self, request: yell::ReportRequest) -> Result<yell::Finished, yell::Oversize> {
        let report_id = yell::ReportId::generate();
        let origin = yell::Origin::new(request.author, request.mode);
        let mut budget = yell::Budget::default();
        loop {
            let mut projection = self.projection(request.selection.clone(), request.mode, budget);
            if let Some(subject) = &request.subject {
                self.with_source(subject, None, |source| {
                    projection.attach_subject(source, request.mode, budget)
                });
            }
            let (facts, events) = projection.counts();
            let report = yell::Report::serving(
                report_id.clone(),
                origin,
                request.message.clone(),
                request.harness.clone(),
                projection,
            )
            .with_hostname(request.hostname.clone());
            match report.finalize() {
                Ok(finished) => return Ok(finished),
                // Nothing left to drop: the message, the build and the policy are the whole
                // document, and they are over the limit on their own.
                Err(oversize) if facts + events == 0 => return Err(oversize),
                Err(_) => {
                    budget = yell::Budget {
                        facts: Some(facts / 2),
                        events: Some(events / 2),
                    }
                }
            }
        }
    }

    /// The causes of this family's blocks with no remedy, oldest first, as far as the bounded
    /// in-process event account still holds them. For the host and the policy author: a cause
    /// can name literal readers, and the model must not receive it.
    pub fn no_remedy_causes(&self, root: &TrajectoryId) -> Vec<NoRemedy> {
        self.inner.no_remedy_causes(root)
    }

    /// The reasons `cause` gives, as the "Why:" list of a block with a remedy would list them:
    /// trust ranks named by the serving policy's trust chain, literal readers only counted. For
    /// the host and the policy author; the model never receives them.
    pub fn no_remedy_reasons(&self, cause: &NoRemedy) -> Vec<String> {
        crate::engine::cause_reasons(
            &cause.gaps,
            &cause.unanswerable,
            cause.narrowing.as_ref(),
            self.inner.deployment().resident.registry(),
        )
    }

    /// One trajectory's decisions, stripped for a report that leaves this machine.
    ///
    /// A read like [`Runtime::audit`]: it gates nothing and appends nothing. Unlike an audit
    /// it survives a log the engine refuses — a refused log is the very thing worth reporting
    /// — and carries the refusal as a closed class instead of the facts a view would have
    /// given. What may leave is decided in [`crate::yell::tables`], never here.
    #[cfg(feature = "daemon")]
    pub(crate) fn projection(
        &self,
        selection: yell::Selection,
        mode: yell::Mode,
        budget: yell::Budget,
    ) -> yell::Projection {
        let deployment = self.inner.deployment();
        // Every path below that has no trajectory to show still says what the rules are, from
        // the policy this deployment serves now. A report with no facts is still a report about
        // a policy, and "the runtime would not give me my session" is a thing worth yelling.
        let serving = || policy_section(deployment.config.policy_file().bytes());
        let root = match selection {
            yell::Selection::RulesOnly => {
                return yell::Projection::rules_only(serving(), mode, yell::OmittedReason::NotRequested);
            }
            yell::Selection::Vouched(root) => root,
            yell::Selection::Recent(selected) => {
                match yell::resolve(self.inner.recent_root(yell::RECENT_WINDOW, selected.as_ref())) {
                    Ok(root) => root,
                    Err(omitted_reason) => return yell::Projection::rules_only(serving(), mode, omitted_reason),
                }
            }
        };
        self.with_source(&root, Some(root.clone()), |source| match source {
            Ok(source) => yell::build(source, mode, budget),
            Err(omitted_reason) => yell::Projection::rules_only(serving(), mode, omitted_reason),
        })
    }

    /// What the export builder reads for one trajectory, gathered from the store and handed to
    /// `build` while the log it borrows is alive.
    #[cfg(feature = "daemon")]
    fn with_source<R>(
        &self,
        root: &TrajectoryId,
        yelling: Option<TrajectoryId>,
        build: impl FnOnce(Result<yell::Source<'_>, yell::OmittedReason>) -> R,
    ) -> R {
        let deployment = self.inner.deployment();
        let Ok(log) = self.inner.log(root) else {
            // The store error is already recorded as a runtime event by `Inner::log`.
            return build(Err(yell::OmittedReason::LogUnavailable));
        };
        // The policy is what names the trust ranks, and the view is what names the parents.
        // Neither is required: without them the facts still export, with the fields a reader
        // cannot be given left empty and the refusal said out loud.
        let policy = self.inner.resolve_policy(&deployment, &log).ok();
        let rebuilt = policy.as_ref().map(|policy| policy.rebuild_view(&log));
        let replay_refused = match &rebuilt {
            Some(Err(refusal)) => Some(refusal.class()),
            _ => None,
        };
        let view = rebuilt.and_then(Result::ok);
        let trust_chain = policy
            .as_ref()
            .map(|policy| {
                policy
                    .engine()
                    .registry()
                    .trust_chain()
                    .names()
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        // Which tool spellings the deployment itself chose. Without a policy nothing is
        // vouched, which is the safe end: every tool name is then a token.
        let vouched = policy
            .as_ref()
            .map(|policy| policy.engine().vouched_tools())
            .unwrap_or_default();
        let source = yell::Source {
            facts: log.facts(),
            events: self.inner.events(root),
            trust_chain,
            policy: policy_section(deployment.config.policy_file().bytes()),
            vouched,
            parents: yell::branches(log.facts(), view.as_ref(), policy.as_ref()),
            replay_refused,
            yelling,
        };
        build(Ok(source))
    }

    /// Execute one surfaced remedy offer by its id.
    pub async fn execute_remedy(&self, acting: &Actor, offer: OfferId) -> RemedyOutcome {
        self.remedy(
            acting,
            offer,
            RemedyArguments::default(),
            None,
            Admission::Open,
            EmbeddedPresentationOptions::default(),
        )
        .await
    }

    /// Execute one surfaced remedy offer with the arguments a plan declaring a subagent's
    /// return takes: the floor, and the schema where the plan attests.
    pub async fn execute_remedy_with(
        &self,
        acting: &Actor,
        offer: OfferId,
        arguments: RemedyArguments,
    ) -> RemedyOutcome {
        self.remedy(
            acting,
            offer,
            arguments,
            None,
            Admission::Open,
            EmbeddedPresentationOptions::default(),
        )
        .await
    }

    /// Declare, for an authenticated actor, what its next single subagent call's return may
    /// carry: the call that quotes no offer. The spawn applies it through its block's own
    /// declaration offer. A retry under the same `attempt` answers from the declaration it
    /// made.
    pub async fn declare_return_ahead(
        &self,
        acting: &Actor,
        arguments: RemedyArguments,
        attempt: RemedyAttempt,
    ) -> RemedyOutcome {
        self.declare_ahead(
            &acting.root,
            Authority::Embedded {
                actor: acting,
                attempt: AheadAttempt::Host(attempt.0),
            },
            &arguments,
            EmbeddedPresentationOptions::default(),
        )
    }

    /// Executes an embedded remedy plan for an authenticated actor. It names no attempt, so
    /// a plan that declares ahead of the spawn is refused.
    /// Returns a structured `RemedyOutcome`.
    pub async fn execute_embedded_remedy(&self, actor: &Actor, args: ExecuteRemedyPlanArgs) -> RemedyOutcome {
        self.execute_embedded_remedy_with_options(actor, args, EmbeddedPresentationOptions::default(), None)
            .await
    }

    /// Executes one admitted embedded remedy with request-scoped display capabilities. A
    /// declaration ahead of the spawn needs the host `attempt` it is made under.
    pub async fn execute_embedded_remedy_with_options(
        &self,
        actor: &Actor,
        args: ExecuteRemedyPlanArgs,
        presentation: EmbeddedPresentationOptions,
        attempt: Option<RemedyAttempt>,
    ) -> RemedyOutcome {
        self.execute_remedy_outcome(
            args,
            RemedyCaller::Embedded {
                actor,
                presentation,
                attempt,
            },
        )
        .await
    }

    /// Executes a remedy plan for the MCP daemon, returning an MCP tool reply. `call` is the
    /// tool call the request names, where the host's MCP client names one.
    #[cfg(feature = "daemon")]
    pub(crate) async fn execute_remedy_plan(
        &self,
        args: ExecuteRemedyPlanArgs,
        call: Option<&str>,
        elicitation: Option<&Elicitation>,
    ) -> RemedyReply {
        self.render_remedy(
            self.execute_remedy_outcome(args, RemedyCaller::Daemon { call, elicitation })
                .await,
        )
    }

    #[tracing::instrument(target = "appa_telemetry", name = "appa.remedy", skip_all)]
    async fn execute_remedy_outcome(&self, args: ExecuteRemedyPlanArgs, caller: RemedyCaller<'_>) -> RemedyOutcome {
        let Some(offer_id) = args.offer_id.clone() else {
            return self.declare(args, caller);
        };
        if args.no_return {
            return EventError::RemedyArguments {
                detail: "`no_return` is only for declaring ahead without an `offer_id`; omit it when executing a quoted offer".to_string(),
            }
            .into();
        }
        let (elicitation, expected_actor, presentation, strict_freshness) = match caller {
            RemedyCaller::Embedded {
                actor, presentation, ..
            } => (None, Some(actor), presentation, true),
            #[cfg(feature = "daemon")]
            RemedyCaller::Daemon { elicitation, .. } => {
                (elicitation, None, EmbeddedPresentationOptions::default(), false)
            }
        };
        let quoted = match Quoted::parse(&offer_id) {
            Ok(Quoted::Offer(quoted)) => quoted,
            // The stamped caller's ownership of the return is the authorization: no hook
            // vouched, and a caller that names no actor has none to check.
            Ok(Quoted::Return(reference)) => {
                return match expected_actor {
                    Some(actor) => self.settle(actor, reference, presentation).await,
                    None => RemedyOutcome::Refused {
                        reason: RemedyRefusal::UnknownOffer,
                    },
                };
            }
            Err(reason) => {
                return RemedyOutcome::Refused {
                    reason: RemedyRefusal::InvalidOfferId(reason),
                };
            }
        };
        let arguments = RemedyArguments::from(args);
        // The vouch is only read here: the claim spends it where the claim lands. Taking it
        // first would write a release that also ends a running execution's claim, because
        // one session's attempts are one actor.
        let (acting, admission) = match (expected_actor, self.peek_vouched(&PermitKey::offer(&quoted))) {
            (Some(expected), Ok((actor, _))) if actor != *expected => {
                return RemedyOutcome::Refused {
                    reason: RemedyRefusal::ActorMismatch,
                };
            }
            (_, Ok((actor, _))) => (
                actor,
                Admission::Vouched {
                    fresh: strict_freshness,
                },
            ),
            (_, Err(_)) => {
                return RemedyOutcome::Refused {
                    reason: RemedyRefusal::Unvouched,
                };
            }
        };
        let started = std::time::Instant::now();
        let outcome = self
            .remedy(&acting, quoted.clone(), arguments, elicitation, admission, presentation)
            .await;
        // Recorded from the typed outcome, before rendering turns it into the text the
        // model reads: a remedy that takes a minute and then declines is the shape of "APPA
        // is in the way", and neither the duration nor the offer it quoted is in the
        // trajectory.
        self.record(
            // The family, never the acting trajectory: see `Session::timed_consult`.
            Some(&acting.root),
            crate::events::RuntimeEvent::Control {
                call: crate::events::ControlCall::Remedy {
                    offer: quoted.0,
                    dispatch: None,
                },
                outcome: (&outcome).into(),
                duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            },
        );
        outcome
    }

    /// The runtime keys the released call on its canonical identity, which is not a name any
    /// host advertises. What the model is told to call is that identity spelled the way its own
    /// harness dispatches it ([`Runtime::model_spelling`]).
    pub fn render_remedy(&self, outcome: RemedyOutcome) -> RemedyReply {
        let answer = |text: String| RemedyReply { text, is_error: false };
        match outcome {
            RemedyOutcome::Authorized { call, rewritten } => answer(if rewritten {
                format!(
                    "[appa] Authorized. Call the {} tool with exactly these arguments to run it: {}",
                    self.model_spelling(&call.tool),
                    call.arguments.get(),
                )
            } else {
                format!(
                    "[appa] Authorized. Retry the same {} call now.",
                    self.model_spelling(&call.tool),
                )
            }),
            RemedyOutcome::Returned { value } => answer(value),
            RemedyOutcome::Declined { presentation, .. } => answer(presentation.feedback),
            RemedyOutcome::NoAnswer { feedback, .. } => answer(feedback),
            RemedyOutcome::Refused { reason } => RemedyReply {
                text: reason.detail().to_string(),
                is_error: true,
            },
        }
    }
}

/// Who executes a remedy. An embedded host names the actor it authenticated and how it
/// renders; it is held to the offer being current. The daemon relays the peer's elicitation;
/// the vouch names its actor.
enum RemedyCaller<'a> {
    Embedded {
        actor: &'a Actor,
        presentation: EmbeddedPresentationOptions,
        attempt: Option<RemedyAttempt>,
    },
    #[cfg(feature = "daemon")]
    Daemon {
        call: Option<&'a str>,
        elicitation: Option<&'a Elicitation>,
    },
}

/// What admits an execution where its claim lands.
#[derive(Clone, Copy)]
enum Admission {
    /// The caller authenticated the act itself, and nothing stands behind it to spend.
    Open,
    /// A control gate vouched for the offer, and the claim spends that standing. `fresh`
    /// also requires the offer to still stand there.
    Vouched { fresh: bool },
}

/// The control call's arguments as a model spells them — `offer_id`, and for a plan
/// declaring a subagent's return `label` and `return_schema` — for a harness that routes the
/// control tool itself. No `offer_id` is a declaration ahead of the spawn, which
/// [`Runtime::declare_return_ahead`] takes. An `offer_id` that settles a deferred return is not
/// an offer and is refused here: [`Runtime::execute_embedded_remedy`] takes it as written.
pub fn parse_control_arguments(arguments: &str) -> Result<(Option<OfferId>, RemedyArguments), String> {
    let args: ExecuteRemedyPlanArgs =
        serde_json::from_str(arguments).map_err(|error| format!("execute_remedy_plan arguments: {error}"))?;
    let offer = args
        .offer_id
        .as_deref()
        .map(|offer| OfferId::parse(offer).map_err(|error| format!("execute_remedy_plan offer_id: {error}")))
        .transpose()?;
    Ok((offer, RemedyArguments::from(args)))
}

/// What discarding a deferred return tells the model.
const DISCARDED_RETURN: &str =
    "[appa] Discarded. Nothing from the subagent's answer entered this session, and it cannot be accepted later.";

/// What a declaration ahead of the spawn tells the model.
const DECLARED_AHEAD: &str = "[appa] Declared. Call the subagent tool now, before any other tool: your next \
     subagent call returns under this floor. A call that changes this session's label first lapses the declaration.";

/// What a no-return declaration ahead of the spawn tells the model.
const DECLARED_AHEAD_VOID: &str = "[appa] Declared no return. Call the subagent tool now, before any other tool: \
     nothing from its final message will cross back, so instruct it to complete its work via tools and end with an \
     empty message.";

/// The key the control hook vouches a declaration ahead of the spawn under, and the tool spends
/// it by, since such a call quotes no offer: the declaration as both read it, and the tool call
/// both name where the host's MCP client names it. Two sessions declaring alike share a key
/// only where no call is named.
pub(crate) fn declaration_key(args: &ExecuteRemedyPlanArgs, call: Option<&str>) -> PermitKey {
    let label = args.label.as_ref().map(|label| {
        serde_json::json!({
            "trust": label.trust,
            "audience": label.audience,
        })
    });
    let mut value = serde_json::json!({ "call": call, "label": label, "return_schema": args.return_schema });
    if args.no_return {
        value["no_return"] = serde_json::Value::Bool(true);
    }
    PermitKey::call("execute_remedy_plan", &value)
}

/// The arguments the control tool takes. The schema derive is what the MCP tool
/// declaration is built from, and one reading of them serves every caller.
#[derive(Debug, Default, serde::Deserialize, schemars::JsonSchema)]
pub struct ExecuteRemedyPlanArgs {
    /// The offer to execute. Omit it to declare, right before a subagent call, what that
    /// call's return may carry: `no_return: true`, or `label` (and `return_schema` to attest).
    #[serde(default)]
    pub offer_id: Option<String>,
    /// For a plan that declares a subagent's return: the lowest label this session accepts
    /// from the return, in the policy's `delta` spelling. An omitted dimension keeps this
    /// session's current value. A plan that takes no return takes no `label`.
    #[serde(default)]
    pub label: Option<LabelArgs>,
    /// For a plan that attests a subagent's return: the JSON schema the return must match.
    #[serde(default)]
    pub return_schema: Option<serde_json::Value>,
    /// For a declaration ahead of a subagent call (without `offer_id`): set `true` to take no
    /// return from the subagent (omit `label` and `return_schema`).
    #[serde(default)]
    pub no_return: bool,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct LabelArgs {
    #[serde(default)]
    pub trust: Option<String>,
    #[serde(default)]
    pub audience: Option<Vec<String>>,
}

impl From<ExecuteRemedyPlanArgs> for RemedyArguments {
    fn from(args: ExecuteRemedyPlanArgs) -> RemedyArguments {
        RemedyArguments {
            label: args.label.map(|label| LabelSpelling {
                trust: label.trust,
                audience: label.audience,
            }),
            return_schema: args.return_schema,
            no_return: args.no_return,
        }
    }
}

/// One control call's answer as the model reads it: the text, and whether the
/// call failed. A transport turns it into whatever its own protocol calls a
/// tool result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemedyReply {
    pub text: String,
    pub is_error: bool,
}

/// What authorizes a declaration ahead of the spawn: an embedding host's authenticated actor
/// and the attempt it names, or the vouch the daemon's control hook recorded under the
/// declaration's key, with the call the host's MCP client named where it named one.
enum Authority<'a> {
    Embedded {
        actor: &'a Actor,
        attempt: AheadAttempt,
    },
    #[cfg(feature = "daemon")]
    Vouch {
        key: &'a PermitKey,
        call: Option<&'a str>,
    },
}

impl Authority<'_> {
    /// The attempt the caller names before anything is read, which a replay matches.
    fn named(&self) -> Option<AheadAttempt> {
        match self {
            Authority::Embedded { attempt, .. } => Some(attempt.clone()),
            #[cfg(feature = "daemon")]
            Authority::Vouch { call, .. } => call.map(|call| AheadAttempt::McpCall(call.to_string())),
        }
    }

    /// The actor the caller authenticated, which a replay must belong to.
    fn expected(&self) -> Option<&Actor> {
        match self {
            Authority::Embedded { actor, .. } => Some(actor),
            #[cfg(feature = "daemon")]
            Authority::Vouch { .. } => None,
        }
    }
}

/// Where a daemon declaration's holder discovery left it: no family holds the vouch, so only
/// a declaration another delivery of the named call made answers it; or one family holds it.
#[cfg(feature = "daemon")]
pub(crate) enum Scan {
    NoHolder { call: String },
    Holder { root: TrajectoryId, call: Option<String> },
}

/// What a declaration already made under the attempt answers, if any was made: the
/// declaration itself to a retry with its arguments, and a refusal to anything else. Matches
/// for another actor only are another actor's declaration.
fn replayed<'a>(
    matches: impl IntoIterator<Item = &'a Declared>,
    expected: Option<&Actor>,
    arguments: &RemedyArguments,
) -> Option<RemedyOutcome> {
    let matches: Vec<&Declared> = matches.into_iter().collect();
    if matches.is_empty() {
        return None;
    }
    let kept: Vec<&Declared> = matches
        .into_iter()
        .filter(|declared| expected.is_none_or(|actor| declared.actor == *actor))
        .collect();
    let refused = |reason| RemedyOutcome::Refused { reason };
    Some(match kept.as_slice() {
        [] => refused(RemedyRefusal::ActorMismatch),
        [only] if only.arguments == *arguments => declared_ahead(arguments.no_return),
        [_] => refused(RemedyRefusal::AttemptReused),
        _ => refused(RemedyRefusal::AmbiguousReplay),
    })
}

fn declared_ahead(no_return: bool) -> RemedyOutcome {
    RemedyOutcome::Returned {
        value: if no_return { DECLARED_AHEAD_VOID } else { DECLARED_AHEAD }.to_string(),
    }
}

impl Runtime {
    /// A control call that quotes no offer declares ahead of the spawn: under the attempt an
    /// embedding host names, or under the vouch the daemon's control hook recorded.
    fn declare(&self, args: ExecuteRemedyPlanArgs, caller: RemedyCaller<'_>) -> RemedyOutcome {
        match caller {
            RemedyCaller::Embedded { attempt: None, .. } => RemedyOutcome::Refused {
                reason: RemedyRefusal::UnidentifiedDeclaration,
            },
            RemedyCaller::Embedded {
                actor,
                presentation,
                attempt: Some(attempt),
            } => self.declare_ahead(
                &actor.root,
                Authority::Embedded {
                    actor,
                    attempt: AheadAttempt::Host(attempt.0),
                },
                &RemedyArguments::from(args),
                presentation,
            ),
            #[cfg(feature = "daemon")]
            RemedyCaller::Daemon { call, .. } => self.declare_vouched(args, call),
        }
    }

    /// A daemon declaration: replayed where another delivery of its call already declared,
    /// else declared on the one family that holds its vouch. A read that fails answers
    /// operationally and spends nothing; only a discovery that read every family answers
    /// that nothing vouched.
    #[cfg(feature = "daemon")]
    fn declare_vouched(&self, args: ExecuteRemedyPlanArgs, call: Option<&str>) -> RemedyOutcome {
        let key = declaration_key(&args, call);
        let arguments = RemedyArguments::from(args);
        if let Some(call) = call {
            match self.replay_named(call, &arguments) {
                Ok(Some(replayed)) => return replayed,
                Ok(None) => {}
                Err(error) => return error.into(),
            }
        }
        let scan = match (self.discover_holder(&key), call) {
            (Err(error), _) => return error.into(),
            (Ok(Holder::One(root)), call) => Scan::Holder {
                root,
                call: call.map(str::to_string),
            },
            (Ok(Holder::Nobody), Some(call)) => Scan::NoHolder { call: call.to_string() },
            (Ok(Holder::Nobody | Holder::Ambiguous), _) => {
                return RemedyOutcome::Refused {
                    reason: RemedyRefusal::UnvouchedDeclaration,
                };
            }
        };
        self.admit(scan, &key, &arguments)
    }

    /// What a declaration another delivery of `call` made answers, across every family that
    /// recorded one: a retry whose vouch that declaration spent still finds its result.
    #[cfg(feature = "daemon")]
    pub(crate) fn replay_named(
        &self,
        call: &str,
        arguments: &RemedyArguments,
    ) -> Result<Option<RemedyOutcome>, EventError> {
        let attempt = AheadAttempt::McpCall(call.to_string());
        let roots = self.inner.store.roots_mentioning(&attempt.key()).map_err(|error| {
            self.inner
                .note_store_error(None, crate::events::StoreOperation::Read, &error);
            read_refused(error)
        })?;
        let mut matches = Vec::new();
        for root in roots {
            let log = self.inner.log(&root)?;
            let ahead = AheadState::fold(log.host_records());
            matches.extend(ahead.declared_by_attempt(&attempt).into_iter().cloned());
        }
        Ok(replayed(&matches, None, arguments))
    }

    /// The family that holds the vouch behind a declaration's key, read strictly.
    #[cfg(feature = "daemon")]
    pub(crate) fn discover_holder(&self, key: &PermitKey) -> Result<Holder, EventError> {
        self.holders_strict(key, None)
    }

    /// A daemon declaration from where its discovery left it.
    #[cfg(feature = "daemon")]
    pub(crate) fn admit(&self, scan: Scan, key: &PermitKey, arguments: &RemedyArguments) -> RemedyOutcome {
        match scan {
            Scan::NoHolder { call } => match self.replay_named(&call, arguments) {
                Ok(Some(replayed)) => replayed,
                Ok(None) => RemedyOutcome::Refused {
                    reason: RemedyRefusal::UnvouchedDeclaration,
                },
                Err(error) => error.into(),
            },
            Scan::Holder { root, call } => self.declare_ahead(
                &root,
                Authority::Vouch {
                    key,
                    call: call.as_deref(),
                },
                arguments,
                EmbeddedPresentationOptions::default(),
            ),
        }
    }

    /// A return declaration ahead of the spawn, judged and written in one fenced step on the
    /// family's log: a replay of its attempt answers from the record; otherwise it is
    /// authorized, checked at the acting trajectory's label under the revision it commits at,
    /// and recorded, spending the daemon's vouch in the same record. A refusal or a failure
    /// writes nothing and spends nothing.
    fn declare_ahead(
        &self,
        root: &TrajectoryId,
        authority: Authority<'_>,
        arguments: &RemedyArguments,
        presentation: EmbeddedPresentationOptions,
    ) -> RemedyOutcome {
        let session = match self.session_with_presentation(root, root, presentation) {
            Ok(session) => session,
            Err(error) => return error.into(),
        };
        let named = authority.named();
        let written = session.append_host_judged::<Box<RemedyOutcome>, _>(|context| {
            let ahead = AheadState::fold(context.log.host_records());
            if let Some(replayed) = named
                .as_ref()
                .and_then(|attempt| replayed(ahead.declared_by_attempt(attempt), authority.expected(), arguments))
            {
                return Ok((None, replayed));
            }
            let (actor, attempt, spends) = match &authority {
                Authority::Embedded { actor, attempt } => ((*actor).clone(), attempt.clone(), None),
                #[cfg(feature = "daemon")]
                Authority::Vouch { key, call } => {
                    let unvouched = || {
                        Box::new(RemedyOutcome::Refused {
                            reason: RemedyRefusal::UnvouchedDeclaration,
                        })
                    };
                    let Ok(standing) = standing_in(context.log, key) else {
                        return Err(unvouched());
                    };
                    // The sibling re-check `take_vouched` makes: the compare-and-swap is this
                    // root's alone, so a sibling that vouched since is read, not swapped on.
                    if self.holders_strict(key, Some(root))? != Holder::Nobody {
                        return Err(unvouched());
                    }
                    let attempt = match call {
                        Some(call) => AheadAttempt::McpCall(call.to_string()),
                        None => AheadAttempt::Vouch(standing.seq),
                    };
                    let spent = appa_eventlog::SpentVouch { key: key.wire() };
                    (standing.actor, attempt, Some(spent))
                }
            };
            let checked = context
                .engine()
                .check_declaration(
                    context.view,
                    acting_trajectory(&actor),
                    arguments,
                    crate::engine::DeclarationSite::Ahead,
                )
                .map_err(|detail| Box::<RemedyOutcome>::from(EventError::RemedyArguments { detail }))?;
            let declaration = HostObservation::AheadDeclared {
                actor: host_actor(&actor),
                attempt,
                arguments: arguments.clone(),
                label: StoredLabel::named(&checked.label, context.engine().registry().trust_chain()),
                spends,
            };
            Ok((Some(declaration), declared_ahead(arguments.no_return)))
        });
        match written {
            Ok(outcome) => outcome,
            Err(outcome) => *outcome,
        }
    }

    /// The whole act: resolve the quoted id inside the acting trajectory's
    /// own family, claim the offer, and answer. `elicitation` is supplied
    /// rather than extracted, so the body is reachable without a live peer.
    async fn remedy(
        &self,
        acting: &Actor,
        quoted: OfferId,
        arguments: RemedyArguments,
        elicitation: Option<&Elicitation>,
        admission: Admission,
        presentation: EmbeddedPresentationOptions,
    ) -> RemedyOutcome {
        let refused = |reason| RemedyOutcome::Refused { reason };
        let unknown = || refused(RemedyRefusal::UnknownOffer);
        let root = acting.root.clone();
        let trajectory = acting_trajectory(acting).clone();
        let Some((offer, pursuer)) = self.resolve_in(&root, &quoted) else {
            return unknown();
        };
        if pursuer != trajectory {
            return unknown();
        }
        // The id the model quoted, which is the one its vouch was recorded under: claiming
        // spends that standing, and every quote that resolves at all is this one spelling.
        let claimed = PermitKey::offer(&quoted);
        let actor = host_actor(acting);
        let bound = self.execution_bound();
        let until = std::time::SystemTime::now() + bound;
        // Two calls naming one offer must not both reach its authorities: a human review
        // holds its call open for minutes, and a second dialog for one decision is the
        // thing this refuses. The claim is derived at the position it is written at, so a
        // writer that loses the compare-and-swap sees the winner's claim and refuses. The
        // standing it spends and the offer it executes are read at that position too: an
        // execution that ended the offer did so before releasing its claim.
        let admitted = self.inner.append_host_with::<Box<RemedyOutcome>, _>(&root, |log| {
            let host = reduced(log);
            if host.claimed(&claimed).is_some() {
                return Err(Box::new(refused(RemedyRefusal::AlreadyExecuting)));
            }
            let ruling = match admission {
                Admission::Open => None,
                Admission::Vouched { fresh } => {
                    let ruling = match host.vouched(&claimed) {
                        Ok((holder, ruling)) if holder == *acting => ruling,
                        _ => return Err(Box::new(refused(RemedyRefusal::Unvouched))),
                    };
                    if !matches!(self.live_holder(&claimed, Some(&root)), Ok(None)) {
                        return Err(Box::new(refused(RemedyRefusal::Unvouched)));
                    }
                    if fresh {
                        match self.offer_standing_in(log, &quoted) {
                            OfferStanding::Live(_) => {}
                            OfferStanding::Stale => return Err(Box::new(refused(RemedyRefusal::Superseded))),
                            OfferStanding::StaleResult => return Err(Box::new(refused(RemedyRefusal::StaleResult))),
                            OfferStanding::Ended => return Err(Box::new(unknown())),
                        }
                    }
                    ruling
                }
            };
            Ok((
                Some(HostObservation::Claimed {
                    actor: actor.clone(),
                    key: claimed.wire(),
                    until,
                }),
                ruling,
            ))
        });
        let ruling = match admitted {
            Ok(ruling) => ruling,
            Err(refusal) => return *refusal,
        };
        let mut claim = Claimed {
            inner: Arc::clone(&self.inner),
            root: root.clone(),
            actor,
            key: claimed,
            until,
            released: false,
        };
        // The execution renews its claim while it runs, so however many consults and
        // reviews it waits on, only a hard crash leaves the claim to its bound. One that
        // finds its claim gone stops: another attempt may be executing the offer now.
        let execution = self.run_remedy(acting, offer, arguments, elicitation, ruling, presentation);
        tokio::pin!(execution);
        let mut renewal = tokio::time::interval_at(tokio::time::Instant::now() + bound / 2, bound / 2);
        let outcome = loop {
            tokio::select! {
                outcome = &mut execution => break outcome,
                _ = renewal.tick() => match claim.renew(bound) {
                    Ok(Holding::Held) => {}
                    Ok(Holding::Lost) => break refused(RemedyRefusal::AlreadyExecuting),
                    Err(error) => break refused(RemedyRefusal::Runtime { detail: error.to_string() }),
                },
            }
        };
        claim.release();
        outcome
    }

    /// The parent's decision on a deferred return it owns. The step that appends it reads the
    /// return's state at that position, so a repeat, or a replica that lost the append,
    /// answers the recorded outcome.
    async fn settle(
        &self,
        acting: &Actor,
        reference: ReturnReference,
        presentation: EmbeddedPresentationOptions,
    ) -> RemedyOutcome {
        let started = std::time::Instant::now();
        let settled = match self.session_with_presentation(&acting.root, acting_trajectory(acting), presentation) {
            Ok(session) => session.on_settle(&reference).await,
            Err(error) => Err(error),
        };
        let outcome = match settled {
            Ok(SettlementDecision::Accepted { value }) => RemedyOutcome::Returned { value },
            Ok(SettlementDecision::Discarded) => RemedyOutcome::Returned {
                value: DISCARDED_RETURN.to_string(),
            },
            Ok(SettlementDecision::Unacceptable { feedback }) => RemedyOutcome::Declined {
                presentation: RemedyPresentation {
                    feedback,
                    outcomes: None,
                    offers: Vec::new(),
                    review: Vec::new(),
                    display: Vec::new(),
                },
                denied_by: Vec::new(),
            },
            Err(EventError::UnknownOffer) => RemedyOutcome::Refused {
                reason: RemedyRefusal::UnknownOffer,
            },
            Err(error) => error.into(),
        };
        self.record(
            Some(&acting.root),
            crate::events::RuntimeEvent::Control {
                call: crate::events::ControlCall::Remedy {
                    offer: reference.0,
                    dispatch: None,
                },
                outcome: (&outcome).into(),
                duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            },
        );
        outcome
    }

    /// Does this reference name a decision on a deferred return, pending or settled, that
    /// `acting` owns? A family that cannot be read owns none.
    pub(crate) fn owns_return(&self, acting: &Actor, reference: &ReturnReference) -> bool {
        self.session(&acting.root, acting_trajectory(acting))
            .and_then(|session| session.owns_return(reference))
            .unwrap_or(false)
    }

    /// What the single-spawn `call_id` of `acting` is told when its subagent's answer was deferred,
    /// before and after `acting` decides; `None` for a single spawn with no deferred return.
    /// Refuses a fan-out spawn `call_id`; read fan-out deferrals with [`Runtime::deferred_returns`].
    pub fn deferred_return(
        &self,
        acting: &Actor,
        call_id: &str,
        presentation: &EmbeddedPresentationOptions,
    ) -> Result<Option<DeferredReturnNotice>, EmbeddedPeerError> {
        self.session_with_presentation(&acting.root, acting_trajectory(acting), presentation.clone())
            .and_then(|session| session.deferred_return(call_id))
            .map_err(embedded::peer_error)
    }

    /// All deferred returns `acting` owns, pending and settled, paired with each child trajectory
    /// and its bound spawn `call_id`.
    pub fn deferred_returns(
        &self,
        acting: &Actor,
        presentation: &EmbeddedPresentationOptions,
    ) -> Result<Vec<OwnedDeferredReturn>, EmbeddedPeerError> {
        self.session_with_presentation(&acting.root, acting_trajectory(acting), presentation.clone())
            .and_then(|session| session.deferred_returns())
            .map_err(embedded::peer_error)
    }

    /// Clear any unspent ahead declaration on `acting` so the next spawn runs under its host
    /// default (`deferred`).
    pub fn clear_return_ahead(&self, acting: &Actor) -> Result<(), EmbeddedPeerError> {
        self.session(&acting.root, acting_trajectory(acting))
            .and_then(|session| session.clear_ahead())
            .map_err(embedded::peer_error)
    }

    /// Was the spawn `call_id` of `acting` released under a deferred return? A declaration made
    /// ahead of a spawn can release it under another return than the one its host declared.
    pub fn defers_return(&self, acting: &Actor, call_id: &str) -> Result<bool, EmbeddedPeerError> {
        self.session(&acting.root, acting_trajectory(acting))
            .and_then(|session| session.defers_return(call_id))
            .map_err(embedded::peer_error)
    }

    /// Was the spawn `call_id` of `acting` released under a void (`no_return`) contract?
    pub fn takes_no_return(&self, acting: &Actor, call_id: &str) -> Result<bool, EmbeddedPeerError> {
        self.session(&acting.root, acting_trajectory(acting))
            .and_then(|session| session.takes_no_return(call_id))
            .map_err(embedded::peer_error)
    }

    /// Record that `acting`'s bound `call_id` has finished, closing any fan-out window opened by
    /// that call. Idempotent when `call_id` was never bound or is already settled.
    pub fn settle_call(&self, acting: &Actor, call_id: String) -> Result<(), EmbeddedPeerError> {
        self.record_call_settled(acting, call_id).map_err(embedded::peer_error)
    }

    /// The bound call id of the open fan-out spawn released under `prompt` on `acting`, if any.
    pub fn open_fan_out_call_id(
        &self,
        acting: &Actor,
        prompt: &PromptKey,
    ) -> Result<Option<String>, EmbeddedPeerError> {
        self.session(&acting.root, acting_trajectory(acting))
            .and_then(|session| session.open_fan_out_call_id(prompt))
            .map_err(embedded::peer_error)
    }

    async fn run_remedy(
        &self,
        acting: &Actor,
        offer: OfferId,
        arguments: RemedyArguments,
        elicitation: Option<&Elicitation>,
        ruling: Option<appa_runtime_api::Ruling>,
        presentation: EmbeddedPresentationOptions,
    ) -> RemedyOutcome {
        let root = &acting.root;
        let pursuer = acting_trajectory(acting);
        let session = match self.session_with_presentation(root, pursuer, presentation) {
            Ok(session) => session,
            Err(error) => {
                return RemedyOutcome::Refused {
                    reason: RemedyRefusal::Runtime {
                        detail: error.to_string(),
                    },
                };
            }
        };
        match session.on_remedy(offer, arguments, elicitation, ruling).await {
            Ok(RemedyDecision::Authorized { call, rewritten }) => RemedyOutcome::Authorized {
                call: call.proposed(),
                rewritten,
            },
            Ok(RemedyDecision::Returned { value }) => RemedyOutcome::Returned { value },
            Ok(RemedyDecision::Declined {
                presentation,
                denied_by,
            }) => RemedyOutcome::Declined {
                presentation,
                denied_by,
            },
            Ok(RemedyDecision::NoAnswer {
                feedback,
                retry,
                offers,
                review,
            }) => RemedyOutcome::NoAnswer {
                feedback,
                retry,
                offers,
                review,
            },
            Err(error) => error.into(),
        }
    }

    /// How long one execution's claim stands without word from the execution itself: the
    /// machine-consult budget, every resolution round of it.
    fn execution_bound(&self) -> std::time::Duration {
        (self.inner.deployment().config.externals.longest_consult() * session::RESOLUTION_ROUNDS)
            .max(std::time::Duration::from_secs(1))
    }

    /// What taking a quoted offer in this root's family would consult, or `None` for an
    /// offer that no longer stands.
    #[cfg(any(test, feature = "daemon"))]
    pub(crate) fn offer_kind(&self, root: &TrajectoryId, quoted: &OfferId) -> Option<OfferKind> {
        match self.offer_standing_in(&self.inner.log(root).ok()?, quoted) {
            OfferStanding::Live(kind) => Some(kind),
            OfferStanding::Stale | OfferStanding::StaleResult | OfferStanding::Ended => None,
        }
    }

    fn offer_standing_in(&self, log: &Log, quoted: &OfferId) -> OfferStanding {
        self.read_offer_in(log, quoted, |standing| {
            Some(
                standing
                    .engine
                    .offer_standing(standing.view, &standing.pursuer, &standing.offer),
            )
        })
        .unwrap_or(OfferStanding::Ended)
    }

    /// Read a quoted offer in this root's family under the policy the log resolves to, or
    /// `None` for an offer that no longer stands. The policy borrows the deployment, so the
    /// read happens inside.
    fn read_offer<T>(
        &self,
        root: &TrajectoryId,
        quoted: &OfferId,
        read: impl FnOnce(StandingOffer<'_>) -> Option<T>,
    ) -> Option<T> {
        self.read_offer_in(&self.inner.log(root).ok()?, quoted, read)
    }

    fn read_offer_in<T>(
        &self,
        log: &Log,
        quoted: &OfferId,
        read: impl FnOnce(StandingOffer<'_>) -> Option<T>,
    ) -> Option<T> {
        let offer = crate::engine::resolve_rendered(log, quoted)?;
        let deployment = self.inner.deployment();
        let policy = self.inner.resolve_policy(&deployment, log).ok()?;
        let view = policy.rebuild_view(log).ok()?;
        let pursuer = policy.engine().offer_pursuer(&view, &offer)?;
        read(StandingOffer {
            engine: policy.engine(),
            view: &view,
            #[cfg(feature = "daemon")]
            externals: &deployment.externals,
            offer,
            pursuer,
        })
    }

    /// The review a person must rule on before this vouched offer executes, read without
    /// spending the vouch. `None` when no person is asked: nothing stands behind the offer,
    /// the harness already attached a ruling, the offer no longer stands, or it consults no
    /// `hitl` authority.
    #[cfg(feature = "daemon")]
    pub(crate) fn pending_hitl_review(&self, offer_id: &str) -> Option<String> {
        let quoted = OfferId::parse(offer_id).ok()?;
        let (acting, ruling) = self.peek_vouched(&PermitKey::offer(&quoted)).ok()?;
        if ruling.is_some() {
            return None;
        }
        self.read_offer(&acting.root, &quoted, |standing| {
            let pending = standing
                .engine
                .offer_reviews(standing.view, &standing.pursuer, &standing.offer);
            session::reviews(&pending, standing.externals)
                .into_iter()
                .next()
                .map(|review| review.text)
        })
    }

    /// The canonical identity a quoted id names in this family, and the
    /// trajectory that may execute it.
    pub(crate) fn resolve_in(&self, root: &TrajectoryId, quoted: &OfferId) -> Option<(OfferId, TrajectoryId)> {
        self.read_offer(root, quoted, |standing| Some((standing.offer, standing.pursuer)))
    }

    /// Record that this trajectory stands behind this key, for the request
    /// that runs it. `ruling` is a person's answer the harness obtained
    /// through its own review channel; it rides the vouch and is spent
    /// with it, so it can answer exactly the execution it was given for.
    ///
    /// A standing that does not land is no standing: the tool then finds nothing vouched
    /// and says so, which is the same answer a hook that never ran would leave.
    pub(crate) fn vouch(&self, key: &PermitKey, acting: &Actor, ruling: Option<appa_runtime_api::Ruling>) {
        if let Err(error) = self.record_vouch(key, acting, ruling) {
            tracing::warn!(root = %acting.root.0, %error, "this trajectory's standing was not recorded");
        }
    }

    /// [`Runtime::vouch`] for a standing whose loss the caller must report: a declaration's
    /// vouch that did not land would make its execution answer as one no hook vouched.
    pub(crate) fn record_vouch(
        &self,
        key: &PermitKey,
        acting: &Actor,
        ruling: Option<appa_runtime_api::Ruling>,
    ) -> Result<(), EventError> {
        self.inner.append_host(
            &acting.root,
            &HostObservation::Vouched {
                actor: host_actor(acting),
                key: key.wire(),
                ruling,
            },
        )
    }

    /// Who currently stands behind this key, without spending the standing.
    fn peek_vouched(&self, key: &PermitKey) -> Result<(Actor, Option<appa_runtime_api::Ruling>), Unvouched> {
        if PermitKey::parse(&key.wire()).as_ref() != Some(key) {
            return Err(Unvouched::Nobody);
        }
        let root = self.sole_holder(key)?;
        let log = self.inner.log(&root).map_err(|_| Unvouched::Nobody)?;
        if self.live_holder(key, Some(&root))?.is_some() {
            return Err(Unvouched::Ambiguous);
        }
        reduced(&log).vouched(key)
    }

    /// The trajectory vouched for this key, taken once, with the ruling its harness
    /// attached.
    ///
    /// The request naming no session is the whole problem: the caller is found by asking the
    /// store which families named this key at all, and reducing each one's host records. The
    /// runtime remembers nothing between the vouch and the take, so a standing another
    /// process recorded reads the same as one this process did.
    ///
    /// Two trajectories standing behind one key is not a tie to break: it means the key does
    /// not identify a caller, and answering either one would put one session's standing
    /// behind another session's call. That case keeps the record rather than consuming it —
    /// destroying it would make the *next* identical call look like one nothing vouched for,
    /// and the two need different answers. The turn's end releases it either way.
    ///
    /// A read that fails answers nobody. A partial view of who stands behind a key cannot
    /// tell a lone holder from one of two, so authorizing from it would answer the ambiguous
    /// case with one session's standing.
    #[cfg(any(test, feature = "daemon"))]
    pub(crate) fn take_vouched(&self, key: &PermitKey) -> Result<(Actor, Option<appa_runtime_api::Ruling>), Unvouched> {
        self.take_vouched_from(key, None)
    }

    /// [`Runtime::take_vouched`] for a caller that already knows whose call this is: a
    /// standing held by any other actor answers `Nobody` and stays where it is, so a request
    /// under the wrong session cannot spend another session's release.
    #[cfg(feature = "daemon")]
    pub(crate) fn take_vouched_by(
        &self,
        key: &PermitKey,
        expected: &Actor,
    ) -> Result<(Actor, Option<appa_runtime_api::Ruling>), Unvouched> {
        self.take_vouched_from(key, Some(expected))
    }

    #[cfg(any(test, feature = "daemon"))]
    fn take_vouched_from(
        &self,
        key: &PermitKey,
        expected: Option<&Actor>,
    ) -> Result<(Actor, Option<appa_runtime_api::Ruling>), Unvouched> {
        // The spelling is read before the store is asked anything. An MCP request names the
        // key, so a caller over a non-loopback listener can ask about ids this runtime never
        // minted, and learning that no such offer exists must not cost a walk over every
        // family's records.
        if PermitKey::parse(&key.wire()).as_ref() != Some(key) {
            return Err(Unvouched::Nobody);
        }
        let root = self.sole_holder(key)?;
        // Taking is one-shot, and the consumption is what makes it one: the answer is
        // whatever stood where the release landed, not what an earlier read showed. A turn
        // that ended in between ended this standing, and a sibling that vouched in between
        // made the key ambiguous; both refuse here with nothing written.
        //
        // The compare-and-swap is this root's alone — the release lands on its log — while
        // ambiguity is a fact about every root, so the re-discovery is a read and not a
        // second position to swap on. What that leaves is one window: a sibling's vouch that
        // lands after this re-read and before this append is not seen, and the release goes
        // through. The log records both, so the next take reads the ambiguity; and it is a
        // strictly narrower window than the in-memory map this replaced, which was one
        // process's mutex and never saw another process's vouch at any moment at all.
        let consumed = self.inner.append_host_with::<Unvouched, _>(&root, |log| {
            // What this root holds where the release will land, and then that no sibling has
            // taken up the key since: one live holder in one family is the whole condition.
            // The loop already read this root at the position it writes at, so the re-read
            // is the siblings only — and where the key names no sibling, which is every
            // offer and every ticket only one session quoted, there is nothing to read.
            let host::LiveVouch { actor, ruling, .. } = standing_in(log, key)?;
            if expected.is_some_and(|expected| *expected != actor) {
                return Err(Unvouched::Nobody);
            }
            if self.live_holder(key, Some(&root))?.is_some() {
                return Err(Unvouched::Ambiguous);
            }
            let release = HostObservation::Released {
                actor: host_actor(&actor),
                key: key.wire(),
            };
            Ok((Some(release), (actor, ruling)))
        });
        if consumed.is_err() {
            tracing::warn!(root = %root.0, "the standing behind this call was not consumed, so it is not spent");
        }
        consumed
    }

    /// The one root holding the one live standing behind this key, which is the family whose
    /// log the release will land on.
    fn sole_holder(&self, key: &PermitKey) -> Result<TrajectoryId, Unvouched> {
        self.live_holder(key, None)?.ok_or(Unvouched::Nobody)
    }

    /// Which family holds a live standing behind this key, found by asking the store which
    /// families named it and reducing each one's host records, and leaving out the one the
    /// caller has already folded for itself.
    ///
    /// Nothing held is nothing; two — in one family or across two — are `Ambiguous`, because
    /// then the key does not identify a caller. A read that fails answers nobody, because a
    /// partial view cannot tell a lone holder from one of two and would answer the ambiguous
    /// case with one session's standing.
    fn live_holder(&self, key: &PermitKey, folded: Option<&TrajectoryId>) -> Result<Option<TrajectoryId>, Unvouched> {
        match self.holders_strict(key, folded) {
            Ok(Holder::One(root)) => Ok(Some(root)),
            Ok(Holder::Nobody) => Ok(None),
            Ok(Holder::Ambiguous) => Err(Unvouched::Ambiguous),
            Err(error) => {
                tracing::warn!(%error, "the families standing behind this key did not read, so nothing stands");
                Err(Unvouched::Nobody)
            }
        }
    }

    /// [`Runtime::live_holder`] with its failures kept: a read that fails is the store's
    /// failure, never a family that holds nothing. A declaration answers it operationally,
    /// so its retry is not refused as one nothing vouched for.
    fn holders_strict(&self, key: &PermitKey, folded: Option<&TrajectoryId>) -> Result<Holder, EventError> {
        let candidates = self.inner.store.roots_mentioning(&key.wire()).map_err(|error| {
            self.inner
                .note_store_error(None, crate::events::StoreOperation::Read, &error);
            read_refused(error)
        })?;
        let mut held = Holder::Nobody;
        for root in candidates {
            if folded == Some(&root) {
                continue;
            }
            // Every host record, not the rows that name the key: a turn's end releases
            // every standing its actor held and says so without naming one.
            let log = self.inner.log(&root)?;
            let first = held == Holder::Nobody;
            match (reduced(&log).vouched(key), first) {
                (Ok(_), true) => held = Holder::One(root),
                (Ok(_), false) | (Err(Unvouched::Ambiguous), _) => return Ok(Holder::Ambiguous),
                (Err(Unvouched::Nobody), _) => {}
            }
        }
        Ok(held)
    }

    /// A prompt reached this actor, which is the sign that its previous turn is over
    /// however it ended.
    pub(crate) fn record_prompt(&self, acting: &Actor) -> Result<(), EventError> {
        self.inner.append_host(
            &acting.root,
            &HostObservation::PromptSeen {
                actor: host_actor(acting),
            },
        )
    }

    /// The host reported this actor's bound call finished. A fan-out spawn binds no new child
    /// after it; recording a call the log never bound, or one already settled, adds nothing.
    pub(crate) fn record_call_settled(&self, acting: &Actor, call_id: String) -> Result<(), EventError> {
        let trajectory = acting_trajectory(acting);
        let log = self.inner.log(&acting.root)?;
        let open = !log.settled_calls().contains(&(trajectory, call_id.as_str()))
            && log
                .call_bindings()
                .any(|binding| binding.trajectory == trajectory && binding.call_id == call_id);
        match open {
            true => self.inner.append_host(
                &acting.root,
                &HostObservation::CallSettled {
                    trajectory: trajectory.clone(),
                    call_id,
                },
            ),
            false => Ok(()),
        }
    }

    /// What the prompt left open is settled, and this actor's standing survives it.
    pub(crate) fn record_prompt_settled(&self, acting: &Actor) -> Result<(), EventError> {
        self.inner.append_host(
            &acting.root,
            &HostObservation::PromptSettled {
                actor: host_actor(acting),
            },
        )
    }

    /// This actor's turn is over: its prompt mark and every vouch it still held end here, and
    /// at a boundary so does the return it declared ahead.
    /// A vouch is recorded when the actor quotes an offer at the control tool's hook and
    /// taken when the tool itself runs, both inside one turn. One still standing at the
    /// turn's end was never spent — the harness declined the call, or the tool never ran —
    /// and nothing later can spend it.
    pub(crate) fn record_turn_end(&self, acting: &Actor, end_kind: EndKind) -> Result<(), EventError> {
        self.inner.append_host(
            &acting.root,
            &HostObservation::TurnEnded {
                actor: host_actor(acting),
                end_kind,
            },
        )
    }

    /// Whether a prompt reached this actor and nothing has settled what it left behind. A
    /// family with no log, or one the store cannot read, has been reached by nothing.
    pub(crate) fn prompted(&self, acting: &Actor) -> bool {
        let marked = acting_trajectory(acting);
        self.inner
            .log(&acting.root)
            .is_ok_and(|log| host::prompted(log.host_records(), marked))
    }

    /// One root's rebuilt view and the engine that decides for it, for
    /// the test accessors that read a family the public surface does not
    /// expose. Panics where production would refuse: a test that reaches
    /// an unreadable log has already failed.
    #[cfg(test)]
    fn rebuilt<'a>(
        &self,
        deployment: &'a Deployment,
        root: &TrajectoryId,
    ) -> (PolicyEngine<'a>, crate::engine::EngineView) {
        let log = self.inner.log(root).expect("the log reads");
        let policy = self
            .inner
            .resolve_policy(deployment, &log)
            .expect("the opening policy resolves");
        let view = policy.rebuild_view(&log).expect("the log rebuilds");
        (policy, view)
    }

    #[cfg(test)]
    pub(crate) fn log_facts(&self, root: &TrajectoryId) -> Vec<appa_engine::fact::Fact> {
        self.inner.log(root).expect("the log reads").facts().to_vec()
    }

    #[cfg(test)]
    pub(crate) fn log_basis(&self, root: &TrajectoryId) -> u64 {
        self.inner.log(root).expect("the log reads").basis()
    }

    #[cfg(test)]
    pub(crate) fn open_dispatches(
        &self,
        root: &TrajectoryId,
        trajectory: &TrajectoryId,
    ) -> Vec<crate::engine::OpenDispatch> {
        let deployment = self.inner.deployment();
        let (policy, view) = self.rebuilt(&deployment, root);
        policy.engine().open_dispatches(&view, trajectory)
    }

    /// Does the root's log name this trajectory, for the tests that
    /// assert on whether a child opened.
    #[cfg(test)]
    pub(crate) fn names_trajectory(&self, root: &TrajectoryId, trajectory: &TrajectoryId) -> bool {
        let deployment = self.inner.deployment();
        let (policy, view) = self.rebuilt(&deployment, root);
        policy.engine().liveness(&view, trajectory) != Liveness::Unopened
    }

    /// Rebuild one root's view, scoped to a trajectory in it, for the tests
    /// that read a branch the root-only public surface does not expose.
    #[cfg(test)]
    pub(crate) fn branch_status(&self, root: &TrajectoryId, trajectory: &TrajectoryId) -> Option<TrajectoryStatus> {
        let deployment = self.inner.deployment();
        let (policy, view) = self.rebuilt(&deployment, root);
        let log = self.inner.log(root).expect("the rebuilt root's log reads");
        policy
            .engine()
            .trajectory_status(&view, trajectory, pinned_settings(&log).clone())
    }

    /// Drive one event straight at the engine and take its refusal, for the
    /// tests that pin how a raced lifecycle classifies.
    #[cfg(test)]
    pub(crate) fn refuse(
        &self,
        root: &TrajectoryId,
        trajectory: &TrajectoryId,
        event: crate::engine::EngineEvent,
    ) -> EventError {
        let deployment = self.inner.deployment();
        let (policy, view) = self.rebuilt(&deployment, root);
        EventError::from(
            policy
                .engine()
                .handle(&view, trajectory, event, &EmbeddedPresentationOptions::default())
                .expect_err("the moved subject refuses the event"),
        )
    }

    /// The deployment's own policy file bytes, for tests that shape a stored
    /// file relative to it.
    #[cfg(test)]
    pub(crate) fn config_bytes(&self) -> Vec<u8> {
        self.inner.deployment().config.policy_file().bytes().to_vec()
    }

    #[cfg(test)]
    pub(crate) fn store(&self) -> &LogStore {
        &self.inner.store
    }

    #[cfg(all(test, feature = "daemon"))]
    pub(crate) fn recorded_events(&self, root: &TrajectoryId) -> crate::events::Events {
        self.inner.events(root)
    }

    /// Leave the claim an execution that never returned would have left, for the tests
    /// that pin how one is read back.
    #[cfg(all(test, feature = "daemon"))]
    pub(crate) fn claim_until(&self, acting: &Actor, offer: &OfferId, until: std::time::SystemTime) {
        self.inner
            .append_host(
                &acting.root,
                &HostObservation::Claimed {
                    actor: host_actor(acting),
                    key: PermitKey::offer(offer).wire(),
                    until,
                },
            )
            .expect("the claim lands");
    }

    #[cfg(test)]
    pub(crate) fn minted_offers(&self, root: &TrajectoryId, trajectory: &TrajectoryId) -> Vec<OfferId> {
        crate::engine::minted_offers(&self.inner.log(root).expect("the log reads"), trajectory)
    }

    /// How long a human review may stay open before the runtime treats
    /// it as no answer. Deliberately unrelated to
    /// `[externals] timeout_ms`, which bounds a machine consult: a
    /// person reads the arguments and thinks.
    #[cfg(feature = "daemon")]
    pub(crate) fn review_timeout(&self) -> std::time::Duration {
        self.inner.deployment().config.externals.review_timeout
    }

    /// Whether this deployment lets an agent report on its own. Read from the deployment
    /// this runtime serves *now*, so a `/reload` that flips the knob decides the next MCP
    /// session rather than the next restart.
    #[cfg(feature = "daemon")]
    pub(crate) fn agent_yell(&self) -> bool {
        self.inner.deployment().config.reporting.agent_yell
    }
}

/// One offer's execution, released when the act that claimed it ends — including by a
/// client that walked away, which drops the future between two awaits and reaches no exit
/// of its own.
///
/// The release is a record, so it is written here rather than left to the claim's bound:
/// the bound is the hard-crash backstop, and a dropped request is not a crash. Appending in
/// `Drop` is what the log allows — every store operation is synchronous and none awaits —
/// and a release that cannot be written is logged and let go, because a destructor has
/// nowhere to report it.
///
/// Renewal and release act only on the claim this execution wrote, which its `until` names:
/// a claim that expired and was taken by another attempt is that attempt's.
struct Claimed {
    inner: Arc<Inner>,
    root: TrajectoryId,
    actor: appa_eventlog::HostActor,
    key: PermitKey,
    until: std::time::SystemTime,
    released: bool,
}

enum Holding {
    Held,
    Lost,
}

impl Claimed {
    /// A renewal the store cannot confirm is no claim: the execution cannot know it still
    /// holds the offer once its bound passes.
    fn renew(&mut self, bound: std::time::Duration) -> Result<Holding, EventError> {
        let until = std::time::SystemTime::now() + bound;
        let renewed = self.inner.append_host_with::<EventError, _>(&self.root, |log| {
            match reduced(log).claimed(&self.key) == Some(self.until) {
                true => Ok((
                    Some(HostObservation::Claimed {
                        actor: self.actor.clone(),
                        key: self.key.wire(),
                        until,
                    }),
                    Holding::Held,
                )),
                false => Ok((None, Holding::Lost)),
            }
        });
        if let Ok(Holding::Held) = renewed {
            self.until = until;
        }
        renewed
    }

    fn release(&mut self) {
        if std::mem::replace(&mut self.released, true) {
            return;
        }
        let released = self.inner.append_host_with::<EventError, _>(&self.root, |log| {
            let observation =
                (reduced(log).claimed(&self.key) == Some(self.until)).then(|| HostObservation::Released {
                    actor: self.actor.clone(),
                    key: self.key.wire(),
                });
            Ok((observation, ()))
        });
        if let Err(error) = released {
            tracing::warn!(root = %self.root.0, %error, "the executed offer's claim was not released; it stands until it expires");
        }
    }
}

impl Drop for Claimed {
    fn drop(&mut self) {
        self.release();
    }
}

fn validate_deployment(policy: &appa_policy::Config, externals: &crate::config::Externals) -> Result<(), OpenError> {
    let profile = policy.engine().profile();
    if profile.binding() == appa_engine::profile::BindingMode::Token {
        return Err(OpenError::UnsupportedPolicy(
            "[deployment] binding = \"token\" — this runtime binds trajectories by harness session ids".to_string(),
        ));
    }
    if profile.provider_surfaces().next().is_some() {
        return Err(OpenError::UnsupportedPolicy(
            "[deployment] provider_surfaces — this runtime never sees provider requests, so it can neither mediate a surface nor strip an undeclared one".to_string(),
        ));
    }
    if policy.engine().registry().provider_run_annotations().next().is_some() {
        return Err(OpenError::UnsupportedPolicy(
            "[deployment] provider_run_tools — this runtime never sees inference responses, so it cannot admit a provider-run result".to_string(),
        ));
    }

    // The control tool is the runtime's own: the hooks answer that identity before the
    // executor classifies a call or confines its result, so a policy naming it declares
    // something the deployment can never apply. A contract naming it and a `[deployment]`
    // field naming it are the same claim, and both are refused rather than accepted as a
    // silent no-op. Both of its spellings make that claim: a harness translates the
    // advertised alias into the canonical id before the hooks see it, so an authored
    // deployment naming the alias reaches remedy handling the same way. A served
    // deployment refuses the alias earlier, for not being canonical at all.
    let rc = policy.registry_config();
    let contracts = rc.tools.iter().map(|tool| tool.name().as_str());
    //
    // `appa/do_something` and its Annotator are the runtime's own too, declared only by a
    // replay's deployment beside the authored policy. A policy naming either would decide
    // calls by a pin the runtime reads from their arguments.
    for name in contracts.chain(policy.deployment_tool_names().map(|(_, name)| name)) {
        let bare = bare_tool_name(name);
        if appa_runtime_api::is_reserved_tool_name(bare) || bare == crate::do_something::NAME {
            return Err(OpenError::ReservedTool(name.to_string()));
        }
    }
    if let Some(annotator) = rc
        .annotators
        .iter()
        .find(|annotator| crate::do_something::is_annotator(&annotator.name))
    {
        return Err(OpenError::ReservedAnnotator(annotator.name.as_str().to_string()));
    }

    // Each binding names a registered component: a binding nothing registers would never
    // be consulted, so the deployment is refused rather than left believing an
    // implementation runs. Each registered name is bound, with two exceptions: an
    // authority may stay unbound and then returns no answer, and an Annotator that
    // names a stock builtin on its declaration is complete as written.
    no_undeclared(
        "authority",
        rc.authorities.iter().map(|authority| authority.name.as_str()),
        &externals.authorities,
    )?;
    if externals
        .sanitizers
        .contains_key(appa_engine::names::SanitizerName::ATTEST_SCHEMA)
    {
        return Err(OpenError::UnsupportedPolicy(
            "[externals] binds sanitizer attest-schema — the reserved builtin is applied by the engine itself and takes no implementation"
                .to_string(),
        ));
    }
    // A Sanitizer that names a model builtin on its declaration is served by the runtime,
    // as such an Annotator is below: refused when it is also bound, or when the deployment
    // declares no profile for it. Every other Sanitizer is bound exactly once.
    let declared_builtins: std::collections::BTreeMap<&str, appa_policy::AnnotatorBuiltin> = policy
        .sanitizer_builtins()
        .map(|(name, builtin)| (name.as_str(), builtin))
        .collect();
    for (name, builtin) in &declared_builtins {
        if externals.sanitizers.contains_key(*name) {
            return Err(OpenError::BoundBuiltin {
                kind: "sanitizer",
                name: name.to_string(),
            });
        }
        if *builtin == appa_policy::AnnotatorBuiltin::Llm && externals.llm.is_none() {
            return Err(OpenError::LlmNotConfigured {
                kind: "sanitizer",
                name: name.to_string(),
            });
        }
    }
    // The host-supplied transport, named on a declaration or in a binding, opens only where
    // the host supplies its endpoint.
    #[cfg(feature = "archestra")]
    if externals.archestra.is_none() {
        let declared = declared_builtins
            .iter()
            .filter(|(_, builtin)| **builtin == appa_policy::AnnotatorBuiltin::Archestra)
            .map(|(name, _)| name.to_string());
        let bound = externals
            .sanitizers
            .iter()
            .filter(|(_, bound)| {
                matches!(bound, crate::config::Implementation::Builtin(named) if named == crate::config::ARCHESTRA_BUILTIN)
            })
            .map(|(name, _)| name.clone());
        if let Some(name) = declared.chain(bound).next() {
            return Err(OpenError::ArchestraNotConfigured {
                kind: "sanitizer",
                name,
            });
        }
    }
    // A binding with no declaration stays idle rather than refused, as an unreferenced
    // audience source does: a root binds the sanitizers of the batteries it may include,
    // and composition leaves out a battery's sanitizer the root does not bind.
    no_unbound(
        "sanitizer",
        rc.sanitizers
            .iter()
            .filter(|sanitizer| !sanitizer.name.is_attest_schema())
            .map(|sanitizer| sanitizer.name.as_str())
            .filter(|name| !declared_builtins.contains_key(name)),
        &externals.sanitizers,
    )?;
    // A declared builtin is served by the runtime itself, so it is refused when it is also
    // bound, and when this deployment cannot serve it: a consult that can never answer is
    // a misconfiguration to refuse at open, not a no-answer to discover under an agent.
    // Every other Annotator is bound exactly once.
    let mut bound_by_deployment = Vec::new();
    for (annotator, binding) in policy.annotators() {
        let name = annotator.as_str();
        let Some(builtin) = binding.builtin else {
            bound_by_deployment.push(name);
            continue;
        };
        if externals.annotators.contains_key(name) {
            return Err(OpenError::BoundBuiltin {
                kind: "annotator",
                name: name.to_string(),
            });
        }
        match builtin {
            appa_policy::AnnotatorBuiltin::Llm if externals.llm.is_none() => {
                return Err(OpenError::LlmNotConfigured {
                    kind: "annotator",
                    name: name.to_string(),
                });
            }
            appa_policy::AnnotatorBuiltin::Jev if externals.jev.is_none() => {
                return Err(OpenError::JevNotConfigured(name.to_string()));
            }
            #[cfg(feature = "archestra")]
            appa_policy::AnnotatorBuiltin::Archestra if externals.archestra.is_none() => {
                return Err(OpenError::ArchestraNotConfigured {
                    kind: "annotator",
                    name: name.to_string(),
                });
            }
            // Jev judges the complete call and answers the lowest or the highest rank.
            appa_policy::AnnotatorBuiltin::Jev if !binding.inputs.is_empty() => {
                return Err(OpenError::JevInputs(name.to_string()));
            }
            appa_policy::AnnotatorBuiltin::Jev
                if policy
                    .engine()
                    .registry()
                    .annotator_mandate(annotator)
                    .is_none_or(|mandate| mandate.trust_ranks().count() < 2) =>
            {
                return Err(OpenError::JevTrustRanks(name.to_string()));
            }
            appa_policy::AnnotatorBuiltin::Jev
            | appa_policy::AnnotatorBuiltin::Llm
            | appa_policy::AnnotatorBuiltin::ClaudeCode => {}
            #[cfg(feature = "archestra")]
            appa_policy::AnnotatorBuiltin::Archestra => {}
        }
    }
    // An Annotator or recorder binding that no declaration names stays idle, as a
    // sanitizer's does: a root binds the file-tracker for the battery that declares it, and
    // a deployment that leaves the battery out keeps the binding unused.
    no_unbound("annotator", bound_by_deployment.into_iter(), &externals.annotators)?;
    // A recorder a declaration names that nothing binds would keep no label, and a read of
    // what its calls wrote would launder it.
    no_unbound(
        "recorder",
        policy
            .engine()
            .registry()
            .recorders()
            .into_iter()
            .map(|name| name.as_str()),
        &externals.recorders,
    )?;
    // A model profile loads without its key, so a battery installs before the key is
    // exported; a deployment that consults the profile needs the key to open.
    use crate::config::Implementation;
    use appa_policy::AnnotatorBuiltin;
    for (builtin, missing) in [
        (
            AnnotatorBuiltin::Llm,
            externals.llm.as_ref().and_then(crate::config::LlmProfile::missing_key),
        ),
        (
            AnnotatorBuiltin::Jev,
            externals.jev.as_ref().and_then(|jev| jev.key.missing()),
        ),
    ] {
        let Some(missing) = missing else { continue };
        let annotators = policy
            .annotators()
            .filter(|(_, binding)| binding.builtin == Some(builtin))
            .map(|(name, _)| ("annotator", name.as_str()));
        let sanitizers = policy
            .sanitizer_builtins()
            .filter(|(_, declared)| *declared == builtin)
            .map(|(name, _)| ("sanitizer", name.as_str()));
        let bindings = [
            ("authority", &externals.authorities),
            ("sanitizer", &externals.sanitizers),
        ]
        .into_iter()
        .flat_map(|(kind, table)| table.iter().map(move |(name, bound)| (kind, name.as_str(), bound)))
        .filter(|(_, _, bound)| matches!(bound, Implementation::Builtin(named) if named == builtin.wire_name()))
        .map(|(kind, name, _)| (kind, name));
        if let Some((kind, name)) = annotators.chain(sanitizers).chain(bindings).next() {
            return Err(OpenError::ModelKeyMissing {
                kind,
                name: name.to_string(),
                builtin: builtin.wire_name(),
                missing,
            });
        }
    }
    // Every provider the policy references is bound, and so is every entry a provider's
    // `lookup` names. A bound provider the policy never references stays idle rather than
    // refused: a battery binds its own source, and a deployment may include the battery
    // for its tool rules alone. A roster answers member lookups only, so a provider whose
    // selectors the policy reads never binds one.
    let providers: std::collections::BTreeSet<&str> = rc
        .audience
        .sources
        .iter()
        .map(|source| source.provider.as_str())
        .collect();
    let targets: std::collections::BTreeSet<&str> = providers
        .iter()
        .filter_map(|provider| externals.audience.get(*provider))
        .filter_map(|binding| binding.lookup.as_deref())
        .collect();
    no_unbound(
        "audience source",
        providers.iter().chain(targets.iter()).copied(),
        &externals.audience,
    )?;
    for provider in providers {
        if matches!(
            externals.audience[provider].implementation,
            crate::config::AudienceImplementation::Readers(_)
        ) {
            return Err(OpenError::UnsupportedPolicy(format!(
                "[externals.audience.{provider}] is a readers table, but the policy reads selectors from {provider}; a roster answers member lookups only"
            )));
        }
    }
    Ok(())
}

fn no_unbound<'a, Implementation>(
    kind: &'static str,
    registered: impl Iterator<Item = &'a str>,
    bound: &std::collections::BTreeMap<String, Implementation>,
) -> Result<(), OpenError> {
    let mut registered = registered;
    match registered.find(|name| !bound.contains_key(*name)) {
        Some(name) => Err(OpenError::UnboundExternal {
            kind,
            name: name.to_string(),
        }),
        None => Ok(()),
    }
}

fn no_undeclared<'a, Implementation>(
    kind: &'static str,
    registered: impl Iterator<Item = &'a str>,
    bound: &std::collections::BTreeMap<String, Implementation>,
) -> Result<(), OpenError> {
    let registered: std::collections::BTreeSet<&str> = registered.collect();
    if let Some(name) = bound.keys().find(|name| !registered.contains(name.as_str())) {
        return Err(OpenError::UndeclaredExternal {
            kind,
            name: name.clone(),
        });
    }
    Ok(())
}

/// The tool an authored `[[policy.tool]]` name names, before any `(selector)`.
fn bare_tool_name(authored: &str) -> &str {
    authored.split('(').next().unwrap_or(authored)
}

fn compile_policy(config: &Config, naming: ToolNaming) -> Result<appa_policy::Config, OpenError> {
    let policy = resolve_served_policy(
        config.policy_file().value(),
        naming,
        &config.inventory,
        &config.aliases,
        Coverage::Required,
    )
    .map_err(OpenError::UnsupportedPolicy)?;
    compile_resolved(config, &policy)
}

fn compile_resolved(config: &Config, policy: &toml::Value) -> Result<appa_policy::Config, OpenError> {
    let text = toml::to_string(policy)
        .map_err(|error| OpenError::UnsupportedPolicy(format!("the policy table does not serialize: {error}")))?;
    appa_policy::Config::from_toml_str_routed(
        &text,
        config.externals.lookup_targets(),
        config.externals.source_registrations(),
    )
    .map_err(|error| OpenError::Policy(Box::new(error)))
}

/// The inventory a stored composed policy file embeds as `[appa_inventory]`, or `None` for a file
/// that embeds none: the family opened without an inventory and follows its deployment's files
/// as published.
fn stored_inventory(bytes: &[u8]) -> Result<Option<appa_runtime_api::inventory::ToolInventory>, EventError> {
    #[derive(serde::Deserialize)]
    struct Stored {
        appa_inventory: Option<appa_runtime_api::inventory::ToolInventory>,
    }
    let source = std::str::from_utf8(bytes)
        .map_err(|_| EventError::PolicyUnavailable("the stored policy file is not UTF-8".into()))?;
    let stored: Stored = toml::from_str(source)
        .map_err(|error| EventError::PolicyUnavailable(format!("the stored policy file does not parse: {error}")))?;
    Ok(stored.appa_inventory)
}

/// The content digest of one inventory, naming the engine compiled with it.
fn inventory_digest(inventory: &appa_runtime_api::inventory::ToolInventory) -> String {
    let bytes = serde_json::to_vec(inventory).expect("an inventory serializes: every field is a serde type");
    crate::engine::policy_file_key(&bytes)
}

/// The `[policy]` table of a policy file, with the key of the bytes it came from.
///
/// A report passes the bytes the reporting view serves when it projects, with or without a
/// trajectory: every family follows its deployment rather than the file it opened with, and the
/// trust chain and vouched tool names the same report carries come from that same serving
/// deployment, or are empty when it does not resolve for the family (a publish that outran the
/// projection, for one). A batch stamped with an earlier revision was decided under that
/// revision's file, which the report does not carry, and its numeric ranks keep that
/// revision's chain. The key comes from the same bytes, so the document and its fingerprint
/// are one snapshot.
#[cfg(feature = "daemon")]
fn policy_section(bytes: &[u8]) -> Option<(toml::Value, String)> {
    let text = std::str::from_utf8(bytes).ok()?;
    let composed: toml::Value = toml::from_str(text).ok()?;
    let document = composed.get("policy")?.clone();
    Some((document, crate::engine::policy_file_key(bytes)))
}

#[cfg(test)]
fn compile_stored_policy(bytes: &[u8]) -> Result<appa_policy::Config, String> {
    compile_stored_for_host(bytes, ToolNaming::AsAuthored)
}

/// Whether every tool a host observed must be covered by the policy being compiled.
///
/// A deployment requires it when it loads, so a host learns at once that it reports a tool its
/// policy does not cover. A family compiling a revision with the inventory it opened with does
/// not: a revision that stops covering an observed tool refuses that tool's calls when they
/// are proposed, and the family keeps deciding everything else.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Coverage {
    Required,
    Followed,
}

fn resolve_served_policy(
    policy: &toml::Value,
    naming: ToolNaming,
    inventory: &appa_runtime_api::inventory::ToolInventory,
    aliases: &crate::config::Aliases,
    coverage: Coverage,
) -> Result<toml::Value, String> {
    match naming {
        ToolNaming::AsAuthored => Ok(policy.clone()),
        ToolNaming::Canonical { adapter } => {
            let resolved = crate::tool_validation::resolve(policy, adapter, inventory, aliases);
            let mut errors = resolved.report.errors;
            if coverage == Coverage::Required {
                errors.extend(resolved.report.tools.into_iter().filter_map(|tool| match tool.status {
                    crate::tool_validation::ToolStatus::Invalid { reason } => Some(format!("{}: {reason}", tool.tool)),
                    _ => None,
                }));
            }
            if !errors.is_empty() {
                return Err(errors.join("; "));
            }
            Ok(resolved.policy)
        }
    }
}

#[cfg(test)]
fn compile_stored_for_host(bytes: &[u8], naming: ToolNaming) -> Result<appa_policy::Config, String> {
    compile_stored_with_inventory(bytes, None, naming)
}

/// A stored policy file compiled for one family: with the inventory its opening recorded in
/// place of any the file carries.
fn compile_stored_with_inventory(
    bytes: &[u8],
    inventory: Option<&appa_runtime_api::inventory::ToolInventory>,
    naming: ToolNaming,
) -> Result<appa_policy::Config, String> {
    let text = std::str::from_utf8(bytes).map_err(|error| format!("the stored policy file is not UTF-8: {error}"))?;
    let mut value: toml::Value =
        toml::from_str(text).map_err(|error| format!("the stored policy file does not parse: {error}"))?;
    if let Some(inventory) = inventory {
        value
            .as_table_mut()
            .ok_or("the stored policy file is not a table")?
            .insert(
                "appa_inventory".into(),
                toml::Value::try_from(inventory)
                    .map_err(|error| format!("the family's inventory does not encode: {error}"))?,
            );
    }
    let policy = value
        .get("policy")
        .ok_or("the stored policy file has no [policy] table")?;
    let inventory = value
        .get("appa_inventory")
        .cloned()
        .map(toml::Value::try_into)
        .transpose()
        .map_err(|error| format!("invalid stored inventory: {error}"))?
        .unwrap_or_default();
    let aliases =
        crate::config::aliases::of_document(&value).map_err(|error| format!("invalid stored aliases: {error}"))?;
    let policy = resolve_served_policy(policy, naming, &inventory, &aliases, Coverage::Followed)?;
    let text =
        toml::to_string(&policy).map_err(|error| format!("the stored policy table does not serialize: {error}"))?;
    let sources = crate::config::source_registrations_of(&value)
        .map_err(|error| format!("the stored policy declares its audience sources badly: {error}"))?;
    appa_policy::Config::from_toml_str_routed(&text, crate::config::lookup_targets_of(&value), sources)
        .map_err(|error| format!("the stored policy does not load: {error}"))
}

/// Plain-data fixtures for tests outside this module, so they can name
/// a fork the way the harness carries it without naming the engine
/// boundary (the source-scan structural guard holds for test code
/// too).
#[cfg(test)]
pub(crate) mod testing {
    fn engine_dispatch(label: &str) -> appa_engine::value::DispatchId {
        let policy = appa_policy::Config::from_toml_str(
            "version = 2
[[tool]]
name = \"Bash\"
",
        )
        .expect("the fixture policy compiles");
        let engine = policy.engine().clone();
        let call = engine
            .resolve_call(appa_engine::value::ToolName::new("Bash"), br#"{"command":"ls"}"#)
            .expect("the fixture call resolves through the engine");
        appa_engine::value::DispatchId::new(appa_engine::value::TrajectoryId::new(label), call.digest(), 0)
    }

    pub(crate) fn spawn_binding(label: &str) -> super::SpawnBinding {
        crate::engine::sealed_binding(&appa_engine::value::ForkId::of(&engine_dispatch(label)), &[0; 32])
    }
}

#[cfg(test)]
mod deployment_tests {
    fn test_permits() -> ConsultGates {
        ConsultGates::per_runtime()
    }

    use std::time::Duration;

    use super::*;
    use crate::config::{Endpoint, HostDefaults, Transport};

    #[cfg(feature = "daemon")]
    #[test]
    fn conditional_publication_records_only_new_revisions() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let path = dir.path().join("appa.toml");
        std::fs::write(
            &path,
            "[policy]\nversion = 2\n[externals]\ntimeout_ms = 1000\nmax_body_bytes = 4096\n",
        )
        .expect("the policy writes");
        let config = || Config::load(&path).expect("the policy loads");
        let store = Arc::new(LogStore::open(appa_eventlog::Backend::Memory).expect("the store opens"));
        let runtime = Runtime::open_with_store(config(), Arc::clone(&store), None).expect("the runtime opens");
        let root = TrajectoryId("publication-diagnostic".into());
        // A report includes deployment events after this family's first recorded hook.
        runtime.record(
            Some(&root),
            crate::events::RuntimeEvent::Hook {
                event: crate::events::HookKind::SessionStart,
                tool: None,
                dispatch: None,
                outcome: crate::events::HookOutcome::Acked,
                offers: Vec::new(),
            },
        );
        let prepared = runtime.prepare_deployment(config()).expect("the policy prepares");
        let line = DeploymentName::new("diagnostic");
        runtime
            .publish_if_head(&line, &prepared, None)
            .expect("the first revision publishes");
        let head = store.head(&line).expect("the head reads").expect("the line exists");
        runtime
            .publish_if_head(&line, &prepared, Some(head.revision))
            .expect("the matching bytes reuse the head");
        assert!(matches!(
            runtime.publish_if_head(&line, &prepared, None),
            Err(OpenError::PolicyHeadMoved { .. })
        ));
        let events = runtime.inner.events(&root);
        let publications: Vec<_> = events
            .deployment
            .iter()
            .filter_map(|entry| match &entry.event {
                crate::events::RuntimeEvent::PolicyPublished {
                    deployment,
                    revision,
                    policy_key,
                } => Some((deployment.as_str(), *revision, policy_key.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(
            publications,
            vec![("diagnostic", head.revision.value(), head.key.as_str())]
        );
    }

    /// The served adapter's inverse is what the runtime says where it addresses that
    /// host's model. A contract's `(selector)` is the policy's own discriminator and no
    /// part of the name the model calls; a canonical id the served host cannot name — and
    /// the wildcard, which is no tool — stays as it is.
    #[test]
    fn a_served_deployment_spells_a_recorded_name_the_way_its_host_dispatches_it() {
        let claude_code = ToolNaming::Canonical {
            adapter: appa_adapter_claude_code::adapter(),
        };
        let kagent = ToolNaming::Canonical {
            adapter: appa_adapter_kagent::adapter(),
        };
        for (naming, recorded, expected) in [
            (claude_code, "host/claude-code/Read", "Read"),
            (claude_code, "host/claude-code/Bash(command:git)", "Bash"),
            (claude_code, "mcp/github/create_issue", "mcp__github__create_issue"),
            (
                claude_code,
                appa_runtime_api::CONTROL_TOOL,
                "mcp__appa__execute_remedy_plan",
            ),
            (claude_code, "agent/kagent/log-analyst", "agent/kagent/log-analyst"),
            (claude_code, "*", "*"),
            (kagent, "mcp/k8s/get_pods", "mcp:k8s/get_pods"),
            (kagent, "agent/kagent/log-analyst", "agent:kagent/log-analyst"),
            (kagent, "host/kagent-gate/outer", "gate:outer"),
            (kagent, appa_runtime_api::CONTROL_TOOL, "appa:execute_remedy_plan"),
            (kagent, "host/claude-code/Read", "host/claude-code/Read"),
        ] {
            assert_eq!(naming.model_spelling(recorded), expected, "{recorded}");
        }
    }

    /// A deployment with no `[externals.annotators]` bindings: the policy under test names
    /// `builtin = "claude-code"` on the declarations it wants answered by Claude Code.
    fn claude_config(document: &str) -> Config {
        hosted_with_keys(document, &[])
    }

    /// A hosted document whose host sets each of `keys`.
    fn hosted_with_keys(document: &str, keys: &[&str]) -> Config {
        Config::hosted(document, HostDefaults::new(Duration::from_secs(30), 65_536), |var| {
            keys.contains(&var).then(|| "sekret".to_string())
        })
        .expect("the hosted document validates")
    }

    fn endpoint() -> Transport {
        Transport::Url(Endpoint::new("https://resolver.example".to_string(), None))
    }

    fn load(config: Config) -> Result<Deployment, OpenError> {
        Deployment::load(
            config,
            &crate::builtins::ModuleRegistry::empty(),
            test_permits(),
            ToolNaming::AsAuthored,
        )
    }

    /// The hooks answer the control tool's identity before a call is classified or a result
    /// confined, so a `[deployment]` field naming it claims a treatment the runtime can never
    /// apply. A wildcard contract makes the name pass coverage, so only this refusal stops the
    /// claim from opening as a silent no-op — the same refusal a contract naming it gets.
    ///
    /// Under either spelling. This deployment is authored, so nothing else reads its tool
    /// names: a harness translates the advertised alias into the canonical id on its way to
    /// the hooks, and the field naming the alias would open and never apply.
    #[test]
    fn no_deployment_field_may_name_the_control_tool() {
        let policy = |field: &str, tool: &str| {
            format!(
                r#"
                [policy]
                version = 2
                [[policy.annotator]]
                name = "any"
                builtin = "claude-code"
                [[policy.tool]]
                name = "*"
                annotator = "any"
                [policy.deployment]
                {field} = ["{tool}"]
            "#
            )
        };
        for tool in [
            appa_runtime_api::CONTROL_TOOL,
            appa_runtime_api::ADVERTISED_CONTROL_TOOL,
        ] {
            for field in ["assumed_tools", "provider_run_tools", "confined_results"] {
                assert!(
                    matches!(
                        load(claude_config(&policy(field, tool))),
                        Err(OpenError::ReservedTool(_))
                    ),
                    "[deployment] {field} naming {tool} must refuse to open"
                );
            }
        }
        assert!(
            load(claude_config(&policy("assumed_tools", "host/claude-code/Read"))).is_ok(),
            "every other name in the same field still opens"
        );
    }

    #[test]
    fn a_claude_builtin_deployment_opens_without_an_endpoint() {
        let tool_level = claude_config(
            r#"
                [policy]
                version = 2
                [[policy.annotator]]
                name = "classifier"
                builtin = "claude-code"
                [[policy.tool]]
                name = "lookup"
                description = "Looks one record up."
                annotator = "classifier"
            "#,
        );
        assert!(
            Deployment::load(
                tool_level,
                &crate::builtins::ModuleRegistry::empty(),
                test_permits(),
                ToolNaming::AsAuthored
            )
            .is_ok()
        );
    }

    #[test]
    fn a_stored_policy_in_the_retired_resolver_syntax_refuses_before_replay() {
        // A history from before the unified resolver family carries its own policy bytes;
        // recompiling them is the trust gate, and it runs before any fact replays.
        let legacy = br#"
[policy]
version = 2
[[policy.dynamic_resolver]]
name = "directory"
[[policy.tool]]
name = "lookup"
parameters = { type = "object", properties = { customer = { type = "string" } }, required = ["customer"] }
delta = { audience = { resolver = "directory", argument = "customer" } }
"#;
        let refusal = compile_stored_policy(legacy).expect_err("the retired syntax does not compile");
        assert!(
            refusal.contains("the stored policy does not load"),
            "the refusal is loud and syntactic: {refusal}"
        );
    }

    #[test]
    fn every_annotator_has_its_own_implementation() {
        let mut config = claude_config(
            r#"
                [policy]
                version = 2
                [[policy.annotator]]
                name = "bash-classifier"
                builtin = "claude-code"
                [[policy.annotator]]
                name = "other-classifier"
                [[policy.tool]]
                name = "Bash"
                description = "Runs one shell command."
                annotator = "bash-classifier"
                [[policy.tool]]
                name = "Other"
                description = "Does something else."
                annotator = "other-classifier"
            "#,
        );
        // The builtin Annotator is complete as declared; only the other one is bound here.
        config
            .externals
            .annotators
            .insert("other-classifier".to_string(), endpoint());
        assert!(load(config).is_ok());
    }

    #[test]
    fn an_authority_may_stay_unbound_but_its_binding_must_be_declared() {
        let policy = r#"
            [policy]
            version = 2
            [[policy.authority]]
            name = "reviewer"
            [policy.authority.permits]
            attention = ["irreversible"]
        "#;
        assert!(
            load(claude_config(policy)).is_ok(),
            "an unbound authority answers nothing"
        );

        let mut extra = claude_config(policy);
        extra.externals.authorities.insert(
            "auditor".to_string(),
            crate::config::Implementation::Transport(Transport::Url(Endpoint::new(
                "https://auditor.example".to_string(),
                None,
            ))),
        );
        assert!(matches!(
            load(extra),
            Err(OpenError::UndeclaredExternal { kind: "authority", .. })
        ));
    }

    #[test]
    fn a_missing_annotator_implementation_is_refused_and_an_undeclared_one_stays_idle() {
        let policy = r#"
            [policy]
            version = 2
            [[policy.annotator]]
            name = "classifier"
            [[policy.tool]]
            name = "lookup"
            description = "Looks one record up."
            annotator = "classifier"
        "#;
        let missing = claude_config(policy);
        assert!(matches!(
            load(missing),
            Err(OpenError::UnboundExternal { kind: "annotator", .. })
        ));

        let mut extra = claude_config(policy);
        extra.externals.annotators.insert("classifier".to_string(), endpoint());
        extra.externals.annotators.insert("undeclared".to_string(), endpoint());
        assert!(load(extra).is_ok(), "a binding no declaration names is never consulted");
    }

    #[test]
    fn a_builtin_annotator_takes_no_deployment_binding() {
        let mut bound = claude_config(
            r#"
                [policy]
                version = 2
                [[policy.annotator]]
                name = "classifier"
                builtin = "claude-code"
                [[policy.tool]]
                name = "lookup"
                description = "Looks one record up."
                annotator = "classifier"
            "#,
        );
        bound.externals.annotators.insert("classifier".to_string(), endpoint());
        assert!(matches!(
            load(bound),
            Err(OpenError::BoundBuiltin { kind: "annotator", name }) if name == "classifier"
        ));
    }

    /// A declared `llm` Annotator opens only over a deployment that declares the profile it
    /// consults — at open and at every reload.
    #[test]
    fn a_declared_llm_annotator_needs_the_llm_table_at_open_and_reload() {
        let policy = r#"
            [policy]
            version = 2
            [[policy.annotator]]
            name = "classifier"
            builtin = "llm"
            [[policy.tool]]
            name = "lookup"
            description = "Looks one record up."
            annotator = "classifier"
        "#;
        let with_profile = || {
            claude_config(&format!(
                "{policy}\n[externals.llm]\nprovider = \"ollama\"\nmodel = \"llama\"\n"
            ))
        };
        assert!(matches!(
            load(claude_config(policy)),
            Err(OpenError::LlmNotConfigured { kind: "annotator", name }) if name == "classifier"
        ));
        assert!(load(with_profile()).is_ok());

        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime = Runtime::open(with_profile(), dir.path().join("appa.db"), None).expect("the deployment opens");
        assert!(matches!(
            runtime.reload(claude_config(policy)),
            Err(OpenError::LlmNotConfigured { kind: "annotator", name }) if name == "classifier"
        ));
    }

    /// A Sanitizer naming a model builtin on its declaration opens with no binding, is
    /// refused beside one, and names `llm` only over a deployment declaring the profile.
    #[test]
    fn a_declared_sanitizer_builtin_opens_unbound_and_llm_needs_its_profile() {
        let policy = |builtin: &str| {
            format!(
                r#"
            [policy]
            version = 2
            [[policy.tool]]
            name = "lookup"
            delta = {{ trust = "suspicious" }}
            tags = ["records"]
            [[policy.sanitizer]]
            name = "clean"
            on = ["tool_output"]
            builtin = "{builtin}"
            tags = ["records"]
            [policy.sanitizer.permits]
            trust = {{ from = "suspicious", to = "trusted" }}
            [policy.deployment]
            confined_results = ["lookup"]
        "#
            )
        };
        assert!(load(claude_config(&policy("claude-code"))).is_ok());

        let mut bound = claude_config(&policy("claude-code"));
        bound.externals.sanitizers.insert(
            "clean".to_string(),
            crate::config::Implementation::Builtin("claude-code".to_string()),
        );
        assert!(matches!(
            load(bound),
            Err(OpenError::BoundBuiltin { kind: "sanitizer", name }) if name == "clean"
        ));

        assert!(matches!(
            load(claude_config(&policy("llm"))),
            Err(OpenError::LlmNotConfigured { kind: "sanitizer", name }) if name == "clean"
        ));
        assert!(
            load(claude_config(&format!(
                "{}\n[externals.llm]\nprovider = \"ollama\"\nmodel = \"llama\"\n",
                policy("llm")
            )))
            .is_ok()
        );
    }

    /// A sanitizer binding no declaration names is idle, so a model key it cannot reach does
    /// not stop the deployment from opening; once a declaration names it, the key is checked.
    #[test]
    fn an_idle_sanitizer_binding_does_not_block_opening() {
        let externals = "[externals.llm]\nprovider = \"openai\"\nmodel = \"gpt\"\ntoken_env = \"APPA_LLM_TOKEN\"\n\
                         [externals.sanitizers.\"future.mask\"]\nbuiltin = \"llm\"\n";
        let tool = "[[policy.tool]]\nname = \"post\"\ndelta = {}\ntags = [\"outbound\"]\n";
        let declared = "[[policy.sanitizer]]\nname = \"future.mask\"\non = [\"tool_input\"]\ntags = [\"outbound\"]\n\
                        [policy.sanitizer.permits]\naudience = { from = [\"internal\"], to = [\"public\"] }\n";
        let document = |sanitizer: &str| format!("[policy]\nversion = 2\n{tool}{sanitizer}\n{externals}");
        assert!(
            load(claude_config(&document(""))).is_ok(),
            "the idle binding is not validated"
        );
        assert!(matches!(
            load(claude_config(&document(declared))),
            Err(OpenError::ModelKeyMissing { kind: "sanitizer", name, .. }) if name == "future.mask"
        ));
    }

    fn keyed_config(document: &str) -> Config {
        hosted_with_keys(document, &["APPA_PROVIDER_JEV_API_KEY", "APPA_LLM_TOKEN"])
    }

    /// A declared `jev` Annotator opens only over a deployment that declares its profile,
    /// and only as a judge of the complete call under a mandate with two ends of the chain.
    #[test]
    fn a_declared_jev_annotator_needs_its_profile_the_complete_call_and_two_ranks() {
        let policy = |mandate: &str, externals: &str| {
            keyed_config(&format!(
                "[policy]\nversion = 2\n[[policy.annotator]]\nname = \"classifier\"\nbuiltin = \"jev\"\n{mandate}\n\
                 [[policy.tool]]\nname = \"lookup\"\ndescription = \"Looks one record up.\"\nannotator = \"classifier\"\n\
                 {externals}"
            ))
        };
        const PROFILE: &str = "[externals.jev]\ntoken_env = \"APPA_PROVIDER_JEV_API_KEY\"\n";
        assert!(matches!(
            load(policy("", "")),
            Err(OpenError::JevNotConfigured(name)) if name == "classifier"
        ));
        assert!(load(policy("ranks = [\"suspicious\", \"trusted\"]", PROFILE)).is_ok());
        assert!(matches!(
            load(policy("ranks = [\"trusted\"]", PROFILE)),
            Err(OpenError::JevTrustRanks(name)) if name == "classifier"
        ));
        assert!(matches!(
            load(policy("inputs = { call = \"$tool_call\" }", PROFILE)),
            Err(OpenError::JevInputs(name)) if name == "classifier"
        ));
    }

    /// A model profile without its key loads, and a deployment opens over it while nothing
    /// consults it; one that consults it refuses to open, naming the consumer and the key.
    #[test]
    fn a_model_builtin_in_use_needs_its_key_at_open() {
        use crate::config::MissingKey;
        const JEV: &str = "[externals.jev]\ntoken_env = \"APPA_PROVIDER_JEV_API_KEY\"\n";
        const LLM: &str = "[externals.llm]\nprovider = \"openai\"\nmodel = \"gpt\"\n";
        const LLM_KEYED: &str =
            "[externals.llm]\nprovider = \"openai\"\nmodel = \"gpt\"\ntoken_env = \"APPA_LLM_TOKEN\"\n";
        let annotator = |builtin: &str| {
            format!(
                "[[policy.annotator]]\nname = \"classifier\"\nbuiltin = \"{builtin}\"\nranks = [\"suspicious\", \"trusted\"]\n"
            )
        };
        let authority = "[[policy.authority]]\nname = \"judge\"\n[policy.authority.permits]\ntrust_below = \"trusted\"\n\
                         [externals.authorities.judge]\nbuiltin = \"llm\"\n";
        let unset = |var: &str| MissingKey::Unset { var: var.to_string() };
        for (policy, externals, keys, refused) in [
            (String::new(), JEV, &[][..], None),
            (String::new(), LLM, &[], None),
            (annotator("llm"), LLM_KEYED, &["APPA_LLM_TOKEN"], None),
            (
                annotator("jev"),
                JEV,
                &[],
                Some(("annotator", "classifier", "jev", unset("APPA_PROVIDER_JEV_API_KEY"))),
            ),
            (
                annotator("llm"),
                LLM,
                &[],
                Some((
                    "annotator",
                    "classifier",
                    "llm",
                    MissingKey::Undeclared { provider: "openai" },
                )),
            ),
            (
                authority.to_string(),
                LLM_KEYED,
                &[],
                Some(("authority", "judge", "llm", unset("APPA_LLM_TOKEN"))),
            ),
        ] {
            let document = format!(
                "[policy]\nversion = 2\n[[policy.tool]]\nname = \"lookup\"\ndescription = \"Looks one record up.\"\n{policy}\n{externals}"
            );
            let opened = match load(hosted_with_keys(&document, keys)) {
                Ok(_) => None,
                Err(OpenError::ModelKeyMissing {
                    kind,
                    name,
                    builtin,
                    missing,
                }) => Some((kind, name, builtin, missing)),
                Err(other) => panic!("{document}: {other}"),
            };
            let refused = refused.map(|(kind, name, builtin, missing)| (kind, name.to_string(), builtin, missing));
            assert_eq!(opened, refused, "{document}");
        }
    }

    /// A hosted document parsed without its keys.
    fn deferred(document: &str) -> Config {
        Config::hosted_included_deferred(document, HostDefaults::new(Duration::from_secs(30), 65_536), |_| {
            Err(crate::config::IncludeResolution::Unknown)
        })
        .expect("the deferred document validates")
    }

    /// Without its keys, a document passes or fails every check an open runs but the keys':
    /// a model profile whose key is unset validates, and whatever else an open refuses, the
    /// check refuses.
    #[test]
    fn a_deferred_document_checks_as_its_open_would_but_for_the_keys() {
        use crate::config::MissingKey;
        const JEV: &str = "[externals.jev]\ntoken_env = \"APPA_PROVIDER_JEV_API_KEY\"\n";
        const LLM: &str = "[externals.llm]\nprovider = \"openai\"\nmodel = \"gpt\"\n";
        const LLM_KEYED: &str =
            "[externals.llm]\nprovider = \"openai\"\nmodel = \"gpt\"\ntoken_env = \"APPA_LLM_TOKEN\"\n";
        const TOOL: &str = "[[policy.tool]]\nname = \"lookup\"\ndescription = \"Looks one record up.\"\n";
        let annotator = |builtin: &str| {
            format!(
                "[[policy.annotator]]\nname = \"classifier\"\nbuiltin = \"{builtin}\"\nranks = [\"suspicious\", \"trusted\"]\n"
            )
        };
        let authority = |builtin: &str| {
            format!(
                "[[policy.authority]]\nname = \"judge\"\n[policy.authority.permits]\ntrust_below = \"trusted\"\n\
                 [externals.authorities.judge]\nbuiltin = \"{builtin}\"\n"
            )
        };
        let document = |policy: &str, externals: &str| format!("[policy]\nversion = 2\n{TOOL}{policy}\n{externals}");
        let adapter = appa_adapter_claude_code::adapter();
        let check = |document: &str| Runtime::check_hosted(deferred(document), None, adapter);

        for keyed in [document(&annotator("jev"), JEV), document(&authority("llm"), LLM_KEYED)] {
            assert!(
                matches!(load(claude_config(&keyed)), Err(OpenError::ModelKeyMissing { .. })),
                "{keyed}"
            );
            assert!(check(&keyed).is_ok(), "{keyed}");
        }
        assert!(matches!(
            check(&document(&annotator("llm"), LLM)),
            Err(OpenError::ModelKeyMissing {
                missing: MissingKey::Undeclared { provider: "openai" },
                ..
            })
        ));
        assert!(matches!(
            check(&document(&authority("lmm"), LLM_KEYED)),
            Err(OpenError::Modules(_))
        ));
        assert!(matches!(
            check(&document("[[policy.annotator]]\nname = \"classifier\"\n", "")),
            Err(OpenError::UnboundExternal { kind: "annotator", .. })
        ));
        let unspelled = Adapter {
            spell: |_| None,
            ..adapter
        };
        assert!(matches!(
            Runtime::check_hosted(deferred(&document("", "")), None, unspelled),
            Err(OpenError::UnspelledControlTool)
        ));
    }

    /// A document parsed without its keys never serves: every path that opens, reloads or
    /// prepares a deployment refuses it before anything else.
    #[test]
    fn every_open_path_refuses_a_deferred_document() {
        fn refused<T>(opened: Result<T, OpenError>) -> bool {
            matches!(opened, Err(OpenError::KeysDeferred))
        }
        const DOCUMENT: &str = "[policy]\nversion = 2\n";
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let store = || Arc::new(LogStore::open(Backend::Memory).expect("the memory store opens"));
        let adapter = appa_adapter_claude_code::adapter();

        assert!(refused(Runtime::open(
            deferred(DOCUMENT),
            dir.path().join("appa.db"),
            None
        )));
        assert!(refused(Runtime::open_in_memory(
            deferred(DOCUMENT),
            None,
            Remedies::StandIn
        )));
        assert!(refused(Runtime::open_with_store(deferred(DOCUMENT), store(), None)));
        assert!(refused(Runtime::open_with_store_as(
            deferred(DOCUMENT),
            store(),
            None,
            adapter
        )));
        #[cfg(feature = "daemon")]
        assert!(refused(Runtime::open_served(
            deferred(DOCUMENT),
            dir.path().join("served.db"),
            None,
            adapter
        )));
        let runtime = Runtime::open_in_memory(claude_config(DOCUMENT), None, Remedies::StandIn)
            .expect("the keyed document opens");
        assert!(refused(runtime.reload(deferred(DOCUMENT))));
        assert!(refused(runtime.prepare_deployment(deferred(DOCUMENT))));
        assert!(refused(load(deferred(DOCUMENT))));
    }

    /// A runtime bounds each model builtin's consults by one gate, sized by the serving
    /// deployment: every deployment it builds draws on the same permits, and an installed
    /// reload resizes the gate for every later consult, a session opened before it included.
    /// A pin and a refused reload leave the size as it is.
    #[test]
    fn a_runtime_bounds_each_model_builtins_consults_by_one_gate() {
        use appa_policy::AnnotatorBuiltin;
        use appa_runtime_api::inventory::ToolInventory;

        let tables = vec![
            (
                AnnotatorBuiltin::Llm,
                "[externals.llm]\nprovider = \"ollama\"\nmodel = \"llama\"\n",
            ),
            (
                AnnotatorBuiltin::Jev,
                "[externals.jev]\ntoken_env = \"APPA_PROVIDER_JEV_API_KEY\"\n",
            ),
            (AnnotatorBuiltin::ClaudeCode, "[externals.claude_code]\n"),
        ];
        // A `jev` Annotator with one rank refuses to load, whatever else the policy declares.
        const REFUSED: &str = "[[policy.annotator]]\nname = \"refused\"\nbuiltin = \"jev\"\nranks = [\"trusted\"]\n\
                               [[policy.tool]]\nname = \"other\"\ndescription = \"Looks another record up.\"\nannotator = \"refused\"\n";
        for (builtin, table) in tables {
            let policy = |max_concurrent: u32, extra: &str| {
                keyed_config(&format!(
                    "[policy]\nversion = 2\n[[policy.annotator]]\nname = \"classifier\"\nbuiltin = \"{}\"\n\
                     ranks = [\"suspicious\", \"trusted\"]\n\
                     [[policy.tool]]\nname = \"lookup\"\ndescription = \"Looks one record up.\"\nannotator = \"classifier\"\n\
                     {extra}{table}max_concurrent = {max_concurrent}\n",
                    builtin.wire_name()
                ))
            };
            let with_pool = |max_concurrent: u32| policy(max_concurrent, "");
            let permits = |deployment: &Deployment| deployment.externals.model_permits(builtin);
            let dir = tempfile::tempdir().expect("a temp dir is creatable");
            let runtime = Runtime::open(with_pool(2), dir.path().join("appa.db"), None).expect("the deployment opens");
            let session = |id: &str| {
                runtime
                    .create_session_with_inventory(
                        TrajectoryId(id.to_string()),
                        ToolInventory::default(),
                        None,
                        Default::default(),
                    )
                    .expect("the inventory session opens")
            };
            let (first, second) = (session("first"), session("second"));

            let held = runtime
                .inner
                .shared
                .gates
                .model(builtin)
                .try_acquire_many_owned(2)
                .expect("the gate is free");
            for deployment in [runtime.inner.deployment(), first.deployment(), second.deployment()] {
                assert_eq!(permits(&deployment), 0, "{builtin:?}");
            }
            drop(held);

            let published = runtime
                .publish(
                    &DeploymentName::new("pinned"),
                    &runtime.prepare_deployment(with_pool(5)).expect("loads"),
                )
                .expect("publishes");
            let pinned = runtime.pinned(&published);
            assert!(runtime.reload(policy(7, REFUSED)).is_err(), "{builtin:?}");
            assert_eq!(permits(&pinned.inner.deployment()), 2, "{builtin:?}");

            runtime.reload(with_pool(3)).expect("reloads");
            for deployment in [
                runtime.inner.deployment(),
                first.deployment(),
                pinned.inner.deployment(),
            ] {
                assert_eq!(permits(&deployment), 3, "{builtin:?}");
            }
        }
    }

    fn minimal_policy() -> Config {
        claude_config("[policy]\nversion = 2\n")
    }

    /// A proposal of `tool` by `id`, numbered `n` so repeats are distinct calls, answered with its
    /// result when released. Returns whether it was released.
    async fn released_call(runtime: &Runtime, id: &TrajectoryId, tool: &str, n: u32) -> bool {
        let call = ProposedCall {
            tool: tool.into(),
            arguments: session::raw(serde_json::json!({ "n": n })),
            cwd: None,
        };
        let session = runtime.session(id, id).unwrap();
        let decision = session.on_tool_call(call.clone(), false).await;
        let released = matches!(decision, Ok(ToolCallDecision::Allow { .. }));
        if released {
            session
                .on_tool_result(
                    call,
                    ToolOutcome::Success {
                        body: OutcomeBody::Available("done".into()),
                    },
                )
                .await
                .expect("the result is admitted");
        }
        released
    }

    fn notes_policy() -> Config {
        claude_config("[policy]\nversion = 2\n[[policy.tool]]\nname = \"notes\"\ndelta = {}\n")
    }

    /// A family whose opening names no deployment was opened before live policy revisions: every
    /// event on it is refused as such, operationally and under its own class, whatever its log
    /// holds after the opening. A new family opens and decides.
    #[tokio::test]
    async fn a_family_opened_before_live_policy_revisions_is_refused() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let db = dir.path().join("appa.db");
        let legacy = TrajectoryId("opened-before-live-revisions".into());
        {
            let runtime = Runtime::open(notes_policy(), db.clone(), None).expect("opens");
            runtime.create_session(legacy.clone(), None).expect("the root opens");
            assert!(released_call(&runtime, &legacy, "notes", 1).await);
        }
        {
            let store = rusqlite::Connection::open(&db).expect("the database reopens");
            let stored: Vec<u8> = store
                .query_row(
                    "SELECT facts FROM logs WHERE root = ?1 AND seq = 0",
                    [legacy.0.as_str()],
                    |row| row.get(0),
                )
                .expect("the opening reads");
            let mut opening: serde_json::Value = serde_json::from_slice(&stored).expect("the opening is JSON");
            let fields = opening[0]["TrajectoryOpened"]
                .as_object_mut()
                .expect("the opening record is an object");
            fields.remove("deployment");
            fields.remove("revision");
            store
                .execute(
                    "UPDATE logs SET facts = ?2 WHERE root = ?1 AND seq = 0",
                    rusqlite::params![legacy.0.as_str(), serde_json::to_vec(&opening).unwrap()],
                )
                .expect("the opening is rewritten as one that names no deployment");
        }

        let runtime = Runtime::open(notes_policy(), db, None).expect("reopens");
        let session = runtime.session(&legacy, &legacy).expect("the root exists");
        let call = ProposedCall {
            tool: "notes".into(),
            arguments: session::raw(serde_json::json!({ "n": 2 })),
            cwd: None,
        };
        let error = session
            .on_tool_call(call, false)
            .await
            .expect_err("the legacy family decides nothing");
        assert!(matches!(error, EventError::LegacyFamily), "{error:?}");
        assert!(error.is_operational());
        assert_eq!(error.class(), appa_runtime_api::RefusalClass::LegacyFamily);
        assert_eq!(
            error.to_string(),
            "this trajectory family was opened before live policy revisions; open a new one"
        );

        let fresh = TrajectoryId("opened-after".into());
        runtime.create_session(fresh.clone(), None).expect("a new root opens");
        assert!(released_call(&runtime, &fresh, "notes", 1).await);
    }

    #[test]
    #[should_panic(expected = "the deployment was published by another runtime")]
    fn a_runtime_refuses_to_pin_another_runtimes_deployment() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let one = Runtime::open(minimal_policy(), dir.path().join("one.db"), None).expect("opens");
        let other = Runtime::open(minimal_policy(), dir.path().join("other.db"), None).expect("opens");
        let prepared = one.prepare_deployment(minimal_policy()).expect("loads");
        let published = one
            .publish(&DeploymentName::new("tenant"), &prepared)
            .expect("publishes");
        let _ = other.pinned(&published);
    }

    #[test]
    #[should_panic(expected = "the deployment was prepared by another runtime")]
    fn a_runtime_refuses_to_publish_another_runtimes_deployment() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let one = Runtime::open(minimal_policy(), dir.path().join("one.db"), None).expect("opens");
        let other = Runtime::open(minimal_policy(), dir.path().join("other.db"), None).expect("opens");
        let prepared = one.prepare_deployment(minimal_policy()).expect("loads");
        let _ = other.publish(&DeploymentName::new("tenant"), &prepared);
    }

    #[test]
    #[should_panic(expected = "the deployment was prepared by another runtime")]
    fn a_runtime_refuses_to_install_another_runtimes_deployment() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let one = Runtime::open(minimal_policy(), dir.path().join("one.db"), None).expect("opens");
        let other = Runtime::open(minimal_policy(), dir.path().join("other.db"), None).expect("opens");
        let prepared = one.prepare_deployment(minimal_policy()).expect("loads");
        let _ = other.install(prepared);
    }

    /// Two policies that differ only in a tool's description, so publishing one after the
    /// other moves the deployment to a new revision.
    fn versioned_policy(description: &str) -> Config {
        claude_config(&format!(
            r#"
            [policy]
            version = 2
            [[policy.tool]]
            name = "fetch"
            description = "{description}"
            "#
        ))
    }

    /// A synchronous subscriber that installs another deployment from the first event an
    /// install traces, as an embedding host's subscriber might.
    struct Reinstalling {
        runtime: Arc<Runtime>,
        pending: std::sync::Mutex<Option<PreparedDeployment>>,
        nested: Arc<std::sync::Mutex<Option<Result<Reloaded, OpenError>>>>,
    }

    impl tracing::Subscriber for Reinstalling {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, _: &tracing::Event<'_>) {
            let pending = self.pending.lock().expect("no panic held the slot").take();
            if let Some(prepared) = pending {
                let reloaded = self.runtime.install(prepared);
                *self.nested.lock().expect("no panic held the slot") = Some(reloaded);
            }
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    /// An install traces nothing while it holds the install lock, so a subscriber that
    /// installs again from the trace runs its install, and the later publish serves.
    #[test]
    fn a_subscriber_installing_from_an_installs_trace_does_not_wait_on_it() {
        let runtime = Arc::new(
            Runtime::open_in_memory(versioned_policy("first"), None, Remedies::StandIn).expect("the deployment opens"),
        );
        let outer = runtime.prepare_deployment(versioned_policy("second")).expect("loads");
        let nested = Arc::new(std::sync::Mutex::new(None));
        let subscriber = Reinstalling {
            runtime: Arc::clone(&runtime),
            pending: std::sync::Mutex::new(Some(
                runtime.prepare_deployment(versioned_policy("third")).expect("loads"),
            )),
            nested: Arc::clone(&nested),
        };
        // A trajectory alive across both installs, whose report reads their publishes.
        let root = TrajectoryId("across".to_string());
        runtime.record(
            Some(&root),
            crate::events::RuntimeEvent::Hook {
                event: crate::events::HookKind::SessionStart,
                tool: None,
                dispatch: None,
                outcome: crate::events::HookOutcome::Acked,
                offers: Vec::new(),
            },
        );
        let (sent, installed) = std::sync::mpsc::channel();
        let installing = Arc::clone(&runtime);
        std::thread::spawn(move || {
            let reloaded = tracing::subscriber::with_default(subscriber, || installing.install(outer));
            let _ = sent.send(reloaded.map(|reloaded| reloaded.policy_revision));
        });
        let outer = installed
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("the install returns: its subscriber does not wait on it")
            .expect("the install succeeds");
        let nested = nested
            .lock()
            .expect("no panic held the slot")
            .take()
            .expect("the subscriber installed")
            .expect("the subscriber's install succeeds");
        assert_eq!((outer, nested.policy_revision), (2, 3));
        assert_eq!(runtime.inner.deployment().revision(), Some(3));
        #[cfg(feature = "daemon")]
        {
            let publications: Vec<_> = runtime
                .inner
                .events(&root)
                .deployment
                .iter()
                .filter_map(|entry| match &entry.event {
                    crate::events::RuntimeEvent::PolicyPublished { revision, .. } => Some(*revision),
                    _ => None,
                })
                .collect();
            assert_eq!(publications, vec![2, 3], "a report reads the publishes in swap order");
        }
    }

    #[tokio::test]
    async fn a_view_records_in_its_own_store_under_the_deployment_it_shares() {
        let runtime =
            Runtime::open_in_memory(versioned_policy("first"), None, Remedies::StandIn).expect("the deployment opens");
        let other = Arc::new(LogStore::open(appa_eventlog::Backend::Memory).expect("a second store opens"));
        // A view's store follows the line the view serves: the host publishes to it as it
        // publishes to the runtime's own.
        let line = DeploymentName::new(SERVING_LINE);
        other
            .publish(&line, None, versioned_policy("first").policy_file().bytes())
            .expect("the first revision publishes");
        let view = runtime.on(Arc::clone(&other));
        let root = TrajectoryId("viewed".to_string());
        assert_eq!(
            crate::hooks::handle(
                &view,
                appa_runtime_api::HookEvent::SessionStart {
                    root: root.clone(),
                    principal: None,
                    address: None,
                    title: None,
                    launch: None,
                    start: None,
                    settings: Default::default(),
                }
            )
            .await,
            appa_runtime_api::HookDecision::Ack
        );
        assert!(other.has_root(&root).expect("the view's store reads"));
        assert!(
            !runtime.store().has_root(&root).expect("the runtime's store reads"),
            "a view writes nothing to the store of the runtime it was made from"
        );

        let reloaded = runtime
            .reload(versioned_policy("second"))
            .expect("the second deployment loads");
        other
            .publish(
                &line,
                Some(appa_engine::profile::PolicyRevision::FIRST),
                versioned_policy("second").policy_file().bytes(),
            )
            .expect("the second revision publishes");
        let later = TrajectoryId("viewed-after-reload".to_string());
        crate::hooks::handle(
            &view,
            appa_runtime_api::HookEvent::SessionStart {
                root: later.clone(),
                principal: None,
                address: None,
                title: None,
                launch: None,
                start: None,
                settings: Default::default(),
            },
        )
        .await;
        let opened_under = other.log(&later).expect("the later root reads");
        assert_eq!(
            opened_under.stamp().map(|revision| revision.value()),
            Some(reloaded.policy_revision),
            "a reload through the runtime serves the views made before it"
        );
    }

    /// OPENAPPA_TEST_DATABASE_URL=... cargo test -p appa --features postgres -- --ignored
    #[cfg(feature = "postgres")]
    #[tokio::test]
    #[ignore = "requires OPENAPPA_TEST_DATABASE_URL and host migrations"]
    async fn a_view_on_a_lease_records_and_leaves_no_lock_behind() {
        let url = std::env::var("OPENAPPA_TEST_DATABASE_URL").expect("test database URL");
        let store = Arc::new(
            LogStore::open(appa_eventlog::Backend::Postgres {
                url,
                max_connections: std::num::NonZeroUsize::new(2).expect("a pool holds a connection"),
            })
            .expect("the PostgreSQL store opens"),
        );
        let unique = tempfile::tempdir().expect("a unique root name exists");
        let root = TrajectoryId(format!("leased:{}", unique.path().display()));
        let runtime = Runtime::open_with_store_on(
            versioned_policy("leased"),
            Arc::clone(&store),
            DeploymentName::new(root.0.clone()),
        )
        .expect("the runtime opens");
        let lease = Arc::new(store.lease().expect("a connection leases"));

        assert_eq!(
            crate::hooks::handle(
                &runtime.on(Arc::clone(&lease)),
                appa_runtime_api::HookEvent::SessionStart {
                    root: root.clone(),
                    principal: None,
                    address: None,
                    title: None,
                    start: None,
                    launch: None,
                    settings: Default::default(),
                }
            )
            .await,
            appa_runtime_api::HookDecision::Ack
        );
        assert!(store.has_root(&root).expect("the store reads"));
        let status = runtime
            .on(Arc::clone(&lease))
            .try_status(&root)
            .expect("the leased store reads status");
        assert_eq!((status.trust.as_str(), status.audience.as_str()), ("trusted", "public"));
        assert_eq!(
            runtime
                .on(Arc::new(store.lease().expect("another connection leases")))
                .try_status(&root)
                .expect("another leased store reads status"),
            status,
        );

        // Every step ended with its transaction: another connection takes the family's row
        // at once, while the lease that recorded the start is still held.
        let key = root.0.clone();
        let free = store
            .lease()
            .expect("a second connection leases")
            .postgres()
            .expect("the PostgreSQL API is present")
            .with_client(move |client| {
                let mut transaction = client.transaction()?;
                let free = transaction
                    .query_opt(
                        "SELECT 1 FROM openappa_roots WHERE root = $1 FOR UPDATE NOWAIT",
                        &[&key],
                    )?
                    .is_some();
                transaction.rollback()?;
                Ok(free)
            })
            .expect("another connection locks the family's row");
        assert!(free, "the family's row exists and no step still holds it");

        let key = root.0.clone();
        lease
            .postgres()
            .expect("the PostgreSQL API is present")
            .with_client(move |client| {
                client.execute("DELETE FROM openappa_events WHERE root=$1", &[&key])?;
                client.execute("DELETE FROM openappa_roots WHERE root=$1", &[&key])?;
                Ok(())
            })
            .expect("the test root cleans up");
    }

    #[tokio::test]
    async fn a_reload_drops_the_replay_engines_compiled_before_it() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime = std::sync::Arc::new(
            Runtime::open(versioned_policy("first"), dir.path().join("appa.db"), None).expect("the deployment opens"),
        );
        let root = TrajectoryId("retired-cache".to_string());
        assert_eq!(
            crate::hooks::handle(
                &runtime,
                appa_runtime_api::HookEvent::SessionStart {
                    root: root.clone(),
                    principal: None,
                    address: None,
                    title: None,
                    launch: None,
                    start: None,
                    settings: Default::default(),
                }
            )
            .await,
            appa_runtime_api::HookDecision::Ack
        );

        // The root's opening was decided at the revision before the head, so reading it
        // compiles that revision's replay-only engine and caches it.
        runtime
            .reload(versioned_policy("second"))
            .expect("the second deployment loads");
        assert!(
            runtime.audit(&root).is_some(),
            "the root reads, each batch under the revision that decided it"
        );
        assert_eq!(revisions_len(&runtime), 1);

        runtime
            .reload(versioned_policy("third"))
            .expect("the third deployment loads");
        assert_eq!(
            revisions_len(&runtime),
            0,
            "the cache does not carry compiled engines across a reload"
        );
    }

    #[cfg(feature = "daemon")]
    /// Two stored policies that differ only in how their `[deployment]` field spells the
    /// tool it confines. The wildcard contract covers every name, so either spelling passes
    /// coverage at load; the contract permits the call, and only the confinement reads the
    /// name exactly.
    fn confining_policy(confined: &str) -> Config {
        claude_config(&format!(
            r#"
            [policy]
            version = 2
            [[policy.annotator]]
            name = "any"
            builtin = "claude-code"
            [[policy.tool]]
            name = "host/claude-code/Bash"
            [[policy.tool]]
            name = "*"
            annotator = "any"
            [policy.deployment]
            confined_results = ["{confined}"]
            "#
        ))
    }

    #[cfg(feature = "daemon")]
    /// The canonical policy the served deployment serves now: different bytes from either
    /// stored one, so serving it publishes the deployment's next revision.
    fn served_policy() -> Config {
        claude_config(
            r#"
            [policy]
            version = 2
            [[policy.tool]]
            name = "host/claude-code/Bash"
            [[policy.tool]]
            name = "host/claude-code/Read"
            [policy.deployment]
            confined_results = ["host/claude-code/Bash"]
            "#,
        )
    }

    #[cfg(feature = "daemon")]
    /// A trajectory recorded before the upgrade was opened at a revision the served runtime
    /// compiles to replay it, under the naming rule it serves. A served deployment identifies
    /// every call's canonical identity, so a stored revision naming a tool the host's raw way
    /// in a `[deployment]` field compiles to another policy than the one that opened the
    /// family: the served runtime refuses that family rather than replay it under a rule it
    /// rejects. A stored canonical revision replays, and the family decides at the served head.
    #[tokio::test]
    async fn a_served_deployment_decides_an_upgraded_family_at_its_head() {
        for (confined, refuses) in [("Bash", true), ("host/claude-code/Bash", false)] {
            let dir = tempfile::tempdir().expect("a temp dir is creatable");
            let db = dir.path().join("appa.db");
            let root = TrajectoryId("upgraded".to_string());

            // Recorded under a deployment that embeds the runtime and names tools its own way.
            let recorded = Runtime::open(confining_policy(confined), db.clone(), None).expect("the deployment opens");
            assert_eq!(
                crate::hooks::handle(
                    &recorded,
                    appa_runtime_api::HookEvent::SessionStart {
                        root: root.clone(),
                        principal: None,
                        address: None,
                        title: None,
                        launch: None,
                        start: None,
                        settings: Default::default(),
                    }
                )
                .await,
                appa_runtime_api::HookDecision::Ack
            );
            drop(recorded);

            // The upgrade: the same log, served under the canonical naming rule.
            let served = Runtime::open_served(served_policy(), db, None, appa_adapter_claude_code::adapter())
                .expect("the served deployment opens");
            let decision = crate::hooks::handle(
                &served,
                appa_runtime_api::HookEvent::ToolCall {
                    actor: Actor {
                        root: root.clone(),
                        child: None,
                    },
                    call: ProposedCall {
                        tool: "host/claude-code/Bash".to_string(),
                        arguments: raw(serde_json::json!({"command": "ls"})),
                        cwd: None,
                    },
                    call_id: None,
                    spawn: None,
                    prompt: None,
                    ruling: None,
                    declares: None,
                },
            )
            .await;
            if refuses {
                assert!(
                    matches!(decision, appa_runtime_api::HookDecision::Refuse { .. }),
                    "the stored revision compiles to another policy under the served naming ({confined}): {decision:?}"
                );
                continue;
            }
            assert!(
                matches!(decision, appa_runtime_api::HookDecision::AllowCall { .. }),
                "the head declares the call ({confined}): {decision:?}"
            );
            let stamps: Vec<_> = served
                .inner
                .log(&root)
                .expect("the log reads")
                .stamped_batches()
                .iter()
                .map(|batch| batch.revision.map(|revision| revision.value()))
                .collect();
            assert_eq!(
                stamps,
                [Some(1), Some(2)],
                "the opening stays at its revision; the call is decided at the head"
            );
        }
    }

    #[cfg(feature = "daemon")]
    /// Native policy names remain usable; normalization is internal and applies equally
    /// to startup and candidate reloads.
    #[test]
    fn a_served_deployment_accepts_native_policy_at_startup_and_on_reload() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let db = dir.path().join("appa.db");
        let raw = || {
            claude_config(
                r#"
                [policy]
                version = 2
                [[policy.tool]]
                name = "Bash"
                "#,
            )
        };
        let initial = Runtime::open_served(raw(), db.clone(), None, appa_adapter_claude_code::adapter())
            .expect("native names load");
        drop(initial);

        let served = Runtime::open_served(served_policy(), db, None, appa_adapter_claude_code::adapter())
            .expect("the served deployment opens");
        served.reload(raw()).expect("native names reload");
        served.reload(served_policy()).expect("a canonical policy reloads");
    }

    #[cfg(feature = "daemon")]
    #[test]
    fn a_known_uncovered_candidate_inventory_cannot_replace_the_serving_policy() {
        use appa_runtime_api::inventory::{ObservedTool, ToolInventory};
        let dir = tempfile::tempdir().unwrap();
        let runtime = Runtime::open_served(
            served_policy(),
            dir.path().join("appa.db"),
            None,
            appa_adapter_claude_code::adapter(),
        )
        .unwrap();
        let before = runtime
            .preflight_inventory(None, appa_adapter_claude_code::adapter(), &ToolInventory::default())
            .unwrap();
        let mut candidate = claude_config("[policy]\nversion = 2\n[[policy.tool]]\nname = 'Read'\n");
        candidate.inventory = ToolInventory {
            tools: vec![ObservedTool {
                name: "Bash".into(),
                tool: "Bash".into(),
            }],
            sources: vec![],
        };
        let refused = runtime.reload(candidate).unwrap_err().to_string();
        assert!(
            refused.contains("host/claude-code/Bash is not covered by policy"),
            "{refused}"
        );
        let after = runtime
            .preflight_inventory(None, appa_adapter_claude_code::adapter(), &ToolInventory::default())
            .unwrap();
        assert_eq!(before.tools, after.tools);
    }

    #[cfg(feature = "daemon")]
    #[test]
    fn observed_native_bindings_survive_reload_and_process_reopen() {
        use appa_runtime_api::inventory::{ObservedTool, ToolInventory};
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("appa.db");
        let config = || claude_config("[policy]\nversion = 2\n[[policy.tool]]\nname = \"read_secret\"\n");
        let adapter = appa_adapter_kagent::adapter();
        let runtime = Runtime::open_served(config(), db.clone(), None, adapter).unwrap();
        let id = TrajectoryId("inventory-root".into());
        let inventory = ToolInventory {
            tools: vec![ObservedTool {
                name: "read_secret".into(),
                tool: "mcp:demo/read_secret".into(),
            }],
            ..ToolInventory::default()
        };
        runtime
            .create_session_with_inventory(id.clone(), inventory.clone(), None, Default::default())
            .unwrap();
        runtime
            .reload(claude_config(
                "[policy]\nversion = 2\n[[policy.tool]]\nname = \"other\"\n",
            ))
            .unwrap();
        runtime.live(&id, &id).unwrap();
        let names = |runtime: &Runtime, tool: &str| {
            let log = runtime.inner.log(&id).unwrap();
            let deployment = runtime.inner.deployment();
            let policy = runtime.inner.resolve_policy(&deployment, &log).unwrap();
            policy.engine().names_tool(tool)
        };
        assert_eq!(
            stored_inventory(runtime.inner.log(&id).unwrap().policy_file()).unwrap(),
            Some(inventory.clone()),
            "the family keeps the inventory it opened with"
        );
        assert!(
            !names(&runtime, "mcp/demo/read_secret"),
            "the family follows the head, which no longer names the tool"
        );
        drop(runtime);
        let reopened = Runtime::open_served(config(), db, None, adapter).unwrap();
        reopened.live(&id, &id).unwrap();
        assert!(
            names(&reopened, "mcp/demo/read_secret"),
            "a head naming the tool again binds it through the family's opening inventory"
        );
        assert!(!names(&reopened, "read_secret"));
    }

    #[cfg(feature = "daemon")]
    #[test]
    fn late_inventory_is_scoped_idempotent_and_cannot_rebind_after_reopen() {
        use appa_runtime_api::inventory::{ObservedTool, ToolInventory};
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("appa.db");
        let config = || {
            claude_config(
                "[policy]\nversion = 2\n[[policy.tool]]\nname = 'mcp/demo/read'\n[[policy.tool]]\nname = 'mcp/other/read'\n",
            )
        };
        let adapter = appa_adapter_kagent::adapter();
        let runtime = Runtime::open_served(config(), db.clone(), None, adapter).unwrap();
        let actor = Actor {
            root: TrajectoryId("inventory-root".into()),
            child: None,
        };
        runtime.create_session(actor.root.clone(), None).unwrap();
        let before = runtime.inner.log(&actor.root).unwrap();
        let inventory = |server: &str| ToolInventory {
            tools: vec![ObservedTool {
                name: "read".into(),
                tool: format!("mcp:{server}/read"),
            }],
            ..ToolInventory::default()
        };
        runtime.observe_inventory(&actor, adapter, &inventory("demo")).unwrap();
        let accepted = runtime.inner.log(&actor.root).unwrap();
        runtime.observe_inventory(&actor, adapter, &inventory("demo")).unwrap();
        runtime
            .observe_inventory(&actor, adapter, &ToolInventory::default())
            .unwrap();
        assert_eq!(runtime.inner.log(&actor.root).unwrap().basis(), accepted.basis());
        assert!(matches!(
            runtime.observe_inventory(&actor, adapter, &inventory("other")),
            Err(EventError::InventoryRefused(_))
        ));
        assert_eq!(runtime.inner.log(&actor.root).unwrap().basis(), accepted.basis());
        let child = Actor {
            root: actor.root.clone(),
            child: Some(TrajectoryId("child".into())),
        };
        runtime.observe_inventory(&child, adapter, &inventory("other")).unwrap();
        let after = runtime.inner.log(&actor.root).unwrap();
        assert_eq!(after.facts(), before.facts());
        assert_eq!(after.policy_file(), before.policy_file());
        assert_eq!(inventories(&after).len(), 2);
        drop(runtime);

        let runtime = Runtime::open_served(config(), db, None, adapter).unwrap();
        assert!(matches!(
            runtime.observe_inventory(&actor, adapter, &inventory("other")),
            Err(EventError::InventoryRefused(_))
        ));
        runtime.observe_inventory(&actor, adapter, &inventory("demo")).unwrap();
        runtime.observe_inventory(&child, adapter, &inventory("other")).unwrap();
        runtime.live(&actor.root, &actor.root).unwrap();
    }

    #[cfg(feature = "daemon")]
    #[test]
    fn inventory_retries_contention_and_only_one_racing_identity_wins() {
        use appa_runtime_api::inventory::{ObservedTool, ToolInventory};
        let dir = tempfile::tempdir().unwrap();
        let adapter = appa_adapter_kagent::adapter();
        let runtime = Runtime::open_served(
            claude_config("[policy]\nversion = 2\n[[policy.tool]]\nname = 'read'\n"),
            dir.path().join("appa.db"),
            None,
            adapter,
        )
        .unwrap();
        let actor = Actor {
            root: TrajectoryId("racing-inventory".into()),
            child: None,
        };
        runtime.create_session(actor.root.clone(), None).unwrap();
        let inventory = |server: &str| ToolInventory {
            tools: vec![ObservedTool {
                name: "read".into(),
                tool: format!("mcp:{server}/read"),
            }],
            ..ToolInventory::default()
        };
        runtime.inner.store.contend_next_appends(1);
        let barrier = std::sync::Barrier::new(2);
        let results = std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                barrier.wait();
                runtime.observe_inventory(&actor, adapter, &inventory("first"))
            });
            let second = scope.spawn(|| {
                barrier.wait();
                runtime.observe_inventory(&actor, adapter, &inventory("second"))
            });
            [first.join().unwrap(), second.join().unwrap()]
        });
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(
            results
                .iter()
                .filter(|result| matches!(result, Err(EventError::InventoryRefused(_))))
                .count(),
            1
        );
        let log = runtime.inner.log(&actor.root).unwrap();
        assert_eq!(inventories(&log).len(), 1);
        assert_eq!(log.basis(), 3, "opening, injected competing batch, accepted inventory");
    }

    #[cfg(feature = "daemon")]
    #[test]
    fn remote_preflight_is_read_only_and_uses_the_head_policy() {
        use crate::tool_validation::{ToolStatus, ValidationReport};
        let dir = tempfile::tempdir().unwrap();
        let adapter = appa_adapter_kagent::adapter();
        let runtime = Runtime::open_served(
            claude_config("[policy]\nversion = 2\n[[policy.tool]]\nname = 'read'\n"),
            dir.path().join("appa.db"),
            None,
            adapter,
        )
        .unwrap();
        let request = |root: Option<&str>, name: &str| {
            serde_json::to_vec(&serde_json::json!({
                "protocol": appa_runtime_api::PROTOCOL, "adapter": "kagent", "root_id": root,
                "inventory": {"tools": [{"name": name, "tool": format!("mcp:demo/{name}")}]}
            }))
            .unwrap()
        };
        let report = |root, name| {
            let (status, report) = crate::tool_validation::answer(&runtime, adapter, &request(root, name));
            assert_eq!(status, 200);
            serde_json::from_value::<ValidationReport>(report).unwrap()
        };
        assert!(report(None, "read").is_valid());
        assert!(!report(None, "write").is_valid());
        assert_eq!(
            crate::tool_validation::answer(&runtime, adapter, &request(Some("preflight"), "read")).0,
            404
        );
        let root = adapter.name.root("preflight");
        assert!(matches!(runtime.inner.log(&root), Err(EventError::UnknownTrajectory)));
        runtime.create_session(root.clone(), None).unwrap();
        let before = runtime.inner.log(&root).unwrap();
        runtime
            .reload(claude_config(
                "[policy]\nversion = 2\n[[policy.tool]]\nname = 'write'\n",
            ))
            .unwrap();
        assert!(report(None, "write").is_valid());
        assert!(!report(None, "read").is_valid());
        assert!(
            report(Some("preflight"), "write").is_valid(),
            "an open family follows the head"
        );
        assert!(!report(Some("preflight"), "read").is_valid());
        let after = runtime.inner.log(&root).unwrap();
        assert_eq!(before.basis(), after.basis());
        assert!(inventories(&after).is_empty());
        let unknown = crate::tool_validation::answer(
            &runtime,
            adapter,
            br#"{"protocol":1,"adapter":"kagent","inventory":{}}"#,
        );
        let unknown: ValidationReport = serde_json::from_value(unknown.1).unwrap();
        assert!(unknown.is_valid());
        assert!(
            unknown
                .tools
                .iter()
                .any(|tool| matches!(tool.status, ToolStatus::Unknown { .. }))
        );
    }

    #[cfg(feature = "daemon")]
    #[test]
    fn remote_preflight_returns_only_this_actors_durable_reservations() {
        use appa_runtime_api::inventory::{ObservedTool, ToolInventory};
        let dir = tempfile::tempdir().unwrap();
        let adapter = appa_adapter_kagent::adapter();
        let db = dir.path().join("appa.db");
        let config = || claude_config("[policy]\nversion = 2\n[[policy.tool]]\nname = 'read'\n");
        let runtime = Runtime::open_served(config(), db.clone(), None, adapter).unwrap();
        let root = adapter.name.root("family");
        let inventory = |server| ToolInventory {
            tools: vec![ObservedTool {
                name: "read".into(),
                tool: format!("mcp:{server}/read"),
            }],
            sources: Vec::new(),
        };
        runtime
            .create_session_with_inventory(root.clone(), inventory("parent"), None, Default::default())
            .unwrap();
        let child = Actor {
            root: root.clone(),
            child: Some(TrajectoryId(format!("{}:child", root.0))),
        };
        runtime.observe_inventory(&child, adapter, &inventory("child")).unwrap();
        drop(runtime);
        let runtime = Runtime::open_served(config(), db, None, adapter).unwrap();
        let before = runtime.inner.log(&root).unwrap().basis();
        for (child_id, expected) in [(None, "parent"), (Some("child"), "child")] {
            for source in [expected, "replacement"] {
                let request = serde_json::to_vec(&serde_json::json!({
                    "protocol":1, "adapter":"kagent", "root_id":"family", "child_id":child_id,
                    "inventory": inventory(source)
                }))
                .unwrap();
                let (status, report) = crate::tool_validation::answer(&runtime, adapter, &request);
                assert_eq!(status, 200);
                let report: crate::tool_validation::ValidationReport = serde_json::from_value(report).unwrap();
                assert_eq!(report.accepted_tools, inventory(expected).tools);
                assert_eq!(report.is_valid(), source == expected);
            }
        }
        assert_eq!(runtime.inner.log(&root).unwrap().basis(), before);
    }

    #[cfg(feature = "daemon")]
    #[test]
    fn remote_preflight_rejects_bad_envelopes_and_host_name_aliases() {
        let dir = tempfile::tempdir().unwrap();
        let adapter = appa_adapter_kagent::adapter();
        let runtime = Runtime::open_served(
            claude_config("[policy]\nversion = 2\n[[policy.tool]]\nname = 'read'\n"),
            dir.path().join("appa.db"),
            None,
            adapter,
        )
        .unwrap();
        for body in [
            serde_json::json!({"protocol": 99, "adapter": "kagent", "inventory": {}}),
            serde_json::json!({"protocol": 1, "adapter": "claude-code", "inventory": {}}),
            serde_json::json!({"protocol": 1, "adapter": "kagent", "inventory": {}, "root_id": ""}),
            serde_json::json!({"protocol": 1, "adapter": "kagent", "inventory": {}, "extra": true}),
            serde_json::json!({"protocol": 1, "adapter": "kagent", "inventory": {}, "child_id": "child"}),
        ] {
            assert!(crate::tool_validation::answer(&runtime, adapter, &serde_json::to_vec(&body).unwrap()).0 >= 400);
        }
        let (status, report) = crate::tool_validation::answer(&runtime, adapter, br#"{"protocol":1,"adapter":"kagent","inventory":{"tools":[{"name":"first_read","tool":"mcp:demo/read"}]}}"#);
        assert_eq!(status, 200);
        let report: crate::tool_validation::ValidationReport = serde_json::from_value(report).unwrap();
        assert!(!report.is_valid());
        assert!(!report.errors.is_empty());
    }

    #[cfg(feature = "daemon")]
    #[test]
    fn known_uncovered_inventory_does_not_open_a_trajectory() {
        use appa_runtime_api::inventory::{ObservedTool, ToolInventory};
        let dir = tempfile::tempdir().unwrap();
        let runtime = Runtime::open_served(
            claude_config("[policy]\nversion = 2\n[[policy.tool]]\nname = \"read\"\n"),
            dir.path().join("appa.db"),
            None,
            appa_adapter_kagent::adapter(),
        )
        .unwrap();
        let id = TrajectoryId("invalid-inventory".into());
        let inventory = ToolInventory {
            tools: vec![ObservedTool {
                name: "write".into(),
                tool: "mcp:demo/write".into(),
            }],
            ..ToolInventory::default()
        };
        assert!(
            runtime
                .create_session_with_inventory(id.clone(), inventory, None, Default::default())
                .is_err()
        );
        assert!(matches!(runtime.session(&id, &id), Err(EventError::UnknownTrajectory)));
    }

    #[cfg(feature = "daemon")]
    #[tokio::test]
    async fn a_late_discovered_tool_uses_its_existing_native_rule_without_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let adapter = appa_adapter_kagent::adapter();
        let db = dir.path().join("appa.db");
        let runtime = Runtime::open_served(
            claude_config(
                "[policy]\nversion = 2\n[[policy.tool]]\nname = \"read_secret\"\n[policy.deployment]\nconfined_results = ['read_secret']\n",
            ),
            db.clone(),
            None,
            adapter,
        )
        .unwrap();
        let opening = serde_json::json!({
            "protocol": 1, "adapter": "kagent", "event": "session_start", "root_id": "late",
            "inventory": { "tools": [], "sources": [{"server": "demo", "status": "unavailable", "dynamic": true}] }
        });
        let (status, response) = crate::hooks::answer(
            &runtime,
            &adapter,
            appa_runtime_api::PrincipalSource::None,
            &serde_json::to_vec(&opening).unwrap(),
        )
        .await;
        assert_eq!(status, 200, "{response}");
        let call = serde_json::json!({
            "protocol": 1, "adapter": "kagent", "event": "tool_call", "root_id": "late",
            "tool": "mcp:demo/read_secret", "arguments": {},
            "inventory": {
                "tools": [{"name": "read_secret", "tool": "mcp:demo/read_secret"}],
                "sources": [{"server": "demo", "status": "complete", "dynamic": true}]
            }
        });
        let (status, response) = crate::hooks::answer(
            &runtime,
            &adapter,
            appa_runtime_api::PrincipalSource::None,
            &serde_json::to_vec(&call).unwrap(),
        )
        .await;
        assert_eq!(status, 200, "{response}");
        let decision = serde_json::from_value::<appa_runtime_api::WireDecision>(response)
            .unwrap()
            .into_decision()
            .unwrap();
        assert!(matches!(decision, appa_runtime_api::HookDecision::AllowCall { .. }));
        let result = br#"{"protocol":1,"adapter":"kagent","event":"tool_result","root_id":"late","tool":"mcp:demo/read_secret","arguments":{},"outcome":{"status":"success","body":{ "literal" : "mcp:demo/read_secret" }}}"#;
        let (status, response) =
            crate::hooks::answer(&runtime, &adapter, appa_runtime_api::PrincipalSource::None, result).await;
        assert_eq!(status, 200, "{response}");
        assert_eq!(response["decision"], "ack", "unchanged output stays with the host");
        let root = TrajectoryId("kagent:late".into());
        let before = runtime.inner.log(&root).unwrap();
        assert!(before.facts().iter().any(|fact| matches!(fact,
            appa_engine::fact::Fact::ValueAdmitted { value, .. }
                if value.body == appa_engine::value::ValueBody::new(r#"{ "literal" : "mcp:demo/read_secret" }"#)
        )));
        runtime
            .live(&TrajectoryId("kagent:late".into()), &TrajectoryId("kagent:late".into()))
            .unwrap();
        drop(runtime);
        let reopened = Runtime::open_served(
            claude_config("[policy]\nversion = 2\n[[policy.tool]]\nname = 'different'\n"),
            db,
            None,
            adapter,
        )
        .unwrap();
        reopened.live(&root, &root).unwrap();
        let after = reopened.inner.log(&root).unwrap();
        assert_eq!(after.facts(), before.facts());
        assert_eq!(after.policy_file(), before.policy_file());
        assert_eq!(inventories(&after), inventories(&before));
    }

    #[cfg(feature = "daemon")]
    #[tokio::test]
    async fn a_remote_child_discovers_its_own_server_under_the_same_opening_registry() {
        async fn send(runtime: &Runtime, mut event: serde_json::Value) -> serde_json::Value {
            event["protocol"] = 1.into();
            event["adapter"] = "kagent".into();
            event["root_id"] = "family".into();
            let (status, response) = crate::hooks::answer(
                runtime,
                &appa_adapter_kagent::adapter(),
                appa_runtime_api::PrincipalSource::None,
                &serde_json::to_vec(&event).unwrap(),
            )
            .await;
            assert_eq!(status, 200, "{response}");
            response
        }
        let dir = tempfile::tempdir().unwrap();
        let config = || {
            claude_config(
                "[policy]\nversion = 2\n[[policy.tool]]\nname = 'read'\n[[policy.tool]]\nname = 'team__NS__child'\n[policy.deployment]\ncontext_control = true\n",
            )
        };
        let db = dir.path().join("appa.db");
        let runtime = Runtime::open_served(config(), db.clone(), None, appa_adapter_kagent::adapter()).unwrap();
        let inventory = |server: &str| serde_json::json!({"tools":[{"name":"read", "tool":format!("mcp:{server}/read")}],"sources":[{"server":server,"status":"complete","dynamic":true}]});
        send(
            &runtime,
            serde_json::json!({"event":"session_start","inventory":inventory("parent-server")}),
        )
        .await;
        let root = TrajectoryId("kagent:family".into());
        let before = runtime.inner.log(&root).unwrap();
        let spawn = serde_json::json!({"event":"tool_call","tool":"agent:team/child","arguments":{}});
        let held = send(&runtime, spawn.clone()).await;
        let offer = held["offers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|offer| offer["returns"] == "as_spoken")
            .unwrap()["offer_id"]
            .as_str()
            .unwrap();
        let args = serde_json::json!({"offer_id":offer,"label":{}});
        let passed = send(
            &runtime,
            serde_json::json!({"event":"tool_call","tool":"appa:execute_remedy_plan","arguments":args}),
        )
        .await;
        assert_eq!(passed["decision"], "pass_control");
        let (offer, args) = parse_control_arguments(&args.to_string()).unwrap();
        let offer = offer.expect("the control call quotes an offer");
        let actor = Actor {
            root: root.clone(),
            child: None,
        };
        assert!(matches!(
            runtime.execute_remedy_with(&actor, offer, args).await,
            RemedyOutcome::Authorized { .. }
        ));
        let released = send(&runtime, spawn).await;
        assert_eq!(released["decision"], "allow_call");
        let child_actor = Actor {
            root: root.clone(),
            child: Some(TrajectoryId("kagent:family:child".into())),
        };
        let empty = appa_runtime_api::inventory::ToolInventory::default();
        let check = runtime
            .preflight_inventory(Some(&child_actor), appa_adapter_kagent::adapter(), &empty)
            .unwrap();
        assert!(!check.actor_opened);
        send(&runtime, serde_json::json!({"event":"child_start","child_id":"child","spawn_binding":released["spawn_binding"],"inventory":{"tools":[],"sources":[]}})).await;
        let check = runtime
            .preflight_inventory(Some(&child_actor), appa_adapter_kagent::adapter(), &empty)
            .unwrap();
        assert!(check.actor_opened, "opening is independent of the tool count");
        assert!(check.accepted_tools.is_empty());
        let allowed = send(&runtime, serde_json::json!({"event":"tool_call","child_id":"child","tool":"mcp:child-server/read","arguments":{},"inventory":inventory("child-server")})).await;
        assert_eq!(allowed["decision"], "allow_call");
        let after = runtime.inner.log(&root).unwrap();
        assert_eq!(before.policy_file(), after.policy_file());
        assert_eq!(
            inventories(&after).len(),
            1,
            "only the child adds observations beyond the root snapshot"
        );
        drop(runtime);
        let reopened = Runtime::open_served(config(), db, None, appa_adapter_kagent::adapter()).unwrap();
        reopened
            .live(&root, &TrajectoryId("kagent:family:child".into()))
            .unwrap();
        assert_eq!(reopened.inner.log(&root).unwrap().facts(), after.facts());
    }

    #[cfg(feature = "daemon")]
    #[test]
    fn the_serving_policy_key_names_the_deployment_answering_now() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime =
            Runtime::open(versioned_policy("first"), dir.path().join("appa.db"), None).expect("the deployment opens");
        let before = runtime.serving_policy_key();

        let reloaded = runtime
            .reload(versioned_policy("second"))
            .expect("the second deployment loads");
        assert_eq!(
            runtime.serving_policy_key(),
            reloaded.policy_key,
            "the key answers for the deployment the reload installed"
        );
        assert_ne!(
            runtime.serving_policy_key(),
            before,
            "a different policy answers under a different key, which is what makes the key a divergence signal"
        );
    }

    #[cfg(feature = "daemon")]
    /// The inventory evidence one log holds, in append order.
    fn inventories(log: &Log) -> Vec<&appa_runtime_api::inventory::ToolInventory> {
        log.host_records()
            .iter()
            .filter_map(|record| match &record.observation {
                HostObservation::Inventory { inventory, .. } => Some(inventory),
                _ => None,
            })
            .collect()
    }

    fn revisions_len(runtime: &Runtime) -> usize {
        runtime
            .inner
            .shared
            .revisions
            .lock()
            .expect("the revision-engine mutex is never poisoned")
            .len()
    }

    /// The offer a subagent pursued falls to its parent when the subagent
    /// ends, and the parent quotes the same id. Nothing releases what the
    /// subagent left standing — a turn end releases the actor's own vouches,
    /// and a subagent's end is not the parent's turn end — so the two quotes
    /// meet on one id. The parent is the offer's pursuer now, so its quote
    /// supersedes the stale one: the take is the parent's, carrying the
    /// ruling the parent's harness attached and not the child's.
    #[tokio::test]
    async fn a_parents_quote_supersedes_the_vouch_its_ended_child_left_standing() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime = std::sync::Arc::new(
            Runtime::open(versioned_policy("first"), dir.path().join("appa.db"), None).expect("the deployment opens"),
        );
        let root = TrajectoryId("vouch-supersede".to_string());
        assert_eq!(
            crate::hooks::handle(
                &runtime,
                appa_runtime_api::HookEvent::SessionStart {
                    root: root.clone(),
                    principal: None,
                    address: None,
                    title: None,
                    launch: None,
                    start: None,
                    settings: Default::default(),
                }
            )
            .await,
            appa_runtime_api::HookDecision::Ack
        );
        let parent = Actor {
            root: root.clone(),
            child: None,
        };
        let child = Actor {
            root: root.clone(),
            child: Some(TrajectoryId(format!("{}:c1", root.0))),
        };
        let quoted = PermitKey::offer(&OfferId("0ffe000000000001".to_string()));

        runtime.vouch(&quoted, &child, Some(appa_runtime_api::Ruling::Approve));
        crate::hooks::handle(
            &runtime,
            appa_runtime_api::HookEvent::TurnEnd {
                actor: parent.clone(),
                open_calls: appa_runtime_api::OpenCalls::Abandon,
            },
        )
        .await;
        assert_eq!(
            runtime.take_vouched(&quoted),
            Ok((child.clone(), Some(appa_runtime_api::Ruling::Approve))),
            "a turn end releases the actor's own vouches, and a child's is not one of them"
        );

        runtime.vouch(&quoted, &child, Some(appa_runtime_api::Ruling::Approve));
        runtime.vouch(&quoted, &parent, None);
        assert_eq!(
            runtime.take_vouched(&quoted),
            Ok((parent.clone(), None)),
            "the offer's pursuer takes its own vouch, and no one else's ruling rides it"
        );

        runtime.vouch(&quoted, &parent, None);
        crate::hooks::handle(
            &runtime,
            appa_runtime_api::HookEvent::TurnEnd {
                actor: child.clone(),
                open_calls: appa_runtime_api::OpenCalls::Abandon,
            },
        )
        .await;
        assert_eq!(
            runtime.take_vouched(&quoted),
            Ok((parent, None)),
            "ending the child's turn takes away no vouch of the parent's"
        );
    }

    #[tokio::test]
    async fn a_vouch_the_turn_never_spent_does_not_outlive_it() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime = std::sync::Arc::new(
            Runtime::open(versioned_policy("first"), dir.path().join("appa.db"), None).expect("the deployment opens"),
        );
        let root = TrajectoryId("vouch-release".to_string());
        assert_eq!(
            crate::hooks::handle(
                &runtime,
                appa_runtime_api::HookEvent::SessionStart {
                    root: root.clone(),
                    principal: None,
                    address: None,
                    title: None,
                    launch: None,
                    start: None,
                    settings: Default::default(),
                }
            )
            .await,
            appa_runtime_api::HookDecision::Ack
        );
        let actor = Actor {
            root: root.clone(),
            child: None,
        };
        let quoted = PermitKey::offer(&OfferId("0ffe000000000001".to_string()));

        runtime.vouch(&quoted, &actor, None);
        assert_eq!(
            runtime.take_vouched(&quoted),
            Ok((actor.clone(), None)),
            "a standing vouch is what the tool takes"
        );

        runtime.vouch(&quoted, &actor, None);
        crate::hooks::handle(
            &runtime,
            appa_runtime_api::HookEvent::TurnEnd {
                actor: actor.clone(),
                open_calls: appa_runtime_api::OpenCalls::Abandon,
            },
        )
        .await;
        assert_eq!(
            runtime.take_vouched(&quoted),
            Err(Unvouched::Nobody),
            "the turn ended without spending it, so nothing later can"
        );
    }

    /// Two trajectories behind one key is a key that does not identify a caller. Both are
    /// refused, and both are told *why* — a caller told "nothing vouched for this" would
    /// make the identical call again and be told the same thing forever.
    #[tokio::test]
    async fn an_ambiguous_vouch_refuses_every_holder_and_says_so() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime = std::sync::Arc::new(
            Runtime::open(versioned_policy("first"), dir.path().join("appa.db"), None).expect("the deployment opens"),
        );
        let key = PermitKey::Call("same-call".to_string());
        let mut actors = Vec::new();
        for id in ["cc:one", "cc:other"] {
            let root = TrajectoryId(id.to_string());
            crate::hooks::handle(
                &runtime,
                appa_runtime_api::HookEvent::SessionStart {
                    root: root.clone(),
                    principal: None,
                    address: None,
                    title: None,
                    launch: None,
                    start: None,
                    settings: Default::default(),
                },
            )
            .await;
            actors.push(Actor { root, child: None });
        }
        let [one, other] = <[Actor; 2]>::try_from(actors).expect("two sessions");
        runtime.vouch(&key, &one, None);
        runtime.vouch(&key, &other, None);

        assert_eq!(runtime.take_vouched(&key), Err(Unvouched::Ambiguous));
        assert_eq!(
            runtime.take_vouched(&key),
            Err(Unvouched::Ambiguous),
            "the second caller is told the same thing, not that nobody vouched"
        );

        // Once one of them is gone the key identifies a caller again.
        crate::hooks::handle(
            &runtime,
            appa_runtime_api::HookEvent::TurnEnd {
                actor: other,
                open_calls: appa_runtime_api::OpenCalls::Abandon,
            },
        )
        .await;
        assert_eq!(runtime.take_vouched(&key), Ok((one, None)));
    }

    /// Two independent sessions standing behind one call key are two logs, and the take
    /// reads both: a key that does not identify a caller is refused wherever the standing
    /// was recorded, never answered from whichever log the runtime happened to look at.
    #[tokio::test]
    async fn two_families_behind_one_ticket_are_ambiguous_across_their_logs() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime = std::sync::Arc::new(
            Runtime::open(versioned_policy("first"), dir.path().join("appa.db"), None).expect("the deployment opens"),
        );
        let ticket = crate::yell::YellArgs {
            message: "the hook blocked".to_string(),
            with_trajectory: true,
            session_id: None,
        }
        .ticket();
        let mut actors = Vec::new();
        for id in ["cc:first", "cc:second"] {
            let root = TrajectoryId(id.to_string());
            crate::hooks::handle(
                &runtime,
                appa_runtime_api::HookEvent::SessionStart {
                    root: root.clone(),
                    principal: None,
                    address: None,
                    title: None,
                    launch: None,
                    start: None,
                    settings: Default::default(),
                },
            )
            .await;
            let actor = Actor { root, child: None };
            runtime.vouch(&ticket, &actor, None);
            actors.push(actor);
        }
        assert_eq!(runtime.take_vouched(&ticket), Err(Unvouched::Ambiguous));

        crate::hooks::handle(
            &runtime,
            appa_runtime_api::HookEvent::TurnEnd {
                actor: actors[1].clone(),
                open_calls: appa_runtime_api::OpenCalls::Abandon,
            },
        )
        .await;
        assert_eq!(runtime.take_vouched(&ticket), Ok((actors[0].clone(), None)));
    }

    /// The take answers for the position it consumes at, not the one it looked at. A turn
    /// that ends between the two ended this standing, and a take that answered anyway would
    /// authorize a call for a turn that is over.
    #[tokio::test]
    async fn a_turn_that_ends_under_a_take_takes_the_standing_with_it() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime = std::sync::Arc::new(
            Runtime::open(versioned_policy("first"), dir.path().join("appa.db"), None).expect("the deployment opens"),
        );
        let root = TrajectoryId("cc:raced".to_string());
        let actor = Actor {
            root: root.clone(),
            child: None,
        };
        let ticket = crate::yell::YellArgs {
            message: "the hook blocked".to_string(),
            with_trajectory: true,
            session_id: None,
        }
        .ticket();
        crate::hooks::handle(
            &runtime,
            appa_runtime_api::HookEvent::SessionStart {
                root: root.clone(),
                principal: None,
                address: None,
                title: None,
                launch: None,
                start: None,
                settings: Default::default(),
            },
        )
        .await;
        runtime.vouch(&ticket, &actor, None);

        // The writer that wins the consume's first compare-and-swap ends this actor's turn,
        // so the position the release would have landed at no longer has a standing to spend.
        runtime.store().contend_next_append_with(
            &root,
            &root,
            &HostObservation::TurnEnded {
                actor: host_actor(&actor),
                end_kind: appa_eventlog::EndKind::Boundary,
            },
        );
        assert_eq!(
            runtime.take_vouched(&ticket),
            Err(Unvouched::Nobody),
            "the standing the take looked at was gone where it would have consumed it"
        );
        assert!(
            !released(&runtime, &root),
            "and a take that answered nobody consumed nothing"
        );
    }

    /// The key names one caller or it names none. A second family standing behind the same
    /// ticket after the take chose the first is exactly the case that does not identify a
    /// caller, and consuming the first would hand this call one session's standing while
    /// another session was also waiting behind it.
    #[tokio::test]
    async fn a_sibling_that_vouches_under_a_take_makes_the_key_ambiguous() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime = std::sync::Arc::new(
            Runtime::open(versioned_policy("first"), dir.path().join("appa.db"), None).expect("the deployment opens"),
        );
        let ticket = crate::yell::YellArgs {
            message: "the hook blocked".to_string(),
            with_trajectory: true,
            session_id: None,
        }
        .ticket();
        let mut actors = Vec::new();
        for id in ["cc:first", "cc:second"] {
            let root = TrajectoryId(id.to_string());
            crate::hooks::handle(
                &runtime,
                appa_runtime_api::HookEvent::SessionStart {
                    root: root.clone(),
                    principal: None,
                    address: None,
                    title: None,
                    launch: None,
                    start: None,
                    settings: Default::default(),
                },
            )
            .await;
            actors.push(Actor { root, child: None });
        }
        runtime.vouch(&ticket, &actors[0], None);

        // The writer that wins the consume's first compare-and-swap puts the second family
        // behind the same ticket, so the re-derivation meets two holders where one stood.
        runtime.store().contend_next_append_with(
            &actors[0].root,
            &actors[1].root,
            &HostObservation::Vouched {
                actor: host_actor(&actors[1]),
                key: ticket.wire(),
                ruling: None,
            },
        );
        assert_eq!(
            runtime.take_vouched(&ticket),
            Err(Unvouched::Ambiguous),
            "a key two families stand behind names no caller"
        );
        for actor in &actors {
            assert!(
                !released(&runtime, &actor.root),
                "and an ambiguous take consumes neither standing"
            );
        }
    }

    /// Whether this family's log holds a spent standing.
    fn released(runtime: &Runtime, root: &TrajectoryId) -> bool {
        runtime
            .store()
            .log(root)
            .expect("the family reads")
            .host_records()
            .iter()
            .any(|record| matches!(&record.observation, HostObservation::Released { .. }))
    }

    /// The mark is the latest record about it, and every other actor's records are not about
    /// it. A family whose stream is long, and whose marks belong to several actors, answers
    /// for the actor asked about and for its last word only.
    #[tokio::test]
    async fn a_prompt_mark_is_whatever_this_actors_last_record_about_it_said() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime = std::sync::Arc::new(
            Runtime::open(versioned_policy("first"), dir.path().join("appa.db"), None).expect("the deployment opens"),
        );
        let root = TrajectoryId("cc:marked".to_string());
        let parent = Actor {
            root: root.clone(),
            child: None,
        };
        let child = Actor {
            root: root.clone(),
            child: Some(TrajectoryId("cc:marked:a1".to_string())),
        };
        crate::hooks::handle(
            &runtime,
            appa_runtime_api::HookEvent::SessionStart {
                root: root.clone(),
                principal: None,
                address: None,
                title: None,
                launch: None,
                start: None,
                settings: Default::default(),
            },
        )
        .await;
        assert!(!runtime.prompted(&parent), "a family nothing prompted has no mark");

        runtime.record_prompt(&parent).expect("the mark records");
        assert!(runtime.prompted(&parent));
        assert!(!runtime.prompted(&child), "and it is not the child's mark");

        // A long tail of records about other things, and about another actor's mark.
        for _ in 0..8 {
            runtime.vouch(&PermitKey::Call("deadbeef".to_string()), &parent, None);
        }
        runtime.record_prompt(&child).expect("the child's mark records");
        runtime
            .record_turn_end(&child, EndKind::Boundary)
            .expect("the child's turn ends");
        assert!(
            runtime.prompted(&parent),
            "another actor's prompt and turn end say nothing about this one"
        );
        assert!(!runtime.prompted(&child));

        runtime.record_prompt_settled(&parent).expect("the mark settles");
        assert!(!runtime.prompted(&parent));
        runtime.record_prompt(&parent).expect("a second prompt arrives");
        runtime
            .record_turn_end(&parent, EndKind::Boundary)
            .expect("and its turn ends");
        assert!(!runtime.prompted(&parent), "the turn's end is the last word");
    }

    /// Losing the position is not losing the standing: a take raced by a writer that changed
    /// nothing about it still consumes it, once.
    #[tokio::test]
    async fn a_take_that_loses_a_race_to_an_unrelated_writer_still_consumes_once() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime = std::sync::Arc::new(
            Runtime::open(versioned_policy("first"), dir.path().join("appa.db"), None).expect("the deployment opens"),
        );
        let root = TrajectoryId("cc:raced".to_string());
        let actor = Actor {
            root: root.clone(),
            child: None,
        };
        let ticket = crate::yell::YellArgs {
            message: "the hook blocked".to_string(),
            with_trajectory: true,
            session_id: None,
        }
        .ticket();
        crate::hooks::handle(
            &runtime,
            appa_runtime_api::HookEvent::SessionStart {
                root: root.clone(),
                principal: None,
                address: None,
                title: None,
                launch: None,
                start: None,
                settings: Default::default(),
            },
        )
        .await;
        runtime.vouch(&ticket, &actor, None);

        runtime.store().contend_next_appends(1);
        assert_eq!(runtime.take_vouched(&ticket), Ok((actor, None)));
        assert_eq!(
            runtime.take_vouched(&ticket),
            Err(Unvouched::Nobody),
            "and the replay spent it exactly once"
        );
    }

    /// A take reads every family that named the key, and a family it cannot read is not a
    /// family that vouched for nobody: answering the readable one would hand this call one
    /// session's standing while the other's is unread.
    #[tokio::test]
    async fn a_family_whose_records_do_not_read_refuses_the_take_it_could_have_answered() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime = std::sync::Arc::new(
            Runtime::open(versioned_policy("first"), dir.path().join("appa.db"), None).expect("the deployment opens"),
        );
        let ticket = crate::yell::YellArgs {
            message: "the hook blocked".to_string(),
            with_trajectory: true,
            session_id: None,
        }
        .ticket();
        for id in ["cc:first", "cc:second"] {
            let root = TrajectoryId(id.to_string());
            crate::hooks::handle(
                &runtime,
                appa_runtime_api::HookEvent::SessionStart {
                    root: root.clone(),
                    principal: None,
                    address: None,
                    title: None,
                    launch: None,
                    start: None,
                    settings: Default::default(),
                },
            )
            .await;
            runtime.vouch(&ticket, &Actor { root, child: None }, None);
        }

        // A host row that names no key, so the query that finds the families still hands
        // this one over, and the damage is met where its whole stream is read.
        let damaged = TrajectoryId("cc:second".to_string());
        let actor = Actor {
            root: damaged.clone(),
            child: None,
        };
        crate::hooks::handle(
            &runtime,
            appa_runtime_api::HookEvent::Prompt {
                actor,
                text: "go on".to_string(),
                settles: None,
                peer: None,
                title: None,
            },
        )
        .await;
        let at = runtime
            .store()
            .log(&damaged)
            .expect("the family's host records read")
            .host_records()
            .iter()
            .find(|record| matches!(&record.observation, HostObservation::PromptSeen { .. }))
            .expect("the prompt mark landed")
            .seq;
        runtime.store().corrupt_batch(&damaged, at, br#"{"kind":"prompt_seen""#);
        assert!(
            !runtime
                .store()
                .roots_mentioning(&ticket.wire())
                .expect("the families that named the key still read")
                .is_empty(),
            "the damaged row names no key, so this family is still a candidate"
        );

        assert_eq!(
            runtime.take_vouched(&ticket),
            Err(Unvouched::Nobody),
            "an unreadable family is not an absent one"
        );
    }

    /// The vouch is in the log, so a runtime that never saw the hook still finds it: nothing
    /// routes a take but the records.
    #[tokio::test]
    async fn a_vouch_outlives_the_runtime_that_recorded_it() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let db = dir.path().join("appa.db");
        let root = TrajectoryId("cc:reopened".to_string());
        let actor = Actor {
            root: root.clone(),
            child: None,
        };
        let ticket = crate::yell::YellArgs {
            message: "the hook blocked".to_string(),
            with_trajectory: true,
            session_id: None,
        }
        .ticket();
        {
            let runtime = std::sync::Arc::new(
                Runtime::open(versioned_policy("first"), db.clone(), None).expect("the deployment opens"),
            );
            crate::hooks::handle(
                &runtime,
                appa_runtime_api::HookEvent::SessionStart {
                    root: root.clone(),
                    principal: None,
                    address: None,
                    title: None,
                    launch: None,
                    start: None,
                    settings: Default::default(),
                },
            )
            .await;
            runtime.vouch(&ticket, &actor, None);
        }

        let reopened =
            Runtime::open(versioned_policy("first"), db, None).expect("the deployment reopens over the same log");
        assert_eq!(
            reopened.take_vouched(&ticket),
            Ok((actor, None)),
            "a runtime that never saw the hook reads the standing the log holds"
        );
        assert_eq!(
            reopened.take_vouched(&ticket),
            Err(Unvouched::Nobody),
            "and taking it is still one-shot"
        );
    }

    #[cfg(feature = "daemon")]
    #[test]
    fn daemon_sqlite_receipts_outlive_the_runtime_that_recorded_them() {
        use appa_eventlog::{
            LeaseOwner, OperationClaim, OperationKey, OperationRequest, ReceiptBinding, ReceiptLease, SessionScope,
        };

        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let db = dir.path().join("appa.db");
        let request = OperationRequest {
            key: OperationKey {
                session: SessionScope {
                    organization_id: "daemon".to_owned(),
                    session_id: "session".to_owned(),
                },
                binding: ReceiptBinding::Caller {
                    caller_id: "caller".to_owned(),
                },
                operation_id: "remedy-1".to_owned(),
            },
            root: appa_engine::value::TrajectoryId::new("cc:daemon-receipts"),
            input: serde_json::json!({"offer_id": "0123456789abcdef"}),
            context: None,
        };
        let lease = ReceiptLease::new(
            LeaseOwner::parse("daemon").expect("the owner is well formed"),
            std::time::Duration::from_secs(60),
        )
        .expect("the lease is well formed");
        {
            let runtime = Runtime::open(versioned_policy("first"), db.clone(), None).expect("the deployment opens");
            assert!(matches!(
                runtime.store().claim_operation(request.clone(), &lease),
                Ok(OperationClaim::Claimed)
            ));
            runtime
                .store()
                .complete_operation(
                    request.key.clone(),
                    serde_json::json!({"decision":"mcp_result"}),
                    lease.owner(),
                )
                .expect("the operation completes");
        }
        let reopened = Runtime::open(versioned_policy("first"), db, None).expect("the deployment reopens");
        assert!(
            matches!(
                reopened.store().claim_operation(request, &lease),
                Ok(OperationClaim::Complete { .. })
            ),
            "the daemon's SQLite receipts survive a process restart"
        );
    }

    #[cfg(feature = "daemon")]
    #[tokio::test]
    async fn a_management_vouch_is_exact_one_shot_and_turn_bounded() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime = std::sync::Arc::new(
            Runtime::open(versioned_policy("first"), dir.path().join("appa.db"), None).expect("the deployment opens"),
        );
        let root = TrajectoryId("management-vouch".to_string());
        crate::hooks::handle(
            &runtime,
            appa_runtime_api::HookEvent::SessionStart {
                root: root.clone(),
                principal: None,
                address: None,
                title: None,
                launch: None,
                start: None,
                settings: Default::default(),
            },
        )
        .await;
        let actor = Actor { root, child: None };
        let args = crate::mcp::IncludeBatteryArgs {
            actor: "management-vouch".to_string(),
            battery: "github".to_string(),
            expected_policy_key: "policy-1".to_string(),
        };
        let call = ProposedCall {
            tool: "mcp__appa__appa_include_battery".to_string(),
            arguments: serde_json::value::to_raw_value(&args).expect("arguments serialize"),
            cwd: None,
        };
        let key = call_key(&call).expect("a management call under the MCP prefix");

        runtime.vouch(&key, &actor, None);
        let other_actor = crate::mcp::IncludeBatteryArgs {
            actor: "other-trajectory".to_string(),
            battery: "github".to_string(),
            expected_policy_key: "policy-1".to_string(),
        };
        let other_key = PermitKey::call(
            "appa_include_battery",
            &serde_json::to_value(&other_actor).expect("arguments serialize"),
        );
        assert_eq!(
            runtime.take_vouched(&other_key),
            Err(Unvouched::Nobody),
            "another trajectory cannot consume the permit"
        );
        assert_eq!(runtime.take_vouched(&key), Ok((actor.clone(), None)));
        assert_eq!(runtime.take_vouched(&key), Err(Unvouched::Nobody));

        runtime.vouch(&key, &actor, None);
        crate::hooks::handle(
            &runtime,
            appa_runtime_api::HookEvent::TurnEnd {
                actor: actor.clone(),
                open_calls: appa_runtime_api::OpenCalls::Abandon,
            },
        )
        .await;
        assert_eq!(runtime.take_vouched(&key), Err(Unvouched::Nobody));
    }

    /// The session-start check refuses on any fault, so the variant it refuses with is
    /// what an operator reads. A missing policy file is not a storage failure, and
    /// flattening it to one named the wrong incident.
    #[tokio::test]
    async fn a_liveness_check_refuses_with_the_fault_it_met() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let runtime = std::sync::Arc::new(
            Runtime::open(versioned_policy("first"), dir.path().join("appa.db"), None).expect("the deployment opens"),
        );
        let root = TrajectoryId("liveness-fault".to_string());
        assert_eq!(
            crate::hooks::handle(
                &runtime,
                appa_runtime_api::HookEvent::SessionStart {
                    root: root.clone(),
                    principal: None,
                    address: None,
                    title: None,
                    launch: None,
                    start: None,
                    settings: Default::default(),
                }
            )
            .await,
            appa_runtime_api::HookDecision::Ack
        );
        assert!(runtime.live(&root, &root).is_ok());

        // The root opened at the first revision; the reload publishes the second, which serves
        // from memory. Replaying the root's opening needs the first revision's stored file.
        runtime.reload(versioned_policy("second")).expect("the edit publishes");
        runtime.inner.store.forget_policy_files();
        assert!(
            matches!(runtime.live(&root, &root), Err(EventError::PolicyUnavailable(_))),
            "the file of the revision that opened the root is gone, which is not a storage failure"
        );
    }

    #[tokio::test]
    async fn a_committed_label_and_a_published_view_follow_the_same_log() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = Runtime::open(versioned_policy("first"), dir.path().join("appa.db"), None).unwrap();
        let root = TrajectoryId("published-view".into());
        let session = runtime.create_session(root.clone(), None).unwrap();
        let call = ProposedCall {
            tool: "fetch".into(),
            arguments: raw(serde_json::json!({})),
            cwd: None,
        };
        let (decision, label) = Runtime::with_dispatch_label(root.clone(), session.on_tool_call(call, false)).await;
        assert!(matches!(decision.unwrap(), ToolCallDecision::Allow { .. }));
        let (position, label) = label.expect("the committing step reported its root label");
        assert_eq!(position, runtime.inner.log(&root).unwrap().basis());
        let full_replays = || {
            runtime
                .inner
                .shared
                .views
                .full_replays
                .load(std::sync::atomic::Ordering::Relaxed)
        };
        let before = full_replays();
        let status = runtime.try_status(&root).unwrap();
        assert_eq!((label.trust, label.audience), (status.trust, status.audience));
        runtime.reload(versioned_policy("second")).unwrap();
        runtime.try_status(&root).unwrap();
        assert_eq!(
            full_replays(),
            before,
            "the published revision reused the committed view"
        );
    }

    /// A family follows its deployment's head across a restart under an edited policy: its
    /// earlier batches replay under the revision that decided them, with no externals; its next
    /// decision is stamped with the revision the restart published; and two families of one
    /// line act alike, whichever revision opened them.
    #[tokio::test]
    async fn a_family_follows_the_head_its_deployment_published_after_it_opened() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let db = dir.path().join("appa.db");
        let earlier = TrajectoryId("opened-at-first".to_string());
        let later = TrajectoryId("opened-at-second".to_string());
        let start = |root: &TrajectoryId| appa_runtime_api::HookEvent::SessionStart {
            root: root.clone(),
            principal: None,
            address: None,
            title: None,
            launch: None,
            start: None,
            settings: Default::default(),
        };
        let runtime = Runtime::open(versioned_policy("first"), db.clone(), None).expect("the deployment opens");
        assert_eq!(
            crate::hooks::handle(&runtime, start(&earlier)).await,
            appa_runtime_api::HookDecision::Ack
        );
        drop(runtime);

        let reopened =
            Runtime::open(versioned_policy("second"), db, None).expect("the edited deployment publishes and opens");
        assert_eq!(
            crate::hooks::handle(&reopened, start(&later)).await,
            appa_runtime_api::HookDecision::Ack
        );
        assert!(reopened.live(&earlier, &earlier).is_ok(), "the earlier family replays");
        assert!(reopened.audit(&earlier).is_some());
        let decision = crate::hooks::handle(
            &reopened,
            appa_runtime_api::HookEvent::ToolCall {
                actor: Actor {
                    root: earlier.clone(),
                    child: None,
                },
                call: ProposedCall {
                    tool: "fetch".to_string(),
                    arguments: raw(serde_json::json!({})),
                    cwd: None,
                },
                call_id: Some("call-1".to_string()),
                spawn: None,
                prompt: None,
                ruling: None,
                declares: None,
            },
        )
        .await;
        assert!(
            !matches!(decision, appa_runtime_api::HookDecision::Refuse { .. }),
            "the earlier family decides at the head: {decision:?}"
        );
        let earlier_log = reopened.inner.log(&earlier).expect("the root reads");
        let stamps: Vec<Option<u64>> = earlier_log
            .stamped_batches()
            .iter()
            .map(|batch| batch.revision.map(|revision| revision.value()))
            .collect();
        assert_eq!(
            stamps.first(),
            Some(&Some(1)),
            "the opening keeps the revision that decided it"
        );
        assert_eq!(
            earlier_log.stamp().map(|revision| revision.value()),
            Some(2),
            "the next decision is stamped with the head"
        );
        let later_log = reopened.inner.log(&later).expect("the root reads");
        assert_eq!(later_log.stamp().map(|revision| revision.value()), Some(2));
        assert!(
            peer::decide_alike(&earlier_log, &later_log),
            "two families of one line act alike"
        );
    }
}

/// Spawn coverage is the deployment's, not a caller's: a served runtime reads it off the
/// adapter it answers, so it cannot serve one host under another host's rule.
#[cfg(all(test, feature = "daemon"))]
mod spawn_coverage_tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::config::Config;
    use appa_runtime_api::{HookDecision, HookEvent};
    use axum::Router;
    use axum::extract::State;
    use axum::routing::post;

    /// The agent no contract in the fixture policy names.
    const UNNAMED: &str = "agent/NS/release_manager";

    fn root() -> TrajectoryId {
        TrajectoryId("coverage-root".to_string())
    }

    fn acting() -> Actor {
        Actor {
            root: root(),
            child: None,
        }
    }

    /// An annotator that lets everything through unchanged, counting its consults.
    async fn permissive_annotator() -> (String, Arc<Mutex<usize>>) {
        let consults = Arc::new(Mutex::new(0usize));
        let router = Router::new()
            .route(
                "/annotate",
                post(|State(consults): State<Arc<Mutex<usize>>>, _body: String| async move {
                    *consults.lock().expect("the consult counter is never poisoned") += 1;
                    axum::Json(serde_json::json!({
                        "version": 1,
                        "answer": {
                            "delta": {},
                            "requires": { "history": [], "attention": [] },
                            "emits": [],
                        }
                    }))
                }),
            )
            .with_state(Arc::clone(&consults));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("an ephemeral loopback port binds");
        let addr = listener.local_addr().expect("the bound address is readable");
        tokio::spawn(async move {
            axum::serve(listener, router).await.expect("the stub serves");
        });
        (format!("http://{addr}/annotate"), consults)
    }

    /// One agent this deployment delegates to, by the canonical name both adapters identify,
    /// and a wildcard over everything else. Every name is canonical, so a served deployment
    /// of either host loads it.
    fn config(dir: &tempfile::TempDir, url: &str) -> Config {
        let text = format!(
            r#"
[policy]
version = 2

[[policy.annotator]]
name = "gatekeeper"

[[policy.tool]]
name = "agent/NS/log_analyst"
delta = {{}}

[[policy.tool]]
name = "*"
annotator = "gatekeeper"

[policy.deployment]
context_control = true

[externals]
timeout_ms = 2000
max_body_bytes = 65536

[externals.annotators.gatekeeper]
url = "{url}"
"#
        );
        let path = dir.path().join("appa.toml");
        std::fs::write(&path, text).expect("the fixture writes");
        Config::load(&path).expect("the fixture validates")
    }

    /// The deployment under `adapter`, or — `None` — the one an embedding host opens.
    async fn opened(dir: &tempfile::TempDir, url: &str, adapter: Option<Adapter>) -> Runtime {
        let config = config(dir, url);
        let db = dir.path().join("appa.db");
        let runtime = match adapter {
            Some(adapter) => Runtime::open_served(config, db, None, adapter).expect("the served deployment opens"),
            None => Runtime::open(config, db, None).expect("the embedded deployment opens"),
        };
        assert_eq!(
            crate::hooks::handle(
                &runtime,
                HookEvent::SessionStart {
                    root: root(),
                    principal: None,
                    address: None,
                    title: None,
                    launch: None,
                    start: None,
                    settings: Default::default(),
                }
            )
            .await,
            HookDecision::Ack
        );
        runtime
    }

    async fn call(runtime: &Runtime, tool: &str, spawn: bool) -> HookDecision {
        crate::hooks::handle(
            runtime,
            HookEvent::ToolCall {
                actor: acting(),
                call: ProposedCall {
                    tool: tool.to_string(),
                    arguments: raw(serde_json::json!({ "request": "summarize the crash logs" })),
                    cwd: None,
                },
                call_id: None,
                spawn: spawn.then_some(SpawnKind::Single(SpawnNaming::Unnamed)),
                prompt: None,
                ruling: None,
                declares: None,
            },
        )
        .await
    }

    /// Served under kagent: an agent no contract names cannot run as a child, and the
    /// refusal stands before any evidence is gathered. The same name proposed as an
    /// ordinary call is the wildcard's to cover, as any other call is.
    #[tokio::test]
    async fn a_kagent_deployment_covers_no_spawn_the_policy_does_not_name() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let (url, consults) = permissive_annotator().await;
        let runtime = opened(&dir, &url, Some(appa_adapter_kagent::adapter())).await;

        let denied = call(&runtime, UNNAMED, true).await;
        let HookDecision::DenyCall { offers, review, .. } = &denied else {
            panic!("an unnamed agent spawns nothing, got {denied:?}");
        };
        assert!(offers.is_empty(), "no contract, no offer: {denied:?}");
        assert!(review.is_empty(), "nothing to review: {denied:?}");
        assert_eq!(
            *consults.lock().expect("the counter reads"),
            0,
            "no consult stands in for a missing declaration"
        );

        assert_eq!(
            call(&runtime, UNNAMED, false).await,
            HookDecision::AllowCall { spawn: None },
            "the wildcard covers the ordinary call under the same name"
        );
        assert_eq!(
            *consults.lock().expect("the counter reads"),
            1,
            "the wildcard annotated the ordinary call"
        );
    }

    /// Every other deployment keeps the wildcard's cover over a spawn: the served Claude
    /// Code runtime, whose `Task` is an ordinary call the policy need not name, and a host
    /// that embeds the runtime. The spawn is judged like any call and held on the return
    /// menu, which is a decision no unnamed agent reaches under kagent.
    #[tokio::test]
    async fn every_other_deployment_lets_the_wildcard_cover_a_spawn() {
        for adapter in [Some(appa_adapter_claude_code::adapter()), None] {
            let dir = tempfile::tempdir().expect("a temp dir is creatable");
            let (url, consults) = permissive_annotator().await;
            let runtime = opened(&dir, &url, adapter).await;

            let held = call(&runtime, UNNAMED, true).await;
            let HookDecision::DenyCall { offers, .. } = &held else {
                panic!("a covered spawn is held on the return menu, got {held:?}");
            };
            assert!(!offers.is_empty(), "the wildcard covered the spawn: {held:?}");
            assert_eq!(
                *consults.lock().expect("the counter reads"),
                1,
                "the wildcard annotated the spawn as it annotates any call"
            );
        }
    }
}
