//! Advisory, structural comparison of a current and a proposed compiled policy: shadowed rules,
//! changed or removed rules, and auto-approval routing. Selection order is the registry's own;
//! no call is checked or planned, so a finding is a hint for a reviewer, not an engine decision.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::Serialize;
use thiserror::Error;

use crate::authority::{Authority, Mandate, Scope};
use crate::contract::{AudienceRequirement, DeltaAudience, HistoryRequirement, RecipientSpec, ToolDeclaration};
use crate::label::{Audience, DeclaredAudience, Evaluation, Expansions, MembershipContext, Trust, TrustCrossing};
use crate::names::{AuthorityName, MarkName, TagName};
use crate::registry::{
    ContractName, Pattern, PatternPart, Registry, RegistryConfig, SelectedRule, ToolMatcher, parse_tool_selector,
    wildcard_matches,
};
use crate::value::ToolName;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RuleSource {
    Root,
    Included(String),
}

/// `index` is the rule's position among its source's rules.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RuleOrigin {
    pub source: RuleSource,
    pub index: usize,
}

/// `origins` parallels `config.tools`; `auto_approve` names authorities that approve without a human.
pub struct PolicySide<'a> {
    pub registry: &'a Registry,
    pub config: &'a RegistryConfig,
    pub origins: &'a [RuleOrigin],
    pub auto_approve: &'a BTreeSet<AuthorityName>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum AnalysisError {
    #[error("the rule sources or the configuration do not align with the compiled registry")]
    Unaligned,
    #[error("every character occurs in some argument pattern: no marker is left for a `*`")]
    NoFreshCharacter,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyAnalysis {
    pub shadowing: Vec<Shadowing>,
    pub changes: Vec<RuleChange>,
    pub auto_approval: Vec<AutoApproval>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    New,
    Existing,
    Resolved,
}

