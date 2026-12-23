//! `appa battery check`: whether a battery folder is one a deployment can include.
//!
//! The marketplace checks its own batteries when it renders its catalog. A battery an
//! organization keeps for itself never passes through there, so this command holds one folder
//! to the same rules without a deployment: the package validates, no shipped battery and no
//! battery beside it owns what it claims, and the policy it composes loads for every target it
//! supports, under every host it lists. With `--validations` it also replays the battery's own
//! trace files, once for each target.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use appa_engine::names::MarkName;
use appa_package::reach::{entries, reaches_beyond, strings};
use appa_package::{
    Battery, BatteryTarget, Host, MANIFEST_FILE, Package, PackageName, Role, bundled_batteries, check_ownership,
    validate_package,
};
use appa_runtime_api::CanonicalTool;
use serde::Serialize;

use crate::api::{Remedies, Runtime};
use crate::config::{Config, ConfigError};
use crate::replay::{self, Summary};
use crate::style::{Mark, Style};
use appa_engine::label::ReaderId;

/// The folder of a battery's trace files. A file at its top runs for every target the battery
/// supports; one in a folder named after a target runs for that target alone.
pub const VALIDATIONS_DIR: &str = "validations";

/// The authority the check's own root declares for the marks a battery leaves to its deployment.
const PERSON: &str = "hitl";

#[derive(Debug, clap::Args)]
#[command(
    after_help = "Examples:\n  appa battery check ./batteries/payments-api\n  appa battery check ./batteries/* --validations\n\nReads the folder alone: no deployment is needed or changed. --validations replays\nthe files in the battery's validations/ folder once for each target. The battery's\nscripts then run for real, with the credentials set in this environment; a stand-in\nanswers for people, models and builtins that approve or clean. A script that acts for a\nperson needs --principal."
)]
pub struct Check {
    /// Battery folders, each named after its battery.
    #[arg(required = true)]
    paths: Vec<PathBuf>,
    /// Replay the battery's `validations/` files for each target it supports.
    #[arg(long)]
    validations: bool,
    /// Check this target only.
    #[arg(long, value_parser = parse_target)]
    target: Option<BatteryTarget>,
    /// The address of the person every multi-user validation acts for. This environment then
    /// holds that person's own credentials.
    #[arg(long, value_name = "ADDRESS", value_parser = parse_principal, requires = "validations")]
    principal: Option<ReaderId>,
    /// Emit one JSON result on stdout.
    #[arg(long)]
    json: bool,
}

fn parse_target(value: &str) -> Result<BatteryTarget, String> {
    BatteryTarget::parse(value).ok_or_else(|| "expected single-user or multi-user".to_owned())
}

/// Why a deployment for one person refuses `--principal`.
pub(crate) const PRINCIPAL_NEEDS_MULTI_USER: &str = "--principal names one of many people, and this deployment serves one person. Set APPA_BATTERY_TARGET=multi-user, as the deployment for many people does.";

pub fn parse_principal(value: &str) -> Result<ReaderId, String> {
    appa_engine::audience::session_principal(value).ok_or_else(|| "expected an address, such as a@corp.com".to_owned())
}

/// Why a folder is not a battery a deployment can include.
#[derive(Debug, thiserror::Error)]
enum CheckError {
    #[error("{0}")]
    Package(Box<appa_package::PackageError>),
    #[error("{name} is a plugin, not a battery")]
    Plugin { name: PackageName },
    #[error("the battery is named {name}, so its folder must be `{name}`, not `{folder}`")]
    FolderName { name: PackageName, folder: String },
    #[error("the policy of a battery an organization includes is `appa.toml`, not `{policy}`")]
    PolicyName { policy: String },
    #[error("{0}")]
    BesideOwns(appa_package::OwnershipError),
    #[error(
        "{source}. OpenAPPA ships {shipped}: include that battery, and write what you change about its server in your root policy"
    )]
    ShippedOwns {
        shipped: PackageName,
        #[source]
        source: appa_package::OwnershipError,
    },
    #[error("the {target} policy does not load: {source}")]
    Load {
        target: BatteryTarget,
        #[source]
        source: Box<ConfigError>,
    },
    #[error("the {target} policy does not load under {host}: {reason}")]
    Serve {
        target: BatteryTarget,
        host: Host,
        reason: String,
    },
    #[error("the battery does not support the {target} target")]
    UnsupportedTarget { target: BatteryTarget },
    #[error("cannot read {}: {source}", path.display())]
    Read { path: PathBuf, source: std::io::Error },
    #[error("{0}")]
    Traces(String),
}

