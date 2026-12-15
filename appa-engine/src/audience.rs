//! Audience sources and the primitive evidence a decision pins.
//!
//! A symbolic audience resolves through registered **audience sources** (one per provider,
//! shipped by batteries). A source reports each member as a reader: the address the
//! provider verified for that account, or the provider-qualified id. The record pins the
//! PRIMITIVES — per-selector member answers and per-member lookups. Union, principal
//! substitution, and the `within` closure are computed deterministically from those primitives
//! by each act that reads them, so cross-audience invariants (`@finance ⊆ internal`) hold by
//! construction. Replay reads the pins a record carries and decides nothing from them.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::label::{ChainAudience, Expansions, GroupRef, ReaderId, SymbolicAtom, address_parts};
use crate::names::{GroupName, ProviderName};

/// One selector's validated answer from its provider's source, as the record pins it. Each
/// member is the reader the source reports: an address or a `<provider>:<id>` under the
/// source's own provider — the one shape rule, applied by [`AudienceRegistry::expansions`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceClaims {
    pub provider: String,
    pub selector: String,
    pub members: Roster,
}

/// The digest of one member list, in order: two rosters are equal exactly when their digests are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RosterDigest(#[serde(with = "crate::hex32")] [u8; 32]);

impl RosterDigest {
    fn of(readers: &[ReaderId]) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(b"appa/roster/v1");
        for reader in readers {
            hasher.update((reader.as_str().len() as u64).to_be_bytes());
            hasher.update(reader.as_str().as_bytes());
        }
        RosterDigest(hasher.finalize().into())
    }
}

/// One selector's member list, shared by every record that pins the same answer. A stored
/// log writes a list once per family and names it by digest after that
/// ([`Roster::by_digest`]); decoding the log resolves every such name before the engine
/// reads the record, so the engine only meets an unresolved roster in evidence that did not
/// come through a log, and refuses it.
#[derive(Clone, Debug)]
pub struct Roster {
    digest: RosterDigest,
    readers: Option<Arc<[ReaderId]>>,
}

impl Roster {
    pub fn new(readers: Vec<ReaderId>) -> Self {
        Self::shared(readers.into())
    }

    pub fn shared(readers: Arc<[ReaderId]>) -> Self {
        Roster {
            digest: RosterDigest::of(&readers),
            readers: Some(readers),
        }
    }

    pub fn digest(&self) -> RosterDigest {
        self.digest
    }

    /// The members in the source's order; `None` for a roster stored by digest alone.
    pub fn readers(&self) -> Option<&Arc<[ReaderId]>> {
        self.readers.as_ref()
    }

    /// Take `held`'s list when it is this roster's: the resolution of a roster stored by
    /// digest, or one shared copy for equal lists.
    pub fn share(&mut self, held: &Roster) {
        if held.digest == self.digest && held.readers.is_some() {
            self.readers.clone_from(&held.readers);
        }
    }

    /// This roster named by its digest alone, as a stored record writes a list its log
    /// already holds.
    pub fn by_digest(&self) -> Roster {
        Roster {
            digest: self.digest,
            readers: None,
        }
    }
}

impl From<Vec<ReaderId>> for Roster {
    fn from(readers: Vec<ReaderId>) -> Self {
        Roster::new(readers)
    }
}

impl FromIterator<ReaderId> for Roster {
    fn from_iter<I: IntoIterator<Item = ReaderId>>(readers: I) -> Self {
        Roster::new(readers.into_iter().collect())
    }
}

impl PartialEq for Roster {
    /// An unresolved roster equals no resolved one, so it can never stand in for a pinned list.
    fn eq(&self, other: &Self) -> bool {
        self.digest == other.digest && self.readers.is_some() == other.readers.is_some()
    }
}

impl Eq for Roster {}

const BY_DIGEST: &str = "same_as";

impl Serialize for Roster {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match &self.readers {
            Some(readers) => readers.serialize(serializer),
            None => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry(BY_DIGEST, &self.digest)?;
                map.end()
            }
        }
    }
}

/// A stored roster is either its member array or `{"same_as": <digest>}`, told apart by the
/// first token so a large list decodes straight into readers.
struct RosterVisitor;

impl<'de> serde::de::Visitor<'de> for RosterVisitor {
    type Value = Roster;

    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("a member array or an object naming a stored member list")
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Roster, A::Error> {
        let mut readers = Vec::with_capacity(seq.size_hint().unwrap_or(0));
        while let Some(reader) = seq.next_element::<ReaderId>()? {
            readers.push(reader);
        }
        Ok(Roster::new(readers))
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Roster, A::Error> {
        use serde::de::Error;
        let digest = match map.next_key::<String>()? {
            Some(key) if key == BY_DIGEST => map.next_value::<RosterDigest>()?,
            Some(key) => return Err(A::Error::unknown_field(&key, &[BY_DIGEST])),
            None => return Err(A::Error::missing_field(BY_DIGEST)),
        };
        if let Some(key) = map.next_key::<String>()? {
            return Err(A::Error::unknown_field(&key, &[BY_DIGEST]));
        }
        Ok(Roster { digest, readers: None })
    }
}

impl<'de> Deserialize<'de> for Roster {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(RosterVisitor)
    }
}

/// One member lookup's pinned answer: the principal the answering entry reports for one
/// qualified reader, or `None` when it does not know the member — a definitive answer that
/// leaves the reader as written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberLookup {
    /// The member's own provider — the pin key, whichever entry answered.
    pub provider: String,
    /// The provider-qualified reader that was looked up, e.g. `slack:U012345`.
    pub member: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub principal: Option<ReaderId>,
}

/// The primitive audience evidence one operation pins: everything its expansions are
/// recomputed from. Duplicate or malformed entries never validate, and after the act's
/// decision runs, every entry must be an inherited pin or answer an ask the operation
/// actually made ([`AudienceRegistry::only_requested`]) — evidence cannot be pre-loaded for
/// asks nobody made. The live act holds it to that; replay reads the pins a record carries.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudienceEvidence {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<SourceClaims>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lookups: Vec<MemberLookup>,
}

impl AudienceEvidence {
    pub fn is_empty(&self) -> bool {
        self.sources.is_empty() && self.lookups.is_empty()
    }

    pub fn rosters_mut(&mut self) -> impl Iterator<Item = &mut Roster> {
        self.sources.iter_mut().map(|claims| &mut claims.members)
    }

