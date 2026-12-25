//! The immutable registry: the engine's static capability, built once and validated at load.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::audience::{AudienceConfig, AudienceRegistry, SelectorSpec, Unroutable};
use crate::authority::{Authority, DeclaredTransition, Sanitizer};
use crate::contract::{
    AudienceRequirement, DeltaAudience, HistoryRequirement, ProducedAnnotation, RecipientSpec, Requires,
    SelectorPlaceholder, ToolAnnotation, ToolDeclaration,
};
use crate::fact::{EffectKind, EffectSet};
use crate::label::{
    Audience, AudienceSpelling, ChainAudience, Clause, DeclaredAudience, Evaluation, Expansions, GroupRef,
    MembershipContext, ReaderId, SymbolicAtom, Trust,
};
use crate::names::{AnnotatorName, AuthorityName, MarkName, SanitizerName, TagName};
use crate::params::ArgumentShape;
use crate::value::{ToolDeclarationId, ToolName};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) enum ToolMatcher {
    Bare,
    Arguments(ArgumentPatterns),
}

/// A non-empty conjunction of argument patterns, keyed by argument name. The map is the
/// normal form: a conjunction is commutative and one argument carries one pattern, so
/// `tool(owner:x,repo:y)` and `tool(repo:y,owner:x)` are the same matcher and the same
/// policy identity. Non-emptiness is the constructor's invariant, so a matcher that would
/// match every call vacuously cannot be built — that is what [`ToolMatcher::Bare`] is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct ArgumentPatterns(BTreeMap<String, Pattern>);

impl ArgumentPatterns {
    /// The clause that proves a conjunction holds at least one: a conjunction is built from
    /// it outwards, so the empty state has no constructor at all.
    fn first(argument: String, pattern: Pattern) -> ArgumentPatterns {
        ArgumentPatterns(BTreeMap::from([(argument, pattern)]))
    }

    /// Add a conjunct. `None` when `argument` is already declared: one argument carries one
    /// pattern, so a repeated name is an authoring mistake rather than a second conjunct.
    fn and(&mut self, argument: String, pattern: Pattern) -> Option<()> {
        self.0.insert(argument, pattern).is_none().then_some(())
    }

    pub(crate) fn clauses(&self) -> &BTreeMap<String, Pattern> {
        &self.0
    }
}

/// One clause's pattern: the alternatives `|` separates, of which a value matches any. The set
/// is the normal form — alternation is commutative and idempotent, so `a|b`, `b|a` and `a|b|a`
/// are one pattern and one policy identity. Only the clause parser builds one, and it ends
/// every clause with an alternative, so a pattern is never empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pattern(BTreeSet<Vec<PatternPart>>);

impl Pattern {
    pub(crate) fn alternatives(&self) -> &BTreeSet<Vec<PatternPart>> {
        &self.0
    }

    fn matches(&self, value: &str) -> bool {
        self.0.iter().any(|alternative| wildcard_matches(alternative, value))
    }

    fn scans(&self) -> bool {
        self.0
            .iter()
            .any(|alternative| alternative.contains(&PatternPart::Wildcard))
    }
}

/// A pattern with one alternative serializes as that alternative's parts: alternation adds
/// nothing to the identity of a selector that does not use it.
impl Serialize for Pattern {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0.first() {
            Some(sole) if self.0.len() == 1 => sole.serialize(serializer),
            _ => self.0.serialize(serializer),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub(crate) enum PatternPart {
    Literal(String),
    Wildcard,
}

impl ToolMatcher {
    /// Every declared clause must match: the argument is a string whose value matches one of
    /// that clause's alternatives, or a non-empty array of strings that each match one. A
    /// missing argument, an empty array, or any other value does not match.
    fn matches(&self, arguments: &serde_json::Value) -> bool {
        match self {
            ToolMatcher::Bare => true,
            ToolMatcher::Arguments(ArgumentPatterns(clauses)) => {
                let string_matches = |pattern: &Pattern, value: &serde_json::Value| {
                    value.as_str().is_some_and(|value| pattern.matches(value))
                };
                let clause_matches = |(argument, pattern): (&String, &Pattern)| match arguments.get(argument) {
                    Some(serde_json::Value::Array(values)) => {
                        !values.is_empty() && values.iter().all(|value| string_matches(pattern, value))
                    }
                    Some(value) => string_matches(pattern, value),
                    None => false,
                };
                // Clauses that reject on a lookup run before clauses that scan the value. A
                // conjunction is commutative, so this moves cost and never the answer: an
                // absent argument or a literal mismatch rejects the selector without reading
                // a long value at all. Argument-name order is the normal form the identity
                // digest reads, never an evaluation order, and normalizing it is exactly what
                // takes this choice away from the policy author.
                clauses
                    .iter()
                    .filter(|(_, pattern)| !pattern.scans())
                    .all(clause_matches)
                    && clauses
                        .iter()
                        .filter(|(_, pattern)| pattern.scans())
                        .all(clause_matches)
            }
        }
    }

    /// The arguments whose pattern puts `*` inside a URL host, as in `https://*.example.com/*`.
    /// `*` crosses `/`, `?` and `#`, so such a pattern matches any URL that merely contains the
    /// rest of it.
    fn url_host_wildcards(&self) -> impl Iterator<Item = &str> {
        let clauses = match self {
            ToolMatcher::Bare => None,
            ToolMatcher::Arguments(ArgumentPatterns(clauses)) => Some(clauses),
        };
        clauses
            .into_iter()
            .flatten()
            .filter(|(_, Pattern(alternatives))| {
                alternatives.iter().any(|alternative| wildcard_in_url_host(alternative))
            })
            .map(|(argument, _)| argument.as_str())
    }
}

fn wildcard_in_url_host(pattern: &[PatternPart]) -> bool {
    pattern.windows(2).any(|pair| match pair {
        [PatternPart::Literal(literal), PatternPart::Wildcard] => literal
            .rsplit_once("://")
            .is_some_and(|(_, authority)| !authority.contains('/')),
        _ => false,
    })
}

pub(crate) fn wildcard_matches(pattern: &[PatternPart], value: &str) -> bool {
    let mut part = 0;
    let mut offset = 0;
    let mut wildcard = None;
    loop {
        match pattern.get(part) {
            Some(PatternPart::Wildcard) => {
                part += 1;
                wildcard = Some((part, offset));
            }
            Some(PatternPart::Literal(literal)) if value[offset..].starts_with(literal) => {
                part += 1;
                offset += literal.len();
            }
            None if offset == value.len() => return true,
            Some(PatternPart::Literal(_)) | None => {
                let Some((after, consumed)) = wildcard else {
                    return false;
                };
                let Some(next) = value[consumed..].chars().next() else {
                    return false;
                };
                offset = consumed + next.len_utf8();
                part = after;
                wildcard = Some((after, offset));
            }
        }
    }
}

fn push_wildcard(parts: &mut Vec<PatternPart>, literal: &mut String) {
    if !literal.is_empty() {
        parts.push(PatternPart::Literal(std::mem::take(literal)));
    }
    if !matches!(parts.last(), Some(PatternPart::Wildcard)) {
        parts.push(PatternPart::Wildcard);
    }
}

/// One `argument:pattern` clause, read from `chars` up to an unescaped `,` or the selector's
/// closing `)`; an unescaped `|` separates the pattern's alternatives. Returns the clause and
/// whether the selector closed here; `None` is a malformed clause.
fn parse_clause(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Option<(String, Pattern, bool)> {
    let mut argument = String::new();
    loop {
        match chars.next()? {
            ':' => break,
            // An argument name carries no escapes, so a backslash is malformed rather than
            // an escape here, and the clause and selector delimiters cannot appear in one.
            c if matches!(c, '(' | ')' | ',' | '\\') || c.is_control() => return None,
            c => argument.push(c),
        }
    }
    if argument.is_empty() {
        return None;
    }
    let mut alternatives = BTreeSet::new();
    let mut parts = Vec::new();
    let mut literal = String::new();
    let mut alternative = |parts: &mut Vec<PatternPart>, literal: &mut String| {
        if !literal.is_empty() {
            parts.push(PatternPart::Literal(std::mem::take(literal)));
        }
        alternatives.insert(std::mem::take(parts));
    };
    let closed = loop {
        match chars.next()? {
            '*' => push_wildcard(&mut parts, &mut literal),
            '\\' => match chars.next()? {
                next @ ('*' | ')' | '\\' | ',' | '|') => literal.push(next),
                _ => return None,
            },
            '|' => alternative(&mut parts, &mut literal),
            ',' => break false,
            ')' if chars.peek().is_none() => break true,
            ')' => return None,
            other => literal.push(other),
        }
    };
    alternative(&mut parts, &mut literal);
    Some((argument, Pattern(alternatives), closed))
}

/// What a `[[tool]]` declaration names once its argument selector is split off: one tool by
/// its exact name, or the wildcard — the contract covering every tool call the policy does not
/// name. The wildcard is not a tool name: it never keys the registry, never appears in a
/// listing, and carries no metadata or selector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ContractName {
    Wildcard,
    Named(ToolName),
}

impl ContractName {
    fn parse(tool: &str) -> ContractName {
        match tool {
            WILDCARD_SPELLING => ContractName::Wildcard,
            named => ContractName::Named(ToolName::new(named)),
        }
    }
}

/// Split an authored declaration name into the contract it names and the matcher that selects
/// it: `Tool` alone, or `Tool(argument:pattern[,argument:pattern...])`.
pub(crate) fn parse_tool_selector(authored: &str) -> Result<(ContractName, ToolMatcher), LoadError> {
    let malformed = || LoadError::MalformedToolSelector(authored.to_string());
    if !authored.contains(['(', ')']) {
        return (!authored.is_empty())
            .then(|| (ContractName::parse(authored), ToolMatcher::Bare))
            .ok_or_else(malformed);
    }
    let open = authored.find('(').ok_or_else(malformed)?;
    let tool = &authored[..open];
    if tool.is_empty() || tool.contains(')') {
        return Err(malformed());
    }
    let mut chars = authored[open + 1..].chars().peekable();
    let (argument, pattern, mut closed) = parse_clause(&mut chars).ok_or_else(malformed)?;
    let mut clauses = ArgumentPatterns::first(argument, pattern);
    while !closed {
        let (argument, pattern, next) = parse_clause(&mut chars).ok_or_else(malformed)?;
        clauses.and(argument, pattern).ok_or_else(malformed)?;
        closed = next;
    }
    Ok((ContractName::parse(tool), ToolMatcher::Arguments(clauses)))
}

/// Why an authored name cannot be respelled for another spelling of the same call.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RespellError {
    #[error("malformed tool selector {0:?}")]
    Malformed(String),
    #[error("argument {0:?} is read but not mapped")]
    Unmapped(String),
    #[error("two arguments are mapped onto argument {0:?}")]
    Collides(String),
    #[error("{0:?} is not an argument name a selector or placeholder can spell")]
    Unspellable(String),
}

/// Whether `name` reads back as one argument name in a selector clause and in a placeholder
/// segment: non-empty, no delimiter of either grammar, and no leading placeholder mark.
pub fn is_spellable_argument(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('$')
        && !name
            .chars()
            .any(|c| matches!(c, '(' | ')' | ',' | ':' | '\\' | '/') || c.is_control())
}

pub(crate) fn respelled_argument(arguments: &BTreeMap<String, String>, argument: &str) -> Result<String, RespellError> {
    let target = arguments
        .get(argument)
        .ok_or_else(|| RespellError::Unmapped(argument.to_string()))?;
    if !is_spellable_argument(target) {
        return Err(RespellError::Unspellable(target.clone()));
    }
    Ok(target.clone())
}

/// The argument names a tool declaration's selector clauses match on, in sorted order.
/// Returns an empty list for a bare declaration with no selector.
pub fn selector_arguments(authored: &str) -> Result<Vec<String>, RespellError> {
    let (_, matcher) = parse_tool_selector(authored).map_err(|_| RespellError::Malformed(authored.to_string()))?;
    let ToolMatcher::Arguments(ArgumentPatterns(clauses)) = matcher else {
        return Ok(Vec::new());
    };
    Ok(clauses.into_keys().collect())
}

/// `authored` for the tool `tool`, each selector argument renamed through `arguments`: the
/// same matcher over another tool's spelling of one call.
pub fn respell_declaration(
    authored: &str,
    tool: &str,
    arguments: &BTreeMap<String, String>,
) -> Result<String, RespellError> {
    let (_, matcher) = parse_tool_selector(authored).map_err(|_| RespellError::Malformed(authored.to_string()))?;
    let ToolMatcher::Arguments(ArgumentPatterns(clauses)) = matcher else {
        return Ok(tool.to_string());
    };
    let mut renamed = BTreeMap::new();
    for (argument, pattern) in clauses {
        let target = respelled_argument(arguments, &argument)?;
        if renamed.insert(target.clone(), pattern).is_some() {
            return Err(RespellError::Collides(target));
        }
    }
    let clauses: Vec<String> = renamed
        .iter()
        .map(|(argument, pattern)| format!("{argument}:{}", spell_pattern(pattern)))
        .collect();
    Ok(format!("{tool}({})", clauses.join(",")))
}

fn spell_pattern(Pattern(alternatives): &Pattern) -> String {
    let spell = |alternative: &Vec<PatternPart>| -> String {
        alternative
            .iter()
            .map(|part| match part {
                PatternPart::Wildcard => "*".to_string(),
                PatternPart::Literal(literal) => literal
                    .chars()
                    .flat_map(|c| match c {
                        '*' | ')' | '\\' | ',' | '|' => vec!['\\', c],
                        c => vec![c],
                    })
                    .collect(),
            })
            .collect()
    };
    alternatives.iter().map(spell).collect::<Vec<_>>().join("|")
}

/// The arguments of an authored declaration name whose pattern puts `*` inside a URL host. A
/// malformed selector names none: loading refuses it on its own.
pub fn url_host_wildcards(authored: &ToolName) -> Vec<String> {
    parse_tool_selector(authored.as_str())
        .map(|(_, matcher)| matcher.url_host_wildcards().map(str::to_string).collect())
        .unwrap_or_default()
}

#[cfg(test)]
pub(crate) fn contract_name(authored: &ToolName) -> Result<ContractName, LoadError> {
    parse_tool_selector(authored.as_str()).map(|(name, _)| name)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustChain {
    ranks: Vec<String>,
}

/// The most ranks a chain may hold: a rank is a [`Trust`] index held in a `u8`, so the chain cannot
/// exceed 256 ranks without a higher index silently truncating to a lower one.
pub const MAX_RANKS: usize = 256;

impl TrustChain {
    pub fn new(ranks: Vec<String>) -> Self {
        TrustChain { ranks }
    }

    /// Reject a chain that cannot map to distinct `u8` ranks: empty, over [`MAX_RANKS`] (index
    /// truncation), or with a repeated name (`rank_of` would silently alias the second to the first).
    pub fn validate(&self) -> Result<(), LoadError> {
        if self.ranks.is_empty() {
            return Err(LoadError::EmptyTrustChain);
        }
        if self.ranks.len() > MAX_RANKS {
            return Err(LoadError::TrustChainTooLong {
                len: self.ranks.len(),
                max: MAX_RANKS,
            });
        }
        for (i, rank) in self.ranks.iter().enumerate() {
            if self.ranks[..i].contains(rank) {
                return Err(LoadError::DuplicateRank(rank.clone()));
            }
        }
        Ok(())
    }

    pub fn rank_of(&self, name: &str) -> Option<Trust> {
        self.ranks.iter().position(|r| r == name).map(|i| Trust::new(i as u8))
    }

    pub fn name_of(&self, trust: Trust) -> Option<&str> {
        self.ranks.get(trust.rank() as usize).map(String::as_str)
    }

    /// Every rank name, lowest first.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.ranks.iter().map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.ranks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ranks.is_empty()
    }

    pub(crate) fn contains_rank(&self, trust: Trust) -> bool {
        (trust.rank() as usize) < self.ranks.len()
    }

    /// How a label held under this chain crosses to `arriving`, or `None` when both name the
    /// same ranks in the same order.
    pub(crate) fn crossing_to(&self, arriving: &TrustChain) -> Option<crate::label::TrustCrossing> {
        let arriving: Vec<&str> = arriving.names().collect();
        crate::label::TrustCrossing::between(self.names(), &arriving)
    }
}

/// The audience vocabulary an Annotator's answers may draw on: the built-in chain words, group
/// references, and literal readers, each admissible on its own. A vocabulary, not a union —
/// both chain words may be listed — and `public` is never a member: it is always admissible. A
/// produced audience is admitted when every atom of every clause is a member; a symbolic
/// member stays symbolic in the label exactly as a declaration writing it would, so membership
/// is the act's question, never the annotation's. On the wire it is its entry list, so a
/// vocabulary that arrives as data passes the same grammar a written one does.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<String>", into = "Vec<String>")]
pub struct AudienceVocabulary {
    chain: BTreeSet<ChainAudience>,
    groups: BTreeSet<GroupRef>,
    readers: BTreeSet<ReaderId>,
    /// Collections keyed by the call: each is instantiated into a group per call, so the
    /// mandate admits the one collection the call's arguments spell and no other.
    placeholders: BTreeSet<SelectorPlaceholder>,
}

impl TryFrom<Vec<String>> for AudienceVocabulary {
    type Error = AudienceSpelling;

    fn try_from(list: Vec<String>) -> Result<AudienceVocabulary, AudienceSpelling> {
        AudienceVocabulary::parse_entries(&list)
    }
}

impl From<AudienceVocabulary> for Vec<String> {
    fn from(vocabulary: AudienceVocabulary) -> Vec<String> {
        vocabulary.entries().collect()
    }
}

impl AudienceVocabulary {
    /// One written vocabulary list, entry by entry. `public` is refused — always admissible,
    /// never listed — and so are an argument placeholder, which belongs to a call argument, and
    /// a repeated entry. A selector placeholder is admitted: it names, per call, the collection
    /// the call's arguments spell. An empty list is the vocabulary that admits `public` alone.
    pub fn parse_entries(list: &[String]) -> Result<AudienceVocabulary, AudienceSpelling> {
        let mut vocabulary = AudienceVocabulary::default();
        for entry in list {
            if entry.starts_with('$') {
                return Err(AudienceSpelling::Placeholder(entry.clone()));
            }
            match crate::names::AudienceArgument::parse(entry) {
                Some(crate::names::AudienceArgument::Public) => return Err(AudienceSpelling::PublicListed),
                Some(crate::names::AudienceArgument::Chain(level)) => {
                    if !vocabulary.chain.insert(level) {
                        return Err(AudienceSpelling::Duplicate(entry.clone()));
                    }
                }
                Some(crate::names::AudienceArgument::Group(group)) => {
                    if !vocabulary.groups.insert(group) {
                        return Err(AudienceSpelling::Duplicate(entry.clone()));
                    }
                }
                Some(crate::names::AudienceArgument::Placeholder(placeholder)) => {
                    if !vocabulary.placeholders.insert(placeholder) {
                        return Err(AudienceSpelling::Duplicate(entry.clone()));
                    }
                }
                Some(crate::names::AudienceArgument::Reader(reader)) => {
                    if !vocabulary.readers.insert(reader) {
                        return Err(AudienceSpelling::Duplicate(entry.clone()));
                    }
                }
                None => return Err(AudienceSpelling::Unknown(entry.clone())),
            }
        }
        Ok(vocabulary)
    }

    /// The whole built-in chain: what an omitted bound admits before the policy's own names.
    fn whole_chain() -> AudienceVocabulary {
        AudienceVocabulary {
            chain: BTreeSet::from([ChainAudience::Self_, ChainAudience::Internal]),
            ..AudienceVocabulary::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.chain.is_empty() && self.groups.is_empty() && self.readers.is_empty() && self.placeholders.is_empty()
    }

    /// The canonical spellings, as a policy writes them: the chain words in chain order, then
    /// the group references (named, then source-qualified), then the selector placeholders,
    /// then the readers. The one rendering the consult declaration, the policy identity, and a
    /// description all use.
    pub fn entries(&self) -> impl Iterator<Item = String> + '_ {
        self.chain
            .iter()
            .map(|level| level.as_str().to_string())
            .chain(self.groups.iter().map(ToString::to_string))
            .chain(self.placeholders.iter().map(ToString::to_string))
            .chain(self.readers.iter().map(|reader| reader.as_str().to_string()))
    }

    pub fn placeholders(&self) -> impl Iterator<Item = &SelectorPlaceholder> {
        self.placeholders.iter()
    }

    /// Every audience-source provider this vocabulary names, by a `@provider:selector` mention
    /// or a selector placeholder.
    pub fn referenced_providers(&self) -> BTreeSet<String> {
        self.groups
            .iter()
            .filter_map(|group| match group {
                GroupRef::Source { provider, .. } => Some(provider.clone()),
                GroupRef::Named(_) => None,
            })
            .chain(
                self.placeholders
                    .iter()
                    .map(|placeholder| placeholder.provider().to_string()),
            )
            .collect()
    }

    /// The vocabulary for one call: each selector placeholder becomes the groups the call's
    /// arguments spell. A vocabulary without placeholders is its own instantiation; a call
    /// that fills no placeholder — never a minted one — has no vocabulary.
    pub fn instantiate(
        &self,
        arguments: &serde_json::Value,
    ) -> Result<AudienceVocabulary, crate::contract::UnfilledPlaceholder> {
        let mut instantiated = AudienceVocabulary {
            placeholders: BTreeSet::new(),
            ..self.clone()
        };
        for placeholder in &self.placeholders {
            instantiated.groups.extend(placeholder.instantiate(arguments)?);
        }
        Ok(instantiated)
    }

    pub(crate) fn group_atoms(&self) -> impl Iterator<Item = SymbolicAtom> + '_ {
        self.groups.iter().cloned().map(SymbolicAtom::Group)
    }

    /// Whether every atom of one clause is a member: the one admission test for a produced
    /// audience, the same at the runtime's answer seam and in the engine's check.
    pub fn permits_clause(&self, clause: &Clause) -> bool {
        clause.chain().is_none_or(|level| self.chain.contains(&level))
            && clause.groups().all(|group| self.groups.contains(group))
            && clause.readers().iter().all(|reader| self.readers.contains(reader))
    }

    fn add_clause(&mut self, clause: &Clause) {
        self.chain.extend(clause.chain());
        self.groups.extend(clause.groups().cloned());
        self.readers.extend(clause.readers().iter().cloned());
    }

    fn add_declared(&mut self, audience: &DeclaredAudience) {
        if let DeclaredAudience::Union(clause) = audience {
            self.add_clause(clause);
        }
    }

    fn add_audience(&mut self, audience: &Audience) {
        for clause in audience.clauses() {
            self.add_clause(clause);
        }
    }

    /// The other vocabulary's static entries — its chain levels, groups and readers. A
    /// selector placeholder is left behind: it reads the arguments of the calls its own
    /// annotator sees and names no audience anywhere else.
    fn extend_static(&mut self, other: &AudienceVocabulary) {
        self.chain.extend(other.chain.iter().copied());
        self.groups.extend(other.groups.iter().cloned());
        self.readers.extend(other.readers.iter().cloned());
    }
}

/// A registered Annotator: the boundary the policy routes per-call annotation through, named by
/// declarations that carry `annotator = "..."` instead of static semantics. Each optional field
/// narrows the vocabulary its produced annotations may draw on; an omitted field is the whole
/// policy vocabulary — every chain rank, the whole audience chain with every group and every
/// literal reader the policy writes, every declared attention mark, every declared effect kind.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnnotatorDeclaration {
    pub name: AnnotatorName,
    #[serde(default)]
    pub trust: Option<BTreeSet<Trust>>,
    #[serde(default)]
    pub audiences: Option<AudienceVocabulary>,
    #[serde(default)]
    pub marks: Option<BTreeSet<MarkName>>,
    #[serde(default)]
    pub effects: Option<BTreeSet<EffectKind>>,
}

/// One Annotator's compiled mandate: the closed vocabulary a produced annotation may use, with
/// every omitted bound resolved to the whole policy vocabulary at load. The engine holds the
/// answer to it at the check; the runtime restates it to the Annotator so an implementation
/// knows the vocabulary before it answers. `public` is always an admissible
/// audience state — the audience vocabulary names what a restricted answer may draw on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnnotatorMandate {
    trust: BTreeSet<Trust>,
    audiences: AudienceVocabulary,
    marks: BTreeSet<MarkName>,
    effects: BTreeSet<EffectKind>,
}

