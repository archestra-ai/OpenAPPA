//! What a call names, as the plugin keys it: absolute paths resolved through every symbolic
//! link, so two spellings of one file are one file. The annotator, the recorder and SafeBash
//! resolve alike, so the label a call was judged under is the label of the file it touches.
//!
//! A `run` call may name a directory: in `input_files`, the files under it are its inputs; in
//! `output_files`, written with a trailing `/` or already a directory, the call reads what the
//! directory holds and writes under it, as an edit does a file. An output file that exists is
//! read as well.

use std::path::{Path, PathBuf};

use crate::config::{Role, ToolRole};

/// The files and hosts one call names.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Named {
    /// Files whose content the call returns or carries into its outputs.
    pub reads: Vec<PathBuf>,
    /// Files the call may change, its outputs.
    pub writes: Vec<PathBuf>,
    /// The outputs that are directories. Each is among the reads as well, but a download
    /// cache the call writes because it reaches its registry: see [`caches`].
    pub directories: Vec<PathBuf>,
    pub hosts: Vec<String>,
}

/// How many entries a directory a call names may hold. A larger tree is refused: walking it
/// for its label and version on every call would stall the agent.
#[cfg(not(test))]
pub(crate) const TREE_LIMIT: usize = 250_000;
/// Low enough for a test to fill a directory past it.
#[cfg(test)]
pub(crate) const TREE_LIMIT: usize = 1_000;

/// Every entry under `root`, without following symbolic links, with its metadata. `root`
/// itself is not listed. A tree past [`TREE_LIMIT`] entries is refused.
pub fn tree(root: &Path) -> Result<Vec<(PathBuf, std::fs::Metadata)>, String> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.filter_map(Result::ok) {
            let Ok(metadata) = entry.path().symlink_metadata() else {
                continue;
            };
            if metadata.is_dir() {
                pending.push(entry.path());
            }
            found.push((entry.path(), metadata));
            if found.len() > TREE_LIMIT {
                return Err(format!(
                    "{} holds more than {TREE_LIMIT} entries: declare the directories or files the command uses",
                    root.display()
                ));
            }
        }
    }
    Ok(found)
}

/// The package managers' download caches, resolved whether they exist or not, each with the
/// registry domains whose downloads it keeps: Go's modules from `golang.org`, cargo's
/// registry from `crates.io`, and npm's from `registry.npmjs.org`. Every call reads them as
/// toolchains, and a call that reaches one of a cache's registries writes it.
pub fn caches() -> Vec<(PathBuf, &'static [&'static str])> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let variable = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let gopath = std::env::var_os("GOPATH")
        .and_then(|paths| std::env::split_paths(&paths).next())
        .filter(|path| path.is_absolute())
        .or_else(|| home.as_ref().map(|home| home.join("go")));
    let caches: [(Option<PathBuf>, &'static [&'static str]); 3] = [
        (
            variable("GOMODCACHE").or_else(|| gopath.map(|gopath| gopath.join("pkg/mod"))),
            &["golang.org"],
        ),
        (
            variable("CARGO_HOME")
                .or_else(|| home.as_ref().map(|home| home.join(".cargo")))
                .map(|cargo| cargo.join("registry")),
            &["crates.io"],
        ),
        (
            variable("npm_config_cache")
                .or_else(|| home.as_ref().map(|home| home.join(".npm")))
                .map(|npm| npm.join("_cacache")),
            &["registry.npmjs.org"],
        ),
    ];
    caches
        .into_iter()
        .filter_map(|(path, registries)| Some((resolve(path?.to_str()?).ok()?, registries)))
        .collect()
}

/// Whether `path` is `dir` or lies under it.
pub fn covers(dir: &Path, path: &Path) -> bool {
    path.starts_with(dir)
}

/// An absolute path with every existing component resolved: an existing file resolves
/// whole, an absent one through its nearest existing directory, so an output may lie in a
/// directory the command creates. A relative path is refused: the plugin does not know the
/// harness's working directory.
pub fn resolve(written: &str) -> Result<PathBuf, String> {
    let path = Path::new(written);
    if !path.is_absolute() {
        return Err(format!("{written:?} is not an absolute path"));
    }
    let mut absent = Vec::new();
    let mut existing = path;
    loop {
        if let Ok(resolved) = std::fs::canonicalize(existing) {
            return Ok(absent.iter().rev().fold(resolved, |path, name| path.join(name)));
        }
        let (Some(parent), Some(name)) = (existing.parent(), existing.file_name()) else {
            return Err(format!("{written:?} names no file"));
        };
        absent.push(name);
        existing = parent;
    }
}

/// Whether a declared entry names the call's own temporary directory, which every call gets
/// private and writable and never declares.
fn temporary(written: &str) -> bool {
    ["$TMPDIR", "${TMPDIR}"].iter().any(|name| {
        written
            .strip_prefix(name)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

/// Why a call's declared paths or hosts could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathError {
    /// The call's own arguments are missing or invalid for these argument names.
    Arguments { fields: Vec<String>, message: String },
    /// A configuration fault outside the call's arguments.
    Fault(String),
}

impl std::fmt::Display for PathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PathError::Arguments { message, .. } | PathError::Fault(message) => f.write_str(message),
        }
    }
}