    /// Does this evidence carry every entry of `other`? An operation may extend what an
    /// earlier record pinned, never contradict or drop it.
    pub(crate) fn contains(&self, other: &AudienceEvidence) -> bool {
        // Indexed by key once, so a large roster repeated per released sibling costs no
        // pairwise scan.
        fn covers<'e, T: PartialEq, K: Ord>(held: &'e [T], wanted: &[T], key: impl Fn(&T) -> K) -> bool {
            let mut index: BTreeMap<K, Vec<&'e T>> = BTreeMap::new();
            for entry in held {
                index.entry(key(entry)).or_default().push(entry);
            }
            wanted
                .iter()
                .all(|entry| index.get(&key(entry)).is_some_and(|held| held.contains(&entry)))
        }
        self == other
            || (covers(&self.sources, &other.sources, |claims| {
                (claims.provider.clone(), claims.selector.clone())
            }) && covers(&self.lookups, &other.lookups, |lookup| {
                (lookup.provider.clone(), lookup.member.clone())
            }))
    }

    /// An earlier record's pins with this act's answers filling only the keys they leave
    /// unanswered: how that record is judged by an act that does not continue it. Nothing is
    /// contradicted, since a pinned key never reads this act's answer.
    pub(crate) fn beneath(&self, pinned: &AudienceEvidence) -> AudienceEvidence {
        // Pinned keys indexed once: a repeat merges its batch beneath every offered sibling's pins.
        let sources: BTreeSet<(&str, &str)> = pinned
            .sources
            .iter()
            .map(|claims| (claims.provider.as_str(), claims.selector.as_str()))
            .collect();
        let lookups: BTreeSet<(&str, &str)> = pinned
            .lookups
            .iter()
            .map(|lookup| (lookup.provider.as_str(), lookup.member.as_str()))
            .collect();
        let mut merged = pinned.clone();
        merged.sources.extend(
            self.sources
                .iter()
                .filter(|claims| !sources.contains(&(claims.provider.as_str(), claims.selector.as_str())))
                .cloned(),
        );
        merged.lookups.extend(
            self.lookups
                .iter()
                .filter(|lookup| !lookups.contains(&(lookup.provider.as_str(), lookup.member.as_str())))
                .cloned(),
        );
        merged
    }

    /// This act's evidence read under an earlier record's pins: the pinned entries come
    /// first, an answer restating a pin is that one entry, and an answer for a key the pins
    /// hold with different content is a contradiction the operation refuses. Nothing here
    /// dedups the act's own entries: two answers for one key stay two, for validation to
    /// refuse. A chain of operations over one value reads each primitive under one answer.
    pub fn inheriting(&self, pinned: &AudienceEvidence) -> Result<AudienceEvidence, EvidenceRefusal> {
        let mut merged = pinned.clone();
        for claims in &self.sources {
            let held = pinned
                .sources
                .iter()
                .find(|entry| entry.provider == claims.provider && entry.selector == claims.selector);
            match held {
                None => merged.sources.push(claims.clone()),
                Some(entry) if entry == claims => {}
                Some(_) => return Err(EvidenceRefusal::ContradictedPin { entry: claims.entry() }),
            }
        }
        for lookup in &self.lookups {
            let held = pinned
                .lookups
                .iter()
                .find(|entry| entry.provider == lookup.provider && entry.member == lookup.member);
            match held {
                None => merged.lookups.push(lookup.clone()),
                Some(entry) if entry == lookup => {}
                Some(_) => return Err(EvidenceRefusal::ContradictedPin { entry: lookup.entry() }),
            }
        }
        Ok(merged)
    }
}

impl SourceClaims {
    /// The entry as a refusal names it.
    fn entry(&self) -> String {
        format!("source {}:{}", self.provider, self.selector)
    }
}

impl MemberLookup {
    /// The entry as a refusal names it.
    fn entry(&self) -> String {
        format!("lookup {}", self.member)
    }
}

/// Why pinned audience evidence is not admissible.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EvidenceRefusal {
    #[error("two answers for selector {provider}:{selector} in one operation")]
    DuplicateSelector { provider: String, selector: String },
    #[error("two lookups for member {member} in one operation")]
    DuplicateLookup { member: String },
    #[error(
        "selector {provider}:{selector} reports member {id:?}, which is neither an address nor a {provider}-qualified id"
    )]
    MalformedMember {
        provider: String,
        selector: String,
        id: String,
    },
    #[error("lookup under provider {provider} answers for member {member:?} outside that namespace")]
    ForeignLookup { provider: String, member: String },
    #[error(
        "the lookup of member {member:?} names principal {principal:?}, which is neither an address nor a {provider}-qualified id"
    )]
    MalformedPrincipal {
        provider: String,
        member: String,
        principal: String,
    },
    #[error("selector {provider}:{selector} reports member {id:?} twice in one answer")]
    DuplicateMember {
        provider: String,
        selector: String,
        id: String,
    },
    #[error("the member list of {provider}:{selector} is named by digest but not resolved")]
    UnresolvedRoster { provider: String, selector: String },
    #[error("no registered audience source serves selector {provider}:{selector}")]
    UnroutableSelector { provider: String, selector: String },
    #[error("no registered audience provider {provider} serves the lookup of {member:?}")]
    UnroutableLookup { provider: String, member: String },
    #[error("evidence entry {entry} is neither an inherited pin nor requested by this operation")]
    UnrequestedEvidence { entry: String },
    #[error("evidence entry {entry} contradicts the answer an earlier record of this chain pinned")]
    ContradictedPin { entry: String },
}

/// The one shape rule on a reader a source reports under `provider`: a literal spelling
/// that is an address — the principal itself, the same reader a policy or a tool argument
/// names by writing it — or a `<provider>:<id>` in the reporting source's own namespace.
/// Deliberately shape-only: the source is trusted for what it says, and the rule only
/// keeps a source from seating a member on a reserved spelling, a bare name, or another
/// provider's namespace. Address normalization is [`ReaderId::new`]'s: the domain folds,
/// the local part does not.
pub fn well_formed_reader(provider: &str, reader: &ReaderId) -> bool {
    reader.is_literal() && (is_address(reader) || reader.provider_prefix() == Some(provider))
}

/// A reader written as one address in no provider's namespace: the principal itself. A
/// `<provider>:<id>` stays qualified whatever its id part spells.
fn is_address(reader: &ReaderId) -> bool {
    reader.provider_prefix().is_none() && address_parts(reader.as_str()).is_some()
}

/// The one shape rule on a session principal a host names: an address, the spelling every
/// source reports a member as, so the principal meets the members sources answer. A
/// provider-qualified id would need a lookup the opening cannot pin.
pub fn session_principal(spelling: &str) -> Option<ReaderId> {
    let reader = ReaderId::new(spelling);
    (reader.is_literal() && is_address(&reader)).then_some(reader)
}

/// Is this reader one a redirected provider must look up before it can seat it: a member
/// reported as a qualified id rather than an address.
fn needs_lookup(reader: &ReaderId) -> bool {
    !is_address(reader)
}

/// One selector as configuration spells it: `<provider>:<selector>`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SelectorSpec {
    pub provider: String,
    pub selector: String,
}

impl std::fmt::Display for SelectorSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.provider, self.selector)
    }
}

impl SelectorSpec {
    /// Parse `<provider>:<selector>`; both halves non-empty, split at the first `:`.
    pub fn parse(spelled: &str) -> Option<SelectorSpec> {
        let (provider, selector) = spelled.split_once(':')?;
        if provider.is_empty() || selector.is_empty() {
            return None;
        }
        Some(SelectorSpec {
            provider: provider.to_string(),
            selector: selector.to_string(),
        })
    }
}

/// One selector template a source advertises: non-empty literal segments and `<placeholder>`
/// segments, split on `/`. `group/<group-address>` matches `group/finance@corp.com` and nothing
/// with another segment count. No segment starts with `$`, which marks an argument placeholder
/// in a policy's spelling of a selector.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct SelectorTemplate(String);

/// Why a spelling is not a [`SelectorTemplate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MalformedTemplate {
    #[error("is empty")]
    Empty,
    #[error("has an empty segment")]
    EmptySegment,
    #[error("has a segment starting with `$`, which marks an argument placeholder")]
    ArgumentSegment,
    #[error("has a malformed `<variable>` segment")]
    MalformedVariable,
}

