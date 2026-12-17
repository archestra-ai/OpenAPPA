use std::collections::BTreeMap;

use appa_engine::audience::{
    AudienceConfig, DeclaredTemplate, NamedAudience, SelectorSpec, SourceRegistration, Within,
};
use appa_engine::authority::{Attends, DeclaredTransition, Hint};
use appa_engine::contract::{AudienceRequirement, DeltaAudience, RecipientSpec, SelectorPlaceholder, ToolDeclaration};
use appa_engine::fact::EffectKind;
use appa_engine::label::{Audience, ChainAudience, Clause, DeclaredAudience, GroupRef, ReaderId, Trust};
use appa_engine::names::{AnnotatorName, AuthorityName, GroupName, SanitizerName, TagName};
use appa_engine::profile::{BindingMode, ExecutorClass, neutral_starting_label};
use appa_engine::registry::{LoadError, MAX_CONTEXT_HINT_CHARS, MAX_HINT_CHARS};
use appa_engine::value::ToolName;

use crate::{AnnotatorBuiltin, Config, ConfigError};

/// The sources the shipped batteries declare, as a deployment's bindings would supply them.
fn declared_sources() -> Vec<SourceRegistration> {
    let source = |provider: &str, templates: Vec<DeclaredTemplate>| SourceRegistration {
        provider: appa_engine::names::ProviderName::new(provider),
        templates,
    };
    vec![
        source(
            "google-workspace",
            vec![
                DeclaredTemplate::new("viewer", Some(ChainAudience::Self_)).expect("a well-formed template"),
                DeclaredTemplate::new("full-members", Some(ChainAudience::Internal)).expect("a well-formed template"),
                DeclaredTemplate::named("group/<group-address>").expect("a well-formed template"),
            ],
        ),
        source(
            "slack",
            vec![
                DeclaredTemplate::new("viewer", Some(ChainAudience::Self_)).expect("a well-formed template"),
                DeclaredTemplate::new("full-members", Some(ChainAudience::Internal)).expect("a well-formed template"),
                DeclaredTemplate::named("user-group/<handle>").expect("a well-formed template"),
                DeclaredTemplate::named("channel/<id>").expect("a well-formed template"),
            ],
        ),
        source(
            "github",
            vec![
                DeclaredTemplate::new("viewer", Some(ChainAudience::Self_)).expect("a well-formed template"),
                DeclaredTemplate::new("org/<org>/members", Some(ChainAudience::Internal))
                    .expect("a well-formed template"),
                DeclaredTemplate::named("org/<org>/team/<team>").expect("a well-formed template"),
            ],
        ),
    ]
}

/// A policy loaded under the shipped batteries' declared sources.
fn load(policy: &str) -> Result<Config, ConfigError> {
    Config::from_toml_str_routed(policy, BTreeMap::new(), declared_sources())
}

const DECLARATIONS: &str = r#"
version = 2

[[annotator]]
name = "crm-acl"
inputs = { customer_id = "$tool_call.arguments.customer_id" }
audiences = ["finance", "insider"]

[[tool]]
name = "lookup"
parameters = { type = "object", properties = { customer_id = { type = "string" } }, required = ["customer_id"] }
annotator = "crm-acl"

[[tool]]
name = "send"
parameters = { type = "object", properties = { customer_id = { type = "string" } }, required = ["customer_id"] }
annotator = "crm-acl"

[[authority]]
name = "approver"
[authority.permits]
trust_below = "trusted"

[[sanitizer]]
name = "pii"
on = ["tool_output"]
[sanitizer.permits]
audience = { from = ["insider"], to = ["public"] }

[deployment]
dispatch = "enforced"
confined_results = ["lookup"]
"#;

#[test]
fn declaration_only_policy_builds_the_engine_registry() {
    let config = load(DECLARATIONS).expect("the policy compiles");
    assert!(
        config
            .engine()
            .registry()
            .variants(&ToolName::new("lookup"))
            .next()
            .is_some()
    );
    assert!(
        config
            .engine()
            .registry()
            .variants(&ToolName::new("send"))
            .next()
            .is_some()
    );
    assert!(
        config
            .engine()
            .registry()
            .authority(&AuthorityName::new("approver"))
            .is_some()
    );
    assert!(
        config
            .engine()
            .registry()
            .sanitizer(&SanitizerName::new("pii"))
            .is_some()
    );
    assert_eq!(config.registry_config().tools.len(), 2);
}

/// `except_tags` reaches the engine as the authority's exception, beside its scope.
#[test]
fn an_authority_excepts_the_tags_it_names() {
    let policy = DECLARATIONS
        .replace("name = \"send\"", "name = \"send\"\ntags = [\"legacy\"]")
        .replace("[authority.permits]", "except_tags = [\"legacy\"]\n[authority.permits]");
    let config = load(&policy).expect("the excepting policy compiles");
    let approver = config
        .engine()
        .registry()
        .authority(&AuthorityName::new("approver"))
        .expect("the authority registers");
    assert_eq!(approver.except, vec![appa_engine::names::TagName::new("legacy")]);
    assert!(approver.scope.is_unscoped());
}

#[test]
fn server_qualification_preserves_the_contract_and_deployment_references() {
    let qualified = DECLARATIONS.replace("name = \"lookup\"", "name = \"lookup\"\nserver = \"demo\"");
    let canonical = DECLARATIONS.replace("\"lookup\"", "\"mcp/demo/lookup\"");
    let qualified = load(&qualified).unwrap();
    let canonical = load(&canonical).unwrap();
    assert_eq!(qualified.engine().identity(), canonical.engine().identity());
    assert!(
        qualified
            .engine()
            .profile()
            .confines_result(&ToolName::new("mcp/demo/lookup"))
    );
    assert!(
        !qualified
            .engine()
            .profile()
            .confines_result(&ToolName::new("mcp/other/lookup"))
    );
}

#[test]
fn server_qualification_preserves_argument_selectors() {
    let native = "version = 2\n[[tool]]\nname = 'read(path:private*)'\nserver = 'demo'\ndescription = 'selected contract'\ntags = ['files']\n";
    let canonical = native
        .replace("read(path:private*)", "mcp/demo/read(path:private*)")
        .replace("server = 'demo'\n", "");
    assert_eq!(
        load(native).unwrap().engine().identity(),
        load(&canonical).unwrap().engine().identity()
    );
}

#[test]
fn server_qualification_rejects_ambiguous_or_unspellable_names() {
    for (name, server) in [
        ("mcp/other/read", "demo"),
        ("mcp__other__read", "demo"),
        ("read", ""),
        ("read", "bad/server"),
        ("*", "demo"),
    ] {
        let policy = format!("version = 2\n[[tool]]\nname = '{name}'\nserver = '{server}'\n");
        assert!(
            matches!(load(&policy), Err(ConfigError::ToolServer { .. })),
            "{name:?} / {server:?}"
        );
    }
}

#[test]
fn every_inline_implementation_site_is_refused() {
    let cases = [
        (
            "tool",
            "version = 2\n[[tool]]\nname = \"t\"\nimplementation = { http = { url = \"https://tool.invalid\" } }\n",
        ),
        (
            "authority",
            "version = 2\n[[authority]]\nname = \"a\"\nimplementation = { builtin = \"approve\" }\n[authority.permits]\ntrust_below = \"trusted\"\n",
        ),
        (
            "sanitizer",
            "version = 2\n[[sanitizer]]\nname = \"s\"\non = [\"tool_output\"]\nimplementation = { builtin = \"hosted\" }\n[sanitizer.permits]\ntrust = { from = \"suspicious\", to = \"trusted\" }\n",
        ),
        (
            "annotator",
            "version = 2\n[[annotator]]\nname = \"d\"\nimplementation = { url = \"https://annotator.invalid\" }\n",
        ),
    ];
    for (kind, policy) in cases {
        assert!(
            matches!(
                load(policy),
                Err(ConfigError::ForbiddenInlineBinding { kind: found, .. }) if found == kind
            ),
            "{kind} inline binding was accepted"
        );
    }
}

#[test]
fn an_inline_binding_on_the_reserved_attest_schema_is_refused() {
    let policy = "version = 2\n\
         [[sanitizer]]\nname = \"attest-schema\"\non = [\"tool_output\"]\n\
         implementation = { url = \"https://attest.invalid\" }\n\
         [sanitizer.permits]\ntrust = { from = \"suspicious\", to = \"trusted\" }\n";
    assert!(matches!(
        load(policy),
        Err(ConfigError::ForbiddenInlineBinding { kind: "sanitizer", name }) if name == "attest-schema"
    ));
}

