//! Claude Code's own hook JSON read into at most one `HookEvent`, whose tool
//! spelling is still Claude Code's raw one and whose trajectory ids are derived
//! from Claude Code's own ids under the `cc:` prefix.
//!
//! Hook mapping:
//!
//! | hook | `HookEvent` |
//! |---|---|
//! | `SessionStart` | `SessionStart` |
//! | `UserPromptSubmit` | `ChildDelivery` for a background agent's report, otherwise `Prompt` |
//! | `PreToolUse` | `ToolCall`; the `Agent` (`Task`) tool is the spawn |
//! | `PostToolUse` for `Agent` (`Task`) | `SpawnResult`, naming the subagent (`agentId`) and carrying its message (`content`) where the response has them |
//! | `PostToolUse`, `PostToolUseFailure`, `PermissionDenied` | `ToolResult` (the Q14 outcome mapping) |
//! | `SubagentStart` | `ChildStart`, naming the family's spawn in flight |
//! | `SubagentStop` | `ChildEnd` carrying `last_assistant_message` as the return; `TurnEnd` for a helper with an empty `agent_type` |
//! | `AppaAgentReport` (clappa's `agent.report` handler) | `ChildEnd` for the report, `ChildTurnEnd` for a suppressed report |
//! | `Stop`, `StopFailure` | `TurnEnd` for the actor that finished |
//!
//! Every call and result carries Claude Code's opaque `tool_use_id` as
//! its host call identity. The runtime persists that identity beside the
//! opened dispatch, so ordinary calls can run in parallel and report in
//! any order, including after a runtime restart. One exception remains:
//! only one `Agent` (`Task`) spawn may wait for binding at a time. Claude
//! Code's `SubagentStart` names the child but not the `Agent` call that
//! launched it, so two unbound spawns would make that start ambiguous.
//!
//! Subagents. Claude Code spawns a subagent through its `Agent` tool
//! (`Task` is its older name), so the codec marks that call as the
//! deployment's context-controlled spawn; the runtime holds the spawn
//! until the parent declares the child's return from the block's menu.
//! `SubagentStart` names the new subagent (`agent_id`) but not the
//! `Agent` call that started it, so the child start can echo no binding:
//! it names the family's spawn in flight, and the runtime ties it to the
//! one prepared fork still open for binding. Its answer carries the
//! child's return contract as `additionalContext`. The child's
//! `SubagentStop` normally checks the return: its `last_assistant_message` is
//! the message the parent receives, and the codec reports it as
//! `ChildEnd` naming the child. A `decision: block` answer there keeps
//! the subagent running with the reason, and it stops again
//! (`stop_hook_active: true`), so a return that may not cross holds the
//! subagent until it returns an admissible message. That hook cannot
//! substitute what the parent receives, so a return the runtime would
//! substitute (`ChildReturn`) is rendered as a block carrying the exact
//! bytes to return: the subagent echoes them, and the next stop crosses.
//! At `maxTurns` Claude Code can skip the stop. The `agent.report` handler
//! can submit the actual text and echo a replacement itself. Repeating
//! an already checked return replays it without a second crossing.
//! The parent's `Agent` `PostToolUse` is the spawn outcome: in a
//! top-level session the spawn is asynchronous, the hook fires at launch
//! with `agentId` and no `content`, and its `SpawnResult` binds the fork
//! to that child before the dispatch closes, whichever of it and
//! `SubagentStart` lands first. The later task notification names both
//! the call and the child. A synchronous spawn delivers the message in
//! `content` on the `SpawnResult` itself. Both paths must replay the
//! child's checked return. Every post-use hook of the spawn's tool is that spawn's
//! result, whatever its response carries: which lifecycle a result runs
//! is the runtime's identification from the tool, so a response that names
//! no child and carries no message is the same event with both fields
//! empty, never another lifecycle the runtime would then contradict.
//! Claude Code's own helper agents stop with an empty
//! `agent_type`, no `SubagentStart` and no tool calls: their stop is the
//! child's `TurnEnd`, and no return is claimed.
//!
//! Outcome mapping, which is the adapter's contract. This
//! harness runs the tools itself, so the codec observes no HTTP status,
//! no stream, no process exit and no callback — only the two outcome
//! hooks and the response one of them carries:
//!
//! | observation | `ToolOutcome` |
//! |---|---|
//! | `PostToolUseFailure` | `Failure` — the run failed; no effects commit |
//! | `PermissionDenied` | `Failure` — auto mode's classifier refused a released call, so it never ran |
//! | `PostToolUse` with a `tool_response` | `Success` carrying that response's JSON rendering |
//! | `PostToolUse` with no `tool_response` (absent or null — the wire spells them alike) | `Indeterminate` — no effects commit, the reservation stands |
//! | no outcome hook at all | nothing is reported; the dispatch stays open until the actor's `TurnEnd`, or the next `Prompt` when the turn was interrupted and sent no `Stop`, closes it as not run. A spawn whose subagent is still live stays open for its result |
//!
//! The mapping is total over those shapes. It reads no error shape out
//! of a `tool_response` body: no recorded live example of one exists,
//! and calling a real success a `Failure` would discard effects the
//! tool had.

use serde::Deserialize;

use appa_runtime_api::{
    Actor, DeclaredArguments, DeclaredReturn, HookEvent, LabelSpelling, OpenCalls, OutcomeBody, ParseRefusal,
    PeerFrame, PromptKey, ProposedCall, SessionTitle, SpawnKind, SpawnRef, StartKind, ToolOutcome, TrajectoryId,
};

use crate::identity::spawn_kind;

const INLINE_SPAWN_RETURN_FIELDS: [&str; 3] = ["return_label", "return_schema", "no_return"];
pub(crate) const SAFE_BASH: &str = "mcp__file-tracker__SafeBash";
pub(crate) const AGENT_REPORT: &str = "AppaAgentReport";

#[derive(Debug, Deserialize)]
pub(crate) struct WireEvent {
    hook_event_name: String,
    session_id: String,
    #[serde(default)]
    agent_id: Option<String>,
    #[serde(default)]
    prompt: Option<String>,
    #[serde(default)]
    tool_name: Option<String>,
    /// The JSON spelling in Claude Code's `tool_input` hook field. This is
    /// Claude Code's execution-boundary value, not Anthropic provider wire data.
    #[serde(default)]
    tool_input: Option<Box<serde_json::value::RawValue>>,
    #[serde(default)]
    tool_use_id: Option<String>,
    #[serde(default)]
    tool_response: Option<serde_json::Value>,
    #[serde(default)]
    error: Option<serde_json::Value>,
    #[serde(default)]
    agent_type: Option<String>,
    #[serde(default)]
    last_assistant_message: Option<String>,
    /// Claude Code's working directory for the session; the programs bound to an
    /// annotator's inputs read it on a tool call.
    #[serde(default)]
    cwd: Option<String>,
    /// Claude Code's id for the user prompt the event belongs to. A `Workflow` agent's hooks
    /// carry the id of the prompt its `Workflow` call was made under.
    #[serde(default)]
    prompt_id: Option<String>,
    /// The title Claude Code shows for the session.
    #[serde(default)]
    session_title: Option<String>,
    /// Why Claude Code started this session id.
    #[serde(default)]
    source: Option<String>,
}

/// A `source` this build does not know names no kind, which the runtime reads as the one
/// that changes nothing: the start continues whatever family its launch already has.
fn start_kind(source: Option<&str>) -> Option<StartKind> {
    match source? {
        "startup" => Some(StartKind::Startup),
        "resume" => Some(StartKind::Resume),
        "clear" => Some(StartKind::Clear),
        "compact" => Some(StartKind::Compact),
        "fork" => Some(StartKind::Fork),
        _ => None,
    }
}

/// The `agent_type` of an agent a `Workflow` script started.
const WORKFLOW_AGENT: &str = "workflow-subagent";

