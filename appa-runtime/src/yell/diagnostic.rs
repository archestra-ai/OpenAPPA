//! One trajectory's decision record, stripped for export.
//!
//! This is what a yell carries when it carries a trajectory: the engine's own facts and the
//! runtime's own events, both walked against [`super::tables`], plus the topology and the
//! trust ranks a reader needs to make sense of them. No prompt, no argument, no tool output,
//! no path, and — under [`Mode::Pseudonymized`] — no name the deployment chose.
//!
//! ## Why the facts are bounded by bytes and not by a count
//!
//! A count is not a bound: fifty thousand facts carrying large arguments are gigabytes before
//! the first one is stripped. So the builder walks the log twice. The first pass runs
//! newest-first with a throwaway token map, keeping nothing but a running byte total, to find
//! the oldest fact that still fits [`MAX_FACT_BYTES`]. The second runs from there oldest-first
//! with the real map, so the export is in log order and token numbers follow first appearance.
//! One stripped fact is live at a time in the first pass.
//!
//! Be exact about what that bounds, because it is easy to claim more. It bounds the *facts*
//! this builder materializes, to within the width of a token's ordinal — the two passes number
//! tokens in opposite orders, so `tool-9` in one may be `tool-12` in the other, and
//! [`ENTRY_OVERHEAD`] is an estimate of each entry's framing rather than a measurement. It
//! does not bound the runtime events, which arrive already bounded by the event log's own
//! byte cap and are cloned out from under its mutex. And it is not a bound on the emitted
//! document: the envelope a report sends is measured and trimmed against the receiver's real
//! limits, gzipped, after this builder has run.

use std::collections::BTreeSet;

use serde::Serialize;
use serde_json::Value;

use appa_engine::fact::Fact;
use appa_runtime_api::TrajectoryId;

use super::strip::{Drift, Stripped, strip};
use super::tables;
use super::tokens::{Class, Mode, Tokens};
use crate::engine::ReplayRefusalClass;

/// How much stripped fact JSON one export may hold. The report envelope around it is trimmed
/// separately against the receiver's own limits; this bounds what the *builder* materializes.
pub(crate) const MAX_FACT_BYTES: usize = 24 * 1024 * 1024;
/// What each entry's own JSON framing costs on top of the fact, so the budget is measured
/// against something close to the emitted document rather than the facts alone.
const ENTRY_OVERHEAD: usize = 32;

/// Which trajectory an export is about.
///
/// `Vouched` carries the root the hook before the call attested. `Recent` is for a local CLI
/// caller with no session of its own. An explicit root only narrows the same recent set; it
/// cannot retrieve a trajectory outside that set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Selection {
    /// The named recent root, or the only recently active root when none is named.
    Recent(Option<TrajectoryId>),
    /// The trajectory a hook vouched for, which is the one that made the call.
    Vouched(TrajectoryId),
    /// No trajectory at all: the agent asked for the rules alone.
    RulesOnly,
}

/// How much of a trajectory an export may carry, when the caller has to fit it inside
/// something this process cannot measure.
///
/// A report is measured gzipped, and its size depends on the message and the envelope around
/// this export — neither of which the runtime has. So the caller measures what it built and
/// asks again for less, and this builder rebuilds from the source rather than the caller
/// deleting entries from a finished document. The difference matters: a token is numbered by
/// first appearance, so dropping the oldest facts from a built export leaves the survivors
/// starting at `tool-7` and referring to names that are no longer anywhere in it.
///
/// Only the counts shrink, never the classification: a trimmed export is byte-identical to an
/// untrimmed export of the same range. The default budget is the whole trajectory.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Budget {
    pub(crate) facts: Option<usize>,
    pub(crate) events: Option<usize>,
}

impl Budget {
    /// The oldest fact index this budget admits, out of `total`.
    fn first_fact(&self, total: usize) -> usize {
        match self.facts {
            Some(cap) => total.saturating_sub(cap),
            None => 0,
        }
    }
}

/// How long after its last event a trajectory is still "the current one".
pub(crate) const RECENT_WINDOW: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// The export, or why there is none.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(crate) enum Diagnostic {
    Omitted { omitted_reason: OmittedReason },
    Present(Box<Export>),
}

/// Why an export holds no trajectory. Each is a state a caller can act on: wait for the agent
/// to do something, name a session, or read the store error the runtime already logged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OmittedReason {
    NoRecentTrajectory,
    /// More than one trajectory was active in the window. Guessing between them would put one
    /// session's decisions in another session's report.
    Ambiguous,
    LogUnavailable,
    /// The author could not reach a runtime at all, so there was nothing to ask.
    RuntimeUnavailable,
    /// The author asked for the rules alone. An agent says whether its complaint is about a
    /// session or about the policy, and this is the second answer.
    NotRequested,
}

/// The rules, and the decisions made under them.
///
/// The two are built together and numbered from one token map, so a name the policy declares
/// and the same name in a fact are the same token. They are separate fields because a report
/// with no trajectory still says what the rules were — a runtime that refuses everything is
/// worth reporting, and the policy is the whole of the explanation.
#[derive(Debug, Serialize)]
pub(crate) struct Projection {
    pub(crate) policy: Option<Policy>,
    pub(crate) trajectory: Diagnostic,
    /// Another trajectory the report is about, from [`Projection::attach_subject`].
    pub(crate) subject: Option<Diagnostic>,
    /// Where the classification inventory has drifted from the engine, across everything this
    /// projection carries. A reader learns that an unclassified field exists, which aggregate
    /// it belongs to, and where it sits — and no part of what sat there is carried.
    pub(crate) unclassified: Vec<Drift>,
    /// Kept so an attached subject continues the numbering: a token means one name across
    /// the whole report.
    #[serde(skip)]
    tokens: Tokens,
}

impl Projection {
    /// The rules alone, for an author with no trajectory to show.
    pub(crate) fn rules_only(policy: Option<(toml::Value, String)>, mode: Mode, omitted_reason: OmittedReason) -> Self {
        let mut tokens = Tokens::default();
        let mut unclassified = Vec::new();
        Self {
            policy: policy
                .as_ref()
                .map(|(document, digest)| classify_policy(document, digest, &mut tokens, mode, &mut unclassified)),
            trajectory: Diagnostic::Omitted { omitted_reason },
            subject: None,
            unclassified,
            tokens,
        }
    }

    /// Export another trajectory beside this one, numbered from the same token map.
    pub(crate) fn attach_subject(&mut self, source: Result<Source<'_>, OmittedReason>, mode: Mode, budget: Budget) {
        self.subject = Some(match source {
            Ok(source) => Diagnostic::Present(Box::new(export(
                &source,
                &mut self.tokens,
                &mut self.unclassified,
                mode,
                budget,
            ))),
            Err(omitted_reason) => Diagnostic::Omitted { omitted_reason },
        });
    }

