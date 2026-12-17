//! Property tests of the [composition laws](super#composition-laws). Each case generates a
//! root and its fragments, writes them beside each other, and loads them under several
//! include lists. The expected outcome comes from the generated model, never from
//! `Composition`'s own state.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use proptest::prelude::*;

use super::{Config, declaration_name};

const TOOLS: [&str; 3] = ["mcp/s/a", "mcp/s/b", "mcp/s/c"];
const TAGS: [&str; 2] = ["x", "y"];
const ATTEST_SCHEMA: &str = "attest-schema";
/// The stock builtins a root and a fragment bind, so a composed binding says whose it is.
const ROOT_BUILTIN: &str = "redact-email";
const FRAGMENT_BUILTIN: &str = "redact-secrets";

/// `None` writes no `tags` key; `Some(vec![])` writes `tags = []`.
type Tags = Option<Vec<&'static str>>;

#[derive(Clone, Debug)]
struct Rule {
    tool: usize,
    selector: bool,
    tags: Vec<&'static str>,
}

#[derive(Clone, Debug, PartialEq)]
enum Binding {
    Unbound,
    /// Bound by the fragment with this index, modulo the fragment count: often not the
    /// fragment that declares the sanitizer.
    Fragment(usize),
    Root,
    /// Bound by a fragment and by the root, which law 4 admits only where the root declares
    /// the sanitizer.
    Both(usize),
}

#[derive(Clone, Debug)]
struct Sanitizer {
    output: bool,
    tags: Tags,
    builtin: bool,
    binding: Binding,
    /// The root's declaration of this name, which replaces the fragment's: its tags and
    /// whether it names a builtin.
    root: Option<(Tags, bool)>,
}

#[derive(Clone, Debug)]
struct Fragment {
    rules: Vec<Rule>,
    /// Indices into [`TOOLS`]; only those the fragment's own rules name are written.
    confined: Vec<usize>,
    sanitizers: Vec<Sanitizer>,
}

#[derive(Clone, Debug, PartialEq)]
enum Attest {
    Absent,
    Root,
    Fragment(usize),
}

#[derive(Clone, Debug)]
struct Deployment {
    root_rules: Vec<Rule>,
    root_confined: Vec<usize>,
    fragments: Vec<Fragment>,
    attest: Attest,
}

impl Deployment {
    /// Every included sanitizer with its name. Names are unique across fragments, so law 3's
    /// choice between two included declarations never arises.
    fn sanitizers(&self) -> impl Iterator<Item = (String, &Sanitizer)> {
        self.fragments.iter().enumerate().flat_map(|(i, fragment)| {
            fragment
                .sanitizers
                .iter()
                .enumerate()
                .map(move |(j, sanitizer)| (format!("f{i}.s{j}"), sanitizer))
        })
    }

    fn fragment_index(&self, k: usize) -> usize {
        k % self.fragments.len()
    }

    /// Law 5: the names that stay in the composed policy.
    fn kept_names(&self) -> BTreeSet<String> {
        self.sanitizers()
            .filter(|(_, s)| s.root.is_some() || s.builtin || s.binding != Binding::Unbound)
            .map(|(name, _)| name)
            .chain((self.attest != Attest::Absent).then(|| ATTEST_SCHEMA.to_owned()))
            .collect()
    }

    /// Law 4: each composed sanitizer binding, by the builtin that marks whose it is.
    fn bindings(&self) -> BTreeMap<String, &'static str> {
        self.sanitizers()
            .filter_map(|(name, s)| {
                let root_builtin = s.root.as_ref().is_some_and(|(_, builtin)| *builtin);
                let binding = match s.binding {
                    Binding::Unbound => None,
                    Binding::Root | Binding::Both(_) => Some(ROOT_BUILTIN),
                    Binding::Fragment(_) if root_builtin => None,
                    Binding::Fragment(_) => Some(FRAGMENT_BUILTIN),
                };
                Some((name, binding?))
            })
            .collect()
    }

    /// The tags of the rules for `tool` in the fragments that confine it.
    fn confining_tags(&self, tool: usize) -> Option<BTreeSet<String>> {
        let confining: Vec<&Fragment> = self
            .fragments
            .iter()
            .filter(|fragment| own_confined(fragment).contains(&tool))
            .collect();
        (!confining.is_empty()).then(|| {
            confining
                .iter()
                .flat_map(|fragment| &fragment.rules)
                .filter(|rule| rule.tool == tool)
                .flat_map(|rule| rule.tags.iter().map(|tag| (*tag).to_owned()))
                .collect()
        })
    }
}

