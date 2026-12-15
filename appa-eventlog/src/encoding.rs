//! The stored batch encoding, and the read that rebuilds a [`Log`] from its batches. Both
//! backends store and read the same bytes.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use appa_engine::audience::{Roster, RosterDigest};
use appa_engine::fact::{Fact, TrajectoryOpening};
use appa_engine::profile::{PolicyFileKey, PolicyRevision};
use appa_engine::value::TrajectoryId;

use crate::{HostObservation, HostRecord, Log, LogData, ReadError};

/// One stored batch. Both streams share a position, so an engine decision and the host
/// observation it belongs with are durable together or not at all.
///
/// The encoding is the shape: a batch carrying no host observation is the bare JSON array of
/// its facts, and one carrying an observation is an object with both fields. Nothing sniffs
/// between unrelated payloads — the first token settles which of the two a stored row is.
struct Record {
    facts: Vec<Fact>,
    host: Option<HostObservation>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct HostRow {
    #[serde(default)]
    facts: Vec<Fact>,
    host: HostObservation,
}

#[derive(serde::Serialize)]
struct HostRowRef<'a> {
    facts: &'a [Fact],
    host: &'a HostObservation,
}

pub(crate) fn encode(facts: &[Fact], host: Option<&HostObservation>) -> Vec<u8> {
    let expectation = "records serialize: every field is a serde type with no float or map key";
    match host {
        None => serde_json::to_vec(facts).expect(expectation),
        Some(host) => serde_json::to_vec(&HostRowRef { facts, host }).expect(expectation),
    }
}

