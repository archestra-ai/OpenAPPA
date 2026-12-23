//! What the runtime did, as opposed to what the engine decided.
//!
//! The engine's facts are the trajectory: they are validated, replayable, and persisted by
//! `appa-eventlog`. They say nothing about the machinery around them — which hook the harness
//! actually sent, how long an authority took to answer, whether a consult timed out, when the
//! deployment reloaded, that a store read failed. When someone reports that APPA is in the way,
//! that machinery is usually the answer, and none of it is in the log.
//!
//! So the runtime keeps its own account of it, and keeps it *here*: in this process, bounded,
//! and gone on restart. Nothing in this module is persisted and nothing in it is authoritative —
//! it is a diagnostic, never an input to a decision. `record` is infallible for the same reason:
//! it cannot fail a decision the engine has already made.
//!
//! ## Why bounded, and bounded four ways
//!
//! A long-lived runtime serves many trajectories and an unbounded account of them is a leak.
//! One byte budget is the real bound; the three counts stop any single trajectory from
//! crowding out the rest, which a byte budget alone does not do.
//!
//! Three of the four bounds drop entries from a list that stays: each counts what it dropped
//! and keeps the highest dropped sequence, so a reader is told where the hole is rather than
//! quietly handed a partial history. `MAX_ROOTS` is the exception. It evicts the coldest
//! trajectory whole, counters and all, and a trajectory that records again afterwards starts
//! a fresh account reporting no drops. What survives is the sequence: it is one counter for
//! the whole process, so the account of a trajectory that lost its early entries begins at a
//! sequence far above zero. That is the signal a reader gets, and it is weaker than the one
//! the other three bounds give. Keeping a per-root tombstone instead would need a bound of
//! its own, which is more machinery than a diagnostic buffer earns.

use std::collections::BTreeMap;
#[cfg(feature = "daemon")]
use std::time::SystemTime;

use appa_engine::value::DispatchId;
use appa_runtime_api::TrajectoryId;
use serde::Serialize;

/// The whole account this runtime keeps of itself. Every list is bounded; see the module
/// documentation for why there are four bounds rather than one.
const MAX_TOTAL_BYTES: usize = 64 * 1024 * 1024;
/// Entries kept for one trajectory, and for the deployment-wide list.
const MAX_ENTRIES_PER_LIST: usize = 5_000;
/// Trajectories kept at once. The coldest is evicted whole.
const MAX_ROOTS: usize = 32;
/// A tool name reaches this from an untrusted hook body, so it is clamped at admission: a
/// count cap bounds records, not memory.
const MAX_NAME_BYTES: usize = 256;
/// Offer ids on one hook decision, likewise clamped.
const MAX_OFFERS: usize = 32;
/// What a clamped name ends with, so a reader can tell a long name from a truncated one.
const ELISION: &str = "…";

/// One thing the runtime did.
///
/// Every variant is a closed shape. Nothing here holds a free-form message: a report built
/// from these events is sent off the machine, and prose is how names, paths and addresses
/// escape a projection that has otherwise classified every field.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum RuntimeEvent {
    /// A hook arrived and was answered.
    Hook {
        event: HookKind,
        #[serde(skip_serializing_if = "Option::is_none")]
        tool: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        dispatch: Option<DispatchId>,
        outcome: HookOutcome,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        offers: Vec<String>,
    },
    /// The runtime consulted something outside itself and waited for it.
    External {
        role: ExternalRole,
        name: String,
        outcome: ExternalOutcome,
        duration_ms: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        offer: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        dispatch: Option<DispatchId>,
    },
    /// A control tool ran: a remedy, or a report.
    Control {
        call: ControlCall,
        outcome: ControlOutcome,
        duration_ms: u64,
    },
    /// A policy was published as the head of a deployment line, the revision every family of
    /// the line decides at from then on.
    PolicyPublished {
        deployment: String,
        revision: u64,
        policy_key: String,
    },
    /// A store operation failed. The class is closed and carries nothing of the failure; see
    /// [`appa_eventlog::StoreErrorClass`].
    StoreError {
        operation: StoreOperation,
        class: appa_eventlog::StoreErrorClass,
    },
    /// A call was blocked with no remedy, and why.
    NoRemedy(NoRemedy),
    /// A call was refused unchecked: a fact its check needs was not obtained.
    Unobtained {
        #[serde(flatten)]
        fact: Unobtained,
        retry: appa_runtime_api::RetryHint,
    },
}

