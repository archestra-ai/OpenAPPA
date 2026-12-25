//! `appa battery check`: every battery a deployment can include passes, and each way a folder
//! can be wrong is refused with the place to fix.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crate::common::repo_root;

fn check(args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_appa"));
    command.args(["battery", "check"]).args(args);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("APPA_") {
            command.env_remove(name);
        }
    }
    command.output().expect("the command runs")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// These need their host to bind or compose something no other deployment has, so alone they
/// load nowhere: `claude-code` maps its tools through `coding`, and `file-tracker` leaves its
/// annotator to the root.
const NEEDS_ITS_HOST: [&str; 2] = ["claude-code", "file-tracker"];

#[test]
fn every_shipped_battery_that_stands_alone_passes() {
    let shipped = repo_root().join("marketplace/batteries");
    let mut dirs: Vec<PathBuf> = fs::read_dir(&shipped)
        .expect("the batteries are listed")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.join("appa-package.toml").is_file())
        .collect();
    dirs.sort();
    let mut args = vec!["--json"];
    args.extend(dirs.iter().map(|dir| dir.to_str().expect("a UTF-8 path")));
    let report: serde_json::Value = serde_json::from_str(&stdout(&check(&args))).expect("one JSON result");
    let refused: Vec<String> = report["batteries"]
        .as_array()
        .expect("a list of batteries")
        .iter()
        .filter(|battery| battery.get("error").is_some())
        .map(|battery| {
            let path = Path::new(battery["path"].as_str().expect("a path"));
            path.file_name().expect("a name").to_string_lossy().into_owned()
        })
        .collect();
    assert_eq!(refused, NEEDS_ITS_HOST, "{report:#}");
}

const MANIFEST: &str = r#"schema = 1
name = "shop"
description = "Rules for the shop server."

[battery]
policy = "appa.toml"
hosts = ["claude-code"]
namespaces = ["shop"]
helpers = ["limit.py"]

[battery.readiness]
required_executables = ["python3"]

[battery.targets.single-user]
policy = "appa.toml"

[battery.targets.multi-user]
policy = "appa.toml"
"#;

const POLICY: &str = r#"[policy]
version = 2

[[policy.tool]]
name = "mcp/shop/read_order"
delta = { audience = ["internal"] }

[[policy.tool]]
name = "mcp/shop/refund"
requires = { attention = ["shop.refund"] }
delta = {}

[[policy.tool]]
name = "mcp/shop/close"
requires = { attention = ["shop.review"] }
delta = {}

[[policy.authority]]
name = "shop.limit"

[policy.authority.permits]
attention = ["shop.refund"]

[externals.authorities."shop.limit"]
command = ["python3", "limit.py"]
"#;

const LIMIT: &str = r#"import json, sys

consult = json.load(sys.stdin)
amount = consult["artifact"]["arguments"]["amount"]
print(json.dumps({"version": 1, "answer": {"ruling": "approve" if amount <= 50 else "deny"}}))
"#;

const VALIDATIONS: &str = "mcp/shop/refund {\n  amount: 40\n}\nexpect authority shop.limit\n\nmcp/shop/refund {\n  amount: 900\n}\nexpect authority shop.limit declined\n\nmcp/shop/close {}\nexpect authority\n";

/// A battery folder named `name` under a fresh `batteries/`, with `edit` applied to its files.
fn battery(root: &Path, name: &str, edit: impl FnOnce(&Path)) -> String {
    let dir = root.join("batteries").join(name);
    fs::create_dir_all(dir.join("validations")).expect("the folder is created");
    fs::write(dir.join("appa-package.toml"), MANIFEST).expect("the manifest writes");
    fs::write(dir.join("appa.toml"), POLICY).expect("the policy writes");
    fs::write(dir.join("limit.py"), LIMIT).expect("the script writes");
    fs::write(dir.join("validations/refunds.appa"), VALIDATIONS).expect("the trace writes");
    edit(&dir);
    dir.to_str().expect("a UTF-8 path").to_owned()
}

fn replace(path: &Path, from: &str, to: &str) {
    let text = fs::read_to_string(path).expect("the file reads");
    assert!(text.contains(from), "{from:?} is not in {}", path.display());
    fs::write(path, text.replace(from, to)).expect("the file writes");
}

/// The battery's own script rules for itself, a person's approval is stood in for, and both
/// targets run the same file.
#[test]
fn a_battery_passes_with_its_validations_run_for_each_target() {
    let root = tempfile::tempdir().expect("a temp dir");
    let dir = battery(root.path(), "shop", |_| {});
    let output = check(&[&dir, "--validations"]);
    let shown = stdout(&output);
    assert_eq!(output.status.code(), Some(0), "{shown}");
    assert_eq!(
        shown.matches("1 file: 1 ok, 0 failed, 0 could not run").count(),
        2,
        "{shown}"
    );
}

