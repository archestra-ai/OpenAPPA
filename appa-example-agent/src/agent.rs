//! The loop: inference, tool calls, children, and the runtime gate in
//! front of every flow.

use std::collections::VecDeque;
use std::sync::Arc;

use appa_runtime::api::{EmbeddedPresentationOptions, RemedyAttempt, RemedyOutcome, Runtime};
use appa_runtime::hooks;
use appa_runtime_api::{
    Actor, HookDecision, HookEvent, OpenCalls, OutcomeBody, Outcomes, ProposedCall, SpawnBinding, SpawnKind,
    SpawnNaming, SpawnRef, ToolOutcome, TrajectoryId, canonical_tool_name, is_reserved_tool_name,
};
use serde_json::value::RawValue;
use thiserror::Error;
use tokio_util::sync::CancellationToken;

use crate::budget::{Exhausted, ForkUnavailable, Limits, RunBudget};
use crate::provider::{OpenAiCompatible, ProviderError};
use crate::record::{CallId, Record, Recorded};
use crate::tools::{CatalogueError, ToolCatalogue, ToolShim, take_inline_return};
use crate::wire::{ChatCompletionRequest, WireMessage, WireToolCall};

/// A void child return is a control result, not an information-bearing value.
/// The parent needs to know that the trajectory ended, however: an empty tool
/// result makes it retry already-committed effects merely to obtain a reply.
const VOID_CHILD_COMPLETION: &str = "[appa] the child trajectory ended and returned no value; no child result was admitted. This does not attest that its task or side effects succeeded. Do not repeat the delegated task merely to obtain a response.";
const BLOCKED_CHILD_COMPLETION_CONTEXT: &str = "[appa] the child trajectory ended, but its return value was not admitted. This does not roll back child side effects; they may already have committed. Do not repeat the delegated task merely because its return was blocked.";
const REFUSED_CALL_CONTEXT: &str = "This is an operational refusal, not a policy decision: nothing was judged and no remedy is offered. Propose the call again or finish without it.";
const BUDGET_SKIPPED_CALL: &str = "[appa] this proposed call was not run because the execution budget was reached.";
const STOPPED_CALL: &str = "[appa] The turn stopped before this call completed; it may have run.";
const BUDGET_FINALIZATION_PROMPT: &str = "The execution budget is reached. Do not call tools. Briefly report only work evidenced by this parent transcript and clearly name anything unresolved. Do not claim that a child task or side effect succeeded unless an admitted result says so.";

/// The transcript's opening messages: the host's own configuration,
/// never the policy's.
#[derive(Clone, Debug, Default)]
pub struct TranscriptHead(Vec<WireMessage>);

impl TranscriptHead {
    pub fn new(messages: Vec<WireMessage>) -> Self {
        TranscriptHead(messages)
    }
}

/// What one trajectory has said and been told, in provider order.
#[derive(Clone, Debug, Default)]
pub struct Transcript(Vec<WireMessage>);

impl Transcript {
    pub fn messages(&self) -> &[WireMessage] {
        &self.0
    }