#[test]
fn a_model_builtin_on_the_reserved_attest_schema_is_refused() {
    for builtin in ["llm", "claude-code"] {
        let policy = format!(
            "version = 2\n\
             [[sanitizer]]\nname = \"attest-schema\"\non = [\"tool_output\"]\nbuiltin = \"{builtin}\"\n\
             [sanitizer.permits]\ntrust = {{ from = \"suspicious\", to = \"trusted\" }}\n"
        );
        assert!(
            matches!(load(&policy), Err(ConfigError::ReservedSanitizerBuiltin { builtin: found }) if found == builtin),
            "attest-schema accepted builtin {builtin}"
        );
    }
}

#[test]
fn an_input_sanitizer_registers_with_its_scope_and_refuses_a_trust_mandate() {
    let policy = |mandate: &str| {
        format!(
            "version = 2\n\
             [[tool]]\nname = \"post\"\ntags = [\"outbound\"]\ndelta = {{}}\n\
             [[sanitizer]]\nname = \"redact\"\non = [\"tool_input\"]\n\
             tags = [\"outbound\"]\n\
             [sanitizer.permits]\n{mandate}\n"
        )
    };
    let config = load(&policy("audience = { from = [\"insider\"], to = [\"partner\"] }"))
        .expect("an input substitution compiles");
    let sanitizer = config
        .engine()
        .registry()
        .sanitizer(&SanitizerName::new("redact"))
        .expect("the input point registers the sanitizer");
    assert!(sanitizer.on.input && !sanitizer.on.output);
    assert!(sanitizer.scope.covers(&[TagName::new("outbound")]));
    assert!(!sanitizer.scope.covers(&[TagName::new("inbound")]));

    assert!(matches!(
        load(&policy("trust = { from = \"suspicious\", to = \"trusted\" }")),
        Err(ConfigError::Registry(LoadError::InputSanitizerTrust(name))) if name == "redact"
    ));
    assert!(matches!(
        load(
            &policy("audience = { from = [\"insider\"], to = [\"partner\"] }")
                .replace("on = [\"tool_input\"]", "on = []")
        ),
        Err(ConfigError::NoSanitizerPoint { name }) if name == "redact"
    ));
}

#[test]
fn the_audience_tables_compile_into_the_registered_configuration() {
    let policy = "version = 2\n\
         [audience]\nself = [\"slack:viewer\"]\n\
         internal = [\"slack:full-members\", \"github:org/corp/members\"]\n\
         [audience.group.finance]\nwithin = \"internal\"\n\
         from = [\"google-workspace:group/finance@corp.com\"]\n";
    let config = load(policy).expect("the audience tables load");
    let audience = &config.registry_config().audience;
    let spec = |spelled: &str| SelectorSpec::parse(spelled).expect("a stock selector parses");
    assert_eq!(
        audience.sources.iter().map(|s| s.provider.as_str()).collect::<Vec<_>>(),
        ["google-workspace", "slack", "github"],
        "exactly the referenced providers register, in catalog order"
    );
    assert_eq!(audience.self_from, [spec("slack:viewer")]);
    assert_eq!(
        audience.internal_from,
        [spec("slack:full-members"), spec("github:org/corp/members")]
    );
    assert_eq!(
        audience.groups,
        [NamedAudience {
            name: GroupName::new("finance"),
            within: Some(Within::Internal),
            from: vec![spec("google-workspace:group/finance@corp.com")],
        }]
    );
    let bare = load("version = 2\n").unwrap();
    assert_eq!(bare.registry_config().audience, AudienceConfig::default());
}

#[test]
fn an_audience_source_selector_must_fit_its_level() {
    for (case, table, expected) in [
        (
            "self reads only viewers",
            "[audience]\nself = [\"slack:full-members\"]\n",
            "source",
        ),
        (
            "internal reads only full memberships",
            "[audience]\ninternal = [\"slack:viewer\"]\n",
            "source",
        ),
        (
            "a team is not a full membership",
            "[audience]\ninternal = [\"github:org/corp/team/x\"]\n",
            "source",
        ),
        (
            "a group never reads a viewer",
            "[audience.group.g]\nfrom = [\"slack:viewer\"]\n",
            "source",
        ),
        (
            "an uncatalogued collection",
            "[audience]\nself = [\"slack:banana\"]\n",
            "source",
        ),
        (
            "an unknown provider",
            "[audience]\nself = [\"msft:viewer\"]\n",
            "provider",
        ),
        (
            "a bare word is no selector",
            "[audience]\nself = [\"banana\"]\n",
            "source",
        ),
        (
            "a group name never carries the @ mark",
            "[audience.group.\"@g\"]\nfrom = [\"slack:user-group/g\"]\n",
            "group",
        ),
        (
            "a reserved spelling is no group name",
            "[audience.group.internal]\nfrom = [\"slack:user-group/g\"]\n",
            "group",
        ),
        (
            "within targets internal only",
            "[audience.group.g]\nwithin = \"public\"\nfrom = [\"slack:user-group/g\"]\n",
            "group",
        ),
        (
            "no group is within self, which is one session's principal",
            "[audience.group.g]\nwithin = \"self\"\nfrom = [\"slack:user-group/g\"]\n",
            "group",
        ),
    ] {
        let refusal = load(&format!("version = 2\n{table}")).expect_err(case);
        let fits = match expected {
            "source" => matches!(refusal, ConfigError::BadAudienceSource { .. }),
            "provider" => matches!(refusal, ConfigError::UndeclaredProvider { .. }),
            _ => matches!(refusal, ConfigError::BadNamedAudience { .. }),
        };
        assert!(fits, "{case}: got {refusal:?}");
    }
}

#[test]
fn an_annotator_carries_the_stock_builtin_on_its_declaration() {
    let policy = |builtin: &str| {
        format!(
            "version = 2\n[[annotator]]\nname = \"classify\"\nbuiltin = \"{builtin}\"\n\
             [[annotator]]\nname = \"bound\"\n"
        )
    };
    for expected in AnnotatorBuiltin::ALL {
        let config = load(&policy(expected.wire_name())).expect("the stock builtin loads");
        let annotators: Vec<_> = config
            .annotators()
            .map(|(name, binding)| (name.as_str(), binding.builtin))
            .collect();
        assert_eq!(
            annotators,
            vec![("bound", None), ("classify", Some(expected))],
            "a bound annotator still registers"
        );
    }

    assert!(matches!(
        load(&policy("no-such")),
        Err(ConfigError::UnknownAnnotatorBuiltin { name, builtin }) if name == "classify" && builtin == "no-such"
    ));
}

/// Only a runtime built with the `archestra` feature serves that builtin; any other build
/// refuses the name as it refuses any builtin it does not know.
#[cfg(not(feature = "archestra"))]
#[test]
fn the_archestra_builtin_is_unknown_without_its_feature() {
    assert!(matches!(
        load("version = 2\n[[annotator]]\nname = \"classify\"\nbuiltin = \"archestra\"\n"),
        Err(ConfigError::UnknownAnnotatorBuiltin { name, builtin }) if name == "classify" && builtin == "archestra"
    ));
}

#[test]
fn a_tool_requires_a_registered_annotator() {
    assert!(matches!(
        load("version = 2\n[[tool]]\nname = \"lookup\"\nannotator = \"classifier\"\n"),
        Err(ConfigError::Registry(LoadError::UnknownAnnotator { tool, annotator }))
            if tool == "lookup" && annotator == "classifier"
    ));
}

#[test]
fn a_duplicate_annotator_is_refused() {
    assert!(matches!(
        load("version = 2\n[[annotator]]\nname = \"a\"\n[[annotator]]\nname = \"a\"\n"),
        Err(ConfigError::Registry(LoadError::DuplicateAnnotator(name))) if name == "a"
    ));
}

#[test]
fn beside_an_annotator_a_tool_writes_only_a_label_floor() {
    let with = |statics: &str| {
        format!(
            "version = 2\n[[annotator]]\nname = \"acl\"\n\
             [[tool]]\nname = \"send\"\nannotator = \"acl\"\n{statics}\n"
        )
    };
    assert!(load(&with("")).is_ok());
    // Metadata is not a recipe: it stays legal beside `annotator`.
    assert!(load(&with("description = \"Sends one message.\"\ntags = [\"outbound\"]")).is_ok());
    // A label floor narrows every answer, so it stays legal beside `annotator`.
    assert!(load(&with("requires = { trust = \"trusted\" }")).is_ok());
    assert!(load(&with("requires = { audience = { contains = [\"public\"] } }")).is_ok());
    assert!(load(&with("delta = { trust = \"suspicious\" }")).is_ok());
    // The floor holds before any call, so its readers are literal.
    assert!(matches!(
        load(&with("requires = { audience = { contains = [\"$to\"] } }")),
        Err(ConfigError::Registry(LoadError::AnnotatedRecipientPlaceholder { tool })) if tool == "send"
    ));
    for (field, statics) in [
        ("delta.audience", "delta = { audience = [\"public\"] }"),
        ("forwards", "forwards = { trust = \"suspicious\" }"),
        ("requires.attention", "requires = { attention = [\"blocked\"] }"),
        (
            "requires.effects",
            "requires = { effects = { contains = [\"email.sent\"] } }",
        ),
        ("effects", "effects = [\"email.sent\"]"),
    ] {
        assert!(
            matches!(
                load(&with(statics)),
                Err(ConfigError::AnnotatorWithStatics { tool, annotator, field: found })
                    if tool == "send" && annotator == "acl" && found == field
            ),
            "`{field}` beside `annotator` must be refused"
        );
    }
}

