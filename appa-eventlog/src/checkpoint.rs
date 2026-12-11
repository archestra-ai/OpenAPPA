//! Compressed, body-detached checkpoint encoding for PostgreSQL cold-pod hydration.
//!
//! A stored checkpoint packs the `0..basis_seq` decoded [`Log`] prefix (referencing its opening
//! policy file by SHA-256 key rather than duplicating TOML bytes, deduplicating audience rosters,
//! and detaching 100% of eligible tool/provider/confined-result bodies) together with the folded
//! [`EngineView`] at `basis_seq` and the SHA-256 digest of the `seq = basis_seq - 1` event batch.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Read, Write};
use std::sync::{Arc, LazyLock};

use appa_engine::audience::{Roster, RosterDigest};
use appa_engine::checkpoint::{CheckpointFact, EngineViewCheckpoint, checkpoint_engine_version};
use appa_engine::fact::Fact;
use appa_engine::profile::{DeploymentName, PolicyFileKey, PolicyRevision};
use appa_engine::transition::EngineView;
use appa_engine::value::TrajectoryId;
use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{HostRecord, Log, LogData, ReadError, ReaderId};

/// Default number of committed batches between periodic PostgreSQL checkpoint upserts.
pub const DEFAULT_CHECKPOINT_INTERVAL: u64 = 64;

/// Hard upper bound on decompressed checkpoint JSON bytes so malformed rows cannot exhaust memory.
const MAX_UNCOMPRESSED_CHECKPOINT_BYTES: u64 = 256 * 1024 * 1024;

static CHECKPOINT_VERSION: LazyLock<String> = LazyLock::new(|| {
    let mut hasher = Sha256::new();
    hasher.update(b"appa-eventlog-checkpoint-v1\0");
    hasher.update(checkpoint_engine_version().as_bytes());
    for source in [
        include_bytes!("checkpoint.rs").as_slice(),
        include_bytes!("encoding.rs").as_slice(),
        include_bytes!("ahead.rs").as_slice(),
        include_bytes!("label.rs").as_slice(),
    ] {
        hasher.update((source.len() as u64).to_be_bytes());
        hasher.update(source);
    }
    let bytes: [u8; 32] = hasher.finalize().into();
    let mut hex = String::with_capacity(12);
    for byte in &bytes[..6] {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    format!("{}:el-{hex}", checkpoint_engine_version())
});

/// Deterministic version identifier covering both [`appa_engine`] projection shapes and
/// [`appa_eventlog`] host-record / envelope shapes.
pub fn checkpoint_version() -> &'static str {
    CHECKPOINT_VERSION.as_str()
}

pub(crate) fn checkpoint_field(root: &str, basis_seq: u64, engine_version: &str) -> String {
    crate::encryption::field_context(&[
        "openappa_view_checkpoints",
        root,
        &basis_seq.to_string(),
        engine_version,
        "payload",
    ])
}

#[derive(Serialize, Deserialize)]
struct StoredCheckpoint {
    root: TrajectoryId,
    deployment: DeploymentName,
    policy_file_key: PolicyFileKey,
    rosters: Vec<Roster>,
    facts: Vec<CheckpointFact>,
    batch_ends: Vec<usize>,
    stamps: Vec<Option<PolicyRevision>>,
    revisions: BTreeSet<PolicyRevision>,
    stamp: Option<PolicyRevision>,
    basis: u64,
    host: Vec<HostRecord>,
    retained_batch_bytes: usize,
    folded_payload_bytes: usize,
    last_batch_digest: [u8; 32],
    view: EngineViewCheckpoint,
}

pub(crate) struct DecodedCheckpoint {
    pub(crate) policy_file_key: PolicyFileKey,
    pub(crate) last_batch_digest: [u8; 32],
    root: TrajectoryId,
    deployment: DeploymentName,
    rosters: HashMap<RosterDigest, Roster>,
    facts: Vec<Fact>,
    batch_ends: Vec<usize>,
    stamps: Vec<Option<PolicyRevision>>,
    revisions: BTreeSet<PolicyRevision>,
    stamp: Option<PolicyRevision>,
    basis: u64,
    host: Vec<HostRecord>,
    retained_batch_bytes: usize,
    folded_payload_bytes: usize,
    view: EngineView,
}