/// A decision the validations do not expect fails the check, and a script that gives no answer
/// leaves it undecided rather than passed.
#[test]
fn validations_that_fail_or_cannot_run_are_told_apart() {
    let root = tempfile::tempdir().expect("a temp dir");
    let failing = battery(root.path(), "shop", |dir| {
        replace(&dir.join("limit.py"), "<= 50", "<= 5000");
    });
    let output = check(&[&failing, "--validations", "--target", "multi-user"]);
    let shown = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(
        shown.contains(
            "refunds.appa:6: mcp/shop/refund: got authority shop.limit approved, want authority shop.limit declined"
        ),
        "{shown}"
    );
    assert!(!shown.contains("single-user"), "{shown}");

    replace(
        Path::new(&failing).join("limit.py").as_path(),
        "import json, sys",
        "raise SystemExit(3)",
    );
    let output = check(&[&failing, "--validations"]);
    assert_eq!(output.status.code(), Some(2), "{}", stdout(&output));
    // Without the validations, the same folder is one a deployment can include.
    assert_eq!(check(&[&failing]).status.code(), Some(0));
}

#[test]
fn each_mistake_is_refused_with_the_place_to_fix() {
    type Edit = fn(&Path);
    let cases: [(&str, &str, Edit, &[&str]); 7] = [
        ("folder", "store", |_| {}, &["its folder must be `shop`, not `store`"]),
        (
            "helper",
            "shop",
            |dir| fs::remove_file(dir.join("limit.py")).expect("the script is removed"),
            &["declares `battery.helpers` as `limit.py`", "see appa-package.toml:9"],
        ),
        (
            "field",
            "shop",
            |dir| replace(&dir.join("appa.toml"), "delta = { audience", "dleta = { audience"),
            &["unknown field `dleta`", "see appa.toml:6"],
        ),
        (
            "shipped server",
            "shop",
            |dir| {
                replace(&dir.join("appa-package.toml"), "[\"shop\"]", "[\"github\"]");
                replace(&dir.join("appa.toml"), "mcp/shop/", "mcp/github/");
            },
            &["both cover the namespace `github`", "OpenAPPA ships github"],
        ),
        (
            "foreign server",
            "shop",
            |dir| replace(&dir.join("appa.toml"), "mcp/shop/close", "mcp/bank/close"),
            &["mcp/bank/close", "see appa.toml:14"],
        ),
        (
            "foreign credential",
            "shop",
            |dir| {
                replace(
                    &dir.join("appa.toml"),
                    "\"limit.py\"]",
                    "\"limit.py\"]\ntoken_env = \"APPA_PROVIDER_GITHUB_TOKEN\"",
                )
            },
            &["APPA_PROVIDER_GITHUB_TOKEN", "see appa.toml:26"],
        ),
        (
            "trace",
            "shop",
            |dir| replace(&dir.join("validations/refunds.appa"), "declined", "refused"),
            &["validations/refunds.appa:9: expected `expect allow`"],
        ),
    ];
    for (case, folder, edit, wanted) in cases {
        let root = tempfile::tempdir().expect("a temp dir");
        let dir = battery(root.path(), folder, edit);
        let output = check(&[&dir, "--validations"]);
        let shown = stdout(&output);
        assert_eq!(output.status.code(), Some(1), "{case}: {shown}");
        for text in wanted {
            assert!(shown.contains(text), "{case}: {text:?} is missing from\n{shown}");
        }
    }
}

/// Two batteries of one repository are included together, so neither may take the other's server.
#[test]
fn a_battery_may_not_cover_the_server_of_one_beside_it() {
    let root = tempfile::tempdir().expect("a temp dir");
    let shop = battery(root.path(), "shop", |_| {});
    let store = battery(root.path(), "store", |dir| {
        replace(&dir.join("appa-package.toml"), "name = \"shop\"", "name = \"store\"");
    });
    let output = check(&[&shop, &store]);
    let shown = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert_eq!(shown.matches("both cover the namespace `shop`").count(), 2, "{shown}");
}