/// `facts` as a batch after `based_on` stores them: a member list the log already holds, or
/// that an earlier record of the batch carries, is written by digest alone.
///
/// A list shorter than its reference stays inline. A fact naming a list by digest that
/// neither the log nor an earlier record of the batch holds is refused: its family would
/// not read back.
pub(crate) fn encode_after(
    based_on: &Log,
    facts: &[Fact],
    host: Option<&HostObservation>,
) -> Result<Vec<u8>, UnresolvedRoster> {
    let mut written: HashSet<RosterDigest> = HashSet::new();
    let mut stored: Vec<Cow<'_, Fact>> = Vec::with_capacity(facts.len());
    for fact in facts {
        let rosters = fact
            .pinned_evidence()
            .map(|evidence| {
                evidence
                    .sources
                    .iter()
                    .map(|claims| &claims.members)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let mut by_digest = Vec::new();
        for (index, roster) in rosters.into_iter().enumerate() {
            let held = based_on.data.rosters.contains_key(&roster.digest()) || written.contains(&roster.digest());
            match roster.readers() {
                None if held => {}
                None => return Err(UnresolvedRoster),
                Some(readers) if held && encoded_len(readers) > REFERENCE_LEN => by_digest.push(index),
                Some(_) => {
                    written.insert(roster.digest());
                }
            }
        }
        if by_digest.is_empty() {
            stored.push(Cow::Borrowed(fact));
            continue;
        }
        let mut fact = fact.clone();
        let evidence = fact
            .audience_evidence_mut()
            .expect("a fact with pinned rosters has mutable evidence");
        for (index, roster) in evidence.rosters_mut().enumerate() {
            if by_digest.contains(&index) {
                *roster = roster.by_digest();
            }
        }
        stored.push(Cow::Owned(fact));
    }
    Ok(encode_records(&stored, host))
}

/// A batch named a member list by digest that its family does not hold.
#[derive(Debug)]
pub(crate) struct UnresolvedRoster;

/// The encoded length of `{"same_as":"<64 hex>"}`.
const REFERENCE_LEN: usize = 76;

fn encode_records(facts: &[Cow<'_, Fact>], host: Option<&HostObservation>) -> Vec<u8> {
    #[derive(serde::Serialize)]
    struct Row<'a> {
        facts: &'a [Cow<'a, Fact>],
        host: &'a HostObservation,
    }
    let expectation = "records serialize: every field is a serde type with no float or map key";
    match host {
        None => serde_json::to_vec(facts).expect(expectation),
        Some(host) => serde_json::to_vec(&Row { facts, host }).expect(expectation),
    }
}

impl Log {
    /// Prepare a committed batch for the folded view, sharing member lists with this prefix
    /// and within the batch just as a store read does. The stored facts keep their bodies.
    pub fn folded_tail(&self, facts: &[Fact]) -> Result<Vec<Fact>, ReadError> {
        let mut tail = facts.to_vec();
        share_rosters(&self.data.rosters, &mut HashMap::new(), &mut tail, self.basis())?;
        appa_engine::fact::detach_batch_bodies(&mut tail, self.basis(), appa_engine::value::DETACH_AT);
        Ok(tail)
    }
}

/// Resolve every member list the batch names by digest from the lists the log holds, and
/// share every list it carries inline with an equal one already held. Returns the encoded
/// bytes of the inline lists that became shared, which the log no longer retains.
fn share_rosters(
    prefix: &HashMap<RosterDigest, Roster>,
    rosters: &mut HashMap<RosterDigest, Roster>,
    facts: &mut [Fact],
    seq: u64,
) -> Result<usize, ReadError> {
    let mut shared = 0usize;
    for evidence in facts.iter_mut().filter_map(Fact::audience_evidence_mut) {
        for roster in evidence.rosters_mut() {
            let digest = roster.digest();
            match (prefix.get(&digest).or_else(|| rosters.get(&digest)), roster.readers()) {
                (Some(held), inline) => {
                    if let Some(readers) = inline {
                        shared = shared.saturating_add(encoded_len(readers));
                    }
                    roster.share(held);
                }
                (None, Some(_)) => {
                    rosters.insert(roster.digest(), roster.clone());
                }
                (None, None) => {
                    return Err(ReadError::Undecodable {
                        seq,
                        detail: "a record names a member list the log does not hold".to_string(),
                    });
                }
            }
        }
    }
    Ok(shared)
}

fn encoded_len(readers: &[appa_engine::label::ReaderId]) -> usize {
    readers
        .iter()
        .map(|reader| reader.as_str().len().saturating_add(3))
        .fold(0usize, usize::saturating_add)
}

/// Which of the two shapes the stored row at `seq` is, from its first token. A row that is
/// neither — an older encoding, or bytes this build cannot read — refuses the whole log.
fn decode(seq: u64, bytes: &[u8]) -> Result<Record, ReadError> {
    let undecodable = |error: serde_json::Error| ReadError::Undecodable {
        seq,
        detail: error.to_string(),
    };
    match bytes.iter().find(|byte| !byte.is_ascii_whitespace()) {
        Some(b'[') => serde_json::from_slice(bytes)
            .map(|facts| Record { facts, host: None })
            .map_err(undecodable),
        Some(b'{') => serde_json::from_slice::<HostRow>(bytes)
            .map(|row| Record {
                facts: row.facts,
                host: Some(row.host),
            })
            .map_err(undecodable),
        _ => Err(ReadError::Undecodable {
            seq,
            detail: "it is neither an engine batch nor a host record".to_string(),
        }),
    }
}

#[derive(Debug, thiserror::Error)]
#[error("event sequence contains a gap: expected position {expected}, found {found}")]
pub(crate) struct SequenceGap {
    pub(crate) expected: u64,
    pub(crate) found: i64,
}

/// The batches of rows read in `seq` order from position `first`, refused unless their
/// positions run `first`, `first + 1`, …
pub(crate) fn contiguous_from(first: u64, rows: Vec<(i64, Vec<u8>)>) -> Result<Vec<Vec<u8>>, SequenceGap> {
    rows.into_iter()
        .zip(first..)
        .map(
            |((found, batch), expected)| match u64::try_from(found) == Ok(expected) {
                true => Ok(batch),
                false => Err(SequenceGap { expected, found }),
            },
        )
        .collect()
}

/// The policy file key a log's opening batch names.
pub(crate) fn opening_policy_key(root: &TrajectoryId, first: &[u8]) -> Result<PolicyFileKey, ReadError> {
    Ok(opening(root, first)?.1.policy_file_key)
}

/// The policy file key a log's opening names. A log with no batch is an unknown root.
pub(crate) fn opening_key(root: &TrajectoryId, batches: &[Vec<u8>]) -> Result<PolicyFileKey, ReadError> {
    let Some(first) = batches.first() else {
        return Err(ReadError::UnknownRoot {
            root: root.as_str().to_string(),
        });
    };
    opening_policy_key(root, first)
}

/// A log's opening batch, and the opening record it begins with. An opening that names no
/// deployment is a family opened before policy revisions, which no engine of this build judges:
/// it is refused as [`ReadError::LegacyFamily`], not as bytes this build cannot read.
fn opening(root: &TrajectoryId, bytes: &[u8]) -> Result<(Record, TrajectoryOpening), ReadError> {
    let record = decode(0, bytes).map_err(|error| match legacy_opening(bytes) {
        true => ReadError::LegacyFamily {
            root: root.as_str().to_string(),
        },
        false => error,
    })?;
    match record.facts.first() {
        Some(Fact::TrajectoryOpened(opening)) => {
            let opening = opening.clone();
            Ok((record, opening))
        }
        _ => Err(ReadError::Undecodable {
            seq: 0,
            detail: "the log does not open with a TrajectoryOpened record".to_string(),
        }),
    }
}

/// Whether `bytes` hold an opening record that names no deployment.
fn legacy_opening(bytes: &[u8]) -> bool {
    let Ok(batch) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return false;
    };
    let facts = match &batch {
        serde_json::Value::Array(facts) => facts,
        serde_json::Value::Object(row) => match row.get("facts") {
            Some(serde_json::Value::Array(facts)) => facts,
            _ => return false,
        },
        _ => return false,
    };
    facts
        .first()
        .and_then(|fact| fact.get("TrajectoryOpened"))
        .and_then(serde_json::Value::as_object)
        .is_some_and(|opening| !opening.contains_key("deployment"))
}