#[test]
fn the_wildcard_tool_loads_with_an_annotator_and_nothing_else() {
    let policy = "version = 2\n[[annotator]]\nname = \"any\"\n\
                  [[tool]]\nname = \"*\"\nannotator = \"any\"\n";
    let config = load(policy).expect("the wildcard loads");
    assert_eq!(
        config
            .engine()
            .registry()
            .classify(&appa_engine::value::ToolName::new("ghost")),
        Some(appa_engine::registry::ToolKind::Wildcard)
    );
    assert_ne!(
        config
            .engine()
            .registry()
            .classify(&appa_engine::value::ToolName::new("*")),
        Some(appa_engine::registry::ToolKind::Declared),
        "the wildcard's spelling names no tool"
    );
    assert_eq!(
        config.engine().registry().tools().count(),
        0,
        "the wildcard is in no listing"
    );
}

#[test]
fn a_second_wildcard_tool_is_refused() {
    let policy = "version = 2\n[[annotator]]\nname = \"any\"\n\
                  [[tool]]\nname = \"*\"\nannotator = \"any\"\n\
                  [[tool]]\nname = \"*\"\nannotator = \"any\"\n";
    assert!(matches!(
        load(policy),
        Err(ConfigError::Registry(LoadError::DuplicateWildcard))
    ));
}

#[test]
fn a_wildcard_tool_with_static_semantics_is_refused() {
    for statics in ["", "delta = {}"] {
        let policy = format!("version = 2\n[[tool]]\nname = \"*\"\n{statics}\n");
        assert!(
            matches!(load(&policy), Err(ConfigError::Registry(LoadError::WildcardStatic))),
            "a wildcard without an annotator (statics: {statics:?}) must be refused"
        );
    }
}

#[test]
fn a_wildcard_tool_with_metadata_is_refused() {
    for metadata in [
        "description = \"Anything.\"",
        "tags = [\"web\"]",
        "parameters = { type = \"object\", properties = { path = { type = \"string\" } } }",
    ] {
        let policy = format!(
            "version = 2\n[[annotator]]\nname = \"any\"\n\
             [[tool]]\nname = \"*\"\nannotator = \"any\"\n{metadata}\n"
        );
        assert!(
            matches!(load(&policy), Err(ConfigError::Registry(LoadError::WildcardMetadata))),
            "wildcard metadata {metadata:?} must be refused"
        );
    }
    let selected = "version = 2\n[[annotator]]\nname = \"any\"\n\
                    [[tool]]\nname = \"*(path:*)\"\nannotator = \"any\"\n";
    assert!(
        matches!(load(selected), Err(ConfigError::Registry(LoadError::WildcardMetadata))),
        "a wildcard with an argument selector must be refused"
    );
}

#[test]
fn a_catch_all_attention_permit_loads_and_the_wildcard_never_mixes_with_names() {
    let catch_all = "version = 2\n[[authority]]\nname = \"anyone\"\n[authority.permits]\nattention = [\"*\"]\n";
    let config = load(catch_all).expect("a catch-all permit loads");
    let anyone = config
        .engine()
        .registry()
        .authority(&AuthorityName::new("anyone"))
        .expect("the catch-all registers");
    assert_eq!(anyone.mandate.attends, Attends::Any);

    let mixed =
        "version = 2\n[[authority]]\nname = \"anyone\"\n[authority.permits]\nattention = [\"*\", \"signoff\"]\n";
    assert!(matches!(
        load(mixed),
        Err(ConfigError::MixedAttentionWildcard { context }) if context == "authority anyone"
    ));

    let reserved = "version = 2\n[[authority]]\nname = \"anyone\"\n[authority.permits]\nattention = [\"blocked\"]\n";
    assert!(matches!(
        load(reserved),
        Err(ConfigError::Registry(LoadError::ReservedMark(name))) if name == "anyone"
    ));
}

#[test]
fn a_prior_waiver_loads_apart_from_a_no_prior_waiver_and_alone_is_a_mandate() {
    let config = load(
        "version = 2\n[[authority]]\nname = \"desk\"\n[authority.permits]\n\
         effects_containing = [\"deploy\"]\nprior_effects_containing = [\"reviewed\"]\n",
    )
    .expect("both waivers load");
    let desk = config
        .engine()
        .registry()
        .authority(&AuthorityName::new("desk"))
        .expect("the authority registers");
    assert_eq!(desk.mandate.waivers, [EffectKind::new("deploy")]);
    assert_eq!(desk.mandate.prior_waivers, [EffectKind::new("reviewed")]);

    let alone =
        "version = 2\n[[authority]]\nname = \"desk\"\n[authority.permits]\nprior_effects_containing = [\"reviewed\"]\n";
    assert!(load(alone).is_ok(), "a prior waiver alone is a non-empty mandate");
    let empty = "version = 2\n[[authority]]\nname = \"desk\"\n[authority.permits]\nprior_effects_containing = []\n";
    assert!(matches!(
        load(empty),
        Err(ConfigError::Registry(LoadError::EmptyMandate(name))) if name == "desk"
    ));
}

#[test]
fn an_annotator_mandate_resolves_omitted_bounds_to_the_whole_vocabulary() {
    let policy = r#"
version = 2

[[annotator]]
name = "bounded"
ranks = ["suspicious"]
audiences = ["alice"]
marks = ["operator-signoff"]
effects = ["email.sent"]

[[annotator]]
name = "open"

[[tool]]
name = "post"
delta = { audience = ["alice", "bob"] }
effects = ["email.sent", "backup.completed"]

[[tool]]
name = "fetch"
annotator = "open"

[[tool]]
name = "classify"
annotator = "bounded"

[[authority]]
name = "reviewer"
[authority.permits]
attention = ["operator-signoff", "legal-review"]
"#;
    let config = load(policy).expect("annotator bounds load");
    let registry = config.engine().registry();

    let open = registry
        .annotator_mandate(&AnnotatorName::new("open"))
        .expect("open registers");
    assert_eq!(
        open.trust_ranks().collect::<Vec<_>>(),
        vec![Trust::new(0), Trust::new(1)]
    );
    assert_eq!(
        open.audiences().entries().collect::<Vec<_>>(),
        ["self", "internal", "alice", "bob"]
    );
    assert_eq!(
        open.marks().map(|mark| mark.as_str()).collect::<Vec<_>>(),
        ["legal-review", "operator-signoff"]
    );
    assert_eq!(
        open.effects().map(|kind| kind.as_str()).collect::<Vec<_>>(),
        ["backup.completed", "email.sent"]
    );

    let bounded = registry
        .annotator_mandate(&AnnotatorName::new("bounded"))
        .expect("bounded registers");
    assert_eq!(bounded.trust_ranks().collect::<Vec<_>>(), vec![Trust::new(0)]);
    assert_eq!(bounded.audiences().entries().collect::<Vec<_>>(), ["alice"]);
    assert_eq!(
        bounded.marks().map(|m| m.as_str()).collect::<Vec<_>>(),
        ["operator-signoff"]
    );
    assert_eq!(
        bounded.effects().map(|k| k.as_str()).collect::<Vec<_>>(),
        ["email.sent"]
    );

    assert!(matches!(
        load("version = 2\n[[annotator]]\nname = \"a\"\nranks = [\"nope\"]\n"),
        Err(ConfigError::UnknownTrustRank { .. })
    ));
}

#[test]
fn an_annotator_hint_is_runtime_owned_and_bounded() {
    let source = "version = 2\n[[annotator]]\nname = \"classifier\"\nhint = \"Suspicious means unvetted data.\"\n";
    let config = load(source).expect("the Annotator hint loads");
    let (_, binding) = config.annotators().next().expect("the Annotator is registered");
    assert_eq!(
        binding.hint.as_ref().map(Hint::as_str),
        Some("Suspicious means unvetted data.")
    );

    let without_hint =
        load("version = 2\n[[annotator]]\nname = \"classifier\"\n").expect("the unhinted Annotator loads");
    assert_eq!(
        config.engine().identity(),
        without_hint.engine().identity(),
        "advisory hints do not change policy semantics"
    );

    let overlong = "x".repeat(MAX_HINT_CHARS + 1);
    let refused = format!("version = 2\n[[annotator]]\nname = \"classifier\"\nhint = \"{overlong}\"\n");
    assert!(matches!(
        load(&refused),
        Err(ConfigError::Registry(LoadError::HintTooLong { context, len, max }))
            if context == "annotator classifier" && len == MAX_HINT_CHARS + 1 && max == MAX_HINT_CHARS
    ));
}