/// A battery whose validations never run must not look proven.
#[test]
fn a_battery_is_warned_about_validations_that_never_run() {
    let root = tempfile::tempdir().expect("a temp dir");
    let dir = battery(root.path(), "shop", |dir| {
        let validations = dir.join("validations");
        fs::create_dir(validations.join("single-user")).expect("the folder is created");
        fs::create_dir(validations.join("multi_user")).expect("the folder is created");
        fs::rename(
            validations.join("refunds.appa"),
            validations.join("single-user/refunds.appa"),
        )
        .expect("the trace moves");
        fs::write(validations.join("multi_user/refunds.appa"), VALIDATIONS).expect("the trace writes");
        fs::write(validations.join("README.md"), "What each file proves.").expect("the note writes");
        fs::write(validations.join("single-user/closing.txt"), VALIDATIONS).expect("the trace writes");
    });
    let shown = stdout(&check(&[&dir, "--validations"]));
    assert!(
        shown.contains("no `.appa` file in validations/ runs for multi-user"),
        "{shown}"
    );
    assert!(shown.contains("validations/multi_user does not run"), "{shown}");
    assert!(
        shown.contains("validations/single-user/closing.txt does not run"),
        "{shown}"
    );
    assert!(!shown.contains("README"), "{shown}");
    // A target that is not checked is not warned about.
    let shown = stdout(&check(&[&dir, "--validations", "--target", "single-user"]));
    assert!(!shown.contains("runs for"), "{shown}");
    assert!(!shown.contains("validations/single-user does not run"), "{shown}");

    // The folder of a target that the battery does not have runs for nobody.
    let root = tempfile::tempdir().expect("a temp dir");
    let dir = battery(root.path(), "shop", |dir| {
        replace(
            &dir.join("appa-package.toml"),
            "[battery.targets.multi-user]\npolicy = \"appa.toml\"\n",
            "",
        );
        fs::create_dir(dir.join("validations/multi-user")).expect("the folder is created");
        fs::write(dir.join("validations/multi-user/refunds.appa"), VALIDATIONS).expect("the trace writes");
    });
    let shown = stdout(&check(&[&dir, "--validations"]));
    assert!(shown.contains("validations/multi-user does not run"), "{shown}");
}

/// An approval or a cleaned result that reaches another server's calls is not this battery's to
/// give, and nothing in the battery's own validations would show it.
#[test]
fn a_battery_is_warned_about_what_reaches_other_servers() {
    let root = tempfile::tempdir().expect("a temp dir");
    let dir = battery(root.path(), "shop", |dir| {
        replace(
            &dir.join("appa.toml"),
            "attention = [\"shop.refund\"]\n\n[externals",
            "attention = [\"shop.refund\", \"bank.transfer\"]\ntrust_below = \"trusted\"\n\n[externals",
        );
    });
    let shown = stdout(&check(&[&dir]));
    assert!(shown.contains("authority `shop.limit` has no tags"), "{shown}");
    assert!(shown.contains("approves the mark `bank.transfer`"), "{shown}");
    assert!(!shown.contains("the mark `shop.refund`"), "{shown}");
}

