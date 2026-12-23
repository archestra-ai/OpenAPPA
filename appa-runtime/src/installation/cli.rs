//! Marketplace command presentation. These commands read stdin only for the
//! agent-reporting question a first claude-code install asks at a terminal.

use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use appa_package::generation::{ArtifactDigest, Commit, Generation, Platform};
use appa_package::{Battery, BatteryTarget, Namespace, PackageKind, PackageName, Role};
use clap::Args;
use serde::Serialize;

use super::{Acquired, InstallError, Installation, Requirements, Selection, discover, includes, invalid, read_catalog};
use crate::config::edit;
use crate::style::{Mark, Style};

#[derive(Debug, Args)]
pub struct Target {
    /// Deployment config; defaults to the installed local Claude config.
    #[arg(long, env = "APPA_CONFIG")]
    pub config: Option<PathBuf>,
    /// Emit one JSON result or error on stdout. Never prompts.
    #[arg(long)]
    pub json: bool,
}

impl Target {
    fn path(&self) -> PathBuf {
        self.config.clone().unwrap_or_else(crate::init::installed_config_path)
    }
}

#[derive(Debug, Args)]
#[command(
    after_help = "Examples:\n  appa plugin list\n  appa battery list --config ./deployment/appa.toml --json\n\nLists every package in the catalog with its status. The catalog is the one\nretained for the installed version, read offline; before a first install it is\nthis build's own, which a release binary fetches."
)]
pub struct List {
    #[command(flatten)]
    target: Target,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Example:\n  appa bundle --config ./deployment/appa.toml --output ./appa-bundle.tar.gz --json\n\nList custom scripts and data in [bundle].files in your config; manual policy\nincludes are carried automatically. Interpreters, installed packages, credentials\nand container images are separate prerequisites. The archive includes your\nconfiguration: treat it as private."
)]
pub struct Bundle {
    #[command(flatten)]
    target: Target,
    /// New archive path. Refuses to overwrite an existing file.
    #[arg(long)]
    output: PathBuf,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Examples:\n  appa plugin install claude-code\n  appa plugin install kagent --config ./deployment/appa.toml --runtime both\n  appa plugin install claude-code --from ./appa-bundle.tar.gz --sha256 <trusted-sha256>\n\nClaude registration activates and verifies its runtime. Kagent prepares local\nHelm values, Agent snippets and image checks; it does not deploy to a cluster.\nA first claude-code install at a terminal asks one question, about agent\nreporting; --json and --from never ask. An explicit revision moves the whole deployment to that version;\na bundle restores its selection."
)]
pub struct Install {
    /// Host plugin to install. Omitted, the catalog is listed instead.
    #[arg(value_parser = ["claude-code", "kagent", "opencode"])]
    name: Option<String>,
    /// Kagent agent runtimes to prepare; both on first install, otherwise retained.
    #[arg(long, value_enum)]
    runtime: Option<super::kagent_images::KagentRuntime>,
    /// Let the agent report its own blocked calls to the OpenAPPA team through the
    /// `yell` tool. Written into the policy a first install creates; a later install
    /// keeps the config as it is. Without either flag, a terminal is asked.
    /// A bundle brings its own config, so neither applies with --from.
    #[arg(long, conflicts_with_all = ["no_agent_yell", "from"])]
    agent_yell: bool,
    /// Keep agent reporting off in the policy a first install creates, without asking.
    #[arg(long, conflicts_with = "from")]
    no_agent_yell: bool,
    #[command(flatten)]
    target: Target,
    #[command(flatten)]
    source: Source,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Examples:\n  appa battery install github\n  appa battery install github linear sentry\n  appa battery install github --config ./deployment/appa.toml --server work-github\n\nAdds the policy includes in this operation. Does not create an MCP connection,\nenable tools, acquire credentials, or activate optional authority bindings."
)]
pub struct BatteryInstall {
    /// Policy batteries to add to this deployment. Omitted, the catalog is listed instead.
    #[arg(value_parser = package_name)]
    names: Vec<PackageName>,
    #[command(flatten)]
    target: Target,
    #[command(flatten)]
    source: Source,
    /// Existing connection identity for one single-namespace battery; repeat
    /// it to bind the battery to several connections.
    #[arg(long, value_parser = server_name, requires = "names", allow_hyphen_values = true)]
    server: Vec<String>,
}

#[derive(Debug, Args)]
pub struct BatteryRemove {
    /// Selected battery whose unchanged installer-owned entries are removed.
    #[arg(value_parser = package_name)]
    name: PackageName,
    #[command(flatten)]
    target: Target,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Examples:\n  appa plugin remove claude-code\n  appa plugin remove claude-code --config ./deployment/appa.toml --json\n  appa plugin remove claude-code --purge\n\nUnregisters only matching APPA-owned Claude support. Preserves policy, batteries,\nretained artifacts, trajectory data, and the running runtime. Never prompts.\n--purge goes on to stop the runtime and delete the data and config directories\nof the default deployment: the deployed binary, database, logs, retained\nversions, policy, and install state. appa itself stays on PATH."
)]
pub struct PluginRemove {
    /// Host plugin whose installer-owned registration is removed.
    #[arg(value_parser = ["claude-code", "kagent", "opencode"])]
    name: String,
    /// Also stop the runtime and delete the default deployment's data and config directories.
    #[arg(long)]
    purge: bool,
    #[command(flatten)]
    target: Target,
}

pub fn remove_plugin(mut args: PluginRemove) -> ExitCode {
    begin(&args.target);
    if args.purge {
        return purge_plugin(args);
    }
    let result = (|| {
        let path = plugin_path(&args.target, &args.name)?;
        if args.name == "opencode" {
            args.target.config = Some(path.clone());
        }
        match Installation::inspect(&path) {
            Ok(None) => {
                return Ok((None, serde_json::json!({"plugin":args.name,"state":"unchanged"})));
            }
            Ok(Some(current)) if !current.plugins.contains(&args.name) => {
                return Ok((
                    Some(Version::of(current.generation())),
                    serde_json::json!({"plugin":args.name,"state":"unchanged"}),
                ));
            }
            Ok(Some(_)) | Err(InstallError::Recovery { .. }) => {}
            Err(error) => return Err(error),
        }
        let installation = Installation::open(&path)?;
        let recovering = super::optional_bytes(&installation.state.join("transaction.json"))?.is_some();
        installation.recover_config()?;
        let state = if recovering { "recovered" } else { "unchanged" };
        let Some(mut selection) = installation.selection()? else {
            return Ok((None, serde_json::json!({"plugin":args.name,"state":state})));
        };
        if !selection.plugins.contains(&args.name) {
            return Ok((
                Some(Version::of(selection.generation())),
                serde_json::json!({"plugin":args.name,"state":state}),
            ));
        }
        let before = super::required_bytes(installation.config_path())?;
        selection.deselect(PackageKind::Plugin, &PackageName::parse(&args.name).map_err(invalid)?);
        step(
            Mark::Doing,
            &format!("verifying ownership and removing {} support", args.name),
        );
        installation.commit_installation(Some(&before), &before, &selection)?;
        Ok((
            Some(Version::of(selection.generation())),
            serde_json::json!({"plugin":args.name,"state":"removed","runtime":"kept"}),
        ))
    })();
    finish(&args.target, "plugin.remove".into(), result)
}

/// `--purge` reads none of the installation state: a state the installer cannot
/// open is the state a purge exists for.
fn purge_plugin(args: PluginRemove) -> ExitCode {
    begin(&args.target);
    let result = (|| {
        if args.name != "claude-code" {
            return Err(InstallError::Invalid("--purge applies to claude-code".into()));
        }
        if args.target.config.is_some() {
            return Err(InstallError::Invalid(
                "--purge removes the default deployment only; drop --config and unset APPA_CONFIG".into(),
            ));
        }
        step(
            Mark::Doing,
            "removing claude-code support, stopping the runtime, deleting the deployment",
        );
        let purge = crate::init::claude_code_purge().map_err(invalid)?;
        let runtime = match purge.runtime {
            crate::init::PurgedRuntime::Nothing => serde_json::json!({"state": "absent"}),
            crate::init::PurgedRuntime::Stopped { pid } => serde_json::json!({"state": "stopped", "pid": pid}),
            crate::init::PurgedRuntime::Left { reason } => serde_json::json!({"state": "left", "reason": reason}),
        };
        Ok((
            None,
            serde_json::json!({"plugin": "claude-code", "state": "purged", "runtime": runtime, "removed": purge.removed}),
        ))
    })();
    finish(&args.target, "plugin.purge".into(), result)
}

