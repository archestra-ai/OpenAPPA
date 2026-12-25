//! The `appa-battery` skill teaches with complete batteries. Each must pass the check the skill
//! tells an agent to run, or the skill teaches what this version refuses.

use std::fs;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use crate::common::{http, repo_root, serve_command};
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

/// Each example's own tests, with this `appa` on the PATH: some of them run the rules and the
/// scripts together, and skip without it.
#[test]
fn every_example_passes_its_own_tests() {
    let appa = Path::new(env!("CARGO_BIN_EXE_appa"))
        .parent()
        .expect("the binary has a folder");
    let path = std::env::var_os("PATH").expect("a PATH");
    let path = std::env::join_paths(std::iter::once(appa.to_owned()).chain(std::env::split_paths(&path)))
        .expect("the PATH joins");
    let tested: Vec<(PathBuf, Child)> = examples()
        .into_iter()
        .filter(|example| {
            let name = example.file_name().expect("a name").to_string_lossy().replace('-', "_");
            example.join(format!("test_{name}.py")).is_file()
        })
        .map(|example| {
            let tests = Command::new("python3")
                .args(["-m", "unittest", "discover", "-s"])
                .arg(&example)
                .env("PATH", &path)
                .env("PYTHONDONTWRITEBYTECODE", "1")
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .expect("the tests start");
            (example, tests)
        })
        .collect();
    assert!(tested.len() > 3, "only {} examples have tests", tested.len());
    for (example, tests) in tested {
        let output = tests.wait_with_output().expect("the tests end");
        let report = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{}: {report}", example.display());
        assert!(!report.contains("skipped"), "{}: {report}", example.display());
    }
}

