//! The plugin's durable state: the recorded calls the rules read, and every dispatch already
//! recorded. One JSON file, read and rewritten whole under an exclusive lock on its sibling
//! `.lock` file, so the Annotator and recorder processes never interleave.
//!
//! A call enters the store when its annotation allows it, before the runtime releases it, so a
//! call annotated while another is on its way counts that one too. A call's time is its
//! annotation's: the `evidence` the annotation answers is that time, and the runtime hands it
//! back with the call's records, so a record that arrives late or again keeps the call's true
//! time. A call no annotation of this plugin allowed has no such evidence and takes the time
//! its release record arrives.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub calls: Vec<Call>,
    /// The latest annotation time handed out: each later one is strictly after it, so an
    /// annotation's evidence names one call.
    #[serde(default)]
    pub latest: Option<Timestamp>,
    /// Every dispatch whose release the store recorded, kept after its call ages out. Delivery
    /// is at least once, and a runtime that restarts delivers each family from its start.
    #[serde(default)]
    pub dispatches: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Call {
    pub tool: String,
    pub arguments: serde_json::Value,
    pub at: Timestamp,
    pub state: State,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Allowed by its annotation, not yet released or refused. It counts as if released: a
    /// call whose fate the store never learns is assumed to have run.
    Annotated,
    Released {
        dispatch: String,
    },
    Ended {
        dispatch: String,
        outcome: Outcome,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Success,
    Failure,
    Indeterminate,
}

impl Call {
    /// The evidence of the annotation that allowed this call.
    pub fn evidence(&self) -> String {
        self.at.to_string()
    }

    pub fn succeeded(&self) -> bool {
        matches!(
            self.state,
            State::Ended {
                outcome: Outcome::Success,
                ..
            }
        )
    }
}

impl Store {
    /// The time of the next annotation: now, or just after the latest one.
    pub fn next_annotation(&self) -> Timestamp {
        let now = Timestamp::now();
        match self
            .latest
            .and_then(|latest| latest.checked_add(SignedDuration::from_nanos(1)).ok())
        {
            Some(next) if next > now => next,
            _ => now,
        }
    }

    /// Drop every call older than `horizon`, which no rule can count.
    pub fn prune(&mut self, horizon: SignedDuration, now: Timestamp) {
        self.calls.retain(|call| now.duration_since(call.at) <= horizon);
    }

    /// The annotated, unreleased call of `tool` that answered `evidence`.
    pub fn annotated(&self, tool: &str, evidence: &str) -> Option<usize> {
        self.calls
            .iter()
            .position(|call| call.state == State::Annotated && call.tool == tool && call.evidence() == evidence)
    }
}

/// The store file, locked for one read-modify-write.
pub struct Locked {
    path: PathBuf,
    _lock: std::fs::File,
    pub store: Store,
}

impl Locked {
    pub fn open(path: &Path) -> Result<Locked, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
        }
        let lock_path = path.with_extension("lock");
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
            .map_err(|error| format!("{}: {error}", lock_path.display()))?;
        lock.lock()
            .map_err(|error| format!("{}: {error}", lock_path.display()))?;
        let store = match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| format!("{}: {error}", path.display()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Store::default(),
            Err(error) => return Err(format!("{}: {error}", path.display())),
        };
        Ok(Locked {
            path: path.to_path_buf(),
            _lock: lock,
            store,
        })
    }

    /// Replace the store file with this state; the lock is released on drop.
    pub fn save(self) -> Result<(), String> {
        let temporary = self.path.with_extension("tmp");
        let bytes = serde_json::to_vec_pretty(&self.store).expect("the store serializes");
        let mut file =
            std::fs::File::create(&temporary).map_err(|error| format!("{}: {error}", temporary.display()))?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|error| format!("{}: {error}", temporary.display()))?;
        std::fs::rename(&temporary, &self.path).map_err(|error| format!("{}: {error}", self.path.display()))
    }
}
