//! A subagent's return declaration through the Claude Code hooks: declared at the spawn's
//! block without review, or right before the spawn so the spawn meets no block for it.
use crate::common;
use common::{claude_event, claude_hook, including_session_tool_rules, offers, repo_root};

use std::path::Path;

use appa_runtime::api::{
    EmbeddedPresentationOptions, ExecuteRemedyPlanArgs, LabelArgs, LabelSpelling, OfferId, RemedyArguments,
    RemedyAttempt, RemedyOutcome, Runtime,
};
use appa_runtime::config::Config;
use appa_runtime::hooks;
use appa_runtime_api::{
    Actor, AdapterName, HookDecision, HookEvent, OfferedReturn, PrincipalSource, RefusalClass, SpawnKind, SpawnNaming,
    WireDecision, WireEvent,
};

/// `claude -p` on Claude Code 2.1.257 starting one subagent with `Agent`.
fn events() -> Vec<serde_json::Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/hooks-sync.jsonl");
    std::fs::read_to_string(path)
        .expect("the recorded hook fixture is readable")
        .lines()
        .map(|line| serde_json::from_str(line).expect("each fixture line is JSON"))
        .collect()
}

fn hook(events: &[serde_json::Value], name: &str, tool: &str, subagent: bool) -> serde_json::Value {
    events
        .iter()
        .find(|event| {
            event["hook_event_name"] == name
                && event["tool_name"] == tool
                && event.get("agent_id").is_some() == subagent
        })
        .unwrap_or_else(|| panic!("the fixture carries a {name} {tool}"))
        .clone()
}

/// The shipped root with deterministic `Read` and `Bash` tools; `bash_delta` is what the
/// recorded Bash output carries.
fn deployment(bash_delta: &str) -> Runtime {
    deployment_where(AGENT_RULE, AGENT_RULE, bash_delta)
}

/// The shipped rule for `Agent`.
const AGENT_RULE: &str = "name = \"host/claude-code/Agent\"\ndelta = {}";

/// [`deployment`] with the shipped rule `from` replaced by `to`.
fn deployment_where(from: &str, to: &str, bash_delta: &str) -> Runtime {
    let example = std::fs::read_to_string(repo_root().join("marketplace/plugins/claude-code/default.appa.toml"))
        .expect("the shipped example is readable");
    assert!(example.contains(from), "the shipped example carries {from}");
    let example = example.replace(from, to);
    let (policy, externals) = example
        .split_once("[externals]")
        .expect("the example carries an [externals] table");
    let text = format!(
        "{policy}[[policy.tool]]\nname = \"host/claude-code/Read\"\ndelta = {{}}\n\
         [[policy.tool]]\nname = \"host/claude-code/Bash\"\n{bash_delta}\n[externals]{externals}"
    );
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let path = dir.path().join("appa.toml");
    std::fs::write(&path, including_session_tool_rules(dir.path(), &text)).expect("the deployment writes");
    let config = Config::load(&path).expect("the deployment loads");
    Runtime::open(config, dir.path().join("appa.db"), None).expect("the deployment opens")
}

fn parsed(event: &serde_json::Value) -> HookEvent {
    claude_event(event).expect("the recorded event maps to a hook event")
}

fn actor_of(event: &serde_json::Value) -> Actor {
    let HookEvent::ToolCall { actor, .. } = parsed(event) else {
        panic!("the event is a tool call");
    };
    actor
}

/// The spawn again under another call id and prompt: another subagent call.
fn another(spawn: &serde_json::Value) -> serde_json::Value {
    let mut spawn = spawn.clone();
    spawn["tool_use_id"] = serde_json::json!("toolu_test_second_spawn");
    spawn["tool_input"]["prompt"] = serde_json::json!("A second, different errand.");
    spawn
}

/// The model's control call declaring ahead of `spawn`, through its own PreToolUse hook: the
/// hook opens the session and vouches for the call, as it does before the tool runs.
async fn control_hook(runtime: &Runtime, spawn: &serde_json::Value, label: serde_json::Value) {
    control_hook_as(runtime, spawn, label, DECLARING_CALL).await;
}

/// The `tool_use_id` of the control call [`control_hook`] makes.
const DECLARING_CALL: &str = "toolu_test_declare_ahead";

async fn control_hook_as(runtime: &Runtime, spawn: &serde_json::Value, label: serde_json::Value, call: &str) {
    let mut control = spawn.clone();
    control["tool_name"] = serde_json::json!("mcp__appa__execute_remedy_plan");
    control["tool_use_id"] = serde_json::json!(call);
    control["tool_input"] = serde_json::json!({ "label": label });
    let (status, answer) = claude_hook(runtime, &control).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["hookSpecificOutput"]["permissionDecision"], "allow", "{answer}");
}

