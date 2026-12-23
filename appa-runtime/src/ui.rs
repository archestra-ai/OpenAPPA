//! The token page, served by `appa ui` itself, never by the runtime. It asks for one
//! battery's token and exits once that battery is ready. It works while the runtime is
//! stopped; when a runtime serves this configuration, a save reloads it.
mod readiness;

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::credentials::CredentialStore;
use crate::loopback_http::{Deadline, Endpoint};
use appa_engine::label::ReaderId;

#[derive(clap::Args, Clone)]
pub struct Args {
    #[arg(long, env = "APPA_CONFIG")]
    config: Option<PathBuf>,
    #[arg(skip)]
    batteries_dir: Vec<PathBuf>,
    /// The one battery whose token the page asks for.
    #[arg(long, required = true)]
    battery: Vec<String>,
    /// The address of the person whose own token the page asks for, in a deployment that
    /// serves many people. The battery's check must find that the token is this person's.
    #[arg(long, value_name = "ADDRESS", value_parser = crate::battery_check::parse_principal)]
    principal: Option<ReaderId>,
    #[arg(long, env = "APPA_RUNTIME_URL", default_value_t = crate::runtime_url::deployment_url())]
    runtime_url: String,
    /// Print the browser URL without opening the browser.
    #[arg(long)]
    no_open: bool,
    /// Loopback port for the page; a free port when absent.
    #[arg(long)]
    port: Option<u16>,
}

#[derive(clap::Args)]
pub struct StatusArgs {
    #[arg(long, env = "APPA_CONFIG")]
    config: Option<PathBuf>,
    #[arg(long, env = "APPA_BATTERIES_DIR", value_delimiter = ':')]
    batteries_dir: Vec<PathBuf>,
    #[arg(long, value_delimiter = ',')]
    battery: Vec<String>,
    #[arg(long)]
    json: bool,
    /// Run bounded read-only provider checks for all selected batteries.
    #[arg(long)]
    check: bool,
    /// Report and check the tokens that this person supplied for themselves.
    #[arg(long, value_name = "ADDRESS", value_parser = crate::battery_check::parse_principal)]
    principal: Option<ReaderId>,
}

struct Local {
    config: PathBuf,
    dirs: Vec<PathBuf>,
    selected: BTreeSet<String>,
    store: CredentialStore,
    target: appa_package::BatteryTarget,
    /// The person this page or report is about; none for the deployment's shared tokens.
    principal: Option<ReaderId>,
    runtime_url: String,
    checks: Mutex<BTreeMap<String, readiness::CheckResult>>,
    gate: tokio::sync::Mutex<()>,
}
#[derive(Clone)]
struct BatteryEntry {
    name: String,
    dir: PathBuf,
    package: appa_package::Package,
}
impl BatteryEntry {
    fn battery(&self) -> Option<&appa_package::Battery> {
        match &self.package.role {
            appa_package::Role::Battery(battery) => Some(battery),
            _ => None,
        }
    }
    /// The variables the battery reads for a deployment of `target`.
    fn credentials(&self, target: appa_package::BatteryTarget) -> Vec<&str> {
        self.battery()
            .expect("catalog contains batteries")
            .credentials_for(target)
    }
    /// The CLI logins that stand in for a variable a deployment of `target` reads. A
    /// CLI login is one person's, so a multi-user deployment takes none.
    fn cli_alternatives(&self, target: appa_package::BatteryTarget) -> Vec<&appa_package::CliAlternative> {
        match target {
            appa_package::BatteryTarget::MultiUser => Vec::new(),
            appa_package::BatteryTarget::SingleUser => {
                let bound = self.credentials(target);
                self.battery()
                    .expect("catalog contains batteries")
                    .readiness
                    .iter()
                    .flat_map(|readiness| &readiness.cli_alternatives)
                    .filter(|alt| bound.contains(&alt.credential.as_str()))
                    .collect()
            }
        }
    }
}
impl Local {
    /// The person's own saved tokens, where this is about one person.
    fn personal(&self) -> Result<BTreeMap<String, String>, String> {
        match &self.principal {
            Some(principal) => self.store.values_of(principal),
            None => Ok(BTreeMap::new()),
        }
    }