/// The `[deployment] hint` is runtime-owned prose: it loads beside the profile, is bounded in
/// characters, and adding, editing or removing it never moves the policy identity.
#[test]
fn the_deployment_hint_is_runtime_owned_bounded_and_outside_the_identity() {
    let hinted = |hint: &str| DECLARATIONS.replace("[deployment]", &format!("[deployment]\nhint = \"{hint}\""));
    let config = load(&hinted("corp.example and its forge are ours.")).expect("the hinted deployment loads");
    assert_eq!(
        config.deployment_hint().map(|hint| hint.as_str()),
        Some("corp.example and its forge are ours.")
    );
    let base = load(DECLARATIONS).expect("loads");
    assert_eq!(base.deployment_hint(), None);
    assert_eq!(load(&hinted(" ")).expect("loads").deployment_hint(), None);

    let identity = |source: &str| load(source).expect("loads").engine().identity();
    assert_eq!(
        identity(&hinted("corp.example and its forge are ours.")),
        identity(DECLARATIONS)
    );
    assert_eq!(identity(&hinted("only corp.example is ours.")), identity(DECLARATIONS));

    assert!(load(&hinted(&"é".repeat(MAX_CONTEXT_HINT_CHARS))).is_ok());
    assert!(matches!(
        load(&hinted(&"é".repeat(MAX_CONTEXT_HINT_CHARS + 1))),
        Err(ConfigError::Registry(LoadError::HintTooLong { context, len, max }))
            if context == "deployment" && len == MAX_CONTEXT_HINT_CHARS + 1 && max == MAX_CONTEXT_HINT_CHARS
    ));
}

#[test]
fn an_empty_annotator_audience_mandate_closes_it_to_public_answers() {
    let policy = r#"
version = 2

[[annotator]]
name = "acl"
audiences = []

[[tool]]
name = "post"
delta = { audience = ["alice"] }

[[tool]]
name = "fetch"
annotator = "acl"
"#;
    let config = load(policy).expect("the public-only mandate loads");
    let mandate = config
        .engine()
        .registry()
        .annotator_mandate(&AnnotatorName::new("acl"))
        .expect("acl registers");
    assert!(mandate.audiences().is_empty(), "no named audience is admissible");
}

#[test]
fn a_wildcard_covers_a_confined_result_the_policy_never_names() {
    let policy = r#"
version = 2

[deployment]
dispatch = "enforced"
confined_results = ["unwritten"]

[[annotator]]
name = "acl"

[[tool]]
name = "*"
annotator = "acl"
"#;
    load(policy).expect("the wildcard covers the confined tool");
}

#[test]
fn an_annotator_audience_bound_lists_symbolic_audiences_and_readers() {
    let with = |audiences: &str| {
        format!(
            "version = 2\n[audience.group.team]\nfrom = [\"slack:user-group/team\"]\n[[annotator]]\nname = \"acl\"\naudiences = {audiences}\n"
        )
    };
    let config = load(&with(
        "[\"alice\", \"@team\", \"internal\", \"self\", \"@slack:user-group/eng\", \"bob\"]",
    ))
    .expect("a symbolic bound loads");
    assert_eq!(
        config
            .engine()
            .registry()
            .annotator_mandate(&AnnotatorName::new("acl"))
            .expect("acl registers")
            .audiences()
            .entries()
            .collect::<Vec<_>>(),
        ["self", "internal", "@team", "@slack:user-group/eng", "alice", "bob"]
    );
    for (case, audiences) in [
        ("`public`", "[\"public\"]"),
        ("a placeholder", "[\"$to\"]"),
        ("an empty spelling", "[\"\"]"),
        ("a repeated entry", "[\"@team\", \"@team\"]"),
    ] {
        assert!(
            matches!(load(&with(audiences)), Err(ConfigError::BadAudience { .. })),
            "{case} must be refused in an annotator's `audiences`"
        );
    }
    assert!(
        load(&with("[\"@nobody\"]")).is_err(),
        "a group no configuration serves does not route"
    );
}

#[test]
fn a_written_audience_list_refuses_a_repeated_entry() {
    let with =
        |audience: &str| format!("version = 2\n[[tool]]\nname = \"post\"\ndelta = {{ audience = {audience} }}\n");
    assert!(load(&with("[\"alice\", \"bob\"]")).is_ok());
    for repeated in ["[\"alice\", \"alice\"]", "[\"a@CORP.example\", \"a@corp.example\"]"] {
        assert!(
            matches!(load(&with(repeated)), Err(ConfigError::BadAudience { .. })),
            "{repeated} names one reader twice"
        );
    }
}

#[test]
fn an_input_reads_a_tool_call_value() {
    let policy = |spelling: &str| {
        format!(
            "version = 2\n[[annotator]]\nname = \"r\"\ninputs = {{ subject = \"{spelling}\" }}\n\
             [[tool]]\nname = \"lookup\"\ndescription = \"d\"\n\
             parameters = {{ type = \"object\", properties = {{ id = {{ type = \"string\" }} }}, required = [\"id\"] }}\n\
             annotator = \"r\"\n"
        )
    };
    for supported in [
        "$tool_call",
        "$tool_call.name",
        "$tool_call.description",
        "$tool_call.arguments",
        "$tool_call.arguments.id",
    ] {
        assert!(load(&policy(supported)).is_ok(), "{supported} is an input source");
    }
    for unsupported in [
        "$tool",
        "$tool_call.foo",
        "$tool_call.arguments.id.deep",
        "$tool_call.arguments.",
        "$input.repo",
        "$context",
        "id",
    ] {
        assert!(
            matches!(
                load(&policy(unsupported)),
                Err(ConfigError::UnknownCallSource { annotator, input, spelling })
                    if annotator == "r" && input == "subject" && spelling == unsupported
            ),
            "{unsupported} is not a tool-call value"
        );
    }
}

#[test]
fn a_mapped_argument_input_needs_a_required_top_level_property() {
    let policy = |parameters: &str| {
        format!(
            "version = 2\n[[annotator]]\nname = \"acl\"\ninputs = {{ subject = \"$tool_call.arguments.id\" }}\n\
             [[tool]]\nname = \"lookup\"\nannotator = \"acl\"\n{parameters}\n"
        )
    };
    assert!(
        load(&policy(
            "parameters = { type = \"object\", properties = { id = { type = \"string\" } }, required = [\"id\"] }"
        ))
        .is_ok()
    );
    for (case, parameters) in [
        ("an open schema", ""),
        (
            "an optional property",
            "parameters = { type = \"object\", properties = { id = { type = \"string\" } } }",
        ),
        (
            "another property",
            "parameters = { type = \"object\", properties = { cc = { type = \"string\" } }, required = [\"cc\"] }",
        ),
    ] {
        assert!(
            matches!(
                load(&policy(parameters)),
                Err(ConfigError::AnnotatorInput { tool, annotator, input, .. })
                    if tool == "lookup" && annotator == "acl" && input == "subject"
            ),
            "{case} must refuse the argument input"
        );
    }
}

#[test]
fn a_description_input_needs_a_declared_description() {
    let policy = |description: &str| {
        format!(
            "version = 2\n[[annotator]]\nname = \"acl\"\ninputs = {{ what = \"$tool_call.description\" }}\n\
             [[tool]]\nname = \"lookup\"\nannotator = \"acl\"\n{description}\n"
        )
    };
    assert!(load(&policy("description = \"Looks one customer up.\"")).is_ok());
    assert!(matches!(
        load(&policy("")),
        Err(ConfigError::AnnotatorInput { tool, input, .. }) if tool == "lookup" && input == "what"
    ));
}

#[test]
fn an_annotator_name_is_an_opaque_non_empty_string() {
    let policy = "version = 2\n[[annotator]]\nname = \"a.b\"\n\
        [[tool]]\nname = \"lookup\"\ndescription = \"Looks up a value.\"\nannotator = \"a.b\"\n";
    assert!(load(policy).is_ok());
    assert!(matches!(
        load("version = 2\n[[annotator]]\nname = \"\"\n"),
        Err(ConfigError::BadAnnotatorName(name)) if name.is_empty()
    ));
}