/// Opens the installation, finishes an interrupted switch, and validates the
/// config, all under the installation lock: a switch interrupted after its
/// config was written can leave an include that only its recovery stocks,
/// and another install can leave one at any moment before the lock is held.
/// Only a first setup, with no installation state yet, also validates before
/// the lock, so an invalid config creates no state.
fn open_recovered(path: &Path, validate: impl Fn() -> Result<(), InstallError>) -> Result<Installation, InstallError> {
    if !Installation::state_directory(path)?.exists() {
        validate()?;
    }
    let installation = Installation::open(path)?;
    installation.recover_config()?;
    validate()?;
    Ok(installation)
}

/// The config a battery change starts from loads. One that includes a
/// battery the store does not hold as one cannot be changed by a battery
/// command, which loads it first, so the refusal says how to get past it:
/// dropping the include by hand is the removal itself when `removing` names
/// that battery, and otherwise is followed by installing it again, so its
/// policy comes back.
fn load_for_battery_change(path: &Path, removing: Option<&PackageName>) -> Result<(), InstallError> {
    let error = match crate::config::Config::load_local(path, &[]) {
        Ok(_) => return Ok(()),
        Err(error) => error,
    };
    let missing = match &error {
        crate::config::ConfigError::Unreadable { path: file, source }
            if source.kind() == std::io::ErrorKind::NotFound =>
        {
            let root = std::path::absolute(path)
                .ok()
                .and_then(|absolute| std::fs::canonicalize(absolute.parent()?).ok());
            root.and_then(|root| Path::new(file).strip_prefix(root).ok().map(Path::to_path_buf))
                .and_then(|relative| crate::batteries::name_from_include(&relative))
        }
        _ => None,
    };
    let Some(name) = missing else {
        return Err(invalid(error));
    };
    let next = match removing.is_some_and(|removed| removed.as_str() == name) {
        true => "which drops its policy, then rerun to finish removing it".to_owned(),
        false => format!("run `appa battery install {name}` to install it again with its policy, then rerun"),
    };
    Err(InstallError::Invalid(format!(
        "{error}: the store holds no battery {name} as a real directory with a real appa.toml; \
         remove batteries/{name}/appa.toml from `include` by hand, {next}"
    )))
}

fn package_name(value: &str) -> Result<PackageName, String> {
    PackageName::parse(value).map_err(|error| error.to_string())
}
fn server_name(value: &str) -> Result<String, String> {
    appa_package::Namespace::parse(value).map_err(|error| error.to_string())?;
    Ok(value.to_owned())
}

pub fn install_battery(mut args: BatteryInstall) -> ExitCode {
    begin(&args.target);
    if args.names.is_empty() {
        return orient(PackageKind::Battery, &args.target);
    }
    // A battery named twice is one battery: the include is one line either way.
    let mut seen = std::collections::BTreeSet::new();
    args.names.retain(|name| seen.insert(name.clone()));
    let result = (|| {
        let battery_target = crate::config::battery_target()?;
        if !args.server.is_empty() && args.names.len() != 1 {
            return Err(InstallError::Invalid(
                "--server binds one battery's namespace; install that battery on its own".into(),
            ));
        }
        let mut bound = std::collections::BTreeSet::new();
        if let Some(repeated) = args.server.iter().find(|server| !bound.insert(server.as_str())) {
            return Err(InstallError::Invalid(format!("--server {repeated} is given twice")));
        }
        let path = args.target.path();
        if !path.exists() {
            return Err(InstallError::Invalid(format!(
                "no deployment at {}; run: appa plugin install claude-code",
                path.display()
            )));
        }
        let installation = open_recovered(&path, || load_for_battery_change(&path, None))?;
        let before = super::required_bytes(installation.config_path())?;
        let current = installation.selection()?.ok_or_else(|| {
            InstallError::Invalid(format!(
                "{} was set up without the marketplace, so no version is installed; run: appa plugin install claude-code",
                path.display()
            ))
        })?;
        let acquired = args
            .source
            .acquire(&installation, Some(&current), current.requirements())?;
        let catalog = read_catalog(acquired.marketplace())?;
        let mut batteries = Vec::new();
        for name in &args.names {
            batteries.push(super::battery_package_in(acquired.marketplace(), &catalog, name.as_str())?.1);
        }
        installation.retain(&acquired)?;
        let (mut selection, text) = match acquired.imported() {
            Some(imported) => {
                if let Some(name) = args
                    .names
                    .iter()
                    .find(|name| !imported.selection().batteries.contains(name.as_str()))
                {
                    return Err(InstallError::Invalid(format!(
                        "bundle does not select the requested battery {name}"
                    )));
                }
                imported.configuration(&installation)?
            }
            None => (current, String::from_utf8(before.clone()).map_err(invalid)?),
        };
        selection.set_generation(acquired.generation().clone());
        let order = plugin_battery_order(acquired.marketplace(), &catalog, &selection)?;
        let mut text = text;
        for name in &args.names {
            selection.select(PackageKind::Battery, name);
            text = includes::add_battery(&text, name, &order)?;
        }
        if let [server] = args.server.as_slice()
            && batteries[0].namespaces.len() == 1
            && batteries[0].namespaces[0].as_str() == server
        {
            return Err(InstallError::Invalid(format!(
                "{server} is the namespace this battery already names; no --server binding is needed"
            )));
        }
        if !args.server.is_empty() {
            let battery = &batteries[0];
            if battery.namespaces.len() != 1 {
                return Err(InstallError::Invalid(
                    "this battery has multiple namespaces; configure aliases.mcp explicitly in the deployment config"
                        .into(),
                ));
            }
            text = edit::bind_servers(&text, battery.namespaces[0].as_str(), &args.server)?;
        }
        step(Mark::Doing, "validating and activating the selected policy");
        installation.commit_installation(Some(&before), text.as_bytes(), &selection)?;
        let prepared = prepared_directory(&installation)?;
        let mut result = battery_result(&args.names, "installed", prepared);
        result["setup"] = setup_notices(args.names.iter().zip(&batteries), battery_target, credential_is_set);
        Ok((Some(Version::of(selection.generation())), result))
    })();
    finish(&args.target, "battery.install".into(), result)
}

/// The batteries the selected plugins require, in their manifests' order: the order a
/// battery's include takes among the others they list.
fn plugin_battery_order(
    marketplace: &Path,
    catalog: &appa_package::Marketplace,
    selection: &Selection,
) -> Result<Vec<PackageName>, InstallError> {
    let mut order = Vec::new();
    for entry in catalog
        .packages
        .iter()
        .filter(|entry| entry.kind == PackageKind::Plugin && selection.plugins.contains(entry.name.as_str()))
    {
        let manifest =
            appa_package::Package::read(&marketplace.join(entry.path.as_str()).join(appa_package::MANIFEST_FILE))
                .map_err(invalid)?;
        if let Role::Plugin(plugin) = manifest.role {
            order.extend(plugin.batteries().iter().cloned());
        }
    }
    Ok(order)
}

/// Whether a credential variable holds a value in this command's environment;
/// an empty one counts as unset, as the helpers that read it treat it.
fn credential_is_set(variable: &str) -> bool {
    std::env::var_os(variable).is_some_and(|value| !value.is_empty())
}

/// A blank line before a run's first narration, so its output does not start
/// against the shell prompt. `--json` emits one document and nothing else.
fn begin(target: &Target) {
    if !target.json {
        eprintln!();
    }
}

/// One step of a run, on stderr: stdout carries the receipt and the `--json`
/// result, so a caller can read either without the narration in the way.
fn step(mark: Mark, text: &str) {
    eprintln!("{}", Style::of_stderr().step(mark, text));
}

/// A step that finished, with something the person has to know about it.
fn warn(headline: &str, detail: &str) {
    let style = Style::of_stderr();
    eprintln!("{}\n{}", style.step(Mark::Warned, headline), style.detail(detail));
}

/// What [`crate::init::START_OVER`] says, as the lines to type. The prose
/// stays for the messages that embed it; a run that ends here shows commands.
const START_OVER_COMMANDS: [&str; 2] = [
    "appa plugin remove claude-code --purge",
    "appa plugin install claude-code",
];

/// What a person has to do after a battery is included that the include itself
/// does not: set the credential variables its helpers read, or whatever else its
/// manifest's `setup` steps say. The manifest's `benefit`
/// rides along, so the person knows what the setup buys. `is_set` looks a variable up where this command
/// runs; the runtime may run elsewhere, so the answer is information, never a
/// refusal. Batteries with nothing to say are absent.
fn setup_notices<'a>(
    batteries: impl IntoIterator<Item = (&'a PackageName, &'a Battery)>,
    target: BatteryTarget,
    is_set: impl Fn(&str) -> bool,
) -> serde_json::Value {
    let notices: Vec<serde_json::Value> = batteries
        .into_iter()
        .map(|(name, battery)| {
            (
                name,
                battery,
                battery.credentials_for(target),
                battery.setup_steps(target),
            )
        })
        .filter(|(_, battery, credentials, setup)| {
            !credentials.is_empty() || !setup.is_empty() || !battery.principal_credentials_for(target).is_empty()
        })
        .map(|(name, battery, credentials, setup)| {
            let credentials: Vec<serde_json::Value> = credentials
                .into_iter()
                .map(|variable| {
                    let optional = battery
                        .optional_credentials_for(target)
                        .iter()
                        .any(|name| name == variable);
                    serde_json::json!({"variable": variable, "set": is_set(variable), "optional": optional})
                })
                .collect();
            serde_json::json!({
                "battery": name.as_str(),
                "credentials": credentials,
                "principal_credentials": battery.principal_credentials_for(target),
                "benefit": battery.benefit,
                "setup": setup,
            })
        })
        .collect();
    serde_json::Value::from(notices)
}