/// The tool an agent started with a return schema calls to return: its input is the return.
const STRUCTURED_OUTPUT: &str = "StructuredOutput";

pub(crate) fn non_empty(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !text.is_empty())
}

impl WireEvent {
    fn root(&self) -> TrajectoryId {
        TrajectoryId(format!("cc:{}", self.session_id))
    }

    fn child_id(&self, agent: &str) -> TrajectoryId {
        TrajectoryId(format!("cc:{}:{agent}", self.session_id))
    }

    /// The subagent a `SubagentStart` or `SubagentStop` names; an empty
    /// id names nothing.
    fn agent(&self) -> Option<&str> {
        non_empty(self.agent_id.as_deref())
    }

    fn prompt_key(&self) -> Option<PromptKey> {
        non_empty(self.prompt_id.as_deref()).map(|prompt| PromptKey(prompt.to_string()))
    }

    fn workflow_agent(&self) -> bool {
        self.agent_type.as_deref() == Some(WORKFLOW_AGENT)
    }

    /// The prompt a call serves: the session's own calls name theirs, and a `Workflow`
    /// agent's calls name the prompt its `Workflow` was released under.
    fn call_prompt(&self) -> Option<PromptKey> {
        match (self.agent(), self.workflow_agent()) {
            (None, _) | (Some(_), true) => self.prompt_key(),
            (Some(_), false) => None,
        }
    }

    fn actor(&self) -> Actor {
        Actor {
            root: self.root(),
            child: self.agent().map(|agent| self.child_id(agent)),
        }
    }

    fn call(&self) -> Option<ProposedCall> {
        match (self.tool_name.clone(), self.tool_input.clone()) {
            (Some(tool), Some(arguments)) => {
                let arguments = match tool.as_str() {
                    "AskUserQuestion" => strip_collected_answers(arguments),
                    SAFE_BASH => safebash_input(arguments, self.cwd.as_deref()),
                    _ if spawn_kind(&tool).is_some() => strip_inline_spawn_return(arguments),
                    _ => arguments,
                };
                Some(ProposedCall {
                    tool,
                    arguments,
                    cwd: non_empty(self.cwd.as_deref()).map(str::to_string),
                })
            }
            _ => None,
        }
    }

    /// The subagent the parent's `Agent` response names (`agentId`) and
    /// the message it carries (`content`), each where the response has
    /// it: a launch acknowledgement names the child and carries no
    /// message, and a response with neither fills no spawn field. Which
    /// lifecycle the runtime runs is its own identification from the tool,
    /// never this shape, so an unrecognized response is the spawn's
    /// result with both fields empty rather than another lifecycle.
    fn spawn_return(&self) -> (Option<TrajectoryId>, Option<String>) {
        let Some(response) = self.tool_response.as_ref() else {
            return (None, None);
        };
        let child = response
            .get("agentId")
            .and_then(|id| non_empty(id.as_str()))
            .map(|agent| self.child_id(agent));
        let value = response
            .get("content")
            .filter(|content| !content.is_null())
            .map(|content| match text_blocks(content).as_deref() {
                // Claude Code prepends a block *after* agent.report. Never discard
                // arbitrary blocks just because the harness counted them as notes.
                Some([notice, report]) if is_limit_notice(response, notice) && !report.is_empty() => report.to_string(),
                Some(texts) => texts.join("\n"),
                None => content.to_string(),
            })
            .filter(|value| !value.is_empty());
        (child, value)
    }
}

const CONTINUE: &str = " Send the agent a message (SendMessage) to let it continue from where it stopped.";

/// The only prefix that can be outside the checked report, on either delivery path.
fn turn_limit(note: &str) -> Option<u64> {
    let turns = note
        .strip_suffix(CONTINUE)
        .unwrap_or(note)
        .strip_prefix("NOTE: this agent stopped at its ")?
        .strip_suffix("-turn limit before finishing. The text below is PARTIAL output; treat it as incomplete.")?;
    let count = turns.parse::<u64>().ok()?;
    (count > 0 && count.to_string() == turns).then_some(count)
}

fn is_limit_notice(response: &serde_json::Value, notice: &str) -> bool {
    let Some(note) = notice.strip_suffix('\n') else {
        return false;
    };
    response["status"] == "completed"
        && response["harnessNoteCount"] == 1
        && response["harnessTailCount"] == 0
        && turn_limit(note).is_some_and(|turns| response["turnLimit"]["turns"] == turns)
        && response["turnLimit"]["note"] == note
        && response["adviceNotes"] == serde_json::json!([notice])
        && response["content"].as_array().is_some_and(|blocks| {
            blocks
                .iter()
                .all(|block| block.as_object().is_some_and(|fields| fields.len() == 2))
        })
}

pub(crate) fn text_blocks(content: &serde_json::Value) -> Option<Vec<&str>> {
    content
        .as_array()?
        .iter()
        .map(|block| {
            (block.get("type")?.as_str()? == "text")
                .then(|| block.get("text")?.as_str())
                .flatten()
        })
        .collect()
}

/// The file-tracker sees the call's arguments, not Claude Code's working directory. Expand a
/// bare command before the check, and on any outcome that echoes the original input. Leave
/// partial declarations and duplicate keys intact for the usual refusals.
fn safebash_input(arguments: Box<serde_json::value::RawValue>, cwd: Option<&str>) -> Box<serde_json::value::RawValue> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct CommandOnly {
        command: String,
    }

    if let Some(cwd) = cwd.filter(|dir| std::path::Path::new(dir).is_absolute())
        && arguments.get().starts_with('{')
        && let Ok(CommandOnly { command }) = serde_json::from_str(arguments.get())
    {
        return serde_json::value::to_raw_value(&serde_json::json!({
            "command": command,
            "input_files": [cwd],
            "output_files": [],
            "network_hosts": [],
        }))
        .expect("a command and its working directory serialize");
    }
    arguments
}

pub(crate) fn strip_collected_answers(arguments: Box<serde_json::value::RawValue>) -> Box<serde_json::value::RawValue> {
    let Ok(mut parsed) = serde_json::from_str::<serde_json::Value>(arguments.get()) else {
        return arguments;
    };
    let Some(object) = parsed.as_object_mut() else {
        return arguments;
    };
    object.remove("answers");
    object.remove("annotations");
    serde_json::value::to_raw_value(&parsed).expect("a parsed value re-serializes")
}

pub(crate) fn strip_inline_spawn_return(
    arguments: Box<serde_json::value::RawValue>,
) -> Box<serde_json::value::RawValue> {
    let Ok(mut parsed) = serde_json::from_str::<serde_json::Value>(arguments.get()) else {
        return arguments;
    };
    let Some(object) = parsed.as_object_mut() else {
        return arguments;
    };
    let mut removed = false;
    for field in INLINE_SPAWN_RETURN_FIELDS {
        if object.remove(field).is_some() {
            removed = true;
        }
    }
    if !removed {
        return arguments;
    }
    serde_json::value::to_raw_value(&parsed).expect("a parsed value re-serializes")
}

fn extract_inline_spawn_return(
    kind: SpawnKind,
    raw: Option<&serde_json::value::RawValue>,
) -> Result<Option<DeclaredReturn>, ParseRefusal> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(raw.get()) else {
        return Ok(None);
    };
    if !INLINE_SPAWN_RETURN_FIELDS.iter().any(|field| map.contains_key(*field)) {
        return Ok(None);
    }
    let no_return = match map.get("no_return") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::Bool(flag)) => Some(*flag),
        Some(_) => return Err(malformed("inline `no_return` must be a boolean")),
    };
    let return_label = match map.get("return_label") {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => Some(
            serde_json::from_value::<LabelSpelling>(value.clone())
                .map_err(|error| malformed(&format!("invalid inline `return_label`: {error}")))?,
        ),
    };
    let return_schema = match map.get("return_schema") {
        None | Some(serde_json::Value::Null) => None,
        Some(value) if value.is_object() => Some(value.clone()),
        Some(_) => return Err(malformed("inline `return_schema` must be a JSON Schema object")),
    };
    if kind == SpawnKind::FanOut && return_schema.is_some() {
        return Err(malformed("inline `return_schema` is not supported on fan-out spawns"));
    }
    if no_return == Some(true) && (return_label.is_some() || return_schema.is_some()) {
        return Err(malformed(
            "inline `no_return: true` cannot be combined with `return_label` or `return_schema`",
        ));
    }
    if no_return == Some(true) {
        return Ok(Some(DeclaredReturn::Arguments(DeclaredArguments {
            label: None,
            return_schema: None,
            no_return: true,
        })));
    }
    if return_label.is_some() || return_schema.is_some() || no_return == Some(false) {
        return Ok(Some(DeclaredReturn::Arguments(DeclaredArguments {
            label: return_label,
            return_schema,
            no_return: false,
        })));
    }
    Ok(None)
}