#[test]
fn an_audience_argument_binding_implies_a_required_string_in_parameters() {
    use appa_engine::params::PropertyFault;
    let policy = |parameters: &str| {
        format!(
            "version = 2\n[[tool]]\nname = \"send\"\n{parameters}\nrequires = {{ audience = {{ contains = [\"$to\"] }} }}\ndelta = {{}}\n"
        )
    };
    for parameters in [
        "",
        "parameters = { type = \"object\", properties = { cc = { type = \"string\" } }, required = [\"cc\"] }",
        "parameters = { type = \"object\", properties = { envelope = { type = \"object\", properties = { to = { type = \"string\" } }, required = [\"to\"] } }, required = [\"envelope\"] }",
        "parameters = { type = \"object\", properties = { to = { type = \"string\" } } }",
        "parameters = { type = \"object\", properties = { to = { type = \"string\", enum = [\"ops\"] }, body = { type = \"string\" } }, required = [\"to\"] }",
    ] {
        let config = load(&policy(parameters)).unwrap_or_else(|error| panic!("must load: {error}\n{parameters}"));
        let schema = config
            .engine()
            .registry()
            .variants(&ToolName::new("send"))
            .next()
            .and_then(ToolDeclaration::declared)
            .expect("send is declared")
            .parameters
            .normalized();
        assert_eq!(schema["properties"]["to"]["type"], "string", "{parameters}");
        assert!(
            schema["required"]
                .as_array()
                .is_some_and(|required| required.contains(&serde_json::json!("to"))),
            "{parameters}"
        );
    }
    let integer =
        policy("parameters = { type = \"object\", properties = { to = { type = \"integer\" } }, required = [\"to\"] }");
    assert!(matches!(
        load(&integer),
        Err(ConfigError::Registry(LoadError::AudienceBindingSchema { argument, fault, .. }))
            if argument == "to" && fault == PropertyFault::NotString
    ));
    let static_recipients =
        "version = 2\n[[tool]]\nname = \"send\"\nrequires = { audience = { contains = [\"finance\"] } }\ndelta = {}\n";
    assert!(load(static_recipients).is_ok());
}

#[test]
fn the_deployment_table_compiles_into_the_validated_profile() {
    let config = load(DECLARATIONS).expect("the policy compiles");
    let profile = config.engine().profile();
    assert_eq!(
        profile.executor_class(&ToolName::new("lookup")),
        ExecutorClass::Enforced
    );
    assert!(profile.confines_result(&ToolName::new("lookup")));
    assert!(!profile.confines_result(&ToolName::new("send")));
    assert_eq!(profile.binding(), BindingMode::Harness);
    assert!(!profile.context_control());
    assert_eq!(
        profile.starting_label(),
        &neutral_starting_label(config.engine().registry().trust_chain())
    );
}

#[test]
fn an_absent_deployment_table_is_the_no_coverage_default_and_refuses_covered_constructs() {
    let plain = load("version = 2\n[[tool]]\nname = \"t\"\ndelta = {}\n").expect("loads");
    assert_eq!(
        plain.engine().profile().executor_class(&ToolName::new("t")),
        ExecutorClass::Assumed
    );
    let uncovered = DECLARATIONS.replace(
        "[deployment]\ndispatch = \"enforced\"\nconfined_results = [\"lookup\"]\n",
        "",
    );
    assert!(matches!(
        load(&uncovered),
        Err(ConfigError::Registry(LoadError::OutputSanitizerUncovered { .. }))
    ));
}

#[test]
fn deployment_tokens_and_exception_conflicts_are_load_errors() {
    let base = "version = 2\n[[tool]]\nname = \"t\"\ndelta = {}\n";
    let with = |table: &str| format!("{base}\n[deployment]\n{table}\n");
    for bad_token in [
        "dispatch = \"trusted\"",
        "binding = \"content\"",
        "provider_surfaces = { web_search = \"proxied\" }",
    ] {
        assert!(matches!(load(&with(bad_token)), Err(ConfigError::Parse(_))));
    }
    assert!(matches!(
        load(&with("starting_label = { audience = \"everyone\" }")),
        Err(ConfigError::BadDeploymentToken {
            field: "starting_label audience",
            ..
        })
    ));
    assert!(matches!(
        load(&with("assumed_tools = [\"t\"]\nprovider_run_tools = [\"t\"]")),
        Err(ConfigError::ConflictingExecutorException { tool }) if tool == "t"
    ));
    assert!(matches!(
        load(&with("confined_results = [\"ghost\"]")),
        Err(ConfigError::Registry(LoadError::UnknownDeploymentTool { .. }))
    ));
}

#[test]
fn the_wildcard_is_part_of_the_policy_identity() {
    let identity = |source: &str| load(source).expect("loads").engine().identity();
    let base = "version = 2\n\n[[annotator]]\nname = \"acl\"\n\n[[annotator]]\nname = \"other\"\n\n[[tool]]\nname = \"post\"\ndelta = {}\n";
    let with_wildcard = format!("{base}\n[[tool]]\nname = \"*\"\nannotator = \"acl\"\n");
    let with_other = format!("{base}\n[[tool]]\nname = \"*\"\nannotator = \"other\"\n");
    assert_ne!(
        identity(base),
        identity(&with_wildcard),
        "adding the wildcard changes what an unwritten tool call does"
    );
    assert_ne!(
        identity(&with_wildcard),
        identity(&with_other),
        "rerouting the wildcard changes who annotates the long tail"
    );
}

#[test]
fn hints_and_limits_never_move_the_policy_identity() {
    let identity = |source: &str| load(source).expect("loads").engine().identity();
    let base = identity(DECLARATIONS);
    let hinted = DECLARATIONS.replace(
        "name = \"approver\"",
        "name = \"approver\"\nhint = \"the wire-approval desk\"",
    );
    assert_eq!(identity(&hinted), base);
    let capped = format!("{DECLARATIONS}\n[limits]\nplanner_cap = 7\n");
    assert_eq!(identity(&capped), base);
    let weakened = DECLARATIONS.replace("dispatch = \"enforced\"", "dispatch = \"assumed\"");
    assert_ne!(identity(&weakened), base);
}

/// A policy that exercises every field the identity document covers, in the TOML both identity
/// algorithms read.
const IDENTITY_FIXTURE: &str = r#"
version = 2

[audience]
internal = ["slack:full-members"]

[audience.group.team]
within = "internal"
from = ["slack:user-group/team"]

[audience.group.board]
from = ["slack:user-group/board"]

[[annotator]]
name = "crm-acl"
inputs = { customer_id = "$tool_call.arguments.customer_id" }
audiences = ["internal", "@team"]

[[tool]]
name = "lookup"
parameters = { type = "object", properties = { customer_id = { type = "string" } }, required = ["customer_id"] }
annotator = "crm-acl"

[[tool]]
name = "read"
tags = ["crm"]
delta = { trust = "suspicious", audience = ["alice", "@team"] }

[[tool]]
name = "review"
description = "Records a review."
delta = {}
effects = ["reviewed"]

[[tool]]
name = "post"
tags = ["outbound"]
parameters = { type = "object", properties = { to = { type = "string" } }, required = ["to"] }
requires = { trust = "trusted", audience = { contains = ["@board"] }, effects = { contains = ["reviewed"], excludes = ["revoked"] }, attention = ["legal-review"] }
delta = {}

[[authority]]
name = "officer"
tags = ["crm"]
[authority.permits]
trust_below = "trusted"
attention = ["legal-review"]

[[sanitizer]]
name = "redact"
on = ["tool_output"]
tags = ["crm"]
[sanitizer.permits]
audience = { from = ["alice"], to = ["internal"] }

[deployment]
dispatch = "enforced"
confined_results = ["read"]
"#;

/// The policy identity is a function of the compiled policy alone: the same source loads to the
/// same identity, and a policy that decides differently has another.
#[test]
fn the_policy_identity_names_the_compiled_policy() {
    let identity = |source: &str| load(source).expect("the fixture loads").engine().identity();
    assert_eq!(identity(IDENTITY_FIXTURE), identity(IDENTITY_FIXTURE));
    assert_ne!(identity(IDENTITY_FIXTURE), identity(DECLARATIONS));
    let forwarding = IDENTITY_FIXTURE.replace(
        "name = \"review\"\n",
        "name = \"review\"\nforwards = { trust = \"suspicious\" }\n",
    );
    assert_ne!(
        identity(IDENTITY_FIXTURE),
        identity(&forwarding),
        "what a tool forwards is part of the policy"
    );
}

/// The identity `IDENTITY_FIXTURE` loaded to before mandates could waive a prior. A policy that
/// declares no prior waiver keeps it byte for byte; declaring one moves it.
const IDENTITY_FIXTURE_DIGEST: &str = "ebef4dcf80cd5461661f8b74483147686279a42d20ead293660cedc21dfc4782";

#[test]
fn a_policy_without_a_prior_waiver_keeps_its_identity() {
    let digest = |source: &str| -> String {
        let identity = load(source).expect("the fixture loads").engine().identity();
        identity.bytes().iter().map(|byte| format!("{byte:02x}")).collect()
    };
    assert_eq!(digest(IDENTITY_FIXTURE), IDENTITY_FIXTURE_DIGEST);
    let empty = IDENTITY_FIXTURE.replace(
        "attention = [\"legal-review\"]\n\n[[sanitizer]]",
        "attention = [\"legal-review\"]\nprior_effects_containing = []\n\n[[sanitizer]]",
    );
    assert_ne!(
        empty, IDENTITY_FIXTURE,
        "the replacement lands in the officer's permits"
    );
    assert_eq!(digest(&empty), IDENTITY_FIXTURE_DIGEST);
    let waiving = IDENTITY_FIXTURE.replace(
        "attention = [\"legal-review\"]\n\n[[sanitizer]]",
        "attention = [\"legal-review\"]\nprior_effects_containing = [\"reviewed\"]\n\n[[sanitizer]]",
    );
    assert_ne!(digest(&waiving), IDENTITY_FIXTURE_DIGEST);
}

