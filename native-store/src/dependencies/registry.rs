//! dependencies/catalog.ts and dependencies/registry.ts: the registry boundary the resolver and the installer use,
//! the fail-closed production placeholder and the in-process fixture registry with its call trace.
//!
//! The boundary is synchronous: a network implementation (the native-client crate) blocks in each call. Catalog answers
//! are untrusted plain values ([`JsonValue`]) so that the resolver refuses a hostile answer where the TypeScript does;
//! [`PublishedPackageRecord::to_json`] and [`CatalogAliasResolution::to_json`] build them from typed values.

use std::cell::RefCell;
use std::cmp::Ordering;

use erden_package_format::manifest::{
    PackageManifest, decode_canonical_package_manifest, encode_canonical_package_manifest,
};

use crate::contracts::identity::normalize_registry_origin;
use crate::contracts::lock::LockPackageNode;
use crate::contracts::registry_release_index::JsonValue;
use crate::dependencies::lock_api::decode_lock_package_node;
use crate::js::compare_utf16;

/// A failed registry call. `Unavailable` is `DependencyRegistryUnavailableError` (no transport configured); `Failure`
/// is any other rejection, with a code and message for diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryError {
    Unavailable,
    Failure { code: String, message: String },
}

impl RegistryError {
    /// `DependencyRegistryUnavailableError.code`.
    pub const UNAVAILABLE_CODE: &'static str = "DEPENDENCY_REGISTRY_TRANSPORT_UNAVAILABLE";
    /// `DependencyRegistryUnavailableError.message`.
    pub const UNAVAILABLE_MESSAGE: &'static str =
        "No production dependency registry transport is configured";

    pub fn code(&self) -> &str {
        match self {
            Self::Unavailable => Self::UNAVAILABLE_CODE,
            Self::Failure { code, .. } => code,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Unavailable => Self::UNAVAILABLE_MESSAGE,
            Self::Failure { message, .. } => message,
        }
    }
}

/// `CatalogAliasResolution`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogAliasResolution {
    pub alias: String,
    pub canonical_iri: String,
}

impl CatalogAliasResolution {
    pub fn to_json(&self) -> JsonValue {
        JsonValue::object([
            ("alias", JsonValue::string(&self.alias)),
            ("canonicalIri", JsonValue::string(&self.canonical_iri)),
        ])
    }
}

/// `PublishedPackageRecord`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedPackageRecord {
    pub canonical_iri: String,
    pub version: String,
    pub archive_sha256: String,
    pub manifest: PackageManifest,
}

/// The plain value of a package manifest, as the decoded JavaScript object holds it.
pub fn package_manifest_json(manifest: &PackageManifest) -> JsonValue {
    let bytes = encode_canonical_package_manifest(manifest);
    JsonValue::parse(std::str::from_utf8(&bytes).expect("canonical manifest is UTF-8"))
        .expect("canonical manifest is JSON")
}

impl PublishedPackageRecord {
    pub fn to_json(&self) -> JsonValue {
        JsonValue::object([
            ("canonicalIri", JsonValue::string(&self.canonical_iri)),
            ("version", JsonValue::string(&self.version)),
            ("archiveSha256", JsonValue::string(&self.archive_sha256)),
            ("manifest", package_manifest_json(&self.manifest)),
        ])
    }
}

/// `DependencyCatalogShape`.
pub trait DependencyCatalog {
    /// The canonical IRI an alias names (`{ alias, canonicalIri }`), or `Ok(None)` when the registry has none.
    fn resolve_alias(
        &self,
        registry_origin: &str,
        alias: &str,
    ) -> Result<Option<JsonValue>, RegistryError>;
    /// Every published record of an ontology: an array of `{ canonicalIri, version, archiveSha256, manifest }`.
    fn list_published(
        &self,
        registry_origin: &str,
        canonical_iri: &str,
    ) -> Result<JsonValue, RegistryError>;
}

/// `DependencyArchiveReaderShape`.
pub trait DependencyArchiveReader {
    /// The archive bytes of a locked package, or `Ok(None)` when the registry does not have it.
    fn fetch_archive(
        &self,
        registry_origin: &str,
        locked: &LockPackageNode,
    ) -> Result<Option<Vec<u8>>, RegistryError>;
}