pub(crate) fn malformed(detail: &str) -> ParseRefusal {
    ParseRefusal::Malformed {
        detail: detail.to_string(),
    }
}

pub(crate) fn parse(body: &[u8]) -> Result<Option<HookEvent>, ParseRefusal> {
    let event: WireEvent = serde_json::from_slice(body).map_err(|error| ParseRefusal::Unreadable {
        detail: format!("unreadable hook event: {error}"),
    })?;
    tracing::debug!(hook = %event.hook_event_name, session = %event.session_id, "hook event");
    match event.hook_event_name.as_str() {
        "SessionStart" => Ok(Some(HookEvent::SessionStart {
            root: event.root(),
            principal: None,
            address: None,
            title: session_title(&event),
            launch: None,
            start: start_kind(event.source.as_deref()),
            settings: Default::default(),
        })),
        "UserPromptSubmit" => match event.prompt.clone() {
            Some(text) if is_agent_notice(&text) => child_delivery(&event, &text)
                .map(Some)
                .ok_or_else(|| malformed("unrecognized background subagent notification; its message is withheld")),
            Some(text) => Ok(Some(HookEvent::Prompt {
                actor: event.actor(),
                settles: settled_call(&text),
                peer: peer_frame(&text),
                text,
                title: session_title(&event),
            })),
            None => Err(malformed("UserPromptSubmit without a prompt")),
        },
        "PreToolUse" => match (event.call(), event.agent()) {
            (Some(call), Some(agent)) if call.tool == STRUCTURED_OUTPUT => {
                match serde_json::from_str::<serde_json::Value>(call.arguments.get()) {
                    Ok(input) => Ok(Some(HookEvent::ChildReturn {
                        root: event.root(),
                        child: event.child_id(agent),
                        value: input.to_string(),
                    })),
                    Err(error) => Err(malformed(&format!(
                        "a StructuredOutput input that is not JSON: {error}"
                    ))),
                }
            }
            (Some(call), _) => {
                let spawn = spawn_kind(&call.tool);
                let declares = match spawn {
                    Some(kind) => extract_inline_spawn_return(kind, event.tool_input.as_deref())?,
                    None => None,
                };
                Ok(Some(HookEvent::ToolCall {
                    actor: event.actor(),
                    spawn,
                    prompt: event.call_prompt(),
                    call,
                    call_id: event.tool_use_id.clone(),
                    ruling: None,
                    declares,
                }))
            }
            (None, _) => Err(malformed("PreToolUse without a tool call")),
        },
        // A subagent's structured return crossed at its `PreToolUse`; the tool's run reports
        // nothing further.
        "PostToolUse" | "PostToolUseFailure"
            if event.agent().is_some() && event.tool_name.as_deref() == Some(STRUCTURED_OUTPUT) =>
        {
            Ok(None)
        }
        "PostToolUse" => match event.call() {
            Some(call) if matches!(spawn_kind(&call.tool), Some(SpawnKind::Single(_))) => {
                let (child, value) = event.spawn_return();
                Ok(Some(HookEvent::SpawnResult {
                    actor: event.actor(),
                    call,
                    call_id: event.tool_use_id.clone(),
                    outcome: map_outcome(event.tool_response.as_ref()),
                    child,
                    value,
                }))
            }
            Some(call) => Ok(Some(HookEvent::ToolResult {
                actor: event.actor(),
                call,
                call_id: event.tool_use_id.clone(),
                outcome: map_outcome(event.tool_response.as_ref()),
            })),
            None => Err(malformed("a tool outcome without its tool call")),
        },
        "PostToolUseFailure" => match event.call() {
            Some(call) => Ok(Some(HookEvent::ToolResult {
                actor: event.actor(),
                call,
                call_id: event.tool_use_id.clone(),
                outcome: ToolOutcome::Failure {
                    message: event
                        .error
                        .as_ref()
                        .map(|error| match error {
                            serde_json::Value::String(text) => text.clone(),
                            other => other.to_string(),
                        })
                        .unwrap_or_else(|| "the tool run failed".to_string()),
                },
            })),
            None => Err(malformed("a tool outcome without its tool call")),
        },
        // Auto mode's classifier refused a call the hooks released: the call never ran.
        "PermissionDenied" => match event.call() {
            Some(call) => Ok(Some(HookEvent::ToolResult {
                actor: event.actor(),
                call,
                call_id: event.tool_use_id.clone(),
                outcome: ToolOutcome::Failure {
                    message: "Claude Code's auto mode denied the call".to_string(),
                },
            })),
            None => Err(malformed("a permission denial without its tool call")),
        },
        "SubagentStart" => match (event.agent(), event.workflow_agent(), event.prompt_key()) {
            (None, _, _) => Err(malformed("SubagentStart without an agent id")),
            (Some(_), true, None) => Err(malformed("a Workflow agent's SubagentStart without its prompt_id")),
            (Some(agent), true, Some(prompt)) => Ok(Some(HookEvent::ChildStart {
                root: event.root(),
                child: event.child_id(agent),
                spawn: SpawnRef::FanOut(prompt),
            })),
            (Some(agent), false, _) => Ok(Some(HookEvent::ChildStart {
                root: event.root(),
                child: event.child_id(agent),
                spawn: SpawnRef::InFlight,
            })),
        },
        "Stop" | "StopFailure" => Ok(Some(HookEvent::TurnEnd {
            actor: event.actor(),
            open_calls: OpenCalls::Abandon,
        })),
        AGENT_REPORT => {
            let agent = event
                .agent()
                .ok_or_else(|| malformed("agent.report without an agent id"))?;
            let root = event.root();
            let child = event.child_id(agent);
            let open_calls = OpenCalls::Abandon;
            Ok(Some(match event.last_assistant_message {
                Some(value) if value.is_empty() => HookEvent::ChildTurnEnd {
                    root,
                    child,
                    open_calls,
                },
                Some(value) => HookEvent::ChildEnd {
                    root,
                    child,
                    value: Some(value),
                    open_calls,
                },
                None => return Err(malformed("agent.report without its text")),
            }))
        }
        // Without the agent id this would name the root, whose one open
        // dispatch at this point is the `Agent` spawn still in flight.
        "SubagentStop" => match (event.agent(), non_empty(event.agent_type.as_deref())) {
            (None, _) => Err(malformed("SubagentStop without an agent id")),
            (Some(agent), Some(_)) => Ok(Some(HookEvent::ChildEnd {
                root: event.root(),
                child: event.child_id(agent),
                value: non_empty(event.last_assistant_message.as_deref()).map(str::to_string),
                open_calls: OpenCalls::Abandon,
            })),
            // A harness-internal helper, not the deployment's spawn: its
            // stop is a turn end and claims no return.
            (Some(agent), None) => Ok(Some(HookEvent::TurnEnd {
                actor: Actor {
                    root: event.root(),
                    child: Some(event.child_id(agent)),
                },
                open_calls: OpenCalls::Abandon,
            })),
        },
        other => {
            tracing::debug!(hook = other, "hook event outside the codec's mapping");
            Ok(None)
        }
    }
}