/// One headline per battery with something to set up, after the install or
/// suggestion line it belongs to, then its benefit and its numbered steps.
fn render_setup(output: &mut impl Write, style: Style, result: &serde_json::Value) -> io::Result<()> {
    for notice in result["setup"].as_array().into_iter().flatten() {
        let reads: Vec<String> = notice["credentials"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|credential| {
                let variable = credential["variable"].as_str().unwrap_or_default();
                let optional = if credential["optional"] == true {
                    "optional, "
                } else {
                    ""
                };
                match credential["set"] == true {
                    true => format!("{variable} ({optional}set in this shell)"),
                    false => format!("{variable} ({optional}not set in this shell)"),
                }
            })
            .collect();
        let battery = notice["battery"].as_str().unwrap_or_default();
        let headline = match reads.is_empty() {
            false => format!("{battery} reads {}.", reads.join(", ")),
            true => format!("{battery} setup:"),
        };
        writeln!(output, "{}", style.detail(&headline))?;
        if let Some(benefit) = notice["benefit"].as_str() {
            writeln!(output, "{}", style.detail(benefit))?;
        }
        if notice["principal_credentials"]
            .as_array()
            .is_some_and(|variables| !variables.is_empty())
        {
            let each =
                format!("Each person supplies their own token: `appa ui --battery {battery} --principal <address>`.");
            writeln!(output, "{}", style.detail(&each))?;
        }
        let steps = notice["setup"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str);
        for (number, step) in steps.enumerate() {
            writeln!(output, "{}", style.detail(&format!("{}. {step}", number + 1)))?;
        }
    }
    Ok(())
}

pub fn remove_battery(args: BatteryRemove) -> ExitCode {
    let result = (|| {
        let path = args.target.path();
        let installation = open_recovered(&path, || load_for_battery_change(&path, Some(&args.name)))?;
        let before = super::required_bytes(installation.config_path())?;
        let mut selection = installation
            .selection()?
            .ok_or_else(|| InstallError::Invalid("no installed selection for this config".into()))?;
        let text = String::from_utf8(before.clone()).map_err(invalid)?;
        let without = edit::remove_include(&text, &includes::battery_include(&args.name))?;
        // Another spelling of the include is the person's line; it stays,
        // and so does the battery until they take it out.
        if includes::included(&without)?.contains(args.name.as_str()) {
            return Err(InstallError::Invalid(format!(
                "{} is still included by a line this command does not edit; remove that include yourself",
                args.name
            )));
        }
        if without == text && !selection.batteries.contains(args.name.as_str()) {
            return Ok((
                Some(Version::of(selection.generation())),
                serde_json::json!({"batteries": [args.name.as_str()], "state": "unchanged"}),
            ));
        }
        let acquired = Acquired::retained(&installation, &selection, Requirements::Packages)?;
        let (_, battery) = super::battery_package(acquired.marketplace(), args.name.as_str())?;
        let namespaces = battery.namespaces.iter().map(Namespace::as_str).collect::<Vec<_>>();
        let text = edit::unbind_servers(&without, &namespaces)?;
        selection.deselect(PackageKind::Battery, &args.name);
        step(Mark::Doing, "validating and activating the remaining policy");
        installation.commit_installation(Some(&before), text.as_bytes(), &selection)?;
        let prepared = prepared_directory(&installation)?;
        Ok((
            Some(Version::of(selection.generation())),
            battery_result(std::slice::from_ref(&args.name), "removed", prepared),
        ))
    })();
    finish(&args.target, "battery.remove".into(), result)
}

#[derive(Debug, Default, Args)]
struct Source {
    /// Published version tag or full commit. No automatic updates.
    #[arg(long, conflicts_with = "from", value_parser = revision)]
    revision: Option<String>,
    /// Restore a local deployment bundle with no marketplace network access.
    #[arg(long, requires = "sha256")]
    from: Option<PathBuf>,
    /// Full archive SHA256 obtained through a trusted channel.
    #[arg(long, requires = "from", value_parser = archive_digest)]
    sha256: Option<ArtifactDigest>,
}

impl Source {
    fn acquire(
        &self,
        installation: &Installation,
        current: Option<&Selection>,
        requirements: Requirements,
    ) -> Result<Acquired, InstallError> {
        if let (Some(bundle), Some(digest)) = (&self.from, &self.sha256) {
            step(Mark::Doing, "verifying the offline bundle");
            return Acquired::import(bundle, digest);
        }
        let retained = if let Some(revision) = &self.revision {
            if let Ok(commit) = appa_package::generation::Commit::parse(revision) {
                let descriptor = installation
                    .state
                    .join("generations")
                    .join(commit.as_str())
                    .join(appa_package::generation::DESCRIPTOR_FILE);
                super::optional_bytes(&descriptor)?
                    .map(|bytes| {
                        let generation = appa_package::generation::Generation::parse(&bytes).map_err(invalid)?;
                        if generation.commit() != &commit {
                            return Err(InstallError::Invalid(
                                "the retained version names a different commit".into(),
                            ));
                        }
                        Ok(Selection::empty(
                            generation,
                            Platform::current().ok_or_else(|| InstallError::Invalid("unsupported platform".into()))?,
                        ))
                    })
                    .transpose()?
            } else {
                None
            }
        } else {
            current.cloned()
        };
        // A development build replaces a development generation with itself,
        // so a rebuilt checkout installs what it built. A published selection
        // stays until an explicit revision changes it.
        let retained = retained.filter(|selected| {
            self.revision.is_some()
                || is_published_build()
                || selected.generation().published().is_some()
                || Acquired::is_own_build(selected.generation())
        });
        if let Some(selected) = retained {
            let complete = super::acquisition::required_archives(selected.generation(), requirements)?
                .iter()
                .all(|name| {
                    installation
                        .state
                        .join("artifacts")
                        .join(selected.generation().archives()[name].hex())
                        .exists()
                });
            if complete {
                step(Mark::Doing, "verifying the retained version");
                return Acquired::retained(installation, &selected, requirements);
            }
            step(Mark::Doing, "fetching missing artifacts for the installed version");
            let acquired = match selected.generation().published() {
                Some(published) => Acquired::fetch(Some(published.release()), requirements)?,
                None if Acquired::is_own_build(selected.generation()) => Acquired::build(requirements)?,
                None => {
                    return Err(InstallError::Invalid(
                        "the retained build is incomplete and belongs to another build; reinstall with that build or with a published version (--revision)".into(),
                    ));
                }
            };
            if acquired.generation() != selected.generation() {
                return Err(InstallError::Invalid(
                    "the fetched version differs from the retained descriptor".into(),
                ));
            }
            return Ok(acquired);
        }
        if self.revision.is_some() || is_published_build() {
            step(
                Mark::Doing,
                "resolving the published version and fetching its artifacts",
            );
        }
        Acquired::own(self.revision.as_deref(), requirements)
    }
}

/// Whether the agent may report its own blocked calls through the `yell` tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AgentYell {
    On,
    Off,
}

impl Install {
    /// The answer a first install writes into the policy it creates: the flag when
    /// one is given, the person's when a terminal is there to ask, and none
    /// otherwise, which leaves the shipped default. Never asked under `--json`.
    fn agent_yell(&self, config: &Path) -> Result<Option<AgentYell>, InstallError> {
        if self.agent_yell {
            return Ok(Some(AgentYell::On));
        }
        if self.no_agent_yell {
            return Ok(Some(AgentYell::Off));
        }
        let stdin = io::stdin();
        let stderr = io::stderr();
        if self.target.json || !stdin.is_terminal() || !stderr.is_terminal() {
            return Ok(None);
        }
        ask_agent_yell(Style::of_stderr(), &mut stdin.lock(), &mut stderr.lock())
            .map(Some)
            .map_err(|error| super::io("ask about agent reporting", config, error))
    }
}

