//! [`Runtime::analyze_hosted`]: a policy change compiled as one adapter serves it, then
//! compared by [`appa_engine::analysis`].

use std::collections::BTreeSet;

use appa_engine::analysis::{PolicyAnalysis, PolicySide, RuleOrigin};
use appa_engine::names::AuthorityName;
use appa_runtime_api::Adapter;

use super::{Coverage, OpenError, Runtime, ToolNaming, compile_resolved, resolve_served_policy};
use crate::config::{Config, Implementation, Section};

impl Runtime {
    /// What `proposed` shadows, changes and auto-approves next to `current` (`None`: a first
    /// policy), each compiled as `adapter` serves it. Advisory: no call is checked or planned.
    /// A rule whose tool the inventory leaves unidentified is analyzed, not refused.
    pub fn analyze_hosted(
        current: Option<Config>,
        proposed: Config,
        adapter: Adapter,
    ) -> Result<PolicyAnalysis, OpenError> {
        let proposed = Analyzed::compile(&proposed, adapter)?;
        let current = current
            .map(|current| Analyzed::compile(&current, adapter))
            .transpose()?;
        appa_engine::analysis::analyze(current.as_ref().map(Analyzed::side), proposed.side())
            .map_err(|error| OpenError::UnsupportedPolicy(error.to_string()))
    }
}

/// One side of an analysis: the served policy, each compiled rule's origin, and the authorities
/// bound to the stock `approve` builtin.
struct Analyzed {
    policy: appa_policy::Config,
    origins: Vec<RuleOrigin>,
    auto_approve: BTreeSet<AuthorityName>,
}

impl Analyzed {
    /// Resolution renames and fans out rules; each copy keeps its number, so the numbers read
    /// back in order run parallel to the compiled declarations.
    fn compile(config: &Config, adapter: Adapter) -> Result<Analyzed, OpenError> {
        let mut numbered = config.policy_file().value().clone();
        crate::config::number_rules(&mut numbered);
        let mut policy = resolve_served_policy(
            &numbered,
            ToolNaming::Canonical { adapter },
            &config.inventory,
            &config.aliases,
            Coverage::Followed,
        )
        .map_err(OpenError::UnsupportedPolicy)?;
        let origins = crate::config::take_rule_origins(&mut policy, &config.rule_origins);
        let policy = compile_resolved(config, &policy)?;
        let auto_approve = config
            .externals
            .authorities
            .iter()
            .filter(|(_, implementation)| {
                matches!(implementation, Implementation::Builtin(builtin)
                    if crate::builtins::Stock::for_section(Section::Authorities, builtin)
                        == Some(crate::builtins::Stock::Approve))
            })
            .map(|(name, _)| AuthorityName::new(name))
            .collect();
        Ok(Analyzed {
            policy,
            origins,
            auto_approve,
        })
    }