/// `DependencyRegistryShape`: the legacy aggregate.
pub trait DependencyRegistry: DependencyCatalog + DependencyArchiveReader {}

impl<T: DependencyCatalog + DependencyArchiveReader> DependencyRegistry for T {}

/// `unavailableDependencyRegistry`: every call fails closed with [`RegistryError::Unavailable`].
#[derive(Debug, Clone, Copy, Default)]
pub struct UnavailableDependencyRegistry;

impl DependencyCatalog for UnavailableDependencyRegistry {
    fn resolve_alias(&self, _: &str, _: &str) -> Result<Option<JsonValue>, RegistryError> {
        Err(RegistryError::Unavailable)
    }

    fn list_published(&self, _: &str, _: &str) -> Result<JsonValue, RegistryError> {
        Err(RegistryError::Unavailable)
    }
}

impl DependencyArchiveReader for UnavailableDependencyRegistry {
    fn fetch_archive(
        &self,
        _: &str,
        _: &LockPackageNode,
    ) -> Result<Option<Vec<u8>>, RegistryError> {
        Err(RegistryError::Unavailable)
    }
}

/// `FixtureRegistryCall`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FixtureRegistryCall {
    ResolveAlias {
        registry_origin: String,
        alias: String,
    },
    ListPublished {
        registry_origin: String,
        canonical_iri: String,
    },
    FetchArchive {
        registry_origin: String,
        canonical_iri: String,
        version: String,
        archive_sha256: String,
    },
}

/// `FixtureRegistryPackage`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixtureRegistryPackage {
    pub canonical_iri: String,
    pub version: String,
    pub archive_sha256: String,
    pub manifest: PackageManifest,
    pub archive: Vec<u8>,
}

/// `FixtureRegistryInput`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixtureRegistryInput {
    pub registry_origin: String,
    pub aliases: Vec<CatalogAliasResolution>,
    pub packages: Vec<FixtureRegistryPackage>,
}

/// Why `makeFixtureDependencyRegistry` refused its input: the TypeScript `TypeError` message, or the package-format
/// failure of a manifest that does not round-trip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixtureRegistryError {
    pub code: Option<String>,
    pub message: String,
}

fn type_error(message: &str) -> FixtureRegistryError {
    FixtureRegistryError {
        code: None,
        message: message.to_owned(),
    }
}

fn package_key(canonical_iri: &str, version: &str, digest: &str) -> String {
    format!("{canonical_iri}\u{0}{version}\u{0}{digest}")
}

/// `makeFixtureDependencyRegistry`: an immutable in-process registry that records every call.
#[derive(Debug)]
pub struct FixtureDependencyRegistry {
    registry_origin: String,
    aliases: Vec<CatalogAliasResolution>,
    packages: Vec<FixtureRegistryPackage>,
    calls: RefCell<Vec<FixtureRegistryCall>>,
}

impl FixtureDependencyRegistry {
    pub fn new(input: FixtureRegistryInput) -> Result<Self, FixtureRegistryError> {
        let normalized = normalize_registry_origin(&input.registry_origin).ok_or_else(|| {
            FixtureRegistryError {
                code: None,
                message: format!("Not an Erden registry origin: {}", input.registry_origin),
            }
        })?;
        if normalized != input.registry_origin {
            return Err(type_error("The fixture registry origin must be canonical"));
        }
        if input.aliases.len() > 1024 {
            return Err(type_error(
                "The fixture registry contains a noncanonical array",
            ));
        }
        let mut aliases = input.aliases;
        aliases.sort_by(|left, right| compare_utf16(&left.alias, &right.alias));
        if aliases
            .windows(2)
            .any(|pair| pair[0].alias == pair[1].alias)
        {
            return Err(type_error("The fixture registry aliases are ambiguous"));
        }
        if input.packages.len() > 8192 {
            return Err(type_error(
                "The fixture registry contains a noncanonical array",
            ));
        }
        let mut packages = Vec::with_capacity(input.packages.len());
        for entry in input.packages {
            let manifest = decode_canonical_package_manifest(&encode_canonical_package_manifest(
                &entry.manifest,
            ))
            .map_err(|error| FixtureRegistryError {
                code: Some(error.code.as_str().to_owned()),
                message: error.message,
            })?;
            packages.push(FixtureRegistryPackage { manifest, ..entry });
        }
        packages.sort_by(|left, right| {
            compare_utf16(
                &package_key(&left.canonical_iri, &left.version, &left.archive_sha256),
                &package_key(&right.canonical_iri, &right.version, &right.archive_sha256),
            )
        });
        if packages.windows(2).any(|pair| {
            package_key(
                &pair[0].canonical_iri,
                &pair[0].version,
                &pair[0].archive_sha256,
            ) == package_key(
                &pair[1].canonical_iri,
                &pair[1].version,
                &pair[1].archive_sha256,
            )
        }) {
            return Err(type_error("The fixture registry packages are ambiguous"));
        }
        Ok(Self {
            registry_origin: normalized,
            aliases,
            packages,
            calls: RefCell::new(Vec::new()),
        })
    }