/// One question, defaulting to yes on an empty line; end of input, where no one
/// is there to answer, is a no.
///
/// The question leads with what it does, then bounds it. What APPA never sends
/// is the part a person needs first, so it is a sentence of its own rather than
/// a clause at the end of one.
fn ask_agent_yell(style: Style, input: &mut impl BufRead, output: &mut impl Write) -> io::Result<AgentYell> {
    write!(
        output,
        "\n  {}\n{}\n\n  [Y/n] ",
        style.heading("Report blocked calls to the OpenAPPA team?"),
        style.detail(
            "Sends what APPA decided and why. Never your prompts, your arguments, \
             or the tool results. Change it later under [reporting], or send one \
             yourself with `appa yell`."
        ),
    )?;
    output.flush()?;
    let mut answer = String::new();
    if input.read_line(&mut answer)? == 0 {
        return Ok(AgentYell::Off);
    }
    Ok(match answer.trim().to_ascii_lowercase().as_str() {
        "" | "y" | "yes" => AgentYell::On,
        _ => AgentYell::Off,
    })
}

/// The line the shipped policy carries, and the line a yes replaces it with.
/// Anchored to the start of a line, so prose that quotes the setting is not
/// mistaken for it.
const AGENT_YELL_OFF: &str = "\nagent_yell = false";
const AGENT_YELL_ON: &str = "\nagent_yell = true";

/// None when the policy does not carry the off line exactly once, so a yes
/// would otherwise change nothing without saying so.
fn with_agent_yell_on(policy: &str) -> Option<String> {
    match policy.matches(AGENT_YELL_OFF).count() {
        1 => Some(policy.replacen(AGENT_YELL_OFF, AGENT_YELL_ON, 1)),
        _ => None,
    }
}

fn revision(value: &str) -> Result<String, String> {
    super::acquisition::validate_revision(value).map_err(|error| error.to_string())?;
    Ok(value.to_owned())
}

fn archive_digest(value: &str) -> Result<ArtifactDigest, String> {
    ArtifactDigest::parse(&format!("sha256:{value}")).map_err(|error| error.to_string())
}

pub fn install(mut args: Install) -> ExitCode {
    let Some(name) = args.name.clone() else {
        return orient(PackageKind::Plugin, &args.target);
    };
    begin(&args.target);
    let result = (|| {
        let battery_target = crate::config::battery_target()?;
        if args.runtime.is_some() && name != "kagent" {
            return Err(InstallError::Invalid("--runtime applies only to kagent".into()));
        }
        if (args.agent_yell || args.no_agent_yell) && name != "claude-code" {
            return Err(InstallError::Invalid(
                "--agent-yell and --no-agent-yell apply only to claude-code".into(),
            ));
        }
        let path = plugin_path(&args.target, &name)?;
        if name == "opencode" {
            args.target.config = Some(path.clone());
        }
        let installation = open_recovered(&path, || match path.exists() {
            true => crate::config::Config::load_local(&path, &[]).map(drop).map_err(invalid),
            false => Ok(()),
        })?;
        let before = super::optional_bytes(installation.config_path())?;
        // Asked before the slow acquisition, so the person is not kept waiting to
        // answer, and before any state changes, so a closed terminal changes nothing.
        let agent_yell = if before.is_none() && name == "claude-code" && args.source.from.is_none() {
            args.agent_yell(&path)?
        } else {
            None
        };
        let current = installation.selection()?;
        let platform = Platform::current()
            .ok_or_else(|| InstallError::Invalid("this platform has no published runtime binary".into()))?;
        let native = name == "claude-code"
            || name == "opencode"
            || current.as_ref().is_some_and(|selection| {
                selection.plugins.contains("claude-code") || selection.plugins.contains("opencode")
            });
        let kagent = name == "kagent"
            || current
                .as_ref()
                .is_some_and(|selection| selection.plugins.contains("kagent"));
        let requirements = match (native, kagent) {
            (true, true) => Requirements::Both(platform),
            (true, false) => Requirements::Native(platform),
            (false, true) => Requirements::Kagent,
            (false, false) => unreachable!("parser requires a supported plugin"),
        };
        let acquired = args.source.acquire(&installation, current.as_ref(), requirements)?;
        installation.retain(&acquired)?;
        let package = PackageName::parse(&name).map_err(invalid)?;
        // A bundle restores its own selection and a reinstall keeps the
        // person's battery choices; only the plugin's first install, or one that
        // writes the default policy afresh, brings the batteries its manifest
        // requires and those whose program is on PATH.
        let fresh_config = before.is_none();
        let mut included = Vec::new();
        let catalog = read_catalog(acquired.marketplace())?;
        let entry = catalog
            .packages
            .iter()
            .find(|entry| entry.kind == PackageKind::Plugin && entry.name == package)
            .ok_or_else(|| InstallError::Invalid("plugin is absent from this version".into()))?;
        let root = acquired.marketplace().join(entry.path.as_str());
        let manifest = appa_package::Package::read(&root.join(appa_package::MANIFEST_FILE)).map_err(invalid)?;
        let Role::Plugin(plugin) = manifest.role else {
            return Err(InstallError::Invalid("selected package is not a plugin".into()));
        };
        let (mut selection, text) = if let Some(imported) = acquired.imported() {
            if !imported.selection().plugins.contains(&name) {
                return Err(InstallError::Invalid(
                    "the bundle does not select the requested plugin".into(),
                ));
            }
            imported.configuration(&installation)?
        } else {
            let first_install = !current
                .as_ref()
                .is_some_and(|selection| selection.plugins.contains(&name));
            if first_install || fresh_config {
                included = plugin.batteries().to_vec();
                let available = discover::batteries(acquired.marketplace(), &catalog, plugin.host())?;
                let search = std::env::var_os("PATH").unwrap_or_default();
                for battery in discover::detected(plugin.host(), &available, &search) {
                    if !included.contains(&battery) {
                        included.push(battery);
                    }
                }
            }
            let selected = current.unwrap_or_else(|| Selection::empty(acquired.generation().clone(), platform));
            let text = match before.as_deref() {
                Some(bytes) => String::from_utf8(bytes.to_vec()).map_err(invalid)?,
                None => {
                    let text = String::from_utf8(super::required_bytes(&root.join(plugin.default_policy().as_str()))?)
                        .map_err(invalid)?;
                    match (agent_yell, with_agent_yell_on(&text)) {
                        (Some(AgentYell::On), Some(on)) => on,
                        (Some(AgentYell::On), None) if args.agent_yell => {
                            return Err(InstallError::Invalid(
                                "--agent-yell: this version's policy has no single `agent_yell = false` line to turn on; set [reporting] agent_yell in the config after installing".into(),
                            ));
                        }
                        (Some(AgentYell::On), None) => {
                            warn(
                                "agent reporting stays off",
                                "This version's policy carries no single `agent_yell = false` line to turn on. Set [reporting] agent_yell in the config instead.",
                            );
                            text
                        }
                        (Some(AgentYell::Off) | None, _) => text,
                    }
                }
            };
            (selected, text)
        };
        selection.select(PackageKind::Plugin, &package);
        if let Some(runtime) = args.runtime {
            selection.kagent_runtime = Some(runtime);
        }
        selection.set_generation(acquired.generation().clone());
        let mut text = text;
        if !fresh_config {
            included.retain(|battery| !selection.batteries.contains(battery.as_str()));
        }
        for battery in &included {
            selection.select(PackageKind::Battery, battery);
            text = includes::add_battery(&text, battery, plugin.batteries())?;
        }
        step(Mark::Doing, "verifying artifacts and preparing selected plugins");
        installation.commit_installation(before.as_deref(), text.as_bytes(), &selection)?;
        let batteries: Vec<&str> = included.iter().map(PackageName::as_str).collect();
        let (included_now, bindings) = includes::batteries(&text)?;
        // An existing config is the person's and is not edited; one without the
        // host's own battery gates nothing a Claude session does, so the gap is named.
        let warning = (name == "claude-code" && !included_now.contains("claude-code")).then(|| {
            format!(
                "{} does not include the claude-code battery: add \"{}\" to its include list, or {}",
                installation.config_path().display(),
                includes::battery_include(&PackageName::parse("claude-code").expect("a package name")),
                crate::init::START_OVER
            )
        });
        if let Some(warning) = &warning {
            warn("this config gates nothing a Claude session does", warning);
        }
        // The servers the host has connected here, and the batteries of this
        // version that would cover them: suggested, never included unasked.
        let servers = std::env::current_dir()
            .map(|cwd| discover::servers(plugin.host(), &cwd))
            .unwrap_or_default();
        // The install is committed; a suggestion that cannot be computed is
        // named, never a failure of the install.
        let available = match servers.is_empty() {
            true => Vec::new(),
            false => discover::batteries(acquired.marketplace(), &catalog, plugin.host()).unwrap_or_else(|error| {
                warn("battery suggestions were not computed", &error.to_string());
                Vec::new()
            }),
        };
        let mut coverage = coverage_result(
            &servers,
            &available,
            &included_now,
            &bindings,
            args.target.config.as_deref(),
            battery_target,
        );
        let mut result = if name == "kagent" {
            let installed = installation
                .selection()?
                .ok_or_else(|| InstallError::Invalid("installation selection is missing".into()))?;
            let digest = installed
                .kagent_assets
                .ok_or_else(|| InstallError::Invalid("kagent preparation is missing".into()))?;
            serde_json::json!({"plugin":name,"state":"prepared","batteries":batteries,"directory":installation.state.join("kagent").join(digest.hex()),"cluster":"unchanged"})
        } else {
            serde_json::json!({"plugin": name, "state": "registered", "batteries": batteries, "runtime": "verified"})
        };
        for key in ["suggestions", "commands", "setup", "uncovered_servers"] {
            result[key] = coverage[key].take();
        }
        if let Some(warning) = warning {
            result["warning"] = serde_json::Value::from(warning);
        }
        Ok((Some(Version::of(selection.generation())), result))
    })();
    finish(&args.target, "plugin.install".into(), result)
}