/// The policy revision that decided a batch, where its first record carries one: the opening's
/// revision, or the stamp on the `BasisAdvanced` record every decided batch begins with. `None`
/// for a host-only batch.
pub(crate) fn stamp_of(facts: &[Fact]) -> Option<PolicyRevision> {
    match facts.first()? {
        Fact::TrajectoryOpened(TrajectoryOpening { revision, .. }) => Some(*revision),
        Fact::BasisAdvanced { revision, .. } => *revision,
        _ => None,
    }
}

/// Open a root's log from its first batch and the policy file it names: refused unless
/// `policy_file` still hashes to that key.
pub(crate) fn open_log(root: &TrajectoryId, first: &[u8], policy_file: Vec<u8>) -> Result<Log, ReadError> {
    let (mut record, opening) = opening(root, first)?;
    if PolicyFileKey::of(&policy_file) != opening.policy_file_key {
        return Err(ReadError::PolicyFileMismatch {
            key: opening.policy_file_key.as_str().to_string(),
        });
    }
    let mut data = LogData {
        root: root.clone(),
        deployment: opening.deployment,
        facts: Vec::new(),
        batch_ends: Vec::new(),
        stamps: Vec::new(),
        revisions: Default::default(),
        stamp: None,
        basis: 0,
        policy_file,
        host: Vec::new(),
        retained_batch_bytes: 0,
        folded_payload_bytes: 0,
        rosters: HashMap::new(),
    };
    let shared = share_rosters(&HashMap::new(), &mut data.rosters, &mut record.facts, 0)?;
    appa_engine::fact::detach_batch_bodies(&mut record.facts, 0, appa_engine::value::DETACH_AT);
    push(&mut data, record, first.len().saturating_sub(shared));
    Ok(Log {
        data: std::sync::Arc::new(data),
        lineage: None,
        reader: crate::ReaderId::PLAIN,
        checkpoint_basis: 0,
        checkpoint_view: None,
        #[cfg(feature = "postgres")]
        postgres_tip: None,
    })
}

/// Decode one batch onto `log` at its current basis, detaching large eligible bodies so
/// in-memory logs and views stay bounded.
pub(crate) fn push_batch(log: &mut Log, batch: &[u8]) -> Result<(), ReadError> {
    let data = std::sync::Arc::make_mut(&mut log.data);
    let mut record = decode(data.basis, batch)?;
    let shared = share_rosters(&HashMap::new(), &mut data.rosters, &mut record.facts, data.basis)?;
    appa_engine::fact::detach_batch_bodies(&mut record.facts, data.basis, appa_engine::value::DETACH_AT);
    push(data, record, batch.len().saturating_sub(shared));
    Ok(())
}

/// Decode one batch inline and extract the verified text of the detachable body at `fact`.
pub(crate) fn decode_body(
    seq: u64,
    batch: &[u8],
    fact: u32,
    expected: appa_engine::value::RawResultDigest,
) -> Result<std::sync::Arc<str>, ReadError> {
    let record = decode(seq, batch)?;
    let Some(entry) = record.facts.get(fact as usize) else {
        return Err(ReadError::DetachedBody {
            seq,
            fact,
            reason: crate::DetachedBodyReason::WrongFact,
        });
    };
    let Some(body) = entry.detachable_body() else {
        return Err(ReadError::DetachedBody {
            seq,
            fact,
            reason: crate::DetachedBodyReason::WrongFact,
        });
    };
    if body.digest() != expected {
        return Err(ReadError::DetachedBody {
            seq,
            fact,
            reason: crate::DetachedBodyReason::Mismatch,
        });
    }
    body.text_arc().map_err(|_| ReadError::DetachedBody {
        seq,
        fact,
        reason: crate::DetachedBodyReason::WrongFact,
    })
}