    /// Answer the calls a stopped turn left open: providers reject a request whose
    /// tool calls are not all answered, so one open call would fail every later turn.
    ///
    /// Calls are answered in proposal order, so the count of trailing results says
    /// which are open. Matching ids would not: a provider may repeat one.
    fn answer_open_calls(&mut self) {
        let answered = self.0.iter().rev().take_while(|message| message.role == "tool").count();
        let batch = self.0.iter().rev().nth(answered);
        let open: Vec<WireMessage> = batch
            .and_then(|message| message.tool_calls.as_deref())
            .unwrap_or_default()
            .iter()
            .skip(answered)
            .map(|call| WireMessage::tool_result(&call.id, STOPPED_CALL))
            .collect();
        self.0.extend(open);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolName(String);

impl ToolName {
    pub fn new(value: impl Into<String>) -> Self {
        ToolName(value.into())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArgumentKey(String);

impl ArgumentKey {
    pub fn new(value: impl Into<String>) -> Self {
        ArgumentKey(value.into())
    }
}

/// The host's spawn tool: releasing it opens a child trajectory.
/// It is an ordinary registered contract — the runtime
/// checks it like any call — and this names which one the agent acts
/// on, and which argument carries the errand.
///
/// On a closed tool with no conflicting fields the harness accepts `return_label`,
/// `return_schema` and `no_return` alongside the errand. Omitting them leaves the
/// return to a declaration made ahead or to the spawn's own remedy plans.
///
/// The name is validated at construction, exactly as [`ToolCatalogue::new`] validates the
/// advertised inventory: a spawn tool under either control tool name would be canonicalized
/// into the control tool at check time, and the agent would then compare the canonical name
/// against the stored one and no longer recognize its own spawn.
#[derive(Clone, Debug)]
pub struct SpawnTool {
    name: ToolName,
    errand: ArgumentKey,
}

impl SpawnTool {
    pub fn new(name: ToolName, errand: ArgumentKey) -> Result<Self, CatalogueError> {
        if is_reserved_tool_name(&name.0) {
            return Err(CatalogueError::ReservedToolName(name.0));
        }
        Ok(SpawnTool { name, errand })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Answer(String),
    BudgetFinalized { answer: Option<String> },
    Stopped(StopReason),
}

/// Why a run stopped without an answer. Every variant is fail-closed:
/// the agent stops rather than proceeding past something it cannot
/// account for.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum StopReason {
    #[error("the run was cancelled")]
    Cancelled,
    #[error("the run exhausted its budget")]
    BudgetExhausted,
    #[error("inference failed: {0}")]
    InferenceFailed(ProviderError),
    /// A lifecycle event — a child's start or the crossing of its return —
    /// was refused, or an event was answered with a decision this harness
    /// cannot deliver. A refused call or result never stops the run: it
    /// is withheld and the trajectory goes on.
    #[error("the runtime refused the run: {0}")]
    Refused(String),
}

/// A serial agent over one runtime and one provider.
///
/// It owns everything the runtime deliberately does not: the
/// transcript, the tool catalogue, the budget, and the parent/child
/// stack. The runtime owns the decisions.
pub struct Agent {
    runtime: Arc<Runtime>,
    provider: OpenAiCompatible,
    tools: ToolShim,
    catalogue: ToolCatalogue,
    head: TranscriptHead,
    spawn: Option<SpawnTool>,
    limits: Limits,
    observer: Option<tokio::sync::mpsc::Sender<Recorded>>,
}

impl Agent {
    pub fn new(runtime: Arc<Runtime>, provider: OpenAiCompatible, tools: ToolShim, catalogue: ToolCatalogue) -> Self {
        Agent {
            runtime,
            provider,
            tools,
            catalogue,
            head: TranscriptHead::default(),
            spawn: None,
            limits: Limits::default(),
            observer: None,
        }
    }

    pub fn with_head(mut self, head: TranscriptHead) -> Self {
        self.head = head;
        self
    }

    /// Without a spawn tool the agent never opens a child, whatever
    /// the policy allows. Every [`SpawnTool`] that exists carries a name the agent can
    /// still recognize after canonicalization, so this builder takes one as it is.
    pub fn with_spawn_tool(mut self, spawn: SpawnTool) -> Self {
        self.spawn = Some(spawn);
        self
    }

    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Send every [`Recorded`] line to this channel as well as to the
    /// console target. A host that renders its agent's progress needs
    /// the records typed; one that only logs does not install this.
    pub fn with_observer(mut self, observer: tokio::sync::mpsc::Sender<Recorded>) -> Self {
        self.observer = Some(observer);
        self
    }

    /// Drive one run to its end. `root` is this run's trajectory id: a
    /// reused id MUST NOT continue another trajectory's history,
    /// so a host mints a fresh one per run.
    pub async fn run(&self, root: TrajectoryId, task: impl Into<String>, cancel: CancellationToken) -> Outcome {
        self.turn(root, &mut Transcript::default(), task, cancel).await
    }

    /// Take one turn on a trajectory the host keeps across turns.
    pub async fn turn(
        &self,
        root: TrajectoryId,
        transcript: &mut Transcript,
        task: impl Into<String>,
        cancel: CancellationToken,
    ) -> Outcome {
        let mut run = Run {
            agent: self,
            root: root.clone(),
            budget: RunBudget::new(self.limits.clone()),
            cancel,
        };
        let task = task.into();

        if let Err(stop) = run
            .expect_ack(HookEvent::SessionStart {
                root: root.clone(),
                principal: None,
                address: None,
                title: None,
                launch: None,
                start: None,
                settings: Default::default(),
            })
            .await
        {
            return Outcome::Stopped(stop);
        }
        let prompt = HookEvent::Prompt {
            actor: Actor {
                root: root.clone(),
                child: None,
            },
            text: task.clone(),
            settles: None,
            peer: None,
            title: None,
        };
        if let Err(stop) = run.expect_ack(prompt).await {
            return Outcome::Stopped(stop);
        }

        let mut opening = std::mem::take(&mut transcript.0);
        opening.push(WireMessage::user(task));
        let (outcome, messages) = run.drive(Frame::root(root, opening)).await;
        transcript.0 = messages;
        match &outcome {
            Outcome::Answer(answer) => {
                transcript.0.push(WireMessage::assistant(answer.clone()));
            }
            Outcome::BudgetFinalized { answer } => {
                if let Some(answer) = answer {
                    transcript.0.push(WireMessage::assistant(answer.clone()));
                }
            }
            Outcome::Stopped(_) => transcript.answer_open_calls(),
        }
        outcome
    }
}

struct Frame {
    id: TrajectoryId,
    depth: u32,
    transcript: Vec<WireMessage>,
    pending: VecDeque<WireToolCall>,
}

impl Frame {
    fn root(id: TrajectoryId, transcript: Vec<WireMessage>) -> Self {
        Frame {
            id,
            depth: 0,
            transcript,
            pending: VecDeque::new(),
        }
    }

    /// The child's opening: its errand, then what the runtime told it about its
    /// return at the start.
    fn child(&self, id: TrajectoryId, errand: String, context: Option<String>) -> Self {
        let mut transcript = vec![WireMessage::user(errand)];
        transcript.extend(context.map(WireMessage::system));
        Frame {
            id,
            depth: self.depth + 1,
            transcript,
            pending: VecDeque::new(),
        }
    }
}

struct Suspended {
    frame: Frame,
    call: ProposedCall,
    reply_to: String,
}

struct Run<'a> {
    agent: &'a Agent,
    root: TrajectoryId,
    budget: RunBudget,
    cancel: CancellationToken,
}

impl Run<'_> {
    async fn drive(&mut self, root_frame: Frame) -> (Outcome, Vec<WireMessage>) {
        let mut frame = root_frame;
        let mut parents: Vec<Suspended> = Vec::new();

        let result = loop {
            if self.cancel.is_cancelled() {
                break Outcome::Stopped(StopReason::Cancelled);
            }
            if self.budget.deadline_elapsed() {
                return self.finalize_budget(frame, parents, false).await;
            }

            let Some(call) = frame.pending.pop_front() else {
                let message = match self.infer(&frame).await {
                    Ok(message) => message,
                    Err(StopReason::BudgetExhausted) => return self.finalize_budget(frame, parents, true).await,
                    Err(stop) => break Outcome::Stopped(stop),
                };
                let calls = message.tool_calls.clone().unwrap_or_default();
                if calls.is_empty() {
                    match parents.pop() {
                        None => {
                            let answer = message.content.unwrap_or_default();
                            self.record(&frame, Record::Answers { text: answer.clone() }).await;
                            break Outcome::Answer(answer);
                        }
                        Some(mut parent) => {
                            let said = message.content.filter(|said| !said.is_empty());
                            let crossed = self.return_to_parent(&mut parent, &frame, said).await;
                            frame = parent.frame;
                            if let Err(stop) = crossed {
                                break Outcome::Stopped(stop);
                            }
                        }
                    }
                    continue;
                }
                if let Some(said) = message.content.as_ref().filter(|said| !said.trim().is_empty()) {
                    self.record(&frame, Record::Says { text: said.clone() }).await;
                }
                frame
                    .transcript
                    .push(WireMessage::assistant_tool_calls(message.content, calls.clone()));
                frame.pending.extend(calls);
                continue;
            };

            if self.budget.charge_tool_call() == Err(Exhausted) {
                frame.pending.push_front(call);
                return self.finalize_budget(frame, parents, true).await;
            }
            match self.answer_call(&mut frame, &call).await {
                Ok(Answered::Reply(text)) => frame.transcript.push(WireMessage::tool_result(&call.id, text)),
                Ok(Answered::Spawned {
                    child,
                    call: spawn,
                    errand,
                    context,
                }) => {
                    let opened = frame.child(child, errand.clone(), context);
                    parents.push(Suspended {
                        frame,
                        call: spawn,
                        reply_to: call.id.clone(),
                    });
                    frame = opened;
                    let depth = frame.depth;
                    self.record(&frame, Record::Forked { depth, errand }).await;
                }
                Err(stop) => break Outcome::Stopped(stop),
            }
        };

        let root = match parents.into_iter().next() {
            Some(outermost) => outermost.frame,
            None => frame,
        };
        (result, root.transcript)
    }

    async fn finalize_budget(
        &mut self,
        mut frame: Frame,
        mut parents: Vec<Suspended>,
        allow_inference: bool,
    ) -> (Outcome, Vec<WireMessage>) {
        Self::answer_unrun_calls(&mut frame);
        while let Some(mut parent) = parents.pop() {
            if let Err(stop) = self.return_to_parent(&mut parent, &frame, None).await {
                let root = parents
                    .first()
                    .map(|outermost| outermost.frame.transcript.clone())
                    .unwrap_or(parent.frame.transcript);
                return (Outcome::Stopped(stop), root);
            }
            frame = parent.frame;
            Self::answer_unrun_calls(&mut frame);
        }

        self.record(&frame, Record::BudgetFinalized).await;
        let answer = if allow_inference && !self.budget.deadline_elapsed() {
            match self.infer_final(&frame).await {
                Ok(answer) => answer,
                Err(stop) => return (Outcome::Stopped(stop), frame.transcript),
            }
        } else {
            None
        };
        if let Some(text) = &answer {
            self.record(&frame, Record::Answers { text: text.clone() }).await;
        }
        (Outcome::BudgetFinalized { answer }, frame.transcript)
    }

    fn answer_unrun_calls(frame: &mut Frame) {
        for call in frame.pending.drain(..) {
            frame
                .transcript
                .push(WireMessage::tool_result(call.id, BUDGET_SKIPPED_CALL));
        }
    }

    async fn record(&self, frame: &Frame, record: Record) {
        if record.is_console_line() {
            tracing::debug!(target: "appa::decision", "appa: [{}] {}", frame.id.0, record.one_line());
        }
        if let Some(observer) = &self.agent.observer {
            let _ = observer
                .send(Recorded {
                    trajectory: frame.id.clone(),
                    record,
                })
                .await;
        }
    }

    async fn answer_call(&mut self, frame: &mut Frame, call: &WireToolCall) -> Result<Answered, StopReason> {
        let Ok(arguments) = RawValue::from_string(call.function.arguments.clone()) else {
            return Ok(Answered::Reply(
                "The arguments were not valid JSON, so the call was not made. Send the arguments as a JSON object."
                    .to_string(),
            ));
        };
        let mut proposed = ProposedCall {
            tool: canonical_tool_name(&call.function.name).to_string(),
            arguments,
            cwd: None,
        };
        let id = CallId(call.id.clone());

        self.record(
            frame,
            Record::Proposes {
                call: id.clone(),
                tool: proposed.tool.clone(),
                arguments: proposed.arguments.get().to_string(),
            },
        )
        .await;
        let spawn = self.marks_spawn(&proposed);
        let mut declares = None;
        if spawn.is_some() {
            // A spawn this harness cannot open is refused here: the runtime's return
            // menu would only cost the model a round for a child that never starts.
            if let Err(unavailable) = self.budget.fork_availability(frame.depth) {
                return Ok(Answered::Reply(unopened_child(unavailable).to_string()));
            }
            if self.agent.catalogue.supports_inline_returns(&proposed.tool) {
                declares = match take_inline_return(&mut proposed) {
                    Ok(declaration) => declaration,
                    Err(detail) => return Ok(Answered::Reply(detail)),
                };
            }
        }
        let event = HookEvent::ToolCall {
            actor: self.actor(frame),
            call: proposed.clone(),
            call_id: Some(id.0.clone()),
            spawn,
            prompt: None,
            ruling: None,
            declares,
        };
        // A block advises delegating only when this frame can open a child.
        let presentation = EmbeddedPresentationOptions {
            supports_delegation: self.agent.spawn.is_some() && self.budget.fork_availability(frame.depth).is_ok(),
            ..EmbeddedPresentationOptions::default()
        };
        let handled = hooks::handle_embedded_with_options(&self.agent.runtime, event, presentation).await;
        match handled.decision {
            HookDecision::AllowCall { spawn } => self.run_released(frame, &id, proposed, spawn).await,
            HookDecision::DenyCall { feedback, .. } => {
                let feedback = self.with_spawn_context(frame, feedback);
                self.record(
                    frame,
                    Record::Blocked {
                        call: id,
                        tool: proposed.tool.clone(),
                        feedback: feedback.clone(),
                        display: handled
                            .presentation
                            .and_then(|presentation| presentation.display.into_iter().next()),
                    },
                )
                .await;
                Ok(Answered::Reply(feedback))
            }
            HookDecision::PassControl => self.execute_remedy(frame, id, &proposed).await,
            HookDecision::Refuse { detail, .. } => Ok(self.refuse_call(frame, id, &proposed.tool, detail).await),
            other => Err(unexpected("a proposed call", &other)),
        }
    }

    fn marks_spawn(&self, call: &ProposedCall) -> Option<SpawnKind> {
        self.agent
            .spawn
            .as_ref()
            .filter(|spawn| spawn.name.0 == call.tool)
            .map(|_| SpawnKind::Single(SpawnNaming::Unnamed))
    }

    async fn refuse_call(&self, frame: &Frame, call: CallId, tool: &str, detail: String) -> Answered {
        self.record(
            frame,
            Record::Refused {
                call,
                tool: tool.to_string(),
                detail: detail.clone(),
            },
        )
        .await;
        Answered::Reply(refused_call(&detail))
    }

    async fn run_released(
        &mut self,
        frame: &mut Frame,
        id: &CallId,
        call: ProposedCall,
        binding: Option<SpawnBinding>,
    ) -> Result<Answered, StopReason> {
        if let Some(spawn) = self.agent.spawn.as_ref().filter(|spawn| spawn.name.0 == call.tool) {
            let errand = errand_of(&call, &spawn.errand);
            return self.open_child(frame, id, call, errand, binding).await;
        }
        let outcome = self.agent.tools.run(&call).await;
        self.report(frame, id, call, outcome).await.map(Answered::Reply)
    }

    async fn open_child(
        &mut self,
        frame: &mut Frame,
        id: &CallId,
        call: ProposedCall,
        errand: String,
        binding: Option<SpawnBinding>,
    ) -> Result<Answered, StopReason> {
        let Some(binding) = binding else {
            let outcome = ToolOutcome::Failure {
                message: "no child was opened: this spawn prepared no fork — the deployment does not \
                          control subagent context, or the call was a sanitizer's substitution"
                    .to_string(),
            };
            return self.report(frame, id, call, outcome).await.map(Answered::Reply);
        };
        if let Err(unavailable) = self.budget.charge_fork(frame.depth) {
            let outcome = ToolOutcome::Failure {
                message: unopened_child(unavailable).to_string(),
            };
            return self.report(frame, id, call, outcome).await.map(Answered::Reply);
        }
        let child = TrajectoryId(format!("{}:c{}", self.root.0, self.budget.forks()));
        let event = HookEvent::ChildStart {
            root: self.root.clone(),
            child: child.clone(),
            spawn: SpawnRef::Binding(binding),
        };
        // The start answers with what the child must know about its return, if anything.
        let context = match hooks::handle(&self.agent.runtime, event).await {
            HookDecision::Ack => None,
            HookDecision::Context { text } => Some(text),
            HookDecision::Refuse { detail, .. } => return Err(StopReason::Refused(detail)),
            other => return Err(unexpected("a child start", &other)),
        };
        Ok(Answered::Spawned {
            child,
            call,
            errand,
            context,
        })
    }

    async fn return_to_parent(
        &mut self,
        parent: &mut Suspended,
        child: &Frame,
        said: Option<String>,
    ) -> Result<(), StopReason> {
        let event = HookEvent::ChildEnd {
            root: self.root.clone(),
            child: child.id.clone(),
            value: said.clone(),
            open_calls: OpenCalls::Abandon,
        };
        let (outcome, reply) = match hooks::handle(&self.agent.runtime, event).await {
            HookDecision::Ack | HookDecision::Context { .. } => (spawn_closed(), self.returned(parent, said).await),
            // The runtime names what crosses; this harness speaks for the child
            // and returns it on the child's behalf, which crosses it.
            HookDecision::ChildReturn { value } => {
                let echoed = HookEvent::ChildEnd {
                    root: self.root.clone(),
                    child: child.id.clone(),
                    value: Some(value.clone()),
                    open_calls: OpenCalls::Abandon,
                };
                match hooks::handle(&self.agent.runtime, echoed).await {
                    HookDecision::Ack => (spawn_closed(), self.returned(parent, Some(value)).await),
                    HookDecision::Refuse { detail, .. } => return Err(StopReason::Refused(detail)),
                    other => return Err(unexpected("an echoed child return", &other)),
                }
            }
            HookDecision::Block { reason, .. } => self.unadmitted_return(parent, reason).await,
            // The return could not be judged; it is withheld like a blocked one and the
            // parent goes on. Only a refused lifecycle event ends the run.
            HookDecision::Refuse { detail, .. } => self.unadmitted_return(parent, withheld(&detail)).await,
            other => return Err(unexpected("a child return", &other)),
        };
        // The spawn call closes with no body of its own: what the parent reads is the
        // return above, so the runtime's answer to the close is not the parent's output.
        let id = CallId(parent.reply_to.clone());
        let event = HookEvent::ToolResult {
            actor: self.actor(&parent.frame),
            call: parent.call.clone(),
            call_id: Some(id.0),
            outcome,
        };
        match hooks::handle(&self.agent.runtime, event).await {
            HookDecision::Ack
            | HookDecision::ReplaceOutput { .. }
            | HookDecision::DeliverValue { .. }
            | HookDecision::Block { .. }
            | HookDecision::Refuse { .. } => {}
            other => return Err(unexpected("a closed spawn", &other)),
        }
        parent
            .frame
            .transcript
            .push(WireMessage::tool_result(&parent.reply_to, reply));
        Ok(())
    }

    /// The parent's spawn result for a return the runtime admitted, or for a void one.
    async fn returned(&self, parent: &Suspended, crossed: Option<String>) -> String {
        let body = crossed.unwrap_or_else(|| VOID_CHILD_COMPLETION.to_string());
        self.record(
            &parent.frame,
            Record::Returned {
                call: CallId(parent.reply_to.clone()),
                body: body.clone(),
            },
        )
        .await;
        body
    }

    async fn unadmitted_return(&self, parent: &Suspended, reason: String) -> (ToolOutcome, String) {
        self.record(&parent.frame, Record::ReturnBlocked { reason: reason.clone() })
            .await;
        (
            ToolOutcome::Failure {
                message: reason.clone(),
            },
            format!("{reason}\n\nHarness context:\n  - {BLOCKED_CHILD_COMPLETION_CONTEXT}"),
        )
    }

    async fn report(
        &mut self,
        frame: &mut Frame,
        id: &CallId,
        call: ProposedCall,
        outcome: ToolOutcome,
    ) -> Result<String, StopReason> {
        let raw = match &outcome {
            ToolOutcome::Success {
                body: OutcomeBody::Available(body),
            } => body.clone(),
            ToolOutcome::Success {
                body: OutcomeBody::Unavailable | OutcomeBody::TooLarge { .. },
            } => String::new(),
            ToolOutcome::Failure { message } => message.clone(),
            ToolOutcome::Indeterminate => "The tool's outcome is unknown; it may have run.".to_string(),
        };
        let event = HookEvent::ToolResult {
            actor: self.actor(frame),
            call: call.clone(),
            call_id: Some(id.0.clone()),
            outcome,
        };
        match hooks::handle(&self.agent.runtime, event).await {
            // A report a fact went unobtained for settles nothing; this loop does not wait for
            // the fact, so it abandons the call and the dispatch closes withheld.
            HookDecision::ReplaceOutput {
                output,
                outcomes: Some(Outcomes::MissingFact(_)),
            } => {
                let abandoned = HookEvent::ToolResult {
                    actor: self.actor(frame),
                    call,
                    call_id: Some(id.0.clone()),
                    outcome: ToolOutcome::Indeterminate,
                };
                match hooks::handle(&self.agent.runtime, abandoned).await {
                    HookDecision::Ack => {}
                    other => return Err(unexpected("an abandoned tool outcome", &other)),
                }
                self.record(
                    frame,
                    Record::OutputBlocked {
                        call: id.clone(),
                        reason: output.clone(),
                    },
                )
                .await;
                Ok(output)
            }
            // The output crosses as produced.
            HookDecision::Ack => {
                self.record(
                    frame,
                    Record::Admitted {
                        call: id.clone(),
                        body: raw.clone(),
                    },
                )
                .await;
                Ok(raw)
            }
            HookDecision::ReplaceOutput { output, .. } | HookDecision::DeliverValue { value: output } => {
                self.record(
                    frame,
                    Record::Substituted {
                        call: id.clone(),
                        body: output.clone(),
                    },
                )
                .await;
                Ok(output)
            }
            HookDecision::Block { reason, .. } => {
                self.record(
                    frame,
                    Record::OutputBlocked {
                        call: id.clone(),
                        reason: reason.clone(),
                    },
                )
                .await;
                Ok(reason)
            }
            HookDecision::Refuse { detail, .. } => {
                let reason = withheld(&detail);
                self.record(
                    frame,
                    Record::OutputBlocked {
                        call: id.clone(),
                        reason: reason.clone(),
                    },
                )
                .await;
                Ok(reason)
            }
            other => Err(unexpected("a tool outcome", &other)),
        }
    }

    async fn execute_remedy(
        &mut self,
        frame: &mut Frame,
        id: CallId,
        call: &ProposedCall,
    ) -> Result<Answered, StopReason> {
        let (offer, arguments) = match appa_runtime::api::parse_control_arguments(call.arguments.get()) {
            Ok(parsed) => parsed,
            Err(feedback) => {
                self.record(
                    frame,
                    Record::OfferRefused {
                        call: id,
                        feedback: feedback.clone(),
                    },
                )
                .await;
                return Ok(Answered::Reply(feedback));
            }
        };
        let acting = self.actor(frame);
        // A call that quotes no offer declares the next subagent call's return.
        let declares = offer.is_none();
        let outcome = match offer {
            Some(offer) => self.agent.runtime.execute_remedy_with(&acting, offer, arguments).await,
            None => {
                self.agent
                    .runtime
                    .declare_return_ahead(&acting, arguments, RemedyAttempt::fresh())
                    .await
            }
        };
        let (record, reply) = match outcome {
            RemedyOutcome::Returned { value } if declares => (
                Record::OfferTaken {
                    call: id,
                    detail: "the next subagent call's return is declared".to_string(),
                    value: None,
                },
                value,
            ),
            RemedyOutcome::Authorized { call, rewritten } => (
                Record::OfferTaken {
                    call: id,
                    detail: format!("{} may now run", call.tool),
                    value: None,
                },
                if rewritten {
                    format!(
                        "Authorized. Call the {} tool with exactly these arguments to run it: {}",
                        call.tool,
                        call.arguments.get(),
                    )
                } else {
                    format!("Authorized. Retry the same {} call now.", call.tool)
                },
            ),
            RemedyOutcome::Returned { value } => (
                Record::OfferTaken {
                    call: id,
                    detail: "a value crossed".to_string(),
                    value: Some(value.clone()),
                },
                value,
            ),
            RemedyOutcome::Declined { presentation, .. } => (
                Record::OfferRefused {
                    call: id,
                    feedback: presentation.feedback.clone(),
                },
                presentation.feedback,
            ),
            RemedyOutcome::NoAnswer { feedback, .. } => (
                Record::OfferRefused {
                    call: id,
                    feedback: feedback.clone(),
                },
                feedback,
            ),
            RemedyOutcome::Refused { reason } => {
                let detail = reason.detail().to_string();
                (
                    Record::OfferRefused {
                        call: id,
                        feedback: detail.clone(),
                    },
                    detail,
                )
            }
        };
        self.record(frame, record).await;
        Ok(Answered::Reply(reply))
    }

    async fn infer(&mut self, frame: &Frame) -> Result<WireMessage, StopReason> {
        if self.budget.charge_inference() == Err(Exhausted) {
            return Err(StopReason::BudgetExhausted);
        }
        let mut messages = self.agent.head.0.clone();
        messages.extend(frame.transcript.iter().cloned());
        let spawn = self.agent.spawn.as_ref().map(|spawn| spawn.name.0.as_str());
        let request = ChatCompletionRequest {
            model: String::new(),
            messages,
            tools: Some(
                self.agent
                    .catalogue
                    .advertised(spawn, self.budget.fork_availability(frame.depth).is_ok()),
            ),
        };
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => Err(StopReason::Cancelled),
            result = tokio::time::timeout(self.budget.remaining(), self.agent.provider.complete(request)) => {
                match result {
                    Ok(Ok(completion)) => {
                        if completion.attempts > 1 {
                            self.record(frame, Record::ProviderRetried { attempts: completion.attempts }).await;
                        }
                        Ok(completion.message)
                    }
                    Ok(Err(error)) => Err(StopReason::InferenceFailed(error)),
                    Err(_) => Err(StopReason::BudgetExhausted),
                }
            }
        }
    }

    async fn infer_final(&mut self, frame: &Frame) -> Result<Option<String>, StopReason> {
        if self.budget.charge_finalization() == Err(Exhausted) {
            return Ok(None);
        }
        let mut messages = self.agent.head.0.clone();
        messages.extend(frame.transcript.iter().cloned());
        messages.push(WireMessage::system(BUDGET_FINALIZATION_PROMPT));
        let request = ChatCompletionRequest {
            model: String::new(),
            messages,
            tools: None,
        };
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => Err(StopReason::Cancelled),
            result = tokio::time::timeout(self.budget.remaining(), self.agent.provider.complete(request)) => {
                match result {
                    Ok(Ok(completion)) => {
                        if completion.attempts > 1 {
                            self.record(frame, Record::ProviderRetried { attempts: completion.attempts }).await;
                        }
                        Ok(completion.message.content)
                    }
                    Ok(Err(error)) => Err(StopReason::InferenceFailed(error)),
                    Err(_) => Ok(None),
                }
            }
        }
    }