impl SelectorTemplate {
    pub fn new(template: impl Into<String>) -> Result<SelectorTemplate, MalformedTemplate> {
        let template = template.into();
        if template.is_empty() {
            return Err(MalformedTemplate::Empty);
        }
        match template.split('/').find_map(segment_fault) {
            Some(fault) => Err(fault),
            None => Ok(SelectorTemplate(template)),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Segment-wise match: a `<placeholder>` segment matches exactly one non-empty segment.
    pub fn matches(&self, selector: &str) -> bool {
        let template: Vec<&str> = self.0.split('/').collect();
        let given: Vec<&str> = selector.split('/').collect();
        template.len() == given.len()
            && template.iter().zip(&given).all(|(pattern, segment)| {
                if pattern.starts_with('<') && pattern.ends_with('>') {
                    !segment.is_empty()
                } else {
                    pattern == segment
                }
            })
    }
}

fn segment_fault(segment: &str) -> Option<MalformedTemplate> {
    let opens = segment.starts_with('<');
    let closes = segment.ends_with('>');
    match segment {
        "" => Some(MalformedTemplate::EmptySegment),
        _ if segment.starts_with('$') => Some(MalformedTemplate::ArgumentSegment),
        _ if (opens || closes) && !(opens && closes && segment.len() > 2) => Some(MalformedTemplate::MalformedVariable),
        _ => None,
    }
}

impl TryFrom<String> for SelectorTemplate {
    type Error = MalformedTemplate;

    fn try_from(template: String) -> Result<SelectorTemplate, MalformedTemplate> {
        SelectorTemplate::new(template)
    }
}

/// One template a source declares, with what its collections may feed beyond named
/// audiences and direct mentions: `Some(Self_)` names the requesting principal and feeds
/// `self`; `Some(Internal)` is a full membership and feeds `internal`; `None` feeds neither.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeclaredTemplate {
    pub template: SelectorTemplate,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feeds: Option<ChainAudience>,
}

impl DeclaredTemplate {
    pub fn new(
        template: impl Into<String>,
        feeds: Option<ChainAudience>,
    ) -> Result<DeclaredTemplate, MalformedTemplate> {
        Ok(DeclaredTemplate {
            template: SelectorTemplate::new(template)?,
            feeds,
        })
    }

    /// A template feeding neither built-in audience: named groups and direct mentions only.
    pub fn named(template: impl Into<String>) -> Result<DeclaredTemplate, MalformedTemplate> {
        DeclaredTemplate::new(template, None)
    }
}

/// One registered audience source: a provider name and the selector templates it declares
/// beside its binding. One provider is registered exactly once per deployment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceRegistration {
    pub provider: ProviderName,
    pub templates: Vec<DeclaredTemplate>,
}

/// The built-in audience a named audience can be asserted within: `internal` alone. `self` is
/// whoever one session acts for, which no configured collection names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Within {
    Internal,
}

impl Within {
    pub fn as_str(self) -> &'static str {
        match self {
            Within::Internal => "internal",
        }
    }

    pub fn parse(token: &str) -> Option<Within> {
        (token == Within::Internal.as_str()).then_some(Within::Internal)
    }
}

/// One configured named audience: `[audience.group.<name>] within / from`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamedAudience {
    pub name: GroupName,
    /// The trusted policy assertion `@name ⊆ internal`. `None` reads as `public` — no
    /// assertion.
    pub within: Option<Within>,
    pub from: Vec<SelectorSpec>,
}

/// The audience side of the registry: the registered sources, the chain mappings, and the
/// configured named audiences. All of it is policy meaning and enters the policy identity;
/// how a deployment *reaches* a source (URL, command, credentials) and where it sends a
/// provider's lookups never do.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudienceConfig {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<SourceRegistration>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub self_from: Vec<SelectorSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub internal_from: Vec<SelectorSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<NamedAudience>,
    /// The entry that answers each redirected provider's member lookups: every qualified
    /// member such a provider reports is looked up there before it seats. Routing, not
    /// policy meaning — the deployment supplies it and it stays out of the policy identity.
    #[serde(skip)]
    pub lookup_targets: BTreeMap<String, String>,
}

/// The validated audience registry the engine reads: everything [`AudienceConfig`] declares,
/// indexed. Built once at load behind the registry's structural lints.
#[derive(Clone, Debug, Default)]
pub struct AudienceRegistry {
    providers: BTreeMap<String, Vec<DeclaredTemplate>>,
    self_from: BTreeSet<SelectorSpec>,
    internal_from: BTreeSet<SelectorSpec>,
    groups: BTreeMap<GroupName, NamedAudience>,
    provider_names: BTreeSet<String>,
    lookup_targets: BTreeMap<String, String>,
    within: crate::label::WithinAssertions,
    /// The `@provider:selector` atoms declarations write directly; the registry build
    /// gathers them while routing each one and completes the registry with them.
    direct: BTreeSet<SelectorSpec>,
}

/// Why an atom cannot be routed to any registered source: the operational-failure side of
/// resolution. A statically written reference never gets here — load validation refuses it —
/// so this names only dynamically supplied references.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Unroutable {
    #[error("audience {0} is not a configured named audience")]
    UnknownGroup(GroupName),
    #[error("no registered audience source owns provider {0:?}")]
    UnknownProvider(String),
    #[error("selector {selector:?} matches no template of source {provider:?}")]
    UnknownSelector { provider: String, selector: String },
    #[error("the built-in audience {0} has no configured sources")]
    UnmappedChain(ChainAudience),
}

/// One member lookup to perform: the qualified member and the provider that owns it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LookupSpec {
    pub provider: String,
    pub member: String,
}

/// The primitive requests one round must answer: which selectors to consult and which member
/// lookups to perform. The lookups a redirected provider's members owe are derived from the
/// pinned answers instead ([`AudienceRegistry::member_lookups_owed`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NeededPrimitives {
    pub selectors: BTreeSet<SelectorSpec>,
    pub lookups: BTreeSet<LookupSpec>,
}

impl AudienceRegistry {
    pub(crate) fn build(config: &AudienceConfig) -> AudienceRegistry {
        AudienceRegistry {
            providers: config
                .sources
                .iter()
                .map(|source| (source.provider.as_str().to_string(), source.templates.clone()))
                .collect(),
            self_from: config.self_from.iter().cloned().collect(),
            internal_from: config.internal_from.iter().cloned().collect(),
            groups: config
                .groups
                .iter()
                .map(|group| (group.name.clone(), group.clone()))
                .collect(),
            provider_names: config
                .sources
                .iter()
                .map(|source| source.provider.as_str().to_string())
                .collect(),
            lookup_targets: config.lookup_targets.clone(),
            within: crate::label::WithinAssertions::new(
                config
                    .groups
                    .iter()
                    .filter(|group| group.within == Some(Within::Internal))
                    .map(|group| group.name.clone()),
            ),
            direct: BTreeSet::new(),
        }
    }

    /// The registry completed with the selectors the declarations route directly, once
    /// the registry build has walked them.
    pub(crate) fn with_direct(self, direct: BTreeSet<SelectorSpec>) -> Self {
        Self { direct, ..self }
    }

    /// Every selector the policy can ask a source for: the chain mappings, every named
    /// audience's `from`, and the atoms declarations route directly.
    pub fn referenced_selectors(&self) -> BTreeSet<&SelectorSpec> {
        self.self_from
            .iter()
            .chain(self.internal_from.iter())
            .chain(self.groups.values().flat_map(|group| group.from.iter()))
            .chain(self.direct.iter())
            .collect()
    }

    /// The registered provider names — what decides which qualified readers canonicalize.
    pub fn providers(&self) -> &BTreeSet<String> {
        &self.provider_names
    }

    pub fn templates(&self, provider: &str) -> Option<&[DeclaredTemplate]> {
        self.providers.get(provider).map(Vec::as_slice)
    }

    /// Does the deployment redirect this provider's lookups, so its qualified members are
    /// looked up before they seat?
    pub fn looks_up(&self, provider: &str) -> bool {
        self.lookup_targets.contains_key(provider)
    }

    /// The entry that answers this provider's member lookups, when its routing names one.
    pub fn lookup_target(&self, provider: &str) -> Option<&str> {
        self.lookup_targets.get(provider).map(String::as_str)
    }

    pub fn groups(&self) -> impl Iterator<Item = &NamedAudience> {
        self.groups.values()
    }

    pub fn group(&self, name: &GroupName) -> Option<&NamedAudience> {
        self.groups.get(name)
    }

