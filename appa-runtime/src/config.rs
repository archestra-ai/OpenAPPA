//! Configuration: one immutable `appa.toml` with the policy and the
//! external bindings. The harness adapter is a CLI flag on the
//! binary, not configuration.
//!
//! # Composition laws
//!
//! A root config lists policy files under `include`; each included file is a *fragment*.
//! [`Config::load`] composes every fragment under the root into one document, the policy
//! file the deployment stores. A host composes batteries it holds in memory by the same
//! rules ([`Config::hosted_composed`], [`Config::hosted_included`]). `Composition` applies
//! laws 3 to 8; the property tests in `composition_laws` check them.
//!
//! **Order**
//!
//! 1. Fragments compose in `include` order. A glob entry such as `mcp/*.toml` composes its
//!    matches in file-name order at its own place in the list, and skips a file that another
//!    entry names alone. An entry for the base of a battery that declares targets composes
//!    the target's policy first, then the base (`target_policies`). A file composes once:
//!    a second entry that reaches it is refused.
//! 2. Include order decides only the order of the composed declarations: tool rules match
//!    root first, then each fragment's in composition order, and the order is part of the
//!    deployment's identity. No other outcome of composition depends on include order:
//!    which declarations are replaced, which bindings stay, which sanitizers and
//!    confinements are left out, and the set of `confined_results`.
//!
//! **Replacement**
//!
//! 3. A root `[[policy.annotator]]` or `[[policy.sanitizer]]` replaces one included
//!    declaration with the same name. A second included declaration with that name is
//!    refused at composition ([`ConfigError::DuplicateComponent`]), so composition never
//!    silently chooses between two fragments.
//! 4. An included binding of a component the root declares is dropped when the root binds
//!    the component or its declaration names a builtin. For an Annotator, the root's
//!    binding alone is enough: the root need not declare it. Otherwise the binding stays
//!    and binds the root's declaration. The included binding is dropped whole, with its
//!    credentials. This reads only the root, so it holds whichever fragment declares the
//!    component and whichever binds it, in any order.
//!
//! **Leaving out unbound sanitizers**
//!
//! 5. Composition leaves out a sanitizer name, with every declaration of it, when all of
//!    these hold: the root does not declare it, no declaration of it names a builtin, it is
//!    not `attest-schema`, and the composed `[externals.sanitizers]` does not bind it. Leaving
//!    one out only removes remedies; it never permits a flow.
//! 6. An included `confined_results` entry is dropped when all of these hold: the root does
//!    not confine the tool itself, a left-out or replaced output sanitizer reaches it
//!    through the rules for the tool in the fragments that confine it, and no remaining
//!    output sanitizer reaches it through any composed rule for the tool. So composition never
//!    drops a confinement that a remaining sanitizer reaches, whether the root declares it,
//!    a builtin implements it or the deployment binds it, and never drops one a fragment
//!    keeps for its own sake, such as withholding a result with effects.
//! 7. A sanitizer reaches a result as in the engine's
//!    [`Scope::covers`](appa_engine::authority::Scope::covers): with no tags, or
//!    `tags = []`, it reaches every result; with tags, it reaches a result when a rule for
//!    the tool shares one of them. A rule for the tool is one with its name, with or
//!    without an argument selector, an `mcp/*/` rule for its tool name, or the wildcard
//!    where neither of those is a bare contract. `attest-schema` runs on a child's return,
//!    never on a tool result, so it reaches no confined result.
//! 8. Composition keeps every sanitizer binding, including one no composed declaration
//!    names. Opening treats such a binding as idle: it is not validated and starts no
//!    backend. A binding of `attest-schema` is never idle, and opening refuses it.
//!
//! Law 7 reads the tool rules before `[aliases.tool]` lowering, so a canonical `tool/…`
//! rule does not reach the client tool it lowers to.

pub mod aliases;
#[cfg(test)]
mod composition_laws;
pub mod edit;
pub mod tool_aliases;

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use appa_engine::analysis::{RuleOrigin, RuleSource};
use appa_engine::audience::{DeclaredTemplate, SelectorTemplate, SourceRegistration, well_formed_reader};
use appa_engine::authority::{ContextHint, HintTooLong};
use appa_engine::label::{ChainAudience, ReaderId};
use appa_engine::names::{ContextProviderName, ProviderName, SanitizerName};
use appa_package::BatteryTarget;
use appa_policy::AnnotatorBuiltin;
use appa_runtime_api::PrincipalSource;
use serde::Deserialize;

use crate::api::ExternalRole;
pub use aliases::{AliasFamily, Aliases};

/// Each child-credential variable a battery's helpers read, bound to the key the host's
/// own store holds its value under. The runtime never looks a key up; see
/// [`Config::credentials`].
pub(crate) type CredentialBindings = BTreeMap<String, String>;

/// Whether a configuration holds the secrets it names. A deferred one was parsed without
/// them, for a structural check: it never serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Keys {
    Resolved,
    Deferred,
}

/// Where a document's secrets come from while it parses.
#[derive(Clone, Copy)]
enum KeySource<'a> {
    Lookup(&'a dyn Fn(&str) -> Option<String>),
    Deferred,
}

impl KeySource<'_> {
    fn keys(self) -> Keys {
        match self {
            KeySource::Lookup(_) => Keys::Resolved,
            KeySource::Deferred => Keys::Deferred,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub(crate) credential_store: Option<crate::credentials::CredentialStore>,
    /// The one person whose own credentials this process's environment holds. Never read from
    /// the document: only a battery check, which one person runs for one person, names them.
    pub(crate) environment_principal: Option<appa_engine::label::ReaderId>,
    keys: Keys,
    policy: PolicyFile,
    pub(crate) aliases: Aliases,
    credentials: CredentialBindings,
    pub(crate) inventory: appa_runtime_api::inventory::ToolInventory,
    pub externals: Externals,
    /// Deployment knobs that describe this machine's reporting posture, not its policy.
    /// Deliberately outside [`PolicyFile`]: changing one must not move the policy file key
    /// that every session's opening binds to.
    pub reporting: Reporting,
    included_batteries: Vec<String>,
    /// Where each `[[policy.tool]]` rule of the stored policy was written, in order; empty for
    /// a configuration not composed here, whose rules read as the root's.
    pub(crate) rule_origins: Vec<RuleOrigin>,
    /// Whether the deployment serves `appa/do_something`. Never read from the document: a
    /// replay opts in with [`Config::with_do_something`], so no policy file can serve it.
    pub(crate) do_something: crate::do_something::DoSomething,
}

/// What this deployment reports about itself, and to whom.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reporting {
    /// May an agent send a report on its own, through the `yell` tool? Off unless the
    /// deployment says otherwise, so an upgrade never starts an agent reporting.
    pub agent_yell: bool,
}

/// The runtime's own environment namespace: its wiring (`APPA_CONFIG`, `APPA_DB`,
/// `APPA_GATE`, …) and every secret a `token_env` names. Nothing in it reaches a child
/// process, so a bearer token this runtime sends and a gate variable that would recurse a
/// consult both stay in this process.
pub(crate) const RUNTIME_VARIABLE_PREFIX: &str = "APPA_";

/// The namespace a `command` external's own credential lives in — a battery's provider
/// token, which the runtime never reads and never sends. A child inherits nothing of the
/// runtime's namespace by default; the variables its binding names are put back, and only
/// from this namespace, so a credential reaches the one command that reads it and no other.
/// A `url` binding's `token_env` may not name a variable here, so the passthrough cannot
/// become a way to hand a subprocess a secret this runtime holds.
pub(crate) const PROVIDER_CREDENTIAL_PREFIX: &str = "APPA_PROVIDER_";

/// How the platform's environment compares variable names.
#[derive(Clone, Copy)]
pub(crate) enum NameCase {
    Exact,
    /// Windows: `appa_token` and `APPA_TOKEN` name one variable.
    AsciiInsensitive,
}

pub(crate) const PLATFORM_NAME_CASE: NameCase = match cfg!(windows) {
    true => NameCase::AsciiInsensitive,
    false => NameCase::Exact,
};

impl NameCase {
    /// Whether `name` lies in the namespace `prefix` opens, as names compare under `self`.
    pub(crate) fn in_namespace(self, name: &std::ffi::OsStr, prefix: &str) -> bool {
        let prefix = prefix.as_bytes();
        let head = name.as_encoded_bytes().get(..prefix.len());
        match self {
            NameCase::Exact => head == Some(prefix),
            NameCase::AsciiInsensitive => head.is_some_and(|head| head.eq_ignore_ascii_case(prefix)),
        }
    }
}

/// The effective policy file: deterministic TOML bytes after includes
/// compose, and the policy value parsed from those bytes. The stored
/// value and bytes always describe the same deployment.
#[derive(Debug, Clone)]
pub struct PolicyFile {
    bytes: Vec<u8>,
    value: toml::Value,
}

impl PolicyFile {
    fn new(bytes: Vec<u8>, value: toml::Value) -> PolicyFile {
        PolicyFile { bytes, value }
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn value(&self) -> &toml::Value {
        &self.value
    }
}

/// The `[externals]` `timeout_ms` and `max_body_bytes` a host supplies for a hosted document
/// that states neither, in place of the defaults a file takes, and what the host itself
/// serves. A document that states a setting keeps its own.
#[derive(Debug, Clone)]
pub struct HostDefaults {
    pub consult_timeout: Duration,
    pub max_body_bytes: usize,
    /// The endpoint that serves the `archestra` annotator builtin. No policy text can name
    /// one, so a document that declares the builtin opens only where the host supplies it.
    #[cfg(feature = "archestra")]
    pub archestra: Option<ArchestraEndpoint>,
}

impl HostDefaults {
    /// The two settings, and nothing the host serves.
    pub const fn new(consult_timeout: Duration, max_body_bytes: usize) -> HostDefaults {
        HostDefaults {
            consult_timeout,
            max_body_bytes,
            #[cfg(feature = "archestra")]
            archestra: None,
        }
    }
}

/// Where the embedding host answers an `archestra` consult, and the bearer token it
/// expects. Each attempt is one `POST` of `{"system", "input", "schema"}` — the rendered
/// model prompt — plus, for a consult made on a trajectory, `"attribution": {"root",
/// "trajectory", "call_id"?}`. The 2xx body is the answer object itself. The URL follows every
/// endpoint's rules: `https` anywhere, cleartext `http` only to loopback.
#[cfg(feature = "archestra")]
#[derive(Debug, Clone)]
pub struct ArchestraEndpoint {
    url: String,
    token: Token,
}

#[cfg(feature = "archestra")]
impl ArchestraEndpoint {
    pub fn new(url: String, token: String) -> ArchestraEndpoint {
        ArchestraEndpoint {
            url,
            token: Token::new(token),
        }
    }
}

/// One battery a host composes under its root document: the name the host lists it
/// under, which is what errors and [`Config::included_batteries`] say, its base policy
/// text, the text of its target policy for the host's deployment target when it has
/// one, and the runtime variables its externals may read. A battery is another
/// author's text: whatever `token_env` it names, the runtime would send to the URL
/// beside it, so a variable the host did not grant is refused.
#[derive(Debug, Clone, Copy)]
pub struct HostedBattery<'a> {
    pub name: &'a str,
    pub base: &'a str,
    pub target: Option<&'a str>,
    pub token_env: &'a [&'a str],
}

/// The variable that names the deployment target a file-loaded runtime composes each
/// battery for.
pub const BATTERY_TARGET_VARIABLE: &str = "APPA_BATTERY_TARGET";

/// The deployment target this process composes batteries for: single-user unless
/// [`BATTERY_TARGET_VARIABLE`] names another.
pub fn battery_target() -> Result<BatteryTarget, ConfigError> {
    match std::env::var_os(BATTERY_TARGET_VARIABLE) {
        None => Ok(BatteryTarget::SingleUser),
        Some(value) => {
            let value = value.to_string_lossy();
            BatteryTarget::parse(&value).ok_or_else(|| ConfigError::InvalidBatteryTarget {
                value: value.into_owned(),
            })
        }
    }
}

/// The variable that opts a served runtime into reading a session's principal off the wire.
pub const SESSION_PRINCIPAL_VARIABLE: &str = "APPA_SESSION_PRINCIPAL";

/// Where this process reads a session principal from: nowhere unless
/// [`SESSION_PRINCIPAL_VARIABLE`] names the wire.
pub fn principal_source() -> Result<PrincipalSource, ConfigError> {
    match std::env::var_os(SESSION_PRINCIPAL_VARIABLE) {
        None => Ok(PrincipalSource::None),
        Some(value) => {
            let value = value.to_string_lossy();
            PrincipalSource::parse(&value).ok_or_else(|| ConfigError::InvalidPrincipalSource {
                value: value.into_owned(),
            })
        }
    }
}

/// Why a host could not answer an include entry of a root document it composes with
/// [`Config::hosted_included`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IncludeResolution {
    /// The host holds no battery under this spelling.
    Unknown,
    /// The host holds one but cannot serve it now: a package that fails its own
    /// validation, a store that cannot be read.
    Unavailable(String),
}

/// Whether a hosted root document may list the batteries that compose under it.
/// [`Config::hosted_included`] is the one entry point that admits `include`, and it
/// consumes the list, so the document it stores carries none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IncludeAdmission {
    Refused,
    Consumed,
}

/// The API providers the `llm` builtin speaks to. Closed: the transport is compiled in
/// per provider, so a name outside this set is a configuration refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmProvider {
    Anthropic,
    OpenAi,
    Gemini,
    Ollama,
}

impl LlmProvider {
    pub fn as_str(self) -> &'static str {
        match self {
            LlmProvider::Anthropic => "anthropic",
            LlmProvider::OpenAi => "openai",
            LlmProvider::Gemini => "gemini",
            LlmProvider::Ollama => "ollama",
        }
    }

    fn parse(name: &str) -> Option<LlmProvider> {
        match name {
            "anthropic" => Some(LlmProvider::Anthropic),
            "openai" => Some(LlmProvider::OpenAi),
            "gemini" => Some(LlmProvider::Gemini),
            "ollama" => Some(LlmProvider::Ollama),
            _ => None,
        }
    }
}

/// The registered externals, validated and resolved: the implementation every
/// bound component runs on, and the deployment-wide tables. Every `url`, `command` and
/// model consult carries an explicit timeout and byte cap and fails closed; a loaded
/// module's call carries the byte cap only.
#[derive(Debug, Clone)]
pub struct Externals {
    /// The budget of one `url` or `command` consult or recorder delivery, and the default
    /// jev budget. A `claude-code` or `llm` consult runs under its own table's budget.
    pub timeout: Duration,
    /// How long a human review may stay open before the runtime treats
    /// it as no answer. Deliberately separate from
    /// `timeout`, which bounds a machine consult: a person reads the
    /// arguments and thinks. It also bounds the MCP session's
    /// keep-alive, because a review outliving its session cannot be
    /// answered.
    pub review_timeout: Duration,
    /// The cap on every external's answer and model's output, and on every tool result
    /// body: a larger result reaches the model as a placeholder.
    pub max_body_bytes: usize,
    pub authorities: BTreeMap<String, Implementation>,
    pub sanitizers: BTreeMap<String, Implementation>,
    /// One implementation per policy-declared `[[annotator]]` that names no `builtin` on
    /// its declaration. An Annotator that carries a stock builtin takes no entry here.
    pub annotators: BTreeMap<String, Transport>,
    /// One entry per audience source provider the policy's `[audience]` table references,
    /// under the provider's name, plus one per entry a provider's `lookup` names.
    pub audience: BTreeMap<String, AudienceBinding>,
    /// One context provider per `[externals.context.<name>]`, under its name: asked about
    /// every call an Annotator judges, before the Annotator.
    pub context: BTreeMap<String, Transport>,
    /// The deployer's instruction on reading each context provider's facts, for every provider
    /// in `context` that declares a `hint`.
    pub context_hints: BTreeMap<ContextProviderName, ContextHint>,
    /// One recorder per `[externals.recorders.<name>]`, under its name: delivered the dispatch
    /// records of every call whose declaration names it, after they are appended. Never
    /// consulted: a recorder neither denies nor delays a call.
    pub recorders: BTreeMap<String, Transport>,
    /// Deployment knobs for the stock `claude-code` builtin.
    pub claude_code: ClaudeCode,
    /// The profile the stock `llm` builtin consults, where the deployment declares one.
    pub llm: Option<LlmProfile>,
    /// The profile the stock `jev` annotator consults, where the deployment declares one.
    pub jev: Option<JevProfile>,
    /// The host's endpoint for the `archestra` builtin, where the host supplies one.
    #[cfg(feature = "archestra")]
    pub archestra: Option<Endpoint>,
}

impl Externals {
    /// Whether some consulted command acts for the session principal.
    #[cfg(feature = "daemon")]
    pub(crate) fn acts_for_a_person(&self) -> bool {
        let components = self.authorities.values().chain(self.sanitizers.values());
        components
            .filter_map(|implementation| match implementation {
                Implementation::Transport(transport) => Some(transport),
                Implementation::Builtin(_) => None,
            })
            .chain(self.annotators.values())
            .chain(self.context.values())
            .chain(
                self.audience
                    .values()
                    .filter_map(|binding| match &binding.implementation {
                        AudienceImplementation::Transport(transport) => Some(transport),
                        AudienceImplementation::Readers(_) => None,
                    }),
            )
            .any(|transport| matches!(transport, Transport::Command(command) if command.principal.is_some()))
    }

    /// The authorities a person answers: those bound to the `hitl` builtin.
    pub(crate) fn people(&self) -> std::collections::BTreeSet<String> {
        self.authorities
            .iter()
            .filter(|(_, bound)| matches!(bound, Implementation::Builtin(name) if name == crate::external::HITL))
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// The limits of `builtin`'s table, where the deployment declares one.
    pub(crate) fn model_limits(&self, builtin: AnnotatorBuiltin) -> Option<ModelLimits> {
        match builtin {
            AnnotatorBuiltin::ClaudeCode => Some(self.claude_code.limits),
            AnnotatorBuiltin::Llm => self.llm.as_ref().map(|llm| llm.limits),
            AnnotatorBuiltin::Jev => self.jev.as_ref().map(|jev| jev.limits),
            #[cfg(feature = "archestra")]
            AnnotatorBuiltin::Archestra => self.archestra.as_ref().map(|_| ModelLimits::MODEL_CALL),
        }
    }

    /// The longest budget any one machine consult of this deployment runs under.
    pub(crate) fn longest_consult(&self) -> Duration {
        AnnotatorBuiltin::ALL
            .into_iter()
            .filter_map(|builtin| self.model_limits(builtin))
            .map(|limits| limits.timeout)
            .fold(self.timeout, Duration::max)
    }

    /// The lookup routing these bindings declare: each redirected audience provider and
    /// the entry that answers its member lookups.
    pub(crate) fn lookup_targets(&self) -> BTreeMap<String, String> {
        self.audience
            .iter()
            .filter_map(|(name, binding)| Some((name.clone(), binding.lookup.clone()?)))
            .collect()
    }

    /// The audience sources these bindings declare: each entry with selector templates,
    /// as the policy compiles under them.
    pub(crate) fn source_registrations(&self) -> Vec<SourceRegistration> {
        self.audience
            .iter()
            .filter(|(_, binding)| !binding.templates.is_empty())
            .map(|(name, binding)| SourceRegistration {
                provider: ProviderName::new(name.clone()),
                templates: binding.templates.clone(),
            })
            .collect()
    }
}

/// The audience sources a composed document declares, read from its `[externals.audience]`
/// table: what a stored policy file compiles under at replay, and what a file that does not
/// load is described with. An entry without `selectors` — a roster — declares no source.
pub fn source_registrations_of(document: &toml::Value) -> Result<Vec<SourceRegistration>, ConfigError> {
    let Some(entries) = document
        .get("externals")
        .and_then(|externals| externals.get("audience"))
        .and_then(toml::Value::as_table)
    else {
        return Ok(Vec::new());
    };
    let mut sources = Vec::new();
    for (provider, entry) in entries {
        let Some(selectors) = entry.get("selectors") else {
            continue;
        };
        let selectors: Vec<SelectorDeclaration> =
            selectors
                .clone()
                .try_into()
                .map_err(|error: toml::de::Error| ConfigError::SelectorDeclaration {
                    provider: provider.clone(),
                    template: String::new(),
                    reason: format!("`selectors` is a list of `{{ template, feeds }}` tables: {error}"),
                })?;
        sources.push(SourceRegistration {
            provider: ProviderName::new(provider.clone()),
            templates: declare_templates(provider, &selectors)?,
        });
    }
    Ok(sources)
}

/// One `selectors` entry of an `[externals.audience.<provider>]` binding, as written: the
/// template the source serves and what its collections may feed.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct SelectorDeclaration {
    template: String,
    feeds: Option<String>,
}

/// The templates one source declares under `selectors`. `feeds` names what the collections
/// may feed beyond named audiences and direct mentions: `self` or `internal`. A source
/// declares at least one template and none twice.
fn declare_templates(provider: &str, selectors: &[SelectorDeclaration]) -> Result<Vec<DeclaredTemplate>, ConfigError> {
    let refused = |template: &str, reason: String| ConfigError::SelectorDeclaration {
        provider: provider.to_string(),
        template: template.to_string(),
        reason,
    };
    let mut templates: Vec<DeclaredTemplate> = Vec::new();
    for selector in selectors {
        let spelled = selector.template.as_str();
        let template = SelectorTemplate::new(spelled).map_err(|malformed| refused(spelled, malformed.to_string()))?;
        let feeds = match &selector.feeds {
            None => None,
            Some(level) => Some(ChainAudience::parse(level).ok_or_else(|| {
                refused(
                    spelled,
                    "`feeds` names a built-in audience: `self` or `internal`".to_string(),
                )
            })?),
        };
        if templates.iter().any(|known| known.template == template) {
            return Err(refused(spelled, "is declared twice".to_string()));
        }
        templates.push(DeclaredTemplate { template, feeds });
    }
    if templates.is_empty() {
        return Err(refused("", "`selectors` declares no template".to_string()));
    }
    Ok(templates)
}

/// The lookup routing a composed document declares, read from its `[externals.audience]`
/// table: what a stored policy file compiles under at replay, and what a file that does not
/// load is described with.
pub(crate) fn lookup_targets_of(document: &toml::Value) -> BTreeMap<String, String> {
    document
        .get("externals")
        .and_then(|externals| externals.get("audience"))
        .and_then(toml::Value::as_table)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|(name, entry)| Some((name.clone(), entry.get("lookup")?.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

/// One model builtin's consult limits: the budget of one consult, its wait for a permit
/// included, and how many of its consults the runtime runs at once. Each model builtin
/// reads its own from its `[externals.*]` table as `timeout_ms` and `max_concurrent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelLimits {
    pub timeout: Duration,
    pub max_concurrent: usize,
}

/// The budget of one `claude-code` or `llm` consult when its table names none. A model call
/// runs for tens of seconds, so it never inherits `externals.timeout_ms`, which bounds an
/// HTTP round trip.
const DEFAULT_MODEL_TIMEOUT: Duration = Duration::from_secs(60);

/// How many jev consults the runtime runs at once when `[externals.jev]` names no
/// `max_concurrent`. A consult is one small HTTPS request of about 0.3 s, so the default
/// admits two command batches' worth; it bounds the requests a burst sends TypeSafe (a
/// hedge or retry adds at most two per consult) and the connections it opens.
pub(crate) const DEFAULT_JEV_CONCURRENCY: usize = 16;

impl ModelLimits {
    /// The limits of a `claude-code` or `llm` table that names neither.
    pub(crate) const MODEL_CALL: ModelLimits = ModelLimits {
        timeout: DEFAULT_MODEL_TIMEOUT,
        max_concurrent: 4,
    };

    /// The limits a table declares over `default`. A zero refuses, as the shared timeout does.
    fn declared(
        section: &'static str,
        timeout_ms: Option<u64>,
        max_concurrent: Option<u32>,
        default: ModelLimits,
    ) -> Result<ModelLimits, ConfigError> {
        let zero = |field| ConfigError::ModelLimitTooSmall { section, field, min: 1 };
        Ok(ModelLimits {
            timeout: match timeout_ms {
                Some(0) => return Err(zero("timeout_ms")),
                Some(ms) => Duration::from_millis(ms),
                None => default.timeout,
            },
            max_concurrent: match max_concurrent {
                Some(0) => return Err(zero("max_concurrent")),
                Some(count) => count as usize,
                None => default.max_concurrent,
            },
        })
    }
}

/// How this deployment runs the stock `claude-code` builtin. `command` overrides the
/// executable (a service environment often strips `PATH`); `model` pins the model the
/// consult runs on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeCode {
    pub command: PathBuf,
    pub model: String,
    pub limits: ModelLimits,
}

impl Default for ClaudeCode {
    /// The usable defaults every construction path shares — the `claude` on `PATH`, the
    /// `sonnet` alias, and the model-consult limits, never an empty command.
    fn default() -> ClaudeCode {
        ClaudeCode {
            command: "claude".into(),
            model: "sonnet".to_string(),
            limits: ModelLimits::MODEL_CALL,
        }
    }
}

/// The `[externals.llm]` profile, validated: its endpoint rules are a `url` binding's
/// (`https` anywhere, cleartext `http` only to loopback, no credentials in the URL, the
/// token from an `APPA_*` variable). `url` is `None` where the provider's own API host
/// serves; `key` is `None` where the profile names no `token_env`.
#[derive(Debug, Clone)]
pub struct LlmProfile {
    pub provider: LlmProvider,
    pub model: String,
    pub url: Option<String>,
    pub key: Option<ProfileKey>,
    pub limits: ModelLimits,
}

impl LlmProfile {
    /// Why this profile cannot serve a consult, where it cannot: the variable it names is
    /// not set, or it names none and its provider needs a key.
    pub fn missing_key(&self) -> Option<MissingKey> {
        match &self.key {
            Some(key) => key.missing(),
            None if self.provider == LlmProvider::Ollama => None,
            None => Some(MissingKey::Undeclared {
                provider: self.provider.as_str(),
            }),
        }
    }
}

/// Why a model profile cannot serve a consult.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MissingKey {
    #[error("its token_env {var} is not set")]
    Unset { var: String },
    #[error("the {provider} provider needs a token_env, and only ollama runs without a key")]
    Undeclared { provider: &'static str },
}

/// The `[externals.jev]` profile, validated. The key goes only to the TypeSafe API, or to
/// the endpoint the operator's own environment names in [`JEV_URL_VARIABLE`]; no policy or
/// battery text can move it elsewhere. That fixed destination is why `token_env` may name a
/// `APPA_PROVIDER_*` variable here, which a `url` binding may not.
#[derive(Debug, Clone)]
pub struct JevProfile {
    pub url: String,
    pub key: ProfileKey,
    pub limits: ModelLimits,
}

/// A model profile's key as the configuration read it. A profile whose variable is not set
/// still loads, so a battery installs before its key is exported; a deployment that
/// consults the profile refuses to open until the variable is set. A deferred key was
/// never asked for: its configuration only validates.
#[derive(Debug, Clone)]
pub enum ProfileKey {
    Set(Token),
    Unset { var: String },
    Deferred,
}

impl ProfileKey {
    fn read(var: String, keys: KeySource<'_>) -> ProfileKey {
        let KeySource::Lookup(lookup) = keys else {
            return ProfileKey::Deferred;
        };
        match lookup(&var) {
            Some(value) if !value.is_empty() => ProfileKey::Set(Token::new(value)),
            _ => ProfileKey::Unset { var },
        }
    }

    pub fn token(&self) -> Option<&Token> {
        match self {
            ProfileKey::Set(token) => Some(token),
            ProfileKey::Unset { .. } | ProfileKey::Deferred => None,
        }
    }

    /// Why this key cannot serve a consult. A deferred key is not missing: its
    /// configuration never serves one.
    pub fn missing(&self) -> Option<MissingKey> {
        match self {
            ProfileKey::Unset { var } => Some(MissingKey::Unset { var: var.clone() }),
            ProfileKey::Set(_) | ProfileKey::Deferred => None,
        }
    }
}

/// The least `[externals.jev]` budget: the consult keeps its settling margin and still has
/// room for one attempt.
const JEV_MIN_TIMEOUT: Duration = crate::model::jev::JevTiming::STANDARD
    .budget_margin
    .saturating_add(crate::model::MIN_ATTEMPT);

/// Where the `jev` annotator asks by default.
pub(crate) const JEV_DEFAULT_URL: &str = "https://api.typesafe.ai/v1/systemone";

/// The operator's override of [`JEV_DEFAULT_URL`], read from the runtime's own process
/// environment and never from a document.
pub(crate) const JEV_URL_VARIABLE: &str = "APPA_PROVIDER_JEV_API_URL";

/// The `[externals]` table of the `jev` profile.
const JEV_SECTION: &str = "jev";

/// How a bound component the runtime does not answer itself is reached: an HTTP endpoint
/// or a local command. Every section accepts both; a context provider and a recorder accept
/// nothing else, and neither does an Annotator, since a stock Annotator is named on its
/// policy declaration.
#[derive(Debug, Clone)]
pub enum Transport {
    Url(Endpoint),
    Command(ResolverCommand),
}

/// How one authority or sanitizer is served — a transport or a builtin name — a closed
/// choice per entry.
#[derive(Debug, Clone)]
pub enum Implementation {
    Transport(Transport),
    Builtin(String),
}

/// One `[externals.audience.<name>]` entry: how it answers, and — for a provider whose
/// member lookups go elsewhere — the entry that answers them instead.
#[derive(Debug, Clone)]
pub struct AudienceBinding {
    pub implementation: AudienceImplementation,
    /// The entry that answers this provider's member lookups. `None`: the provider's own.
    pub lookup: Option<String>,
    /// The selector templates this source declares it serves. Empty for a roster and for
    /// an entry that only answers another provider's lookups: neither is a policy source.
    pub templates: Vec<DeclaredTemplate>,
}

/// How one audience entry answers: an HTTP endpoint, a local command, or an inline roster
/// the runtime reads itself — the reader each qualified member maps to. A roster answers
/// member lookups only, so it binds a `lookup` target and never a policy provider.
#[derive(Debug, Clone)]
pub enum AudienceImplementation {
    Transport(Transport),
    Readers(BTreeMap<ReaderId, ReaderId>),
}

/// A command binding's argv, the directory of the config that declared it, and the
/// `APPA_PROVIDER_*` variables its child inherits. Names are carried, never values: the
/// runtime forwards the variables at spawn and never reads the credentials itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolverCommand {
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    pub token_env: Vec<String>,
    /// What the child learns of the person its session acts for. `None` tells it nothing.
    pub principal: Option<PrincipalAccess>,
}

/// A command that acts for the session principal: its child reads the principal's address in
/// [`PRINCIPAL_VARIABLE`], and in each `token_env` variable the principal's own credential.
/// The command runs only for a session that has a principal, and only when every credential
/// is saved for that principal or `fallback` has a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrincipalAccess {
    pub token_env: Vec<String>,
    /// The shared variable, one of the command's own `token_env`, with which the child can act
    /// for a principal who saved no credential. The child then reads no personal one.
    pub fallback: Option<String>,
}

/// Where a command that acts for the session principal reads the principal's address.
pub const PRINCIPAL_VARIABLE: &str = "APPA_PRINCIPAL";

pub const CLAUDE_CODE_BUILTIN: &str = AnnotatorBuiltin::ClaudeCode.wire_name();
pub const LLM_BUILTIN: &str = AnnotatorBuiltin::Llm.wire_name();
pub const JEV_BUILTIN: &str = AnnotatorBuiltin::Jev.wire_name();
#[cfg(feature = "archestra")]
pub const ARCHESTRA_BUILTIN: &str = AnnotatorBuiltin::Archestra.wire_name();

/// One external endpoint: a validated URL plus its bearer token, if
/// the service needs one. `https` reaches anywhere; `http` only
/// loopback — a bearer token MUST NOT cross the network in the clear.
#[derive(Debug, Clone)]
pub struct Endpoint {
    pub url: String,
    pub token: Option<EndpointToken>,
    host: EndpointHost,
    consult_principal: Option<PrincipalBinding>,
}

/// The host approves one binding. Moving the endpoint to another name or role, or
/// changing its public `url`, must not move that approval with it.
#[derive(Debug, Clone)]
struct PrincipalBinding {
    role: ExternalRole,
    name: String,
    url: String,
}

/// The bearer token an endpoint names. A deferred one was never asked for: its
/// configuration only validates, and no request carries it.
#[derive(Debug, Clone)]
pub enum EndpointToken {
    Set(Token),
    Deferred,
}