/// One written rule may compile into several, one per tool spelling, sharing `source` and `index`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleRef {
    pub source: RuleSource,
    pub tool: String,
    pub index: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shadowing {
    pub status: Status,
    pub earlier: RuleRef,
    pub later: RuleRef,
    pub overlap: Overlap,
    pub dropped: Vec<Requirement>,
    pub basis: Basis,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Overlap {
    Full,
    /// The registry selects `earlier` for the witness.
    Partial {
        witness: Call,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Call {
    pub tool: ToolName,
    pub arguments: serde_json::Value,
}

/// `AnnotatorFloor`: an Annotated rule was compared by its static floor; its Annotator decides the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Basis {
    Static,
    AnnotatorFloor,
}

/// Trust ranks are named by the proposed policy's chain.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Requirement {
    TrustFloor(String),
    Includes(RecipientSpec),
    History(HistoryRequirement),
    Attention(MarkName),
    DeltaTrust(String),
    DeltaAudience(DeltaAudience),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RuleChange {
    Changed {
        current: RuleRef,
        proposed: RuleRef,
        weakened: Vec<Requirement>,
        strengthened: Vec<Requirement>,
        basis: Basis,
    },
    /// `now` is what the proposed policy selects for the removed rule's witness.
    Removed {
        rule: RuleRef,
        witness: Call,
        now: Successor,
        weakened: Vec<Requirement>,
        basis: Basis,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Successor {
    Rule(RuleRef),
    /// No contract covers the call: it is refused.
    Refused,
}

/// Reported only where the policies differ. A rule routes to an authority whose mandate can cover
/// one of its static requirements within the authority's jurisdiction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoApproval {
    pub status: Status,
    pub authority: AuthorityName,
    pub current: Option<Approver>,
    pub proposed: Option<Approver>,
    pub routed_added: Vec<RuleRef>,
    pub routed_removed: Vec<RuleRef>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Approver {
    pub mandate: Mandate,
    pub scope: Scope,
    pub except: Vec<TagName>,
    pub routed: usize,
}

/// Compare `proposed` with `current`; `None` is a first policy, where every finding is new.
pub fn analyze(current: Option<PolicySide<'_>>, proposed: PolicySide<'_>) -> Result<PolicyAnalysis, AnalysisError> {
    let proposed = Side::new(proposed)?;
    let current = current.map(Side::new).transpose()?;
    let mut overlaps = Overlaps::new();
    let proposed_shadowing = proposed.shadowing(&mut overlaps);
    let current_shadowing = current.as_ref().map(|current| current.shadowing(&mut overlaps));
    let shadowing = diff(current_shadowing, proposed_shadowing)
        .into_iter()
        .map(|(status, finding)| Shadowing { status, ..finding })
        .collect();
    let changes = current
        .as_ref()
        .map_or_else(Vec::new, |current| changes(current, &proposed));
    Ok(PolicyAnalysis {
        shadowing,
        changes,
        auto_approval: auto_approval(current.as_ref(), &proposed),
    })
}

/// Per pair of matchers, by their normal forms: arguments both match, and whether the second's
/// calls are all the first's. Both policies' passes share it, as most of their pairs are alike.
type Overlaps<'s> = HashMap<(&'s str, &'s str), Option<(serde_json::Value, bool)>>;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct RuleKey {
    source: RuleSource,
    contract: Option<ToolName>,
    matcher: String,
    /// Among rules with the same source, contract and matcher.
    occurrence: usize,
}

struct Rule<'a> {
    reference: RuleRef,
    key: RuleKey,
    contract: ContractName,
    matcher: ToolMatcher,
    declaration: &'a ToolDeclaration,
    /// Position in selection order; the wildcard is tried last.
    rank: usize,
}

struct Side<'a> {
    registry: &'a Registry,
    authorities: Vec<&'a Authority>,
    rules: Vec<Rule<'a>>,
    keys: BTreeMap<(ToolName, usize), usize>,
    wildcard: Option<usize>,
    fresh: char,
    expansions: Expansions,
}

impl<'a> Side<'a> {
    fn new(side: PolicySide<'a>) -> Result<Side<'a>, AnalysisError> {
        let tools = &side.config.tools;
        if tools.len() != side.origins.len() {
            return Err(AnalysisError::Unaligned);
        }
        let order: BTreeMap<&(ToolName, usize), usize> = side
            .registry
            .selection_order()
            .iter()
            .enumerate()
            .map(|(rank, key)| (key, rank))
            .collect();
        let mut ordinals: BTreeMap<ToolName, usize> = BTreeMap::new();
        let mut occurrences: BTreeMap<RuleKey, usize> = BTreeMap::new();
        let (mut rules, mut keys, mut wildcard) = (Vec::new(), BTreeMap::new(), None);
        for (declaration, RuleOrigin { source, index }) in tools.iter().zip(side.origins) {
            let (contract, matcher) =
                parse_tool_selector(declaration.name().as_str()).map_err(|_| AnalysisError::Unaligned)?;
            let rank = match &contract {
                ContractName::Wildcard => {
                    wildcard = Some(rules.len());
                    usize::MAX
                }
                ContractName::Named(name) if side.registry.profile().is_provider_run(name) => continue,
                ContractName::Named(name) => {
                    let ordinal = ordinals.entry(name.clone()).or_default();
                    let key = (name.clone(), *ordinal);
                    *ordinal += 1;
                    let rank = *order.get(&key).ok_or(AnalysisError::Unaligned)?;
                    keys.insert(key, rules.len());
                    rank
                }
            };
            let mut key = RuleKey {
                source: source.clone(),
                contract: match &contract {
                    ContractName::Named(name) => Some(name.clone()),
                    ContractName::Wildcard => None,
                },
                matcher: serde_json::to_string(&matcher).expect("a matcher serializes: maps and strings only"),
                occurrence: 0,
            };
            let occurrence = occurrences.entry(key.clone()).or_default();
            key.occurrence = *occurrence;
            *occurrence += 1;
            rules.push(Rule {
                reference: RuleRef {
                    source: source.clone(),
                    tool: declaration.name().as_str().to_string(),
                    index: *index,
                },
                key,
                contract,
                matcher,
                declaration,
                rank,
            });
        }
        let authorities = side
            .registry
            .authorities()
            .iter()
            .filter(|authority| side.auto_approve.contains(&authority.name))
            .collect();
        Ok(Side {
            registry: side.registry,
            authorities,
            keys,
            wildcard,
            fresh: fresh(&rules)?,
            rules,
            expansions: Expansions::default(),
        })
    }

    fn selected(&self, call: &Call) -> Option<usize> {
        match self.registry.selected_rule(&call.tool, &call.arguments)? {
            SelectedRule::Declared(key) => self.keys.get(&key).copied(),
            SelectedRule::Wildcard => self.wildcard,
        }
    }

    fn shadowing<'s>(&'s self, overlaps: &mut Overlaps<'s>) -> BTreeMap<(RuleKey, RuleKey), Shadowing> {
        let mut groups: BTreeMap<&str, Vec<(usize, &ToolName)>> = BTreeMap::new();
        for (index, rule) in self.rules.iter().enumerate() {
            if let ContractName::Named(name) = &rule.contract {
                let group = name
                    .as_str()
                    .strip_prefix("mcp/")
                    .and_then(|rest| rest.split_once('/'))
                    .map_or(name.as_str(), |(_, leaf)| leaf);
                groups.entry(group).or_default().push((index, name));
            }
        }
        let mut found: BTreeMap<(usize, usize), Shadowing> = BTreeMap::new();
        for group in groups.values_mut() {
            group.sort_by_key(|&(index, _)| self.rules[index].rank);
            for (position, &(earlier, name)) in group.iter().enumerate() {
                let later_rules = group[position + 1..].iter().map(|&(later, _)| later);
                for later in later_rules.chain(self.wildcard) {
                    let later_rule = &self.rules[later];
                    let weaker =
                        |held: &Rule<'_>| self.dropped(guarantee(held.declaration), guarantee(later_rule.declaration));
                    if weaker(&self.rules[earlier]).is_empty() {
                        continue;
                    }
                    let Some((winner, overlap)) = self.overlap(earlier, name, later, overlaps) else {
                        continue;
                    };
                    let winner_rule = &self.rules[winner];
                    let dropped = weaker(winner_rule);
                    if dropped.is_empty() {
                        continue;
                    }
                    found.entry((winner, later)).or_insert_with(|| Shadowing {
                        status: Status::New,
                        earlier: winner_rule.reference.clone(),
                        later: later_rule.reference.clone(),
                        overlap,
                        dropped,
                        basis: basis(winner_rule.declaration, later_rule.declaration),
                    });
                }
            }
        }
        found
            .into_iter()
            .map(|((earlier, later), finding)| {
                (
                    (self.rules[earlier].key.clone(), self.rules[later].key.clone()),
                    finding,
                )
            })
            .collect()
    }

    /// How `earlier`, named `name`, overlaps `later`, with the rule the registry selects for a
    /// call both match: blamed on the real winner, never on a rule an even earlier one hides.
    fn overlap<'s>(
        &'s self,
        earlier: usize,
        name: &ToolName,
        later: usize,
        overlaps: &mut Overlaps<'s>,
    ) -> Option<(usize, Overlap)> {
        let (e, l) = (&self.rules[earlier], &self.rules[later]);
        let tool = meet(name, &l.contract)?;
        let (arguments, included) = overlaps
            .entry((&e.key.matcher, &l.key.matcher))
            .or_insert_with(|| {
                let arguments = common_arguments(&e.matcher, &l.matcher)?;
                Some((arguments, matcher_includes(&e.matcher, &l.matcher, self.fresh)))
            })
            .as_ref()?;
        let witness = Call {
            tool,
            arguments: arguments.clone(),
        };
        let winner = self.selected(&witness).filter(|&winner| winner != later)?;
        let overlap = match winner == earlier && *included && covers_name(name, &l.contract) {
            true => Overlap::Full,
            false => Overlap::Partial { witness },
        };
        Some((winner, overlap))
    }

    /// What `wanted` requires or narrows that `held` does not guarantee. A blocked rule
    /// guarantees everything.
    fn dropped(&self, h: Guarantee<'_>, w: Guarantee<'_>) -> Vec<Requirement> {
        if h.attention.iter().any(MarkName::is_blocked) {
            return Vec::new();
        }
        let rank = |trust: Trust| {
            self.registry
                .trust_chain()
                .name_of(trust)
                .map_or_else(|| trust.rank().to_string(), str::to_string)
        };
        let mut dropped = Vec::new();
        let lowest = Trust::new(0);
        let floor = w.floor.unwrap_or(lowest);
        if floor > h.floor.unwrap_or(lowest) {
            dropped.push(Requirement::TrustFloor(rank(floor)));
        }
        dropped.extend(
            w.includes
                .iter()
                .filter(|wanted| !h.includes.iter().any(|held| self.implies(held, wanted)))
                .map(|AudienceRequirement::Includes(spec)| Requirement::Includes(spec.clone())),
        );
        dropped.extend(
            w.history
                .iter()
                .filter(|wanted| !h.history.contains(wanted))
                .cloned()
                .map(Requirement::History),
        );
        dropped.extend(
            w.attention
                .iter()
                .filter(|wanted| !h.attention.contains(wanted))
                .cloned()
                .map(Requirement::Attention),
        );
        if let Some(trust) = w.delta_trust
            && h.delta_trust.is_none_or(|held| held > trust)
        {
            dropped.push(Requirement::DeltaTrust(rank(trust)));
        }
        if let Some(audience) = w.delta_audience
            && !self.within(h.delta_audience, audience)
        {
            dropped.push(Requirement::DeltaAudience(audience.clone()));
        }
        dropped
    }

    fn context(&self) -> MembershipContext<'_> {
        let audience = self.registry.audience();
        MembershipContext::new(audience.within_assertions(), audience.providers(), &self.expansions)
    }

    fn holds(&self, outer: &DeclaredAudience, inner: &DeclaredAudience) -> bool {
        matches!(
            Audience::of_declared(outer).includes(inner, &self.context()),
            Evaluation::Holds
        )
    }

    fn implies(&self, held: &AudienceRequirement, wanted: &AudienceRequirement) -> bool {
        match (held, wanted) {
            (
                AudienceRequirement::Includes(RecipientSpec::Static(held)),
                AudienceRequirement::Includes(RecipientSpec::Static(wanted)),
            ) => self.holds(held, wanted),
            (held, wanted) => held == wanted,
        }
    }

    /// Whether a result labelled `kept` (omitted: `public`) stays within `narrowed`.
    fn within(&self, kept: Option<&DeltaAudience>, narrowed: &DeltaAudience) -> bool {
        match (kept, narrowed) {
            (Some(DeltaAudience::Static(kept)), DeltaAudience::Static(narrowed)) => self.holds(narrowed, kept),
            (None, DeltaAudience::Static(narrowed)) => self.holds(narrowed, &DeclaredAudience::Public),
            (Some(kept), narrowed) => kept == narrowed,
            (None, DeltaAudience::Selector(_)) => false,
        }
    }

    fn routes(authority: &Authority, declaration: &ToolDeclaration) -> bool {
        let (g, mandate) = (guarantee(declaration), &authority.mandate);
        let covered = g
            .floor
            .is_some_and(|floor| mandate.trust_ceiling.is_some_and(|ceiling| ceiling >= floor))
            || (!g.includes.is_empty() && mandate.reader_ceiling.is_some())
            || g.history.iter().any(|history| match history {
                HistoryRequirement::NoPrior(effect) => mandate.waivers.contains(effect),
                HistoryRequirement::Prior(effect) => mandate.prior_waivers.contains(effect),
            });
        g.attention.iter().any(|mark| mandate.attends.covers(mark))
            || (covered && authority.in_scope(declaration.tags()))
    }

    fn approvers(&self) -> BTreeMap<&AuthorityName, (Approver, BTreeMap<&RuleKey, &RuleRef>)> {
        self.authorities
            .iter()
            .map(|authority| {
                let routed: BTreeMap<&RuleKey, &RuleRef> = self
                    .rules
                    .iter()
                    .filter(|rule| Self::routes(authority, rule.declaration))
                    .map(|rule| (&rule.key, &rule.reference))
                    .collect();
                let approver = Approver {
                    mandate: authority.mandate.clone(),
                    scope: authority.scope.clone(),
                    except: authority.except.clone(),
                    routed: routed.len(),
                };
                (&authority.name, (approver, routed))
            })
            .collect()
    }
}

