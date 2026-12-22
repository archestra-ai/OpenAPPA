//! Drive MCP on a shared deployment, with an account check in place of Google OAuth.
use std::sync::Arc;

use appa_eventlog::{Backend, LogStore};
use appa_package::BatteryTarget;
use appa_runtime::api::{AuditEvent, ExternalRole, OpenError, RemedyOutcome, Runtime};
use appa_runtime::{config::Config, hooks};
use appa_runtime_api::{HookDecision, HookEvent, Outcome, ProposedCall};
use axum::{Json, Router, http::HeaderMap, routing::post};
use serde_json::json;

use crate::common::{actor, propose, ran, raw, repo_root, root, serve, unsanitized_offer_of};

const CHECK: &str = "google-workspace.drive-account";
const READERS: &str = "google-workspace.drive-readers";
const ALICE: &str = "alice@corp.example";
const ROOT: &str = r#"
include = ["google-workspace/appa.toml"]
[policy]
version = 2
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
    let path = dir.path().join("appa.toml");
    std::fs::write(&path, ROOT).unwrap();
    path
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
                let target = args["arguments"]["parentId"].as_str().or(args["arguments"]["fileId"].as_str());
                let requires = match target.unwrap_or("mine") {
                    "mine" => json!({"audience": {"contains": ["self"]}, "history": [], "attention": []}),
                    "team" => json!({"trust": "trusted", "audience": {"contains": ["internal"]}, "history": [], "attention": []}),
                    _ => json!({"trust": "trusted", "audience": {"contains": "public"}, "history": [], "attention": []}),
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
    let start = HookEvent::SessionStart {
        root: root(),
        principal: Some(ALICE.into()),
        address: None,
        title: None,
        launch: None,
        start: None,
        settings: Default::default(),
    };
    assert_eq!(hooks::handle(&runtime, start).await, HookDecision::Ack);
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
    // What the session read may land only where the member alone reads.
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