impl From<appa_package::PackageError> for CheckError {
    fn from(source: appa_package::PackageError) -> CheckError {
        CheckError::Package(Box::new(source))
    }
}

fn read_error(path: &Path) -> impl FnOnce(std::io::Error) -> CheckError {
    let path = path.to_path_buf();
    move |source| CheckError::Read { path, source }
}

#[derive(Debug, Serialize)]
struct Report {
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    battery: Option<Checked>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// A battery that passed every check of its package and policies.
#[derive(Debug, Serialize)]
struct Checked {
    name: String,
    servers: Vec<String>,
    tools: Vec<String>,
    targets: Vec<CheckedTarget>,
    warnings: Vec<String>,
}

#[derive(Debug, Serialize)]
struct CheckedTarget {
    target: &'static str,
    credentials: Vec<String>,
    /// The credentials each person supplies for themselves.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    principal_credentials: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    validations: Option<Validations>,
}

#[derive(Debug, Serialize)]
struct Validations {
    summary: Summary,
    /// What `appa replay` prints for the files.
    output: String,
}

pub fn run(args: Check) -> ExitCode {
    let shipped = match Shipped::load() {
        Ok(shipped) => shipped,
        Err(error) => {
            eprintln!("appa battery check: {error}");
            return ExitCode::from(2);
        }
    };
    let reports: Vec<Report> = args
        .paths
        .iter()
        .map(|path| {
            let (battery, error) = match check(
                path,
                &shipped,
                args.target,
                args.validations.then_some(Acting(args.principal.as_ref())),
            ) {
                Ok(checked) => (Some(checked), None),
                Err(error) => (None, Some(located(path, error.to_string()))),
            };
            Report {
                path: path.display().to_string(),
                battery,
                error,
            }
        })
        .collect();
    match args.json {
        true => println!("{}", serde_json::json!({ "batteries": reports })),
        false => reports
            .iter()
            .for_each(|report| print!("{}", report.text(Style::of_stdout()))),
    }
    exit_code(&reports)
}

/// 0 when every battery passed, 1 when one is refused or a validation failed, 2 when a
/// validation could not run.
fn exit_code(reports: &[Report]) -> ExitCode {
    let runs = || {
        reports
            .iter()
            .filter_map(|report| report.battery.as_ref())
            .flat_map(|battery| &battery.targets)
            .filter_map(|target| target.validations.as_ref())
    };
    if reports.iter().any(|report| report.error.is_some()) || runs().any(|run| run.summary.failed > 0) {
        return ExitCode::from(1);
    }
    match runs().any(|run| run.summary.cannot_run > 0) {
        true => ExitCode::from(2),
        false => ExitCode::SUCCESS,
    }
}

/// The error with the lines of the battery's files that write what it quotes. The loader reads
/// the composed policy, so a line it counts is in no file the author has.
fn located(dir: &Path, error: String) -> String {
    let quoted = error
        .split(['`', '"'])
        .skip(1)
        .step_by(2)
        .filter(|text| !text.is_empty() && !text.contains('\n'));
    let Ok(entries) = fs::read_dir(dir) else {
        return error;
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "toml"))
        .collect();
    files.sort();
    let lines_with = |text: &str| -> Vec<String> {
        files
            .iter()
            .filter_map(|file| Some((file, fs::read_to_string(file).ok()?)))
            .flat_map(|(file, content)| {
                let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
                content
                    .lines()
                    .enumerate()
                    .filter(|(_, line)| !line.trim_start().starts_with('#') && names(line, text))
                    .map(|(index, _)| format!("{name}:{}", index + 1))
                    .collect::<Vec<_>>()
            })
            .collect()
    };
    // The rarest text the error quotes is the one that tells a place apart.
    let places = quoted
        .map(lines_with)
        .filter(|lines| !lines.is_empty())
        .min_by_key(Vec::len)
        .filter(|lines| lines.len() <= MOST_PLACES);
    match places {
        Some(places) => format!("{}\nsee {}", error.trim_end(), places.join(", ")),
        None => error,
    }
}

/// More places than this name none.
const MOST_PLACES: usize = 4;