/// What a declaration guarantees whatever an Annotator answers: a static declaration's own
/// requirements and delta, or an Annotated declaration's floor.
struct Guarantee<'d> {
    floor: Option<Trust>,
    includes: &'d [AudienceRequirement],
    history: &'d [HistoryRequirement],
    attention: &'d [MarkName],
    delta_trust: Option<Trust>,
    delta_audience: Option<&'d DeltaAudience>,
}

impl Guarantee<'_> {
    /// Into another chain as the engine carries labels: a floor rises, a value drops.
    fn crossed(self, crossing: Option<&TrustCrossing>) -> Self {
        match crossing {
            Some(crossing) => Guarantee {
                floor: self.floor.map(|trust| crossing.floor(trust)),
                delta_trust: self.delta_trust.map(|trust| crossing.value(trust)),
                ..self
            },
            None => self,
        }
    }
}

fn guarantee(declaration: &ToolDeclaration) -> Guarantee<'_> {
    match declaration {
        ToolDeclaration::Declared(annotation) => Guarantee {
            floor: annotation.requires.label.trust_floor,
            includes: &annotation.requires.label.audience,
            history: &annotation.requires.history,
            attention: &annotation.requires.attention,
            delta_trust: annotation.delta.trust,
            delta_audience: annotation.delta.audience.as_ref(),
        },
        ToolDeclaration::Annotated {
            requires, delta_trust, ..
        } => Guarantee {
            floor: requires.trust_floor,
            includes: &requires.audience,
            history: &[],
            attention: &[],
            delta_trust: *delta_trust,
            delta_audience: None,
        },
    }
}