impl From<PathError> for String {
    fn from(error: PathError) -> String {
        error.to_string()
    }
}

pub fn named(role: &ToolRole, arguments: &serde_json::Value) -> Result<Named, PathError> {
    let one = || -> Result<PathBuf, PathError> {
        let field = role
            .path
            .as_deref()
            .ok_or_else(|| PathError::Fault(format!("{} names no path argument", role.name)))?;
        let written = arguments[field].as_str().ok_or_else(|| PathError::Arguments {
            fields: vec![field.to_string()],
            message: format!("{} carries no {field} string", role.name),
        })?;
        resolve(written).map_err(|message| PathError::Arguments {
            fields: vec![field.to_string()],
            message,
        })
    };
    let list = |field: &str| -> Result<Vec<String>, String> {
        match &arguments[field] {
            // A call that names no list declares nothing it could be confined to: Claude
            // Code drops these arguments from `Bash` unless `clappa`'s preload declares them.
            serde_json::Value::Null => Err(format!("{} names no {field} list", role.name)),
            serde_json::Value::Array(items) => items
                .iter()
                .map(|item| {
                    item.as_str()
                        .map(str::to_string)
                        .ok_or_else(|| format!("{field} holds a non-string"))
                })
                .filter(|item| item.as_deref().map_or(true, |item| !temporary(item)))
                .collect(),
            _ => Err(format!("{field} is not a list")),
        }
    };
    Ok(match role.role {
        Role::Read => Named {
            reads: vec![one()?],
            ..Named::default()
        },
        Role::Write => Named {
            writes: vec![one()?],
            ..Named::default()
        },
        Role::Edit => {
            let path = one()?;
            Named {
                reads: vec![path.clone()],
                writes: vec![path],
                ..Named::default()
            }
        }
        Role::Run => {
            // Inspect all three lists before returning so a call missing more than one
            // learns every argument it must declare or fix in one round.
            let mut bad_fields: Vec<String> = Vec::new();
            let mut messages: Vec<String> = Vec::new();
            let mut note = |field: &str, message: String| {
                if !bad_fields.iter().any(|seen| seen == field) {
                    bad_fields.push(field.to_string());
                }
                messages.push(message);
            };

            let mut reads = Vec::new();
            match list("input_files") {
                Ok(items) => {
                    for item in items {
                        match resolve(&item) {
                            Ok(path) => {
                                // An input that is not there is read as nothing: a probe such as `test -f`
                                // names what may be absent.
                                if path.symlink_metadata().is_ok() {
                                    reads.push(path);
                                }
                            }
                            Err(message) => {
                                note("input_files", message);
                                break;
                            }
                        }
                    }
                }
                Err(message) => note("input_files", message),
            }

            let mut writes = Vec::new();
            let mut directories = Vec::new();
            match list("output_files") {
                Ok(items) => {
                    // An output that exists is read as well: a command that rewrites a file, as
                    // `npm install` does `package.json`, reads what it held, and its label counts.
                    for written in items {
                        match resolve(&written) {
                            Ok(path) => {
                                if written.ends_with('/') || path.is_dir() {
                                    directories.push(path.clone());
                                    reads.push(path.clone());
                                } else if path.symlink_metadata().is_ok() {
                                    reads.push(path.clone());
                                }
                                writes.push(path);
                            }
                            Err(message) => {
                                note("output_files", message);
                                break;
                            }
                        }
                    }
                }
                Err(message) => note("output_files", message),
            }

            let mut hosts: Vec<String> = match list("network_hosts") {
                Ok(items) => items.iter().map(|host| host.to_lowercase()).collect(),
                Err(message) => {
                    note("network_hosts", message);
                    Vec::new()
                }
            };

            if !bad_fields.is_empty() {
                return Err(PathError::Arguments {
                    fields: bad_fields,
                    message: messages.join("; "),
                });
            }

            hosts.sort();
            hosts.dedup();
            // A call that reaches a package registry writes that package manager's download
            // cache, which it need not declare. It reads the cache as every call does, as a
            // toolchain without what recorded writes labeled there, so the cache is no input.
            for (cache, registries) in caches() {
                let reaches = hosts.iter().any(|host| {
                    let host = host.trim_start_matches("*.");
                    let host = host.split_once(':').map_or(host, |(name, _)| name);
                    registries
                        .iter()
                        .any(|registry| host == *registry || host.ends_with(&format!(".{registry}")))
                });
                if reaches && !directories.iter().any(|directory| covers(directory, &cache)) {
                    directories.push(cache.clone());
                    writes.push(cache);
                }
            }
            reads.sort();
            reads.dedup();
            Named {
                reads,
                writes,
                directories,
                hosts,
            }
        }
    })
}