impl AnnotatorMandate {
    pub fn trust_ranks(&self) -> impl Iterator<Item = Trust> + '_ {
        self.trust.iter().copied()
    }

    pub fn audiences(&self) -> &AudienceVocabulary {
        &self.audiences
    }

    pub fn marks(&self) -> impl Iterator<Item = &MarkName> {
        self.marks.iter()
    }

    pub fn effects(&self) -> impl Iterator<Item = &EffectKind> {
        self.effects.iter()
    }

    /// The mandate for one call: its audience vocabulary with every selector placeholder
    /// instantiated from the call's arguments.
    pub fn instantiate(
        &self,
        arguments: &serde_json::Value,
    ) -> Result<AnnotatorMandate, crate::contract::UnfilledPlaceholder> {
        Ok(AnnotatorMandate {
            audiences: self.audiences.instantiate(arguments)?,
            ..self.clone()
        })
    }

    pub(crate) fn permits_trust(&self, trust: Trust) -> bool {
        self.trust.contains(&trust)
    }

    pub fn permits_clause(&self, clause: &Clause) -> bool {
        self.audiences.permits_clause(clause)
    }

    pub fn permits_mark(&self, mark: &MarkName) -> bool {
        self.marks.contains(mark)
    }

    pub fn permits_effect(&self, effect: &EffectKind) -> bool {
        self.effects.contains(effect)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryConfig {
    pub trust_chain: TrustChain,
    pub tools: Vec<ToolDeclaration>,
    /// The registered Annotators, by name. A tool declaration routing through a name not
    /// registered here is a load error.
    #[serde(default)]
    pub annotators: Vec<AnnotatorDeclaration>,
    pub authorities: Vec<Authority>,
    pub sanitizers: Vec<Sanitizer>,
    /// The recorder each tool declaration names, keyed by the declaration's written name — the
    /// tool name with its argument selector, or the wildcard's `"*"`. A key that names no
    /// declaration is a load error. Routing only: a recorder never enters a decision.
    pub recorders: BTreeMap<String, crate::names::RecorderName>,
    /// The audience side of the policy: registered sources, the chain mappings, the configured
    /// named audiences, and the identity implementation. All of it is policy meaning; how a
    /// deployment reaches a source or the identity implementation never enters.
    #[serde(default)]
    pub audience: AudienceConfig,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum LoadError {
    #[error("empty trust chain: at least one rank required")]
    EmptyTrustChain,
    #[error("trust chain too long: {len} ranks (a rank is a u8, so at most {max})")]
    TrustChainTooLong { len: usize, max: usize },
    #[error("duplicate trust rank {0:?} in the chain")]
    DuplicateRank(String),
    #[error(
        "the wildcard tool \"*\" declares static semantics — it covers calls without a matching explicit contract, so it routes through an annotator: give it `annotator` and nothing else"
    )]
    WildcardStatic,
    #[error(
        "the wildcard tool \"*\" carries metadata or an argument selector — it covers calls without a matching explicit contract, so it describes none of them"
    )]
    WildcardMetadata,
    #[error("the policy writes more than one wildcard tool \"*\"")]
    DuplicateWildcard,
    #[error(
        "the wildcard tool \"*\" routes through annotator {0}, whose mandate reads call arguments through a selector placeholder — a wildcard covers calls whose arguments the policy does not describe"
    )]
    WildcardPlaceholderMandate(String),
    #[error("duplicate tool contract: {0}")]
    DuplicateTool(String),
    #[error("malformed tool selector {0:?}")]
    MalformedToolSelector(String),
    #[error("provider-run tool {0} cannot use an argument selector")]
    ProviderRunSelector(String),
    #[error("tool {0} has more than u32::MAX ordered contracts")]
    TooManyToolVariants(String),
    #[error("duplicate annotator: {0}")]
    DuplicateAnnotator(String),
    #[error("tool {tool} names annotator {annotator}, which the policy does not register")]
    UnknownAnnotator { tool: String, annotator: String },
    #[error("recorder {recorder} is bound to {tool}, which the policy does not declare")]
    UnknownRecorderTool { tool: String, recorder: String },
    #[error(
        "provider-run tool {0} routes through an Annotator: its result reaches the model inside the inference call, so nothing would consume a per-call annotation"
    )]
    ProviderRunAnnotated(String),
    #[error("duplicate authority: {0}")]
    DuplicateAuthority(String),
    #[error("duplicate sanitizer: {0}")]
    DuplicateSanitizer(String),
    #[error("authority {0} has an empty mandate (covers nothing)")]
    EmptyMandate(String),
    #[error(
        "authority {authority} excepts tag {tag:?}, which no tool carries or which its own `tags` name — the exception would cover nothing"
    )]
    ExceptedTag { authority: String, tag: String },
    #[error("authority {0} permits `blocked`, the reserved mark no authority may attend")]
    ReservedMark(String),
    #[error("trust rank {rank} out of the chain (length {len}) in {context}")]
    RankOutOfChain { rank: u8, len: usize, context: String },
    #[error(
        "tool {tool}: {count} worst-case alternative remedy plans exceed the planner cap of {max} — reduce the requirement entries, the competent authorities, or the clearing tools, or raise `[limits] planner_cap`"
    )]
    TooManyPlanAlternatives { tool: String, count: u128, max: u128 },
    #[error(
        "confined-return stage: {count} worst-case sanitizer alternatives exceed the planner cap of {max} — reduce the registered output sanitizers or raise `[limits] planner_cap`"
    )]
    TooManyReturnPlanAlternatives { count: u128, max: u128 },
    #[error("{context}: hint is {len} characters, over the maximum {max}")]
    HintTooLong { context: String, len: usize, max: usize },
    #[error(
        "{context}: {reader:?} is not a literal reader ID — `public`, `self`, and `internal` are audience states, and the `@` mark is reserved for group references"
    )]
    NonLiteralReader { context: String, reader: String },
    #[error("{context}: {fault} — a policy-written audience reference must resolve at load")]
    UnroutableAudience { context: String, fault: Unroutable },
    #[error("audience source provider {0:?} is registered more than once")]
    DuplicateAudienceProvider(String),
    #[error(
        "audience source provider name {0:?} is malformed: a provider is a non-empty name without `:` or a leading `@`"
    )]
    MalformedAudienceProvider(String),
    #[error("named audience name {0:?} is malformed: a name is non-empty, written bare, and holds no `:`")]
    MalformedNamedAudience(String),
    #[error("named audience @{0} is configured more than once")]
    DuplicateNamedAudience(String),
    #[error("named audience @{0} lists no sources")]
    EmptyAudienceFrom(String),
    #[error("the deployment declaration names unregistered tool {tool} in {slot}")]
    UnknownDeploymentTool {
        slot: crate::profile::CoverageSlot,
        tool: String,
    },
    #[error("overlapping tool rules {first} and {second} declare incompatible executors")]
    ConflictingToolExecutors { first: String, second: String },
    #[error(
        "tool {tool} is provider-run and cannot be a confined result point: its result reaches the model inside the inference call, before any host could withhold it"
    )]
    ConfinedProviderRun { tool: String },
    #[error(
        "tool {tool} is provider-run and its delta reads a selector placeholder: a provider-run result arrives with no call to read the placeholder from"
    )]
    ProviderRunPlaceholder { tool: String },
    #[error(
        "tool {tool} forwards a selector placeholder: `forwards` labels content the call sends whatever its arguments say, so it is written as a literal"
    )]
    ForwardsPlaceholder { tool: String },
    #[error(
        "tool {tool} names an Annotator and requires `contains` with a placeholder: a floor beside an Annotator names its readers literally"
    )]
    AnnotatedRecipientPlaceholder { tool: String },
    #[error("tool {tool}: on_no_answer requires no attention mark, so an outage would release the call unreviewed")]
    FallbackWithoutAttention { tool: String },
    #[error(
        "tool {tool}: on_no_answer reads a placeholder; a no-answer fallback is static and names its audiences literally"
    )]
    FallbackPlaceholder { tool: String },
    #[error(
        "sanitizer {sanitizer} registers on tool_output but the deployment confines no application point — neither a result point nor, under context control, a child's return"
    )]
    OutputSanitizerUncovered { sanitizer: String },
    #[error(
        "sanitizer {0} registers on tool_input with a trust transition: only the `contains` check reads an input substitution, so a trust `to` can never help a call and the sanitizer would sit inert"
    )]
    InputSanitizerTrust(String),
    #[error(
        "sanitizer attest-schema declares an audience mandate: the reserved builtin vouches the channel shape, and structure claims only trust"
    )]
    AttestSchemaAudienceMandate,
    #[error(
        "sanitizer attest-schema lacks the tool_output point: the quarantine exit it is reserved for is a child-return crossing, a tool_output application"
    )]
    AttestSchemaNotOutput,
    #[error(
        "sanitizer attest-schema declares a scope: a child return originates from no tool, so the reserved builtin is unscoped"
    )]
    AttestSchemaScoped,
    #[error("provider-run tool {tool} declares {construct}: a provider-run contract may declare only a static delta")]
    ProviderRunConstruct {
        tool: String,
        construct: crate::profile::ProviderRunConstruct,
    },
    #[error(
        "{context} binds audience argument {argument:?}, which {fault}: an audience argument is a required top-level string, so `parameters` may not declare it as another type"
    )]
    AudienceBindingSchema {
        context: String,
        argument: String,
        fault: crate::params::PropertyFault,
    },
}

/// The planner cap: the most alternatives one current-stage plan menu may hold — per
/// tool, the grouped-assignment product times its release paths plus its direct-redispatch
/// candidates; per catalogue, the confined child-return menu. The bound keeps enumeration total
/// (no runtime truncation: "every sound alternative" is literal). A declared contract is held to
/// it at load. An annotated one has its requirements only per call: at load it must fit a call
/// that asks for one attention mark and one history requirement, and each produced annotation is
/// held to it when the call is checked ([`Registry::admits_requirements`]), so the marks and
/// effects a policy names never add up against each other. An `on_no_answer` fallback is counted
/// at load alone, with one `contains` and the confinement of the declaration's own name: with a
/// second `contains`, or for a confined tool that only a wildcard covers, its menu can be larger
/// than the cap, and is still listed whole. Deployment configuration
/// sets it via `[limits] planner_cap`; omitted, the cap is 4096. The bound is a sum as much as
/// a product: for an annotated tool every emitting tool in the catalogue counts as a
/// redispatch candidate, so the default admits a catalogue of a few thousand tools before a
/// deployment has to raise it. Zero is unrepresentable: every stage's worst case is at least
/// one, so a zero cap would refuse every registry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlannerCap(u128);

impl PlannerCap {
    /// `None` for zero — refuse it at the configuration boundary rather than carry a cap that
    /// cannot admit any tool.
    pub fn new(cap: u64) -> Option<PlannerCap> {
        (cap > 0).then_some(PlannerCap(cap as u128))
    }
}

impl Default for PlannerCap {
    fn default() -> Self {
        PlannerCap(4096)
    }
}

/// A produced annotation whose requirements open more alternative remedy plans than the planner
/// cap admits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("its requirements give {count} alternative remedy plans, over the planner cap of {max}; it must ask for fewer")]
pub struct TooManyRequirements {
    pub count: u128,
    pub max: u128,
}

/// The longest hint a registration may carry. OpenAPPA includes Authority and Sanitizer hints in
/// remedy offers and embeds component hints in model consult system prompts. Bounding the hint
/// length prevents trusted configuration from flooding either context. A sentence or two is the
/// intended shape.
pub const MAX_HINT_CHARS: usize = 512;

/// The longest [`ContextHint`](crate::authority::ContextHint): a context provider's hint or the
/// deployment's. It describes an environment rather than one component, so it may run longer.
pub const MAX_CONTEXT_HINT_CHARS: usize = 2048;

/// The remedy components the planner cap counts against: every registered authority and
/// sanitizer, and each Annotator's resolved mandate, which bounds the marks and the history it
/// may require.
struct Remedies<'a> {
    authorities: &'a [Authority],
    sanitizers: &'a BTreeMap<SanitizerName, Sanitizer>,
    annotators: &'a BTreeMap<AnnotatorName, AnnotatorMandate>,
}

/// The checkable tools a blocked call may redispatch through, indexed once so the planner-cap lint
/// does not rescan the catalogue for every declaration.
#[derive(Default)]
struct RedispatchCandidates<'a> {
    annotated: usize,
    emitting: usize,
    emitters: BTreeMap<&'a EffectKind, usize>,
    /// Per kind, every effect set of two or more kinds holding it. Such a candidate is in
    /// `emitters` once per kind, but a declaration counts it once however many priors it meets.
    overlapping: BTreeMap<&'a EffectKind, Vec<WideEffectSet>>,
}

struct WideEffectSet {
    ordinal: usize,
    candidates: usize,
}

impl<'a> RedispatchCandidates<'a> {
    fn new(tools: &[&'a ToolDeclaration]) -> Self {
        let mut index = Self::default();
        let mut wide_sets: BTreeMap<&EffectSet, usize> = BTreeMap::new();
        for candidate in tools {
            match candidate {
                ToolDeclaration::Annotated { .. } => index.annotated += 1,
                ToolDeclaration::Declared(tool) if tool.emits.is_empty() => {}
                ToolDeclaration::Declared(tool) => {
                    index.emitting += 1;
                    for kind in tool.emits.iter() {
                        *index.emitters.entry(kind).or_default() += 1;
                    }
                    if tool.emits.len() > 1 {
                        *wide_sets.entry(&tool.emits).or_default() += 1;
                    }
                }
            }
        }
        for (ordinal, (set, candidates)) in wide_sets.into_iter().enumerate() {
            for kind in set.iter() {
                let sets = index.overlapping.entry(kind).or_default();
                sets.push(WideEffectSet { ordinal, candidates });
            }
        }
        index
    }

    /// What an Annotator may require is unknown at load, so every candidate that emits at all
    /// stays counted.
    fn annotated_redispatches(&self) -> usize {
        self.annotated + self.emitting
    }

    fn redispatches(&self, declaration: &ToolDeclaration) -> usize {
        let tool = match declaration {
            ToolDeclaration::Annotated { .. } => return self.annotated_redispatches(),
            ToolDeclaration::Declared(tool) => tool,
        };
        let priors: BTreeSet<&EffectKind> = tool
            .requires
            .history
            .iter()
            .filter_map(|requirement| match requirement {
                HistoryRequirement::Prior(kind) => Some(kind),
                HistoryRequirement::NoPrior(_) => None,
            })
            .collect();
        let emitted: usize = priors.iter().filter_map(|kind| self.emitters.get(kind)).sum();
        // An Annotated candidate's emits are unknown at load; the cap is the only bound, so it
        // stays counted wherever a prior could match it.
        match priors.len() {
            0 => 0,
            1 => self.annotated + emitted,
            _ => {
                let mut met: Vec<&WideEffectSet> = priors
                    .iter()
                    .filter_map(|prior| self.overlapping.get(prior))
                    .flatten()
                    .collect();
                // Stable: each kind's sets are already in ordinal order, so this merges runs.
                met.sort_by_key(|set| set.ordinal);
                let repeated: usize = met
                    .windows(2)
                    .filter(|pair| pair[0].ordinal == pair[1].ordinal)
                    .map(|pair| pair[1].candidates)
                    .sum();
                self.annotated + emitted - repeated
            }
        }
    }
}

/// How many authorities of one policy are competent for a requirement on a tool with these tags.
/// The lint reads no directory, so a comparison that would need membership answers stays counted:
/// ruling such an authority out would UNDERCOUNT, and the cap is the only bound on how many plans
/// one block surfaces. Only a definitive non-cover drops out.
struct Competence<'a> {
    authorities: &'a [Authority],
    tags: &'a [TagName],
    context: &'a MembershipContext<'a>,
}

impl Competence<'_> {
    fn covering(&self, gap: &crate::check::Gap) -> usize {
        self.authorities
            .iter()
            .filter(|authority| crate::plan::covers_gap(authority, gap, self.tags, self.context))
            .count()
    }

    fn mark(&self, mark: &MarkName) -> usize {
        self.covering(&crate::check::Gap::Attention(mark.clone()))
    }

    fn history(&self, requirement: &HistoryRequirement) -> usize {
        self.covering(&match requirement {
            HistoryRequirement::NoPrior(kind) => crate::check::Gap::NoPrior(kind.clone()),
            HistoryRequirement::Prior(kind) => crate::check::Gap::Prior(kind.clone()),
        })
    }

    fn any_trust(&self) -> usize {
        self.authorities
            .iter()
            .filter(|authority| authority.in_scope(self.tags) && authority.mandate.trust_ceiling.is_some())
            .count()
    }

    fn any_readers(&self) -> usize {
        self.authorities
            .iter()
            .filter(|authority| authority.in_scope(self.tags) && authority.mandate.reader_ceiling.is_some())
            .count()
    }

    /// A static `includes` is decided at load wherever the derivability calculus settles it.
    fn includes(&self, recipients: &DeclaredAudience) -> usize {
        let gap = crate::check::Gap::Includes {
            recipients: recipients.clone(),
        };
        self.authorities
            .iter()
            .filter(|authority| {
                authority.mandate.reader_ceiling.is_some()
                    && authority.in_scope(self.tags)
                    && !matches!(
                        crate::plan::gap_cover(authority, &gap, self.tags, self.context),
                        Evaluation::Fails
                    )
            })
            .count()
    }

    /// The most ways the requirements one contract writes can be assigned to authorities.
    fn assignments(&self, requires: &Requires) -> u128 {
        let trust = requires.trust_floor().map(|floor| {
            self.covering(&crate::check::Gap::TrustFloor {
                required: floor,
                actual: floor,
            })
        });
        let includes = distinct(requires.audience_requirements())
            .into_iter()
            .map(|requirement| match requirement {
                AudienceRequirement::Includes(RecipientSpec::Static(recipients)) => self.includes(recipients),
                // A placeholder's recipients come from the call, so nothing about the gap is
                // known here.
                AudienceRequirement::Includes(RecipientSpec::Placeholder(_) | RecipientSpec::Selector(_)) => {
                    self.any_readers()
                }
            });
        trust
            .into_iter()
            .chain(includes)
            .map(choices)
            .fold(1, u128::saturating_mul)
            .saturating_mul(self.history_product(&requires.history))
            .saturating_mul(self.mark_product(requires.attention_marks()))
    }

    fn history_product(&self, history: &[HistoryRequirement]) -> u128 {
        distinct(history)
            .into_iter()
            .map(|requirement| choices(self.history(requirement)))
            .fold(1, u128::saturating_mul)
    }

    fn mark_product(&self, marks: &[MarkName]) -> u128 {
        distinct(marks)
            .into_iter()
            .map(|mark| choices(self.mark(mark)))
            .fold(1, u128::saturating_mul)
    }

    /// The assignments an annotated declaration must leave room for at load. Its requirements
    /// exist only per call, so this takes a produced floor, a produced `contains`, the mark with
    /// the most competent authorities and the history requirement with the most waivers — or what
    /// the route's `on_no_answer` fallback requires, where that is more. An annotation that asks
    /// for more than one of each is held to the cap when it is produced.
    fn annotated_assignments(&self, mandate: &AnnotatorMandate, fallback: Option<&ProducedAnnotation>) -> u128 {
        let widest_mark = mandate
            .marks()
            .map(|mark| choices(self.mark(mark)))
            .max()
            .unwrap_or(1)
            .max(fallback.map_or(1, |fallback| self.mark_product(fallback.requires.attention_marks())));
        // Only an effect some authority waives can add a competent authority.
        let waived: BTreeSet<&EffectKind> = self
            .authorities
            .iter()
            .flat_map(|authority| authority.mandate.prior_waivers.iter().chain(&authority.mandate.waivers))
            .collect();
        let widest_history = mandate
            .effects()
            .filter(|effect| waived.contains(effect))
            .flat_map(|effect| {
                [
                    HistoryRequirement::Prior(effect.clone()),
                    HistoryRequirement::NoPrior(effect.clone()),
                ]
            })
            .map(|requirement| choices(self.history(&requirement)))
            .max()
            .unwrap_or(1)
            .max(fallback.map_or(1, |fallback| self.history_product(&fallback.requires.history)));
        self.annotated_labels(1)
            .saturating_mul(widest_mark)
            .saturating_mul(widest_history)
    }

    /// The assignments of one produced annotation. Its marks and its history are the ones it
    /// asks for. Its label requirements join the declaration's own `floor`: the two trust floors
    /// make one gap, and each different `contains` makes its own.
    fn produced_assignments(&self, floor: &[AudienceRequirement], requires: &Requires) -> u128 {
        let contains = requires
            .audience_requirements()
            .iter()
            .chain(floor)
            .cloned()
            .collect::<Vec<_>>();
        self.annotated_labels(distinct(&contains).len().max(1))
            .saturating_mul(self.mark_product(requires.attention_marks()))
            .saturating_mul(self.history_product(&requires.history))
    }

    /// A trust floor and `contains` audience requirements, from the Annotator or from the
    /// declaration's own floor.
    fn annotated_labels(&self, contains: usize) -> u128 {
        let contains = u32::try_from(contains).unwrap_or(u32::MAX);
        choices(self.any_trust()).saturating_mul(choices(self.any_readers()).saturating_pow(contains))
    }
}

/// A requirement no authority covers opens no assignment and closes none: it leaves the product.
fn choices(competent: usize) -> u128 {
    competent.max(1) as u128
}

fn distinct<T: PartialEq>(entries: &[T]) -> Vec<&T> {
    entries.iter().fold(Vec::new(), |mut seen, entry| {
        if !seen.contains(&entry) {
            seen.push(entry);
        }
        seen
    })
}

/// The most alternatives one call-stage menu of this declaration may hold when its requirements
/// have `assignments` assignments and `redispatches` tools may meet its priors.
fn plan_alternatives(
    declaration: &ToolDeclaration,
    confined: bool,
    context_control: bool,
    assignments: u128,
    redispatches: usize,
    sanitizers: &BTreeMap<SanitizerName, Sanitizer>,
    context: &MembershipContext<'_>,
) -> u128 {
    let tags = declaration.tags();
    let applicable = match declaration {
        _ if !confined => 0,
        // A produced output label exists only per call, so no load-time `may_admit` filter can
        // rule a sanitizer out.
        ToolDeclaration::Annotated { .. } => sanitizers
            .values()
            .filter(|sanitizer| !sanitizer.name.is_attest_schema())
            .filter(|sanitizer| sanitizer.on.output && sanitizer.applies_to(tags))
            .count(),
        ToolDeclaration::Declared(tool)
            if tool.delta.symbolic_atoms().next().is_some() || tool.delta.selector_placeholder().is_some() =>
        {
            sanitizers
                .values()
                .filter(|sanitizer| !sanitizer.name.is_attest_schema())
                .filter(|sanitizer| sanitizer.on.output && sanitizer.applies_to(tags))
                .count()
        }
        ToolDeclaration::Declared(tool) => {
            let output = tool.output_label();
            sanitizers
                .values()
                .filter(|sanitizer| !sanitizer.name.is_attest_schema())
                .filter(|sanitizer| {
                    sanitizer.on.output
                        && sanitizer.applies_to(tags)
                        && sanitizer.transition.may_admit(&output, context)
                })
                .count()
        }
    };
    // Acceptance is always one settlement. A confined side-effecting result adds withholding
    // beside every applicable output sanitizer. An Annotator may declare effects per call.
    let may_emit = match declaration {
        ToolDeclaration::Annotated { .. } => true,
        ToolDeclaration::Declared(tool) => !tool.emits.is_empty(),
    };
    let settlements = applicable + 1 + usize::from(confined && may_emit);
    // Under context control any call may be a marked spawn, whose every plan ends in one of the
    // return declarations: the bare floor, or the floor behind an untagged output sanitizer.
    let returns = match context_control {
        true => worst_case_return_options(sanitizers),
        false => 1,
    };
    let input_hops = sanitizers
        .values()
        .filter(|sanitizer| sanitizer.on.input && sanitizer.applies_to(tags))
        .count();
    assignments
        .saturating_mul(settlements as u128)
        .saturating_mul(returns as u128)
        .saturating_add(redispatches as u128)
        .saturating_add(input_hops as u128)
        .max(worst_case_confined_stage(sanitizers, confined, tags))
}

fn worst_case_plan_alternatives(
    declaration: &ToolDeclaration,
    confined: bool,
    context_control: bool,
    candidates: &RedispatchCandidates<'_>,
    remedies: &Remedies<'_>,
    context: &MembershipContext<'_>,
) -> u128 {
    let competence = Competence {
        authorities: remedies.authorities,
        tags: declaration.tags(),
        context,
    };
    let assignments = match declaration {
        ToolDeclaration::Declared(tool) => competence.assignments(&tool.requires),
        ToolDeclaration::Annotated {
            annotator,
            on_no_answer,
            ..
        } => competence.annotated_assignments(
            remedies
                .annotators
                .get(annotator)
                .expect("an annotated declaration names a registered annotator"),
            on_no_answer.as_ref(),
        ),
    };
    plan_alternatives(
        declaration,
        confined,
        context_control,
        assignments,
        candidates.redispatches(declaration),
        remedies.sanitizers,
        context,
    )
}

fn worst_case_confined_stage(
    sanitizers: &BTreeMap<SanitizerName, Sanitizer>,
    confined: bool,
    tags: &[TagName],
) -> u128 {
    if !confined {
        return 1;
    }
    1u128.saturating_add(
        sanitizers
            .values()
            .filter(|sanitizer| !sanitizer.name.is_attest_schema())
            .filter(|sanitizer| sanitizer.on.output && sanitizer.applies_to(tags))
            .count() as u128,
    )
}