fn basis(one: &ToolDeclaration, other: &ToolDeclaration) -> Basis {
    match (one, other) {
        (ToolDeclaration::Declared(_), ToolDeclaration::Declared(_)) => Basis::Static,
        _ => Basis::AnnotatorFloor,
    }
}

fn diff<K: Ord, T>(current: Option<BTreeMap<K, T>>, proposed: BTreeMap<K, T>) -> Vec<(Status, T)> {
    let mut current = current.unwrap_or_default();
    let mut findings: Vec<(Status, T)> = proposed
        .into_iter()
        .map(|(key, finding)| match current.remove(&key) {
            Some(_) => (Status::Existing, finding),
            None => (Status::New, finding),
        })
        .collect();
    findings.extend(current.into_values().map(|finding| (Status::Resolved, finding)));
    findings
}

fn changes<'a>(current: &Side<'a>, proposed: &Side<'_>) -> Vec<RuleChange> {
    let mut unmatched: BTreeMap<&RuleKey, &Rule<'_>> = proposed.rules.iter().map(|rule| (&rule.key, rule)).collect();
    let crossing = current
        .registry
        .trust_chain()
        .crossing_to(proposed.registry.trust_chain());
    let was = |rule: &Rule<'a>| -> Guarantee<'a> { guarantee(rule.declaration).crossed(crossing.as_ref()) };
    let mut changes = Vec::new();
    for (index, rule) in current.rules.iter().enumerate() {
        match unmatched.remove(&rule.key) {
            Some(next) => {
                let weakened = proposed.dropped(guarantee(next.declaration), was(rule));
                let strengthened = proposed.dropped(was(rule), guarantee(next.declaration));
                if !weakened.is_empty() || !strengthened.is_empty() {
                    changes.push(RuleChange::Changed {
                        current: rule.reference.clone(),
                        proposed: next.reference.clone(),
                        weakened,
                        strengthened,
                        basis: basis(rule.declaration, next.declaration),
                    });
                }
            }
            None => {
                let witness = Call {
                    tool: match &rule.contract {
                        ContractName::Named(name) => callable(name),
                        ContractName::Wildcard => ToolName::new(UNLISTED_TOOL),
                    },
                    arguments: common_arguments(&rule.matcher, &rule.matcher)
                        .expect("a pattern meets itself: each alternative matches its own instance"),
                };
                let reached = current.selected(&witness) == Some(index);
                let (now, weakened, basis) = match proposed.selected(&witness) {
                    Some(successor) => {
                        let next = &proposed.rules[successor];
                        let weakened = match reached {
                            true => proposed.dropped(guarantee(next.declaration), was(rule)),
                            false => Vec::new(),
                        };
                        (
                            Successor::Rule(next.reference.clone()),
                            weakened,
                            basis(next.declaration, rule.declaration),
                        )
                    }
                    None => (Successor::Refused, Vec::new(), Basis::Static),
                };
                changes.push(RuleChange::Removed {
                    rule: rule.reference.clone(),
                    witness,
                    now,
                    weakened,
                    basis,
                });
            }
        }
    }
    changes
}