    fn new(args: &Args) -> Result<Self, String> {
        let config = args.config.clone().unwrap_or_else(crate::init::installed_config_path);
        let config = std::path::absolute(config).map_err(|_| "Cannot resolve configuration path")?;
        // Setup is also usable before a root policy exists.
        let parent = config.parent().ok_or("Configuration has no parent directory")?;
        std::fs::create_dir_all(parent).map_err(|_| "Cannot create configuration directory")?;
        let dirs = if args.batteries_dir.is_empty() {
            crate::batteries::default_search_path(&config)
        } else {
            args.batteries_dir.clone()
        };
        let store = CredentialStore::for_config(&config)?;
        let target = crate::config::battery_target().map_err(|error| error.to_string())?;
        Ok(Self {
            config,
            dirs,
            selected: args.battery.iter().cloned().collect(),
            store,
            target,
            principal: args.principal.clone(),
            runtime_url: args.runtime_url.clone(),
            checks: Mutex::new(BTreeMap::new()),
            gate: tokio::sync::Mutex::new(()),
        })
    }
    fn catalog(&self) -> (Vec<BatteryEntry>, Vec<String>) {
        let catalog = crate::batteries::snapshot(&self.dirs);
        let mut entries = Vec::new();
        let mut errors = Vec::new();
        for battery in catalog.batteries {
            let Some(dir) = self
                .dirs
                .iter()
                .find_map(|root| crate::batteries::battery_in(root, &battery.name))
            else {
                continue;
            };
            // Name the cause and the one command that restores the store.
            let fix = "Run `appa plugin install claude-code` to restore the installed batteries.";
            match appa_package::validate_package(&dir) {
                Ok(package)
                    if package.name.as_str() == battery.name
                        && matches!(&package.role, appa_package::Role::Battery(_)) =>
                {
                    entries.push(BatteryEntry {
                        name: battery.name,
                        dir,
                        package,
                    });
                }
                Ok(_) => errors.push(format!(
                    "{}: the installed manifest does not describe this battery. {fix}",
                    battery.name
                )),
                Err(error) => errors.push(format!(
                    "{}: APPA cannot read the installed battery: {error}. {fix}",
                    battery.name
                )),
            }
        }
        let configured = self.configured();
        for name in &self.selected {
            if !entries.iter().any(|entry| &entry.name == name) {
                errors.push(match configured.contains(name) {
                    true => format!(
                        "{name}: requested battery is not available in this installation, and the configuration includes it. Remove `batteries/{name}/appa.toml` from `include` by hand, then run `appa battery install {name}` to install it again."
                    ),
                    false => format!("{name}: requested battery is not available in this installation"),
                });
            }
        }
        (entries, errors)
    }
    fn configured(&self) -> BTreeSet<String> {
        std::fs::read_to_string(&self.config)
            .ok()
            .and_then(|text| toml::from_str::<toml::Value>(&text).ok())
            .and_then(|doc| doc.get("include").and_then(toml::Value::as_array).cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(toml::Value::as_str)
            .filter_map(|name| crate::batteries::name_from_include(Path::new(name)))
            .collect()
    }
    fn selected(&self, name: &str) -> bool {
        self.selected.contains(name) || self.configured().contains(name)
    }

    async fn runtime(&self) -> Option<Value> {
        let url = self.runtime_url.clone();
        let data = tokio::task::spawn_blocking(move || {
            let endpoint = Endpoint::parse(&url).ok()?;
            let answer =
                crate::loopback_http::get(&endpoint, "/prerequisites", &Deadline::spanning(Duration::from_secs(2)))
                    .ok()?;
            if !answer.is_success() {
                return None;
            }
            serde_json::from_slice::<Value>(&answer.body).ok()
        })
        .await
        .ok()
        .flatten()?;
        let path = data.get("config")?.as_str()?;
        let target = appa_package::BatteryTarget::parse(data.get("target")?.as_str()?)?;
        if !same_config(Path::new(path), &self.config) || target != self.target {
            return None;
        }
        Some(data)
    }

    async fn snapshot(&self) -> Result<Value, String> {
        let (entries, mut errors) = self.catalog();
        let saved = self.store.values()?;
        let personal = self.personal()?;
        let mut principals = self.store.principals()?;
        if let Some(principal) = &self.principal {
            // Who else connected is not this person's to know.
            principals.retain(|connected, _| connected == principal.as_str());
        }
        let configured = self.configured();
        let runtime_info = self.runtime().await;
        let active: BTreeSet<String> = runtime_info
            .as_ref()
            .and_then(|r| r["included"].as_array())
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let batteries: Vec<_> = {
            let checks = self.checks.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            entries.iter().map(|entry| {
            let battery = entry.battery().expect("catalog contains batteries");
            let bound = entry.credentials(self.target);
            let credentials: Vec<_> = bound.iter().map(|&var| {
                let env = std::env::var_os(var);
                if let Some(status) = runtime_info.as_ref().and_then(|r| r["prerequisites"]["credentials"].get(var)) {
                    let mut status = status.clone(); status["variable"] = json!(var);
                    status["saved"] = json!(saved.contains_key(var));
                    return status;
                }
                json!({"variable": var, "source": if env.is_some() { "environment" } else if saved.contains_key(var) { "database" } else { "missing" },
                    "available": env.as_ref().is_some_and(|v| !v.is_empty()) || (env.is_none() && saved.contains_key(var)),
                    "saved": saved.contains_key(var)})
            }).collect();
            // What everyone shares and the battery cannot work without. A person's check runs
            // here and not in the runtime, so it needs these values here.
            let optional = battery.optional_credentials_for(self.target);
            let missing_shared: Vec<_> = bound.iter().zip(&credentials)
                .filter(|(var, status)| !optional.iter().any(|name| name == *var) && match (&self.principal, std::env::var_os(var)) {
                    (None, _) => status["available"] != json!(true),
                    (Some(_), Some(value)) => value.is_empty(),
                    (Some(_), None) => !saved.contains_key(**var),
                })
                .map(|(var, _)| *var).collect();
            let credentials = match &self.principal {
                Some(_) => battery.principal_credentials_for(self.target).into_iter().map(|variable| {
                    let saved = personal.contains_key(variable);
                    json!({"variable": variable, "source": if saved { "database" } else { "missing" }, "available": saved, "saved": saved})
                }).collect(),
                None => credentials,
            };
            let dependencies: Vec<_> = battery.readiness.as_ref().into_iter().flat_map(|r| &r.required_executables)
                .map(|exe| json!({"executable": exe, "installed": runtime_info.as_ref().and_then(|r| r["prerequisites"]["executables"][exe].as_bool()).unwrap_or_else(|| readiness::executable_available(exe))})).collect();
            let alternatives: Vec<_> = entry.cli_alternatives(self.target).into_iter()
                .map(|alt| json!({"executable": alt.executable, "credential": alt.credential,
                    "login_hint": alt.login_hint, "installed": runtime_info.as_ref().and_then(|r| r["prerequisites"]["executables"][&alt.executable].as_bool()).unwrap_or_else(|| readiness::executable_available(&alt.executable))})).collect();
            let credentials: Vec<_> = credentials.into_iter().map(|mut credential| {
                let note = credential["variable"].as_str().and_then(|variable| battery.credential_notes.get(variable));
                credential["note"] = json!(note);
                let variable = credential["variable"].as_str().unwrap_or_default().to_owned();
                let stands_in = battery.principal_fallback_for(self.target, &variable).is_some_and(|shared| {
                    std::env::var_os(shared).is_some_and(|value| !value.is_empty()) || saved.contains_key(shared)
                });
                credential["optional"] =
                    json!(stands_in || battery.optional_credentials_for(self.target).contains(&variable));
                credential
            }).collect();
            json!({"name": entry.name, "description": entry.package.description,
                "benefit": battery.benefit, "setup": battery.setup_steps(self.target),
                "included": active.contains(&entry.name), "configured": configured.contains(&entry.name),
                "selected": configured.contains(&entry.name) || self.selected.contains(&entry.name),
                "credentials": credentials, "missing_shared": missing_shared, "principal_credentials": battery.principal_credentials_for(self.target),
                "connected": connected(battery, self.target, &principals), "dependencies": dependencies, "alternatives": alternatives,
                "check": checks.get(&entry.name), "has_check": battery.readiness.is_some()})
        }).collect()
        };
        for name in &configured {
            // An unreadable installed battery already has its own message.
            let reported = errors.iter().any(|error| error.starts_with(&format!("{name}: ")));
            if !reported && !entries.iter().any(|entry| &entry.name == name) {
                errors.push(format!(
                    "{name}: the configuration includes this battery, but it is not installed. Remove `batteries/{name}/appa.toml` from `include` by hand, then run `appa battery install {name}` to install it again."
                ));
            }
        }
        let principal = self.principal.as_ref().map(ReaderId::as_str);
        Ok(json!({"batteries": batteries, "errors": errors, "runtime": runtime_info, "principal": principal}))
    }

    async fn check(&self, names: &[String]) -> Result<(), String> {
        let (entries, _) = self.catalog();
        if names.iter().any(|name| !entries.iter().any(|e| &e.name == name)) {
            return Err("Unknown battery".into());
        }
        let selected: Vec<_> = entries
            .iter()
            .filter(|entry| {
                if names.is_empty() {
                    self.selected(&entry.name)
                } else {
                    names.contains(&entry.name)
                }
            })
            .collect();
        let results = if let Some(principal) = &self.principal {
            // The runtime's check knows no person. The shared tokens it reads from its own
            // environment are not here, and a check says so itself.
            let personal = self.personal()?;
            let mut results = BTreeMap::new();
            for entry in selected {
                let battery = entry.battery().expect("catalog contains batteries");
                let person = readiness::Person {
                    principal,
                    credentials: &personal,
                };
                let result = readiness::check(&entry.dir, battery, self.target, &self.store, Some(person)).await;
                results.insert(entry.name.clone(), result);
            }
            results
        } else if self.runtime().await.is_some() {
            let names: Vec<_> = selected.iter().map(|e| e.name.clone()).collect();
            let url = self.runtime_url.clone();
            tokio::task::spawn_blocking(move || {
                let endpoint = Endpoint::parse(&url)?;
                let body = serde_json::to_vec(&names).map_err(|_| "Cannot encode checks")?;
                let answer = crate::loopback_http::request(
                    &endpoint,
                    "POST",
                    "/battery-check",
                    &body,
                    &Deadline::spanning(Duration::from_secs(90)),
                )?;
                if !answer.is_success() {
                    return Err("Runtime readiness checks failed".to_string());
                }
                serde_json::from_slice::<BTreeMap<String, readiness::CheckResult>>(&answer.body)
                    .map_err(|_| "Invalid readiness response".to_string())
            })
            .await
            .map_err(|_| "Readiness task failed")??
        } else {
            check_entries(selected.into_iter().cloned().collect(), self.store.clone(), self.target).await
        };
        self.checks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend(results);
        Ok(())
    }
}
/// Everyone who supplied each of the battery's personal tokens.
fn connected<'a>(
    battery: &appa_package::Battery,
    target: appa_package::BatteryTarget,
    principals: &'a BTreeMap<String, Vec<String>>,
) -> Vec<&'a str> {
    let variables = battery.principal_credentials_for(target);
    principals
        .iter()
        .filter(|(_, saved)| {
            !variables.is_empty()
                && variables
                    .iter()
                    .all(|variable| saved.iter().any(|saved| saved == variable))
        })
        .map(|(principal, _)| principal.as_str())
        .collect()
}
async fn check_entries(
    entries: Vec<BatteryEntry>,
    store: CredentialStore,
    target: appa_package::BatteryTarget,
) -> BTreeMap<String, readiness::CheckResult> {
    use futures_util::{StreamExt, stream};
    stream::iter(entries)
        .map(move |entry| {
            let store = store.clone();
            async move {
                let battery = entry.battery().expect("catalog contains batteries");
                let result = readiness::check(&entry.dir, battery, target, &store, None).await;
                (entry.name, result)
            }
        })
        .buffer_unordered(4)
        .collect()
        .await
}
fn runtime_local(config: &Path, dirs: &[PathBuf]) -> Result<Local, String> {
    Local::new(&Args {
        config: Some(config.to_path_buf()),
        batteries_dir: dirs.to_vec(),
        battery: vec![],
        principal: None,
        runtime_url: String::new(),
        no_open: true,
        port: None,
    })
}
/// Inspect the daemon's actual environment, never the browser launcher's approximation.
pub(crate) fn runtime_prerequisites(config: &Path, dirs: &[PathBuf]) -> Result<Value, String> {
    runtime_local(config, dirs)?.prerequisites()
}
impl Local {
    fn prerequisites(&self) -> Result<Value, String> {
        let saved = self.store.values()?;
        let (entries, _) = self.catalog();
        let mut credentials = BTreeMap::new();
        let mut executables = BTreeMap::new();
        for entry in entries {
            let battery = entry.battery().expect("catalog contains batteries");
            for var in entry.credentials(self.target) {
                let env = std::env::var_os(var);
                credentials.insert(var.to_owned(), json!({"source": if env.is_some() { "environment" } else if saved.contains_key(var) { "database" } else { "missing" },
                    "available": env.as_ref().is_some_and(|v| !v.is_empty()) || (env.is_none() && saved.contains_key(var)), "saved": saved.contains_key(var)}));
            }
            for exe in battery
                .readiness
                .iter()
                .flat_map(|check| &check.required_executables)
                .chain(
                    entry
                        .cli_alternatives(self.target)
                        .into_iter()
                        .map(|alt| &alt.executable),
                )
            {
                executables.insert(exe.clone(), readiness::executable_available(exe));
            }
        }
        Ok(json!({"credentials": credentials, "executables": executables}))
    }
}
pub(crate) async fn runtime_check(config: &Path, dirs: &[PathBuf], names: &[String]) -> Result<Value, String> {
    let local = runtime_local(config, dirs)?;
    let (entries, _) = local.catalog();
    if names
        .iter()
        .any(|name| !entries.iter().any(|entry| &entry.name == name))
    {
        return Err("Unknown battery".into());
    }
    let results = check_entries(
        entries
            .into_iter()
            .filter(|entry| names.contains(&entry.name))
            .collect(),
        local.store,
        local.target,
    )
    .await;
    serde_json::to_value(results).map_err(|_| "Cannot encode check results".into())
}