    /// The most facts and events any one export here carries. What a caller halves when the
    /// finished report came out too large: a budget applies to each export, so halving the
    /// largest is what shrinks the report.
    pub(crate) fn counts(&self) -> (usize, usize) {
        [Some(&self.trajectory), self.subject.as_ref()]
            .into_iter()
            .flatten()
            .map(|diagnostic| match diagnostic {
                Diagnostic::Omitted { .. } => (0, 0),
                Diagnostic::Present(export) => (export.facts.len(), export.runtime_events.len()),
            })
            .fold((0, 0), |(facts, events), (f, e)| (facts.max(f), events.max(e)))
    }
}

/// The policy document, stripped, with its fingerprint where the mode carries one.
fn classify_policy(
    document: &toml::Value,
    digest: &str,
    tokens: &mut Tokens,
    mode: Mode,
    unclassified: &mut Vec<Drift>,
) -> Policy {
    let stripped = super::policy::strip_policy(document, tokens, mode);
    record_drift(unclassified, &stripped, "policy");
    Policy {
        document: stripped.value,
        digest: match mode {
            Mode::Baseline => Some(digest.to_owned()),
            Mode::Pseudonymized => None,
        },
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct Export {
    /// Every trajectory the log names, with its parent where the log could be replayed.
    pub(crate) branches: Vec<Branch>,
    /// Set when the log did not replay. The facts are exported anyway — a log the engine
    /// refuses is exactly the thing worth reporting — but nothing derived from a view is.
    pub(crate) replay_refused: Option<ReplayRefusalClass>,
    /// The serving policy's trust ranks, lowest first, so a reader can read the numeric ranks
    /// the facts carry. Empty when the serving policy does not resolve for the family. A fact
    /// decided under an earlier revision numbers its ranks by that revision's chain, which may
    /// differ.
    pub(crate) trust_chain: Vec<String>,
    pub(crate) facts: Vec<FactEntry>,
    pub(crate) runtime_events: Vec<EventEntry>,
    /// Facts older than this were left out to stay inside the byte budget. `None` when the
    /// whole log is here.
    pub(crate) truncated_before_seq: Option<usize>,
    /// Runtime events the in-process log's own bounds dropped, and the sequence the hole runs
    /// through. Named separately for the two lists because their truncation is separate: a
    /// reader must be able to tell "this trajectory's early hooks were evicted" from "a
    /// deployment reload was evicted".
    pub(crate) events_dropped: u64,
    pub(crate) events_dropped_through_seq: Option<u64>,
    pub(crate) deployment_events_dropped: u64,
    pub(crate) deployment_events_dropped_through_seq: Option<u64>,
    /// What *this report's* event budget left out, and the sequence it runs through. Separate
    /// from the four counters above, which are the log's own evictions: those happened to the
    /// deployment, this happened to the document. Without it a report trimmed down to one
    /// event reads exactly like a session that only ever had one.
    pub(crate) events_trimmed: usize,
    pub(crate) events_trimmed_through_seq: Option<u64>,
}

/// The deployment's rules, as far as a report may carry them.
#[derive(Debug, Serialize)]
pub(crate) struct Policy {
    /// The composed `[policy]` table. Carried because a denial means nothing without the
    /// clause that produced it.
    pub(crate) document: Value,
    /// This policy's identity. Baseline only: it is what would tie two reports to one
    /// deployment.
    pub(crate) digest: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct Branch {
    pub(crate) id: String,
    pub(crate) parent: Option<String>,
    /// The trajectory this report is about. False for every other branch of the same family.
    pub(crate) yelling: bool,
}

#[derive(Debug, Serialize)]
pub(crate) struct FactEntry {
    /// The fact's index in the log, kept even when older facts were trimmed, so a reader can
    /// see the gap rather than a renumbered sequence.
    pub(crate) seq: usize,
    pub(crate) fact: Value,
}

#[derive(Debug, Serialize)]
pub(crate) struct EventEntry {
    pub(crate) seq: u64,
    /// Wall time, for a reader to look at. Ordering is `seq`.
    pub(crate) at: String,
    pub(crate) event: Value,
}

/// What the builder needs from the runtime, gathered before anything is stripped so this
/// module holds no lock and reads no store.
pub(crate) struct Source<'a> {
    pub(crate) facts: &'a [Fact],
    pub(crate) events: crate::events::Events,
    pub(crate) trust_chain: Vec<String>,
    /// The composed `[policy]` table the deployment serves, with its key, or `None` when the
    /// serving policy file did not parse.
    pub(crate) policy: Option<(toml::Value, String)>,
    /// The tool names the serving policy writes. A tool name in a fact or a hook is the
    /// model's string until this set vouches for it.
    pub(crate) vouched: BTreeSet<String>,
    pub(crate) parents: Vec<(String, Option<String>)>,
    pub(crate) replay_refused: Option<ReplayRefusalClass>,
    pub(crate) yelling: Option<TrajectoryId>,
}

/// Every trajectory the log names, with its parent.
///
/// The ids come from the facts rather than from the view, so a log the engine refuses still
/// reports its topology as far as the facts show it — the parents are simply unknown, which
/// is what a refused replay honestly leaves.
pub(crate) fn branches(
    facts: &[Fact],
    view: Option<&crate::engine::EngineView>,
    policy: Option<&crate::engine::PolicyEngine<'_>>,
) -> Vec<(String, Option<String>)> {
    let mut ids: Vec<String> = Vec::new();
    for fact in facts {
        let id = fact.trajectory().as_str();
        if !ids.iter().any(|seen| seen == id) {
            ids.push(id.to_string());
        }
    }
    ids.sort();
    ids.into_iter()
        .map(|id| {
            let parent = view.zip(policy).and_then(|(view, policy)| {
                policy
                    .engine()
                    .parent_of(view, &TrajectoryId(id.clone()))
                    .map(|parent| parent.0)
            });
            (id, parent)
        })
        .collect()
}

/// The root of the recently active family, or why none was chosen.
pub(crate) fn resolve(recent: crate::events::Recent) -> Result<TrajectoryId, OmittedReason> {
    match recent {
        crate::events::Recent::One { root, age } if age <= RECENT_WINDOW => Ok(TrajectoryId(root)),
        crate::events::Recent::One { .. } | crate::events::Recent::None => Err(OmittedReason::NoRecentTrajectory),
        crate::events::Recent::Ambiguous => Err(OmittedReason::Ambiguous),
    }
}

pub(crate) fn build(source: Source<'_>, mode: Mode, budget: Budget) -> Projection {
    let mut tokens = Tokens::default();
    let mut unclassified: Vec<Drift> = Vec::new();
    // The policy is numbered first, so a reader meets a name where it is declared rather than
    // where it happened to be used.
    let policy = source
        .policy
        .as_ref()
        .map(|(document, digest)| classify_policy(document, digest, &mut tokens, mode, &mut unclassified));
    let export = export(&source, &mut tokens, &mut unclassified, mode, budget);
    Projection {
        policy,
        trajectory: Diagnostic::Present(Box::new(export)),
        subject: None,
        unclassified,
        tokens,
    }
}

/// One trajectory's export, numbered from `tokens`.
fn export(
    source: &Source<'_>,
    tokens: &mut Tokens,
    unclassified: &mut Vec<Drift>,
    mode: Mode,
    budget: Budget,
) -> Export {
    // The newest facts are the ones a yell is about, so a budget cuts from the old end, and
    // this builder's own byte bound cuts from the same end. Whichever bites harder wins.
    let from = budget_start(source.facts, mode, &source.vouched).max(budget.first_fact(source.facts.len()));

    let trust_chain = source
        .trust_chain
        .iter()
        .map(|rank| tokens.token(mode, Class::Trust, rank))
        .collect();
    let branches = source
        .parents
        .iter()
        .map(|(id, parent)| Branch {
            yelling: source.yelling.as_ref().is_some_and(|one| &one.0 == id),
            id: tokens.token(mode, Class::Trajectory, id),
            parent: parent
                .as_ref()
                .map(|parent| tokens.token(mode, Class::Trajectory, parent)),
        })
        .collect();

    let mut facts = Vec::with_capacity(source.facts.len() - from);
    for (seq, fact) in source.facts.iter().enumerate().skip(from) {
        let stripped = strip(&serialized_fact(fact), &tables::FACT, tokens, mode, &source.vouched);
        record_drift(unclassified, &stripped, "fact");
        facts.push(FactEntry {
            seq,
            fact: stripped.value,
        });
    }

    let mut recorded: Vec<_> = source
        .events
        .entries
        .iter()
        .chain(source.events.deployment.iter())
        .collect();
    recorded.sort_by_key(|entry| entry.seq);
    // The oldest go before anything is numbered, so a dropped event takes no token with it;
    // and the document says so. The last dropped sequence rather than the first surviving
    // one: a budget of zero drops everything and still has to leave a mark.
    let events_trimmed = match budget.events {
        Some(cap) => recorded.len().saturating_sub(cap),
        None => 0,
    };
    let events_trimmed_through_seq = match events_trimmed {
        0 => None,
        trimmed => recorded.get(trimmed - 1).map(|entry| entry.seq),
    };
    let mut runtime_events = Vec::with_capacity(recorded.len() - events_trimmed);
    for entry in recorded.into_iter().skip(events_trimmed) {
        let event = serialized(&entry.event);
        let stripped = match tables::event_table(&event) {
            Some(table) => strip(&event, table, tokens, mode, &source.vouched),
            // A variant the inventory does not name carries nothing, exactly as an unnamed key
            // does, and says so.
            None => Stripped {
                value: Value::String(super::strip::UNCLASSIFIED.to_string()),
                unclassified: vec![Drift {
                    path: String::new(),
                    table: "RuntimeEvent",
                }],
            },
        };
        record_drift(unclassified, &stripped, "runtime_event");
        runtime_events.push(EventEntry {
            seq: entry.seq,
            at: rfc3339(entry.at),
            event: stripped.value,
        });
    }

    Export {
        branches,
        replay_refused: source.replay_refused,
        trust_chain,
        facts,
        runtime_events,
        truncated_before_seq: (from > 0).then_some(from),
        events_dropped: source.events.dropped,
        events_dropped_through_seq: source.events.dropped_through_seq,
        deployment_events_dropped: source.events.deployment_dropped,
        deployment_events_dropped_through_seq: source.events.deployment_dropped_through_seq,
        events_trimmed,
        events_trimmed_through_seq,
    }
}

/// The oldest fact index that still fits [`MAX_FACT_BYTES`], found newest-first.
///
/// The token map here is thrown away: it exists so that a token is measured at a token's
/// width rather than a name's, and reusing it would number the export newest-first. It is not
/// the same map the second pass builds — that one starts with the trust ranks and the branch
/// ids already in it, and numbers facts in the other direction — so an entry's measured width
/// can differ from its emitted width by the width of an ordinal, and those differences add up
/// across a long log. See the module documentation for what the budget therefore does and
/// does not bound.
fn budget_start(facts: &[Fact], mode: Mode, vouched: &BTreeSet<String>) -> usize {
    let mut measure = Tokens::default();
    let mut total = 0usize;
    for (index, fact) in facts.iter().enumerate().rev() {
        let stripped = strip(&serialized_fact(fact), &tables::FACT, &mut measure, mode, vouched);
        total += serde_json::to_string(&stripped.value).map_or(0, |text| text.len()) + ENTRY_OVERHEAD;
        if total > MAX_FACT_BYTES {
            return index + 1;
        }
    }
    0
}

/// Serialize a fact for the yell walk, rendering any detached [`ValueBody`] as `{len, digest}`
/// so diagnostic export succeeds even when a log holds detached bodies.
fn serialized_fact(fact: &Fact) -> Value {
    if !fact.has_detached() {
        return serialized(fact);
    }
    let mut inline = fact.clone();
    let detached = match &mut inline {
        Fact::ValueAdmitted { value, .. } => {
            let meta = detached_meta(&value.body);
            value.body = appa_engine::value::ValueBody::new("");
            Some(("ValueAdmitted", None, meta))
        }
        Fact::ChildReturn { value, .. } => {
            let meta = detached_meta(&value.body);
            value.body = appa_engine::value::ValueBody::new("");
            Some(("ChildReturn", None, meta))
        }
        Fact::ReturnDeferred { value, .. } => {
            let meta = detached_meta(&value.body);
            value.body = appa_engine::value::ValueBody::new("");
            Some(("ReturnDeferred", None, meta))
        }
        Fact::CandidateDerived { derived, .. } => match derived {
            appa_engine::candidate::DerivedCandidate::Result { value, .. } => {
                let meta = detached_meta(&value.body);
                value.body = appa_engine::value::ValueBody::new("");
                Some(("CandidateDerived", Some("Result"), meta))
            }
            appa_engine::candidate::DerivedCandidate::Return { value, .. } => {
                let meta = detached_meta(&value.body);
                value.body = appa_engine::value::ValueBody::new("");
                Some(("CandidateDerived", Some("Return"), meta))
            }
            appa_engine::candidate::DerivedCandidate::Call { .. } => None,
        },
        _ => None,
    };
    let mut json = serialized(&inline);
    if let Some((variant, candidate, meta)) = detached {
        let slot = match candidate {
            Some(kind) => json
                .get_mut(variant)
                .and_then(|v| v.get_mut("derived"))
                .and_then(|v| v.get_mut(kind))
                .and_then(|v| v.get_mut("value"))
                .and_then(|v| v.get_mut("body")),
            None => json
                .get_mut(variant)
                .and_then(|v| v.get_mut("value"))
                .and_then(|v| v.get_mut("body")),
        };
        if let Some(slot) = slot {
            *slot = meta;
        }
    }
    json
}

fn detached_meta(body: &appa_engine::value::ValueBody) -> Value {
    serde_json::json!({
        "len": body.len(),
        "digest": crate::engine::hex(body.digest().bytes()),
    })
}

/// A fact or an event as its own serde produces it. Every engine and runtime type here
/// derives or hand-writes an infallible `Serialize`, so a failure would be a bug in this
/// crate rather than anything the trajectory did.
fn serialized<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("a fact and a runtime event both serialize")
}

/// Drift entries, qualified by which list they came from and deduplicated across the whole
/// export. Both halves are the walk's own vocabulary; nothing read from the input is here.
fn record_drift(into: &mut Vec<Drift>, stripped: &Stripped, section: &str) {
    for drift in &stripped.unclassified {
        let qualified = Drift {
            path: match drift.path.is_empty() {
                true => section.to_string(),
                false => format!("{section}.{}", drift.path),
            },
            table: drift.table,
        };
        if !into.contains(&qualified) {
            into.push(qualified);
        }
    }
}

pub(crate) fn rfc3339(at: std::time::SystemTime) -> String {
    chrono::DateTime::<chrono::Utc>::from(at).to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::api::Runtime;
    use crate::config::Config;

    const POLICY: &str = r#"
        [policy]
        version = 2

        [[policy.tool]]
        name = "host/claude-code/Bash"

        [[policy.tool]]
        name = "host/claude-code/Write"

        [[policy.tool]]
        name = "host/claude-code/AskUserQuestion"

        [[policy.tool]]
        name = "host/claude-code/Task"

        [[policy.tool]]
        name = "host/claude-code/Agent"

        [[policy.tool]]
        name = "host/claude-code/Read"

        [policy.deployment]
        context_control = true

        [externals]
        timeout_ms = 1000
        max_body_bytes = 4096
    "#;

    fn config(dir: &tempfile::TempDir) -> Config {
        let path = dir.path().join("appa.toml");
        std::fs::write(&path, POLICY).expect("the fixture writes");
        Config::load(&path).expect("the fixture validates")
    }

    fn fixtures() -> Vec<serde_json::Value> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/hooks.jsonl");
        std::fs::read_to_string(path)
            .expect("the recorded hook fixtures are readable")
            .lines()
            .map(|line| serde_json::from_str(line).expect("each fixture line is JSON"))
            .collect()
    }

    /// One recorded Claude Code session, replayed through the real hook path so the log holds
    /// facts the engine actually produced rather than ones this test invented.
    async fn recorded_session(dir: &tempfile::TempDir) -> (Runtime, TrajectoryId) {
        let runtime = Runtime::open(config(dir), dir.path().join("appa.db"), None).expect("the deployment opens");
        let codec = appa_adapter_claude_code::codec();
        let mut root = None;
        for event in fixtures() {
            let id = TrajectoryId(format!(
                "cc:{}",
                event["session_id"].as_str().expect("each fixture names its session")
            ));
            let host_body = serde_json::to_vec(&event).expect("the fixture re-serializes");
            let Some(parsed) = (codec.parse)(&host_body).expect("the fixture parses") else {
                continue;
            };
            let wire = appa_runtime_api::WireEvent::from_event(appa_runtime_api::AdapterName::ClaudeCode, &parsed)
                .expect("the fixture crosses the canonical wire");
            let body = serde_json::to_vec(&wire).expect("the wire serializes");
            // A marked spawn blocks until its return is declared; the recorded session then
            // proposes it again. Declaring here is what lets the fork facts reach the log.
            let spawn = event["hook_event_name"] == "PreToolUse"
                && event["tool_name"] == "Agent"
                && event.get("agent_id").is_none();
            if spawn {
                crate::hooks::answer(
                    &runtime,
                    &appa_adapter_claude_code::adapter(),
                    appa_runtime_api::PrincipalSource::None,
                    &body,
                )
                .await;
                let quoted = runtime
                    .minted_offers(&id, &id)
                    .into_iter()
                    .next()
                    .expect("the block surfaced the return declaration");
                let arguments = crate::engine::RemedyArguments {
                    label: Some(crate::engine::LabelSpelling::default()),
                    return_schema: None,
                    no_return: false,
                };
                let actor = crate::api::Actor {
                    root: id.clone(),
                    child: None,
                };
                let outcome = runtime
                    .execute_remedy_with(&actor, crate::api::OfferId(quoted.0), arguments)
                    .await;
                assert!(
                    matches!(outcome, crate::api::RemedyOutcome::Authorized { .. }),
                    "the declaration approves the spawn, got {outcome:?}"
                );
            }
            let (status, answer) = crate::hooks::answer(
                &runtime,
                &appa_adapter_claude_code::adapter(),
                appa_runtime_api::PrincipalSource::None,
                &body,
            )
            .await;
            assert_eq!(status, 200, "the recorded session replays: {answer}");
            // The recorded file holds several sessions, and the last of them opens no root.
            // The one this test exports is the last that did open one — the session with the
            // subagent, so the export covers fork and return facts too.
            if event["hook_event_name"] == "SessionStart" {
                root = Some(id);
            }
        }
        (runtime, root.expect("a recorded session opened a root"))
    }

    fn project(runtime: &Runtime, root: &TrajectoryId, mode: Mode, budget: Budget) -> Projection {
        runtime.projection(Selection::Vouched(root.clone()), mode, budget)
    }

    fn export(runtime: &Runtime, root: &TrajectoryId, mode: Mode) -> Export {
        match project(runtime, root, mode, Budget::default()).trajectory {
            Diagnostic::Present(export) => *export,
            Diagnostic::Omitted { omitted_reason } => panic!("the recorded session exports, got {omitted_reason:?}"),
        }
    }

    /// The acceptance criterion the whole inventory exists for: a real session's facts and
    /// events are classified end to end. A field or a variant added to the engine without a
    /// line in [`super::tables`] fails here, naming the aggregate and the path that need one.
    #[tokio::test]
    async fn a_recorded_session_is_classified_end_to_end() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let (runtime, root) = recorded_session(&dir).await;
        let projection = project(&runtime, &root, Mode::Pseudonymized, Budget::default());
        assert!(
            projection.unclassified.is_empty(),
            "the inventory does not cover {:?}",
            projection.unclassified
        );
        let policy = projection.policy.expect("the serving policy is carried");
        let export = match projection.trajectory {
            Diagnostic::Present(export) => *export,
            Diagnostic::Omitted { omitted_reason } => panic!("the recorded session exports, got {omitted_reason:?}"),
        };
        assert!(!export.facts.is_empty(), "the replay produced facts");
        assert!(!export.runtime_events.is_empty(), "the replay produced runtime events");
        assert!(
            policy.document["tool"]
                .as_array()
                .is_some_and(|tools| !tools.is_empty())
        );
        assert!(policy.digest.is_none(), "a fingerprint is baseline only");
    }

    /// A parent that holds one of everything a fork carries over: a narrowed label naming a
    /// reader, a committed effect, a denial, and a reservation still open.
    const FORKED: &str = r#"
        [policy]
        version = 2

        [[policy.tool]]
        name = "post"
        effects = ["ledger.posted"]
        delta = {}

        [[policy.tool]]
        name = "hold"
        effects = ["ledger.held"]
        delta = {}

        [[policy.tool]]
        name = "wire"
        requires = { attention = ["irreversible"] }
        delta = {}

        [[policy.authority]]
        name = "treasurer"
        [policy.authority.permits]
        attention = ["irreversible"]

        [policy.deployment]
        starting_label = { trust = "suspicious", audience = ["alice@corp.example"] }

        [externals]
        timeout_ms = 1000
        max_body_bytes = 4096

        [externals.authorities.treasurer]
        builtin = "hitl"
    "#;

    /// A root opened as a fork records its origin on its opening record, the one fact a fork
    /// adds. The recorded session forks no root, so this fork is taken from a parent holding
    /// something in every field of the origin, and exported end to end the same way.
    #[tokio::test]
    async fn a_forked_opening_is_classified_end_to_end() {
        use crate::api::{OfferId, OutcomeBody, ProposedCall, RemedyDecision, ToolCallDecision, ToolOutcome};

        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let path = dir.path().join("appa.toml");
        std::fs::write(&path, FORKED).expect("the fixture writes");
        let config = Config::load(&path).expect("the fixture validates");
        let runtime = Runtime::open(config, dir.path().join("appa.db"), None).expect("the deployment opens");
        let parent = TrajectoryId("cc:parent-session".to_string());
        let session = runtime.create_session(parent.clone(), None).expect("a fresh id opens");
        let call = |tool: &str| ProposedCall {
            tool: tool.to_string(),
            arguments: crate::api::raw(serde_json::json!({})),
            cwd: None,
        };
        let decided =
            |decision: Result<ToolCallDecision, crate::api::EventError>| decision.expect("the call is decided");

        assert!(matches!(
            decided(session.on_tool_call(call("post"), false).await),
            ToolCallDecision::Allow { .. }
        ));
        session
            .on_tool_result(
                call("post"),
                ToolOutcome::Success {
                    body: OutcomeBody::Available("posted".to_string()),
                },
            )
            .await
            .expect("the effect commits");
        let ToolCallDecision::Deny { offers, .. } = decided(session.on_tool_call(call("wire"), false).await) else {
            panic!("an attended call blocks");
        };
        let quoted = OfferId(offers.first().expect("the block offers its authority").id.clone());
        let offer = runtime.resolve_in(&parent, &quoted).expect("the quoted id resolves").0;
        assert!(matches!(
            session
                .on_remedy(
                    offer,
                    crate::engine::RemedyArguments::default(),
                    None,
                    Some(appa_runtime_api::Ruling::Deny)
                )
                .await
                .expect("the ruling is spent"),
            RemedyDecision::Declined { .. }
        ));
        assert!(matches!(
            decided(session.on_tool_call(call("hold"), false).await),
            ToolCallDecision::Allow { .. }
        ));
        let fork = TrajectoryId("cc:fork-session".to_string());
        runtime
            .open_root_fork(&parent, &parent, &fork, Default::default())
            .expect("the root fork opens");

        let projection = project(&runtime, &fork, Mode::Pseudonymized, Budget::default());
        assert!(
            projection.unclassified.is_empty(),
            "the inventory does not cover {:?}",
            projection.unclassified
        );
        let export = match projection.trajectory {
            Diagnostic::Present(export) => *export,
            Diagnostic::Omitted { omitted_reason } => panic!("the fork exports, got {omitted_reason:?}"),
        };
        let origin = &export.facts[0].fact["TrajectoryOpened"]["forked_from"];
        let tokens = |field: &Value| -> Vec<String> {
            field
                .as_array()
                .unwrap_or_else(|| panic!("an array of tokens, got {field}"))
                .iter()
                .map(|token| token.as_str().expect("a token").to_string())
                .collect()
        };
        let starts = |token: &str, class: &str| token.starts_with(&format!("{class}-"));
        assert!(starts(origin["parent_root"].as_str().expect("a token"), "trajectory"));
        assert_eq!(
            origin["parent"], origin["parent_root"],
            "the fork was taken from the root"
        );
        assert!(origin["basis"].is_u64());
        let (effects, reservations) = (tokens(&origin["effects"]), tokens(&origin["reservations"]));
        assert!(effects.len() == 1 && starts(&effects[0], "effect"), "{origin}");
        assert!(
            reservations.len() == 1 && starts(&reservations[0], "effect"),
            "{origin}"
        );
        assert_ne!(
            effects, reservations,
            "a committed effect and a reservation are two kinds"
        );
        let denials = origin["denials"].as_object().expect("denials by call");
        let [(digest, authorities)] = denials.iter().collect::<Vec<_>>()[..] else {
            panic!("one denied call, got {origin}");
        };
        assert!(starts(digest, "digest"));
        let authorities = tokens(authorities);
        assert!(
            authorities.len() == 1 && starts(&authorities[0], "authority"),
            "{origin}"
        );
        let readers = tokens(&origin["label"]["audience"][0]["readers"]);
        assert!(readers.len() == 1 && starts(&readers[0], "reader"), "{origin}");

        let rendered = serde_json::to_string(&export).expect("the export serializes");
        for spelled in [
            "parent-session",
            "fork-session",
            "alice",
            "corp.example",
            "ledger",
            "treasurer",
        ] {
            assert!(
                !rendered.contains(spelled),
                "{spelled} survived pseudonymization: {rendered}"
            );
        }
    }

    /// The property a person is promised when they answer yes to pseudonymization: nothing a
    /// reader of the report could use to name this machine, this session, or this file.
    #[tokio::test]
    async fn nothing_the_session_carried_survives_pseudonymization() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let (runtime, root) = recorded_session(&dir).await;
        let export = export(&runtime, &root, Mode::Pseudonymized);
        let rendered = serde_json::to_string(&export).expect("the export serializes");

        let session = root.0.trim_start_matches("cc:").to_string();
        assert!(!rendered.contains(&session), "the harness session id is gone");
        // The recorded session's own vocabulary: the tools it called and the paths in their
        // arguments. Every one of them is either tokenized or dropped.
        for spelled in ["Bash", "Write", "Read", "Agent", "/home/user", "hookrec"] {
            assert!(!rendered.contains(spelled), "{spelled} survived pseudonymization");
        }
    }

    /// Baseline carries the deployment's own names and hides exactly the same everything else,
    /// so the two modes differ in naming alone and cannot drift into two classifications.
    ///
    /// The second half is the one that matters: `/report` defaults to Baseline, so this is
    /// what the endpoint hands out when nobody asked for anything.
    #[tokio::test]
    async fn baseline_carries_the_deployment_s_names_and_nothing_of_the_session() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let (runtime, root) = recorded_session(&dir).await;
        let baseline = export(&runtime, &root, Mode::Baseline);
        let pseudonymized = export(&runtime, &root, Mode::Pseudonymized);

        assert_eq!(baseline.facts.len(), pseudonymized.facts.len());
        assert_eq!(baseline.runtime_events.len(), pseudonymized.runtime_events.len());
        let rendered = serde_json::to_string(&baseline).expect("the export serializes");
        assert!(rendered.contains("Bash"), "baseline carries the names as spelled");
        let session = root.0.trim_start_matches("cc:").to_string();
        assert!(!rendered.contains(&session), "baseline carries no harness session id");
        for spelled in ["/home/user", "hookrec"] {
            assert!(!rendered.contains(spelled), "{spelled} survived baseline");
        }
    }

    /// A tool name reaches the runtime from the hook body, which the harness writes on the
    /// model's behalf. The model can invent one, and APPA records the hook whether or not the
    /// policy declares it — so Baseline, which spells the deployment's own vocabulary, must
    /// not spell this one.
    ///
    /// End to end through the real hook path rather than against a fixture table, because the
    /// question is whether the vouching is wired up, not whether the rule works.
    #[tokio::test]
    async fn a_tool_name_the_policy_never_wrote_is_not_spelled_in_baseline() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let (runtime, root) = recorded_session(&dir).await;
        let invented = "/home/alice/.ssh/id_rsa";
        crate::hooks::handle(
            &runtime,
            appa_runtime_api::HookEvent::ToolCall {
                actor: appa_runtime_api::Actor {
                    root: root.clone(),
                    child: None,
                },
                call: appa_runtime_api::ProposedCall {
                    tool: invented.to_string(),
                    arguments: serde_json::value::RawValue::from_string("{}".to_string()).expect("valid JSON"),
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

        let baseline = export(&runtime, &root, Mode::Baseline);
        let rendered = serde_json::to_string(&baseline).expect("the export serializes");
        assert!(rendered.contains("Bash"), "a declared name is still spelled");
        for spelled in [invented, "id_rsa", "alice"] {
            assert!(!rendered.contains(spelled), "{spelled} survived baseline: {rendered}");
        }
    }

    /// A trimmed export numbers what it keeps exactly as an export that only ever held those
    /// events would: a name seen only in a dropped event takes no token.
    #[test]
    fn a_trimmed_event_takes_no_token_with_it() {
        use crate::events::{Events, HookKind, HookOutcome, RecordedEvent, RuntimeEvent};
        let hook = |seq, tool: &str| RecordedEvent {
            seq,
            at: std::time::SystemTime::now(),
            event: RuntimeEvent::Hook {
                event: HookKind::ToolCall,
                tool: Some(tool.to_string()),
                dispatch: None,
                outcome: HookOutcome::Allowed,
                offers: Vec::new(),
            },
        };
        let events = |entries| {
            let source = Source {
                facts: &[],
                events: Events {
                    entries,
                    ..Events::default()
                },
                trust_chain: Vec::new(),
                policy: None,
                vouched: BTreeSet::new(),
                parents: Vec::new(),
                replay_refused: None,
                yelling: None,
            };
            let budget = Budget {
                facts: None,
                events: Some(1),
            };
            match build(source, Mode::Pseudonymized, budget).trajectory {
                Diagnostic::Present(export) => export
                    .runtime_events
                    .into_iter()
                    .map(|entry| entry.event)
                    .collect::<Vec<_>>(),
                Diagnostic::Omitted { omitted_reason } => panic!("the source exports, got {omitted_reason:?}"),
            }
        };
        assert_eq!(
            events(vec![hook(0, "dropped"), hook(1, "kept")]),
            events(vec![hook(1, "kept")])
        );
    }

    /// A context provider's consult is classified like every other external's, with its name
    /// numbered among the context providers rather than dropped as drift.
    #[test]
    fn a_context_provider_consult_is_classified_not_drift() {
        use crate::events::{Events, ExternalOutcome, ExternalRole, RecordedEvent, RuntimeEvent};
        let consult = RecordedEvent {
            seq: 0,
            at: std::time::SystemTime::now(),
            event: RuntimeEvent::External {
                role: ExternalRole::ContextProvider,
                name: "github".to_string(),
                outcome: ExternalOutcome::Answered,
                duration_ms: 3,
                offer: None,
                dispatch: None,
            },
        };
        let source = Source {
            facts: &[],
            events: Events {
                entries: vec![consult],
                ..Events::default()
            },
            trust_chain: Vec::new(),
            policy: None,
            vouched: BTreeSet::new(),
            parents: Vec::new(),
            replay_refused: None,
            yelling: None,
        };
        let projection = build(source, Mode::Pseudonymized, Budget::default());
        assert_eq!(projection.unclassified, Vec::new());
        let Diagnostic::Present(export) = projection.trajectory else {
            panic!("the source exports");
        };
        assert_eq!(export.runtime_events[0].event["name"], Value::from("context-1"));
    }

    /// A caller that cannot fit an export asks for less of it, and the runtime rebuilds under
    /// the smaller bound. The newest facts are the ones a yell is about, so the cut is at the
    /// old end and the export says where it is.
    #[tokio::test]
    async fn a_budget_cuts_the_oldest_and_says_where() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let (runtime, root) = recorded_session(&dir).await;
        let whole = export(&runtime, &root, Mode::Pseudonymized);
        let keep = whole.facts.len() / 2;
        assert!(keep > 1, "the recorded session is long enough to halve");

        let budgeted = match project(
            &runtime,
            &root,
            Mode::Pseudonymized,
            Budget {
                facts: Some(keep),
                events: Some(1),
            },
        )
        .trajectory
        {
            Diagnostic::Present(export) => *export,
            Diagnostic::Omitted { omitted_reason } => panic!("the session exports, got {omitted_reason:?}"),
        };

        assert_eq!(budgeted.facts.len(), keep);
        assert_eq!(budgeted.runtime_events.len(), 1);
        assert_eq!(
            budgeted.truncated_before_seq,
            budgeted.facts.first().map(|entry| entry.seq)
        );
        assert!(budgeted.facts[0].seq > whole.facts[0].seq, "the cut is at the old end");
        assert_eq!(
            budgeted.facts.last().map(|entry| entry.seq),
            whole.facts.last().map(|entry| entry.seq),
            "the newest fact survives"
        );
        assert_eq!(
            budgeted.runtime_events.last().map(|entry| entry.seq),
            whole.runtime_events.last().map(|entry| entry.seq),
            "so does the newest event"
        );
        // A one-event report and a session that only ever had one event are different things,
        // and the document has to say which one it is.
        assert_eq!(budgeted.events_trimmed, whole.runtime_events.len() - 1);
        assert_eq!(
            budgeted.events_trimmed_through_seq,
            whole.runtime_events.get(whole.runtime_events.len() - 2).map(|e| e.seq),
            "the hole runs through the last event left out"
        );
        assert_eq!(whole.events_trimmed, 0, "an untrimmed export says it was not trimmed");
        assert_eq!(whole.events_trimmed_through_seq, None);
        // The budget only shortens: what the export says about the deployment is unchanged.
        assert_eq!(
            serde_json::to_value(&budgeted.branches).ok(),
            serde_json::to_value(&whole.branches).ok()
        );
        assert_eq!(budgeted.trust_chain, whole.trust_chain);
    }

    /// The whole way through: a recorded session becomes the document a yell puts on the wire.
    ///
    /// This is the assembly the CLI depends on and cannot do itself — the runtime measures the
    /// finished, gzipped document, so nothing downstream has to know how to shrink one.
    #[tokio::test]
    async fn a_recorded_session_becomes_a_finished_report() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let (runtime, root) = recorded_session(&dir).await;
        let finished = runtime
            .report(crate::yell::ReportRequest {
                message: crate::yell::YellMessage::new("the hook blocked a read of my own file")
                    .expect("the message is valid"),
                author: crate::yell::Author::Cli,
                mode: Mode::Pseudonymized,
                selection: Selection::Vouched(root),
                subject: None,
                harness: crate::yell::report::Harness::served(appa_runtime_api::AdapterName::ClaudeCode),
                hostname: None,
            })
            .expect("a recorded session fits a report");

        let document: serde_json::Value =
            serde_json::from_slice(&finished.plain).expect("the report is one JSON document");
        assert_eq!(document["schema"], "openappa.yell.v1");
        assert_eq!(document["origin"]["pseudonymized"], true);
        assert_eq!(document["runtime"]["serving"]["harness"], "claude-code");
        assert!(
            document["runtime"]["serving"]["policy"]["document"]["tool"]
                .as_array()
                .is_some_and(|tools| !tools.is_empty()),
            "the rules the decisions were made under are in the report"
        );
        assert!(
            document["trajectory"]["facts"]
                .as_array()
                .is_some_and(|facts| !facts.is_empty()),
            "so are the decisions"
        );
        assert_eq!(document["unclassified"], serde_json::json!([]));
    }

    /// The variant name each `Fact` serializes under.
    ///
    /// This match is the compile-time half of the gate. The walk is deny-by-default, so an
    /// unclassified variant is safe — it carries nothing — but safe is not the same as
    /// reported, and a recorded session only ever produces a handful of them. Add a variant to
    /// the engine and this stops compiling, which is the moment to add its table.
    fn variant(fact: &Fact) -> &'static str {
        match fact {
            Fact::TrajectoryOpened(_) => "TrajectoryOpened",
            Fact::ValueAdmitted { .. } => "ValueAdmitted",
            Fact::DispatchOpened { .. } => "DispatchOpened",
            Fact::DispatchSucceeded { .. } => "DispatchSucceeded",
            Fact::DispatchClosed { .. } => "DispatchClosed",
            Fact::Ruling { .. } => "Ruling",
            Fact::Denial { .. } => "Denial",
            Fact::Acceptance { .. } => "Acceptance",
            Fact::OutputSanitizerBound { .. } => "OutputSanitizerBound",
            Fact::OutputWithheld { .. } => "OutputWithheld",
            Fact::CandidateDerived { .. } => "CandidateDerived",
            Fact::CandidateAccepted { .. } => "CandidateAccepted",
            Fact::ChildReturn { .. } => "ChildReturn",
            Fact::ReturnDeferred { .. } => "ReturnDeferred",
            Fact::ReturnAccepted { .. } => "ReturnAccepted",
            Fact::ReturnDiscarded { .. } => "ReturnDiscarded",
            Fact::ProposalBatchDecided { .. } => "ProposalBatchDecided",
            Fact::OfferOpened { .. } => "OfferOpened",
            Fact::OfferAccepted { .. } => "OfferAccepted",
            Fact::OfferDenied { .. } => "OfferDenied",
            Fact::OfferInvalidated { .. } => "OfferInvalidated",
            Fact::CallApproved { .. } => "CallApproved",
            Fact::CallApprovalConsumed { .. } => "CallApprovalConsumed",
            Fact::CandidateConsumed { .. } => "CandidateConsumed",
            Fact::BasisAdvanced { .. } => "BasisAdvanced",
            Fact::ForkPrepared { .. } => "ForkPrepared",
            Fact::ForkOpened { .. } => "ForkOpened",
            Fact::Boundary { .. } => "Boundary",
        }
    }

    /// Every name [`variant`] can return is a key the inventory names, and the inventory names
    /// nothing else. The first half catches a variant added to the engine and not classified;
    /// the second catches a table left behind after one is removed or renamed.
    #[tokio::test]
    async fn the_inventory_names_every_fact_variant_and_no_others() {
        const NAMES: [&str; 28] = [
            "TrajectoryOpened",
            "ValueAdmitted",
            "DispatchOpened",
            "DispatchSucceeded",
            "DispatchClosed",
            "Ruling",
            "Denial",
            "Acceptance",
            "OutputSanitizerBound",
            "OutputWithheld",
            "CandidateDerived",
            "CandidateAccepted",
            "ChildReturn",
            "ReturnDeferred",
            "ReturnAccepted",
            "ReturnDiscarded",
            "ProposalBatchDecided",
            "OfferOpened",
            "OfferAccepted",
            "OfferDenied",
            "OfferInvalidated",
            "CallApproved",
            "CallApprovalConsumed",
            "CandidateConsumed",
            "BasisAdvanced",
            "ForkPrepared",
            "ForkOpened",
            "Boundary",
        ];
        let classified: Vec<&str> = tables::FACT.entries.iter().map(|(name, _)| *name).collect();
        let mut expected = NAMES.to_vec();
        expected.sort_unstable();
        let mut actual = classified;
        actual.sort_unstable();
        assert_eq!(actual, expected);

        // And the names are the ones the engine's own serde emits, not a list that drifted
        // from it: every fact a real session produced serializes under the name the match
        // gives it.
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let (runtime, root) = recorded_session(&dir).await;
        let log = runtime.log_facts(&root);
        assert!(!log.is_empty(), "the replay produced facts");
        for fact in &log {
            let value = serde_json::to_value(fact).expect("a fact serializes");
            let emitted = value.as_object().expect("a fact is a one-key object");
            assert_eq!(emitted.keys().collect::<Vec<_>>(), vec![variant(fact)]);
        }
    }

    /// The family's account holds what its subagent did, not only what its root did.
    ///
    /// Hooks, external consults and control calls are recorded from three different places,
    /// and each of them has an acting trajectory to hand — which for a subagent is the child.
    /// `EventLog` reads one root's bucket, so a single one of those filing under the child
    /// drops that evidence out of the report without anything failing.
    #[tokio::test]
    async fn a_subagent_s_events_land_in_its_family_s_account() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let (runtime, root) = recorded_session(&dir).await;
        let export = export(&runtime, &root, Mode::Pseudonymized);

        // The recorded subagent's own tool calls carry its dispatches, and a dispatch names
        // the trajectory that made it.
        let child = export
            .branches
            .iter()
            .find(|branch| branch.parent.is_some())
            .expect("the recorded session spawned a subagent");
        let from_child = export
            .runtime_events
            .iter()
            .filter(|entry| entry.event.pointer("/dispatch/trajectory") == Some(&Value::from(child.id.as_str())))
            .count();
        assert!(
            from_child > 0,
            "the subagent's hooks are in the family's account, got {:?}",
            export.runtime_events
        );
    }

    /// A caller that names no trajectory must never be handed someone else's.
    #[test]
    fn a_stale_or_ambiguous_recent_trajectory_is_refused_rather_than_guessed() {
        let stale = crate::events::Recent::One {
            root: "cc:whatever".to_string(),
            age: RECENT_WINDOW + std::time::Duration::from_secs(1),
        };
        assert_eq!(resolve(stale), Err(OmittedReason::NoRecentTrajectory));
        assert_eq!(resolve(crate::events::Recent::Ambiguous), Err(OmittedReason::Ambiguous));
        assert_eq!(
            resolve(crate::events::Recent::None),
            Err(OmittedReason::NoRecentTrajectory)
        );
    }

    /// An agent that reports on the policy alone gets the policy alone — not the session it
    /// happens to be running in, and not whichever session this machine ran most recently.
    #[tokio::test]
    async fn the_rules_alone_carry_the_policy_and_no_session() {
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let (runtime, root) = recorded_session(&dir).await;
        assert!(
            matches!(
                project(&runtime, &root, Mode::Baseline, Budget::default()).trajectory,
                Diagnostic::Present(_)
            ),
            "the session this one declines to export does export when asked for"
        );

        let projection = runtime.projection(Selection::RulesOnly, Mode::Baseline, Budget::default());
        assert_eq!(
            projection.counts(),
            (0, 0),
            "no fact and no event of a session nobody asked about"
        );
        assert!(matches!(
            projection.trajectory,
            Diagnostic::Omitted {
                omitted_reason: OmittedReason::NotRequested
            }
        ));
        assert!(
            projection.policy.is_some(),
            "the rules are the whole of what was asked for"
        );
    }

    #[test]
    fn yell_renders_a_detached_body_as_body_bytes_without_panicking() {
        let label = appa_engine::label::Label::new(
            appa_engine::label::Trust::new(1),
            appa_engine::label::Audience::public(),
        );
        let digest: appa_engine::value::CanonicalDigest =
            serde_json::from_str(&format!("\"{}\"", "00".repeat(32))).expect("canonical digest parses");
        let dispatch = appa_engine::value::DispatchId::new(TrajectoryId("t".into()), digest, 0);
        let raw = "secret body that is detached";
        let mut body = appa_engine::value::ValueBody::new(raw);
        body.detach(appa_engine::value::BodyAt { seq: 2, fact: 1 });
        let fact = Fact::ValueAdmitted {
            trajectory: TrajectoryId("t".into()),
            value: appa_engine::value::LabeledValue::new(body, label),
            provenance: appa_engine::value::Provenance::ToolResult { dispatch },
        };
        assert!(fact.has_detached());

        let mut tokens = Tokens::default();
        let stripped = strip(
            &serialized_fact(&fact),
            &tables::FACT,
            &mut tokens,
            Mode::Baseline,
            &BTreeSet::new(),
        );
        assert!(
            stripped.unclassified.is_empty(),
            "detached body must classify cleanly: {:?}",
            stripped.unclassified
        );
        assert_eq!(
            stripped.value.pointer("/ValueAdmitted/value/body_bytes"),
            Some(&Value::from(raw.len() as u64))
        );
    }

    /// The agent's text for a block no remedy lifts names no cause, so the report carries it:
    /// the gaps as the engine found them, with each literal reader tokenized in either mode.
    #[tokio::test]
    async fn a_block_with_no_remedy_reports_its_cause() {
        use appa_runtime_api::{OutcomeBody, ProposedCall, ToolOutcome};
        const BOB: &str = "bob@corp.example";
        const ALICE: &str = "alice@corp.example";
        let dir = tempfile::tempdir().expect("a temp dir is creatable");
        let path = dir.path().join("appa.toml");
        std::fs::write(
            &path,
            format!(
                r#"
                [policy]
                version = 2

                [[policy.tool]]
                name = "read_bob"
                delta = {{ audience = ["{BOB}"] }}

                [[policy.tool]]
                name = "send"
                parameters = {{ type = "object", properties = {{ to = {{ type = "string" }} }} }}
                requires = {{ attention = ["blocked"], audience = {{ contains = ["$to"] }} }}
                delta = {{}}

                [externals]
                timeout_ms = 1000
                max_body_bytes = 4096
                "#
            ),
        )
        .expect("the fixture writes");
        let runtime = Runtime::open(
            Config::load(&path).expect("the fixture validates"),
            dir.path().join("appa.db"),
            None,
        )
        .expect("the deployment opens");
        let root = TrajectoryId("cc:root".to_string());
        let session = runtime.create_session(root.clone(), None).expect("a fresh id opens");
        let call = |tool: &str, arguments: serde_json::Value| ProposedCall {
            tool: tool.to_string(),
            arguments: serde_json::value::to_raw_value(&arguments).expect("the arguments serialize"),
            cwd: None,
        };
        let read = || call("read_bob", serde_json::json!({}));
        session
            .on_tool_call(read(), false)
            .await
            .expect("the narrowing is offered");
        let quoted = runtime
            .minted_offers(&root, &root)
            .into_iter()
            .next()
            .expect("an offer");
        let offer = runtime.resolve_in(&root, &quoted).expect("the quoted id resolves").0;
        assert!(matches!(
            session
                .on_remedy(offer, crate::engine::RemedyArguments::default(), None, None)
                .await,
            Ok(crate::api::RemedyDecision::Authorized { .. })
        ));
        assert!(matches!(
            session.on_tool_call(read(), false).await,
            Ok(crate::api::ToolCallDecision::Allow { .. })
        ));
        session
            .on_tool_result(
                read(),
                ToolOutcome::Success {
                    body: OutcomeBody::Available("notes".to_string()),
                },
            )
            .await
            .expect("the result is admitted");
        let send = call("send", serde_json::json!({ "to": ALICE }));
        assert!(matches!(
            session.on_tool_call(send, false).await,
            Ok(crate::api::ToolCallDecision::Deny { ref offers, .. }) if offers.is_empty()
        ));

        for mode in [Mode::Baseline, Mode::Pseudonymized] {
            let export = export(&runtime, &root, mode);
            let causes: Vec<&Value> = export
                .runtime_events
                .iter()
                .map(|entry| &entry.event)
                .filter(|event| event["kind"] == "no_remedy")
                .collect();
            let [cause] = causes.as_slice() else {
                panic!("one block had no remedy: {causes:?}");
            };
            let gaps = cause["gaps"].as_array().expect("the gaps are listed");
            assert_eq!(gaps.len(), 2, "{cause}");
            assert!(gaps.iter().any(|gap| gap.get("Attention").is_some()), "{cause}");
            assert!(
                gaps.iter()
                    .any(|gap| gap.pointer("/Includes/recipients/Union/readers").is_some()),
                "{cause}"
            );
            let document = serde_json::to_string(&export).expect("the export serializes");
            for reader in [ALICE, BOB] {
                assert!(!document.contains(reader), "{mode:?} carries {reader}: {cause}");
            }
        }
        let projection = project(&runtime, &root, Mode::Pseudonymized, Budget::default());
        assert!(projection.unclassified.is_empty(), "{:?}", projection.unclassified);
    }
}
