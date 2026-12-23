//! `appa replay`: trace files down the hook path.
//!
//! One file is one trace: a root trajectory's tool calls in order, each with the decision it
//! must get. The runner builds the typed events itself and hands them to the hook dispatcher,
//! so every step is judged by the production session, engine boundary, and engine over a log
//! that lives in memory for the run. No tool runs: after an allowed call that does not
//! mismatch its step, the runner reports an empty output, which is the moment the contract's
//! `delta` lands on the trajectory label, so the next step sees the narrowed trajectory. An
//! allowed call that mismatches its step is closed as indeterminate.
//!
//! A step expects one of six things. `allow`: the call runs, or the only thing in the way is
//! the plain narrowing acceptance, which the runner takes as the model would. `withhold`: the
//! call is blocked and the offer runs it without returning its result; the runner takes it.
//! `authority`: the call is blocked and the offer names an authority; the runner takes it, and
//! the authority approves. `authority <name> declined`: the same, and the authority declines.
//! `sanitizer`: the call is blocked and the offer names a sanitizer; the runner takes it.
//! `deny`: the call is blocked and nothing is offered. A call refused because a fact
//! the check reads was not obtained, such as an Annotator's answer, was not judged: its step
//! cannot run, whatever it expects. Taking an offer goes through the
//! runtime's own remedy path. A remedy that releases the call is followed by the released call,
//! and the trace continues from it; a remedy that answers with a value releases no call.
//!
//! Who answers a taken authority or sanitizer offer is the run's [`Remedies`]. By default a
//! stand-in does, in process: every authority approves, and every sanitizer returns the value
//! unchanged. Such a run checks which remedies the policy offers and what the trajectory does
//! after them, never what a party decides, and the report says the stand-in answered. Under
//! [`Remedies::Programs`] the bound programs answer and the stand-in answers for the people and
//! models; under [`Remedies::Live`] every bound party answers. A sanitizer's rewrite of the
//! call's arguments is reported. A step that expects an authority to decline cannot run where
//! the stand-in answers for it.
//!
//! A step may omit its `expect` line. Such a step is observed: the runner reports what the
//! call got and never fails on it. An allowed call runs. A block that offers the plain
//! narrowing acceptance is accepted, as `expect allow` does. Any other block takes nothing:
//! the call never ran, so its `delta` does not land.
//!
//! A step may propose `appa/do_something` instead of a tool. Its one argument, `requires`, is
//! a tool contract's `requires` table written as JSON, and the call is judged against that
//! table alone: it asks what the trajectory allows at this step without naming a tool that
//! could act on it. The runner never takes an offer such a step gets. A matching offer
//! passes the step, and the trajectory goes on as if the call had not been proposed: no
//! approval is spent, no derivation is staged, and nothing the call could commit lands.
//!
//! Files run at once, each in its own trajectory. Steps inside a file run in order. A step
//! that mismatches or cannot run ends its file; the other files keep running. The exit code
//! is 0 when every step passed, 1 when any step mismatched, and 2 when any step could not run
//! or a file or the configuration was refused.

use std::collections::BTreeSet;
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use appa_runtime_api::{
    Actor, CanonicalTool, CanonicalToolError, HookDecision, HookEvent, OfferedRemedy, OutcomeBody, Outcomes,
    ProposedCall, ToolOutcome, TrajectoryId,
};
use serde::Serialize;
use serde_json::value::RawValue;

use crate::api::{EmbeddedHookOutcome, NoRemedy, OfferId, OfferKind, Remedies, RemedyOutcome, Runtime};
use crate::config::Config;
use crate::{do_something, hooks};

/// The decision a step must get. `Authority` and `Sanitizer` may name the party the offer
/// must involve; unnamed, any party of that kind passes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expect {
    Allow,
    Withhold,
    Deny,
    Authority(Option<String>),
    /// The named authority is asked and declines.
    Declined(String),
    Sanitizer(Option<String>),
}

impl fmt::Display for Expect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Expect::Allow => f.write_str("allow"),
            Expect::Withhold => f.write_str("withhold"),
            Expect::Deny => f.write_str("deny"),
            Expect::Authority(None) => f.write_str("authority"),
            Expect::Authority(Some(name)) => write!(f, "authority {name}"),
            Expect::Declined(name) => write!(f, "authority {name} declined"),
            Expect::Sanitizer(None) => f.write_str("sanitizer"),
            Expect::Sanitizer(Some(name)) => write!(f, "sanitizer {name}"),
        }
    }
}

impl Expect {
    /// Whether a blocked call's offer is the one this expectation takes.
    fn takes(&self, kind: &OfferKind) -> bool {
        match (self, kind) {
            (Expect::Allow, OfferKind::Accept) => true,
            (Expect::Withhold, OfferKind::Withhold) => true,
            (Expect::Authority(None), OfferKind::Authority { .. }) => true,
            (Expect::Authority(Some(name)) | Expect::Declined(name), OfferKind::Authority { names }) => {
                names.contains(name)
            }
            (Expect::Sanitizer(None), OfferKind::Sanitizer { .. }) => true,
            (Expect::Sanitizer(Some(name)), OfferKind::Sanitizer { name: offered }) => name == offered,
            _ => false,
        }
    }

    fn matches(&self, got: &Got) -> bool {
        match (self, got) {
            (Expect::Allow, Got::Allowed) => true,
            (Expect::Deny, Got::Blocked(kinds)) => kinds.is_empty(),
            (Expect::Declined(name), Got::Declined { by, .. }) => by.contains(name),
            (Expect::Declined(_), _) => false,
            (_, Got::Blocked(kinds)) => kinds.iter().any(|kind| self.takes(kind)),
            (_, Got::Allowed | Got::Approved(_) | Got::Declined { .. }) => false,
        }
    }
}

/// What a step is judged against: an expected decision, or none for an observed step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    Expect(Expect),
    Observe,
}

impl fmt::Display for Check {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Check::Expect(expect) => write!(f, "{expect}"),
            Check::Observe => f.write_str("observe"),
        }
    }
}

impl Check {
    /// Whether a blocked call's offer is the one the runner takes. An observed step takes
    /// only the plain narrowing acceptance, as `expect allow` does.
    fn takes(&self, kind: &OfferKind) -> bool {
        match self {
            Check::Expect(expect) => expect.takes(kind),
            Check::Observe => *kind == OfferKind::Accept,
        }
    }
}

/// What a step proposes: a tool by its canonical id, or `appa/do_something`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepTool {
    Canonical(CanonicalTool),
    DoSomething,
}

impl StepTool {
    /// The tool a host would dispatch, if the step names one.
    pub fn canonical(&self) -> Option<&CanonicalTool> {
        match self {
            StepTool::Canonical(tool) => Some(tool),
            StepTool::DoSomething => None,
        }
    }
}

impl fmt::Display for StepTool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StepTool::Canonical(tool) => write!(f, "{tool}"),
            StepTool::DoSomething => f.write_str(do_something::NAME),
        }
    }
}

/// One proposed call and what it is checked against. The arguments are the JSON object the
/// block spells, values byte-for-byte as written: the engine canonicalizes them, the runner
/// never does.
#[derive(Debug, Clone)]
pub struct Step {
    pub line: usize,
    pub tool: StepTool,
    pub arguments: Box<RawValue>,
    pub check: Check,
}

/// One trace file: the steps of one root trajectory, in order.
#[derive(Debug, Clone)]
pub struct Trace {
    pub path: PathBuf,
    /// The person the trace's session acts for, as a multi-user host names one. The file
    /// does not say: whoever replays it does.
    pub principal: Option<String>,
    pub steps: Vec<Step>,
}

impl Trace {
    /// A root no other trace run has, even one with the same path, in this process or
    /// another sharing a recorder's persistent store.
    fn root(&self) -> TrajectoryId {
        TrajectoryId(format!("replay:{}:{}", uuid::Uuid::new_v4(), self.path.display()))
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{}:{line}: {detail}", path.display())]
pub struct SyntaxError {
    pub path: PathBuf,
    pub line: usize,
    pub detail: String,
}

/// Parse one trace file. The grammar is strict and line-oriented: a step is a canonical tool id
/// or `appa/do_something` and `{`, one `key: <JSON value>` per line, `}`, then optionally
/// `expect allow`, `expect withhold`, `expect deny`, `expect authority [name]`,
/// `expect authority <name> declined`, or `expect sanitizer [name]`. A step without an `expect` line is observed; the next call or the
/// end of the file follows its `}`. Blank lines and lines whose first non-whitespace character
/// is `#` are skipped anywhere.
pub fn parse(path: &Path, text: &str) -> Result<Trace, SyntaxError> {
    let mut parser = Parser {
        path,
        steps: Vec::new(),
        state: State::Outside,
    };
    for (index, line) in text.lines().enumerate() {
        parser.line(index + 1, line)?;
    }
    parser.finish()
}

struct Parser<'a> {
    path: &'a Path,
    steps: Vec<Step>,
    state: State,
}

enum State {
    Outside,
    InBlock {
        line: usize,
        tool: StepTool,
        fields: Vec<(String, String)>,
    },
    AfterBlock {
        line: usize,
        tool: StepTool,
        arguments: Box<RawValue>,
    },
}

const EXPECT_WORDS: &str = "`expect allow`, `expect withhold`, `expect deny`, `expect authority [name]`, \
                            `expect authority <name> declined`, or `expect sanitizer [name]`";

impl Parser<'_> {
    fn error(&self, line: usize, detail: impl Into<String>) -> SyntaxError {
        SyntaxError {
            path: self.path.to_path_buf(),
            line,
            detail: detail.into(),
        }
    }