fn same_config(left: &Path, right: &Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(l), Ok(r)) => l == r,
        _ => left == right,
    }
}

#[derive(Clone)]
struct Web {
    local: Arc<Local>,
    authority: String,
    origin: String,
    setup: Arc<Setup>,
}
/// The one battery the page asks a token for, and the signal that ends the command once a
/// save or a check finds it ready.
struct Setup {
    battery: String,
    ready: tokio::sync::Notify,
}
/// How long `appa ui` waits for the battery to become ready.
const SETUP_TIMEOUT: Duration = Duration::from_secs(15 * 60);
enum Ending {
    Ready,
    TimedOut,
    Interrupted,
}
/// Ends the command when the latest check of its battery is ready.
fn settle(web: &Web) {
    let setup = &web.setup;
    let ready = web
        .local
        .checks
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&setup.battery)
        .is_some_and(|check| check.status == readiness::Status::Ready);
    if ready {
        setup.ready.notify_one();
    }
}
type ApiResult = Result<axum::Json<Value>, (StatusCode, &'static str)>;

async fn guard(
    State(web): State<Web>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
    next: Next,
) -> Response {
    let headers = request.headers();
    let host_ok = headers.get(header::HOST).and_then(|h| h.to_str().ok()) == Some(web.authority.as_str());
    let origin_ok = headers
        .get(header::ORIGIN)
        .is_none_or(|h| h.to_str().ok() == Some(web.origin.as_str()));
    let fetch_ok = headers.get("sec-fetch-site").is_none_or(|h| h != "cross-site");
    if !peer.ip().is_loopback() || !host_ok || !origin_ok || !fetch_ok {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response
        .headers_mut()
        .insert("referrer-policy", "no-referrer".parse().unwrap());
    response
        .headers_mut()
        .insert("x-content-type-options", "nosniff".parse().unwrap());
    response.headers_mut().insert("content-security-policy", "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self'; font-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'".parse().unwrap());
    response
}
async fn snapshot(State(web): State<Web>) -> ApiResult {
    web.local
        .snapshot()
        .await
        .map(axum::Json)
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Cannot inspect local setup"))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Changes {
    credentials: BTreeMap<String, Option<String>>,
    #[serde(default)]
    batteries: Vec<String>,
}
async fn save(State(web): State<Web>, axum::Json(changes): axum::Json<Changes>) -> ApiResult {
    let _gate = web.local.gate.lock().await;
    if let Some(principal) = &web.local.principal {
        return save_personal(&web, principal, changes).await;
    }
    let (entries, _) = web.local.catalog();
    let target = web.local.target;
    let allowed: BTreeSet<_> = entries.iter().flat_map(|entry| entry.credentials(target)).collect();
    if changes.credentials.keys().any(|key| !allowed.contains(key.as_str()))
        || changes
            .batteries
            .iter()
            .any(|name| !entries.iter().any(|e| &e.name == name))
    {
        return Err((StatusCode::BAD_REQUEST, "Unknown battery or undeclared credential"));
    }
    web.local
        .store
        .update(&changes.credentials)
        .map_err(|_| (StatusCode::BAD_REQUEST, "Credentials could not be saved"))?;
    // A saved credential can change the readiness of every battery that declares it; other
    // batteries keep their last result.
    let affected: Vec<String> = entries
        .iter()
        .filter(|entry| {
            changes.batteries.contains(&entry.name)
                || entry
                    .credentials(target)
                    .into_iter()
                    .any(|variable| changes.credentials.contains_key(variable))
        })
        .map(|entry| entry.name.clone())
        .collect();
    {
        let mut checks = web
            .local
            .checks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        checks.retain(|name, _| !affected.contains(name));
    }
    web.local
        .check(&affected)
        .await
        .map_err(|_| (StatusCode::BAD_REQUEST, "Cannot check batteries"))?;
    // A running runtime reloads now. A stopped one reads the saved tokens when a new
    // session starts it; its startup refuses if they still do not work.
    let applied = if web.local.runtime().await.is_some() {
        reload_runtime(web.local.runtime_url.clone()).await
    } else {
        Applied::NotRunning
    };
    let mut snapshot = web
        .local
        .snapshot()
        .await
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Saved; cannot refresh setup"))?;
    snapshot["applied"] = json!(match &applied {
        Applied::Reloaded => "reloaded",
        Applied::NotRunning => "not_running",
        Applied::Refused(_) => "refused",
    });
    if let Applied::Refused(error) = applied {
        snapshot["errors"]
            .as_array_mut()
            .expect("errors array")
            .push(json!(format!("Saved. The runtime kept its previous policy: {error}")));
    }
    settle(&web);
    Ok(axum::Json(snapshot))
}
/// Save one person's own tokens for the page's battery, once its check finds that they are
/// that person's. A token that fails the check is never saved, so nobody acts with it.
async fn save_personal(web: &Web, principal: &ReaderId, changes: Changes) -> ApiResult {
    let (entries, _) = web.local.catalog();
    let entry = entries
        .iter()
        .find(|entry| entry.name == web.setup.battery)
        .ok_or((StatusCode::BAD_REQUEST, "Unknown battery"))?;
    let battery = entry.battery().expect("catalog contains batteries");
    let allowed = battery.principal_credentials_for(web.local.target);
    if changes.credentials.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err((StatusCode::BAD_REQUEST, "Undeclared credential"));
    }
    let unreadable = |_| (StatusCode::INTERNAL_SERVER_ERROR, "Cannot read the saved credentials");
    let mut supplied = web.local.personal().map_err(unreadable)?;
    for (variable, value) in &changes.credentials {
        match value {
            Some(value) => supplied.insert(variable.clone(), value.clone()),
            None => supplied.remove(variable),
        };
    }
    let person = readiness::Person {
        principal,
        credentials: &supplied,
    };
    let result = readiness::check(&entry.dir, battery, web.local.target, &web.local.store, Some(person)).await;
    let withdrawn = changes.credentials.values().all(Option::is_none);
    if result.status == readiness::Status::Ready || withdrawn {
        web.local
            .store
            .update_principal(principal, &changes.credentials)
            .map_err(|_| (StatusCode::BAD_REQUEST, "Credentials could not be saved"))?;
    }
    web.local
        .checks
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(entry.name.clone(), result);
    let snapshot = web
        .local
        .snapshot()
        .await
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Cannot inspect local setup"))?;
    settle(web);
    Ok(axum::Json(snapshot))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Check {
    #[serde(default)]
    batteries: Vec<String>,
}
async fn check(State(web): State<Web>, axum::Json(check): axum::Json<Check>) -> ApiResult {
    let _gate = web.local.gate.lock().await;
    web.local
        .check(&check.batteries)
        .await
        .map_err(|_| (StatusCode::BAD_REQUEST, "Unknown battery"))?;
    let snapshot = web
        .local
        .snapshot()
        .await
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Cannot inspect local setup"))?;
    settle(&web);
    Ok(axum::Json(snapshot))
}
pub fn run(args: Args) -> ExitCode {
    match launch(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("appa ui: {error}");
            ExitCode::FAILURE
        }
    }
}
fn launch(args: Args) -> Result<(), String> {
    let [name] = args.battery.as_slice() else {
        return Err("--battery takes exactly one battery".into());
    };
    let local = Arc::new(Local::new(&args)?);
    // No token makes a battery that is not installed ready: refuse instead of waiting.
    let (entries, errors) = local.catalog();
    if !entries.iter().any(|entry| &entry.name == name) {
        let prefix = format!("{name}: ");
        return Err(errors
            .into_iter()
            .filter(|error| error.starts_with(&prefix))
            .collect::<Vec<_>>()
            .join("\n"));
    }
    let personal = entries
        .iter()
        .filter(|entry| &entry.name == name)
        .filter_map(BatteryEntry::battery)
        .any(|battery| !battery.principal_credentials_for(local.target).is_empty());
    match (&local.principal, personal) {
        (Some(_), false) if local.target == appa_package::BatteryTarget::SingleUser => {
            return Err(crate::battery_check::PRINCIPAL_NEEDS_MULTI_USER.into());
        }
        (Some(_), false) => {
            return Err(format!(
                "{name} reads no person's own token in a {} deployment; leave out --principal",
                local.target
            ));
        }
        (None, true)
            if entries
                .iter()
                .any(|entry| &entry.name == name && entry.credentials(local.target).is_empty()) =>
        {
            return Err(format!(
                "{name} reads each person's own token; name the person with --principal"
            ));
        }
        _ => {}
    }
    let setup = Arc::new(Setup {
        battery: name.clone(),
        ready: tokio::sync::Notify::new(),
    });
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime.block_on(async {
        // A free port by default, so a page left open never blocks the next one.
        let port = args.port.unwrap_or(0);
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .map_err(|e| format!("cannot listen on 127.0.0.1:{port}: {e}"))?;
        let authority = listener.local_addr().map_err(|e| e.to_string())?.to_string();
        let origin = format!("http://{authority}");
        let mut url = url::Url::parse(&origin).expect("loopback origin");
        url.set_path("/connect");
        url.query_pairs_mut().append_pair("battery", name);
        eprintln!("Waiting for the token. The command exits when the battery is ready.");
        println!("{url}");
        if !args.no_open {
            open_browser(url.as_str());
        }
        let web = Web {
            local: local.clone(),
            authority,
            origin,
            setup: setup.clone(),
        };
        let (ended, ending) = tokio::sync::oneshot::channel();
        axum::serve(
            listener,
            router(web).into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            let reason = tokio::select! {
                () = setup.ready.notified() => Ending::Ready,
                () = tokio::time::sleep(SETUP_TIMEOUT) => Ending::TimedOut,
                _ = tokio::signal::ctrl_c() => Ending::Interrupted,
            };
            let _ = ended.send(reason);
        })
        .await
        .map_err(|e| e.to_string())?;
        // The same sanitized shape as `appa battery status --json`, for this battery only.
        let snapshot = local.snapshot().await?;
        let batteries: Vec<_> = snapshot["batteries"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|battery| battery["name"] == name.as_str())
            .collect();
        let status = json!({"batteries": batteries, "errors": snapshot["errors"]});
        println!("{}", serde_json::to_string_pretty(&status).expect("status JSON"));
        match ending.await {
            Ok(Ending::Ready) => Ok(()),
            Ok(Ending::TimedOut) => Err(format!("{name} is not ready after 15 minutes")),
            Ok(Ending::Interrupted) | Err(_) => Err(format!("stopped before {name} was ready")),
        }
    })
}
enum Applied {
    Reloaded,
    NotRunning,
    Refused(String),
}
async fn reload_runtime(url: String) -> Applied {
    tokio::task::spawn_blocking(move || {
        let endpoint = match Endpoint::parse(&url) {
            Ok(endpoint) => endpoint,
            Err(error) => return Applied::Refused(error),
        };
        match crate::loopback_http::request(
            &endpoint,
            "POST",
            "/reload",
            b"",
            &Deadline::spanning(Duration::from_secs(90)),
        ) {
            Ok(answer) if answer.is_success() => Applied::Reloaded,
            Ok(answer) => Applied::Refused(String::from_utf8_lossy(&answer.body).into_owned()),
            Err(_) => Applied::NotRunning,
        }
    })
    .await
    .unwrap_or_else(|_| Applied::Refused("reload task failed".into()))
}
fn open_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let result = std::process::Command::new("open").arg(url).status();
    #[cfg(target_os = "windows")]
    let result = std::process::Command::new("rundll32.exe")
        .args(["url.dll,FileProtocolHandler", url])
        .status();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let result = std::process::Command::new("xdg-open").arg(url).status();
    if !result.is_ok_and(|status| status.success()) {
        eprintln!("Open the printed URL in your browser.");
    }
}
fn router(web: Web) -> axum::Router {
    axum::Router::new()
        .route("/connect", get(|| async { Html(include_str!("ui/index.html")) }))
        .route(
            "/app.js",
            get(|| async { ([(header::CONTENT_TYPE, "text/javascript")], include_str!("ui/app.js")) }),
        )
        .route(
            "/style.css",
            get(|| async { ([(header::CONTENT_TYPE, "text/css")], include_str!("ui/style.css")) }),
        )
        .route(
            "/logo.svg",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/svg+xml")],
                    include_str!("../../website/public/brand/openappa-lockup-light.svg"),
                )
            }),
        )
        .route(
            "/logo-dark.svg",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/svg+xml")],
                    include_str!("../../website/public/brand/openappa-lockup-dark.svg"),
                )
            }),
        )
        .route(
            "/fonts/plex-sans.woff2",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "font/woff2")],
                    include_bytes!("ui/fonts/plex-sans.woff2").as_slice(),
                )
            }),
        )
        .route(
            "/fonts/plex-mono.woff2",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "font/woff2")],
                    include_bytes!("ui/fonts/plex-mono.woff2").as_slice(),
                )
            }),
        )
        .route("/api/state", get(snapshot))
        .route("/api/credentials", post(save))
        .route("/api/check", post(check))
        .layer(axum::extract::DefaultBodyLimit::max(256 * 1024))
        .layer(axum::middleware::from_fn_with_state(web.clone(), guard))
        .with_state(web)
}

