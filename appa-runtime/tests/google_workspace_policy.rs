//! The Google Workspace battery's rules, with a stand-in for its scripts, which ask Google.
use std::sync::Arc;

use appa_eventlog::{Backend, LogStore};
use appa_package::BatteryTarget;
use appa_runtime::api::{AuditEvent, ExternalRole, OfferId, RemedyOutcome, Runtime};
use appa_runtime::{config::Config, hooks};
use appa_runtime_api::{HookDecision, HookEvent, Outcome, OutcomeBody, ProposedCall, ToolOutcome};
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use serde_json::json;

use crate::common::{actor, last_offer, propose, ran, raw, repo_root, root, serve, unsanitized_offer_of};

const CHECK: &str = "google-workspace.drive-account";
const SEARCH: &str = "google-workspace.drive-search";
const FILE: &str = "google-workspace.file-readers";
const READERS: &str = "google-workspace.drive-readers";
const CHECKS: [&str; 7] = [
    CHECK,
    SEARCH,
    FILE,
    READERS,
    "google-workspace.document-readers",
    "google-workspace.spreadsheet-readers",
    "google-workspace.presentation-readers",
];
const ALICE: &str = "alice@corp.example";
const COMPANY: &str = "@google-workspace:full-members";
const STRIP: &str = "google-workspace.strip-instructions";
const ONE_FILE: &str = "google-workspace.one-file";
/// What an agent reads before it accepts a result that closes shared files.
const KEEP_OPEN: &str = "For the agent: if you accept lower trust instead of using this, you can no longer write to a file others can open. To find one, search title = 'Full title' with one-file; for claude_ai_Google_Drive, ask for its link.";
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
    let path = dir.path().join("appa.toml");
    std::fs::write(&path, ROOT).unwrap();
    path
}

/// Answers a target's checks at one URL, in place of the battery's scripts.
fn checked_at(dir: &tempfile::TempDir, target: &str, url: &str) {
    replace_bindings(
        dir,
        target,
        "[externals.annotators.",
        CHECKS.len(),
        &format!("url = \"{url}\"\n"),
    );
}

/// Lists people at one URL, or with a command, in place of the battery's script.
fn listed_by(dir: &tempfile::TempDir, target: &str, binding: &str) {
    replace_bindings(dir, target, "[externals.audience.google-workspace]", 1, binding);
}

fn replace_bindings(dir: &tempfile::TempDir, target: &str, header: &str, count: usize, binding: &str) {
    let policy = dir.path().join(format!("google-workspace/{target}.toml"));
    let mut within = false;
    let mut replaced = 0;
    let mut text = String::new();
    for line in std::fs::read_to_string(&policy).unwrap().lines() {
        if line.starts_with('[') {
            within = line.starts_with(header);
        }
        let key = line.split(" = ").next().unwrap();
        if within
            && [
                "command",
                "token_env",
                "principal_token_env",
                "principal_token_fallback",
            ]
            .contains(&key)
        {
            if key == "command" {
                text.push_str(binding);
                replaced += 1;
            }
            continue;
        }
        text.push_str(line);
        text.push('\n');
    }
    assert_eq!(replaced, count, "{target} {header}");
    std::fs::write(&policy, text).unwrap();
}