    pub fn chain_from(&self, level: ChainAudience) -> &BTreeSet<SelectorSpec> {
        match level {
            ChainAudience::Self_ => &self.self_from,
            ChainAudience::Internal => &self.internal_from,
        }
    }

    /// The declared `within` assertions, as the evaluation consumes them.
    pub(crate) fn within_assertions(&self) -> &crate::label::WithinAssertions {
        &self.within
    }

    /// Every group asserted within `internal` — the members the symmetric closure folds in.
    fn groups_within_internal(&self) -> impl Iterator<Item = &NamedAudience> {
        self.groups
            .values()
            .filter(|group| group.within == Some(Within::Internal))
    }

    /// The one routing rule for a selector: its provider is registered and one of that
    /// provider's templates matches it.
    pub(crate) fn route_selector(&self, provider: &str, selector: &str) -> Result<SelectorSpec, Unroutable> {
        let templates = self
            .providers
            .get(provider)
            .ok_or_else(|| Unroutable::UnknownProvider(provider.to_string()))?;
        if templates.iter().any(|declared| declared.template.matches(selector)) {
            Ok(SelectorSpec {
                provider: provider.to_string(),
                selector: selector.to_string(),
            })
        } else {
            Err(Unroutable::UnknownSelector {
                provider: provider.to_string(),
                selector: selector.to_string(),
            })
        }
    }

    /// Every selector whose answer the extensional closure of `level` reads: its own `from`
    /// and — for `internal` — the groups asserted within it and the whole of `self`. A session
    /// principal is the whole of `self`, so no `self` source is read under one. `None` when
    /// nothing can answer the level: `self` with neither sources nor a principal, `internal`
    /// with no source of its own — a principal stands for `self`, never the organization.
    fn chain_selectors(&self, level: ChainAudience, principal: Option<&ReaderId>) -> Option<BTreeSet<SelectorSpec>> {
        let self_from = self.self_from.iter().filter(|_| principal.is_none()).cloned();
        match level {
            ChainAudience::Self_ => {
                let selectors: BTreeSet<SelectorSpec> = self_from.collect();
                (!selectors.is_empty() || principal.is_some()).then_some(selectors)
            }
            ChainAudience::Internal => {
                let own: BTreeSet<SelectorSpec> = self
                    .internal_from
                    .iter()
                    .cloned()
                    .chain(
                        self.groups_within_internal()
                            .flat_map(|group| group.from.iter().cloned()),
                    )
                    .collect();
                (!own.is_empty()).then(|| own.into_iter().chain(self_from).collect())
            }
        }
    }

    /// Translate the atoms an evaluation still needs into the primitive requests that answer
    /// them. Deterministic: a pure function of the atoms, this registry, and the family's
    /// session principal. An atom no registered source can serve is an operational failure,
    /// never a policy state.
    pub fn needed_primitives(
        &self,
        atoms: &[SymbolicAtom],
        principal: Option<&ReaderId>,
    ) -> Result<NeededPrimitives, Unroutable> {
        let mut needed = NeededPrimitives::default();
        for atom in atoms {
            match atom {
                SymbolicAtom::Chain(level) => {
                    let selectors = self
                        .chain_selectors(*level, principal)
                        .ok_or(Unroutable::UnmappedChain(*level))?;
                    needed.selectors.extend(selectors);
                }
                SymbolicAtom::Group(GroupRef::Named(name)) => {
                    let group = self
                        .groups
                        .get(name)
                        .ok_or_else(|| Unroutable::UnknownGroup(name.clone()))?;
                    needed.selectors.extend(group.from.iter().cloned());
                }
                SymbolicAtom::Group(GroupRef::Source { provider, selector }) => {
                    needed.selectors.insert(self.route_selector(provider, selector)?);
                }
                SymbolicAtom::Reader(reader) => {
                    let provider = reader
                        .provider_prefix()
                        .ok_or_else(|| Unroutable::UnknownProvider(String::new()))?;
                    if !self.providers.contains_key(provider) {
                        return Err(Unroutable::UnknownProvider(provider.to_string()));
                    }
                    needed.lookups.insert(LookupSpec {
                        provider: provider.to_string(),
                        member: reader.as_str().to_string(),
                    });
                }
            }
        }
        Ok(needed)
    }

    /// Build the operation's expansions from its pinned primitives: validate, seat every
    /// member as its reader (or, under a redirected provider, its pinned principal), union
    /// per selector, and close the chain levels symmetrically. Answers exist only for atoms
    /// whose primitives are all present — a selector one of whose qualified members still
    /// owes a lookup stays unanswered, so a check that reads it re-raises its ask. Duplicate,
    /// malformed, and unroutable entries refuse the evidence. A session principal is a member of
    /// both chain levels without any evidence: the family's opening pinned it.
    pub fn expansions(
        &self,
        evidence: &AudienceEvidence,
        principal: Option<&ReaderId>,
    ) -> Result<Expansions, EvidenceRefusal> {
        for claims in &evidence.sources {
            self.route_selector(&claims.provider, &claims.selector).map_err(|_| {
                EvidenceRefusal::UnroutableSelector {
                    provider: claims.provider.clone(),
                    selector: claims.selector.clone(),
                }
            })?;
        }
        for lookup in &evidence.lookups {
            if !self.providers().contains(&lookup.provider) {
                return Err(EvidenceRefusal::UnroutableLookup {
                    provider: lookup.provider.clone(),
                    member: lookup.member.clone(),
                });
            }
        }

        // Reader canonicalizations from lookups, validated: one answer per member, in the
        // member's own namespace, naming a well-formed principal. Not found is definitive:
        // the reader keeps its spelling.
        let mut principals: BTreeMap<ReaderId, ReaderId> = BTreeMap::new();
        for lookup in &evidence.lookups {
            let member = ReaderId::new(lookup.member.clone());
            if member.provider_prefix() != Some(lookup.provider.as_str()) {
                return Err(EvidenceRefusal::ForeignLookup {
                    provider: lookup.provider.clone(),
                    member: lookup.member.clone(),
                });
            }
            let principal = match &lookup.principal {
                None => member.clone(),
                Some(principal) if well_formed_reader(&lookup.provider, principal) => principal.clone(),
                Some(principal) => {
                    return Err(EvidenceRefusal::MalformedPrincipal {
                        provider: lookup.provider.clone(),
                        member: lookup.member.clone(),
                        principal: principal.as_str().to_string(),
                    });
                }
            };
            if principals.insert(member, principal).is_some() {
                return Err(EvidenceRefusal::DuplicateLookup {
                    member: lookup.member.clone(),
                });
            }
        }

        // Per-selector reader sets, validated. `None` marks a selector whose redirected
        // provider still owes a lookup for one of its qualified members.
        let mut selector_members: BTreeMap<SelectorSpec, Option<BTreeSet<ReaderId>>> = BTreeMap::new();
        for claims in &evidence.sources {
            let spec = SelectorSpec {
                provider: claims.provider.clone(),
                selector: claims.selector.clone(),
            };
            let mut members = Some(BTreeSet::new());
            let mut seen = BTreeSet::new();
            let Some(readers) = claims.members.readers() else {
                return Err(EvidenceRefusal::UnresolvedRoster {
                    provider: claims.provider.clone(),
                    selector: claims.selector.clone(),
                });
            };
            for member in readers.iter() {
                if !well_formed_reader(&claims.provider, member) {
                    return Err(EvidenceRefusal::MalformedMember {
                        provider: claims.provider.clone(),
                        selector: claims.selector.clone(),
                        id: member.as_str().to_string(),
                    });
                }
                if !seen.insert(member.as_str()) {
                    return Err(EvidenceRefusal::DuplicateMember {
                        provider: claims.provider.clone(),
                        selector: claims.selector.clone(),
                        id: member.as_str().to_string(),
                    });
                }
                let seated = if self.looks_up(&claims.provider) && needs_lookup(member) {
                    principals.get(member).cloned()
                } else {
                    Some(member.clone())
                };
                match (&mut members, seated) {
                    (Some(set), Some(reader)) => {
                        set.insert(reader);
                    }
                    _ => members = None,
                }
            }
            if selector_members.insert(spec.clone(), members).is_some() {
                return Err(EvidenceRefusal::DuplicateSelector {
                    provider: spec.provider,
                    selector: spec.selector,
                });
            }
        }

        let mut answers: Vec<(SymbolicAtom, BTreeSet<ReaderId>)> = Vec::new();

        // Source-qualified selector atoms answer directly.
        for (spec, members) in &selector_members {
            if let Some(members) = members {
                answers.push((
                    SymbolicAtom::Group(GroupRef::Source {
                        provider: spec.provider.clone(),
                        selector: spec.selector.clone(),
                    }),
                    members.clone(),
                ));
            }
        }

        // Named audiences: the union of their selectors, when every one is answered.
        let union_of = |specs: &BTreeSet<SelectorSpec>| -> Option<BTreeSet<ReaderId>> {
            let mut union = BTreeSet::new();
            for spec in specs {
                union.extend(selector_members.get(spec)?.as_ref()?.iter().cloned());
            }
            Some(union)
        };
        for group in self.groups.values() {
            let specs: BTreeSet<SelectorSpec> = group.from.iter().cloned().collect();
            if let Some(members) = union_of(&specs) {
                answers.push((SymbolicAtom::Group(GroupRef::Named(group.name.clone())), members));
            }
        }

        // Chain levels: the symmetric closure over the same selector answers.
        let mut unmapped = Vec::new();
        for level in [ChainAudience::Self_, ChainAudience::Internal] {
            match self.chain_selectors(level, principal) {
                None => unmapped.push(level),
                Some(specs) => {
                    if let Some(mut members) = union_of(&specs) {
                        members.extend(principal.cloned());
                        answers.push((SymbolicAtom::Chain(level), members));
                    }
                }
            }
        }

        Ok(Expansions::new(answers, principals).with_unmapped(unmapped))
    }