/// How `available` covers `servers`, as the install receipt and `appa describe` both report
/// it: the batteries to include, the commands that include them, what each needs set up, and
/// the servers no battery covers.
fn coverage_result(
    servers: &std::collections::BTreeSet<Namespace>,
    available: &[(PackageName, Battery)],
    included: &std::collections::BTreeSet<String>,
    bindings: &crate::config::aliases::NamespaceBindings,
    config: Option<&Path>,
    target: BatteryTarget,
) -> serde_json::Value {
    let coverage = discover::coverage(servers, available, included, bindings);
    // A suggested battery's setup is named beside the command that includes
    // it, so the person knows what it takes before running the command.
    let setup = setup_notices(
        coverage.suggestions.iter().filter_map(|suggestion| {
            let suggested = match suggestion {
                discover::Suggestion::Plain(battery) | discover::Suggestion::Bound { battery, .. } => battery,
            };
            available
                .iter()
                .find(|(name, _)| name == suggested)
                .map(|(name, battery)| (name, battery))
        }),
        target,
        credential_is_set,
    );
    let suggestions: Vec<serde_json::Value> = coverage
        .suggestions
        .iter()
        .map(|suggestion| match suggestion {
            discover::Suggestion::Plain(battery) => serde_json::json!({"battery": battery.as_str()}),
            discover::Suggestion::Bound { battery, server } => {
                serde_json::json!({"battery": battery.as_str(), "server": server.as_str()})
            }
        })
        .collect();
    let uncovered: Vec<&str> = coverage.uncovered.iter().map(Namespace::as_str).collect();
    serde_json::json!({
        "suggestions": suggestions,
        "commands": suggestion_commands(&coverage, config),
        "setup": setup,
        "uncovered_servers": uncovered,
    })
}

/// The batteries of the deployment's installed version that would cover `servers`, printed
/// as an install prints its suggestions. A deployment with no installed version has no
/// catalog to match against, and says so.
pub(crate) fn render_server_coverage(
    output: &mut impl Write,
    style: Style,
    config: &Path,
    servers: &std::collections::BTreeSet<Namespace>,
) -> Result<(), InstallError> {
    let Some(selection) = Installation::inspect(config)? else {
        writeln!(
            output,
            "Battery matches: unavailable (no installed version beside this config)"
        )
        .map_err(|error| super::io("write", Path::new("stdout"), error))?;
        return Ok(());
    };
    let marketplace = Installation::retained_marketplace(config, &selection)?;
    let catalog = read_catalog(&marketplace)?;
    let available = discover::batteries(&marketplace, &catalog, appa_package::Host::ClaudeCode)?;
    let text = super::optional_bytes(config)?
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    let (included, bindings) = includes::batteries(&text)?;
    let result = coverage_result(
        servers,
        &available,
        &included,
        &bindings,
        Some(config),
        crate::config::battery_target()?,
    );
    render_coverage(output, style, &result).map_err(|error| super::io("write", Path::new("stdout"), error))
}

/// Where a person goes next after a Claude Code install: the guide fits the default to what
/// this machine has connected.
/// What to do once the install has registered. The two commands run in two
/// different places — `clappa` in the shell, `/appa-guide` inside the session it
/// starts — so each gets its own line under a sentence that says where it goes,
/// rather than one sentence quoting both. Terminal output is not markdown, so
/// neither is wrapped in backticks.
fn guide_next(style: Style) -> String {
    let sandbox = sandbox_note(style, "SafeBash");
    format!(
        "\n{}\n{}\n\n{}\n{}{sandbox}",
        crate::style::lead("Next, start a protected session:"),
        style.commands(&["clappa".to_owned()]),
        crate::style::lead("Then, inside it, check your MCP servers and tune the defaults:"),
        style.commands(&["/appa-guide".to_owned()]),
    )
}

/// The sandbox runtime `srt` that `tool` runs commands in, made ready now: a line saying it
/// was installed or what is still missing, or nothing when it was already ready.
fn sandbox_note(style: Style, tool: &str) -> String {
    match appa_file_tracker::prepare_sandbox() {
        Ok(None) => String::new(),
        Ok(Some(installed)) => format!(
            "\n\n{}",
            style.detail(&format!(
                "Installed Anthropic's sandbox runtime for {tool} at {}",
                installed.display()
            ))
        ),
        Err(missing) => format!("\n\n{}", style.detail(&missing)),
    }
}

/// A release build carries the tag whose generation the marketplace can fetch.
pub(crate) fn is_published_build() -> bool {
    option_env!("APPA_RELEASE_REF").is_some()
}

fn plugin_path(target: &Target, plugin: &str) -> Result<PathBuf, InstallError> {
    if plugin == "opencode" && target.config.is_none() {
        return super::opencode::config_path();
    }
    if plugin == "kagent" && target.config.is_none() {
        return Err(InstallError::Invalid(
            "kagent requires --config <deployment/appa.toml> (or APPA_CONFIG); no cluster is selected automatically"
                .into(),
        ));
    }
    Ok(target.path())
}

fn prepared_directory(installation: &Installation) -> Result<Option<PathBuf>, InstallError> {
    Ok(installation
        .selection()?
        .and_then(|selection| selection.kagent_assets)
        .map(|digest| installation.state.join("kagent").join(digest.hex())))
}

fn battery_result(names: &[PackageName], state: &str, prepared: Option<PathBuf>) -> serde_json::Value {
    let names: Vec<&str> = names.iter().map(PackageName::as_str).collect();
    let mut result = serde_json::json!({"batteries":names,"state":state});
    if let Some(directory) = prepared {
        result["directory"] = serde_json::json!(directory);
        result["cluster"] = serde_json::json!("unchanged");
    }
    result
}

/// The version a deployment is at, as a person names it: the release tag when
/// one was published, otherwise the commit a build came from.
#[derive(Debug, Clone, Serialize)]
struct Version {
    commit: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    release: Option<String>,
}

impl Version {
    fn of(generation: &Generation) -> Self {
        Self {
            commit: generation.commit().to_string(),
            release: generation.published().map(|published| published.release().to_owned()),
        }
    }

    fn build(commit: &Commit) -> Self {
        Self {
            commit: commit.to_string(),
            release: None,
        }
    }

    fn label(&self) -> String {
        match &self.release {
            Some(release) => format!("version {release}"),
            None => format!("build {}", &self.commit[..self.commit.len().min(12)]),
        }
    }
}

#[derive(Serialize)]
struct Receipt {
    schema_version: u32,
    status: &'static str,
    operation: String,
    deployment: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<Version>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Failure>,
}

#[derive(Serialize)]
struct Failure {
    code: &'static str,
    message: String,
    recovery_required: bool,
}

pub fn list(kind: PackageKind, args: List) -> ExitCode {
    finish(&args.target, format!("{kind}.list"), listing(kind, &args.target))
}