    /// `trace()`.
    pub fn trace(&self) -> Vec<FixtureRegistryCall> {
        self.calls.borrow().clone()
    }

    /// `clearTrace()`.
    pub fn clear_trace(&self) {
        self.calls.borrow_mut().clear();
    }
}

impl DependencyCatalog for FixtureDependencyRegistry {
    fn resolve_alias(
        &self,
        registry_origin: &str,
        alias: &str,
    ) -> Result<Option<JsonValue>, RegistryError> {
        self.calls
            .borrow_mut()
            .push(FixtureRegistryCall::ResolveAlias {
                registry_origin: registry_origin.to_owned(),
                alias: alias.to_owned(),
            });
        if registry_origin != self.registry_origin {
            return Ok(None);
        }
        Ok(self
            .aliases
            .iter()
            .find(|entry| entry.alias == alias)
            .map(CatalogAliasResolution::to_json))
    }

    fn list_published(
        &self,
        registry_origin: &str,
        canonical_iri: &str,
    ) -> Result<JsonValue, RegistryError> {
        self.calls
            .borrow_mut()
            .push(FixtureRegistryCall::ListPublished {
                registry_origin: registry_origin.to_owned(),
                canonical_iri: canonical_iri.to_owned(),
            });
        if registry_origin != self.registry_origin {
            return Ok(JsonValue::Array(Vec::new()));
        }
        Ok(JsonValue::Array(
            self.packages
                .iter()
                .filter(|entry| entry.canonical_iri == canonical_iri)
                .map(|entry| {
                    PublishedPackageRecord {
                        canonical_iri: entry.canonical_iri.clone(),
                        version: entry.version.clone(),
                        archive_sha256: entry.archive_sha256.clone(),
                        manifest: entry.manifest.clone(),
                    }
                    .to_json()
                })
                .collect(),
        ))
    }
}

impl DependencyArchiveReader for FixtureDependencyRegistry {
    fn fetch_archive(
        &self,
        registry_origin: &str,
        locked: &LockPackageNode,
    ) -> Result<Option<Vec<u8>>, RegistryError> {
        decode_lock_package_node(locked).map_err(|error| RegistryError::Failure {
            code: error.code.as_str().to_owned(),
            message: error.message,
        })?;
        self.calls
            .borrow_mut()
            .push(FixtureRegistryCall::FetchArchive {
                registry_origin: registry_origin.to_owned(),
                canonical_iri: locked.canonical_iri.clone(),
                version: locked.version.clone(),
                archive_sha256: locked.archive_sha256.clone(),
            });
        if registry_origin != self.registry_origin {
            return Ok(None);
        }
        let wanted = package_key(
            &locked.canonical_iri,
            &locked.version,
            &locked.archive_sha256,
        );
        Ok(self
            .packages
            .iter()
            .find(|entry| {
                package_key(&entry.canonical_iri, &entry.version, &entry.archive_sha256)
                    .cmp(&wanted)
                    == Ordering::Equal
            })
            .map(|entry| entry.archive.clone()))
    }
}