    fn line(&mut self, number: usize, raw: &str) -> Result<(), SyntaxError> {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            return Ok(());
        }
        match std::mem::replace(&mut self.state, State::Outside) {
            State::Outside => self.open(number, line),
            State::InBlock { line: at, tool, fields } => self.field(number, line, at, tool, fields),
            State::AfterBlock {
                line: at,
                tool,
                arguments,
            } => match line.split_whitespace().next() {
                Some("expect") => self.expect(number, line, at, tool, arguments),
                _ if line.contains('{') => {
                    self.observe(at, tool, arguments);
                    self.open(number, line)
                }
                _ => Err(self.error(
                    number,
                    format!(
                        "expected {EXPECT_WORDS} or the next tool call after the call at line {at}, found `{line}`"
                    ),
                )),
            },
        }
    }

    fn observe(&mut self, at: usize, tool: StepTool, arguments: Box<RawValue>) {
        self.steps.push(Step {
            line: at,
            tool,
            arguments,
            check: Check::Observe,
        });
    }

    fn open(&mut self, number: usize, line: &str) -> Result<(), SyntaxError> {
        let Some((name, rest)) = line.split_once('{') else {
            return Err(self.error(
                number,
                format!("expected a tool call like `mcp/files/read {{`, found `{line}`"),
            ));
        };
        let name = name.trim();
        let tool = match CanonicalTool::parse(name) {
            Err(_) if name == do_something::NAME => StepTool::DoSomething,
            Err(CanonicalToolError::Control { .. }) => {
                return Err(self.error(
                    number,
                    format!(
                        "`{name}` is not a tool; the one `appa/` call a trace proposes is `{}`",
                        do_something::NAME
                    ),
                ));
            }
            // A trace holds only the calls the model proposes. The runtime's control tool is
            // how the model takes an offer, which is `expect`'s job here.
            Ok(tool) if tool.is_control() => {
                return Err(self.error(
                    number,
                    format!("`{name}` is the runtime's control tool; taking an offer is what `expect` does"),
                ));
            }
            Ok(tool) => StepTool::Canonical(tool),
            Err(error) => return Err(self.error(number, error.to_string())),
        };
        self.state = match rest.trim() {
            "" => State::InBlock {
                line: number,
                tool,
                fields: Vec::new(),
            },
            "}" => State::AfterBlock {
                line: number,
                arguments: self.arguments(number, &tool, &[])?,
                tool,
            },
            _ => return Err(self.error(number, "each argument goes on its own line after `{`")),
        };
        Ok(())
    }

    fn field(
        &mut self,
        number: usize,
        line: &str,
        at: usize,
        tool: StepTool,
        mut fields: Vec<(String, String)>,
    ) -> Result<(), SyntaxError> {
        if line == "}" {
            self.state = State::AfterBlock {
                line: at,
                arguments: self.arguments(at, &tool, &fields)?,
                tool,
            };
            return Ok(());
        }
        let Some((key, value)) = line.split_once(':') else {
            return Err(self.error(number, format!("expected `key: value` or `}}`, found `{line}`")));
        };
        let key = key.trim();
        if !is_identifier(key) {
            return Err(self.error(number, format!("`{key}` is not an argument name")));
        }
        if fields.iter().any(|(name, _)| name == key) {
            return Err(self.error(number, format!("argument `{key}` is repeated")));
        }
        let value = value.trim();
        if let Err(error) = serde_json::from_str::<Box<RawValue>>(value) {
            return Err(self.error(number, format!("argument `{key}` is not one JSON value: {error}")));
        }
        fields.push((key.to_string(), value.to_string()));
        self.state = State::InBlock { line: at, tool, fields };
        Ok(())
    }

    fn expect(
        &mut self,
        number: usize,
        line: &str,
        at: usize,
        tool: StepTool,
        arguments: Box<RawValue>,
    ) -> Result<(), SyntaxError> {
        let expect = match line.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["expect", "allow"] => Expect::Allow,
            ["expect", "withhold"] => Expect::Withhold,
            ["expect", "deny"] => Expect::Deny,
            ["expect", "authority"] => Expect::Authority(None),
            ["expect", "authority", name] if is_identifier(name) => Expect::Authority(Some(name.to_string())),
            ["expect", "authority", name, "declined"] if is_identifier(name) => {
                if tool == StepTool::DoSomething {
                    return Err(self.error(
                        number,
                        format!("`{tool}` takes no offer, so no authority is asked and none can decline"),
                    ));
                }
                Expect::Declined(name.to_string())
            }
            ["expect", "sanitizer"] => Expect::Sanitizer(None),
            ["expect", "sanitizer", name] if is_identifier(name) => Expect::Sanitizer(Some(name.to_string())),
            _ => {
                return Err(self.error(
                    number,
                    format!("expected {EXPECT_WORDS} after the call at line {at}, found `{line}`"),
                ));
            }
        };
        self.steps.push(Step {
            line: at,
            tool,
            arguments,
            check: Check::Expect(expect),
        });
        Ok(())
    }

    /// The call's argument object. `appa/do_something` takes exactly one argument,
    /// `requires`, holding a JSON object; what the object may say is the policy's to judge.
    fn arguments(&self, at: usize, tool: &StepTool, fields: &[(String, String)]) -> Result<Box<RawValue>, SyntaxError> {
        if *tool == StepTool::DoSomething {
            let takes = format!("`{tool}` takes one argument, `requires`, holding a JSON object");
            match fields {
                [(key, value)] if key == "requires" => {
                    if !value.trim_start().starts_with('{') {
                        return Err(self.error(at, format!("{takes}; `requires` is not an object")));
                    }
                }
                [] => return Err(self.error(at, takes)),
                _ => {
                    let other = fields
                        .iter()
                        .map(|(key, _)| key.as_str())
                        .find(|key| *key != "requires")
                        .unwrap_or("requires");
                    return Err(self.error(at, format!("{takes}; found `{other}`")));
                }
            }
        }
        Ok(arguments_of(fields))
    }

    fn finish(mut self) -> Result<Trace, SyntaxError> {
        match std::mem::replace(&mut self.state, State::Outside) {
            State::Outside => {}
            State::InBlock { line, tool, .. } => {
                return Err(self.error(line, format!("the `{tool}` call is not closed with `}}`")));
            }
            State::AfterBlock { line, tool, arguments } => self.observe(line, tool, arguments),
        }
        Ok(Trace {
            principal: None,
            path: self.path.to_path_buf(),
            steps: self.steps,
        })
    }
}

fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-'))
}

/// The argument object, keys in file order, values verbatim. Every value was checked to be one
/// JSON value and every key is an identifier, so the assembled text is a JSON object.
fn arguments_of(fields: &[(String, String)]) -> Box<RawValue> {
    let body = fields
        .iter()
        .map(|(key, value)| format!("\"{key}\":{value}"))
        .collect::<Vec<_>>()
        .join(",");
    RawValue::from_string(format!("{{{body}}}")).expect("checked keys and values assemble into a JSON object")
}

/// What the runtime answered a step's call with: released, or blocked with these kinds of
/// offer (none for a block nothing can lift). Where the ruling is what the step turns on, it
/// is what these authorities answered once the runner took their offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Got {
    Allowed,
    Blocked(BTreeSet<OfferKind>),
    /// The step expected the authority to decline.
    Approved(Vec<String>),
    /// Of the authorities the offer asked, `by` declined.
    Declined {
        asked: Vec<String>,
        by: Vec<String>,
    },
}

impl fmt::Display for Got {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Got::Allowed => f.write_str("allow"),
            Got::Blocked(kinds) if kinds.is_empty() => f.write_str("deny"),
            Got::Blocked(kinds) => {
                let words: Vec<String> = kinds.iter().map(offer_word).collect();
                f.write_str(&words.join("|"))
            }
            Got::Approved(names) => write!(f, "authority {} approved", names.join("+")),
            Got::Declined { by, .. } => write!(f, "authority {} declined", by.join("+")),
        }
    }
}

/// An offer kind in the words of the `expect` line that takes it.
fn offer_word(kind: &OfferKind) -> String {
    match kind {
        OfferKind::Accept => "allow".to_string(),
        OfferKind::Withhold => "withhold".to_string(),
        OfferKind::Authority { names } => format!("authority {}", names.join("+")),
        OfferKind::Sanitizer { name } => format!("sanitizer {name}"),
    }
}

/// An offer the runner took to get the call released, as the model would have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Taken {
    pub offer: OfferKind,
    /// The parties of the offer that the stand-in answered for. The bound parties answered
    /// for the rest.
    pub stood_in: Vec<String>,
    /// The arguments the remedy released the call with, when they differ from the proposed
    /// ones: a sanitizer's rewrite. The stand-in never rewrites.
    pub rewritten: Option<serde_json::Value>,
}