/// Other tasks also notify via UserPromptSubmit. A Workflow returns its own result;
/// the agents it ran did not send that result. Never classify by words inside a result.
fn is_agent_notice(prompt: &str) -> bool {
    let Some(notice) = prompt.trim_start().strip_prefix("<task-notification") else {
        return false;
    };
    let (header, result) = match notice.split_once("<result") {
        Some((header, _)) => (header, true),
        None => (notice, false),
    };
    header.contains("<summary>Agent ")
        || header.contains("<note>A task-notification fires each time this agent ")
        || (result && !header.contains("\n<summary>Dynamic workflow \""))
}

/// Read the complete frame from both ends. Claude Code does not escape the child's
/// text, so a closing tag inside it must remain part of the bytes the runtime checks.
fn child_delivery(event: &WireEvent, prompt: &str) -> Option<HookEvent> {
    let mut lines = prompt.strip_prefix("<task-notification>\n")?.splitn(7, '\n');
    let mut field = |tag: &str| {
        let text = lines
            .next()?
            .strip_prefix(&format!("<{tag}>"))?
            .strip_suffix(&format!("</{tag}>"))?;
        (!text.is_empty() && !text.contains(['<', '>'])).then_some(text)
    };
    let agent = field("task-id")?;
    let call = field("tool-use-id")?;
    field("output-file")?;
    if field("status")? != "completed" {
        return None;
    }
    let summary = field("summary")?.strip_prefix("Agent \"")?;
    let (_, status) = summary.rsplit_once("\" ")?;
    if field("note")?
        != "A task-notification fires each time this agent stops with no live background children of its own. \
                         The user can send it another message and resume it, so the same task-id may notify more than once."
    {
        return None;
    }
    let (result, usage) = lines
        .next()?
        .strip_prefix("<result>")?
        .strip_suffix("</duration_ms></usage>\n</task-notification>")?
        .rsplit_once("</result>\n<usage><subagent_tokens>")?;
    let (tokens, usage) = usage.split_once("</subagent_tokens><tool_uses>")?;
    let (tools, duration) = usage.split_once("</tool_uses><duration_ms>")?;
    for counter in [tokens, tools, duration] {
        counter.parse::<u64>().ok()?;
    }
    let value = if status == "finished" {
        result
    } else {
        let (note, text) = result.split_once("\n\n")?;
        let turns = turn_limit(note)?;
        let hint = if note.ends_with(CONTINUE) {
            "; SendMessage to task-id to continue"
        } else {
            ""
        };
        (status == format!("stopped at its {turns}-turn limit (partial result{hint})")).then_some(text)?
    };
    Some(HookEvent::ChildDelivery {
        actor: event.actor(),
        call_id: call.to_string(),
        child: event.child_id(agent),
        value: value.to_string(),
    })
}

/// The call a background task's completion notice reports finished. Claude Code delivers it as a
/// prompt opening with `<task-notification>` and naming the call in `<tool-use-id>`.
fn settled_call(prompt: &str) -> Option<String> {
    let notice = prompt.trim_start().strip_prefix("<task-notification>")?;
    let (_, rest) = notice.split_once("<tool-use-id>")?;
    let (call, _) = rest.split_once("</tool-use-id>")?;
    non_empty(Some(call.trim())).map(str::to_string)
}

fn session_title(event: &WireEvent) -> Option<SessionTitle> {
    non_empty(event.session_title.as_deref()).and_then(|title| SessionTitle::parse(title).ok())
}

const PEER_OPEN: &str = "<cross-session-message";
const PEER_CLOSE: &str = "\n</cross-session-message>";

/// The frame another session's message arrives in. Claude Code delivers it as a prompt that
/// is exactly `<cross-session-message from="…" …>\n<body>\n</cross-session-message>`. A prompt
/// opening with the tag is a peer frame whatever follows, so one this reading cannot take
/// apart is `Malformed` rather than a person's prompt; a prompt that does not open with the
/// tag, leading whitespace included, is none.
fn peer_frame(prompt: &str) -> Option<PeerFrame> {
    let framed = prompt.strip_prefix(PEER_OPEN)?;
    Some(parsed_peer_frame(framed).unwrap_or(PeerFrame::Malformed))
}

/// The opening tag's attributes (`name="value"`, whitespace-separated), then `>` and one `\n`;
/// the body is everything up to the closing line that ends the prompt. The attributes are
/// skipped: any process can write them, so none of them says who sent the body.
fn parsed_peer_frame(framed: &str) -> Option<PeerFrame> {
    let mut rest = framed;
    let body = loop {
        let spaced = rest.trim_start_matches([' ', '\t']);
        if let Some(after) = spaced.strip_prefix(">\n") {
            break after.strip_suffix(PEER_CLOSE)?;
        }
        if spaced.len() == rest.len() {
            return None;
        }
        let (name, value) = spaced.split_once("=\"")?;
        if name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-') {
            return None;
        }
        let (_, after) = value.split_once('"')?;
        rest = after;
    };
    Some(PeerFrame::Parsed { body: body.to_string() })
}