/// Every package of `kind` in the catalog, with whether this deployment selects
/// it. The catalog is the retained one of the selected generation, read
/// offline; a deployment without a selection lists this build's own.
fn listing(kind: PackageKind, target: &Target) -> Result<(Option<Version>, serde_json::Value), InstallError> {
    let path = target.path();
    let selection = Installation::inspect(&path)?;
    let installed = selection
        .as_ref()
        .map(|selection| selection.names(kind).clone())
        .unwrap_or_default();
    // A battery is included by the config's own include list, whoever wrote
    // the line, and stored when the store beside the config holds it.
    let included = match (kind, super::optional_bytes(&path)?) {
        (PackageKind::Battery, Some(bytes)) => includes::included(std::str::from_utf8(&bytes).map_err(invalid)?)?,
        _ => Default::default(),
    };
    let store = crate::batteries::store_dir(&path);
    let deployment = match (&selection, path.exists()) {
        (Some(_), _) => "installed",
        (None, true) => "unmanaged",
        (None, false) => "absent",
    };
    let stage =
        tempfile::tempdir().map_err(|error| super::io("stage catalog", Path::new("temporary directory"), error))?;
    let mut fetched = None;
    let (source, version, marketplace, catalog) = match &selection {
        Some(selection) => {
            let marketplace = Installation::retained_marketplace(&path, selection)?;
            let catalog = read_catalog(&marketplace)?;
            (
                "retained",
                Some(Version::of(selection.generation())),
                marketplace,
                catalog,
            )
        }
        None if is_published_build() => {
            let acquired = fetched.insert(Acquired::fetch(None, Requirements::Packages)?);
            let marketplace = acquired.marketplace().to_path_buf();
            let catalog = read_catalog(&marketplace)?;
            (
                "published",
                Some(Version::of(acquired.generation())),
                marketplace,
                catalog,
            )
        }
        None => match Acquired::build_catalog(stage.path())? {
            (Some(commit), marketplace, catalog) => ("build", Some(Version::build(&commit)), marketplace, catalog),
            (None, marketplace, catalog) => ("checkout", None, marketplace, catalog),
        },
    };
    let packages = catalog
        .packages
        .iter()
        .filter(|entry| entry.kind == kind)
        .map(|entry| {
            let manifest = marketplace.join(entry.path.as_str()).join(appa_package::MANIFEST_FILE);
            let package = appa_package::Package::read(&manifest).map_err(invalid)?;
            Ok(match kind {
                PackageKind::Plugin => serde_json::json!({
                    "name": entry.name.as_str(),
                    "installed": installed.contains(entry.name.as_str()),
                    "description": package.description,
                }),
                PackageKind::Battery => serde_json::json!({
                    "name": entry.name.as_str(),
                    "included": included.contains(entry.name.as_str()),
                    "stored": crate::batteries::battery_in(&store, entry.name.as_str()).is_some(),
                    "description": package.description,
                }),
            })
        })
        .collect::<Result<Vec<_>, InstallError>>()?;
    let mut catalog = serde_json::json!({"source": source});
    if let Some(version) = &version {
        catalog["commit"] = serde_json::Value::from(version.commit.as_str());
    }
    Ok((
        version,
        serde_json::json!({"packages": packages, "deployment": deployment, "catalog": catalog}),
    ))
}

/// An install without a name is a request for orientation, not a mutation: the
/// catalog goes to stderr with the usage line, and the exit is the parser's.
fn orient(kind: PackageKind, target: &Target) -> ExitCode {
    let usage = format!("Usage: appa {kind} install <NAME>");
    if target.json {
        return usage_envelope(&format!(
            "a {kind} name is required. {usage}; list them with: appa {kind} list --json"
        ));
    }
    let stderr = io::stderr();
    let mut stderr = stderr.lock();
    let _ = match listing(kind, target) {
        Ok((_, result)) => render_listing(&mut stderr, kind.as_str(), &result, &target.path()),
        Err(error) => writeln!(stderr, "appa: {error}"),
    };
    let _ = writeln!(stderr, "\n{usage}");
    ExitCode::from(2)
}

/// The commands that include the suggested batteries: every battery without
/// a binding in one `appa battery install`, and one command per binding,
/// since a binding names one battery.
fn suggestion_commands(coverage: &discover::Coverage, config: Option<&Path>) -> Vec<String> {
    let target = config
        .map(|config| format!(" --config {}", shell_word(&config.to_string_lossy())))
        .unwrap_or_default();
    let plain: Vec<&str> = coverage
        .suggestions
        .iter()
        .filter_map(|suggestion| match suggestion {
            discover::Suggestion::Plain(battery) => Some(battery.as_str()),
            discover::Suggestion::Bound { .. } => None,
        })
        .collect();
    let mut commands = Vec::new();
    if !plain.is_empty() {
        commands.push(format!("appa battery install {}{target}", plain.join(" ")));
    }
    for suggestion in &coverage.suggestions {
        if let discover::Suggestion::Bound { battery, server } = suggestion {
            commands.push(format!(
                "appa battery install {battery} --server {}{target}",
                server.as_str()
            ));
        }
    }
    commands
}

/// `text` as one word of a POSIX shell command line: as it is when every
/// character is one a shell passes through, single-quoted otherwise.
fn shell_word(text: &str) -> String {
    let plain = !text.is_empty()
        && !text.starts_with('-')
        && text
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "/._~+:@,-".contains(character));
    match plain {
        true => text.to_owned(),
        false => format!("'{}'", text.replace('\'', "'\\''")),
    }
}