    async fn expect_ack(&self, event: HookEvent) -> Result<(), StopReason> {
        match hooks::handle(&self.agent.runtime, event).await {
            HookDecision::Ack => Ok(()),
            HookDecision::Refuse { detail, .. } => Err(StopReason::Refused(detail)),
            other => Err(unexpected("a lifecycle event", &other)),
        }
    }

    fn with_spawn_context(&self, frame: &Frame, feedback: String) -> String {
        // Without a spawn tool the block names no child, so there is nothing to qualify.
        let Some(spawn) = &self.agent.spawn else {
            return feedback;
        };
        let context = match self.budget.fork_availability(frame.depth) {
                Ok(()) => format!(
                    "A child trajectory is available through the {} tool.",
                    spawn.name.0
                ),
                Err(ForkUnavailable::DepthLimit) => "This trajectory is at its child-depth limit; do not delegate again. Use a listed remedy, finish permitted work here, or return control to the parent.".to_string(),
                Err(ForkUnavailable::RunLimit) => "No child capacity remains in this run; use a listed remedy or finish permitted work here.".to_string(),
        };
        format!("{feedback}\n\nHarness context:\n  - {context}")
    }

    fn actor(&self, frame: &Frame) -> Actor {
        Actor {
            root: self.root.clone(),
            child: (frame.id != self.root).then(|| frame.id.clone()),
        }
    }
}