pub(crate) fn map_outcome(response: Option<&serde_json::Value>) -> ToolOutcome {
    match response {
        None => ToolOutcome::Indeterminate,
        Some(response) => ToolOutcome::Success {
            body: OutcomeBody::Available(response.to_string()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::*;
    use appa_runtime_api::{
        Actor, HookDecision, HookEvent, OutcomeBody, ParseRefusal, PromptKey, ProposedCall, SpawnKind, SpawnRef,
        ToolOutcome, TrajectoryId,
    };
    #[test]
    fn an_unreadable_body_is_refused_with_the_wire_detail() {
        match parse(b"not json") {
            Err(ParseRefusal::Unreadable { detail }) => {
                assert!(
                    detail.starts_with("unreadable hook event: "),
                    "the detail must carry the wire prefix, got {detail:?}",
                );
            }
            other => panic!("expected an Unreadable refusal, got {other:?}"),
        }
    }

    #[test]
    fn every_turn_end_hook_names_the_actor_that_finished() {
        let helper = Some(TrajectoryId("cc:s1:a1".to_string()));
        for (hook, child, agent_type) in [
            ("Stop", None, None),
            ("StopFailure", None, None),
            ("SubagentStop", helper.clone(), None),
            ("SubagentStop", helper, Some("")),
        ] {
            let mut body = serde_json::json!({"hook_event_name": hook, "session_id": "s1"});
            if child.is_some() {
                body["agent_id"] = serde_json::Value::String("a1".to_string());
                body["last_assistant_message"] = serde_json::Value::String("a prompt suggestion".to_string());
            }
            if let Some(agent_type) = agent_type {
                body["agent_type"] = serde_json::Value::String(agent_type.to_string());
            }
            let parsed = parse(body.to_string().as_bytes()).expect("the turn end parses");
            assert_eq!(
                parsed,
                Some(HookEvent::TurnEnd {
                    actor: Actor { root: root(), child },
                    open_calls: appa_runtime_api::OpenCalls::Abandon,
                }),
                "{hook} with agent_type {agent_type:?} did not cross as its actor's turn end",
            );
        }
    }

    #[test]
    fn a_subagent_stop_is_the_childs_return() {
        for (message, value) in [
            (Some("the summary"), Some("the summary".to_string())),
            (Some(""), None),
            (None, None),
        ] {
            let mut stop = serde_json::json!({
                "hook_event_name": "SubagentStop",
                "session_id": "s1",
                "agent_id": "a1",
                "agent_type": "general-purpose",
                "stop_hook_active": false,
            });
            if let Some(message) = message {
                stop["last_assistant_message"] = serde_json::Value::String(message.to_string());
            }
            assert_eq!(
                parse_value(&stop),
                Ok(Some(HookEvent::ChildEnd {
                    root: root(),
                    child: TrajectoryId("cc:s1:a1".to_string()),
                    value,
                    open_calls: appa_runtime_api::OpenCalls::Abandon,
                })),
                "a stop with message {message:?} did not cross as the child's return",
            );
        }
    }

    #[test]
    fn missing_required_fields_are_named_refusals() {
        for (event, detail) in [
            (
                serde_json::json!({"hook_event_name": "UserPromptSubmit", "session_id": "s1"}),
                "UserPromptSubmit without a prompt",
            ),
            (
                serde_json::json!({"hook_event_name": "PreToolUse", "session_id": "s1"}),
                "PreToolUse without a tool call",
            ),
            (
                serde_json::json!({"hook_event_name": "PostToolUse", "session_id": "s1"}),
                "a tool outcome without its tool call",
            ),
            (
                serde_json::json!({"hook_event_name": "PostToolUseFailure", "session_id": "s1"}),
                "a tool outcome without its tool call",
            ),
            (
                serde_json::json!({"hook_event_name": "SubagentStart", "session_id": "s1"}),
                "SubagentStart without an agent id",
            ),
            (
                serde_json::json!({"hook_event_name": "SubagentStart", "session_id": "s1", "agent_id": ""}),
                "SubagentStart without an agent id",
            ),
            (
                serde_json::json!({"hook_event_name": "SubagentStop", "session_id": "s1"}),
                "SubagentStop without an agent id",
            ),
            (
                serde_json::json!({
                    "hook_event_name": "SubagentStop",
                    "session_id": "s1",
                    "agent_id": "",
                    "agent_type": "general-purpose",
                    "last_assistant_message": "the summary",
                }),
                "SubagentStop without an agent id",
            ),
        ] {
            assert_eq!(
                parse_value(&event),
                Err(ParseRefusal::Malformed {
                    detail: detail.to_string()
                }),
                "the {} refusal drifted",
                event["hook_event_name"],
            );
        }
    }

    #[test]
    fn unmapped_hooks_parse_to_no_event() {
        for name in ["PreCompact", "Notification", "SomethingNew"] {
            let event = serde_json::json!({
                "hook_event_name": name,
                "session_id": "s1",
                "agent_id": "a1",
                "last_assistant_message": "the summary",
            });
            assert_eq!(parse_value(&event), Ok(None), "the {name} hook maps to no event");
        }
    }

    #[test]
    fn a_pre_tool_use_parses_to_a_tool_call_with_cc_ids() {
        let event = serde_json::json!({
            "hook_event_name": "PreToolUse",
            "session_id": "s1",
            "tool_use_id": "toolu-1",
            "tool_name": "Bash",
            "tool_input": {"command": "ls"},
        });
        assert_eq!(
            parse_value(&event),
            Ok(Some(HookEvent::ToolCall {
                actor: Actor {
                    root: root(),
                    child: None,
                },
                call: ProposedCall {
                    tool: "Bash".to_string(),
                    arguments: raw(serde_json::json!({"command": "ls"})),
                    cwd: None,
                },
                call_id: Some("toolu-1".to_string()),
                spawn: None,
                prompt: None,
                ruling: None,
                declares: None,
            })),
        );
    }

    /// The session's working directory rides on the proposed call; an empty one names none.
    #[test]
    fn a_pre_tool_use_carries_the_working_directory() {
        let event = |cwd: &str| {
            serde_json::json!({
                "hook_event_name": "PreToolUse",
                "session_id": "s1",
                "tool_name": "Bash",
                "tool_input": {"command": "git push"},
                "cwd": cwd,
            })
        };
        let cwd_of = |event: &serde_json::Value| match parse_value(event) {
            Ok(Some(HookEvent::ToolCall { call, .. })) => call.cwd,
            other => panic!("a PreToolUse parses to a tool call, got {other:?}"),
        };
        assert_eq!(cwd_of(&event("/work/checkout")), Some("/work/checkout".to_string()));
        assert_eq!(cwd_of(&event("")), None);
    }

    #[test]
    fn only_a_bare_safebash_command_gets_the_working_directory() {
        let tool = "mcp__file-tracker__SafeBash";
        let bare = r#"{"command":"ls"}"#;
        for (name, cwd, input) in [
            ("Bash", "/work", bare),
            ("mcp__other__SafeBash", "/work", bare),
            (tool, "", bare),
            (tool, "relative", bare),
            (tool, "/work", r#"{"command":null}"#),
            (tool, "/work", r#"{"command":"ls","input_file":[]}"#),
            (tool, "/work", r#"{"command":"ls","input_files":[]}"#),
            (tool, "/work", r#"{"command":"ls","output_files":null}"#),
            (tool, "/work", r#"{"command":"ls","network_hosts":["example.com"]}"#),
            (
                tool,
                "/work",
                r#"{"command":"ls","input_files":[],"output_files":[],"network_hosts":[]}"#,
            ),
            (tool, "/work", r#"{"command":"pwd","command":"ls"}"#),
            (tool, "/work", r#"["ls"]"#),
        ] {
            let body = format!(
                r#"{{"hook_event_name":"PreToolUse","session_id":"s1","tool_name":"{name}","cwd":"{cwd}","tool_input":{input}}}"#
            );
            let event = parse(body.as_bytes()).unwrap().unwrap();
            let HookEvent::ToolCall { call, .. } = &event else {
                panic!("expected a tool call");
            };
            assert_eq!(call.arguments.get(), input, "{body}");
            let reply = crate::render::answer(body.as_bytes(), &event, &HookDecision::AllowCall { spawn: None });
            assert!(reply["hookSpecificOutput"].get("updatedInput").is_none(), "{body}");
        }
    }

    #[test]
    fn result_hooks_preserve_the_tool_use_id() {
        for hook in ["PostToolUse", "PostToolUseFailure"] {
            let event = serde_json::json!({
                "hook_event_name": hook,
                "session_id": "s1",
                "tool_use_id": "toolu-1",
                "tool_name": "Bash",
                "tool_input": {"command": "ls"},
                "tool_response": {"stdout": "readme.txt"},
            });
            match parse_value(&event) {
                Ok(Some(HookEvent::ToolResult { call_id, .. })) => {
                    assert_eq!(call_id.as_deref(), Some("toolu-1"));
                }
                other => panic!("expected a ToolResult event for {hook}, got {other:?}"),
            }
        }

        let mut event = agent_post_tool_use(agent_response());
        event["tool_use_id"] = serde_json::json!("toolu-agent");
        match parse_value(&event) {
            Ok(Some(HookEvent::SpawnResult { call_id, .. })) => {
                assert_eq!(call_id.as_deref(), Some("toolu-agent"));
            }
            other => panic!("expected a SpawnResult event, got {other:?}"),
        }
    }

    #[test]
    fn the_agent_tool_call_is_the_spawn() {
        for tool in ["Agent", "Task"] {
            let event = serde_json::json!({
                "hook_event_name": "PreToolUse",
                "session_id": "s1",
                "tool_name": tool,
                "tool_input": {"prompt": "list files", "subagent_type": "Explore"},
            });
            match parse_value(&event) {
                Ok(Some(HookEvent::ToolCall { spawn, call, .. })) => {
                    assert_eq!(
                        spawn,
                        Some(SpawnKind::Single(appa_runtime_api::SpawnNaming::Unnamed)),
                        "{tool} is the spawn"
                    );
                    assert_eq!(call.tool, tool);
                }
                other => panic!("expected a ToolCall event, got {other:?}"),
            }
        }
    }

    #[test]
    fn duplicate_argument_members_reach_the_runtime_unresolved() {
        let body =
            br#"{"hook_event_name":"PreToolUse","session_id":"s1","tool_name":"Bash","tool_input":{"a":1,"a":2}}"#;
        let Ok(Some(HookEvent::ToolCall { call, .. })) = parse(body) else {
            panic!("the hook parses to a tool call");
        };
        assert_eq!(call.arguments.get(), r#"{"a":1,"a":2}"#);
    }

    #[test]
    fn an_agent_id_attributes_the_event_to_the_child() {
        let event = serde_json::json!({
            "hook_event_name": "UserPromptSubmit",
            "session_id": "s1",
            "agent_id": "a1",
            "prompt": "work",
        });
        assert_eq!(
            parse_value(&event),
            Ok(Some(HookEvent::Prompt {
                actor: Actor {
                    root: root(),
                    child: Some(TrajectoryId("cc:s1:a1".to_string())),
                },
                text: "work".to_string(),
                settles: None,
                peer: None,
                title: None,
            })),
        );
    }

    #[test]
    fn a_subagent_start_names_the_spawn_in_flight() {
        let start = serde_json::json!({
            "hook_event_name": "SubagentStart",
            "session_id": "s1",
            "agent_id": "a1",
            "agent_type": "Explore",
        });
        assert_eq!(
            parse_value(&start),
            Ok(Some(HookEvent::ChildStart {
                root: root(),
                child: TrajectoryId("cc:s1:a1".to_string()),
                spawn: SpawnRef::InFlight,
            })),
        );
    }

    #[test]
    fn an_agent_result_parses_to_the_spawn_result_naming_the_child() {
        let response = agent_response();
        assert_eq!(
            parse_value(&agent_post_tool_use(response.clone())),
            Ok(Some(HookEvent::SpawnResult {
                actor: Actor {
                    root: root(),
                    child: None,
                },
                call: ProposedCall {
                    tool: "Agent".to_string(),
                    arguments: raw(serde_json::json!({"prompt": "List the files.", "subagent_type": "Explore"})),
                    cwd: None,
                },
                call_id: None,
                outcome: ToolOutcome::Success {
                    body: OutcomeBody::Available(response.to_string()),
                },
                child: Some(TrajectoryId("cc:s1:a1".to_string())),
                value: Some("one file: readme.txt".to_string()),
            })),
        );
    }

    #[test]
    fn a_blank_agent_id_names_no_child() {
        let event = agent_post_tool_use(serde_json::json!({"status": "async_launched", "agentId": ""}));
        match parse_value(&event) {
            Ok(Some(HookEvent::SpawnResult { child, value, .. })) => {
                assert_eq!(child, None, "a blank agentId names no child");
                assert_eq!(value, None);
            }
            other => panic!("the spawn's post-use hook is its result: {other:?}"),
        }
        let call = serde_json::json!({
            "hook_event_name": "PreToolUse",
            "session_id": "s1",
            "agent_id": "",
            "tool_name": "Bash",
            "tool_input": {"command": "ls"},
        });
        match parse_value(&call) {
            Ok(Some(HookEvent::ToolCall { actor, .. })) => assert_eq!(actor.child, None),
            other => panic!("a tool call parses: {other:?}"),
        }
    }

    #[test]
    fn a_launch_acknowledgement_names_the_child_and_carries_no_message() {
        let launched = serde_json::json!({
            "isAsync": true,
            "status": "async_launched",
            "agentId": "a2",
            "description": "Compute 6*7",
            "prompt": "Compute 6*7",
            "outputFile": "/tmp/a2.md",
            "canReadOutputFile": false,
        });
        let mut without_content = launched.clone();
        without_content["content"] = serde_json::Value::Null;
        for (tool, response) in [
            ("Agent", launched.clone()),
            ("Task", launched.clone()),
            ("Agent", without_content),
        ] {
            let mut event = agent_post_tool_use(response.clone());
            event["tool_name"] = serde_json::Value::String(tool.to_string());
            assert_eq!(
                parse_value(&event),
                Ok(Some(HookEvent::SpawnResult {
                    actor: Actor {
                        root: root(),
                        child: None,
                    },
                    call: ProposedCall {
                        tool: tool.to_string(),
                        arguments: raw(serde_json::json!({"prompt": "List the files.", "subagent_type": "Explore"})),
                        cwd: None,
                    },
                    call_id: None,
                    outcome: ToolOutcome::Success {
                        body: OutcomeBody::Available(response.to_string()),
                    },
                    child: Some(TrajectoryId("cc:s1:a2".to_string())),
                    value: None,
                })),
                "the {tool} launch acknowledgement names its child and crosses nothing",
            );
        }
        let mut anonymous = launched;
        anonymous.as_object_mut().expect("an object").remove("agentId");
        match parse_value(&agent_post_tool_use(anonymous)) {
            Ok(Some(HookEvent::SpawnResult { child, value, .. })) => {
                assert_eq!(child, None, "a response naming no subagent names no child");
                assert_eq!(value, None);
            }
            other => panic!("the spawn's post-use hook is its result: {other:?}"),
        }
        let mut undelivered = agent_post_tool_use(serde_json::Value::Null);
        undelivered
            .as_object_mut()
            .expect("the fixture is an object")
            .remove("tool_response");
        match parse_value(&undelivered) {
            Ok(Some(HookEvent::SpawnResult {
                outcome, child, value, ..
            })) => {
                assert_eq!(outcome, ToolOutcome::Indeterminate);
                assert_eq!((child, value), (None, None));
            }
            other => panic!("the spawn's post-use hook is its result: {other:?}"),
        }
    }

    #[test]
    fn an_anonymous_or_empty_agent_result_carries_what_it_spells() {
        match parse_value(&agent_post_tool_use(
            serde_json::json!({"content": [{"type": "text", "text": "x"}]}),
        )) {
            Ok(Some(HookEvent::SpawnResult { child, value, .. })) => {
                assert_eq!(child, None, "no agentId names no child");
                assert_eq!(value, Some("x".to_string()));
            }
            other => panic!("expected a SpawnResult event, got {other:?}"),
        }
        match parse_value(&agent_post_tool_use(
            serde_json::json!({"agentId": "a3", "content": []}),
        )) {
            Ok(Some(HookEvent::SpawnResult { value, .. })) => {
                assert_eq!(value, None, "empty content is no message");
            }
            other => panic!("expected a SpawnResult event, got {other:?}"),
        }
    }

    #[test]
    fn non_text_agent_content_is_the_message_as_spelled() {
        for content in [
            serde_json::json!([{"type": "image", "source": {"data": "iVBORw0"}}]),
            serde_json::json!([{"type": "text", "text": "one"}, {"type": "text", "text": 7}]),
            serde_json::json!({"text": "not an array"}),
        ] {
            match parse_value(&agent_post_tool_use(
                serde_json::json!({"agentId": "a4", "content": content}),
            )) {
                Ok(Some(HookEvent::SpawnResult { child, value, .. })) => {
                    assert_eq!(child, Some(TrajectoryId("cc:s1:a4".to_string())));
                    assert_eq!(value, Some(content.to_string()), "the content crosses as spelled");
                }
                other => panic!("expected a SpawnResult event, got {other:?}"),
            }
        }
    }

    #[test]
    fn ask_user_question_input_is_normalized_of_injected_answers() {
        let questions = serde_json::json!({"questions": [{"question": "Proceed?"}]});
        let post = serde_json::json!({
            "hook_event_name": "PostToolUse",
            "session_id": "s1",
            "tool_name": "AskUserQuestion",
            "tool_input": {
                "questions": [{"question": "Proceed?"}],
                "answers": {"Proceed?": "Yes"},
                "annotations": {"Proceed?": {"notes": "ok"}},
            },
            "tool_response": {"answers": {"Proceed?": "Yes"}},
        });
        match parse_value(&post) {
            Ok(Some(HookEvent::ToolResult { call, .. })) => {
                let stripped: serde_json::Value =
                    serde_json::from_str(call.arguments.get()).expect("the stripped input parses");
                assert_eq!(stripped, questions, "the injected fields are stripped");
            }
            other => panic!("expected a ToolResult event, got {other:?}"),
        }
        let other = serde_json::json!({
            "hook_event_name": "PostToolUse",
            "session_id": "s1",
            "tool_name": "SurveyTool",
            "tool_input": {"answers": {"q": "kept"}},
            "tool_response": "done",
        });
        match parse_value(&other) {
            Ok(Some(HookEvent::ToolResult { call, .. })) => {
                assert_eq!(call.arguments.get(), r#"{"answers":{"q":"kept"}}"#);
            }
            other => panic!("expected a ToolResult event, got {other:?}"),
        }
    }

    #[test]
    fn a_failed_tool_run_parses_to_a_typed_failure() {
        for tool in ["Bash", "Agent"] {
            let event = serde_json::json!({
                "hook_event_name": "PostToolUseFailure",
                "session_id": "s1",
                "tool_name": tool,
                "tool_input": {"command": "ls"},
            });
            match parse_value(&event) {
                Ok(Some(HookEvent::ToolResult { outcome, .. })) => assert_eq!(
                    outcome,
                    ToolOutcome::Failure {
                        message: "the tool run failed".to_string(),
                    },
                ),
                other => panic!("expected a ToolResult event for {tool}, got {other:?}"),
            }
        }
    }

    #[test]
    fn an_auto_mode_denial_parses_to_a_failure_of_the_denied_call() {
        let event = serde_json::json!({
            "hook_event_name": "PermissionDenied",
            "session_id": "s1",
            "tool_name": "Bash",
            "tool_input": {"command": "touch canary.txt"},
            "tool_use_id": "t1",
        });
        match parse_value(&event) {
            Ok(Some(HookEvent::ToolResult {
                call, call_id, outcome, ..
            })) => {
                assert_eq!(call.tool, "Bash");
                assert_eq!(call_id.as_deref(), Some("t1"));
                assert!(matches!(outcome, ToolOutcome::Failure { .. }));
            }
            other => panic!("expected a ToolResult event, got {other:?}"),
        }
    }

    #[test]
    fn a_failed_edit_preserves_the_native_error_observation() {
        let event = serde_json::json!({
            "hook_event_name": "PostToolUseFailure",
            "session_id": "s1",
            "tool_name": "Edit",
            "tool_input": {"file_path": "/work/secret.txt"},
            "error": "old_string matched private content twice",
        });
        assert!(matches!(parse_value(&event), Ok(Some(HookEvent::ToolResult {
            outcome: ToolOutcome::Failure { message }, ..
        })) if message == "old_string matched private content twice"));
    }

    #[test]
    fn a_post_tool_use_maps_its_response_shape_onto_one_outcome() {
        let post = |response: Option<serde_json::Value>| {
            let mut event = serde_json::json!({
                "hook_event_name": "PostToolUse",
                "session_id": "s1",
                "tool_name": "Bash",
                "tool_input": {"command": "ls"},
            });
            if let Some(response) = response {
                event["tool_response"] = response;
            }
            match parse_value(&event) {
                Ok(Some(HookEvent::ToolResult { outcome, .. })) => outcome,
                other => panic!("expected a ToolResult event, got {other:?}"),
            }
        };
        assert_eq!(post(None), ToolOutcome::Indeterminate, "no response key at all");
        assert_eq!(
            post(Some(serde_json::Value::Null)),
            ToolOutcome::Indeterminate,
            "an explicit null response carries no result either",
        );
        assert_eq!(
            post(Some(serde_json::json!({"stdout": "readme.txt"}))),
            ToolOutcome::Success {
                body: OutcomeBody::Available("{\"stdout\":\"readme.txt\"}".to_string()),
            },
        );
        assert_eq!(
            post(Some(serde_json::json!("plain text"))),
            ToolOutcome::Success {
                body: OutcomeBody::Available("\"plain text\"".to_string()),
            },
            "a scalar response is carried as its JSON rendering, like every other shape",
        );
        let big = serde_json::json!("x".repeat(5000));
        assert_eq!(
            post(Some(big.clone())),
            ToolOutcome::Success {
                body: OutcomeBody::Available(big.to_string()),
            },
        );
    }

    /// The codec's reading of a post-use hook and the identification that decides the
    /// lifecycle agree on every response shape: under the spawn's tools the event is the
    /// spawn's result, with the child and the returned message each present only where the
    /// response has one, and under any other tool it is never one.
    #[test]
    fn every_post_use_of_the_spawns_tool_is_a_spawn_result() {
        let responses = [
            agent_response(),
            serde_json::json!({"agentId": "a1"}),
            serde_json::json!({"content": [{"type": "text", "text": "x"}]}),
            serde_json::json!({"result": "the secret"}),
            serde_json::json!({}),
            serde_json::Value::Null,
        ];
        for tool in ["Agent", "Task", "Workflow", "Bash"] {
            let spawn = matches!(identified(tool).expect("identifies").spawn, Some(SpawnKind::Single(_)));
            for response in &responses {
                let mut event = agent_post_tool_use(response.clone());
                event["tool_name"] = serde_json::Value::String(tool.to_string());
                let parsed = parse_value(&event);
                assert_eq!(
                    matches!(parsed, Ok(Some(HookEvent::SpawnResult { .. }))),
                    spawn,
                    "{tool} on {response}: the codec and the identification disagree ({parsed:?})",
                );
            }
        }
    }

    fn workflow_hook(name: &str, fields: serde_json::Value) -> serde_json::Value {
        let mut event = serde_json::json!({
            "hook_event_name": name,
            "session_id": "s1",
            "agent_id": "a1",
            "agent_type": "workflow-subagent",
            "prompt_id": "p1",
        });
        for (key, value) in fields.as_object().expect("an object").clone() {
            event[key] = value;
        }
        event
    }

    #[test]
    fn a_workflow_agent_starts_under_the_prompt_its_workflow_was_released_in() {
        match parse_value(&workflow_hook("SubagentStart", serde_json::json!({}))) {
            Ok(Some(HookEvent::ChildStart { child, spawn, .. })) => {
                assert_eq!(child.0, "cc:s1:a1");
                assert_eq!(spawn, SpawnRef::FanOut(PromptKey("p1".to_string())));
            }
            other => panic!("{other:?}"),
        }
        let mut unkeyed = workflow_hook("SubagentStart", serde_json::json!({}));
        unkeyed["prompt_id"] = serde_json::Value::Null;
        assert!(matches!(parse_value(&unkeyed), Err(ParseRefusal::Malformed { .. })));
    }

    #[test]
    fn only_the_session_and_its_workflow_agents_name_the_prompt_a_call_serves() {
        let call = |agent_type: Option<&str>, agent_id: Option<&str>| {
            let mut event = serde_json::json!({
                "hook_event_name": "PreToolUse",
                "session_id": "s1",
                "prompt_id": "p1",
                "tool_name": "Bash",
                "tool_input": {"command": "ls"},
            });
            if let Some(agent_id) = agent_id {
                event["agent_id"] = serde_json::Value::String(agent_id.to_string());
            }
            if let Some(agent_type) = agent_type {
                event["agent_type"] = serde_json::Value::String(agent_type.to_string());
            }
            match parse_value(&event) {
                Ok(Some(HookEvent::ToolCall { prompt, .. })) => prompt,
                other => panic!("{other:?}"),
            }
        };
        let keyed = Some(PromptKey("p1".to_string()));
        assert_eq!(call(None, None), keyed);
        assert_eq!(call(Some("workflow-subagent"), Some("a1")), keyed);
        assert_eq!(call(Some("Explore"), Some("a1")), None);
    }

    #[test]
    fn a_subagents_structured_output_is_its_return_and_its_run_reports_nothing() {
        let input = serde_json::json!({"b": [1, 2], "a": "x"});
        let pre = workflow_hook(
            "PreToolUse",
            serde_json::json!({"tool_name": "StructuredOutput", "tool_input": input, "tool_use_id": "t1"}),
        );
        match parse_value(&pre) {
            Ok(Some(HookEvent::ChildReturn { child, value, .. })) => {
                assert_eq!(child.0, "cc:s1:a1");
                assert_eq!(serde_json::from_str::<serde_json::Value>(&value).expect("JSON"), input);
            }
            other => panic!("{other:?}"),
        }
        let post = workflow_hook(
            "PostToolUse",
            serde_json::json!({"tool_name": "StructuredOutput", "tool_input": input, "tool_response": "ok"}),
        );
        assert!(matches!(parse_value(&post), Ok(None)));
        let root_call = serde_json::json!({
            "hook_event_name": "PreToolUse",
            "session_id": "s1",
            "tool_name": "StructuredOutput",
            "tool_input": input,
        });
        assert!(matches!(parse_value(&root_call), Ok(Some(HookEvent::ToolCall { .. }))));
    }

    #[test]
    fn a_task_notification_settles_the_call_it_names() {
        let prompt = |text: &str| {
            let event = serde_json::json!({
                "hook_event_name": "UserPromptSubmit",
                "session_id": "s1",
                "prompt": text,
            });
            match parse_value(&event) {
                Ok(Some(HookEvent::Prompt { settles, .. })) => settles,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(
            prompt(
                "<task-notification>\n<task-id>w1</task-id>\n<tool-use-id>toolu_9</tool-use-id>\n<status>completed</status>"
            ),
            Some("toolu_9".to_string())
        );
        assert_eq!(prompt("what does <tool-use-id>toolu_9</tool-use-id> mean?"), None);
        assert_eq!(prompt("list the files"), None);
    }

    fn prompted(body: serde_json::Value) -> (Option<PeerFrame>, Option<SessionTitle>) {
        let mut event = serde_json::json!({"hook_event_name": "UserPromptSubmit", "session_id": "s1"});
        event
            .as_object_mut()
            .expect("an object")
            .extend(body.as_object().expect("an object").clone());
        match parse_value(&event) {
            Ok(Some(HookEvent::Prompt { peer, title, .. })) => (peer, title),
            other => panic!("{other:?}"),
        }
    }

    fn peer_of(text: &str) -> Option<PeerFrame> {
        prompted(serde_json::json!({"prompt": text})).0
    }

    fn parsed(body: &str) -> Option<PeerFrame> {
        Some(PeerFrame::Parsed { body: body.to_string() })
    }

    /// The exact prompt Claude Code 2.1.286 delivered to a receiving session, with its title.
    #[test]
    fn a_cross_session_message_carries_its_body() {
        let probe = "<cross-session-message from=\"uds:/tmp/appa-peer-probe/a.sock\" from-name=\"peer-a\" \
                     from-mode=\"prompting\">\nPROBE-UDS-7731 first line\n</cross-session-message>";
        let (peer, title) = prompted(serde_json::json!({
            "prompt": probe,
            "session_title": "peer-b",
            "prompt_id": "p1",
        }));
        assert_eq!(peer, parsed("PROBE-UDS-7731 first line"));
        assert_eq!(title, Some(SessionTitle::parse("peer-b").expect("a title")));

        assert_eq!(
            peer_of(
                "<cross-session-message from=\"uds:/a\" hop-chain=\"x>y\">\nline one\n\nline three\n</cross-session-message>"
            ),
            parsed("line one\n\nline three")
        );
        assert_eq!(
            peer_of(
                "<cross-session-message from=\"uds:/a\">\nquoted </cross-session-message> inside\n</cross-session-message>"
            ),
            parsed("quoted </cross-session-message> inside"),
            "only the closing line that ends the prompt closes the frame"
        );
        assert_eq!(
            peer_of("<cross-session-message from-session=\"s2\" from=\"pipe:appa-a\">\nhi\n</cross-session-message>"),
            parsed("hi")
        );
    }

    #[test]
    fn a_prompt_spelled_as_a_peer_frame_it_cannot_read_is_malformed() {
        for text in [
            "<cross-session-message from=\"uds:/a\">\nhi\n</cross-session-message>\nand more",
            "<cross-session-message from=\"uds:/a\">\nhi\n</cross-session-message>\n",
            "<cross-session-message from=\"uds:/a\">hi\n</cross-session-message>",
            "<cross-session-message from=\"uds:/a\">\nhi</cross-session-message>",
            "<cross-session-message from=uds:/a>\nhi\n</cross-session-message>",
            "<cross-session-messagefrom=\"uds:/a\">\nhi\n</cross-session-message>",
            "<cross-session-message",
        ] {
            assert_eq!(peer_of(text), Some(PeerFrame::Malformed), "{text:?}");
        }
    }

    /// Only a prompt that opens with the tag is a peer frame: leading whitespace, a mention
    /// in passing, and a task notification are ordinary prompts.
    #[test]
    fn a_prompt_not_opening_with_the_tag_is_no_peer_frame() {
        for text in [
            " <cross-session-message from=\"uds:/a\">\nhi\n</cross-session-message>",
            "what is <cross-session-message from=\"uds:/a\">?",
            "<task-notification>\n<tool-use-id>toolu_9</tool-use-id>",
            "list the files",
        ] {
            assert_eq!(peer_of(text), None, "{text:?}");
        }
        let (_, title) = prompted(serde_json::json!({"prompt": "hi", "session_title": " \n"}));
        assert_eq!(title, None, "an invalid title is no title");
        let (_, title) = prompted(serde_json::json!({"prompt": "hi"}));
        assert_eq!(title, None);
    }

    #[test]
    fn inline_spawn_return_fields_extract_into_declares_and_strip_from_arguments() {
        let body = serde_json::to_vec(&serde_json::json!({
            "hook_event_name": "PreToolUse",
            "session_id": "s1",
            "tool_name": "Agent",
            "tool_use_id": "toolu_1",
            "tool_input": {
                "prompt": "inspect logs",
                "return_label": { "trust": "untrusted", "audience": ["team"] },
            },
        }))
        .unwrap();
        let Some(HookEvent::ToolCall {
            call, spawn, declares, ..
        }) = parse(&body).unwrap()
        else {
            panic!("expected ToolCall");
        };
        assert_eq!(spawn, Some(SpawnKind::Single(appa_runtime_api::SpawnNaming::Unnamed)));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(call.arguments.get()).unwrap(),
            serde_json::json!({ "prompt": "inspect logs" })
        );
        assert_eq!(
            declares,
            Some(DeclaredReturn::Arguments(DeclaredArguments {
                label: Some(LabelSpelling {
                    trust: Some("untrusted".to_string()),
                    audience: Some(vec!["team".to_string()]),
                }),
                return_schema: None,
                no_return: false,
            }))
        );

        let schema_body = serde_json::to_vec(&serde_json::json!({
            "hook_event_name": "PreToolUse",
            "session_id": "s1",
            "tool_name": "Agent",
            "tool_use_id": "toolu_schema",
            "tool_input": {
                "prompt": "check status",
                "return_schema": {
                    "type": "object",
                    "properties": { "ok": { "type": "boolean" } },
                    "required": ["ok"],
                },
            },
        }))
        .unwrap();
        let Some(HookEvent::ToolCall {
            call: schema_call,
            declares: schema_declares,
            ..
        }) = parse(&schema_body).unwrap()
        else {
            panic!("expected ToolCall for inline return_schema");
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(schema_call.arguments.get()).unwrap(),
            serde_json::json!({ "prompt": "check status" })
        );
        assert_eq!(
            schema_declares,
            Some(DeclaredReturn::Arguments(DeclaredArguments {
                label: None,
                return_schema: Some(serde_json::json!({
                    "type": "object",
                    "properties": { "ok": { "type": "boolean" } },
                    "required": ["ok"],
                })),
                no_return: false,
            }))
        );

        let fan_out_schema = serde_json::to_vec(&serde_json::json!({
            "hook_event_name": "PreToolUse",
            "session_id": "s1",
            "prompt_id": "p1",
            "tool_name": "Workflow",
            "tool_use_id": "toolu_wf",
            "tool_input": {
                "script": "export default async () => ({})",
                "return_schema": { "type": "object" },
            },
        }))
        .unwrap();
        assert!(parse(&fan_out_schema).is_err());
    }
}