#[test]
fn compiled_tool_parameters_are_normalized_in_policy_identity() {
    let config = load(
        "version = 2\n[[tool]]\nname = \"t\"\nparameters = { type = \"object\", properties = { value = { type = \"string\" } } }\n",
    )
    .expect("the schema compiles");
    let tool = config
        .engine()
        .registry()
        .variants(&ToolName::new("t"))
        .next()
        .expect("the tool is registered");
    assert_eq!(
        tool.parameters().normalized(),
        serde_json::json!({
            "type": "object",
            "properties": { "value": { "type": "string" } },
            "required": [],
            "additionalProperties": false
        })
    );
}

#[test]
fn a_requires_within_loads_and_imposes_no_requirement() {
    let config = load(
        r#"
version = 2

[[tool]]
name = "send"
requires = { audience = { within = ["internal"], contains = ["alice"] } }
delta = {}

[[tool]]
name = "post"
requires = { audience = { within = ["@"] } }
delta = {}
"#,
    )
    .expect("a policy writing `within` loads");
    let declared = |name: &str| {
        config
            .engine()
            .registry()
            .variants(&ToolName::new(name))
            .next()
            .and_then(ToolDeclaration::declared)
            .cloned()
            .expect("the tool is declared")
    };
    assert_eq!(
        declared("send").requires.audience_requirements(),
        [AudienceRequirement::Includes(RecipientSpec::Static(
            DeclaredAudience::restricted([ReaderId::new("alice")])
        ))]
    );
    assert!(declared("post").requires.audience_requirements().is_empty());
}

#[test]
fn a_declared_group_mention_loads_when_routed_and_refuses_at_load_when_not() {
    let policy = r#"
version = 2

[audience]
internal = ["slack:full-members"]

[audience.group.team]
within = "internal"
from = ["slack:user-group/team"]

[audience.group.board]
from = ["slack:user-group/board"]

[audience.group.officers]
from = ["slack:user-group/officers"]

[[tool]]
name = "read"
delta = { audience = ["auditor", "@team"] }

[[tool]]
name = "send"
requires = { audience = { contains = ["@board"] } }
delta = {}

[[authority]]
name = "officer"
[authority.permits]
audience_missing = ["@officers"]

[[sanitizer]]
name = "declassify"
on = ["tool_output"]
[sanitizer.permits]
audience = { from = ["internal"], to = ["@team"] }

[deployment]
dispatch = "enforced"
confined_results = ["read", "send"]
"#;
    let mention = |name: &str, readers: &[&str]| {
        DeclaredAudience::Union(
            Clause::new(
                [],
                [GroupRef::Named(GroupName::new(name))],
                readers.iter().map(|reader| ReaderId::new(*reader)),
            )
            .expect("the fixture readers are literal"),
        )
    };
    let config = load(policy).expect("routed group mentions load");
    let registry = config.engine().registry();
    assert_eq!(
        registry
            .audience()
            .groups()
            .map(|group| group.name.as_str())
            .collect::<Vec<_>>(),
        ["board", "officers", "team"]
    );
    let read = registry
        .variants(&ToolName::new("read"))
        .next()
        .expect("read registers")
        .declared()
        .expect("read is declared");
    assert_eq!(
        read.delta.audience.as_ref(),
        Some(&DeltaAudience::Static(mention("team", &["auditor"])))
    );
    let officer = registry
        .authority(&AuthorityName::new("officer"))
        .expect("officer registers");
    assert_eq!(officer.mandate.reader_ceiling, Some(mention("officers", &[])));
    match &registry
        .sanitizer(&SanitizerName::new("declassify"))
        .expect("declassify registers")
        .transition
    {
        DeclaredTransition::Audience { from_includes, to } => {
            assert_eq!(
                from_includes,
                &DeclaredAudience::Union(Clause::new([ChainAudience::Internal], [], []).expect("a chain clause"))
            );
            assert_eq!(to, &mention("team", &[]));
        }
        other => panic!("expected an audience transition, got {other:?}"),
    }

    let unrouted = policy.replace("[audience.group.board]\nfrom = [\"slack:user-group/board\"]\n", "");
    assert!(matches!(
        load(&unrouted),
        Err(ConfigError::Registry(LoadError::UnroutableAudience { .. }))
    ));

    for (case, replacement) in [
        ("bare @", "contains = [\"@\"]"),
        ("public beside a group", "contains = [\"public\", \"@board\"]"),
    ] {
        let malformed = policy.replace("contains = [\"@board\"]", replacement);
        assert!(
            matches!(load(&malformed), Err(ConfigError::BadAudience { .. })),
            "{case} loads"
        );
    }

    let routed = "version = 2\n\
         [audience.group.team]\nfrom = [\"slack:user-group/team\"]\n\
         [[tool]]\nname = \"t\"\ndelta = {}\n";
    let bare = "version = 2\n[[tool]]\nname = \"t\"\ndelta = {}\n";
    let symbolic = load(&format!(
        "{routed}[deployment]\nstarting_label = {{ audience = [\"@team\"] }}\n"
    ))
    .expect("a routed symbolic starting label loads");
    assert_eq!(
        symbolic.engine().profile().starting_label().audience,
        Audience::of_declared(&mention("team", &[]))
    );
    load(&format!("{routed}[boundary]\naudience = [\"@team\"]\n")).expect("a routed symbolic boundary label loads");
    assert!(matches!(
        load(&format!(
            "{bare}[deployment]\nstarting_label = {{ audience = [\"@team\"] }}\n"
        )),
        Err(ConfigError::Registry(LoadError::UnroutableAudience { .. }))
    ));
    assert!(matches!(
        load(&format!("{bare}[boundary]\naudience = [\"@team\"]\n")),
        Err(ConfigError::BadAudience { .. })
    ));
}
#[test]
fn a_string_token_and_a_reader_list_are_different_audience_shapes() {
    let base = "version = 2\n[[tool]]\nname = \"t\"\ndelta = {}\n";
    let starting = |audience: &str| {
        let policy = format!("{base}[deployment]\nstarting_label = {{ audience = {audience} }}\n");
        load(&policy)
            .expect("a public starting label loads")
            .engine()
            .profile()
            .starting_label()
            .clone()
    };
    assert_eq!(starting("\"public\""), starting("[\"public\"]"));

    let delta = |audience: &str| {
        let policy = format!(
            "version = 2\n[[tool]]\nname = \"t\"\ndelta = {{ audience = {audience} }}\n\
             [deployment]\ndispatch = \"enforced\"\nconfined_results = [\"t\"]\n"
        );
        load(&policy)
    };
    assert!(
        delta("\"public\"").is_err(),
        "a tool delta audience is a reader list, never a token"
    );
    assert!(matches!(delta("[]"), Err(ConfigError::BadAudience { .. })));
}

#[test]
fn a_sanitizer_transition_and_a_component_tag_list_keep_every_member() {
    let policy = "version = 2\n\
         [audience.group.auditors]\nfrom = [\"slack:user-group/auditors\"]\n\
         [audience.group.reviewers]\nfrom = [\"slack:user-group/reviewers\"]\n\
         [[tool]]\nname = \"read\"\ntags = [\"hr\", \"crm\"]\ndelta = { audience = [\"alice\", \"bob\"] }\n\
         [[sanitizer]]\nname = \"redact\"\non = [\"tool_output\"]\ntags = [\"hr\", \"crm\"]\n\
         [sanitizer.permits]\naudience = { from = [\"alice\", \"@auditors\"], to = [\"alice\", \"@reviewers\"] }\n\
         [[authority]]\nname = \"officer\"\ntags = [\"hr\", \"crm\"]\n\
         [authority.permits]\naudience_missing = [\"alice\", \"bob\"]\n\
         [deployment]\ndispatch = \"enforced\"\nconfined_results = [\"read\"]\n";
    let config = load(policy).expect("lists of more than one member load");
    let registry = config.engine().registry();
    let redact = registry
        .sanitizer(&SanitizerName::new("redact"))
        .expect("redact registers");
    assert_eq!(redact.scope.tags.len(), 2);
    match &redact.transition {
        DeclaredTransition::Audience { from_includes, to } => {
            let expected = |group: &str| {
                DeclaredAudience::Union(
                    Clause::new([], [GroupRef::Named(GroupName::new(group))], [ReaderId::new("alice")]).unwrap(),
                )
            };
            assert_eq!(from_includes, &expected("auditors"));
            assert_eq!(to, &expected("reviewers"));
        }
        other => panic!("expected an audience transition, got {other:?}"),
    }
    let officer = registry
        .authority(&AuthorityName::new("officer"))
        .expect("officer registers");
    assert_eq!(officer.scope.tags.len(), 2);
    assert_eq!(
        officer.mandate.reader_ceiling,
        Some(DeclaredAudience::restricted([
            ReaderId::new("alice"),
            ReaderId::new("bob")
        ]))
    );
}