/// The cause of a block no remedy lifts, as the check and the planner found it. The agent's
/// feedback never names it: a host or a policy author reads it. An `Includes` gap and a
/// narrowing's labels can name literal readers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NoRemedy {
    pub tool: String,
    pub gaps: Vec<appa_engine::check::Gap>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub narrowing: Option<appa_engine::check::Narrowing>,
    /// The built-in audience levels no membership source answers.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unanswerable: Vec<appa_engine::label::ChainAudience>,
}

/// The fact a check could not obtain, by the source that owed it. Names are the policy's own;
/// nothing here comes from the call, the external's answer, or the directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub(crate) enum Unobtained {
    Annotator {
        name: String,
        class: NoAnswerClass,
    },
    AudienceSource {
        name: String,
        class: NoAnswerClass,
    },
    /// The audience sources answered, but their answers cannot be used as evidence.
    AudienceEvidence,
    /// `class` is `None` where the sanitizer read a confined value: how it failed would carry
    /// a bit of that value.
    Sanitizer {
        name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        class: Option<NoAnswerClass>,
    },
    /// Other writers kept the session's record busy through every replay.
    SessionBusy,
}

impl Unobtained {
    /// What asking again can do.
    pub(crate) fn retry(&self) -> appa_runtime_api::RetryHint {
        use appa_runtime_api::RetryHint;
        match self {
            Unobtained::Annotator { class, .. }
            | Unobtained::AudienceSource { class, .. }
            | Unobtained::Sanitizer { class: Some(class), .. } => crate::engine::retry_hint(*class),
            Unobtained::Sanitizer { class: None, .. } | Unobtained::AudienceEvidence => RetryHint::AfterRepair,
            Unobtained::SessionBusy => RetryHint::Later,
        }
    }

    pub(crate) fn event(self) -> RuntimeEvent {
        RuntimeEvent::Unobtained {
            retry: self.retry(),
            fact: self,
        }
    }
}

/// Which hook arrived. One variant per `HookEvent`, plus the two answers that never become
/// an event at all: a body the codec could not read, and a hook this codec does not map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HookKind {
    SessionStart,
    Prompt,
    TurnEnd,
    ToolCall,
    SpawnResume,
    ToolResult,
    ChildStart,
    ChildEnd,
    ChildReturn,
    ChildDelivery,
    SpawnResult,
    /// The body did not parse.
    Unparsable,
    /// The codec answered "not mine". Neither an event nor a parse failure — and worth
    /// recording precisely because "the harness fired a hook and APPA did nothing" is a
    /// common shape of the confusion a report is about.
    Ignored,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HookOutcome {
    Allowed,
    Denied,
    PassControl,
    Acked,
    Refused,
    Blocked,
    Ignored,
    Malformed,
    Unreadable,
    Held,
    Deferred,
}

/// One per [`crate::consult::ConsultKind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalRole {
    Authority,
    Sanitizer,
    Annotator,
    AudienceSource,
    ContextProvider,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalOutcome {
    Answered,
    NoAnswer(NoAnswerClass),
}

/// Why an external did not answer, as a closed class.
///
/// Deliberately not [`crate::external::NoAnswerReason`] itself: that type carries
/// `MalformedAnswer(String)`, and the string is a fragment of what the external actually
/// said. A report built from these events leaves the machine, so the detail is dropped here
/// rather than filtered later. A status code is a scalar, not prose, and is worth keeping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoAnswerClass {
    Unregistered,
    NoPrincipal,
    PrincipalCredentialMissing,
    Unreachable,
    #[cfg(feature = "daemon")]
    Dismissed,
    NonSuccess {
        status: u16,
    },
    Refused {
        retry: appa_runtime_api::RetryHint,
    },
    Timeout,
    /// The budget ran out while the consult waited for a concurrency slot: the external was
    /// never asked.
    Saturated,
    Transport,
    Malformed,
    Oversized,
    UnsupportedVersion,
    ModuleError,
    ModulePanicked,
}

/// The class as `NoAnswerReason::diagnostic` spells it, without the external's own words.
impl std::fmt::Display for NoAnswerClass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NoAnswerClass::NonSuccess { status } => write!(f, "non_success status={status}"),
            NoAnswerClass::Refused { retry } => {
                let retry = match retry {
                    appa_runtime_api::RetryHint::Revise => "revise",
                    appa_runtime_api::RetryHint::Later => "later",
                    appa_runtime_api::RetryHint::AfterRepair => "after_repair",
                };
                write!(f, "refused retry={retry}")
            }
            NoAnswerClass::Unregistered => f.write_str("unregistered"),
            NoAnswerClass::NoPrincipal => f.write_str("no_principal"),
            NoAnswerClass::PrincipalCredentialMissing => f.write_str("principal_credential_missing"),
            NoAnswerClass::Unreachable => f.write_str("unreachable"),
            #[cfg(feature = "daemon")]
            NoAnswerClass::Dismissed => f.write_str("dismissed"),
            NoAnswerClass::Timeout => f.write_str("timeout"),
            NoAnswerClass::Saturated => f.write_str("saturated"),
            NoAnswerClass::Transport => f.write_str("transport"),
            NoAnswerClass::Malformed => f.write_str("malformed"),
            NoAnswerClass::Oversized => f.write_str("oversized"),
            NoAnswerClass::UnsupportedVersion => f.write_str("unsupported_version"),
            NoAnswerClass::ModuleError => f.write_str("module_error"),
            NoAnswerClass::ModulePanicked => f.write_str("module_panicked"),
        }
    }
}

