//! LogBrew battery: internal telemetry reads, reviewed writes, new keys kept with the viewer.
use crate::common;

use appa_runtime::api::{AuditEvent, Remedies, RemedyOutcome, Runtime};
use appa_runtime::config::Config;
use appa_runtime::replay;
use appa_runtime_api::{HookDecision, ProposedCall, RefusalClass};
use axum::{Router, routing::post};
use common::{actor, battery_runtime, propose, ran, raw, repo_root, root, serve, unsanitized_offer_of};
use std::sync::Arc;

fn call(tool: &str, args: serde_json::Value) -> ProposedCall {
    ProposedCall {
        tool: format!("mcp/logbrew/{tool}"),
        arguments: raw(args),
        cwd: None,
    }
}

/// The session acts for Alice; the account's people are Alice and Bob.
async fn runtime(dir: &tempfile::TempDir) -> Arc<Runtime> {
    let router = Router::new().route(
        "/audience",
        post(|body: String| async move {
            let request: serde_json::Value = serde_json::from_str(&body).unwrap();
            let members = if request["artifact"]["selector"] == "viewer" {
                vec!["alice@corp.example"]
            } else {
                vec!["alice@corp.example", "bob@corp.example"]
            };
            serde_json::json!({ "version": 1, "answer": { "members": members } }).to_string()
        }),
    );
    let source = serve(router).await;
    battery_runtime(
        dir.path(),
        "logbrew",
        &format!(
            r#"[policy]
version = 2

[policy.audience]
self = ["people:viewer"]
internal = ["people:members"]

[[policy.authority]]
name = "logbrew-operator"
permits = {{ trust_below = "trusted", attention = ["logbrew-review"] }}

[externals]
timeout_ms = 30000
review_timeout_ms = 600000
max_body_bytes = 1048576

[externals.authorities.logbrew-operator]
# Approves when asked. The stock "approve" is applied at the block, which this test reads.
command = ["/bin/sh", "-c", 'cat > /dev/null; printf "%s" "{{\"version\":1,\"answer\":{{\"ruling\":\"approve\"}}}}"']

[externals.audience.people]
url = "{source}/audience"
selectors = [{{ template = "viewer", feeds = "self" }}, {{ template = "members", feeds = "internal" }}]
"#
        ),
    )
    .await
}

async fn review_write(runtime: &Arc<Runtime>, write: ProposedCall) {
    let decision = propose(runtime, write.clone()).await;
    assert!(
        matches!(&decision, HookDecision::DenyCall { feedback, .. } if feedback.contains("logbrew-review")),
        "{decision:?}"
    );
    assert!(matches!(
        runtime.execute_remedy(&actor(), unsanitized_offer_of(&decision)).await,
        RemedyOutcome::Authorized { .. }
    ));
    assert_eq!(
        propose(runtime, write.clone()).await,
        HookDecision::AllowCall { spawn: None }
    );
    ran(runtime, write).await;
}

/// Denied with no remedy to offer: no authority in the root can permit it.
fn refused_outright(decision: &HookDecision) -> bool {
    matches!(decision, HookDecision::DenyCall { offers, .. } if offers.is_empty())
}

/// An issue list narrows the trajectory to internal and lowers it to suspicious: another
/// read then runs outright, and what was read cannot be written back without review.
#[tokio::test]
async fn a_read_is_internal_and_suspicious() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = runtime(&dir).await;

    let read = call("issues_list", serde_json::json!({ "project_id": "prj_1" }));
    let offer = unsanitized_offer_of(&propose(&runtime, read.clone()).await);
    assert!(matches!(
        runtime.execute_remedy(&actor(), offer).await,
        RemedyOutcome::Authorized { .. }
    ));
    assert_eq!(
        propose(&runtime, read.clone()).await,
        HookDecision::AllowCall { spawn: None }
    );
    ran(&runtime, read).await;

    for read in [
        call("logs_list", serde_json::json!({ "project_id": "prj_1" })),
        call("traces_investigate", serde_json::json!({ "trace_id": "tr_1" })),
        call(
            "analytics_overview",
            serde_json::json!({ "project_id": "prj_1", "since": "2026-11-01T00:00:00Z" }),
        ),
    ] {
        assert_eq!(
            propose(&runtime, read.clone()).await,
            HookDecision::AllowCall { spawn: None },
            "{}",
            read.tool
        );
        ran(&runtime, read).await;
    }

    let write = call("issues_resolve", serde_json::json!({ "issue_id": "iss_1" }));
    assert!(!matches!(
        propose(&runtime, write).await,
        HookDecision::AllowCall { .. }
    ));
}