    /// The lookups a redirected provider's pinned answers owe: every qualified member it
    /// reports, under the member's own provider. Evidence-derived, not atom-derived — the
    /// members are known only once the source has answered — and deterministic in the
    /// pinned answers.
    fn owed_lookups(&self, evidence: &AudienceEvidence) -> BTreeSet<LookupSpec> {
        evidence
            .sources
            .iter()
            .filter(|claims| self.looks_up(&claims.provider))
            .flat_map(|claims| {
                claims
                    .members
                    .readers()
                    .into_iter()
                    .flat_map(|readers| readers.iter())
                    .filter(|member| needs_lookup(member))
                    .map(|member| LookupSpec {
                        provider: claims.provider.clone(),
                        member: member.as_str().to_string(),
                    })
            })
            .collect()
    }

    /// The owed lookups this evidence does not yet pin: what the next round must ask before
    /// the selectors that report those members can answer.
    pub fn member_lookups_owed(&self, evidence: &AudienceEvidence) -> BTreeSet<LookupSpec> {
        let pinned: BTreeSet<LookupSpec> = evidence
            .lookups
            .iter()
            .map(|lookup| LookupSpec {
                provider: lookup.provider.clone(),
                member: lookup.member.clone(),
            })
            .collect();
        let mut owed = self.owed_lookups(evidence);
        owed.retain(|spec| !pinned.contains(spec));
        owed
    }

    /// The operation-scope test on one act's pinned evidence: every entry is an inherited
    /// pin — pinned by a record this act continues — or answers a primitive the operation
    /// deterministically requested, read off the context's ask log after the decision ran.
    /// Anything else is refused: evidence cannot be pre-loaded for asks nobody made. The live
    /// act runs this test; replay does not decide the act again.
    pub fn only_requested(
        &self,
        evidence: &AudienceEvidence,
        inherited: &AudienceEvidence,
        reads: &[SymbolicAtom],
        principal: Option<&ReaderId>,
    ) -> Result<(), EvidenceRefusal> {
        // Per-atom translation: a routable ask justifies its primitives; an unroutable ask
        // never answered, so it justifies nothing.
        let mut requested = NeededPrimitives::default();
        for atom in reads {
            if let Ok(primitives) = self.needed_primitives(std::slice::from_ref(atom), principal) {
                requested.selectors.extend(primitives.selectors);
                requested.lookups.extend(primitives.lookups);
            }
        }
        for claims in &evidence.sources {
            let spec = SelectorSpec {
                provider: claims.provider.clone(),
                selector: claims.selector.clone(),
            };
            if !requested.selectors.contains(&spec) && !inherited.sources.contains(claims) {
                return Err(EvidenceRefusal::UnrequestedEvidence { entry: claims.entry() });
            }
        }
        // A redirected provider's pinned answers justify the lookups their qualified members
        // owe, exactly as an atom justifies its selectors.
        let owed = self.owed_lookups(evidence);
        for lookup in &evidence.lookups {
            let spec = LookupSpec {
                provider: lookup.provider.clone(),
                member: lookup.member.clone(),
            };
            if !requested.lookups.contains(&spec) && !owed.contains(&spec) && !inherited.lookups.contains(lookup) {
                return Err(EvidenceRefusal::UnrequestedEvidence { entry: lookup.entry() });
            }
        }
        Ok(())
    }
}

/// One act's operation-scope ledger: the union of the evidence the act's records pin, the pins
/// of the records the act continues, and the atoms the act's decision read — its contexts'
/// asks plus the deterministic gate atoms it answered before deciding. Settled when the act
/// closes: every pinned entry is an inherited pin or answers a collected ask
/// ([`AudienceRegistry::only_requested`]), so an act cannot pre-load evidence no operation
/// requested.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActLedger {
    evidence: AudienceEvidence,
    inherited: AudienceEvidence,
    reads: BTreeSet<SymbolicAtom>,
}

impl ActLedger {
    pub(crate) fn of(evidence: AudienceEvidence, inherited: AudienceEvidence) -> ActLedger {
        ActLedger {
            evidence,
            inherited,
            reads: BTreeSet::new(),
        }
    }

    /// The evidence the act's records pin so far.
    pub(crate) fn evidence(&self) -> &AudienceEvidence {
        &self.evidence
    }

    /// Count `pins` — entries a record this act continues already pinned — as inherited.
    pub(crate) fn inherit(&mut self, pins: &AudienceEvidence) -> Result<(), EvidenceRefusal> {
        self.inherited = self.inherited.inheriting(pins)?;
        Ok(())
    }

    /// Log atoms the act read: a context's asks after a decision ran over it, or the gate
    /// atoms answered before one.
    pub(crate) fn read(&mut self, atoms: impl IntoIterator<Item = SymbolicAtom>) {
        self.reads.extend(atoms);
    }