/// What one step got. `taken` is none for a call released as proposed, or an observed block
/// the runner left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepOutcome {
    Passed {
        got: Got,
        taken: Option<Taken>,
    },
    Mismatch {
        got: Got,
        want: Expect,
        /// The agent's text for a block, exactly as the model would read it.
        feedback: Option<String>,
        /// Why a block no remedy lifts was refused, in the policy's terms. `feedback` gives only
        /// a plain sentence.
        cause: Option<NoRemedy>,
        /// Why the call was blocked, for the policy author; empty when it was not blocked. For
        /// a block with a remedy, exactly the lines `feedback` lists under "Why:"; for a block
        /// with no remedy, [`Runtime::no_remedy_reasons`] of `cause`. Literal readers are only
        /// counted.
        reasons: Vec<String>,
    },
    Observed {
        got: Got,
        taken: Option<Taken>,
    },
    CannotRun(String),
}

impl StepOutcome {
    fn ends_file(&self) -> bool {
        matches!(self, StepOutcome::Mismatch { .. } | StepOutcome::CannotRun(_))
    }
}

pub use crate::api::Unanswered;
use crate::api::UnansweredConsults;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepReport {
    pub line: usize,
    pub tool: StepTool,
    pub check: Check,
    pub outcome: StepOutcome,
    /// For a step that could not run, the externals its own consults asked without an
    /// answer, each once, in the order first asked. Empty for every other step.
    pub unanswered: Vec<Unanswered>,
}

/// What one file got: every step up to and including the one that ended it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceReport {
    pub path: PathBuf,
    /// The trajectory could not open, so no step ran.
    pub unopened: Option<String>,
    pub steps: Vec<StepReport>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Ok,
    Failed,
    CannotRun,
}

impl TraceReport {
    pub fn verdict(&self) -> Verdict {
        if self.unopened.is_some() {
            return Verdict::CannotRun;
        }
        match self.steps.last().map(|step| &step.outcome) {
            Some(StepOutcome::CannotRun(_)) => Verdict::CannotRun,
            Some(StepOutcome::Mismatch { .. }) => Verdict::Failed,
            Some(StepOutcome::Passed { .. } | StepOutcome::Observed { .. }) | None => Verdict::Ok,
        }
    }
}

/// Run every trace at once, each in its own trajectory, and answer in the order given.
pub async fn run(runtime: &Runtime, traces: &[Trace]) -> Vec<TraceReport> {
    futures_util::future::join_all(traces.iter().map(|trace| run_trace(runtime, trace, trace.root()))).await
}

async fn run_trace(runtime: &Runtime, trace: &Trace, root: TrajectoryId) -> TraceReport {
    let consults = std::sync::Arc::new(UnansweredConsults::default());
    let runtime = &runtime.noting_unanswered(consults.clone());
    let actor = Actor {
        root: root.clone(),
        child: None,
    };
    let mut report = TraceReport {
        path: trace.path.clone(),
        unopened: None,
        steps: Vec::new(),
    };
    match hooks::handle(
        runtime,
        HookEvent::SessionStart {
            root,
            principal: trace.principal.clone(),
            address: None,
            title: None,
            launch: None,
            start: None,
            settings: Default::default(),
        },
    )
    .await
    {
        HookDecision::Ack => {}
        HookDecision::Refuse { detail, .. } => {
            report.unopened = Some(detail);
            return report;
        }
        other => {
            report.unopened = Some(format!("the session start answered {other:?}"));
            return report;
        }
    }
    for step in &trace.steps {
        let outcome = run_step(runtime, &actor, step).await;
        let ended = outcome.ends_file();
        let unanswered = match (&outcome, consults.take()) {
            (StepOutcome::CannotRun(_), unanswered) => unanswered,
            (_, _) => Vec::new(),
        };
        report.steps.push(StepReport {
            line: step.line,
            tool: step.tool.clone(),
            check: step.check.clone(),
            outcome,
            unanswered,
        });
        if ended {
            break;
        }
    }
    report
}

async fn run_step(runtime: &Runtime, actor: &Actor, step: &Step) -> StepOutcome {
    let call = ProposedCall {
        tool: step.tool.to_string(),
        arguments: step.arguments.clone(),
        cwd: None,
    };
    let (got, feedback, cause, reasons, offers) = match propose(runtime, actor, call).await {
        // A mismatch ends the file, so the call never succeeds: its result cannot land a
        // `delta`, consult a party, or turn the mismatch into a refusal.
        Proposed::Allowed(call) if matches!(&step.check, Check::Expect(expect) if !expect.matches(&Got::Allowed)) => {
            close_unrun(runtime, actor, call).await;
            (Got::Allowed, None, None, Vec::new(), Vec::new())
        }
        Proposed::Allowed(call) => match report_empty_output(runtime, actor, call).await {
            Ok(()) => (Got::Allowed, None, None, Vec::new(), Vec::new()),
            Err(detail) => return StepOutcome::CannotRun(detail),
        },
        Proposed::Denied {
            feedback,
            offers,
            cause,
            reasons,
        } => {
            let offers = recognized(runtime, actor, offers);
            let kinds: BTreeSet<OfferKind> = offers.iter().map(|(kind, _)| kind.clone()).collect();
            (Got::Blocked(kinds), Some(feedback), cause, reasons, offers)
        }
        Proposed::CannotRun(detail) => return StepOutcome::CannotRun(detail),
    };
    let taking = match &step.tool {
        // `appa/do_something` asks what the trajectory allows; taking the offer would change it.
        StepTool::DoSomething => None,
        StepTool::Canonical(_) => offers.into_iter().find(|(offered, _)| step.check.takes(offered)),
    };
    let (got, taken) = match taking {
        Some((offer, id)) => {
            let stood_in = runtime.stood_in(&offer);
            let declines = match &step.check {
                Check::Expect(Expect::Declined(name)) if stood_in.contains(name) => {
                    return StepOutcome::CannotRun(format!(
                        "`{name}` was not asked: the stand-in answered for it, and it always approves"
                    ));
                }
                Check::Expect(Expect::Declined(_)) => true,
                Check::Expect(_) | Check::Observe => false,
            };
            match (runtime.execute_remedy(actor, id).await, &offer) {
                (RemedyOutcome::Declined { denied_by, .. }, OfferKind::Authority { names })
                    if !denied_by.is_empty() =>
                {
                    let declined = Got::Declined {
                        asked: names.clone(),
                        by: denied_by,
                    };
                    (declined, None)
                }
                // The release is left unused: the mismatch ends the file.
                (RemedyOutcome::Authorized { .. }, OfferKind::Authority { names }) if declines => {
                    (Got::Approved(names.clone()), None)
                }
                (outcome, _) => match release(runtime, actor, outcome, &step.arguments).await {
                    Ok(rewritten) => (
                        got,
                        Some(Taken {
                            offer,
                            stood_in,
                            rewritten,
                        }),
                    ),
                    Err(detail) => return StepOutcome::CannotRun(detail),
                },
            }
        }
        None => (got, None),
    };
    match &step.check {
        Check::Observe => StepOutcome::Observed { got, taken },
        Check::Expect(expect) if expect.matches(&got) => StepOutcome::Passed { got, taken },
        Check::Expect(expect) => StepOutcome::Mismatch {
            got,
            want: expect.clone(),
            feedback,
            cause,
            reasons,
        },
    }
}

enum Proposed {
    Allowed(ProposedCall),
    Denied {
        feedback: String,
        offers: Vec<OfferedRemedy>,
        cause: Option<NoRemedy>,
        reasons: Vec<String>,
    },
    CannotRun(String),
}

async fn propose(runtime: &Runtime, actor: &Actor, call: ProposedCall) -> Proposed {
    let event = HookEvent::ToolCall {
        actor: actor.clone(),
        call: call.clone(),
        call_id: None,
        spawn: None,
        prompt: None,
        ruling: None,
        declares: None,
    };
    let earlier = runtime.no_remedy_causes(&actor.root).len();
    // The embedded outcome is the same decision with the typed display beside it, so the
    // reasons need no parse of the agent's text.
    let EmbeddedHookOutcome { decision, presentation } = hooks::handle_embedded(runtime, event).await;
    let shown: Vec<String> = presentation
        .into_iter()
        .flat_map(|presentation| presentation.display)
        .flat_map(|display| display.reasons)
        .collect();
    match decision {
        HookDecision::AllowCall { .. } => Proposed::Allowed(call),
        // The text gives a plain sentence; the policy author reads the cause from the recorded block.
        HookDecision::DenyCall {
            feedback,
            offers,
            outcomes: Some(Outcomes::HardBlock),
            ..
        } => {
            let cause = match runtime.no_remedy_causes(&actor.root).get(earlier..) {
                Some([.., cause]) => Some(cause.clone()),
                _ => None,
            };
            let reasons = cause.as_ref().map_or(shown, |cause| runtime.no_remedy_reasons(cause));
            Proposed::Denied {
                feedback,
                offers,
                cause,
                reasons,
            }
        }
        // A fact the check could not obtain leaves the step unjudged, never a deny.
        HookDecision::DenyCall {
            feedback,
            outcomes: Some(Outcomes::MissingFact(_)),
            ..
        } => Proposed::CannotRun(feedback),
        HookDecision::DenyCall {
            feedback,
            offers,
            outcomes: Some(_),
            ..
        } => Proposed::Denied {
            feedback,
            offers,
            cause: None,
            reasons: shown,
        },
        HookDecision::Refuse { detail, .. } => Proposed::CannotRun(detail),
        other => Proposed::CannotRun(format!("the call answered {other:?}")),
    }
}