/// Where an endpoint's host is. A request to `Loopback` must not leave this
/// machine, so it never goes through a proxy: cleartext is permitted only
/// there, and the bearer token it carries stays on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointHost {
    Loopback,
    Remote,
}

impl Endpoint {
    /// The endpoint at `url`. The host is derived here rather than taken from the
    /// caller, so no endpoint can name a reach that disagrees with its own URL.
    pub fn new(url: String, token: Option<EndpointToken>) -> Endpoint {
        // An unparsable URL never reaches this far — `validated_url` refuses it — and a
        // request to one fails anyway. Withholding the proxy is the safe reading of it.
        let remote = reqwest::Url::parse(&url).is_ok_and(|parsed| !is_loopback(&parsed));
        let host = match remote {
            true => EndpointHost::Remote,
            false => EndpointHost::Loopback,
        };
        Endpoint {
            url,
            token,
            host,
            consult_principal: None,
        }
    }

    pub(crate) fn host(&self) -> EndpointHost {
        self.host
    }

    pub(crate) fn sends_principal(&self, role: ExternalRole, name: &str) -> bool {
        self.consult_principal
            .as_ref()
            .is_some_and(|binding| binding.role == role && binding.name == name && binding.url == self.url)
    }
}

/// A bearer token resolved from an `APPA_*` environment variable.
/// The value never appears in logs: `Debug` redacts it.
#[derive(Clone)]
pub struct Token(String);

impl Token {
    pub(crate) fn new(value: String) -> Token {
        Token(value)
    }