impl NoAnswerClass {
    /// Whether asking again later may get an answer: the external was unreachable, timed
    /// out, or failed in transport, or its HTTP status was 429 or 5xx, or it returned a typed
    /// `later` refusal. A command's exit code also arrives as `NonSuccess`; on Unix it is at
    /// most 255, so it never reads as transient.
    pub fn is_transient(&self) -> bool {
        match self {
            NoAnswerClass::Unreachable
            | NoAnswerClass::Timeout
            | NoAnswerClass::Saturated
            | NoAnswerClass::Transport => true,
            NoAnswerClass::NonSuccess { status } => matches!(status, 429 | 500..=599),
            NoAnswerClass::Refused { retry } => *retry == appa_runtime_api::RetryHint::Later,
            NoAnswerClass::Unregistered
            | NoAnswerClass::NoPrincipal
            | NoAnswerClass::PrincipalCredentialMissing
            | NoAnswerClass::Malformed
            | NoAnswerClass::Oversized
            | NoAnswerClass::UnsupportedVersion
            | NoAnswerClass::ModuleError
            | NoAnswerClass::ModulePanicked => false,
            #[cfg(feature = "daemon")]
            NoAnswerClass::Dismissed => false,
        }
    }
}

impl From<&crate::external::NoAnswerReason> for NoAnswerClass {
    fn from(reason: &crate::external::NoAnswerReason) -> Self {
        use crate::external::NoAnswerReason as Reason;
        match reason {
            Reason::Unregistered => NoAnswerClass::Unregistered,
            Reason::NoPrincipal => NoAnswerClass::NoPrincipal,
            Reason::PrincipalCredentialMissing { .. } => NoAnswerClass::PrincipalCredentialMissing,
            Reason::Unreachable => NoAnswerClass::Unreachable,
            #[cfg(feature = "daemon")]
            Reason::Dismissed => NoAnswerClass::Dismissed,
            // The detail is what the command said on stderr, and it is not carried.
            Reason::NonSuccess { status, .. } => NoAnswerClass::NonSuccess { status: *status },
            // Validated argument names stay out of stored/exported event classes.
            Reason::Refused(refusal) => NoAnswerClass::Refused { retry: refusal.retry() },
            Reason::Timeout => NoAnswerClass::Timeout,
            Reason::Saturated => NoAnswerClass::Saturated,
            Reason::Transport => NoAnswerClass::Transport,
            // The detail is what the external said, and it is not carried.
            Reason::Malformed | Reason::MalformedAnswer(_) => NoAnswerClass::Malformed,
            Reason::Oversized => NoAnswerClass::Oversized,
            Reason::UnsupportedVersion => NoAnswerClass::UnsupportedVersion,
            Reason::ModuleError => NoAnswerClass::ModuleError,
            Reason::ModulePanicked => NoAnswerClass::ModulePanicked,
        }
    }
}

impl From<&crate::external::ConsultOutcome> for ExternalOutcome {
    fn from(outcome: &crate::external::ConsultOutcome) -> Self {
        match outcome {
            crate::external::ConsultOutcome::Answer(_) => ExternalOutcome::Answered,
            crate::external::ConsultOutcome::NoAnswer(reason) => ExternalOutcome::NoAnswer(reason.into()),
        }
    }
}

impl From<crate::consult::ConsultKind> for ExternalRole {
    fn from(kind: crate::consult::ConsultKind) -> Self {
        match kind {
            crate::consult::ConsultKind::Authority => ExternalRole::Authority,
            crate::consult::ConsultKind::Sanitizer => ExternalRole::Sanitizer,
            crate::consult::ConsultKind::Annotation => ExternalRole::Annotator,
            crate::consult::ConsultKind::AudienceSource => ExternalRole::AudienceSource,
            crate::consult::ConsultKind::Context => ExternalRole::ContextProvider,
        }
    }
}