/// `--tools` verifies that every tool exposed by the MCP server has a rule, that selectors and
/// `$arg` placeholders match `inputSchema.properties`, and warns about stale rules.
#[test]
fn tools_inventory_checks_coverage_arguments_and_stale_rules() {
    let root = tempfile::tempdir().expect("a temp dir");
    let dir = battery(root.path(), "shop", |dir| {
        // Make validations balanced & cover the narrowing read so warnings stay empty on the clean run.
        fs::write(
            dir.join("validations/refunds.appa"),
            concat!(
                "mcp/shop/read_order { id: \"O-1\" }\nexpect allow\n\n",
                "appa/do_something { requires: {\"audience\": {\"contains\": [\"public\"]}} }\nexpect deny\n\n",
                "mcp/shop/refund { amount: 40 }\nexpect authority shop.limit\n",
            ),
        )
        .expect("the trace writes");
    });

    // Exact match in JSON-RPC `tools/list` envelope passes with zero warnings.
    let tools_json = root.path().join("tools.json");
    fs::write(
        &tools_json,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "tools": [
                    { "name": "read_order", "inputSchema": { "type": "object", "properties": { "id": { "type": "string" } } } },
                    { "name": "refund", "inputSchema": { "type": "object", "properties": { "amount": { "type": "number" }, "currency": { "type": "string" } } } },
                    { "name": "close", "inputSchema": { "type": "object", "properties": {} } }
                ]
            }
        })
        .to_string(),
    )
    .expect("tools write");
    let tools_arg = tools_json.to_str().expect("utf8");
    let output = check(&[&dir, "--tools", tools_arg, "--json"]);
    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
    let report: serde_json::Value = serde_json::from_str(&stdout(&output)).expect("json");
    assert_eq!(report["batteries"][0]["battery"]["warnings"], serde_json::json!([]));

    // Missing tool in battery is refused.
    let extra_tools = root.path().join("extra.json");
    fs::write(
        &extra_tools,
        serde_json::json!({
            "tools": [
                { "name": "read_order" },
                { "name": "refund" },
                { "name": "close" },
                { "name": "archive_order" }
            ]
        })
        .to_string(),
    )
    .expect("tools write");
    let output = check(&[&dir, "--tools", extra_tools.to_str().expect("utf8")]);
    let shown = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(
        shown.contains("the server lists tools with no rule in this battery (single-user): mcp/shop/archive_order"),
        "{shown}"
    );

    // Unknown argument selector in a rule is refused with its file and line.
    let sel_root = tempfile::tempdir().expect("a temp dir");
    let bad_selector = battery(sel_root.path(), "shop", |dir| {
        replace(
            &dir.join("appa.toml"),
            "name = \"mcp/shop/refund\"",
            "name = \"mcp/shop/refund(currency_code:EUR)\"",
        );
    });
    let output = check(&[&bad_selector, "--tools", tools_arg]);
    let shown = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(shown.contains("references argument `currency_code`"), "{shown}");
    assert!(shown.contains("see appa.toml:"), "{shown}");

    // Unknown `$arg` placeholder in `requires` is refused.
    let ph_root = tempfile::tempdir().expect("a temp dir");
    let bad_placeholder = battery(ph_root.path(), "shop", |dir| {
        replace(
            &dir.join("appa.toml"),
            "requires = { attention = [\"shop.review\"] }",
            "requires = { audience = { contains = [\"$recipient_email\"] } }",
        );
    });
    let output = check(&[&bad_placeholder, "--tools", tools_arg]);
    let shown = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(shown.contains("references argument `recipient_email`"), "{shown}");

    // `--tools` refuses multiple battery paths at once.
    let output = check(&[&dir, &bad_selector, "--tools", tools_arg]);
    assert_eq!(output.status.code(), Some(2));

    // Stale rule in the battery (not in server's tool list) produces a warning.
    let fewer_tools = root.path().join("fewer.json");
    fs::write(&fewer_tools, r#"["read_order", "refund"]"#).expect("tools write");
    let output = check(&[&dir, "--tools", fewer_tools.to_str().expect("utf8")]);
    let shown = stdout(&output);
    assert_eq!(output.status.code(), Some(0), "{shown}");
    assert!(
        shown.contains("the battery rules `mcp/shop/close`, which is not in the server's tool list"),
        "{shown}"
    );

    // Paginated `tools/list` with non-empty `nextCursor` is refused with exit code 2.
    let paged_tools = root.path().join("paged.json");
    fs::write(
        &paged_tools,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "tools": [{ "name": "read_order" }],
                "nextCursor": "page-2"
            }
        })
        .to_string(),
    )
    .expect("paged write");
    let output = check(&[&dir, "--tools", paged_tools.to_str().expect("utf8")]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("nextCursor"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Empty and malformed `--tools` files exit 2.
    let empty_tools = root.path().join("empty.json");
    fs::write(&empty_tools, r#"{"tools": []}"#).expect("empty write");
    assert_eq!(
        check(&[&dir, "--tools", empty_tools.to_str().expect("utf8")])
            .status
            .code(),
        Some(2)
    );
    let bad_json = root.path().join("bad.json");
    fs::write(&bad_json, r#"{"not_tools": true}"#).expect("bad write");
    assert_eq!(
        check(&[&dir, "--tools", bad_json.to_str().expect("utf8")])
            .status
            .code(),
        Some(2)
    );
}

/// `--tools` honors `server = "..."`-qualified rules, engine selector grammar (escaped commas,
/// dotted keys, exact whitespace), hyphenated placeholders, `on_no_answer`, and annotator refs.
#[test]
fn tools_inventory_matches_engine_grammar_and_server_rules() {
    let root = tempfile::tempdir().expect("a temp dir");
    let dir = battery(root.path(), "shop", |dir| {
        fs::write(
            dir.join("appa.toml"),
            r#"[policy]
version = 2

[[policy.tool]]
name = "read_order"
server = "shop"
delta = { audience = ["@shop:order/$order-id"] }

[[policy.tool]]
name = "mcp/shop/read_order(url:https://a/*\\,https://b/*)"
delta = { audience = ["@shop:order/$order-id"] }

[[policy.tool]]
name = "mcp/shop/refund"
requires = { audience = { contains = ["$channel-id"] }, attention = ["shop.refund"] }
delta = {}

[[policy.tool]]
name = "mcp/shop/close"
annotator = "shop.acl"
parameters = { type = "object", required = ["subject-id"], properties = { "subject-id" = { type = "string" } } }
on_no_answer = { forwards = {}, requires = { attention = ["shop.review"] }, delta = {} }

[[policy.annotator]]
name = "shop.acl"
audiences = ["@shop:order/$ticket-id"]
inputs = { subj = "$tool_call.arguments.subject-id" }

[[policy.authority]]
name = "shop.limit"

[policy.authority.permits]
attention = ["shop.refund"]

[externals.audience.shop]
command = ["python3", "limit.py"]
selectors = [{ template = "order/<id>" }]

[externals.annotators."shop.acl"]
command = ["python3", "limit.py"]

[externals.authorities."shop.limit"]
command = ["python3", "limit.py"]
"#,
        )
        .expect("policy writes");
        fs::write(
            dir.join("validations/refunds.appa"),
            concat!(
                "mcp/shop/read_order { \"order-id\": \"O-1\" }\nexpect allow\n\n",
                "appa/do_something { requires: {\"audience\": {\"contains\": [\"public\"]}} }\nexpect deny\n",
            ),
        )
        .expect("trace writes");
    });

    // Valid schema using `input_schema` alias and canonical/bare names passes with zero warnings.
    let tools_json = root.path().join("tools.json");
    fs::write(
        &tools_json,
        serde_json::json!({
            "tools": [
                {
                    "name": "read_order",
                    "input_schema": {
                        "type": "object",
                        "properties": { "order-id": { "type": "string" }, "url": { "type": "string" } }
                    }
                },
                {
                    "name": "mcp/shop/refund",
                    "inputSchema": {
                        "type": "object",
                        "properties": { "channel-id": { "type": "string" } }
                    }
                },
                {
                    "name": "close",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "approver-id": { "type": "string" },
                            "ticket-id": { "type": "string" },
                            "subject-id": { "type": "string" }
                        }
                    }
                }
            ]
        })
        .to_string(),
    )
    .expect("tools write");
    let tools_arg = tools_json.to_str().expect("utf8");
    let output = check(&[&dir, "--tools", tools_arg, "--json"]);
    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
    let report: serde_json::Value = serde_json::from_str(&stdout(&output)).expect("json");
    assert_eq!(report["batteries"][0]["battery"]["warnings"], serde_json::json!([]));

    // Typo in `on_no_answer` placeholder is also caught by `--tools` before policy load.
    let fallback_root = tempfile::tempdir().expect("a temp dir");
    let bad_fallback = battery(fallback_root.path(), "shop", |dir| {
        let src = fs::read_to_string(root.path().join("batteries/shop/appa.toml")).expect("read");
        fs::write(
            dir.join("appa.toml"),
            src.replace(
                "on_no_answer = { forwards = {}, requires = { attention = [\"shop.review\"] }, delta = {} }",
                "on_no_answer = { forwards = {}, requires = { audience = { contains = [\"$approver-typo\"] }, attention = [\"shop.review\"] }, delta = {} }",
            ),
        )
        .expect("write");
    });
    let output = check(&[&bad_fallback, "--tools", tools_arg]);
    let shown = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(shown.contains("references argument `approver-typo`"), "{shown}");

    // Typo in annotator `audiences` placeholder is caught.
    let ann_aud_root = tempfile::tempdir().expect("a temp dir");
    let bad_ann_aud = battery(ann_aud_root.path(), "shop", |dir| {
        let src = fs::read_to_string(root.path().join("batteries/shop/appa.toml")).expect("read");
        fs::write(dir.join("appa.toml"), src.replace("$ticket-id", "$ticket-typo")).expect("write");
    });
    let output = check(&[&bad_ann_aud, "--tools", tools_arg]);
    let shown = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(shown.contains("references argument `ticket-typo`"), "{shown}");

    // Typo in annotator `$tool_call.arguments.<arg>` input is caught.
    let ann_in_root = tempfile::tempdir().expect("a temp dir");
    let bad_ann_in = battery(ann_in_root.path(), "shop", |dir| {
        let src = fs::read_to_string(root.path().join("batteries/shop/appa.toml")).expect("read");
        fs::write(dir.join("appa.toml"), src.replace("subject-id", "subject-typo")).expect("write");
    });
    let output = check(&[&bad_ann_in, "--tools", tools_arg]);
    let shown = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(shown.contains("references argument `subject-typo`"), "{shown}");

    // Dotted selector key (`filter.id`) is checked verbatim, not stripped to `filter`.
    let dot_root = tempfile::tempdir().expect("a temp dir");
    let dotted = battery(dot_root.path(), "shop", |dir| {
        replace(
            &dir.join("appa.toml"),
            "name = \"mcp/shop/refund\"\nrequires = { attention = [\"shop.refund\"] }",
            "name = \"mcp/shop/refund(filter.id:7)\"\nrequires = { attention = [\"shop.refund\"] }\ndelta = {}\n\n[[policy.tool]]\nname = \"mcp/shop/refund\"\nrequires = { attention = [\"shop.refund\"] }",
        );
    });
    let filter_tools = dot_root.path().join("filter_tools.json");
    fs::write(
        &filter_tools,
        serde_json::json!({
            "tools": [
                { "name": "read_order" },
                { "name": "refund", "inputSchema": { "type": "object", "properties": { "filter": { "type": "object" }, "a": { "type": "string" }, "b": { "type": "string" } } } },
                { "name": "close" }
            ]
        })
        .to_string(),
    )
    .expect("tools write");
    let output = check(&[&dotted, "--tools", filter_tools.to_str().expect("utf8")]);
    let shown = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(shown.contains("references argument `filter.id`"), "{shown}");

    // Space after comma in selector (`a:1, b:2`) looks up `" b"`, so it is caught as unknown.
    let space_root = tempfile::tempdir().expect("a temp dir");
    let spaced = battery(space_root.path(), "shop", |dir| {
        replace(
            &dir.join("appa.toml"),
            "name = \"mcp/shop/refund\"\nrequires = { attention = [\"shop.refund\"] }",
            "name = \"mcp/shop/refund(a:1, b:2)\"\nrequires = { attention = [\"shop.refund\"] }\ndelta = {}\n\n[[policy.tool]]\nname = \"mcp/shop/refund\"\nrequires = { attention = [\"shop.refund\"] }",
        );
    });
    let output = check(&[&spaced, "--tools", filter_tools.to_str().expect("utf8")]);
    let shown = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(shown.contains("references argument ` b`"), "{shown}");

    // Object schema with `additionalProperties: false` and no `properties` is treated as accepting
    // no arguments, so a selector referencing `reason` is refused.
    let no_args_root = tempfile::tempdir().expect("a temp dir");
    let no_args_dir = battery(no_args_root.path(), "shop", |dir| {
        replace(
            &dir.join("appa.toml"),
            "name = \"mcp/shop/close\"\nrequires = { attention = [\"shop.review\"] }",
            "name = \"mcp/shop/close(reason:*)\"\nrequires = { attention = [\"shop.review\"] }\ndelta = {}\n\n[[policy.tool]]\nname = \"mcp/shop/close\"\nrequires = { attention = [\"shop.review\"] }",
        );
    });
    let no_args_tools = no_args_root.path().join("no_args.json");
    fs::write(
        &no_args_tools,
        serde_json::json!({
            "tools": [
                { "name": "read_order" },
                { "name": "refund" },
                { "name": "close", "inputSchema": { "type": "object", "additionalProperties": false } }
            ]
        })
        .to_string(),
    )
    .expect("no_args write");
    let output = check(&[&no_args_dir, "--tools", no_args_tools.to_str().expect("utf8")]);
    let shown = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(shown.contains("references argument `reason`"), "{shown}");

    // Name-only inventory entries warn when a rule references arguments that could not be checked.
    let name_only = no_args_root.path().join("name_only.json");
    fs::write(&name_only, r#"["read_order", "refund", "close"]"#).expect("name_only write");
    let output = check(&[&no_args_dir, "--tools", name_only.to_str().expect("utf8")]);
    let shown = stdout(&output);
    assert_eq!(output.status.code(), Some(0), "{shown}");
    assert!(
        shown.contains("references argument(s) (reason) for `mcp/shop/close`, which has no `inputSchema.properties`"),
        "{shown}"
    );
}

/// `--tools` verifies each target separately (catching single-target-only rules and scoping
/// annotator inputs per target) and requires canonical names for multi-namespace batteries.
#[test]
fn tools_inventory_checks_each_target_and_multi_namespace_batteries() {
    // 1. Tool ruled only in multi-user.toml fails single-user coverage, passes `--target multi-user`.
    // Also verify target-scoped annotators do not bleed inputs across targets (`id` vs `key`).
    let root = tempfile::tempdir().expect("a temp dir");
    let dir = battery(root.path(), "shop", |dir| {
        replace(
            &dir.join("appa-package.toml"),
            "[battery.targets.single-user]\npolicy = \"appa.toml\"\n\n[battery.targets.multi-user]\npolicy = \"appa.toml\"",
            "[battery.targets.single-user]\npolicy = \"single-user.toml\"\n\n[battery.targets.multi-user]\npolicy = \"multi-user.toml\"",
        );
        replace(
            &dir.join("appa.toml"),
            "\n[externals.authorities.\"shop.limit\"]\ncommand = [\"python3\", \"limit.py\"]\n",
            "",
        );
        fs::write(
            dir.join("single-user.toml"),
            "[policy]\nversion = 2\n\n[[policy.tool]]\nname = \"mcp/shop/export\"\nannotator = \"shop.acl\"\nparameters = { type = \"object\", required = [\"id\"], properties = { id = { type = \"string\" } } }\n\n[[policy.annotator]]\nname = \"shop.acl\"\ninputs = { x = \"$tool_call.arguments.id\" }\n\n[externals.annotators.\"shop.acl\"]\ncommand = [\"python3\", \"limit.py\"]\n\n[externals.authorities.\"shop.limit\"]\ncommand = [\"python3\", \"limit.py\"]\n",
        )
        .expect("single writes");
        fs::write(
            dir.join("multi-user.toml"),
            "[policy]\nversion = 2\n\n[[policy.tool]]\nname = \"mcp/shop/export\"\nannotator = \"shop.acl\"\nparameters = { type = \"object\", required = [\"key\"], properties = { key = { type = \"string\" } } }\n\n[[policy.tool]]\nname = \"mcp/shop/audit\"\nrequires = { attention = [\"shop.review\"] }\ndelta = {}\n\n[[policy.annotator]]\nname = \"shop.acl\"\ninputs = { x = \"$tool_call.arguments.key\" }\n\n[externals.annotators.\"shop.acl\"]\ncommand = [\"python3\", \"limit.py\"]\n\n[externals.authorities.\"shop.limit\"]\ncommand = [\"python3\", \"limit.py\"]\n",
        )
        .expect("multi writes");
    });

    // `single-user` checks `export` against `id` only (ignores `multi-user`'s `key`).
    let single_tools = root.path().join("single_tools.json");
    fs::write(
        &single_tools,
        serde_json::json!({
            "tools": [
                { "name": "read_order" },
                { "name": "refund" },
                { "name": "close" },
                { "name": "export", "inputSchema": { "type": "object", "properties": { "id": { "type": "string" } } } }
            ]
        })
        .to_string(),
    )
    .expect("single tools write");
    let output = check(&[
        &dir,
        "--tools",
        single_tools.to_str().expect("utf8"),
        "--target",
        "single-user",
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));

    // `audit` is only ruled in `multi-user.toml`, so `single-user` fails while `multi-user` passes.
    let multi_tools = root.path().join("multi_tools.json");
    fs::write(
        &multi_tools,
        serde_json::json!({
            "tools": [
                { "name": "read_order" },
                { "name": "refund" },
                { "name": "close" },
                { "name": "export", "inputSchema": { "type": "object", "properties": { "key": { "type": "string" } } } },
                { "name": "audit" }
            ]
        })
        .to_string(),
    )
    .expect("multi tools write");
    let multi_arg = multi_tools.to_str().expect("utf8");

    let output = check(&[&dir, "--tools", multi_arg, "--target", "single-user"]);
    let shown = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(
        shown.contains("the server lists tools with no rule in this battery (single-user): mcp/shop/audit"),
        "{shown}"
    );

    let output = check(&[&dir, "--tools", multi_arg, "--target", "multi-user"]);
    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));

    // A shared validation calling `mcp/shop/audit` (ruled only in multi-user.toml) warns for
    // single-user and names the target, while multi-user gets no unruled-call warning.
    fs::write(
        Path::new(&dir).join("validations/audit.appa"),
        "mcp/shop/audit {}\nexpect authority\n",
    )
    .expect("audit trace writes");
    let shown = stdout(&check(&[&dir]));
    assert!(
        shown.contains("validations for single-user call `mcp/shop/audit`, which has no rule for that target"),
        "{shown}"
    );
    assert!(
        !shown.contains("validations for multi-user call `mcp/shop/audit`"),
        "{shown}"
    );

    // 2. Multi-namespace battery refuses bare tool names, accepts canonical names without false
    // stale warnings on the sibling namespace.
    let multi_root = tempfile::tempdir().expect("a temp dir");
    let multi_dir = battery(multi_root.path(), "shop", |dir| {
        replace(
            &dir.join("appa-package.toml"),
            "namespaces = [\"shop\"]",
            "namespaces = [\"shop\", \"billing\"]",
        );
        let mut policy = fs::read_to_string(dir.join("appa.toml")).expect("read");
        policy.push_str("\n[[policy.tool]]\nname = \"mcp/billing/invoice\"\ndelta = {}\n");
        fs::write(dir.join("appa.toml"), policy).expect("write");
        fs::write(
            dir.join("validations/refunds.appa"),
            concat!(
                "mcp/shop/read_order { id: \"O-1\" }\nexpect allow\n\n",
                "appa/do_something { requires: {\"audience\": {\"contains\": [\"public\"]}} }\nexpect deny\n",
            ),
        )
        .expect("trace writes");
    });
    let bare_json = multi_root.path().join("bare.json");
    fs::write(&bare_json, r#"["read_order", "refund", "close"]"#).expect("bare write");
    let output = check(&[&multi_dir, "--tools", bare_json.to_str().expect("utf8")]);
    let shown = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(shown.contains("covers multiple namespaces (shop, billing)"), "{shown}");

    let canon_json = multi_root.path().join("canon.json");
    fs::write(
        &canon_json,
        r#"["mcp/shop/read_order", "mcp/shop/refund", "mcp/shop/close"]"#,
    )
    .expect("canon write");
    let output = check(&[&multi_dir, "--tools", canon_json.to_str().expect("utf8"), "--json"]);
    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
    let report: serde_json::Value = serde_json::from_str(&stdout(&output)).expect("json");
    assert_eq!(report["batteries"][0]["battery"]["warnings"], serde_json::json!([]));
}

/// Validations are checked deterministically for balance (both allow and block/remedy),
/// narrowing-read flow coverage (including blocked sinks that also narrow, and excluding
/// `trust = "trusted"`), and typos in tool names.
#[test]
fn validations_are_warned_for_missing_allow_block_flow_or_unruled_calls() {
    // 1. Only restrictive assertions & never tests narrowing read -> warns on both.
    let root = tempfile::tempdir().expect("a temp dir");
    let dir = battery(root.path(), "shop", |_| {});
    let shown = stdout(&check(&[&dir]));
    assert!(
        shown.contains("validations for single-user never assert `expect allow`"),
        "{shown}"
    );
    assert!(
        shown.contains("validations for single-user never check that a narrowing read restricts a later call"),
        "{shown}"
    );

    // 2. Only `expect allow` + misspelled tool name in battery namespace -> warns on both.
    let root = tempfile::tempdir().expect("a temp dir");
    let dir = battery(root.path(), "shop", |dir| {
        fs::write(
            dir.join("validations/refunds.appa"),
            "mcp/shop/read_order {}\nexpect allow\n\nmcp/shop/typo_tool {}\nexpect allow\n",
        )
        .expect("trace writes");
    });
    let shown = stdout(&check(&[&dir]));
    assert!(
        shown.contains("validations for single-user call `mcp/shop/typo_tool`, which has no rule for that target"),
        "{shown}"
    );
    assert!(
        shown.contains("validations for single-user never assert a block or remedy"),
        "{shown}"
    );
    assert!(
        shown.contains("validations for single-user never check that a narrowing read restricts a later call"),
        "{shown}"
    );

    // 3. A blocked write whose own rule has a narrowing delta counts as narrowing-flow proof.
    let sink_root = tempfile::tempdir().expect("a temp dir");
    let sink_dir = battery(sink_root.path(), "shop", |dir| {
        replace(
            &dir.join("appa.toml"),
            "name = \"mcp/shop/close\"\nrequires = { attention = [\"shop.review\"] }\ndelta = {}",
            "name = \"mcp/shop/close\"\nrequires = { audience = { contains = [\"public\"] } }\ndelta = { audience = [\"internal\"] }",
        );
        fs::write(
            dir.join("validations/refunds.appa"),
            "mcp/shop/read_order {}\nexpect allow\n\nmcp/shop/close {}\nexpect deny\n",
        )
        .expect("trace writes");
    });
    let output = check(&[&sink_dir, "--json"]);
    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
    let report: serde_json::Value = serde_json::from_str(&stdout(&output)).expect("json");
    assert_eq!(report["batteries"][0]["battery"]["warnings"], serde_json::json!([]));

    // 4. `delta = { trust = "trusted" }` does not lower trust, so a trace with no restrictive call
    // after `read_order` produces no narrowing-flow warning.
    let trusted_root = tempfile::tempdir().expect("a temp dir");
    let trusted_dir = battery(trusted_root.path(), "shop", |dir| {
        replace(
            &dir.join("appa.toml"),
            "delta = { audience = [\"internal\"] }",
            "delta = { trust = \"trusted\" }",
        );
        fs::write(
            dir.join("validations/refunds.appa"),
            "mcp/shop/close {}\nexpect authority\n\nmcp/shop/read_order {}\nexpect allow\n",
        )
        .expect("trace writes");
    });
    let output = check(&[&trusted_dir, "--json"]);
    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
    let report: serde_json::Value = serde_json::from_str(&stdout(&output)).expect("json");
    assert_eq!(report["batteries"][0]["battery"]["warnings"], serde_json::json!([]));
}
