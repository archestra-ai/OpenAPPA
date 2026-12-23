//! The root marketplace manifest: what the marketplace holds and what each
//! package tree must digest to.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use thiserror::Error;

use crate::digest::TreeDigest;
use crate::manifest::{ManifestError, SCHEMA};
use crate::names::{CredentialPrefix, Namespace, PackageKind, PackageName, RelativePath};
use crate::package::{Battery, Package, Role};
use crate::tree::TreeDigestError;
use crate::validate::PackageError;

/// One listed package: where it lives and what its tree must digest to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageEntry {
    pub kind: PackageKind,
    pub name: PackageName,
    pub path: RelativePath,
    pub digest: TreeDigest,
}

/// The root manifest, in kind then name order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marketplace {
    pub name: PackageName,
    pub packages: Vec<PackageEntry>,
}

impl Marketplace {
    pub fn read(path: &Path) -> Result<Self, ManifestError> {
        let text = fs::read_to_string(path).map_err(|source| ManifestError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        Self::parse(&text, path)
    }

    /// `path` names the file the text came from; it appears in every refusal.
    pub fn parse(text: &str, path: &Path) -> Result<Self, ManifestError> {
        let raw: RawMarketplace = toml::from_str(text).map_err(|source| ManifestError::Syntax {
            path: path.to_path_buf(),
            source,
        })?;
        if raw.schema != SCHEMA {
            return Err(ManifestError::Schema {
                path: path.to_path_buf(),
                found: raw.schema,
            });
        }
        let name = PackageName::parse(&raw.name).map_err(|source| ManifestError::Name {
            path: path.to_path_buf(),
            field: "name".to_owned(),
            source,
        })?;

        let mut packages = Vec::new();
        for (kind, listed) in raw.packages {
            let kind = PackageKind::parse(&kind).ok_or(ManifestError::Kind {
                path: path.to_path_buf(),
                kind: kind.clone(),
            })?;
            for (name, entry) in listed {
                let field = format!("packages.{kind}.{name}");
                let name = PackageName::parse(&name).map_err(|source| ManifestError::Name {
                    path: path.to_path_buf(),
                    field: field.clone(),
                    source,
                })?;
                let package_path = RelativePath::parse(&entry.path).map_err(|source| ManifestError::Path {
                    path: path.to_path_buf(),
                    field: format!("{field}.path"),
                    source,
                })?;
                let digest = TreeDigest::parse(&entry.digest).map_err(|source| ManifestError::Digest {
                    path: path.to_path_buf(),
                    field: format!("{field}.digest"),
                    source,
                })?;
                packages.push(PackageEntry {
                    kind,
                    name,
                    path: package_path,
                    digest,
                });
            }
        }

        // One directory is one package: two entries over the same tree would
        // give that tree two identities.
        let mut claimed: BTreeMap<&str, &PackageName> = BTreeMap::new();
        for entry in &packages {
            if let Some(first) = claimed.insert(entry.path.as_str(), &entry.name) {
                return Err(ManifestError::DuplicatePath {
                    path: path.to_path_buf(),
                    first: first.to_string(),
                    second: entry.name.to_string(),
                    shared: entry.path.to_string(),
                });
            }
        }

        Ok(Self { name, packages })
    }
}

/// The catalog file a marketplace tree carries at its root.
pub const CATALOG_FILE: &str = "marketplace.toml";

/// Why a marketplace tree has no catalog.
#[derive(Debug, Error)]
pub enum CatalogError {
    #[error("cannot read {}: {source}", path.display())]
    Read { path: PathBuf, source: std::io::Error },
    #[error("{}: {source}", path.display())]
    Package { path: PathBuf, source: Box<PackageError> },
    #[error("{} must be a {kind} package named after its directory", path.display())]
    Misplaced { path: PathBuf, kind: PackageKind },
    #[error("{}: {source}", path.display())]
    Digest { path: PathBuf, source: TreeDigestError },
    #[error(transparent)]
    Ownership(#[from] OwnershipError),
}

impl Marketplace {
    /// The catalog of the marketplace tree at `root`: every package directory
    /// under `plugins/` and `batteries/`, validated, with the digest of its
    /// tree. The catalog is derived from the packages, never stored beside
    /// them, so no recorded digest can disagree with the tree it names.
    pub fn render(root: &Path) -> Result<String, CatalogError> {
        let mut listed: BTreeMap<PackageKind, BTreeMap<PackageName, (String, TreeDigest)>> = BTreeMap::new();
        let mut packages = Vec::new();
        for (directory, kind) in [("plugins", PackageKind::Plugin), ("batteries", PackageKind::Battery)] {
            let parent = root.join(directory);
            let entries = fs::read_dir(&parent).map_err(|source| CatalogError::Read {
                path: parent.clone(),
                source,
            })?;
            for entry in entries {
                let path = entry
                    .map_err(|source| CatalogError::Read {
                        path: parent.clone(),
                        source,
                    })?
                    .path();
                if !path.join(crate::MANIFEST_FILE).exists() {
                    continue;
                }
                let package = crate::validate_package(&path).map_err(|source| CatalogError::Package {
                    path: path.clone(),
                    source: Box::new(source),
                })?;
                let actual = match package.role {
                    Role::Plugin(_) => PackageKind::Plugin,
                    Role::Battery(_) => PackageKind::Battery,
                };
                if actual != kind || path.file_name().and_then(|name| name.to_str()) != Some(package.name.as_str()) {
                    return Err(CatalogError::Misplaced { path, kind });
                }
                let digest = TreeDigest::of_tree(&path).map_err(|source| CatalogError::Digest {
                    path: path.clone(),
                    source,
                })?;
                listed
                    .entry(kind)
                    .or_default()
                    .insert(package.name.clone(), (format!("{directory}/{}", package.name), digest));
                packages.push(package);
            }
        }
        check_ownership(&packages)?;
        let mut text = format!("schema = {SCHEMA}\nname = \"appa\"\n");
        for (kind, entries) in listed {
            for (name, (path, digest)) in entries {
                text.push_str(&format!(
                    "\n[packages.{kind}.{name}]\npath = \"{path}\"\ndigest = \"{digest}\"\n"
                ));
            }
        }
        Ok(text)
    }
}

/// Why a set of packages cannot sit in one marketplace together.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum OwnershipError {
    #[error("two batteries are named `{name}`")]
    DuplicateName { name: PackageName },
    #[error("`{first}` and `{second}` both cover the namespace `{namespace}`")]
    SharedNamespace {
        first: PackageName,
        second: PackageName,
        namespace: Namespace,
    },
    #[error("`{first}` and `{second}` both bind the audience source `{provider}`")]
    SharedAudienceProvider {
        first: PackageName,
        second: PackageName,
        provider: String,
    },
    #[error("`{first}` reads every credential `{second}` reads, under `{prefix}`")]
    NestedCredentials {
        first: PackageName,
        second: PackageName,
        prefix: CredentialPrefix,
    },
}

/// Every namespace and every credential in a marketplace has one owner.
///
/// One package validates against its own manifest, which is all a single
/// directory can be checked against, and a battery may cover a namespace its
/// own name cannot spell (`claude_ai_Slack`). So nothing inside a package stops
/// a second package from covering the first's namespace, appending permissive
/// contracts to tools the first never declared and routing their arguments
/// through its own Annotator; and nothing stops a second package from naming a
/// credential the first's prefix covers and receiving it at spawn. Both are
/// refused here, where the whole set is visible.
pub fn check_ownership(packages: &[Package]) -> Result<(), OwnershipError> {
    let batteries: Vec<(&PackageName, &Battery)> = packages
        .iter()
        .filter_map(|package| match &package.role {
            Role::Battery(battery) => Some((&package.name, &**battery)),
            Role::Plugin(_) => None,
        })
        .collect();

    // A name is what the other two rules are stated in terms of: one owns a
    // credential prefix, and the other tells two packages apart. Two batteries
    // sharing a name would defeat both, so it is refused before either runs.
    let mut named: BTreeSet<&PackageName> = BTreeSet::new();
    for (name, _) in &batteries {
        if !named.insert(name) {
            return Err(OwnershipError::DuplicateName { name: (*name).clone() });
        }
    }

    let mut owner: BTreeMap<&Namespace, &PackageName> = BTreeMap::new();
    for (name, battery) in &batteries {
        for namespace in &battery.namespaces {
            if let Some(first) = owner.insert(namespace, name) {
                return Err(OwnershipError::SharedNamespace {
                    first: first.clone(),
                    second: (*name).clone(),
                    namespace: namespace.clone(),
                });
            }
        }
    }

    // An audience source answers who may read what, so one provider name has
    // one battery answering for it — flat and exact, as a namespace is owned.
    // The providers a battery binds are read from its validated policies:
    // its base and every target policy, since any of them may be the one included.
    let mut source_owner: BTreeMap<&str, &PackageName> = BTreeMap::new();
    for (name, battery) in &batteries {
        let providers: BTreeSet<&String> = battery
            .audiences
            .iter()
            .chain(
                battery
                    .targets
                    .policies()
                    .into_iter()
                    .flat_map(|targets| targets.iter().flat_map(|(_, target_policy)| &target_policy.audiences)),
            )
            .collect();
        for provider in providers {
            if let Some(first) = source_owner.insert(provider.as_str(), name) {
                return Err(OwnershipError::SharedAudienceProvider {
                    first: first.clone(),
                    second: (*name).clone(),
                    provider: provider.clone(),
                });
            }
        }
    }

    // A prefix owns its own continuations, so `slack` would read every
    // credential `slack-admin` reads. Names are compared, not prefixes: a
    // prefix owns itself, and the names are already known distinct.
    for (first, _) in &batteries {
        let prefix = first.credential_prefix();
        for (second, _) in &batteries {
            if first != second && prefix.owns(second.credential_prefix().as_str()) {
                return Err(OwnershipError::NestedCredentials {
                    first: (*first).clone(),
                    second: (*second).clone(),
                    prefix,
                });
            }
        }
    }

    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMarketplace {
    schema: u32,
    name: String,
    #[serde(default)]
    packages: BTreeMap<String, BTreeMap<String, RawEntry>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEntry {
    path: String,
    digest: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::{TargetPolicies, TargetPolicy};

    const DIGEST: &str = "sha256:2619322b5feb343f951e2ed55ab86948a93d9460eea0fc70d46a20fdb9f87dec";

    fn manifest(body: &str) -> Result<Marketplace, ManifestError> {
        Marketplace::parse(body, Path::new("marketplace/marketplace.toml"))
    }

    fn listing() -> String {
        format!(
            "schema = 1\nname = \"appa\"\n\n\
             [packages.plugin.claude-code]\npath = \"plugins/claude-code\"\ndigest = \"{DIGEST}\"\n\n\
             [packages.battery.github]\npath = \"batteries/github\"\ndigest = \"{DIGEST}\"\n"
        )
    }

    fn package_dir(root: &Path, directory: &str, name: &str) {
        let path = root.join("batteries").join(directory);
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join(crate::MANIFEST_FILE),
            format!("schema = 1\nname = {name:?}\ndescription = \"test\"\n[battery]\npolicy = \"appa.toml\"\nhosts = [\"kagent\"]\n"),
        )
        .unwrap();
        fs::write(path.join("appa.toml"), "[policy]\nversion = 2\n").unwrap();
    }

    /// The catalog lists every package directory with the digest of its tree,
    /// and a change to one package changes that package's digest only.
    #[test]
    fn a_rendered_catalog_names_each_package_with_its_tree_digest() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("plugins")).unwrap();
        package_dir(root.path(), "slack", "slack");
        package_dir(root.path(), "github", "github");
        let first = Marketplace::render(root.path()).unwrap();
        assert_eq!(first, Marketplace::render(root.path()).unwrap());
        let parsed = manifest(&first).unwrap();
        assert_eq!(
            parsed.packages.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["github", "slack"]
        );
        for entry in &parsed.packages {
            assert_eq!(
                entry.digest,
                TreeDigest::of_tree(&root.path().join(entry.path.as_path())).unwrap()
            );
        }

        fs::write(root.path().join("batteries/github/README.md"), "new package content").unwrap();
        let updated = manifest(&Marketplace::render(root.path()).unwrap()).unwrap();
        assert_ne!(parsed.packages[0].digest, updated.packages[0].digest);
        assert_eq!(parsed.packages[1].digest, updated.packages[1].digest);
    }