/// Which control tool ran, with what identifies its act: a remedy carries the offer it
/// executes and the dispatch it opened, where it opened one. Tagged by tool rather than
/// flattened, so a second control tool's own identifiers are a variant and not another
/// optional string on this one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "tool", rename_all = "snake_case")]
pub(crate) enum ControlCall {
    Remedy {
        offer: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        dispatch: Option<DispatchId>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ControlOutcome {
    /// The remedy ran and the call may proceed.
    Executed,
    /// An authority said no, or none answered. Both leave the agent blocked, and which of
    /// the two it was is the first thing a report about a stuck agent needs.
    Declined,
    NoAnswer,
    /// The offer did not stand: unknown, unpursued, cross-turn, or terminal.
    Refused,
}

impl From<&crate::api::RemedyOutcome> for ControlOutcome {
    fn from(outcome: &crate::api::RemedyOutcome) -> Self {
        use crate::api::RemedyOutcome;
        match outcome {
            // The feedback and the released call are the outcome's own payload and stay out
            // of the entry: a report carries the shape of what happened, never its prose.
            RemedyOutcome::Authorized { .. } | RemedyOutcome::Returned { .. } => ControlOutcome::Executed,
            RemedyOutcome::Declined { .. } => ControlOutcome::Declined,
            RemedyOutcome::NoAnswer { .. } => ControlOutcome::NoAnswer,
            RemedyOutcome::Refused { .. } => ControlOutcome::Refused,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StoreOperation {
    Open,
    Read,
    Append,
}

/// One entry as it is kept and reported.
///
/// Ordering is `seq`, the runtime's own counter, never `at`: two entries a millisecond
/// apart must still be comparable, and a clock that steps backwards must not reorder them.
/// `at` is for a reader to look at, and nothing more.
#[derive(Debug, Clone)]
pub(crate) struct RecordedEvent {
    pub(crate) seq: u64,
    #[cfg(feature = "daemon")]
    pub(crate) at: SystemTime,
    pub(crate) event: RuntimeEvent,
}

impl RecordedEvent {
    /// What this entry costs the budget. An estimate, not a measurement: it exists to bound
    /// memory, and the two fields that an untrusted caller can grow are clamped before they
    /// ever reach here.
    fn retained_bytes(&self) -> usize {
        const FIXED: usize = std::mem::size_of::<RecordedEvent>();
        FIXED
            + match &self.event {
                RuntimeEvent::Hook { tool, offers, .. } => {
                    tool.as_ref().map_or(0, String::len) + offers.iter().map(String::len).sum::<usize>()
                }
                RuntimeEvent::External { name, offer, .. } => name.len() + offer.as_ref().map_or(0, String::len),
                RuntimeEvent::Control { call, .. } => match call {
                    ControlCall::Remedy { offer, .. } => offer.len(),
                },
                RuntimeEvent::PolicyPublished {
                    deployment, policy_key, ..
                } => deployment.len() + policy_key.len(),
                RuntimeEvent::StoreError { .. } => 0,
                // Its readers come from the call's arguments: measured, not counted.
                RuntimeEvent::NoRemedy(cause) => serde_json::to_vec(cause).map_or(0, |bytes| bytes.len()),
                RuntimeEvent::Unobtained { fact, .. } => match fact {
                    Unobtained::Annotator { name, .. }
                    | Unobtained::AudienceSource { name, .. }
                    | Unobtained::Sanitizer { name, .. } => name.len(),
                    Unobtained::AudienceEvidence | Unobtained::SessionBusy => 0,
                },
            }
    }
}

/// One trajectory's entries, with what the bounds took from them.
#[derive(Debug, Default)]
struct RootEvents {
    entries: std::collections::VecDeque<RecordedEvent>,
    dropped: u64,
    dropped_through_seq: Option<u64>,
    bytes: usize,
}

impl RootEvents {
    fn push(&mut self, entry: RecordedEvent) {
        self.bytes += entry.retained_bytes();
        self.entries.push_back(entry);
        while self.entries.len() > MAX_ENTRIES_PER_LIST {
            self.drop_oldest();
        }
    }

    fn drop_oldest(&mut self) -> bool {
        match self.entries.pop_front() {
            Some(entry) => {
                self.bytes = self.bytes.saturating_sub(entry.retained_bytes());
                self.dropped += 1;
                self.dropped_through_seq = Some(entry.seq);
                true
            }
            None => false,
        }
    }

    /// The newest sequence this list holds, for choosing which trajectory is coldest.
    fn newest_seq(&self) -> Option<u64> {
        self.entries.back().map(|entry| entry.seq)
    }
}

/// The runtime's account of itself: one list per trajectory plus one for everything that
/// belongs to no trajectory — reloads, store failures, hooks refused before an actor exists.
#[derive(Debug, Default)]
pub(crate) struct EventLog {
    /// Keyed by the trajectory's spelling: `TrajectoryId` is a public wire type and this is
    /// not a reason to widen its derives.
    roots: BTreeMap<String, RootEvents>,
    deployment: RootEvents,
    /// Allocated under the same lock as the insert. An atomic outside the lock would let a
    /// later sequence land first, and eviction order would then disagree with sequence order.
    next_seq: u64,
}

impl EventLog {
    pub(crate) fn record(&mut self, root: Option<&TrajectoryId>, event: RuntimeEvent) {
        let seq = self.next_seq;
        self.next_seq += 1;
        let entry = RecordedEvent {
            seq,
            #[cfg(feature = "daemon")]
            at: SystemTime::now(),
            event: clamp(event),
        };
        match root {
            Some(root) => match self.roots.get_mut(&root.0) {
                Some(events) => events.push(entry),
                None => {
                    self.roots.entry(root.0.clone()).or_default().push(entry);
                    self.evict_coldest_roots();
                }
            },
            None => self.deployment.push(entry),
        }
        self.enforce_byte_budget();
    }

    /// The causes of `root`'s blocks with no remedy that the bounded account still holds,
    /// oldest first.
    pub(crate) fn no_remedy_causes(&self, root: &TrajectoryId) -> Vec<NoRemedy> {
        self.roots.get(&root.0).map_or_else(Vec::new, |events| {
            events
                .entries
                .iter()
                .filter_map(|entry| match &entry.event {
                    RuntimeEvent::NoRemedy(cause) => Some(cause.clone()),
                    _ => None,
                })
                .collect()
        })
    }

    fn evict_coldest_roots(&mut self) {
        while self.roots.len() > MAX_ROOTS {
            let coldest = self
                .roots
                .iter()
                .min_by_key(|(_, events)| events.newest_seq().unwrap_or(0))
                .map(|(root, _)| root.clone());
            match coldest {
                Some(root) => {
                    self.roots.remove(&root);
                }
                None => break,
            }
        }
    }

    fn bytes(&self) -> usize {
        self.deployment.bytes + self.roots.values().map(|events| events.bytes).sum::<usize>()
    }

    /// Drop the oldest entry anywhere until the whole account is under budget. A pass that
    /// finds no entry to drop stops, so this terminates. A list that empties stays, carrying
    /// its drop count, until it is the coldest root.
    fn enforce_byte_budget(&mut self) {
        while self.bytes() > MAX_TOTAL_BYTES {
            let oldest_root = self
                .roots
                .iter()
                .filter_map(|(root, events)| events.entries.front().map(|entry| (entry.seq, root.clone())))
                .min_by_key(|(seq, _)| *seq);
            let oldest_deployment = self.deployment.entries.front().map(|entry| entry.seq);
            let dropped = match (oldest_root, oldest_deployment) {
                (Some((root_seq, root)), Some(deployment_seq)) if root_seq < deployment_seq => {
                    self.roots.get_mut(&root).is_some_and(RootEvents::drop_oldest)
                }
                (Some(_), Some(_)) | (None, Some(_)) => self.deployment.drop_oldest(),
                (Some((_, root)), None) => self.roots.get_mut(&root).is_some_and(RootEvents::drop_oldest),
                (None, None) => false,
            };
            if !dropped {
                break;
            }
        }
    }
}

/// What a reader gets: one trajectory's entries, the deployment-wide ones that fall in the
/// same span, and what the bounds took from each.
///
/// The two lists are reported separately because their truncation is separate: a reader must
/// be able to tell "this trajectory's early hooks were evicted" from "a reload was evicted".
#[cfg(feature = "daemon")]
#[derive(Debug, Default)]
pub(crate) struct Events {
    pub(crate) entries: Vec<RecordedEvent>,
    pub(crate) dropped: u64,
    pub(crate) dropped_through_seq: Option<u64>,
    pub(crate) deployment: Vec<RecordedEvent>,
    pub(crate) deployment_dropped: u64,
    pub(crate) deployment_dropped_through_seq: Option<u64>,
}

/// Which trajectory a caller who named none meant.
#[cfg(feature = "daemon")]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Recent {
    One {
        root: String,
        age: std::time::Duration,
    },
    /// More than one trajectory was active in the window. Guessing between them would put
    /// one session's diagnostic in another session's report.
    Ambiguous,
    None,
}

impl EventLog {
    /// One trajectory's account, plus every deployment-wide entry from that trajectory's
    /// first retained sequence *through the log's current position* — not through the
    /// trajectory's own last entry. A reload that lands after a trajectory's final hook is
    /// exactly the kind of thing its report needs to show.
    #[cfg(feature = "daemon")]
    pub(crate) fn events(&self, root: &TrajectoryId) -> Events {
        let Some(events) = self.roots.get(&root.0) else {
            return Events::default();
        };
        let from = events.entries.front().map_or(u64::MAX, |entry| entry.seq);
        let deployment: Vec<RecordedEvent> = self
            .deployment
            .entries
            .iter()
            .filter(|entry| entry.seq >= from)
            .cloned()
            .collect();
        Events {
            entries: events.entries.iter().cloned().collect(),
            dropped: events.dropped,
            dropped_through_seq: events.dropped_through_seq,
            deployment,
            deployment_dropped: self.deployment.dropped,
            deployment_dropped_through_seq: self.deployment.dropped_through_seq,
        }
    }

    /// The selected trajectory when it is inside the window, or the only trajectory inside
    /// the window when the caller named none. A selector narrows this same recent set; it
    /// cannot retrieve an older trajectory merely because the event log still holds it.
    #[cfg(feature = "daemon")]
    pub(crate) fn recent_root(&self, window: std::time::Duration, selected: Option<&TrajectoryId>) -> Recent {
        let now = SystemTime::now();
        let mut inside = self.roots.iter().filter_map(|(root, events)| {
            let last = events.entries.back()?;
            let age = now.duration_since(last.at).unwrap_or(std::time::Duration::ZERO);
            (age <= window && selected.is_none_or(|selected| selected.as_str() == root)).then(|| (root.clone(), age))
        });
        match (inside.next(), inside.next()) {
            (Some((root, age)), None) => Recent::One { root, age },
            (Some(_), Some(_)) => Recent::Ambiguous,
            (None, _) => Recent::None,
        }
    }
}

/// Clamp the two fields an untrusted hook body can grow. `/hook` accepts an unbounded body,
/// so without this a count cap bounds records rather than memory.
fn clamp(event: RuntimeEvent) -> RuntimeEvent {
    match event {
        RuntimeEvent::Hook {
            event: kind,
            tool,
            dispatch,
            outcome,
            mut offers,
        } => {
            offers.truncate(MAX_OFFERS);
            RuntimeEvent::Hook {
                event: kind,
                tool: tool.map(clamp_name),
                dispatch,
                outcome,
                offers,
            }
        }
        RuntimeEvent::External {
            role,
            name,
            outcome,
            duration_ms,
            offer,
            dispatch,
        } => RuntimeEvent::External {
            role,
            name: clamp_name(name),
            outcome,
            duration_ms,
            offer,
            dispatch,
        },
        other => other,
    }
}

fn clamp_name(name: String) -> String {
    if name.len() <= MAX_NAME_BYTES {
        return name;
    }
    let cut = name.floor_char_boundary(MAX_NAME_BYTES - ELISION.len());
    let mut clamped = name[..cut].to_string();
    clamped.push_str(ELISION);
    clamped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hook(tool: &str) -> RuntimeEvent {
        RuntimeEvent::Hook {
            event: HookKind::ToolCall,
            tool: Some(tool.to_string()),
            dispatch: None,
            outcome: HookOutcome::Allowed,
            offers: Vec::new(),
        }
    }

    fn root(name: &str) -> TrajectoryId {
        TrajectoryId(name.to_string())
    }

    /// The map's key for a trajectory, for the assertions that read the log directly.
    fn key(name: &str) -> String {
        name.to_string()
    }

    /// The whole point of allocating the sequence under the insert's lock.
    #[test]
    fn sequences_are_dense_and_ordered_across_lists() {
        let mut log = EventLog::default();
        for index in 0..10 {
            match index % 2 {
                0 => log.record(Some(&root("a")), hook("Read")),
                _ => log.record(None, hook("Read")),
            }
        }
        let mut seqs: Vec<u64> = log.roots[&key("a")]
            .entries
            .iter()
            .chain(log.deployment.entries.iter())
            .map(|entry| entry.seq)
            .collect();
        seqs.sort_unstable();
        assert_eq!(seqs, (0..10).collect::<Vec<_>>());
    }

    #[test]
    fn the_entry_cap_drops_oldest_and_says_how_far() {
        let mut log = EventLog::default();
        for _ in 0..(MAX_ENTRIES_PER_LIST + 1) {
            log.record(Some(&root("a")), hook("Read"));
        }
        let events = &log.roots[&key("a")];
        assert_eq!(events.entries.len(), MAX_ENTRIES_PER_LIST);
        assert_eq!(events.dropped, 1);
        assert_eq!(events.dropped_through_seq, Some(0));
        assert_eq!(events.entries.front().expect("the list is not empty").seq, 1);
    }

    #[test]
    fn the_root_cap_evicts_the_coldest_trajectory_whole() {
        let mut log = EventLog::default();
        for index in 0..=MAX_ROOTS {
            log.record(Some(&root(&format!("t{index}"))), hook("Read"));
        }
        assert_eq!(log.roots.len(), MAX_ROOTS);
        assert!(!log.roots.contains_key(&key("t0")), "the coldest root is gone");
        assert!(log.roots.contains_key(&format!("t{MAX_ROOTS}")));
    }

    #[cfg(feature = "daemon")]
    #[test]
    fn an_explicit_recent_root_resolves_ambiguity_without_reaching_outside_the_recent_set() {
        let mut log = EventLog::default();
        log.record(Some(&root("first")), hook("Read"));
        log.record(Some(&root("second")), hook("Read"));

        assert_eq!(log.recent_root(std::time::Duration::MAX, None), Recent::Ambiguous);
        assert!(matches!(
            log.recent_root(std::time::Duration::MAX, Some(&root("second"))),
            Recent::One { root, .. } if root == "second"
        ));
        log.roots
            .get_mut(&key("second"))
            .expect("the selected root exists")
            .entries
            .back_mut()
            .expect("the selected root has an event")
            .at = SystemTime::UNIX_EPOCH;
        assert_eq!(
            log.recent_root(std::time::Duration::from_secs(1), Some(&root("second"))),
            Recent::None,
            "naming a trajectory does not bypass the recency boundary"
        );
        assert_eq!(
            log.recent_root(std::time::Duration::MAX, Some(&root("missing"))),
            Recent::None,
            "naming a trajectory does not bypass the retained event boundary"
        );
    }

    /// A clock stepped back since the entry was stamped leaves it in the window, as recent
    /// as an entry can be.
    #[cfg(feature = "daemon")]
    #[test]
    fn an_entry_stamped_after_now_is_recent() {
        let mut log = EventLog::default();
        log.record(Some(&root("session")), hook("Read"));
        log.roots
            .get_mut(&key("session"))
            .expect("the root exists")
            .entries
            .back_mut()
            .expect("the root has an event")
            .at = SystemTime::now() + std::time::Duration::from_secs(3600);
        assert_eq!(
            log.recent_root(std::time::Duration::from_secs(1), None),
            Recent::One {
                root: "session".to_string(),
                age: std::time::Duration::ZERO,
            }
        );
    }

    #[cfg(feature = "daemon")]
    #[test]
    fn repeated_activity_in_one_family_is_not_ambiguous() {
        let mut log = EventLog::default();
        log.record(Some(&root("family")), hook("Read"));
        // Child events are filed under their family root before they reach this log.
        log.record(Some(&root("family")), hook("Bash"));

        assert!(matches!(
            log.recent_root(std::time::Duration::MAX, None),
            Recent::One { root, .. } if root == "family"
        ));
    }

    #[test]
    fn a_long_tool_name_is_clamped_at_admission() {
        let mut log = EventLog::default();
        log.record(Some(&root("a")), hook(&"x".repeat(300)));
        let RuntimeEvent::Hook { tool, .. } = &log.roots[&key("a")].entries[0].event else {
            panic!("a hook event was recorded");
        };
        let tool = tool.as_ref().expect("the hook named a tool");
        assert!(tool.len() <= MAX_NAME_BYTES);
        assert!(tool.ends_with(ELISION));
    }

    /// Clamping must not split a character, whatever the byte budget lands on.
    #[test]
    fn clamping_respects_character_boundaries() {
        let clamped = clamp_name("é".repeat(200));
        assert!(clamped.len() <= MAX_NAME_BYTES);
        assert!(clamped.ends_with(ELISION));
        assert!(clamped[..clamped.len() - ELISION.len()].chars().all(|c| c == 'é'));
    }

    #[test]
    fn offers_are_clamped_at_admission() {
        let mut log = EventLog::default();
        log.record(
            Some(&root("a")),
            RuntimeEvent::Hook {
                event: HookKind::ToolCall,
                tool: None,
                dispatch: None,
                outcome: HookOutcome::Denied,
                offers: (0..100).map(|index| index.to_string()).collect(),
            },
        );
        let RuntimeEvent::Hook { offers, .. } = &log.roots[&key("a")].entries[0].event else {
            panic!("a hook event was recorded");
        };
        assert_eq!(offers.len(), MAX_OFFERS);
    }

    /// An `Option` that is `None` and an empty `Vec` must not reach the wire: a reader of a
    /// report should see the fields an event actually carries.
    #[test]
    fn absent_fields_are_omitted_from_the_wire() {
        let rendered = serde_json::to_value(RuntimeEvent::Hook {
            event: HookKind::SessionStart,
            tool: None,
            dispatch: None,
            outcome: HookOutcome::Acked,
            offers: Vec::new(),
        })
        .expect("a runtime event serializes");
        let object = rendered.as_object().expect("an event renders as an object");
        let mut keys = object.keys().map(String::as_str).collect::<Vec<_>>();
        keys.sort_unstable();
        assert_eq!(keys, vec!["event", "kind", "outcome"]);
    }

    /// Nested enums keep their own casing unless each one says otherwise, and a report's
    /// reader should not have to know which of them were tagged.
    #[test]
    fn nested_enums_render_in_snake_case() {
        let rendered = serde_json::to_value(RuntimeEvent::External {
            role: ExternalRole::AudienceSource,
            name: "directory".to_string(),
            outcome: ExternalOutcome::NoAnswer(NoAnswerClass::Unreachable),
            duration_ms: 12,
            offer: None,
            dispatch: None,
        })
        .expect("a runtime event serializes");
        assert_eq!(rendered["kind"], "external");
        assert_eq!(rendered["role"], "audience_source");
        assert_eq!(rendered["outcome"]["no_answer"], "unreachable");
    }

    #[test]
    fn only_reachability_rate_limits_and_server_errors_are_transient() {
        let cases = [
            (NoAnswerClass::Unreachable, true),
            (NoAnswerClass::Timeout, true),
            (NoAnswerClass::Transport, true),
            (NoAnswerClass::NonSuccess { status: 429 }, true),
            (NoAnswerClass::NonSuccess { status: 500 }, true),
            (NoAnswerClass::NonSuccess { status: 503 }, true),
            (NoAnswerClass::NonSuccess { status: 599 }, true),
            (
                NoAnswerClass::Refused {
                    retry: appa_runtime_api::RetryHint::Later,
                },
                true,
            ),
            (
                NoAnswerClass::Refused {
                    retry: appa_runtime_api::RetryHint::Revise,
                },
                false,
            ),
            (
                NoAnswerClass::Refused {
                    retry: appa_runtime_api::RetryHint::AfterRepair,
                },
                false,
            ),
            (NoAnswerClass::NonSuccess { status: 1 }, false),
            (NoAnswerClass::NonSuccess { status: 255 }, false),
            (NoAnswerClass::NonSuccess { status: 400 }, false),
            (NoAnswerClass::NonSuccess { status: 428 }, false),
            (NoAnswerClass::NonSuccess { status: 430 }, false),
            (NoAnswerClass::NonSuccess { status: 499 }, false),
            (NoAnswerClass::NonSuccess { status: 600 }, false),
            (NoAnswerClass::Unregistered, false),
            (NoAnswerClass::Malformed, false),
            (NoAnswerClass::Oversized, false),
            (NoAnswerClass::UnsupportedVersion, false),
            (NoAnswerClass::ModuleError, false),
            (NoAnswerClass::ModulePanicked, false),
            #[cfg(feature = "daemon")]
            (NoAnswerClass::Dismissed, false),
        ];
        for (class, transient) in cases {
            assert_eq!(class.is_transient(), transient, "{class:?}");
        }
    }

    /// The byte budget, not the entry caps: filling with tiny events hits the per-list count
    /// cap long before 64 MiB, so this fills with the largest entry the clamps allow.
    #[test]
    fn the_byte_budget_evicts_across_both_lists_oldest_first() {
        fn fat() -> RuntimeEvent {
            RuntimeEvent::Hook {
                event: HookKind::ToolCall,
                tool: Some("x".repeat(MAX_NAME_BYTES)),
                dispatch: None,
                outcome: HookOutcome::Denied,
                offers: (0..MAX_OFFERS).map(|index| format!("{index:064}")).collect(),
            }
        }

        let mut log = EventLog::default();
        log.record(Some(&root("a")), fat());
        log.record(None, fat());
        // Spread across many roots, because one root is capped at MAX_ENTRIES_PER_LIST.
        let mut filled = 0;
        while log.bytes() < MAX_TOTAL_BYTES && filled < MAX_ROOTS * MAX_ENTRIES_PER_LIST {
            log.record(Some(&root(&format!("f{}", filled % (MAX_ROOTS - 2)))), fat());
            filled += 1;
        }
        assert!(log.bytes() <= MAX_TOTAL_BYTES, "the budget is enforced");
        assert!(
            log.roots.get(&key("a")).is_none_or(|events| events.entries.is_empty()),
            "the oldest entry went first"
        );
    }
}