fn ahead(label: LabelArgs) -> ExecuteRemedyPlanArgs {
    ExecuteRemedyPlanArgs {
        offer_id: None,
        label: Some(label),
        return_schema: None,
        no_return: false,
    }
}

/// The embedding host's control call declaring ahead, under an attempt of its own.
async fn declare_ahead(runtime: &Runtime, actor: &Actor, args: ExecuteRemedyPlanArgs) -> RemedyOutcome {
    runtime
        .execute_embedded_remedy_with_options(
            actor,
            args,
            EmbeddedPresentationOptions::default(),
            Some(RemedyAttempt::fresh()),
        )
        .await
}

fn this_label() -> LabelArgs {
    LabelArgs {
        trust: None,
        audience: None,
    }
}

#[tokio::test]
async fn a_spawn_blocked_only_for_its_return_declares_without_review_and_is_steered_to_declare_ahead() {
    let runtime = deployment("delta = {}");
    let spawn = hook(&events(), "PreToolUse", "Agent", false);
    let HookDecision::DenyCall {
        feedback,
        offers,
        review,
        ..
    } = hooks::handle(&runtime, parsed(&spawn)).await
    else {
        panic!("an undeclared spawn is blocked");
    };
    assert!(review.is_empty(), "no plan asks anyone: {review:?}");
    assert!(
        !offers.is_empty() && offers.iter().all(|offer| offer.returns.is_some()),
        "every plan declares the return: {offers:?}"
    );
    assert!(!feedback.contains('<'), "no call carries a placeholder: {feedback}");
    assert!(
        feedback.contains("Next time, declare right before the subagent call: execute_remedy_plan(label: {trust: \""),
        "the block steers toward declaring ahead, with a ready call: {feedback}"
    );
    let offer = offers
        .iter()
        .find(|offer| offer.returns == Some(OfferedReturn::AsSpoken))
        .expect("the bare declaration is offered");
    let declared = runtime
        .execute_remedy_with(
            &actor_of(&spawn),
            OfferId(offer.id.clone()),
            RemedyArguments {
                label: Some(LabelSpelling::default()),
                return_schema: None,
                no_return: false,
            },
        )
        .await;
    assert!(matches!(declared, RemedyOutcome::Authorized { .. }), "{declared:?}");
    assert!(
        matches!(
            hooks::handle(&runtime, parsed(&spawn)).await,
            HookDecision::AllowCall { spawn: Some(_) }
        ),
        "the retried spawn releases"
    );
}

#[tokio::test]
async fn a_declaration_ahead_releases_the_next_spawn_without_a_block_and_only_that_spawn() {
    let runtime = deployment("delta = {}");
    let spawn = hook(&events(), "PreToolUse", "Agent", false);
    control_hook(&runtime, &spawn, serde_json::json!({})).await;
    let declared = declare_ahead(&runtime, &actor_of(&spawn), ahead(this_label())).await;
    let RemedyOutcome::Returned { value } = declared else {
        panic!("the declaration is taken, got {declared:?}");
    };
    assert!(value.starts_with("[appa] Declared."), "{value}");
    let decision = hooks::handle(&runtime, parsed(&spawn)).await;
    assert!(
        matches!(decision, HookDecision::AllowCall { spawn: Some(_) }),
        "the declared spawn releases at once: {decision:?}"
    );
    assert!(
        matches!(
            hooks::handle(&runtime, parsed(&another(&spawn))).await,
            HookDecision::DenyCall { .. }
        ),
        "the declaration covered one spawn"
    );
}

#[tokio::test]
async fn a_declaration_ahead_with_an_unknown_rank_is_refused() {
    let runtime = deployment("delta = {}");
    let spawn = hook(&events(), "PreToolUse", "Agent", false);
    control_hook(&runtime, &spawn, serde_json::json!({})).await;
    let declared = declare_ahead(
        &runtime,
        &actor_of(&spawn),
        ahead(LabelArgs {
            trust: Some("no-such-rank".to_string()),
            audience: None,
        }),
    )
    .await;
    assert!(matches!(declared, RemedyOutcome::Refused { .. }), "{declared:?}");
    assert!(
        matches!(
            hooks::handle(&runtime, parsed(&spawn)).await,
            HookDecision::DenyCall { .. }
        ),
        "nothing was held for the spawn"
    );
}