/// The batteries an install found servers for, as the commands that include
/// them, and the servers no battery covers. Nothing when there is nothing to
/// say: a host without discovery, or one whose servers are all covered.
fn render_coverage(output: &mut impl Write, style: Style, result: &serde_json::Value) -> io::Result<()> {
    let commands: Vec<&str> = result["commands"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .collect();
    if !commands.is_empty() {
        writeln!(
            output,
            "\n{}",
            crate::style::lead("These MCP servers have batteries. Include them with:")
        )?;
        let commands: Vec<String> = commands.iter().map(|command| (*command).to_owned()).collect();
        writeln!(output, "{}", style.commands(&commands))?;
        render_setup(output, style, result)?;
    }
    let uncovered: Vec<&str> = result["uncovered_servers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .collect();
    if !uncovered.is_empty() {
        // Singular reads as often as plural here: most installs leave one
        // server uncovered, and "Their tools" about one server is a stumble.
        let belonging = match uncovered.len() {
            1 => "Its",
            _ => "Their",
        };
        writeln!(
            output,
            "\n{}",
            crate::style::lead(&format!(
                "No battery covers {}. {belonging} tools are annotated call by call until /appa-guide writes rules for them.",
                uncovered.join(", ")
            ))
        )?;
    }
    Ok(())
}

/// The batteries a receipt lists, as one field value. A row that is always
/// present, so an install with none says so rather than leaving the reader to
/// notice an absent line.
fn batteries_or_none(result: &serde_json::Value) -> String {
    let names: Vec<&str> = result["batteries"]
        .as_array()
        .map(|batteries| batteries.iter().filter_map(serde_json::Value::as_str).collect())
        .unwrap_or_default();
    match names.is_empty() {
        true => "none".to_owned(),
        false => names.join(", "),
    }
}

fn render_listing(output: &mut impl Write, kind: &str, result: &serde_json::Value, path: &Path) -> io::Result<()> {
    let packages = result["packages"].as_array().map(Vec::as_slice).unwrap_or_default();
    let name = |package: &serde_json::Value| package["name"].as_str().unwrap_or_default().to_owned();
    if packages.is_empty() {
        let source = result["catalog"]["source"].as_str().unwrap_or("selected");
        writeln!(output, "No {kind} packages in the {source} catalog.")?;
    } else {
        let width = packages
            .iter()
            .map(|package| name(package).chars().count())
            .max()
            .unwrap_or(0)
            .max(4);
        writeln!(output, "{:<width$}  {:<12}  DESCRIPTION", "NAME", "STATUS")?;
        for package in packages {
            let status = if package["installed"] == true {
                "● installed "
            } else if package["included"] == true {
                "● included  "
            } else if package["stored"] == false {
                "○ not stored"
            } else {
                "○ available "
            };
            writeln!(
                output,
                "{:<width$}  {status}  {}",
                name(package),
                package["description"].as_str().unwrap_or_default()
            )?;
        }
    }
    match result["deployment"].as_str() {
        Some("absent") => writeln!(
            output,
            "\nNo deployment at {} yet. Run: appa plugin install claude-code",
            path.display()
        ),
        Some("unmanaged") => writeln!(
            output,
            "\n{} was set up without the marketplace, so nothing is tracked here. Run: appa plugin install claude-code",
            path.display()
        ),
        _ => Ok(()),
    }
}

pub fn bundle(args: Bundle) -> ExitCode {
    let result = (|| {
        let path = args.target.path();
        // Opening creates the deployment's directories; a config with nothing
        // installed is refused before that.
        if matches!(Installation::inspect(&path), Ok(None)) {
            return Err(InstallError::Invalid("no installed selection to export".into()));
        }
        let installation = Installation::open(&path)?;
        let digest = installation.export_bundle(&args.output)?;
        let revision = installation
            .selection()?
            .map(|selection| Version::of(selection.generation()));
        Ok((
            revision,
            serde_json::json!({"archive": args.output, "sha256": digest.hex()}),
        ))
    })();
    finish(&args.target, "bundle".into(), result)
}

/// Parser failures happen before deployment resolution; they cannot truthfully
/// name a selected deployment or generation yet.
pub fn usage_error(error: &clap::Error) -> ExitCode {
    usage_envelope(&error.to_string())
}

fn usage_envelope(message: &str) -> ExitCode {
    let document = serde_json::json!({"schema_version": 1, "status": "error", "operation": "parse",
        "error": {"code": "usage", "message": message, "recovery_required": false}});
    let mut output = io::stdout().lock();
    match serde_json::to_writer(&mut output, &document)
        .map_err(io::Error::other)
        .and_then(|()| writeln!(output))
        .and_then(|()| output.flush())
    {
        Ok(()) => ExitCode::from(2),
        Err(_) => ExitCode::FAILURE,
    }
}

fn finish(
    target: &Target,
    operation: String,
    result: Result<(Option<Version>, serde_json::Value), InstallError>,
) -> ExitCode {
    let (receipt, code) = match result {
        Ok((version, result)) => (
            Receipt {
                schema_version: 1,
                status: "ok",
                operation,
                deployment: target.path(),
                version,
                result: Some(result),
                error: None,
            },
            0,
        ),
        Err(error) => {
            let (code, recovery) = match &error {
                InstallError::Recovery { .. } => ("recovery_required", true),
                InstallError::Busy(_) => ("busy", false),
                InstallError::Changed(_) => ("concurrent_edit", false),
                InstallError::Invalid(_) => ("invalid_input", false),
                InstallError::Io { .. } => ("io", false),
                InstallError::State { .. } => ("unreadable_state", false),
            };
            (
                Receipt {
                    schema_version: 1,
                    status: "error",
                    operation,
                    deployment: target.path(),
                    version: None,
                    result: None,
                    error: Some(Failure {
                        code,
                        message: error.to_string(),
                        recovery_required: recovery,
                    }),
                },
                if recovery { 3 } else { 1 },
            )
        }
    };
    let output = io::stdout();
    let mut output = output.lock();
    let written = if target.json {
        serde_json::to_writer(&mut output, &receipt)
            .map_err(io::Error::other)
            .and_then(|()| writeln!(output))
    } else if let Some(error) = &receipt.error {
        // The failed step, then why, then what to type. The message keeps the
        // words it had: `installation::native` builds part of it from the
        // activation child's own stderr, and only its presentation is ours.
        let style = Style::of_stderr();
        let mut stderr = io::stderr().lock();
        let what = receipt.operation.replace('.', " ");
        writeln!(stderr, "{}", style.step(Mark::Failed, &what))
            .and_then(|()| writeln!(stderr, "{}", style.detail(&error.message)))
            .and_then(|()| {
                if error.recovery_required {
                    writeln!(
                        stderr,
                        "\n{}\n{}",
                        style.detail("To start over:"),
                        style.commands(&START_OVER_COMMANDS.map(str::to_owned)),
                    )
                } else {
                    Ok(())
                }
            })
    } else if let Some(kind) = receipt.operation.strip_suffix(".list") {
        let result = receipt
            .result
            .as_ref()
            .expect("a successful listing carries its result");
        render_listing(&mut output, kind, result, &receipt.deployment)
    } else if let Some(plugin) = receipt
        .result
        .as_ref()
        .and_then(|result| result.get("plugin"))
        .and_then(serde_json::Value::as_str)
    {
        if receipt.operation == "plugin.purge" {
            let result = receipt.result.as_ref().expect("plugin result is present");
            (|| {
                let runtime = &result["runtime"];
                match runtime["state"].as_str().unwrap_or_default() {
                    "stopped" => writeln!(output, "Stopped the runtime (pid {}).", runtime["pid"])?,
                    "left" => writeln!(
                        output,
                        "Left the process at the runtime endpoint: {}.",
                        runtime["reason"].as_str().unwrap_or_default()
                    )?,
                    _ => writeln!(output, "No runtime was running.")?,
                }
                for path in result["removed"].as_array().into_iter().flatten() {
                    writeln!(output, "Removed {}.", path.as_str().unwrap_or_default())?;
                }
                writeln!(
                    output,
                    "Plugin {plugin}: purged; appa stays on PATH. To install again: appa plugin install claude-code."
                )
            })()
        } else if receipt.operation == "plugin.remove" {
            let result = receipt.result.as_ref().expect("plugin result is present");
            writeln!(
                output,
                "Plugin {plugin}: {} for {}; configuration and data preserved{}.",
                result["state"].as_str().unwrap_or_default(),
                receipt.deployment.display(),
                if result["runtime"] == "kept" {
                    ", and the runtime keeps running"
                } else {
                    ""
                }
            )
        } else if plugin == "kagent" {
            let result = receipt.result.as_ref().expect("plugin result is present");
            let style = Style::of_stdout();
            writeln!(
                output,
                "Prepared kagent for {} at {}. No cluster changes. Read KAGENT.md and CONFIGURATION.txt there before deploying.",
                receipt.deployment.display(),
                result["directory"].as_str().unwrap_or_default()
            )
            .and_then(|()| render_coverage(&mut output, style, result))
        } else {
            let result = receipt.result.as_ref().expect("plugin result is present");
            let style = Style::of_stdout();
            let version = receipt
                .version
                .as_ref()
                .map(Version::label)
                .unwrap_or_else(|| "unknown version".to_owned());
            writeln!(
                output,
                "\n{}\n\n{}\n{}\n{}",
                style.step(Mark::Done, &style.heading(&format!("Installed {plugin} {version}"))),
                style.field("Deployment", 11, &receipt.deployment.display().to_string()),
                style.field("Runtime", 11, "verified"),
                style.field("Batteries", 11, &batteries_or_none(result)),
            )
            .and_then(|()| render_coverage(&mut output, style, result))
            // The mark, then what to do next: the install is done being
            // reported, so this is the one moment it is not in the way.
            .and_then(|()| writeln!(output, "\n{}", crate::mascot::happy(style)))
            .and_then(|()| match plugin {
                "opencode" => writeln!(
                    output,
                    "Run `appa opencode setup --config {}` from the project to configure, then start a fresh OpenCode session.{}\n",
                    shell_word(&receipt.deployment.display().to_string()),
                    sandbox_note(style, "appa_safebash"),
                ),
                _ => writeln!(output, "{}\n", guide_next(style)),
            })
        }
    } else if let Some(batteries) = receipt.result.as_ref().and_then(|result| result.get("batteries")) {
        (|| {
            let result = receipt.result.as_ref().expect("battery results are present");
            let names: Vec<&str> = batteries
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(serde_json::Value::as_str)
                .collect();
            writeln!(
                output,
                "{} {}: {} for {}.",
                if names.len() == 1 { "Battery" } else { "Batteries" },
                names.join(", "),
                result["state"].as_str().unwrap_or_default(),
                receipt.deployment.display()
            )?;
            render_setup(&mut output, Style::of_stdout(), result)?;
            if let Some(directory) = result.get("directory").and_then(serde_json::Value::as_str) {
                writeln!(
                    output,
                    "Updated kagent preparation: {directory}. Reapply explicitly; no cluster changes."
                )?;
            }
            Ok(())
        })()
    } else if let Some(archive) = receipt.result.as_ref().and_then(|result| result.get("archive")) {
        let result = receipt.result.as_ref().expect("bundle results are present");
        writeln!(
            output,
            "Bundle: {}\nSHA256: {}\nContains deployment configuration; keep it private.",
            archive.as_str().unwrap_or_default(),
            result["sha256"].as_str().unwrap_or_default()
        )
    } else {
        writeln!(
            output,
            "{}",
            receipt.result.as_ref().expect("successful receipts contain a result")
        )
    };
    if written.and_then(|()| output.flush()).is_err() {
        ExitCode::FAILURE
    } else {
        ExitCode::from(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A receipt with nothing discovered adds no lines; one with suggestions
    /// prints each command on its own line, and uncovered servers are named.
    #[test]
    fn coverage_renders_only_what_was_found() {
        let mut quiet = Vec::new();
        render_coverage(
            &mut quiet,
            Style::Plain,
            &serde_json::json!({"commands": [], "uncovered_servers": []}),
        )
        .unwrap();
        assert!(quiet.is_empty());

        let mut found = Vec::new();
        render_coverage(
            &mut found,
            Style::Plain,
            &serde_json::json!({
                "commands": ["appa battery install github linear", "appa battery install slack --server slack"],
                "uncovered_servers": ["fetch"],
            }),
        )
        .unwrap();
        let text = String::from_utf8(found).unwrap();
        // Each command stands alone on its line, so it can be copied without
        // the prose around it.
        assert!(text.contains("\n      appa battery install github linear\n"));
        assert!(text.contains("\n      appa battery install slack --server slack\n"));
        assert!(text.contains("fetch"));
    }

    /// One uncovered server is spoken of as one, and terminal output carries no
    /// markdown: the guide is named as it is typed.
    #[test]
    fn an_uncovered_server_reads_as_one_and_carries_no_markdown() {
        let render = |servers: serde_json::Value| {
            let mut out = Vec::new();
            render_coverage(
                &mut out,
                Style::Plain,
                &serde_json::json!({"commands": [], "uncovered_servers": servers}),
            )
            .unwrap();
            String::from_utf8(out).unwrap()
        };

        let one = render(serde_json::json!(["fetch"]));
        assert!(one.contains("Its tools"), "{one}");
        assert!(!one.contains('`'), "terminal output is not markdown: {one}");
        assert!(one.contains("/appa-guide"));

        let many = render(serde_json::json!(["fetch", "reopenscad"]));
        assert!(many.contains("Their tools"), "{many}");
    }

    /// A battery whose helpers read a credential, or whose manifest has setup
    /// steps, gets a headline naming each variable and whether it is set where
    /// the command ran, then its benefit and its numbered steps; a battery
    /// with neither gets nothing, whatever its benefit.
    #[test]
    fn setup_notices_name_each_credential_the_benefit_and_the_steps() {
        let battery = |credentials: &[&str], benefit: Option<&str>, setup: &[&str]| Battery {
            base: appa_package::RelativePath::parse("appa.toml").unwrap(),
            targets: appa_package::Targets::Base(appa_package::BatteryTarget::ALL.to_vec()),
            hosts: vec![appa_package::Host::ClaudeCode],
            namespaces: vec![],
            helpers: vec![],
            audiences: vec![],
            credentials: credentials.iter().map(|variable| variable.to_string()).collect(),
            principal_credentials: vec![],
            principal_fallbacks: std::collections::BTreeMap::new(),
            credential_notes: Default::default(),
            benefit: benefit.map(str::to_owned),
            setup: setup.iter().map(|step| step.to_string()).collect(),
            readiness: None,
            detect: vec![],
        };
        let github = PackageName::parse("github").unwrap();
        let linear = PackageName::parse("linear").unwrap();
        let notion = PackageName::parse("notion").unwrap();
        let batteries = [
            (
                &github,
                battery(
                    &["APPA_PROVIDER_GITHUB_TOKEN"],
                    Some("APPA asks GitHub who can see a repository."),
                    &["Run `gh auth login`.", "Or set a token."],
                ),
            ),
            (&linear, battery(&["APPA_PROVIDER_LINEAR_TOKEN"], None, &[])),
            (&notion, battery(&[], Some("Rules for every Notion tool."), &[])),
        ];

        let setup = setup_notices(
            batteries.iter().map(|(name, battery)| (*name, battery)),
            BatteryTarget::SingleUser,
            |variable| variable == "APPA_PROVIDER_LINEAR_TOKEN",
        );
        assert_eq!(
            setup[0]["setup"],
            serde_json::json!(["Run `gh auth login`.", "Or set a token."])
        );
        let mut rendered = Vec::new();
        render_setup(&mut rendered, Style::Plain, &serde_json::json!({"setup": setup})).unwrap();

        // Wrapped under the commands they explain; a battery with neither a
        // credential nor a step contributes nothing.
        let rendered = String::from_utf8(rendered).unwrap();
        assert!(rendered.contains("github reads APPA_PROVIDER_GITHUB_TOKEN (not set in this shell)."));
        assert!(rendered.contains("APPA asks GitHub who can see a repository."));
        assert!(rendered.contains("1. Run `gh auth login`."));
        assert!(rendered.contains("2. Or set a token."));
        assert!(rendered.contains("linear reads APPA_PROVIDER_LINEAR_TOKEN (set in this shell)."));
        assert!(!rendered.contains("otion"));
        assert_eq!(rendered.lines().filter(|line| line.contains("reads")).count(), 2);
    }

    /// A deployment's notice names its own target's steps.
    #[test]
    fn setup_notices_follow_the_deployment_target() {
        let target_policy = |setup: Option<&str>| appa_package::TargetPolicy {
            policy: appa_package::RelativePath::parse("target.toml").unwrap(),
            audiences: vec![],
            credentials: vec![],
            principal_credentials: vec![],
            principal_fallbacks: std::collections::BTreeMap::new(),
            optional_credentials: vec![],
            readiness: None,
            setup: setup.map(|step| vec![step.to_owned()]),
        };
        let battery = Battery {
            base: appa_package::RelativePath::parse("appa.toml").unwrap(),
            targets: appa_package::Targets::Split(appa_package::TargetPolicies {
                single_user: target_policy(None),
                multi_user: target_policy(Some("Install the App.")),
            }),
            hosts: vec![appa_package::Host::ClaudeCode],
            namespaces: vec![],
            helpers: vec![],
            audiences: vec![],
            credentials: vec![],
            principal_credentials: vec![],
            principal_fallbacks: std::collections::BTreeMap::new(),
            credential_notes: Default::default(),
            benefit: None,
            setup: vec!["Make a token.".to_owned()],
            readiness: None,
            detect: vec![],
        };
        let github = PackageName::parse("github").unwrap();
        let steps = |target| setup_notices([(&github, &battery)], target, |_| false)[0]["setup"].clone();

        assert_eq!(steps(BatteryTarget::MultiUser), serde_json::json!(["Install the App."]));
        assert_eq!(steps(BatteryTarget::SingleUser), serde_json::json!(["Make a token."]));
    }

    /// Every battery without a binding goes in one command, so the person
    /// runs one line; each binding is its own, as the command takes one. A
    /// config path a shell would split is quoted.
    #[test]
    fn suggestion_commands_batch_plain_batteries_and_separate_bindings() {
        let plain = |battery: &str| discover::Suggestion::Plain(PackageName::parse(battery).unwrap());
        let coverage = discover::Coverage {
            suggestions: vec![
                plain("github"),
                plain("linear"),
                discover::Suggestion::Bound {
                    battery: PackageName::parse("slack").unwrap(),
                    server: appa_package::Namespace::parse("slack").unwrap(),
                },
            ],
            uncovered: vec![],
        };

        assert_eq!(
            suggestion_commands(&coverage, Some(Path::new("./deployment/appa.toml"))),
            vec![
                "appa battery install github linear --config ./deployment/appa.toml",
                "appa battery install slack --server slack --config ./deployment/appa.toml"
            ]
        );
        assert_eq!(
            suggestion_commands(&coverage, Some(Path::new("/Users/me/my deployment/it's.toml")))[0],
            "appa battery install github linear --config '/Users/me/my deployment/it'\\''s.toml'"
        );
        assert_eq!(shell_word("-deploy/appa.toml"), "'-deploy/appa.toml'");
        assert_eq!(
            suggestion_commands(&discover::Coverage::default(), None),
            Vec::<String>::new()
        );
    }

    /// The answer works by replacing the one line the shipped policy carries, so the
    /// policy has to carry exactly one of it. Two, or none, and a yes cannot be honored.
    #[test]
    fn the_shipped_policy_states_the_reporting_posture_exactly_once() {
        let text = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../marketplace/plugins/claude-code/default.appa.toml"
        ));
        assert_eq!(text.matches(AGENT_YELL_OFF).count(), 1);
        assert_eq!(text.matches(AGENT_YELL_ON).count(), 0);
    }

    #[test]
    fn a_yes_turns_reporting_on_and_changes_only_that_line() {
        let before = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../marketplace/plugins/claude-code/default.appa.toml"
        ));
        let after = with_agent_yell_on(before).expect("the shipped policy carries the line once");
        assert_ne!(after, before);
        assert_eq!(after.replacen(AGENT_YELL_ON, AGENT_YELL_OFF, 1), before);
        let directory = tempfile::tempdir().expect("temporary directory");
        let config = directory.path().join("appa.toml");
        std::fs::write(&config, &after).expect("the answered policy is written");
        crate::config::Config::load(&config).expect("the answered policy still loads");
    }

    #[test]
    fn a_yes_is_not_applied_to_a_policy_without_exactly_one_off_line() {
        let off = AGENT_YELL_OFF.trim_start();
        assert_eq!(with_agent_yell_on("[policy]\nversion = 2\n"), None);
        assert_eq!(with_agent_yell_on(&format!("[a]\n{off}\n[b]\n{off}\n")), None);
    }

    #[test]
    fn an_empty_answer_is_yes_and_end_of_input_is_no() {
        let ask = |answer: &str| {
            ask_agent_yell(Style::Plain, &mut answer.as_bytes(), &mut Vec::new()).expect("the answer reads")
        };
        for accepted in ["\n", "y\n", "yes\n", "Y\n", " yes \n"] {
            assert_eq!(ask(accepted), AgentYell::On, "{accepted:?}");
        }
        for declined in ["", "n\n", "no\n", "what?\n"] {
            assert_eq!(ask(declined), AgentYell::Off, "{declined:?}");
        }
    }
}