/// CLI description uses the same manifest checks as the web UI. When the
/// deployment is running, checks execute in its environment, not the CLI's.
pub fn describe_readiness(config: &Path, dirs: &[PathBuf]) -> Result<String, String> {
    if !config.is_file() {
        return Ok(String::new());
    }
    let options = Args {
        config: Some(config.to_path_buf()),
        batteries_dir: dirs.to_vec(),
        battery: vec![],
        principal: None,
        no_open: true,
        port: None,
        runtime_url: std::env::var("APPA_RUNTIME_URL").unwrap_or_else(|_| crate::runtime_url::deployment_url()),
    };
    let local = Local::new(&options)?;
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime.block_on(async {
        local.check(&[]).await?;
        let checks = local.checks.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if checks.is_empty() {
            return Ok(String::new());
        }
        let mut text = String::from("Battery readiness:\n");
        for (name, check) in checks.iter() {
            let value = serde_json::to_value(check).map_err(|e| e.to_string())?;
            text.push_str(&format!(
                "  {name}: {} ({})\n",
                value["status"].as_str().unwrap_or("unknown"),
                value["reason"].as_str().unwrap_or("unknown")
            ));
        }
        Ok(text)
    })
}

pub fn status(args: StatusArgs) -> ExitCode {
    let options = Args {
        config: args.config,
        batteries_dir: args.batteries_dir,
        battery: args.battery,
        principal: args.principal,
        runtime_url: std::env::var("APPA_RUNTIME_URL").unwrap_or_else(|_| crate::runtime_url::deployment_url()),
        no_open: true,
        port: None,
    };
    let result = (|| {
        let local = Local::new(&options)?;
        if local.principal.is_some() && local.target == appa_package::BatteryTarget::SingleUser {
            return Err(crate::battery_check::PRINCIPAL_NEEDS_MULTI_USER.into());
        }
        let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
        runtime.block_on(async {
            if args.check {
                local.check(&[]).await?;
            }
            let snapshot = local.snapshot().await?;
            Ok::<_, String>(json!({"batteries": snapshot["batteries"], "errors": snapshot["errors"]}))
        })
    })();
    match result {
        Ok(value) => {
            if args.json {
                println!("{}", serde_json::to_string_pretty(&value).unwrap());
            } else {
                for battery in value["batteries"].as_array().into_iter().flatten() {
                    println!(
                        "{}: {}",
                        battery["name"].as_str().unwrap_or("battery"),
                        battery["check"]["status"].as_str().unwrap_or("not_checked")
                    );
                }
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("appa battery status: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(dir: &Path) -> Args {
        std::fs::write(dir.join("appa.toml"), "[policy]\nversion = 2\n").unwrap();
        let battery = dir.join("batteries/demo");
        std::fs::create_dir_all(&battery).unwrap();
        std::fs::write(battery.join("appa-package.toml"), "schema = 1\nname = \"demo\"\ndescription = \"Demo\"\n[battery]\npolicy = \"appa.toml\"\nhosts = [\"claude-code\"]\nhelpers = [\"check.py\"]\n[battery.readiness]\ncommand = [\"python3\", \"check.py\"]\nrequired_executables = [\"python3\"]\n").unwrap();
        std::fs::write(battery.join("appa.toml"), "[policy]\nversion = 2\n[externals.audience.demo]\ncommand = [\"python3\", \"check.py\"]\ntoken_env = \"APPA_PROVIDER_DEMO_TOKEN\"\n").unwrap();
        std::fs::write(battery.join("check.py"), "import json,os\nassert os.environ.get('APPA_PROVIDER_DEMO_TOKEN') == 'fixture-only-secret'\nassert 'APPA_PROVIDER_OTHER_TOKEN' not in os.environ\nprint(json.dumps(dict(status='ready',authentication='token',reason='verified')))\n").unwrap();
        Args {
            config: Some(dir.join("appa.toml")),
            batteries_dir: vec![],
            battery: vec!["demo".into()],
            principal: None,
            runtime_url: "http://127.0.0.1:1".into(),
            no_open: true,
            port: None,
        }
    }

    #[tokio::test]
    async fn setup_without_enforcement_saves_checks_and_never_returns_secrets() {
        crate::tls::install_crypto_provider();
        let dir = tempfile::tempdir().unwrap();
        let args = fixture(dir.path());
        let local = Arc::new(Local::new(&args).unwrap());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let authority = listener.local_addr().unwrap().to_string();
        let origin = format!("http://{authority}");
        let web = Web {
            local: local.clone(),
            authority,
            origin: origin.clone(),
            setup: Arc::new(Setup {
                battery: "demo".into(),
                ready: tokio::sync::Notify::new(),
            }),
        };
        let task = tokio::spawn(async move {
            axum::serve(
                listener,
                router(web).into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        assert_eq!(
            client.get(format!("{origin}/api/state")).send().await.unwrap().status(),
            StatusCode::OK
        );
        assert_eq!(
            client
                .get(format!("{origin}/api/state"))
                .header("Host", "attacker.example")
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        let save_url = format!("{origin}/api/credentials");
        let body = json!({"credentials": {"APPA_PROVIDER_DEMO_TOKEN": "fixture-only-secret"}, "batteries": ["demo"]});
        assert_eq!(
            client
                .post(&save_url)
                .header("Origin", "https://attacker.example")
                .json(&body)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        assert!(local.store.values().unwrap().is_empty());
        let response = client
            .post(&save_url)
            .header("Origin", &origin)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert!(response.status().is_success());
        assert_eq!(response.headers()["cache-control"], "no-store");
        let text = response.text().await.unwrap();
        assert!(!text.contains("fixture-only-secret"));
        let data: Value = serde_json::from_str(&text).unwrap();
        assert!(data["runtime"].is_null());
        assert_eq!(data["batteries"][0]["check"]["status"], "ready");
        assert_eq!(data["batteries"][0]["credentials"][0]["source"], "database");
        let invalid = json!({"credentials": {"APPA_PROVIDER_FOREIGN_TOKEN": "not-allowed"}});
        assert_eq!(
            client.post(&save_url).json(&invalid).send().await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
        assert!(
            !local
                .store
                .values()
                .unwrap()
                .contains_key("APPA_PROVIDER_FOREIGN_TOKEN")
        );
        let delete = json!({"credentials": {"APPA_PROVIDER_DEMO_TOKEN": null}, "batteries": ["demo"]});
        assert!(
            client
                .post(&save_url)
                .json(&delete)
                .send()
                .await
                .unwrap()
                .status()
                .is_success()
        );
        assert!(local.store.values().unwrap().is_empty());
        task.abort();
    }

    #[tokio::test]
    async fn prerequisites_only_battery_is_ready_when_its_declared_executables_exist() {
        let dir = tempfile::tempdir().unwrap();
        let args = fixture(dir.path());
        let local = Local::new(&args).unwrap();
        let (entries, _) = local.catalog();
        let entry = &entries[0];
        let mut battery = entry.battery().unwrap().clone();
        battery.credentials.clear();
        battery.readiness.as_mut().unwrap().command.clear();
        let result = readiness::check(&entry.dir, &battery, local.target, &local.store, None).await;
        assert_eq!(result.status, readiness::Status::Ready);
        battery
            .readiness
            .as_mut()
            .unwrap()
            .required_executables
            .push("appa-missing-fixture-cli".into());
        let result = readiness::check(&entry.dir, &battery, local.target, &local.store, None).await;
        assert_eq!(result.status, readiness::Status::NeedsConfiguration);
    }

    #[tokio::test]
    async fn a_battery_without_a_check_is_ready_when_its_bound_variables_are_set() {
        let dir = tempfile::tempdir().unwrap();
        let args = fixture(dir.path());
        let local = Local::new(&args).unwrap();
        let (entries, _) = local.catalog();
        let entry = &entries[0];
        let mut battery = entry.battery().unwrap().clone();
        battery.readiness = None;
        let result = readiness::check(&entry.dir, &battery, local.target, &local.store, None).await;
        assert_eq!(result.status, readiness::Status::NeedsConfiguration);
        assert!(matches!(result.reason, readiness::Reason::MissingCredential));
        local
            .store
            .update(&BTreeMap::from([(
                "APPA_PROVIDER_DEMO_TOKEN".into(),
                Some("fixture-only-secret".into()),
            )]))
            .unwrap();
        let result = readiness::check(&entry.dir, &battery, local.target, &local.store, None).await;
        assert_eq!(result.status, readiness::Status::Ready);
        assert!(matches!(result.reason, readiness::Reason::Configured));
        battery.credentials.clear();
        local
            .store
            .update(&BTreeMap::from([("APPA_PROVIDER_DEMO_TOKEN".into(), None)]))
            .unwrap();
        let result = readiness::check(&entry.dir, &battery, local.target, &local.store, None).await;
        assert_eq!(result.status, readiness::Status::Ready);
    }

    /// A targeted `team` battery: each target policy binds its own variable, each with a
    /// CLI alternative, and the multi-user target runs its own readiness check.
    fn team_fixture(dir: &Path) -> Local {
        let mut args = fixture(dir);
        let battery = dir.join("batteries/team");
        std::fs::create_dir_all(&battery).unwrap();
        std::fs::write(battery.join("appa-package.toml"), "schema = 1\nname = \"team\"\ndescription = \"Team\"\n[battery]\npolicy = \"appa.toml\"\nhosts = [\"claude-code\"]\nhelpers = [\"source.py\", \"check.py\", \"check-multi-user.py\"]\n[battery.targets.single-user]\npolicy = \"single-user.toml\"\n[battery.targets.multi-user]\npolicy = \"multi-user.toml\"\nreadiness = [\"python3\", \"check-multi-user.py\"]\n[battery.readiness]\ncommand = [\"python3\", \"check.py\"]\nrequired_executables = [\"python3\"]\n[[battery.readiness.cli_alternatives]]\nexecutable = \"appa-team-fixture-cli\"\ncredential = \"APPA_PROVIDER_TEAM_TOKEN\"\nlogin_hint = \"appa-team-fixture-cli login\"\n[[battery.readiness.cli_alternatives]]\nexecutable = \"appa-other-fixture-cli\"\ncredential = \"APPA_PROVIDER_TEAM_ORG_TOKEN\"\nlogin_hint = \"appa-other-fixture-cli login\"\n").unwrap();
        std::fs::write(battery.join("appa.toml"), "[policy]\nversion = 2\n").unwrap();
        let binding = |variable: &str| {
            format!(
                "[policy]\nversion = 2\n[externals.audience.team]\ncommand = [\"python3\", \"source.py\"]\ntoken_env = \"{variable}\"\nselectors = [{{ template = \"viewer\", feeds = \"self\" }}]\n"
            )
        };
        std::fs::write(battery.join("single-user.toml"), binding("APPA_PROVIDER_TEAM_TOKEN")).unwrap();
        std::fs::write(battery.join("multi-user.toml"), binding("APPA_PROVIDER_TEAM_ORG_TOKEN")).unwrap();
        std::fs::write(battery.join("source.py"), "print('{}')\n").unwrap();
        std::fs::write(
            battery.join("check.py"),
            "print('{\"status\":\"ready\",\"authentication\":\"cli\",\"reason\":\"verified\"}')\n",
        )
        .unwrap();
        std::fs::write(battery.join("check-multi-user.py"), "print('{\"status\":\"needs_configuration\",\"authentication\":\"token\",\"reason\":\"not_an_installation\"}')\n").unwrap();
        args.battery = vec!["team".into()];
        Local::new(&args).unwrap()
    }

    /// A CLI login stands in for a variable only where a single-user deployment reads it:
    /// the page offers it, and the runtime inspects its executable, for that target alone.
    /// A multi-user deployment takes no one's login.
    #[tokio::test]
    async fn cli_alternatives_follow_the_credentials_of_a_single_user_deployment() {
        let dir = tempfile::tempdir().unwrap();
        let mut local = team_fixture(dir.path());

        for (target, offered) in [
            (appa_package::BatteryTarget::SingleUser, vec!["appa-team-fixture-cli"]),
            (appa_package::BatteryTarget::MultiUser, vec![]),
        ] {
            local.target = target;
            let snapshot = local.snapshot().await.unwrap();
            let team = snapshot["batteries"]
                .as_array()
                .unwrap()
                .iter()
                .find(|battery| battery["name"] == "team")
                .unwrap()
                .clone();
            let alternatives: Vec<&str> = team["alternatives"]
                .as_array()
                .unwrap()
                .iter()
                .map(|alt| alt["executable"].as_str().unwrap())
                .collect();
            assert_eq!(alternatives, offered, "{target}");
            let prerequisites = local.prerequisites().unwrap();
            for executable in ["appa-team-fixture-cli", "appa-other-fixture-cli"] {
                assert_eq!(
                    prerequisites["executables"].get(executable).is_some(),
                    offered.contains(&executable),
                    "{target}"
                );
            }
        }
    }

    /// The page saves a person's token only once the battery's check finds that the token is
    /// theirs, for them alone, and tells the page nothing about the token.
    #[tokio::test]
    async fn a_person_supplies_only_their_own_token() {
        let dir = tempfile::tempdir().unwrap();
        let mut args = fixture(dir.path());
        let battery = dir.path().join("batteries/desk");
        std::fs::create_dir_all(&battery).unwrap();
        for (file, text) in [
            (
                "appa-package.toml",
                "schema = 1\nname = \"desk\"\ndescription = \"Desk\"\n[battery]\npolicy = \"appa.toml\"\nhosts = [\"claude-code\"]\nhelpers = [\"check.py\"]\n[battery.targets.single-user]\npolicy = \"single-user.toml\"\n[battery.targets.multi-user]\npolicy = \"multi-user.toml\"\n[battery.readiness]\ncommand = [\"python3\", \"check.py\"]\nrequired_executables = [\"python3\"]\n",
            ),
            ("appa.toml", "[policy]\nversion = 2\n"),
            ("single-user.toml", "[policy]\nversion = 2\n"),
            (
                "multi-user.toml",
                "[policy]\nversion = 2\n[externals.annotators.desk]\ncommand = [\"python3\", \"check.py\"]\nprincipal_token_env = \"APPA_PROVIDER_DESK_TOKEN\"\n",
            ),
            (
                "check.py",
                "import json, os\nmine = os.environ['APPA_PROVIDER_DESK_TOKEN'] == 'fixture-key-of-' + os.environ['APPA_PRINCIPAL']\nprint(json.dumps(dict(status='ready' if mine else 'needs_configuration', authentication='token', reason='verified' if mine else 'other_account')))\n",
            ),
        ] {
            std::fs::write(battery.join(file), text).unwrap();
        }
        let person = |address: &str| crate::battery_check::parse_principal(address).unwrap();
        let (alice, bob) = (person("alice@corp.example"), person("bob@corp.example"));
        args.battery = vec!["desk".into()];
        args.principal = Some(alice.clone());
        let mut local = Local::new(&args).unwrap();
        local.target = appa_package::BatteryTarget::MultiUser;
        let (_, errors) = local.catalog();
        assert!(errors.is_empty(), "{errors:?}");
        let store = local.store.clone();
        let web = Web {
            local: Arc::new(local),
            authority: String::new(),
            origin: String::new(),
            setup: Arc::new(Setup {
                battery: "desk".into(),
                ready: tokio::sync::Notify::new(),
            }),
        };
        let supply = async |variable: &str, value: Option<&str>| {
            let changes = Changes {
                credentials: BTreeMap::from([(variable.to_owned(), value.map(str::to_owned))]),
                batteries: vec![],
            };
            let axum::Json(state) = save(State(web.clone()), axum::Json(changes)).await?;
            let desk = |battery: &&Value| battery["name"] == "desk";
            Ok::<_, (StatusCode, &str)>(
                state["batteries"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(desk)
                    .unwrap()
                    .clone(),
            )
        };
        const TOKEN: &str = "APPA_PROVIDER_DESK_TOKEN";

        let refused = supply(TOKEN, Some("fixture-key-of-bob@corp.example")).await.unwrap();
        assert_eq!(refused["check"]["reason"], "other_account");
        assert!(!refused.to_string().contains("fixture-key-of"), "{refused}");
        assert_eq!(store.of_principal(&alice, TOKEN).unwrap(), None);

        let saved = supply(TOKEN, Some("fixture-key-of-alice@corp.example")).await.unwrap();
        assert_eq!(saved["check"]["status"], "ready");
        assert_eq!(saved["connected"], json!(["alice@corp.example"]));
        assert_eq!(
            store.of_principal(&alice, TOKEN).unwrap().as_deref(),
            Some("fixture-key-of-alice@corp.example")
        );
        assert_eq!(store.of_principal(&bob, TOKEN).unwrap(), None);
        assert!(store.values().unwrap().is_empty(), "it is not a shared token");

        // Who else connected is not for this person's page.
        let bobs = BTreeMap::from([(TOKEN.to_owned(), Some("fixture-key-of-bob@corp.example".to_owned()))]);
        store.update_principal(&bob, &bobs).unwrap();
        let state = web.local.snapshot().await.unwrap();
        assert!(!state.to_string().contains("bob@corp.example"), "{state}");

        // A refused replacement keeps the token that works, and a person can withdraw theirs.
        supply(TOKEN, Some("fixture-key-of-bob@corp.example")).await.unwrap();
        assert!(store.of_principal(&alice, TOKEN).unwrap().is_some());
        assert!(supply("APPA_PROVIDER_OTHER_TOKEN", Some("x")).await.is_err());
        supply(TOKEN, None).await.unwrap();
        assert_eq!(store.of_principal(&alice, TOKEN).unwrap(), None);
    }

    /// Without a person, a battery with personal tokens is ready only once it has what
    /// everyone shares and it cannot work without.
    #[tokio::test]
    async fn a_battery_of_personal_tokens_waits_for_its_shared_values() {
        let dir = tempfile::tempdir().unwrap();
        let args = fixture(dir.path());
        let battery = dir.path().join("batteries/lib");
        std::fs::create_dir_all(&battery).unwrap();
        for (file, text) in [
            (
                "appa-package.toml",
                "schema = 1\nname = \"lib\"\ndescription = \"Lib\"\n[battery]\npolicy = \"appa.toml\"\nhosts = [\"claude-code\"]\nhelpers = [\"label.py\"]\n[battery.targets.single-user]\npolicy = \"single-user.toml\"\n[battery.targets.multi-user]\npolicy = \"multi-user.toml\"\noptional_credentials = [\"APPA_PROVIDER_LIB_SHARED\"]\n",
            ),
            ("appa.toml", "[policy]\nversion = 2\n"),
            ("single-user.toml", "[policy]\nversion = 2\n"),
            (
                "multi-user.toml",
                "[policy]\nversion = 2\n[externals.annotators.lib]\ncommand = [\"python3\", \"label.py\"]\nprincipal_token_env = \"APPA_PROVIDER_LIB_TOKEN\"\ntoken_env = [\"APPA_PROVIDER_LIB_URL\", \"APPA_PROVIDER_LIB_SHARED\"]\n",
            ),
            ("label.py", ""),
        ] {
            std::fs::write(battery.join(file), text).unwrap();
        }
        let mut local = Local::new(&args).unwrap();
        local.target = appa_package::BatteryTarget::MultiUser;
        let status = async || {
            local.check(&["lib".to_owned()]).await.unwrap();
            let state = local.snapshot().await.unwrap();
            let lib = |battery: &&Value| battery["name"] == "lib";
            let lib = state["batteries"].as_array().unwrap().iter().find(lib).unwrap().clone();
            (lib["check"]["reason"].clone(), lib["missing_shared"].clone())
        };
        assert_eq!(
            status().await,
            (json!("missing_credential"), json!(["APPA_PROVIDER_LIB_URL"]))
        );
        let address = BTreeMap::from([(
            "APPA_PROVIDER_LIB_URL".to_owned(),
            Some("http://lib.example".to_owned()),
        )]);
        local.store.update(&address).unwrap();
        assert_eq!(status().await, (json!("configured"), json!([])));
    }

    #[tokio::test]
    async fn a_deployment_runs_its_targets_readiness_check() {
        let dir = tempfile::tempdir().unwrap();
        let local = team_fixture(dir.path());
        let (entries, errors) = local.catalog();
        assert!(errors.is_empty(), "{errors:?}");
        let team = entries.iter().find(|entry| entry.name == "team").unwrap();

        let single = readiness::check(
            &team.dir,
            team.battery().unwrap(),
            appa_package::BatteryTarget::SingleUser,
            &local.store,
            None,
        )
        .await;
        assert!(matches!(single.reason, readiness::Reason::Verified));
        let multi = readiness::check(
            &team.dir,
            team.battery().unwrap(),
            appa_package::BatteryTarget::MultiUser,
            &local.store,
            None,
        )
        .await;
        assert_eq!(multi.status, readiness::Status::NeedsConfiguration);
        assert!(matches!(multi.reason, readiness::Reason::NotAnInstallation));
    }

    #[tokio::test]
    async fn readiness_output_cannot_echo_a_token_and_missing_executables_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let args = fixture(dir.path());
        let local = Local::new(&args).unwrap();
        let (mut entries, errors) = local.catalog();
        assert!(errors.is_empty());
        let entry = entries.pop().unwrap();
        std::fs::write(entry.dir.join("check.py"), "print('{\"status\":\"ready\",\"authentication\":\"token\",\"reason\":\"verified\",\"message\":\"secret\"}')").unwrap();
        let result = readiness::check(&entry.dir, entry.battery().unwrap(), local.target, &local.store, None).await;
        assert!(matches!(result.reason, readiness::Reason::CheckFailed));
        let mut battery = entry.battery().unwrap().clone();
        battery
            .readiness
            .as_mut()
            .unwrap()
            .required_executables
            .push("appa-no-such-fixture-executable".into());
        let result = readiness::check(&entry.dir, &battery, local.target, &local.store, None).await;
        assert!(matches!(result.reason, readiness::Reason::MissingExecutable));
    }
}
