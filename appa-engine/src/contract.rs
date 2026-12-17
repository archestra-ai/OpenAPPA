//! Tool annotations: what a call commits (`delta`, `emits`), what it sends beyond the agent's
//! arguments (`forwards`), and what it requires (`requires`); and the declarations that
//! produce them — statically from policy, or per call through a registered Annotator.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::fact::{EffectKind, EffectSet};
use crate::label::{Audience, Clause, DeclaredAudience, GroupRef, Label, SymbolicAtom, Trust};
use crate::names::{AnnotatorName, ContextProviderName, MarkName, TagName};
use crate::value::ToolName;

/// A **declared** restrictive label contribution: what a successful call folds into the trajectory.
/// Every delta only ever narrows — minimum trust, intersect audience — so a permissive delta is
/// unrepresentable. A symbolic audience folds symbolically: the label keeps the clause, and
/// no membership answer is consulted to apply a delta.
///
/// An omitted dimension is neutral: annotating the call is what says the deployment
/// knows it, and a dimension the annotation does not describe restricts nothing ([`Delta::NONE`],
/// `delta = {}` on the config surface, is the same statement written out).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delta {
    pub trust: Option<Trust>,
    pub audience: Option<DeltaAudience>,
}

impl Delta {
    pub const NONE: Delta = Delta {
        trust: None,
        audience: None,
    };

    /// This delta under the chain `crossing` arrives at. A delta labels a value, so a rank the
    /// arriving chain lacks drops to its lowest; an audience names no rank.
    pub(crate) fn cross(&mut self, crossing: &crate::label::TrustCrossing) {
        let Delta { trust, audience: _ } = self;
        if let Some(trust) = trust {
            *trust = crossing.value(*trust);
        }
    }

    /// The delta as a label — the output label a raw result carries, and the meet operand a
    /// successful call narrows the trajectory by. Absent dimensions fill with the fold identity,
    /// so they neither narrow the trajectory nor lower the value's own label. A symbolic
    /// audience enters the label as its clause, unresolved. A selector placeholder names no
    /// label until a call binds it — see [`ToolAnnotation::bound_to`].
    pub fn output_label(&self) -> Label {
        let audience = match &self.audience {
            Some(DeltaAudience::Static(audience)) => Audience::of_declared(audience),
            Some(DeltaAudience::Selector(placeholder)) => {
                unreachable!("delta placeholder {placeholder} is bound to its call before a label is read from it")
            }
            None => Audience::public(),
        };
        Label::new(self.trust.unwrap_or(Trust::new(u8::MAX)), audience)
    }

    pub fn is_none(&self) -> bool {
        self.trust.is_none() && self.audience.is_none()
    }

    /// The symbolic atoms this delta writes into the label as written; a placeholder writes
    /// the call's, unknown here.
    pub(crate) fn symbolic_atoms(&self) -> impl Iterator<Item = SymbolicAtom> + '_ {
        self.audience
            .iter()
            .filter_map(DeltaAudience::declared)
            .flat_map(DeclaredAudience::symbolic_atoms)
    }

    pub(crate) fn selector_placeholder(&self) -> Option<&SelectorPlaceholder> {
        match &self.audience {
            Some(DeltaAudience::Selector(placeholder)) => Some(placeholder),
            Some(DeltaAudience::Static(_)) | None => None,
        }
    }
}

/// An annotation the check can evaluate with no call at hand: nothing it reads comes from a
/// call — no placeholder recipients, no placeholder delta. This is the only shape a recovery route plans a
/// preceding tool over (RMD-20): its check and its successor state are argument-independent
/// facts of the registry (symbolic audiences included — they ride the label and resolve at
/// the check, not before it). An Annotator-produced annotation never qualifies: it exists
/// only per call.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StaticAnnotation<'a>(&'a ToolAnnotation);

/// Why an annotation is not [`StaticAnnotation`]: a placeholder recipient reads the call's
/// arguments, or the annotation itself is produced per call by an Annotator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the annotation reads its call's arguments")]
pub(crate) struct NotStatic;

impl ToolAnnotation {
    /// Does an audience `includes` requirement name its recipients from the call's arguments?
    pub(crate) fn reads_recipients(&self) -> bool {
        self.requires.audience_requirements().iter().any(|requirement| {
            matches!(
                requirement,
                AudienceRequirement::Includes(RecipientSpec::Placeholder(_) | RecipientSpec::Selector(_))
            )
        })
    }
}

impl<'a> StaticAnnotation<'a> {
    pub(crate) fn of(annotation: &'a ToolAnnotation) -> Result<StaticAnnotation<'a>, NotStatic> {
        if annotation.reads_recipients() || annotation.delta.selector_placeholder().is_some() {
            return Err(NotStatic);
        }
        Ok(StaticAnnotation(annotation))
    }

    pub(crate) fn annotation(&self) -> &'a ToolAnnotation {
        self.0
    }
}

/// The recipients of an audience `includes` requirement — a static set, a placeholder resolved
/// from the call's arguments (`$recipient` → the value of argument `recipient`), or a source
/// collection the arguments key (`@slack:channel/$channel_id`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecipientSpec {
    Static(DeclaredAudience),
    Placeholder(String),
    Selector(SelectorPlaceholder),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudienceRequirement {
    Includes(RecipientSpec),
}

/// One segment of a selector placeholder: text written as is, or the name of the call argument
/// whose value fills it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Segment {
    Literal(String),
    Argument(String),
}

/// A source collection keyed by the call: `@provider:selector` where at least one `/`-separated
/// segment is `$argument`. Instantiated per call into the ordinary `@provider:selector` mention
/// the arguments spell, whose members are then read exactly as for a static mention.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SelectorPlaceholder {
    provider: String,
    segments: Vec<Segment>,
}

/// How many collections one call may name through one placeholder: each is a membership consult.
pub const MAX_INSTANTIATED_GROUPS: usize = 100;

/// Why a call's arguments do not fill a selector placeholder: a value must be one non-empty
/// selector segment a policy could write — no `/`, which would change the collection's shape,
/// and no leading `$`, which spells a placeholder — or, for at most one argument of the
/// placeholder, a non-empty array of at most [`MAX_INSTANTIATED_GROUPS`] such segments.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "argument {argument:?} does not fill a selector segment: a non-empty string without `/` and not starting with `$`, or, for one argument only, a non-empty array of at most {max} of them",
    max = MAX_INSTANTIATED_GROUPS
)]
pub struct UnfilledPlaceholder {
    pub argument: String,
}

impl SelectorPlaceholder {
    /// The text after the `@` mark, `provider:segment/segment/…`, when some segment starts with
    /// `$`. A bare `$`, an empty provider, selector, or segment reads as nothing; a spelling
    /// with no `$` segment is a static mention, not a placeholder.
    pub fn parse(after_at: &str) -> Option<SelectorPlaceholder> {
        let (provider, selector) = after_at.split_once(':')?;
        if provider.is_empty() || selector.is_empty() {
            return None;
        }
        let mut segments = Vec::new();
        for segment in selector.split('/') {
            let parsed = match segment.strip_prefix('$') {
                Some("") => return None,
                Some(argument) => Segment::Argument(argument.to_string()),
                None if segment.is_empty() => return None,
                None => Segment::Literal(segment.to_string()),
            };
            segments.push(parsed);
        }
        if !segments.iter().any(|segment| matches!(segment, Segment::Argument(_))) {
            return None;
        }
        Some(SelectorPlaceholder {
            provider: provider.to_string(),
            segments,
        })
    }

    pub(crate) fn provider(&self) -> &str {
        &self.provider
    }