/// Whether `line` holds `text` as a whole word.
fn names(line: &str, text: &str) -> bool {
    let is_word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-');
    line.match_indices(text).any(|(at, _)| {
        !line[..at].chars().next_back().is_some_and(is_word)
            && !line[at + text.len()..].chars().next().is_some_and(is_word)
    })
}

impl Report {
    fn text(&self, style: Style) -> String {
        let mut text = String::new();
        let mut line = |line: String| {
            text.push_str(&line);
            text.push('\n');
        };
        let battery = match (&self.battery, &self.error) {
            (Some(battery), _) => battery,
            (None, error) => {
                line(style.step(Mark::Failed, &self.path));
                for error in error.iter().flat_map(|error| error.lines()) {
                    line(format!("    {error}"));
                }
                return text;
            }
        };
        let failed = |target: &CheckedTarget| {
            target
                .validations
                .as_ref()
                .is_some_and(|run| run.summary.failed > 0 || run.summary.cannot_run > 0)
        };
        let mark = match battery.targets.iter().any(failed) {
            true => Mark::Failed,
            false => Mark::Done,
        };
        line(style.step(mark, &self.path));
        line(format!("    servers: {}", list_or_none(&battery.servers)));
        line(format!("    tools: {}", battery.tools.len()));
        for target in &battery.targets {
            line(format!(
                "    {}: credentials: {}",
                target.target,
                list_or_none(&target.credentials)
            ));
            if !target.principal_credentials.is_empty() {
                line(format!(
                    "    {}: each person's own credentials: {}",
                    target.target,
                    list_or_none(&target.principal_credentials)
                ));
            }
            for output in target.validations.iter().flat_map(|run| run.output.lines()) {
                line(format!("        {output}"));
            }
        }
        for warning in &battery.warnings {
            line(style.step(Mark::Warned, warning));
        }
        text
    }
}

fn list_or_none(items: &[String]) -> String {
    match items.is_empty() {
        true => "none".to_owned(),
        false => items.join(", "),
    }
}

/// The batteries this build ships, as packages their own validation read.
struct Shipped {
    packages: Vec<Package>,
}

impl Shipped {
    fn load() -> Result<Shipped, CheckError> {
        let scratch = tempfile::tempdir().map_err(read_error(&std::env::temp_dir()))?;
        let mut packages = Vec::new();
        for battery in bundled_batteries() {
            let root = scratch.path().join(battery.name);
            for file in battery.files {
                let path = root.join(file.path);
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent).map_err(read_error(parent))?;
                }
                fs::write(&path, file.text).map_err(read_error(&path))?;
            }
            packages.push(validate_package(&root)?);
        }
        Ok(Shipped { packages })
    }

    /// The shipped batteries other than `dir` itself, which may be the source of one.
    fn others<'a>(&'a self, dir: &'a Path) -> impl Iterator<Item = &'a Package> {
        self.packages.iter().filter(move |package| {
            let source = bundled_batteries()
                .iter()
                .find(|battery| battery.name == package.name.as_str());
            !source.is_some_and(|battery| {
                battery
                    .files
                    .iter()
                    .all(|file| fs::read_to_string(dir.join(file.path)).is_ok_and(|text| text == file.text))
            })
        })
    }
}

/// For whom the validations of a multi-user target act.
#[derive(Clone, Copy)]
struct Acting<'a>(Option<&'a ReaderId>);