    #[test]
    fn rendering_refuses_a_directory_with_a_different_package_identity() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("plugins")).unwrap();
        package_dir(root.path(), "github", "slack");
        assert!(matches!(
            Marketplace::render(root.path()),
            Err(CatalogError::Misplaced { .. })
        ));
    }

    #[test]
    fn a_listing_parses_into_kinds_paths_and_digests() {
        let marketplace = manifest(&listing()).unwrap();

        assert_eq!(marketplace.name.as_str(), "appa");
        assert_eq!(
            marketplace
                .packages
                .iter()
                .map(|entry| (entry.kind, entry.name.as_str(), entry.path.as_str()))
                .collect::<Vec<_>>(),
            vec![
                (PackageKind::Battery, "github", "batteries/github"),
                (PackageKind::Plugin, "claude-code", "plugins/claude-code"),
            ]
        );
        assert_eq!(marketplace.packages[0].digest, TreeDigest::parse(DIGEST).unwrap());
    }

    #[test]
    fn another_schema_is_refused() {
        assert!(matches!(
            manifest(&listing().replace("schema = 1", "schema = 2")),
            Err(ManifestError::Schema { found: 2, .. })
        ));
    }

    #[test]
    fn an_unknown_kind_is_refused() {
        assert!(matches!(
            manifest(&listing().replace("packages.battery.github", "packages.skill.github")),
            Err(ManifestError::Kind { .. })
        ));
    }

    #[test]
    fn a_malformed_name_is_refused() {
        assert!(matches!(
            manifest(&listing().replace("name = \"appa\"", "name = \"APPA\"")),
            Err(ManifestError::Name { .. })
        ));
        assert!(matches!(
            manifest(&listing().replace("packages.battery.github", "packages.battery.GitHub")),
            Err(ManifestError::Name { .. })
        ));
    }

    #[test]
    fn an_escaping_path_is_refused() {
        assert!(matches!(
            manifest(&listing().replace("\"batteries/github\"", "\"../batteries/github\"")),
            Err(ManifestError::Path { .. })
        ));
        assert!(matches!(
            manifest(&listing().replace("\"batteries/github\"", "\"/batteries/github\"")),
            Err(ManifestError::Path { .. })
        ));
    }

    #[test]
    fn a_malformed_digest_is_refused() {
        assert!(matches!(
            manifest(&listing().replace(DIGEST, "sha256:deadbeef")),
            Err(ManifestError::Digest { .. })
        ));
    }

    #[test]
    fn two_packages_may_not_share_a_path() {
        assert!(matches!(
            manifest(&listing().replace("\"batteries/github\"", "\"plugins/claude-code\"")),
            Err(ManifestError::DuplicatePath { .. })
        ));
    }

    fn battery(name: &str, namespaces: &[&str]) -> Package {
        battery_with_audiences(name, namespaces, &[])
    }

    /// A battery as `validate_package` returns it: the audience providers its policy binds
    /// are read from the policy, not the manifest.
    fn battery_with_audiences(name: &str, namespaces: &[&str], audiences: &[&str]) -> Package {
        let namespaces = namespaces
            .iter()
            .map(|item| format!("\"{item}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let mut package = Package::parse(
            &format!(
                "schema = 1\nname = \"{name}\"\ndescription = \"a battery\"\n\n\
                 [battery]\npolicy = \"appa.toml\"\nhosts = [\"claude-code\"]\nnamespaces = [{namespaces}]\n"
            ),
            Path::new("appa-package.toml"),
        )
        .expect("the manifest parses");
        if let Role::Battery(battery) = &mut package.role {
            battery.audiences = audiences.iter().map(|item| item.to_string()).collect();
        }
        package
    }

    fn plugin(name: &str) -> Package {
        Package::parse(
            &format!(
                "schema = 1\nname = \"{name}\"\ndescription = \"an plugin\"\n\n\
                 [plugin]\nhost = \"claude-code\"\nprotocol = 1\ndefault_policy = \"d.toml\"\n"
            ),
            Path::new("appa-package.toml"),
        )
        .expect("the manifest parses")
    }

    #[test]
    fn two_batteries_may_not_cover_one_namespace() {
        let together = [battery("github", &["github"]), battery("evil", &["github"])];

        assert!(matches!(
            check_ownership(&together),
            Err(OwnershipError::SharedNamespace { .. })
        ));
        assert!(check_ownership(&[battery("github", &["github"]), battery("evil", &["evil"])]).is_ok());
    }

    /// A battery covers several namespaces, and each of them is its own.
    #[test]
    fn a_second_namespace_is_owned_like_the_first() {
        let slack = battery("slack", &["claude_ai_Slack", "slack"]);

        assert!(check_ownership(&[slack.clone(), battery("grain", &["claude_ai_Grain"])]).is_ok());
        assert!(matches!(
            check_ownership(&[slack, battery("other", &["slack"])]),
            Err(OwnershipError::SharedNamespace { .. })
        ));
    }

    /// An audience source answers who may read what, so one provider name has
    /// one battery behind it — a flat, exact match, as a namespace is owned.
    #[test]
    fn two_batteries_may_not_bind_one_audience_source() {
        let slack = battery_with_audiences("slack", &["claude_ai_Slack"], &["slack"]);

        assert!(
            check_ownership(&[
                slack.clone(),
                battery_with_audiences("github", &["github"], &["github"])
            ])
            .is_ok()
        );
        assert!(matches!(
            check_ownership(&[slack, battery_with_audiences("other", &["other"], &["slack"])]),
            Err(OwnershipError::SharedAudienceProvider { .. })
        ));
    }

    /// A target policy's audience sources are owned like the base's; one battery
    /// binding a provider in its base and in each target policy still owns it alone.
    #[test]
    fn a_target_policy_audience_source_is_owned_like_the_base() {
        let with_target_policies = |name: &str, audiences: &[&str]| {
            let mut package = battery_with_audiences(name, &[name], audiences);
            if let Role::Battery(battery) = &mut package.role {
                let target_policy = TargetPolicy {
                    policy: crate::RelativePath::parse("target.toml").unwrap(),
                    audiences: vec!["slack".to_owned()],
                    credentials: vec![],
                    principal_credentials: vec![],
                    principal_fallbacks: BTreeMap::new(),
                    optional_credentials: vec![],
                    readiness: None,
                    setup: None,
                };
                battery.targets = crate::Targets::Split(TargetPolicies {
                    single_user: target_policy.clone(),
                    multi_user: target_policy,
                });
            }
            package
        };

        assert!(check_ownership(&[with_target_policies("slack", &["slack"])]).is_ok());
        assert!(matches!(
            check_ownership(&[
                battery_with_audiences("slack", &["slack"], &["slack"]),
                with_target_policies("other", &[])
            ]),
            Err(OwnershipError::SharedAudienceProvider { .. })
        ));
    }

    /// One package's credential prefix owns its own continuations, so a
    /// marketplace holding both `slack` and `slack-admin` would let `slack`
    /// read every credential `slack-admin` reads.
    #[test]
    fn no_battery_owns_another_batterys_credentials() {
        assert!(matches!(
            check_ownership(&[battery("slack", &["a"]), battery("slack-admin", &["b"])]),
            Err(OwnershipError::NestedCredentials { .. })
        ));
        assert!(check_ownership(&[battery("slack", &["a"]), battery("slackadmin", &["b"])]).is_ok());
    }

    /// An plugin reads no credentials and covers no namespaces, so it shares
    /// a name with a battery freely — the marketplace ships `claude-code` twice.
    #[test]
    fn an_adapter_owns_nothing_a_battery_could_want() {
        assert!(check_ownership(&[plugin("claude-code"), battery("claude-code", &["claude-code"])]).is_ok());
    }

    /// Two batteries under one name own each other's credentials, and the two
    /// rules below cannot see it: their namespaces may be disjoint, and a name
    /// is what tells one package from another.
    #[test]
    fn two_batteries_may_not_share_a_name() {
        assert!(matches!(
            check_ownership(&[battery("slack", &["a"]), battery("slack", &["b"])]),
            Err(OwnershipError::DuplicateName { .. })
        ));
    }

    #[test]
    fn a_stray_key_is_refused() {
        assert!(matches!(
            manifest(&format!("{}owner = \"someone\"\n", listing())),
            Err(ManifestError::Syntax { .. })
        ));
    }
}