/// No tool runs. An empty successful output closes the call; this is when the contract's
/// `delta` lands on the trajectory label.
async fn report_empty_output(runtime: &Runtime, actor: &Actor, call: ProposedCall) -> Result<(), String> {
    let event = HookEvent::ToolResult {
        actor: actor.clone(),
        call,
        call_id: None,
        outcome: ToolOutcome::Success {
            body: OutcomeBody::Available(String::new()),
        },
    };
    match hooks::handle(runtime, event).await {
        // A fact the result needs went unobtained: the dispatch stays open, so the step did
        // not run.
        HookDecision::ReplaceOutput {
            output,
            outcomes: Some(Outcomes::MissingFact(_)),
        } => Err(output),
        HookDecision::Ack | HookDecision::ReplaceOutput { .. } | HookDecision::DeliverValue { .. } => Ok(()),
        HookDecision::Refuse { detail, .. } => Err(detail),
        HookDecision::Block { reason, .. } => Err(reason),
        other => Err(format!("the result answered {other:?}")),
    }
}

/// Close a released call that will not run as indeterminate, so nothing it holds open, such as
/// a recorder's reservation, outlives the step. The step's verdict stands whatever the close
/// answers.
async fn close_unrun(runtime: &Runtime, actor: &Actor, call: ProposedCall) {
    let event = HookEvent::ToolResult {
        actor: actor.clone(),
        call,
        call_id: None,
        outcome: ToolOutcome::Indeterminate,
    };
    let _ = hooks::handle(runtime, event).await;
}

/// The offers a block makes, each with whom taking it involves. An id the runtime no longer
/// recognizes is dropped.
fn recognized(runtime: &Runtime, actor: &Actor, offers: Vec<OfferedRemedy>) -> Vec<(OfferKind, OfferId)> {
    offers
        .into_iter()
        .map(|offered| OfferId(offered.id))
        .filter_map(|offer| runtime.offer_kind(&actor.root, &offer).map(|kind| (kind, offer)))
        .collect()
}

/// Finish a taken offer the way the model does: propose the call exactly as the remedy
/// authorized it, and close it with an empty output. A remedy that answers with a value
/// releases no call, so nothing is proposed. Answers the released arguments when they differ
/// from `proposed`.
async fn release(
    runtime: &Runtime,
    actor: &Actor,
    remedy: RemedyOutcome,
    proposed: &RawValue,
) -> Result<Option<serde_json::Value>, String> {
    let call = match remedy {
        RemedyOutcome::Authorized { call, .. } => call,
        RemedyOutcome::Returned { .. } => return Ok(None),
        RemedyOutcome::Declined { presentation, .. } => {
            return Err(format!(
                "taking the offer did not release the call: {}",
                presentation.feedback
            ));
        }
        RemedyOutcome::NoAnswer { feedback, .. } => {
            return Err(format!("taking the offer did not release the call: {feedback}"));
        }
        RemedyOutcome::Refused { reason } => return Err(reason.detail().to_string()),
    };
    let released: serde_json::Value = serde_json::from_str(call.arguments.get())
        .map_err(|error| format!("the released call's arguments are not JSON: {error}"))?;
    let rewritten = match serde_json::from_str::<serde_json::Value>(proposed.get()) {
        Ok(proposed) if proposed == released => None,
        _ => Some(released),
    };
    match propose(runtime, actor, call).await {
        Proposed::Allowed(call) => report_empty_output(runtime, actor, call).await.map(|()| rewritten),
        Proposed::Denied { feedback, .. } => {
            Err(format!("the released call was proposed again and denied: {feedback}"))
        }
        Proposed::CannotRun(detail) => Err(detail),
    }
}

/// The counts one run ends with, and the exit code they select.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct Summary {
    pub ok: usize,
    pub failed: usize,
    pub cannot_run: usize,
}

impl Summary {
    fn add(&mut self, verdict: Verdict) {
        match verdict {
            Verdict::Ok => self.ok += 1,
            Verdict::Failed => self.failed += 1,
            Verdict::CannotRun => self.cannot_run += 1,
        }
    }

    pub fn exit_code(self) -> ExitCode {
        if self.cannot_run > 0 {
            ExitCode::from(2)
        } else if self.failed > 0 {
            ExitCode::from(1)
        } else {
            ExitCode::SUCCESS
        }
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let files = self.ok + self.failed + self.cannot_run;
        write!(
            f,
            "{files} {}: {} ok, {} failed, {} could not run",
            if files == 1 { "file" } else { "files" },
            self.ok,
            self.failed,
            self.cannot_run
        )
    }
}

/// What taking the offer did, in words that never credit a party the stand-in answered for.
fn taken_note(taken: Option<&Taken>) -> String {
    let Some(taken) = taken else {
        return String::new();
    };
    match &taken.offer {
        OfferKind::Accept => " (after accepting the narrowing)".to_string(),
        OfferKind::Withhold => " (after withholding the result)".to_string(),
        OfferKind::Authority { names } => {
            let (stood_in, asked): (Vec<&str>, Vec<&str>) = names
                .iter()
                .map(String::as_str)
                .partition(|name| taken.stood_in.iter().any(|stood_in| stood_in == name));
            let mut notes = Vec::new();
            if !asked.is_empty() {
                notes.push(format!("after {} approved", asked.join(" and ")));
            }
            if !stood_in.is_empty() {
                notes.push(format!("the stand-in approved for {}", stood_in.join(" and ")));
            }
            format!(" ({})", notes.join("; "))
        }
        OfferKind::Sanitizer { name } if !taken.stood_in.is_empty() => {
            format!(" (the stand-in answered for {name}: value unchanged)")
        }
        OfferKind::Sanitizer { name } => match &taken.rewritten {
            Some(_) => format!(" (after {name} rewrote it)"),
            None => format!(" (after {name} answered)"),
        },
    }
}

/// The step line for a taken offer, then the arguments a sanitizer rewrote the call to.
fn write_taken(out: &mut impl Write, head: fmt::Arguments<'_>, taken: Option<&Taken>) -> std::io::Result<()> {
    writeln!(out, "{head}{}", taken_note(taken))?;
    if let Some(rewritten) = taken.and_then(|taken| taken.rewritten.as_ref()) {
        writeln!(out, "    rewritten arguments: {rewritten}")?;
    }
    Ok(())
}

/// Print the reports the way `go test` does: nothing for a step that passed unless
/// `verbose`, one line per step that did not, `ok` or `FAIL` per file, then the summary.
/// A note before the summary counts the consults the stand-in answered, so a quiet run cannot
/// pass for a check of the parties.
pub fn render(reports: &[TraceReport], verbose: bool, out: &mut impl Write) -> std::io::Result<Summary> {
    let mut summary = Summary::default();
    let mut stood_in = 0;
    for report in reports {
        let path = report.path.display();
        if let Some(detail) = &report.unopened {
            writeln!(out, "{path}: cannot run: {detail}")?;
        }
        for step in &report.steps {
            let line = step.line;
            let tool = &step.tool;
            if matches!(&step.outcome,
                StepOutcome::Passed { taken: Some(taken), .. } | StepOutcome::Observed { taken: Some(taken), .. }
                    if !taken.stood_in.is_empty())
            {
                stood_in += 1;
            }
            match &step.outcome {
                StepOutcome::Passed { taken, .. } => {
                    if verbose {
                        let check = &step.check;
                        write_taken(out, format_args!("ok    {path}:{line} {tool} {check}"), taken.as_ref())?;
                    }
                }
                StepOutcome::Observed { got, taken } => {
                    write_taken(
                        out,
                        format_args!("obs   {path}:{line} {tool} got {got}"),
                        taken.as_ref(),
                    )?;
                }
                StepOutcome::Mismatch {
                    got,
                    want,
                    feedback,
                    cause,
                    reasons,
                } => {
                    writeln!(out, "{path}:{line}: {tool}: got {got}, want {want}")?;
                    for text in feedback.iter().flat_map(|feedback| feedback.lines()) {
                        writeln!(out, "    {text}")?;
                    }
                    // The feedback of a block with a remedy already lists its reasons.
                    if cause.is_some() {
                        for reason in reasons {
                            writeln!(out, "    why: {reason}")?;
                        }
                    }
                }
                StepOutcome::CannotRun(detail) => {
                    writeln!(out, "{path}:{line}: {tool}: cannot run: {detail}")?;
                }
            }
        }
        let verdict = report.verdict();
        summary.add(verdict);
        match verdict {
            Verdict::Ok => writeln!(out, "ok    {path}")?,
            Verdict::Failed | Verdict::CannotRun => writeln!(out, "FAIL  {path}")?,
        }
    }
    if stood_in > 0 {
        writeln!(
            out,
            "note: a stand-in answered {stood_in} authority or sanitizer {}: it approves and returns values unchanged; \
             --live-remedies consults the bound parties",
            if stood_in == 1 { "consult" } else { "consults" }
        )?;
    }
    writeln!(out, "{summary}")?;
    Ok(summary)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum JsonOutcome {
    Passed,
    Mismatch,
    Observed,
    CannotRun,
}

/// One step, or one trajectory that could not open, as a JSON Lines record.
#[derive(Debug, Serialize)]
struct JsonStep {
    file: String,
    line: Option<usize>,
    tool: Option<String>,
    check: Option<String>,
    got: Option<String>,
    offers: Vec<String>,
    taken: Option<String>,
    answered_by: Option<AnsweredBy>,
    rewritten: Option<serde_json::Value>,
    outcome: JsonOutcome,
    detail: Option<String>,
}

/// Who answered a taken authority or sanitizer offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum AnsweredBy {
    StandIn,
    Live,
    /// The offer needs several authorities: the stand-in answered for some of them.
    Both,
}