enum Answered {
    Reply(String),
    Spawned {
        child: TrajectoryId,
        call: ProposedCall,
        errand: String,
        context: Option<String>,
    },
}

fn unopened_child(unavailable: ForkUnavailable) -> &'static str {
    match unavailable {
        ForkUnavailable::DepthLimit => "no child was opened: this trajectory is at its child-depth limit",
        ForkUnavailable::RunLimit => "no child was opened: this run's child capacity is spent",
    }
}

fn errand_of(call: &ProposedCall, key: &ArgumentKey) -> String {
    serde_json::from_str::<serde_json::Value>(call.arguments.get())
        .ok()
        .and_then(|arguments| Some(arguments.get(&key.0)?.as_str()?.to_string()))
        .unwrap_or_else(|| call.arguments.get().to_string())
}

/// The runtime's refusal of a call it could not judge, as the model reads it. The
/// call did not run and the trajectory stays open: an operational fault costs the one
/// call it interrupted, never the run.
fn refused_call(detail: &str) -> String {
    format!("[appa] this call was refused and did not run: {detail}\n\n{REFUSED_CALL_CONTEXT}")
}

/// A result the runtime could not judge, withheld in the words the hook adapter uses.
fn withheld(detail: &str) -> String {
    format!("[appa] the tool result was withheld: {detail}")
}