fn check(
    path: &Path,
    shipped: &Shipped,
    only: Option<BatteryTarget>,
    validations: Option<Acting<'_>>,
) -> Result<Checked, CheckError> {
    let package = validate_package(path)?;
    let Role::Battery(battery) = &package.role else {
        return Err(CheckError::Plugin { name: package.name });
    };
    let dir = fs::canonicalize(path).map_err(read_error(path))?;
    let folder = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if folder != package.name.as_str() {
        return Err(CheckError::FolderName {
            name: package.name.clone(),
            folder,
        });
    }
    if battery.base.as_str() != "appa.toml" {
        return Err(CheckError::PolicyName {
            policy: battery.base.to_string(),
        });
    }
    let beside = dir.parent().map(Path::to_path_buf).unwrap_or_else(|| dir.clone());
    // One pair at a time, so a clash between two other batteries is not reported here.
    for other in shipped.others(&dir) {
        check_ownership(&[other.clone(), package.clone()]).map_err(|source| CheckError::ShippedOwns {
            shipped: other.name.clone(),
            source,
        })?;
    }
    for other in siblings(&beside, &package.name) {
        check_ownership(&[other, package.clone()]).map_err(CheckError::BesideOwns)?;
    }

    let targets: Vec<BatteryTarget> = match only {
        Some(target) if !battery.targets.supports(target) => return Err(CheckError::UnsupportedTarget { target }),
        Some(target) => vec![target],
        None => BatteryTarget::ALL
            .into_iter()
            .filter(|target| battery.targets.supports(*target))
            .collect(),
    };
    let documents = policy_documents(&dir, battery)?;
    let warnings = warnings(&dir, battery, &documents, &tool_names(&documents), &targets);
    let mut checked = Vec::new();
    for target in targets {
        checked.push(CheckedTarget {
            target: target.as_str(),
            credentials: battery.credentials_for(target).into_iter().map(str::to_owned).collect(),
            principal_credentials: battery
                .principal_credentials_for(target)
                .into_iter()
                .map(str::to_owned)
                .collect(),
            validations: check_target(&dir, &beside, &package.name, battery, &documents, target, validations)?,
        });
    }

    let tools = tool_names(&documents);
    Ok(Checked {
        name: package.name.to_string(),
        servers: servers(battery, &tools),
        warnings,
        tools,
        targets: checked,
    })
}

/// The valid batteries in the same folder as this one, which a deployment includes together.
/// One that does not validate is that battery's own report.
fn siblings(beside: &Path, name: &PackageName) -> Vec<Package> {
    let Ok(entries) = fs::read_dir(beside) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.join(MANIFEST_FILE).is_file())
        .collect();
    dirs.sort();
    dirs.iter()
        .filter_map(|dir| validate_package(dir).ok())
        .filter(|package| package.name != *name && matches!(package.role, Role::Battery(_)))
        .collect()
}

/// Every policy the battery can compose, its base first.
fn policy_documents(dir: &Path, battery: &Battery) -> Result<Vec<toml::Table>, CheckError> {
    let targets = battery.targets.policies().into_iter().flat_map(|targets| {
        targets
            .iter()
            .map(|(_, policy)| policy.policy.as_str())
            .collect::<Vec<_>>()
    });
    std::iter::once(battery.base.as_str())
        .chain(targets)
        .map(|policy| {
            let path = dir.join(policy);
            let text = fs::read_to_string(&path).map_err(read_error(&path))?;
            // `validate_package` parsed the same text.
            Ok(toml::from_str(&text).unwrap_or_default())
        })
        .collect()
}

/// The tools the rules name, each once, without its argument pattern.
fn tool_names(documents: &[toml::Table]) -> Vec<String> {
    let names: BTreeSet<String> = documents
        .iter()
        .flat_map(|document| entries(document, "tool"))
        .filter_map(|tool| tool.get("name").and_then(toml::Value::as_str))
        .map(|name| name.split_once('(').map_or(name, |(bare, _)| bare).to_owned())
        .collect();
    names.into_iter().collect()
}

fn is_mcp_tool(name: &str) -> bool {
    CanonicalTool::parse(name).is_ok_and(|tool| tool.as_str().starts_with("mcp/"))
}

/// The namespaces some rule names a tool in. A manifest that lists none defaults to the
/// battery's own name, which a battery without a server does not cover.
fn servers(battery: &Battery, tools: &[String]) -> Vec<String> {
    battery
        .namespaces
        .iter()
        .map(ToString::to_string)
        .filter(|namespace| tools.iter().any(|tool| tool.split('/').nth(1) == Some(namespace)))
        .collect()
}