    /// The same collection keyed by renamed call arguments: each `$argument` segment renamed
    /// through `arguments`.
    pub fn respelled(
        &self,
        arguments: &std::collections::BTreeMap<String, String>,
    ) -> Result<SelectorPlaceholder, crate::registry::RespellError> {
        let segments = self
            .segments
            .iter()
            .map(|segment| match segment {
                Segment::Literal(literal) => Ok(Segment::Literal(literal.clone())),
                Segment::Argument(argument) => {
                    crate::registry::respelled_argument(arguments, argument).map(Segment::Argument)
                }
            })
            .collect::<Result<_, _>>()?;
        Ok(SelectorPlaceholder {
            provider: self.provider.clone(),
            segments,
        })
    }

    /// The call arguments this placeholder reads, in written order.
    pub(crate) fn arguments(&self) -> impl Iterator<Item = &str> {
        self.segments.iter().filter_map(|segment| match segment {
            Segment::Argument(argument) => Some(argument.as_str()),
            Segment::Literal(_) => None,
        })
    }

    /// Whether every instantiation of this placeholder matches the template: the same number
    /// of segments, a literal equal to the template's literal or filling a `<variable>`, and
    /// an argument only on a `<variable>`, since its value is unknown until the call.
    pub(crate) fn fits(&self, template: &crate::audience::SelectorTemplate) -> bool {
        let pattern: Vec<&str> = template.as_str().split('/').collect();
        pattern.len() == self.segments.len()
            && pattern.iter().zip(&self.segments).all(|(pattern, segment)| {
                let variable = pattern.starts_with('<') && pattern.ends_with('>');
                match segment {
                    Segment::Literal(literal) => variable || pattern == literal,
                    Segment::Argument(_) => variable,
                }
            })
    }

    /// The collections one call's arguments name: each argument segment replaced by the
    /// argument's value, one collection per element when the value is an array, so a call
    /// naming several teams names each. Only one argument may be an array, so the collections
    /// are exactly the ones the call lists. Every argument is a required string or array of
    /// strings of the tool's schema (the registry makes it one) and every value one writable
    /// segment (checked when the call is minted), so a minted call always instantiates into
    /// mentions the log can carry; anything else is refused rather than read as another
    /// collection.
    pub fn instantiate(&self, arguments: &serde_json::Value) -> Result<BTreeSet<GroupRef>, UnfilledPlaceholder> {
        let mut selector = Vec::with_capacity(self.segments.len());
        let mut fan: Option<(usize, Vec<&str>)> = None;
        for segment in &self.segments {
            match segment {
                Segment::Literal(literal) => selector.push(literal.as_str()),
                Segment::Argument(argument) => {
                    let unfilled = || UnfilledPlaceholder {
                        argument: argument.clone(),
                    };
                    match arguments.get(argument).ok_or_else(unfilled)? {
                        serde_json::Value::Array(values)
                            if fan.is_none() && (1..=MAX_INSTANTIATED_GROUPS).contains(&values.len()) =>
                        {
                            let values = values.iter().map(writable_segment).collect::<Option<_>>();
                            fan = Some((selector.len(), values.ok_or_else(unfilled)?));
                            selector.push("");
                        }
                        value => selector.push(writable_segment(value).ok_or_else(unfilled)?),
                    }
                }
            }
        }
        let group = |selector: &[&str]| GroupRef::Source {
            provider: self.provider.clone(),
            selector: selector.join("/"),
        };
        Ok(match fan {
            None => BTreeSet::from([group(&selector)]),
            Some((index, values)) => values
                .into_iter()
                .map(|value| {
                    selector[index] = value;
                    group(&selector)
                })
                .collect(),
        })
    }
}

fn writable_segment(value: &serde_json::Value) -> Option<&str> {
    value
        .as_str()
        .filter(|value| !value.is_empty() && !value.contains('/') && !value.starts_with('$'))
}

impl std::fmt::Display for SelectorPlaceholder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "@{}:", self.provider)?;
        for (index, segment) in self.segments.iter().enumerate() {
            if index > 0 {
                f.write_str("/")?;
            }
            match segment {
                Segment::Literal(literal) => f.write_str(literal)?,
                Segment::Argument(argument) => write!(f, "${argument}")?,
            }
        }
        Ok(())
    }
}

impl Serialize for SelectorPlaceholder {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for SelectorPlaceholder {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let spelled = String::deserialize(deserializer)?;
        spelled
            .strip_prefix('@')
            .and_then(SelectorPlaceholder::parse)
            .ok_or_else(|| serde::de::Error::custom(format!("{spelled:?} is not a selector placeholder")))
    }
}

/// What a delta writes into the audience: an audience as written, or a selector placeholder
/// the call's arguments fill.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DeltaAudience {
    Static(DeclaredAudience),
    Selector(SelectorPlaceholder),
}