impl AnsweredBy {
    fn of(taken: &Taken) -> Option<Self> {
        let parties = match &taken.offer {
            OfferKind::Accept | OfferKind::Withhold => return None,
            OfferKind::Authority { names } => names.len(),
            OfferKind::Sanitizer { .. } => 1,
        };
        Some(match taken.stood_in.len() {
            0 => AnsweredBy::Live,
            stood_in if stood_in == parties => AnsweredBy::StandIn,
            _ => AnsweredBy::Both,
        })
    }
}

#[derive(Debug, Serialize)]
struct JsonSummary {
    summary: Summary,
}

impl JsonStep {
    fn of(file: String, step: &StepReport) -> Self {
        let (outcome, got, taken, detail) = match &step.outcome {
            StepOutcome::Passed { got, taken } => (JsonOutcome::Passed, Some(got), taken.as_ref(), None),
            StepOutcome::Mismatch { got, .. } => (JsonOutcome::Mismatch, Some(got), None, None),
            StepOutcome::Observed { got, taken } => (JsonOutcome::Observed, Some(got), taken.as_ref(), None),
            StepOutcome::CannotRun(detail) => (JsonOutcome::CannotRun, None, None, Some(detail.clone())),
        };
        let offers = match got {
            Some(Got::Blocked(kinds)) => kinds.iter().map(offer_word).collect(),
            Some(Got::Approved(names) | Got::Declined { asked: names, .. }) => {
                vec![offer_word(&OfferKind::Authority { names: names.clone() })]
            }
            Some(Got::Allowed) | None => Vec::new(),
        };
        JsonStep {
            file,
            line: Some(step.line),
            tool: Some(step.tool.to_string()),
            check: Some(step.check.to_string()),
            got: got.map(Got::to_string),
            offers,
            taken: taken.map(|taken| offer_word(&taken.offer)),
            answered_by: taken.and_then(AnsweredBy::of),
            rewritten: taken.and_then(|taken| taken.rewritten.clone()),
            outcome,
            detail,
        }
    }
}

/// Print the reports as JSON Lines: one object per step that ran or could not run, one per
/// trajectory that could not open, then the summary.
pub fn render_json(reports: &[TraceReport], out: &mut impl Write) -> std::io::Result<Summary> {
    let mut summary = Summary::default();
    for report in reports {
        let file = report.path.display().to_string();
        if let Some(detail) = &report.unopened {
            let unopened = JsonStep {
                file: file.clone(),
                line: None,
                tool: None,
                check: None,
                got: None,
                offers: Vec::new(),
                taken: None,
                answered_by: None,
                rewritten: None,
                outcome: JsonOutcome::CannotRun,
                detail: Some(detail.clone()),
            };
            serde_json::to_writer(&mut *out, &unopened)?;
            writeln!(out)?;
        }
        for step in &report.steps {
            serde_json::to_writer(&mut *out, &JsonStep::of(file.clone(), step))?;
            writeln!(out)?;
        }
        summary.add(report.verdict());
    }
    serde_json::to_writer(&mut *out, &JsonSummary { summary })?;
    writeln!(out)?;
    Ok(summary)
}

/// How `appa replay` prints its reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Text { verbose: bool },
    Json,
}

/// Every `.appa` file the paths name: a regular file as itself, a directory as its regular
/// `.appa` files, recursively and sorted, never through a symlinked directory inside it and
/// never through a link to a file outside it. Each file once, by what it resolves to, in the
/// order first named. A named path that is neither a regular file nor a directory is refused,
/// so no read waits on a FIFO's writer.
pub fn collect(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    let mut seen = BTreeSet::new();
    for path in paths {
        let metadata = std::fs::metadata(path).map_err(|error| format!("{}: {error}", path.display()))?;
        let found = if metadata.is_dir() {
            let mut found = Vec::new();
            std::fs::canonicalize(path)
                .and_then(|root| walk(path, &root, &mut found))
                .map_err(|error| format!("{}: {error}", path.display()))?;
            found.sort();
            found
        } else if metadata.is_file() {
            vec![path.clone()]
        } else {
            return Err(format!("{}: not a regular file or a directory", path.display()));
        };
        for file in found {
            if seen.insert(std::fs::canonicalize(&file).unwrap_or_else(|_| file.clone())) {
                files.push(file);
            }
        }
    }
    if files.is_empty() {
        return Err("no trace files: name a `.appa` file or a directory holding some".to_string());
    }
    Ok(files)
}

/// The walk under the canonical `root`: a trace file is taken only when what it resolves to
/// stays under the root, so a link cannot bring an outside file into the run or its output.
/// A trace that does not resolve, such as a dangling link, fails the walk rather than leave
/// the run.
fn walk(dir: &Path, root: &Path, into: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            walk(&path, root, into)?;
        } else if path.extension().is_some_and(|extension| extension == "appa") {
            let resolved = std::fs::canonicalize(&path)
                .map_err(|error| std::io::Error::new(error.kind(), format!("{}: {error}", path.display())))?;
            if resolved.starts_with(root) && resolved.is_file() {
                into.push(path);
            }
        }
    }
    Ok(())
}

/// A trace's text, read through a handle that is a regular file: the path can change after
/// collection, and the open waits on no FIFO's writer.
fn read_trace(path: &Path) -> std::io::Result<String> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let mut file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let mut text = String::new();
    std::io::Read::read_to_string(&mut file, &mut text)?;
    Ok(text)
}