fn auto_approval(current: Option<&Side<'_>>, proposed: &Side<'_>) -> Vec<AutoApproval> {
    let mut current = current.map(Side::approvers).unwrap_or_default();
    let mut proposed = proposed.approvers();
    let names: BTreeSet<&AuthorityName> = current.keys().chain(proposed.keys()).copied().collect();
    let refs = |routed: &BTreeMap<&RuleKey, &RuleRef>, other: Option<&BTreeMap<&RuleKey, &RuleRef>>| {
        routed
            .iter()
            .filter(|(key, _)| other.is_none_or(|other| !other.contains_key(*key)))
            .map(|(_, reference)| (*reference).clone())
            .collect::<Vec<_>>()
    };
    names
        .into_iter()
        .filter_map(|name| {
            let (current, proposed) = (current.remove(name), proposed.remove(name));
            let added = proposed.as_ref().map_or_else(Vec::new, |(_, routed)| {
                refs(routed, current.as_ref().map(|(_, routed)| routed))
            });
            let removed = current.as_ref().map_or_else(Vec::new, |(_, routed)| {
                refs(routed, proposed.as_ref().map(|(_, routed)| routed))
            });
            let status = match (&current, &proposed) {
                (Some(_), Some(_)) => Status::Existing,
                (None, _) => Status::New,
                (Some(_), None) => Status::Resolved,
            };
            let (current, proposed) = (
                current.map(|(approver, _)| approver),
                proposed.map(|(approver, _)| approver),
            );
            let rewritten = current
                .as_ref()
                .zip(proposed.as_ref())
                .is_some_and(|(current, proposed)| {
                    (&current.mandate, &current.scope, &current.except)
                        != (&proposed.mandate, &proposed.scope, &proposed.except)
                });
            (status != Status::Existing || rewritten || !added.is_empty() || !removed.is_empty()).then(|| {
                AutoApproval {
                    status,
                    authority: name.clone(),
                    current,
                    proposed,
                    routed_added: added,
                    routed_removed: removed,
                }
            })
        })
        .collect()
}