#[tokio::test]
async fn a_declaration_ahead_lapses_when_a_read_narrows_the_session_and_the_block_says_so() {
    let runtime = deployment("delta = { trust = \"suspicious\" }");
    let events = events();
    let spawn = hook(&events, "PreToolUse", "Agent", false);
    control_hook(&runtime, &spawn, serde_json::json!({})).await;
    let declared = declare_ahead(&runtime, &actor_of(&spawn), ahead(this_label())).await;
    assert!(matches!(declared, RemedyOutcome::Returned { .. }), "{declared:?}");

    // The parent runs a read that lowers its trust before it spawns.
    let mut read = hook(&events, "PreToolUse", "Bash", true);
    read.as_object_mut().unwrap().remove("agent_id");
    read.as_object_mut().unwrap().remove("agent_type");
    let (_, answer) = claude_hook(&runtime, &read).await;
    if answer["hookSpecificOutput"]["permissionDecision"] == "deny" {
        let reason = answer["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .expect("the block names its offers");
        let accepted = runtime
            .execute_remedy(
                &actor_of(&read),
                offers(reason).pop().expect("the narrowing is offered"),
            )
            .await;
        assert!(matches!(accepted, RemedyOutcome::Authorized { .. }), "{accepted:?}");
        let (_, answer) = claude_hook(&runtime, &read).await;
        assert_ne!(answer["hookSpecificOutput"]["permissionDecision"], "deny", "{answer}");
    }
    let mut result = hook(&events, "PostToolUse", "Bash", true);
    result.as_object_mut().unwrap().remove("agent_id");
    result.as_object_mut().unwrap().remove("agent_type");
    claude_hook(&runtime, &result).await;
    let root = actor_of(&spawn).root;
    assert_eq!(runtime.status(&root).expect("the root answers").trust, "suspicious");

    let HookDecision::DenyCall { feedback, .. } = hooks::handle(&runtime, parsed(&spawn)).await else {
        panic!("a lapsed declaration leaves the spawn blocked");
    };
    assert!(
        feedback.starts_with("[appa] The return you declared ahead lapsed"),
        "the block says the declaration lapsed: {feedback}"
    );
    assert!(
        feedback.contains("changed this session's label. Apply a plan below."),
        "the lapse points at the declaration plans the block offers at the new label: {feedback}"
    );
}

/// The root's own turn ends, as Claude Code's `Stop` hook reports it.
fn stop(events: &[serde_json::Value]) -> serde_json::Value {
    events
        .iter()
        .find(|event| event["hook_event_name"] == "Stop")
        .expect("the fixture carries the root's Stop")
        .clone()
}

#[tokio::test]
async fn a_declaration_ahead_does_not_outlive_its_turn() {
    let runtime = deployment("delta = {}");
    let events = events();
    let spawn = hook(&events, "PreToolUse", "Agent", false);
    control_hook(&runtime, &spawn, serde_json::json!({})).await;
    let declared = declare_ahead(&runtime, &actor_of(&spawn), ahead(this_label())).await;
    assert!(matches!(declared, RemedyOutcome::Returned { .. }), "{declared:?}");
    let (status, answer) = claude_hook(&runtime, &stop(&events)).await;
    assert_eq!(status, 200, "{answer}");

    let HookDecision::DenyCall { feedback, .. } = hooks::handle(&runtime, parsed(&spawn)).await else {
        panic!("a spawn in the next turn needs its own declaration");
    };
    assert!(
        feedback.starts_with("[appa] Blocked:"),
        "the earlier turn's declaration left no notice: {feedback}"
    );
}

#[tokio::test]
async fn a_declaration_ahead_that_no_offer_fits_is_dropped_and_the_block_says_so() {
    // The spawn needs a person's review beside its declaration.
    let runtime = deployment_where(
        AGENT_RULE,
        "name = \"host/claude-code/Agent\"\nrequires = { attention = [\"human-approval\"] }\ndelta = {}",
        "delta = {}",
    );
    let spawn = hook(&events(), "PreToolUse", "Agent", false);
    let HookDecision::DenyCall { offers, .. } = hooks::handle(&runtime, parsed(&spawn)).await else {
        panic!("an undeclared spawn is blocked");
    };
    let offer = offers
        .iter()
        .find(|offer| offer.returns == Some(OfferedReturn::AsSpoken))
        .expect("the bare declaration is offered");
    let declared = runtime
        .execute_remedy_with(
            &actor_of(&spawn),
            OfferId(offer.id.clone()),
            RemedyArguments {
                label: Some(LabelSpelling::default()),
                return_schema: None,
                no_return: false,
            },
        )
        .await;
    assert!(matches!(declared, RemedyOutcome::Authorized { .. }), "{declared:?}");

    // The declaration stands, so the same call is planned on the review alone. A call first
    // recorded with no declaration never takes one, so the host's next delivery of it under a
    // new call id takes the declaration made ahead.
    control_hook(&runtime, &spawn, serde_json::json!({})).await;
    let ahead = declare_ahead(&runtime, &actor_of(&spawn), ahead(this_label())).await;
    assert!(matches!(ahead, RemedyOutcome::Returned { .. }), "{ahead:?}");
    let mut retried = spawn.clone();
    retried["tool_use_id"] = serde_json::json!("toolu_test_retried_spawn");
    let HookDecision::DenyCall { feedback, offers, .. } = hooks::handle(&runtime, parsed(&retried)).await else {
        panic!("the review still blocks the spawn");
    };
    assert!(!offers.is_empty(), "the review is offered");
    assert!(
        feedback.starts_with(
            "[appa] The return you declared ahead does not fit this call, so it was not applied. Apply a plan below."
        ),
        "the block says the declaration was not applied: {feedback}"
    );
}

fn prompt(events: &[serde_json::Value]) -> serde_json::Value {
    events
        .iter()
        .find(|event| event["hook_event_name"] == "UserPromptSubmit")
        .expect("the fixture carries the root's prompt")
        .clone()
}

/// Archestra's order: the prompt, the declaration, then the spawn, whose first call settles
/// what the prompt left open. That settling is housekeeping, not the turn's end.
#[tokio::test]
async fn an_embedded_spawn_after_its_prompt_takes_the_declaration_made_in_the_turn() {
    let runtime = deployment("delta = {}");
    let events = events();
    let spawn = hook(&events, "PreToolUse", "Agent", false);
    let start = HookEvent::SessionStart {
        root: actor_of(&spawn).root,
        principal: None,
        address: None,
        title: None,
        launch: None,
        start: None,
        settings: Default::default(),
    };
    hooks::handle_embedded(&runtime, start).await;
    hooks::handle_embedded(&runtime, parsed(&prompt(&events))).await;
    let declared = declare_ahead(&runtime, &actor_of(&spawn), ahead(this_label())).await;
    assert!(matches!(declared, RemedyOutcome::Returned { .. }), "{declared:?}");
    let decision = hooks::handle_embedded(&runtime, parsed(&spawn)).await.decision;
    assert!(
        matches!(decision, HookDecision::AllowCall { spawn: Some(_) }),
        "{decision:?}"
    );
}

fn lifecycle(events: &[serde_json::Value], name: &str) -> serde_json::Value {
    events
        .iter()
        .find(|event| event["hook_event_name"] == name)
        .unwrap_or_else(|| panic!("the fixture carries a {name}"))
        .clone()
}

/// The block also offers the floor at the lowest trust with this session's audience. Declared
/// ahead as spelled, it lets a subagent accept a read that lowers its trust and still return;
/// the return lowers this session's trust to that floor and leaves its audience.
#[tokio::test]
async fn a_lower_trust_floor_declared_ahead_lets_a_subagent_whose_trust_drops_return() {
    let runtime = deployment("delta = { trust = \"suspicious\" }");
    let events = events();
    let spawn = hook(&events, "PreToolUse", "Agent", false);
    let HookDecision::DenyCall { feedback, .. } = hooks::handle(&runtime, parsed(&spawn)).await else {
        panic!("an undeclared spawn is blocked");
    };
    assert!(
        feedback.contains("execute_remedy_plan(label: {trust: \"suspicious\", audience: [\"public\"]})"),
        "the block names the lower-trust floor as a ready call: {feedback}"
    );

    control_hook(
        &runtime,
        &spawn,
        serde_json::json!({ "trust": "suspicious", "audience": ["public"] }),
    )
    .await;
    let declared = declare_ahead(
        &runtime,
        &actor_of(&spawn),
        ahead(LabelArgs {
            trust: Some("suspicious".to_string()),
            audience: Some(vec!["public".to_string()]),
        }),
    )
    .await;
    assert!(matches!(declared, RemedyOutcome::Returned { .. }), "{declared:?}");
    // The blocked call took no declaration, so the next subagent call takes it.
    assert!(matches!(
        hooks::handle(&runtime, parsed(&another(&spawn))).await,
        HookDecision::AllowCall { spawn: Some(_) }
    ));

    let (status, answer) = claude_hook(&runtime, &lifecycle(&events, "SubagentStart")).await;
    assert_eq!(status, 200, "{answer}");
    let read = hook(&events, "PreToolUse", "Bash", true);
    let (_, answer) = claude_hook(&runtime, &read).await;
    let reason = answer["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .expect("the read that lowers the subagent's trust is blocked with its offers");
    let accepted = runtime
        .execute_remedy(
            &actor_of(&read),
            offers(reason).pop().expect("the floor admits the narrowing"),
        )
        .await;
    assert!(matches!(accepted, RemedyOutcome::Authorized { .. }), "{accepted:?}");
    let (_, answer) = claude_hook(&runtime, &read).await;
    assert_ne!(answer["hookSpecificOutput"]["permissionDecision"], "deny", "{answer}");
    claude_hook(&runtime, &hook(&events, "PostToolUse", "Bash", true)).await;

    let (status, answer) = claude_hook(&runtime, &lifecycle(&events, "SubagentStop")).await;
    assert_eq!(
        (status, answer),
        (200, serde_json::json!({})),
        "the return crosses at the stop"
    );
    let parent = runtime.status(&actor_of(&spawn).root).expect("the root answers");
    assert_eq!(
        (parent.trust.as_str(), parent.audience.as_str()),
        ("suspicious", "public")
    );
}

/// The floor at the lowest trust and audience `self`, spelled as the spawn block offers it.
const SELF_FLOOR: &str = "{trust: \"suspicious\", audience: [\"self\"]}";

/// A subagent's private read, declared ahead under `trust` and `audience`: its runtime and the
/// read's hook answer.
async fn private_read_under(trust: &str, audience: &str) -> (Runtime, serde_json::Value) {
    let runtime = deployment("delta = { trust = \"suspicious\", audience = [\"self\"] }");
    let events = events();
    let spawn = hook(&events, "PreToolUse", "Agent", false);
    control_hook(
        &runtime,
        &spawn,
        serde_json::json!({ "trust": trust, "audience": [audience] }),
    )
    .await;
    let declared = declare_ahead(
        &runtime,
        &actor_of(&spawn),
        ahead(LabelArgs {
            trust: Some(trust.to_string()),
            audience: Some(vec![audience.to_string()]),
        }),
    )
    .await;
    assert!(matches!(declared, RemedyOutcome::Returned { .. }), "{declared:?}");
    assert!(matches!(
        hooks::handle(&runtime, parsed(&spawn)).await,
        HookDecision::AllowCall { spawn: Some(_) }
    ));
    let (status, answer) = claude_hook(&runtime, &lifecycle(&events, "SubagentStart")).await;
    assert_eq!(status, 200, "{answer}");
    let (_, answer) = claude_hook(&runtime, &hook(&events, "PreToolUse", "Bash", true)).await;
    (runtime, answer)
}

/// A subagent that reads private data, such as an internal site. The spawn block offers the
/// floor at audience `self`. A subagent declared under `public` cannot take the read and names
/// that floor for its parent; declared under it, the subagent takes the read.
#[tokio::test]
async fn a_subagent_below_its_floor_names_the_floor_that_admits_its_read() {
    let runtime = deployment("delta = { trust = \"suspicious\", audience = [\"self\"] }");
    let spawn = hook(&events(), "PreToolUse", "Agent", false);
    let HookDecision::DenyCall { feedback, .. } = hooks::handle(&runtime, parsed(&spawn)).await else {
        panic!("an undeclared spawn is blocked");
    };
    assert!(
        feedback.contains(&format!("execute_remedy_plan(label: {SELF_FLOOR})")),
        "the block offers the audience-lowered floor as a ready call: {feedback}"
    );

    let (_, answer) = private_read_under("suspicious", "public").await;
    let reason = answer["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .expect("the read below the floor is blocked");
    assert!(
        reason.contains(SELF_FLOOR),
        "the block names the floor the parent should declare: {reason}"
    );
    assert!(
        offers(reason).is_empty(),
        "the named floor is advice to relay, not an offer: {reason}"
    );

    let (runtime, answer) = private_read_under("suspicious", "self").await;
    let reason = answer["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .expect("the read is blocked with its offers");
    let read = hook(&events(), "PreToolUse", "Bash", true);
    let accepted = runtime
        .execute_remedy(
            &actor_of(&read),
            offers(reason).pop().expect("the named floor admits the narrowing"),
        )
        .await;
    assert!(matches!(accepted, RemedyOutcome::Authorized { .. }), "{accepted:?}");
}

/// `claude -p` running a `Workflow` script that starts subagents: a fan-out spawn.
fn workflow_events() -> Vec<serde_json::Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/hooks-workflow-pipeline.jsonl");
    std::fs::read_to_string(path)
        .expect("the recorded hook fixture is readable")
        .lines()
        .map(|line| serde_json::from_str(line).expect("each fixture line is JSON"))
        .collect()
}

#[tokio::test]
async fn a_fan_out_spawn_drops_a_declaration_ahead_and_declares_at_its_block() {
    let runtime = deployment("delta = {}");
    let workflow = hook(&workflow_events(), "PreToolUse", "Workflow", false);
    control_hook(&runtime, &workflow, serde_json::json!({})).await;
    let declared = declare_ahead(&runtime, &actor_of(&workflow), ahead(this_label())).await;
    assert!(matches!(declared, RemedyOutcome::Returned { .. }), "{declared:?}");

    let HookDecision::DenyCall { feedback, offers, .. } = hooks::handle(&runtime, parsed(&workflow)).await else {
        panic!("the fan-out spawn declares at its block");
    };
    assert!(!offers.is_empty(), "its declarations are offered");
    assert!(
        feedback.starts_with(
            "[appa] A return declared ahead covers a single subagent call, so it was not applied. A call that \
             starts several subagents declares at its block. Apply a plan below."
        ),
        "the block says why the declaration was not applied: {feedback}"
    );
    assert!(
        !feedback.contains("Next time, declare right before"),
        "a fan-out spawn is not steered to declare ahead: {feedback}"
    );

    // The dropped declaration does not reach a later single spawn.
    let mut single = workflow.clone();
    single["tool_name"] = serde_json::json!("Agent");
    single["tool_use_id"] = serde_json::json!("toolu_test_single_after_workflow");
    single["tool_input"] = serde_json::json!({
        "description": "One errand",
        "prompt": "Say hello.",
        "subagent_type": "general-purpose",
    });
    let HookDecision::DenyCall { feedback, .. } = hooks::handle(&runtime, parsed(&single)).await else {
        panic!("the single spawn needs its own declaration");
    };
    assert!(feedback.starts_with("[appa] Blocked:"), "{feedback}");
}

/// `event`'s tool call carrying the return its host declares for it.
fn declaring(event: &serde_json::Value, declares: RemedyArguments) -> HookEvent {
    let mut event = parsed(event);
    let HookEvent::ToolCall { declares: carried, .. } = &mut event else {
        panic!("the event is a tool call");
    };
    *carried = Some(appa_runtime_api::DeclaredReturn::Arguments(declares));
    event
}

fn this_floor() -> RemedyArguments {
    RemedyArguments {
        label: Some(LabelSpelling::default()),
        return_schema: None,
        no_return: false,
    }
}

/// The spawn again under another call id, with the same tool and arguments.
fn redelivered(spawn: &serde_json::Value) -> serde_json::Value {
    let mut spawn = spawn.clone();
    spawn["tool_use_id"] = serde_json::json!("toolu_test_same_bytes_spawn");
    spawn
}

#[tokio::test]
async fn a_spawn_that_declares_its_return_is_released_by_its_own_hook_and_only_that_spawn() {
    let runtime = deployment("delta = {}");
    let events = events();
    let spawn = hook(&events, "PreToolUse", "Agent", false);
    let decision = hooks::handle(&runtime, declaring(&spawn, this_floor())).await;
    assert!(
        matches!(decision, HookDecision::AllowCall { spawn: Some(_) }),
        "{decision:?}"
    );
    let (status, answer) = claude_hook(&runtime, &lifecycle(&events, "SubagentStart")).await;
    assert_eq!(status, 200, "{answer}");
    let HookDecision::DenyCall { offers, .. } = hooks::handle(&runtime, parsed(&redelivered(&spawn))).await else {
        panic!("the declaration covered one spawn");
    };
    assert!(
        offers
            .iter()
            .any(|offer| offer.returns == Some(OfferedReturn::AsSpoken)),
        "the second spawn is offered a declaration of its own: {offers:?}"
    );
}

/// A declaring spawn behind one whose child has not bound yet is held, and released by its
/// own declaration once that child binds.
#[tokio::test]
async fn a_declaring_spawn_held_behind_an_unbound_one_is_released_once_that_child_binds() {
    let runtime = deployment("delta = {}");
    let events = events();
    let spawn = hook(&events, "PreToolUse", "Agent", false);
    assert!(matches!(
        hooks::handle(&runtime, declaring(&spawn, this_floor())).await,
        HookDecision::AllowCall { spawn: Some(_) }
    ));
    let held = hooks::handle(&runtime, declaring(&another(&spawn), this_floor()));
    tokio::pin!(held);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(300), &mut held)
            .await
            .is_err(),
        "the second spawn waits for the first child"
    );
    let (status, answer) = claude_hook(&runtime, &lifecycle(&events, "SubagentStart")).await;
    assert_eq!(status, 200, "{answer}");
    let decision = held.await;
    assert!(
        matches!(decision, HookDecision::AllowCall { spawn: Some(_) }),
        "{decision:?}"
    );
}

/// `event` as the Claude Code client puts it on the wire.
fn on_the_wire(event: &serde_json::Value) -> serde_json::Value {
    let body = serde_json::to_vec(event).expect("the event serializes");
    let event = (appa_adapter_claude_code::codec().parse)(&body)
        .expect("the event parses")
        .expect("the event is gated");
    serde_json::to_value(WireEvent::from_event(AdapterName::ClaudeCode, &event).expect("the event translates"))
        .expect("the wire event serializes")
}

async fn answered(runtime: &Runtime, body: &serde_json::Value) -> (u16, serde_json::Value) {
    let body = serde_json::to_vec(body).expect("the body serializes");
    hooks::answer(
        runtime,
        &appa_adapter_claude_code::adapter(),
        PrincipalSource::None,
        &body,
    )
    .await
}

#[tokio::test]
async fn a_spawn_declaring_its_return_on_the_wire_is_answered_with_its_binding() {
    let runtime = deployment("delta = {}");
    let mut spawn = on_the_wire(&hook(&events(), "PreToolUse", "Agent", false));
    spawn["declares"] = serde_json::json!({ "label": {} });
    let (status, answer) = answered(&runtime, &spawn).await;
    assert_eq!(status, 200, "{answer}");
    let decision = serde_json::from_value::<WireDecision>(answer.clone())
        .expect("the answer is a decision")
        .into_decision();
    assert!(
        matches!(decision, Ok(HookDecision::AllowCall { spawn: Some(_) })),
        "{answer}"
    );
}

#[tokio::test]
async fn a_return_declared_on_the_wire_for_a_call_that_starts_no_subagent_writes_nothing() {
    let runtime = deployment("delta = {}");
    let mut read = hook(&events(), "PreToolUse", "Bash", true);
    read.as_object_mut().unwrap().remove("agent_id");
    read.as_object_mut().unwrap().remove("agent_type");
    let root = actor_of(&read).root;
    let mut read = on_the_wire(&read);
    read["declares"] = serde_json::json!({ "label": {} });
    let (status, answer) = answered(&runtime, &read).await;
    assert_eq!(status, 409, "{answer}");
    assert!(
        serde_json::from_value::<WireDecision>(answer.clone()).is_err(),
        "refused as the event is read, before any decision: {answer}"
    );
    assert!(runtime.status(&root).is_none(), "no root was opened for the call");
}

#[tokio::test]
async fn a_return_declared_on_a_call_that_starts_no_subagent_is_refused_while_fan_out_releases() {
    let runtime = deployment("delta = {}");
    let mut read = hook(&events(), "PreToolUse", "Bash", true);
    read.as_object_mut().unwrap().remove("agent_id");
    read.as_object_mut().unwrap().remove("agent_type");
    let workflow = hook(&workflow_events(), "PreToolUse", "Workflow", false);
    let mut control = hook(&events(), "PreToolUse", "Agent", false);
    control["tool_name"] = serde_json::json!("mcp__appa__execute_remedy_plan");
    control["tool_input"] = serde_json::json!({ "label": {} });
    // An embedding host that tags its own control call as a single spawn.
    let mut control = declaring(&control, this_floor());
    let HookEvent::ToolCall { spawn, .. } = &mut control else {
        panic!("the event is a tool call");
    };
    *spawn = Some(SpawnKind::Single(SpawnNaming::Unnamed));
    let events = [declaring(&read, this_floor()), control];
    for event in events {
        let decision = hooks::handle(&runtime, event).await;
        assert!(
            matches!(
                decision,
                HookDecision::Refuse {
                    class: RefusalClass::Spawn,
                    ..
                }
            ),
            "{decision:?}"
        );
    }

    // A fan-out spawn (`Workflow`) accepts argument declarations (`as_spoken`, `floor`, `no_return`)
    // directly on Turn 1 without a two-turn control block.
    for event in &workflow_events()[..2] {
        hooks::handle(&runtime, parsed(event)).await;
    }
    let released = hooks::handle(&runtime, declaring(&workflow, this_floor())).await;
    assert!(matches!(released, HookDecision::AllowCall { .. }), "{released:?}");
}

/// The daemon's control tool, served over MCP as `appa runtime` serves it to Claude Code.
#[cfg(feature = "daemon")]
mod over_mcp {
    use super::*;
    use rmcp::service::{ClientLifecycleMode, ClientServiceExt};
    use std::sync::Arc;

    async fn served(runtime: Arc<Runtime>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback port is available");
        let url = format!(
            "http://{}/mcp",
            listener.local_addr().expect("the socket has an address")
        );
        let app = axum::Router::new().nest_service(
            "/mcp",
            appa_runtime::mcp::service(runtime, appa_runtime::yell::Harness::ClaudeCode),
        );
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        url
    }

    /// One `execute_remedy_plan` call declaring this session's label, naming `call` in its
    /// `_meta` as Claude Code does: the reply's text, and whether it failed.
    async fn declare_over_mcp(url: &str, call: Option<&str>) -> (String, bool) {
        let transport = rmcp::transport::StreamableHttpClientTransport::from_uri(url.to_string());
        let client =
            ().serve_with_lifecycle(transport, ClientLifecycleMode::Initialize)
                .await
                .expect("the client starts");
        let mut params = rmcp::model::CallToolRequestParams::default();
        params.name = "execute_remedy_plan".into();
        params.arguments = serde_json::json!({ "label": {} }).as_object().cloned();
        params.meta = call.map(|call| {
            rmcp::model::RequestMetaObject::from(
                serde_json::json!({ "claudecode/toolUseId": call })
                    .as_object()
                    .cloned()
                    .expect("the meta is an object"),
            )
        });
        let result = client.call_tool(params).await.expect("the control tool answers");
        client.cancel().await.ok();
        (format!("{:?}", result.content), result.is_error == Some(true))
    }

    /// The spawn again in another Claude Code session.
    fn in_another_session(spawn: &serde_json::Value) -> serde_json::Value {
        let mut spawn = spawn.clone();
        spawn["session_id"] = serde_json::json!("5d3c1d0e-7f0a-4c55-9a6e-2b1f6f0c9a11");
        spawn["transcript_path"] = serde_json::json!("/recorded/5d3c1d0e-7f0a-4c55-9a6e-2b1f6f0c9a11.jsonl");
        spawn["tool_use_id"] = serde_json::json!("toolu_test_other_session_spawn");
        spawn
    }

    #[tokio::test]
    async fn a_declaration_ahead_over_mcp_releases_the_spawn_its_hook_vouched_for() {
        let runtime = Arc::new(deployment("delta = {}"));
        let url = served(Arc::clone(&runtime)).await;
        let spawn = hook(&events(), "PreToolUse", "Agent", false);
        control_hook(&runtime, &spawn, serde_json::json!({})).await;
        let (text, failed) = declare_over_mcp(&url, Some(DECLARING_CALL)).await;
        assert!(!failed && text.contains("[appa] Declared."), "{text}");
        assert!(
            matches!(
                hooks::handle(&runtime, parsed(&spawn)).await,
                HookDecision::AllowCall { spawn: Some(_) }
            ),
            "the spawn meets no block for its return"
        );
    }

    /// Claude Code's order: a declaration over MCP, then the turn's `Stop`, then the next
    /// prompt. The spawn in the next turn meets its plain block.
    #[tokio::test]
    async fn a_declaration_over_mcp_does_not_outlive_its_turn() {
        let runtime = Arc::new(deployment("delta = {}"));
        let url = served(Arc::clone(&runtime)).await;
        let events = events();
        let spawn = hook(&events, "PreToolUse", "Agent", false);
        let (status, answer) = claude_hook(&runtime, &prompt(&events)).await;
        assert_eq!(status, 200, "{answer}");
        control_hook(&runtime, &spawn, serde_json::json!({})).await;
        let (text, failed) = declare_over_mcp(&url, Some(DECLARING_CALL)).await;
        assert!(!failed, "{text}");
        for event in [stop(&events), prompt(&events)] {
            let (status, answer) = claude_hook(&runtime, &event).await;
            assert_eq!(status, 200, "{answer}");
        }
        assert!(matches!(
            hooks::handle(&runtime, parsed(&spawn)).await,
            HookDecision::DenyCall { .. }
        ));
    }

    #[tokio::test]
    async fn two_sessions_declaring_alike_at_once_both_declare() {
        let runtime = Arc::new(deployment("delta = {}"));
        let url = served(Arc::clone(&runtime)).await;
        let first = hook(&events(), "PreToolUse", "Agent", false);
        let second = in_another_session(&first);
        control_hook_as(&runtime, &first, serde_json::json!({}), "toolu_test_first_declares").await;
        control_hook_as(&runtime, &second, serde_json::json!({}), "toolu_test_second_declares").await;
        for call in ["toolu_test_first_declares", "toolu_test_second_declares"] {
            let (text, failed) = declare_over_mcp(&url, Some(call)).await;
            assert!(!failed && text.contains("[appa] Declared."), "{call}: {text}");
        }
        for spawn in [&first, &second] {
            assert!(
                matches!(
                    hooks::handle(&runtime, parsed(spawn)).await,
                    HookDecision::AllowCall { spawn: Some(_) }
                ),
                "each session's spawn releases under its own declaration"
            );
        }
    }

    #[tokio::test]
    async fn a_declaration_that_names_no_call_is_refused_with_the_way_through_the_block() {
        let runtime = Arc::new(deployment("delta = {}"));
        let url = served(Arc::clone(&runtime)).await;
        let spawn = hook(&events(), "PreToolUse", "Agent", false);
        control_hook(&runtime, &spawn, serde_json::json!({})).await;
        // A Claude Code that sends no `_meta` names no call, so the hook's vouch is not found.
        let (text, failed) = declare_over_mcp(&url, None).await;
        assert!(failed, "{text}");
        assert!(
            text.contains("Call the subagent tool now, and apply the declaration plan its block offers."),
            "{text}"
        );
        assert!(
            matches!(
                hooks::handle(&runtime, parsed(&spawn)).await,
                HookDecision::DenyCall { .. }
            ),
            "nothing was declared"
        );
    }
}