/// A root's log decoded onto the policy file its opening names: refused unless `policy_file`
/// still hashes to that key.
pub(crate) fn decoded(root: &TrajectoryId, batches: Vec<Vec<u8>>, policy_file: Vec<u8>) -> Result<Log, ReadError> {
    let mut batches = batches.into_iter();
    let Some(first) = batches.next() else {
        return Err(ReadError::UnknownRoot {
            root: root.as_str().to_string(),
        });
    };
    let mut log = open_log(root, &first, policy_file)?;
    for batch in batches {
        push_batch(&mut log, &batch)?;
    }
    Ok(log)
}

/// Decode the batches that follow `log` in its root's log onto it, in order. Only the new
/// batches are decoded: a batch never changes once it is accepted.
pub(crate) fn extend(log: &mut Log, batches: Vec<Vec<u8>>) -> Result<(), ReadError> {
    for batch in batches {
        push_batch(log, &batch)?;
    }
    Ok(())
}

/// Fold one decoded batch onto `log`.
fn push(log: &mut LogData, record: Record, raw_batch_len: usize) {
    let detached_bytes: usize = record
        .facts
        .iter()
        .filter_map(Fact::detachable_body)
        .filter(|body| body.is_detached())
        .map(|body| usize::try_from(body.len()).unwrap_or(usize::MAX))
        .fold(0usize, usize::saturating_add);
    let payload = raw_batch_len.saturating_sub(detached_bytes);
    log.retained_batch_bytes = log.retained_batch_bytes.saturating_add(payload);
    if !record.facts.is_empty() {
        log.folded_payload_bytes = log.folded_payload_bytes.saturating_add(payload);
    }
    let stamp = stamp_of(&record.facts);
    if let Some(stamp) = stamp {
        log.revisions.insert(stamp);
        log.stamp = Some(stamp);
    }
    log.stamps.push(stamp);
    log.facts.extend(record.facts);
    log.batch_ends.push(log.facts.len());
    if let Some(observation) = record.host {
        match observation {
            HostObservation::ProposalCalls {
                trajectory,
                batch,
                calls,
            } => {
                for (position, call) in calls.into_iter().enumerate() {
                    let observation = call.into_observation(trajectory.clone(), batch.clone());
                    log.host.push(HostRecord {
                        seq: log.basis,
                        position,
                        observation,
                    });
                }
            }
            observation => log.host.push(HostRecord {
                seq: log.basis,
                position: 0,
                observation,
            }),
        }
    }
    log.basis += 1;
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use appa_engine::value::DispatchId;
    use appa_runtime_api::{Ruling, SpawnNaming};

    use appa_engine::label::{Audience, Label, Trust};
    use appa_engine::registry::TrustChain;

    use super::*;
    use crate::tests::{observed, punctuation, root};
    use crate::{
        AheadAttempt, AheadOutcome, DeclaredArguments, EndKind, HostActor, InvocationNonce, LabelSpelling, SpentVouch,
        StoredLabel,
    };

    /// One observation of every kind, in declaration order, so a golden covers each wire tag.
    fn golden_observations() -> Vec<HostObservation> {
        let actor = HostActor {
            root: root(),
            child: Some(TrajectoryId::new("cc:child")),
        };
        vec![
            observed(root().as_str(), "demo"),
            HostObservation::CallBound {
                trajectory: root(),
                call_id: "toolu_1".to_string(),
                dispatch: DispatchId::new(
                    root(),
                    serde_json::from_value(serde_json::json!("ab".repeat(32))).expect("a digest decodes"),
                    7,
                ),
                prompt: Some("prompt-1".to_string()),
                ahead: None,
                naming: SpawnNaming::Unnamed,
            },
            HostObservation::CallSettled {
                trajectory: root(),
                call_id: "toolu_1".to_string(),
            },
            HostObservation::CallDenied {
                trajectory: root(),
                call_id: "toolu_2".to_string(),
                batch: "cd".repeat(32),
                ahead: None,
            },
            HostObservation::Vouched {
                actor: actor.clone(),
                key: "offer:one".to_string(),
                ruling: Some(Ruling::Approve),
            },
            HostObservation::Claimed {
                actor: actor.clone(),
                key: "offer:one".to_string(),
                until: SystemTime::UNIX_EPOCH + std::time::Duration::new(1_700_000_000, 5),
            },
            HostObservation::Released {
                actor: actor.clone(),
                key: "offer:one".to_string(),
            },
            HostObservation::PromptSeen { actor: actor.clone() },
            HostObservation::PromptSettled {
                actor: HostActor {
                    root: root(),
                    child: None,
                },
            },
            HostObservation::TurnEnded {
                actor: actor.clone(),
                end_kind: EndKind::Boundary,
            },
            HostObservation::AheadDeclared {
                actor,
                attempt: AheadAttempt::McpCall("toolu_3".to_string()),
                arguments: DeclaredArguments {
                    label: Some(LabelSpelling {
                        trust: Some("trusted".to_string()),
                        audience: None,
                    }),
                    return_schema: Some(serde_json::json!({ "type": "string" })),
                    no_return: false,
                },
                label: stored_label(),
                spends: Some(SpentVouch {
                    key: "call:one".to_string(),
                }),
            },
            HostObservation::AheadReserved {
                trajectory: root(),
                attempt: AheadAttempt::Vouch(4),
                invocation: InvocationNonce(0xabc),
            },
            HostObservation::AheadSettled {
                trajectory: root(),
                attempt: AheadAttempt::Host("remedy:op".to_string()),
                outcome: AheadOutcome::Applied,
            },
        ]
    }

    fn stored_label() -> StoredLabel {
        StoredLabel::named(
            &Label::new(Trust::new(1), Audience::public()),
            &TrustChain::new(vec!["suspicious".to_string(), "trusted".to_string()]),
        )
    }

    /// The stored batch bytes are a persisted format: every host observation kind, the bare
    /// fact array, and an observation with no facts, byte for byte.
    #[test]
    fn stored_batch_bytes_are_frozen() {
        let facts = r#"[{"Boundary":{"trajectory":"cc:root","kind":"VoidReturn"}}]"#;
        let hosts = [
            r#"{"kind":"inventory","actor":"cc:root","adapter":"kagent","inventory":{"tools":[{"name":"read","tool":"mcp:demo/read"}],"sources":[]}}"#,
            r#"{"kind":"call_bound","trajectory":"cc:root","call_id":"toolu_1","dispatch":{"trajectory":"cc:root","digest":"abababababababababababababababababababababababababababababababab","occurrence":7},"prompt":"prompt-1"}"#,
            r#"{"kind":"call_settled","trajectory":"cc:root","call_id":"toolu_1"}"#,
            r#"{"kind":"call_denied","trajectory":"cc:root","call_id":"toolu_2","batch":"cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd"}"#,
            r#"{"kind":"vouched","actor":{"root":"cc:root","child":"cc:child"},"key":"offer:one","ruling":"approve"}"#,
            r#"{"kind":"claimed","actor":{"root":"cc:root","child":"cc:child"},"key":"offer:one","until":{"secs_since_epoch":1700000000,"nanos_since_epoch":5}}"#,
            r#"{"kind":"released","actor":{"root":"cc:root","child":"cc:child"},"key":"offer:one"}"#,
            r#"{"kind":"prompt_seen","actor":{"root":"cc:root","child":"cc:child"}}"#,
            r#"{"kind":"prompt_settled","actor":{"root":"cc:root","child":null}}"#,
            r#"{"kind":"turn_ended","actor":{"root":"cc:root","child":"cc:child"}}"#,
            r#"{"kind":"ahead_declared","actor":{"root":"cc:root","child":"cc:child"},"attempt":{"mcp_call":"toolu_3"},"arguments":{"label":{"trust":"trusted","audience":null},"return_schema":{"type":"string"}},"label":LABEL,"spends":{"key":"call:one"}}"#,
            r#"{"kind":"ahead_reserved","trajectory":"cc:root","attempt":{"vouch":4},"invocation":"00000000000000000000000000000abc"}"#,
            r#"{"kind":"ahead_settled","trajectory":"cc:root","attempt":{"host":"remedy:op"},"outcome":"applied"}"#,
        ];
        let observations = golden_observations();
        assert_eq!(observations.len(), hosts.len());

        let bare = encode(&punctuation(), None);
        assert_eq!(String::from_utf8(bare.clone()).unwrap(), facts);
        assert!(matches!(decode(0, &bare), Ok(Record { facts, host: None }) if facts == punctuation()));

        let label = serde_json::to_string(&stored_label()).expect("a label serializes");
        for (observation, host) in observations.iter().zip(hosts) {
            let host = host.replace("LABEL", &label);
            let host = host.as_str();
            let with_facts = encode(&punctuation(), Some(observation));
            assert_eq!(
                String::from_utf8(with_facts.clone()).unwrap(),
                format!(r#"{{"facts":{facts},"host":{host}}}"#)
            );
            assert!(matches!(
                decode(0, &with_facts),
                Ok(Record { facts, host: Some(decoded) }) if facts == punctuation() && &decoded == observation
            ));
            let alone = encode(&[], Some(observation));
            assert_eq!(
                String::from_utf8(alone.clone()).unwrap(),
                format!(r#"{{"facts":[],"host":{host}}}"#)
            );
            assert!(matches!(
                decode(0, &alone),
                Ok(Record { facts, host: Some(decoded) }) if facts.is_empty() && &decoded == observation
            ));
        }
    }

    /// The spellings the frozen goldens leave at their defaults: a housekeeping end, a first
    /// record that took a declaration, a declaration that spent no vouch, and every attempt and
    /// outcome. Each round-trips byte for byte.
    #[test]
    fn ahead_spellings_round_trip() {
        let actor = HostActor {
            root: root(),
            child: None,
        };
        let dispatch = DispatchId::new(
            root(),
            serde_json::from_value(serde_json::json!("ab".repeat(32))).expect("a digest decodes"),
            7,
        );
        let label = serde_json::to_string(&stored_label()).expect("a label serializes");
        let mut cases = vec![
            (
                HostObservation::TurnEnded {
                    actor: actor.clone(),
                    end_kind: EndKind::Housekeeping,
                },
                r#"{"kind":"turn_ended","actor":{"root":"cc:root","child":null},"end_kind":"housekeeping"}"#.to_string(),
            ),
            (
                HostObservation::CallBound {
                    trajectory: root(),
                    call_id: "toolu_1".to_string(),
                    dispatch: dispatch.clone(),
                    prompt: None,
                    ahead: Some(AheadAttempt::McpCall("toolu_0".to_string())),
                    naming: SpawnNaming::Unnamed,
                },
                format!(
                    r#"{{"kind":"call_bound","trajectory":"cc:root","call_id":"toolu_1","dispatch":{{"trajectory":"cc:root","digest":"{}","occurrence":7}},"ahead":{{"mcp_call":"toolu_0"}}}}"#,
                    "ab".repeat(32)
                ),
            ),
            // A named spawn's record spells its naming; an unnamed one's, written before the
            // field existed or after, spells none and decodes as unnamed.
            (
                HostObservation::CallBound {
                    trajectory: root(),
                    call_id: "toolu_2".to_string(),
                    dispatch: dispatch.clone(),
                    prompt: None,
                    ahead: None,
                    naming: SpawnNaming::Named,
                },
                format!(
                    r#"{{"kind":"call_bound","trajectory":"cc:root","call_id":"toolu_2","dispatch":{{"trajectory":"cc:root","digest":"{}","occurrence":7}},"naming":"named"}}"#,
                    "ab".repeat(32)
                ),
            ),
            (
                HostObservation::CallDenied {
                    trajectory: root(),
                    call_id: "toolu_2".to_string(),
                    batch: "cd".to_string(),
                    ahead: Some(AheadAttempt::Host("remedy:op".to_string())),
                },
                r#"{"kind":"call_denied","trajectory":"cc:root","call_id":"toolu_2","batch":"cd","ahead":{"host":"remedy:op"}}"#
                    .to_string(),
            ),
            (
                HostObservation::AheadDeclared {
                    actor,
                    attempt: AheadAttempt::Vouch(9),
                    arguments: DeclaredArguments::default(),
                    label: stored_label(),
                    spends: None,
                },
                format!(
                    r#"{{"kind":"ahead_declared","actor":{{"root":"cc:root","child":null}},"attempt":{{"vouch":9}},"arguments":{{"label":null,"return_schema":null}},"label":{label}}}"#
                ),
            ),
        ];
        for (outcome, spelled) in [
            (AheadOutcome::Applied, "applied"),
            (AheadOutcome::FanOut, "fan_out"),
            (AheadOutcome::Lapsed, "lapsed"),
            (AheadOutcome::Unfit, "unfit"),
            (AheadOutcome::Ended, "ended"),
        ] {
            cases.push((
                HostObservation::AheadSettled {
                    trajectory: root(),
                    attempt: AheadAttempt::Vouch(1),
                    outcome,
                },
                format!(
                    r#"{{"kind":"ahead_settled","trajectory":"cc:root","attempt":{{"vouch":1}},"outcome":"{spelled}"}}"#
                ),
            ));
        }
        for (observation, host) in cases {
            let alone = encode(&[], Some(&observation));
            assert_eq!(
                String::from_utf8(alone.clone()).unwrap(),
                format!(r#"{{"facts":[],"host":{host}}}"#)
            );
            assert!(matches!(
                decode(0, &alone),
                Ok(Record { host: Some(decoded), .. }) if decoded == observation
            ));
        }
    }

    /// A declaration names the key a retry of its attempt finds it by, and the records that
    /// take or settle one name none.
    #[test]
    fn a_declaration_names_its_attempts_key() {
        for (attempt, key) in [
            (
                AheadAttempt::Host("remedy:op".to_string()),
                "ahead-attempt:host:remedy:op",
            ),
            (
                AheadAttempt::McpCall("toolu_3".to_string()),
                "ahead-attempt:mcp:toolu_3",
            ),
            (AheadAttempt::Vouch(4), "ahead-attempt:vouch:4"),
        ] {
            let declared = HostObservation::AheadDeclared {
                actor: HostActor {
                    root: root(),
                    child: None,
                },
                attempt: attempt.clone(),
                arguments: DeclaredArguments::default(),
                label: stored_label(),
                spends: None,
            };
            assert_eq!(declared.key().as_deref(), Some(key));
            let settled = HostObservation::AheadSettled {
                trajectory: root(),
                attempt: attempt.clone(),
                outcome: AheadOutcome::Ended,
            };
            let reserved = HostObservation::AheadReserved {
                trajectory: root(),
                attempt,
                invocation: InvocationNonce(1),
            };
            assert_eq!((settled.key(), reserved.key()), (None, None));
        }
    }

    /// Decode settles the shape on the first non-whitespace byte, and an object may omit
    /// its facts.
    #[test]
    fn decode_dispatches_on_the_first_non_whitespace_byte() {
        let facts = r#"[{"Boundary":{"trajectory":"cc:root","kind":"VoidReturn"}}]"#;
        let host = r#"{"kind":"prompt_seen","actor":{"root":"cc:root","child":null}}"#;
        let seen = HostObservation::PromptSeen {
            actor: HostActor {
                root: root(),
                child: None,
            },
        };
        assert!(matches!(
            decode(0, format!(" \n\t{facts}").as_bytes()),
            Ok(Record { facts, host: None }) if facts == punctuation()
        ));
        assert!(matches!(
            decode(0, format!("\r\n {{\"host\":{host}}}").as_bytes()),
            Ok(Record { facts, host: Some(decoded) }) if facts.is_empty() && decoded == seen
        ));
        for row in [b"".as_slice(), b"   ", br#""text""#, b"42", b"null"] {
            assert!(
                matches!(decode(3, row), Err(ReadError::Undecodable { seq: 3, .. })),
                "{}",
                String::from_utf8_lossy(row)
            );
        }
    }

    /// A batch that does not decode is refused under its own position in the root's log.
    #[test]
    fn an_undecodable_batch_is_refused_at_its_position() {
        let batches = vec![
            encode(&crate::tests::opening(&root()), None),
            encode(&punctuation(), None),
            b"not json at all".to_vec(),
        ];
        assert!(matches!(
            decoded(&root(), batches, crate::tests::POLICY.as_bytes().to_vec()),
            Err(ReadError::Undecodable { seq: 2, .. })
        ));
    }

    fn roster(count: usize) -> Vec<appa_engine::label::ReaderId> {
        (0..count)
            .map(|i| appa_engine::label::ReaderId::new(format!("member-{i}@corp.example")))
            .collect()
    }

    fn ruling(readers: &[appa_engine::label::ReaderId]) -> Fact {
        Fact::Ruling {
            trajectory: root(),
            dispatch: DispatchId::new(
                root(),
                serde_json::from_value(serde_json::json!("ab".repeat(32))).expect("a digest decodes"),
                0,
            ),
            plan: appa_engine::plan::PlanId::new(0),
            authority: appa_engine::names::AuthorityName::new("reviewer"),
            covers: vec![],
            reviewed: appa_engine::execute::AuthorityReview {
                tool: appa_engine::value::ToolName::new("note"),
                trajectory_label: Label::new(Trust::new(1), Audience::public()),
            },
            evidence: appa_engine::audience::AudienceEvidence {
                sources: vec![appa_engine::audience::SourceClaims {
                    provider: "corp".to_string(),
                    selector: "members".to_string(),
                    members: readers.to_vec().into(),
                }],
                lookups: vec![],
            },
        }
    }

    fn opened_log() -> Log {
        open_log(
            &root(),
            &encode(&crate::tests::opening(&root()), None),
            crate::tests::POLICY.as_bytes().to_vec(),
        )
        .expect("the opening decodes")
    }

    fn mentions(bytes: &[u8], reader: &appa_engine::label::ReaderId) -> usize {
        String::from_utf8_lossy(bytes).matches(reader.as_str()).count()
    }

    fn shared_readers(fact: &Fact) -> std::sync::Arc<[appa_engine::label::ReaderId]> {
        let mut fact = fact.clone();
        let evidence = fact.audience_evidence_mut().expect("a ruling pins evidence");
        let roster = evidence.rosters_mut().next().expect("the ruling pins one roster");
        std::sync::Arc::clone(roster.readers().expect("a decoded roster is resolved"))
    }

    #[test]
    fn a_family_stores_each_member_list_once_and_reads_it_back_whole() {
        let members = roster(500);
        let mut log = opened_log();
        let first = encode_after(&log, &[ruling(&members), ruling(&members)], None).expect("the batch encodes");
        assert_eq!(mentions(&first, &members[0]), 1, "a batch writes a repeated list once");
        push_batch(&mut log, &first).expect("the first batch decodes");
        let second = encode_after(&log, &[ruling(&members)], None).expect("the batch encodes");
        assert_eq!(
            mentions(&second, &members[0]),
            0,
            "a later batch names a held list by digest"
        );
        push_batch(&mut log, &second).expect("the second batch decodes");

        let rulings = &log.facts()[log.facts().len() - 3..];
        assert!(rulings.iter().all(|fact| *fact == ruling(&members)));
        let readers = shared_readers(&rulings[0]);
        assert_eq!(&*readers, members.as_slice());
        assert!(
            rulings
                .iter()
                .all(|fact| std::sync::Arc::ptr_eq(&shared_readers(fact), &readers))
        );
    }

    #[test]
    fn a_committed_tail_shares_member_lists_with_the_prefix_and_within_the_batch() {
        let members = roster(500);
        let new_members = roster(501);
        let mut log = opened_log();
        push_batch(&mut log, &encode(&[ruling(&members)], None)).unwrap();
        let prefix = shared_readers(log.facts().last().unwrap());
        let tail = log
            .folded_tail(&[ruling(&members), ruling(&new_members), ruling(&new_members)])
            .unwrap();
        assert!(std::sync::Arc::ptr_eq(&prefix, &shared_readers(&tail[0])));
        assert!(std::sync::Arc::ptr_eq(
            &shared_readers(&tail[1]),
            &shared_readers(&tail[2])
        ));
    }

    #[test]
    fn inline_copies_an_earlier_build_wrote_are_shared_and_charged_once() {
        let members = roster(500);
        let copies = encode(&[ruling(&members), ruling(&members), ruling(&members)], None);
        let mut log = opened_log();
        let before = log.retained_bytes();
        push_batch(&mut log, &copies).expect("inline copies decode");

        let readers = shared_readers(log.facts().last().expect("the batch landed"));
        let rulings = &log.facts()[log.facts().len() - 3..];
        assert!(
            rulings
                .iter()
                .all(|fact| std::sync::Arc::ptr_eq(&shared_readers(fact), &readers))
        );
        assert!(
            log.retained_bytes() - before < copies.len() / 2,
            "only one copy of the list counts toward the retained bytes"
        );
    }

    fn by_digest(fact: &Fact) -> Fact {
        let mut fact = fact.clone();
        let evidence = fact.audience_evidence_mut().expect("a ruling pins evidence");
        for roster in evidence.rosters_mut() {
            *roster = roster.by_digest();
        }
        fact
    }

    #[test]
    fn a_record_naming_a_list_the_family_never_stored_refuses_the_read() {
        let mut log = opened_log();
        let dangling = encode(&[by_digest(&ruling(&roster(500)))], None);
        assert!(matches!(
            push_batch(&mut log, &dangling),
            Err(ReadError::Undecodable { seq: 1, .. })
        ));
    }

    #[test]
    fn a_batch_naming_a_list_its_family_does_not_hold_is_refused() {
        let log = opened_log();
        assert!(encode_after(&log, &[by_digest(&ruling(&roster(500)))], None).is_err());
    }

    #[test]
    fn a_list_shorter_than_its_reference_stays_inline() {
        let members = roster(1);
        let mut log = opened_log();
        let first = encode_after(&log, &[ruling(&members)], None).expect("the batch encodes");
        push_batch(&mut log, &first).expect("the first batch decodes");
        let second = encode_after(&log, &[ruling(&members)], None).expect("the batch encodes");
        assert_eq!(mentions(&second, &members[0]), 1);
    }

    /// Stored references must keep resolving after an upgrade: the digest of a list is frozen.
    #[test]
    fn a_stored_reference_resolves_by_its_frozen_digest() {
        let members = [
            appa_engine::label::ReaderId::new("a@corp.example"),
            appa_engine::label::ReaderId::new("b@corp.example"),
        ];
        let inline = serde_json::to_string(&ruling(&members)).expect("a ruling serializes");
        let reference = inline.replace(
            r#"["a@corp.example","b@corp.example"]"#,
            r#"{"same_as":"c5b90a37fce004bc613b74b193b9ca01154ff040f55ddefe399386cb8204aaeb"}"#,
        );
        assert_ne!(inline, reference, "the fixture names the list by digest");
        let mut log = opened_log();
        push_batch(&mut log, format!("[{inline}]").as_bytes()).expect("the inline list decodes");
        push_batch(&mut log, format!("[{reference}]").as_bytes()).expect("the frozen digest resolves");
        assert_eq!(log.facts().last(), Some(&ruling(&members)));
    }
}