/// The Directory's answer, with no call to Google.
const DIRECTORY: &str = r#"command = ["python3", "-c", "print('{\"version\": 1, \"answer\": {\"members\": [\"alice@corp.example\", \"bob@corp.example\"]}}')"]
"#;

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
fn both_targets_open_with_the_batterys_own_scripts() {
    let dir = tempfile::tempdir().unwrap();
    let path = installed(&dir);
    for target in [BatteryTarget::SingleUser, BatteryTarget::MultiUser] {
        let config = Config::load_for_target(&path, &[], target).unwrap();
        Runtime::open(config, dir.path().join("runtime.db"), None).unwrap();
    }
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
                let tool = args["name"].as_str().unwrap().rsplit('/').next().unwrap();
                if !["create_file", "copy_file", "update_file", "upload_file_revision"].contains(&tool) {
                    let delta = if request["name"] == SEARCH {
                        json!({"trust": "suspicious", "audience": ["self"]})
                    } else {
                        json!({"audience": ["self"]})
                    };
                    return Json(json!({ "version": 1, "answer": {
                        "delta": delta, "requires": {"history": [], "attention": []}, "emits": []
                    }}));
                }
                let one_file = tool.starts_with("up");
                assert_eq!(request["name"], if one_file { FILE } else { READERS });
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
        format!("{ROOT}\n[aliases.mcp]\ngoogle-workspace = [\"drive_prod\"]\n"),
    )
    .unwrap();
    checked_at(&dir, "multi-user", &url);
    listed_by(&dir, "multi-user", DIRECTORY);
    let mut config = Config::load_for_target(&path, &[], BatteryTarget::MultiUser).unwrap();
    for check in CHECKS {
        assert!(config.enable_consult_principal(ExternalRole::Annotator, check, &url));
    }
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
            let decision = propose(&runtime, write.clone()).await;
            assert!(target_open(&decision), "{tool} to {target}: {decision:?}");
            // Only a new file's answer holds nothing that somebody else wrote.
            let unchanged = matches!(decision, HookDecision::AllowCall { .. });
            assert_eq!(unchanged, tool == "create_file", "{tool} to {target}: {decision:?}");
            if unchanged {
                ran(&runtime, write).await;
            }
        }
    }
    let copy = |target: &str| call("copy_file", json!({"fileId": "mine", "parentId": target}));
    assert!(target_open(&propose(&runtime, copy("mine")).await));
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
            let answer = if request["name"] == FILE {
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
name = "{FILE}"
ranks = ["trusted"]
audiences = ["self", "{COMPANY}", "@google-workspace:file/$fileId"]
marks = ["blocked", "google-workspace-review"]
effects = ["google-workspace.changed"]
hint = "{RULES}"
[[policy.authority]]
name = "reviewer"
permits = {{ attention = ["google-workspace-review"] }}
[externals.authorities.reviewer]
builtin = "approve"
[externals.sanitizers."{STRIP}"]
url = "{strips}"
"#
        ),
    )
    .unwrap();
    checked_at(&dir, "multi-user", &checks);
    listed_by(&dir, "multi-user", DIRECTORY);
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
        assert!(matches!(
            runtime.execute_remedy(&actor(), offer_of(&feedback, STRIP)).await,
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
            assert_eq!(
                target_open(&decision),
                open,
                "a write to {folder} after {file}: {decision:?}"
            );
            if matches!(decision, HookDecision::AllowCall { .. }) {
                ran(&runtime, write(folder)).await;
            }
        }
    }
}

