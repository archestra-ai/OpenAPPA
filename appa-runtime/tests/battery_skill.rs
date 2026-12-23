//! The `appa-battery` skill teaches with complete batteries. Each must pass the check the skill
//! tells an agent to run, or the skill teaches what this version refuses.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use crate::common::repo_root;
use crate::marketplace::copy_tree;

fn skill() -> PathBuf {
    repo_root().join("integrations/appa-battery")
}

fn examples() -> Vec<PathBuf> {
    let mut examples: Vec<PathBuf> = fs::read_dir(skill().join("examples"))
        .expect("the examples are listed")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.is_dir())
        .collect();
    examples.sort();
    examples
}

#[test]
fn every_example_passes_the_check_without_a_warning() {
    let output = Command::new(env!("CARGO_BIN_EXE_appa"))
        .args(["battery", "check", "--json", "--validations"])
        .args(examples())
        .output()
        .expect("the command runs");
    let report = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "{report}");
    let report: serde_json::Value = serde_json::from_str(&report).expect("one JSON result");
    for battery in report["batteries"].as_array().expect("a list of batteries") {
        assert_eq!(battery["battery"]["warnings"], serde_json::json!([]), "{battery:#}");
    }
}

/// `consult.py` is copied into each battery that runs a script. A fix in one copy belongs in all.
#[test]
fn every_example_ships_the_same_consult_module() {
    let copies: Vec<(PathBuf, String)> = examples()
        .into_iter()
        .map(|example| example.join("consult.py"))
        .filter(|path| path.is_file())
        .map(|path| (path.clone(), fs::read_to_string(&path).expect("the module reads")))
        .collect();
    let (first, expected) = copies.first().expect("an example runs a script");
    for (path, text) in &copies {
        assert!(text == expected, "{} differs from {}", path.display(), first.display());
    }
}

/// The skill names files for the agent to open; a renamed one is a dead end.
#[test]
fn every_file_the_skill_names_exists() {
    let mut named = 0;
    for document in [
        "SKILL.md",
        "references/rules.md",
        "references/scripts.md",
        "references/package.md",
        "references/validations.md",
    ] {
        let text = fs::read_to_string(skill().join(document)).expect("the document reads");
        for quoted in text
            .split('`')
            .skip(1)
            .step_by(2)
            .filter(|quoted| quoted.starts_with("examples/"))
        {
            named += 1;
            assert!(skill().join(quoted).exists(), "{document} names {quoted}");
        }
        for link in text.split("](").skip(1).filter_map(|rest| rest.split(')').next()) {
            let base = skill().join(document);
            let target = base.parent().expect("a folder").join(link);
            if !link.starts_with("http") {
                named += 1;
                assert!(target.exists(), "{document} links to {link}");
            }
        }
    }
    assert!(named > 10, "only {named} files are named");
}

/// The skill and the website tell people to download the skill's folder from the source archive. A
/// moved folder makes `tar` fail, or strip the wrong number of folders.
#[test]
fn every_download_command_names_the_folder_of_the_skill() {
    let folder = skill();
    let folder = folder
        .strip_prefix(repo_root())
        .expect("the skill is in the repository");
    let parents = folder.components().count();
    let expected = format!("--strip-components={parents} OpenAPPA-main/{}\n", folder.display());
    for document in [
        skill().join("SKILL.md"),
        repo_root().join("website/content/docs/write-a-battery.md"),
    ] {
        let text = fs::read_to_string(&document).expect("the document reads");
        assert!(
            text.contains(&expected),
            "{} does not name {expected}",
            document.display()
        );
    }
}

/// Where no shared key can tell who may read a record, the skill gives many people the strict rules
/// through a target file without a lookup.
#[test]
fn a_battery_without_a_shared_key_still_serves_many_people() {
    let page = fs::read_to_string(skill().join("references/package.md")).expect("the page reads");
    let (_, section) = page
        .split_once("Write a `multi-user.toml` without a lookup:")
        .expect("the page shows the file");
    let mut blocks = section.split("```toml\n").skip(1).map(|block| {
        let (block, _) = block.split_once("```").expect("the block ends");
        block
    });
    let policy = blocks.next().expect("the page shows the policy");
    let target = blocks.next().expect("the page shows the target");

    let folder = tempfile::tempdir().expect("a temporary folder");
    let battery = folder.path().join("tickets");
    copy_tree(&skill().join("examples/tickets"), &battery);
    fs::write(battery.join("multi-user.toml"), policy).expect("the policy is written");
    let manifest = battery.join("appa-package.toml");
    let text = fs::read_to_string(&manifest).expect("the manifest reads");
    let (kept, _) = text
        .split_once("[battery.targets.multi-user]")
        .expect("the example declares the target");
    fs::write(&manifest, format!("{kept}{target}")).expect("the manifest is written");

    let output = Command::new(env!("CARGO_BIN_EXE_appa"))
        .args(["battery", "check", "--validations"])
        .arg(&battery)
        .output()
        .expect("the command runs");
    let report = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "{report}");
    assert!(report.contains("multi-user: credentials: none"), "{report}");

    // The person's key check and setup steps are not this variant's: nobody could pass them.
    let package = appa_package::validate_package(&battery).expect("the battery is valid");
    let appa_package::Role::Battery(declared) = &package.role else {
        panic!("the package is a battery");
    };
    let many = appa_package::BatteryTarget::MultiUser;
    assert!(declared.readiness_command(many).is_empty());
    assert!(declared.setup_steps(many).is_empty());
}