fn warnings(
    dir: &Path,
    battery: &Battery,
    documents: &[toml::Table],
    tools: &[String],
    targets: &[BatteryTarget],
) -> Vec<String> {
    let mut warnings = Vec::new();
    if !battery.targets.supports(BatteryTarget::MultiUser) {
        warnings.push(
            "it has no multi-user target, so a deployment that serves several people, such as Archestra, refuses it"
                .to_owned(),
        );
    }
    let has_annotator = documents
        .iter()
        .any(|document| entries(document, "annotator").next().is_some());
    if !tools.iter().any(|tool| is_mcp_tool(tool)) && (!tools.is_empty() || !has_annotator) {
        warnings.push(
            "it rules no MCP tool and is not an annotator alone, so a deployment that serves MCP servers only, such as Archestra, refuses it"
                .to_owned(),
        );
    }
    warnings.extend(reaches_beyond(documents));
    let personal = targets
        .iter()
        .find(|target| !battery.principal_credentials_for(**target).is_empty());
    if personal.is_some_and(|target| battery.readiness_command(*target).is_empty()) {
        warnings.push(
            "it reads each person's own credentials and has no readiness check, so `appa ui` cannot tell whose credential a person supplies and refuses to save one"
                .to_owned(),
        );
    }
    let validations = dir.join(VALIDATIONS_DIR);
    if !validations.is_dir() {
        warnings.push(format!(
            "it has no {VALIDATIONS_DIR}/ folder, so nothing checks what its rules decide"
        ));
        return warnings;
    }
    let unproven: Vec<&str> = targets
        .iter()
        .filter(|target| trace_files(&validations, **target).is_empty())
        .map(|target| target.as_str())
        .collect();
    if !unproven.is_empty() {
        warnings.push(format!(
            "no `.appa` file in {VALIDATIONS_DIR}/ runs for {}, so nothing checks what its rules decide there",
            unproven.join(" or ")
        ));
    }
    for stray in stray_entries(battery, &validations) {
        warnings.push(format!(
            "{VALIDATIONS_DIR}/{stray} does not run: only `.appa` files do, in {VALIDATIONS_DIR}/ itself or in the folder of a target that the battery supports"
        ));
    }
    warnings
}

/// What a `validations/` folder holds that no target runs, such as a folder whose name is
/// misspelled. A README explains the files, and a hidden one is not the author's.
fn stray_entries(battery: &Battery, validations: &Path) -> Vec<String> {
    let entries = |dir: &Path| {
        let mut entries: Vec<(PathBuf, String)> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|entry| (entry.path(), entry.file_name().to_string_lossy().into_owned()))
            .filter(|(_, name)| !name.starts_with('.') && !name.starts_with("README"))
            .collect();
        entries.sort();
        entries
    };
    let mut stray = Vec::new();
    for (path, name) in entries(validations) {
        let target = BatteryTarget::parse(&name).filter(|target| path.is_dir() && battery.targets.supports(*target));
        if target.is_some() {
            stray.extend(
                entries(&path)
                    .into_iter()
                    .filter(|(path, _)| !is_trace(path))
                    .map(|(_, inside)| format!("{name}/{inside}")),
            );
        } else if !is_trace(&path) {
            stray.push(name);
        }
    }
    stray
}

fn is_trace(path: &Path) -> bool {
    path.is_file() && path.extension().is_some_and(|extension| extension == "appa")
}

fn check_target(
    dir: &Path,
    beside: &Path,
    name: &PackageName,
    battery: &Battery,
    documents: &[toml::Table],
    target: BatteryTarget,
    validations: Option<Acting<'_>>,
) -> Result<Option<Validations>, CheckError> {
    let scratch = tempfile::tempdir().map_err(read_error(&std::env::temp_dir()))?;
    let root = scratch.path().join("appa.toml");
    fs::write(&root, root_policy(name, documents)).map_err(read_error(&root))?;
    let dirs = [beside.to_path_buf()];
    let refused = |source| CheckError::Load {
        target,
        source: Box::new(source),
    };
    // A lookup that sends member questions to a roster its deployment keeps finds an empty one.
    crate::config::edit::add_missing_rosters_for(&root, &dirs, target).map_err(refused)?;
    for host in &battery.hosts {
        let config = Config::load_without_keys(&root, &dirs, target).map_err(refused)?;
        Runtime::check_hosted(config, None, crate::describe::served(*host)).map_err(|error| CheckError::Serve {
            target,
            host: *host,
            reason: error.to_string(),
        })?;
    }
    let Some(Acting(principal)) = validations else {
        return Ok(None);
    };
    // Only a multi-user deployment names the person a session acts for.
    let principal = principal.filter(|_| target == BatteryTarget::MultiUser);
    let files = trace_files(&dir.join(VALIDATIONS_DIR), target);
    if files.is_empty() {
        return Ok(None);
    }
    let config = Config::load_for_target(&root, &dirs, target).map_err(refused)?;
    let config = match principal {
        Some(principal) => config.with_environment_of(principal.clone()),
        None => config,
    };
    replay_files(dir, config, &files, principal).map(Some)
}