/// A selector placeholder is a contract over the call: it stands alone in its list, each
/// argument it reads is a required string of the tool's schema, and its spelling fits a
/// template some declared provider serves. Naming the provider is what registers it.
#[test]
fn a_selector_placeholder_reads_one_declared_collection_per_call() {
    let channel =
        r#"{ type = "object", properties = { channel_id = { type = "string" } }, required = ["channel_id"] }"#;
    let tool = |parameters: &str, contract: &str| {
        format!("version = 2\n[[tool]]\nname = \"read_channel\"\nparameters = {parameters}\n{contract}\n")
    };
    let delta = "delta = { audience = [\"@slack:channel/$channel_id\"] }";
    let placeholder = SelectorPlaceholder::parse("slack:channel/$channel_id").expect("a placeholder spelling");

    let config = load(&tool(channel, delta)).expect("a placeholder delta loads");
    let read = config
        .engine()
        .registry()
        .variants(&ToolName::new("read_channel"))
        .next()
        .and_then(ToolDeclaration::declared)
        .expect("read_channel is declared");
    assert_eq!(read.delta.audience, Some(DeltaAudience::Selector(placeholder.clone())));
    assert_eq!(
        config
            .engine()
            .registry()
            .audience()
            .providers()
            .iter()
            .collect::<Vec<_>>(),
        ["slack"],
        "a placeholder names its provider into the policy"
    );
    let floor = "requires = { audience = { contains = [\"@slack:channel/$channel_id\"] } }";
    let send = load(&tool(channel, floor)).expect("a placeholder floor loads");
    let send = send
        .engine()
        .registry()
        .variants(&ToolName::new("read_channel"))
        .next()
        .and_then(ToolDeclaration::declared)
        .expect("read_channel is declared");
    assert_eq!(
        send.requires.audience_requirements(),
        [AudienceRequirement::Includes(RecipientSpec::Selector(placeholder))]
    );

    let integer =
        r#"{ type = "object", properties = { channel_id = { type = "integer" } }, required = ["channel_id"] }"#;
    for (case, policy, expected) in [
        (
            "beside another entry",
            tool(
                channel,
                "delta = { audience = [\"@slack:channel/$channel_id\", \"alice\"] }",
            ),
            "spelling",
        ),
        (
            "beside another entry in a floor",
            tool(
                channel,
                "requires = { audience = { contains = [\"alice\", \"@slack:channel/$channel_id\"] } }",
            ),
            "spelling",
        ),
        (
            "an argument the schema declares as another type",
            tool(integer, delta),
            "schema",
        ),
        (
            "a template the provider does not declare",
            tool(channel, "delta = { audience = [\"@slack:room/$channel_id\"] }"),
            "selector",
        ),
        (
            "a variable where the template is literal",
            tool(channel, "delta = { audience = [\"@slack:$channel_id\"] }"),
            "selector",
        ),
        (
            "a provider no source declares",
            tool(channel, "delta = { audience = [\"@msft:channel/$channel_id\"] }"),
            "provider",
        ),
        (
            "a provider-run tool",
            tool(channel, delta) + "[deployment]\nprovider_run_tools = [\"read_channel\"]\n",
            "provider-run",
        ),
    ] {
        let refusal = load(&policy).expect_err(case);
        let fits = match expected {
            "spelling" => matches!(refusal, ConfigError::BadAudience { .. }),
            "schema" => matches!(
                &refusal,
                ConfigError::Registry(LoadError::AudienceBindingSchema { argument, .. }) if argument == "channel_id"
            ),
            "selector" => matches!(
                refusal,
                ConfigError::Registry(LoadError::UnroutableAudience {
                    fault: appa_engine::audience::Unroutable::UnknownSelector { .. },
                    ..
                })
            ),
            "provider" => matches!(
                refusal,
                ConfigError::Registry(LoadError::UnroutableAudience {
                    fault: appa_engine::audience::Unroutable::UnknownProvider(_),
                    ..
                })
            ),
            _ => matches!(refusal, ConfigError::Registry(LoadError::ProviderRunPlaceholder { .. })),
        };
        assert!(fits, "{case}: got {refusal:?}");
    }
}

/// A mandate placeholder is read per call: it admits exactly the collection the routed
/// call's arguments spell, so every routed tool carries the argument as a required string, and the wildcard —
/// whose calls the policy does not describe — cannot route through it.
#[test]
fn an_annotator_mandate_placeholder_binds_to_each_routed_tools_arguments() {
    let policy = |tool: &str| {
        format!("version = 2\n[[annotator]]\nname = \"acl\"\naudiences = [\"@slack:channel/$channel_id\"]\n{tool}")
    };
    let routed = "[[tool]]\nname = \"read_channel\"\nparameters = { type = \"object\", properties = { channel_id = { type = \"string\" } }, required = [\"channel_id\"] }\nannotator = \"acl\"\n";
    let config = load(&policy(routed)).expect("a mandate placeholder loads");
    let mandate = config
        .engine()
        .registry()
        .annotator_mandate(&AnnotatorName::new("acl"))
        .expect("acl registers");
    assert_eq!(
        mandate.audiences().entries().collect::<Vec<_>>(),
        ["@slack:channel/$channel_id"]
    );
    assert_eq!(
        mandate
            .instantiate(&serde_json::json!({ "channel_id": "C1" }))
            .expect("C1 fills the placeholder")
            .audiences()
            .entries()
            .collect::<Vec<_>>(),
        ["@slack:channel/C1"]
    );
    assert!(config.engine().registry().audience().providers().contains("slack"));

    let unbound = "[[tool]]\nname = \"read_channel\"\nannotator = \"acl\"\n";
    let implied = load(&policy(unbound)).expect("the mandate's argument implies its schema");
    let Some(ToolDeclaration::Annotated { parameters, .. }) = implied
        .engine()
        .registry()
        .variants(&ToolName::new("read_channel"))
        .next()
    else {
        panic!("read_channel is Annotator-routed");
    };
    let schema = parameters.normalized();
    assert_eq!(schema["properties"]["channel_id"]["type"], "string");
    assert_eq!(schema["required"], serde_json::json!(["channel_id"]));
    let wildcard = "[[tool]]\nname = \"*\"\nannotator = \"acl\"\n";
    assert!(matches!(
        load(&policy(wildcard)),
        Err(ConfigError::Registry(LoadError::WildcardPlaceholderMandate(name))) if name == "acl"
    ));
}

/// A provider is part of the policy exactly when the policy names it — by an `[audience]`
/// selector, a mention in a contract or a mandate, or a placeholder — and no other
/// declared source enters the registry or the identity.
#[test]
fn a_provider_enters_the_policy_when_a_contract_or_mandate_names_it() {
    let providers = |policy: &str| {
        load(policy)
            .expect("the policy loads")
            .engine()
            .registry()
            .audience()
            .providers()
            .iter()
            .cloned()
            .collect::<Vec<_>>()
    };
    assert!(providers("version = 2\n[[tool]]\nname = \"t\"\n").is_empty());
    assert_eq!(
        providers("version = 2\n[[tool]]\nname = \"t\"\ndelta = { audience = [\"@github:org/corp/team/x\"] }\n"),
        ["github"]
    );
    assert_eq!(
        providers(
            "version = 2\n[[tool]]\nname = \"t\"\nrequires = { audience = { contains = [\"@google-workspace:group/eng@corp.com\"] } }\n"
        ),
        ["google-workspace"]
    );
    assert_eq!(
        providers("version = 2\n[[annotator]]\nname = \"acl\"\naudiences = [\"@slack:user-group/eng\"]\n"),
        ["slack"]
    );
}