/// The `appa replay` command: parse every trace, open the deployment over an in-memory log,
/// run, print, and exit.
pub fn main(
    config: &Path,
    modules: Option<PathBuf>,
    remedies: Remedies,
    format: Format,
    principal: Option<&appa_engine::label::ReaderId>,
    paths: &[PathBuf],
) -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .init();

    let files = match collect(paths) {
        Ok(files) => files,
        Err(error) => {
            eprintln!("appa replay: {error}");
            return ExitCode::from(2);
        }
    };
    let mut traces = Vec::new();
    let mut refused = false;
    for file in &files {
        match read_trace(file) {
            Ok(text) => match parse(file, &text) {
                Ok(trace) => traces.push(Trace {
                    principal: principal.map(|principal| principal.as_str().to_owned()),
                    ..trace
                }),
                Err(error) => {
                    eprintln!("{error}");
                    refused = true;
                }
            },
            Err(error) => {
                eprintln!("{}: {error}", file.display());
                refused = true;
            }
        }
    }
    if refused {
        return ExitCode::from(2);
    }
    let config = match Config::load(config) {
        Ok(config) => match principal {
            // A battery's files for one person bind the same variable as an ordinary
            // credential, so the replay would pass without asking whose it is.
            Some(_)
                if !(config.externals.acts_for_a_person() && config.included_batteries().is_empty())
                    && crate::config::battery_target()
                        .is_ok_and(|target| target == appa_package::BatteryTarget::SingleUser) =>
            {
                eprintln!("appa replay: {}", crate::battery_check::PRINCIPAL_NEEDS_MULTI_USER);
                return ExitCode::from(2);
            }
            Some(principal) => config.with_environment_of(principal.clone()).with_do_something(),
            None => config.with_do_something(),
        },
        Err(error) => {
            eprintln!("appa replay: {error}");
            return ExitCode::from(2);
        }
    };
    let runtime = match Runtime::open_in_memory(config, modules, remedies) {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("appa replay: {error}");
            return ExitCode::from(2);
        }
    };
    let executor = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(executor) => executor,
        Err(error) => {
            eprintln!("appa replay: cannot create async runtime: {error}");
            return ExitCode::from(2);
        }
    };
    let reports = executor.block_on(run(&runtime, &traces));
    let mut stdout = std::io::stdout().lock();
    let rendered = match format {
        Format::Text { verbose } => render(&reports, verbose, &mut stdout),
        Format::Json => render_json(&reports, &mut stdout),
    };
    match rendered {
        Ok(summary) => summary.exit_code(),
        Err(error) => {
            eprintln!("appa replay: cannot write the report: {error}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> Result<Trace, SyntaxError> {
        parse(Path::new("t.appa"), text)
    }

    fn canonical(name: &str) -> StepTool {
        StepTool::Canonical(CanonicalTool::parse(name).expect("a canonical tool id"))
    }

    /// A deployment over the given `[policy]` body, its log in memory.
    fn runtime(dir: &tempfile::TempDir, policy: &str) -> Runtime {
        let path = dir.path().join("appa.toml");
        std::fs::write(
            &path,
            format!("[policy]\nversion = 2\n{policy}\n[externals]\ntimeout_ms = 2000\nmax_body_bytes = 65536\n"),
        )
        .expect("the fixture writes");
        let config = Config::load(&path).expect("the fixture validates");
        Runtime::open_in_memory(config, None, Remedies::StandIn).expect("the deployment opens in memory")
    }

    /// A linked directory inside the tree is not entered, whether it leads back up the tree
    /// or out of it, and a file reached through a link to it is collected once.
    #[cfg(unix)]
    #[test]
    fn collection_enters_no_symlinked_directory_and_takes_each_file_once() {
        let root = tempfile::tempdir().expect("a temp dir");
        let (tree, outside) = (root.path().join("tree"), root.path().join("outside"));
        std::fs::create_dir_all(&outside).expect("the outside dir");
        std::fs::create_dir_all(&tree).expect("the tree");
        std::fs::write(outside.join("b.appa"), "").expect("the trace writes");
        std::fs::write(tree.join("a.appa"), "").expect("the trace writes");
        std::os::unix::fs::symlink(tree.join("a.appa"), tree.join("link.appa")).expect("links");
        std::os::unix::fs::symlink(&tree, tree.join("loop")).expect("links");
        std::os::unix::fs::symlink(&outside, tree.join("out")).expect("links");
        std::os::unix::fs::symlink(&outside, tree.join("out.appa")).expect("links");
        assert_eq!(collect(std::slice::from_ref(&tree)), Ok(vec![tree.join("a.appa")]));
    }

    /// The same trace run twice, in one run or in two runs on one runtime, runs each time in
    /// a trajectory of its own: none sees another's narrowing read before its email.
    #[tokio::test]
    async fn a_trace_run_twice_runs_in_two_trajectories() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let runtime = runtime(
            &dir,
            "[[policy.tool]]\nname = \"mcp/files/read\"\ndelta = { audience = [\"hr\"] }\n\n\
             [[policy.tool]]\nname = \"mcp/mail/send\"\nrequires = { audience = { contains = [\"public\"] } }\ndelta = {}\n",
        );
        let trace = parsed("mcp/mail/send {}\nexpect allow\n\nmcp/files/read {}\nexpect allow\n").expect("parses");
        let mut reports = run(&runtime, &[trace.clone(), trace.clone()]).await;
        reports.extend(run(&runtime, &[trace]).await);
        assert_eq!(
            reports.iter().map(TraceReport::verdict).collect::<Vec<_>>(),
            vec![Verdict::Ok, Verdict::Ok, Verdict::Ok]
        );
    }

    /// A link in the tree to a trace outside it is not collected by the walk, while a link to
    /// a file inside it is; the outside link named outright is the caller's choice and is
    /// collected.
    #[cfg(unix)]
    #[test]
    fn the_walk_follows_no_link_out_of_its_tree() {
        let root = tempfile::tempdir().expect("a temp dir");
        let (tree, outside) = (root.path().join("tree"), root.path().join("outside"));
        std::fs::create_dir_all(tree.join("nested")).expect("the tree");
        std::fs::create_dir_all(&outside).expect("the outside dir");
        std::fs::write(outside.join("secret.appa"), "").expect("the outside file writes");
        std::fs::write(tree.join("a.appa"), "").expect("the trace writes");
        std::fs::write(tree.join("target.trace"), "").expect("the aliased trace writes");
        std::os::unix::fs::symlink(outside.join("secret.appa"), tree.join("nested/escape.appa")).expect("links");
        std::os::unix::fs::symlink(tree.join("target.trace"), tree.join("nested/alias.appa")).expect("links");
        assert_eq!(
            collect(std::slice::from_ref(&tree)),
            Ok(vec![tree.join("a.appa"), tree.join("nested/alias.appa")])
        );
        let named = tree.join("nested/escape.appa");
        assert_eq!(collect(std::slice::from_ref(&named)), Ok(vec![named]));
    }

    /// A trace link in the tree that resolves to nothing fails the collection: the run does
    /// not pass without it.
    #[cfg(unix)]
    #[test]
    fn a_dangling_trace_link_fails_the_collection() {
        let tree = tempfile::tempdir().expect("a temp dir");
        std::fs::write(tree.path().join("a.appa"), "").expect("the trace writes");
        std::os::unix::fs::symlink(tree.path().join("gone.trace"), tree.path().join("dangling.appa")).expect("links");
        assert!(collect(&[tree.path().to_path_buf()]).is_err());
    }

    /// A collected trace swapped for a FIFO before its read is refused at once, without
    /// waiting for a writer; a regular file reads through a link.
    #[cfg(unix)]
    #[test]
    fn a_trace_swapped_for_a_fifo_after_collection_does_not_block_its_read() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let fifo = dir.path().join("swapped.appa");
        let raw = std::ffi::CString::new(fifo.clone().into_os_string().into_encoded_bytes()).expect("no NUL");
        assert_eq!(unsafe { libc::mkfifo(raw.as_ptr(), 0o600) }, 0);
        std::fs::write(dir.path().join("target.appa"), "mcp/files/read {}\n").expect("the trace writes");
        let link = dir.path().join("link.appa");
        std::os::unix::fs::symlink(dir.path().join("target.appa"), &link).expect("links");
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || sender.send((read_trace(&fifo).ok(), read_trace(&link).ok())));
        assert_eq!(
            receiver.recv_timeout(std::time::Duration::from_secs(10)),
            Ok((None, Some("mcp/files/read {}\n".to_string())))
        );
    }

    /// A FIFO named like a trace is never collected for reading: the walk passes over it, and
    /// naming it is refused.
    #[cfg(unix)]
    #[test]
    fn collection_takes_no_fifo() {
        let tree = tempfile::tempdir().expect("a temp dir");
        std::fs::write(tree.path().join("a.appa"), "").expect("the trace writes");
        let fifo = tree.path().join("pipe.appa");
        let raw = std::ffi::CString::new(fifo.clone().into_os_string().into_encoded_bytes()).expect("no NUL");
        assert_eq!(unsafe { libc::mkfifo(raw.as_ptr(), 0o600) }, 0);
        assert_eq!(
            collect(&[tree.path().to_path_buf()]),
            Ok(vec![tree.path().join("a.appa")])
        );
        assert!(collect(&[fifo]).is_err());
    }

    /// Two processes replaying the same trace first give it different roots, so runs that
    /// share a recorder's persistent store never meet on one dispatch key. Each child process
    /// is this test binary running only this test, printing its first root.
    #[test]
    fn the_same_trace_first_in_two_processes_gets_two_roots() {
        const CHILD: &str = "APPA_REPLAY_ROOT_CHILD";
        let trace = parsed("mcp/files/read {}\n").expect("the trace parses");
        if std::env::var_os(CHILD).is_some() {
            println!("\nroot={}", trace.root().0);
            return;
        }
        let first_root = || {
            let output = std::process::Command::new(std::env::current_exe().expect("the test binary"))
                .args([
                    "replay::tests::the_same_trace_first_in_two_processes_gets_two_roots",
                    "--exact",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .output()
                .expect("the child runs");
            assert!(output.status.success());
            String::from_utf8(output.stdout)
                .expect("UTF-8 output")
                .lines()
                .find_map(|line| line.strip_prefix("root=").map(str::to_owned))
                .expect("the child prints its root")
        };
        assert_ne!(first_root(), first_root());
    }

    /// A mismatch on a block with no remedy names the recorded cause.
    #[tokio::test]
    async fn an_unexpected_block_with_no_remedy_names_its_cause() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let runtime = runtime(
            &dir,
            "[[policy.tool]]\nname = \"mcp/files/read\"\nrequires = { attention = [\"blocked\"] }\ndelta = {}\n",
        );
        let trace = parsed("mcp/files/read {}\nexpect allow\n").expect("the trace parses");
        let root = trace.root();
        let report = run_trace(&runtime, &trace, root).await;
        let StepOutcome::Mismatch {
            cause: Some(cause),
            reasons,
            ..
        } = &report.steps[0].outcome
        else {
            panic!("the block mismatches with its cause: {:?}", report.steps[0].outcome);
        };
        assert_eq!(cause.tool, "mcp/files/read");
        assert!(matches!(cause.gaps.as_slice(), [gap] if gap.is_blocked()), "{cause:?}");
        assert_eq!((&cause.narrowing, cause.unanswerable.as_slice()), (&None, &[][..]));
        assert_eq!(reasons, &runtime.no_remedy_reasons(cause));
        assert_eq!(reasons.len(), 1, "{reasons:?}");
    }

    /// A mismatch on a block with a remedy carries the reasons the block displays, which are
    /// the lines its feedback lists under "Why:".
    #[tokio::test]
    async fn an_unexpected_block_with_a_remedy_carries_its_displayed_reasons() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let runtime = runtime(
            &dir,
            "[[policy.tool]]\nname = \"mcp/ops/wipe\"\nrequires = { attention = [\"signoff\"] }\ndelta = {}\n\n\
             [[policy.authority]]\nname = \"approver\"\n\n[policy.authority.permits]\nattention = [\"signoff\"]\n",
        );
        let trace = parsed("mcp/ops/wipe {}\nexpect deny\n").expect("the trace parses");
        let report = run_trace(&runtime, &trace, trace.root()).await;
        let StepOutcome::Mismatch {
            got: Got::Blocked(_),
            feedback: Some(_),
            cause: None,
            reasons,
            ..
        } = &report.steps[0].outcome
        else {
            panic!("the block mismatches: {:?}", report.steps[0].outcome);
        };
        // The same call in a fresh trajectory, through the embedded hook, shows its display.
        let actor = Actor {
            root: TrajectoryId("displayed".into()),
            child: None,
        };
        let start = HookEvent::SessionStart {
            root: actor.root.clone(),
            principal: None,
            address: None,
            title: None,
            launch: None,
            start: None,
            settings: Default::default(),
        };
        assert_eq!(hooks::handle(&runtime, start).await, HookDecision::Ack);
        let call = HookEvent::ToolCall {
            actor,
            call: ProposedCall {
                tool: "mcp/ops/wipe".into(),
                arguments: RawValue::from_string("{}".into()).expect("JSON"),
                cwd: None,
            },
            call_id: None,
            spawn: None,
            prompt: None,
            ruling: None,
            declares: None,
        };
        let Some(presentation) = hooks::handle_embedded(&runtime, call).await.presentation else {
            panic!("a block presents its display");
        };
        let [display] = presentation.display.as_slice() else {
            panic!("one display: {presentation:?}");
        };
        assert_eq!(reasons, &display.reasons);
        assert_eq!(reasons.len(), 1, "{reasons:?}");
    }

    /// Reasons count literal readers and never name them, though the cause holds them.
    #[tokio::test]
    async fn a_mismatch_names_no_literal_reader_in_its_reasons() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let runtime = runtime(
            &dir,
            "[[policy.tool]]\nname = \"mcp/files/read\"\ndelta = { audience = [\"bob@corp.example\"] }\n\n\
             [[policy.tool]]\nname = \"mcp/mail/send\"\nrequires = { audience = { contains = [\"alice@corp.example\"] } }\ndelta = {}\n",
        );
        let trace =
            parsed("mcp/files/read {}\nexpect allow\n\nmcp/mail/send {}\nexpect allow\n").expect("the trace parses");
        let report = run_trace(&runtime, &trace, trace.root()).await;
        let StepOutcome::Mismatch {
            cause: Some(cause),
            reasons,
            ..
        } = &report.steps[1].outcome
        else {
            panic!("the send mismatches with its cause: {:?}", report.steps[1].outcome);
        };
        let readers = ["alice@corp.example", "bob@corp.example"];
        let held = serde_json::to_string(cause).expect("a cause serializes");
        assert!(readers.iter().any(|reader| held.contains(reader)), "{held}");
        assert!(!reasons.is_empty());
        for reader in readers {
            assert!(reasons.iter().all(|reason| !reason.contains(reader)), "{reasons:?}");
        }
    }

    /// An allow that the step did not expect is the mismatch, decided before any result: the
    /// call closes as indeterminate, never as run, so nothing its result does can change the
    /// verdict and nothing it holds stays open.
    #[tokio::test]
    async fn an_unexpected_allow_mismatches_and_closes_the_call_unrun() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let runtime = runtime(&dir, "[[policy.tool]]\nname = \"mcp/files/read\"\ndelta = {}\n");
        let trace = parsed("mcp/files/read {}\nexpect deny\n").expect("the trace parses");
        let root = trace.root();
        let report = run_trace(&runtime, &trace, root.clone()).await;
        assert_eq!(report.verdict(), Verdict::Failed);
        assert_eq!(
            report.steps[0].outcome,
            StepOutcome::Mismatch {
                got: Got::Allowed,
                want: Expect::Deny,
                feedback: None,
                cause: None,
                reasons: Vec::new(),
            }
        );
        let closes: Vec<_> = runtime
            .audit(&root)
            .expect("the trajectory is audited")
            .into_iter()
            .filter_map(|entry| match entry.event {
                crate::api::AuditEvent::Closed { outcome } => Some(outcome),
                _ => None,
            })
            .collect();
        assert_eq!(closes, vec![crate::api::DispatchOutcome::Unknown]);
    }

    #[test]
    fn do_something_parses_with_its_requires_verbatim() {
        let trace =
            parsed("appa/do_something {\n  requires: {\"audience\": {\"contains\": [\"public\"]}}\n}\nexpect deny\n")
                .expect("the trace parses");
        let [step] = trace.steps.as_slice() else {
            panic!("one step: {:?}", trace.steps);
        };
        assert_eq!(
            (step.line, &step.tool, &step.check),
            (1, &StepTool::DoSomething, &Check::Expect(Expect::Deny))
        );
        assert_eq!(step.tool.to_string(), "appa/do_something");
        assert_eq!(step.tool.canonical(), None);
        assert_eq!(
            step.arguments.get(),
            r#"{"requires":{"audience": {"contains": ["public"]}}}"#
        );
    }

    #[test]
    fn a_trace_parses_into_steps_with_verbatim_arguments() {
        let trace = parsed(
            "# a comment\n\nmcp/files/read {\n  path: \"/etc/secrets\"\n}\nexpect allow\n\nmcp/mail/send {\n  to: \"x@other.com\"\n  count: 2\n  tags: [\"a\", \"b\"]\n}\nexpect sanitizer redactor\n\nmcp/files/list {}\nexpect authority\n\nhost/shell/drop {}\nexpect deny\n\nagent/kagent/wipe {}\nexpect authority hitl\n\nmcp/shop/refund {}\nexpect authority limit declined\n",
        )
        .expect("the trace parses");
        assert_eq!(trace.steps.len(), 6);
        let read = &trace.steps[0];
        assert_eq!(
            (read.line, read.tool.to_string(), &read.check),
            (3, "mcp/files/read".to_string(), &Check::Expect(Expect::Allow))
        );
        assert_eq!(read.arguments.get(), r#"{"path":"/etc/secrets"}"#);
        let email = &trace.steps[1];
        assert_eq!(
            (email.line, email.tool.to_string(), &email.check),
            (
                8,
                "mcp/mail/send".to_string(),
                &Check::Expect(Expect::Sanitizer(Some("redactor".into())))
            )
        );
        assert_eq!(
            email.arguments.get(),
            r#"{"to":"x@other.com","count":2,"tags":["a", "b"]}"#
        );
        assert_eq!(
            (trace.steps[2].arguments.get(), &trace.steps[2].check),
            ("{}", &Check::Expect(Expect::Authority(None)))
        );
        assert_eq!(trace.steps[3].check, Check::Expect(Expect::Deny));
        assert_eq!(
            trace.steps[4].check,
            Check::Expect(Expect::Authority(Some("hitl".into())))
        );
        assert_eq!(trace.steps[5].check, Check::Expect(Expect::Declined("limit".into())));
    }

    #[test]
    fn a_step_without_expect_is_observed() {
        let trace = parsed(
            "mcp/files/read {\n  path: \"/hr/a\"\n}\n\n# no expectation\nmcp/mail/send {}\nexpect deny\nmcp/web/fetch {}\nmcp/slack/post {\n  text: \"x\"\n}\n",
        )
        .expect("the trace parses");
        let checks: Vec<(usize, &Check)> = trace.steps.iter().map(|step| (step.line, &step.check)).collect();
        assert_eq!(
            checks,
            vec![
                (1, &Check::Observe),
                (6, &Check::Expect(Expect::Deny)),
                (8, &Check::Observe),
                (9, &Check::Observe),
            ]
        );
        assert_eq!(trace.steps[0].arguments.get(), r#"{"path":"/hr/a"}"#);
        assert_eq!(trace.steps[3].arguments.get(), r#"{"text":"x"}"#);
    }

    #[test]
    fn a_trace_can_select_the_withhold_remedy() {
        let trace = parsed("mcp/mail/send {}\nexpect withhold\n").expect("the trace parses");
        assert_eq!(trace.steps[0].check, Check::Expect(Expect::Withhold));
        assert!(Expect::Withhold.takes(&OfferKind::Withhold));
        assert!(!Expect::Allow.takes(&OfferKind::Withhold));
    }

    #[test]
    fn every_syntax_error_names_its_line() {
        let cases = [
            (
                "mcp/files/read {\n  path: \"a\"\n  path: \"b\"\n}\nexpect allow\n",
                3,
                "argument `path` is repeated",
            ),
            (
                "mcp/files/read {\n  path: secret\n}\nexpect allow\n",
                2,
                "argument `path` is not one JSON value",
            ),
            (
                "mcp/files/read {\n  path: \"a\"\n}\nexpect maybe\n",
                4,
                "expected `expect allow`",
            ),
            (
                "mcp/files/read {\n  path: \"a\"\n}\n\nresult \"x\"\n",
                5,
                "or the next tool call after the call at line 1",
            ),
            ("mcp/files/read {}\nRead {}\n", 2, "Read: a canonical tool starts with"),
            ("mcp/files/read {\n  path: \"a\"\n", 1, "is not closed with `}`"),
            ("expect allow\n", 1, "expected a tool call like `mcp/files/read {`"),
            (
                "mcp/files/read {\n  path: \"a\"\n}\nexpect allow\nresult \"x\"\n",
                5,
                "expected a tool call like `mcp/files/read {`",
            ),
            (
                "mcp/files/read { path: \"a\" }\nexpect allow\n",
                1,
                "each argument goes on its own line",
            ),
            (
                "appa/execute_remedy_plan {}\nexpect allow\n",
                1,
                "is the runtime's control tool",
            ),
            (
                "appa/other {}\nexpect allow\n",
                1,
                "the one `appa/` call a trace proposes is `appa/do_something`",
            ),
            (
                "appa/do_something {}\nexpect deny\n",
                1,
                "takes one argument, `requires`",
            ),
            (
                "appa/do_something {\n}\nexpect deny\n",
                1,
                "takes one argument, `requires`",
            ),
            (
                "appa/do_something {\n  requires: [\"public\"]\n}\nexpect deny\n",
                1,
                "`requires` is not an object",
            ),
            (
                "appa/do_something {\n  requires: {}\n  to: \"x\"\n}\nexpect deny\n",
                1,
                "found `to`",
            ),
            (
                "appa/do_something {\n  requires: {}\n}\nexpect authority hitl declined\n",
                4,
                "no authority is asked and none can decline",
            ),
            (
                "Read {}\nexpect allow\n",
                1,
                "Read: a canonical tool starts with mcp/, host/, agent/, or appa/",
            ),
            (
                "9Read {}\nexpect allow\n",
                1,
                "9Read: a canonical tool starts with mcp/, host/, agent/, or appa/",
            ),
            ("mcp//read {}\nexpect allow\n", 1, "segment \"\" is not [A-Za-z0-9_.-]+"),
            (
                "mcp/a__b/read {}\nexpect allow\n",
                1,
                "a namespace segment cannot contain __",
            ),
            (
                "mcp/files {}\nexpect allow\n",
                1,
                "a canonical tool is <family>/<namespace>/<tool>",
            ),
        ];
        for (text, line, detail) in cases {
            let error = parsed(text).expect_err(text);
            assert_eq!(error.line, line, "{text}");
            assert!(error.detail.contains(detail), "{text}: {}", error.detail);
            assert!(error.to_string().starts_with(&format!("t.appa:{line}: ")));
        }
    }

    #[test]
    fn a_block_describes_what_it_offers() {
        assert_eq!(Got::Allowed.to_string(), "allow");
        assert_eq!(Got::Blocked(BTreeSet::new()).to_string(), "deny");
        assert_eq!(
            Got::Blocked(BTreeSet::from([
                OfferKind::Sanitizer {
                    name: "redactor".into()
                },
                OfferKind::Authority {
                    names: vec!["cto".into(), "hitl".into()]
                },
            ]))
            .to_string(),
            "authority cto+hitl|sanitizer redactor"
        );
        assert_eq!(Got::Blocked(BTreeSet::from([OfferKind::Accept])).to_string(), "allow");
    }

    #[test]
    fn the_summary_selects_the_exit_code() {
        let ok = Summary {
            ok: 2,
            failed: 0,
            cannot_run: 0,
        };
        assert_eq!(ok.exit_code(), ExitCode::SUCCESS);
        assert_eq!(ok.to_string(), "2 files: 2 ok, 0 failed, 0 could not run");
        let failed = Summary {
            ok: 1,
            failed: 1,
            cannot_run: 0,
        };
        assert_eq!(failed.exit_code(), ExitCode::from(1));
        let incomplete = Summary {
            ok: 0,
            failed: 1,
            cannot_run: 1,
        };
        assert_eq!(incomplete.exit_code(), ExitCode::from(2));
    }

    #[test]
    fn rendering_prints_failures_then_one_line_per_file() {
        let reports = vec![
            TraceReport {
                path: PathBuf::from("leak.appa"),
                unopened: None,
                steps: vec![
                    StepReport {
                        line: 3,
                        tool: canonical("mcp/files/read"),
                        check: Check::Expect(Expect::Allow),
                        outcome: StepOutcome::Passed {
                            got: Got::Blocked(BTreeSet::from([OfferKind::Accept])),
                            taken: Some(taken(OfferKind::Accept)),
                        },
                        unanswered: Vec::new(),
                    },
                    StepReport {
                        line: 8,
                        tool: canonical("mcp/mail/send"),
                        check: Check::Expect(Expect::Deny),
                        outcome: StepOutcome::Mismatch {
                            got: Got::Blocked(BTreeSet::from([OfferKind::Sanitizer {
                                name: "redactor".into(),
                            }])),
                            want: Expect::Deny,
                            feedback: None,
                            cause: None,
                            reasons: Vec::new(),
                        },
                        unanswered: Vec::new(),
                    },
                ],
            },
            TraceReport {
                path: PathBuf::from("push.appa"),
                unopened: None,
                steps: vec![StepReport {
                    line: 1,
                    tool: canonical("host/shell/bash"),
                    check: Check::Expect(Expect::Authority(Some("hitl".into()))),
                    outcome: StepOutcome::Passed {
                        got: Got::Blocked(BTreeSet::from([OfferKind::Authority {
                            names: vec!["hitl".into()],
                        }])),
                        taken: Some(taken(OfferKind::Authority {
                            names: vec!["hitl".into()],
                        })),
                    },
                    unanswered: Vec::new(),
                }],
            },
        ];
        let mut out = Vec::new();
        let summary = render(&reports, false, &mut out).expect("renders");
        assert_eq!(
            String::from_utf8(out).expect("utf-8"),
            "leak.appa:8: mcp/mail/send: got sanitizer redactor, want deny\nFAIL  leak.appa\nok    push.appa\n\
             note: a stand-in answered 1 authority or sanitizer consult: it approves and returns values unchanged; \
             --live-remedies consults the bound parties\n2 files: 1 ok, 1 failed, 0 could not run\n"
        );
        assert_eq!(summary.exit_code(), ExitCode::from(1));

        let mut out = Vec::new();
        render(&reports, true, &mut out).expect("renders");
        let text = String::from_utf8(out).expect("utf-8");
        assert!(text.starts_with("ok    leak.appa:3 mcp/files/read allow (after accepting the narrowing)\n"));
        assert!(text.contains("ok    push.appa:1 host/shell/bash authority hitl (the stand-in approved for hitl)\n"));
    }

    fn taken(offer: OfferKind) -> Taken {
        let stood_in = match &offer {
            OfferKind::Accept | OfferKind::Withhold => Vec::new(),
            OfferKind::Authority { names } => names.clone(),
            OfferKind::Sanitizer { name } => vec![name.clone()],
        };
        Taken {
            offer,
            stood_in,
            rewritten: None,
        }
    }

    fn observed_report() -> Vec<TraceReport> {
        let step = |line, tool: &str, got, taken| StepReport {
            line,
            tool: canonical(tool),
            check: Check::Observe,
            outcome: StepOutcome::Observed { got, taken },
            unanswered: Vec::new(),
        };
        vec![
            TraceReport {
                path: PathBuf::from("obs.appa"),
                unopened: None,
                steps: vec![
                    step(
                        1,
                        "mcp/files/read",
                        Got::Blocked(BTreeSet::from([OfferKind::Accept])),
                        Some(taken(OfferKind::Accept)),
                    ),
                    step(5, "mcp/web/fetch", Got::Blocked(BTreeSet::new()), None),
                    StepReport {
                        line: 7,
                        tool: canonical("mcp/mail/send"),
                        check: Check::Expect(Expect::Allow),
                        outcome: StepOutcome::Mismatch {
                            got: Got::Blocked(BTreeSet::from([OfferKind::Authority {
                                names: vec!["hitl".into()],
                            }])),
                            want: Expect::Allow,
                            feedback: Some("ask hitl".into()),
                            cause: None,
                            reasons: Vec::new(),
                        },
                        unanswered: Vec::new(),
                    },
                ],
            },
            TraceReport {
                path: PathBuf::from("closed.appa"),
                unopened: Some("refused".into()),
                steps: Vec::new(),
            },
        ]
    }

    #[test]
    fn rendering_prints_every_observed_step() {
        let reports = observed_report();
        let mut out = Vec::new();
        let summary = render(&reports[..1], false, &mut out).expect("renders");
        assert_eq!(
            String::from_utf8(out).expect("utf-8"),
            "obs   obs.appa:1 mcp/files/read got allow (after accepting the narrowing)\nobs   obs.appa:5 mcp/web/fetch got deny\nobs.appa:7: mcp/mail/send: got authority hitl, want allow\n    ask hitl\nFAIL  obs.appa\n1 file: 0 ok, 1 failed, 0 could not run\n"
        );
        assert_eq!(summary.exit_code(), ExitCode::from(1));
    }

    #[test]
    fn json_prints_one_object_per_step_then_the_summary() {
        let mut out = Vec::new();
        let summary = render_json(&observed_report(), &mut out).expect("renders");
        let lines: Vec<serde_json::Value> = String::from_utf8(out)
            .expect("utf-8")
            .lines()
            .map(|line| serde_json::from_str(line).expect("each line is one JSON value"))
            .collect();
        assert_eq!(
            lines,
            vec![
                serde_json::json!({"file": "obs.appa", "line": 1, "tool": "mcp/files/read", "check": "observe",
                    "got": "allow", "offers": ["allow"], "taken": "allow", "answered_by": null, "rewritten": null, "outcome": "observed", "detail": null}),
                serde_json::json!({"file": "obs.appa", "line": 5, "tool": "mcp/web/fetch", "check": "observe",
                    "got": "deny", "offers": [], "taken": null, "answered_by": null, "rewritten": null, "outcome": "observed", "detail": null}),
                serde_json::json!({"file": "obs.appa", "line": 7, "tool": "mcp/mail/send", "check": "allow",
                    "got": "authority hitl", "offers": ["authority hitl"], "taken": null, "answered_by": null, "rewritten": null, "outcome": "mismatch",
                    "detail": null}),
                serde_json::json!({"file": "closed.appa", "line": null, "tool": null, "check": null, "got": null,
                    "offers": [], "taken": null, "answered_by": null, "rewritten": null, "outcome": "cannot_run", "detail": "refused"}),
                serde_json::json!({"summary": {"ok": 0, "failed": 1, "cannot_run": 1}}),
            ]
        );
        assert_eq!(summary.exit_code(), ExitCode::from(2));
    }
}