fn own_confined(fragment: &Fragment) -> BTreeSet<usize> {
    fragment
        .confined
        .iter()
        .copied()
        .filter(|tool| fragment.rules.iter().any(|rule| rule.tool == *tool))
        .collect()
}

fn reaches(scope: &[String], tags: &BTreeSet<String>) -> bool {
    scope.is_empty() || scope.iter().any(|tag| tags.contains(tag))
}

fn tags() -> impl Strategy<Value = Vec<&'static str>> {
    proptest::sample::subsequence(TAGS.to_vec(), 0..=TAGS.len())
}

fn rule() -> impl Strategy<Value = Rule> {
    (0..TOOLS.len(), any::<bool>(), tags()).prop_map(|(tool, selector, tags)| Rule { tool, selector, tags })
}

fn sanitizer() -> impl Strategy<Value = Sanitizer> {
    let binding = prop_oneof![
        Just(Binding::Unbound),
        (0..3usize).prop_map(Binding::Fragment),
        Just(Binding::Root)
    ];
    (
        proptest::bool::weighted(0.8),
        proptest::option::of(tags()),
        proptest::bool::weighted(0.25),
        binding,
        proptest::option::weighted(0.3, (proptest::option::of(tags()), proptest::bool::weighted(0.4))),
    )
        .prop_map(|(output, tags, builtin, binding, root)| Sanitizer {
            output,
            tags,
            builtin,
            binding: match binding {
                Binding::Fragment(k) if root.is_some() && k % 2 == 0 => Binding::Both(k / 2),
                binding => binding,
            },
            root,
        })
}

fn fragment() -> impl Strategy<Value = Fragment> {
    (
        proptest::collection::vec(rule(), 0..4),
        proptest::sample::subsequence((0..TOOLS.len()).collect::<Vec<_>>(), 0..=TOOLS.len()),
        proptest::collection::vec(sanitizer(), 0..3),
    )
        .prop_map(|(rules, confined, sanitizers)| Fragment {
            rules,
            confined,
            sanitizers,
        })
}

fn deployment() -> impl Strategy<Value = Deployment> {
    let attest = prop_oneof![
        3 => Just(Attest::Absent),
        1 => Just(Attest::Root),
        1 => (0..3usize).prop_map(Attest::Fragment)
    ];
    (
        proptest::collection::vec(rule(), 0..3),
        proptest::sample::subsequence((0..TOOLS.len()).collect::<Vec<_>>(), 0..=1),
        proptest::collection::vec(fragment(), 1..4),
        attest,
    )
        .prop_map(|(root_rules, root_confined, fragments, attest)| Deployment {
            root_rules,
            root_confined,
            fragments,
            attest,
        })
}

fn strings<'a>(items: impl IntoIterator<Item = &'a str>) -> toml::Value {
    toml::Value::Array(
        items
            .into_iter()
            .map(|item| toml::Value::String(item.to_owned()))
            .collect(),
    )
}

