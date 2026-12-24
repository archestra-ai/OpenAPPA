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
        shown.contains("the server lists tools with no rule in this battery: mcp/shop/archive_order"),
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
}

/// Validations are checked deterministically for balance (both allow and block/remedy),
/// narrowing-read flow coverage, and typos in tool names.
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
        shown.contains("validations call `mcp/shop/typo_tool`, which has no rule in this battery"),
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
}