/// The server a witness names for a rule written for every server.
const WITNESS_SERVER: &str = "server";
/// The tool a witness for the wildcard names: one no rule is expected to write.
const UNLISTED_TOOL: &str = "unlisted";

fn callable(name: &ToolName) -> ToolName {
    match name.as_str().strip_prefix("mcp/*/") {
        Some(leaf) if name.is_name_selector() => ToolName::new(format!("mcp/{WITNESS_SERVER}/{leaf}")),
        _ => name.clone(),
    }
}

/// A callable name both rules cover.
fn meet(earlier: &ToolName, later: &ContractName) -> Option<ToolName> {
    match later {
        ContractName::Wildcard => Some(callable(earlier)),
        ContractName::Named(other) if earlier == other => Some(callable(earlier)),
        ContractName::Named(other) if earlier.matches_name(other) => Some(other.clone()),
        ContractName::Named(other) if other.matches_name(earlier) => Some(earlier.clone()),
        ContractName::Named(_) => None,
    }
}

fn covers_name(outer: &ToolName, inner: &ContractName) -> bool {
    match inner {
        ContractName::Named(inner) => outer.matches_name(inner),
        ContractName::Wildcard => false,
    }
}

fn matcher_includes(outer: &ToolMatcher, inner: &ToolMatcher, fresh: char) -> bool {
    match (outer, inner) {
        (ToolMatcher::Bare, _) => true,
        (ToolMatcher::Arguments(_), ToolMatcher::Bare) => false,
        (ToolMatcher::Arguments(outer), ToolMatcher::Arguments(inner)) => {
            outer.clauses().iter().all(|(argument, outer)| {
                inner
                    .clauses()
                    .get(argument)
                    .is_some_and(|inner| pattern_includes(outer, inner, fresh))
            })
        }
    }
}