fn table(entries: Vec<(&str, toml::Value)>) -> toml::Value {
    toml::Value::Table(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

fn rule_value(rule: &Rule) -> toml::Value {
    let tool = TOOLS[rule.tool];
    let name = if rule.selector {
        format!("{tool}(id:*)")
    } else {
        tool.to_owned()
    };
    let mut entries = vec![
        ("name", toml::Value::String(name)),
        ("delta", toml::Value::Table(toml::Table::new())),
    ];
    if !rule.tags.is_empty() {
        entries.push(("tags", strings(rule.tags.iter().copied())));
    }
    table(entries)
}

fn sanitizer_value(name: &str, output: bool, tags: &Tags, builtin: bool) -> toml::Value {
    let on = if output { "tool_output" } else { "tool_input" };
    let mut entries = vec![("name", toml::Value::String(name.to_owned())), ("on", strings([on]))];
    if let Some(tags) = tags {
        entries.push(("tags", strings(tags.iter().copied())));
    }
    if builtin {
        entries.push(("builtin", toml::Value::String("llm".to_owned())));
    }
    let audience = table(vec![("from", strings(["internal"])), ("to", strings(["public"]))]);
    entries.push(("permits", table(vec![("audience", audience)])));
    table(entries)
}

fn attest_value() -> toml::Value {
    let trust = table(vec![
        ("from", toml::Value::String("suspicious".to_owned())),
        ("to", toml::Value::String("trusted".to_owned())),
    ]);
    table(vec![
        ("name", toml::Value::String(ATTEST_SCHEMA.to_owned())),
        ("on", strings(["tool_output"])),
        ("permits", table(vec![("trust", trust)])),
    ])
}

fn stock_binding(builtin: &str) -> toml::Value {
    table(vec![("builtin", toml::Value::String(builtin.to_owned()))])
}

fn policy_value(
    rules: &[Rule],
    sanitizers: Vec<toml::Value>,
    confined: impl IntoIterator<Item = usize>,
) -> Vec<(&'static str, toml::Value)> {
    let mut policy = vec![
        ("version", toml::Value::Integer(2)),
        ("tool", toml::Value::Array(rules.iter().map(rule_value).collect())),
    ];
    if !sanitizers.is_empty() {
        policy.push(("sanitizer", toml::Value::Array(sanitizers)));
    }
    let confined: Vec<&str> = confined.into_iter().map(|tool| TOOLS[tool]).collect();
    if !confined.is_empty() {
        policy.push(("deployment", table(vec![("confined_results", strings(confined))])));
    }
    policy
}

fn fragment_text(d: &Deployment, i: usize) -> String {
    let fragment = &d.fragments[i];
    let mut sanitizers: Vec<toml::Value> = fragment
        .sanitizers
        .iter()
        .enumerate()
        .map(|(j, s)| sanitizer_value(&format!("f{i}.s{j}"), s.output, &s.tags, s.builtin))
        .collect();
    if matches!(d.attest, Attest::Fragment(k) if d.fragment_index(k) == i) {
        sanitizers.push(attest_value());
    }
    let bindings: toml::Table = d
        .sanitizers()
        .filter(|(_, s)| matches!(s.binding, Binding::Fragment(k) | Binding::Both(k) if d.fragment_index(k) == i))
        .map(|(name, _)| (name, stock_binding(FRAGMENT_BUILTIN)))
        .collect();
    let mut document = vec![(
        "policy",
        table(policy_value(&fragment.rules, sanitizers, own_confined(fragment))),
    )];
    if !bindings.is_empty() {
        document.push(("externals", table(vec![("sanitizers", toml::Value::Table(bindings))])));
    }
    toml::to_string(&table(document)).expect("a fragment renders")
}

fn root_text(d: &Deployment, include: &[String]) -> String {
    let mut sanitizers: Vec<toml::Value> = d
        .sanitizers()
        .filter_map(|(name, s)| Some(sanitizer_value(&name, true, &s.root.as_ref()?.0, s.root.as_ref()?.1)))
        .collect();
    if d.attest == Attest::Root {
        sanitizers.push(attest_value());
    }
    let bindings: toml::Table = d
        .sanitizers()
        .filter(|(_, s)| matches!(s.binding, Binding::Root | Binding::Both(_)))
        .map(|(name, _)| (name, stock_binding(ROOT_BUILTIN)))
        .collect();
    let externals = table(vec![
        ("timeout_ms", toml::Value::Integer(5000)),
        ("max_body_bytes", toml::Value::Integer(65536)),
        ("sanitizers", toml::Value::Table(bindings)),
    ]);
    let document = table(vec![
        ("include", strings(include.iter().map(String::as_str))),
        (
            "policy",
            table(policy_value(&d.root_rules, sanitizers, d.root_confined.iter().copied())),
        ),
        ("externals", externals),
    ]);
    toml::to_string(&document).expect("a root renders")
}

/// What one load composed.
struct Composed {
    bytes: Vec<u8>,
    policy: toml::Value,
    /// Each sanitizer binding, by the builtin it names.
    bindings: BTreeMap<String, String>,
}

impl Composed {
    fn declarations(&self, field: &str) -> &[toml::Value] {
        self.policy
            .get(field)
            .and_then(toml::Value::as_array)
            .map_or(&[], Vec::as_slice)
    }

    fn sorted(&self, field: &str) -> Vec<String> {
        let mut rendered: Vec<String> = self.declarations(field).iter().map(ToString::to_string).collect();
        rendered.sort();
        rendered
    }

    fn sanitizer_names(&self) -> BTreeSet<String> {
        self.declarations("sanitizer")
            .iter()
            .filter_map(declaration_name)
            .map(str::to_owned)
            .collect()
    }

    fn confined(&self) -> BTreeSet<String> {
        self.policy
            .get("deployment")
            .and_then(|deployment| deployment.get("confined_results"))
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(toml::Value::as_str)
            .map(str::to_owned)
            .collect()
    }

    /// The tags of every composed rule for `tool`. The generated tool names hold no
    /// `mcp/*/` rule and no wildcard, so a rule for the tool is one with its bare name.
    fn rule_tags(&self, tool: &str) -> BTreeSet<String> {
        self.declarations("tool")
            .iter()
            .filter(|rule| declaration_name(rule).is_some_and(|name| name.split('(').next() == Some(tool)))
            .filter_map(|rule| rule.get("tags").and_then(toml::Value::as_array))
            .flatten()
            .filter_map(toml::Value::as_str)
            .map(str::to_owned)
            .collect()
    }

    /// The scopes of the composed sanitizers that can run on a confined tool result.
    fn output_scopes(&self) -> Vec<Vec<String>> {
        self.declarations("sanitizer")
            .iter()
            .filter(|declaration| declaration_name(declaration) != Some(ATTEST_SCHEMA))
            .filter(|declaration| {
                declaration["on"]
                    .as_array()
                    .is_some_and(|on| on.iter().any(|stage| stage.as_str() == Some("tool_output")))
            })
            .map(|declaration| {
                declaration
                    .get("tags")
                    .and_then(toml::Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(toml::Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .collect()
    }
}

fn write_fragments(dir: &Path, d: &Deployment) {
    std::fs::create_dir_all(dir.join("frag")).expect("create the fragment folder");
    for i in 0..d.fragments.len() {
        std::fs::write(dir.join(format!("frag/f{i}.toml")), fragment_text(d, i)).expect("write a fragment");
    }
}

fn compose(dir: &Path, d: &Deployment, include: &[String]) -> Composed {
    let root = dir.join("appa.toml");
    std::fs::write(&root, root_text(d, include)).expect("write the root");
    let config = Config::load(&root).unwrap_or_else(|error| panic!("{include:?} composes: {error}"));
    Composed {
        bytes: config.policy_file().bytes().to_vec(),
        policy: config.policy_file().value().clone(),
        bindings: config
            .externals
            .sanitizers
            .iter()
            .map(|(name, implementation)| match implementation {
                super::Implementation::Builtin(builtin) => (name.clone(), builtin.clone()),
                other => panic!("only stock builtins are bound, not {other:?}"),
            })
            .collect(),
    }
}

fn deployment_and_order() -> impl Strategy<Value = (Deployment, Vec<usize>)> {
    deployment().prop_flat_map(|d| {
        let order = Just((0..d.fragments.len()).collect::<Vec<_>>()).prop_shuffle();
        (Just(d), order)
    })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 96, ..ProptestConfig::default() })]

    #[test]
    fn composition_obeys_its_laws((d, order) in deployment_and_order()) {
        let dir = tempfile::tempdir().expect("temp directory");
        write_fragments(dir.path(), &d);
        let file = |i: usize| format!("frag/f{i}.toml");
        let in_order: Vec<String> = (0..d.fragments.len()).map(file).collect();
        let composed = compose(dir.path(), &d, &in_order);

        // Law 1: a glob composes its matches in file-name order at its own place, and
        // skips a file another entry names alone.
        let globbed = compose(dir.path(), &d, &["frag/*.toml".to_owned()]);
        prop_assert_eq!(&globbed.bytes, &composed.bytes, "a glob composes in file-name order");
        let last = d.fragments.len() - 1;
        let named_first: Vec<String> = std::iter::once(last).chain(0..last).map(file).collect();
        let named_and_globbed = compose(dir.path(), &d, &[file(last), "frag/*.toml".to_owned()]);
        prop_assert_eq!(
            &named_and_globbed.bytes,
            &compose(dir.path(), &d, &named_first).bytes,
            "a glob skips a file another entry names"
        );

        // Law 2: include order decides only the order of the composed declarations.
        let shuffled = compose(dir.path(), &d, &order.iter().copied().map(file).collect::<Vec<_>>());
        prop_assert_eq!(shuffled.sorted("tool"), composed.sorted("tool"));
        prop_assert_eq!(shuffled.sorted("sanitizer"), composed.sorted("sanitizer"));
        prop_assert_eq!(shuffled.confined(), composed.confined());
        prop_assert_eq!(&shuffled.bindings, &composed.bindings);

        // Law 4: an included binding of a component the root declares yields to the root's
        // binding or builtin.
        let expected: BTreeMap<String, String> =
            d.bindings().into_iter().map(|(name, builtin)| (name, builtin.to_owned())).collect();
        prop_assert_eq!(&composed.bindings, &expected);

        // Law 5: which sanitizer names stay.
        prop_assert_eq!(composed.sanitizer_names(), d.kept_names());

        // Laws 6 and 7: a confinement stays while a remaining sanitizer reaches it, and an
        // included one goes only with a left-out or replaced sanitizer that was there for it.
        let confined = composed.confined();
        let kept = d.kept_names();
        for tool in d.root_confined.iter().map(|tool| TOOLS[*tool]) {
            prop_assert!(confined.contains(tool), "the root's own confinement of {} stays", tool);
        }
        let scopes = composed.output_scopes();
        for (index, tool) in TOOLS.iter().enumerate() {
            let Some(own_tags) = d.confining_tags(index) else { continue };
            if scopes.iter().any(|scope| reaches(scope, &composed.rule_tags(tool))) {
                prop_assert!(confined.contains(*tool), "{} is reached by a remaining sanitizer", tool);
            }
            if !confined.contains(*tool) {
                let gone_for_it = d.sanitizers().any(|(name, s)| {
                    let gone = s.root.is_some() || !kept.contains(&name);
                    let scope: Vec<String> = s.tags.iter().flatten().map(|tag| (*tag).to_owned()).collect();
                    gone && s.output && reaches(&scope, &own_tags)
                });
                prop_assert!(gone_for_it, "{} is dropped only with a sanitizer that was there for it", tool);
            }
        }

        // Binding one more sanitizer only adds remedies: no confinement goes.
        let mut bound = d.clone();
        let unbound = bound
            .fragments
            .iter_mut()
            .flat_map(|fragment| &mut fragment.sanitizers)
            .find(|s| s.binding == Binding::Unbound);
        if let Some(sanitizer) = unbound {
            sanitizer.binding = Binding::Root;
            let more = compose(dir.path(), &bound, &in_order);
            prop_assert!(more.confined().is_superset(&confined), "binding a sanitizer drops no confinement");
        }
    }
}