/// `forwards` is a literal: it labels content the call sends whatever its arguments say, so
/// no entry reads them. It loads like `delta`, and a source collection it names registers
/// its provider, whose members the check then asks for.
#[test]
fn forwards_loads_as_a_literal_and_its_sources_are_consulted() {
    let tool = |forwards: &str| {
        format!(
            "version = 2\n[[tool]]\nname = \"mail_report\"\n\
             parameters = {{ type = \"object\", properties = {{ to = {{ type = \"string\" }} }}, required = [\"to\"] }}\n\
             forwards = {forwards}\nrequires = {{ audience = {{ contains = [\"alice\"] }} }}\n"
        )
    };
    let config = load(&tool(
        "{ trust = \"suspicious\", audience = [\"@slack:user-group/eng\"] }",
    ))
    .expect("a literal forwards loads");
    let engine = config.engine().clone().at(
        appa_engine::profile::DeploymentName::new("default"),
        appa_engine::profile::PolicyRevision::FIRST,
    );
    let declared = engine
        .registry()
        .variants(&ToolName::new("mail_report"))
        .next()
        .and_then(ToolDeclaration::declared)
        .expect("mail_report is declared")
        .clone();
    let eng = GroupRef::Source {
        provider: "slack".to_string(),
        selector: "user-group/eng".to_string(),
    };
    assert_eq!(declared.forwards.trust, Some(Trust::new(0)));
    assert_eq!(
        declared.forwards.audience,
        Some(DeltaAudience::Static(DeclaredAudience::Union(
            Clause::new([], [eng.clone()], []).expect("a group clause")
        )))
    );
    assert_eq!(
        engine.registry().audience().providers().iter().collect::<Vec<_>>(),
        ["slack"]
    );

    let trajectory = appa_engine::value::TrajectoryId::new("t");
    let opening = engine
        .open_trajectory(
            &trajectory,
            appa_engine::profile::PolicyFileKey::of(b"policy"),
            None,
            Default::default(),
        )
        .expect("the trajectory opens")
        .into_unsealed();
    let view = engine.view(&trajectory, opening, 1).expect("the opening replays");
    let asked = engine.handle(
        &view,
        appa_engine::transition::EngineEvent::Proposals(appa_engine::transition::ProposalBatch {
            occurrence: None,
            id: appa_engine::transition::ProposalBatchId::new("b1"),
            trajectory: trajectory.clone(),
            provider_results: Vec::new(),
            proposals: vec![appa_engine::transition::ProposedCall {
                tool: ToolName::new("mail_report"),
                arguments: br#"{"to":"alice"}"#.to_vec(),
                annotation: None,
            }],
            spawn: None,
            offer_nonce: appa_engine::value::OfferNonce::new([7; 32]),
            evidence: Vec::new(),
            audience: appa_engine::audience::AudienceEvidence::default(),
        }),
    );
    assert!(
        matches!(
            asked,
            Err(appa_engine::transition::TransitionError::MembershipNeeded { ref needed })
                if needed.contains(&appa_engine::label::SymbolicAtom::Group(eng.clone()))
        ),
        "{asked:?}"
    );

    for refused in [
        "{ audience = [\"$to\"] }",
        "{ audience = [\"@slack:channel/$to\"] }",
        "{ trust = \"unknown\" }",
        "{ audience = { resolver = \"acl\" } }",
        "{ trust = \"suspicious\", annotator = \"acl\" }",
    ] {
        assert!(load(&tool(refused)).is_err(), "forwards = {refused} must be refused");
    }
}

#[test]
fn requires_read_from_json_matches_the_same_table_in_a_contract() {
    let config = load(
        r#"
version = 2

[[tool]]
name = "post"
parameters = { type = "object", properties = { to = { type = "string" } }, required = ["to"] }
requires = { trust = "trusted", audience = { contains = ["$to"] }, effects = { contains = ["reviewed"], excludes = ["revoked"] }, attention = ["legal-review"] }
delta = {}
"#,
    )
    .expect("the policy loads");
    let declared = config
        .engine()
        .registry()
        .variants(&ToolName::new("post"))
        .next()
        .and_then(ToolDeclaration::declared)
        .cloned()
        .expect("the tool is declared");
    let chain = &config.registry_config().trust_chain;
    let parsed = crate::parse_requires(
        &serde_json::json!({
            "trust": "trusted",
            "audience": { "contains": ["$to"] },
            "effects": { "contains": ["reviewed"], "excludes": ["revoked"] },
            "attention": ["legal-review"]
        }),
        chain,
        "post",
    )
    .expect("the same table reads from JSON");
    assert_eq!(parsed, declared.requires);

    let refused = |value: serde_json::Value| crate::parse_requires(&value, chain, "probe").map(|_| ());
    assert!(matches!(
        refused(serde_json::json!({ "audiences": { "contains": ["public"] } })),
        Err(ConfigError::BadRequires { reason, .. }) if reason.contains("unknown field `audiences`")
    ));
    assert!(matches!(
        refused(serde_json::json!({ "trust": "vetted" })),
        Err(ConfigError::UnknownTrustRank { name, .. }) if name == "vetted"
    ));
}

#[test]
fn an_annotated_route_can_declare_a_human_reviewed_no_answer_fallback() {
    let policy = r#"
version = 2
trust_chain = ["suspicious", "trusted"]

[[annotator]]
name = "classifier"

[[authority]]
name = "operator"
permits = { attention = ["annotator-unavailable"] }

[[tool]]
name = "fetch"
annotator = "classifier"
on_no_answer = { delta = { trust = "suspicious" }, forwards = {}, requires = { attention = ["annotator-unavailable"] } }
"#;
    let config = load(policy).expect("a reviewed no-answer fallback loads");
    let declaration = config
        .engine()
        .registry()
        .declaration(
            &config
                .engine()
                .resolve_call(ToolName::new("fetch"), b"{}")
                .expect("the call resolves"),
        )
        .expect("fetch is declared");
    let fallback = declaration.on_no_answer().expect("the route carries its fallback");
    assert_eq!(fallback.delta().trust, Some(Trust::new(0)));
    assert_eq!(
        fallback
            .requires
            .attention_marks()
            .iter()
            .map(|mark| mark.as_str())
            .collect::<Vec<_>>(),
        ["annotator-unavailable"]
    );
}

#[test]
fn a_no_answer_fallback_requires_an_annotator_forwards_and_human_attention() {
    assert!(matches!(
        load("version = 2\n[[tool]]\nname = \"fetch\"\non_no_answer = { forwards = {}, requires = { attention = [\"review\"] } }\n"),
        Err(ConfigError::FallbackWithoutAnnotator { tool }) if tool == "fetch"
    ));
    assert!(matches!(
        load(
            "version = 2\n[[annotator]]\nname = \"classifier\"\n[[tool]]\nname = \"fetch\"\nannotator = \"classifier\"\non_no_answer = { forwards = {}, requires = { attention = [] } }\n"
        ),
        Err(ConfigError::FallbackWithoutAttention { tool }) if tool == "fetch"
    ));
    assert!(load(
        "version = 2\n[[annotator]]\nname = \"classifier\"\n[[tool]]\nname = \"fetch\"\nannotator = \"classifier\"\non_no_answer = { requires = { attention = [\"review\"] } }\n"
    )
    .is_err());
}

#[test]
fn the_wildcard_route_can_declare_a_no_answer_fallback() {
    let policy = r#"
version = 2
trust_chain = ["suspicious", "trusted"]

[[annotator]]
name = "classifier"

[[authority]]
name = "operator"
permits = { attention = ["annotator-unavailable"] }

[[tool]]
name = "*"
annotator = "classifier"
on_no_answer = { forwards = {}, requires = { attention = ["annotator-unavailable"] } }
"#;
    let config = load(policy).expect("a wildcard fallback loads");
    let declaration = config
        .engine()
        .registry()
        .declaration(
            &config
                .engine()
                .resolve_call(ToolName::new("anything_at_all"), b"{}")
                .expect("the call resolves"),
        )
        .expect("the wildcard covers an undeclared tool");
    assert!(declaration.on_no_answer().is_some());
}

/// A recorder binds to the declaration that names it: the first matching selector wins, a call
/// the explicit declarations do not cover falls to the wildcard's recorder, and a declaration
/// that names none has none.
#[test]
fn a_recorder_follows_the_declaration_a_call_selects() {
    let config = load(
        r#"
version = 2

[[annotator]]
name = "file-tracker"

[[tool]]
name = "Write(file_path:/scratch/*)"
delta = {}

[[tool]]
name = "Write"
annotator = "file-tracker"
recorder = "file-tracker"

[[tool]]
name = "*"
annotator = "file-tracker"
recorder = "catch-all"
"#,
    )
    .expect("the policy loads");
    let engine = config.engine();
    let recorder = |tool: &str, arguments: &str| {
        let call = engine
            .resolve_call(ToolName::new(tool), arguments.as_bytes())
            .expect("the call resolves");
        engine.recorder(&call).map(|name| name.as_str().to_string())
    };
    assert_eq!(recorder("Write", r#"{"file_path":"/scratch/a"}"#), None);
    assert_eq!(
        recorder("Write", r#"{"file_path":"/repo/a"}"#).as_deref(),
        Some("file-tracker")
    );
    assert_eq!(recorder("Unwritten", "{}").as_deref(), Some("catch-all"));
    assert_eq!(
        engine
            .registry()
            .recorders()
            .into_iter()
            .map(|name| name.as_str())
            .collect::<Vec<_>>(),
        ["catch-all", "file-tracker"]
    );
}