/// Every write needs the reviewer and records its effect, the sensitive kind for a key
/// or a removal.
#[tokio::test]
async fn a_write_needs_review_and_records_its_effect() {
    for (write, effect) in [
        (
            call("issues_resolve", serde_json::json!({ "issue_id": "iss_1" })),
            "logbrew.changed",
        ),
        (
            call(
                "issues_assign",
                serde_json::json!({ "issue_id": "iss_1", "assignee": "me" }),
            ),
            "logbrew.changed",
        ),
        (
            call(
                "projects_sample_data_load",
                serde_json::json!({ "project_id": "prj_1" }),
            ),
            "logbrew.changed",
        ),
        (
            call(
                "projects_keys_revoke",
                serde_json::json!({ "project_id": "prj_1", "key_id": "key_1" }),
            ),
            "logbrew.sensitive",
        ),
        (
            call(
                "projects_sample_data_remove",
                serde_json::json!({ "project_id": "prj_1" }),
            ),
            "logbrew.sensitive",
        ),
        (
            call(
                "projects_keys_create",
                serde_json::json!({ "project_id": "prj_1", "label": "ci", "kind": "server" }),
            ),
            "logbrew.sensitive",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let runtime = runtime(&dir).await;
        review_write(&runtime, write).await;
        let effects: Vec<_> = runtime
            .audit(&root())
            .unwrap()
            .into_iter()
            .filter_map(|entry| match entry.event {
                AuditEvent::Released { tool, effects, .. } if tool.starts_with("mcp/logbrew/") => Some(effects),
                _ => None,
            })
            .collect();
        assert_eq!(effects, vec![vec![effect]]);
    }
}

/// A new key's secret enters `self`: it can go back to LogBrew in a test event, but no
/// tool that shares with the account's other people can take it.
#[tokio::test]
async fn a_new_key_stays_with_the_viewer() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = runtime(&dir).await;
    review_write(
        &runtime,
        call(
            "projects_keys_create",
            serde_json::json!({ "project_id": "prj_1", "label": "ci", "kind": "server" }),
        ),
    )
    .await;
    let admitted = runtime
        .audit(&root())
        .unwrap()
        .into_iter()
        .filter_map(|entry| match entry.event {
            AuditEvent::Admitted { label } => Some(label),
            _ => None,
        })
        .next_back()
        .unwrap();
    assert_eq!(admitted.audience, "self");

    assert!(refused_outright(
        &propose(
            &runtime,
            call("issues_list", serde_json::json!({ "project_id": "prj_1" }))
        )
        .await
    ));
    review_write(
        &runtime,
        call(
            "projects_test_event_send",
            serde_json::json!({ "project_id": "prj_1", "ingest_key": "key_from_the_result" }),
        ),
    )
    .await;
}

/// The server's unlisted compatibility tools are not declared, so they are refused before
/// they run and a write through them cannot skip its own rule.
#[tokio::test]
async fn the_unlisted_tools_are_blocked() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = runtime(&dir).await;
    for unlisted in [
        call(
            "execute",
            serde_json::json!({ "operation": "issues.resolve.v1", "input": { "issue_id": "iss_1" } }),
        ),
        call("search", serde_json::json!({ "query": "issues" })),
    ] {
        let decision = propose(&runtime, unlisted.clone()).await;
        assert!(
            matches!(
                decision,
                HookDecision::Refuse {
                    class: RefusalClass::UndeclaredTool,
                    ..
                }
            ),
            "{}: {decision:?}",
            unlisted.tool
        );
    }
}

/// The documented replay passes as shipped, with replay-simulated review.
#[tokio::test]
async fn the_shipped_replay_passes() {
    let dir = repo_root().join("examples/live-replays/logbrew");
    let config = Config::load(&dir.join("appa.toml")).expect("the replay config loads");
    let runtime = Runtime::open_in_memory(config, None, Remedies::StandIn).expect("the replay deployment opens");
    let file = dir.join("logbrew-battery.appa");
    let text = std::fs::read_to_string(&file).expect("the trace is readable");
    let trace = replay::parse(&file, &text).expect("the trace parses");
    let report = &replay::run(&runtime, std::slice::from_ref(&trace)).await[0];
    assert_eq!(report.verdict(), replay::Verdict::Ok, "{:?}", report.steps);
}