/// `inner ⊆ outer`, exactly: each inner alternative with every `*` replaced by `fresh`, a
/// character no literal holds, must match some outer alternative. Only an outer `*` can absorb
/// that character, and a `*` absorbs any string in its place, so the one string stands for the
/// whole alternative.
fn pattern_includes(outer: &Pattern, inner: &Pattern, fresh: char) -> bool {
    inner.alternatives().iter().all(|alternative| {
        let representative = instantiate(alternative, fresh.encode_utf8(&mut [0; 4]));
        outer
            .alternatives()
            .iter()
            .any(|outer| wildcard_matches(outer, &representative))
    })
}

fn fresh(rules: &[Rule<'_>]) -> Result<char, AnalysisError> {
    let occupied: HashSet<char> = rules
        .iter()
        .flat_map(|rule| match &rule.matcher {
            ToolMatcher::Arguments(patterns) => Some(patterns.clauses().values()),
            ToolMatcher::Bare => None,
        })
        .flatten()
        .flat_map(Pattern::alternatives)
        .flat_map(|alternative| alternative.iter().flat_map(literal_chars))
        .collect();
    (0xE000..=u32::MAX)
        .filter_map(char::from_u32)
        .find(|candidate| !occupied.contains(candidate))
        .ok_or(AnalysisError::NoFreshCharacter)
}

fn literal_chars(part: &PatternPart) -> std::str::Chars<'_> {
    match part {
        PatternPart::Literal(literal) => literal.chars(),
        PatternPart::Wildcard => "".chars(),
    }
}

fn instantiate(alternative: &[PatternPart], star: &str) -> String {
    alternative
        .iter()
        .map(|part| match part {
            PatternPart::Literal(literal) => literal.clone(),
            PatternPart::Wildcard => star.to_string(),
        })
        .collect()
}