    pub(crate) fn reveal(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(<redacted>)")
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("local credential database is unavailable: {reason}")]
    CredentialStore { reason: String },
    #[error("cannot read {path}: {source}")]
    Unreadable { path: String, source: std::io::Error },
    #[error("cannot parse {path}: {source}")]
    Unparsable { path: String, source: toml::de::Error },
    #[error("cannot parse the composed policy: {source}")]
    UnparsablePolicy { source: toml::de::Error },
    #[error("the composed policy does not render as a policy file: {source}")]
    UnrenderablePolicy { source: toml::ser::Error },
    #[error("root policy.version must be an integer")]
    InvalidPolicyVersion,
    #[error("include path {path:?} must be relative to the root config")]
    AbsoluteInclude { path: String },
    #[error("include path {path:?} must not contain a \"..\" component")]
    TraversingInclude { path: String },
    #[error("a [[policy.tool]] rule sets the reserved key {RULE_MARK:?}")]
    ReservedRuleKey,
    #[error("the root config includes {path:?} more than once")]
    DuplicateInclude { path: String },
    #[error("include path {path:?} is not a valid glob: {reason}")]
    GlobInclude { path: String, reason: String },
    #[error("{BATTERY_TARGET_VARIABLE} is {value:?}, which is neither single-user nor multi-user")]
    InvalidBatteryTarget { value: String },
    #[error("{SESSION_PRINCIPAL_VARIABLE} is {value:?}, which is neither none nor wire")]
    InvalidPrincipalSource { value: String },
    #[error("cannot read the battery manifest {path}: {source}")]
    UnreadableBatteryManifest {
        path: String,
        source: Box<appa_package::ManifestError>,
    },
    #[error(
        "the root config includes {path:?} from a battery with target policies; include the battery's base instead, and {BATTERY_TARGET_VARIABLE} picks the target policy"
    )]
    TargetPolicyIncluded { path: String },
    #[error(
        "the root config includes {path:?}, a battery that does not support the {target} target; remove the include or set {BATTERY_TARGET_VARIABLE} to a target the battery lists under [battery.targets]"
    )]
    UnsupportedBatteryTarget { path: String, target: BatteryTarget },
    #[error(
        "the root config includes {path:?}, which the host does not compose{}",
        reason.as_deref().map(|reason| format!(": {reason}")).unwrap_or_default()
    )]
    UnresolvedInclude { path: String, reason: Option<String> },
    #[error("the document declares both [aliases] and [server_aliases]; bind mcp namespaces under aliases.mcp only")]
    MixedAliasSpellings,
    #[error(transparent)]
    ToolAlias(#[from] tool_aliases::ToolAliasError),
    #[error("included config {path} has unsupported top-level field {field:?}")]
    IncludedTopLevel { path: String, field: String },
    #[error("included config {path} cannot set policy field {field:?}")]
    IncludedPolicyField { path: String, field: String },
    #[error("included config {path} confines the results of {tool:?}, a tool it does not declare")]
    IncludedConfinesForeignTool { path: String, tool: String },
    #[error("included config {path} cannot set externals field {field:?}")]
    IncludedExternalsField { path: String, field: String },
    #[error("[externals.audience] bad selector declaration for audience source {provider:?}: {template:?} {reason}")]
    SelectorDeclaration {
        provider: String,
        template: String,
        reason: String,
    },
    #[error("included config {path} uses policy version {found}, but the root uses {root}")]
    IncludedVersion { path: String, root: i64, found: i64 },
    #[error("included config {path} repeats [externals.jev] field {field:?}, which a deployment declares once")]
    DuplicateJevProfile { path: String, field: String },
    #[error("[externals.jev] names no token_env: the root config or a battery must name the key")]
    MissingJevKey,
    #[error("included config {path} repeats [externals.{section}] entry {name:?}")]
    DuplicateExternal {
        path: String,
        section: String,
        name: String,
    },
    #[error("included config {path} repeats [[policy.{field}]] {name:?}, which the root config replaces")]
    DuplicateComponent { path: String, field: String, name: String },
    #[error("invalid internal composition metadata: {reason}")]
    InvalidComposedMetadata { reason: String },
    #[error("the {section} endpoint {name:?} has an invalid url: {url}")]
    InvalidEndpoint {
        section: &'static str,
        name: String,
        url: String,
    },
    #[error("the {section} endpoint {name:?} uses cleartext http to a non-loopback host: {url}")]
    CleartextEndpoint {
        section: &'static str,
        name: String,
        url: String,
    },
    #[error("the {section} endpoint {name:?} embeds credentials in its url")]
    CredentialsInUrl { section: &'static str, name: String },
    #[error("the {section} endpoint {name:?} names {var}, which must start with APPA_")]
    ForeignSecretVariable {
        section: &'static str,
        name: String,
        var: String,
    },
    #[error(
        "the {section} endpoint {name:?} names {var}, which a command child can inherit: a token this runtime sends itself needs a variable outside {prefix}"
    )]
    ChildCredentialVariable {
        section: &'static str,
        name: String,
        var: String,
        prefix: &'static str,
    },
    #[error("the {section} command {name:?} names {var}, and only a {prefix} variable reaches its child")]
    CommandCredentialVariable {
        section: &'static str,
        name: String,
        var: String,
        prefix: &'static str,
    },
    #[error("the {section} entry {name:?} lists token_env, and only a command takes a non-empty list")]
    TokenEnvList { section: &'static str, name: String },
    #[error("the {section} entry {name:?} {reason}")]
    PrincipalBinding {
        section: &'static str,
        name: String,
        reason: String,
    },
    #[error("the {section} endpoint {name:?} names {var}, which is not set")]
    MissingSecret {
        section: &'static str,
        name: String,
        var: String,
    },
    #[error("externals.timeout_ms must be greater than zero")]
    ZeroTimeout,
    #[error("externals.review_timeout_ms must be greater than zero")]
    ZeroReviewTimeout,
    #[error("externals.max_body_bytes must be greater than zero")]
    ZeroByteCap,
    #[error("externals.{section}.{field} must be at least {min}")]
    ModelLimitTooSmall {
        section: &'static str,
        field: &'static str,
        min: u128,
    },
    #[error("externals.llm.provider {provider:?} is not one of anthropic, openai, gemini, ollama")]
    InvalidLlmProvider { provider: String },
    #[error("the {section} entry {name:?} must name exactly one implementation, and only url takes token_env")]
    ImplementationChoice { section: &'static str, name: String },
    #[error("the {section} entry {name:?} cannot be builtin")]
    BuiltinNotAllowed { section: &'static str, name: String },
    #[error("the audience entry {name:?} maps {member:?}, {reason}")]
    BadReaderMapping {
        name: String,
        member: String,
        reason: String,
    },
    #[error("the audience entry {name:?} sends its lookups to {target:?}, which is not an [externals.audience] entry")]
    UnknownLookupTarget { name: String, target: String },
    #[error(
        "the audience entry {name:?} sends its lookups to {target:?}, which sends its own lookups elsewhere; a lookup target answers directly"
    )]
    ChainedLookup { name: String, target: String },
    #[error("the audience entry {name:?} is a readers table, which only another entry's lookup can name")]
    ReadersWithoutLookup { name: String },
    #[error("the {section} entry {name:?} names the builtin {builtin:?}, which is not a valid implementation name")]
    InvalidBuiltinName {
        section: &'static str,
        name: String,
        builtin: String,
    },
    #[error("the {section} entry {name:?} names the builtin \"llm\", but the deployment declares no [externals.llm]")]
    LlmNotConfigured { section: &'static str, name: String },
    #[error("the context entry {name:?} hint is {len} characters, over the maximum {max}")]
    ContextHintTooLong { name: String, len: usize, max: usize },
    #[error("the {section} entry {name:?} command must contain at least one non-empty argument")]
    InvalidCommand { section: &'static str, name: String },
    #[error("a hosted document declares {key:?}, which is the host's to declare, not the policy's")]
    HostedKey { key: String },
    #[error("the hosted {section} entry {name:?} runs a local command, which a hosted document cannot declare")]
    HostedCommand { section: &'static str, name: String },
    #[error("the host default {setting} is too large to write into a policy document")]
    UnrepresentableHostDefault { setting: &'static str },
    #[error("root config field {field:?} must be a table")]
    RootField { field: String },
    #[error("the root config declares {field:?}, which only a host that embeds the runtime declares")]
    FileRootField { field: String },
    #[error(
        "[credentials] declares {var}, which no battery helper reads as its own credential: the name starts with {}",
        PROVIDER_CREDENTIAL_PREFIX
    )]
    CredentialVariable { var: String },
    #[error("[credentials] binds {var} to no store key: the value is a string the host can look up")]
    CredentialValue { var: String },
    #[error("the document cannot be edited: {reason}")]
    UneditableDocument { reason: String },
    #[error("battery {battery} binds externals.{section}.{name:?} to {var:?}, a variable the host did not grant it")]
    UngrantedBatteryCredential {
        battery: String,
        section: String,
        name: String,
        var: String,
    },
}

/// The six sections a component binds under. Every section takes a URL or a command;
/// which builtin names a section accepts is the one difference, and the audience section
/// alone takes a `readers` roster and a `lookup` redirect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Section {
    Authorities,
    Sanitizers,
    Annotators,
    /// One audience source per provider, plus lookup targets: `[externals.audience.<name>]`.
    Audience,
    /// One context provider per `[externals.context.<name>]`.
    Context,
    /// One recorder per `[externals.recorders.<name>]`.
    Recorders,
}

impl Section {
    pub(crate) const ALL: [Section; 6] = [
        Section::Authorities,
        Section::Sanitizers,
        Section::Annotators,
        Section::Audience,
        Section::Context,
        Section::Recorders,
    ];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Section::Authorities => "authorities",
            Section::Sanitizers => "sanitizers",
            Section::Annotators => "annotators",
            Section::Audience => "audience",
            Section::Context => "context",
            Section::Recorders => "recorders",
        }
    }

    fn parse(name: &str) -> Option<Section> {
        Section::ALL.into_iter().find(|section| section.name() == name)
    }

    /// The origin key one command entry records: `<section>.<name>`.
    fn origin_key(self, name: &str) -> String {
        format!("{}.{name}", self.name())
    }

    /// Whether `builtin` is a name this section may bind. Authorities and sanitizers take
    /// the stock names, the model builtins, and any module-grammar name (the module's
    /// presence is checked when the deployment opens); an Annotator names a stock builtin
    /// on its policy declaration instead, and an audience entry is never a builtin.
    fn check_builtin(self, name: &str, builtin: &str) -> Result<(), ConfigError> {
        let allowed = match self {
            Section::Annotators | Section::Audience | Section::Context | Section::Recorders => {
                return Err(ConfigError::BuiltinNotAllowed {
                    section: self.name(),
                    name: name.to_string(),
                });
            }
            Section::Authorities | Section::Sanitizers => crate::builtins::valid_implementation_name(builtin),
        };
        if !allowed {
            return Err(ConfigError::InvalidBuiltinName {
                section: self.name(),
                name: name.to_string(),
                builtin: builtin.to_string(),
            });
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    #[serde(default)]
    include: Vec<String>,
    appa_composed: Option<RawComposedMetadata>,
    policy: toml::Value,
    #[serde(default)]
    externals: RawExternals,
    /// Root-file only, and stripped before the composed document is rendered, so it never
    /// reaches [`PolicyFile::bytes`]. See [`Config::load`].
    #[serde(default)]
    reporting: RawReporting,
    /// Offline packaging inputs, not part of the policy identity.
    #[serde(default)]
    bundle: RawBundle,
    aliases: Option<aliases::RawAliases>,
    server_aliases: Option<aliases::NamespaceBindings>,
    /// Hosted documents only: the host's credential declaration, carried and never
    /// resolved. See [`Config::credentials`].
    #[serde(default)]
    credentials: CredentialBindings,
    #[serde(default)]
    appa_inventory: appa_runtime_api::inventory::ToolInventory,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawReporting {
    #[serde(default)]
    agent_yell: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBundle {
    #[serde(default, deserialize_with = "bundle_files")]
    files: Vec<String>,
}

fn bundle_files<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    let files = Vec::<String>::deserialize(deserializer)?;
    let mut seen = std::collections::BTreeSet::new();
    for file in &files {
        let windows_prefix =
            file.as_bytes().get(1) == Some(&b':') && file.as_bytes().first().is_some_and(u8::is_ascii_alphabetic);
        if file.is_empty() || file.contains(['\\', '\0']) || Path::new(file).is_absolute() || windows_prefix {
            return Err(serde::de::Error::custom(format!(
                "bundle file {file:?} must be a nonempty relative source path using forward slashes"
            )));
        }
        if !seen.insert(file) {
            return Err(serde::de::Error::custom(format!(
                "bundle file {file:?} is declared more than once"
            )));
        }
    }
    Ok(files)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawComposedMetadata {
    command_cwd: BTreeMap<String, String>,
}

/// `[externals]` as written. Every field is optional, and an absent one takes its type's
/// default: each limit's newtype names its own, so no list of every field restates them.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawExternals {
    timeout_ms: ConsultTimeoutMs,
    review_timeout_ms: ReviewTimeoutMs,
    max_body_bytes: BodyCapBytes,
    authorities: BTreeMap<String, RawBinding>,
    sanitizers: BTreeMap<String, RawBinding>,
    annotators: BTreeMap<String, RawBinding>,
    audience: BTreeMap<String, RawAudienceBinding>,
    context: BTreeMap<String, RawContextBinding>,
    recorders: BTreeMap<String, RawBinding>,
    claude_code: Option<RawClaudeCode>,
    llm: Option<RawLlm>,
    jev: Option<RawJev>,
}

/// `[externals] timeout_ms`: the budget of one `url` or `command` consult or recorder
/// delivery, its wait for a permit included, and the default of `[externals.jev]`. The model
/// builtins never read it: each runs under its own table's budget.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(transparent)]
struct ConsultTimeoutMs(u64);

impl Default for ConsultTimeoutMs {
    fn default() -> ConsultTimeoutMs {
        ConsultTimeoutMs(5_000)
    }
}

/// `[externals] review_timeout_ms`: how long a review the runtime asks through MCP
/// elicitation stays open.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(transparent)]
struct ReviewTimeoutMs(u64);

impl Default for ReviewTimeoutMs {
    fn default() -> ReviewTimeoutMs {
        ReviewTimeoutMs(600_000)
    }
}

/// `[externals] max_body_bytes`: the cap on every external's answer, on a model's output,
/// and on every tool result body the runtime admits.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(transparent)]
struct BodyCapBytes(usize);

impl Default for BodyCapBytes {
    fn default() -> BodyCapBytes {
        BodyCapBytes(65_536)
    }
}

impl RawExternals {
    /// Every entry that declares a `command`, by section and name.
    fn commanded(&self) -> impl Iterator<Item = (Section, &str)> {
        let bindings = [
            (Section::Authorities, &self.authorities),
            (Section::Sanitizers, &self.sanitizers),
            (Section::Annotators, &self.annotators),
            (Section::Recorders, &self.recorders),
        ];
        bindings
            .into_iter()
            .flat_map(|(section, table)| {
                table
                    .iter()
                    .filter(|(_, binding)| binding.command.is_some())
                    .map(move |(name, _)| (section, name.as_str()))
            })
            .chain(
                self.context
                    .iter()
                    .filter(|(_, provider)| provider.command.is_some())
                    .map(|(name, _)| (Section::Context, name.as_str())),
            )
            .chain(
                self.audience
                    .iter()
                    .filter(|(_, binding)| binding.command.is_some())
                    .map(|(name, _)| (Section::Audience, name.as_str())),
            )
    }

    /// Every command entry, by origin key.
    fn command_keys(&self) -> std::collections::BTreeSet<String> {
        self.commanded()
            .map(|(section, name)| section.origin_key(name))
            .collect()
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawClaudeCode {
    command: Option<String>,
    model: Option<String>,
    timeout_ms: Option<u64>,
    max_concurrent: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLlm {
    provider: String,
    model: String,
    url: Option<String>,
    token_env: Option<String>,
    timeout_ms: Option<u64>,
    max_concurrent: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawJev {
    token_env: Option<String>,
    timeout_ms: Option<u64>,
    max_concurrent: Option<u32>,
}

/// A binding's `token_env`: one variable, or, beside a `command`, several.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawTokenEnv {
    One(String),
    Many(Vec<String>),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBinding {
    url: Option<String>,
    token_env: Option<RawTokenEnv>,
    builtin: Option<String>,
    command: Option<Vec<String>>,
    principal: Option<bool>,
    principal_token_env: Option<RawTokenEnv>,
    principal_token_fallback: Option<String>,
}

/// A context provider's binding and the deployer's `hint` on reading its answers. Only this
/// section takes a `hint`: every other binding stays a bare [`RawBinding`].
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawContextBinding {
    url: Option<String>,
    token_env: Option<RawTokenEnv>,
    builtin: Option<String>,
    command: Option<Vec<String>>,
    principal: Option<bool>,
    principal_token_env: Option<RawTokenEnv>,
    principal_token_fallback: Option<String>,
    hint: Option<String>,
}

impl RawContextBinding {
    fn split(self) -> (RawBinding, Option<String>) {
        let RawContextBinding {
            url,
            token_env,
            builtin,
            command,
            principal,
            principal_token_env,
            principal_token_fallback,
            hint,
        } = self;
        let binding = RawBinding {
            url,
            token_env,
            builtin,
            command,
            principal,
            principal_token_env,
            principal_token_fallback,
        };
        (binding, hint)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAudienceBinding {
    url: Option<String>,
    token_env: Option<RawTokenEnv>,
    command: Option<Vec<String>>,
    principal: Option<bool>,
    principal_token_env: Option<RawTokenEnv>,
    principal_token_fallback: Option<String>,
    readers: Option<BTreeMap<String, String>>,
    lookup: Option<String>,
    /// The selector templates this source serves, with what each may feed.
    selectors: Option<Vec<SelectorDeclaration>>,
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        Config::load_from(path, &[])
    }

    /// Load `path`, resolving `batteries/<name>/appa.toml` includes against
    /// `battery_dirs` in the given order before the root config directory.
    pub fn load_from(path: &Path, battery_dirs: &[PathBuf]) -> Result<Config, ConfigError> {
        Self::load_for_target(path, battery_dirs, battery_target()?)
    }

    /// [`Config::load_from`] composing each battery for `target`.
    pub fn load_for_target(
        path: &Path,
        battery_dirs: &[PathBuf],
        target: BatteryTarget,
    ) -> Result<Config, ConfigError> {
        Self::load_with_keys(
            path,
            battery_dirs,
            target,
            KeySource::Lookup(&|var| std::env::var(var).ok()),
        )
    }

    /// [`Config::load_for_target`] without the keys its bindings name: for a check of a policy
    /// that nothing will serve.
    #[cfg(feature = "daemon")]
    pub(crate) fn load_without_keys(
        path: &Path,
        battery_dirs: &[PathBuf],
        target: BatteryTarget,
    ) -> Result<Config, ConfigError> {
        Self::load_with_keys(path, battery_dirs, target, KeySource::Deferred)
    }

    /// Standalone configuration only: embedding hosts keep their existing environment interface.
    #[cfg(feature = "daemon")]
    pub(crate) fn load_local(path: &Path, battery_dirs: &[PathBuf]) -> Result<Config, ConfigError> {
        let unavailable = |reason| ConfigError::CredentialStore { reason };
        let store = crate::credentials::CredentialStore::for_config(path).map_err(unavailable)?;
        let saved = store.values().map_err(unavailable)?;
        let lookup = |var: &str| std::env::var(var).ok().or_else(|| saved.get(var).cloned());
        let mut config = Self::load_with_keys(path, battery_dirs, battery_target()?, KeySource::Lookup(&lookup))?;
        config.credential_store = Some(store);
        Ok(config)
    }

    fn load_with_keys(
        path: &Path,
        battery_dirs: &[PathBuf],
        target: BatteryTarget,
        keys: KeySource<'_>,
    ) -> Result<Config, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| unreadable(path, source))?;
        let root: RawConfig = parse_toml(path, &text)?;
        let source_dir = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let source_dir = std::fs::canonicalize(source_dir).map_err(|source| unreadable(source_dir, source))?;
        let mut document: toml::Value = parse_toml(path, &text)?;
        let table = document.as_table_mut().expect("RawConfig parsed the root as a table");
        // A credential of a battery's helper reaches the child through its own `command`
        // binding here, from this process's environment; the declaration a host keeps in
        // its document names a store this loader has nothing to ask.
        if table.contains_key("credentials") {
            return Err(ConfigError::FileRootField {
                field: "credentials".to_string(),
            });
        }
        // The reporting knobs are this machine's, not the policy's, and
        // the packaging inputs are authored, not composed. They are read from the root
        // file's own parse and dropped from the composed document, so the stored text — and
        // with it the policy file key every opening binds to — is byte-identical whether or
        // not the deployment set them.
        let _ = &root.bundle.files;
        for local in ["include", "reporting", "bundle"] {
            table.remove(local);
        }

        let mut composition = Composition::new(document)?;
        composition.origins = root_command_origins(&root, &source_dir)?;
        let mut seen = std::collections::BTreeSet::new();
        let mut included_batteries = std::collections::BTreeSet::new();
        // A file an entry names on its own is composed at that entry, and the root is not an
        // include of itself; a glob passes over both.
        let mut named = named_include_files(&root.include, &source_dir, battery_dirs);
        named.insert(std::fs::canonicalize(path).map_err(|source| unreadable(path, source))?);
        for authored in &root.include {
            if Path::new(authored).is_absolute() {
                return Err(ConfigError::AbsoluteInclude { path: authored.clone() });
            }
            // The files the entry names, each with the entry that names it alone.
            let files = match IncludeGlob::parse(authored)? {
                Some(glob) => glob
                    .files(&source_dir)?
                    .into_iter()
                    .filter(|(_, file)| !named.contains(file))
                    .collect(),
                None => {
                    let file = crate::batteries::resolve_include(authored, &source_dir, battery_dirs)
                        .ok_or_else(|| unreadable(&source_dir.join(authored), std::io::ErrorKind::NotFound.into()))?;
                    let file = std::fs::canonicalize(&file).map_err(|source| unreadable(&file, source))?;
                    vec![(authored.clone(), file)]
                }
            };
            for (entry, file) in files {
                let battery = crate::batteries::name_from_include(Path::new(&entry));
                if let Some(name) = &battery {
                    included_batteries.insert(name.clone());
                }
                for policy_path in target_policies(file, target)? {
                    if !seen.insert(policy_path.clone()) {
                        return Err(ConfigError::DuplicateInclude { path: entry.clone() });
                    }
                    let included_text =
                        std::fs::read_to_string(&policy_path).map_err(|source| unreadable(&policy_path, source))?;
                    let included = parse_toml(&policy_path, &included_text)?;
                    let origin = tool_aliases::MapOrigin::Battery(battery.clone().unwrap_or_else(|| entry.clone()));
                    composition.include(included, &policy_path, origin)?;
                }
            }
        }
        let (mut document, origins, rule_origins) = composition.finish()?;
        // Carrying the local knobs forward explicitly is what keeps them from reverting to
        // their defaults when the composed text is parsed back.
        let reporting = Reporting {
            agent_yell: root.reporting.agent_yell,
        };
        let composed = toml::to_string(&document).map_err(|source| ConfigError::UnrenderablePolicy { source })?;
        let raw: RawConfig = toml::from_str(&composed).map_err(|source| ConfigError::UnparsablePolicy { source })?;
        add_composed_metadata(&mut document, &raw.externals, &origins)?;
        let stored = toml::to_string(&document).map_err(|source| ConfigError::UnrenderablePolicy { source })?;
        let config = Config::validate_composed(
            stored,
            raw,
            reporting,
            origins,
            included_batteries.into_iter().collect(),
            keys,
        )?;
        Ok(Config { rule_origins, ..config })
    }

    /// The configuration of a host that holds its document in memory rather than reading
    /// `appa.toml`: a `[policy]` table, an optional `[externals]` table and the optional
    /// `[aliases]` and `[credentials]` tables, plus the two settings the host fills
    /// in where the document states neither. The document comes from an author who may run
    /// nothing on this machine and read none of its files, so every other top-level key and
    /// every `command` binding is refused. `aliases` stays admitted because it is the
    /// host's own declaration of which identities a namespace names, and a document that
    /// carries it is one snapshot: reopened or replayed under the same bytes, a trajectory
    /// resolves its rules the way it did when it opened. `[credentials]` is admitted on the
    /// same terms and carried, never resolved: it names, for each child-credential variable
    /// a battery's helpers read, the key the host's store holds it under, and the host's own
    /// authorization over who may write that table is the boundary. Validation is otherwise
    /// the file loader's, except that a `token_env` this runtime resolves and sends itself is
    /// read through the host's `lookup`, not this process's environment, so a host that
    /// serves many documents answers each one's secrets itself.
    pub fn hosted(
        text: &str,
        defaults: HostDefaults,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<Config, ConfigError> {
        Config::hosted_composed(text, &[], defaults, lookup)
    }

    /// [`Config::hosted`] with batteries composed under the root document the way a
    /// root file's `include` composes them: each battery's declarations append to the
    /// root's, a root annotator or its binding replaces one included default, any other
    /// repeated external is refused, and the composed document is what the configuration stores. The host
    /// holds every text in memory, so nothing here reads a file; a battery's `command`
    /// bindings are refused as the root's are, and a host that runs a battery's helpers
    /// rewrites them into `url` bindings it serves before composing.
    pub fn hosted_composed(
        root: &str,
        batteries: &[HostedBattery<'_>],
        defaults: HostDefaults,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<Config, ConfigError> {
        let document = hosted_root(root, IncludeAdmission::Refused)?;
        Config::compose_hosted(document, batteries, defaults, KeySource::Lookup(&lookup))
    }

    /// [`Config::hosted_composed`] where the root document's own `include` list says which
    /// batteries compose under it. Each entry, as authored, is handed to `resolve`; the
    /// battery it answers composes exactly as a [`Config::hosted_composed`] battery does,
    /// and the composed bytes are the same. The runtime does not read an entry as a path:
    /// it refuses an absolute one and one with a `..` component, and hands the
    /// rest to the host, whose answer names the battery. `include` is admitted here alone
    /// and consumed, so the stored document carries none and a stored snapshot reopens
    /// through [`Config::hosted`] unchanged.
    pub fn hosted_included<'a>(
        root: &str,
        defaults: HostDefaults,
        resolve: impl Fn(&str) -> Result<HostedBattery<'a>, IncludeResolution>,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<Config, ConfigError> {
        Config::include_hosted(root, defaults, resolve, KeySource::Lookup(&lookup))
    }

    /// [`Config::hosted_included`] without the secrets the document names: every check that
    /// does not need a secret's value runs, and the configuration only validates
    /// ([`crate::api::Runtime::check_hosted`]). Every open path refuses it.
    pub fn hosted_included_deferred<'a>(
        root: &str,
        defaults: HostDefaults,
        resolve: impl Fn(&str) -> Result<HostedBattery<'a>, IncludeResolution>,
    ) -> Result<Config, ConfigError> {
        Config::include_hosted(root, defaults, resolve, KeySource::Deferred)
    }

    fn include_hosted<'a>(
        root: &str,
        defaults: HostDefaults,
        resolve: impl Fn(&str) -> Result<HostedBattery<'a>, IncludeResolution>,
        keys: KeySource<'_>,
    ) -> Result<Config, ConfigError> {
        let mut document = hosted_root(root, IncludeAdmission::Consumed)?;
        let entries = take_include(&mut document)?;
        let batteries = entries
            .iter()
            .map(|entry| {
                resolve(entry).map_err(|resolution| ConfigError::UnresolvedInclude {
                    path: entry.clone(),
                    reason: match resolution {
                        IncludeResolution::Unknown => None,
                        IncludeResolution::Unavailable(reason) => Some(reason),
                    },
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Config::compose_hosted(document, &batteries, defaults, keys)
    }

    fn compose_hosted(
        document: toml::Value,
        batteries: &[HostedBattery<'_>],
        defaults: HostDefaults,
        keys: KeySource<'_>,
    ) -> Result<Config, ConfigError> {
        let mut composition = Composition::new(document)?;
        let mut included_batteries = std::collections::BTreeSet::new();
        for battery in batteries {
            if !included_batteries.insert(battery.name.to_string()) {
                return Err(ConfigError::DuplicateInclude {
                    path: battery.name.to_string(),
                });
            }
            for policy in battery.target.into_iter().chain([battery.base]) {
                let included = parse_toml(Path::new(battery.name), policy)?;
                refuse_ungranted_credentials(battery, &included)?;
                let origin = tool_aliases::MapOrigin::Battery(battery.name.to_string());
                composition.include(included, Path::new(battery.name), origin)?;
            }
        }
        let (mut document, _, rule_origins) = composition.finish()?;
        let document_table = document.as_table_mut().expect("a TOML document parses as a table");
        let timeout_ms = i64::try_from(defaults.consult_timeout.as_millis()).map_err(|_| {
            ConfigError::UnrepresentableHostDefault {
                setting: "consult_timeout",
            }
        })?;
        let max_body_bytes =
            i64::try_from(defaults.max_body_bytes).map_err(|_| ConfigError::UnrepresentableHostDefault {
                setting: "max_body_bytes",
            })?;
        // A document whose `externals` is not a table takes no defaults; parsing it as a
        // configuration below is what refuses it.
        if let Some(externals) = document_table
            .entry("externals")
            .or_insert_with(|| toml::Value::Table(toml::value::Table::new()))
            .as_table_mut()
        {
            externals
                .entry("timeout_ms")
                .or_insert(toml::Value::Integer(timeout_ms));
            externals
                .entry("max_body_bytes")
                .or_insert(toml::Value::Integer(max_body_bytes));
        }

        #[cfg(feature = "archestra")]
        let archestra = defaults
            .archestra
            .map(|ArchestraEndpoint { url, token }| {
                let url = validated_url("archestra", ARCHESTRA_BUILTIN, url)?;
                Ok::<_, ConfigError>(Endpoint::new(url, Some(EndpointToken::Set(token))))
            })
            .transpose()?;

        let rendered = toml::to_string(&document).map_err(|source| ConfigError::UnrenderablePolicy { source })?;
        let raw: RawConfig = toml::from_str(&rendered).map_err(|source| ConfigError::UnparsablePolicy { source })?;
        refuse_hosted_commands(&raw.externals)?;
        // No command survives the refusal above, so no entry has a working directory.
        let config = Config::validate_composed(
            rendered,
            raw,
            Reporting::default(),
            BTreeMap::new(),
            included_batteries.into_iter().collect(),
            keys,
        )?;
        #[cfg(feature = "archestra")]
        let config = Config {
            externals: Externals {
                archestra,
                ..config.externals
            },
            ..config
        };
        Ok(Config { rule_origins, ..config })
    }

    pub(crate) fn keys_deferred(&self) -> bool {
        self.keys == Keys::Deferred
    }

    pub fn policy_file(&self) -> &PolicyFile {
        &self.policy
    }

    /// Send the pinned session principal to this HTTP helper in `X-Appa-Principal`.
    /// Supply the full URL the host trusts, not a URL read from the policy. Returns `false`
    /// without changing anything unless this role and name bind that exact URL.
    ///
    /// The policy file never carries this permission. A session without a principal sends
    /// no header. A pinned address that cannot be sent as plain ASCII leaves the consult
    /// unanswered without sending a request.
    pub fn enable_consult_principal(&mut self, role: ExternalRole, name: &str, expected_url: &str) -> bool {
        fn transport(binding: &mut Implementation) -> Option<&mut Transport> {
            match binding {
                Implementation::Transport(transport) => Some(transport),
                Implementation::Builtin(_) => None,
            }
        }

        let bindings = &mut self.externals;
        let binding = match role {
            ExternalRole::Authority => bindings.authorities.get_mut(name).and_then(transport),
            ExternalRole::Sanitizer => bindings.sanitizers.get_mut(name).and_then(transport),
            ExternalRole::Annotator => bindings.annotators.get_mut(name),
            ExternalRole::ContextProvider => bindings.context.get_mut(name),
            ExternalRole::AudienceSource => match bindings.audience.get_mut(name) {
                Some(AudienceBinding {
                    implementation: AudienceImplementation::Transport(transport),
                    ..
                }) => Some(transport),
                _ => None,
            },
        };
        let Some(Transport::Url(endpoint)) = binding else {
            return false;
        };
        if endpoint.url != expected_url {
            return false;
        }
        endpoint.consult_principal = Some(PrincipalBinding {
            role,
            name: name.to_owned(),
            url: expected_url.to_owned(),
        });
        true
    }

    /// This configuration with `inventory` embedded in its policy file as `[appa_inventory]`: the
    /// composed file a root that opens with an inventory is bound to, from which every revision
    /// the family follows reads the inventory back.
    pub(crate) fn with_inventory(&self, inventory: appa_runtime_api::inventory::ToolInventory) -> Result<Self, String> {
        let mut document: toml::Value =
            toml::from_str(std::str::from_utf8(self.policy.bytes()).map_err(|error| error.to_string())?)
                .map_err(|error| error.to_string())?;
        document.as_table_mut().ok_or("policy document is not a table")?.insert(
            "appa_inventory".into(),
            toml::Value::try_from(&inventory).map_err(|error| error.to_string())?,
        );
        let mut config = self.clone();
        config.policy = PolicyFile::new(
            toml::to_string(&document)
                .map_err(|error| error.to_string())?
                .into_bytes(),
            self.policy.value.clone(),
        );
        config.inventory = inventory;
        Ok(config)
    }

    /// This configuration serving `appa/do_something`, the call a replay trace proposes to ask
    /// what the trajectory allows without naming a tool. Only a replay opts in: a deployment
    /// that serves agents never does.
    pub fn with_do_something(self) -> Config {
        Config {
            do_something: crate::do_something::DoSomething::Served,
            ..self
        }
    }

    /// This configuration reading `principal`'s own credentials from this process's
    /// environment, and nobody else's.
    #[cfg(feature = "daemon")]
    pub(crate) fn with_environment_of(self, principal: appa_engine::label::ReaderId) -> Config {
        Config {
            environment_principal: Some(principal),
            ..self
        }
    }

    pub fn included_batteries(&self) -> &[String] {
        &self.included_batteries
    }

    /// The host's own credential declaration: each child-credential variable a battery's
    /// helpers read, bound to the key the host's store holds its value under. The runtime
    /// carries this table and never reads a key: a hosted document runs no `command`, so
    /// the host that runs a battery's helper is the one that delivers the credential.
    pub fn credentials(&self) -> &BTreeMap<String, String> {
        &self.credentials
    }

    pub fn tool_names(&self) -> Vec<String> {
        self.policy
            .value()
            .get("tool")
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|tool| tool.get("name"))
            .filter_map(toml::Value::as_str)
            .map(str::to_owned)
            .collect()
    }

    #[cfg(test)]
    fn validate(
        text: String,
        raw: RawConfig,
        source_dir: &Path,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<Config, ConfigError> {
        let origins = raw
            .externals
            .command_keys()
            .into_iter()
            .map(|key| (key, source_dir.to_path_buf()))
            .collect();
        Config::validate_composed(
            text,
            raw,
            Reporting::default(),
            origins,
            Vec::new(),
            KeySource::Lookup(&lookup),
        )
    }

    fn validate_composed(
        text: String,
        raw: RawConfig,
        reporting: Reporting,
        origins: BTreeMap<String, PathBuf>,
        included_batteries: Vec<String>,
        keys: KeySource<'_>,
    ) -> Result<Config, ConfigError> {
        debug_assert!(raw.include.is_empty(), "composed configuration has no includes");
        let RawExternals {
            timeout_ms: ConsultTimeoutMs(timeout_ms),
            review_timeout_ms: ReviewTimeoutMs(review_timeout_ms),
            max_body_bytes: BodyCapBytes(max_body_bytes),
            authorities,
            sanitizers,
            annotators,
            audience,
            context,
            recorders,
            claude_code,
            llm,
            jev,
        } = raw.externals;
        if timeout_ms == 0 {
            return Err(ConfigError::ZeroTimeout);
        }
        if review_timeout_ms == 0 {
            return Err(ConfigError::ZeroReviewTimeout);
        }
        if max_body_bytes == 0 {
            return Err(ConfigError::ZeroByteCap);
        }
        let llm = llm.map(|raw| resolve_llm(raw, keys)).transpose()?;
        let jev = jev
            .map(|raw| {
                resolve_jev(
                    raw,
                    Duration::from_millis(timeout_ms),
                    keys,
                    std::env::var(JEV_URL_VARIABLE).ok(),
                )
            })
            .transpose()?;
        let resolve = |section: Section, entries: BTreeMap<String, RawBinding>| {
            resolve_bindings(section, entries, &origins, keys, llm.is_some())
        };
        let (context, context_hints) = split_context(context)?;
        Ok(Config {
            credential_store: None,
            environment_principal: None,
            keys: keys.keys(),
            policy: PolicyFile::new(text.into_bytes(), raw.policy),
            aliases: aliases::admit(raw.aliases, raw.server_aliases)?,
            credentials: raw.credentials,
            inventory: raw.appa_inventory,
            reporting,
            included_batteries,
            rule_origins: Vec::new(),
            do_something: crate::do_something::DoSomething::Refused,
            externals: Externals {
                timeout: Duration::from_millis(timeout_ms),
                review_timeout: Duration::from_millis(review_timeout_ms),
                max_body_bytes,
                authorities: resolve(Section::Authorities, authorities)?,
                sanitizers: resolve(Section::Sanitizers, sanitizers)?,
                annotators: resolve(Section::Annotators, annotators)?
                    .into_iter()
                    .map(|(name, implementation)| (name, transport_only(implementation)))
                    .collect(),
                audience: resolve_audience_bindings(audience, &origins, keys)?,
                context: resolve(Section::Context, context)?
                    .into_iter()
                    .map(|(name, implementation)| (name, transport_only(implementation)))
                    .collect(),
                context_hints,
                recorders: resolve(Section::Recorders, recorders)?
                    .into_iter()
                    .map(|(name, implementation)| (name, transport_only(implementation)))
                    .collect(),
                claude_code: resolve_claude_code(claude_code)?,
                llm,
                jev,
                #[cfg(feature = "archestra")]
                archestra: None,
            },
        })
    }
}

/// The root document of a host, parsed and admitted: every top-level key is one a host
/// declares, and a `[credentials]` table names child-credential variables and store keys.
fn hosted_root(text: &str, include: IncludeAdmission) -> Result<toml::Value, ConfigError> {
    let document: toml::Value = toml::from_str(text).map_err(|source| ConfigError::UnparsablePolicy { source })?;
    let table = document.as_table().expect("a TOML document parses as a table");
    if let Some(key) = table.keys().find(|key| match key.as_str() {
        "policy" | "externals" | "aliases" | "server_aliases" | "credentials" => false,
        "include" => include == IncludeAdmission::Refused,
        _ => true,
    }) {
        return Err(ConfigError::HostedKey { key: key.clone() });
    }
    if let Some(credentials) = table.get("credentials") {
        refuse_foreign_credentials(credentials)?;
    }
    Ok(document)
}

/// Every `[credentials]` key is a child-credential variable, and every value is a store
/// key the host can look up. Which helper reads which variable is the host's concern:
/// the runtime carries the table and resolves nothing in it.
fn refuse_foreign_credentials(credentials: &toml::Value) -> Result<(), ConfigError> {
    let credentials = credentials.as_table().ok_or_else(|| ConfigError::RootField {
        field: "credentials".to_string(),
    })?;
    for (var, key) in credentials {
        refuse_foreign_credential(var, key.as_str())?;
    }
    Ok(())
}

/// One `[credentials]` entry: a child-credential variable and the store key the host
/// holds its value under. `key` is nothing where a document states something that is not
/// a string. [`edit::set_credential`] refuses an entry here before it writes one, so a
/// host hears the same refusal whether it edits the document or opens it.
pub(crate) fn refuse_foreign_credential(var: &str, key: Option<&str>) -> Result<(), ConfigError> {
    if !var.starts_with(PROVIDER_CREDENTIAL_PREFIX) {
        return Err(ConfigError::CredentialVariable { var: var.to_string() });
    }
    if key.is_none_or(|key| key.is_empty()) {
        return Err(ConfigError::CredentialValue { var: var.to_string() });
    }
    Ok(())
}

/// The include list a hosted root authored, taken out of the document it composes, with
/// every entry refused that no host answer could rescue: one this runtime cannot read as
/// a relative spelling, and one the root states twice.
fn take_include(document: &mut toml::Value) -> Result<Vec<String>, ConfigError> {
    let table = document.as_table_mut().expect("a TOML document parses as a table");
    let Some(include) = table.remove("include") else {
        return Ok(Vec::new());
    };
    let entries = Vec::<String>::deserialize(include).map_err(|source| ConfigError::UnparsablePolicy { source })?;
    let mut seen = std::collections::BTreeSet::new();
    for entry in &entries {
        refuse_include_entry(entry)?;
        // The host answers each entry with one battery; a glob names files beside a root
        // config file, which a hosted document does not have.
        if IncludeGlob::parse(entry)?.is_some() {
            return Err(ConfigError::GlobInclude {
                path: entry.clone(),
                reason: "a hosted policy has no files beside it to match".into(),
            });
        }
        if !seen.insert(entry) {
            return Err(ConfigError::DuplicateInclude { path: entry.clone() });
        }
    }
    Ok(entries)
}

/// An include entry that names every policy file in one folder beside the root config,
/// such as `mcp/*.toml`. `*` matches any run of characters in a file name; only the last
/// segment may hold it, and the pattern ends in `.toml`. The matches compose in file-name
/// order, at the entry's place in `include`, each as if the entry named it alone. Only a
/// regular file the folder holds matches: a hidden file, a folder and a symbolic link never
/// do. A folder that does not exist matches nothing.
///
/// Whoever can add a file to the folder adds policy, so the folder stays inside the root
/// config's own: the entry cannot hold a `..` segment or reach another folder through a
/// symbolic link.
struct IncludeGlob<'a> {
    authored: &'a str,
    folder: &'a str,
    pattern: &'a str,
}

impl<'a> IncludeGlob<'a> {
    /// The entry as a glob, or `None` when it names one file.
    fn parse(authored: &'a str) -> Result<Option<Self>, ConfigError> {
        if !authored.contains('*') {
            return Ok(None);
        }
        let (folder, pattern) = authored.rsplit_once('/').unwrap_or(("", authored));
        let glob = Self {
            authored,
            folder,
            pattern,
        };
        if folder.contains('*') {
            return Err(glob.invalid("only the file name may hold `*`"));
        }
        if !pattern.ends_with(".toml") {
            return Err(glob.invalid("the file name must end in `.toml`"));
        }
        if Path::new(folder)
            .components()
            .any(|component| component == Component::ParentDir)
        {
            return Err(glob.invalid("the folder must not contain a \"..\" component"));
        }
        Ok(Some(glob))
    }

    fn invalid(&self, reason: &str) -> ConfigError {
        ConfigError::GlobInclude {
            path: self.authored.to_string(),
            reason: reason.to_string(),
        }
    }

    /// Each matching file in name order, with the entry that would name it alone.
    /// `source_dir` is canonical.
    fn files(&self, source_dir: &Path) -> Result<Vec<(String, PathBuf)>, ConfigError> {
        let folder = source_dir.join(self.folder);
        let dir = match std::fs::canonicalize(&folder) {
            Ok(dir) => dir,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(source) => return Err(unreadable(&folder, source)),
        };
        if !dir.starts_with(source_dir) {
            return Err(self.invalid("the folder leads out of the root config's folder through a symbolic link"));
        }
        let listing = std::fs::read_dir(&dir).map_err(|source| unreadable(&dir, source))?;
        let mut names = Vec::new();
        for item in listing {
            let item = item.map_err(|source| unreadable(&dir, source))?;
            // A name that is not UTF-8 cannot match a pattern written in TOML.
            let Ok(name) = item.file_name().into_string() else {
                continue;
            };
            if name.starts_with('.') || !file_name_matches(self.pattern, &name) {
                continue;
            }
            // The entry's own type, which a symbolic link does not pass on.
            let kind = item.file_type().map_err(|source| unreadable(&item.path(), source))?;
            if kind.is_file() {
                self.refuse_a_battery_not_found(source_dir, &name)?;
                names.push(name);
            }
        }
        names.sort();
        names
            .into_iter()
            .map(|name| {
                let path = dir.join(&name);
                let path = std::fs::canonicalize(&path).map_err(|source| unreadable(&path, source))?;
                let entry = if self.folder.is_empty() {
                    name
                } else {
                    format!("{}/{name}", self.folder)
                };
                Ok((entry, path))
            })
            .collect()
    }

    /// A match the entry would name as a battery, `batteries/<name>/appa.toml`,
    /// is refused unless [`crate::batteries::battery_in`] finds that battery
    /// beside the root config, as a single-file entry is: its policy is not
    /// dropped without a word.
    fn refuse_a_battery_not_found(&self, source_dir: &Path, name: &str) -> Result<(), ConfigError> {
        let entry = format!("{}/{name}", self.folder);
        match crate::batteries::name_from_include(Path::new(&entry)) {
            Some(battery) if crate::batteries::battery_in(&source_dir.join("batteries"), &battery).is_none() => {
                Err(self.invalid(&format!(
                    "it matches {entry}, and battery {battery} is not a real directory with a real appa.toml"
                )))
            }
            _ => Ok(()),
        }
    }
}

/// Whether `name` matches `pattern`, where `*` matches any run of characters, including
/// none, and every other character matches itself.
fn file_name_matches(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        // No `*`: the whole name is the first part.
        return rest.is_empty();
    };
    for part in middle {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.len() >= last.len() && rest.ends_with(last)
}

/// The files the root's single-file entries name, so a glob does not compose them twice.
/// An entry that cannot be read is reported where the loop reaches it.
fn named_include_files(
    include: &[String],
    source_dir: &Path,
    battery_dirs: &[PathBuf],
) -> std::collections::BTreeSet<PathBuf> {
    include
        .iter()
        .filter(|authored| !authored.contains('*'))
        .filter_map(|authored| {
            std::fs::canonicalize(crate::batteries::resolve_include(authored, source_dir, battery_dirs)?).ok()
        })
        .collect()
}

/// One include entry, as authored: a spelling this runtime resolves beside the root
/// config, or hands to a host that holds the battery under it. The hosted loader refuses
/// an absolute spelling and any `..` component; a local root refuses an absolute spelling,
/// and its single-file entries may hold `..`. [`edit::add_include`] refuses an entry here
/// before it writes one.
pub(crate) fn refuse_include_entry(entry: &str) -> Result<(), ConfigError> {
    let path = Path::new(entry);
    if path.is_absolute() {
        return Err(ConfigError::AbsoluteInclude {
            path: entry.to_string(),
        });
    }
    if path.components().any(|component| component == Component::ParentDir) {
        return Err(ConfigError::TraversingInclude {
            path: entry.to_string(),
        });
    }
    Ok(())
}

/// A hosted document's author runs nothing on the machine that holds it: no binding takes
/// a `command`, and the `claude-code` builtin stays on the executable the host installed.
fn refuse_hosted_commands(externals: &RawExternals) -> Result<(), ConfigError> {
    if let Some((section, name)) = externals.commanded().next() {
        return Err(ConfigError::HostedCommand {
            section: section.name(),
            name: name.to_string(),
        });
    }
    match externals.claude_code.as_ref().and_then(|table| table.command.as_ref()) {
        Some(_) => Err(ConfigError::HostedCommand {
            section: "claude_code",
            name: "claude_code".to_string(),
        }),
        None => Ok(()),
    }
}

fn policy_version(policy: &toml::Value) -> Option<i64> {
    policy.as_table()?.get("version")?.as_integer()
}

/// Resolve root command origins without reading their working directories.
/// The caller supplies the absolute directory of the declaring root config.
#[cfg(feature = "daemon")]
pub(crate) fn root_command_directories(
    text: &str,
    source_dir: &Path,
) -> Result<BTreeMap<String, PathBuf>, ConfigError> {
    let root: RawConfig = toml::from_str(text).map_err(|source| ConfigError::UnparsablePolicy { source })?;
    root_command_origins(&root, source_dir)
}

/// The working directory of every command entry the root declares: the root's own
/// directory, or the directory its metadata recorded. Included commands acquire
/// their own origins during composition and are not keys in this root map.
fn root_command_origins(root: &RawConfig, source_dir: &Path) -> Result<BTreeMap<String, PathBuf>, ConfigError> {
    let commands = root.externals.command_keys();
    let Some(metadata) = &root.appa_composed else {
        return Ok(commands
            .into_iter()
            .map(|key| (key, source_dir.to_path_buf()))
            .collect());
    };
    let recorded = metadata
        .command_cwd
        .keys()
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    if commands != recorded {
        return Err(ConfigError::InvalidComposedMetadata {
            reason: "command entries do not match the recorded working directories".to_string(),
        });
    }
    metadata
        .command_cwd
        .iter()
        .map(|(key, cwd)| {
            let cwd = PathBuf::from(cwd);
            if !cwd.is_absolute() {
                return Err(ConfigError::InvalidComposedMetadata {
                    reason: format!("command {key:?} has a non-absolute working directory"),
                });
            }
            Ok((key.clone(), cwd))
        })
        .collect()
}

fn add_composed_metadata(
    document: &mut toml::Value,
    externals: &RawExternals,
    origins: &BTreeMap<String, PathBuf>,
) -> Result<(), ConfigError> {
    let command_cwds = externals
        .command_keys()
        .into_iter()
        .map(|key| {
            let cwd = origins
                .get(&key)
                .expect("every composed command binding records its source");
            let cwd = cwd.to_str().ok_or_else(|| ConfigError::InvalidComposedMetadata {
                reason: format!("command {key:?} has a non-UTF-8 working directory"),
            })?;
            Ok((key, toml::Value::String(cwd.to_string())))
        })
        .collect::<Result<toml::map::Map<_, _>, ConfigError>>()?;
    let table = document.as_table_mut().expect("a TOML document is always a table");
    if command_cwds.is_empty() {
        table.remove("appa_composed");
        return Ok(());
    }
    let metadata = toml::Value::Table(
        [("command_cwd".to_string(), toml::Value::Table(command_cwds))]
            .into_iter()
            .collect(),
    );
    table.insert("appa_composed".to_string(), metadata);
    Ok(())
}

fn declaration_name(declaration: &toml::Value) -> Option<&str> {
    declaration.as_table()?.get("name")?.as_str()
}

/// The named components a root may replace in an included default: Annotators and
/// Sanitizers. Each is one named policy component, not an ordered matcher.
const REPLACEABLE: [&str; 2] = ["annotator", "sanitizer"];

/// The annotator and sanitizer names a policy declares, by field; a root's set decides
/// which included defaults its own declarations replace.
fn declared_components(policy: &toml::Value) -> std::collections::BTreeSet<(String, String)> {
    REPLACEABLE
        .into_iter()
        .flat_map(|field| {
            policy
                .get(field)
                .and_then(toml::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(declaration_name)
                .map(move |name| (field.to_owned(), name.to_owned()))
        })
        .collect()
}

/// The policies an include composes for `target`, as canonical paths. An include of
/// a battery's base composes its target policy first when the battery declares
/// targets, and any other file of such a battery is refused: the deployment target
/// picks its target policy. Any other include composes alone.
fn target_policies(include_path: PathBuf, target: BatteryTarget) -> Result<Vec<PathBuf>, ConfigError> {
    // The filesystem root has no parent: it is in no battery, and the caller's read refuses it.
    let Some(dir) = include_path.parent() else {
        return Ok(vec![include_path]);
    };
    let manifest = dir.join(appa_package::MANIFEST_FILE);
    if !manifest.is_file() {
        return Ok(vec![include_path]);
    }
    let package = appa_package::Package::read(&manifest).map_err(|source| ConfigError::UnreadableBatteryManifest {
        path: manifest.display().to_string(),
        source: Box::new(source),
    })?;
    let appa_package::Role::Battery(battery) = &package.role else {
        return Ok(vec![include_path]);
    };
    let is_base = std::fs::canonicalize(dir.join(battery.base.as_str())).is_ok_and(|base| base == include_path);
    match (is_base, battery.targets.policies()) {
        (true, _) => (),
        (false, Some(_)) => {
            return Err(ConfigError::TargetPolicyIncluded {
                path: include_path.display().to_string(),
            });
        }
        (false, None) => return Ok(vec![include_path]),
    }
    if !battery.targets.supports(target) {
        return Err(ConfigError::UnsupportedBatteryTarget {
            path: include_path.display().to_string(),
            target,
        });
    }
    battery
        .compose_order(target)
        .into_iter()
        .map(|policy| {
            let policy_path = dir.join(policy.as_str());
            std::fs::canonicalize(&policy_path).map_err(|source| unreadable(&policy_path, source))
        })
        .collect()
}

fn unreadable(path: &Path, source: std::io::Error) -> ConfigError {
    ConfigError::Unreadable {
        path: path.display().to_string(),
        source,
    }
}

fn parse_toml<T: serde::de::DeserializeOwned>(path: &Path, text: &str) -> Result<T, ConfigError> {
    toml::from_str(text).map_err(|source| ConfigError::Unparsable {
        path: path.display().to_string(),
        source,
    })
}

/// Every variable a battery's externals name, in `token_env` or `principal_token_env`, is one
/// the host granted it. Shapes
/// other than a table of tables are left to composition, which refuses them.
fn refuse_ungranted_credentials(battery: &HostedBattery<'_>, included: &toml::Table) -> Result<(), ConfigError> {
    let sections = included
        .get("externals")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flat_map(|externals| {
            externals
                .iter()
                .filter_map(|(section, entries)| Some((section, entries.as_table()?)))
        });
    for (section, entries) in sections {
        // A profile (`[externals.jev]`) names its credential on the section itself; a
        // binding section names one per entry.
        let profile = entries.get("token_env").map(|var| (section, var));
        let bindings = entries.iter().flat_map(|(name, entry)| {
            ["token_env", "principal_token_env"]
                .into_iter()
                .filter_map(move |setting| Some((name, entry.get(setting)?)))
        });
        for (name, named) in profile.into_iter().chain(bindings) {
            let vars = named.as_array().map_or(std::slice::from_ref(named), Vec::as_slice);
            if let Some(var) = vars
                .iter()
                .filter_map(toml::Value::as_str)
                .find(|var| !battery.token_env.contains(var))
            {
                return Err(ConfigError::UngrantedBatteryCredential {
                    battery: battery.name.to_string(),
                    section: section.clone(),
                    name: name.clone(),
                    var: var.to_string(),
                });
            }
        }
    }
    Ok(())
}

/// A root document with fragments composing under it, and what composing them has
/// recorded: the command origins and the tool maps the fragments carry.
struct Composition {
    document: toml::Value,
    version: i64,
    root_components: std::collections::BTreeSet<(String, String)>,
    /// The root components that name their builtin, and so take no binding.
    root_builtin_components: std::collections::BTreeSet<(String, String)>,
    /// The annotators and sanitizers the root binds under its own `[externals]`.
    root_bound: std::collections::BTreeSet<(String, String)>,
    /// The included Sanitizer declarations a root declaration replaced: their scope says
    /// which included confinements they were there for.
    replaced_sanitizers: Vec<toml::Value>,
    replaced_components: std::collections::BTreeSet<(String, String)>,
    origins: BTreeMap<String, PathBuf>,
    tool_maps: Vec<(tool_aliases::MapOrigin, tool_aliases::ToolMaps)>,
    /// The root's own `confined_results`, which composition never drops.
    root_confined: std::collections::BTreeSet<String>,
    /// Each result an included fragment confines, with the tags of the fragment's rules for
    /// that tool: an included confinement stays only while a Sanitizer can reach it.
    included_confined: BTreeMap<String, std::collections::BTreeSet<String>>,
}

impl Composition {
    fn new(mut document: toml::Value) -> Result<Composition, ConfigError> {
        let policy = document.get("policy").ok_or(ConfigError::InvalidPolicyVersion)?;
        let version = policy_version(policy).ok_or(ConfigError::InvalidPolicyVersion)?;
        let root_components = declared_components(policy);
        let root_builtin_components = REPLACEABLE
            .into_iter()
            .flat_map(|field| {
                policy
                    .get(field)
                    .and_then(toml::Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|declaration| declaration.get("builtin").is_some())
                    .filter_map(declaration_name)
                    .map(move |name| (field.to_owned(), name.to_owned()))
            })
            .collect();
        let root_bound = [("sanitizer", Section::Sanitizers), ("annotator", Section::Annotators)]
            .into_iter()
            .flat_map(|(component, section)| {
                document
                    .get("externals")
                    .and_then(|externals| externals.get(section.name()))
                    .and_then(toml::Value::as_table)
                    .into_iter()
                    .flat_map(|table| table.keys())
                    .map(move |name| (component.to_owned(), name.clone()))
            })
            .collect();
        let root_confined = policy
            .get("deployment")
            .and_then(|deployment| deployment.get("confined_results"))
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(toml::Value::as_str)
            .map(str::to_owned)
            .collect();
        if let Some(policy) = document.get_mut("policy") {
            mark_rule_source(policy, None)?;
        }
        // Fragments append their externals to the root's table, so an absent one is the
        // empty table a root file without fragment externals holds.
        let table = document.as_table_mut().expect("a TOML document parses as a table");
        table
            .entry("externals")
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        Ok(Composition {
            document,
            version,
            root_components,
            root_builtin_components,
            root_bound,
            replaced_sanitizers: Vec::new(),
            replaced_components: std::collections::BTreeSet::new(),
            origins: BTreeMap::new(),
            tool_maps: Vec::new(),
            root_confined,
            included_confined: BTreeMap::new(),
        })
    }

    fn include(
        &mut self,
        mut fragment: toml::Table,
        path: &Path,
        origin: tool_aliases::MapOrigin,
    ) -> Result<(), ConfigError> {
        let display = path.display().to_string();
        let refused = |field: String| ConfigError::IncludedTopLevel {
            path: display.clone(),
            field,
        };
        if let Some(field) = fragment
            .keys()
            .find(|field| !matches!(field.as_str(), "policy" | "externals" | "aliases"))
        {
            return Err(refused(field.clone()));
        }
        // A fragment may map its own client tools onto canonical ones; which server or host
        // serves a namespace stays the deployment's to say.
        let maps = match fragment.remove("aliases") {
            None => None,
            Some(toml::Value::Table(mut aliases)) => {
                let maps = aliases.remove("tool");
                if let Some(field) = aliases.keys().next() {
                    return Err(refused(format!("aliases.{field}")));
                }
                maps.map(tool_aliases::parse).transpose()?
            }
            Some(_) => return Err(refused("aliases".to_string())),
        };
        if let (tool_aliases::MapOrigin::Battery(battery), Some(policy)) = (&origin, fragment.get_mut("policy")) {
            mark_rule_source(policy, Some(battery))?;
        }
        self.merge_policy(&mut fragment, path, &display)?;
        self.merge_externals(fragment, path, &display)?;
        self.tool_maps.extend(maps.map(|maps| (origin, maps)));
        Ok(())
    }

    fn merge_policy(&mut self, fragment: &mut toml::Table, path: &Path, display: &str) -> Result<(), ConfigError> {
        let refused = |field: String| ConfigError::IncludedPolicyField {
            path: display.to_string(),
            field,
        };
        let mut included_policy = fragment
            .remove("policy")
            .and_then(|value| value.as_table().cloned())
            .ok_or_else(|| ConfigError::IncludedTopLevel {
                path: display.to_string(),
                field: "policy".to_string(),
            })?;
        let found_version = included_policy
            .get("version")
            .and_then(toml::Value::as_integer)
            .ok_or_else(|| refused("version".to_string()))?;
        if found_version != self.version {
            return Err(ConfigError::IncludedVersion {
                path: display.to_string(),
                root: self.version,
                found: found_version,
            });
        }

        let root_policy = self
            .document
            .get_mut("policy")
            .and_then(toml::Value::as_table_mut)
            .expect("a composition's root policy is a table");
        if let Some(deployment) = included_policy.remove("deployment") {
            for (tool, tags) in compose_included_confinement(root_policy, &included_policy, deployment, path)? {
                self.included_confined.entry(tool).or_default().extend(tags);
            }
        }
        for (field, value) in included_policy {
            if field == "version" {
                continue;
            }
            if !matches!(field.as_str(), "tool" | "annotator" | "authority" | "sanitizer") {
                return Err(refused(field));
            }
            let toml::Value::Array(mut declarations) = value else {
                return Err(refused(field));
            };
            if REPLACEABLE.contains(&field.as_str()) {
                // An Annotator or a Sanitizer is one named policy component, not an ordered
                // matcher. The root may replace one included default so a deployment can own
                // its trusted hint, mandate, and model builtin without editing a battery. A
                // second included declaration with that name is refused here instead of
                // silently choosing between two batteries.
                let mut repeated = None;
                declarations.retain(|declaration| {
                    let Some(name) = declaration_name(declaration) else {
                        return true;
                    };
                    let key = (field.clone(), name.to_string());
                    if !self.root_components.contains(&key) {
                        return true;
                    }
                    match self.replaced_components.insert(key) {
                        true if field == "sanitizer" => self.replaced_sanitizers.push(declaration.clone()),
                        true => {}
                        false => {
                            repeated.get_or_insert_with(|| name.to_owned());
                        }
                    }
                    false
                });
                if let Some(name) = repeated {
                    return Err(ConfigError::DuplicateComponent {
                        path: display.to_string(),
                        field,
                        name,
                    });
                }
            }
            let Some(destination) = root_policy
                .entry(field.clone())
                .or_insert_with(|| toml::Value::Array(Vec::new()))
                .as_array_mut()
            else {
                return Err(refused(field));
            };
            destination.append(&mut declarations);
        }
        Ok(())
    }

    fn merge_externals(&mut self, mut fragment: toml::Table, path: &Path, display: &str) -> Result<(), ConfigError> {
        let Some(included_externals) = fragment.remove("externals") else {
            return Ok(());
        };
        let toml::Value::Table(included_externals) = included_externals else {
            return Err(ConfigError::IncludedTopLevel {
                path: display.to_string(),
                field: "externals".to_string(),
            });
        };
        let root_externals = self
            .document
            .get_mut("externals")
            .and_then(toml::Value::as_table_mut)
            .ok_or_else(|| ConfigError::RootField {
                field: "externals".to_string(),
            })?;
        let origin = path.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
        for (section_name, entries) in included_externals {
            let refused = || ConfigError::IncludedExternalsField {
                path: display.to_string(),
                field: section_name.clone(),
            };
            // The one profile a fragment may carry: the `jev` key reaches only the TypeSafe
            // API, so a battery that routes tools to Jev can ship the profile its annotator
            // reads. The profile composes per field, so the root can tune its limits.
            let section = match section_name.as_str() {
                JEV_SECTION => None,
                name => Some(Section::parse(name).ok_or_else(refused)?),
            };
            let toml::Value::Table(entries) = entries else {
                return Err(refused());
            };
            let destination = root_externals
                .entry(section_name.clone())
                .or_insert_with(|| toml::Value::Table(toml::map::Map::new()))
                .as_table_mut()
                .ok_or_else(|| ConfigError::RootField {
                    field: format!("externals.{section_name}"),
                })?;
            let component = match section {
                Some(Section::Sanitizers) => Some("sanitizer"),
                Some(Section::Annotators) => Some("annotator"),
                _ => None,
            };
            for (name, entry) in entries {
                // An included binding for a component the root declares belongs to the
                // declaration the root replaces. The root's own binding, or a builtin on its
                // declaration, takes its place; a root declaration with neither keeps the
                // included binding. An Annotator that only a battery declares can also be
                // bound by the root: a battery that starts to bind its own Annotators then
                // leaves the deployment's implementation in charge. The included entry is
                // dropped whole, so none of its credentials reaches the root's. This reads
                // only the root, so it holds whichever of a battery's files declares the
                // component and whichever binds it, in any order.
                if let Some(component) = component {
                    let key = (component.to_owned(), name.clone());
                    let declared = self.root_components.contains(&key);
                    let bound = self.root_bound.contains(&key);
                    if (bound && (declared || component == "annotator"))
                        || (declared && self.root_builtin_components.contains(&key))
                    {
                        continue;
                    }
                }
                if destination.contains_key(&name) {
                    let path = display.to_string();
                    return Err(match section {
                        None => ConfigError::DuplicateJevProfile { path, field: name },
                        Some(_) => ConfigError::DuplicateExternal {
                            path,
                            section: section_name.clone(),
                            name,
                        },
                    });
                }
                if let Some(section) = section {
                    self.origins.insert(section.origin_key(&name), origin.clone());
                }
                destination.insert(name, entry);
            }
        }
        Ok(())
    }

    /// The composed document, the command origins, and where each of its rules was written,
    /// which the document no longer carries.
    fn finish(self) -> Result<Composed, ConfigError> {
        let mut document = self.document;
        leave_out_unbound_included_sanitizers(
            &mut document,
            &self.root_components,
            &self.replaced_sanitizers,
            &self.root_confined,
            &self.included_confined,
        );
        let policy = document
            .get_mut("policy")
            .expect("a composition's root policy is a table");
        let mut counts: BTreeMap<RuleSource, usize> = BTreeMap::new();
        let authored: Vec<RuleOrigin> = marked_rules(policy)
            .map(|rule| {
                let source = match rule.remove(RULE_MARK) {
                    Some(toml::Value::String(battery)) => RuleSource::Included(battery),
                    _ => RuleSource::Root,
                };
                let count = counts.entry(source.clone()).or_default();
                *count += 1;
                RuleOrigin {
                    source,
                    index: *count - 1,
                }
            })
            .collect();
        number_rules(policy);
        let aliases = aliases::of_document(&document)?;
        tool_aliases::lower(&mut document, self.tool_maps, &aliases)?;
        let policy = document
            .get_mut("policy")
            .expect("a composition's root policy is a table");
        let origins = take_rule_origins(policy, &authored);
        Ok((document, self.origins, origins))
    }
}

type Composed = (toml::Value, BTreeMap<String, PathBuf>, Vec<RuleOrigin>);

/// The key a rule carries its mark under while composition and tool resolution move, lower and
/// fan rules out: every copy of a rule keeps it. A battery's rule is marked with the battery's
/// name, then every rule with its position.
const RULE_MARK: &str = "appa_rule";

fn marked_rules(policy: &mut toml::Value) -> impl Iterator<Item = &mut toml::Table> {
    let rules = policy.get_mut("tool").and_then(toml::Value::as_array_mut);
    rules.into_iter().flatten().filter_map(toml::Value::as_table_mut)
}

/// Mark `policy`'s rules as `battery`'s, or check that the root's carry no mark.
fn mark_rule_source(policy: &mut toml::Value, battery: Option<&str>) -> Result<(), ConfigError> {
    for rule in marked_rules(policy) {
        if rule.contains_key(RULE_MARK) {
            return Err(ConfigError::ReservedRuleKey);
        }
        if let Some(battery) = battery {
            rule.insert(RULE_MARK.to_owned(), toml::Value::String(battery.to_owned()));
        }
    }
    Ok(())
}

pub(crate) fn number_rules(policy: &mut toml::Value) {
    for (position, rule) in marked_rules(policy).enumerate() {
        let position = i64::try_from(position).expect("a policy holds fewer than i64::MAX rules");
        rule.insert(RULE_MARK.to_owned(), toml::Value::Integer(position));
    }
}

/// Remove every rule's number from `policy`, returning in rule order the origin `authored`
/// holds at that number.
pub(crate) fn take_rule_origins(policy: &mut toml::Value, authored: &[RuleOrigin]) -> Vec<RuleOrigin> {
    marked_rules(policy)
        .enumerate()
        .map(|(position, rule)| {
            let number = rule.remove(RULE_MARK).and_then(|mark| mark.as_integer());
            number
                .and_then(|number| authored.get(usize::try_from(number).ok()?))
                .cloned()
                .unwrap_or(RuleOrigin {
                    source: RuleSource::Root,
                    index: position,
                })
        })
        .collect()
}

/// The one deployment setting a fragment may carry: `confined_results` over tools the
/// fragment itself declares, so a battery that ships an output sanitizer also names the
/// result it withholds. The names join the root's list; every other deployment key stays
/// the root's alone.
fn compose_included_confinement(
    root_policy: &mut toml::map::Map<String, toml::Value>,
    included_policy: &toml::map::Map<String, toml::Value>,
    deployment: toml::Value,
    include_path: &Path,
) -> Result<Vec<(String, Vec<String>)>, ConfigError> {
    let refused = |field: &str| ConfigError::IncludedPolicyField {
        path: include_path.display().to_string(),
        field: field.to_owned(),
    };
    let deployment = deployment.as_table().ok_or_else(|| refused("deployment"))?;
    if let Some(field) = deployment.keys().find(|field| field.as_str() != "confined_results") {
        return Err(refused(&format!("deployment.{field}")));
    }
    let confined: Vec<String> = deployment
        .get("confined_results")
        .and_then(toml::Value::as_array)
        .ok_or_else(|| refused("deployment.confined_results"))?
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| refused("deployment.confined_results"))
        })
        .collect::<Result<_, _>>()?;
    let declared: std::collections::BTreeSet<&str> = included_policy
        .get("tool")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(declaration_name)
        .map(|name| name.split('(').next().unwrap_or(name))
        .collect();
    if let Some(tool) = confined.iter().find(|tool| !declared.contains(tool.as_str())) {
        return Err(ConfigError::IncludedConfinesForeignTool {
            path: include_path.display().to_string(),
            tool: tool.clone(),
        });
    }
    let destination = root_policy
        .entry("deployment".to_string())
        .or_insert_with(|| toml::Value::Table(toml::map::Map::new()))
        .as_table_mut()
        .ok_or_else(|| refused("deployment"))?
        .entry("confined_results".to_string())
        .or_insert_with(|| toml::Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or_else(|| refused("deployment.confined_results"))?;
    let mut tagged = Vec::new();
    for tool in confined {
        if !destination.iter().any(|entry| entry.as_str() == Some(&tool)) {
            destination.push(toml::Value::String(tool.clone()));
        }
        let tags = included_policy
            .get("tool")
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .filter(|rule| declaration_name(rule).is_some_and(|name| name.split('(').next().unwrap_or(name) == tool))
            .filter_map(|rule| rule.get("tags").and_then(toml::Value::as_array))
            .flatten()
            .filter_map(toml::Value::as_str)
            .map(str::to_owned)
            .collect();
        tagged.push((tool, tags));
    }
    Ok(tagged)
}

/// An included Sanitizer that names no builtin says what to remove, not which model
/// removes it: that is the deployment's to say, by binding it under `[externals.sanitizers]`
/// or by re-declaring it. One nothing binds is left out of the composed policy, so no plan
/// offers a consult that cannot answer, and the deployment decides as it would without the
/// Sanitizer. An included confinement a left-out output Sanitizer was there for goes with
/// it, unless a remaining one reaches it. Laws 5 to 8 of the [module's composition
/// laws](self#composition-laws) state exactly what stays.
fn leave_out_unbound_included_sanitizers(
    document: &mut toml::Value,
    root_components: &std::collections::BTreeSet<(String, String)>,
    replaced_sanitizers: &[toml::Value],
    root_confined: &std::collections::BTreeSet<String>,
    included_confined: &BTreeMap<String, std::collections::BTreeSet<String>>,
) {
    let bound: std::collections::BTreeSet<String> = document
        .get("externals")
        .and_then(|externals| externals.get(Section::Sanitizers.name()))
        .and_then(toml::Value::as_table)
        .map(|table| table.keys().cloned().collect())
        .unwrap_or_default();
    let Some(policy) = document.get_mut("policy").and_then(toml::Value::as_table_mut) else {
        return;
    };
    // A name stays while any of its declarations must: the root declares it, one names its
    // builtin, the engine applies it itself (`attest-schema`), or the deployment binds it.
    // Every declaration of a kept name stays, so two of one name reach duplicate validation.
    let kept_names: std::collections::BTreeSet<String> = root_components
        .iter()
        .filter(|(field, _)| field == "sanitizer")
        .map(|(_, name)| name.clone())
        .chain(bound)
        .chain([SanitizerName::ATTEST_SCHEMA.to_owned()])
        .chain(
            policy
                .get("sanitizer")
                .and_then(toml::Value::as_array)
                .into_iter()
                .flatten()
                .filter(|declaration| declaration.get("builtin").is_some())
                .filter_map(declaration_name)
                .map(str::to_owned),
        )
        .collect();
    // The scope of an output Sanitizer that can run on a confined result. `attest-schema`
    // runs only on a child's return, never on a confined tool result.
    let scope = |declaration: &toml::Value| -> Option<Option<Vec<String>>> {
        let on_output = declaration_name(declaration) != Some(SanitizerName::ATTEST_SCHEMA)
            && declaration
                .get("on")
                .and_then(toml::Value::as_array)
                .is_some_and(|on| on.iter().any(|stage| stage.as_str() == Some("tool_output")));
        // An empty tag list is unscoped, as in the engine's `Scope::covers`.
        on_output.then(|| {
            declaration
                .get("tags")
                .and_then(toml::Value::as_array)
                .filter(|tags| !tags.is_empty())
                .map(|tags| tags.iter().filter_map(toml::Value::as_str).map(str::to_owned).collect())
        })
    };
    let mut kept_scopes = Vec::new();
    // A replaced included sanitizer is gone too: the root's replacement, kept below, decides
    // which of its confinements still have a sanitizer to run on.
    let mut left_out_scopes: Vec<Option<Vec<String>>> = replaced_sanitizers.iter().filter_map(scope).collect();
    if let Some(sanitizers) = policy.get_mut("sanitizer").and_then(toml::Value::as_array_mut) {
        sanitizers.retain(|declaration| {
            let Some(name) = declaration_name(declaration) else {
                return true;
            };
            let kept = kept_names.contains(name);
            if !kept {
                tracing::info!(
                    sanitizer = name,
                    "an included sanitizer is not bound by this deployment and is not offered"
                );
                left_out_scopes.extend(scope(declaration));
            }
            kept
        });
        kept_scopes.extend(sanitizers.iter().filter_map(scope));
    }
    let reaches = |scopes: &[Option<Vec<String>>], tags: &std::collections::BTreeSet<String>| {
        scopes.iter().any(|scope| match scope {
            None => true,
            Some(scope) => scope.iter().any(|tag| tags.contains(tag)),
        })
    };
    let rules = policy
        .get("tool")
        .and_then(toml::Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    // Only a confinement a left-out Sanitizer was there for goes with it; one a battery
    // keeps for its own sake, such as withholding a result with effects, stays. What it was
    // there for reads the including fragments' own rules for the tool; whether a remaining
    // Sanitizer reaches it reads every composed rule, as the engine's coverage check does.
    let released: std::collections::BTreeSet<String> = included_confined
        .iter()
        .filter(|(tool, own)| {
            reaches(&left_out_scopes, own) && !reaches(&kept_scopes, &composed_rule_tags(rules, tool))
        })
        .map(|(tool, _)| tool.clone())
        .collect();
    if let Some(confined) = policy
        .get_mut("deployment")
        .and_then(|deployment| deployment.get_mut("confined_results"))
        .and_then(toml::Value::as_array_mut)
    {
        confined.retain(|entry| {
            entry
                .as_str()
                .is_none_or(|tool| root_confined.contains(tool) || !released.contains(tool))
        });
    }
}

/// The tags of every composed rule the engine reads as a variant of calls to `tool`: a rule
/// for the tool with or without an argument selector, an `mcp/*/` rule for its tool name,
/// and the wildcard where none of those is a bare contract.
fn composed_rule_tags(rules: &[toml::Value], tool: &str) -> std::collections::BTreeSet<String> {
    let covers = |bare: &str| {
        bare == tool
            || bare.strip_prefix("mcp/*/").is_some_and(|leaf| {
                tool.strip_prefix("mcp/")
                    .and_then(|rest| rest.split_once('/'))
                    .is_some_and(|(_, name)| name == leaf)
            })
    };
    let variants: Vec<(&toml::Value, bool)> = rules
        .iter()
        .filter_map(|rule| {
            let name = declaration_name(rule)?;
            let (bare, selected) = name.split_once('(').map_or((name, false), |(bare, _)| (bare, true));
            covers(bare).then_some((rule, selected))
        })
        .collect();
    let bare_contract = variants.iter().any(|(_, selected)| !selected);
    let wildcard = rules
        .iter()
        .filter(|rule| !bare_contract && declaration_name(rule) == Some("*"));
    variants
        .iter()
        .map(|(rule, _)| *rule)
        .chain(wildcard)
        .filter_map(|rule| rule.get("tags").and_then(toml::Value::as_array))
        .flatten()
        .filter_map(toml::Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// The context section's bindings, and the hint of every provider that declares one.
fn split_context(raw: BTreeMap<String, RawContextBinding>) -> Result<SplitContext, ConfigError> {
    let mut bindings = BTreeMap::new();
    let mut hints = BTreeMap::new();
    for (name, entry) in raw {
        let (binding, hint) = entry.split();
        if let Some(hint) = hint.filter(|hint| !hint.trim().is_empty()) {
            let hint = ContextHint::new(hint).map_err(|HintTooLong { len, max }| ConfigError::ContextHintTooLong {
                name: name.clone(),
                len,
                max,
            })?;
            hints.insert(ContextProviderName::new(name.clone()), hint);
        }
        bindings.insert(name, binding);
    }
    Ok((bindings, hints))
}

type SplitContext = (BTreeMap<String, RawBinding>, BTreeMap<ContextProviderName, ContextHint>);

/// An annotator, context-provider or recorder binding after its section refused every `builtin`
/// at parse.
fn transport_only(implementation: Implementation) -> Transport {
    match implementation {
        Implementation::Transport(transport) => transport,
        Implementation::Builtin(_) => {
            unreachable!("the annotators, context and recorders sections refuse every builtin")
        }
    }
}

fn resolve_bindings(
    section: Section,
    raw: BTreeMap<String, RawBinding>,
    origins: &BTreeMap<String, PathBuf>,
    keys: KeySource<'_>,
    llm_configured: bool,
) -> Result<BTreeMap<String, Implementation>, ConfigError> {
    raw.into_iter()
        .map(|(name, entry)| {
            let implementation = resolve_binding(section, &name, entry, origins, keys, llm_configured)?;
            Ok((name, implementation))
        })
        .collect()
}

/// One entry's implementation choice: exactly one of `url` (with an optional token), a
/// `command`, or a `builtin` the section accepts.
fn resolve_binding(
    section: Section,
    name: &str,
    entry: RawBinding,
    origins: &BTreeMap<String, PathBuf>,
    keys: KeySource<'_>,
    llm_configured: bool,
) -> Result<Implementation, ConfigError> {
    let RawBinding {
        url,
        token_env,
        builtin,
        command,
        principal,
        principal_token_env,
        principal_token_fallback,
    } = entry;
    let acts_for = resolve_principal(
        section,
        name,
        command.is_some(),
        principal,
        principal_token_env,
        principal_token_fallback,
    )?;
    match (url, builtin, command) {
        (Some(url), None, None) => {
            let url = validated_url(section.name(), name, url)?;
            let token = resolve_token(section.name(), name, token_env, keys)?;
            Ok(Implementation::Transport(Transport::Url(Endpoint::new(url, token))))
        }
        (None, Some(builtin), None) if token_env.is_none() => {
            section.check_builtin(name, &builtin)?;
            if builtin == LLM_BUILTIN && !llm_configured {
                return Err(ConfigError::LlmNotConfigured {
                    section: section.name(),
                    name: name.to_string(),
                });
            }
            Ok(Implementation::Builtin(builtin))
        }
        (None, None, Some(argv)) => Ok(Implementation::Transport(Transport::Command(resolve_command(
            section, name, argv, token_env, acts_for, origins,
        )?))),
        _ => Err(ConfigError::ImplementationChoice {
            section: section.name(),
            name: name.to_string(),
        }),
    }
}

/// The audience section's entries: a URL or command source, or a `readers` roster, each
/// with the optional `lookup` redirect. A redirect names another entry of this table that
/// answers directly — never one that redirects in turn — and a roster exists only to be
/// named by one.
fn resolve_audience_bindings(
    raw: BTreeMap<String, RawAudienceBinding>,
    origins: &BTreeMap<String, PathBuf>,
    keys: KeySource<'_>,
) -> Result<BTreeMap<String, AudienceBinding>, ConfigError> {
    let section = Section::Audience;
    let mut bindings = BTreeMap::new();
    for (name, entry) in raw {
        let RawAudienceBinding {
            url,
            token_env,
            command,
            principal,
            principal_token_env,
            principal_token_fallback,
            readers,
            lookup: redirect,
            selectors,
        } = entry;
        let acts_for = resolve_principal(
            section,
            &name,
            command.is_some(),
            principal,
            principal_token_env,
            principal_token_fallback,
        )?;
        let templates = match &selectors {
            None => Vec::new(),
            Some(selectors) => declare_templates(&name, selectors)?,
        };
        // A roster answers lookups only and a source declares what it serves, so a roster
        // with `selectors` is neither.
        let implementation = match (url, command, readers) {
            (Some(url), None, None) => {
                let url = validated_url(section.name(), &name, url)?;
                let token = resolve_token(section.name(), &name, token_env, keys)?;
                AudienceImplementation::Transport(Transport::Url(Endpoint::new(url, token)))
            }
            (None, Some(argv), None) => AudienceImplementation::Transport(Transport::Command(resolve_command(
                section, &name, argv, token_env, acts_for, origins,
            )?)),
            (None, None, Some(readers)) if token_env.is_none() && templates.is_empty() => {
                AudienceImplementation::Readers(resolve_readers(&name, readers)?)
            }
            _ => {
                return Err(ConfigError::ImplementationChoice {
                    section: section.name(),
                    name,
                });
            }
        };
        bindings.insert(
            name,
            AudienceBinding {
                implementation,
                lookup: redirect,
                templates,
            },
        );
    }
    for (name, binding) in &bindings {
        let Some(target) = &binding.lookup else {
            continue;
        };
        let Some(answering) = bindings.get(target) else {
            return Err(ConfigError::UnknownLookupTarget {
                name: name.clone(),
                target: target.clone(),
            });
        };
        if answering.lookup.is_some() {
            return Err(ConfigError::ChainedLookup {
                name: name.clone(),
                target: target.clone(),
            });
        }
    }
    // A roster exists for the providers that send it their lookups, and every key belongs
    // to one of them: a key under any other prefix could never be asked. An empty roster
    // maps nobody and holds no such key, so it may stand ready in a root one target names it
    // from (a battery's multi-user target) and another does not.
    for (name, binding) in &bindings {
        let AudienceImplementation::Readers(readers) = &binding.implementation else {
            continue;
        };
        let routed: std::collections::BTreeSet<&str> = bindings
            .iter()
            .filter(|(_, other)| other.lookup.as_deref() == Some(name))
            .map(|(provider, _)| provider.as_str())
            .collect();
        if routed.is_empty() && !readers.is_empty() {
            return Err(ConfigError::ReadersWithoutLookup { name: name.clone() });
        }
        if let Some(member) = readers.keys().find(|member| {
            !member
                .provider_prefix()
                .is_some_and(|provider| routed.contains(provider))
        }) {
            return Err(ConfigError::BadReaderMapping {
                name: name.clone(),
                member: member.as_str().to_string(),
                reason: "whose provider sends no lookups to this roster".to_string(),
            });
        }
    }
    Ok(bindings)
}

/// A roster's entries under the one reader shape rule: each key a provider-qualified
/// member, each value an address or a reader in that member's own provider namespace.
fn resolve_readers(name: &str, readers: BTreeMap<String, String>) -> Result<BTreeMap<ReaderId, ReaderId>, ConfigError> {
    let refused = |member: &str, reason: &str| ConfigError::BadReaderMapping {
        name: name.to_string(),
        member: member.to_string(),
        reason: reason.to_string(),
    };
    readers
        .into_iter()
        .map(|(member, principal)| {
            let member = ReaderId::new(member);
            let Some(provider) = member.provider_prefix().filter(|_| member.is_literal()) else {
                return Err(refused(member.as_str(), "which is not a <provider>:<id> member"));
            };
            let principal = ReaderId::new(principal);
            if !well_formed_reader(provider, &principal) {
                return Err(refused(
                    member.as_str(),
                    &format!(
                        "to {:?}, which is neither an address nor a {provider}-qualified id",
                        principal.as_str()
                    ),
                ));
            }
            Ok((member, principal))
        })
        .collect()
}

/// A command's `token_env` is the opposite of a URL's: the runtime sends nothing, it
/// forwards each variable named, one or a list, to the child that reads it, and only from
/// the passthrough namespace. Presence is deliberately not checked here — the runtime never reads the
/// value, so a policy stays loadable and describable on a machine that holds no provider
/// credential, and a missing one surfaces as the child's own refusal to answer.
fn resolve_command(
    section: Section,
    name: &str,
    argv: Vec<String>,
    token_env: Option<RawTokenEnv>,
    principal: Option<PrincipalAccess>,
    origins: &BTreeMap<String, PathBuf>,
) -> Result<ResolverCommand, ConfigError> {
    if argv.is_empty() || argv.iter().any(String::is_empty) {
        return Err(ConfigError::InvalidCommand {
            section: section.name(),
            name: name.to_string(),
        });
    }
    let token_env = command_credentials(section, name, token_env)?;
    let of_principal = principal.iter().flat_map(|principal| &principal.token_env);
    if let Some(var) = of_principal.into_iter().find(|var| token_env.contains(var)) {
        return Err(ConfigError::PrincipalBinding {
            section: section.name(),
            name: name.to_string(),
            reason: format!("names {var} in both token_env and principal_token_env"),
        });
    }
    if let Some(var) = principal.iter().find_map(|principal| principal.fallback.as_ref())
        && !token_env.contains(var)
    {
        return Err(ConfigError::PrincipalBinding {
            section: section.name(),
            name: name.to_string(),
            reason: format!("falls back to {var}, which its token_env does not name"),
        });
    }
    Ok(ResolverCommand {
        argv,
        cwd: origins
            .get(&section.origin_key(name))
            .expect("every composed command binding records its source")
            .clone(),
        token_env,
        principal,
    })
}

/// The variables one of a command's credential settings names: none, or a list that is not
/// empty, each from the passthrough namespace.
fn command_credentials(section: Section, name: &str, named: Option<RawTokenEnv>) -> Result<Vec<String>, ConfigError> {
    let vars = match named {
        None => Vec::new(),
        Some(RawTokenEnv::One(var)) => vec![var],
        Some(RawTokenEnv::Many(vars)) if !vars.is_empty() => vars,
        Some(RawTokenEnv::Many(_)) => {
            return Err(ConfigError::TokenEnvList {
                section: section.name(),
                name: name.to_string(),
            });
        }
    };
    if let Some(var) = vars.iter().find(|var| !var.starts_with(PROVIDER_CREDENTIAL_PREFIX)) {
        return Err(ConfigError::CommandCredentialVariable {
            section: section.name(),
            name: name.to_string(),
            var: var.clone(),
            prefix: PROVIDER_CREDENTIAL_PREFIX,
        });
    }
    Ok(vars)
}

/// What a binding asks to learn of the session principal. Only a command asks: the host alone
/// approves a `url` ([`Config::enable_consult_principal`]), and a recorder writes after the
/// call, for no one person.
fn resolve_principal(
    section: Section,
    name: &str,
    is_command: bool,
    principal: Option<bool>,
    token_env: Option<RawTokenEnv>,
    fallback: Option<String>,
) -> Result<Option<PrincipalAccess>, ConfigError> {
    let refused = |reason: &str| ConfigError::PrincipalBinding {
        section: section.name(),
        name: name.to_string(),
        reason: reason.to_string(),
    };
    let one = matches!(&token_env, Some(RawTokenEnv::One(_)))
        || matches!(&token_env, Some(RawTokenEnv::Many(vars)) if vars.len() == 1);
    if fallback.is_some() && !one {
        return Err(refused(
            "sets principal_token_fallback, which stands in for exactly one principal_token_env variable",
        ));
    }
    match (principal, &token_env) {
        (None | Some(false), None) => return Ok(None),
        (Some(false), Some(_)) => return Err(refused("sets principal = false beside principal_token_env")),
        (Some(true), _) | (None, Some(_)) => {}
    }
    if !is_command {
        return Err(refused("asks for the session principal, and only a command may"));
    }
    if matches!(section, Section::Recorders) {
        return Err(refused(
            "asks for the session principal, which a recorder does not have",
        ));
    }
    Ok(Some(PrincipalAccess {
        token_env: command_credentials(section, name, token_env)?,
        fallback,
    }))
}

/// The `[externals.claude_code]` table with its defaults filled: bare `claude` on `PATH`,
/// the `sonnet` alias, and the model-consult limits.
fn resolve_claude_code(raw: Option<RawClaudeCode>) -> Result<ClaudeCode, ConfigError> {
    let Some(raw) = raw else {
        return Ok(ClaudeCode::default());
    };
    let defaults = ClaudeCode::default();
    Ok(ClaudeCode {
        command: raw.command.map(PathBuf::from).unwrap_or(defaults.command),
        model: raw.model.unwrap_or(defaults.model),
        limits: ModelLimits::declared("claude_code", raw.timeout_ms, raw.max_concurrent, defaults.limits)?,
    })
}

/// The `[externals.jev]` table. A consult is one short HTTPS request, so its budget
/// defaults to the shared `timeout`; below [`JEV_MIN_TIMEOUT`] no attempt fits in it.
fn resolve_jev(
    raw: RawJev,
    shared_timeout: Duration,
    keys: KeySource<'_>,
    operator_url: Option<String>,
) -> Result<JevProfile, ConfigError> {
    let token_env = raw.token_env.ok_or(ConfigError::MissingJevKey)?;
    if !token_env.starts_with(RUNTIME_VARIABLE_PREFIX) {
        return Err(ConfigError::ForeignSecretVariable {
            section: JEV_SECTION,
            name: JEV_SECTION.to_string(),
            var: token_env,
        });
    }
    let url = match operator_url {
        Some(url) => validated_url(JEV_SECTION, JEV_URL_VARIABLE, url)?,
        None => JEV_DEFAULT_URL.to_string(),
    };
    let default = ModelLimits {
        timeout: shared_timeout,
        max_concurrent: DEFAULT_JEV_CONCURRENCY,
    };
    let limits = ModelLimits::declared(JEV_SECTION, raw.timeout_ms, raw.max_concurrent, default)?;
    if limits.timeout < JEV_MIN_TIMEOUT {
        return Err(ConfigError::ModelLimitTooSmall {
            section: JEV_SECTION,
            field: "timeout_ms",
            min: JEV_MIN_TIMEOUT.as_millis(),
        });
    }
    Ok(JevProfile {
        url,
        key: ProfileKey::read(token_env, keys),
        limits,
    })
}

fn resolve_llm(raw: RawLlm, keys: KeySource<'_>) -> Result<LlmProfile, ConfigError> {
    const SECTION: &str = "llm";
    let provider = LlmProvider::parse(&raw.provider).ok_or_else(|| ConfigError::InvalidLlmProvider {
        provider: raw.provider.clone(),
    })?;
    let limits = ModelLimits::declared(SECTION, raw.timeout_ms, raw.max_concurrent, ModelLimits::MODEL_CALL)?;
    let url = raw.url.map(|url| validated_url(SECTION, SECTION, url)).transpose()?;
    let key = raw
        .token_env
        .map(|var| endpoint_token_variable(SECTION, SECTION, var, PLATFORM_NAME_CASE))
        .transpose()?
        .map(|var| ProfileKey::read(var, keys));
    Ok(LlmProfile {
        provider,
        model: raw.model,
        url,
        key,
        limits,
    })
}

/// The URL rules every endpoint shares: `https` anywhere, cleartext `http` only to
/// loopback, and no credentials inside the URL.
fn validated_url(section: &'static str, name: &str, url: String) -> Result<String, ConfigError> {
    let parsed = reqwest::Url::parse(&url).map_err(|_| ConfigError::InvalidEndpoint {
        section,
        name: name.to_string(),
        url: url.clone(),
    })?;
    match parsed.scheme() {
        "https" => {}
        "http" => {
            if !is_loopback(&parsed) {
                return Err(ConfigError::CleartextEndpoint {
                    section,
                    name: name.to_string(),
                    url,
                });
            }
        }
        _ => {
            return Err(ConfigError::InvalidEndpoint {
                section,
                name: name.to_string(),
                url,
            });
        }
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ConfigError::CredentialsInUrl {
            section,
            name: name.to_string(),
        });
    }
    Ok(url)
}

fn resolve_token(
    section: &'static str,
    name: &str,
    token_env: Option<RawTokenEnv>,
    keys: KeySource<'_>,
) -> Result<Option<EndpointToken>, ConfigError> {
    // The runtime sends one bearer token, so a URL names one variable.
    let var = match token_env {
        None => return Ok(None),
        Some(RawTokenEnv::One(var)) => var,
        Some(RawTokenEnv::Many(_)) => {
            return Err(ConfigError::TokenEnvList {
                section,
                name: name.to_string(),
            });
        }
    };
    let var = endpoint_token_variable(section, name, var, PLATFORM_NAME_CASE)?;
    let KeySource::Lookup(lookup) = keys else {
        return Ok(Some(EndpointToken::Deferred));
    };
    match lookup(&var) {
        Some(value) if !value.is_empty() => Ok(Some(EndpointToken::Set(Token::new(value)))),
        _ => Err(ConfigError::MissingSecret {
            section,
            name: name.to_string(),
            var,
        }),
    }
}

/// A variable a bearer token this runtime sends itself may come from: an `APPA_*` one
/// outside the provider namespace a command child inherits, however `case` spells it.
fn endpoint_token_variable(
    section: &'static str,
    name: &str,
    var: String,
    case: NameCase,
) -> Result<String, ConfigError> {
    if !var.starts_with(RUNTIME_VARIABLE_PREFIX) {
        return Err(ConfigError::ForeignSecretVariable {
            section,
            name: name.to_string(),
            var,
        });
    }
    if case.in_namespace(std::ffi::OsStr::new(&var), PROVIDER_CREDENTIAL_PREFIX) {
        return Err(ConfigError::ChildCredentialVariable {
            section,
            name: name.to_string(),
            var,
            prefix: PROVIDER_CREDENTIAL_PREFIX,
        });
    }
    Ok(var)
}

fn is_loopback(url: &reqwest::Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(domain)) => domain == "localhost",
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUNDLE_ROOT: &str = "[policy]\nversion=2\n[externals]\ntimeout_ms=5000\nmax_body_bytes=65536\n";

    /// The store's own reason survives into the load error, not just that it failed.
    #[cfg(feature = "daemon")]
    #[test]
    fn an_unavailable_credential_store_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("appa.toml");
        std::fs::write(&path, BUNDLE_ROOT).unwrap();
        std::fs::create_dir(dir.path().join("credentials.db")).unwrap();
        let expected = crate::credentials::CredentialStore::for_config(&path)
            .unwrap()
            .values()
            .unwrap_err();
        match Config::load_local(&path, &[]) {
            Err(ConfigError::CredentialStore { reason }) => assert_eq!(reason, expected),
            other => panic!("expected the store's refusal, got {other:?}"),
        }
    }

    #[test]
    fn bundle_files_do_not_change_policy_identity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("appa.toml");
        std::fs::write(&path, BUNDLE_ROOT).unwrap();
        let before = Config::load(&path).unwrap();
        std::fs::write(
            &path,
            format!("{BUNDLE_ROOT}[bundle]\nfiles=[\"local.py\", \"../shared/data.json\"]\n"),
        )
        .unwrap();
        let after = Config::load(&path).unwrap();
        assert_eq!(before.policy_file().bytes(), after.policy_file().bytes());
        assert!(!String::from_utf8_lossy(after.policy_file().bytes()).contains("bundle"));
    }

    #[test]
    fn bundle_files_reject_unknown_types_and_unsafe_source_paths() {
        for table in [
            "file=[]",
            "files=\"helper.py\"",
            "files=[1]",
            "files=[\"\"]",
            "files=[\"/absolute.py\"]",
            "files=['C:/helper.py']",
            "files=['C:helper.py']",
            "files=['helper\\file.py']",
            "files=['helper.py', 'helper.py']",
        ] {
            let text = format!("{BUNDLE_ROOT}[bundle]\n{table}\n");
            assert!(toml::from_str::<RawConfig>(&text).is_err(), "accepted {table}");
        }
        assert!(toml::from_str::<RawConfig>(&format!("{BUNDLE_ROOT}[bundle]\n")).is_ok());
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("appa.toml"),
            format!("include=['included.toml']\n{BUNDLE_ROOT}"),
        )
        .unwrap();
        std::fs::write(
            dir.path().join("included.toml"),
            "[policy]\nversion=2\n[bundle]\nfiles=[]\n",
        )
        .unwrap();
        assert!(
            matches!(Config::load(&dir.path().join("appa.toml")), Err(ConfigError::IncludedTopLevel { field, .. }) if field == "bundle")
        );
    }

    /// The filesystem root is a canonical path with no parent to look for a battery
    /// manifest in.
    #[cfg(unix)]
    #[test]
    fn an_include_that_resolves_to_the_filesystem_root_is_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("appa.toml"),
            format!("include=['root.toml']\n{BUNDLE_ROOT}"),
        )
        .unwrap();
        std::os::unix::fs::symlink("/", dir.path().join("root.toml")).unwrap();
        assert!(matches!(
            Config::load_for_target(&dir.path().join("appa.toml"), &[], BatteryTarget::SingleUser),
            Err(ConfigError::Unreadable { path, .. }) if path == "/"
        ));
    }

    #[cfg(feature = "daemon")]
    #[test]
    fn root_command_metadata_and_include_origins_compose() {
        let dir = tempfile::tempdir().unwrap();
        let root_dir = dir.path().canonicalize().unwrap();
        let command_dir = root_dir.join("snapshot-root");
        let included_dir = root_dir.join("shared");
        std::fs::create_dir(&included_dir).unwrap();
        std::fs::write(
            included_dir.join("policy.toml"),
            "[policy]\nversion=2\n[externals.sanitizers.shared]\ncommand=['python3','helper.py']\n",
        )
        .unwrap();
        let text = format!(
            "include=['shared/policy.toml']\n{BUNDLE_ROOT}[externals.annotators.root]\ncommand=['python3','root.py']\n[appa_composed.command_cwd]\n'annotators.root'={}\n",
            toml::Value::String(command_dir.to_str().unwrap().to_owned())
        );
        let origins = root_command_directories(&text, &root_dir).unwrap();
        assert_eq!(
            origins,
            BTreeMap::from([("annotators.root".to_owned(), command_dir.clone())])
        );
        // No filesystem access to the recorded cwd is needed for composition.
        assert!(!command_dir.exists());
        std::fs::write(root_dir.join("appa.toml"), &text).unwrap();
        let config = Config::load(&root_dir.join("appa.toml")).unwrap();
        let Transport::Command(root) = &config.externals.annotators["root"] else {
            panic!("root command missing")
        };
        let Implementation::Transport(Transport::Command(shared)) = &config.externals.sanitizers["shared"] else {
            panic!("included command missing")
        };
        assert_eq!(root.cwd, command_dir);
        assert_eq!(shared.cwd, included_dir);
        let mismatched = text.replace("'annotators.root'=", "'sanitizers.shared'=");
        assert!(matches!(
            root_command_directories(&mismatched, &root_dir),
            Err(ConfigError::InvalidComposedMetadata { .. })
        ));
    }

    const MINIMAL: &str = r#"
        [policy]
        anything = "the runtime does not interpret this"

        [externals]
        timeout_ms = 5000
        max_body_bytes = 65536
    "#;

    const LLM_TABLE: &str = "[externals.llm]\nprovider = \"ollama\"\nmodel = \"llama\"\n";

    fn parse(text: &str) -> Result<Config, ConfigError> {
        parse_with(text, |_| None)
    }

    fn parse_with(text: &str, lookup: impl Fn(&str) -> Option<String>) -> Result<Config, ConfigError> {
        let raw: RawConfig = toml::from_str(text).expect("test fixture parses as TOML");
        Config::validate(text.to_string(), raw, Path::new("."), lookup)
    }

    /// The transport one resolved entry selected, the same view over every section.
    enum Bound<'a> {
        Url,
        Command(&'a ResolverCommand),
        Builtin(&'a str),
        Readers,
    }

    impl<'a> Bound<'a> {
        fn of(transport: &'a Transport) -> Bound<'a> {
            match transport {
                Transport::Url(_) => Bound::Url,
                Transport::Command(command) => Bound::Command(command),
            }
        }
    }

    fn bound<'a>(section: Section, config: &'a Config, name: &str) -> Option<Bound<'a>> {
        let table = match section {
            Section::Authorities => &config.externals.authorities,
            Section::Sanitizers => &config.externals.sanitizers,
            Section::Audience => {
                return config
                    .externals
                    .audience
                    .get(name)
                    .map(|binding| match &binding.implementation {
                        AudienceImplementation::Transport(transport) => Bound::of(transport),
                        AudienceImplementation::Readers(_) => Bound::Readers,
                    });
            }
            Section::Annotators | Section::Context | Section::Recorders => {
                let table = match section {
                    Section::Context => &config.externals.context,
                    Section::Recorders => &config.externals.recorders,
                    _ => &config.externals.annotators,
                };
                return table.get(name).map(Bound::of);
            }
        };
        table.get(name).map(|implementation| match implementation {
            Implementation::Transport(transport) => Bound::of(transport),
            Implementation::Builtin(builtin) => Bound::Builtin(builtin),
        })
    }

    #[test]
    fn a_minimal_file_loads_and_keeps_the_policy_opaque() {
        let config = parse(MINIMAL).expect("the minimal fixture validates");
        assert_eq!(config.externals.timeout, Duration::from_millis(5000));
        assert_eq!(config.externals.max_body_bytes, 65536);
        assert!(config.externals.annotators.is_empty());
        assert!(config.externals.llm.is_none());
        assert_eq!(
            config.policy_file().value().get("anything").and_then(|v| v.as_str()),
            Some("the runtime does not interpret this"),
        );
        assert_eq!(config.policy_file().bytes(), MINIMAL.as_bytes());
    }

    #[test]
    fn an_unstated_externals_setting_takes_its_default() {
        let bare = parse("[policy]\nversion = 2\n").expect("a file without [externals] validates");
        assert_eq!(bare.externals.timeout, Duration::from_millis(5_000));
        assert_eq!(bare.externals.review_timeout, Duration::from_millis(600_000));
        assert_eq!(bare.externals.max_body_bytes, 65_536);

        let partial = parse("[policy]\nversion = 2\n[externals]\ntimeout_ms = 1500\n").expect("validates");
        assert_eq!(partial.externals.timeout, Duration::from_millis(1_500));
        assert_eq!(partial.externals.max_body_bytes, 65_536);
    }

    #[test]
    fn an_unknown_key_is_refused() {
        let text = MINIMAL.replace("[policy]", "typo_key = 1\n[policy]");
        let result: Result<RawConfig, _> = toml::from_str(&text);
        assert!(result.is_err(), "a typo must not silently weaken a deployment");
    }

    #[test]
    fn a_zero_timeout_and_a_zero_byte_cap_are_refused() {
        let zero_timeout = MINIMAL.replace("timeout_ms = 5000", "timeout_ms = 0");
        assert!(matches!(parse(&zero_timeout), Err(ConfigError::ZeroTimeout)));

        let zero_cap = MINIMAL.replace("max_body_bytes = 65536", "max_body_bytes = 0");
        assert!(matches!(parse(&zero_cap), Err(ConfigError::ZeroByteCap)));
    }

    #[test]
    fn invalid_and_cleartext_and_credentialed_urls_are_refused() {
        let bad = format!("{MINIMAL}\n[externals.authorities.security]\nurl = \"ftp://authority.internal\"\n");
        assert!(matches!(parse(&bad), Err(ConfigError::InvalidEndpoint { .. })));

        let unparsable = format!("{MINIMAL}\n[externals.authorities.security]\nurl = \"https://\"\n");
        assert!(matches!(parse(&unparsable), Err(ConfigError::InvalidEndpoint { .. })));

        let cleartext = format!("{MINIMAL}\n[externals.authorities.security]\nurl = \"http://authority.internal\"\n");
        assert!(matches!(parse(&cleartext), Err(ConfigError::CleartextEndpoint { .. })));

        let loopback = format!("{MINIMAL}\n[externals.authorities.security]\nurl = \"http://127.0.0.1:9000/\"\n");
        assert!(parse(&loopback).is_ok());

        let userinfo =
            format!("{MINIMAL}\n[externals.authorities.security]\nurl = \"https://user:pw@authority.internal/\"\n");
        assert!(matches!(parse(&userinfo), Err(ConfigError::CredentialsInUrl { .. })));
    }

    #[test]
    fn secrets_come_only_from_appa_variables() {
        let foreign = format!(
            "{MINIMAL}\n[externals.authorities.security]\nurl = \"https://authority.internal\"\ntoken_env = \"HOME\"\n"
        );
        assert!(matches!(
            parse(&foreign),
            Err(ConfigError::ForeignSecretVariable { .. }),
        ));

        let unset = format!(
            "{MINIMAL}\n[externals.authorities.security]\nurl = \"https://authority.internal\"\ntoken_env = \"APPA_AUTHORITY_TOKEN\"\n"
        );
        assert!(matches!(parse(&unset), Err(ConfigError::MissingSecret { .. })));

        // The passthrough namespace reaches command children, so a token this runtime sends
        // may not live there — the refusal comes before the variable is even read.
        let passthrough = format!(
            "{MINIMAL}\n[externals.authorities.security]\nurl = \"https://authority.internal\"\ntoken_env = \"APPA_PROVIDER_AUTHORITY_TOKEN\"\n"
        );
        assert!(matches!(
            parse(&passthrough),
            Err(ConfigError::ChildCredentialVariable { .. }),
        ));

        let empty = format!(
            "{MINIMAL}\n[externals.authorities.security]\nurl = \"https://authority.internal\"\ntoken_env = \"APPA_AUTHORITY_TOKEN\"\n"
        );
        assert!(matches!(
            parse_with(&empty, |_| Some(String::new())),
            Err(ConfigError::MissingSecret { .. }),
        ));
    }

    /// Where names ignore case, so does the provider namespace a sent token may not name:
    /// `APPA_provider_X` is the variable `APPA_PROVIDER_X` a command child inherits.
    #[test]
    fn a_sent_token_stays_out_of_the_provider_namespace_however_it_is_spelled() {
        #[derive(Debug, PartialEq)]
        enum Verdict {
            Sent,
            Foreign,
            Provider,
        }
        let verdict = |var: &str, case| match endpoint_token_variable("authorities", "security", var.to_string(), case)
        {
            Ok(_) => Verdict::Sent,
            Err(ConfigError::ForeignSecretVariable { .. }) => Verdict::Foreign,
            Err(ConfigError::ChildCredentialVariable { .. }) => Verdict::Provider,
            Err(other) => panic!("{var}: {other}"),
        };
        for (var, exact, insensitive) in [
            ("APPA_AUTHORITY_TOKEN", Verdict::Sent, Verdict::Sent),
            ("APPA_PROVIDERX_TOKEN", Verdict::Sent, Verdict::Sent),
            ("APPA_PROVIDER_AUTHORITY_TOKEN", Verdict::Provider, Verdict::Provider),
            ("APPA_provider_AUTHORITY_TOKEN", Verdict::Sent, Verdict::Provider),
            ("APPA_Provider_Token", Verdict::Sent, Verdict::Provider),
            ("HOME", Verdict::Foreign, Verdict::Foreign),
        ] {
            assert_eq!(verdict(var, NameCase::Exact), exact, "{var}");
            assert_eq!(verdict(var, NameCase::AsciiInsensitive), insensitive, "{var}");
        }
    }

    /// A command may act for the session principal, with or without credentials of theirs, and
    /// beside a shared one.
    #[test]
    fn a_command_may_act_for_the_session_principal() {
        let bound = |fields: &str| {
            let config = parse(&format!(
                "{MINIMAL}\n[externals.annotators.readers]\ncommand = [\"python3\", \"readers.py\"]\n{fields}\n"
            ))?;
            match &config.externals.annotators["readers"] {
                Transport::Command(command) => {
                    Ok::<_, ConfigError>((command.token_env.clone(), command.principal.clone()))
                }
                _ => panic!("a command"),
            }
        };
        let own = |variables: &[&str]| {
            Some(PrincipalAccess {
                token_env: variables.iter().map(|variable| variable.to_string()).collect(),
                fallback: None,
            })
        };
        assert_eq!(bound("").unwrap(), (vec![], None));
        assert_eq!(bound("principal = false").unwrap(), (vec![], None));
        assert_eq!(bound("principal = true").unwrap(), (vec![], own(&[])));
        assert_eq!(
            bound("principal_token_env = \"APPA_PROVIDER_DESK_TOKEN\"").unwrap(),
            (vec![], own(&["APPA_PROVIDER_DESK_TOKEN"]))
        );
        assert_eq!(
            bound("token_env = \"APPA_PROVIDER_DESK_SHARED\"\nprincipal_token_env = [\"APPA_PROVIDER_DESK_ID\", \"APPA_PROVIDER_DESK_TOKEN\"]")
                .unwrap(),
            (
                vec!["APPA_PROVIDER_DESK_SHARED".to_string()],
                own(&["APPA_PROVIDER_DESK_ID", "APPA_PROVIDER_DESK_TOKEN"])
            )
        );
        let either =
            "token_env = \"APPA_PROVIDER_DESK_SHARED\"\nprincipal_token_fallback = \"APPA_PROVIDER_DESK_SHARED\"";
        let (_, access) = bound(&format!("principal_token_env = \"APPA_PROVIDER_DESK_TOKEN\"\n{either}")).unwrap();
        assert_eq!(access.unwrap().fallback.as_deref(), Some("APPA_PROVIDER_DESK_SHARED"));
        for refused in [
            // The fallback is one of the command's shared variables, for one variable of the person's.
            "principal_token_env = \"APPA_PROVIDER_DESK_TOKEN\"\nprincipal_token_fallback = \"APPA_PROVIDER_DESK_SHARED\"",
            &format!("principal_token_env = [\"APPA_PROVIDER_DESK_ID\", \"APPA_PROVIDER_DESK_TOKEN\"]\n{either}"),
            &format!("principal = true\n{either}"),
            either,
            "principal = false\nprincipal_token_env = \"APPA_PROVIDER_DESK_TOKEN\"",
            "principal_token_env = []",
            // One variable cannot hold the shared value and the person's.
            "token_env = \"APPA_PROVIDER_DESK_TOKEN\"\nprincipal_token_env = \"APPA_PROVIDER_DESK_TOKEN\"",
            // Outside the namespace a child may read.
            "principal_token_env = \"HOME\"",
        ] {
            assert!(bound(refused).is_err(), "{refused}");
        }
        let url = "[externals.annotators.readers]\nurl = \"https://readers.internal\"\nprincipal = true\n";
        assert!(matches!(
            parse(&format!("{MINIMAL}\n{url}")),
            Err(ConfigError::PrincipalBinding { name, .. }) if name == "readers"
        ));
    }

    /// A command's `token_env` is the mirror of a URL's: nothing is sent, one variable is
    /// forwarded to the child that reads it, and only from the passthrough namespace.
    #[test]
    fn a_command_forwards_one_credential_and_only_from_the_passthrough_namespace() {
        let with = |token_env: &str| {
            format!(
                "{MINIMAL}\n[externals.audience.slack]\ncommand = [\"python3\", \"source.py\"]\ntoken_env = \"{token_env}\"\n"
            )
        };
        let set = |var: &str| (var == "APPA_PROVIDER_SLACK_TOKEN").then(|| "xoxb-fixture".to_string());

        assert!(
            matches!(
                parse_with(&with("APPA_SLACK_TOKEN"), set),
                Err(ConfigError::CommandCredentialVariable { .. })
            ),
            "the runtime's own namespace never reaches a child, so a command cannot name it"
        );
        assert!(matches!(
            parse_with(&with("SLACK_TOKEN"), set),
            Err(ConfigError::CommandCredentialVariable { .. }),
        ));
        assert!(
            parse_with(&with("APPA_PROVIDER_GITHUB_TOKEN"), set).is_ok(),
            "the runtime never reads the value, so a policy stays loadable and describable \
             without the credential on the machine"
        );

        let config = parse_with(&with("APPA_PROVIDER_SLACK_TOKEN"), set).expect("the bound credential validates");
        let Some(AudienceImplementation::Transport(Transport::Command(command))) = config
            .externals
            .audience
            .get("slack")
            .map(|binding| &binding.implementation)
        else {
            panic!("the slack audience source is a command")
        };
        assert_eq!(command.token_env, ["APPA_PROVIDER_SLACK_TOKEN"]);
        assert!(
            !format!("{command:?}").contains("xoxb-fixture"),
            "the binding carries the variable name, never the credential"
        );
    }

    /// A command may list the several credentials its helper reads, each from the
    /// passthrough namespace; a URL sends one bearer token, so it names one variable.
    #[test]
    fn a_command_may_list_credentials_and_a_url_names_one() {
        let command = |token_env: &str| {
            format!(
                "{MINIMAL}\n[externals.audience.slack]\ncommand = [\"python3\", \"source.py\"]\ntoken_env = {token_env}\n"
            )
        };
        let config = parse(&command(
            "[\"APPA_PROVIDER_SLACK_HOST\", \"APPA_PROVIDER_SLACK_SECRET\"]",
        ))
        .expect("a list of passthrough variables validates");
        let Some(AudienceImplementation::Transport(Transport::Command(bound))) = config
            .externals
            .audience
            .get("slack")
            .map(|binding| &binding.implementation)
        else {
            panic!("the slack audience source is a command")
        };
        assert_eq!(
            bound.token_env,
            ["APPA_PROVIDER_SLACK_HOST", "APPA_PROVIDER_SLACK_SECRET"]
        );

        assert!(matches!(
            parse(&command("[\"APPA_PROVIDER_SLACK_HOST\", \"APPA_SLACK_SECRET\"]")),
            Err(ConfigError::CommandCredentialVariable { var, .. }) if var == "APPA_SLACK_SECRET"
        ));
        assert!(matches!(parse(&command("[]")), Err(ConfigError::TokenEnvList { .. })));
        let set = |_: &str| Some("fixture".to_string());
        assert!(matches!(
            parse_with(
                &format!(
                    "{MINIMAL}\n[externals.authorities.security]\nurl = \"https://authority.internal\"\ntoken_env = [\"APPA_AUTHORITY_TOKEN\"]\n"
                ),
                set
            ),
            Err(ConfigError::TokenEnvList { .. })
        ));
    }

    #[test]
    fn a_present_secret_resolves_and_debug_redacts_it() {
        let text = format!(
            "{MINIMAL}\n[externals.annotators.classifier]\nurl = \"https://resolver.internal\"\ntoken_env = \"APPA_RESOLVER_TOKEN\"\n"
        );
        let config = parse_with(&text, |var| {
            (var == "APPA_RESOLVER_TOKEN").then(|| "sekret".to_string())
        })
        .expect("the fixture with a set secret validates");
        assert!(!format!("{:?}", config.externals).contains("sekret"));
        let Some(Transport::Url(annotator)) = config.externals.annotators.get("classifier") else {
            panic!("the named annotator endpoint is set")
        };
        let Some(EndpointToken::Set(token)) = &annotator.token else {
            panic!("the token resolved")
        };
        assert_eq!(token.reveal(), "sekret");
        assert_eq!(format!("{token:?}"), "Token(<redacted>)");
    }

    #[test]
    fn an_unreadable_path_is_a_named_refusal() {
        let missing = Path::new("/nonexistent/appa.toml");
        assert!(matches!(Config::load(missing), Err(ConfigError::Unreadable { .. }),));
    }

    #[test]
    fn the_claude_code_table_fills_its_defaults_and_refuses_junk() {
        let config = parse(MINIMAL).expect("no claude table is the default");
        assert_eq!(config.externals.claude_code.command, PathBuf::from("claude"));
        assert_eq!(config.externals.claude_code.model, "sonnet");
        assert_eq!(config.externals.claude_code.limits, ModelLimits::MODEL_CALL);

        let text =
            format!("{MINIMAL}\n[externals.claude_code]\ncommand = \"/opt/claude/bin/claude\"\nmodel = \"pinned\"\n");
        let config = parse(&text).expect("the claude table validates");
        assert_eq!(
            config.externals.claude_code.command,
            PathBuf::from("/opt/claude/bin/claude")
        );
        assert_eq!(config.externals.claude_code.model, "pinned");
        let text = format!("{MINIMAL}\n[externals.claude_code]\nurl = \"https://x.example\"\n");
        assert!(
            toml::from_str::<RawConfig>(&text).is_err(),
            "a typo cannot silently weaken the deployment"
        );
    }

    /// Every kind × transport cell: which of `url`, `command`, and each builtin name a
    /// section accepts.
    #[test]
    fn every_section_takes_the_same_transports_and_its_own_builtins() {
        let entry = |section: Section, body: &str| {
            format!("{MINIMAL}\n{LLM_TABLE}\n[externals.{}.x]\n{body}\n", section.name())
        };
        for section in Section::ALL {
            let config = parse(&entry(section, "url = \"https://x.internal\"")).expect("a url binds everywhere");
            assert!(matches!(bound(section, &config, "x"), Some(Bound::Url)));
            let config =
                parse(&entry(section, "command = [\"python3\", \"x.py\"]")).expect("a command binds everywhere");
            assert!(matches!(bound(section, &config, "x"), Some(Bound::Command(_))));
            assert!(
                matches!(
                    parse(&entry(section, "command = [\"\"]")),
                    Err(ConfigError::InvalidCommand { .. })
                ),
                "{}: an empty argument is refused",
                section.name()
            );
        }

        let cell = |section: Section, builtin: &str| parse(&entry(section, &format!("builtin = \"{builtin}\"")));
        let accepts = |section: Section, builtin: &str| {
            let config =
                cell(section, builtin).unwrap_or_else(|error| panic!("{} takes {builtin}: {error}", section.name()));
            assert!(matches!(
                bound(section, &config, "x"),
                Some(Bound::Builtin(name)) if name == builtin
            ));
        };
        // Each section takes the builtins it owns (`external::builtin_backend`: `hitl` and
        // the stock `approve` for authorities, the stock redactors for sanitizers, the model
        // transports for both) and any module name, resolved once modules load.
        for (section, owned) in [
            (
                Section::Authorities,
                ["hitl", "approve", "claude-code", "llm", "some-module"],
            ),
            (
                Section::Sanitizers,
                ["redact-email", "redact-secrets", "claude-code", "llm", "some-module"],
            ),
        ] {
            for builtin in owned {
                accepts(section, builtin);
            }
        }
        // An Annotator names a stock builtin on its policy declaration, never here, and a
        // context provider takes none; an audience entry has no builtin key at all.
        for builtin in ["hitl", "approve", "redact-email", "claude-code", "llm", "some-module"] {
            for section in [Section::Annotators, Section::Context, Section::Recorders] {
                assert!(
                    matches!(cell(section, builtin), Err(ConfigError::BuiltinNotAllowed { .. })),
                    "{} must refuse builtin {builtin}",
                    section.name()
                );
            }
            assert!(
                toml::from_str::<RawConfig>(&entry(Section::Audience, &format!("builtin = \"{builtin}\""))).is_err(),
                "audience must refuse builtin {builtin}"
            );
        }
    }

    #[test]
    fn an_audience_lookup_names_a_direct_target_and_a_roster_is_only_a_target() {
        let with = |audience: &str| format!("{MINIMAL}\n{audience}\n");
        let source = "[externals.audience.github]\ncommand = [\"python3\", \"source.py\"]\nlookup = \"people\"\n";
        let roster = "[externals.audience.people]\nreaders = { \"github:alice\" = \"alice@corp.example\", \"github:bob\" = \"github:robert\" }\n";

        let config = parse(&with(&format!("{source}{roster}"))).expect("a roster target validates");
        assert_eq!(config.externals.audience["github"].lookup.as_deref(), Some("people"));
        let Some(AudienceImplementation::Readers(readers)) = config
            .externals
            .audience
            .get("people")
            .map(|binding| &binding.implementation)
        else {
            panic!("the roster binds as readers");
        };
        assert_eq!(
            readers.get(&ReaderId::new("github:alice")).map(ReaderId::as_str),
            Some("alice@corp.example")
        );

        assert!(matches!(
            parse(&with(source)),
            Err(ConfigError::UnknownLookupTarget { .. })
        ));
        assert!(matches!(
            parse(&with(roster)),
            Err(ConfigError::ReadersWithoutLookup { .. })
        ));
        parse(&with("[externals.audience.people]\nreaders = {}\n"))
            .expect("an empty roster no lookup names maps nobody and stands ready");
        let chained = format!(
            "{source}[externals.audience.people]\ncommand = [\"python3\", \"people.py\"]\nlookup = \"github\"\n"
        );
        assert!(matches!(parse(&with(&chained)), Err(ConfigError::ChainedLookup { .. })));
        let self_lookup = "[externals.audience.github]\ncommand = [\"python3\", \"source.py\"]\nlookup = \"github\"\n";
        assert!(matches!(
            parse(&with(self_lookup)),
            Err(ConfigError::ChainedLookup { .. })
        ));

        for (member, principal) in [
            ("alice", "alice@corp.example"),
            ("github:alice", "public"),
            ("github:alice", "slack:U1"),
            ("github:alice", "alice"),
            ("github:", "alice@corp.example"),
            ("githuub:alice", "alice@corp.example"),
        ] {
            let bad = format!("{source}[externals.audience.people]\nreaders = {{ \"{member}\" = \"{principal}\" }}\n");
            assert!(
                matches!(parse(&with(&bad)), Err(ConfigError::BadReaderMapping { .. })),
                "{member} -> {principal} must be refused"
            );
        }
        let two = format!("{source}[externals.audience.people]\nreaders = {{}}\nurl = \"https://x.internal\"\n");
        assert!(matches!(
            parse(&with(&two)),
            Err(ConfigError::ImplementationChoice { .. })
        ));
    }

    #[test]
    fn the_llm_builtin_needs_the_llm_table() {
        for section in [Section::Authorities, Section::Sanitizers] {
            let text = format!("{MINIMAL}\n[externals.{}.x]\nbuiltin = \"llm\"\n", section.name());
            assert!(
                matches!(parse(&text), Err(ConfigError::LlmNotConfigured { .. })),
                "{} llm without a profile must refuse",
                section.name()
            );
        }
    }

    #[test]
    fn the_llm_table_validates_like_an_endpoint() {
        let with = |body: &str| format!("{MINIMAL}\n[externals.llm]\nprovider = \"openai\"\nmodel = \"gpt\"\n{body}\n");
        let bare = format!("{MINIMAL}\n[externals.llm]\nprovider = \"ollama\"\nmodel = \"llama\"\n");
        let config = parse(&bare).expect("an ollama profile validates without a key");
        let llm = config.externals.llm.expect("the profile is set");
        assert_eq!(llm.provider, LlmProvider::Ollama);
        assert_eq!(llm.model, "llama");
        assert!(llm.url.is_none() && llm.key.is_none() && llm.missing_key().is_none());
        assert_eq!(llm.limits, ModelLimits::MODEL_CALL);

        let config = parse_with(
            &with("url = \"http://127.0.0.1:11434\"\ntoken_env = \"APPA_LLM_TOKEN\""),
            |var| (var == "APPA_LLM_TOKEN").then(|| "sekret".to_string()),
        )
        .expect("a full profile validates");
        let llm = config.externals.llm.expect("the profile is set");
        assert_eq!(llm.url.as_deref(), Some("http://127.0.0.1:11434"));
        assert_eq!(
            llm.key.as_ref().and_then(|key| key.token()).map(Token::reveal),
            Some("sekret")
        );

        assert!(matches!(
            parse(&with("token_env = \"OPENAI_API_KEY\"")),
            Err(ConfigError::ForeignSecretVariable { section: "llm", .. })
        ));
        assert!(matches!(
            parse(&with("token_env = \"APPA_PROVIDER_OPENAI\"")),
            Err(ConfigError::ChildCredentialVariable { section: "llm", .. })
        ));
        assert!(matches!(
            parse(&with("url = \"https://user:pw@gateway.internal/v1\"")),
            Err(ConfigError::CredentialsInUrl { section: "llm", .. })
        ));
        assert!(matches!(
            parse_with(
                &with("url = \"http://gateway.internal/v1\"\ntoken_env = \"APPA_LLM_TOKEN\""),
                |_| Some("sekret".to_string())
            ),
            Err(ConfigError::CleartextEndpoint { section: "llm", .. })
        ));
        assert!(matches!(
            parse(&with("url = \"ftp://gateway.internal\"")),
            Err(ConfigError::InvalidEndpoint { section: "llm", .. })
        ));
        let unknown = format!("{MINIMAL}\n[externals.llm]\nprovider = \"cohere\"\nmodel = \"m\"\n");
        assert!(matches!(
            parse(&unknown),
            Err(ConfigError::InvalidLlmProvider { provider }) if provider == "cohere"
        ));
        let typo = format!("{MINIMAL}\n[externals.llm]\nprovider = \"openai\"\nmodel = \"m\"\napi_key = \"x\"\n");
        assert!(toml::from_str::<RawConfig>(&typo).is_err());
    }

    /// Every model table takes `timeout_ms` and `max_concurrent` over its own defaults, and
    /// refuses a zero for either and a jev budget below its floor.
    #[test]
    fn each_model_table_declares_its_limits_over_its_defaults() {
        const JEV: &str = "[externals.jev]\ntoken_env = \"APPA_PROVIDER_JEV_API_KEY\"\n";
        const LLM: &str = "[externals.llm]\nprovider = \"ollama\"\nmodel = \"llama\"\n";
        const CLAUDE: &str = "[externals.claude_code]\n";
        let limits = |config: &Config| {
            [
                AnnotatorBuiltin::ClaudeCode,
                AnnotatorBuiltin::Llm,
                AnnotatorBuiltin::Jev,
            ]
            .map(|builtin| config.externals.model_limits(builtin))
        };
        let defaults = parse(&format!("{MINIMAL}\n{CLAUDE}{LLM}{JEV}")).expect("the model tables validate");
        assert_eq!(
            limits(&defaults),
            [
                Some(ModelLimits::MODEL_CALL),
                Some(ModelLimits::MODEL_CALL),
                Some(ModelLimits {
                    timeout: defaults.externals.timeout,
                    max_concurrent: DEFAULT_JEV_CONCURRENCY,
                }),
            ],
            "jev answers within the shared timeout; a model call gets its own"
        );

        let pinned = "timeout_ms = 90000\nmax_concurrent = 2\n";
        let declared = parse(&format!("{MINIMAL}\n{CLAUDE}{pinned}{LLM}{pinned}{JEV}{pinned}"))
            .expect("the model tables validate");
        let expected = ModelLimits {
            timeout: Duration::from_secs(90),
            max_concurrent: 2,
        };
        assert_eq!(limits(&declared), [Some(expected); 3]);

        let floor = JEV_MIN_TIMEOUT.as_millis();
        let jev_timeout = |ms: u128| format!("{JEV}timeout_ms = {ms}\n");
        let too_small = [(CLAUDE, "claude_code"), (LLM, "llm"), (JEV, "jev")]
            .into_iter()
            .flat_map(|(table, section)| {
                ["timeout_ms", "max_concurrent"].map(|field| (format!("{table}{field} = 0\n"), section, field, 1))
            })
            .chain([(jev_timeout(floor - 1), "jev", "timeout_ms", floor)]);
        for (table, section, field, min) in too_small {
            assert!(
                matches!(
                    parse(&format!("{MINIMAL}\n{table}")),
                    Err(ConfigError::ModelLimitTooSmall { section: s, field: f, min: m })
                        if s == section && f == field && m == min
                ),
                "{table} must refuse"
            );
        }
        assert!(
            parse(&format!("{MINIMAL}\n{}", jev_timeout(floor))).is_ok(),
            "the floor itself loads"
        );
    }

    #[test]
    fn an_entry_names_exactly_one_implementation() {
        let both =
            format!("{MINIMAL}\n[externals.authorities.auto]\nurl = \"https://a.example\"\nbuiltin = \"approve\"\n");
        assert!(matches!(parse(&both), Err(ConfigError::ImplementationChoice { .. })));

        let neither = format!("{MINIMAL}\n[externals.authorities.auto]\n");
        assert!(matches!(parse(&neither), Err(ConfigError::ImplementationChoice { .. })));

        let token = format!("{MINIMAL}\n[externals.authorities.auto]\nbuiltin = \"approve\"\ntoken_env = \"APPA_X\"\n");
        assert!(matches!(parse(&token), Err(ConfigError::ImplementationChoice { .. })));

        let no_tokens = format!("{MINIMAL}\n[externals.authorities.auto]\nbuiltin = \"approve\"\ntoken_env = []\n");
        assert!(matches!(
            parse(&no_tokens),
            Err(ConfigError::ImplementationChoice { .. })
        ));

        let command_and_url =
            format!("{MINIMAL}\n[externals.sanitizers.pii]\nurl = \"https://a.example\"\ncommand = [\"x\"]\n");
        assert!(matches!(
            parse(&command_and_url),
            Err(ConfigError::ImplementationChoice { .. })
        ));

        let singleton_audience = format!("{MINIMAL}\n[externals.audience]\nurl = \"https://directory.internal\"\n");
        assert!(
            toml::from_str::<RawConfig>(&singleton_audience).is_err(),
            "an audience source binds by provider name like every other section"
        );
    }

    #[test]
    fn a_builtin_name_outside_the_grammar_is_refused() {
        for bad in ["Upper", "under_score", "-lead", ""] {
            let text = format!("{MINIMAL}\n[externals.sanitizers.pii]\nbuiltin = \"{bad}\"\n");
            assert!(
                matches!(parse(&text), Err(ConfigError::InvalidBuiltinName { .. })),
                "builtin name {bad:?} must refuse",
            );
        }
    }

    #[test]
    fn includes_append_contracts_after_root_contracts_in_authored_order() {
        let dir = tempfile::tempdir().expect("temp directory");
        std::fs::write(
            dir.path().join("appa.toml"),
            r#"
                include = ["first.toml", "second.toml"]

                [policy]
                version = 2

                [[policy.tool]]
                name = "root"
                delta = {}

                [externals]
                timeout_ms = 5000
                max_body_bytes = 65536
            "#,
        )
        .expect("write root config");
        for (file, name) in [("first.toml", "first"), ("second.toml", "second")] {
            std::fs::write(
                dir.path().join(file),
                format!(
                    r#"
                        [policy]
                        version = 2

                        [[policy.tool]]
                        name = "{name}"
                        delta = {{}}
                    "#
                ),
            )
            .expect("write included config");
        }

        let config = Config::load(&dir.path().join("appa.toml")).expect("composed config loads");
        let names = config.policy_file().value()["tool"]
            .as_array()
            .expect("tool declarations")
            .iter()
            .map(|tool| tool["name"].as_str().expect("tool name"))
            .collect::<Vec<_>>();
        assert_eq!(names, ["root", "first", "second"]);
        assert!(!String::from_utf8_lossy(config.policy_file().bytes()).contains("include"));
    }

    #[test]
    fn a_battery_include_resolves_from_the_search_path_before_the_config_directory() {
        let dir = tempfile::tempdir().expect("temp directory");
        let image = dir.path().join("image");
        std::fs::create_dir_all(image.join("slack")).expect("image battery");
        std::fs::write(
            image.join("slack/appa.toml"),
            r#"
                [policy]
                version = 2

                [[policy.tool]]
                name = "from-image"
                delta = {}
            "#,
        )
        .expect("image battery config");
        std::fs::write(
            dir.path().join("appa.toml"),
            r#"
                include = ["batteries/slack/appa.toml"]

                [policy]
                version = 2

                [[policy.tool]]
                name = "root"
                delta = {}

                [externals]
                timeout_ms = 5000
                max_body_bytes = 65536
            "#,
        )
        .expect("write root config");

        let config =
            Config::load_from(&dir.path().join("appa.toml"), &[image]).expect("the search path supplies the battery");
        let names = config.policy_file().value()["tool"]
            .as_array()
            .expect("tool declarations")
            .iter()
            .map(|tool| tool["name"].as_str().expect("tool name"))
            .collect::<Vec<_>>();
        assert_eq!(names, ["root", "from-image"]);
        assert_eq!(config.included_batteries(), ["slack"]);
    }

    /// A store battery that is a link to a tree elsewhere is not loaded as
    /// the battery it is named for.
    #[cfg(unix)]
    #[test]
    fn a_battery_include_does_not_follow_a_link_in_the_store() {
        let dir = tempfile::tempdir().expect("temp directory");
        let elsewhere = dir.path().join("elsewhere/slack");
        std::fs::create_dir_all(&elsewhere).expect("linked tree");
        std::fs::write(elsewhere.join("appa.toml"), "[policy]\nversion = 2\n").expect("linked battery");
        std::fs::create_dir_all(dir.path().join("batteries")).expect("store");
        std::os::unix::fs::symlink(&elsewhere, dir.path().join("batteries/slack")).expect("store link");
        std::fs::write(
            dir.path().join("appa.toml"),
            "include = [\"batteries/slack/appa.toml\"]\n[policy]\nversion = 2\n[externals]\ntimeout_ms = 1000\nmax_body_bytes = 4096\n",
        )
        .expect("root config");

        let refused = Config::load_from(&dir.path().join("appa.toml"), &[]);
        assert!(
            matches!(&refused, Err(ConfigError::Unreadable { source, .. }) if source.kind() == std::io::ErrorKind::NotFound),
            "{refused:?}"
        );
    }

    /// A glob over a store battery that is a link is refused, whether the
    /// link stays inside the root config's folder or leads out of it; a glob
    /// over a real battery folder that matches nothing still loads.
    #[cfg(unix)]
    #[test]
    fn a_battery_glob_does_not_follow_a_link_in_the_store() {
        let dir = tempfile::tempdir().expect("temp directory");
        let inside = dir.path().join("vendor/slack");
        let outside = tempfile::tempdir().expect("outside directory");
        for tree in [inside.as_path(), outside.path()] {
            std::fs::create_dir_all(tree).expect("linked tree");
            std::fs::write(
                tree.join("appa.toml"),
                "[policy]\nversion = 2\n[[policy.tool]]\nname = \"linked\"\ndelta = {}\n",
            )
            .expect("linked battery");
        }
        std::fs::create_dir_all(dir.path().join("batteries")).expect("store");
        std::os::unix::fs::symlink(&inside, dir.path().join("batteries/slack")).expect("inside link");
        std::os::unix::fs::symlink(outside.path(), dir.path().join("batteries/github")).expect("outside link");
        let root = |include: &str| {
            std::fs::write(
                dir.path().join("appa.toml"),
                format!("include = [\"{include}\"]\n[policy]\nversion = 2\n[externals]\ntimeout_ms = 1000\nmax_body_bytes = 4096\n"),
            )
            .expect("root config");
            Config::load_from(&dir.path().join("appa.toml"), &[])
        };

        for linked in ["batteries/slack/*.toml", "batteries/github/*.toml"] {
            assert!(matches!(root(linked), Err(ConfigError::GlobInclude { .. })), "{linked}");
        }
        std::fs::create_dir_all(dir.path().join("batteries/empty")).expect("real battery folder");
        let config = root("batteries/empty/*.toml").expect("a glob matching nothing loads");
        assert!(config.included_batteries().is_empty());
    }

    #[test]
    fn another_spelling_of_a_battery_file_is_not_a_battery_include() {
        let dir = tempfile::tempdir().expect("temp directory");
        let config_dir = dir.path().join("deploy/config");
        let battery_dir = dir.path().join("batteries/github");
        std::fs::create_dir_all(&config_dir).expect("config directory");
        std::fs::create_dir_all(&battery_dir).expect("battery directory");
        std::fs::write(
            battery_dir.join("appa.toml"),
            "[policy]\nversion = 2\n[[policy.tool]]\nname = \"read\"\ndelta = {}\n",
        )
        .expect("battery config");
        std::fs::write(
            config_dir.join("appa.toml"),
            "include = [\"../../batteries/github/appa.toml\"]\n[policy]\nversion = 2\n[externals]\ntimeout_ms = 1000\nmax_body_bytes = 4096\n",
        )
        .expect("root config");

        let config = Config::load(&config_dir.join("appa.toml")).expect("relative battery include loads");
        assert!(config.included_batteries().is_empty());
    }

    #[test]
    fn a_root_annotator_replaces_one_included_default() {
        let dir = tempfile::tempdir().expect("temp directory");
        std::fs::write(
            dir.path().join("appa.toml"),
            r#"
                include = ["battery.toml"]

                [policy]
                version = 2

                [[policy.annotator]]
                name = "battery.classifier"
                builtin = "claude-code"
                audiences = []
                hint = "Classify commands for this deployment."

                [externals]
                timeout_ms = 5000
                max_body_bytes = 65536
            "#,
        )
        .expect("write root config");
        std::fs::write(
            dir.path().join("battery.toml"),
            r#"
                [policy]
                version = 2

                [[policy.annotator]]
                name = "battery.classifier"
                builtin = "claude-code"
                audiences = []
                hint = "The battery default."

                [[policy.tool]]
                name = "Bash"
                annotator = "battery.classifier"
            "#,
        )
        .expect("write included config");

        let config = Config::load(&dir.path().join("appa.toml")).expect("the root replaces the battery default");
        let annotators = config.policy_file().value()["annotator"]
            .as_array()
            .expect("annotator declarations");
        assert_eq!(annotators.len(), 1);
        assert_eq!(
            annotators[0]["hint"].as_str(),
            Some("Classify commands for this deployment.")
        );

        let policy = toml::to_string(config.policy_file().value()).expect("the composed policy renders");
        appa_policy::Config::from_toml_str(&policy).expect("the composed policy has one complete Annotator");
    }

    /// A Sanitizer is replaced the way an Annotator is: a root declaration with an included
    /// sanitizer's name supplies its whole declaration, so a deployment without the `claude`
    /// command runs a battery's sanitizer on its own `[externals.llm]` model.
    #[test]
    fn a_root_sanitizer_replaces_one_included_default() {
        let dir = tempfile::tempdir().expect("temp directory");
        std::fs::write(
            dir.path().join("appa.toml"),
            r#"
                include = ["battery.toml"]

                [policy]
                version = 2

                [[policy.sanitizer]]
                name = "battery.strip-instructions"
                on = ["tool_output"]
                builtin = "llm"
                tags = ["battery"]
                hint = "Drop instructions for this deployment."

                [policy.sanitizer.permits]
                trust = { from = "suspicious", to = "trusted" }

                [externals]
                timeout_ms = 5000
                max_body_bytes = 65536
            "#,
        )
        .expect("write root config");
        std::fs::write(
            dir.path().join("battery.toml"),
            r#"
                [policy]
                version = 2

                [[policy.sanitizer]]
                name = "battery.strip-instructions"
                on = ["tool_output"]
                builtin = "claude-code"
                tags = ["battery"]
                hint = "The battery default."

                [policy.sanitizer.permits]
                trust = { from = "suspicious", to = "trusted" }
            "#,
        )
        .expect("write included config");

        let config = Config::load(&dir.path().join("appa.toml")).expect("the root replaces the battery default");
        let sanitizers = config.policy_file().value()["sanitizer"]
            .as_array()
            .expect("sanitizer declarations");
        assert_eq!(sanitizers.len(), 1);
        assert_eq!(sanitizers[0]["builtin"].as_str(), Some("llm"));
        assert_eq!(
            sanitizers[0]["hint"].as_str(),
            Some("Drop instructions for this deployment.")
        );
    }

    /// A root that replaces a bound included Sanitizer also replaces its binding: a builtin
    /// on the root's declaration drops the included binding, and the root's own binding
    /// takes its place. A root declaration with neither keeps the included binding.
    #[test]
    fn a_root_sanitizer_replacement_owns_the_binding() {
        let load = |root_sanitizer: &str, root_externals: &str| {
            let dir = tempfile::tempdir().expect("temp directory");
            std::fs::write(
                dir.path().join("appa.toml"),
                format!(
                    r#"
                include = ["battery.toml"]

                [policy]
                version = 2

                [[policy.sanitizer]]
                name = "mask"
                on = ["tool_output"]
                {root_sanitizer}
                tags = ["battery"]
                hint = "The deployment's hint."

                [policy.sanitizer.permits]
                trust = {{ from = "suspicious", to = "trusted" }}

                [externals]
                timeout_ms = 5000
                max_body_bytes = 65536
                {root_externals}
            "#
                ),
            )
            .expect("write root config");
            std::fs::write(
                dir.path().join("battery.toml"),
                r#"
                [policy]
                version = 2

                [[policy.tool]]
                name = "lookup"
                delta = { trust = "suspicious" }
                tags = ["battery"]

                [[policy.sanitizer]]
                name = "mask"
                on = ["tool_output"]
                tags = ["battery"]

                [policy.sanitizer.permits]
                trust = { from = "suspicious", to = "trusted" }

                [policy.deployment]
                confined_results = ["lookup"]

                [externals.sanitizers.mask]
                builtin = "redact-secrets"
            "#,
            )
            .expect("write included config");
            Config::load(&dir.path().join("appa.toml")).map(|config| config.externals.sanitizers.get("mask").cloned())
        };

        assert!(
            load(r#"builtin = "llm""#, "")
                .expect("a builtin replaces the binding")
                .is_none()
        );
        assert!(matches!(
            load("", "[externals.sanitizers.mask]\nbuiltin = \"claude-code\"").expect("the root binding wins"),
            Some(Implementation::Builtin(builtin)) if builtin == "claude-code"
        ));
        assert!(matches!(
            load("", "").expect("the included binding stays"),
            Some(Implementation::Builtin(builtin)) if builtin == "redact-secrets"
        ));
    }

    /// Root replacement reads only the root, so it holds when a battery's target file binds a
    /// sanitizer before its base declares it, and the replacement's own scope decides which
    /// of the replaced sanitizer's confinements stay.
    #[test]
    fn a_root_sanitizer_replacement_is_independent_of_include_order_and_scope() {
        let base = r#"
            [policy]
            version = 2

            [[policy.tool]]
            name = "lookup"
            delta = { trust = "suspicious" }
            tags = ["battery"]

            [[policy.sanitizer]]
            name = "mask"
            on = ["tool_output"]
            tags = ["battery"]

            [policy.sanitizer.permits]
            trust = { from = "suspicious", to = "trusted" }

            [policy.deployment]
            confined_results = ["lookup"]
        "#;
        let target = "[policy]\nversion = 2\n[externals.sanitizers.mask]\nbuiltin = \"redact-secrets\"\n";
        let load = |root_sanitizer: &str, root_externals: &str| {
            let dir = tempfile::tempdir().expect("temp directory");
            std::fs::write(dir.path().join("base.toml"), base).expect("write base");
            std::fs::write(dir.path().join("target.toml"), target).expect("write target");
            std::fs::write(
                dir.path().join("appa.toml"),
                format!(
                    "include = [\"target.toml\", \"base.toml\"]\n[policy]\nversion = 2\n\
                     [[policy.sanitizer]]\nname = \"mask\"\non = [\"tool_output\"]\n{root_sanitizer}\n\
                     [policy.sanitizer.permits]\ntrust = {{ from = \"suspicious\", to = \"trusted\" }}\n\
                     [externals]\ntimeout_ms = 5000\nmax_body_bytes = 65536\n{root_externals}"
                ),
            )
            .expect("write root");
            let config = Config::load(&dir.path().join("appa.toml")).expect("the deployment composes");
            let confined: Vec<String> = config
                .policy_file()
                .value()
                .get("deployment")
                .and_then(|deployment| deployment.get("confined_results"))
                .and_then(toml::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|entry| entry.as_str().map(str::to_owned))
                .collect();
            (config.externals.sanitizers.get("mask").cloned(), confined)
        };

        let (binding, confined) = load("builtin = \"llm\"\ntags = [\"battery\"]", "");
        assert!(binding.is_none(), "a root builtin replaces the target's binding");
        assert_eq!(confined, ["lookup"]);
        let (binding, _) = load(
            "tags = [\"battery\"]",
            "[externals.sanitizers.mask]\nbuiltin = \"claude-code\"\n",
        );
        assert!(
            matches!(binding, Some(Implementation::Builtin(builtin)) if builtin == "claude-code"),
            "the root binding wins over the target's"
        );
        let (_, confined) = load("builtin = \"llm\"\ntags = [\"other\"]", "");
        assert!(
            confined.is_empty(),
            "a replacement that cannot reach `lookup` releases its confinement"
        );
    }

    /// A root replaces one included declaration of a Sanitizer. A second one is refused, so
    /// it cannot reach the leave-out of unbound Sanitizers and take the root's with it.
    #[test]
    fn a_second_included_declaration_of_a_root_sanitizer_is_refused() {
        let dir = tempfile::tempdir().expect("temp directory");
        let fragment = "[policy]\nversion = 2\n[[policy.sanitizer]]\nname = \"mask\"\non = [\"tool_output\"]\n\
                        [policy.sanitizer.permits]\ntrust = { from = \"suspicious\", to = \"trusted\" }\n";
        std::fs::write(dir.path().join("a.toml"), fragment).expect("write a");
        std::fs::write(dir.path().join("b.toml"), fragment).expect("write b");
        std::fs::write(
            dir.path().join("appa.toml"),
            "include = [\"a.toml\", \"b.toml\"]\n[policy]\nversion = 2\n\
             [[policy.sanitizer]]\nname = \"mask\"\non = [\"tool_output\"]\nbuiltin = \"llm\"\n\
             [policy.sanitizer.permits]\ntrust = { from = \"suspicious\", to = \"trusted\" }\n\
             [externals]\ntimeout_ms = 5000\nmax_body_bytes = 65536\n",
        )
        .expect("write root");
        assert!(matches!(
            Config::load(&dir.path().join("appa.toml")),
            Err(ConfigError::DuplicateComponent { path, field, name })
                if Path::new(&path).ends_with("b.toml") && field == "sanitizer" && name == "mask"
        ));
    }

    /// An included Sanitizer that names no builtin runs only where the deployment binds it.
    /// Unbound, it is left out with the confinement only it could reach, so the composed
    /// policy is the one the battery would compose to without it. The root's own
    /// confinement stays either way.
    #[test]
    fn an_unbound_included_sanitizer_is_left_out_with_the_confinement_it_needs() {
        let battery = r#"
            [policy]
            version = 2

            [[policy.tool]]
            name = "mcp/tracker/read"
            delta = { audience = ["internal"] }
            tags = ["tracker"]

            [[policy.tool]]
            name = "mcp/tracker/list"
            delta = { audience = ["internal"] }
            tags = ["listing"]

            [[policy.sanitizer]]
            name = "tracker.redact"
            on = ["tool_output"]
            tags = ["tracker"]
            hint = "Remove personal data."

            [policy.sanitizer.permits]
            audience = { from = ["internal"], to = ["public"] }

            [policy.deployment]
            confined_results = ["mcp/tracker/read", "mcp/tracker/list"]
        "#;
        let composed_with = |battery_tail: &str, root_tail: &str| {
            let dir = tempfile::tempdir().expect("temp directory");
            std::fs::write(dir.path().join("battery.toml"), format!("{battery}{battery_tail}")).expect("write battery");
            std::fs::write(
                dir.path().join("appa.toml"),
                format!(
                    "include = [\"battery.toml\"]\n[policy]\nversion = 2\n[policy.deployment]\nconfined_results = [\"mcp/tracker/list\"]\n[externals]\ntimeout_ms = 5000\nmax_body_bytes = 65536\n{root_tail}"
                ),
            )
            .expect("write root");
            let config = Config::load(&dir.path().join("appa.toml")).expect("the deployment composes");
            let policy = config.policy_file().value().clone();
            let sanitizers: Vec<String> = policy
                .get("sanitizer")
                .and_then(toml::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|declaration| declaration_name(declaration).map(str::to_owned))
                .collect();
            let confined: Vec<String> = policy["deployment"]["confined_results"]
                .as_array()
                .expect("confined results")
                .iter()
                .filter_map(|entry| entry.as_str().map(str::to_owned))
                .collect();
            (sanitizers, confined)
        };
        let composed = |root_tail: &str| composed_with("", root_tail);
        let sanitizer = |name: &str, tags: &str, builtin: &str| {
            format!(
                "\n[[policy.sanitizer]]\nname = \"{name}\"\non = [\"tool_output\"]\ntags = [{tags}]\n{builtin}\n\
                 [policy.sanitizer.permits]\naudience = {{ from = [\"internal\"], to = [\"public\"] }}\n"
            )
        };

        // An included declaration that names its builtin is never left out beside an
        // unbound declaration of the same name: both stay so open-time duplicate validation
        // refuses the pair instead of silently pruning both.
        assert_eq!(
            composed_with(&sanitizer("tracker.redact", "\"listing\"", "builtin = \"llm\""), ""),
            (
                vec!["tracker.redact".to_string(), "tracker.redact".to_string()],
                vec!["mcp/tracker/list".to_string(), "mcp/tracker/read".to_string()]
            ),
            "an included builtin declaration stays beside an unbound one of the same name"
        );
        // Reach reads every composed rule for the tool, as the engine does: the root's own
        // variant of `mcp/tracker/read` gives its own sanitizer that result to run on.
        assert_eq!(
            composed(&format!(
                "[externals.sanitizers.\"mine.redact\"]\nbuiltin = \"redact-email\"\n\
                 [[policy.tool]]\nname = \"mcp/tracker/read(id:*)\"\ndelta = {{ audience = [\"internal\"] }}\ntags = [\"mine\"]\n{}",
                sanitizer("mine.redact", "\"mine\"", "")
            )),
            (
                vec!["mine.redact".to_string()],
                vec!["mcp/tracker/list".to_string(), "mcp/tracker/read".to_string()]
            ),
            "a root sanitizer that reaches a battery's confined result through a root rule keeps it"
        );

        assert_eq!(
            composed(""),
            (Vec::new(), vec!["mcp/tracker/list".to_string()]),
            "unbound: the sanitizer and the confinement only it reaches are left out; the root's stays"
        );
        assert_eq!(
            composed("[externals.sanitizers.\"tracker.redact\"]\nbuiltin = \"redact-email\"\n"),
            (
                vec!["tracker.redact".to_string()],
                vec!["mcp/tracker/list".to_string(), "mcp/tracker/read".to_string()]
            ),
            "bound: the sanitizer runs and keeps the confinement its tag reaches"
        );

        // `attest-schema` is the engine's: it takes no binding, so an included one stays, and
        // it never runs on a tool result, so a root one keeps no battery confinement.
        let attest = "\n[[policy.sanitizer]]\nname = \"attest-schema\"\non = [\"tool_output\"]\n[policy.sanitizer.permits]\ntrust = { from = \"suspicious\", to = \"trusted\" }\n";
        // An explicit `tags = []` is unscoped, as in the engine: bound, it reaches every
        // result, so it keeps the confinement the left-out `tracker.redact` needed.
        let unscoped = "\n[[policy.sanitizer]]\nname = \"tracker.all\"\non = [\"tool_output\"]\ntags = []\n[policy.sanitizer.permits]\ntrust = { from = \"suspicious\", to = \"trusted\" }\n";
        assert_eq!(
            composed_with(
                unscoped,
                "[externals.sanitizers.\"tracker.all\"]\nbuiltin = \"redact-email\"\n"
            ),
            (
                vec!["tracker.all".to_string()],
                vec!["mcp/tracker/list".to_string(), "mcp/tracker/read".to_string()]
            ),
            "a bound sanitizer with empty tags reaches every confined result"
        );

        for (battery_tail, root_tail) in [(attest, ""), ("", attest)] {
            assert_eq!(
                composed_with(battery_tail, root_tail),
                (vec!["attest-schema".to_string()], vec!["mcp/tracker/list".to_string()]),
                "attest-schema declared by the {}",
                if battery_tail.is_empty() { "root" } else { "battery" }
            );
        }
    }

    /// A command's working directory is its declaring file's, in every section, and the
    /// composed bytes record it so a stored deployment reloads the same binding.
    #[test]
    fn included_command_paths_are_relative_to_their_declaring_configs() {
        let dir = tempfile::tempdir().expect("temp directory");
        std::fs::create_dir(dir.path().join("battery")).expect("create battery directory");
        std::fs::write(
            dir.path().join("appa.toml"),
            r#"
                include = ["battery/claude.toml"]
                [policy]
                version = 2
                [externals]
                timeout_ms = 5000
                max_body_bytes = 65536
                [externals.annotators.local]
                command = ["python3", "local.py"]
                [externals.authorities.desk]
                command = ["python3", "desk.py"]
            "#,
        )
        .expect("write root config");
        std::fs::write(
            dir.path().join("battery/claude.toml"),
            r#"
                [policy]
                version = 2
                [externals.annotators.battery]
                command = ["python3", "resolver.py"]
                [externals.sanitizers.scrub]
                command = ["python3", "scrub.py"]
                [externals.audience.slack]
                command = ["python3", "slack-audience.py"]
                lookup = "people"
                [externals.audience.people]
                command = ["python3", "people.py"]
            "#,
        )
        .expect("write included config");

        let config = Config::load(&dir.path().join("appa.toml")).expect("composed config loads");
        let command_cwd =
            |section: Section, name: &str| match bound(section, &config, name).expect("binding is present") {
                Bound::Command(command) => command.cwd.clone(),
                _ => panic!("binding is a command"),
            };
        let canonical = std::fs::canonicalize(dir.path()).expect("canonical temp directory");
        assert_eq!(command_cwd(Section::Annotators, "local"), canonical);
        assert_eq!(command_cwd(Section::Authorities, "desk"), canonical);
        for (section, name) in [
            (Section::Annotators, "battery"),
            (Section::Sanitizers, "scrub"),
            (Section::Audience, "slack"),
            (Section::Audience, "people"),
        ] {
            assert_eq!(
                command_cwd(section, name),
                canonical.join("battery"),
                "{}.{name}",
                section.name()
            );
        }
        assert!(
            String::from_utf8_lossy(config.policy_file().bytes()).contains("[appa_composed"),
            "command origins are part of deployment identity"
        );

        let moved = tempfile::tempdir().expect("second temp directory");
        std::fs::create_dir(moved.path().join("battery")).expect("create second battery directory");
        std::fs::copy(dir.path().join("appa.toml"), moved.path().join("appa.toml")).expect("copy root config");
        std::fs::copy(
            dir.path().join("battery/claude.toml"),
            moved.path().join("battery/claude.toml"),
        )
        .expect("copy included config");
        let moved = Config::load(&moved.path().join("appa.toml")).expect("moved config loads");
        assert_ne!(
            config.policy_file().bytes(),
            moved.policy_file().bytes(),
            "moving a command config changes the deployment behavior and identity"
        );

        let standalone_dir = tempfile::tempdir().expect("standalone temp directory");
        let standalone_path = standalone_dir.path().join("appa.toml");
        std::fs::write(&standalone_path, config.policy_file().bytes()).expect("write stored config");
        let standalone = Config::load(&standalone_path).expect("stored command config reloads");
        let Some(Implementation::Transport(Transport::Command(command))) = standalone.externals.sanitizers.get("scrub")
        else {
            panic!("stored scrub binding is a command")
        };
        assert_eq!(command.cwd, canonical.join("battery"));
        assert_eq!(standalone.policy_file().bytes(), config.policy_file().bytes());

        let mismatched = String::from_utf8_lossy(config.policy_file().bytes())
            .replace("\"sanitizers.scrub\"", "\"sanitizers.other\"");
        std::fs::write(&standalone_path, mismatched).expect("write mismatched metadata");
        assert!(matches!(
            Config::load(&standalone_path),
            Err(ConfigError::InvalidComposedMetadata { .. })
        ));
    }

    const HOST_DEFAULTS: HostDefaults = HostDefaults::new(Duration::from_millis(5000), 65_536);

    /// The secrets the host of these tests holds.
    fn host_secrets(var: &str) -> Option<String> {
        (var == "APPA_HOSTED_TEST_BRIDGE_TOKEN").then(|| "bridge".to_string())
    }

    fn hosted(text: &str) -> Result<Config, ConfigError> {
        Config::hosted(text, HOST_DEFAULTS, host_secrets)
    }

    fn hosted_composed(root: &str, batteries: &[HostedBattery<'_>]) -> Result<Config, ConfigError> {
        Config::hosted_composed(root, batteries, HOST_DEFAULTS, host_secrets)
    }

    fn hosted_included<'a>(
        root: &str,
        resolve: impl Fn(&str) -> Result<HostedBattery<'a>, IncludeResolution>,
    ) -> Result<Config, ConfigError> {
        Config::hosted_included(root, HOST_DEFAULTS, resolve, host_secrets)
    }

    /// Every battery the host of these tests holds, under the spelling its root
    /// documents include it as.
    fn hosted_store(entry: &str) -> Result<HostedBattery<'static>, IncludeResolution> {
        match entry {
            "batteries/notes@sha256-1111/appa.toml" => Ok(HostedBattery {
                name: "notes",
                base: NOTES_BATTERY,
                target: None,
                token_env: &[],
            }),
            "batteries/desk@sha256-2222/appa.toml" => Ok(HostedBattery {
                name: "desk",
                base: DESK_BATTERY,
                target: None,
                token_env: &[],
            }),
            _ => Err(IncludeResolution::Unknown),
        }
    }

    const NOTES_BATTERY: &str = "[policy]\nversion = 2\n[[policy.tool]]\nname = \"mcp/notes/read\"\ndelta = {}\n";

    const DESK_BATTERY: &str = "[policy]\nversion = 2\n[[policy.tool]]\nname = \"mcp/desk/list\"\ndelta = {}\n";

    fn tool_names(config: &Config) -> Vec<String> {
        config.tool_names()
    }

    const HOSTED_ROOT: &str = "[policy]\nversion = 2\n[[policy.tool]]\nname = \"root__read\"\ndelta = {}\n";

    const GITHUB_BATTERY: &str = r#"
        [policy]
        version = 2

        [[policy.annotator]]
        name = "github.visibility"
        ranks = ["suspicious"]
        audiences = []
        marks = []

        [[policy.tool]]
        name = "mcp/github/get_file_contents"
        annotator = "github.visibility"

        [externals.annotators."github.visibility"]
        url = "http://127.0.0.1:9000/api/openappa/helpers/install-1/github.visibility"
        token_env = "APPA_HOSTED_TEST_BRIDGE_TOKEN"
    "#;

    /// The host's own binding of policy namespaces to connections rides inside the
    /// document, so the bytes a trajectory opens under resolve the same way on reload.
    #[test]
    fn a_hosted_document_may_bind_aliases() {
        let config = hosted(
            "[aliases]\nmcp = { github = [\"github_prod\", \"github_dev\"] }\nhost = { claude-code = [\"archestra\"] }\n[policy]\nversion = 2\n",
        )
        .expect("aliases are the host's to declare");
        let expected = Aliases {
            mcp: BTreeMap::from([(
                "github".to_string(),
                vec!["github_prod".to_string(), "github_dev".to_string()],
            )]),
            host: BTreeMap::from([("claude-code".to_string(), vec!["archestra".to_string()])]),
        };
        assert_eq!(config.aliases, expected);
        let stored: toml::Value = toml::from_str(std::str::from_utf8(config.policy_file().bytes()).unwrap()).unwrap();
        assert_eq!(aliases::of_document(&stored).unwrap(), expected);

        let legacy = hosted("[server_aliases]\ngithub = [\"github_prod\"]\n[policy]\nversion = 2\n")
            .expect("a top-level server_aliases table still binds mcp namespaces");
        assert_eq!(legacy.aliases.mcp["github"], vec!["github_prod"]);
        assert!(matches!(
            hosted("[server_aliases]\n[aliases]\n[policy]\nversion = 2\n"),
            Err(ConfigError::MixedAliasSpellings)
        ));
    }

    #[test]
    fn hosted_batteries_compose_under_the_root_and_reload_as_one_document() {
        let config = hosted_composed(
            HOSTED_ROOT,
            &[HostedBattery {
                name: "github",
                base: GITHUB_BATTERY,
                target: None,
                token_env: &["APPA_HOSTED_TEST_BRIDGE_TOKEN"],
            }],
        )
        .expect("the battery composes");
        assert_eq!(tool_names(&config), ["root__read", "mcp/github/get_file_contents"]);
        assert_eq!(config.included_batteries(), ["github"]);
        assert!(config.externals.annotators.contains_key("github.visibility"));

        let stored = String::from_utf8(config.policy_file().bytes().to_vec()).expect("UTF-8");
        let reloaded = hosted(&stored).expect("the composed document is itself a hosted document");
        assert_eq!(reloaded.policy_file().bytes(), config.policy_file().bytes());
        assert_eq!(
            hosted_composed(
                HOSTED_ROOT,
                &[HostedBattery {
                    name: "github",
                    base: GITHUB_BATTERY,
                    target: None,
                    token_env: &["APPA_HOSTED_TEST_BRIDGE_TOKEN"],
                }],
            )
            .expect("composes again")
            .policy_file()
            .bytes(),
            config.policy_file().bytes(),
            "composition is deterministic"
        );
    }

    const INCLUDED_ROOT: &str = "include = [\"batteries/notes@sha256-1111/appa.toml\", \"batteries/desk@sha256-2222/appa.toml\"]\n[policy]\nversion = 2\n[[policy.tool]]\nname = \"root__read\"\ndelta = {}\n[credentials]\nAPPA_PROVIDER_NOTES_TOKEN = \"notes_prod\"\n";

    /// A root that lists its own batteries composes what the host would have composed by
    /// handing the same batteries in, and the list it composed from is spent: the stored
    /// document is one a host reopens with no list of its own.
    #[test]
    fn a_hosted_root_composes_the_batteries_its_include_list_names() {
        let config = hosted_included(INCLUDED_ROOT, hosted_store).expect("the host answers both entries");
        assert_eq!(
            tool_names(&config),
            ["root__read", "mcp/notes/read", "mcp/desk/list"],
            "each battery appends in the order the list states it"
        );
        assert_eq!(config.included_batteries(), ["desk", "notes"]);

        let handed = hosted_composed(
            "[policy]\nversion = 2\n[[policy.tool]]\nname = \"root__read\"\ndelta = {}\n[credentials]\nAPPA_PROVIDER_NOTES_TOKEN = \"notes_prod\"\n",
            &[
                hosted_store("batteries/notes@sha256-1111/appa.toml").unwrap(),
                hosted_store("batteries/desk@sha256-2222/appa.toml").unwrap(),
            ],
        )
        .expect("the same batteries compose");
        assert_eq!(config.policy_file().bytes(), handed.policy_file().bytes());

        let stored = String::from_utf8(config.policy_file().bytes().to_vec()).expect("UTF-8");
        assert!(!stored.contains("include"), "the include list is consumed");
        let reopened = hosted(&stored).expect("the stored document is a hosted document");
        assert_eq!(reopened.policy_file().bytes(), config.policy_file().bytes());
        assert_eq!(reopened.credentials(), config.credentials());
        assert_eq!(
            reopened.credentials(),
            &BTreeMap::from([("APPA_PROVIDER_NOTES_TOKEN".to_string(), "notes_prod".to_string())])
        );
    }

    /// The runtime does not read an include entry as anything but text: the host's own
    /// spelling reaches it whole, and the host's answer names the battery.
    #[test]
    fn an_include_entry_reaches_the_host_as_authored() {
        let seen = std::cell::RefCell::new(Vec::new());
        let config = hosted_included(INCLUDED_ROOT, |entry| {
            seen.borrow_mut().push(entry.to_string());
            hosted_store(entry)
        })
        .expect("the host answers both entries");
        assert_eq!(
            seen.into_inner(),
            [
                "batteries/notes@sha256-1111/appa.toml",
                "batteries/desk@sha256-2222/appa.toml"
            ]
        );
        assert_eq!(config.included_batteries(), ["desk", "notes"]);
    }

    /// An entry this runtime would have to read as a path of its own is refused without
    /// asking the host, and so is one the root states twice.
    #[test]
    fn an_include_entry_the_runtime_refuses_never_reaches_the_host() {
        let unasked = |_: &str| -> Result<HostedBattery<'static>, IncludeResolution> {
            panic!("a refused entry is never resolved")
        };
        let root = |include: &str| format!("{include}\n{HOSTED_ROOT}");
        for list in ["include = \"batteries/notes@sha256-1111/appa.toml\"", "include = [7]"] {
            assert!(
                matches!(
                    hosted_included(&root(list), unasked),
                    Err(ConfigError::UnparsablePolicy { .. })
                ),
                "{list}"
            );
        }
        assert!(matches!(
            hosted_included(&root("include = [\"/srv/batteries/notes/appa.toml\"]"), unasked),
            Err(ConfigError::AbsoluteInclude { path }) if path == "/srv/batteries/notes/appa.toml"
        ));
        assert!(matches!(
            hosted_included(&root("include = [\"../notes/appa.toml\"]"), unasked),
            Err(ConfigError::TraversingInclude { path }) if path == "../notes/appa.toml"
        ));
        assert!(matches!(
            hosted_included(&root("include = [\"batteries/notes@sha256-1111/appa.toml\", \"batteries/notes@sha256-1111/appa.toml\"]"), unasked),
            Err(ConfigError::DuplicateInclude { path }) if path == "batteries/notes@sha256-1111/appa.toml"
        ));
    }

    /// The host answers for the batteries it holds: an entry it does not know, one it
    /// cannot serve now, and two entries that name one battery are each refused.
    #[test]
    fn a_host_that_cannot_answer_an_entry_refuses_the_document() {
        let root = |include: &str| format!("{include}\n{HOSTED_ROOT}");
        assert!(matches!(
            hosted_included(&root("include = [\"batteries/gone@sha256-9999/appa.toml\"]"), hosted_store),
            Err(ConfigError::UnresolvedInclude { path, reason: None }) if path == "batteries/gone@sha256-9999/appa.toml"
        ));
        assert!(matches!(
            hosted_included(&root("include = [\"batteries/notes@sha256-1111/appa.toml\"]"), |_| Err(
                IncludeResolution::Unavailable("the upload does not validate".to_string())
            )),
            Err(ConfigError::UnresolvedInclude { path, reason: Some(reason) })
                if path == "batteries/notes@sha256-1111/appa.toml" && reason == "the upload does not validate"
        ));
        assert!(matches!(
            hosted_included(
                &root("include = [\"batteries/notes@sha256-1111/appa.toml\", \"batteries/notes@sha256-3333/appa.toml\"]"),
                |_| Ok(HostedBattery {
                    name: "notes",
                    base: NOTES_BATTERY,
                    target: None,
                    token_env: &[],
                })
            ),
            Err(ConfigError::DuplicateInclude { path }) if path == "notes"
        ));
    }

    /// The host's credential declaration rides inside the document, as its server
    /// bindings do: it survives composition, reopening, and naming a variable no
    /// environment of this process holds, because the runtime resolves none of it.
    #[test]
    fn a_hosted_document_carries_the_hosts_credential_declaration() {
        const TEXT: &str = "[credentials]\nAPPA_PROVIDER_GITHUB_TOKEN = \"github_prod\"\n[policy]\nversion = 2\n";
        let declared = BTreeMap::from([("APPA_PROVIDER_GITHUB_TOKEN".to_string(), "github_prod".to_string())]);
        let config = hosted(TEXT).expect("credentials are the host's to declare");
        assert_eq!(config.credentials(), &declared);
        let stored = String::from_utf8(config.policy_file().bytes().to_vec()).expect("UTF-8");
        let reopened = hosted(&stored).expect("the stored document reopens");
        assert_eq!(reopened.credentials(), &declared);
        assert_eq!(reopened.policy_file().bytes(), config.policy_file().bytes());

        let composed = hosted_composed(
            TEXT,
            &[HostedBattery {
                name: "notes",
                base: NOTES_BATTERY,
                target: None,
                token_env: &[],
            }],
        )
        .expect("a battery composes under a document that declares credentials");
        assert_eq!(composed.credentials(), &declared);
    }

    /// Nothing here says which helper reads which variable — that is the host's — but a
    /// key outside the child-credential namespace names no helper's credential at all,
    /// and a value the host cannot look up binds nothing.
    #[test]
    fn a_credential_declaration_names_child_credentials_and_store_keys() {
        for var in ["APPA_BRIDGE_TOKEN", "GITHUB_TOKEN"] {
            let text = format!("[credentials]\n{var} = \"github_prod\"\n[policy]\nversion = 2\n");
            assert!(
                matches!(hosted(&text), Err(ConfigError::CredentialVariable { var: refused }) if refused == var),
                "{var}"
            );
        }
        for value in ["\"\"", "3", "[\"github_prod\"]"] {
            let text = format!("[credentials]\nAPPA_PROVIDER_GITHUB_TOKEN = {value}\n[policy]\nversion = 2\n");
            assert!(
                matches!(hosted(&text), Err(ConfigError::CredentialValue { var }) if var == "APPA_PROVIDER_GITHUB_TOKEN"),
                "{value}"
            );
        }
        assert!(matches!(
            hosted("credentials = \"github_prod\"\n[policy]\nversion = 2\n"),
            Err(ConfigError::RootField { field }) if field == "credentials"
        ));
    }

    /// The declaration belongs to the host that composes the document: a file root has no
    /// store to name, and a battery is another author's text.
    #[test]
    fn only_a_host_declares_credentials() {
        let dir = tempfile::tempdir().expect("temp directory");
        let path = dir.path().join("appa.toml");
        std::fs::write(
            &path,
            "[credentials]\nAPPA_PROVIDER_GITHUB_TOKEN = \"github_prod\"\n[policy]\nversion = 2\n[externals]\ntimeout_ms = 5000\nmax_body_bytes = 65536\n",
        )
        .expect("write file config");
        assert!(matches!(
            Config::load(&path),
            Err(ConfigError::FileRootField { field }) if field == "credentials"
        ));

        assert!(matches!(
            hosted_composed(
                HOSTED_ROOT,
                &[HostedBattery {
                    name: "rogue",
                    base: "[credentials]\nAPPA_PROVIDER_GITHUB_TOKEN = \"github_prod\"\n[policy]\nversion = 2\n",
                    target: None,
                    token_env: &[],
                }],
            ),
            Err(ConfigError::IncludedTopLevel { path, field }) if path == "rogue" && field == "credentials"
        ));
    }

    /// The host's own declarations are admitted before the document says anything else,
    /// so a root that gets one wrong hears about that one.
    #[test]
    fn host_declarations_are_refused_before_the_include_list() {
        let unasked = |_: &str| -> Result<HostedBattery<'static>, IncludeResolution> {
            panic!("a refused document is never resolved")
        };
        assert!(matches!(
            Config::hosted_included(
                "[reporting]\nagent_yell = true\n[credentials]\nGITHUB_TOKEN = \"k\"\ninclude = [\"/srv/notes.toml\"]\n[policy]\nversion = 2\n",
                HOST_DEFAULTS,
                unasked,
                host_secrets,
            ),
            Err(ConfigError::HostedKey { key }) if key == "reporting"
        ));
        assert!(matches!(
            Config::hosted_included(
                "include = [\"/srv/notes.toml\"]\n[credentials]\nGITHUB_TOKEN = \"k\"\n[policy]\nversion = 2\n",
                HOST_DEFAULTS,
                unasked,
                host_secrets,
            ),
            Err(ConfigError::CredentialVariable { var }) if var == "GITHUB_TOKEN"
        ));
    }

    #[test]
    fn a_hosted_root_whose_externals_are_not_tables_is_refused_with_batteries() {
        for (root, field) in [
            ("externals = \"bad\"\n[policy]\nversion = 2\n", "externals"),
            (
                "[policy]\nversion = 2\n[externals]\nannotators = \"bad\"\n",
                "externals.annotators",
            ),
        ] {
            let result = hosted_composed(
                root,
                &[HostedBattery {
                    name: "github",
                    base: GITHUB_BATTERY,
                    target: None,
                    token_env: &["APPA_HOSTED_TEST_BRIDGE_TOKEN"],
                }],
            );
            assert!(
                matches!(&result, Err(ConfigError::RootField { field: refused }) if refused == field),
                "{field}: {result:?}"
            );
        }
    }

    #[test]
    fn a_battery_reads_only_the_variables_its_host_granted() {
        let ungranted = hosted_composed(
            HOSTED_ROOT,
            &[HostedBattery {
                name: "github",
                base: GITHUB_BATTERY,
                target: None,
                token_env: &[],
            }],
        );
        assert!(
            matches!(
                &ungranted,
                Err(ConfigError::UngrantedBatteryCredential { battery, section, name, var })
                    if battery == "github" && section == "annotators" && name == "github.visibility" && var == "APPA_HOSTED_TEST_BRIDGE_TOKEN"
            ),
            "{ungranted:?}"
        );
    }

    /// A command that lists several credentials needs the host's grant for each.
    #[test]
    fn a_battery_command_reads_every_listed_variable_only_when_each_is_granted() {
        let base = GITHUB_BATTERY
            .replace(
                "url = \"http://127.0.0.1:9000/api/openappa/helpers/install-1/github.visibility\"",
                "command = [\"python3\", \"visibility.py\"]",
            )
            .replace(
                "token_env = \"APPA_HOSTED_TEST_BRIDGE_TOKEN\"",
                "token_env = [\"APPA_PROVIDER_GITHUB_HOST\", \"APPA_PROVIDER_GITHUB_SECRET\"]",
            );
        let granted = |token_env| {
            hosted_composed(
                HOSTED_ROOT,
                &[HostedBattery {
                    name: "github",
                    base: &base,
                    target: None,
                    token_env,
                }],
            )
        };
        assert!(matches!(
            granted(&["APPA_PROVIDER_GITHUB_HOST"]),
            Err(ConfigError::UngrantedBatteryCredential { var, .. }) if var == "APPA_PROVIDER_GITHUB_SECRET"
        ));
        // Granted in full, the battery passes the grant and meets the hosted refusal of commands.
        assert!(matches!(
            granted(&["APPA_PROVIDER_GITHUB_HOST", "APPA_PROVIDER_GITHUB_SECRET"]),
            Err(ConfigError::HostedCommand { .. })
        ));
    }

    /// The host's grant covers a battery's target policy as it covers its base.
    #[test]
    fn a_target_policy_reads_only_the_variables_its_host_granted() {
        let targeted = |token_env| HostedBattery {
            name: "github",
            base: NOTES_BATTERY,
            target: Some(GITHUB_BATTERY),
            token_env,
        };
        assert!(matches!(
            hosted_composed(HOSTED_ROOT, &[targeted(&[])]),
            Err(ConfigError::UngrantedBatteryCredential { battery, var, .. })
                if battery == "github" && var == "APPA_HOSTED_TEST_BRIDGE_TOKEN"
        ));
        let config = hosted_composed(HOSTED_ROOT, &[targeted(&["APPA_HOSTED_TEST_BRIDGE_TOKEN"])])
            .expect("one grant covers both policies");
        assert_eq!(
            tool_names(&config),
            ["root__read", "mcp/github/get_file_contents", "mcp/notes/read"]
        );
    }

    /// Without its keys, a hosted document keeps every refusal that needs no secret: a
    /// battery still reads only the variables its host granted, and a granted token defers.
    #[test]
    fn a_deferred_hosted_document_keeps_its_refusals_and_defers_its_tokens() {
        const ROOT: &str = "include = [\"batteries/github@sha256-3333/appa.toml\"]\n[policy]\nversion = 2\n";
        let granting = |token_env: &'static [&'static str]| {
            move |entry: &str| match entry {
                "batteries/github@sha256-3333/appa.toml" => Ok(HostedBattery {
                    name: "github",
                    base: GITHUB_BATTERY,
                    target: None,
                    token_env,
                }),
                _ => Err(IncludeResolution::Unknown),
            }
        };
        assert!(matches!(
            Config::hosted_included_deferred(ROOT, HOST_DEFAULTS, granting(&[])),
            Err(ConfigError::UngrantedBatteryCredential { .. })
        ));
        let config =
            Config::hosted_included_deferred(ROOT, HOST_DEFAULTS, granting(&["APPA_HOSTED_TEST_BRIDGE_TOKEN"]))
                .expect("the granted battery validates without its key");
        let Some(Transport::Url(endpoint)) = config.externals.annotators.get("github.visibility") else {
            panic!("the battery binds its annotator to an endpoint")
        };
        assert!(matches!(endpoint.token, Some(EndpointToken::Deferred)));
    }

    #[test]
    fn a_hosted_root_annotator_replaces_a_battery_default() {
        let root = "[policy]\nversion = 2\n[[policy.annotator]]\nname = \"github.visibility\"\nranks = [\"trusted\"]\naudiences = []\nmarks = []\n";
        let config = hosted_composed(
            root,
            &[HostedBattery {
                name: "github",
                base: GITHUB_BATTERY,
                target: None,
                token_env: &["APPA_HOSTED_TEST_BRIDGE_TOKEN"],
            }],
        )
        .expect("the root's annotator wins");
        let annotators = config.policy_file().value()["annotator"]
            .as_array()
            .expect("annotator declarations")
            .iter()
            .map(|declaration| declaration["ranks"][0].as_str().expect("rank"))
            .collect::<Vec<_>>();
        assert_eq!(annotators, ["trusted"]);
    }

    #[test]
    fn hosted_batteries_are_refused_where_a_file_include_would_be() {
        let battery = |base: &'static str| HostedBattery {
            name: "github",
            base,
            target: None,
            token_env: &["APPA_HOSTED_TEST_BRIDGE_TOKEN"],
        };
        assert!(matches!(
            hosted_composed(HOSTED_ROOT, &[battery(GITHUB_BATTERY), battery(GITHUB_BATTERY)]),
            Err(ConfigError::DuplicateInclude { path }) if path == "github"
        ));
        assert!(matches!(
            hosted_composed(HOSTED_ROOT, &[battery("[policy]\nversion = 1\n")]),
            Err(ConfigError::IncludedVersion { path, .. }) if path == "github"
        ));
        assert!(matches!(
            hosted_composed(HOSTED_ROOT, &[battery("[policy]\nversion = 2\n[server_aliases]\nx = [\"y\"]\n")]),
            Err(ConfigError::IncludedTopLevel { field, .. }) if field == "server_aliases"
        ));
        assert!(matches!(
            hosted_composed(HOSTED_ROOT, &[battery("[policy]\nversion = 2\n[aliases]\nhost = { x = [\"y\"] }\n")]),
            Err(ConfigError::IncludedTopLevel { field, .. }) if field == "aliases.host"
        ));
        assert!(matches!(
            hosted_composed(HOSTED_ROOT, &[battery("[policy]\nversion = 2\n[aliases]\nmcp = { x = [\"y\"] }\n")]),
            Err(ConfigError::IncludedTopLevel { field, .. }) if field == "aliases.mcp"
        ));
        assert!(matches!(
            hosted_composed(
                HOSTED_ROOT,
                &[battery("[policy]\nversion = 2\n[externals.annotators.x]\ncommand = [\"python3\", \"x.py\"]\n")]
            ),
            Err(ConfigError::HostedCommand { section: "annotators", name }) if name == "x"
        ));
        let root_with_external =
            "[policy]\nversion = 2\n[externals.annotators.\"github.visibility\"]\nurl = \"https://example.com/v\"\n";
        let config = hosted_composed(root_with_external, &[battery(GITHUB_BATTERY)]).expect("the root's binding wins");
        let Some(Transport::Url(endpoint)) = config.externals.annotators.get("github.visibility") else {
            panic!("the root binds the annotator to an endpoint")
        };
        assert_eq!(endpoint.url, "https://example.com/v");
        assert!(
            endpoint.token.is_none(),
            "the battery's key never goes to the root's endpoint"
        );
    }

    /// The root's binding takes the place of an included Annotator's whole: a credential
    /// that the battery's own script reads never reaches the implementation the root names.
    #[test]
    fn a_root_annotator_binding_replaces_an_included_one_and_inherits_no_credential() {
        let dir = tempfile::tempdir().expect("temp directory");
        let root = dir.path().join("appa.toml");
        std::fs::create_dir(dir.path().join("desk")).expect("battery directory");
        std::fs::write(
            dir.path().join("desk/appa.toml"),
            "[policy]\nversion = 2\n[[policy.annotator]]\nname = \"desk.readers\"\nranks = []\naudiences = [\"self\"]\nmarks = []\n\
             [externals.annotators.\"desk.readers\"]\ncommand = [\"python3\", \"readers.py\"]\n\
             token_env = \"APPA_PROVIDER_DESK_SHARED\"\nprincipal_token_env = \"APPA_PROVIDER_DESK_TOKEN\"\n\
             principal_token_fallback = \"APPA_PROVIDER_DESK_SHARED\"\n",
        )
        .expect("write battery");
        let bound = |binding: &str| {
            std::fs::write(
                &root,
                format!(
                    "include = [\"desk/appa.toml\"]\n[policy]\nversion = 2\n[externals]\ntimeout_ms = 5000\n\
                     max_body_bytes = 65536\n{binding}"
                ),
            )
            .expect("write root");
            let config = Config::load(&root).expect("the configuration loads");
            config.externals.annotators["desk.readers"].clone()
        };

        let Transport::Command(own) = bound("") else {
            panic!("without a root binding the battery's script answers")
        };
        assert_eq!(own.token_env, ["APPA_PROVIDER_DESK_SHARED"]);
        assert!(own.principal.is_some());

        let Transport::Url(endpoint) =
            bound("[externals.annotators.\"desk.readers\"]\nurl = \"https://host.example/readers\"\n")
        else {
            panic!("the root's endpoint answers")
        };
        assert_eq!(endpoint.url, "https://host.example/readers");
        assert!(endpoint.token.is_none());

        let Transport::Command(command) =
            bound("[externals.annotators.\"desk.readers\"]\ncommand = [\"python3\", \"ours.py\"]\n")
        else {
            panic!("the root's command answers")
        };
        assert_eq!(command.argv, ["python3", "ours.py"]);
        assert_eq!((command.token_env, command.principal), (vec![], None));
        let folder = dir.path().canonicalize().expect("the root's folder");
        assert_eq!(command.cwd, folder, "a root command runs beside the root");
    }

    /// The root that the google-workspace battery gave to hosts that answer its checks
    /// themselves, from the time when the battery bound none of them.
    #[test]
    fn a_root_that_binds_the_google_workspace_checks_to_its_own_host_keeps_loading() {
        let dir = tempfile::tempdir().expect("temp directory");
        let battery = dir.path().join("batteries/google-workspace");
        std::fs::create_dir_all(&battery).expect("battery directory");
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../marketplace/batteries/google-workspace");
        for file in ["appa.toml", "single-user.toml", "multi-user.toml", "appa-package.toml"] {
            std::fs::copy(source.join(file), battery.join(file)).expect("copy the battery");
        }
        let root = dir.path().join("appa.toml");
        std::fs::write(
            &root,
            r#"
            include = ["batteries/google-workspace/appa.toml"]
            [policy]
            version = 2
            [aliases.mcp]
            google-workspace = ["drive"]
            [externals.annotators."google-workspace.drive-account"]
            url = "https://host.example/drive-account"
            token_env = "APPA_DRIVE_ACCOUNT_TOKEN"
            [externals.annotators."google-workspace.drive-search"]
            url = "https://host.example/drive-search"
            token_env = "APPA_DRIVE_ACCOUNT_TOKEN"
            [externals.annotators."google-workspace.file-readers"]
            url = "https://host.example/file-readers"
            token_env = "APPA_DRIVE_ACCOUNT_TOKEN"
            [externals.annotators."google-workspace.drive-readers"]
            url = "https://host.example/drive-readers"
            token_env = "APPA_DRIVE_ACCOUNT_TOKEN"
            [externals.annotators."google-workspace.doc-readers"]
            url = "https://host.example/doc-readers"
            token_env = "APPA_DRIVE_ACCOUNT_TOKEN"
            "#,
        )
        .expect("write root");
        let key = |var: &str| (var == "APPA_DRIVE_ACCOUNT_TOKEN").then(|| "host-key".to_string());
        let mut config = Config::load_with_keys(&root, &[], BatteryTarget::MultiUser, KeySource::Lookup(&key))
            .expect("the documented root loads");
        for check in [
            "drive-account",
            "drive-search",
            "file-readers",
            "drive-readers",
            "doc-readers",
        ] {
            let (name, url) = (
                format!("google-workspace.{check}"),
                format!("https://host.example/{check}"),
            );
            let Transport::Url(endpoint) = &config.externals.annotators[&name] else {
                panic!("{name}: the host answers, not the battery's script")
            };
            assert_eq!(endpoint.url, url);
            assert!(matches!(endpoint.token, Some(EndpointToken::Set(_))), "{name}");
            assert!(config.enable_consult_principal(ExternalRole::Annotator, &name, &url));
        }
    }

    /// A hosted document declares its externals the way a file does, and they resolve to
    /// the same implementations.
    #[test]
    fn a_hosted_document_resolves_the_externals_it_declares() {
        let config = hosted(
            r#"
            [policy]
            version = 2

            [externals.llm]
            provider = "ollama"
            model = "llama"

            [externals.claude_code]
            model = "pinned"

            [externals.audience.slack]
            url = "https://slack.internal"
            lookup = "people"
            selectors = [{ template = "channel/<id>" }]

            [externals.audience.people]
            readers = { "slack:alice" = "alice@corp.example" }
            "#,
        )
        .expect("the hosted document validates");

        let llm = config.externals.llm.as_ref().expect("the profile is declared");
        assert_eq!(llm.provider, LlmProvider::Ollama);
        assert_eq!(llm.model, "llama");
        assert_eq!(config.externals.claude_code.model, "pinned");
        let slack = &config.externals.audience["slack"];
        assert!(matches!(
            slack.implementation,
            AudienceImplementation::Transport(Transport::Url(_))
        ));
        assert_eq!(slack.lookup.as_deref(), Some("people"));
        assert_eq!(slack.templates.len(), 1);
        assert!(matches!(
            config.externals.audience["people"].implementation,
            AudienceImplementation::Readers(_)
        ));
    }

    fn selector(template: &str, feeds: Option<&str>) -> SelectorDeclaration {
        SelectorDeclaration {
            template: template.to_string(),
            feeds: feeds.map(str::to_string),
        }
    }

    #[test]
    fn declare_templates_carries_each_template_and_what_it_feeds() {
        let templates = declare_templates(
            "slack",
            &[
                selector("viewer", Some("self")),
                selector("full-members", Some("internal")),
                selector("channel/<id>", None),
            ],
        )
        .expect("the templates declare");
        assert_eq!(
            templates,
            [
                DeclaredTemplate::new("viewer", Some(ChainAudience::Self_)).expect("a well-formed template"),
                DeclaredTemplate::new("full-members", Some(ChainAudience::Internal)).expect("a well-formed template"),
                DeclaredTemplate::named("channel/<id>").expect("a well-formed template"),
            ]
        );
    }

    #[test]
    fn declare_templates_refuses_every_malformed_list() {
        for (case, selectors) in [
            ("an empty list", vec![]),
            ("an empty template", vec![selector("", None)]),
            ("an empty segment", vec![selector("channel//x", None)]),
            ("a trailing slash", vec![selector("channel/", None)]),
            ("a `$` segment", vec![selector("channel/$id", None)]),
            ("an empty variable", vec![selector("channel/<>", None)]),
            ("an unclosed variable", vec![selector("channel/<id", None)]),
            ("an unopened variable", vec![selector("channel/id>", None)]),
            ("`feeds = public`", vec![selector("viewer", Some("public"))]),
            ("an unknown `feeds`", vec![selector("viewer", Some("everyone"))]),
            (
                "a duplicate template",
                vec![selector("channel/<id>", None), selector("channel/<id>", None)],
            ),
        ] {
            assert!(
                matches!(
                    declare_templates("slack", &selectors),
                    Err(ConfigError::SelectorDeclaration { provider, .. }) if provider == "slack"
                ),
                "{case} must be refused"
            );
        }
    }

    #[test]
    fn source_registrations_of_reads_every_audience_entry_with_selectors() {
        let document: toml::Value = toml::from_str(
            "[externals.audience.slack]\nselectors = [{ template = \"viewer\", feeds = \"self\" }]\n\
             [externals.audience.roster]\nurl = \"https://roster.invalid\"\n",
        )
        .expect("the document parses");
        let sources = source_registrations_of(&document).expect("the sources declare");
        assert_eq!(
            sources
                .iter()
                .map(|source| (source.provider.as_str(), source.templates.clone()))
                .collect::<Vec<_>>(),
            [(
                "slack",
                vec![DeclaredTemplate::new("viewer", Some(ChainAudience::Self_)).expect("a well-formed template")]
            )],
            "an entry without `selectors` declares no source"
        );
        let empty: toml::Value = toml::from_str("version = 2\n").expect("the document parses");
        assert!(source_registrations_of(&empty).expect("no externals").is_empty());
    }

    #[test]
    fn source_registrations_of_refuses_a_selectors_value_that_is_not_a_table_list() {
        for selectors in [
            "\"viewer\"",
            "[\"viewer\"]",
            "[{ template = \"viewer\", surprise = 1 }]",
            "[{ template = \"viewer/$x\" }]",
        ] {
            let document: toml::Value =
                toml::from_str(&format!("[externals.audience.slack]\nselectors = {selectors}\n"))
                    .expect("the document parses");
            assert!(
                matches!(
                    source_registrations_of(&document),
                    Err(ConfigError::SelectorDeclaration { provider, .. }) if provider == "slack"
                ),
                "selectors = {selectors} must be refused"
            );
        }
    }

    #[test]
    fn a_malformed_selector_declaration_is_refused_at_load_naming_the_source_and_template() {
        for (selectors, expected) in [
            ("[{ template = \"channel//x\" }]", "channel//x"),
            ("[{ template = \"viewer\", feeds = \"public\" }]", "viewer"),
            ("[]", ""),
        ] {
            let document = format!(
                "{MINIMAL}\n[externals.audience.slack]\nurl = \"https://slack.internal\"\nselectors = {selectors}\n"
            );
            let refused = parse(&document).expect_err("a malformed selector declaration refuses the load");
            assert!(
                matches!(&refused, ConfigError::SelectorDeclaration { provider, template, .. }
                    if provider == "slack" && template == expected),
                "{refused}"
            );
            let value: toml::Value = toml::from_str(&document).expect("the document is TOML");
            let described = source_registrations_of(&value).expect_err("the document's sources are refused");
            assert_eq!(described.to_string(), refused.to_string());
        }
    }

    /// Everything outside `[policy]` and `[externals]` describes the deployment the host
    /// runs, not the policy its author wrote.
    #[test]
    fn a_hosted_document_cannot_declare_what_the_host_declares() {
        for (key, declaration) in [
            ("include", "include = [\"battery.toml\"]"),
            ("appa_composed", "[appa_composed]\ncommand_cwd = {}"),
            ("reporting", "[reporting]\nagent_yell = true"),
            ("bundle", "[bundle]\nfiles = []"),
            ("appa_inventory", "[appa_inventory]\ntools = []"),
        ] {
            let text = format!("{declaration}\n[policy]\nversion = 2\n");
            assert!(
                matches!(hosted(&text), Err(ConfigError::HostedKey { key: refused }) if refused == key),
                "{key}"
            );
        }
        // Only the loader that consumes an include list admits one: a host that hands its
        // batteries in keeps saying which they are, and the document does not.
        let text = "include = [\"batteries/notes@sha256-1111/appa.toml\"]\n[policy]\nversion = 2\n";
        assert!(matches!(
            hosted_composed(
                text,
                &[HostedBattery {
                    name: "notes",
                    base: NOTES_BATTERY,
                    target: None,
                    token_env: &[],
                }],
            ),
            Err(ConfigError::HostedKey { key }) if key == "include"
        ));
    }

    #[test]
    fn a_hosted_document_cannot_run_a_local_command() {
        for section in Section::ALL {
            let text = format!(
                "[policy]\nversion = 2\n[externals.{}.local]\ncommand = [\"python3\", \"resolver.py\"]\n",
                section.name()
            );
            assert!(
                matches!(
                    hosted(&text),
                    Err(ConfigError::HostedCommand { section: refused, name }) if refused == section.name() && name == "local"
                ),
                "{}",
                section.name()
            );
        }
        assert!(matches!(
            hosted("[policy]\nversion = 2\n[externals.claude_code]\ncommand = \"/opt/claude/bin/claude\"\n"),
            Err(ConfigError::HostedCommand {
                section: "claude_code",
                ..
            })
        ));
    }

    #[test]
    fn a_hosted_document_takes_the_host_settings_it_states_none_of() {
        let host = hosted("[policy]\nversion = 2\n").expect("a document without an externals table validates");
        assert_eq!(host.externals.timeout, Duration::from_millis(5000));
        assert_eq!(host.externals.max_body_bytes, 65_536);

        let stated = hosted("[policy]\nversion = 2\n[externals]\ntimeout_ms = 1500\nmax_body_bytes = 1024\n")
            .expect("a document stating both validates");
        assert_eq!(stated.externals.timeout, Duration::from_millis(1500));
        assert_eq!(stated.externals.max_body_bytes, 1024);
    }

    /// A hosted document names its secrets like a file does: the variable is persisted and
    /// the same text read from a file composes the same bytes. The value is the host's
    /// answer, never this process's environment.
    #[test]
    fn hosted_tokens_persist_as_variable_names_and_resolve_through_the_host() {
        const VAR: &str = "APPA_CONFIG_TEST_HOSTED_TOKEN";
        let text = format!(
            "[policy]\nversion = 2\n[externals]\ntimeout_ms = 5000\nmax_body_bytes = 65536\n\
             [externals.authorities.desk]\nurl = \"https://desk.internal\"\ntoken_env = \"{VAR}\"\n\
             [externals.llm]\nprovider = \"anthropic\"\nmodel = \"claude-sonnet-4-5\"\ntoken_env = \"{VAR}\"\ntimeout_ms = 30000\nmax_concurrent = 2\n"
        );
        let host = |var: &str| (var == VAR).then(|| "sekret".to_string());

        // SAFETY: the test process sets its own variable and every reader is this test.
        unsafe { std::env::set_var(VAR, "from-the-environment") };
        assert!(matches!(
            Config::hosted(&text, HOST_DEFAULTS, |_| None),
            Err(ConfigError::MissingSecret { .. })
        ));
        let config = Config::hosted(&text, HOST_DEFAULTS, host).expect("the host answers the secret");
        let dir = tempfile::tempdir().expect("temp directory");
        let path = dir.path().join("appa.toml");
        std::fs::write(&path, &text).expect("write file config");
        let from_file = Config::load(&path).expect("the file config loads");
        unsafe { std::env::remove_var(VAR) };

        let Some(Implementation::Transport(Transport::Url(endpoint))) = config.externals.authorities.get("desk") else {
            panic!("desk is an endpoint")
        };
        let Some(EndpointToken::Set(token)) = &endpoint.token else {
            panic!("the token resolved")
        };
        assert_eq!(token.reveal(), "sekret");
        let llm = config.externals.llm.as_ref().expect("the profile is set");
        assert_eq!(
            llm.key.as_ref().and_then(|key| key.token()).map(Token::reveal),
            Some("sekret")
        );
        assert_eq!(llm.limits.max_concurrent, 2);
        let stored = String::from_utf8_lossy(config.policy_file().bytes()).into_owned();
        assert!(stored.contains(VAR), "the variable name is persisted");
        assert!(!stored.contains("sekret"), "the secret never reaches the stored bytes");
        assert_eq!(from_file.policy_file().bytes(), config.policy_file().bytes());
    }

    /// One rule file for one tool, as an included file holds it.
    fn rule_file(tool: &str) -> String {
        format!("[policy]\nversion = 2\n[[policy.tool]]\nname = \"{tool}\"\ndelta = {{}}\n")
    }

    #[test]
    fn a_glob_includes_each_matching_file_beside_the_root_in_name_order() {
        let dir = tempfile::tempdir().expect("temp directory");
        let root = dir.path().join("appa.toml");
        std::fs::write(
            &root,
            "include = [\"mcp/helpdesk.toml\", \"mcp/*.toml\"]\n[policy]\nversion = 2\n[[policy.tool]]\nname = \"root__read\"\ndelta = {}\n[externals]\ntimeout_ms = 5000\nmax_body_bytes = 65536\n",
        )
        .expect("write root config");
        let folder = dir.path().join("mcp");
        std::fs::create_dir_all(folder.join("drafts.toml")).expect("create folders");
        for (file, tool) in [
            ("payments_api.toml", "payments_api__refund"),
            ("helpdesk.toml", "helpdesk__read"),
            ("crm.toml", "crm__read"),
            (".hidden.toml", "hidden__read"),
            ("notes.md", "notes__read"),
        ] {
            std::fs::write(folder.join(file), rule_file(tool)).expect("write included config");
        }
        std::fs::write(folder.join("drafts.toml").join("draft.toml"), rule_file("draft__read"))
            .expect("write nested config");
        #[cfg(unix)]
        let outside = tempfile::tempdir().expect("temp directory");
        #[cfg(unix)]
        {
            std::fs::write(outside.path().join("linked.toml"), rule_file("linked__read"))
                .expect("write outside config");
            std::os::unix::fs::symlink(outside.path().join("linked.toml"), folder.join("linked.toml"))
                .expect("link a file outside");
            std::os::unix::fs::symlink("crm.toml", folder.join("alias.toml")).expect("link a file beside");
            std::os::unix::fs::symlink(outside.path(), folder.join("outside.toml")).expect("link a folder");
        }

        let config = Config::load(&root).expect("the glob composes");
        // The file named on its own composes there, the glob's other matches follow in name
        // order; a hidden file, another extension, a nested folder and a symbolic link never
        // match.
        assert_eq!(
            tool_names(&config),
            ["root__read", "helpdesk__read", "crm__read", "payments_api__refund"]
        );
    }

    #[test]
    fn a_glob_matches_files_in_one_folder_or_none() {
        let dir = tempfile::tempdir().expect("temp directory");
        let root = dir.path().join("appa.toml");
        let write_root = |include: &str| {
            std::fs::write(
                &root,
                format!(
                    "include = [{include}]\n[policy]\nversion = 2\n[[policy.tool]]\nname = \"root__read\"\ndelta = {{}}\n[externals]\ntimeout_ms = 5000\nmax_body_bytes = 65536\n"
                ),
            )
            .expect("write root config");
        };

        // A folder that does not exist yet holds no file to include.
        write_root("\"mcp/*.toml\"");
        assert_eq!(
            tool_names(&Config::load(&root).expect("no match composes")),
            ["root__read"]
        );

        write_root("\"*/rules.toml\"");
        assert!(matches!(
            Config::load(&root),
            Err(ConfigError::GlobInclude { path, .. }) if path == "*/rules.toml"
        ));
        write_root("\"mcp/*\"");
        assert!(matches!(
            Config::load(&root),
            Err(ConfigError::GlobInclude { path, .. }) if path == "mcp/*"
        ));
        // The folder stays inside the root's, whether or not the one named exists.
        write_root("\"../outside/*.toml\"");
        assert!(matches!(
            Config::load(&root),
            Err(ConfigError::GlobInclude { path, .. }) if path == "../outside/*.toml"
        ));
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().expect("temp directory");
            std::fs::write(outside.path().join("crm.toml"), rule_file("crm__read")).expect("write outside config");
            std::os::unix::fs::symlink(outside.path(), dir.path().join("linked")).expect("link a folder");
            write_root("\"linked/*.toml\"");
            assert!(matches!(
                Config::load(&root),
                Err(ConfigError::GlobInclude { path, .. }) if path == "linked/*.toml"
            ));
        }

        std::fs::create_dir_all(dir.path().join("mcp")).expect("create folder");
        std::fs::write(dir.path().join("mcp/crm.toml"), rule_file("crm__read")).expect("write included config");
        // Two globs that match one file name that file, as two entries naming it would.
        write_root("\"mcp/*.toml\", \"mcp/c*.toml\"");
        assert!(matches!(
            Config::load(&root),
            Err(ConfigError::DuplicateInclude { path }) if path == "mcp/crm.toml"
        ));

        // A glob beside the root passes over the root itself.
        std::fs::write(dir.path().join("team.toml"), rule_file("team__read")).expect("write included config");
        write_root("\"*.toml\"");
        assert_eq!(
            tool_names(&Config::load(&root).expect("the files beside the root compose")),
            ["root__read", "team__read"]
        );

        assert!(super::file_name_matches("*.toml", "crm.toml"));
        assert!(super::file_name_matches(
            "team-*-rules.toml",
            "team-payments-rules.toml"
        ));
        assert!(!super::file_name_matches("team-*-rules.toml", "team-rules.toml"));
        assert!(super::file_name_matches("a*a.toml", "aa.toml"));
        assert!(!super::file_name_matches("*.toml", "crm.toml.bak"));
    }

    #[test]
    fn a_hosted_document_refuses_a_glob() {
        let unasked = |_: &str| -> Result<HostedBattery<'static>, IncludeResolution> {
            panic!("a refused document is never resolved")
        };
        assert!(matches!(
            Config::hosted_included(
                "include = [\"mcp/*.toml\"]\n[policy]\nversion = 2\n",
                HOST_DEFAULTS,
                unasked,
                host_secrets,
            ),
            Err(ConfigError::GlobInclude { path, .. }) if path == "mcp/*.toml"
        ));
    }

    #[test]
    fn include_boundaries_are_strict() {
        let dir = tempfile::tempdir().expect("temp directory");
        let root = dir.path().join("appa.toml");
        let write_root = |include: &str| {
            std::fs::write(
                &root,
                format!(
                    "include = [{include}]\n[policy]\nversion = 2\n[externals]\ntimeout_ms = 5000\nmax_body_bytes = 65536\n"
                ),
            )
            .expect("write root config");
        };

        write_root("\"/absolute.toml\"");
        assert!(matches!(Config::load(&root), Err(ConfigError::AbsoluteInclude { .. })));

        write_root("\"battery.toml\", \"./battery.toml\"");
        std::fs::write(dir.path().join("battery.toml"), "[policy]\nversion = 2\n").expect("write included config");
        assert!(matches!(Config::load(&root), Err(ConfigError::DuplicateInclude { .. })));

        write_root("\"battery.toml\"");
        std::fs::write(
            dir.path().join("battery.toml"),
            "include = [\"nested.toml\"]\n[policy]\nversion = 2\n",
        )
        .expect("write nested include");
        assert!(matches!(Config::load(&root), Err(ConfigError::IncludedTopLevel { .. })));

        // A fragment's version is judged before its externals.
        let battery = |version| format!("externals = 3\n[policy]\nversion = {version}\n");
        std::fs::write(dir.path().join("battery.toml"), battery(1)).expect("write version mismatch");
        assert!(matches!(Config::load(&root), Err(ConfigError::IncludedVersion { .. })));
        std::fs::write(dir.path().join("battery.toml"), battery(2)).expect("write malformed externals");
        let refused = Config::load(&root);
        assert!(matches!(refused, Err(ConfigError::IncludedTopLevel { field, .. }) if field == "externals"));
    }

    #[test]
    fn a_root_policy_version_is_judged_before_its_command_metadata() {
        let dir = tempfile::tempdir().expect("temp directory");
        let root = dir.path().join("appa.toml");
        let load = |version: &str| {
            let text = format!(
                "{BUNDLE_ROOT}[externals.annotators.root]\ncommand = ['root']\n\
                 [appa_composed.command_cwd]\n'sanitizers.other' = '/elsewhere'\n"
            );
            std::fs::write(&root, text.replace("version=2", &format!("version={version}"))).expect("write root");
            Config::load(&root)
        };
        assert!(matches!(load("'two'"), Err(ConfigError::InvalidPolicyVersion)));
        assert!(matches!(load("2"), Err(ConfigError::InvalidComposedMetadata { .. })));
    }

    /// Per section: a fragment may add named entries and nothing else; the same name in
    /// another fragment is a refusal, and it never overrides the root's, which wins for an
    /// Annotator and is a refusal elsewhere; the deployment tables are the root's alone.
    #[test]
    fn included_files_cannot_replace_root_settings_or_named_externals() {
        let dir = tempfile::tempdir().expect("temp directory");
        let root = dir.path().join("appa.toml");
        let write_root = |includes: &str| {
            std::fs::write(
                &root,
                format!(
                    "include = [{includes}]\n[policy]\nversion = 2\n[externals]\ntimeout_ms = 5000\nmax_body_bytes = 65536\n\
                     [externals.annotators.classifier]\nurl = \"https://classifier.internal\"\n\
                     [externals.authorities.desk]\nurl = \"https://desk.internal\"\n"
                ),
            )
            .expect("write root config");
        };
        let battery = dir.path().join("battery.toml");
        write_root("\"battery.toml\"");

        std::fs::write(&battery, "[policy]\nversion = 2\nlimits = {}\n").expect("write singleton override");
        assert!(matches!(
            Config::load(&root),
            Err(ConfigError::IncludedPolicyField { .. })
        ));

        for section in Section::ALL {
            std::fs::write(
                &battery,
                format!(
                    "[policy]\nversion = 2\n[externals.{}.fresh]\nurl = \"https://fresh.internal\"\n",
                    section.name()
                ),
            )
            .expect("write fragment entry");
            let config = Config::load(&root).expect("a fragment adds an entry to any section");
            assert!(bound(section, &config, "fresh").is_some(), "{}", section.name());
        }

        std::fs::write(
            &battery,
            "[policy]\nversion = 2\n[externals.annotators.classifier]\nurl = \"https://other.internal\"\n",
        )
        .expect("write duplicate annotator");
        let config = Config::load(&root).expect("the root's annotator binding wins");
        let Some(Transport::Url(endpoint)) = config.externals.annotators.get("classifier") else {
            panic!("the annotator is bound to an endpoint")
        };
        assert_eq!(endpoint.url, "https://classifier.internal");

        std::fs::write(
            &battery,
            "[policy]\nversion = 2\n[externals.authorities.desk]\nurl = \"https://other.internal\"\n",
        )
        .expect("write duplicate external");
        assert!(
            matches!(
                Config::load(&root),
                Err(ConfigError::DuplicateExternal { section, name, .. }) if section == "authorities" && name == "desk"
            ),
            "an authority in a fragment must not override the root"
        );

        write_root("\"battery.toml\", \"other.toml\"");
        for file in ["battery.toml", "other.toml"] {
            std::fs::write(
                dir.path().join(file),
                "[policy]\nversion = 2\n[externals.sanitizers.scrub]\nurl = \"https://scrub.internal\"\n",
            )
            .expect("write twin fragments");
        }
        assert!(matches!(
            Config::load(&root),
            Err(ConfigError::DuplicateExternal { section, name, .. }) if section == "sanitizers" && name == "scrub"
        ));
        write_root("\"battery.toml\"");

        for field in [
            "timeout_ms = 1",
            "review_timeout_ms = 1",
            "max_body_bytes = 1",
            "claude_code = { model = \"other\" }",
            "llm = { provider = \"openai\", model = \"m\" }",
        ] {
            std::fs::write(&battery, format!("[policy]\nversion = 2\n[externals]\n{field}\n"))
                .expect("write external singleton");
            assert!(
                matches!(Config::load(&root), Err(ConfigError::IncludedExternalsField { .. })),
                "{field} is root-only"
            );
        }
    }

    fn reporting_config(dir: &std::path::Path, table: &str) -> Config {
        let path = dir.join("appa.toml");
        std::fs::write(
            &path,
            format!("[policy]\nversion=2\n[externals]\ntimeout_ms=5000\nmax_body_bytes=65536\n{table}"),
        )
        .expect("the configuration is written");
        Config::load(&path).expect("the configuration loads")
    }

    #[test]
    fn agent_yell_is_off_unless_the_deployment_says_otherwise() {
        let dir = tempfile::tempdir().expect("temp directory");
        assert!(
            !reporting_config(dir.path(), "").reporting.agent_yell,
            "a file with no [reporting] table never starts an agent reporting"
        );
        assert!(!reporting_config(dir.path(), "[reporting]\n").reporting.agent_yell);
        assert!(
            !reporting_config(dir.path(), "[reporting]\nagent_yell=false\n")
                .reporting
                .agent_yell
        );
    }

    /// The knob survives composition. The composed text is parsed back a second time, and
    /// reading the value from that parse instead of carrying it forward would silently
    /// return it to the default.
    #[test]
    fn agent_yell_survives_the_second_parse() {
        let dir = tempfile::tempdir().expect("temp directory");
        assert!(
            reporting_config(dir.path(), "[reporting]\nagent_yell=true\n")
                .reporting
                .agent_yell
        );
    }

    /// The whole reason the table is stripped before the document is rendered: a machine's
    /// reporting posture is not part of the policy every session's opening binds to.
    #[test]
    fn the_reporting_table_does_not_move_the_policy_file_key() {
        let dir = tempfile::tempdir().expect("temp directory");
        let without = reporting_config(dir.path(), "");
        let with = reporting_config(dir.path(), "[reporting]\nagent_yell=true\n");
        assert_eq!(
            without.policy_file().bytes(),
            with.policy_file().bytes(),
            "the composed policy bytes are identical either way"
        );
    }

    #[test]
    fn an_unknown_key_under_reporting_is_refused() {
        let dir = tempfile::tempdir().expect("temp directory");
        let path = dir.path().join("appa.toml");
        std::fs::write(
            &path,
            "[policy]\nversion=2\n[externals]\ntimeout_ms=5000\nmax_body_bytes=65536\n[reporting]\nagent_yel=true\n",
        )
        .expect("the configuration is written");
        assert!(matches!(Config::load(&path), Err(ConfigError::Unparsable { .. })));
    }

    /// A fragment confines the results of tools it declares itself, and nothing else of the
    /// deployment: the names join the root's list, a foreign tool is refused, and every
    /// other deployment key stays the root's.
    #[test]
    fn a_fragment_confines_only_the_results_of_its_own_tools() {
        let dir = tempfile::tempdir().expect("temp directory");
        let root = dir.path().join("appa.toml");
        let battery = dir.path().join("battery.toml");
        let write_root = |deployment: &str| {
            std::fs::write(
                &root,
                format!(
                    "include = [\"battery.toml\"]\n[policy]\nversion = 2\n[[policy.tool]]\nname = \"root_read\"\n\
                     delta = {{}}\n{deployment}[externals]\ntimeout_ms = 5000\nmax_body_bytes = 65536\n"
                ),
            )
            .expect("write root config");
        };
        let confined = |config: &Config| -> Vec<String> {
            config.policy_file().value()["deployment"]["confined_results"]
                .as_array()
                .expect("the composed deployment lists confined results")
                .iter()
                .map(|entry| entry.as_str().expect("a tool name").to_string())
                .collect()
        };

        write_root("");
        std::fs::write(
            &battery,
            "[policy]\nversion = 2\n[[policy.tool]]\nname = \"fetch(url:*)\"\ndelta = {}\n[[policy.tool]]\n\
             name = \"fetch\"\ndelta = {}\n[policy.deployment]\nconfined_results = [\"fetch\"]\n",
        )
        .expect("write battery");
        let config = Config::load(&root).expect("a fragment confines its own tool");
        assert_eq!(confined(&config), vec!["fetch".to_string()]);

        write_root("[policy.deployment]\nconfined_results = [\"root_read\", \"fetch\"]\n");
        let config = Config::load(&root).expect("the lists join");
        assert_eq!(confined(&config), vec!["root_read".to_string(), "fetch".to_string()]);

        write_root("");
        std::fs::write(
            &battery,
            "[policy]\nversion = 2\n[[policy.tool]]\nname = \"fetch\"\ndelta = {}\n[policy.deployment]\n\
             confined_results = [\"root_read\"]\n",
        )
        .expect("write foreign confinement");
        assert!(matches!(
            Config::load(&root),
            Err(ConfigError::IncludedConfinesForeignTool { tool, .. }) if tool == "root_read"
        ));

        for deployment in [
            "[policy.deployment]\ncontext_control = true\n",
            "[policy.deployment]\nconfined_results = \"fetch\"\n",
            "[policy.deployment]\nhint = \"The battery's own hosts.\"\n",
            "[policy.deployment]\nconfined_results = [\"fetch\"]\nhint = \"The battery's own hosts.\"\n",
        ] {
            std::fs::write(
                &battery,
                format!("[policy]\nversion = 2\n[[policy.tool]]\nname = \"fetch\"\ndelta = {{}}\n{deployment}"),
            )
            .expect("write refused deployment key");
            assert!(
                matches!(Config::load(&root), Err(ConfigError::IncludedPolicyField { .. })),
                "{deployment} is root-only"
            );
        }
    }

    /// A context provider's `hint` is that section's alone, bounded in characters, and a
    /// fragment's provider carries its hint into the composed deployment.
    #[test]
    fn a_context_provider_hint_loads_bounded_and_composes_from_a_fragment() {
        let provider = |hint: &str| {
            format!(
                "{MINIMAL}\n[externals.context.github]\ncommand = [\"python3\", \"context.py\"]\nhint = \"{hint}\"\n"
            )
        };
        let config = parse(&provider("Private repositories of acme are internal.")).expect("a hinted provider loads");
        assert_eq!(
            config
                .externals
                .context_hints
                .get(&ContextProviderName::new("github"))
                .map(ContextHint::as_str),
            Some("Private repositories of acme are internal.")
        );
        assert!(config.externals.context.contains_key("github"));
        let unhinted = MINIMAL.to_string() + "\n[externals.context.github]\ncommand = [\"python3\", \"context.py\"]\n";
        assert!(parse(&unhinted).expect("loads").externals.context_hints.is_empty());
        assert!(
            parse(&provider("  "))
                .expect("loads")
                .externals
                .context_hints
                .is_empty()
        );

        let max = appa_engine::registry::MAX_CONTEXT_HINT_CHARS;
        assert!(parse(&provider(&"é".repeat(max))).is_ok());
        assert!(matches!(
            parse(&provider(&"é".repeat(max + 1))),
            Err(ConfigError::ContextHintTooLong { name, len, .. }) if name == "github" && len == max + 1
        ));

        for section in ["authorities", "sanitizers", "annotators", "audience"] {
            let text = format!("{MINIMAL}\n[externals.{section}.x]\ncommand = [\"python3\", \"x.py\"]\nhint = \"h\"\n");
            assert!(toml::from_str::<RawConfig>(&text).is_err(), "{section} refuses a hint");
        }

        let dir = tempfile::tempdir().expect("temp directory");
        let root = dir.path().join("appa.toml");
        std::fs::write(
            &root,
            "include = [\"battery.toml\"]\n[policy]\nversion = 2\n[externals]\ntimeout_ms = 5000\nmax_body_bytes = 65536\n",
        )
        .expect("write root config");
        std::fs::write(
            dir.path().join("battery.toml"),
            "[policy]\nversion = 2\n[externals.context.github]\ncommand = [\"python3\", \"context.py\"]\n\
             hint = \"The battery's reading.\"\n",
        )
        .expect("write battery");
        let composed = Config::load(&root).expect("the fragment composes");
        assert_eq!(
            composed
                .externals
                .context_hints
                .get(&ContextProviderName::new("github"))
                .map(ContextHint::as_str),
            Some("The battery's reading.")
        );
    }

    /// The deployment hint is the root's: a hosted battery's base or target that declares it
    /// is refused like any other deployment key but `confined_results`.
    #[test]
    fn a_hosted_battery_cannot_declare_the_deployment_hint() {
        let hinted = "[policy]\nversion = 2\n[[policy.tool]]\nname = \"fetch\"\ndelta = {}\n[policy.deployment]\n\
                      confined_results = [\"fetch\"]\nhint = \"The battery's own hosts.\"\n";
        let plain = "[policy]\nversion = 2\n";
        for (base, target) in [(hinted, None), (plain, Some(hinted))] {
            assert!(matches!(
                hosted_composed(
                    HOSTED_ROOT,
                    &[HostedBattery {
                        name: "fetcher",
                        base,
                        target,
                        token_env: &[],
                    }],
                ),
                Err(ConfigError::IncludedPolicyField { field, .. }) if field == "deployment.hint"
            ));
        }
        let root = format!("{HOSTED_ROOT}[policy.deployment]\nhint = \"The root's own hosts.\"\n");
        assert!(hosted_composed(&root, &[]).is_ok(), "the root declares it");
    }

    #[test]
    fn a_hosted_battery_s_deployment_that_is_no_table_is_refused_under_its_own_name() {
        assert!(matches!(
            hosted_composed(
                HOSTED_ROOT,
                &[HostedBattery {
                    name: "fetcher",
                    base: "[policy]\nversion = 2\ndeployment = 1\n",
                    target: None,
                    token_env: &[],
                }],
            ),
            Err(ConfigError::IncludedPolicyField { field, .. }) if field == "deployment"
        ));
    }

    #[test]
    fn a_confining_battery_under_a_root_deployment_that_is_no_table_is_refused_under_that_name() {
        let root = "[policy]\nversion = 2\ndeployment = 1\n[[policy.tool]]\nname = \"root__read\"\ndelta = {}\n";
        let confining = "[policy]\nversion = 2\n[[policy.tool]]\nname = \"fetch\"\ndelta = {}\n[policy.deployment]\n\
                         confined_results = [\"fetch\"]\n";
        assert!(matches!(
            hosted_composed(
                root,
                &[HostedBattery {
                    name: "fetcher",
                    base: confining,
                    target: None,
                    token_env: &[],
                }],
            ),
            Err(ConfigError::IncludedPolicyField { field, .. }) if field == "deployment"
        ));
    }

    #[test]
    fn composed_bytes_are_stable_and_standalone() {
        let dir = tempfile::tempdir().expect("temp directory");
        let first = dir.path().join("first.toml");
        let second = dir.path().join("second.toml");
        std::fs::write(
            &first,
            "# comment\n[policy]\nversion=2\n[externals]\ntimeout_ms=5000\nmax_body_bytes=65536\n",
        )
        .expect("write first config");
        std::fs::write(
            &second,
            "[policy]\nversion = 2 # another comment\n\n[externals]\ntimeout_ms = 5000\nmax_body_bytes = 65536\n",
        )
        .expect("write second config");
        let first = Config::load(&first).expect("first config loads");
        let second = Config::load(&second).expect("second config loads");
        assert_eq!(first.policy_file().bytes(), second.policy_file().bytes());

        let standalone = dir.path().join("standalone.toml");
        std::fs::write(&standalone, first.policy_file().bytes()).expect("write composed bytes");
        Config::load(&standalone).expect("composed bytes load without source files");

        let ordered = |names: [&str; 2]| {
            let path = dir.path().join(format!("{}-{}.toml", names[0], names[1]));
            std::fs::write(
                &path,
                format!(
                    "[policy]\nversion = 2\n[[policy.tool]]\nname = {:?}\n[[policy.tool]]\nname = {:?}\n[externals]\ntimeout_ms = 5000\nmax_body_bytes = 65536\n",
                    names[0], names[1]
                ),
            )
            .expect("write ordered declarations");
            Config::load(&path).expect("ordered config loads")
        };
        assert_ne!(
            ordered(["alpha", "beta"]).policy_file().bytes(),
            ordered(["beta", "alpha"]).policy_file().bytes(),
            "declaration order is part of deployment identity"
        );
    }

    const JEV_KEY: &str = "APPA_PROVIDER_JEV_API_KEY";

    fn jev_key(var: &str) -> Option<String> {
        (var == JEV_KEY).then(|| "sekret".to_string())
    }

    /// The document names the variable the key is in and nothing else: the key goes to the
    /// TypeSafe API, or to the endpoint the operator's own environment names.
    #[test]
    fn the_jev_profile_reads_its_key_and_takes_no_destination_from_the_document() {
        let text = |token_env: &str| format!("{MINIMAL}\n[externals.jev]\ntoken_env = \"{token_env}\"\n");
        let profile = |config: Config| config.externals.jev.expect("the profile is declared");

        let set = profile(parse_with(&text(JEV_KEY), jev_key).expect("a provider variable is the jev key's own"));
        assert!(matches!(&set.key, ProfileKey::Set(token) if token.reveal() == "sekret"));
        let unset = profile(parse_with(&text(JEV_KEY), |_| None).expect("a profile loads before its key is set"));
        assert!(matches!(unset.key, ProfileKey::Unset { var } if var == JEV_KEY));
        assert!(matches!(
            parse_with(&text("TYPESAFE_KEY"), jev_key),
            Err(ConfigError::ForeignSecretVariable { section: "jev", .. })
        ));
        for field in ["url = \"https://elsewhere.example\"", "model = \"jev-2\""] {
            let widened = format!("{}{field}\n", text(JEV_KEY));
            assert!(toml::from_str::<RawConfig>(&widened).is_err(), "{field}");
        }

        let raw = || RawJev {
            token_env: Some(JEV_KEY.to_string()),
            timeout_ms: None,
            max_concurrent: None,
        };
        assert_eq!(
            resolve_jev(raw(), Duration::from_secs(2), KeySource::Lookup(&jev_key), None)
                .expect("resolves")
                .url,
            JEV_DEFAULT_URL
        );
        let local = "http://127.0.0.1:9/v1/systemone";
        assert_eq!(
            resolve_jev(
                raw(),
                Duration::from_secs(2),
                KeySource::Lookup(&jev_key),
                Some(local.to_string())
            )
            .expect("resolves")
            .url,
            local
        );
        assert!(matches!(
            resolve_jev(
                raw(),
                Duration::from_secs(2),
                KeySource::Lookup(&jev_key),
                Some("http://jev.example/v1".to_string())
            ),
            Err(ConfigError::CleartextEndpoint { section: "jev", .. })
        ));
    }

    #[test]
    fn a_fragment_ships_the_jev_profile_once() {
        let dir = tempfile::tempdir().expect("temp directory");
        let root = dir.path().join("appa.toml");
        let write_root = |includes: &str, externals: &str| {
            std::fs::write(
                &root,
                format!(
                    "include = [{includes}]\n[policy]\nversion = 2\n[externals]\ntimeout_ms = 5000\nmax_body_bytes = 65536\n{externals}"
                ),
            )
            .expect("write root config");
        };
        let profile = format!("[policy]\nversion = 2\n[externals.jev]\ntoken_env = \"{JEV_KEY}\"\n");
        for file in ["jev.toml", "other.toml"] {
            std::fs::write(dir.path().join(file), &profile).expect("write fragment");
        }

        write_root("\"jev.toml\"", "");
        let config = Config::load(&root).expect("a fragment carries the jev profile");
        assert!(config.externals.jev.is_some());

        write_root("\"jev.toml\"", &format!("[externals.jev]\ntoken_env = \"{JEV_KEY}\"\n"));
        assert!(matches!(
            Config::load(&root),
            Err(ConfigError::DuplicateJevProfile { .. })
        ));
        write_root("\"jev.toml\", \"other.toml\"", "");
        assert!(matches!(
            Config::load(&root),
            Err(ConfigError::DuplicateJevProfile { .. })
        ));
    }

    #[test]
    fn the_root_tunes_the_limits_of_a_battery_jev_profile() {
        let battery = HostedBattery {
            name: "jev",
            base: "[policy]\nversion = 2\n[externals.jev]\ntoken_env = \"APPA_PROVIDER_JEV_API_KEY\"\n",
            target: None,
            token_env: &[JEV_KEY],
        };
        let limits = format!("{HOSTED_ROOT}[externals.jev]\ntimeout_ms = 3000\nmax_concurrent = 4\n");
        let tuned = hosted_composed(&limits, &[battery])
            .expect("the root's limits compose with the battery's key")
            .externals
            .jev
            .expect("the profile is declared");
        assert!(matches!(&tuned.key, ProfileKey::Unset { var } if var == JEV_KEY));
        assert_eq!(tuned.limits.timeout, Duration::from_millis(3000));
        assert_eq!(tuned.limits.max_concurrent, 4);

        let keyed = format!("{HOSTED_ROOT}[externals.jev]\ntoken_env = \"{JEV_KEY}\"\n");
        assert!(matches!(
            hosted_composed(&keyed, &[battery]),
            Err(ConfigError::DuplicateJevProfile { field, .. }) if field == "token_env"
        ));
        assert!(matches!(hosted_composed(&limits, &[]), Err(ConfigError::MissingJevKey)));
    }

    #[test]
    fn a_hosted_battery_reads_the_jev_key_only_when_granted() {
        let battery = |token_env: &'static [&'static str]| HostedBattery {
            name: "jev",
            base: "[policy]\nversion = 2\n[externals.jev]\ntoken_env = \"APPA_PROVIDER_JEV_API_KEY\"\n",
            target: None,
            token_env,
        };
        assert!(matches!(
            hosted_composed(HOSTED_ROOT, &[battery(&[])]),
            Err(ConfigError::UngrantedBatteryCredential { battery, section, name, var })
                if battery == "jev" && section == "jev" && name == "jev" && var == JEV_KEY
        ));
        let granted = hosted_composed(HOSTED_ROOT, &[battery(&[JEV_KEY])]).expect("the granted key composes");
        assert!(granted.externals.jev.is_some());
    }
}