impl DecodedCheckpoint {
    pub(crate) fn into_log(self, policy_file: Vec<u8>) -> Result<Log, ReadError> {
        if PolicyFileKey::of(&policy_file) != self.policy_file_key {
            return Err(ReadError::PolicyFileMismatch {
                key: self.policy_file_key.as_str().to_owned(),
            });
        }
        let data = LogData {
            root: self.root,
            deployment: self.deployment,
            facts: self.facts,
            batch_ends: self.batch_ends,
            stamps: self.stamps,
            revisions: self.revisions,
            stamp: self.stamp,
            basis: self.basis,
            policy_file,
            host: self.host,
            retained_batch_bytes: self.retained_batch_bytes,
            folded_payload_bytes: self.folded_payload_bytes,
            rosters: self.rosters,
        };
        Ok(Log {
            data: Arc::new(data),
            lineage: None,
            reader: ReaderId::PLAIN,
            checkpoint_basis: self.basis,
            checkpoint_view: Some(crate::CheckpointSlot::new(self.view)),
            postgres_tip: None,
        })
    }
}

pub(crate) fn encode_checkpoint(log: &Log, last_batch_digest: [u8; 32], view: &EngineView) -> Result<Vec<u8>, String> {
    if log.basis() == 0 {
        return Err("cannot checkpoint an empty log".to_owned());
    }
    if view.family() != log.root() {
        return Err("view family does not match log root".to_owned());
    }
    if view.position() != log.basis() {
        return Err(format!(
            "view position {} does not match log basis {}",
            view.position(),
            log.basis()
        ));
    }
    if view.stamp() != log.stamp() {
        return Err("view stamp does not match log durable stamp".to_owned());
    }
    let Some(Fact::TrajectoryOpened(opening)) = log.data.facts.first() else {
        return Err("log does not begin with TrajectoryOpened".to_owned());
    };
    let policy_file_key = opening.policy_file_key.clone();

    let mut rosters: BTreeMap<RosterDigest, Roster> = log
        .data
        .rosters
        .iter()
        .filter(|(_, roster)| roster.readers().is_some())
        .map(|(digest, roster)| (*digest, roster.clone()))
        .collect();

    let mut encoded_facts = Vec::with_capacity(log.data.facts.len());
    let mut newly_detached_bytes = 0usize;
    let mut start = 0usize;
    for (seq, &end) in log.data.batch_ends.iter().enumerate() {
        for (fact_idx, fact) in log.data.facts[start..end].iter().enumerate() {
            if let Some(body) = fact.detachable_body()
                && !body.is_detached()
            {
                newly_detached_bytes =
                    newly_detached_bytes.saturating_add(usize::try_from(body.len()).unwrap_or(usize::MAX));
            }
            let mut ckpt_fact = CheckpointFact::from_fact_detached(fact, seq as u64, fact_idx as u32)
                .map_err(|error| error.to_string())?;
            ckpt_fact
                .deflate_rosters(&mut rosters)
                .map_err(|error| error.to_string())?;
            encoded_facts.push(ckpt_fact);
        }
        start = end;
    }

    let view_ckpt = EngineViewCheckpoint::from_view(view, &log.stamped_batches(), &mut rosters)
        .map_err(|error| error.to_string())?;

    let stored = StoredCheckpoint {
        root: log.root().clone(),
        deployment: log.deployment().clone(),
        policy_file_key,
        rosters: rosters.into_values().collect(),
        facts: encoded_facts,
        batch_ends: log.data.batch_ends.clone(),
        stamps: log.data.stamps.clone(),
        revisions: log.data.revisions.clone(),
        stamp: log.data.stamp,
        basis: log.data.basis,
        host: log.data.host.clone(),
        retained_batch_bytes: log.data.retained_batch_bytes.saturating_sub(newly_detached_bytes),
        folded_payload_bytes: log.data.folded_payload_bytes.saturating_sub(newly_detached_bytes),
        last_batch_digest,
        view: view_ckpt,
    };

    let json = serde_json::to_vec(&stored).map_err(|error| error.to_string())?;
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&json).map_err(|error| error.to_string())?;
    encoder.finish().map_err(|error| error.to_string())
}