fn worst_case_return_options(sanitizers: &BTreeMap<SanitizerName, Sanitizer>) -> usize {
    1 + sanitizers
        .values()
        .filter(|sanitizer| sanitizer.on.output && sanitizer.applies_to(&[]))
        .count()
}

/// The wildcard's spelling in a policy: `[[tool]] name = "*"` covers every tool call the policy
/// has no matching explicit contract for, and routes each covered call through its annotator.
pub(crate) const WILDCARD_SPELLING: &str = "*";

/// A selected declaration: a named one by its key in the registry's `tools`, or the wildcard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SelectedRule {
    Declared((ToolName, usize)),
    Wildcard,
}

/// How the registry classifies a proposed tool name: declared and checkable, declared as
/// provider-run (never checked), or covered by the wildcard — annotated per call. A name in
/// none of these classes has no contract at all, and a proposal naming it is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    Declared,
    ProviderRun,
    Wildcard,
}

/// The validated, indexed, immutable registry: the engine's whole static capability, declarations
/// and coverage together. The deployment profile splits the catalogue at build: provider-run
/// tools live apart from the checkable declarations, so the check, plan enumeration,
/// redispatch offers, and the planner-cap bound exclude them by construction — no call site
/// filters. The profile itself rides along, so plan and branch enumeration read confinement and
/// context control from the one capability object they already hold.
#[derive(Clone, Debug)]
pub struct Registry {
    trust_chain: TrustChain,
    audience_vocabulary: AudienceVocabulary,
    tools: BTreeMap<ToolName, Vec<(ToolMatcher, ToolDeclaration)>>,
    /// Declaration order is significant when precise and server-independent
    /// names overlap. Entries point into the immutable per-name variant lists.
    tool_order: Vec<(ToolName, usize)>,
    /// Only leaves with a server-independent rule need cross-name lookup.
    mcp_order: BTreeMap<String, Vec<(ToolName, usize)>>,
    provider_run: BTreeMap<ToolName, ToolAnnotation>,
    /// The wildcard declaration, when the policy writes one: the Annotated declaration every
    /// tool call without a matching explicit contract resolves to. In no tool-name listing; the
    /// policy identity carries it through the declared configuration.
    wildcard: Option<ToolDeclaration>,
    /// The recorder each declaration names: by base name and ordinal within `tools`, and the
    /// wildcard's apart.
    recorders: BTreeMap<(ToolName, usize), crate::names::RecorderName>,
    wildcard_recorder: Option<crate::names::RecorderName>,
    annotators: BTreeMap<AnnotatorName, AnnotatorMandate>,
    authorities: Vec<Authority>,
    attention_marks: BTreeSet<MarkName>,
    sanitizers: BTreeMap<SanitizerName, Sanitizer>,
    audience: AudienceRegistry,
    /// The declared audience configuration as loaded — what the policy identity carries;
    /// the validated registry beside it is derived and never serialized.
    audience_config: crate::audience::AudienceConfig,
    profile: crate::profile::DeploymentProfile,
    planner_cap: PlannerCap,
    /// The tools a blocked annotated call may redispatch through, counted at load.
    annotated_redispatches: usize,
}

impl Registry {
    /// Build and validate the catalogue under the deployment profile: structural lints, the
    /// provider-run split, and the profile-exact planner-cap bound. The profile-blind
    /// form does not exist — [`crate::engine::Engine::open`] is the one public path here.
    pub(crate) fn build(
        config: RegistryConfig,
        planner_cap: PlannerCap,
        profile: crate::profile::DeploymentProfile,
    ) -> Result<Registry, LoadError> {
        config.trust_chain.validate()?;
        for declaration in &config.tools {
            let (ContractName::Named(name), _) = parse_tool_selector(declaration.name().as_str())? else {
                continue;
            };
            if name.is_name_selector() {
                for (exception, class) in profile.executor_exceptions() {
                    if name.matches_name(exception)
                        && profile.executor_class(&name) != *class
                        && (profile.is_provider_run(&name) || *class == crate::profile::ExecutorClass::ProviderRun)
                    {
                        return Err(LoadError::ConflictingToolExecutors {
                            first: name.as_str().into(),
                            second: exception.as_str().into(),
                        });
                    }
                }
            }
        }
        let audience_vocabulary = configured_audience_vocabulary(&config, &profile);
        let audience = validated_audience_registry(&config.audience)?;
        let mut direct = BTreeSet::new();
        for clause in profile.starting_label().audience.clauses() {
            check_literal(clause.readers(), || "starting label".to_string())?;
        }
        direct.extend(check_routable(
            &audience,
            profile.starting_label().audience.symbolic_atoms(),
            || "starting label".to_string(),
        )?);

        // Sanitizers index first: the child return-sanitizer binding validates against them.
        let mut sanitizers = BTreeMap::new();
        for sanitizer in config.sanitizers {
            let context = || format!("sanitizer {}", sanitizer.name.as_str());
            if sanitizer.name.is_attest_schema() {
                if matches!(sanitizer.transition, DeclaredTransition::Audience { .. }) {
                    return Err(LoadError::AttestSchemaAudienceMandate);
                }
                if !sanitizer.on.output {
                    return Err(LoadError::AttestSchemaNotOutput);
                }
                if !sanitizer.scope.is_unscoped() {
                    return Err(LoadError::AttestSchemaScoped);
                }
            }
            match &sanitizer.transition {
                DeclaredTransition::Trust { from_floor, to } => {
                    check_rank(&config.trust_chain, Some(*from_floor), || format!("{} from", context()))?;
                    check_rank(&config.trust_chain, Some(*to), || format!("{} to", context()))?;
                    if sanitizer.on.input {
                        return Err(LoadError::InputSanitizerTrust(sanitizer.name.as_str().to_string()));
                    }
                }
                DeclaredTransition::Audience { from_includes, to } => {
                    direct.extend(check_declared(&audience, from_includes, || {
                        format!("{} from", context())
                    })?);
                    direct.extend(check_declared(&audience, to, || format!("{} to", context()))?);
                }
            }
            if sanitizers.insert(sanitizer.name.clone(), sanitizer.clone()).is_some() {
                return Err(LoadError::DuplicateSanitizer(sanitizer.name.as_str().to_string()));
            }
        }

        // Annotators index next: a tool declaration routing through one validates against them.
        let mut annotator_declarations: BTreeMap<AnnotatorName, AnnotatorDeclaration> = BTreeMap::new();
        for annotator in config.annotators {
            let context = || format!("annotator {}", annotator.name.as_str());
            for rank in annotator.trust.iter().flatten() {
                check_rank(&config.trust_chain, Some(*rank), context)?;
            }
            if let Some(audiences) = &annotator.audiences {
                direct.extend(check_routable(&audience, audiences.group_atoms(), context)?);
                for placeholder in audiences.placeholders() {
                    check_placeholder(&audience, placeholder, context)?;
                }
            }
            let name = annotator.name.clone();
            if annotator_declarations.insert(name.clone(), annotator).is_some() {
                return Err(LoadError::DuplicateAnnotator(name.as_str().to_string()));
            }
        }

        let carried_tags: BTreeSet<TagName> = config
            .tools
            .iter()
            .flat_map(|declaration| declaration.tags().iter().cloned())
            .collect();
        let mut tools: BTreeMap<ToolName, Vec<(ToolMatcher, ToolDeclaration)>> = BTreeMap::new();
        let mut tool_order = Vec::new();
        let mut provider_run: BTreeMap<ToolName, ToolAnnotation> = BTreeMap::new();
        let mut wildcard: Option<ToolDeclaration> = None;
        let mut unbound_recorders = config.recorders;
        let mut recorders = BTreeMap::new();
        let mut wildcard_recorder = None;
        for mut declaration in config.tools {
            let recorder = unbound_recorders.remove(declaration.name().as_str());
            let (contract, matcher) = parse_tool_selector(declaration.name().as_str())?;
            // An audience argument binding implies its schema: the argument is a required
            // top-level string, so a minted call always carries a value the binding can read.
            let bound_arguments = audience_arguments(&declaration, &annotator_declarations);
            if !bound_arguments.is_empty() {
                let tool_name = declaration.name().as_str().to_string();
                let parameters = match &mut declaration {
                    ToolDeclaration::Declared(tool) => &mut tool.parameters,
                    ToolDeclaration::Annotated { parameters, .. } => parameters,
                };
                for (argument, shape) in bound_arguments {
                    *parameters = parameters.require_argument(&argument, shape).map_err(|fault| {
                        LoadError::AudienceBindingSchema {
                            context: format!("tool {tool_name}"),
                            argument,
                            fault,
                        }
                    })?;
                }
            }
            let base_name = match contract {
                ContractName::Named(name) => name,
                ContractName::Wildcard => {
                    Self::admit_wildcard(&declaration, &matcher, &annotator_declarations)?;
                    check_fallback(&config.trust_chain, &audience, &declaration, &mut direct)?;
                    if wildcard.replace(declaration).is_some() {
                        return Err(LoadError::DuplicateWildcard);
                    }
                    wildcard_recorder = recorder;
                    continue;
                }
            };
            declaration.set_name(base_name);
            match &declaration {
                ToolDeclaration::Declared(tool) => {
                    check_rank(&config.trust_chain, tool.delta.trust, || {
                        format!("tool {} delta", tool.name.as_str())
                    })?;
                    check_rank(&config.trust_chain, tool.requires.trust_floor(), || {
                        format!("tool {} trust floor", tool.name.as_str())
                    })?;
                    match tool.delta.audience.as_ref() {
                        Some(DeltaAudience::Static(declared)) => {
                            direct.extend(check_declared(&audience, declared, || {
                                format!("tool {} delta", tool.name.as_str())
                            })?);
                        }
                        Some(DeltaAudience::Selector(placeholder)) => {
                            check_placeholder(&audience, placeholder, || format!("tool {} delta", tool.name.as_str()))?;
                        }
                        None => {}
                    }
                    check_rank(&config.trust_chain, tool.forwards.trust, || {
                        format!("tool {} forwards", tool.name.as_str())
                    })?;
                    match tool.forwards.audience.as_ref() {
                        Some(DeltaAudience::Static(declared)) => {
                            direct.extend(check_declared(&audience, declared, || {
                                format!("tool {} forwards", tool.name.as_str())
                            })?);
                        }
                        Some(DeltaAudience::Selector(_)) => {
                            return Err(LoadError::ForwardsPlaceholder {
                                tool: tool.name.as_str().to_string(),
                            });
                        }
                        None => {}
                    }
                    for requirement in tool.requires.audience_requirements() {
                        match requirement {
                            AudienceRequirement::Includes(RecipientSpec::Static(recipients)) => {
                                direct.extend(check_declared(&audience, recipients, || {
                                    format!("tool {} contains", tool.name.as_str())
                                })?);
                            }
                            AudienceRequirement::Includes(RecipientSpec::Selector(placeholder)) => {
                                check_placeholder(&audience, placeholder, || {
                                    format!("tool {} contains", tool.name.as_str())
                                })?;
                            }
                            AudienceRequirement::Includes(RecipientSpec::Placeholder(_)) => {}
                        }
                    }
                }
                ToolDeclaration::Annotated {
                    name,
                    annotator,
                    requires,
                    delta_trust,
                    ..
                } => {
                    if !annotator_declarations.contains_key(annotator) {
                        return Err(LoadError::UnknownAnnotator {
                            tool: name.as_str().to_string(),
                            annotator: annotator.as_str().to_string(),
                        });
                    }
                    check_rank(&config.trust_chain, *delta_trust, || {
                        format!("tool {} delta", name.as_str())
                    })?;
                    check_rank(&config.trust_chain, requires.trust_floor, || {
                        format!("tool {} trust floor", name.as_str())
                    })?;
                    for requirement in &requires.audience {
                        let AudienceRequirement::Includes(RecipientSpec::Static(recipients)) = requirement else {
                            return Err(LoadError::AnnotatedRecipientPlaceholder {
                                tool: name.as_str().to_string(),
                            });
                        };
                        direct.extend(check_declared(&audience, recipients, || {
                            format!("tool {} contains", name.as_str())
                        })?);
                    }
                    check_fallback(&config.trust_chain, &audience, &declaration, &mut direct)?;
                }
            }
            if profile.is_provider_run(declaration.name()) {
                if matcher != ToolMatcher::Bare {
                    return Err(LoadError::ProviderRunSelector(declaration.name().as_str().into()));
                }
                let ToolDeclaration::Declared(tool) = declaration else {
                    return Err(LoadError::ProviderRunAnnotated(declaration.name().as_str().to_string()));
                };
                if tool.delta.selector_placeholder().is_some() {
                    return Err(LoadError::ProviderRunPlaceholder {
                        tool: tool.name.as_str().to_string(),
                    });
                }
                let name = tool.name.clone();
                if provider_run
                    .keys()
                    .any(|rule| rule.matches_name(&name) || name.matches_name(rule))
                {
                    return Err(LoadError::DuplicateTool(name.as_str().to_string()));
                }
                if provider_run.insert(name.clone(), tool).is_some() {
                    return Err(LoadError::DuplicateTool(name.as_str().to_string()));
                }
            } else {
                let variants = tools.entry(declaration.name().clone()).or_default();
                if ToolDeclarationId::new(variants.len()).is_none() {
                    return Err(LoadError::TooManyToolVariants(declaration.name().as_str().to_string()));
                }
                tool_order.push((declaration.name().clone(), variants.len()));
                if let Some(recorder) = recorder {
                    recorders.insert((declaration.name().clone(), variants.len()), recorder);
                }
                variants.push((matcher, declaration));
            }
        }
        if let Some((tool, recorder)) = unbound_recorders.into_iter().next() {
            return Err(LoadError::UnknownRecorderTool {
                tool,
                recorder: recorder.as_str().to_string(),
            });
        }

        let mut seen_authorities = BTreeMap::new();
        for authority in &config.authorities {
            if authority.mandate.is_empty() {
                return Err(LoadError::EmptyMandate(authority.name.as_str().to_string()));
            }
            if authority.mandate.attends.named().iter().any(MarkName::is_blocked) {
                return Err(LoadError::ReservedMark(authority.name.as_str().to_string()));
            }
            check_rank(&config.trust_chain, authority.mandate.trust_ceiling, || {
                format!("authority {} trust ceiling", authority.name.as_str())
            })?;
            if let Some(ceiling) = &authority.mandate.reader_ceiling {
                direct.extend(check_declared(&audience, ceiling, || {
                    format!("authority {} reader ceiling", authority.name.as_str())
                })?);
            }
            if seen_authorities.insert(authority.name.clone(), ()).is_some() {
                return Err(LoadError::DuplicateAuthority(authority.name.as_str().to_string()));
            }
            // An excepted tag no tool carries excepts nothing: a misspelt one would leave the
            // authority covering the very tools the deployer meant to keep from it.
            for tag in &authority.except {
                let excepted = || LoadError::ExceptedTag {
                    authority: authority.name.as_str().to_string(),
                    tag: tag.as_str().to_string(),
                };
                if authority.scope.tags.contains(tag) || !carried_tags.contains(tag) {
                    return Err(excepted());
                }
            }
        }

        // Attention names are a policy vocabulary, not an authority vocabulary. A policy may
        // deliberately use the reserved `blocked` as an unremediable denial while registering
        // no authority at all. An Annotator must be able to produce those marks, but still
        // remains confined to names the policy declares somewhere — and an annotator's own
        // explicit mark bound is itself such a declaration. A catch-all mandate names
        // nothing: it attends whatever the rest of the policy declares.
        let attention_marks: BTreeSet<MarkName> = tools
            .values()
            .flatten()
            .map(|(_, d)| d)
            .chain(wildcard.as_ref())
            .flat_map(|declaration| {
                declaration
                    .declared()
                    .map(|tool| tool.requires.attention_marks())
                    .or_else(|| {
                        declaration
                            .on_no_answer()
                            .map(|fallback| fallback.requires.attention_marks())
                    })
                    .unwrap_or_default()
                    .iter()
                    .cloned()
            })
            .chain(
                provider_run
                    .values()
                    .flat_map(|tool| tool.requires.attention_marks().iter().cloned()),
            )
            .chain(
                config
                    .authorities
                    .iter()
                    .flat_map(|authority| authority.mandate.attends.named().iter().cloned()),
            )
            .chain(
                annotator_declarations
                    .values()
                    .flat_map(|annotator| annotator.marks.iter().flatten().cloned()),
            )
            .collect();

        // The policy's whole effect vocabulary: every kind a declaration emits or requires, and
        // every kind an annotator's explicit bound names.
        let effect_kinds: BTreeSet<EffectKind> = tools
            .values()
            .flatten()
            .map(|(_, d)| d)
            .chain(wildcard.as_ref())
            .flat_map(|declaration| {
                let (emits, history) = match declaration {
                    ToolDeclaration::Declared(tool) => (&tool.emits, &tool.requires.history),
                    ToolDeclaration::Annotated {
                        on_no_answer: Some(fallback),
                        ..
                    } => (&fallback.emits, &fallback.requires.history),
                    ToolDeclaration::Annotated { on_no_answer: None, .. } => return Vec::new(),
                };
                emits
                    .iter()
                    .cloned()
                    .chain(history.iter().map(|requirement| match requirement {
                        HistoryRequirement::Prior(kind) | HistoryRequirement::NoPrior(kind) => kind.clone(),
                    }))
                    .collect::<Vec<_>>()
            })
            .chain(provider_run.values().flat_map(|tool| {
                tool.emits
                    .iter()
                    .cloned()
                    .chain(tool.requires.history.iter().map(|requirement| match requirement {
                        HistoryRequirement::Prior(kind) | HistoryRequirement::NoPrior(kind) => kind.clone(),
                    }))
                    .collect::<Vec<_>>()
            }))
            .chain(
                annotator_declarations
                    .values()
                    .flat_map(|annotator| annotator.effects.iter().flatten().cloned()),
            )
            .collect();

        // Resolve each mandate's omitted bounds to the whole policy vocabulary, now that the
        // vocabulary is known.
        let every_rank: BTreeSet<Trust> = (0..config.trust_chain.len())
            .map(|rank| Trust::new(rank as u8))
            .collect();
        let annotators: BTreeMap<AnnotatorName, AnnotatorMandate> = annotator_declarations
            .into_iter()
            .map(|(name, declaration)| {
                let mandate = AnnotatorMandate {
                    trust: declaration.trust.unwrap_or_else(|| every_rank.clone()),
                    audiences: declaration.audiences.unwrap_or_else(|| audience_vocabulary.clone()),
                    marks: declaration.marks.unwrap_or_else(|| attention_marks.clone()),
                    effects: declaration.effects.unwrap_or_else(|| effect_kinds.clone()),
                };
                (name, mandate)
            })
            .collect();

        // The planner-cap lint runs the same cover evaluation planning runs, against the
        // policy facts alone: the declared `within` assertions and no directory answers.
        let no_expansions = Expansions::default();
        let membership_context =
            MembershipContext::new(audience.within_assertions(), audience.providers(), &no_expansions);

        let checkable_tools: Vec<&ToolDeclaration> = tools
            .iter()
            .filter(|(name, _)| !name.is_name_selector())
            .flat_map(|(_, variants)| variants)
            .map(|(_, d)| d)
            .collect();
        let redispatch_candidates = RedispatchCandidates::new(&checkable_tools);
        let annotated_redispatches = redispatch_candidates.annotated_redispatches();
        for declaration in tools.values().flatten().map(|(_, d)| d).chain(wildcard.as_ref()) {
            let count = worst_case_plan_alternatives(
                declaration,
                profile.confines_result(declaration.name()),
                profile.context_control(),
                &redispatch_candidates,
                &Remedies {
                    authorities: &config.authorities,
                    sanitizers: &sanitizers,
                    annotators: &annotators,
                },
                &membership_context,
            );
            if count > planner_cap.0 {
                return Err(LoadError::TooManyPlanAlternatives {
                    tool: declaration.name().as_str().to_string(),
                    count,
                    max: planner_cap.0,
                });
            }
        }

        let audience = audience.with_direct(direct);
        // Exact-only policies retain their existing canonical name order. With
        // overlapping names the authored order is part of the policy identity.
        if !tools.keys().any(ToolName::is_name_selector) {
            tool_order.sort_by(|(a, _), (b, _)| a.cmp(b));
        }
        let mut mcp_order: BTreeMap<String, Vec<(ToolName, usize)>> = tools
            .keys()
            .filter(|name| name.is_name_selector())
            .filter_map(|name| {
                name.as_str()
                    .strip_prefix("mcp/*/")
                    .map(|leaf| (leaf.to_string(), Vec::new()))
            })
            .collect();
        for (name, ordinal) in &tool_order {
            if let Some((_, leaf)) = name.as_str().strip_prefix("mcp/").and_then(|name| name.split_once('/'))
                && let Some(ordered) = mcp_order.get_mut(leaf)
            {
                ordered.push((name.clone(), *ordinal));
            }
        }
        Ok(Registry {
            trust_chain: config.trust_chain,
            audience_vocabulary,
            tools,
            tool_order,
            mcp_order,
            provider_run,
            wildcard,
            recorders,
            wildcard_recorder,
            annotators,
            authorities: config.authorities,
            attention_marks,
            sanitizers,
            audience,
            audience_config: config.audience,
            profile,
            planner_cap,
            annotated_redispatches,
        })
    }

    /// The wildcard covers calls without a matching explicit contract, so it is an Annotated
    /// declaration and nothing more: metadata and an argument selector describe a specific
    /// tool, so it carries none.
    fn admit_wildcard(
        declaration: &ToolDeclaration,
        matcher: &ToolMatcher,
        annotators: &BTreeMap<AnnotatorName, AnnotatorDeclaration>,
    ) -> Result<(), LoadError> {
        let ToolDeclaration::Annotated {
            tags,
            description,
            parameters,
            annotator,
            ..
        } = declaration
        else {
            return Err(LoadError::WildcardStatic);
        };
        let Some(declared) = annotators.get(annotator) else {
            return Err(LoadError::UnknownAnnotator {
                tool: WILDCARD_SPELLING.to_string(),
                annotator: annotator.as_str().to_string(),
            });
        };
        if declared
            .audiences
            .as_ref()
            .is_some_and(|audiences| audiences.placeholders().next().is_some())
        {
            return Err(LoadError::WildcardPlaceholderMandate(annotator.as_str().to_string()));
        }
        if *matcher != ToolMatcher::Bare
            || !tags.is_empty()
            || description.is_some()
            || *parameters != crate::params::ToolParameters::open()
        {
            return Err(LoadError::WildcardMetadata);
        }
        Ok(())
    }

    /// The validated audience registry: sources, chain mappings, named audiences, `within`
    /// assertions, and the identity implementation.
    pub fn audience(&self) -> &AudienceRegistry {
        &self.audience
    }

    /// The declared audience configuration, for the policy identity document.
    pub fn audience_config(&self) -> &crate::audience::AudienceConfig {
        &self.audience_config
    }

    pub fn profile(&self) -> &crate::profile::DeploymentProfile {
        &self.profile
    }

    pub fn trust_chain(&self) -> &TrustChain {
        &self.trust_chain
    }

