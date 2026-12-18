//! The temporal plugin as Annotator and recorder behind the real runtime and the real hook
//! path. A deploy needs a successful backup of the same environment within the hour, and runs
//! at most twice an hour; charges total at most 1 an hour; a frozen tool's calendar has ended.
//! The backup keeps its own contract and is only recorded.

use std::sync::Arc;
use std::time::{Duration, Instant};

use appa_runtime::api::Runtime;
use appa_runtime::config::Config;
use appa_runtime::hooks;
use appa_runtime_api::{Actor, HookDecision, HookEvent, OutcomeBody, ProposedCall, ToolOutcome, TrajectoryId};
use serde_json::{Value, json};

const APPA: &str = env!("CARGO_BIN_EXE_appa");

const SETTLE_WAIT: Duration = Duration::from_millis(3000);

const PLUGIN_CONFIG: &str = r#"
store = "temporal.json"
settle_wait_ms = 3000

[[recency]]
tool = "mcp/ops/deploy"
after = "mcp/ops/backup"
within = "1h"
match = { env = "env" }

[[rate]]
tool = "mcp/ops/deploy"
at_most = 2
within = "1h"

[[total]]
tool = "mcp/pay/charge"
sum = "amount"
at_most = 1
within = "1h"

[[calendar]]
tool = "mcp/ops/freeze"
last_date = "2000-01-01"
"#;

fn policy(plugin_config: &std::path::Path) -> String {
    let config = plugin_config.display().to_string();
    // Every delivery arrives late, so a call proposed right after another's result is judged
    // before that call's records reach the store unless the Annotator waits for them.
    let late = "sleep 0.5; exec \"$0\" temporal record --config \"$1\"";
    format!(
        r#"
[policy]
version = 2

[[policy.annotator]]
name = "temporal"
marks = ["blocked"]

[[policy.tool]]
name = "mcp/ops/backup"
delta = {{}}
recorder = "temporal"

[[policy.tool]]
name = "mcp/ops/deploy"
annotator = "temporal"
recorder = "temporal"

[[policy.tool]]
name = "mcp/pay/charge"
annotator = "temporal"
recorder = "temporal"

[[policy.tool]]
name = "mcp/ops/freeze"
annotator = "temporal"

[externals]
timeout_ms = 20000
max_body_bytes = 65536

[externals.annotators.temporal]
command = [{APPA:?}, "temporal", "annotate", "--config", {config:?}]

[externals.recorders.temporal]
command = ["sh", "-c", {late:?}, {APPA:?}, {config:?}]
"#
    )
}

fn actor() -> Actor {
    Actor {
        root: TrajectoryId("session".to_string()),
        child: None,
    }
}

fn call(tool: &str, arguments: &Value) -> ProposedCall {
    ProposedCall {
        tool: tool.to_string(),
        arguments: serde_json::value::to_raw_value(arguments).unwrap(),
        cwd: None,
    }
}

/// Propose a call, and when it is released, report it run successfully.
async fn attempt(runtime: &Arc<Runtime>, tool: &str, arguments: Value) -> bool {
    let event = HookEvent::ToolCall {
        actor: actor(),
        call: call(tool, &arguments),
        call_id: None,
        spawn: None,
        prompt: None,
        ruling: None,
        declares: None,
    };
    match hooks::handle(runtime, event).await {
        HookDecision::AllowCall { spawn: None } => {}
        HookDecision::DenyCall { feedback, .. } => {
            assert!(
                !feedback.contains("offer_id"),
                "a temporal block is `blocked`, which no remedy unblocks: {feedback}"
            );
            return false;
        }
        other => panic!("{tool}: {other:?}"),
    }
    let event = HookEvent::ToolResult {
        actor: actor(),
        call: call(tool, &arguments),
        call_id: None,
        outcome: ToolOutcome::Success {
            body: OutcomeBody::Available("ok".to_string()),
        },
    };
    assert_eq!(hooks::handle(runtime, event).await, HookDecision::Ack);
    true
}

#[tokio::test(flavor = "multi_thread")]
async fn rules_over_time_and_recorded_calls_gate_calls_through_the_runtime() {
    let dir = tempfile::tempdir().unwrap();
    let plugin_config = dir.path().join("temporal.toml");
    std::fs::write(&plugin_config, PLUGIN_CONFIG).unwrap();
    let config_path = dir.path().join("appa.toml");
    std::fs::write(&config_path, policy(&plugin_config)).unwrap();
    let runtime =
        Arc::new(Runtime::open(Config::load(&config_path).unwrap(), dir.path().join("appa.db"), None).unwrap());
    let start = HookEvent::SessionStart {
        root: actor().root,
        principal: None,
        address: None,
        title: None,
        launch: None,
        start: None,
        settings: Default::default(),
    };
    assert_eq!(hooks::handle(&runtime, start).await, HookDecision::Ack);

    const BACKUP: &str = "mcp/ops/backup";
    const DEPLOY: &str = "mcp/ops/deploy";
    const CHARGE: &str = "mcp/pay/charge";
    let env = |name: &str| json!({ "env": name });
    assert!(!attempt(&runtime, DEPLOY, env("prod")).await, "no backup yet");
    assert!(attempt(&runtime, BACKUP, env("prod")).await);
    assert!(
        !attempt(&runtime, DEPLOY, env("staging")).await,
        "the backup was of prod, and the rule matches the environment"
    );
    // Proposed the moment the backup's result is reported: the backup's records may still be
    // on their way, and the deploy waits for them rather than read a stale history.
    assert!(
        attempt(&runtime, DEPLOY, env("prod")).await,
        "the first deploy after the backup"
    );
    assert!(
        attempt(&runtime, DEPLOY, env("prod")).await,
        "the second deploy within the hour"
    );
    assert!(
        !attempt(&runtime, DEPLOY, env("prod")).await,
        "a third deploy within the hour"
    );

    let charge = |amount: Value| json!({ "amount": amount, "to": "acme" });
    assert!(attempt(&runtime, CHARGE, charge(json!(0.4))).await);
    assert!(attempt(&runtime, CHARGE, charge(json!("0.6"))).await, "exactly the cap");
    assert!(!attempt(&runtime, CHARGE, charge(json!(0.01))).await, "over the cap");

    let started = Instant::now();
    assert!(
        !attempt(&runtime, "mcp/ops/freeze", json!({})).await,
        "the calendar has ended"
    );
    assert!(
        started.elapsed() < SETTLE_WAIT,
        "a calendar block stands at once: no record could lift it"
    );

    let store: Value = serde_json::from_slice(&std::fs::read(dir.path().join("temporal.json")).unwrap()).unwrap();
    let calls: Vec<(&str, &Value)> = store["calls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|call| (call["tool"].as_str().unwrap(), &call["arguments"]))
        .collect();
    assert_eq!(
        calls,
        [
            (BACKUP, &env("prod")),
            (DEPLOY, &env("prod")),
            (DEPLOY, &env("prod")),
            (CHARGE, &charge(json!(0.4))),
            (CHARGE, &charge(json!("0.6"))),
        ],
        "only allowed calls of the tools a rule counts enter the store"
    );
}