/// A deployment that includes this battery and nothing else. A person approves the marks the
/// battery requires and gives no authority for, as its deployment is expected to arrange.
fn root_policy(name: &PackageName, documents: &[toml::Table]) -> String {
    let permitted: BTreeSet<String> = documents
        .iter()
        .flat_map(|document| entries(document, "authority"))
        .filter_map(|authority| authority.get("permits"))
        .flat_map(|permits| strings(permits.get("attention")))
        .collect();
    let required = documents
        .iter()
        .flat_map(|document| entries(document, "tool"))
        .filter_map(|tool| tool.get("requires"))
        .flat_map(|requires| strings(requires.get("attention")));
    let annotated = documents
        .iter()
        .flat_map(|document| entries(document, "annotator"))
        .flat_map(|annotator| strings(annotator.get("marks")));
    let left: BTreeSet<String> = required
        .chain(annotated)
        // No authority may attend the reserved mark: a call that requires it is always denied.
        .filter(|mark| !permitted.contains(mark) && mark != MarkName::BLOCKED)
        .collect();
    // Nothing calls an annotator that no tool names, so its validations send it every tool.
    let annotators: Vec<&toml::Table> = documents
        .iter()
        .flat_map(|document| entries(document, "annotator"))
        .collect();
    let judges_any_tool = match annotators.as_slice() {
        [annotator] if tool_names(documents).is_empty() => {
            // A placeholder needs an argument that only some tools have.
            let needs_argument = strings(annotator.get("audiences")).any(|audience| audience.contains('$'));
            annotator.get("name").filter(|_| !needs_argument)
        }
        _ => None,
    };
    let mut root = format!(
        "include = [\"batteries/{name}/appa.toml\"]\n\n[policy]\nversion = 2\n\n[externals]\ntimeout_ms = 30000\nmax_body_bytes = 1048576\n"
    );
    let declares_person = documents
        .iter()
        .flat_map(|document| entries(document, "authority"))
        .any(|authority| authority.get("name").and_then(toml::Value::as_str) == Some(PERSON));
    if !left.is_empty() && !declares_person {
        let marks = toml::Value::Array(left.into_iter().map(toml::Value::String).collect());
        root.push_str(&format!(
            "\n[externals.authorities.{PERSON}]\nbuiltin = \"hitl\"\n\n[[policy.authority]]\nname = \"{PERSON}\"\n\n[policy.authority.permits]\nattention = {marks}\n"
        ));
    }
    if let Some(annotator) = judges_any_tool {
        root.push_str(&format!("\n[[policy.tool]]\nname = \"*\"\nannotator = {annotator}\n"));
    }
    root
}

/// The trace files of one target: those every target shares, then its own.
fn trace_files(validations: &Path, target: BatteryTarget) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for dir in [validations.to_path_buf(), validations.join(target.as_str())] {
        let Ok(found) = fs::read_dir(&dir) else {
            continue;
        };
        let mut found: Vec<PathBuf> = found
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| is_trace(path))
            .collect();
        found.sort();
        files.append(&mut found);
    }
    files
}

fn replay_files(
    dir: &Path,
    config: Config,
    files: &[PathBuf],
    principal: Option<&ReaderId>,
) -> Result<Validations, CheckError> {
    let mut traces = Vec::new();
    for file in files {
        let text = fs::read_to_string(file).map_err(read_error(file))?;
        let shown = file.strip_prefix(dir).unwrap_or(file);
        let trace = replay::parse(shown, &text).map_err(|error| CheckError::Traces(error.to_string()))?;
        traces.push(replay::Trace {
            principal: principal.map(|principal| principal.as_str().to_owned()),
            ..trace
        });
    }
    let failed = |error: &dyn std::fmt::Display| CheckError::Traces(format!("the validations cannot run: {error}"));
    let runtime = Runtime::open_in_memory(config.with_do_something(), None, Remedies::Programs)
        .map_err(|error| failed(&error))?;
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| failed(&error))?;
    let reports = executor.block_on(replay::run(&runtime, &traces));
    let mut output = Vec::new();
    let summary = replay::render(&reports, false, &mut output).map_err(|error| failed(&error))?;
    Ok(Validations {
        summary,
        output: String::from_utf8_lossy(&output).into_owned(),
    })
}
