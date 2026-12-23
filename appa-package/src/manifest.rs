//! What both manifest parsers refuse, and the schema they read.

use std::io;
use std::path::PathBuf;

use thiserror::Error;

use crate::digest::TreeDigestParseError;
use crate::names::{Host, NameError, NamespaceError, RelativePathError};
use crate::package::BatteryTarget;

/// The only manifest schema this build reads.
pub const SCHEMA: u32 = 1;

/// Why a manifest is not a manifest. Every variant names the file it read.
#[derive(Debug, Error)]
pub enum ManifestError {
    #[error("cannot read {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{path}: {source}")]
    Namespace {
        path: PathBuf,
        #[source]
        source: NamespaceError,
    },
    #[error("{path} declares the namespace `{namespace}` twice")]
    RepeatedNamespace { path: PathBuf, namespace: String },
    #[error("{path} requires the battery `{battery}` twice")]
    RepeatedBattery { path: PathBuf, battery: String },
    #[error("{path}: `battery.detect`: `{name}` is not a program name: no path separator, whitespace, or blank")]
    Detect { path: PathBuf, name: String },
    #[error("{path}: `battery.detect` names `{name}` twice")]
    RepeatedDetect { path: PathBuf, name: String },
    #[error("{path}: `battery.benefit` must be one non-empty line")]
    Benefit { path: PathBuf },
    #[error("{path}: `battery.credentials.{variable}.{field}` must be one line of text")]
    CredentialNote {
        path: PathBuf,
        variable: String,
        field: &'static str,
    },
    #[error("{path}: `{field}` step {step} must be one non-empty line")]
    Setup {
        path: PathBuf,
        field: &'static str,
        step: usize,
    },
    #[error("{path} is not valid TOML: {source}")]
    Syntax {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("{path} declares schema {found}; this build reads schema {SCHEMA}")]
    Schema { path: PathBuf, found: u32 },
    #[error("{path}: `{field}`: {source}")]
    Name {
        path: PathBuf,
        field: String,
        #[source]
        source: NameError,
    },
    #[error("{path}: `{field}`: {source}")]
    Path {
        path: PathBuf,
        field: String,
        #[source]
        source: RelativePathError,
    },
    #[error("{path}: `{field}`: {source}")]
    Digest {
        path: PathBuf,
        field: String,
        #[source]
        source: TreeDigestParseError,
    },
    #[error("{path}: `{kind}` is not a package kind: a package is an plugin or a battery")]
    Kind { path: PathBuf, kind: String },
    #[error("{path}: `{host}` is not a supported host for this package")]
    Host { path: PathBuf, host: String },
    #[error("{path}: packages `{first}` and `{second}` share the path `{shared}`")]
    DuplicatePath {
        path: PathBuf,
        first: String,
        second: String,
        shared: String,
    },
    #[error("{path}: `battery.targets.{target}` is not a target: a target is `single-user` or `multi-user`")]
    Target { path: PathBuf, target: String },
    #[error(
        "{path}: one target in `[battery.targets]` has its own policy file, so `{missing}` needs its own policy file too"
    )]
    PartialTargets { path: PathBuf, missing: BatteryTarget },
    #[error(
        "{path}: `battery.targets.{target}` uses the base policy, so it cannot set `readiness`, `setup` or `optional_credentials` of its own; remove them from the target"
    )]
    BaseTargetSettings { path: PathBuf, target: BatteryTarget },
    #[error("{path} declares neither `[battery]` nor `[plugin]`")]
    NoRole { path: PathBuf },
    #[error("{path} declares both `[battery]` and `[plugin]`")]
    BothRoles { path: PathBuf },
    #[error("{path} speaks protocol {found}; this build serves protocol {}", crate::PROTOCOL)]
    Protocol { path: PathBuf, found: u32 },
    #[error("{path}: `{field}` is not a field of a {host} plugin")]
    FieldNotForHost {
        path: PathBuf,
        host: Host,
        field: &'static str,
    },
    #[error("{path}: a {host} plugin must declare `{field}`, and this one does not")]
    MissingField {
        path: PathBuf,
        host: Host,
        field: &'static str,
    },
    #[error("{path}: image `{name}` has no reference")]
    ImageReference { path: PathBuf, name: String },
}