/// An argument object both matchers match: per argument either constrains, a string both
/// patterns accept. `None` when some argument has no such string.
fn common_arguments(one: &ToolMatcher, other: &ToolMatcher) -> Option<serde_json::Value> {
    fn clauses(matcher: &ToolMatcher) -> Option<&BTreeMap<String, Pattern>> {
        match matcher {
            ToolMatcher::Bare => None,
            ToolMatcher::Arguments(patterns) => Some(patterns.clauses()),
        }
    }
    let (one, other) = (clauses(one), clauses(other));
    fn pattern<'m>(clauses: Option<&'m BTreeMap<String, Pattern>>, argument: &str) -> Option<&'m Pattern> {
        clauses?.get(argument)
    }
    let only_other = other
        .into_iter()
        .flat_map(BTreeMap::keys)
        .filter(|argument| pattern(one, argument).is_none());
    one.into_iter()
        .flat_map(BTreeMap::keys)
        .chain(only_other)
        .map(|argument| {
            let (first, second) = match (pattern(one, argument), pattern(other, argument)) {
                (Some(first), Some(second)) => (first, second),
                (Some(only), None) | (None, Some(only)) => (only, only),
                (None, None) => unreachable!("the argument comes from one of the two matchers"),
            };
            let value = first
                .alternatives()
                .iter()
                .find_map(|a| second.alternatives().iter().find_map(|b| common_string(a, b)))?;
            Some((argument.clone(), serde_json::Value::String(value)))
        })
        .collect::<Option<serde_json::Map<_, _>>>()
        .map(serde_json::Value::Object)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Token {
    Char(char),
    Star,
}

fn tokens(alternative: &[PatternPart]) -> Vec<Token> {
    alternative
        .iter()
        .flat_map(|part| match part {
            PatternPart::Literal(literal) => literal.chars().map(Token::Char).collect(),
            PatternPart::Wildcard => vec![Token::Star],
        })
        .collect()
}

/// A string both alternatives match. Each alternative with its `*`s empty, or filled with the
/// other's so instantiated, is tried first; otherwise a search over pairs of positions, where a
/// `*` is skipped or absorbs the other side's character and two characters advance together only
/// when equal, reaches both ends exactly when the alternatives intersect.
fn common_string(one: &[PatternPart], other: &[PatternPart]) -> Option<String> {
    if !one.contains(&PatternPart::Wildcard) && !other.contains(&PatternPart::Wildcard) {
        let same = one
            .iter()
            .flat_map(literal_chars)
            .eq(other.iter().flat_map(literal_chars));
        return same.then(|| instantiate(one, ""));
    }
    let (bare_one, bare_other) = (instantiate(one, ""), instantiate(other, ""));
    let filled = [instantiate(one, &bare_other), instantiate(other, &bare_one)];
    if let Some(found) = [bare_one, bare_other]
        .into_iter()
        .chain(filled)
        .find(|candidate| wildcard_matches(one, candidate) && wildcard_matches(other, candidate))
    {
        return Some(found);
    }
    let (one, other) = (tokens(one), tokens(other));
    let goal = (one.len(), other.len());
    type Position = (usize, usize);
    let mut parent: HashMap<Position, (Position, Option<char>)> = HashMap::new();
    let mut stack = vec![(0, 0)];
    while let Some((i, j)) = stack.pop() {
        if (i, j) == goal {
            let (mut node, mut reversed) = (goal, Vec::new());
            while let Some(&(previous, consumed)) = parent.get(&node) {
                reversed.extend(consumed);
                node = previous;
            }
            return Some(reversed.into_iter().rev().collect());
        }
        let (this, that) = (one.get(i), other.get(j));
        let steps = [
            matches!(that, Some(Token::Star)).then_some((i, j + 1, None)),
            matches!(this, Some(Token::Star)).then_some((i + 1, j, None)),
            match (this, that) {
                (Some(Token::Star), Some(Token::Char(c))) => Some((i, j + 1, Some(*c))),
                (Some(Token::Char(c)), Some(Token::Star)) => Some((i + 1, j, Some(*c))),
                (Some(Token::Char(c)), Some(Token::Char(d))) if c == d => Some((i + 1, j + 1, Some(*c))),
                _ => None,
            },
        ];
        for (next_i, next_j, consumed) in steps.into_iter().flatten() {
            if let std::collections::hash_map::Entry::Vacant(entry) = parent.entry((next_i, next_j)) {
                entry.insert(((i, j), consumed));
                stack.push((next_i, next_j));
            }
        }
    }
    None
}