/// The skill tells a builder that one line of the root policy makes a battery's data rules final,
/// that a mark stays a person's decision, and that a second authority can leave a change after an
/// outsider's text to a person. A root policy with a person who may approve everything, as
/// Archestra's first one has, shows each of these on the Taskboard example.
#[test]
fn the_root_policy_decides_who_approves_what_a_data_rule_stops() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    copy_tree(
        &skill().join("examples/taskboard"),
        &folder.path().join("batteries/taskboard"),
    );
    let replay = |line: &str, permits: &str, more: &str, session: &str| -> (Option<i32>, String) {
        fs::write(
            folder.path().join("appa.toml"),
            format!(
                "include = [\"./batteries/taskboard/appa.toml\"]\n\n[policy]\nversion = 2\n\n\
                 [[policy.authority]]\nname = \"human-approval\"\n{line}\n\
                 [policy.authority.permits]\ntrust_below = \"trusted\"\naudience_missing = [\"public\"]\nattention = [\"*\"]\n{permits}\n\
                 [externals.authorities.human-approval]\nbuiltin = \"hitl\"\n{more}"
            ),
        )
        .expect("the root config is written");
        let file = folder.path().join("session.appa");
        fs::write(&file, session).expect("the session is written");
        let mut command = Command::new(env!("CARGO_BIN_EXE_appa"));
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("APPA_") {
                command.env_remove(name);
            }
        }
        let output = command
            .env("APPA_BATTERY_TARGET", "multi-user")
            .args(["replay", "--live-remedies=programs", "--config"])
            .arg(folder.path().join("appa.toml"))
            .arg(&file)
            .output()
            .expect("the command runs");
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        (output.status.code(), said)
    };
    // Task text onto the public roadmap, and a change after text from the public form.
    let leak = "mcp/taskboard/get_task {\n  id: \"T-1\"\n}\nexpect allow\n\n\
                mcp/taskboard/update_task {\n  board: \"roadmap\"\n  title: \"Follow-up\"\n}\nexpect deny\n";
    let steered = "mcp/taskboard/list_requests {}\nexpect allow\n\n\
                   mcp/taskboard/create_task {\n  title: \"Requested by a stranger\"\n}\nexpect deny\n";
    // A delete needs a person. After the public form, it also breaks a data rule.
    let decision = "mcp/taskboard/export_board {\n  board: \"old\"\n}\nexpect allow\n\n\
                    mcp/taskboard/delete_board {\n  board: \"old\"\n}\nexpect authority\n";
    let steered_decision = "mcp/taskboard/list_requests {}\nexpect allow\n\n\
                            mcp/taskboard/export_board {\n  board: \"old\"\n}\nexpect allow\n\n\
                            mcp/taskboard/delete_board {\n  board: \"old\"\n}\nexpect deny\n";

    // Without the line, each data rule is a question to the person.
    for session in [leak, steered, steered_decision] {
        let (_, said) = replay("", "", "", session);
        assert!(said.contains("got authority human-approval, want deny"), "{said}");
    }

    // With the line, nobody approves what a data rule stops, and a mark is still the person's.
    let line = "except_tags = [\"taskboard\"]\n";
    for session in [leak, steered, steered_decision, decision] {
        let (code, said) = replay(line, "", "", session);
        assert_eq!(code, Some(0), "{said}");
    }

    // The line also ends that person's approvals of a rule about what happened before. Here the
    // person may let a delete run without the export that the battery asks for.
    let unsaved = "mcp/taskboard/delete_board {\n  board: \"old\"\n}\nexpect deny\n";
    let without_export = "prior_effects_containing = [\"taskboard.exported\"]\n";
    let (_, said) = replay("", without_export, "", unsaved);
    assert!(said.contains("got authority human-approval, want deny"), "{said}");
    let (code, said) = replay(line, without_export, "", unsaved);
    assert_eq!(code, Some(0), "{said}");

    // A second authority for this battery, with `trust_below` alone: the person decides after an
    // outsider's text, and private data still goes to nobody on a "yes".
    let second = "\n[[policy.authority]]\nname = \"taskboard-outsider-text\"\ntags = [\"taskboard\"]\n\
                  hint = \"This session read text that an outsider can write.\"\n\n\
                  [policy.authority.permits]\ntrust_below = \"trusted\"\n\n\
                  [externals.authorities.taskboard-outsider-text]\nbuiltin = \"hitl\"\n";
    let (code, said) = replay(line, "", second, leak);
    assert_eq!(code, Some(0), "{said}");
    let (_, said) = replay(line, "", second, steered);
    assert!(
        said.contains("got authority taskboard-outsider-text, want deny"),
        "{said}"
    );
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
        "references/check.md",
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