impl DeltaAudience {
    /// The audience as written, when the delta does not read the call.
    pub fn declared(&self) -> Option<&DeclaredAudience> {
        match self {
            DeltaAudience::Static(audience) => Some(audience),
            DeltaAudience::Selector(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HistoryRequirement {
    Prior(EffectKind),
    NoPrior(EffectKind),
}

/// The label side of a requirement: an omitted floor is no floor, and an empty audience list
/// demands nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelRequirements {
    pub trust_floor: Option<Trust>,
    pub audience: Vec<AudienceRequirement>,
}

impl LabelRequirements {
    pub fn is_empty(&self) -> bool {
        self.trust_floor.is_none() && self.audience.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Requires {
    pub label: LabelRequirements,
    pub history: Vec<HistoryRequirement>,
    /// Marks the call must carry; an empty list demands none.
    pub attention: Vec<MarkName>,
}

impl Requires {
    /// These requirements under the chain `crossing` arrives at: the trust floor crosses as a
    /// requirement, and nothing else names a rank.
    fn cross(&mut self, crossing: &crate::label::TrustCrossing) {
        let Requires {
            label: LabelRequirements {
                trust_floor,
                audience: _,
            },
            history: _,
            attention: _,
        } = self;
        if let Some(floor) = trust_floor {
            *floor = crossing.floor(*floor);
        }
    }

    /// The trust floor, when the policy stated one.
    pub fn trust_floor(&self) -> Option<Trust> {
        self.label.trust_floor
    }

    pub fn audience_requirements(&self) -> &[AudienceRequirement] {
        &self.label.audience
    }

    pub fn attention_marks(&self) -> &[MarkName] {
        &self.attention
    }
}

/// One complete tool annotation: the call's operational identity — name, routing tags, what it
/// does, its compiled input schema — and the three algebraic slots. Every call the engine
/// releases is checked against exactly one of these, whether policy declared it statically or a
/// registered Annotator produced it for the exact call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolAnnotation {
    pub name: ToolName,
    pub tags: Vec<TagName>,
    /// What this tool does, in the policy's words. Part of policy identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The compiled, normalized `APPA Tool Parameters v1` schema — part of policy identity.
    /// Omitted `parameters` normalizes to the permissive open object.
    #[serde(default = "crate::params::ToolParameters::open")]
    pub parameters: crate::params::ToolParameters,
    /// The output contribution. An omitted `delta` is [`Delta::NONE`]: the call is annotated,
    /// so its unwritten dimensions restrict nothing.
    #[serde(default)]
    pub delta: Delta,
    /// The content the call itself sends out beyond the agent's arguments — a tool that reads
    /// a file server-side and mails it. Requirements check it; it never narrows the
    /// trajectory. An omitted `forwards` is [`Delta::NONE`]: the call sends its arguments only.
    #[serde(default)]
    pub forwards: Delta,
    pub emits: EffectSet,
    pub requires: Requires,
}

impl ToolAnnotation {
    /// The output shape this annotation gives a raw result: exactly what the annotation
    /// describes, with omitted dimensions at the fold identity.
    pub fn output_label(&self) -> Label {
        self.delta.output_label()
    }

    /// This annotation read for one call: a delta placeholder becomes the collection the
    /// call's arguments spell, so every label read from it downstream is static. `None` when
    /// the delta reads no placeholder — the annotation is already bound. A `contains`
    /// placeholder stays: it is a requirement, resolved against the call where the check reads
    /// recipients, as an argument placeholder is.
    pub(crate) fn bound_to(
        &self,
        arguments: &serde_json::Value,
    ) -> Result<Option<ToolAnnotation>, UnfilledPlaceholder> {
        let Some(DeltaAudience::Selector(placeholder)) = &self.delta.audience else {
            return Ok(None);
        };
        let groups = placeholder.instantiate(arguments)?;
        let mut bound = self.clone();
        bound.delta.audience = Some(DeltaAudience::Static(DeclaredAudience::Union(
            Clause::new([], groups, []).expect("a group clause names no reader"),
        )));
        Ok(Some(bound))
    }

    /// Every audience-source provider this annotation names: by a `@provider:selector` mention
    /// in its delta, `forwards` or requirements, or by a selector placeholder.
    pub fn referenced_providers(&self) -> std::collections::BTreeSet<String> {
        let mentioned = self
            .delta
            .symbolic_atoms()
            .chain(self.forwards.symbolic_atoms())
            .chain(self.requires.audience_requirements().iter().flat_map(|requirement| {
                let declared = match requirement {
                    AudienceRequirement::Includes(RecipientSpec::Static(declared)) => Some(declared),
                    AudienceRequirement::Includes(RecipientSpec::Placeholder(_) | RecipientSpec::Selector(_)) => None,
                };
                declared.into_iter().flat_map(DeclaredAudience::symbolic_atoms)
            }))
            .filter_map(|atom| match atom {
                SymbolicAtom::Group(GroupRef::Source { provider, .. }) => Some(provider),
                SymbolicAtom::Group(GroupRef::Named(_)) | SymbolicAtom::Chain(_) | SymbolicAtom::Reader(_) => None,
            });
        mentioned
            .chain(
                self.selector_placeholders()
                    .map(|placeholder| placeholder.provider().to_string()),
            )
            .collect()
    }

    /// Every selector placeholder this annotation reads: its delta's and its `contains`'.
    pub fn selector_placeholders(&self) -> impl Iterator<Item = &SelectorPlaceholder> {
        self.delta
            .selector_placeholder()
            .into_iter()
            .chain(
                self.requires
                    .audience_requirements()
                    .iter()
                    .filter_map(|requirement| match requirement {
                        AudienceRequirement::Includes(RecipientSpec::Selector(placeholder)) => Some(placeholder),
                        AudienceRequirement::Includes(RecipientSpec::Static(_) | RecipientSpec::Placeholder(_)) => None,
                    }),
            )
    }
}

/// One named input's contribution to an Annotator's `delta`: an opaque label (`of`) paired
/// with the [`Delta`] that input carries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabeledPart {
    pub of: String,
    #[serde(default)]
    pub delta: Delta,
}

impl LabeledPart {
    pub const MAX_OF_BYTES: usize = 1024;
}

/// Why a list of [`LabeledPart`]s does not form a valid [`ProducedDelta::Parts`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PartsDeltaError {
    #[error("a labeled part's `of` cannot be empty")]
    EmptyName,
    #[error("a labeled part's `of` is at most {} bytes", LabeledPart::MAX_OF_BYTES)]
    NameTooLong,
    #[error("a labeled part's delta names a selector placeholder")]
    Placeholder,
    #[error("the parts' audiences intersect to more than one clause, which a single delta cannot carry")]
    UnrepresentableIntersection,
}

/// Meet static declared audiences into at most one [`DeclaredAudience`]. Public audiences are
/// the identity; a non-empty set of union clauses canonicalizes via [`Audience::of_clauses`]
/// and succeeds only when it collapses to a single clause.
pub fn meet_declared_audiences<'a>(
    audiences: impl IntoIterator<Item = &'a DeclaredAudience>,
) -> Result<Option<DeclaredAudience>, PartsDeltaError> {
    let mut saw_public = false;
    let mut clauses = Vec::new();
    for audience in audiences {
        match audience {
            DeclaredAudience::Public => saw_public = true,
            DeclaredAudience::Union(clause) => clauses.push(clause.clone()),
        }
    }
    if clauses.is_empty() {
        return Ok(saw_public.then_some(DeclaredAudience::Public));
    }
    let met = Audience::of_clauses(clauses);
    let mut iter = met.clauses();
    let first = iter
        .next()
        .expect("non-empty clauses canonicalize to at least one clause")
        .clone();
    if iter.next().is_some() {
        return Err(PartsDeltaError::UnrepresentableIntersection);
    }
    Ok(Some(DeclaredAudience::Union(first)))
}

fn meet_parts(parts: &[LabeledPart]) -> Result<Delta, PartsDeltaError> {
    let mut trust: Option<Trust> = None;
    let mut static_audiences = Vec::new();
    for part in parts {
        if part.of.is_empty() {
            return Err(PartsDeltaError::EmptyName);
        }
        if part.of.len() > LabeledPart::MAX_OF_BYTES {
            return Err(PartsDeltaError::NameTooLong);
        }
        trust = [trust, part.delta.trust].into_iter().flatten().min();
        match part.delta.audience.as_ref() {
            None => {}
            Some(DeltaAudience::Static(declared)) => static_audiences.push(declared),
            Some(DeltaAudience::Selector(_)) => return Err(PartsDeltaError::Placeholder),
        }
    }
    let audience = meet_declared_audiences(static_audiences)?.map(DeltaAudience::Static);
    Ok(Delta { trust, audience })
}

/// Validated list of [`LabeledPart`]s guaranteed to meet to a single representable [`Delta`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LabeledParts(Vec<LabeledPart>);

impl LabeledParts {
    pub fn new(parts: Vec<LabeledPart>) -> Result<Self, PartsDeltaError> {
        let _ = meet_parts(&parts)?;
        Ok(LabeledParts(parts))
    }

    pub fn as_slice(&self) -> &[LabeledPart] {
        &self.0
    }

    pub fn iter(&self) -> std::slice::Iter<'_, LabeledPart> {
        self.0.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The call's [`Delta`]: the meet of every part. Derived on demand, never stored.
    pub fn meet(&self) -> Delta {
        meet_parts(&self.0).expect("LabeledParts is validated at construction")
    }

    pub(crate) fn cross(&mut self, crossing: &crate::label::TrustCrossing) {
        // Crossing rewrites trust ranks only; the validated audience invariant still holds.
        for part in &mut self.0 {
            part.delta.cross(crossing);
        }
    }
}

/// How an Annotator stated a call's `delta`: one whole [`Delta`], or a validated list of
/// named [`LabeledPart`]s whose meet is the call's [`Delta`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProducedDelta {
    Whole(Delta),
    Parts(LabeledParts),
}

impl Default for ProducedDelta {
    fn default() -> Self {
        ProducedDelta::Whole(Delta::NONE)
    }
}

impl From<Delta> for ProducedDelta {
    fn from(delta: Delta) -> Self {
        ProducedDelta::Whole(delta)
    }
}

impl ProducedDelta {
    pub fn whole(delta: Delta) -> Self {
        ProducedDelta::Whole(delta)
    }

    pub fn parts(parts: Vec<LabeledPart>) -> Result<Self, PartsDeltaError> {
        LabeledParts::new(parts).map(ProducedDelta::Parts)
    }

