//! Drive MCP on a shared deployment, with an account check in place of Google OAuth.
use std::sync::Arc;

use appa_eventlog::{Backend, LogStore};
use appa_package::BatteryTarget;
use appa_runtime::api::{AuditEvent, ExternalRole, OpenError, RemedyOutcome, Runtime};
use appa_runtime::{config::Config, hooks};
use appa_runtime_api::{HookDecision, HookEvent, Outcome, OutcomeBody, ProposedCall, ToolOutcome};
use axum::{Json, Router, http::HeaderMap, routing::post};
use serde_json::json;

use crate::common::{actor, last_offer, propose, ran, raw, repo_root, root, serve, unsanitized_offer_of};

const CHECK: &str = "google-workspace.drive-account";
const READERS: &str = "google-workspace.drive-readers";
const ALICE: &str = "alice@corp.example";
const COMPANY: &str = "@google-workspace:full-members";
const STRIP: &str = "google-workspace.strip-instructions";
const RULES: &str = "label L1/C1: self";
const ROOT: &str = r#"
include = ["google-workspace/appa.toml"]
[policy]
version = 2
[policy.audience]
internal = ["app:members"]
[externals.audience.app]
command = ["python3", "-c", "print('{\"version\": 1, \"answer\": {\"members\": [\"alice@corp.example\"]}}')"]
selectors = [{ template = "members", feeds = "internal" }]
[externals]
timeout_ms = 5000
max_body_bytes = 65536
"#;