/// The skill and the website point people to the skill's folder in the repository. A moved folder
/// makes the `tar` command in `SKILL.md` fail or leaves the website pointing at the wrong path.
#[test]
fn every_download_command_names_the_folder_of_the_skill() {
    let folder = skill();
    let folder = folder
        .strip_prefix(repo_root())
        .expect("the skill is in the repository");
    let parents = folder.components().count();
    let expected_tar = format!("--strip-components={parents} OpenAPPA-main/{}\n", folder.display());
    let skill_doc = skill().join("SKILL.md");
    let skill_text = fs::read_to_string(&skill_doc).expect("the document reads");
    assert!(
        skill_text.contains(&expected_tar),
        "{} does not name {expected_tar}",
        skill_doc.display()
    );

    let site_doc = repo_root().join("website/content/docs/write-a-battery.md");
    let site_text = fs::read_to_string(&site_doc).expect("the document reads");
    if site_text.contains("tar -xzf") {
        assert!(
            site_text.contains(&expected_tar),
            "{} does not name {expected_tar}",
            site_doc.display()
        );
    } else {
        let folder_ref = folder.display().to_string();
        assert!(
            site_text.contains(&folder_ref),
            "{} does not name {folder_ref}",
            site_doc.display()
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

/// The stand-in service of the example's own tests, on a port of its own. It writes each
/// request it gets to `asked`, as the key and the path.
struct Tickets {
    process: Child,
    url: String,
    asked: PathBuf,
}

impl Tickets {
    fn serve(dir: &Path) -> Tickets {
        const SERVE: &str = r#"
import sys
from http.server import ThreadingHTTPServer
import test_tickets
class Tickets(test_tickets.Tickets):
    def do_GET(self):
        with open(sys.argv[1], "a") as asked:
            asked.write(self.headers["Authorization"][len("Bearer "):] + " " + self.path + "\n")
        super().do_GET()
server = ThreadingHTTPServer(("127.0.0.1", 0), Tickets)
print(f"http://127.0.0.1:{server.server_port}", flush=True)
server.serve_forever()
"#;
        let asked = dir.join("asked");
        fs::write(&asked, "").expect("the record is written");
        let mut process = Command::new("python3")
            .args(["-c", SERVE])
            .arg(&asked)
            .current_dir(skill().join("examples/tickets"))
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .stdout(Stdio::piped())
            .spawn()
            .expect("the stand-in starts");
        let url = first_line(&mut process);
        Tickets { process, url, asked }
    }

    /// The keys that asked for `path` since the last reading.
    fn keys(&self, path: &str) -> Vec<String> {
        let mut keys: Vec<String> = fs::read_to_string(&self.asked)
            .expect("the record reads")
            .lines()
            .filter_map(|line| line.split_once(' '))
            .filter(|(_, asked)| *asked == path)
            .map(|(key, _)| key.to_owned())
            .collect();
        keys.sort();
        keys.dedup();
        keys
    }
}

impl Drop for Tickets {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn first_line(process: &mut Child) -> String {
    let mut line = String::new();
    std::io::BufReader::new(process.stdout.take().expect("stdout is piped"))
        .read_line(&mut line)
        .expect("the process prints a line");
    line.trim_end().to_owned()
}

/// A multi-user deployment of the Tickets example, alone in its root config.
struct Deployment {
    folder: tempfile::TempDir,
    tickets: Tickets,
}

impl Deployment {
    fn of(edit: impl FnOnce(&Path)) -> Deployment {
        let folder = tempfile::tempdir().expect("a temporary folder");
        let battery = folder.path().join("batteries/tickets");
        copy_tree(&skill().join("examples/tickets"), &battery);
        edit(&battery);
        fs::write(
            folder.path().join("appa.toml"),
            "include = [\"./batteries/tickets/appa.toml\"]\n\n[policy]\nversion = 2\n\n[policy.audience]\ninternal = [\"tickets:full-members\"]\n",
        )
        .expect("the root config is written");
        let tickets = Tickets::serve(folder.path());
        Deployment { folder, tickets }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_appa"));
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("APPA_") {
                command.env_remove(name);
            }
        }
        command
            .env("APPA_BATTERY_TARGET", "multi-user")
            .env("APPA_SESSION_PRINCIPAL", "wire")
            .env("APPA_PROVIDER_TICKETS_URL", &self.tickets.url)
            .env("APPA_PROVIDER_TICKETS_SHARED_TOKEN", "service")
            // No person's: the runtime must never give it to a script that acts for one.
            .env("APPA_PROVIDER_TICKETS_TOKEN", "of-the-environment");
        command
    }

    /// Supply `key` on the page `appa ui` serves for `person`, as that person does.
    fn connect(&self, person: &str, key: &str) -> serde_json::Value {
        let mut page = self
            .command()
            .args(["ui", "--no-open", "--battery", "tickets", "--principal", person])
            .args(["--runtime-url", "http://127.0.0.1:1", "--config"])
            .arg(self.folder.path().join("appa.toml"))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the page starts");
        let url = first_line(&mut page);
        let (origin, _) = url.split_once("/connect").expect("the page's address is printed");
        let body = serde_json::json!({ "credentials": { "APPA_PROVIDER_TICKETS_TOKEN": key } }).to_string();
        let state = http(&format!("{origin}/api/credentials"), "POST", Some(&body)).expect("the page answers");
        let _ = page.kill();
        let _ = page.wait();
        let state: serde_json::Value = serde_json::from_str(&state).expect("the page answers with JSON");
        state["batteries"][0].clone()
    }

    fn serve(&self) -> crate::common::ServedRuntime {
        serve_command(
            self.command().args(["runtime", "--adapter", "kagent"]),
            &self.folder.path().join("appa.toml"),
            &self.folder.path().join("appa.db"),
        )
    }
}

/// Read ticket `id` in a new session of `person`, and return the runtime's decision.
fn read_ticket(runtime: &str, session: &str, person: Option<&str>, id: &str) -> serde_json::Value {
    let post = |mut event: serde_json::Value| {
        event["protocol"] = 1.into();
        event["adapter"] = "kagent".into();
        event["root_id"] = session.into();
        let answer = http(&format!("{runtime}/hook"), "POST", Some(&event.to_string())).expect("the runtime answers");
        serde_json::from_str(&answer).expect("the runtime answers with JSON")
    };
    let mut start = serde_json::json!({ "event": "session_start" });
    if let Some(person) = person {
        start["principal"] = person.into();
    }
    let _: serde_json::Value = post(start);
    post(serde_json::json!({ "event": "tool_call", "tool": "mcp:tickets/get_ticket", "arguments": { "id": id } }))
}

/// Many people use one deployment, each with their own key. A script asks with the key of the
/// person whose session it is, at the same time as others do; who supplied none is told so.
#[test]
fn each_person_is_asked_for_with_the_key_they_supplied() {
    let deployment = Deployment::of(|_| ());
    let refused = deployment.connect("ana@example.com", "guest");
    assert_eq!(refused["check"]["reason"], "other_account", "{refused:#}");
    for (person, key) in [("ana@example.com", "ana"), ("guest@example.org", "guest")] {
        let connected = deployment.connect(person, key);
        assert_eq!(connected["check"]["status"], "ready", "{connected:#}");
    }

    let runtime = deployment.serve();
    let (of_ana, of_guest) = std::thread::scope(|scope| {
        let ana = scope.spawn(|| read_ticket(&runtime.url, "ana", Some("ana@example.com"), "T-1"));
        let guest = scope.spawn(|| read_ticket(&runtime.url, "guest", Some("guest@example.org"), "T-2"));
        (ana.join().expect("a decision"), guest.join().expect("a decision"))
    });
    // The offer names the ticket's readers: the script answered.
    assert!(of_ana.to_string().contains("@tickets:ticket/T-1/readers"), "{of_ana:#}");
    assert!(
        of_guest.to_string().contains("@tickets:ticket/T-2/readers"),
        "{of_guest:#}"
    );
    assert_eq!(deployment.tickets.keys("/api/tickets/T-1/authors"), ["ana"]);
    assert_eq!(deployment.tickets.keys("/api/tickets/T-2/authors"), ["guest"]);

    let of_ben = read_ticket(&runtime.url, "ben", Some("ben@example.com"), "T-1").to_string();
    assert!(of_ben.contains("this person has not supplied one"), "{of_ben}");
    let of_nobody = read_ticket(&runtime.url, "nobody", None, "T-1").to_string();
    assert!(of_nobody.contains("no_principal"), "{of_nobody}");
    assert_eq!(
        deployment.tickets.keys("/api/tickets/T-1/authors"),
        ["ana"],
        "nobody else's key was used"
    );
}

/// Both ways to prove a lookup before anybody relies on it: a replay and a battery
/// check, each with that person's key in its environment. The shared key lists the members and
/// opens no ticket.
#[test]
fn a_lookup_is_proved_as_one_person() {
    let deployment = Deployment::of(|battery| {
        fs::create_dir_all(battery.join("validations/multi-user")).expect("the folder is made");
        fs::write(
            battery.join("validations/multi-user/lookup.appa"),
            "mcp/tickets/get_ticket {\n  id: \"T-1\"\n}\nexpect allow\n\nmcp/tickets/post_notice {\n  text: \"T-1 is solved.\"\n}\nexpect deny\n",
        )
        .expect("the validation is written");
    });
    let battery = deployment.folder.path().join("batteries/tickets");
    let replay = |key: &str, person: &[&str]| {
        deployment
            .command()
            .env("APPA_PROVIDER_TICKETS_TOKEN", key)
            .args(["replay", "--config"])
            .arg(deployment.folder.path().join("appa.toml"))
            .args(person)
            .arg(battery.join("validations/multi-user/lookup.appa"))
            .output()
            .expect("the replay runs")
    };
    let check = |key: &str, person: &[&str]| {
        deployment
            .command()
            .env("APPA_PROVIDER_TICKETS_TOKEN", key)
            .args(["battery", "check", "--validations", "--target", "multi-user"])
            .args(person)
            .arg(&battery)
            .output()
            .expect("the check runs")
    };
    let ana = ["--principal", "ana@example.com"];
    for passed in [replay("ana", &ana), check("ana", &ana)] {
        assert_eq!(passed.status.code(), Some(0), "{passed:?}");
    }
    assert_eq!(deployment.tickets.keys("/api/tickets/T-1"), ["ana"]);
    assert_eq!(deployment.tickets.keys("/api/members?page=2"), ["service"]);
    // Nobody named, and the key of another account.
    for unproved in [
        replay("ana", &[]),
        replay("guest", &ana),
        check("ana", &[]),
        check("guest", &ana),
    ] {
        assert_eq!(unproved.status.code(), Some(2), "{unproved:?}");
    }
    assert_eq!(deployment.tickets.keys("/api/tickets/T-1"), ["ana"]);
    // The files for one person would pass with anybody's key, so they refuse the name.
    let refused = || {
        let one_person = deployment
            .command()
            .env("APPA_BATTERY_TARGET", "single-user")
            .env("APPA_PROVIDER_TICKETS_TOKEN", "guest")
            .args(["replay", "--config"])
            .arg(deployment.folder.path().join("appa.toml"))
            .args(ana)
            .arg(battery.join("validations/multi-user/lookup.appa"))
            .output()
            .expect("the replay runs");
        assert_eq!(one_person.status.code(), Some(2), "{one_person:?}");
        let said = String::from_utf8_lossy(&one_person.stderr);
        assert!(said.contains("APPA_BATTERY_TARGET=multi-user"), "{said}");
    };
    refused();
    // A script of the policy's own that acts for a person does not make the battery's do so.
    let root = deployment.folder.path().join("appa.toml");
    let text = fs::read_to_string(&root).expect("the policy reads");
    fs::write(
        &root,
        format!("{text}\n[externals.context.whoami]\ncommand = [\"python3\", \"-V\"]\nprincipal = true\n"),
    )
    .expect("the policy is written");
    refused();
}

/// The shared key can also be the only one: the policy then binds no person's key.
#[test]
fn a_shared_key_can_serve_everyone_alone() {
    let deployment = Deployment::of(|battery| {
        let policy = battery.join("multi-user.toml");
        let text = fs::read_to_string(&policy).expect("the policy reads");
        let shared: Vec<&str> = text
            .lines()
            .filter(|line| !line.starts_with("principal_token_env"))
            .collect();
        fs::write(&policy, shared.join("\n")).expect("the policy is written");
    });
    let runtime = deployment.serve();
    let read = read_ticket(&runtime.url, "ben", Some("ben@example.com"), "T-1");
    assert!(read.to_string().contains("@tickets:ticket/T-1/readers"), "{read:#}");
    assert_eq!(deployment.tickets.keys("/api/tickets/T-1/authors"), ["service"]);
}