    /// The effective [`Delta`] enforced for the call: either the whole delta, or the meet of
    /// every part. Derived on demand so the parts and the enforced delta cannot disagree.
    pub fn delta(&self) -> Delta {
        match self {
            ProducedDelta::Whole(delta) => delta.clone(),
            ProducedDelta::Parts(parts) => parts.meet(),
        }
    }

    /// The named parts when the Annotator gave a breakdown, or empty for a whole delta.
    pub fn parts_slice(&self) -> &[LabeledPart] {
        match self {
            ProducedDelta::Whole(_) => &[],
            ProducedDelta::Parts(parts) => parts.as_slice(),
        }
    }

    /// Every [`Delta`] the Annotator stated: the one whole delta, or each part's delta.
    /// Mandate validation checks every entry so an out-of-mandate part is refused even when
    /// another part dominates the meet.
    pub fn deltas(&self) -> ProducedDeltas<'_> {
        match self {
            ProducedDelta::Whole(delta) => ProducedDeltas::Whole(std::iter::once(delta)),
            ProducedDelta::Parts(parts) => ProducedDeltas::Parts(parts.iter()),
        }
    }

    pub(crate) fn cross(&mut self, crossing: &crate::label::TrustCrossing) {
        match self {
            ProducedDelta::Whole(delta) => delta.cross(crossing),
            ProducedDelta::Parts(parts) => parts.cross(crossing),
        }
    }
}

pub enum ProducedDeltas<'a> {
    Whole(std::iter::Once<&'a Delta>),
    Parts(std::slice::Iter<'a, LabeledPart>),
}

impl<'a> Iterator for ProducedDeltas<'a> {
    type Item = &'a Delta;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            ProducedDeltas::Whole(iter) => iter.next(),
            ProducedDeltas::Parts(iter) => iter.next().map(|part| &part.delta),
        }
    }
}

/// The semantic fields an Annotator produces for one call: the annotation minus the
/// operational metadata, which is the declaration's to state and is never repeated in an
/// answer or a record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProducedAnnotation {
    /// An omitted `delta` is [`ProducedDelta::Whole(Delta::NONE)`]: the call is annotated, so
    /// its unwritten dimensions restrict nothing. When given as [`ProducedDelta::Parts`], the
    /// enforced [`Delta`] is derived as the meet of the parts.
    pub delta: ProducedDelta,
    /// An omitted `forwards` is [`Delta::NONE`]: the call sends only its arguments.
    pub forwards: Delta,
    pub emits: EffectSet,
    pub requires: Requires,
    /// What the Annotator judged, in its own opaque words: the version of the object it read a
    /// label from, for instance. Pinned and hashed with the rest of the answer, so the same
    /// call judged over two versions of an object is two proposal batches; and carried to the
    /// recorder with the call's records, so the recorder can tell which version a release is
    /// for. The engine never reads it.
    pub evidence: Option<AnnotationEvidence>,
}

impl ProducedAnnotation {
    /// The call's effective [`Delta`], derived from [`Self::delta`].
    pub fn delta(&self) -> Delta {
        self.delta.delta()
    }

    /// The named input parts of [`Self::delta`], when the Annotator answered with parts.
    pub fn delta_parts(&self) -> &[LabeledPart] {
        self.delta.parts_slice()
    }
}