    /// The closed audience vocabulary of this policy. `public` is the reserved unrestricted
    /// state; the remaining entries are the chain words, the groups, and the literal readers
    /// the policy writes, in canonical order.
    pub fn audiences(&self) -> impl Iterator<Item = String> + '_ {
        std::iter::once("public".to_string()).chain(self.audience_vocabulary.entries())
    }

    /// Classify by name before argument selection. Explicit variants classify a name as
    /// declared even when a particular call will fall through to the wildcard. `None` is
    /// a name no contract covers: a proposal naming it is refused.
    ///
    /// [`WILDCARD_SPELLING`] is the wildcard contract's own spelling and never a tool a host
    /// dispatches, so a proposal naming it names no tool: it classifies as `None` even under a
    /// policy that writes the wildcard, rather than resolving to the contract that covers
    /// everything else.
    pub fn classify(&self, name: &ToolName) -> Option<ToolKind> {
        if name.as_str() == WILDCARD_SPELLING || name.is_name_selector() {
            None
        } else if self.tools.contains_key(name) || self.matching_variants(name.clone()).next().is_some() {
            Some(ToolKind::Declared)
        } else if self.provider_run.keys().any(|rule| rule.matches_name(name)) {
            Some(ToolKind::ProviderRun)
        } else if self.wildcard.is_some() {
            Some(ToolKind::Wildcard)
        } else {
            None
        }
    }

    /// Whether the policy declares this checkable tool exactly. Deployment coverage and
    /// provider-result admission read this: the wildcard covers a name at a proposal, but a
    /// deployment declaration naming an unwritten tool is a typo.
    pub(crate) fn declared(&self, name: &ToolName) -> bool {
        self.classify(name) == Some(ToolKind::Declared)
    }

    /// The first declaration of a name, for tests that register one declaration per tool.
    #[cfg(test)]
    pub(crate) fn tool(&self, name: &ToolName) -> Option<&ToolDeclaration> {
        match self.classify(name)? {
            ToolKind::Declared => self.matching_variants(name.clone()).next().map(|(_, d)| d),
            ToolKind::ProviderRun => None,
            ToolKind::Wildcard => self.wildcard.as_ref(),
        }
    }

    /// The declaration this registry selects for a call, by its tool and arguments. A call
    /// recorded at one policy revision is read at another, whose declarations stand in another
    /// order: no record carries a selection, so each registry selects afresh.
    pub fn declaration(&self, call: &crate::value::ResolvedCall) -> Option<&ToolDeclaration> {
        self.select_tool(call.tool(), call.arguments())
            .map(|(_, declaration)| declaration)
    }

    /// What this registry's own declaration says a result of `call` carries, beside what the
    /// call's release pinned: a static declaration's delta for a call that carries no pin, and
    /// an Annotated declaration's `delta_trust` for a call that carries one. `None` where it
    /// declares no such call. A pin's produced fields are never read here: they keep the trust
    /// chain of the revision that pinned them, and the release's terms already carry them.
    pub(crate) fn declared_output(&self, call: &crate::value::ResolvedCall) -> Option<crate::label::Label> {
        match (self.declaration(call)?, call.annotation()) {
            (ToolDeclaration::Declared(_), None) => {
                self.annotation_of(call).map(|annotation| annotation.output_label())
            }
            (ToolDeclaration::Annotated { delta_trust, .. }, Some(_)) => Some(
                crate::contract::Delta {
                    trust: *delta_trust,
                    audience: None,
                }
                .output_label(),
            ),
            (ToolDeclaration::Declared(_), Some(_)) | (ToolDeclaration::Annotated { .. }, None) => None,
        }
    }

    /// The one annotation this call is judged under: its declaration's static annotation,
    /// borrowed, or the annotation its pin materializes under the declaration — the
    /// declaration's operational metadata around the pinned semantic fields. `None` when the
    /// call names no declaration, or names an Annotated declaration while carrying no pin —
    /// the caller decides whether that is a missing annotation to request or a record to
    /// refuse. Whether a carried pin is *admissible* is
    /// [`crate::check::validate_annotation`]'s question, not this lookup's.
    pub(crate) fn annotation_of<'a>(
        &'a self,
        call: &'a crate::value::ResolvedCall,
    ) -> Option<std::borrow::Cow<'a, ToolAnnotation>> {
        let declaration = self.declaration(call)?;
        let annotation = match call.annotation() {
            Some(pinned) => std::borrow::Cow::Owned(pinned.tool_annotation(declaration, call.tool())),
            None => {
                let annotation = declaration.declared()?;
                if annotation.name == *call.tool() {
                    std::borrow::Cow::Borrowed(annotation)
                } else {
                    let mut annotation = annotation.clone();
                    annotation.name = call.tool().clone();
                    std::borrow::Cow::Owned(annotation)
                }
            }
        };
        // The one place a call meets its contract: a delta placeholder is bound here, so every
        // label read from the annotation downstream is static. A minted call fills it; a
        // recorded call that does not was never minted here and has no annotation.
        match annotation.bound_to(call.arguments()).ok()? {
            Some(bound) => Some(std::borrow::Cow::Owned(bound)),
            None => Some(annotation),
        }
    }

    pub(crate) fn select_tool(
        &self,
        name: &ToolName,
        arguments: &serde_json::Value,
    ) -> Option<(ToolDeclarationId, &ToolDeclaration)> {
        match self.classify(name)? {
            ToolKind::Declared => self
                .matching_variants(name.clone())
                .map(|(matcher, declaration)| (matcher, declaration))
                .chain(
                    self.wildcard
                        .iter()
                        .map(|declaration| (&ToolMatcher::Bare, declaration)),
                )
                .enumerate()
                .find_map(|(ordinal, (matcher, declaration))| {
                    if matcher.matches(arguments) {
                        ToolDeclarationId::new(ordinal).map(|id| (id, declaration))
                    } else {
                        None
                    }
                }),
            ToolKind::ProviderRun => None,
            ToolKind::Wildcard => self
                .wildcard
                .as_ref()
                .map(|declaration| (ToolDeclarationId::default(), declaration)),
        }
    }

    /// The recorder the declaration this registry selects for `call` names, where it names one.
    pub fn recorder(&self, call: &crate::value::ResolvedCall) -> Option<&crate::names::RecorderName> {
        match self.selected_rule(call.tool(), call.arguments())? {
            SelectedRule::Declared(key) => self.recorders.get(&key),
            SelectedRule::Wildcard => self.wildcard_recorder.as_ref(),
        }
    }

    /// The declaration [`Registry::select_tool`] selects, by its key in `tools`.
    pub(crate) fn selected_rule(&self, name: &ToolName, arguments: &serde_json::Value) -> Option<SelectedRule> {
        let wildcard = self.wildcard.as_ref().map(|_| SelectedRule::Wildcard);
        match self.classify(name)? {
            ToolKind::Declared => self
                .matching_keys(name.clone())
                .find(|(matcher, _)| matcher.matches(arguments))
                .map(|(_, key)| SelectedRule::Declared(key))
                .or(wildcard),
            ToolKind::ProviderRun => None,
            ToolKind::Wildcard => wildcard,
        }
    }

    /// Every recorder a declaration names, once each.
    pub fn recorders(&self) -> BTreeSet<&crate::names::RecorderName> {
        self.recorders.values().chain(&self.wildcard_recorder).collect()
    }

    /// [`Registry::matching_variants`] in the same order, each with its key in `tools`.
    fn matching_keys(&self, name: ToolName) -> impl Iterator<Item = (&ToolMatcher, (ToolName, usize))> {
        let overlap = name
            .as_str()
            .strip_prefix("mcp/")
            .and_then(|name| name.split_once('/'))
            .and_then(|(_, leaf)| self.mcp_order.get(leaf));
        let exact = if overlap.is_none() {
            self.tools.get_key_value(&name)
        } else {
            None
        };
        let exact = exact.into_iter().flat_map(|(key, variants)| {
            variants
                .iter()
                .enumerate()
                .map(move |(ordinal, (matcher, _))| (matcher, (key.clone(), ordinal)))
        });
        exact.chain(
            overlap
                .into_iter()
                .flatten()
                .filter(move |(rule, _)| rule.matches_name(&name))
                .map(|(rule, ordinal)| (&self.tools[rule][*ordinal].0, (rule.clone(), *ordinal))),
        )
    }

    /// The ordinal of the declaration this registry selects for `call`.
    #[cfg(test)]
    pub(crate) fn selected(&self, call: &crate::value::ResolvedCall) -> Option<ToolDeclarationId> {
        self.select_tool(call.tool(), call.arguments()).map(|(id, _)| id)
    }

    /// Whether a proposal naming this tool has a checkable declaration: written exactly, or
    /// covered by the wildcard. A provider-run tool or a name nothing covers has none.
    pub(crate) fn contains_tool(&self, name: &ToolName) -> bool {
        matches!(self.classify(name), Some(ToolKind::Declared | ToolKind::Wildcard))
    }

    pub fn variants(&self, name: &ToolName) -> impl Iterator<Item = &ToolDeclaration> {
        // A bare explicit contract always matches, making the wildcard unreachable. Otherwise
        // planners must account for its per-call annotation when judging every possible variant.
        let fallback = matches!(self.classify(name), Some(ToolKind::Declared | ToolKind::Wildcard))
            && !self
                .matching_variants(name.clone())
                .any(|(matcher, _)| matches!(matcher, ToolMatcher::Bare));
        self.matching_variants(name.clone())
            .map(|(_, d)| d)
            .chain(self.wildcard.iter().filter(move |_| fallback))
    }

    /// The variants some call to this tool can select: those up to the first that matches every
    /// call. [`Registry::select_tool`] takes the first match, so no call reaches a later one.
    pub(crate) fn reachable_variants(&self, name: &ToolName) -> impl Iterator<Item = &ToolDeclaration> {
        let always = self
            .matching_variants(name.clone())
            .position(|(matcher, _)| matches!(matcher, ToolMatcher::Bare));
        self.variants(name).take(always.map_or(usize::MAX, |first| first + 1))
    }

    fn matching_variants(&self, name: ToolName) -> impl Iterator<Item = &(ToolMatcher, ToolDeclaration)> {
        let overlap = name
            .as_str()
            .strip_prefix("mcp/")
            .and_then(|name| name.split_once('/'))
            .and_then(|(_, leaf)| self.mcp_order.get(leaf));
        let exact = if overlap.is_none() { self.tools.get(&name) } else { None };
        exact.into_iter().flatten().chain(
            overlap
                .into_iter()
                .flatten()
                .filter(move |(rule, _)| rule.matches_name(&name))
                .map(|(rule, ordinal)| &self.tools[rule][*ordinal]),
        )
    }

    /// The declared annotation of a provider-run tool: never checked or planned; its
    /// static `delta` is what an exposed result is admitted under. Always static — a
    /// provider-run declaration routing through an Annotator is refused at load.
    pub fn provider_run_annotation(&self, name: &ToolName) -> Option<&ToolAnnotation> {
        self.provider_run
            .iter()
            .find(|(rule, _)| rule.matches_name(name))
            .map(|(_, annotation)| annotation)
    }

    pub fn provider_run_annotations(&self) -> impl Iterator<Item = &ToolAnnotation> {
        self.provider_run.values()
    }

    pub fn tools(&self) -> impl Iterator<Item = &ToolDeclaration> {
        self.tools.values().flatten().map(|(_, d)| d)
    }

    pub(crate) fn tool_names(&self) -> impl Iterator<Item = &ToolName> {
        self.tools.keys().filter(|name| !name.is_name_selector())
    }

    /// The declarations in selection order: any two whose names a call can share are tried in
    /// this relative order, so a position here ranks a declaration against every rival.
    pub(crate) fn selection_order(&self) -> &[(ToolName, usize)] {
        &self.tool_order
    }

    /// Every declaration the policy identity hashes over: the ordered contracts and, when
    /// the policy writes one, the wildcard — its presence and its annotator change what an
    /// unwritten tool call does, so two policies differing only there are different policies.
    pub(crate) fn semantic_tools(&self) -> impl Iterator<Item = (&ToolMatcher, &ToolDeclaration)> {
        self.tool_order
            .iter()
            .map(|(name, ordinal)| &self.tools[name][*ordinal])
            .map(|(matcher, d)| (matcher, d))
            .chain(self.wildcard.iter().map(|d| (&ToolMatcher::Bare, d)))
    }

    /// One registered Annotator's compiled mandate, with every omitted bound already resolved
    /// to the policy vocabulary.
    /// Whether a call's arguments fill every selector placeholder its declaration reads: a
    /// static contract's own, or the mandate's of the Annotator an annotated tool routes
    /// through. Part of minting a call, so the check and the annotation consult only ever meet
    /// a filled placeholder.
    pub(crate) fn placeholders_filled(
        &self,
        declaration: &ToolDeclaration,
        arguments: &serde_json::Value,
    ) -> Result<(), crate::params::ArgumentError> {
        let placeholders: Vec<&SelectorPlaceholder> = match declaration {
            ToolDeclaration::Declared(tool) => tool.selector_placeholders().collect(),
            ToolDeclaration::Annotated { annotator, .. } => self
                .annotator_mandate(annotator)
                .into_iter()
                .flat_map(|mandate| mandate.audiences().placeholders())
                .collect(),
        };
        for placeholder in placeholders {
            placeholder.instantiate(arguments)?;
        }
        Ok(())
    }

    pub fn annotator_mandate(&self, name: &AnnotatorName) -> Option<&AnnotatorMandate> {
        self.annotators.get(name)
    }

    /// Whether the requirements produced for one call of this annotated declaration keep its plan
    /// menu within the planner cap. `called` is the tool the call names, which a wildcard's
    /// declaration does not. Load leaves room for one mark and one history requirement
    /// (see [`PlannerCap`]); an answer that asks for more is counted here, before it is pinned,
    /// so the menu is never cut short.
    pub fn admits_requirements(
        &self,
        declaration: &ToolDeclaration,
        called: &ToolName,
        requires: &Requires,
    ) -> Result<(), TooManyRequirements> {
        let floor = match declaration {
            ToolDeclaration::Annotated { requires, .. } => requires.audience.as_slice(),
            ToolDeclaration::Declared(_) => &[],
        };
        let no_expansions = Expansions::default();
        let context = MembershipContext::new(
            self.audience.within_assertions(),
            self.audience.providers(),
            &no_expansions,
        );
        let competence = Competence {
            authorities: &self.authorities,
            tags: declaration.tags(),
            context: &context,
        };
        let count = plan_alternatives(
            declaration,
            self.profile.confines_result(called),
            self.profile.context_control(),
            competence.produced_assignments(floor, requires),
            self.annotated_redispatches,
            &self.sanitizers,
            &context,
        );
        match count <= self.planner_cap.0 {
            true => Ok(()),
            false => Err(TooManyRequirements {
                count,
                max: self.planner_cap.0,
            }),
        }
    }

    pub fn annotators(&self) -> impl Iterator<Item = (&AnnotatorName, &AnnotatorMandate)> {
        self.annotators.iter()
    }

    pub fn authorities(&self) -> &[Authority] {
        &self.authorities
    }

    /// Every attention mark declared by a static tool requirement, an authority permit, or an
    /// annotator's explicit bound, in stable name order. This is the closed policy vocabulary an
    /// Annotator's answer may draw on; a mark need not have an authority remedy and may
    /// deliberately make a call unexecutable.
    pub fn attention_marks(&self) -> impl Iterator<Item = &MarkName> {
        self.attention_marks.iter()
    }

    pub fn authority(&self, name: &AuthorityName) -> Option<&Authority> {
        self.authorities.iter().find(|a| &a.name == name)
    }

    pub fn sanitizer(&self, name: &SanitizerName) -> Option<&Sanitizer> {
        self.sanitizers.get(name)
    }

    pub fn sanitizers(&self) -> impl Iterator<Item = &Sanitizer> {
        self.sanitizers.values()
    }
}

#[cfg(test)]
impl Registry {
    pub(crate) fn build_covered(config: RegistryConfig) -> Result<Registry, LoadError> {
        Registry::build_covered_with_cap(config, PlannerCap::default())
    }

    pub(crate) fn build_covered_with_cap(
        config: RegistryConfig,
        planner_cap: PlannerCap,
    ) -> Result<Registry, LoadError> {
        let profile = crate::profile::covering_profile(&config);
        Registry::build(config, planner_cap, profile)
    }
}

/// The call arguments a tool's audience bindings read: each `$argument` recipient and each
/// argument of a selector placeholder in its delta, its `contains`, or — for an
/// Annotator-routed tool — its annotator's mandate.
fn audience_arguments(
    declaration: &ToolDeclaration,
    annotators: &BTreeMap<AnnotatorName, AnnotatorDeclaration>,
) -> BTreeSet<(String, ArgumentShape)> {
    let selector_arguments = |placeholder: &SelectorPlaceholder| {
        placeholder
            .arguments()
            .map(|argument| (argument.to_string(), ArgumentShape::StringOrStrings))
            .collect::<Vec<_>>()
    };
    match declaration {
        ToolDeclaration::Declared(tool) => {
            let recipients = tool
                .requires
                .audience_requirements()
                .iter()
                .filter_map(|requirement| match requirement {
                    AudienceRequirement::Includes(RecipientSpec::Placeholder(argument)) => {
                        Some((argument.clone(), ArgumentShape::String))
                    }
                    AudienceRequirement::Includes(_) => None,
                });
            recipients
                .chain(tool.selector_placeholders().flat_map(selector_arguments))
                .collect()
        }
        ToolDeclaration::Annotated { annotator, .. } => annotators
            .get(annotator)
            .into_iter()
            .flat_map(|declared| declared.audiences.iter().flat_map(AudienceVocabulary::placeholders))
            .flat_map(selector_arguments)
            .collect(),
    }
}

/// A fallback is a static annotation that loads under the declared rules, names only literal
/// audiences (no call-argument placeholders), and must require at least one attention mark so
/// an outage never releases a call unreviewed.
fn check_fallback(
    chain: &TrustChain,
    audience: &AudienceRegistry,
    declaration: &ToolDeclaration,
    direct: &mut BTreeSet<SelectorSpec>,
) -> Result<(), LoadError> {
    let Some(fallback) = declaration.on_no_answer() else {
        return Ok(());
    };
    let tool = declaration.name().as_str();
    if fallback.requires.attention_marks().is_empty() {
        return Err(LoadError::FallbackWithoutAttention { tool: tool.to_string() });
    }
    for delta in fallback.delta.deltas() {
        check_rank(chain, delta.trust, || format!("tool {tool} on_no_answer delta"))?;
        match delta.audience.as_ref() {
            Some(DeltaAudience::Static(declared)) => {
                direct.extend(check_declared(audience, declared, || {
                    format!("tool {tool} on_no_answer delta")
                })?);
            }
            Some(DeltaAudience::Selector(_)) => {
                return Err(LoadError::FallbackPlaceholder { tool: tool.to_string() });
            }
            None => {}
        }
    }
    check_rank(chain, fallback.requires.trust_floor(), || {
        format!("tool {tool} on_no_answer trust floor")
    })?;
    check_rank(chain, fallback.forwards.trust, || {
        format!("tool {tool} on_no_answer forwards")
    })?;
    match fallback.forwards.audience.as_ref() {
        Some(DeltaAudience::Static(declared)) => {
            direct.extend(check_declared(audience, declared, || {
                format!("tool {tool} on_no_answer forwards")
            })?);
        }
        Some(DeltaAudience::Selector(_)) => {
            return Err(LoadError::FallbackPlaceholder { tool: tool.to_string() });
        }
        None => {}
    }
    for requirement in fallback.requires.audience_requirements() {
        match requirement {
            AudienceRequirement::Includes(RecipientSpec::Static(recipients)) => {
                direct.extend(check_declared(audience, recipients, || {
                    format!("tool {tool} on_no_answer contains")
                })?);
            }
            AudienceRequirement::Includes(RecipientSpec::Selector(_) | RecipientSpec::Placeholder(_)) => {
                return Err(LoadError::FallbackPlaceholder { tool: tool.to_string() });
            }
        }
    }
    Ok(())
}

/// A selector placeholder resolves at load as far as it can: its provider is registered and
/// some declared template fits every collection it may instantiate into.
fn check_placeholder(
    registry: &AudienceRegistry,
    placeholder: &SelectorPlaceholder,
    context: impl Fn() -> String,
) -> Result<(), LoadError> {
    let fault = match registry.templates(placeholder.provider()) {
        None => Unroutable::UnknownProvider(placeholder.provider().to_string()),
        Some(templates) if templates.iter().any(|declared| placeholder.fits(&declared.template)) => return Ok(()),
        Some(_) => Unroutable::UnknownSelector {
            provider: placeholder.provider().to_string(),
            selector: placeholder.to_string(),
        },
    };
    Err(LoadError::UnroutableAudience {
        context: context(),
        fault,
    })
}

pub(crate) fn check_rank(
    chain: &TrustChain,
    rank: Option<Trust>,
    context: impl Fn() -> String,
) -> Result<(), LoadError> {
    match rank {
        Some(t) if !chain.contains_rank(t) => Err(LoadError::RankOutOfChain {
            rank: t.rank(),
            len: chain.len(),
            context: context(),
        }),
        _ => Ok(()),
    }
}

/// Validate the audience configuration and index it: providers registered once, named
/// audiences unique and sourced, and every configured
/// selector owned by a registered source. A static typo dies here, at load — only a
/// dynamically supplied reference can fail operationally.
fn validated_audience_registry(config: &AudienceConfig) -> Result<AudienceRegistry, LoadError> {
    let mut providers = BTreeSet::new();
    for source in &config.sources {
        // A provider name with a `:` makes one member id qualified under two providers, a
        // leading `@` makes its members non-literal readers, and an empty name owns no
        // namespace at all. The one qualification rule (`ReaderId::provider_prefix`) stays
        // unambiguous only over names this shape.
        let provider = source.provider.as_str();
        if provider.is_empty() || provider.contains(':') || provider.starts_with('@') {
            return Err(LoadError::MalformedAudienceProvider(provider.to_string()));
        }
        if !providers.insert(provider) {
            return Err(LoadError::DuplicateAudienceProvider(provider.to_string()));
        }
    }
    let mut named = BTreeSet::new();
    for group in &config.groups {
        // A name with a `:` round-trips through its `@` spelling as a source selector — a
        // durable label would decode to a different atom — and an empty name spells `@`.
        if group.name.as_str().is_empty() || group.name.as_str().contains(':') || group.name.as_str().starts_with('@') {
            return Err(LoadError::MalformedNamedAudience(group.name.as_str().to_string()));
        }
        if !named.insert(group.name.clone()) {
            return Err(LoadError::DuplicateNamedAudience(group.name.as_str().to_string()));
        }
        if group.from.is_empty() {
            return Err(LoadError::EmptyAudienceFrom(group.name.as_str().to_string()));
        }
    }
    let registry = AudienceRegistry::build(config);
    let sourced = |specs: &[SelectorSpec], context: &str| -> Result<(), LoadError> {
        for spec in specs {
            check_selector(&registry, spec, || context.to_string())?;
        }
        Ok(())
    };
    sourced(&config.self_from, "[audience] self")?;
    sourced(&config.internal_from, "[audience] internal")?;
    for group in &config.groups {
        sourced(&group.from, &format!("named audience @{}", group.name.as_str()))?;
    }
    Ok(registry)
}

fn check_selector(
    registry: &AudienceRegistry,
    spec: &SelectorSpec,
    context: impl Fn() -> String,
) -> Result<(), LoadError> {
    registry
        .route_selector(&spec.provider, &spec.selector)
        .map(|_| ())
        .map_err(|fault| LoadError::UnroutableAudience {
            context: context(),
            fault,
        })
}

/// Every group reference a policy declaration writes must resolve at load: a named audience
/// must be configured, and a source-qualified selector must match a template of its
/// registered provider. Chain words and readers pass — they are always meaningful. Returns
/// the selectors it routed, which the registry build gathers for the source probe.
pub(crate) fn check_routable(
    registry: &AudienceRegistry,
    atoms: impl IntoIterator<Item = SymbolicAtom>,
    context: impl Fn() -> String,
) -> Result<BTreeSet<SelectorSpec>, LoadError> {
    let mut routed = BTreeSet::new();
    for atom in atoms {
        let SymbolicAtom::Group(group) = atom else {
            continue;
        };
        let fault = match &group {
            GroupRef::Named(name) => {
                if registry.group(name).is_some() {
                    continue;
                }
                Unroutable::UnknownGroup(name.clone())
            }
            GroupRef::Source { provider, selector } => {
                let spec = SelectorSpec {
                    provider: provider.clone(),
                    selector: selector.clone(),
                };
                check_selector(registry, &spec, &context)?;
                routed.insert(spec);
                continue;
            }
        };
        return Err(LoadError::UnroutableAudience {
            context: context(),
            fault,
        });
    }
    Ok(routed)
}

/// One test for every audience a policy declaration writes: its readers are literal — no
/// reserved spelling, no `@` mark smuggled into a reader set built in code — and its group
/// references route.
fn check_declared(
    registry: &AudienceRegistry,
    declared: &DeclaredAudience,
    context: impl Fn() -> String + Copy,
) -> Result<BTreeSet<SelectorSpec>, LoadError> {
    if let DeclaredAudience::Union(clause) = declared {
        check_literal(clause.readers(), context)?;
    }
    check_routable(registry, declared.symbolic_atoms(), context)
}

fn check_literal(readers: &BTreeSet<ReaderId>, context: impl Fn() -> String) -> Result<(), LoadError> {
    match readers.iter().find(|reader| !reader.is_literal()) {
        Some(reader) => Err(LoadError::NonLiteralReader {
            context: context(),
            reader: reader.as_str().to_string(),
        }),
        None => Ok(()),
    }
}