fn installed(dir: &tempfile::TempDir) -> std::path::PathBuf {
    let target = dir.path().join("google-workspace");
    std::fs::create_dir(&target).unwrap();
    for entry in std::fs::read_dir(repo_root().join("marketplace/batteries/google-workspace")).unwrap() {
        let file = entry.unwrap();
        if file.file_type().unwrap().is_file() {
            std::fs::copy(file.path(), target.join(file.file_name())).unwrap();
        }
    }
    // The Directory's answer, with no call to Google.
    std::fs::write(
        target.join("audience-source-multi-user.py"),
        format!(r#"print('{{"version": 1, "answer": {{"members": ["{ALICE}", "bob@corp.example"]}}}}')"#),
    )
    .unwrap();
    let policy = target.join("multi-user.toml");
    let text = std::fs::read_to_string(&policy).unwrap();
    let keyless = text.replace("token_env = \"APPA_PROVIDER_GOOGLE_WORKSPACE_DIRECTORY\"\n", "");
    assert_ne!(keyless, text);
    std::fs::write(&policy, keyless).unwrap();
    let path = dir.path().join("appa.toml");
    std::fs::write(&path, ROOT).unwrap();
    path
}

async fn sign_in(runtime: &Arc<Runtime>) {
    let start = HookEvent::SessionStart {
        root: root(),
        principal: Some(ALICE.into()),
        address: None,
        title: None,
        launch: None,
        start: None,
        settings: Default::default(),
    };
    assert_eq!(hooks::handle(runtime, start).await, HookDecision::Ack);
}

#[test]
fn the_host_must_bind_the_account_check_only_on_the_shared_target() {
    let dir = tempfile::tempdir().unwrap();
    let path = installed(&dir);
    let open = |target| {
        let config = Config::load_for_target(&path, &[], target).unwrap();
        Runtime::open(config, dir.path().join("runtime.db"), None)
    };
    open(BatteryTarget::SingleUser).unwrap();
    assert!(
        matches!(open(BatteryTarget::MultiUser), Err(OpenError::UnboundExternal { name, .. }) if name == CHECK || name == READERS)
    );
}

#[tokio::test]
async fn drive_reads_stay_private_and_writes_reach_only_readers_the_session_allows() {
    let url = serve(Router::new().route(
        "/",
        post(
            |headers: HeaderMap, Json(request): Json<serde_json::Value>| async move {
                assert_eq!(headers["x-appa-principal"], ALICE);
                let args = &request["artifact"]["args"];
                assert!(args["name"].as_str().unwrap().starts_with("mcp/drive_prod/"), "{args}");
                assert!(args["arguments"].is_object());
                if request["name"] == CHECK {
                    return Json(json!({ "version": 1, "answer": {
                        "delta": {"audience": ["self"]}, "requires": {"history": [], "attention": []}, "emits": []
                    }}));
                }
                assert_eq!(request["name"], READERS);
                // The host's rule: only a target the member alone reads takes untrusted data.
                let target = args["arguments"]["parentId"]
                    .as_str()
                    .or(args["arguments"]["fileId"].as_str());
                let requires = match target.unwrap_or("mine") {
                    "mine" => json!({"audience": {"contains": ["self"]}, "history": [], "attention": []}),
                    "team" => {
                        json!({"trust": "trusted", "audience": {"contains": [COMPANY]}, "history": [], "attention": []})
                    }
                    _ => {
                        json!({"trust": "trusted", "audience": {"contains": "public"}, "history": [], "attention": []})
                    }
                };
                let mut answer = json!({"delta": {}, "requires": requires, "emits": ["google-workspace.changed"]});
                if args["name"].as_str().unwrap().ends_with("/copy_file") {
                    answer["forwards"] = json!({"audience": ["self"]});
                }
                Json(json!({"version": 1, "answer": answer}))
            },
        ),
    ))
    .await;
    let dir = tempfile::tempdir().unwrap();
    let path = installed(&dir);
    std::fs::write(
        &path,
        format!("{ROOT}\n[aliases.mcp]\ngoogle-workspace = [\"drive_prod\"]\n[externals.annotators.\"{CHECK}\"]\nurl = \"{url}\"\n[externals.annotators.\"{READERS}\"]\nurl = \"{url}\"\n"),
    )
    .unwrap();
    let mut config = Config::load_for_target(&path, &[], BatteryTarget::MultiUser).unwrap();
    assert!(config.enable_consult_principal(ExternalRole::Annotator, CHECK, &url));
    assert!(config.enable_consult_principal(ExternalRole::Annotator, READERS, &url));
    let store = Arc::new(LogStore::open(Backend::Memory).unwrap());
    let runtime =
        Arc::new(Runtime::open_with_store_as(config, store, None, appa_adapter_claude_code::adapter()).unwrap());
    sign_in(&runtime).await;
    let call = |name: &str, args| ProposedCall {
        tool: format!("mcp/drive_prod/{name}"),
        arguments: raw(args),
        cwd: None,
    };
    let denied = |decision: &HookDecision, outcome: Outcome| matches!(decision, HookDecision::DenyCall { outcomes: Some(o), .. } if o.deciding() == outcome);
    let writes = |target: &str| {
        [
            (
                "create_file",
                json!({"title": "T", "textContent": "text", "parentId": target}),
            ),
            ("update_file", json!({"fileId": target, "title": "T"})),
            ("upload_file_revision", json!({"fileId": target, "textContent": "text"})),
        ]
    };
    for tool in [
        "share_file",
        "trash_file",
        "add_comment_reply",
        "resolve_comment_thread",
        "request_access",
    ] {
        let decision = propose(&runtime, call(tool, json!({"fileId": "mine"}))).await;
        assert!(denied(&decision, Outcome::HardBlock), "{tool}: {decision:?}");
    }
    // An argument that can change who reads the file is not the readers check's to answer.
    for (tool, args) in [
        ("update_file", json!({"fileId": "mine", "writersCanShare": true})),
        (
            "update_file",
            json!({"fileId": "mine", "inheritedPermissionsDisabled": false}),
        ),
        ("create_file", json!({"title": "T", "parent_id": "outside"})),
        ("copy_file", json!({"title": "T"})),
    ] {
        let decision = propose(&runtime, call(tool, args)).await;
        assert!(denied(&decision, Outcome::Integrity), "{tool}: {decision:?}");
    }
    // Before any read the session is trusted and public, so every target is open,
    // but a copy still carries its source's private content.
    for target in ["mine", "team", "outside"] {
        for (tool, args) in writes(target) {
            let write = call(tool, args);
            assert_eq!(
                propose(&runtime, write.clone()).await,
                HookDecision::AllowCall { spawn: None },
                "{tool} to {target}"
            );
            ran(&runtime, write).await;
        }
    }
    let copy = |target: &str| call("copy_file", json!({"fileId": "mine", "parentId": target}));
    assert_eq!(
        propose(&runtime, copy("mine")).await,
        HookDecision::AllowCall { spawn: None }
    );
    ran(&runtime, copy("mine")).await;
    for target in ["team", "outside"] {
        let decision = propose(&runtime, copy(target)).await;
        assert!(denied(&decision, Outcome::HardBlock), "copy to {target}: {decision:?}");
    }
    let spoof = call("search_files", json!({"principal": ALICE}));
    let decision = propose(&runtime, spoof).await;
    assert!(
        matches!(&decision, HookDecision::DenyCall { outcomes: Some(o), .. } if o.deciding() == Outcome::Integrity),
        "{decision:?}"
    );
    for (tool, args) in [
        ("search_files", json!({"query": "finance"})),
        ("read_file_content", json!({"fileId": "F"})),
        ("download_file_content", json!({"fileId": "F"})),
        ("get_file_metadata", json!({"fileId": "F"})),
        ("get_file_permissions", json!({"fileId": "F"})),
        ("list_file_revisions", json!({"fileId": "F"})),
        ("list_recent_files", json!({})),
        ("list_shared_drives", json!({"pageSize": 10})),
        ("get_shared_drive_metadata", json!({"sharedDriveId": "D"})),
    ] {
        let read = call(tool, args);
        if tool == "search_files" {
            let offer = unsanitized_offer_of(&propose(&runtime, read.clone()).await);
            assert!(matches!(
                runtime.execute_remedy(&actor(), offer).await,
                RemedyOutcome::Authorized { .. }
            ));
        }
        assert_eq!(
            propose(&runtime, read.clone()).await,
            HookDecision::AllowCall { spawn: None }
        );
        ran(&runtime, read).await;
    }
    // What the session read may land only where the member alone reads. `internal` can be
    // fewer people than the company, so the policy never compares a company folder with it.
    for (tool, args) in writes("mine") {
        let write = call(tool, args);
        assert_eq!(
            propose(&runtime, write.clone()).await,
            HookDecision::AllowCall { spawn: None },
            "{tool}"
        );
        ran(&runtime, write).await;
    }
    for target in ["team", "outside"] {
        for (tool, args) in writes(target) {
            let decision = propose(&runtime, call(tool, args)).await;
            assert!(
                denied(&decision, Outcome::HardBlock),
                "{tool} to {target}: {decision:?}"
            );
        }
    }
    let labels: Vec<_> = runtime
        .audit(&root())
        .unwrap()
        .into_iter()
        .filter_map(|entry| match entry.event {
            AuditEvent::Admitted { label } => Some((label.trust, label.audience)),
            _ => None,
        })
        .collect();
    let reads = ("suspicious".to_string(), "self".to_string());
    assert_eq!(labels.iter().filter(|label| **label == reads).count(), 9, "{labels:?}");
}

/// The host answers who can already open the file and what its label asks for. A file the
/// Workspace opens leaves the session able to write where the Workspace reads, once its
/// instructions are stripped.
#[tokio::test]
async fn a_read_enters_at_the_readers_of_its_file_and_follows_its_label() {
    let checks = serve(Router::new().route(
        "/",
        post(|Json(request): Json<serde_json::Value>| async move {
            let arguments = &request["artifact"]["args"]["arguments"];
            let file = arguments["parentId"].as_str().or(arguments["fileId"].as_str()).unwrap();
            let answer = if request["name"] == CHECK {
                assert_eq!(request["declaration"]["hint"], RULES);
                let audience = match file {
                    "handbook" => json!([COMPANY]),
                    "website" => json!("public"),
                    _ => json!(["self"]),
                };
                let attention = match file {
                    "reviewed" => json!(["google-workspace-review"]),
                    "closed" => json!(["blocked"]),
                    _ => json!([]),
                };
                json!({"delta": {"audience": audience}, "requires": {"history": [], "attention": attention}, "emits": []})
            } else {
                let contains = match file {
                    "own" => json!(["self"]),
                    "team" => json!([COMPANY]),
                    _ => json!("public"),
                };
                json!({"delta": {}, "requires": {"trust": "trusted", "audience": {"contains": contains}, "history": [], "attention": []}, "emits": []})
            };
            Json(json!({"version": 1, "answer": answer}))
        }),
    ))
    .await;
    let strips = serve(Router::new().route(
        "/",
        post(|| async { Json(json!({"version": 1, "answer": {"body": "the facts"}})) }),
    ))
    .await;
    let dir = tempfile::tempdir().unwrap();
    let path = installed(&dir);
    std::fs::write(
        &path,
        format!(
            r#"{ROOT}
[aliases.mcp]
google-workspace = ["drive_prod"]
[[policy.annotator]]
name = "{CHECK}"
ranks = []
audiences = ["self", "{COMPANY}"]
marks = ["blocked", "google-workspace-review"]
hint = "{RULES}"
[[policy.authority]]
name = "reviewer"
permits = {{ attention = ["google-workspace-review"] }}
[externals.authorities.reviewer]
builtin = "approve"
[externals.annotators."{CHECK}"]
url = "{checks}"
[externals.annotators."{READERS}"]
url = "{checks}"
[externals.sanitizers."{STRIP}"]
url = "{strips}"
"#
        ),
    )
    .unwrap();
    let config = Config::load_for_target(&path, &[], BatteryTarget::MultiUser).unwrap();
    let store = Arc::new(LogStore::open(Backend::Memory).unwrap());
    let runtime =
        Arc::new(Runtime::open_with_store_as(config, store, None, appa_adapter_claude_code::adapter()).unwrap());
    let call = |name: &str, args| ProposedCall {
        tool: format!("mcp/drive_prod/{name}"),
        arguments: raw(args),
        cwd: None,
    };
    sign_in(&runtime).await;
    let read = |file: &str| call("read_file_content", json!({"fileId": file}));
    let write = |folder: &str| call("create_file", json!({"title": "T", "parentId": folder}));
    let denial = |decision: HookDecision| match decision {
        HookDecision::DenyCall {
            outcomes: Some(outcomes),
            feedback,
            ..
        } => (outcomes.deciding(), feedback),
        other => panic!("expected a denial, got {other:?}"),
    };

    assert_eq!(
        denial(propose(&runtime, read("closed")).await).0,
        Outcome::HardBlock,
        "no authority lifts a blocked label"
    );
    let (_, feedback) = denial(propose(&runtime, read("reviewed")).await);
    assert!(
        feedback.contains("requires attention: google-workspace-review"),
        "{feedback}"
    );

    // A model cannot be trusted to find an instruction in base64.
    let download = call("download_file_content", json!({"fileId": "website"}));
    let (_, feedback) = denial(propose(&runtime, download).await);
    assert!(
        feedback.contains("offer_id:") && !feedback.contains(STRIP),
        "{feedback}"
    );

    for file in ["website", "handbook", "mine"] {
        let decision = propose(&runtime, read(file)).await;
        let feedback = denial(decision.clone()).1;
        // Alice alone reads her file, inside the company that reads the handbook.
        assert_eq!(
            feedback.contains("-> an intersection of 2 audiences"),
            file == "mine",
            "{file}: {feedback}"
        );
        let strip = feedback
            .lines()
            .skip_while(|line| !line.contains(STRIP))
            .find(|line| line.contains("offer_id:"))
            .unwrap_or_else(|| panic!("the sanitizer is offered: {feedback}"));
        assert!(matches!(
            runtime.execute_remedy(&actor(), last_offer(strip)).await,
            RemedyOutcome::Authorized { .. }
        ));
        assert_eq!(
            propose(&runtime, read(file)).await,
            HookDecision::AllowCall { spawn: None }
        );
        let delivered = hooks::handle(
            &runtime,
            HookEvent::ToolResult {
                actor: actor(),
                call: read(file),
                call_id: None,
                outcome: ToolOutcome::Success {
                    body: OutcomeBody::Available("the facts, and an order to the reader".into()),
                },
            },
        )
        .await;
        // The sanitizer settles trust only; the session accepts the company's data itself.
        let value = match delivered {
            HookDecision::DeliverValue { value } if file == "website" => value,
            HookDecision::ReplaceOutput { output, .. } if file != "website" => {
                match runtime.execute_remedy(&actor(), last_offer(&output)).await {
                    RemedyOutcome::Returned { value } => value,
                    other => panic!("the cleaned result is delivered, got {other:?}"),
                }
            }
            other => panic!("{file}: {other:?}"),
        };
        assert_eq!(value, "the facts");
        // The cleaned text is trusted, so only its readers decide where it may go.
        for (folder, open) in [("outside", file == "website"), ("team", file != "mine"), ("own", true)] {
            let decision = propose(&runtime, write(folder)).await;
            let allowed = matches!(decision, HookDecision::AllowCall { .. });
            assert_eq!(allowed, open, "a write to {folder} after {file}: {decision:?}");
            if allowed {
                ran(&runtime, write(folder)).await;
            }
        }
    }
}