pub(crate) fn decode_checkpoint(
    expected_root: &TrajectoryId,
    expected_basis: u64,
    compressed: &[u8],
) -> Result<DecodedCheckpoint, String> {
    if expected_basis == 0 {
        return Err("checkpoint basis must be positive".to_owned());
    }
    let mut json = Vec::new();
    ZlibDecoder::new(compressed)
        .take(MAX_UNCOMPRESSED_CHECKPOINT_BYTES + 1)
        .read_to_end(&mut json)
        .map_err(|error| format!("zlib decompression failed: {error}"))?;
    if json.len() as u64 > MAX_UNCOMPRESSED_CHECKPOINT_BYTES {
        return Err("decompressed checkpoint exceeds safety bound".to_owned());
    }

    let stored: StoredCheckpoint =
        serde_json::from_slice(&json).map_err(|error| format!("checkpoint JSON decode failed: {error}"))?;
    if &stored.root != expected_root {
        return Err("checkpoint root does not match queried root".to_owned());
    }
    if stored.basis != expected_basis {
        return Err("checkpoint basis does not match row basis_seq".to_owned());
    }
    let expected_batches =
        usize::try_from(expected_basis).map_err(|_| "checkpoint basis overflows usize".to_owned())?;
    if stored.batch_ends.len() != expected_batches || stored.stamps.len() != expected_batches {
        return Err("checkpoint batch metadata length mismatch".to_owned());
    }
    let mut prev_end = 0usize;
    for &end in &stored.batch_ends {
        if end < prev_end || end > stored.facts.len() {
            return Err("checkpoint batch_ends out of order".to_owned());
        }
        prev_end = end;
    }
    if prev_end != stored.facts.len() {
        return Err("checkpoint final batch_end does not match facts length".to_owned());
    }
    for host in &stored.host {
        if host.seq >= expected_basis {
            return Err("checkpoint host record seq exceeds basis".to_owned());
        }
    }

    let mut rosters = HashMap::with_capacity(stored.rosters.len());
    for roster in stored.rosters {
        if roster.readers().is_none() {
            return Err("checkpoint roster entry has no inline readers".to_owned());
        }
        rosters.insert(roster.digest(), roster);
    }

    let mut facts = Vec::with_capacity(stored.facts.len());
    for mut ckpt_fact in stored.facts {
        ckpt_fact.inflate_rosters(&rosters).map_err(|error| error.to_string())?;
        facts.push(ckpt_fact.into_fact());
    }
    match facts.first() {
        Some(Fact::TrajectoryOpened(opening))
            if &opening.trajectory == expected_root
                && opening.deployment == stored.deployment
                && opening.policy_file_key == stored.policy_file_key => {}
        _ => return Err("checkpoint facts do not begin with matching TrajectoryOpened".to_owned()),
    }

    let view = stored.view.into_view(&rosters).map_err(|error| error.to_string())?;
    if view.family() != expected_root || view.position() != expected_basis || view.stamp() != stored.stamp {
        return Err("checkpoint EngineView metadata disagrees with checkpoint Log prefix".to_owned());
    }

    Ok(DecodedCheckpoint {
        policy_file_key: stored.policy_file_key,
        last_batch_digest: stored.last_batch_digest,
        root: stored.root,
        deployment: stored.deployment,
        rosters,
        facts,
        batch_ends: stored.batch_ends,
        stamps: stored.stamps,
        revisions: stored.revisions,
        stamp: stored.stamp,
        basis: stored.basis,
        host: stored.host,
        retained_batch_bytes: stored.retained_batch_bytes,
        folded_payload_bytes: stored.folded_payload_bytes,
        view,
    })
}