    /// The operation-scope test over everything logged.
    pub(crate) fn settle(
        &self,
        audience: &AudienceRegistry,
        principal: Option<&ReaderId>,
    ) -> Result<(), EvidenceRefusal> {
        let reads: Vec<SymbolicAtom> = self.reads.iter().cloned().collect();
        audience.only_requested(&self.evidence, &self.inherited, &reads, principal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reader(id: &str) -> ReaderId {
        ReaderId::new(id)
    }

    fn spec(provider: &str, selector: &str) -> SelectorSpec {
        SelectorSpec {
            provider: provider.to_string(),
            selector: selector.to_string(),
        }
    }

    fn registry(config: AudienceConfig) -> AudienceRegistry {
        AudienceRegistry::build(&config)
    }

    fn corp_config() -> AudienceConfig {
        AudienceConfig {
            sources: vec![
                SourceRegistration {
                    provider: ProviderName::new("google-workspace"),
                    templates: vec![
                        DeclaredTemplate::new("viewer", Some(ChainAudience::Self_)).expect("a well-formed template"),
                        DeclaredTemplate::new("full-members", Some(ChainAudience::Internal))
                            .expect("a well-formed template"),
                        DeclaredTemplate::named("group/<group-address>").expect("a well-formed template"),
                    ],
                },
                SourceRegistration {
                    provider: ProviderName::new("slack"),
                    templates: vec![
                        DeclaredTemplate::new("viewer", Some(ChainAudience::Self_)).expect("a well-formed template"),
                        DeclaredTemplate::new("full-members", Some(ChainAudience::Internal))
                            .expect("a well-formed template"),
                        DeclaredTemplate::named("user-group/<handle>").expect("a well-formed template"),
                    ],
                },
            ],
            self_from: vec![spec("google-workspace", "viewer"), spec("slack", "viewer")],
            internal_from: vec![spec("google-workspace", "full-members"), spec("slack", "full-members")],
            groups: vec![NamedAudience {
                name: GroupName::new("finance"),
                within: Some(Within::Internal),
                from: vec![spec("google-workspace", "group/finance@corp.com")],
            }],
            lookup_targets: BTreeMap::new(),
        }
    }

    fn slack(selector: &str, members: &[&str]) -> SourceClaims {
        SourceClaims {
            provider: "slack".into(),
            selector: selector.into(),
            members: members.iter().map(|member| reader(member)).collect(),
        }
    }

    fn sources(sources: Vec<SourceClaims>) -> AudienceEvidence {
        AudienceEvidence {
            sources,
            ..AudienceEvidence::default()
        }
    }

    fn lookup(provider: &str, member: &str, principal: Option<&str>) -> MemberLookup {
        MemberLookup {
            provider: provider.into(),
            member: member.into(),
            principal: principal.map(reader),
        }
    }

    #[test]
    fn answers_beneath_pins_fill_only_the_keys_the_pins_leave_open() {
        let pinned = AudienceEvidence {
            sources: vec![slack("user-group/team", &["alice"])],
            lookups: vec![lookup("slack", "bob", Some("bob"))],
        };
        let answers = AudienceEvidence {
            sources: vec![slack("user-group/team", &["carol"]), slack("user-group/ops", &["dave"])],
            lookups: vec![lookup("slack", "bob", None), lookup("slack", "erin", Some("erin"))],
        };
        assert_eq!(
            answers.beneath(&pinned),
            AudienceEvidence {
                sources: vec![slack("user-group/team", &["alice"]), slack("user-group/ops", &["dave"])],
                lookups: vec![
                    lookup("slack", "bob", Some("bob")),
                    lookup("slack", "erin", Some("erin"))
                ],
            }
        );
    }

    /// The ledger's verdict reads sets: the settlement of one act's pins is exactly "every pin
    /// is inherited or answers a read".
    mod ledger {
        use super::*;
        use proptest::prelude::*;

        /// The corp registry's six selectors: which atoms request each is the fixture's
        /// own statement of the configuration, independent of `needed_primitives`.
        const SELECTORS: [(&str, &str); 6] = [
            ("google-workspace", "viewer"),
            ("google-workspace", "full-members"),
            ("slack", "viewer"),
            ("slack", "full-members"),
            ("google-workspace", "group/finance@corp.com"),
            ("slack", "user-group/a"),
        ];

        fn claims(selector: usize) -> SourceClaims {
            let (provider, selector) = SELECTORS[selector];
            SourceClaims {
                provider: provider.to_string(),
                selector: selector.to_string(),
                members: vec![reader(&format!("{provider}:u1"))].into(),
            }
        }

        fn evidence(selectors: impl IntoIterator<Item = usize>) -> AudienceEvidence {
            AudienceEvidence {
                sources: selectors.into_iter().map(claims).collect(),
                ..AudienceEvidence::default()
            }
        }

        fn atom(index: usize) -> (SymbolicAtom, &'static [usize]) {
            match index {
                0 => (SymbolicAtom::Chain(ChainAudience::Self_), &[0, 2]),
                // internal closes over self and every group asserted within it.
                1 => (SymbolicAtom::Chain(ChainAudience::Internal), &[0, 1, 2, 3, 4]),
                2 => (SymbolicAtom::Group(GroupRef::Named(GroupName::new("finance"))), &[4]),
                _ => (
                    SymbolicAtom::Group(GroupRef::Source {
                        provider: "slack".into(),
                        selector: "user-group/a".into(),
                    }),
                    &[5],
                ),
            }
        }

        proptest! {
            #[test]
            fn settlement_admits_exactly_the_inherited_or_requested_pins(
                pins in prop::collection::btree_set(0usize..6, 0..5),
                inherited in prop::collection::btree_set(0usize..6, 0..4),
                reads in prop::collection::btree_set(0usize..4, 0..4),
            ) {
                let registry = registry(corp_config());
                let mut live = ActLedger::of(evidence(pins.clone()), evidence(inherited.clone()));
                live.read(reads.iter().map(|index| atom(*index).0));
                let live = live.settle(&registry, None);
                let requested: BTreeSet<usize> = reads.iter().flat_map(|index| atom(*index).1.iter().copied()).collect();
                let justified = pins.iter().all(|pin| inherited.contains(pin) || requested.contains(pin));
                prop_assert_eq!(live.is_ok(), justified);
            }
        }
    }

    #[test]
    fn a_reported_reader_is_an_address_or_the_sources_own_qualified_id() {
        // An address is the principal itself: a reader written as one — by a policy, by a
        // tool argument, by a source — is one reader, with only the domain case folded.
        for good in [
            "alice@corp.com",
            "Alice@CORP.com",
            "a.lice@corp.com",
            "alice+x@corp.com",
            "slack:U012345",
            "slack:alice@corp.com",
        ] {
            assert!(well_formed_reader("slack", &reader(good)), "{good}");
        }
        assert_eq!(reader("Alice@CORP.com"), reader("Alice@corp.com"));
        assert_ne!(
            reader("alice@corp.com"),
            reader("Alice@corp.com"),
            "the local part keeps its case"
        );
        assert_eq!(reader("slack:U1").as_str(), "slack:U1");

        // Everything else: a bare name, a reserved spelling, a group mark, a malformed
        // address, another provider's namespace, a bare prefix.
        for bad in [
            "finance",
            "id63234",
            "public",
            "self",
            "internal",
            "@finance",
            "",
            "two@at@signs",
            "@corp.com",
            "alice@",
            "a b@corp.com",
            "github:alice",
            "github:alice@corp.com",
            "slack:",
        ] {
            assert!(!well_formed_reader("slack", &reader(bad)), "{bad:?}");
        }
    }

    #[test]
    fn templates_match_segment_wise() {
        let template = SelectorTemplate::new("org/<org>/team/<team>").expect("a well-formed template");
        assert!(template.matches("org/archestra-ai/team/finance"));
        assert!(!template.matches("org/archestra-ai/team"));
        assert!(!template.matches("org/archestra-ai/team/"));
        assert!(!template.matches("org/archestra-ai/members"));
        let viewer = SelectorTemplate::new("viewer").expect("a well-formed template");
        assert!(viewer.matches("viewer"));
        assert!(!viewer.matches("full-members"));
    }

    #[test]
    fn a_malformed_template_is_unrepresentable() {
        for (spelling, fault) in [
            ("", MalformedTemplate::Empty),
            ("channel//x", MalformedTemplate::EmptySegment),
            ("channel/", MalformedTemplate::EmptySegment),
            ("channel/$id", MalformedTemplate::ArgumentSegment),
            ("channel/<>", MalformedTemplate::MalformedVariable),
            ("channel/<id", MalformedTemplate::MalformedVariable),
            ("channel/id>", MalformedTemplate::MalformedVariable),
        ] {
            assert_eq!(SelectorTemplate::new(spelling), Err(fault), "{spelling:?}");
            assert!(
                serde_json::from_value::<SelectorTemplate>(serde_json::json!(spelling)).is_err(),
                "{spelling:?} must not decode"
            );
        }
        let decoded: SelectorTemplate =
            serde_json::from_value(serde_json::json!("org/<org>/members")).expect("a well-formed template decodes");
        assert_eq!(decoded.as_str(), "org/<org>/members");
    }

    #[test]
    fn needed_primitives_follow_the_symmetric_closure() {
        let registry = registry(corp_config());
        let needed = registry
            .needed_primitives(&[SymbolicAtom::Chain(ChainAudience::Internal)], None)
            .unwrap();
        // internal reads its own sources, self's (symmetric closure), and finance's
        // (within = internal).
        assert!(needed.selectors.contains(&spec("google-workspace", "full-members")));
        assert!(needed.selectors.contains(&spec("slack", "full-members")));
        assert!(needed.selectors.contains(&spec("google-workspace", "viewer")));
        assert!(needed.selectors.contains(&spec("slack", "viewer")));
        assert!(
            needed
                .selectors
                .contains(&spec("google-workspace", "group/finance@corp.com"))
        );
        assert!(needed.lookups.is_empty());

        // A group's own atom reads only its selectors.
        let finance = registry
            .needed_primitives(&[SymbolicAtom::Group(GroupRef::Named(GroupName::new("finance")))], None)
            .unwrap();
        assert_eq!(
            finance.selectors,
            BTreeSet::from([spec("google-workspace", "group/finance@corp.com")])
        );

        // Only explicitly selected sources are consulted: nothing else appears. (No GitHub
        // source is configured here, so no GitHub org is ever read.)
        assert!(needed.selectors.iter().all(|s| s.provider != "github"));
    }

    #[test]
    fn unroutable_atoms_are_operational() {
        let registry = registry(corp_config());
        assert_eq!(
            registry.needed_primitives(&[SymbolicAtom::Group(GroupRef::Named(GroupName::new("finacne")))], None),
            Err(Unroutable::UnknownGroup(GroupName::new("finacne")))
        );
        assert_eq!(
            registry.needed_primitives(
                &[SymbolicAtom::Group(GroupRef::Source {
                    provider: "github".into(),
                    selector: "org/x/members".into()
                })],
                None
            ),
            Err(Unroutable::UnknownProvider("github".into()))
        );
        assert_eq!(
            registry.needed_primitives(
                &[SymbolicAtom::Group(GroupRef::Source {
                    provider: "slack".into(),
                    selector: "channels/eng".into()
                })],
                None
            ),
            Err(Unroutable::UnknownSelector {
                provider: "slack".into(),
                selector: "channels/eng".into()
            })
        );
    }

    /// A session principal is `self`: no `viewer` selector is asked or admitted, and
    /// `internal` still reads its own sources and folds the principal in.
    #[test]
    fn a_session_principal_answers_self_in_place_of_its_sources() {
        let registry = registry(corp_config());
        let alice = reader("alice@corp.com");
        let self_ = SymbolicAtom::Chain(ChainAudience::Self_);
        let internal = SymbolicAtom::Chain(ChainAudience::Internal);

        let needed = registry
            .needed_primitives(std::slice::from_ref(&self_), Some(&alice))
            .unwrap();
        assert_eq!(needed, NeededPrimitives::default());
        let needed = registry
            .needed_primitives(std::slice::from_ref(&internal), Some(&alice))
            .unwrap();
        assert_eq!(
            needed.selectors,
            BTreeSet::from([
                spec("google-workspace", "full-members"),
                spec("slack", "full-members"),
                spec("google-workspace", "group/finance@corp.com"),
            ])
        );

        let expansions = registry.expansions(&AudienceEvidence::default(), Some(&alice)).unwrap();
        assert_eq!(expansions.members(&self_), Some(&BTreeSet::from([alice.clone()])));
        assert_eq!(
            expansions.members(&internal),
            None,
            "internal's own sources are unanswered"
        );

        let google = |selector: &str, members: &[&str]| SourceClaims {
            provider: "google-workspace".into(),
            selector: selector.into(),
            members: members.iter().map(|member| reader(member)).collect(),
        };
        let answered = sources(vec![
            google("full-members", &["bob@corp.com"]),
            slack("full-members", &[]),
            google("group/finance@corp.com", &[]),
        ]);
        let expansions = registry.expansions(&answered, Some(&alice)).unwrap();
        assert_eq!(
            expansions.members(&internal),
            Some(&BTreeSet::from([alice.clone(), reader("bob@corp.com")]))
        );
        assert_eq!(
            registry.only_requested(&answered, &AudienceEvidence::default(), &[internal], Some(&alice)),
            Ok(())
        );

        let viewer = sources(vec![slack("viewer", &["me@corp.com"])]);
        assert!(matches!(
            registry.only_requested(&viewer, &AudienceEvidence::default(), &[self_], Some(&alice)),
            Err(EvidenceRefusal::UnrequestedEvidence { .. })
        ));
    }

    /// Without a principal and without sources, `self` is a policy gap; a principal fills it.
    #[test]
    fn an_unsourced_self_is_routable_only_under_a_principal() {
        let registry = registry(AudienceConfig::default());
        let self_ = SymbolicAtom::Chain(ChainAudience::Self_);
        assert_eq!(
            registry.needed_primitives(std::slice::from_ref(&self_), None),
            Err(Unroutable::UnmappedChain(ChainAudience::Self_))
        );
        assert_eq!(
            registry.needed_primitives(&[self_], Some(&reader("alice@corp.com"))),
            Ok(NeededPrimitives::default())
        );
    }

    /// A principal stands for `self`, never the organization: an unsourced `internal` stays
    /// unmapped under one, so it is never answered as the principal alone.
    #[test]
    fn an_unsourced_internal_stays_unmapped_under_a_principal() {
        let registry = registry(AudienceConfig::default());
        let alice = reader("alice@corp.com");
        let internal = SymbolicAtom::Chain(ChainAudience::Internal);
        assert_eq!(
            registry.needed_primitives(std::slice::from_ref(&internal), Some(&alice)),
            Err(Unroutable::UnmappedChain(ChainAudience::Internal))
        );
        let expansions = registry.expansions(&AudienceEvidence::default(), Some(&alice)).unwrap();
        assert_eq!(expansions.members(&internal), None);
        assert!(expansions.unanswerable(&crate::label::MembershipNeeded { needed: vec![internal] }));
    }

    #[test]
    fn a_session_principal_is_an_address() {
        assert_eq!(session_principal("Alice@CORP.com"), Some(reader("Alice@corp.com")));
        for refused in ["self", "public", "@team", "", "slack:U1", "alice"] {
            assert_eq!(session_principal(refused), None, "{refused:?}");
        }
    }

    #[test]
    fn expansions_recompute_the_closure_from_primitives() {
        let registry = registry(corp_config());
        let google = |selector: &str, members: &[&str]| SourceClaims {
            provider: "google-workspace".into(),
            selector: selector.into(),
            members: members.iter().map(|member| reader(member)).collect(),
        };
        let evidence = sources(vec![
            google("viewer", &["me@corp.com"]),
            slack("viewer", &["me@corp.com"]),
            google("full-members", &["me@corp.com", "bob@corp.com"]),
            slack("full-members", &["bob@corp.com", "slack:UBOT"]),
            // An external auditor the finance source reports: within is a trusted
            // assertion, so this member is internal — no domain second-guessing.
            google("group/finance@corp.com", &["auditor@consulting.com"]),
        ]);
        let expansions = registry.expansions(&evidence, None).unwrap();

        // The two viewer accounts collapse to one reader: union dedups.
        assert_eq!(
            expansions.members(&SymbolicAtom::Chain(ChainAudience::Self_)),
            Some(&BTreeSet::from([reader("me@corp.com")]))
        );
        // internal ⊇ self ∪ own sources ∪ finance (within): the auditor is internal, and a
        // member without an address is its qualified id.
        assert_eq!(
            expansions.members(&SymbolicAtom::Chain(ChainAudience::Internal)),
            Some(&BTreeSet::from([
                reader("auditor@consulting.com"),
                reader("bob@corp.com"),
                reader("me@corp.com"),
                reader("slack:UBOT"),
            ]))
        );
        assert_eq!(
            expansions.members(&SymbolicAtom::Group(GroupRef::Named(GroupName::new("finance")))),
            Some(&BTreeSet::from([reader("auditor@consulting.com")]))
        );
    }

    /// Which refusal a case expects.
    type Refuses = fn(&EvidenceRefusal) -> bool;

    #[test]
    fn an_unresolved_roster_stands_in_for_no_pinned_list() {
        let pinned = Roster::new(vec![reader("a@corp.example")]);
        assert_ne!(pinned, pinned.by_digest());
        let mut resolved = pinned.by_digest();
        resolved.share(&pinned);
        assert_eq!(resolved, pinned);
    }

    #[test]
    fn evidence_validation_refuses_duplicates_and_malformed_readers() {
        let registry = registry(corp_config());
        let refused: [(&str, AudienceEvidence, Refuses); 7] = [
            (
                "one selector answered twice",
                sources(vec![slack("viewer", &[]), slack("viewer", &["slack:U1"])]),
                |refusal| matches!(refusal, EvidenceRefusal::DuplicateSelector { .. }),
            ),
            (
                "a member outside the provider's namespace",
                sources(vec![slack("viewer", &["github:alice"])]),
                |refusal| matches!(refusal, EvidenceRefusal::MalformedMember { .. }),
            ),
            (
                "a bare name as a member",
                sources(vec![slack("viewer", &["finance"])]),
                |refusal| matches!(refusal, EvidenceRefusal::MalformedMember { .. }),
            ),
            (
                "a reserved spelling as a member",
                sources(vec![slack("viewer", &["internal"])]),
                |refusal| matches!(refusal, EvidenceRefusal::MalformedMember { .. }),
            ),
            (
                "one member twice under one selector",
                sources(vec![slack("viewer", &["a@corp.com", "a@corp.com"])]),
                |refusal| matches!(refusal, EvidenceRefusal::DuplicateMember { .. }),
            ),
            (
                "a lookup under a provider that does not own the member",
                AudienceEvidence {
                    lookups: vec![lookup("slack", "google-workspace:alice", Some("alice@corp.com"))],
                    ..AudienceEvidence::default()
                },
                |refusal| matches!(refusal, EvidenceRefusal::ForeignLookup { .. }),
            ),
            (
                "a lookup naming a principal outside both shapes",
                AudienceEvidence {
                    lookups: vec![lookup("slack", "slack:U1", Some("github:alice"))],
                    ..AudienceEvidence::default()
                },
                |refusal| matches!(refusal, EvidenceRefusal::MalformedPrincipal { .. }),
            ),
        ];
        for (case, evidence, expected) in refused {
            match registry.expansions(&evidence, None) {
                Err(refusal) => assert!(expected(&refusal), "{case}: {refusal:?}"),
                Ok(_) => panic!("{case}: admitted"),
            }
        }

        // One address under two domain cases is one reader.
        let two_cases = sources(vec![
            slack("viewer", &["Alice@CORP.com"]),
            slack("full-members", &["Alice@corp.com"]),
        ]);
        let expansions = registry.expansions(&two_cases, None).unwrap();
        let slack_viewer = SymbolicAtom::Group(GroupRef::Source {
            provider: "slack".into(),
            selector: "viewer".into(),
        });
        assert_eq!(
            expansions.members(&slack_viewer),
            Some(&BTreeSet::from([reader("Alice@corp.com")]))
        );
    }

    #[test]
    fn lookups_canonicalize_and_not_found_is_definitive() {
        let registry = registry(corp_config());
        let evidence = AudienceEvidence {
            lookups: vec![
                lookup("slack", "slack:U012345", Some("alice@corp.com")),
                lookup("slack", "slack:UGONE", None),
            ],
            ..AudienceEvidence::default()
        };
        let expansions = registry.expansions(&evidence, None).unwrap();
        assert_eq!(
            expansions.principal(&reader("slack:U012345")),
            Some(&reader("alice@corp.com"))
        );
        assert_eq!(
            expansions.principal(&reader("slack:UGONE")),
            Some(&reader("slack:UGONE")),
            "not found keeps the reader as written"
        );
    }

    #[test]
    fn a_redirected_provider_seats_its_qualified_members_through_pinned_lookups() {
        let mut config = corp_config();
        config.lookup_targets.insert("slack".into(), "people".into());
        let redirected = registry(config);
        let viewer = SymbolicAtom::Group(GroupRef::Source {
            provider: "slack".into(),
            selector: "viewer".into(),
        });

        // Until every qualified member is looked up, the selector is unanswered and the
        // owed lookups are exactly the qualified members without a pin.
        let unmapped = sources(vec![slack("viewer", &["slack:U1", "bob@corp.com"])]);
        assert_eq!(
            redirected.member_lookups_owed(&unmapped),
            BTreeSet::from([LookupSpec {
                provider: "slack".into(),
                member: "slack:U1".into()
            }])
        );
        let expansions = redirected.expansions(&unmapped, None).unwrap();
        assert_eq!(expansions.members(&viewer), None);
        assert_eq!(expansions.members(&SymbolicAtom::Chain(ChainAudience::Self_)), None);

        // A pinned principal seats the member; a pinned not-found leaves it as written.
        let mapped = AudienceEvidence {
            lookups: vec![lookup("slack", "slack:U1", Some("alice@corp.com"))],
            ..unmapped.clone()
        };
        assert!(redirected.member_lookups_owed(&mapped).is_empty());
        assert_eq!(
            redirected.expansions(&mapped, None).unwrap().members(&viewer),
            Some(&BTreeSet::from([reader("alice@corp.com"), reader("bob@corp.com")]))
        );
        let unknown = AudienceEvidence {
            lookups: vec![lookup("slack", "slack:U1", None)],
            ..unmapped.clone()
        };
        assert_eq!(
            redirected.expansions(&unknown, None).unwrap().members(&viewer),
            Some(&BTreeSet::from([reader("slack:U1"), reader("bob@corp.com")]))
        );

        // The owed lookup is justified by the pinned answer that reports the member, with
        // no atom naming it — and only under a redirected provider.
        redirected
            .only_requested(
                &mapped,
                &AudienceEvidence::default(),
                std::slice::from_ref(&viewer),
                None,
            )
            .expect("an owed lookup answers the answer that owes it");
        assert!(
            matches!(
                redirected.only_requested(&mapped, &AudienceEvidence::default(), &[], None),
                Err(EvidenceRefusal::UnrequestedEvidence { .. })
            ),
            "without the selector read, neither the answer nor its lookup is requested"
        );
        assert!(
            matches!(
                registry(corp_config()).only_requested(&mapped, &AudienceEvidence::default(), &[viewer], None),
                Err(EvidenceRefusal::UnrequestedEvidence { .. })
            ),
            "an unredirected provider's members owe nothing"
        );
    }
}