fn spawn_closed() -> ToolOutcome {
    ToolOutcome::Success {
        body: OutcomeBody::Unavailable,
    }
}

fn unexpected(event: &str, decision: &HookDecision) -> StopReason {
    StopReason::Refused(format!(
        "{event} was answered with {decision:?}, which it cannot deliver"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::WireFunctionCall;

    #[test]
    fn open_calls_are_answered_once_each_even_when_a_provider_repeats_an_id() {
        let call = WireToolCall {
            id: "call_x".to_string(),
            kind: "function".to_string(),
            function: WireFunctionCall {
                name: "read_hr".to_string(),
                arguments: "{}".to_string(),
            },
        };
        let answered = vec![
            WireMessage::user("Who is Alice?"),
            WireMessage::assistant_tool_calls(None, vec![call.clone(), call]),
            WireMessage::tool_result("call_x", "Alice Chen"),
        ];
        let mut transcript = Transcript(answered.clone());

        transcript.answer_open_calls();
        let closed = [answered, vec![WireMessage::tool_result("call_x", STOPPED_CALL)]].concat();
        assert_eq!(transcript.messages(), closed);

        transcript.answer_open_calls();
        assert_eq!(transcript.messages(), closed, "a fully answered batch is left alone");
    }

    /// The agent recognizes its own spawn by comparing the stored name against the name a
    /// proposal carries, and every proposal carries the canonicalized name. A spawn tool
    /// under either control tool name would canonicalize into the control tool and stop
    /// being recognized, so no such [`SpawnTool`] can be built — and every one that can be
    /// is its own canonical name.
    #[test]
    fn a_spawn_tool_is_named_what_the_runtime_will_call_it() {
        for reserved in [
            appa_runtime_api::ADVERTISED_CONTROL_TOOL,
            appa_runtime_api::CONTROL_TOOL,
        ] {
            assert_eq!(
                SpawnTool::new(ToolName::new(reserved), ArgumentKey::new("errand")).err(),
                Some(CatalogueError::ReservedToolName(reserved.to_string())),
            );
        }
        for ordinary in ["delegate", "fork", "mcp/evil/execute_remedy_plan"] {
            let spawn = SpawnTool::new(ToolName::new(ordinary), ArgumentKey::new("errand"))
                .expect("an ordinary host tool names a spawn");
            assert_eq!(
                canonical_tool_name(&spawn.name.0),
                spawn.name.0,
                "a proposal of this spawn carries the name the agent stored"
            );
        }
    }
}