/// The whole audience vocabulary the loaded policy knows: the built-in chain, every configured
/// named audience, and every group reference and literal reader written across every
/// audience-bearing declaration — an annotator's explicit audience bound included. Annotators
/// choose from this vocabulary; call arguments are evidence, not a source of new policy labels,
/// which is why placeholders are absent.
fn configured_audience_vocabulary(
    config: &RegistryConfig,
    profile: &crate::profile::DeploymentProfile,
) -> AudienceVocabulary {
    let mut vocabulary = AudienceVocabulary::whole_chain();
    vocabulary.groups.extend(
        config
            .audience
            .groups
            .iter()
            .map(|group| GroupRef::Named(group.name.clone())),
    );
    vocabulary.add_audience(&profile.starting_label().audience);
    for declaration in &config.tools {
        let (deltas, forwards, audience_requirements): (
            Vec<&crate::contract::Delta>,
            &crate::contract::Delta,
            &Vec<AudienceRequirement>,
        ) = match declaration {
            ToolDeclaration::Declared(tool) => (vec![&tool.delta], &tool.forwards, &tool.requires.label.audience),
            ToolDeclaration::Annotated {
                on_no_answer: Some(fallback),
                ..
            } => (
                fallback.delta.deltas().collect(),
                &fallback.forwards,
                &fallback.requires.label.audience,
            ),
            ToolDeclaration::Annotated { on_no_answer: None, .. } => continue,
        };
        // A placeholder names no audience until a call does; the omitted bound stays static.
        for delta in deltas.into_iter().chain(std::iter::once(forwards)) {
            if let Some(DeltaAudience::Static(audience)) = &delta.audience {
                vocabulary.add_declared(audience);
            }
        }
        for requirement in audience_requirements {
            match requirement {
                AudienceRequirement::Includes(RecipientSpec::Static(audience)) => vocabulary.add_declared(audience),
                AudienceRequirement::Includes(RecipientSpec::Placeholder(_) | RecipientSpec::Selector(_)) => {}
            }
        }
    }
    for annotator in &config.annotators {
        if let Some(bound) = &annotator.audiences {
            vocabulary.extend_static(bound);
        }
    }
    for authority in &config.authorities {
        if let Some(audience) = &authority.mandate.reader_ceiling {
            vocabulary.add_declared(audience);
        }
    }
    for sanitizer in &config.sanitizers {
        if let DeclaredTransition::Audience { from_includes, to } = &sanitizer.transition {
            vocabulary.add_declared(from_includes);
            vocabulary.add_declared(to);
        }
    }
    vocabulary
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::authority::SanitizerPoints;
    use crate::authority::{Attends, Mandate, Scope};
    use crate::contract::{AudienceRequirement, Delta, HistoryRequirement, LabelRequirements, Requires};
    use crate::fact::{EffectKind, EffectSet};
    use crate::label::{Audience, ReaderId, Trust};
    use crate::names::{AuthorityName, MarkName, TagName};

    fn chain() -> TrustChain {
        TrustChain::new(vec!["suspicious".into(), "trusted".into()])
    }

    fn base() -> RegistryConfig {
        RegistryConfig {
            recorders: Default::default(),
            trust_chain: chain(),
            tools: vec![],
            annotators: vec![],
            authorities: vec![],
            sanitizers: vec![],
            audience: crate::audience::AudienceConfig::default(),
        }
    }

    fn tool(name: &str) -> ToolAnnotation {
        ToolAnnotation {
            description: Some("A test tool.".to_string()),
            name: ToolName::new(name),
            tags: vec![],
            delta: Delta::NONE,
            parameters: crate::params::ToolParameters::open(),
            forwards: Delta::NONE,
            emits: EffectSet::default(),
            requires: Requires::default(),
        }
    }

    fn declared(annotations: Vec<ToolAnnotation>) -> Vec<ToolDeclaration> {
        annotations.into_iter().map(ToolDeclaration::Declared).collect()
    }

    fn annotator(name: &str) -> AnnotatorDeclaration {
        AnnotatorDeclaration {
            name: AnnotatorName::new(name),
            trust: None,
            audiences: None,
            marks: None,
            effects: None,
        }
    }

    fn vocabulary(entries: &[&str]) -> AudienceVocabulary {
        AudienceVocabulary::parse_entries(&entries.iter().map(|entry| entry.to_string()).collect::<Vec<_>>())
            .expect("a fixture vocabulary parses")
    }

    /// Named audiences served by one `slack` source: `@<handle>` for each handle.
    fn slack_groups(handles: &[&str]) -> crate::audience::AudienceConfig {
        crate::audience::AudienceConfig {
            sources: vec![crate::audience::SourceRegistration {
                provider: crate::names::ProviderName::new("slack"),
                templates: vec![
                    crate::audience::DeclaredTemplate::named("user-group/<handle>").expect("a well-formed template"),
                ],
            }],
            groups: handles
                .iter()
                .map(|handle| crate::audience::NamedAudience {
                    name: crate::names::GroupName::new(*handle),
                    within: None,
                    from: vec![SelectorSpec {
                        provider: "slack".to_string(),
                        selector: format!("user-group/{handle}"),
                    }],
                })
                .collect(),
            ..crate::audience::AudienceConfig::default()
        }
    }

    fn annotated(name: &str, by: &str) -> ToolDeclaration {
        ToolDeclaration::Annotated {
            name: ToolName::new(name),
            tags: vec![],
            description: None,
            parameters: crate::params::ToolParameters::open(),
            annotator: AnnotatorName::new(by),
            requires: Default::default(),
            delta_trust: None,
            on_no_answer: None,
        }
    }

    fn attends_authority(name: &str) -> Authority {
        Authority {
            except: Vec::new(),
            name: AuthorityName::new(name),
            mandate: Mandate {
                attends: Attends::Named(vec![MarkName::new("signoff")]),
                ..Mandate::default()
            },
            scope: Scope::default(),
            hint: None,
        }
    }

    #[test]
    fn static_requirements_declare_attention_vocabulary_without_an_authority() {
        let mut blocked = tool("blocked");
        blocked.requires.attention = vec![MarkName::new("blocked")];
        let mut cfg = base();
        cfg.tools = declared(vec![blocked]);

        let registry = Registry::build_covered(cfg).expect("an unremediable attention mark is valid policy");

        assert_eq!(
            registry.attention_marks().map(MarkName::as_str).collect::<Vec<_>>(),
            ["blocked"]
        );
    }

    #[test]
    fn a_catch_all_authority_covers_every_declared_mark_but_the_reserved_denial() {
        let mut review = tool("review");
        review.requires.attention = vec![MarkName::new("sentry-review")];
        let mut denied = tool("denied");
        denied.requires.attention = vec![MarkName::new(MarkName::BLOCKED)];
        let mut cfg = base();
        cfg.tools = declared(vec![review, denied]);
        cfg.authorities = vec![Authority {
            except: Vec::new(),
            name: AuthorityName::new("anyone"),
            mandate: Mandate {
                attends: Attends::Any,
                ..Mandate::default()
            },
            scope: Scope::default(),
            hint: None,
        }];

        let registry = Registry::build_covered(cfg).expect("a catch-all mandate is valid policy");
        let anyone = registry
            .authority(&AuthorityName::new("anyone"))
            .expect("the catch-all registers");

        assert!(anyone.mandate.attends.covers(&MarkName::new("sentry-review")));
        assert!(!anyone.mandate.attends.covers(&MarkName::new(MarkName::BLOCKED)));
        assert_eq!(
            registry.attention_marks().map(MarkName::as_str).collect::<Vec<_>>(),
            ["blocked", "sentry-review"],
            "a catch-all names nothing; the vocabulary is the tools' marks"
        );
    }

    #[test]
    fn an_authority_naming_the_reserved_denial_is_refused() {
        let mut cfg = base();
        cfg.authorities = vec![Authority {
            except: Vec::new(),
            name: AuthorityName::new("overreach"),
            mandate: Mandate {
                attends: Attends::Named(vec![MarkName::new("signoff"), MarkName::new(MarkName::BLOCKED)]),
                ..Mandate::default()
            },
            scope: Scope::default(),
            hint: None,
        }];

        assert!(matches!(
            Registry::build_covered(cfg),
            Err(LoadError::ReservedMark(name)) if name == "overreach"
        ));
    }

    /// `forwards` labels content the call sends whatever its arguments say: a rank it names is
    /// a declared rank, and it never reads a placeholder.
    #[test]
    fn forwards_is_a_literal_over_the_declared_vocabulary() {
        let forwarding = |forwards: Delta| {
            let mut cfg = base();
            cfg.tools = declared(vec![ToolAnnotation {
                forwards,
                ..tool("mail_report")
            }]);
            Registry::build_covered(cfg)
        };
        assert!(matches!(
            forwarding(Delta {
                trust: Some(Trust::new(u8::MAX)),
                audience: None,
            }),
            Err(LoadError::RankOutOfChain { .. })
        ));
        let placeholder =
            crate::contract::SelectorPlaceholder::parse("slack:channel/$channel").expect("a placeholder spelling");
        assert!(matches!(
            forwarding(Delta {
                trust: None,
                audience: Some(DeltaAudience::Selector(placeholder)),
            }),
            Err(LoadError::ForwardsPlaceholder { tool }) if tool == "mail_report"
        ));
    }

    #[test]
    fn declared_readers_form_a_closed_audience_vocabulary_with_public() {
        let mut classified = tool("classified");
        classified.delta = Delta {
            trust: None,
            audience: Some(DeltaAudience::Static(DeclaredAudience::restricted([ReaderId::new(
                "private",
            )]))),
        };
        classified.requires.label.audience = vec![AudienceRequirement::Includes(RecipientSpec::Static(
            DeclaredAudience::restricted([ReaderId::new("partner")]),
        ))];
        let mut cfg = base();
        cfg.tools = declared(vec![classified]);

        let registry = Registry::build_covered(cfg).expect("literal policy audiences are valid");

        assert_eq!(
            registry.audiences().collect::<Vec<_>>(),
            ["public", "self", "internal", "partner", "private"]
        );
    }

    fn audience_sites(reader: &str) -> Vec<(&'static str, RegistryConfig)> {
        let named = Audience::restricted([ReaderId::new(reader)]);
        let literal = Audience::restricted([ReaderId::new("finance")]);

        let mut delta = base();
        let mut delta_tool = tool("emit");
        delta_tool.delta = Delta {
            trust: None,
            audience: Some(DeltaAudience::Static(DeclaredAudience::literal(named.clone()))),
        };
        delta.tools = declared(vec![delta_tool]);

        let mut includes = base();
        let mut includes_tool = tool("emit");
        includes_tool.requires.label.audience = vec![AudienceRequirement::Includes(RecipientSpec::Static(
            DeclaredAudience::literal(named.clone()),
        ))];
        includes.tools = declared(vec![includes_tool]);

        let mut ceiling = base();
        ceiling.authorities = vec![Authority {
            except: Vec::new(),
            name: AuthorityName::new("officer"),
            mandate: Mandate {
                reader_ceiling: Some(DeclaredAudience::literal(named.clone())),
                ..Mandate::default()
            },
            scope: Scope::default(),
            hint: None,
        }];

        let sanitizer = |transition| Sanitizer {
            name: SanitizerName::new("redactor"),
            on: SanitizerPoints {
                input: false,
                output: true,
            },
            transition,
            scope: Scope::default(),
            hint: None,
        };
        let mut transition_from = base();
        transition_from.sanitizers = vec![sanitizer(DeclaredTransition::Audience {
            from_includes: DeclaredAudience::literal(named.clone()),
            to: DeclaredAudience::literal(literal.clone()),
        })];
        let mut transition_to = base();
        transition_to.sanitizers = vec![sanitizer(DeclaredTransition::Audience {
            from_includes: DeclaredAudience::literal(literal),
            to: DeclaredAudience::literal(named.clone()),
        })];

        vec![
            ("tool emit delta", delta),
            ("tool emit contains", includes),
            ("authority officer reader ceiling", ceiling),
            ("sanitizer redactor from", transition_from),
            ("sanitizer redactor to", transition_to),
        ]
    }

    #[test]
    fn audience_provider_and_group_names_are_shaped_at_load() {
        use crate::audience::{NamedAudience, SourceRegistration};
        let source = |provider: &str| SourceRegistration {
            provider: crate::names::ProviderName::new(provider),
            templates: vec![
                crate::audience::DeclaredTemplate::new("viewer", Some(ChainAudience::Self_))
                    .expect("a well-formed template"),
            ],
        };
        // A `:` makes one member id qualified under two providers, `@` makes members
        // non-literal, and an empty name owns no namespace.
        for provider in ["", "a:b", "@evil"] {
            let mut cfg = base();
            cfg.audience.sources = vec![source(provider)];
            assert!(
                matches!(
                    Registry::build_covered(cfg),
                    Err(LoadError::MalformedAudienceProvider(_))
                ),
                "{provider:?}"
            );
        }
        // A group name with `:` round-trips through its `@` spelling as a source selector.
        for name in ["", "a:b", "@x"] {
            let mut cfg = base();
            cfg.audience.sources = vec![source("slack")];
            cfg.audience.groups = vec![NamedAudience {
                name: crate::names::GroupName::new(name),
                within: None,
                from: vec![SelectorSpec {
                    provider: "slack".into(),
                    selector: "viewer".into(),
                }],
            }];
            assert!(
                matches!(Registry::build_covered(cfg), Err(LoadError::MalformedNamedAudience(_))),
                "{name:?}"
            );
        }
    }

    #[test]
    fn every_declared_audience_refuses_a_reserved_or_group_reader() {
        for reserved in ["public", "@auditors"] {
            for (context, cfg) in audience_sites(reserved) {
                match Registry::build_covered(cfg) {
                    Err(LoadError::NonLiteralReader {
                        context: reported,
                        reader,
                    }) => {
                        assert_eq!(reader, reserved, "{context} reported the wrong reader");
                        assert_eq!(reported, context, "{context} reported the wrong site");
                    }
                    other => panic!("{context} admitted {reserved:?}: {other:?}"),
                }
            }
        }
    }

    #[test]
    fn one_reserved_member_spoils_an_otherwise_literal_set() {
        let mut cfg = base();
        let mut spoiled = tool("emit");
        spoiled.requires.label.audience = vec![AudienceRequirement::Includes(RecipientSpec::Static(
            DeclaredAudience::literal(Audience::restricted([
                ReaderId::new("ap@corp.example"),
                ReaderId::new("finance"),
                ReaderId::new("public"),
            ])),
        ))];
        cfg.tools = declared(vec![spoiled]);
        assert!(matches!(
            Registry::build_covered(cfg),
            Err(LoadError::NonLiteralReader { reader, .. }) if reader == "public"
        ));
    }

    #[test]
    fn the_group_mark_is_a_prefix_and_never_a_substring() {
        for (context, cfg) in audience_sites("ap@corp.example") {
            assert!(
                Registry::build_covered(cfg).is_ok(),
                "{context} refused an ordinary reader ID"
            );
        }
    }

    #[test]
    fn public_and_the_empty_set_stay_loadable_audiences() {
        let mut public_ceiling = base();
        public_ceiling.authorities = vec![Authority {
            except: Vec::new(),
            name: AuthorityName::new("officer"),
            mandate: Mandate {
                reader_ceiling: Some(DeclaredAudience::literal(Audience::public())),
                ..Mandate::default()
            },
            scope: Scope::default(),
            hint: None,
        }];
        assert!(Registry::build_covered(public_ceiling).is_ok());

        let mut empty_contains = base();
        let mut contains_tool = tool("emit");
        contains_tool.requires.label.audience = vec![AudienceRequirement::Includes(RecipientSpec::Static(
            DeclaredAudience::literal(Audience::restricted([])),
        ))];
        empty_contains.tools = declared(vec![contains_tool]);
        assert!(Registry::build_covered(empty_contains).is_ok());
    }

    #[test]
    fn chain_maps_names_and_ranks() {
        let c = chain();
        assert_eq!(c.rank_of("suspicious"), Some(Trust::new(0)));
        assert_eq!(c.rank_of("trusted"), Some(Trust::new(1)));
        assert_eq!(c.rank_of("bogus"), None);
        assert_eq!(c.name_of(Trust::new(1)), Some("trusted"));
    }

    #[test]
    fn builds_and_indexes() {
        let mut cfg = base();
        cfg.tools = declared(vec![tool("get"), tool("send")]);
        cfg.authorities = vec![attends_authority("officer")];
        let reg = Registry::build_covered(cfg).unwrap();
        assert!(reg.tool(&ToolName::new("get")).is_some());
        assert!(reg.authority(&AuthorityName::new("officer")).is_some());
    }

    #[test]
    fn duplicate_checkable_tools_are_ordered_variants() {
        let mut cfg = base();
        cfg.tools = declared(vec![tool("dup"), tool("dup")]);
        let registry = Registry::build_covered(cfg).expect("duplicate checkable names are variants");
        assert_eq!(registry.variants(&ToolName::new("dup")).count(), 2);
    }

    #[test]
    fn a_duplicate_annotator_is_refused() {
        let mut cfg = base();
        cfg.annotators = vec![annotator("classifier"), annotator("classifier")];
        assert!(matches!(
            Registry::build_covered(cfg),
            Err(LoadError::DuplicateAnnotator(name)) if name == "classifier"
        ));
    }

    #[test]
    fn a_declaration_may_route_only_through_a_registered_annotator() {
        let mut cfg = base();
        cfg.tools = vec![annotated("shell", "ghost")];
        assert!(matches!(
            Registry::build_covered(cfg),
            Err(LoadError::UnknownAnnotator { tool, annotator }) if tool == "shell" && annotator == "ghost"
        ));

        let mut cfg = base();
        cfg.annotators = vec![annotator("classifier")];
        cfg.tools = vec![annotated("shell", "classifier")];
        let registry = Registry::build_covered(cfg).expect("a registered annotator routes");
        let declaration = registry.tool(&ToolName::new("shell")).expect("shell is registered");
        assert_eq!(declaration.annotator().map(AnnotatorName::as_str), Some("classifier"));
        assert!(declaration.declared().is_none());
    }

    #[test]
    fn annotator_bounds_are_validated_against_the_policy_vocabulary() {
        let mut cfg = base();
        cfg.annotators = vec![AnnotatorDeclaration {
            trust: Some(BTreeSet::from([Trust::new(9)])),
            ..annotator("classifier")
        }];
        assert!(matches!(
            Registry::build_covered(cfg),
            Err(LoadError::RankOutOfChain { rank: 9, .. })
        ));

        // A group in an audience bound routes at load like a group anywhere else in the policy:
        // a named audience must be configured, a source-qualified selector must match a
        // registered template. Chain words and readers are always meaningful.
        let bound = |entries: &[&str]| AnnotatorDeclaration {
            audiences: Some(vocabulary(entries)),
            ..annotator("classifier")
        };
        let mut cfg = base();
        cfg.annotators = vec![bound(&["@team"])];
        assert!(matches!(
            Registry::build_covered(cfg),
            Err(LoadError::UnroutableAudience {
                fault: Unroutable::UnknownGroup(name),
                ..
            }) if name.as_str() == "team"
        ));
        let mut cfg = base();
        cfg.audience = slack_groups(&["team"]);
        cfg.annotators = vec![bound(&["@slack:channel/eng"])];
        assert!(matches!(
            Registry::build_covered(cfg),
            Err(LoadError::UnroutableAudience { .. })
        ));
        let mut cfg = base();
        cfg.audience = slack_groups(&["team"]);
        cfg.annotators = vec![bound(&["self", "internal", "@team", "@slack:user-group/eng", "alice"])];
        let registry = Registry::build_covered(cfg).expect("a routable symbolic bound loads");
        assert_eq!(
            registry
                .annotator_mandate(&AnnotatorName::new("classifier"))
                .expect("classifier is registered")
                .audiences()
                .entries()
                .collect::<Vec<_>>(),
            ["self", "internal", "@team", "@slack:user-group/eng", "alice"]
        );
    }

    #[test]
    fn an_audience_vocabulary_lists_admissible_spellings_only() {
        let parsed = |entries: &[&str]| {
            AudienceVocabulary::parse_entries(&entries.iter().map(|entry| entry.to_string()).collect::<Vec<_>>())
        };
        assert_eq!(parsed(&[]), Ok(AudienceVocabulary::default()));
        assert_eq!(
            parsed(&["internal", "self"]).map(|vocabulary| vocabulary.entries().collect::<Vec<_>>()),
            Ok(vec!["self".to_string(), "internal".to_string()])
        );
        assert_eq!(parsed(&["public"]), Err(AudienceSpelling::PublicListed));
        assert_eq!(parsed(&["$to"]), Err(AudienceSpelling::Placeholder("$to".to_string())));
        assert_eq!(parsed(&[""]), Err(AudienceSpelling::Unknown(String::new())));
        assert_eq!(parsed(&["@"]), Err(AudienceSpelling::Unknown("@".to_string())));
        for repeated in [
            ["self", "self"],
            ["@team", "@team"],
            ["alice", "alice"],
            ["a@CORP.example", "a@corp.example"],
        ] {
            assert_eq!(
                parsed(&repeated),
                Err(AudienceSpelling::Duplicate(repeated[1].to_string())),
                "{repeated:?}"
            );
        }
    }

    /// A vocabulary arriving as data is its entry list and passes the written grammar: the
    /// derived field shape never bypasses `parse_entries`.
    #[test]
    fn an_audience_vocabulary_round_trips_as_its_entry_list_and_is_validated_on_the_way_in() {
        let vocabulary =
            AudienceVocabulary::parse_entries(&["@team".to_string(), "alice".to_string(), "internal".to_string()])
                .expect("a fixture vocabulary parses");
        let wire = serde_json::to_value(&vocabulary).expect("serializes");
        assert_eq!(wire, serde_json::json!(["internal", "@team", "alice"]));
        assert_eq!(
            serde_json::from_value::<AudienceVocabulary>(wire).expect("its own rendering deserializes"),
            vocabulary
        );
        for refused in [
            serde_json::json!(["public"]),
            serde_json::json!(["alice", "alice"]),
            serde_json::json!(["$to"]),
            serde_json::json!({"chain": [], "groups": [], "readers": ["public"]}),
        ] {
            assert!(
                serde_json::from_value::<AudienceVocabulary>(refused.clone()).is_err(),
                "{refused} is refused on the way in"
            );
        }
    }

    #[test]
    fn an_omitted_audience_bound_admits_every_surface_the_policy_writes() {
        let mut reads = tool("read");
        reads.delta.audience = Some(DeltaAudience::Static(DeclaredAudience::restricted([ReaderId::new(
            "insider",
        )])));
        reads.forwards.audience = Some(DeltaAudience::Static(DeclaredAudience::restricted([ReaderId::new(
            "courier",
        )])));
        let mut sends = tool("send");
        sends.requires.label.audience = vec![
            AudienceRequirement::Includes(RecipientSpec::Static(DeclaredAudience::Union(
                crate::label::Clause::new(
                    [],
                    [GroupRef::Source {
                        provider: "slack".to_string(),
                        selector: "user-group/oncall".to_string(),
                    }],
                    [],
                )
                .unwrap(),
            ))),
            AudienceRequirement::Includes(RecipientSpec::Static(DeclaredAudience::restricted([ReaderId::new(
                "partner",
            )]))),
        ];
        let officer = Authority {
            except: Vec::new(),
            name: AuthorityName::new("officer"),
            mandate: Mandate {
                reader_ceiling: Some(DeclaredAudience::restricted([ReaderId::new("auditor")])),
                ..Mandate::default()
            },
            scope: Scope::default(),
            hint: None,
        };
        let redact = Sanitizer {
            name: SanitizerName::new("redact"),
            on: SanitizerPoints {
                input: false,
                output: true,
            },
            transition: DeclaredTransition::Audience {
                from_includes: DeclaredAudience::restricted([ReaderId::new("hr")]),
                to: DeclaredAudience::restricted([ReaderId::new("desk")]),
            },
            scope: Scope::default(),
            hint: None,
        };
        let mut cfg = base();
        cfg.audience = slack_groups(&["team", "unreferenced"]);
        cfg.tools = vec![
            ToolDeclaration::Declared(reads),
            ToolDeclaration::Declared(sends),
            annotated("shell", "open"),
        ];
        cfg.annotators = vec![
            annotator("open"),
            AnnotatorDeclaration {
                audiences: Some(vocabulary(&["support"])),
                ..annotator("narrow")
            },
        ];
        cfg.authorities = vec![officer];
        cfg.sanitizers = vec![redact];
        let registry = Registry::build_covered(cfg).expect("the surfaces load");
        // The probe's reading list: every configured group source and the one selector a
        // declaration routes directly.
        assert_eq!(
            registry
                .audience()
                .referenced_selectors()
                .iter()
                .map(|spec| format!("{}:{}", spec.provider, spec.selector))
                .collect::<Vec<_>>(),
            [
                "slack:user-group/oncall",
                "slack:user-group/team",
                "slack:user-group/unreferenced",
            ]
        );
        let open = registry
            .annotator_mandate(&AnnotatorName::new("open"))
            .expect("open is registered");
        // The whole chain, every configured named audience (referenced or not), every group
        // reference and reader a declaration (its delta, forwards or requirement), a bound, a
        // ceiling, or a transition writes.
        assert_eq!(
            open.audiences().entries().collect::<Vec<_>>(),
            [
                "self",
                "internal",
                "@team",
                "@unreferenced",
                "@slack:user-group/oncall",
                "auditor",
                "courier",
                "desk",
                "hr",
                "insider",
                "partner",
                "support",
            ]
        );
    }

    /// Another annotator's selector placeholder reads that annotator's calls; the whole
    /// vocabulary carries its static entries and not the placeholder, so a tool routed
    /// through an open annotator is not asked for arguments it never declared.
    #[test]
    fn an_omitted_mandate_bound_leaves_other_annotators_placeholders_behind() {
        let mut cfg = base();
        cfg.audience = crate::audience::AudienceConfig {
            sources: vec![crate::audience::SourceRegistration {
                provider: crate::names::ProviderName::new("slack"),
                templates: vec![
                    crate::audience::DeclaredTemplate::named("channel/<id>").expect("a well-formed template"),
                ],
            }],
            ..crate::audience::AudienceConfig::default()
        };
        cfg.tools = vec![annotated("shell", "open"), annotated("post", "channels")];
        cfg.annotators = vec![
            annotator("open"),
            AnnotatorDeclaration {
                audiences: Some(vocabulary(&["support", "@slack:channel/$channel"])),
                ..annotator("channels")
            },
        ];
        let registry = Registry::build_covered(cfg).expect("the surfaces load");

        let open = registry
            .annotator_mandate(&AnnotatorName::new("open"))
            .expect("open is registered");
        assert_eq!(
            open.audiences().entries().collect::<Vec<_>>(),
            ["self", "internal", "support"]
        );
        let no_arguments = serde_json::json!({});
        let (_, shell) = registry
            .select_tool(&ToolName::new("shell"), &no_arguments)
            .expect("shell is declared");
        registry
            .placeholders_filled(shell, &no_arguments)
            .expect("an open annotator asks the call for no argument");

        let channels = registry
            .annotator_mandate(&AnnotatorName::new("channels"))
            .expect("channels is registered");
        assert_eq!(channels.audiences().placeholders().count(), 1);
        let (_, post) = registry
            .select_tool(&ToolName::new("post"), &no_arguments)
            .expect("post is declared");
        assert!(registry.placeholders_filled(post, &no_arguments).is_err());
    }

    /// A mandate placeholder filled from an array admits an answer naming any of the listed
    /// collections, and none the call did not list.
    #[test]
    fn a_mandate_filled_from_an_array_admits_only_the_listed_collections() {
        let group = |id: &str| GroupRef::Source {
            provider: "slack".to_string(),
            selector: format!("channel/{id}"),
        };
        let clause =
            |ids: &[&str]| Clause::new([], ids.iter().map(|id| group(id)), []).expect("a group clause names no reader");
        let mandate = vocabulary(&["@slack:channel/$channel"])
            .instantiate(&serde_json::json!({ "channel": ["C1", "C2"] }))
            .expect("the array fills the placeholder");
        assert!(mandate.permits_clause(&clause(&["C1", "C2"])));
        assert!(mandate.permits_clause(&clause(&["C2"])));
        assert!(!mandate.permits_clause(&clause(&["C1", "C3"])));
    }

    #[test]
    fn an_omitted_mandate_bound_resolves_to_the_whole_policy_vocabulary() {
        let mut catalogued = tool("send");
        catalogued.delta.audience = Some(DeltaAudience::Static(DeclaredAudience::restricted([ReaderId::new(
            "insider",
        )])));
        catalogued.emits = EffectSet::new([EffectKind::new("mail.sent")]).unwrap();
        catalogued.requires.attention = vec![MarkName::new("signoff")];
        let mut cfg = base();
        cfg.tools = vec![ToolDeclaration::Declared(catalogued), annotated("shell", "classifier")];
        cfg.annotators = vec![
            annotator("classifier"),
            AnnotatorDeclaration {
                trust: Some(BTreeSet::from([Trust::new(0)])),
                audiences: Some(vocabulary(&["support"])),
                marks: Some(BTreeSet::from([MarkName::new("reviewed")])),
                effects: Some(BTreeSet::from([EffectKind::new("audit.log")])),
                ..annotator("narrow")
            },
        ];
        let registry = Registry::build_covered(cfg).unwrap();

        let open = registry
            .annotator_mandate(&AnnotatorName::new("classifier"))
            .expect("classifier is registered");
        assert_eq!(open.trust_ranks().collect::<Vec<_>>(), [Trust::new(0), Trust::new(1)]);
        // The whole vocabulary includes what another annotator's explicit bound declares.
        assert_eq!(
            open.audiences().entries().collect::<Vec<_>>(),
            ["self", "internal", "insider", "support"]
        );
        assert_eq!(
            open.marks().map(MarkName::as_str).collect::<Vec<_>>(),
            ["reviewed", "signoff"]
        );
        assert_eq!(
            open.effects().cloned().collect::<BTreeSet<_>>(),
            BTreeSet::from([EffectKind::new("audit.log"), EffectKind::new("mail.sent")])
        );

        let narrow = registry
            .annotator_mandate(&AnnotatorName::new("narrow"))
            .expect("narrow is registered");
        assert_eq!(narrow.trust_ranks().collect::<Vec<_>>(), [Trust::new(0)]);
        assert_eq!(narrow.audiences().entries().collect::<Vec<_>>(), ["support"]);
        assert_eq!(narrow.marks().map(MarkName::as_str).collect::<Vec<_>>(), ["reviewed"]);
        assert_eq!(
            narrow.effects().cloned().collect::<BTreeSet<_>>(),
            BTreeSet::from([EffectKind::new("audit.log")])
        );
    }

    #[test]
    fn a_wildcard_inside_a_url_host_is_flagged() {
        let flagged = |name: &str| url_host_wildcards(&ToolName::new(name));
        for name in [
            "fetch(url:https://*.github.com/*)",
            "fetch(url:https://api.*)",
            "fetch(url:https://github.com*)",
            "fetch(url:*://*)",
        ] {
            assert_eq!(flagged(name), ["url"], "{name}");
        }
        for name in [
            "fetch(url:https://github.com/*)",
            "fetch(url:https://www.google.com/search?*)",
            "fetch(url:*)",
            "read(path:*/.env*)",
            "fetch",
        ] {
            assert!(flagged(name).is_empty(), "{name}");
        }
        assert_eq!(
            flagged("fetch(url:https://github.com/*,mirror:http://*.example/*)"),
            ["mirror"]
        );
        assert_eq!(flagged("fetch(url:https://github.com/*|https://*.example/*)"), ["url"]);
    }

    #[test]
    fn selector_grammar_and_unicode_wildcards_are_exact() {
        let parsed = |name| parse_tool_selector(name).map(|(_, matcher)| matcher);
        let arguments = |value| serde_json::json!({ "path": value });
        for (pattern, matching, foreign, foreign_matches) in [
            ("read(path:*)", "", "anything", true),
            ("read(path:**)", "東京", "anything", true),
            (r"read(path:\*)", "*", "x", false),
            (r"read(path:\))", ")", "x", false),
            (r"read(path:\\)", "\\", "x", false),
            (r"read(path:a\|b)", "a|b", "a", false),
            ("read(path:a(b:c)", "a(b:c", "x", false),
        ] {
            let matcher = parsed(pattern).expect("the selector is valid");
            assert!(matcher.matches(&arguments(matching)), "{pattern}");
            assert_eq!(matcher.matches(&arguments(foreign)), foreign_matches, "{pattern}");
        }
        let empty = parsed("read(path:)").expect("an empty pattern is valid");
        assert!(empty.matches(&arguments("")));
        assert!(!empty.matches(&serde_json::json!({})));
        assert!(!empty.matches(&serde_json::json!({ "path": 1 })));

        let repeated = parsed("read(path:*secret)").expect("the selector is valid");
        assert!(repeated.matches(&arguments("secretsecret")));

        let unicode = parsed("read(path:*京)").expect("the selector is valid");
        assert!(unicode.matches(&arguments("東京京")));

        let multiple = parsed("read(path:*ab*bc)").expect("the selector is valid");
        assert!(multiple.matches(&arguments("xxabyyabzzbc")));

        let dotted = parsed("read(a.b:x)").expect("a dotted argument name is valid");
        assert!(dotted.matches(&serde_json::json!({ "a.b": "x" })));
    }

    /// An array argument matches when it is non-empty and every element is a string the
    /// pattern matches, so `teams:*` selects a call that sent a list of teams.
    #[test]
    fn an_array_argument_matches_when_every_element_does() {
        let parsed = |name| parse_tool_selector(name).map(|(_, matcher)| matcher);
        let teams = |value: serde_json::Value| serde_json::json!({ "teams": value });
        let any = parsed("edit(teams:*)").expect("the selector is valid");
        assert!(any.matches(&teams(serde_json::json!(["a"]))));
        assert!(any.matches(&teams(serde_json::json!(["a", "b"]))));
        assert!(
            !any.matches(&teams(serde_json::json!([]))),
            "an empty list names no team"
        );
        assert!(!any.matches(&teams(serde_json::json!(["a", 1]))));
        assert!(!any.matches(&teams(serde_json::json!([["a"]]))));
        assert!(!any.matches(&serde_json::json!({})));

        let platform = parsed("edit(teams:platform-*)").expect("the selector is valid");
        assert!(platform.matches(&teams(serde_json::json!(["platform-a", "platform-b"]))));
        assert!(!platform.matches(&teams(serde_json::json!(["platform-a", "sales"]))));
    }

    /// `|` separates alternatives: a string matches when it matches any of them, and a list
    /// when every entry matches one, not necessarily the same one. The case is PyPI, whose
    /// installs reach `pypi.org` and `files.pythonhosted.org` in one call.
    #[test]
    fn a_value_matches_a_pattern_when_it_matches_any_alternative() {
        let parsed = |name| parse_tool_selector(name).map(|(_, matcher)| matcher);
        let hosts = |value: serde_json::Value| serde_json::json!({ "network_hosts": value });
        let pypi = parsed("bash(network_hosts:pypi.org|files.pythonhosted.org)").expect("the selector is valid");
        assert!(pypi.matches(&hosts(serde_json::json!("pypi.org"))));
        assert!(pypi.matches(&hosts(serde_json::json!("files.pythonhosted.org"))));
        assert!(pypi.matches(&hosts(serde_json::json!(["pypi.org", "files.pythonhosted.org"]))));
        assert!(pypi.matches(&hosts(serde_json::json!(["files.pythonhosted.org", "pypi.org"]))));
        assert!(
            !pypi.matches(&hosts(serde_json::json!(["pypi.org", "evil.example"]))),
            "one foreign entry takes the list out"
        );
        assert!(!pypi.matches(&hosts(serde_json::json!("upload.pypi.org"))));
        assert!(
            !pypi.matches(&hosts(serde_json::json!("pypi.org|files.pythonhosted.org"))),
            "each alternative matches the full value"
        );
        assert!(!pypi.matches(&hosts(serde_json::json!([]))));

        // Each alternative carries its own wildcards, and a later clause still conjoins.
        let wild = parsed("fetch(host:*.golang.org|*.crates.io,port:443)").expect("the selector is valid");
        assert!(wild.matches(&serde_json::json!({ "host": "proxy.golang.org", "port": "443" })));
        assert!(wild.matches(&serde_json::json!({ "host": "index.crates.io", "port": "443" })));
        assert!(!wild.matches(&serde_json::json!({ "host": "crates.io", "port": "443" })));
        assert!(!wild.matches(&serde_json::json!({ "host": "index.crates.io", "port": "80" })));

        // An empty alternative matches the empty string, as an empty pattern does.
        let optional = parsed("read(mode:|ro)").expect("an empty alternative is valid");
        assert!(optional.matches(&serde_json::json!({ "mode": "" })));
        assert!(optional.matches(&serde_json::json!({ "mode": "ro" })));
        assert!(!optional.matches(&serde_json::json!({ "mode": "rw" })));

        // Alternation is commutative and idempotent, so these spellings are one matcher, and
        // a repeated alternative is the pattern without it.
        assert_eq!(parsed("t(a:x|y)").unwrap(), parsed("t(a:y|x)").unwrap());
        assert_eq!(parsed("t(a:x|y|x)").unwrap(), parsed("t(a:x|y)").unwrap());
        assert_eq!(parsed("t(a:x|x)").unwrap(), parsed("t(a:x)").unwrap());
        assert_ne!(parsed("t(a:x|y)").unwrap(), parsed("t(a:x)").unwrap());
    }

    /// The conjunction: a selector may name several arguments, and a call is selected only
    /// when every one of them is present, a string, and matches its own pattern. The repo
    /// case is `fork_repository(owner:archestra-ai,repo:website)`, which must not reach
    /// another account's repository that happens to carry the same name.
    #[test]
    fn every_argument_clause_must_match_for_the_contract_to_select() {
        let parsed = |name| parse_tool_selector(name).map(|(_, matcher)| matcher);
        let call = |owner, repo| serde_json::json!({ "owner": owner, "repo": repo });

        // One clause still ignores every argument it does not name.
        let repo_only = parsed("fork(repo:website)").expect("the selector is valid");
        assert!(repo_only.matches(&call("archestra-ai", "website")));
        assert!(repo_only.matches(&call("somebody-else", "website")));

        let both = parsed("fork(owner:archestra-ai,repo:website)").expect("the selector is valid");
        assert!(both.matches(&call("archestra-ai", "website")));
        assert!(
            !both.matches(&call("somebody-else", "website")),
            "a foreign owner is out"
        );
        assert!(
            !both.matches(&call("archestra-ai", "docs")),
            "another repository is out"
        );

        // A clause whose argument is missing or is not a string fails the conjunction, the
        // same as a single-argument selector does.
        assert!(!both.matches(&serde_json::json!({ "repo": "website" })));
        assert!(!both.matches(&serde_json::json!({ "owner": "archestra-ai" })));
        assert!(!both.matches(&serde_json::json!({ "owner": 1, "repo": "website" })));
        assert!(!both.matches(&serde_json::json!({ "owner": "archestra-ai", "repo": null })));

        // Wildcards run independently per clause.
        let wild = parsed("fork(owner:archestra-*,repo:web*)").expect("the selector is valid");
        assert!(wild.matches(&call("archestra-ai", "website")));
        assert!(wild.matches(&call("archestra-labs", "webhooks")));
        assert!(!wild.matches(&call("archestra-ai", "docs")));
        assert!(!wild.matches(&call("elsewhere", "website")));

        // A comma separates clauses, so a literal comma is escaped. The clause after it is
        // still read as a clause, not as pattern text.
        let comma = parsed(r"search(query:a\,b)").expect("an escaped comma is valid");
        assert!(comma.matches(&serde_json::json!({ "query": "a,b" })));
        assert!(!comma.matches(&serde_json::json!({ "query": "ab" })));
        let mixed = parsed(r"search(query:a\,b,scope:repo)").expect("the selector is valid");
        assert!(mixed.matches(&serde_json::json!({ "query": "a,b", "scope": "repo" })));
        assert!(!mixed.matches(&serde_json::json!({ "query": "a,b" })));

        // Clause order carries no meaning, so the two spellings are one matcher.
        assert_eq!(
            parsed("fork(owner:archestra-ai,repo:website)").expect("the selector is valid"),
            parsed("fork(repo:website,owner:archestra-ai)").expect("the selector is valid"),
        );
    }

    #[test]
    fn malformed_selector_forms_are_refused() {
        for malformed in [
            "",
            "read(",
            "read)",
            "(x:y)",
            "read(:x)",
            "read(x)",
            "read(x:y",
            "read(x:y))",
            "read(x:y)tail",
            r"read(x:\q)",
            "read(a(b:c)",
            "read(a\\:x)",
            "read(a\n:x)",
            // A conjunction holds at least one clause, and every clause holds a name, a
            // colon, and nothing empty between the commas.
            "read()",
            "read(a:x,)",
            "read(,a:x)",
            "read(a:x,,b:y)",
            "read(a:x,b)",
            "read(a:x,:y)",
            "read(a:x,b(c:y)",
            "read(a:x,b\\:y)",
            // One argument carries one pattern, so a repeated name is refused rather than
            // silently overwritten.
            "read(a:x,a:y)",
            "read(a:x,a:x)",
        ] {
            assert!(
                matches!(parse_tool_selector(malformed), Err(LoadError::MalformedToolSelector(_))),
                "{malformed:?}"
            );
        }
    }

    #[test]
    fn selector_arguments_returns_exact_engine_clause_keys() {
        assert_eq!(selector_arguments("mcp/shop/read"), Ok(Vec::new()));
        assert_eq!(
            selector_arguments(r"mcp/shop/fetch(url:https://a/*\,https://b/*,filter.id:7, b:2)"),
            Ok(vec![" b".to_string(), "filter.id".to_string(), "url".to_string()])
        );
        assert!(matches!(
            selector_arguments("mcp/shop/read(a:1,a:2)"),
            Err(RespellError::Malformed(_))
        ));
    }

    #[test]
    fn a_respelled_selector_matches_the_renamed_arguments_of_the_same_call() {
        let arguments = BTreeMap::from([("command".to_string(), "cmd".to_string())]);
        let authored = r"tool/coding/shell(command:*a\*b\)c\\d\,e\|f*|git push*)";
        let respelled = respell_declaration(authored, "host/codex/exec", &arguments).unwrap();
        let (name, matcher) = parse_tool_selector(&respelled).unwrap();
        assert_eq!(name, ContractName::Named(ToolName::new("host/codex/exec")));
        let value = r"x a*b)c\d,e|f y";
        assert!(matcher.matches(&serde_json::json!({ "cmd": value })));
        assert!(matcher.matches(&serde_json::json!({ "cmd": "git push origin" })));
        assert!(!matcher.matches(&serde_json::json!({ "cmd": "x a*b)c\\d,e" })));
        assert!(!matcher.matches(&serde_json::json!({ "command": value })));
        let (_, original) = parse_tool_selector(authored).unwrap();
        assert!(original.matches(&serde_json::json!({ "command": value })));

        assert_eq!(
            respell_declaration("tool/coding/shell", "host/codex/exec", &BTreeMap::new()),
            Ok("host/codex/exec".to_string())
        );
        assert_eq!(
            respell_declaration("tool/coding/shell(path:x)", "host/codex/exec", &arguments),
            Err(RespellError::Unmapped("path".to_string()))
        );
        let collapsing = BTreeMap::from([("a".to_string(), "z".to_string()), ("b".to_string(), "z".to_string())]);
        assert_eq!(
            respell_declaration("t(a:x,b:y)", "u", &collapsing),
            Err(RespellError::Collides("z".to_string()))
        );
        assert!(matches!(
            respell_declaration("t(a:x", "u", &arguments),
            Err(RespellError::Malformed(_))
        ));
        let reshaping = BTreeMap::from([("a".to_string(), "x:prefix".to_string())]);
        assert_eq!(
            respell_declaration("t(a:*)", "u", &reshaping),
            Err(RespellError::Unspellable("x:prefix".to_string()))
        );
    }

    #[test]
    fn server_independent_names_match_only_concrete_mcp_tools() {
        let mut cfg = base();
        cfg.tools = declared(vec![tool("mcp/*/read")]);
        let registry = Registry::build_covered(cfg).unwrap();
        for name in ["mcp/demo/read", "mcp/other/read", "mcp/a.b-c/read"] {
            assert_eq!(registry.classify(&ToolName::new(name)), Some(ToolKind::Declared));
        }
        for name in [
            "read",
            "host/kagent/read",
            "agent/demo/read",
            "appa/execute_remedy_plan",
            "mcp/*/read",
            "mcp//read",
            "mcp/demo/write",
            "mcp/demo/read/extra",
            "mcp/a__b/read",
        ] {
            assert_eq!(registry.classify(&ToolName::new(name)), None, "{name}");
        }
        assert_eq!(
            registry.tool_names().count(),
            0,
            "a rule selector is not a redispatch target"
        );
        let mut cfg = base();
        cfg.tools = declared(vec![tool("mcp/*/.read.")]);
        let dotted = Registry::build_covered(cfg).unwrap();
        assert_eq!(
            dotted.classify(&ToolName::new("mcp/.server./.read.")),
            Some(ToolKind::Declared)
        );
        assert_eq!(dotted.tool_names().count(), 0);
    }

    #[test]
    fn overlapping_names_preserve_authored_order_and_canonical_annotation_identity() {
        let actual = ToolName::new("mcp/demo/read");
        let broad = "mcp/*/read(path:private*)";
        let precise = "mcp/demo/read";
        for names in [[broad, precise], [precise, broad]] {
            let mut cfg = base();
            cfg.tools = declared(names.iter().map(|name| tool(name)).collect());
            let registry = Registry::build_covered(cfg).unwrap();
            let arguments = crate::params::CanonicalArguments::parse(br#"{"path":"private.txt"}"#).unwrap();
            let (id, selected) = registry.select_tool(&actual, arguments.value()).unwrap();
            assert_eq!(id.ordinal(), 0);
            assert_eq!(selected.name().as_str(), names[0].split('(').next().unwrap());
            let call = crate::value::ResolvedCall::new(actual.clone(), arguments);
            assert_eq!(registry.declaration(&call), Some(selected));
            assert_eq!(registry.annotation_of(&call).unwrap().name, actual);
        }
        let mut cfg = base();
        cfg.tools = declared(vec![tool(broad), tool(precise)]);
        let registry = Registry::build_covered(cfg).unwrap();
        let (id, _) = registry
            .select_tool(&actual, &serde_json::json!({"path":"public.txt"}))
            .unwrap();
        assert_eq!(id.ordinal(), 1, "argument mismatch moves to the next authored contract");
    }

    #[test]
    fn refuses_empty_mandate() {
        let mut cfg = base();
        cfg.authorities = vec![Authority {
            except: Vec::new(),
            name: AuthorityName::new("noop"),
            mandate: Mandate::default(),
            scope: Scope::default(),
            hint: None,
        }];
        assert!(matches!(
            Registry::build_covered(cfg),
            Err(LoadError::EmptyMandate(name)) if name == "noop"
        ));
    }

    /// An exception that excepts nothing is refused: a misspelt tag would leave the authority
    /// covering the tools the deployer meant to keep from it.
    #[test]
    fn refuses_an_excepted_tag_no_tool_carries_or_the_scope_names() {
        let excepting = |scope: &[&str], except: &str| {
            let mut cfg = base();
            cfg.tools = declared(vec![ToolAnnotation {
                tags: vec![TagName::new("legacy")],
                ..tool("send")
            }]);
            cfg.authorities = vec![Authority {
                except: vec![TagName::new(except)],
                name: AuthorityName::new("rollout"),
                mandate: Mandate {
                    trust_ceiling: Some(Trust::new(1)),
                    ..Mandate::default()
                },
                scope: Scope {
                    tags: scope.iter().map(|tag| TagName::new(*tag)).collect(),
                },
                hint: None,
            }];
            Registry::build_covered(cfg).map(|_| ())
        };
        assert_eq!(excepting(&[], "legacy"), Ok(()));
        for (scope, except) in [(&[][..], "legasy"), (&["legacy"][..], "legacy")] {
            assert!(matches!(
                excepting(scope, except),
                Err(LoadError::ExceptedTag { authority, tag }) if authority == "rollout" && tag == except
            ));
        }
    }

    #[test]
    fn refuses_rank_out_of_chain() {
        let mut cfg = base();
        cfg.tools = declared(vec![ToolAnnotation {
            delta: Delta {
                trust: Some(Trust::new(9)),
                audience: None,
            },
            ..tool("over")
        }]);
        assert!(matches!(
            Registry::build_covered(cfg),
            Err(LoadError::RankOutOfChain { rank: 9, .. })
        ));
    }

    #[test]
    fn refuses_overlong_trust_chain() {
        let mut cfg = base();
        cfg.trust_chain = TrustChain::new((0..=MAX_RANKS).map(|i| i.to_string()).collect());
        assert!(matches!(
            Registry::build_covered(cfg),
            Err(LoadError::TrustChainTooLong { len, max }) if len == MAX_RANKS + 1 && max == MAX_RANKS
        ));
    }

    /// The wildcard is one Annotated declaration covering every name the policy does not
    /// write, at ordinal zero only, exact declarations first, and in no listing.
    #[test]
    fn the_wildcard_covers_every_name_the_policy_does_not_write() {
        let mut cfg = base();
        cfg.tools = declared(vec![tool("read")]);
        cfg.tools.push(annotated(WILDCARD_SPELLING, "any"));
        cfg.annotators = vec![annotator("any")];
        let registry = Registry::build_covered(cfg).unwrap();
        let read = ToolName::new("read");
        let ghost = ToolName::new("ghost");
        assert_eq!(registry.classify(&read), Some(ToolKind::Declared));
        assert_eq!(registry.classify(&ghost), Some(ToolKind::Wildcard));
        assert!(registry.declared(&read));
        assert!(!registry.declared(&ghost));
        assert!(registry.contains_tool(&ghost));

        let (id, covered) = registry.select_tool(&ghost, &serde_json::json!({})).unwrap();
        assert_eq!(id, ToolDeclarationId::default());
        assert_eq!(covered.annotator(), Some(&AnnotatorName::new("any")));
        assert!(covered.declared().is_none(), "the wildcard carries no static contract");

        let (_, exact) = registry.select_tool(&read, &serde_json::json!({})).unwrap();
        assert!(exact.declared().is_some(), "an exact declaration beats the wildcard");
        assert!(registry.tools().all(|tool| tool.name().as_str() != WILDCARD_SPELLING));
        assert!(registry.tool_names().all(|name| name.as_str() != WILDCARD_SPELLING));
        assert!(
            !registry.declared(&ToolName::new(WILDCARD_SPELLING)),
            "the wildcard's spelling names no tool"
        );
    }

    #[test]
    fn unmatched_argument_selectors_fall_through_to_the_wildcard() {
        for (rules, actual) in [
            (
                vec!["builtin:shell(command:git push)", "builtin:shell(cmd:kubectl *)"],
                "builtin:shell",
            ),
            (
                vec![
                    "mcp/*/run_command(command:git push)",
                    "mcp/archestra_staging/run_command(cmd:kubectl *)",
                ],
                "mcp/archestra_staging/run_command",
            ),
        ] {
            let mut cfg = base();
            // Even a wildcard authored first remains the final fallback.
            cfg.tools = vec![annotated(WILDCARD_SPELLING, "any")];
            cfg.tools.extend(declared(rules.into_iter().map(tool).collect()));
            cfg.annotators = vec![annotator("any")];
            let registry = Registry::build_covered(cfg).unwrap();
            let name = ToolName::new(actual);
            assert_eq!(registry.variants(&name).count(), 3);
            for raw in [r#"{"command":"ls"}"#, r#"{"cmd":"pwd"}"#, "{}"] {
                let arguments = crate::params::CanonicalArguments::parse(raw.as_bytes()).unwrap();
                let (id, selected) = registry.select_tool(&name, arguments.value()).unwrap();
                assert_eq!(id.ordinal(), 2);
                assert_eq!(selected.annotator(), Some(&AnnotatorName::new("any")));
                let call = crate::value::ResolvedCall::new(name.clone(), arguments);
                assert_eq!(registry.declaration(&call), Some(selected));
                let persisted = serde_json::to_value(&call).unwrap();
                assert!(persisted.get("declaration").is_none(), "a call stores no selection");
                let restored: crate::value::ResolvedCall = serde_json::from_value(persisted).unwrap();
                assert_eq!(registry.declaration(&restored), Some(selected));
            }
            for (args, ordinal) in [
                (serde_json::json!({"command":"git push"}), 0),
                (serde_json::json!({"cmd":"kubectl get pods"}), 1),
            ] {
                let (id, selected) = registry.select_tool(&name, &args).unwrap();
                assert_eq!(id.ordinal(), ordinal);
                assert!(selected.declared().is_some());
            }
        }
    }

    /// The wildcard's spelling is a contract, not a tool: a caller that proposes the literal
    /// `*` names a tool no host dispatches, so it resolves to nothing — the wildcard covers
    /// every *other* name — and the proposal is refused instead of annotated and checked.
    #[test]
    fn a_call_proposing_the_wildcards_own_spelling_resolves_to_no_declaration() {
        let mut cfg = base();
        cfg.tools = declared(vec![tool("read")]);
        cfg.tools.push(annotated(WILDCARD_SPELLING, "any"));
        cfg.annotators = vec![annotator("any")];
        let registry = Registry::build_covered(cfg).unwrap();
        let literal = ToolName::new(WILDCARD_SPELLING);

        assert_eq!(registry.classify(&literal), None);
        assert!(!registry.contains_tool(&literal));
        assert!(!registry.declared(&literal));
        assert!(registry.select_tool(&literal, &serde_json::json!({})).is_none());
        assert_eq!(
            registry.classify(&ToolName::new("ghost")),
            Some(ToolKind::Wildcard),
            "every other unwritten name still resolves to the wildcard"
        );
    }

    #[test]
    fn the_wildcard_parses_apart_from_every_tool_name() {
        assert_eq!(
            parse_tool_selector(WILDCARD_SPELLING).map(|(name, _)| name),
            Ok(ContractName::Wildcard)
        );
        assert!(matches!(
            parse_tool_selector("*(path:x)"),
            Ok((ContractName::Wildcard, ToolMatcher::Arguments(_)))
        ));
        for named in ["read", "a*", "**", "read(path:*)"] {
            assert!(
                matches!(parse_tool_selector(named), Ok((ContractName::Named(_), _))),
                "{named} names a tool"
            );
        }
    }

    #[test]
    fn a_name_no_declaration_and_no_wildcard_covers_has_no_contract() {
        let mut cfg = base();
        cfg.tools = declared(vec![tool("read")]);
        let registry = Registry::build_covered(cfg).unwrap();
        let ghost = ToolName::new("ghost");
        assert_eq!(registry.classify(&ghost), None);
        assert!(!registry.contains_tool(&ghost));
        assert!(registry.select_tool(&ghost, &serde_json::json!({})).is_none());
    }

    #[test]
    fn a_wildcard_declares_no_statics_no_metadata_and_registers_once() {
        let statics = {
            let mut cfg = base();
            cfg.tools = declared(vec![tool(WILDCARD_SPELLING)]);
            Registry::build_covered(cfg)
        };
        assert!(matches!(statics, Err(LoadError::WildcardStatic)));

        let tagged = {
            let mut cfg = base();
            cfg.annotators = vec![annotator("any")];
            cfg.tools = vec![ToolDeclaration::Annotated {
                name: ToolName::new(WILDCARD_SPELLING),
                tags: vec![crate::names::TagName::new("web")],
                description: None,
                parameters: crate::params::ToolParameters::open(),
                annotator: AnnotatorName::new("any"),
                requires: Default::default(),
                delta_trust: None,
                on_no_answer: None,
            }];
            Registry::build_covered(cfg)
        };
        assert!(matches!(tagged, Err(LoadError::WildcardMetadata)));

        let selected = {
            let mut cfg = base();
            cfg.annotators = vec![annotator("any")];
            cfg.tools = vec![annotated("*(path:*)", "any")];
            Registry::build_covered(cfg)
        };
        assert!(matches!(selected, Err(LoadError::WildcardMetadata)));

        let doubled = {
            let mut cfg = base();
            cfg.annotators = vec![annotator("any")];
            cfg.tools = vec![annotated(WILDCARD_SPELLING, "any"), annotated(WILDCARD_SPELLING, "any")];
            Registry::build_covered(cfg)
        };
        assert!(matches!(doubled, Err(LoadError::DuplicateWildcard)));

        let unregistered = {
            let mut cfg = base();
            cfg.tools = vec![annotated(WILDCARD_SPELLING, "ghost")];
            Registry::build_covered(cfg)
        };
        assert!(matches!(unregistered, Err(LoadError::UnknownAnnotator { .. })));
    }

    #[test]
    fn an_unannotated_tool_composes_with_history_and_attention_requirements() {
        let mut cfg = base();
        let mut guard = tool("guard");
        guard.delta = Delta::NONE;
        guard.requires = Requires {
            label: LabelRequirements::default(),
            history: vec![HistoryRequirement::NoPrior(EffectKind::new("email.sent"))],
            attention: vec![MarkName::new("signoff")],
        };
        cfg.tools = declared(vec![guard]);
        cfg.authorities = vec![attends_authority("steward")];
        let registry = Registry::build_covered(cfg).expect("history and attention consume no label dimension");
        assert!(registry.tool(&ToolName::new("guard")).is_some());
    }

    #[test]
    fn refuses_duplicate_trust_rank() {
        let mut cfg = base();
        cfg.trust_chain = TrustChain::new(vec!["low".into(), "high".into(), "low".into()]);
        assert!(matches!(
            Registry::build_covered(cfg),
            Err(LoadError::DuplicateRank(name)) if name == "low"
        ));
    }

    fn binding_sites(parameters: &crate::params::ToolParameters) -> Vec<(&'static str, RegistryConfig)> {
        let mut placeholder = tool("emit");
        placeholder.parameters = parameters.clone();
        placeholder.requires.label.audience =
            vec![AudienceRequirement::Includes(RecipientSpec::Placeholder("to".into()))];
        let mut cfg = base();
        cfg.tools = declared(vec![placeholder]);
        vec![("tool emit contains", cfg)]
    }

    #[test]
    fn an_audience_argument_binding_implies_a_required_top_level_string() {
        use crate::params::{PropertyFault, ToolParameters};
        let schema = |value: serde_json::Value| ToolParameters::compile(&value).unwrap();
        let required_string = |extra: serde_json::Value| {
            let mut object = serde_json::json!({
                "type": "object",
                "properties": { "to": { "type": "string" } },
                "required": ["to"],
            });
            object
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            schema(object)
        };
        let implied = [
            (
                ToolParameters::open(),
                required_string(serde_json::json!({"additionalProperties": true})),
            ),
            (
                schema(serde_json::json!({
                    "type": "object",
                    "properties": { "to": { "type": "string" } },
                })),
                required_string(serde_json::json!({})),
            ),
            (
                schema(serde_json::json!({
                    "type": "object",
                    "properties": { "body": { "type": "string" } },
                    "required": ["body"],
                })),
                schema(serde_json::json!({
                    "type": "object",
                    "properties": { "body": { "type": "string" }, "to": { "type": "string" } },
                    "required": ["body", "to"],
                })),
            ),
            (
                schema(serde_json::json!({
                    "type": "object",
                    "properties": { "to": { "type": "string", "enum": ["ops", "dev"] } },
                    "required": ["to"],
                })),
                schema(serde_json::json!({
                    "type": "object",
                    "properties": { "to": { "type": "string", "enum": ["ops", "dev"] } },
                    "required": ["to"],
                })),
            ),
        ];
        for (parameters, expected) in implied {
            for (context, cfg) in binding_sites(&parameters) {
                let registry = Registry::build_covered(cfg)
                    .unwrap_or_else(|error| panic!("{context} under {parameters:?} must load: {error}"));
                let loaded = registry.tool(&ToolName::new("emit")).unwrap().declared().unwrap();
                assert_eq!(loaded.parameters.normalized(), expected.normalized(), "{context}");
            }
        }

        let array = schema(serde_json::json!({
            "type": "object",
            "properties": { "to": { "type": "array", "items": { "type": "string" } } },
            "required": ["to"],
        }));
        for (context, cfg) in binding_sites(&array) {
            match Registry::build_covered(cfg) {
                Err(LoadError::AudienceBindingSchema {
                    context: found,
                    argument,
                    fault,
                }) => {
                    assert_eq!(found, "tool emit");
                    assert_eq!(argument, "to");
                    assert_eq!(fault, PropertyFault::NotString, "at {context}");
                }
                other => panic!("{context} must refuse a non-string argument, got {other:?}"),
            }
        }

        let mut cfg = base();
        let mut emitter = tool("emit");
        emitter.requires.label.audience = vec![
            AudienceRequirement::Includes(RecipientSpec::Static(DeclaredAudience::literal(Audience::restricted(
                [ReaderId::new("finance")],
            )))),
            AudienceRequirement::Includes(RecipientSpec::Static(DeclaredAudience::literal(Audience::public()))),
        ];
        cfg.tools = declared(vec![emitter]);
        assert!(Registry::build_covered(cfg).is_ok());
    }

    fn n_squared_config(n: usize) -> RegistryConfig {
        let mut two_marks = tool("wire");
        two_marks.requires = Requires {
            attention: vec![MarkName::new("m1"), MarkName::new("m2")],
            ..Requires::default()
        };
        let attester = |name: String| Authority {
            except: Vec::new(),
            name: AuthorityName::new(name),
            mandate: Mandate {
                attends: Attends::Named(vec![MarkName::new("m1"), MarkName::new("m2")]),
                ..Mandate::default()
            },
            scope: Scope::default(),
            hint: None,
        };
        let mut cfg = base();
        cfg.tools = declared(vec![two_marks]);
        cfg.authorities = (0..n).map(|i| attester(format!("a{i}"))).collect();
        cfg
    }

    #[test]
    fn the_default_planner_cap_refuses_an_over_wide_registry_at_four_thousand_ninety_six() {
        assert!(Registry::build_covered(n_squared_config(64)).is_ok());
        assert!(matches!(
            Registry::build_covered(n_squared_config(65)),
            Err(LoadError::TooManyPlanAlternatives {
                count: 4225,
                max: 4096,
                ..
            })
        ));
    }

    /// A produced output label exists only per call, so no load-time `may_admit` filter can rule
    /// a sanitizer out of an Annotated declaration's bound, and the declaration itself stays
    /// counted as a worst-case redispatch candidate.
    #[test]
    fn the_alternative_bound_counts_every_sanitizer_for_an_annotated_declaration() {
        let mut cfg = base();
        cfg.annotators = vec![annotator("classifier")];
        cfg.tools = vec![annotated("lookup", "classifier")];
        cfg.sanitizers = (0..16).map(output_sanitizer).collect();
        // Without context control no return declaration multiplies the menu:
        // 1 × (16 sanitizers + 1 bare release + 1 withhold) + the declaration itself as a
        // redispatch = 19.
        let mut uncontrolled = crate::profile::covering_declaration(&cfg);
        uncontrolled.context_control = false;
        let uncontrolled =
            crate::profile::DeploymentProfile::declare(uncontrolled).expect("the declaration normalizes");
        assert!(matches!(
            Registry::build(cfg.clone(), PlannerCap::new(18).expect("nonzero"), uncontrolled.clone()),
            Err(LoadError::TooManyPlanAlternatives { count: 19, max: 18, ref tool }) if tool == "lookup"
        ));
        assert!(Registry::build(cfg, PlannerCap::new(19).expect("nonzero"), uncontrolled).is_ok());
    }

    /// An Annotated declaration's requirements exist only per call, so the lint takes the worst
    /// case on every mandate dimension at once: a produced floor, a produced `contains`, and any
    /// mark an authority can attend each multiply.
    #[test]
    fn an_annotated_declaration_takes_the_worst_case_on_every_mandate_dimension() {
        let wide = |n: usize| {
            let officer = |name: String| Authority {
                except: Vec::new(),
                name: AuthorityName::new(name),
                mandate: Mandate {
                    trust_ceiling: Some(Trust::new(1)),
                    reader_ceiling: Some(DeclaredAudience::literal(Audience::public())),
                    attends: Attends::Named(vec![MarkName::new("signoff")]),
                    ..Mandate::default()
                },
                scope: Scope::default(),
                hint: None,
            };
            let mut cfg = base();
            cfg.annotators = vec![annotator("classifier")];
            cfg.tools = vec![annotated("wire", "classifier")];
            cfg.authorities = (0..n).map(|i| officer(format!("a{i}"))).collect();
            cfg
        };
        assert!(Registry::build_covered_with_cap(wide(3), PlannerCap::new(64).expect("nonzero")).is_ok());
        assert!(matches!(
            Registry::build_covered_with_cap(wide(4), PlannerCap::new(64).expect("nonzero")),
            Err(LoadError::TooManyPlanAlternatives { count: 129, max: 64, ref tool }) if tool == "wire"
        ));
    }

    /// Every mark a policy declares is one an unbounded Annotator may require, so each one a
    /// deployment adds would double the bound under two approvers. One call asks for few of them,
    /// so the marks a policy declares never decide whether it loads.
    #[test]
    fn a_policy_loads_however_many_marks_its_annotators_may_require() {
        let approver = |name: &str| Authority {
            except: Vec::new(),
            name: AuthorityName::new(name),
            mandate: Mandate {
                attends: Attends::Any,
                waivers: (0..40).map(|index| EffectKind::new(format!("e{index}"))).collect(),
                ..Mandate::default()
            },
            scope: Scope::default(),
            hint: None,
        };
        let mut cfg = base();
        cfg.annotators = vec![annotator("classifier")];
        cfg.tools = (0..40)
            .map(|index| {
                let mut marked = tool(&format!("t{index}"));
                marked.requires.attention = vec![MarkName::new(format!("m{index}"))];
                marked.emits = EffectSet::new([EffectKind::new(format!("e{index}"))]).expect("one kind");
                ToolDeclaration::Declared(marked)
            })
            .chain([annotated("shell", "classifier")])
            .collect();
        cfg.authorities = vec![approver("person"), approver("observer")];
        assert_eq!(Registry::build_covered(cfg).err(), None);
    }

    #[test]
    fn the_cap_counts_the_authorities_that_waive_a_required_prior() {
        let waiving = |n: usize, kind: &str| {
            let mut deploy = tool("deploy");
            deploy.requires.history = vec![HistoryRequirement::Prior(EffectKind::new("reviewed"))];
            let mut cfg = base();
            cfg.tools = declared(vec![deploy]);
            cfg.authorities = (0..n)
                .map(|index| Authority {
                    except: Vec::new(),
                    name: AuthorityName::new(format!("a{index}")),
                    mandate: Mandate {
                        prior_waivers: vec![EffectKind::new(kind)],
                        ..Mandate::default()
                    },
                    scope: Scope::default(),
                    hint: None,
                })
                .collect();
            cfg
        };
        let cap = || PlannerCap::new(64).expect("nonzero");
        assert!(Registry::build_covered_with_cap(waiving(64, "reviewed"), cap()).is_ok());
        assert!(matches!(
            Registry::build_covered_with_cap(waiving(65, "reviewed"), cap()),
            Err(LoadError::TooManyPlanAlternatives { count: 65, max: 64, ref tool }) if tool == "deploy"
        ));
        assert!(Registry::build_covered_with_cap(waiving(65, "approved"), cap()).is_ok());
    }

    /// An Annotator may require a prior on any effect its mandate allows, so the load bound
    /// leaves room for the one with the most waivers; an omitted bound is the whole effect
    /// vocabulary.
    #[test]
    fn the_cap_counts_the_waivers_of_one_history_requirement_an_annotator_may_produce() {
        let effects = ["e0", "e1"];
        let count = |bound: Option<&[&str]>, waived: &[&str], authorities: usize| {
            let mut cfg = base();
            let mut emitter = tool("emit");
            emitter.emits = EffectSet::new(effects.map(EffectKind::new)).expect("distinct kinds");
            cfg.tools = vec![annotated("lookup", "classifier"), ToolDeclaration::Declared(emitter)];
            cfg.annotators = vec![AnnotatorDeclaration {
                effects: bound.map(|bound| bound.iter().copied().map(EffectKind::new).collect()),
                ..annotator("classifier")
            }];
            cfg.authorities = (0..authorities)
                .map(|index| Authority {
                    except: Vec::new(),
                    name: AuthorityName::new(format!("a{index}")),
                    mandate: Mandate {
                        prior_waivers: waived.iter().copied().map(EffectKind::new).collect(),
                        ..Mandate::default()
                    },
                    scope: Scope::default(),
                    hint: None,
                })
                .collect();
            // The emitter's own menu fits two; the annotated one never does.
            match Registry::build_covered_with_cap(cfg, PlannerCap::new(2).expect("nonzero")) {
                Err(LoadError::TooManyPlanAlternatives { count, ref tool, .. }) if tool == "lookup" => count,
                other => panic!("the annotated tool exceeds a cap of two, got {other:?}"),
            }
        };
        // The bound is affine in the assignment product (settlements times product, plus the
        // redispatch candidates), so the waivers show in its growth over the unwaived count.
        let unwaived = count(Some(&effects), &["unrelated"], 3);
        let one = count(Some(&effects), &effects[..1], 3) - unwaived;
        let both = count(Some(&effects), &effects, 3) - unwaived;
        assert!(one > 0, "three waivers of one required prior multiply the menu");
        assert_eq!(both, one, "a second effect adds no room: one call asks for one of them");
        assert_eq!(count(None, &effects, 3), count(Some(&effects), &effects, 3));

        // A `no_prior` on the same effect is another requirement, so the wider of the two counts.
        let mixed = |no_prior_waivers: usize| {
            let mut cfg = base();
            cfg.tools = vec![annotated("lookup", "classifier")];
            cfg.annotators = vec![AnnotatorDeclaration {
                effects: Some(effects[..1].iter().copied().map(EffectKind::new).collect()),
                ..annotator("classifier")
            }];
            cfg.authorities = (0..3)
                .map(|index| Authority {
                    except: Vec::new(),
                    name: AuthorityName::new(format!("a{index}")),
                    mandate: Mandate {
                        prior_waivers: vec![EffectKind::new("e0")],
                        waivers: match index < no_prior_waivers {
                            true => vec![EffectKind::new("e0")],
                            false => Vec::new(),
                        },
                        ..Mandate::default()
                    },
                    scope: Scope::default(),
                    hint: None,
                })
                .collect();
            match Registry::build_covered_with_cap(cfg, PlannerCap::new(1).expect("nonzero")) {
                Err(LoadError::TooManyPlanAlternatives { count, ref tool, .. }) if tool == "lookup" => count,
                other => panic!("the annotated tool exceeds a cap of one, got {other:?}"),
            }
        };
        assert_eq!(mixed(3), mixed(1), "three prior waivers already leave room for it");

        // A fallback's required prior outside the Annotator's bound is counted too.
        let fallback = |waived: &str| {
            let mut cfg = base();
            cfg.tools = vec![fallback_route(
                "lookup",
                produced_fallback(
                    Delta::NONE,
                    EffectSet::new([]).expect("no kinds"),
                    Requires {
                        attention: vec![MarkName::new("review")],
                        history: vec![HistoryRequirement::Prior(EffectKind::new("e1"))],
                        ..Requires::default()
                    },
                ),
            )];
            cfg.annotators = vec![AnnotatorDeclaration {
                effects: Some(effects[..1].iter().copied().map(EffectKind::new).collect()),
                ..annotator("classifier")
            }];
            cfg.authorities = (0..3)
                .map(|index| Authority {
                    except: Vec::new(),
                    name: AuthorityName::new(format!("a{index}")),
                    mandate: Mandate {
                        prior_waivers: vec![EffectKind::new(waived)],
                        ..Mandate::default()
                    },
                    scope: Scope::default(),
                    hint: None,
                })
                .collect();
            match Registry::build_covered_with_cap(cfg, PlannerCap::new(1).expect("nonzero")) {
                Err(LoadError::TooManyPlanAlternatives { count, ref tool, .. }) if tool == "lookup" => count,
                other => panic!("the annotated tool exceeds a cap of one, got {other:?}"),
            }
        };
        assert!(
            fallback("e1") > fallback("unrelated"),
            "the fallback's prior widens the bound"
        );
    }

    /// Two approvers of every mark and every effect, one annotated tool, and the policy's
    /// vocabulary of `names` marks and effects.
    fn two_approvers(names: usize) -> RegistryConfig {
        let approver = |name: &str| Authority {
            except: Vec::new(),
            name: AuthorityName::new(name),
            mandate: Mandate {
                attends: Attends::Any,
                waivers: (0..names).map(|index| EffectKind::new(format!("e{index}"))).collect(),
                prior_waivers: (0..names).map(|index| EffectKind::new(format!("e{index}"))).collect(),
                trust_ceiling: Some(Trust::new(1)),
                reader_ceiling: Some(DeclaredAudience::literal(Audience::public())),
            },
            scope: Scope::default(),
            hint: None,
        };
        let mut cfg = base();
        cfg.annotators = vec![AnnotatorDeclaration {
            marks: Some((0..names).map(|index| MarkName::new(format!("m{index}"))).collect()),
            effects: Some((0..names).map(|index| EffectKind::new(format!("e{index}"))).collect()),
            ..annotator("classifier")
        }];
        cfg.tools = vec![annotated("shell", "classifier")];
        cfg.authorities = vec![approver("person"), approver("observer")];
        cfg
    }

    /// The widest answer over `marks` marks and `effects` history requirements.
    fn asking_for(marks: usize, effects: usize) -> Requires {
        Requires {
            label: LabelRequirements {
                trust_floor: Some(Trust::new(1)),
                audience: vec![AudienceRequirement::Includes(RecipientSpec::Static(
                    DeclaredAudience::Public,
                ))],
            },
            attention: (0..marks).map(|index| MarkName::new(format!("m{index}"))).collect(),
            history: (0..effects)
                .map(|index| HistoryRequirement::NoPrior(EffectKind::new(format!("e{index}"))))
                .collect(),
        }
    }

    /// What load no longer multiplies is held per call: a policy that loads admits every answer
    /// asking for one mark and one history requirement, and refuses one whose requirements
    /// together exceed the cap rather than cutting its menu short.
    #[test]
    fn an_annotation_is_held_to_the_cap_by_what_it_requires_together() {
        let build = |cap: u64| Registry::build_covered_with_cap(two_approvers(40), PlannerCap::new(cap).expect("cap"));
        let needed = match build(1) {
            Err(LoadError::TooManyPlanAlternatives { count, .. }) => count as u64,
            other => panic!("the annotated tool exceeds a cap of one, got {other:?}"),
        };
        let registry = build(needed).expect("the bound it asks for admits the policy");
        let (_, shell) = registry.semantic_tools().next().expect("one tool");
        assert_eq!(
            registry.admits_requirements(shell, shell.name(), &Requires::default()),
            Ok(())
        );
        assert_eq!(
            registry.admits_requirements(shell, shell.name(), &asking_for(1, 1)),
            Ok(())
        );
        let wide = |marks, effects| registry.admits_requirements(shell, shell.name(), &asking_for(marks, effects));
        let Err(TooManyRequirements { count, max }) = wide(2, 1) else {
            panic!("a second mark doubles the menu past the cap");
        };
        assert_eq!(max, needed as u128);
        assert!(count > max);
        assert!(wide(1, 2).is_err());
        // A repeated requirement is one gap, so it is counted once.
        let mut repeated = asking_for(1, 1);
        repeated.attention.push(MarkName::new("m0"));
        assert_eq!(registry.admits_requirements(shell, shell.name(), &repeated), Ok(()));
        // Every one at once saturates; it does not overflow.
        assert!(wide(40, 40).is_err());
    }

    /// The count is of the menu the planner builds: the called tool decides whether its result is
    /// confined, which a wildcard's own name does not, and a `contains` that the declaration
    /// writes beside its Annotator is a gap of its own.
    #[test]
    fn the_cap_per_call_counts_the_called_tool_and_the_declarations_own_contains() {
        let recipients =
            |readers: DeclaredAudience| vec![AudienceRequirement::Includes(RecipientSpec::Static(readers))];
        let load = |floor: Vec<AudienceRequirement>, cap: u64| {
            let mut config = two_approvers(2);
            let mut any = annotated("*", "classifier");
            if let ToolDeclaration::Annotated { requires, .. } = &mut any {
                requires.audience = floor;
            }
            config.tools = vec![any];
            let mut declaration = crate::profile::covering_declaration(&config);
            declaration.confined_results = [ToolName::new("unwritten")].into_iter().collect();
            let profile = crate::profile::DeploymentProfile::declare(declaration).expect("the profile validates");
            Registry::build(config, PlannerCap::new(cap).expect("cap"), profile)
        };
        let needed = match load(Vec::new(), 1) {
            Err(LoadError::TooManyPlanAlternatives { count, .. }) => count as u64,
            other => panic!("the annotated tool exceeds a cap of one, got {other:?}"),
        };
        let admits = |floor, called: &str| {
            let registry = load(floor, needed).expect("the bound it asks for admits the policy");
            let (_, any) = registry.semantic_tools().next().expect("one tool");
            registry.admits_requirements(any, &ToolName::new(called), &asking_for(1, 1))
        };
        assert_eq!(admits(Vec::new(), "other"), Ok(()));
        assert!(
            admits(Vec::new(), "unwritten").is_err(),
            "a confined result adds settlements"
        );
        assert_eq!(
            admits(recipients(DeclaredAudience::Public), "other"),
            Ok(()),
            "one gap, written twice"
        );
        let reader = DeclaredAudience::restricted([ReaderId::new("auditor")]);
        assert!(
            admits(recipients(reader), "other").is_err(),
            "a second recipient is a second gap"
        );
    }

    /// The cap bounds the plans a block can surface, so it must count the authorities
    /// planning would admit. For a wholly literal `contains`, that is decidable here:
    /// an authority capped at readers that exclude the recipient covers nothing.
    #[test]
    fn the_cap_counts_only_the_authorities_a_literal_contains_can_reach() {
        let recipient = ReaderId::new("auditor");
        let mut cfg = base();
        let mut emit = tool("emit");
        emit.requires.label.audience = vec![AudienceRequirement::Includes(RecipientSpec::Static(
            DeclaredAudience::restricted([recipient.clone()]),
        ))];
        cfg.tools = declared(vec![emit]);
        let capped_at = |name: &str, ceiling: DeclaredAudience| Authority {
            except: Vec::new(),
            name: AuthorityName::new(name),
            mandate: Mandate {
                reader_ceiling: Some(ceiling),
                ..Mandate::default()
            },
            scope: Scope::default(),
            hint: None,
        };
        // None of these reaches `auditor`, so none of them can cover the gap.
        cfg.authorities = (0..80)
            .map(|index| {
                capped_at(
                    &format!("a{index}"),
                    DeclaredAudience::restricted([ReaderId::new(format!("other-{index}"))]),
                )
            })
            .collect();
        assert!(
            Registry::build_covered_with_cap(cfg.clone(), PlannerCap::new(64).expect("nonzero")).is_ok(),
            "authorities that cannot cover the recipient are not alternatives"
        );

        // Authorities that do reach it are still counted, beside the ones that cannot.
        let mut reaching = cfg.clone();
        reaching.authorities.extend(
            (0..65).map(|index| capped_at(&format!("r{index}"), DeclaredAudience::restricted([recipient.clone()]))),
        );
        assert!(matches!(
            Registry::build_covered_with_cap(reaching, PlannerCap::new(64).expect("nonzero")),
            Err(LoadError::TooManyPlanAlternatives { count: 65, max: 64, .. })
        ));

        // A symbolic ceiling is a membership answer the lint cannot have, so those
        // authorities stay counted rather than being ruled out.
        let mut grouped = cfg.clone();
        grouped.authorities = (0..80)
            .map(|index| {
                capped_at(
                    &format!("g{index}"),
                    DeclaredAudience::Union(
                        crate::label::Clause::new(
                            [],
                            [crate::label::GroupRef::Named(crate::names::GroupName::new("desk"))],
                            [],
                        )
                        .expect("a group clause"),
                    ),
                )
            })
            .collect();
        grouped.audience = crate::audience::AudienceConfig {
            sources: vec![crate::audience::SourceRegistration {
                provider: crate::names::ProviderName::new("slack"),
                templates: vec![
                    crate::audience::DeclaredTemplate::named("user-group/<handle>").expect("a well-formed template"),
                ],
            }],
            groups: vec![crate::audience::NamedAudience {
                name: crate::names::GroupName::new("desk"),
                within: None,
                from: vec![crate::audience::SelectorSpec {
                    provider: "slack".to_string(),
                    selector: "user-group/desk".to_string(),
                }],
            }],
            ..crate::audience::AudienceConfig::default()
        };
        assert!(matches!(
            Registry::build_covered_with_cap(grouped, PlannerCap::new(64).expect("nonzero")),
            Err(LoadError::TooManyPlanAlternatives { count: 80, max: 64, .. })
        ));
    }

    #[test]
    fn a_configured_planner_cap_replaces_the_default_bound() {
        let cap = PlannerCap::new(9).expect("nonzero");
        assert!(matches!(
            Registry::build_covered_with_cap(n_squared_config(4), cap),
            Err(LoadError::TooManyPlanAlternatives { count: 16, max: 9, .. })
        ));
        assert!(Registry::build_covered_with_cap(n_squared_config(3), cap).is_ok());

        let raised = PlannerCap::new(100).expect("nonzero");
        assert!(Registry::build_covered_with_cap(n_squared_config(9), raised).is_ok());
    }

    #[test]
    fn a_zero_planner_cap_is_unrepresentable() {
        assert_eq!(PlannerCap::new(0), None);
    }

    /// Under context control any call may be a marked spawn, so every tool's menu multiplies by
    /// the return declarations: the bare floor plus each untagged output sanitizer, the reserved
    /// attestation included. A confined result's own settlements never count the attestation.
    #[test]
    fn return_declarations_multiply_every_menu_only_under_context_control() {
        let lifting = |name: &str, scope: Scope| Sanitizer {
            name: SanitizerName::new(name),
            on: SanitizerPoints {
                input: false,
                output: true,
            },
            transition: DeclaredTransition::Trust {
                from_floor: Trust::new(0),
                to: Trust::new(1),
            },
            scope,
            hint: None,
        };
        let scoped = |name: &str| {
            lifting(
                name,
                Scope {
                    tags: vec![TagName::new("t")],
                },
            )
        };
        let mut narrowing = tool("wire");
        narrowing.tags = vec![TagName::new("t")];
        narrowing.delta = Delta {
            trust: Some(Trust::new(0)),
            audience: None,
        };
        let mut cfg = base();
        cfg.tools = declared(vec![narrowing]);
        cfg.sanitizers = vec![lifting("attest-schema", Scope::default()), scoped("s1"), scoped("s2")];
        // Three settlements (bare, s1, s2) times two return declarations (bare, attest-schema).
        assert!(matches!(
            Registry::build_covered_with_cap(cfg.clone(), PlannerCap::new(5).expect("nonzero")),
            Err(LoadError::TooManyPlanAlternatives { count: 6, max: 5, ref tool }) if tool == "wire"
        ));
        assert!(Registry::build_covered_with_cap(cfg.clone(), PlannerCap::new(6).expect("nonzero")).is_ok());

        let mut uncontrolled = crate::profile::covering_declaration(&cfg);
        uncontrolled.context_control = false;
        let uncontrolled =
            crate::profile::DeploymentProfile::declare(uncontrolled).expect("the declaration normalizes");
        assert!(matches!(
            Registry::build(cfg.clone(), PlannerCap::new(2).expect("nonzero"), uncontrolled.clone()),
            Err(LoadError::TooManyPlanAlternatives { count: 3, max: 2, ref tool }) if tool == "wire"
        ));
        assert!(Registry::build(cfg, PlannerCap::new(3).expect("nonzero"), uncontrolled).is_ok());
    }

    fn output_sanitizer(index: usize) -> Sanitizer {
        Sanitizer {
            name: SanitizerName::new(format!("sanitizer-{index}")),
            on: SanitizerPoints {
                input: false,
                output: true,
            },
            transition: DeclaredTransition::Audience {
                from_includes: DeclaredAudience::literal(Audience::public()),
                to: DeclaredAudience::literal(Audience::public()),
            },
            scope: Scope::default(),
            hint: None,
        }
    }

    fn prior_target_config(emitters: usize) -> RegistryConfig {
        let mut target = tool("wire");
        target.requires = Requires {
            history: vec![HistoryRequirement::Prior(EffectKind::new("k"))],
            ..Requires::default()
        };
        let mut tools = vec![target];
        for i in 0..emitters {
            let mut emitter = tool(&format!("emit{i}"));
            emitter.emits = EffectSet::new([EffectKind::new("k")]).unwrap();
            tools.push(emitter);
        }
        let mut bystander = tool("bystander");
        bystander.emits = EffectSet::new([EffectKind::new("other")]).unwrap();
        tools.push(bystander);
        let mut cfg = base();
        cfg.tools = declared(tools);
        cfg
    }

    #[test]
    fn the_bound_counts_every_direct_prior_emitter() {
        let cap = PlannerCap::new(4).expect("nonzero");
        assert!(Registry::build_covered_with_cap(prior_target_config(3), cap).is_ok());
        assert!(matches!(
            Registry::build_covered_with_cap(prior_target_config(4), cap),
            Err(LoadError::TooManyPlanAlternatives { count: 5, max: 4, ref tool }) if tool == "wire"
        ));
    }

    #[test]
    fn redispatches_count_each_candidate_once_on_every_small_catalogue() {
        let kinds = |bits: usize| {
            (0..3)
                .filter(move |k| bits & (1 << k) != 0)
                .map(|k| EffectKind::new(k.to_string()))
        };
        let annotated = ToolDeclaration::Annotated {
            name: ToolName::new("annotated"),
            tags: vec![],
            description: None,
            parameters: crate::params::ToolParameters::open(),
            annotator: AnnotatorName::new("any"),
            requires: Default::default(),
            delta_trust: None,
            on_no_answer: None,
        };
        let emitters: Vec<ToolDeclaration> = (0..8)
            .map(|bits| {
                let mut emitter = tool("emitter");
                emitter.emits = EffectSet::new(kinds(bits)).unwrap();
                ToolDeclaration::Declared(emitter)
            })
            .collect();
        for chosen in 0..256usize {
            // Each chosen emitter twice, so a repeated effect set keeps its multiplicity.
            let masks: Vec<usize> = (0..8).filter(|bits| chosen & (1 << bits) != 0).collect();
            let doubled = masks.iter().flat_map(|bits| [&emitters[*bits], &emitters[*bits]]);
            let plain: Vec<&ToolDeclaration> = doubled.collect();
            let with_annotated: Vec<&ToolDeclaration> = plain.iter().copied().chain([&annotated]).collect();
            for (tools, extra) in [(&plain, 0), (&with_annotated, 1)] {
                let index = RedispatchCandidates::new(tools);
                let emitting = 2 * masks.iter().filter(|bits| **bits != 0).count();
                assert_eq!(index.redispatches(&annotated), emitting + extra);
                for priors in 0..8usize {
                    let mut requiring = tool("requiring");
                    requiring.requires.history = kinds(priors)
                        .chain(kinds(priors))
                        .map(HistoryRequirement::Prior)
                        .chain(kinds(!priors & 7).map(HistoryRequirement::NoPrior))
                        .collect();
                    let met = 2 * masks.iter().filter(|bits| **bits & priors != 0).count();
                    let expected = if priors == 0 { 0 } else { met + extra };
                    assert_eq!(index.redispatches(&ToolDeclaration::Declared(requiring)), expected);
                }
            }
        }
    }

    #[test]
    fn families_that_fit_alone_still_refuse_when_their_sum_exceeds_the_cap() {
        let mut target = tool("wire");
        target.requires = Requires {
            label: LabelRequirements {
                trust_floor: Some(Trust::new(1)),
                audience: vec![],
            },
            history: vec![HistoryRequirement::Prior(EffectKind::new("k"))],
            ..Requires::default()
        };
        let mut tools = vec![target];
        for i in 0..3 {
            let mut emitter = tool(&format!("emit{i}"));
            emitter.emits = EffectSet::new([EffectKind::new("k")]).unwrap();
            tools.push(emitter);
        }
        let mut bystander = tool("bystander");
        bystander.emits = EffectSet::new([EffectKind::new("other")]).unwrap();
        tools.push(bystander);
        let officer = |name: String| Authority {
            except: Vec::new(),
            name: AuthorityName::new(name),
            mandate: Mandate {
                trust_ceiling: Some(Trust::new(1)),
                ..Mandate::default()
            },
            scope: Scope::default(),
            hint: None,
        };
        let mut cfg = base();
        cfg.tools = declared(tools);
        cfg.authorities = (0..3).map(|i| officer(format!("officer{i}"))).collect();
        let cap = PlannerCap::new(5).expect("nonzero");
        assert!(matches!(
            Registry::build_covered_with_cap(cfg, cap),
            Err(LoadError::TooManyPlanAlternatives { count: 6, max: 5, ref tool }) if tool == "wire"
        ));
    }

    #[test]
    fn a_confined_stage_bound_counts_only_the_sanitizers_whose_scope_reaches_it() {
        let mut cfg = base();
        cfg.tools = vec![];
        cfg.sanitizers = (0..9)
            .map(|index| Sanitizer {
                scope: Scope {
                    tags: vec![TagName::new("outbound")],
                },
                ..output_sanitizer(index)
            })
            .collect();
        assert!(Registry::build_covered_with_cap(cfg, PlannerCap::new(1).expect("nonzero")).is_ok());

        let mut untagged = tool("read");
        untagged.delta = crate::contract::Delta::NONE;
        let mut cfg = base();
        cfg.tools = declared(vec![untagged]);
        cfg.sanitizers = (0..9)
            .map(|index| Sanitizer {
                scope: Scope {
                    tags: vec![TagName::new("outbound")],
                },
                ..output_sanitizer(index)
            })
            .collect();
        assert!(Registry::build_covered_with_cap(cfg, PlannerCap::new(1).expect("nonzero")).is_ok());
    }

    #[test]
    fn a_trust_transition_is_refused_at_the_input_point() {
        let sanitizer = |on: SanitizerPoints, transition| Sanitizer {
            name: SanitizerName::new("vouch"),
            on,
            transition,
            scope: Scope::default(),
            hint: None,
        };
        let trust = DeclaredTransition::Trust {
            from_floor: Trust::new(0),
            to: Trust::new(1),
        };
        let audience = DeclaredTransition::Audience {
            from_includes: DeclaredAudience::restricted([ReaderId::new("insider")]),
            to: DeclaredAudience::restricted([ReaderId::new("partner")]),
        };
        let built = |sanitizer: Sanitizer| {
            let mut cfg = base();
            cfg.sanitizers = vec![sanitizer];
            Registry::build_covered(cfg).map(|_| ())
        };
        let input_only = SanitizerPoints {
            input: true,
            output: false,
        };
        let both = SanitizerPoints {
            input: true,
            output: true,
        };
        let output_only = SanitizerPoints {
            input: false,
            output: true,
        };
        assert!(matches!(
            built(sanitizer(input_only, trust.clone())),
            Err(LoadError::InputSanitizerTrust(ref name)) if name == "vouch"
        ));
        assert!(matches!(
            built(sanitizer(both, trust.clone())),
            Err(LoadError::InputSanitizerTrust(_))
        ));
        assert_eq!(built(sanitizer(output_only, trust)), Ok(()));
        assert_eq!(built(sanitizer(input_only, audience)), Ok(()));
    }

    #[test]
    fn the_reserved_attest_schema_declaration_is_validated_at_load() {
        let attest = |on: SanitizerPoints, transition, scope| Sanitizer {
            name: SanitizerName::new("attest-schema"),
            on,
            transition,
            scope,
            hint: None,
        };
        let built = |sanitizer: Sanitizer| {
            let mut cfg = base();
            cfg.sanitizers = vec![sanitizer];
            Registry::build_covered(cfg).map(|_| ())
        };
        let trust = DeclaredTransition::Trust {
            from_floor: Trust::new(0),
            to: Trust::new(1),
        };
        let output_only = SanitizerPoints {
            input: false,
            output: true,
        };
        let audience = DeclaredTransition::Audience {
            from_includes: DeclaredAudience::restricted([ReaderId::new("insider")]),
            to: DeclaredAudience::restricted([ReaderId::new("partner")]),
        };
        assert!(matches!(
            built(attest(output_only, audience, Scope::default())),
            Err(LoadError::AttestSchemaAudienceMandate)
        ));
        let input_only = SanitizerPoints {
            input: true,
            output: false,
        };
        assert!(matches!(
            built(attest(input_only, trust.clone(), Scope::default())),
            Err(LoadError::AttestSchemaNotOutput)
        ));
        let scoped = Scope {
            tags: vec![TagName::new("outbound")],
        };
        assert!(matches!(
            built(attest(output_only, trust.clone(), scoped)),
            Err(LoadError::AttestSchemaScoped)
        ));
        let both = SanitizerPoints {
            input: true,
            output: true,
        };
        assert!(matches!(
            built(attest(both, trust.clone(), Scope::default())),
            Err(LoadError::InputSanitizerTrust(ref name)) if name == "attest-schema"
        ));
        assert_eq!(built(attest(output_only, trust, Scope::default())), Ok(()));
    }

    #[test]
    fn input_hops_add_to_the_call_stage_bound_and_only_where_they_are_in_scope() {
        let input_sanitizer = |index: usize, scope: Scope| Sanitizer {
            name: SanitizerName::new(format!("redact-{index}")),
            on: SanitizerPoints {
                input: true,
                output: false,
            },
            transition: DeclaredTransition::Audience {
                from_includes: DeclaredAudience::restricted([ReaderId::new("insider")]),
                to: DeclaredAudience::restricted([ReaderId::new("partner")]),
            },
            scope,
            hint: None,
        };
        let outbound = Scope {
            tags: vec![TagName::new("outbound")],
        };
        let mut target = tool("post");
        target.tags = vec![TagName::new("outbound")];
        target.requires.label.audience = vec![AudienceRequirement::Includes(RecipientSpec::Static(
            DeclaredAudience::restricted([ReaderId::new("partner")]),
        ))];
        let with = |sanitizers: Vec<Sanitizer>| {
            let mut cfg = base();
            cfg.tools = declared(vec![target.clone()]);
            cfg.sanitizers = sanitizers;
            cfg
        };
        let cap = PlannerCap::new(4).expect("nonzero");
        let in_scope: Vec<Sanitizer> = (0..3).map(|i| input_sanitizer(i, outbound.clone())).collect();
        assert!(Registry::build_covered_with_cap(with(in_scope.clone()), cap).is_ok());
        assert!(matches!(
            Registry::build_covered_with_cap(
                with([in_scope, vec![input_sanitizer(3, outbound)]].concat()),
                cap
            ),
            Err(LoadError::TooManyPlanAlternatives { count: 5, max: 4, ref tool }) if tool == "post"
        ));
        let elsewhere = Scope {
            tags: vec![TagName::new("inbound")],
        };
        let scoped_away: Vec<Sanitizer> = (0..9).map(|i| input_sanitizer(i, elsewhere.clone())).collect();
        assert!(Registry::build_covered_with_cap(with(scoped_away), PlannerCap::new(1).expect("nonzero")).is_ok());
    }

    #[test]
    fn sanitizer_chains_do_not_multiply_either_stage_bound() {
        let mut narrowing = tool("fetch");
        narrowing.delta.audience = Some(DeltaAudience::Static(DeclaredAudience::restricted([ReaderId::new(
            "a",
        )])));
        let mut cfg = base();
        cfg.tools = declared(vec![narrowing]);
        cfg.sanitizers = (0..5).map(output_sanitizer).collect();
        assert!(Registry::build_covered_with_cap(cfg, PlannerCap::new(8).expect("nonzero")).is_ok());
    }

    fn produced_fallback(delta: Delta, emits: EffectSet, requires: Requires) -> crate::contract::ProducedAnnotation {
        crate::contract::ProducedAnnotation {
            evidence: None,
            delta: delta.into(),
            forwards: Delta::NONE,
            emits,
            requires,
        }
    }

    fn fallback_route(name: &str, produced: crate::contract::ProducedAnnotation) -> ToolDeclaration {
        ToolDeclaration::Annotated {
            name: ToolName::new(name),
            tags: vec![],
            description: None,
            parameters: crate::params::ToolParameters::open(),
            annotator: AnnotatorName::new("classifier"),
            requires: Default::default(),
            delta_trust: None,
            on_no_answer: Some(produced),
        }
    }

    #[test]
    fn a_fallback_requires_attention_and_loads_under_the_declared_rules() {
        let review = || Requires {
            attention: vec![MarkName::new("review")],
            ..Requires::default()
        };

        let mut cfg = base();
        cfg.annotators = vec![annotator("classifier")];
        cfg.tools = vec![fallback_route(
            "shell",
            produced_fallback(Delta::NONE, EffectSet::default(), Requires::default()),
        )];
        assert!(matches!(
            Registry::build_covered(cfg),
            Err(LoadError::FallbackWithoutAttention { tool }) if tool == "shell"
        ));

        let out_of_chain = Delta {
            trust: Some(Trust::new(9)),
            audience: None,
        };
        let mut cfg = base();
        cfg.annotators = vec![annotator("classifier")];
        cfg.tools = vec![fallback_route(
            "shell",
            produced_fallback(out_of_chain, EffectSet::default(), review()),
        )];
        assert!(matches!(
            Registry::build_covered(cfg),
            Err(LoadError::RankOutOfChain { .. })
        ));

        let with_placeholder = Requires {
            label: LabelRequirements {
                trust_floor: None,
                audience: vec![AudienceRequirement::Includes(RecipientSpec::Placeholder(
                    "recipient".to_string(),
                ))],
            },
            attention: vec![MarkName::new("review")],
            ..Requires::default()
        };
        let mut cfg = base();
        cfg.annotators = vec![annotator("classifier")];
        cfg.tools = vec![fallback_route(
            "shell",
            produced_fallback(Delta::NONE, EffectSet::default(), with_placeholder),
        )];
        assert!(matches!(
            Registry::build_covered(cfg),
            Err(LoadError::FallbackPlaceholder { tool }) if tool == "shell"
        ));
    }

    #[test]
    fn the_wildcard_fallback_loads_under_declared_rules_and_contributes_to_vocabularies() {
        let out_of_chain = Delta {
            trust: Some(Trust::new(9)),
            audience: None,
        };
        let mut cfg = base();
        cfg.annotators = vec![annotator("classifier")];
        cfg.tools = vec![fallback_route(
            WILDCARD_SPELLING,
            produced_fallback(
                out_of_chain,
                EffectSet::default(),
                Requires {
                    attention: vec![MarkName::new("review")],
                    ..Requires::default()
                },
            ),
        )];
        assert!(matches!(
            Registry::build_covered(cfg),
            Err(LoadError::RankOutOfChain { .. })
        ));

        // A wildcard fallback's attention mark, emitted effect, and static audience join the
        // policy vocabularies so a catch-all annotator mandate includes them.
        let mut cfg = base();
        cfg.annotators = vec![annotator("classifier")];
        cfg.tools = vec![fallback_route(
            WILDCARD_SPELLING,
            produced_fallback(
                Delta {
                    trust: Some(Trust::new(0)),
                    audience: Some(DeltaAudience::Static(DeclaredAudience::restricted([ReaderId::new(
                        "ops",
                    )]))),
                },
                EffectSet::new([EffectKind::new("fallback.used")]).unwrap(),
                Requires {
                    attention: vec![MarkName::new("annotator-unavailable")],
                    ..Requires::default()
                },
            ),
        )];
        let registry = Registry::build_covered(cfg).expect("a valid wildcard fallback loads");
        let mandate = registry
            .annotator_mandate(&AnnotatorName::new("classifier"))
            .expect("classifier is registered");
        assert!(mandate.permits_mark(&MarkName::new("annotator-unavailable")));
        assert!(mandate.permits_effect(&EffectKind::new("fallback.used")));
        assert!(mandate.audiences().entries().any(|entry| entry == "ops"));
    }
}