    fn side(&self) -> PolicySide<'_> {
        PolicySide {
            registry: self.policy.engine().registry(),
            config: self.policy.registry_config(),
            origins: &self.origins,
            auto_approve: &self.auto_approve,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use appa_engine::analysis::{
        Basis, Call, Overlap, PolicyAnalysis, Requirement, RuleChange, RuleRef, RuleSource, Shadowing, Status,
        Successor,
    };
    use appa_runtime_api::Adapter;

    use super::Analyzed;
    use crate::api::Runtime;
    use crate::config::{Config, HostDefaults, HostedBattery};

    const REVIEWER: &str = "[[policy.authority]]\nname = \"reviewer\"\n[policy.authority.permits]\n\
                            trust_below = \"trusted\"\n[externals.authorities.reviewer]\nbuiltin = \"approve\"\n";

    fn rule(name: &str, body: &str) -> String {
        format!("[[policy.tool]]\nname = {name:?}\n{body}\n")
    }

    fn open(name: &str) -> String {
        rule(name, "delta = {}")
    }

    fn trusted(name: &str) -> String {
        rule(name, "requires = { trust = \"trusted\" }")
    }

    fn composed(root: &[String], batteries: &[(&str, &[String])]) -> Config {
        let bodies: Vec<(&str, String)> = batteries
            .iter()
            .map(|(name, rules)| (*name, format!("[policy]\nversion = 2\n{}", rules.concat())))
            .collect();
        let batteries: Vec<HostedBattery<'_>> = bodies
            .iter()
            .map(|(name, base)| HostedBattery {
                name,
                base,
                target: None,
                token_env: &[],
            })
            .collect();
        let root = format!("[policy]\nversion = 2\n{}", root.concat());
        Config::hosted_composed(
            &root,
            &batteries,
            HostDefaults::new(Duration::from_secs(30), 65_536),
            |_| None,
        )
        .expect("the policy composes")
    }

    fn claude_code() -> Adapter {
        appa_adapter_claude_code::adapter()
    }

    fn analyze(current: Option<Config>, proposed: Config) -> PolicyAnalysis {
        Runtime::analyze_hosted(current, proposed, claude_code()).expect("the policy analyzes")
    }

    /// The position, among the variants of the call's tool, of the declaration `config`
    /// selects for `call` when served through `adapter`.
    fn selects(config: &Config, adapter: Adapter, call: &Call) -> Option<usize> {
        let analyzed = Analyzed::compile(config, adapter).expect("the policy compiles");
        let engine = analyzed.policy.engine();
        let resolved = engine
            .resolve_call(call.tool.clone(), call.arguments.to_string().as_bytes())
            .ok()?;
        let selected = engine.registry().declaration(&resolved)?;
        engine
            .registry()
            .variants(&call.tool)
            .position(|declaration| std::ptr::eq(declaration, selected))
    }

    fn found(analysis: &PolicyAnalysis) -> Vec<(Status, usize, usize)> {
        analysis
            .shadowing
            .iter()
            .map(|finding| (finding.status, finding.earlier.index, finding.later.index))
            .collect()
    }

    fn witness(analysis: &PolicyAnalysis) -> &Call {
        match &analysis.shadowing[..] {
            [
                Shadowing {
                    overlap: Overlap::Partial { witness },
                    ..
                },
            ] => witness,
            other => panic!("one partial overlap: {other:?}"),
        }
    }

    fn reference(source: RuleSource, tool: &str, index: usize) -> RuleRef {
        RuleRef {
            source,
            tool: tool.to_string(),
            index,
        }
    }

    fn included(battery: &str) -> RuleSource {
        RuleSource::Included(battery.to_string())
    }

    fn floor() -> Vec<Requirement> {
        vec![Requirement::TrustFloor("trusted".to_string())]
    }

    #[test]
    fn a_root_rule_fully_shadows_a_stricter_battery_rule() {
        let guard = [trusted("Bash(command:git push*)")];
        let analysis = analyze(None, composed(&[open("Bash(command:git *)")], &[("guard", &guard)]));
        assert_eq!(
            analysis.shadowing,
            [Shadowing {
                status: Status::New,
                earlier: reference(RuleSource::Root, "host/claude-code/Bash(command:git *)", 0),
                later: reference(included("guard"), "host/claude-code/Bash(command:git push*)", 0),
                overlap: Overlap::Full,
                dropped: floor(),
                basis: Basis::Static,
            }]
        );
    }

    #[test]
    fn a_partial_shadow_carries_a_witness_both_rules_match_and_the_earlier_wins() {
        let guard = [trusted("Bash(command:* --force)")];
        let policy = composed(&[open("Bash(command:git *)")], &[("guard", &guard)]);
        let analysis = analyze(None, policy.clone());
        assert_eq!(found(&analysis), [(Status::New, 0, 0)]);
        let call = witness(&analysis);
        assert_eq!(selects(&policy, claude_code(), call), Some(0));
        assert_eq!(
            selects(&composed(&[], &[("guard", &guard)]), claude_code(), call),
            Some(0)
        );
    }

    #[test]
    fn a_partial_overlap_is_blamed_on_the_rule_selection_picks() {
        let battery = [trusted("Bash(command:*push*)")];
        let narrow = open("Bash(command:git p*)");
        let hidden = composed(
            &[trusted("Bash(command:git *)"), narrow.clone()],
            &[("guard", &battery)],
        );
        assert_eq!(found(&analyze(None, hidden)), []);
        let lax = rule("Bash(command:git *)", "requires = { trust = \"suspicious\" }");
        let blamed = composed(&[lax, narrow], &[("guard", &battery)]);
        assert_eq!(found(&analyze(None, blamed)), [(Status::New, 0, 0)]);
    }

    #[test]
    fn a_full_overlap_hidden_behind_a_stricter_rule_is_not_reported() {
        let rules = [
            trusted("Bash"),
            open("Bash(command:git *)"),
            trusted("Bash(command:git push*)"),
        ];
        assert_eq!(found(&analyze(None, composed(&rules, &[]))), []);
    }

    fn ranked(ranks: &str, rules: &[String]) -> Config {
        let root: Vec<String> = std::iter::once(format!("trust_chain = {ranks}\n"))
            .chain(rules.iter().cloned())
            .collect();
        composed(&root, &[])
    }

    fn floored(name: &str, rank: &str) -> String {
        rule(name, &format!("requires = {{ trust = {rank:?} }}"))
    }

    #[test]
    fn rules_alike_but_for_their_requirements_are_told_apart() {
        let git = "Bash(command:git *)";
        let rules = [open(git), floored(git, "middle"), floored(git, "high")];
        let analysis = analyze(None, ranked("[\"low\", \"middle\", \"high\"]", &rules));
        assert_eq!(found(&analysis), [(Status::New, 0, 1), (Status::New, 0, 2)]);
    }

    #[test]
    fn trust_floors_compare_by_rank_name_across_chains() {
        let push = "Bash(command:git push*)";
        let current = ranked("[\"low\", \"middle\", \"high\"]", &[floored(push, "high")]);
        let proposed = ranked("[\"low\", \"high\"]", &[floored(push, "high")]);
        assert_eq!(analyze(Some(current), proposed).changes, []);
        let explicit = ranked("[\"low\", \"high\"]", &[floored(push, "low")]);
        let omitted = ranked("[\"low\", \"high\"]", &[open(push)]);
        assert_eq!(analyze(Some(explicit.clone()), omitted.clone()).changes, []);
        assert_eq!(analyze(Some(omitted), explicit).changes, []);
    }

    #[test]
    fn removing_a_rule_an_earlier_one_hides_weakens_nothing() {
        let current = composed(&[open("Bash"), trusted("Bash(command:git push*)")], &[]);
        let analysis = analyze(Some(current), composed(&[open("Bash")], &[]));
        let [RuleChange::Removed { now, weakened, .. }] = &analysis.changes[..] else {
            panic!("one removed rule: {:?}", analysis.changes);
        };
        assert_eq!(
            (now, weakened),
            (
                &Successor::Rule(reference(RuleSource::Root, "host/claude-code/Bash", 0)),
                &Vec::new()
            )
        );
    }

    #[test]
    fn widening_a_root_rule_shadows_a_later_root_rule() {
        let strict = trusted("Bash(command:git push*)");
        let current = composed(&[open("Bash(command:git status)"), strict.clone()], &[]);
        let analysis = analyze(Some(current), composed(&[open("Bash(command:git *)"), strict], &[]));
        assert_eq!(found(&analysis), [(Status::New, 0, 1)]);
        assert_eq!(analysis.shadowing[0].overlap, Overlap::Full);
    }

    #[test]
    fn removing_a_battery_reports_what_now_selects_its_calls() {
        let (strict, lax) = ([trusted("Bash(command:git push*)")], [open("Bash(command:git *)")]);
        let current = composed(&[], &[("guard", &strict), ("lax", &lax)]);
        let proposed = composed(&[], &[("lax", &lax)]);
        let analysis = analyze(Some(current.clone()), proposed.clone());
        let [
            RuleChange::Removed {
                rule,
                witness,
                now,
                weakened,
                basis: Basis::Static,
            },
        ] = &analysis.changes[..]
        else {
            panic!("one removed rule: {:?}", analysis.changes);
        };
        assert_eq!(
            (rule, now, weakened),
            (
                &reference(included("guard"), "host/claude-code/Bash(command:git push*)", 0),
                &Successor::Rule(reference(included("lax"), "host/claude-code/Bash(command:git *)", 0)),
                &floor(),
            )
        );
        assert_eq!(selects(&current, claude_code(), witness), Some(0));
        assert_eq!(selects(&proposed, claude_code(), witness), Some(0));
    }

    #[test]
    fn dropping_a_requirement_is_a_weakened_change() {
        let current = composed(&[trusted("Bash(command:git push*)")], &[]);
        let analysis = analyze(Some(current), composed(&[open("Bash(command:git push*)")], &[]));
        let rule = reference(RuleSource::Root, "host/claude-code/Bash(command:git push*)", 0);
        assert_eq!(
            analysis.changes,
            [RuleChange::Changed {
                current: rule.clone(),
                proposed: rule,
                weakened: floor(),
                strengthened: Vec::new(),
                basis: Basis::Static,
            }]
        );
    }

    fn kagent(root: &[String]) -> PolicyAnalysis {
        let adapter = appa_adapter_kagent::adapter();
        Runtime::analyze_hosted(None, composed(root, &[]), adapter).expect("the policy analyzes")
    }

    fn on_server(name: &str, body: &str) -> String {
        rule(name, &format!("server = \"fs\"\n{body}"))
    }

    #[test]
    fn a_rule_for_every_server_overlaps_a_rule_for_one() {
        let strict = on_server("read_file", "requires = { trust = \"trusted\" }");
        let glob = kagent(&[open("read_file"), strict]);
        assert_eq!(found(&glob), [(Status::New, 0, 1)]);
        assert_eq!(glob.shadowing[0].overlap, Overlap::Full);
    }

    #[test]
    fn server_rules_interleave_in_authored_order() {
        let kagent_adapter = appa_adapter_kagent::adapter();
        let orders = [
            [
                open("read_file(path:/etc/*)"),
                on_server("read_file", "requires = { trust = \"trusted\" }"),
            ],
            [on_server("read_file(path:/etc/*)", "delta = {}"), trusted("read_file")],
        ];
        for [earlier, later] in orders {
            let analysis = kagent(&[earlier.clone(), later.clone()]);
            assert_eq!(found(&analysis), [(Status::New, 0, 1)]);
            let call = witness(&analysis);
            assert_eq!(call.tool.as_str(), "mcp/fs/read_file");
            assert_eq!(
                selects(&composed(&[earlier, later.clone()], &[]), kagent_adapter, call),
                Some(0)
            );
            assert!(selects(&composed(&[later], &[]), kagent_adapter, call).is_some());
        }
    }

    #[test]
    fn findings_are_new_existing_or_resolved() {
        let battery = [
            trusted("Bash(command:git push*)"),
            trusted("Read(file_path:/etc/*)"),
            trusted("Grep(pattern:secret*)"),
        ];
        let current = composed(&[open("Bash(command:git *)"), open("Read")], &[("guard", &battery)]);
        let proposed = composed(&[open("Bash(command:git *)"), open("Grep")], &[("guard", &battery)]);
        let statuses: Vec<(Status, String)> = analyze(Some(current), proposed)
            .shadowing
            .into_iter()
            .map(|finding| (finding.status, finding.earlier.tool))
            .collect();
        assert_eq!(
            statuses,
            [
                (Status::Existing, "host/claude-code/Bash(command:git *)".to_string()),
                (Status::New, "host/claude-code/Grep".to_string()),
                (Status::Resolved, "host/claude-code/Read".to_string()),
            ]
        );
    }

    #[test]
    fn an_auto_approving_authority_reports_the_rules_routed_to_it() {
        let push = trusted("Bash(command:git push*)");
        let current = composed(&[push.clone(), REVIEWER.to_string()], &[]);
        let proposed = composed(&[push, trusted("Read"), REVIEWER.to_string()], &[]);
        let routed = |analysis: PolicyAnalysis| -> Vec<(Status, Vec<RuleRef>, Vec<RuleRef>)> {
            analysis
                .auto_approval
                .into_iter()
                .map(|approval| (approval.status, approval.routed_added, approval.routed_removed))
                .collect()
        };
        let push = reference(RuleSource::Root, "host/claude-code/Bash(command:git push*)", 0);
        assert_eq!(
            routed(analyze(None, current.clone())),
            [(Status::New, vec![push], vec![])]
        );
        let read = reference(RuleSource::Root, "host/claude-code/Read", 1);
        assert_eq!(
            routed(analyze(Some(current), proposed)),
            [(Status::Existing, vec![read], vec![])]
        );
    }

    /// Byte for byte what composition stores for this root and battery on a build without rule
    /// origins.
    const STORED: &str = "[externals]\nmax_body_bytes = 65536\ntimeout_ms = 30000\n\n[policy]\nversion = 2\n\n\
                          [[policy.tool]]\nname = \"Bash(command:git *)\"\n\n[policy.tool.delta]\n\n\
                          [[policy.tool]]\nname = \"Bash(command:git push*)\"\n\n\
                          [policy.tool.requires]\ntrust = \"trusted\"\n";

    #[test]
    fn rule_origins_leave_the_stored_policy_unchanged() {
        let guard = [trusted("Bash(command:git push*)")];
        let config = composed(&[open("Bash(command:git *)")], &[("guard", &guard)]);
        assert_eq!(std::str::from_utf8(config.policy_file().bytes()), Ok(STORED));
        let origins: Vec<(RuleSource, usize)> = config
            .rule_origins
            .into_iter()
            .map(|origin| (origin.source, origin.index))
            .collect();
        assert_eq!(origins, [(RuleSource::Root, 0), (included("guard"), 0)]);
    }

    #[test]
    #[ignore = "timing, release only: cargo test --release -p appa --lib large_policy -- --ignored --nocapture"]
    fn a_large_policy_analyzes_quickly() {
        let bash = |i: usize| match i % 2 {
            0 => open(&format!("Bash(command:tool{i} *)")),
            _ => trusted(&format!("Bash(command:*tool{i}*)")),
        };
        let mcp = |i: usize| match i % 3 {
            0 => trusted(&format!("mcp__srv{}__op{i}", i % 40)),
            _ => open(&format!("mcp__srv{}__op{i}", i % 40)),
        };
        let root: Vec<String> = (0..100).map(bash).chain((0..1150).map(mcp)).collect();
        let battery: Vec<String> = (100..200).map(bash).chain((1150..2300).map(mcp)).collect();
        let current = Analyzed::compile(&composed(&root[1..], &[("guard", &battery)]), claude_code())
            .expect("the current policy compiles");
        let proposed = Analyzed::compile(&composed(&root, &[("guard", &battery)]), claude_code())
            .expect("the proposed policy compiles");
        let started = Instant::now();
        let analysis =
            appa_engine::analysis::analyze(Some(current.side()), proposed.side()).expect("the change analyzes");
        let elapsed = started.elapsed();
        eprintln!(
            "{} rules: analyzed in {elapsed:?}, {} shadowing findings",
            proposed.origins.len(),
            analysis.shadowing.len()
        );
        assert!(elapsed < Duration::from_millis(20), "{elapsed:?}");
    }
}
