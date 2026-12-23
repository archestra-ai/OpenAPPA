//! One bounded read-only subprocess per battery. stdout is a strict enum-only protocol.
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;

use crate::credentials::{CredentialStore, resolve};

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Status {
    Ready,
    NeedsConfiguration,
    Unavailable,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Authentication {
    Token,
    Cli,
    None,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Reason {
    Verified,
    /// Every declared requirement is present; the battery declares no check to verify them.
    Configured,
    MissingConfiguration,
    MissingCredential,
    CliNotAuthenticated,
    MissingExecutable,
    InvalidCredential,
    /// The credential works, and it is not the credential of the person it was supplied for.
    OtherAccount,
    InsufficientAccess,
    /// A multi-user deployment's token is a person's, not an app installation's.
    NotAnInstallation,
    /// The app installation behind a multi-user deployment's token covers no repository.
    NoRepositories,
    ProviderUnavailable,
    CheckFailed,
    CheckTimedOut,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CheckResult {
    pub status: Status,
    pub authentication: Authentication,
    pub reason: Reason,
    #[serde(default)]
    pub checked_at: u64,
}
impl CheckResult {
    pub(super) fn new(status: Status, reason: Reason) -> Self {
        Self {
            status,
            authentication: Authentication::None,
            reason,
            checked_at: now(),
        }
    }
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(super) fn executable_available(executable: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| {
            let candidate = dir.join(executable);
            let Ok(metadata) = candidate.metadata() else {
                return false;
            };
            #[cfg(unix)]
            let runnable = {
                use std::os::unix::fs::PermissionsExt;
                metadata.permissions().mode() & 0o111 != 0
            };
            #[cfg(not(unix))]
            let runnable = true;
            metadata.is_file() && runnable
        })
    })
}

/// The person a check asks about, and the credentials they supplied for themselves.
pub(super) struct Person<'a> {
    pub principal: &'a appa_engine::label::ReaderId,
    pub credentials: &'a BTreeMap<String, String>,
}

/// What presence alone can say: a set variable is not a verified one.
fn configured(complete: bool) -> CheckResult {
    if complete {
        CheckResult::new(Status::Ready, Reason::Configured)
    } else {
        CheckResult::new(Status::NeedsConfiguration, Reason::MissingCredential)
    }
}

/// Ready means nothing the battery declares is missing: its executables, the values of the
/// variables its policies bind as `token_env` for a deployment of `target`, and, when it
/// declares a check, the check's verdict.
///
/// A battery that reads each person's own credentials is checked for one `person` at a time,
/// and only its check can say whose credential it was given. Without a person only its
/// executables and the shared credentials it needs are knowable. A battery that reads no
/// personal credential is checked the same way whoever asks.
pub(super) async fn check(
    dir: &Path,
    battery: &appa_package::Battery,
    target: appa_package::BatteryTarget,
    store: &CredentialStore,
    person: Option<Person<'_>>,
) -> CheckResult {
    let credentials = battery.credentials_for(target);
    let personal = battery.principal_credentials_for(target);
    let readiness = battery.readiness.as_ref();
    if readiness
        .into_iter()
        .flat_map(|r| &r.required_executables)
        .any(|name| !executable_available(name))
    {
        return CheckResult::new(Status::NeedsConfiguration, Reason::MissingExecutable);
    }
    let person = person.filter(|_| !personal.is_empty());
    let mut environment = BTreeMap::new();
    for &variable in &credentials {
        match resolve(Some(store), variable) {
            Ok(Some(value)) if !value.is_empty() => {
                environment.insert(variable.to_owned(), value);
            }
            Ok(_) => (),
            Err(_) => return CheckResult::new(Status::Unavailable, Reason::CheckFailed),
        }
    }
    let optional = battery.optional_credentials_for(target);
    let complete = credentials
        .iter()
        .all(|&variable| environment.contains_key(variable) || optional.iter().any(|name| name == variable));
    if person.is_none() && !personal.is_empty() {
        return configured(complete);
    }
    if let Some(person) = &person {
        for &variable in &personal {
            let Some(value) = person.credentials.get(variable) else {
                let shared = battery.principal_fallback_for(target, variable);
                if shared.is_some_and(|shared| environment.contains_key(shared)) {
                    continue;
                }
                return CheckResult::new(Status::NeedsConfiguration, Reason::MissingCredential);
            };
            environment.insert(variable.to_owned(), value.into());
        }
        if battery.readiness_command(target).is_empty() {
            return CheckResult::new(Status::Unavailable, Reason::MissingConfiguration);
        }
        environment.insert(
            crate::config::PRINCIPAL_VARIABLE.to_owned(),
            person.principal.as_str().into(),
        );
    }
    let [program, arguments @ ..] = battery.readiness_command(target) else {
        return configured(complete);
    };
    let mut command = tokio::process::Command::new(program);
    command
        .args(arguments)
        .current_dir(dir)
        .env_clear()
        .envs(crate::consult_process::without_runtime_variables(
            std::env::vars_os().collect(),
        ))
        .envs(environment)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    {
        command.process_group(0);
    }
    let Ok(mut child) = crate::child_process::spawn_async(&mut command) else {
        return CheckResult::new(Status::Unavailable, Reason::CheckFailed);
    };
    // Kill the whole group on timeout/cancellation, including CLI subprocesses holding pipes.
    #[cfg(unix)]
    let _group = ProcessGroup(child.id());
    let Some(stdout) = child.stdout.take() else {
        return CheckResult::new(Status::Unavailable, Reason::CheckFailed);
    };
    let exchange = async {
        let mut bytes = Vec::new();
        stdout.take(4097).read_to_end(&mut bytes).await.ok()?;
        if bytes.len() > 4096 {
            return None;
        }
        if !child.wait().await.ok()?.success() {
            return None;
        }
        serde_json::from_slice::<CheckResult>(&bytes).ok()
    };
    match tokio::time::timeout(Duration::from_secs(15), exchange).await {
        Ok(Some(mut result)) => {
            // No freeform stdout/stderr text crosses this boundary: a helper cannot echo a token.
            result.checked_at = now();
            if (result.status == Status::Ready) != matches!(result.reason, Reason::Verified) {
                return CheckResult::new(Status::Unavailable, Reason::CheckFailed);
            }
            result
        }
        Ok(None) => CheckResult::new(Status::Unavailable, Reason::CheckFailed),
        Err(_) => CheckResult::new(Status::Unavailable, Reason::CheckTimedOut),
    }
}
#[cfg(unix)]
struct ProcessGroup(Option<u32>);
#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
    }
}