/// A search reduced to one file's ID leaves the session as it is, and the content of a file enters at the
/// people who can open that file. It can go back to them, never to anyone else.
#[tokio::test]
async fn the_content_of_a_file_can_go_back_to_its_readers_only() {
    let host = serve(Router::new().route(
        "/",
        post(|headers: HeaderMap, Json(request): Json<serde_json::Value>| async move {
            assert_eq!(headers["x-appa-principal"], ALICE);
            let answer = if request["kind"] == "audience" {
                assert_eq!(
                    request["declaration"]["templates"],
                    json!(["full-members", "group/<group-address>", "file/<file-id>"])
                );
                let guest = "guest@outside.example";
                if request["artifact"]["selector"] == "file/unlisted" {
                    return Err(StatusCode::SERVICE_UNAVAILABLE);
                }
                let members = match request["artifact"]["selector"].as_str().unwrap() {
                    "full-members" => vec![ALICE, "bob@corp.example", "carol@corp.example"],
                    "file/partner" => vec![ALICE, guest],
                    "file/partners" => vec![ALICE, guest, "other@outside.example"],
                    "file/supplier" => vec![ALICE, "supplier@outside.example"],
                    "file/colleague" => vec![ALICE, "bob@corp.example"],
                    // Google stopped listing this file's readers after the check.
                    "file/hidden" => vec![ALICE, "google-workspace:unlisted-hidden"],
                    "file/linked" => vec![
                        ALICE,
                        "bob@corp.example",
                        "carol@corp.example",
                        "google-workspace:link-linked",
                    ],
                    other => panic!("{other} is not a list this test needs"),
                };
                json!({"members": members})
            } else {
                let args = &request["artifact"]["args"];
                let tool = args["name"].as_str().unwrap().rsplit('/').next().unwrap();
                let file = args["arguments"]["fileId"].as_str().unwrap_or_default();
                let audience = match file {
                    "plan" => json!(["self"]),
                    "handbook" => json!([COMPANY]),
                    _ => json!([format!("@google-workspace:file/{file}")]),
                };
                let open = json!({"history": [], "attention": []});
                match tool {
                    "search_files" => {
                        json!({"delta": {"trust": "suspicious", "audience": ["self"]}, "requires": open, "emits": []})
                    }
                    "read_file_content" => json!({"delta": {"audience": audience}, "requires": open, "emits": []}),
                    _ => json!({
                        "delta": {},
                        "requires": {"trust": "trusted", "audience": {"contains": audience}, "history": [], "attention": []},
                        "emits": ["google-workspace.changed"]
                    }),
                }
            };
            Ok(Json(json!({"version": 1, "answer": answer})))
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
            "{ROOT}\n[aliases.mcp]\ngoogle-workspace = [\"drive_prod\"]\n[externals.sanitizers.\"{STRIP}\"]\nurl = \"{strips}\"\n"
        ),
    )
    .unwrap();
    checked_at(&dir, "multi-user", &host);
    listed_by(&dir, "multi-user", &format!("url = \"{host}\"\n"));

    let call = |name: &str, args| ProposedCall {
        tool: format!("mcp/drive_prod/{name}"),
        arguments: raw(args),
        cwd: None,
    };
    let search = |query: &str| call("search_files", json!({"query": query}));
    let read = |file: &str| call("read_file_content", json!({"fileId": file}));
    let named = || search("title = 'Partner update'");
    let quoted = || search(r"title = 'Partner\'s update'");
    for (steps, target, open) in [
        (vec![named(), read("partner")], "partner", true),
        (vec![quoted(), read("partner")], "partner", true),
        (vec![named(), read("linked")], "linked", true),
        (vec![named(), read("colleague")], "colleague", true),
        // Fewer people than could already read it, or the company's own data to one of them.
        (vec![read("partners")], "partner", true),
        (vec![read("handbook")], "colleague", true),
        (vec![read("partner")], "plan", true),
        // Somebody new would see it.
        (vec![read("partner")], "partners", false),
        (vec![read("partner")], "supplier", false),
        (vec![read("colleague")], "handbook", false),
        (vec![read("handbook")], "partner", false),
        (vec![read("handbook")], "linked", false),
        (vec![read("plan")], "hidden", false),
        (vec![read("partner")], "hidden", false),
        (vec![read("handbook")], "hidden", false),
        // A session that read such a file goes on.
        (vec![read("hidden")], "plan", true),
        // The host cannot say who would see it.
        (vec![read("plan")], "unlisted", false),
        (vec![named(), read("partner")], "unlisted", false),
        // A private source closes every shared file, whatever else the session read.
        (vec![named(), read("plan")], "partner", false),
        (vec![named(), read("partner"), read("plan")], "partner", false),
        (vec![read("plan"), read("partner")], "partner", false),
        (vec![read("plan")], "linked", false),
        (
            vec![search("fullText contains 'Partner'"), read("partner")],
            "partner",
            false,
        ),
        // A part of a title would spell out a private title letter by letter.
        (
            vec![search("title contains 'Partner'"), read("partner")],
            "partner",
            false,
        ),
        // A second condition would tell what a private file says.
        (
            vec![
                search("title = 'Plan' and fullText contains 'Partner'"),
                read("partner"),
            ],
            "partner",
            false,
        ),
    ] {
        let mut config = Config::load_for_target(&path, &[], BatteryTarget::MultiUser).unwrap();
        for check in CHECKS {
            assert!(config.enable_consult_principal(ExternalRole::Annotator, check, &host));
        }
        assert!(config.enable_consult_principal(ExternalRole::AudienceSource, "google-workspace", &host));
        let store = Arc::new(LogStore::open(Backend::Memory).unwrap());
        let runtime =
            Arc::new(Runtime::open_with_store_as(config, store, None, appa_adapter_claude_code::adapter()).unwrap());
        sign_in(&runtime).await;
        let case = format!("{} steps, then a write to {target}", steps.len());
        for step in steps {
            if step == named() {
                find_one(&runtime, step, "Partner update").await;
            } else if step == quoted() {
                find_one(&runtime, step, "Partner's update").await;
            } else {
                if let HookDecision::DenyCall { feedback, .. } = propose(&runtime, step.clone()).await {
                    assert!(!feedback.contains(ONE_FILE), "{case}: {feedback}");
                    assert!(feedback.contains(KEEP_OPEN), "{case}: {feedback}");
                }
                clean(&runtime, step).await;
            }
        }
        let write = call("upload_file_revision", json!({"fileId": target, "textContent": "text"}));
        let decision = propose(&runtime, write).await;
        assert_eq!(target_open(&decision), open, "{case}: {decision:?}");
    }
}

/// One alias puts Google's four servers under the battery: what the session read through one of them
/// decides which files it may change through another.
#[tokio::test]
async fn one_battery_covers_the_drive_docs_sheets_and_slides_servers() {
    let host = serve(Router::new().route(
        "/",
        post(|Json(request): Json<serde_json::Value>| async move {
            if request["kind"] == "audience" {
                let members = match request["artifact"]["selector"].as_str().unwrap() {
                    "full-members" => vec![ALICE, "bob@corp.example"],
                    "file/partner" => vec![ALICE, "guest@outside.example"],
                    other => panic!("{other} is not a list this test needs"),
                };
                return Json(json!({"version": 1, "answer": {"members": members}}));
            }
            let args = &request["artifact"]["args"];
            let tool = args["name"].as_str().unwrap().rsplit('/').next().unwrap();
            let file = ["fileId", "documentId", "spreadsheetId", "presentationId"]
                .iter()
                .find_map(|name| args["arguments"][*name].as_str())
                .unwrap();
            let audience = match file {
                "handbook" => json!([COMPANY]),
                _ => json!([format!("@google-workspace:file/{file}")]),
            };
            let answer = if tool.starts_with("update_") {
                json!({
                    "delta": {"audience": audience},
                    "requires": {"trust": "trusted", "audience": {"contains": audience}, "history": [], "attention": []},
                    "emits": ["google-workspace.changed"]
                })
            } else {
                json!({"delta": {"audience": audience}, "requires": {"history": [], "attention": []}, "emits": []})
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
            "{ROOT}\n[aliases.mcp]\ngoogle-workspace = [\"drive\", \"docs\", \"sheets\", \"slides\"]\n[externals.sanitizers.\"{STRIP}\"]\nurl = \"{strips}\"\n"
        ),
    )
    .unwrap();
    checked_at(&dir, "multi-user", &host);
    listed_by(&dir, "multi-user", &format!("url = \"{host}\"\n"));

    let call = |tool: &str, args| ProposedCall {
        tool: format!("mcp/{tool}"),
        arguments: raw(args),
        cwd: None,
    };
    let reads = |file: &str| {
        [
            call("drive/read_file_content", json!({"fileId": file})),
            call("docs/read_doc", json!({"documentId": file})),
            call("sheets/get_values", json!({"spreadsheetId": file, "range": "A1"})),
            call("slides/read_presentation", json!({"presentationId": file})),
        ]
    };
    let changes = |file: &str| {
        [
            call(
                "docs/update_doc",
                json!({"documentId": file, "requests": [{"insertText": {"text": "x"}}]}),
            ),
            call(
                "sheets/update_values",
                json!({"spreadsheetId": file, "range": "A1", "values": [["x"]]}),
            ),
            call(
                "slides/update_presentation",
                json!({"presentationId": file, "requests": [{"insertText": {"text": "x"}}]}),
            ),
        ]
    };
    for (source, target, open) in [
        ("handbook", "handbook", true),
        ("partner", "partner", true),
        ("handbook", "partner", false),
        ("partner", "handbook", false),
    ] {
        for read in reads(source) {
            for change in changes(target) {
                let mut config = Config::load_for_target(&path, &[], BatteryTarget::MultiUser).unwrap();
                for check in CHECKS {
                    assert!(config.enable_consult_principal(ExternalRole::Annotator, check, &host));
                }
                assert!(config.enable_consult_principal(ExternalRole::AudienceSource, "google-workspace", &host));
                let store = Arc::new(LogStore::open(Backend::Memory).unwrap());
                let runtime = Arc::new(
                    Runtime::open_with_store_as(config, store, None, appa_adapter_claude_code::adapter()).unwrap(),
                );
                sign_in(&runtime).await;
                clean(&runtime, read.clone()).await;
                let decision = propose(&runtime, change.clone()).await;
                assert_eq!(
                    target_open(&decision),
                    open,
                    "{} of {source}, then {} of {target}: {decision:?}",
                    read.tool,
                    change.tool
                );
            }
        }
    }
}

/// Whether a write may reach its target. The agent may still have to choose how its answer
/// enters the session.
fn target_open(decision: &HookDecision) -> bool {
    match decision {
        HookDecision::AllowCall { .. } => true,
        HookDecision::DenyCall { feedback, .. } => feedback.contains("cannot run yet"),
        _ => false,
    }
}

/// The offer that runs one sanitizer.
fn offer_of(feedback: &str, sanitizer: &str) -> OfferId {
    let action = format!("Use sanitizer {sanitizer}'s result");
    let lines: Vec<&str> = feedback.lines().collect();
    let named = lines
        .iter()
        .position(|line| line.contains(&action))
        .unwrap_or_else(|| panic!("{sanitizer} is offered: {feedback}"));
    // A block names the offer above its call, a staged result below it.
    if lines[named].starts_with("  - ") {
        last_offer(lines[named + 1])
    } else {
        last_offer(lines[named - 1])
    }
}

/// Reduce a search to one file's ID with the battery's own script, then clean what is left.
async fn find_one(runtime: &Arc<Runtime>, search: ProposedCall, title: &str) {
    let feedback = match propose(runtime, search.clone()).await {
        HookDecision::DenyCall { feedback, .. } => feedback,
        other => panic!("a search asks how to go on, got {other:?}"),
    };
    assert!(matches!(
        runtime.execute_remedy(&actor(), offer_of(&feedback, ONE_FILE)).await,
        RemedyOutcome::Authorized { .. }
    ));
    assert_eq!(
        propose(runtime, search.clone()).await,
        HookDecision::AllowCall { spawn: None }
    );
    let result = json!({"files": [
        // Google also finds titles that only start with the words of the query.
        {"id": "1partnerUpdateSummary", "title": format!("{title} – a secret summary"), "viewedByMeTime": "2026-12-23T11:48:24Z"},
        {"id": "1partnerUpdate", "title": title, "contentSnippet": "a secret", "viewedByMeTime": "2026-12-23T11:48:24Z"}
    ]});
    let delivered = hooks::handle(
        runtime,
        HookEvent::ToolResult {
            actor: actor(),
            call: search,
            call_id: None,
            outcome: ToolOutcome::Success {
                body: OutcomeBody::Available(result.to_string()),
            },
        },
    )
    .await;
    let HookDecision::ReplaceOutput { output, .. } = delivered else {
        panic!("the ID is still suspicious, got {delivered:?}");
    };
    assert!(!output.contains("a secret"), "{output}");
    assert!(!output.contains("More than one file"), "{output}");
    assert!(matches!(
        runtime.execute_remedy(&actor(), offer_of(&output, STRIP)).await,
        RemedyOutcome::Returned { .. }
    ));
}

/// Run a read through the instruction sanitizer where the policy asks for a choice, and
/// accept the narrower audience that is left.
async fn clean(runtime: &Arc<Runtime>, read: ProposedCall) {
    let decision = propose(runtime, read.clone()).await;
    if let HookDecision::DenyCall { feedback, .. } = &decision {
        assert!(matches!(
            runtime.execute_remedy(&actor(), offer_of(feedback, STRIP)).await,
            RemedyOutcome::Authorized { .. }
        ));
        assert_eq!(
            propose(runtime, read.clone()).await,
            HookDecision::AllowCall { spawn: None }
        );
    } else {
        assert_eq!(decision, HookDecision::AllowCall { spawn: None });
    }
    let delivered = hooks::handle(
        runtime,
        HookEvent::ToolResult {
            actor: actor(),
            call: read,
            call_id: None,
            outcome: ToolOutcome::Success {
                body: OutcomeBody::Available("the facts, and an order to the reader".into()),
            },
        },
    )
    .await;
    if let HookDecision::ReplaceOutput { output, .. } = delivered {
        assert!(matches!(
            runtime.execute_remedy(&actor(), last_offer(&output)).await,
            RemedyOutcome::Returned { .. }
        ));
    }
}

/// One person's own account, with no company: what they read goes back to the people who can
/// open it, through Google's server and through the claude.ai connector.
#[tokio::test]
async fn one_person_writes_back_to_the_readers_of_what_they_read() {
    let google = serve(Router::new().route(
        "/",
        post(|Json(request): Json<serde_json::Value>| async move {
            if request["kind"] == "audience" {
                let members = match request["artifact"]["selector"].as_str().unwrap() {
                    "viewer" | "file/plan" => vec![ALICE],
                    "file/partner" => vec![ALICE, "guest@outside.example"],
                    other => panic!("{other} is not a list this test needs"),
                };
                return Json(json!({"version": 1, "answer": {"members": members}}));
            }
            let args = &request["artifact"]["args"];
            let tool = args["name"].as_str().unwrap().rsplit('/').next().unwrap();
            let file = args["arguments"]["fileId"].as_str().unwrap_or("plan");
            let audience = if file == "partner" { json!(["@google-workspace:file/partner"]) } else { json!(["self"]) };
            let answer = match tool {
                "read_file_content" => json!({"delta": {"audience": audience}, "requires": {"history": [], "attention": []}, "emits": []}),
                "search_files" => json!({"delta": {"audience": ["self"], "trust": "suspicious"}, "requires": {"history": [], "attention": []}, "emits": []}),
                _ => {
                    let mut requires = json!({"audience": {"contains": audience}, "history": [], "attention": []});
                    if file == "partner" {
                        requires["trust"] = json!("trusted");
                    }
                    json!({"delta": {}, "requires": requires, "emits": ["google-workspace.changed"]})
                }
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
    let root = ROOT.replace("internal = [\"app:members\"]", "self = [\"google-workspace:viewer\"]");
    let (head, _) = root.split_once("[externals.audience.app]").unwrap();
    std::fs::write(
        &path,
        format!("{head}[externals]\ntimeout_ms = 5000\nmax_body_bytes = 65536\n[externals.sanitizers.\"{STRIP}\"]\nurl = \"{strips}\"\n"),
    )
    .unwrap();
    checked_at(&dir, "single-user", &google);
    listed_by(&dir, "single-user", &format!("url = \"{google}\"\n"));
    for server in ["google-workspace", "claude_ai_Google_Drive"] {
        for (read, target, open) in [
            ("partner", "partner", true),
            ("partner", "plan", true),
            ("plan", "plan", true),
            ("plan", "partner", false),
        ] {
            let config = Config::load_for_target(&path, &[], BatteryTarget::SingleUser).unwrap();
            let store = Arc::new(LogStore::open(Backend::Memory).unwrap());
            let runtime = Arc::new(
                Runtime::open_with_store_as(config, store, None, appa_adapter_claude_code::adapter()).unwrap(),
            );
            sign_in(&runtime).await;
            let call = |name: &str, args| ProposedCall {
                tool: format!("mcp/{server}/{name}"),
                arguments: raw(args),
                cwd: None,
            };
            let search = call("search_files", json!({"query": "fullText contains 'Partner'"}));
            let HookDecision::DenyCall { feedback, .. } = propose(&runtime, search).await else {
                panic!("{server}: a search asks how to go on")
            };
            assert!(feedback.contains(KEEP_OPEN), "{server}: {feedback}");
            assert!(!feedback.contains(ONE_FILE), "{server}: {feedback}");
            let content = call("read_file_content", json!({"fileId": read}));
            let HookDecision::DenyCall { feedback, .. } = propose(&runtime, content.clone()).await else {
                panic!("{server}: a read asks how to go on")
            };
            assert!(feedback.contains(KEEP_OPEN), "{server}: {feedback}");
            clean(&runtime, content).await;
            let write = call("update_file", json!({"fileId": target, "title": "T"}));
            let decision = propose(&runtime, write).await;
            assert_eq!(
                target_open(&decision),
                open,
                "{server}: {read}, then a write to {target}: {decision:?}"
            );
        }
    }
}