impl Serialize for ProducedAnnotation {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // On the wire, always emit the derived `delta` so older binaries rolling back read the
        // exact enforced meet; emit `delta_parts` only for the `Parts` variant so existing
        // `Whole` pins and policy identity digests keep their exact JSON shape.
        #[derive(Serialize)]
        struct Wire<'a> {
            delta: Delta,
            #[serde(skip_serializing_if = "Option::is_none")]
            delta_parts: Option<&'a [LabeledPart]>,
            #[serde(skip_serializing_if = "Delta::is_none")]
            forwards: &'a Delta,
            emits: &'a EffectSet,
            requires: &'a Requires,
            #[serde(skip_serializing_if = "Option::is_none")]
            evidence: Option<&'a AnnotationEvidence>,
        }
        let delta_parts = match &self.delta {
            ProducedDelta::Whole(_) => None,
            ProducedDelta::Parts(parts) => Some(parts.as_slice()),
        };
        Wire {
            delta: self.delta.delta(),
            delta_parts,
            forwards: &self.forwards,
            emits: &self.emits,
            requires: &self.requires,
            evidence: self.evidence.as_ref(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ProducedAnnotation {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Wire {
            #[serde(default)]
            delta: Option<Delta>,
            #[serde(default)]
            delta_parts: Option<Vec<LabeledPart>>,
            #[serde(default)]
            forwards: Delta,
            emits: EffectSet,
            requires: Requires,
            #[serde(default)]
            evidence: Option<AnnotationEvidence>,
        }
        let wire = Wire::deserialize(deserializer)?;
        let delta = match wire.delta_parts {
            None => ProducedDelta::Whole(wire.delta.unwrap_or_default()),
            Some(raw_parts) => {
                let parts = LabeledParts::new(raw_parts).map_err(serde::de::Error::custom)?;
                if let Some(written) = wire.delta
                    && written != parts.meet()
                {
                    return Err(serde::de::Error::custom(
                        "pinned delta disagrees with the meet of delta_parts",
                    ));
                }
                ProducedDelta::Parts(parts)
            }
        };
        Ok(ProducedAnnotation {
            delta,
            forwards: wire.forwards,
            emits: wire.emits,
            requires: wire.requires,
            evidence: wire.evidence,
        })
    }
}

/// An Annotator's opaque evidence: at most [`AnnotationEvidence::MAX_BYTES`] bytes of text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AnnotationEvidence(String);

/// Evidence longer than [`AnnotationEvidence::MAX_BYTES`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("annotation evidence is at most {} bytes", AnnotationEvidence::MAX_BYTES)]
pub struct EvidenceTooLong;

impl AnnotationEvidence {
    pub const MAX_BYTES: usize = 1024;

    pub fn new(text: impl Into<String>) -> Result<AnnotationEvidence, EvidenceTooLong> {
        let text = text.into();
        match text.len() <= Self::MAX_BYTES {
            true => Ok(AnnotationEvidence(text)),
            false => Err(EvidenceTooLong),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for AnnotationEvidence {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        AnnotationEvidence::new(String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

/// A call's pinned annotation for an Annotator-routed tool: either an Annotator's produced
/// answer (naming the Annotator that judged it) or the route's declared `on_no_answer`
/// fallback (naming no Annotator, since none answered). Both bind the exact call by canonical
/// digest, so a rewrite is annotated afresh and replay never consults again. The declaration's
/// operational metadata is not here: replay reads it from the registry, fixed byte-for-byte by
/// the opening's policy identity.
/// The parts live behind one box: a pin rides proposals, evidence, and dispatch records,
/// and the parts inline would bloat every enum that carries them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct PinnedAnnotation(Box<PinnedParts>);

/// Logs written before the `NoAnswerFallback` arm stored an Annotator's pin untagged. Stored
/// logs stay readable, so that spelling still reads as [`PinnedParts::Annotator`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UntaggedAnnotatorPin {
    annotator: AnnotatorName,
    call: crate::value::CanonicalDigest,
    produced: ProducedAnnotation,
    #[serde(default)]
    context: AnnotationContext,
}

impl<'de> Deserialize<'de> for PinnedAnnotation {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let stored = serde_json::Value::deserialize(deserializer)?;
        let parts = match stored.get("annotator") {
            Some(_) => serde_json::from_value::<UntaggedAnnotatorPin>(stored).map(|pin| PinnedParts::Annotator {
                annotator: pin.annotator,
                call: pin.call,
                produced: pin.produced,
                context: pin.context,
            }),
            None => serde_json::from_value::<PinnedParts>(stored),
        };
        parts
            .map(|parts| PinnedAnnotation(Box::new(parts)))
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum PinnedParts {
    Annotator {
        annotator: AnnotatorName,
        call: crate::value::CanonicalDigest,
        produced: ProducedAnnotation,
        #[serde(default, skip_serializing_if = "AnnotationContext::is_empty")]
        context: AnnotationContext,
    },
    NoAnswerFallback {
        call: crate::value::CanonicalDigest,
        produced: ProducedAnnotation,
        #[serde(default, skip_serializing_if = "AnnotationContext::is_empty")]
        context: AnnotationContext,
    },
}

/// What the deployment's context providers answered about a call before its Annotator judged
/// it, by provider. A provider that answered that the call is not its concern is absent.
/// Recorded with the pin so a decision keeps the facts it was made from; the engine never
/// reads the answers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AnnotationContext(BTreeMap<ContextProviderName, ContextEntry>);

/// One provider's part of an Annotator's context: its answer, or why there is none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContextEntry {
    Answer(serde_json::Value),
    Error(String),
}

impl AnnotationContext {
    pub fn new(entries: BTreeMap<ContextProviderName, ContextEntry>) -> Self {
        AnnotationContext(entries)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn entries(&self) -> &BTreeMap<ContextProviderName, ContextEntry> {
        &self.0
    }
}

impl PinnedAnnotation {
    pub fn new(annotator: AnnotatorName, call: crate::value::CanonicalDigest, produced: ProducedAnnotation) -> Self {
        PinnedAnnotation(Box::new(PinnedParts::Annotator {
            annotator,
            call,
            produced,
            context: AnnotationContext::default(),
        }))
    }

    /// A static `on_no_answer` fallback pinned to the exact call whose Annotator gave no
    /// usable answer. Carries no Annotator name because none produced it.
    pub fn no_answer_fallback(call: crate::value::CanonicalDigest, produced: ProducedAnnotation) -> Self {
        PinnedAnnotation(Box::new(PinnedParts::NoAnswerFallback {
            call,
            produced,
            context: AnnotationContext::default(),
        }))
    }

    /// The same answer under the chain `crossing` arrives at. The pin still binds its call:
    /// a call's digest covers its callee and arguments alone.
    pub(crate) fn cross(&mut self, crossing: &crate::label::TrustCrossing) {
        let (PinnedParts::Annotator {
            annotator: _,
            call: _,
            produced,
            context: _,
        }
        | PinnedParts::NoAnswerFallback {
            call: _,
            produced,
            context: _,
        }) = &mut *self.0;
        let ProducedAnnotation {
            delta,
            forwards,
            emits: _,
            requires,
            evidence: _,
        } = produced;
        delta.cross(crossing);
        forwards.cross(crossing);
        requires.cross(crossing);
    }

    /// The same pin, recording the context its Annotator was given.
    pub fn with_context(mut self, context: AnnotationContext) -> Self {
        match &mut *self.0 {
            PinnedParts::Annotator { context: slot, .. } | PinnedParts::NoAnswerFallback { context: slot, .. } => {
                *slot = context;
            }
        }
        self
    }

    /// What the context providers answered about the call before the Annotator was asked.
    pub fn context(&self) -> &AnnotationContext {
        match &*self.0 {
            PinnedParts::Annotator { context, .. } | PinnedParts::NoAnswerFallback { context, .. } => context,
        }
    }

    /// The Annotator that produced this pin, or `None` when this pin is a route's static
    /// `on_no_answer` fallback.
    pub fn annotator(&self) -> Option<&AnnotatorName> {
        match &*self.0 {
            PinnedParts::Annotator { annotator, .. } => Some(annotator),
            PinnedParts::NoAnswerFallback { .. } => None,
        }
    }

    /// The canonical digest of the exact rendered call this pin binds.
    pub fn call(&self) -> &crate::value::CanonicalDigest {
        match &*self.0 {
            PinnedParts::Annotator { call, .. } | PinnedParts::NoAnswerFallback { call, .. } => call,
        }
    }

    pub fn produced(&self) -> &ProducedAnnotation {
        match &*self.0 {
            PinnedParts::Annotator { produced, .. } | PinnedParts::NoAnswerFallback { produced, .. } => produced,
        }
    }

    /// The one complete annotation this pin gives the call under its declaration: the
    /// declaration's operational metadata, the proposed name, and the produced semantic
    /// fields, narrowed by the label floor the declaration writes beside its Annotator — the
    /// higher trust floor, every audience requirement of both, and the lower delta trust.
    /// Derived on demand — never stored — so a record cannot disagree with its own registry.
    pub(crate) fn tool_annotation(&self, declaration: &ToolDeclaration, called: &ToolName) -> ToolAnnotation {
        let produced = self.produced();
        let mut delta = produced.delta();
        let mut requires = produced.requires.clone();
        if let ToolDeclaration::Annotated {
            requires: floor,
            delta_trust,
            ..
        } = declaration
        {
            delta.trust = [delta.trust, *delta_trust].into_iter().flatten().min();
            requires.label.trust_floor = [requires.label.trust_floor, floor.trust_floor]
                .into_iter()
                .flatten()
                .max();
            requires.label.audience.extend(floor.audience.iter().cloned());
        }
        ToolAnnotation {
            name: called.clone(),
            tags: declaration.tags().to_vec(),
            description: declaration.description().map(str::to_string),
            parameters: declaration.parameters().clone(),
            delta,
            forwards: produced.forwards.clone(),
            emits: produced.emits.clone(),
            requires,
        }
    }
}

/// The registry's entry for one tool declaration: how calls selected by it are annotated.
/// `Declared` carries the complete static annotation — the declaration *is* the annotation.
/// `Annotated` carries the operational metadata and names the Annotator that produces the
/// semantic fields per call, and may write a label floor beside it that every answer is
/// narrowed by: a policy author's floor holds whatever the Annotator answers.
// The registry holds each declaration once and hands out references, so the size gap costs nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolDeclaration {
    Declared(ToolAnnotation),
    Annotated {
        name: ToolName,
        tags: Vec<TagName>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default = "crate::params::ToolParameters::open")]
        parameters: crate::params::ToolParameters,
        annotator: AnnotatorName,
        /// What every call it selects requires, beside what the Annotator answers.
        #[serde(default, skip_serializing_if = "LabelRequirements::is_empty")]
        requires: LabelRequirements,
        /// The highest trust its result carries, whatever the Annotator answers.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delta_trust: Option<Trust>,
        /// Static semantics used when the routed Annotator produces no usable answer.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on_no_answer: Option<ProducedAnnotation>,
    },
}

impl ToolDeclaration {
    pub fn name(&self) -> &ToolName {
        match self {
            ToolDeclaration::Declared(annotation) => &annotation.name,
            ToolDeclaration::Annotated { name, .. } => name,
        }
    }

    pub(crate) fn set_name(&mut self, renamed: ToolName) {
        match self {
            ToolDeclaration::Declared(annotation) => annotation.name = renamed,
            ToolDeclaration::Annotated { name, .. } => *name = renamed,
        }
    }

    pub fn tags(&self) -> &[TagName] {
        match self {
            ToolDeclaration::Declared(annotation) => &annotation.tags,
            ToolDeclaration::Annotated { tags, .. } => tags,
        }
    }

    pub fn description(&self) -> Option<&str> {
        match self {
            ToolDeclaration::Declared(annotation) => annotation.description.as_deref(),
            ToolDeclaration::Annotated { description, .. } => description.as_deref(),
        }
    }

    pub fn parameters(&self) -> &crate::params::ToolParameters {
        match self {
            ToolDeclaration::Declared(annotation) => &annotation.parameters,
            ToolDeclaration::Annotated { parameters, .. } => parameters,
        }
    }

    /// The Annotator this declaration routes annotation through, when it is not static.
    pub fn annotator(&self) -> Option<&AnnotatorName> {
        match self {
            ToolDeclaration::Declared(_) => None,
            ToolDeclaration::Annotated { annotator, .. } => Some(annotator),
        }
    }

    /// The static fallback annotation used when the routed Annotator gives no answer.
    pub fn on_no_answer(&self) -> Option<&ProducedAnnotation> {
        match self {
            ToolDeclaration::Annotated { on_no_answer, .. } => on_no_answer.as_ref(),
            ToolDeclaration::Declared(_) => None,
        }
    }

    /// The static annotation, when the declaration is one.
    pub fn declared(&self) -> Option<&ToolAnnotation> {
        match self {
            ToolDeclaration::Declared(annotation) => Some(annotation),
            ToolDeclaration::Annotated { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn annotation(name: &str) -> ToolAnnotation {
        ToolAnnotation {
            name: ToolName::new(name),
            tags: vec![],
            description: Some("A test tool.".to_string()),
            parameters: crate::params::ToolParameters::open(),
            delta: Delta::NONE,
            forwards: Delta::NONE,
            emits: EffectSet::default(),
            requires: Requires::default(),
        }
    }

    #[test]
    fn a_declaration_dispatches_between_its_static_and_annotated_forms() {
        let declared = ToolDeclaration::Declared(annotation("Read"));
        assert!(declared.annotator().is_none());
        assert_eq!(declared.declared().map(|a| a.name.as_str()), Some("Read"));

        let annotated = ToolDeclaration::Annotated {
            name: ToolName::new("Bash"),
            tags: vec![],
            description: None,
            parameters: crate::params::ToolParameters::open(),
            annotator: AnnotatorName::new("bash-classifier"),
            requires: Default::default(),
            delta_trust: None,
            on_no_answer: None,
        };
        assert_eq!(annotated.annotator().map(|name| name.as_str()), Some("bash-classifier"));
        assert!(annotated.declared().is_none());
        assert_eq!(annotated.name().as_str(), "Bash");
    }

    /// A placeholder is spelled as the policy writes it, so the identity document and the log
    /// carry it as that one string, distinct from every static audience.
    #[test]
    fn a_delta_placeholder_serializes_as_its_spelling() {
        let placeholder = SelectorPlaceholder::parse("slack:channel/$channel_id").expect("a placeholder spelling");
        let delta = Delta {
            trust: None,
            audience: Some(DeltaAudience::Selector(placeholder.clone())),
        };
        let rendered = serde_json::to_value(&delta).expect("a delta serializes");
        assert_eq!(rendered["audience"], serde_json::json!("@slack:channel/$channel_id"));
        assert_eq!(
            serde_json::from_value::<Delta>(rendered).expect("the spelling reads back"),
            delta
        );
        let public = Delta {
            trust: None,
            audience: Some(DeltaAudience::Static(DeclaredAudience::Public)),
        };
        let rendered = serde_json::to_value(&public).expect("a delta serializes");
        assert_eq!(
            serde_json::from_value::<Delta>(rendered).expect("a static audience reads back"),
            public
        );
        assert!(serde_json::from_value::<Delta>(serde_json::json!({ "audience": "@slack:user-group/eng" })).is_err());
    }

    #[test]
    fn a_respelled_placeholder_names_the_same_collections_from_renamed_arguments() {
        let placeholder = SelectorPlaceholder::parse("slack:$kind/$id").expect("a placeholder spelling");
        let renames = BTreeMap::from([
            ("kind".to_string(), "type".to_string()),
            ("id".to_string(), "channel".to_string()),
        ]);
        let respelled = placeholder.respelled(&renames).expect("every argument is mapped");
        assert_eq!(respelled.to_string(), "@slack:$type/$channel");
        assert_eq!(
            respelled.instantiate(&serde_json::json!({ "type": "channel", "channel": "C1" })),
            placeholder.instantiate(&serde_json::json!({ "kind": "channel", "id": "C1" }))
        );
        assert_eq!(
            placeholder.respelled(&BTreeMap::from([("kind".to_string(), "type".to_string())])),
            Err(crate::registry::RespellError::Unmapped("id".to_string()))
        );
        let reshaping = BTreeMap::from([
            ("kind".to_string(), "x/y".to_string()),
            ("id".to_string(), "id".to_string()),
        ]);
        assert_eq!(
            placeholder.respelled(&reshaping),
            Err(crate::registry::RespellError::Unspellable("x/y".to_string()))
        );
    }

    /// Every instantiation is a mention the policy could have written and the log can carry:
    /// one non-empty segment per argument value, never a `/` or a placeholder mark. An array
    /// names one collection per element, and every element must be such a segment.
    #[test]
    fn a_placeholder_instantiates_only_into_writable_mentions() {
        let group = |selector: &str| GroupRef::Source {
            provider: "slack".to_string(),
            selector: selector.to_string(),
        };
        let placeholder = SelectorPlaceholder::parse("slack:channel/$channel").expect("a placeholder spelling");
        assert_eq!(
            placeholder.instantiate(&serde_json::json!({ "channel": "C1" })),
            Ok(BTreeSet::from([group("channel/C1")]))
        );
        assert_eq!(
            placeholder.instantiate(&serde_json::json!({ "channel": ["C1", "C2", "C1"] })),
            Ok(BTreeSet::from([group("channel/C1"), group("channel/C2")]))
        );
        let nested = SelectorPlaceholder::parse("slack:$kind/$id").expect("a placeholder spelling");
        assert_eq!(
            nested.instantiate(&serde_json::json!({ "kind": ["channel", "user-group"], "id": "X" })),
            Ok(BTreeSet::from([group("channel/X"), group("user-group/X")]))
        );
        assert!(
            nested
                .instantiate(&serde_json::json!({ "kind": ["channel", "user-group"], "id": ["X", "Y"] }))
                .is_err(),
            "a second array would name pairs the call never listed"
        );
        let most: Vec<String> = (0..MAX_INSTANTIATED_GROUPS).map(|i| format!("C{i}")).collect();
        assert_eq!(
            placeholder
                .instantiate(&serde_json::json!({ "channel": most }))
                .map(|groups| groups.len()),
            Ok(MAX_INSTANTIATED_GROUPS)
        );
        let too_many: Vec<String> = (0..=MAX_INSTANTIATED_GROUPS).map(|i| format!("C{i}")).collect();
        assert!(
            placeholder
                .instantiate(&serde_json::json!({ "channel": too_many }))
                .is_err()
        );
        assert!(
            nested
                .instantiate(&serde_json::json!({ "kind": ["channel"], "id": ["X"] }))
                .is_err(),
            "a second array is refused whatever its length"
        );
        for value in [
            serde_json::json!(""),
            serde_json::json!("a/b"),
            serde_json::json!("$x"),
            serde_json::json!(7),
            serde_json::json!([]),
            serde_json::json!(["C1", ""]),
            serde_json::json!(["C1", "a/b"]),
            serde_json::json!([["C1"]]),
        ] {
            assert!(
                placeholder
                    .instantiate(&serde_json::json!({ "channel": value }))
                    .is_err(),
                "{value} fills no segment"
            );
        }
        assert!(placeholder.instantiate(&serde_json::json!({})).is_err());
    }

    #[test]
    fn a_pin_materializes_the_declarations_metadata_and_its_own_semantics() {
        let declaration = ToolDeclaration::Annotated {
            name: ToolName::new("*"),
            tags: vec![TagName::new("shell")],
            description: Some("Runs one shell command.".to_string()),
            parameters: crate::params::ToolParameters::open(),
            annotator: AnnotatorName::new("bash-classifier"),
            requires: Default::default(),
            delta_trust: None,
            on_no_answer: None,
        };
        let produced = ProducedAnnotation {
            evidence: None,
            delta: Delta {
                trust: Some(Trust::new(1)),
                audience: None,
            }
            .into(),
            forwards: Delta {
                trust: Some(Trust::new(0)),
                audience: Some(DeltaAudience::Static(DeclaredAudience::restricted([
                    crate::label::ReaderId::new("a"),
                ]))),
            },
            emits: EffectSet::default(),
            requires: Requires::default(),
        };
        let digest = crate::value::CanonicalDigest::of_call(
            &ToolName::new("Bash"),
            &crate::params::test_arguments(&serde_json::json!({ "command": "ls" })),
        );
        let pinned = PinnedAnnotation::new(AnnotatorName::new("bash-classifier"), digest, produced.clone());
        let materialized = pinned.tool_annotation(&declaration, &ToolName::new("Bash"));
        assert_eq!(
            materialized.name.as_str(),
            "Bash",
            "the name is the call's, not the pattern"
        );
        assert_eq!(materialized.tags, declaration.tags());
        assert_eq!(materialized.description.as_deref(), declaration.description());
        assert_eq!(materialized.delta, produced.delta());
        assert_eq!(materialized.forwards, produced.forwards);
        assert_eq!(materialized.emits, produced.emits);
        assert_eq!(materialized.requires, produced.requires);
    }

    #[test]
    fn a_label_floor_beside_an_annotator_narrows_every_answer_and_loosens_none() {
        let readers = |name: &str| {
            AudienceRequirement::Includes(RecipientSpec::Static(DeclaredAudience::restricted([
                crate::label::ReaderId::new(name),
            ])))
        };
        let declaration = ToolDeclaration::Annotated {
            name: ToolName::new("Bash(network_hosts:*)"),
            tags: Vec::new(),
            description: None,
            parameters: crate::params::ToolParameters::open(),
            annotator: AnnotatorName::new("file-tracker"),
            requires: LabelRequirements {
                trust_floor: Some(Trust::new(2)),
                audience: vec![readers("policy")],
            },
            delta_trust: Some(Trust::new(1)),
            on_no_answer: None,
        };
        let answer = |delta: u8, floor: u8| ProducedAnnotation {
            evidence: None,
            delta: Delta {
                trust: Some(Trust::new(delta)),
                audience: None,
            }
            .into(),
            forwards: Delta::default(),
            emits: EffectSet::default(),
            requires: Requires {
                label: LabelRequirements {
                    trust_floor: Some(Trust::new(floor)),
                    audience: vec![readers("annotator")],
                },
                ..Requires::default()
            },
        };
        let digest = crate::value::CanonicalDigest::of_call(
            &ToolName::new("Bash"),
            &crate::params::test_arguments(&serde_json::json!({ "command": "ls" })),
        );
        let materialize = |produced| {
            PinnedAnnotation::new(AnnotatorName::new("file-tracker"), digest, produced)
                .tool_annotation(&declaration, &ToolName::new("Bash"))
        };

        // A looser answer is narrowed to the floor.
        let loose = materialize(answer(3, 0));
        assert_eq!(loose.delta.trust, Some(Trust::new(1)));
        assert_eq!(loose.requires.label.trust_floor, Some(Trust::new(2)));
        assert_eq!(
            loose.requires.label.audience,
            vec![readers("annotator"), readers("policy")]
        );

        // A stricter answer keeps its own bounds.
        let strict = materialize(answer(0, 3));
        assert_eq!(strict.delta.trust, Some(Trust::new(0)));
        assert_eq!(strict.requires.label.trust_floor, Some(Trust::new(3)));
    }

    #[test]
    fn a_pinned_annotation_round_trips_and_binds_its_call() {
        let digest = crate::value::CanonicalDigest::of_call(
            &ToolName::new("Bash"),
            &crate::params::test_arguments(&serde_json::json!({ "command": "ls" })),
        );
        let pinned = PinnedAnnotation::new(
            AnnotatorName::new("bash-classifier"),
            digest,
            ProducedAnnotation {
                evidence: None,
                delta: Delta {
                    trust: Some(Trust::new(1)),
                    audience: Some(DeltaAudience::Static(DeclaredAudience::Public)),
                }
                .into(),
                forwards: Delta {
                    trust: None,
                    audience: Some(DeltaAudience::Static(DeclaredAudience::restricted([
                        crate::label::ReaderId::new("a"),
                    ]))),
                },
                emits: EffectSet::default(),
                requires: Requires::default(),
            },
        );
        let wire = serde_json::to_value(&pinned).expect("a pinned annotation serializes");
        assert_eq!(
            serde_json::from_value::<PinnedAnnotation>(wire).expect("a pinned annotation reads back"),
            pinned
        );
        assert_eq!(pinned.call(), &digest);
        assert_eq!(pinned.annotator().map(AnnotatorName::as_str), Some("bash-classifier"));

        let fallback = PinnedAnnotation::no_answer_fallback(digest, pinned.produced().clone());
        let fallback_wire = serde_json::to_value(&fallback).expect("a fallback pin serializes");
        assert!(
            fallback_wire.get("NoAnswerFallback").is_some(),
            "a fallback pin uses its own variant: {fallback_wire}"
        );
        assert!(
            fallback_wire["NoAnswerFallback"].get("annotator").is_none(),
            "a fallback pin names no annotator"
        );
        assert_eq!(
            serde_json::from_value::<PinnedAnnotation>(fallback_wire).expect("a fallback pin reads back"),
            fallback
        );
        assert_eq!(fallback.call(), &digest);
        assert!(fallback.annotator().is_none());
    }

    #[test]
    fn a_pin_records_its_context_and_a_pin_without_one_keeps_its_wire_shape() {
        let digest = crate::value::CanonicalDigest::of_call(
            &ToolName::new("Bash"),
            &crate::params::test_arguments(&serde_json::json!({ "command": "gh pr view 1" })),
        );
        let produced = ProducedAnnotation {
            evidence: None,
            delta: Delta::NONE.into(),
            forwards: Delta::NONE,
            emits: EffectSet::default(),
            requires: Requires::default(),
        };
        let bare = PinnedAnnotation::new(AnnotatorName::new("bash-classifier"), digest, produced);
        let bare_wire = serde_json::to_value(&bare).expect("a pinned annotation serializes");
        assert!(
            bare_wire["Annotator"].get("context").is_none(),
            "an empty context is not written"
        );
        assert!(
            bare_wire["Annotator"]["produced"].get("forwards").is_none(),
            "a pin forwarding nothing is not written a forwards"
        );

        let context = AnnotationContext::new(
            [
                (
                    ContextProviderName::new("github"),
                    ContextEntry::Answer(serde_json::json!({"repo": {"visibility": "public"}})),
                ),
                (
                    ContextProviderName::new("databricks"),
                    ContextEntry::Error("timeout".to_string()),
                ),
            ]
            .into(),
        );
        let pinned = bare.clone().with_context(context.clone());
        let wire = serde_json::to_value(&pinned).expect("a pinned annotation serializes");
        assert_eq!(
            wire["Annotator"]["context"],
            serde_json::json!({
                "databricks": {"error": "timeout"},
                "github": {"answer": {"repo": {"visibility": "public"}}},
            })
        );
        let read = serde_json::from_value::<PinnedAnnotation>(wire).expect("a pinned annotation reads back");
        assert_eq!(read.context(), &context);
        assert_ne!(read, bare, "the context the Annotator saw is part of the pin");
    }

    #[test]
    fn an_untagged_annotator_pin_from_an_earlier_log_reads_as_that_pin() {
        let digest = crate::value::CanonicalDigest::of_call(
            &ToolName::new("Bash"),
            &crate::params::test_arguments(&serde_json::json!({ "command": "gh pr view 1" })),
        );
        let produced = ProducedAnnotation {
            evidence: None,
            delta: Delta {
                trust: Some(Trust::new(1)),
                audience: None,
            }
            .into(),
            forwards: Delta::NONE,
            emits: EffectSet::default(),
            requires: Requires::default(),
        };
        let context = AnnotationContext::new(
            [(
                ContextProviderName::new("github"),
                ContextEntry::Answer(serde_json::json!({"repo": {"visibility": "public"}})),
            )]
            .into(),
        );
        let pinned = PinnedAnnotation::new(AnnotatorName::new("bash-classifier"), digest, produced.clone())
            .with_context(context);
        let bare = PinnedAnnotation::new(AnnotatorName::new("bash-classifier"), digest, produced);

        const CALL: &str = r#""call":"5591cbcc03c4f5977a40abc49c85b652d9009fdbbfe5d08adf91428b2611b0c0""#;
        const PRODUCED: &str = r#""produced":{"delta":{"audience":null,"trust":1},"emits":[],"requires":{"attention":[],"history":[],"label":{"audience":[],"trust_floor":null}}}"#;
        let stored = |extra: &str| format!(r#"{{"annotator":"bash-classifier",{CALL},{extra}{PRODUCED}}}"#);
        let read = |row: String| serde_json::from_str::<PinnedAnnotation>(&row);

        assert_eq!(
            read(stored(
                r#""context":{"github":{"answer":{"repo":{"visibility":"public"}}}},"#
            ))
            .expect("reads"),
            pinned
        );
        assert_eq!(read(stored("")).expect("reads"), bare);
        assert!(
            read(stored(r#""surprise":true,"#)).is_err(),
            "an untagged pin with a field no earlier log wrote is refused"
        );
    }

    #[test]
    fn produced_delta_parts_derives_its_meet_round_trips_and_rejects_mismatch() {
        let self_only = DeclaredAudience::parse_entries(&["self".to_string()]).unwrap();
        let internal = DeclaredAudience::parse_entries(&["internal".to_string()]).unwrap();
        let finance = DeclaredAudience::parse_entries(&["@finance".to_string()]).unwrap();

        let parts = ProducedDelta::parts(vec![
            LabeledPart {
                of: "/repo/app/".to_string(),
                delta: Delta {
                    trust: Some(Trust::new(1)),
                    audience: Some(DeltaAudience::Static(internal.clone())),
                },
            },
            LabeledPart {
                of: "/repo/.env".to_string(),
                delta: Delta {
                    trust: Some(Trust::new(0)),
                    audience: Some(DeltaAudience::Static(self_only.clone())),
                },
            },
            LabeledPart {
                of: "/repo/pyproject.toml".to_string(),
                delta: Delta::NONE,
            },
        ])
        .expect("self ⊆ internal meets to self");

        // Derived meet takes minimum trust and narrowest audience.
        assert_eq!(
            parts.delta(),
            Delta {
                trust: Some(Trust::new(0)),
                audience: Some(DeltaAudience::Static(self_only.clone())),
            }
        );

        // Wire emits both the derived `delta` (for older binaries rolling back) and `delta_parts`.
        let produced = ProducedAnnotation {
            delta: parts.clone(),
            forwards: Delta::NONE,
            emits: EffectSet::default(),
            requires: Requires::default(),
            evidence: None,
        };
        let mut wire = serde_json::to_value(&produced).expect("serializes");
        assert_eq!(wire["delta"], serde_json::to_value(parts.delta()).unwrap());
        assert_eq!(wire["delta_parts"].as_array().map(Vec::len), Some(3));
        assert_eq!(
            serde_json::from_value::<ProducedAnnotation>(wire.clone()).expect("round-trips"),
            produced
        );

        // Tampering with `delta` so it disagrees with `delta_parts` is refused on deserialize.
        wire["delta"] = serde_json::to_value(Delta::NONE).unwrap();
        assert!(serde_json::from_value::<ProducedAnnotation>(wire).is_err());

        // Whole variant omits `delta_parts` on the wire.
        let whole = ProducedAnnotation {
            delta: ProducedDelta::whole(Delta::NONE),
            forwards: Delta::NONE,
            emits: EffectSet::default(),
            requires: Requires::default(),
            evidence: None,
        };
        let whole_wire = serde_json::to_value(&whole).expect("serializes");
        assert!(whole_wire.get("delta_parts").is_none());
        assert_eq!(
            serde_json::from_value::<ProducedAnnotation>(whole_wire).expect("reads back"),
            whole
        );

        // Unrepresentable intersection (self ∩ @finance), empty name, overlong name, and placeholder fail.
        assert_eq!(
            ProducedDelta::parts(vec![
                LabeledPart {
                    of: "a".to_string(),
                    delta: Delta {
                        trust: None,
                        audience: Some(DeltaAudience::Static(self_only)),
                    },
                },
                LabeledPart {
                    of: "b".to_string(),
                    delta: Delta {
                        trust: None,
                        audience: Some(DeltaAudience::Static(finance)),
                    },
                },
            ]),
            Err(PartsDeltaError::UnrepresentableIntersection)
        );
        assert_eq!(
            ProducedDelta::parts(vec![LabeledPart {
                of: String::new(),
                delta: Delta::NONE,
            }]),
            Err(PartsDeltaError::EmptyName)
        );
        assert_eq!(
            ProducedDelta::parts(vec![LabeledPart {
                of: "x".repeat(LabeledPart::MAX_OF_BYTES + 1),
                delta: Delta::NONE,
            }]),
            Err(PartsDeltaError::NameTooLong)
        );
    }

    #[test]
    fn crossing_a_parts_pin_crosses_every_part() {
        let crossing =
            crate::label::TrustCrossing::between(["low", "high"], &["low", "mid", "high"]).expect("chains differ");
        let digest = crate::value::CanonicalDigest::of_call(
            &ToolName::new("Bash"),
            &crate::params::test_arguments(&serde_json::json!({ "command": "ls" })),
        );
        let mut pinned = PinnedAnnotation::new(
            AnnotatorName::new("file-tracker"),
            digest,
            ProducedAnnotation {
                delta: ProducedDelta::parts(vec![
                    LabeledPart {
                        of: "a".to_string(),
                        delta: Delta {
                            trust: Some(Trust::new(1)),
                            audience: None,
                        },
                    },
                    LabeledPart {
                        of: "b".to_string(),
                        delta: Delta {
                            trust: Some(Trust::new(0)),
                            audience: None,
                        },
                    },
                ])
                .expect("valid parts"),
                forwards: Delta::NONE,
                emits: EffectSet::default(),
                requires: Requires::default(),
                evidence: None,
            },
        );
        pinned.cross(&crossing);
        assert_eq!(pinned.produced().delta_parts()[0].delta.trust, Some(Trust::new(2)));
        assert_eq!(pinned.produced().delta_parts()[1].delta.trust, Some(Trust::new(0)));
        assert_eq!(pinned.produced().delta().trust, Some(Trust::new(0)));
    }
}
