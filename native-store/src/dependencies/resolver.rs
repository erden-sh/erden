//! dependencies/resolver.ts: the deterministic one-version dependency resolver over a registry catalog or a compact
//! release index, with its limits, update selection policies, conflict evidence and refusal messages.
//!
//! The TypeScript resolver is asynchronous and abortable; this port is synchronous and has no cancellation. Every
//! registry call happens in the same order, so call traces match.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use erden_package_format::codec::PACKAGE_CODEC_LIMITS;
use erden_package_format::manifest::decode_canonical_package_manifest;
use erden_package_format::semver;
use erden_package_format::version_order::{is_supported_range, rcompare_versions, satisfies_range};

use crate::contracts::identity::{
    is_bounded_lockfile_scalar, is_canonical_ontology_iri, is_registry_origin, is_scoped_alias,
    normalize_registry_origin,
};
use crate::contracts::lock::{
    LockAliasMapping, LockCounts, LockDirectDependency, LockPackageEdge, LockPackageNode, LockRoot,
    LockToolRequirement, LockToolchain, LockfileV1, limits as lock_limits,
};
use crate::contracts::manifest::ManifestV1;
use crate::contracts::registry_release_index::{
    JsonValue, RegistryIndexRelease, RegistryReleaseIndexReader, decode_registry_alias_resolution,
    decode_registry_release_index_page, encode_registry_index_release, index_limits,
};
use crate::dependencies::errors::{
    DependencyConflictConstraint, DependencyConflictDetails, DependencyConstraintSource,
    DependencyResolutionError, DependencyResolutionErrorCode as Code, ResolutionCause,
};
use crate::dependencies::lock_api::{
    ProjectionInput, decode_lock_toolchain, decode_lockfile_value,
    manifest_dependency_projection_sha256, serialize_lockfile,
};
use crate::dependencies::registry::DependencyCatalog;
use crate::js::{compare_utf16, is_safe_integer, is_sha256_hex, json_string, trim};

/// `DependencyResolverLimits`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DependencyResolverLimits {
    pub max_direct_dependencies: u64,
    pub max_alias_lookups: u64,
    pub max_catalog_calls: u64,
    pub max_catalog_metadata_bytes: u64,
    pub max_releases_per_package: u64,
    pub max_packages: u64,
    pub max_edges: u64,
    pub max_constraints_per_package: u64,
    pub max_conflict_bytes: u64,
    pub max_search_states: u64,
}

/// `DEPENDENCY_RESOLVER_LIMITS`.
pub const DEPENDENCY_RESOLVER_LIMITS: DependencyResolverLimits = DependencyResolverLimits {
    max_direct_dependencies: lock_limits::MAX_DIRECT_DEPENDENCIES as u64,
    max_alias_lookups: lock_limits::MAX_ALIAS_MAPPINGS as u64,
    max_catalog_calls: 8_192,
    max_catalog_metadata_bytes: index_limits::MAX_RESOLVER_METADATA_BYTES,
    max_releases_per_package: 2_048,
    max_packages: lock_limits::MAX_PACKAGES as u64,
    max_edges: lock_limits::MAX_EDGES as u64,
    max_constraints_per_package: lock_limits::MAX_DIRECT_DEPENDENCIES as u64,
    max_conflict_bytes: 56 * 1_024,
    max_search_states: 100_000,
};

/// `Partial<DependencyResolverLimits>`: JavaScript numbers, so an out-of-range or fractional override is refused as in
/// the TypeScript.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DependencyResolverLimitOverrides {
    pub max_direct_dependencies: Option<f64>,
    pub max_alias_lookups: Option<f64>,
    pub max_catalog_calls: Option<f64>,
    pub max_catalog_metadata_bytes: Option<f64>,
    pub max_releases_per_package: Option<f64>,
    pub max_packages: Option<f64>,
    pub max_edges: Option<f64>,
    pub max_constraints_per_package: Option<f64>,
    pub max_conflict_bytes: Option<f64>,
    pub max_search_states: Option<f64>,
}

/// `DependencySelectionPolicy`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DependencySelectionPolicy {
    UpdateFullGraph,
    UpdateTargetedFrozen { identifier: String },
}

/// `ResolveDependenciesInput`.
#[derive(Debug, Clone, Copy)]
pub struct ResolveDependenciesInput<'a> {
    pub manifest: &'a ManifestV1,
    pub toolchain: &'a LockToolchain,
    pub existing_lock: Option<&'a LockfileV1>,
    pub selection: Option<&'a DependencySelectionPolicy>,
    pub limits: DependencyResolverLimitOverrides,
}

/// `ResolvedDependenciesResult` (status `resolved`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedDependencies {
    pub lock: LockfileV1,
    pub lockfile_text: String,
}

/// `ResolverRegistrySource`.
#[derive(Clone, Copy)]
pub enum RegistrySource<'a> {
    LegacyCatalog(&'a dyn DependencyCatalog),
    ReleaseIndex(&'a dyn RegistryReleaseIndexReader),
}

/// `makeDependencyResolver(catalog).resolve(input)`.
pub fn resolve_dependencies(
    catalog: &dyn DependencyCatalog,
    input: ResolveDependenciesInput<'_>,
) -> Result<ResolvedDependencies, DependencyResolutionError> {
    resolve_with_source(input, RegistrySource::LegacyCatalog(catalog))
}

/// `makeDependencyResolverFromReleaseIndex(index).resolve(input)`.
pub fn resolve_dependencies_from_release_index(
    index: &dyn RegistryReleaseIndexReader,
    input: ResolveDependenciesInput<'_>,
) -> Result<ResolvedDependencies, DependencyResolutionError> {
    resolve_with_source(input, RegistrySource::ReleaseIndex(index))
}

/// `resolveWithSource`: the resolution with `resolverFailure` applied to whatever it throws.
pub fn resolve_with_source(
    input: ResolveDependenciesInput<'_>,
    source: RegistrySource<'_>,
) -> Result<ResolvedDependencies, DependencyResolutionError> {
    resolve_with_registry(input, source).map_err(|failure| match failure {
        Fail::Resolution(error) => error,
        Fail::Foreign(cause @ ResolutionCause::Lockfile(_)) => DependencyResolutionError::new(
            Code::InvalidResolverInput,
            "The dependency resolver input lock or toolchain is invalid",
        )
        .with_cause(cause),
        Fail::Foreign(cause) => DependencyResolutionError::new(
            Code::InvalidResolverInput,
            "Dependency resolution could not complete",
        )
        .with_cause(cause),
    })
}

// ---------------------------------------------------------------------------------------------------------------
// Internals

/// What the TypeScript throws: a resolution error, or anything else (which the search never catches).
#[derive(Debug)]
enum Fail {
    Resolution(DependencyResolutionError),
    Foreign(ResolutionCause),
}

impl From<DependencyResolutionError> for Fail {
    fn from(error: DependencyResolutionError) -> Self {
        Fail::Resolution(error)
    }
}

fn error(code: Code, message: impl Into<String>) -> Fail {
    Fail::Resolution(DependencyResolutionError::new(code, message))
}

const MAX_RESOLUTION_MESSAGE_BYTES: usize = 64 * 1_024;
const MAX_YAML_NODES: usize = lock_limits::MAX_YAML_NODES;
const MAX_GRAPH_DEPTH: usize = lock_limits::MAX_GRAPH_DEPTH;

#[derive(Debug, Clone)]
struct Release {
    canonical_iri: String,
    version: String,
    archive_sha256: String,
    toolchain: LockToolchain,
    dependencies: Vec<LockPackageEdge>,
}

#[derive(Debug, Clone)]
struct Constraint {
    requested: String,
    source: DependencyConstraintSource,
    depth: u64,
    exact_version: Option<String>,
    exact_digest: Option<String>,
}

struct DirectIdentity {
    identifier: String,
    requested: String,
    canonical_iri: String,
}

struct ManifestSnapshot {
    canonical_iri: String,
    alias: String,
    registry: Option<String>,
    dependencies: Vec<(String, String)>,
}

/// `compareReleases`: `rcompareVersions` on the versions, newest first.
fn compare_releases(left: &str, right: &str) -> Ordering {
    rcompare_versions(left, right).unwrap_or(Ordering::Equal)
}

fn normalize_limits(
    overrides: &DependencyResolverLimitOverrides,
) -> Result<DependencyResolverLimits, Fail> {
    let defaults = DEPENDENCY_RESOLVER_LIMITS;
    let fields: [(&str, Option<f64>, u64); 10] = [
        (
            "maxDirectDependencies",
            overrides.max_direct_dependencies,
            defaults.max_direct_dependencies,
        ),
        (
            "maxAliasLookups",
            overrides.max_alias_lookups,
            defaults.max_alias_lookups,
        ),
        (
            "maxCatalogCalls",
            overrides.max_catalog_calls,
            defaults.max_catalog_calls,
        ),
        (
            "maxCatalogMetadataBytes",
            overrides.max_catalog_metadata_bytes,
            defaults.max_catalog_metadata_bytes,
        ),
        (
            "maxReleasesPerPackage",
            overrides.max_releases_per_package,
            defaults.max_releases_per_package,
        ),
        ("maxPackages", overrides.max_packages, defaults.max_packages),
        ("maxEdges", overrides.max_edges, defaults.max_edges),
        (
            "maxConstraintsPerPackage",
            overrides.max_constraints_per_package,
            defaults.max_constraints_per_package,
        ),
        (
            "maxConflictBytes",
            overrides.max_conflict_bytes,
            defaults.max_conflict_bytes,
        ),
        (
            "maxSearchStates",
            overrides.max_search_states,
            defaults.max_search_states,
        ),
    ];
    let mut values = [0u64; 10];
    for (index, (key, value, maximum)) in fields.iter().enumerate() {
        let value = value.unwrap_or(*maximum as f64);
        if !is_safe_integer(value) || value <= 0.0 || value > *maximum as f64 {
            return Err(error(
                Code::InvalidResolverInput,
                format!(
                    "Dependency resolver limit {key} must be a positive safe integer no greater than its closed v1 maximum"
                ),
            ));
        }
        values[index] = value as u64;
    }
    Ok(DependencyResolverLimits {
        max_direct_dependencies: values[0],
        max_alias_lookups: values[1],
        max_catalog_calls: values[2],
        max_catalog_metadata_bytes: values[3],
        max_releases_per_package: values[4],
        max_packages: values[5],
        max_edges: values[6],
        max_constraints_per_package: values[7],
        max_conflict_bytes: values[8],
        max_search_states: values[9],
    })
}

fn snapshot_selection(
    selection: Option<&DependencySelectionPolicy>,
) -> Result<Option<DependencySelectionPolicy>, Fail> {
    match selection {
        None => Ok(None),
        Some(DependencySelectionPolicy::UpdateFullGraph) => {
            Ok(Some(DependencySelectionPolicy::UpdateFullGraph))
        }
        Some(DependencySelectionPolicy::UpdateTargetedFrozen { identifier }) => {
            if (!is_scoped_alias(identifier) && !is_canonical_ontology_iri(identifier))
                || !is_bounded_lockfile_scalar(identifier)
            {
                return Err(Fail::Resolution(
                    DependencyResolutionError::new(
                        Code::InvalidResolverInput,
                        "Dependency resolver selection must be one closed update policy",
                    )
                    .with_cause(ResolutionCause::Other("identifier".to_owned())),
                ));
            }
            Ok(Some(DependencySelectionPolicy::UpdateTargetedFrozen {
                identifier: identifier.clone(),
            }))
        }
    }
}

fn snapshot_manifest(
    manifest: &ManifestV1,
    maximum_dependencies: u64,
) -> Result<ManifestSnapshot, Fail> {
    let canonical_iri = &manifest.canonical_iri;
    let alias = &manifest.alias;
    if !is_canonical_ontology_iri(canonical_iri)
        || !is_bounded_lockfile_scalar(canonical_iri)
        || !is_scoped_alias(alias)
        || !is_bounded_lockfile_scalar(alias)
    {
        return Err(error(
            Code::InvalidResolverInput,
            "The normalized dependency manifest identity is invalid",
        ));
    }
    // A JavaScript record: a repeated key keeps its first position and its last value.
    let mut dependencies: Vec<(String, String)> = Vec::new();
    for (identifier, requested) in &manifest.dependencies {
        if let Some(existing) = dependencies.iter_mut().find(|(name, _)| name == identifier) {
            existing.1 = requested.clone();
        } else {
            dependencies.push((identifier.clone(), requested.clone()));
        }
    }
    if dependencies.len() as u64 > maximum_dependencies {
        return Err(error(
            Code::ResolutionLimit,
            "The direct dependency count exceeds the resolver bound",
        ));
    }
    dependencies.sort_by(|left, right| compare_utf16(&left.0, &right.0));
    for (identifier, requested) in &dependencies {
        if (!is_scoped_alias(identifier) && !is_canonical_ontology_iri(identifier))
            || !is_bounded_lockfile_scalar(identifier)
            || !is_bounded_lockfile_scalar(requested)
            || trim(requested) != requested
            || !is_supported_range(requested)
        {
            return Err(error(
                Code::InvalidResolverInput,
                format!("The authored dependency {identifier} is invalid"),
            ));
        }
    }
    if let Some(registry) = &manifest.registry
        && (!is_registry_origin(registry)
            || !is_bounded_lockfile_scalar(registry)
            || normalize_registry_origin(registry).as_deref() != Some(registry.as_str()))
    {
        return Err(error(
            Code::InvalidResolverInput,
            "The normalized registry origin is invalid",
        ));
    }
    Ok(ManifestSnapshot {
        canonical_iri: canonical_iri.clone(),
        alias: alias.clone(),
        registry: manifest.registry.clone(),
        dependencies,
    })
}

/// `validateAliasResolution` of a legacy catalog answer.
fn validate_alias_resolution(value: &JsonValue, alias: &str) -> Result<String, Fail> {
    let valid = (|| {
        let entries = value.as_object()?;
        let mut keys: Vec<&str> = entries.iter().map(|(key, _)| key.as_str()).collect();
        keys.sort_by(|a, b| compare_utf16(a, b));
        if keys != ["alias", "canonicalIri"] || value.get("alias")?.as_str()? != alias {
            return None;
        }
        let canonical_iri = value.get("canonicalIri")?.as_str()?;
        (is_canonical_ontology_iri(canonical_iri) && is_bounded_lockfile_scalar(canonical_iri))
            .then(|| canonical_iri.to_owned())
    })();
    valid.ok_or_else(|| {
        Fail::Resolution(
            DependencyResolutionError::new(
                Code::CatalogIncoherent,
                format!("The catalog returned an invalid identity for {alias}"),
            )
            .with_cause(ResolutionCause::Other("invalid alias identity".to_owned())),
        )
    })
}

/// `assertPlainJson`: a catalog value within the JSON node, depth and scalar bounds, without unsafe keys.
fn assert_plain_json(value: &JsonValue) -> Result<(), String> {
    let mut pending: Vec<(&JsonValue, usize)> = vec![(value, 1)];
    let mut nodes = 0usize;
    while let Some((candidate, depth)) = pending.pop() {
        nodes += 1;
        if nodes > MAX_YAML_NODES || depth > MAX_GRAPH_DEPTH {
            return Err("catalog JSON node or depth bound".to_owned());
        }
        match candidate {
            JsonValue::Null | JsonValue::Bool(_) => {}
            JsonValue::String(text) => {
                if !is_bounded_lockfile_scalar(text) {
                    return Err("catalog JSON scalar bound".to_owned());
                }
            }
            JsonValue::Number(number) => {
                if !number.is_finite() || (*number == 0.0 && number.is_sign_negative()) {
                    return Err("non-JSON, reused, or decorated object".to_owned());
                }
            }
            JsonValue::Array(items) => {
                if items.len() > MAX_YAML_NODES {
                    return Err("reused, decorated, or oversized array".to_owned());
                }
                for item in items.iter().rev() {
                    pending.push((item, depth + 1));
                }
            }
            JsonValue::Object(entries) => {
                if entries.len() > MAX_YAML_NODES {
                    return Err("catalog JSON object field bound".to_owned());
                }
                for (key, value) in entries.iter().rev() {
                    if key == "__proto__" || key == "constructor" || key == "prototype" {
                        return Err("unsafe key".to_owned());
                    }
                    pending.push((value, depth + 1));
                }
            }
        }
    }
    Ok(())
}

/// `validatePackageRecord`.
fn validate_package_record(
    value: &JsonValue,
    requested_iri: &str,
    maximum_dependencies: u64,
) -> Result<Release, Fail> {
    let checked = (|| -> Result<Release, ResolutionCause> {
        let other = |text: &str| ResolutionCause::Other(text.to_owned());
        let entries = value.as_object().ok_or_else(|| other("record shape"))?;
        let mut keys: Vec<&str> = entries.iter().map(|(key, _)| key.as_str()).collect();
        keys.sort_by(|a, b| compare_utf16(a, b));
        if keys != ["archiveSha256", "canonicalIri", "manifest", "version"] {
            return Err(other("record shape"));
        }
        let raw_manifest = value.get("manifest").expect("checked key");
        let (Some(raw_dependencies), Some(raw_files)) = (
            raw_manifest
                .as_object()
                .and(raw_manifest.get("dependencies")),
            raw_manifest.as_object().and(raw_manifest.get("files")),
        ) else {
            return Err(other("manifest collection shape"));
        };
        match (raw_dependencies.as_array(), raw_files.as_array()) {
            (Some(dependencies), Some(files))
                if dependencies.len() as u64 <= maximum_dependencies
                    && files.len() as u64 <= PACKAGE_CODEC_LIMITS.max_entries => {}
            _ => return Err(other("manifest collection bound")),
        }
        assert_plain_json(value).map_err(ResolutionCause::Other)?;
        let canonical_iri = value.get("canonicalIri").and_then(JsonValue::as_str);
        let version = value.get("version").and_then(JsonValue::as_str);
        let archive_sha256 = value.get("archiveSha256").and_then(JsonValue::as_str);
        let (Some(canonical_iri), Some(version), Some(archive_sha256)) =
            (canonical_iri, version, archive_sha256)
        else {
            return Err(other("record identity"));
        };
        if canonical_iri != requested_iri
            || semver::valid(version).is_none()
            || !is_sha256_hex(archive_sha256)
        {
            return Err(other("record identity"));
        }
        let encoded = format!("{}\n", raw_manifest.stringify_pretty(2));
        let manifest = decode_canonical_package_manifest(encoded.as_bytes()).map_err(|error| {
            ResolutionCause::PackageFormat {
                code: error.code.as_str().to_owned(),
                message: error.message,
            }
        })?;
        if manifest.canonical_iri != canonical_iri || manifest.version != version {
            return Err(other("manifest identity"));
        }
        let mut scalars = vec![
            manifest.canonical_iri.as_str(),
            manifest.version.as_str(),
            manifest.toolchain.validator.version.as_str(),
            manifest.toolchain.reasoner.version.as_str(),
        ];
        for dependency in &manifest.dependencies {
            scalars.extend([
                dependency.requested.as_str(),
                dependency.canonical_iri.as_str(),
                dependency.version.as_str(),
            ]);
        }
        if scalars
            .iter()
            .any(|scalar| !is_bounded_lockfile_scalar(scalar))
        {
            return Err(other("manifest scalar bound"));
        }
        Ok(Release {
            canonical_iri: canonical_iri.to_owned(),
            version: version.to_owned(),
            archive_sha256: archive_sha256.to_owned(),
            toolchain: LockToolchain {
                validator: LockToolRequirement {
                    version: manifest.toolchain.validator.version.clone(),
                    sha256: manifest.toolchain.validator.sha256.clone(),
                },
                reasoner: LockToolRequirement {
                    version: manifest.toolchain.reasoner.version.clone(),
                    sha256: manifest.toolchain.reasoner.sha256.clone(),
                },
            },
            dependencies: manifest
                .dependencies
                .iter()
                .map(|dependency| LockPackageEdge {
                    requested: dependency.requested.clone(),
                    canonical_iri: dependency.canonical_iri.clone(),
                    version: dependency.version.clone(),
                    archive_sha256: dependency.archive_sha256.clone(),
                })
                .collect(),
        })
    })();
    checked.map_err(|cause| {
        Fail::Resolution(
            DependencyResolutionError::new(
                Code::CatalogIncoherent,
                format!("The catalog returned an invalid published record for {requested_iri}"),
            )
            .with_cause(cause),
        )
    })
}

fn same_toolchain(left: &LockToolchain, right: &LockToolchain) -> bool {
    left.validator.version == right.validator.version
        && left.validator.sha256 == right.validator.sha256
        && left.reasoner.version == right.reasoner.version
        && left.reasoner.sha256 == right.reasoner.sha256
}

fn same_edges(left: &[LockPackageEdge], right: &[LockPackageEdge]) -> bool {
    left.len() == right.len()
        && left.iter().zip(right).all(|(edge, other)| {
            edge.requested == other.requested
                && edge.canonical_iri == other.canonical_iri
                && edge.version == other.version
                && edge.archive_sha256 == other.archive_sha256
        })
}

fn record_from_locked_node(node: &LockPackageNode, toolchain: &LockToolchain) -> Release {
    Release {
        canonical_iri: node.canonical_iri.clone(),
        version: node.version.clone(),
        archive_sha256: node.archive_sha256.clone(),
        dependencies: node.dependencies.clone(),
        toolchain: toolchain.clone(),
    }
}

fn record_matches_locked_node(
    record: &Release,
    node: &LockPackageNode,
    toolchain: &LockToolchain,
) -> bool {
    record.canonical_iri == node.canonical_iri
        && record.version == node.version
        && record.archive_sha256 == node.archive_sha256
        && same_toolchain(&record.toolchain, toolchain)
        && same_edges(&record.dependencies, &node.dependencies)
}

fn same_locked_node(left: Option<&LockPackageNode>, right: Option<&LockPackageNode>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => {
            left.canonical_iri == right.canonical_iri
                && left.version == right.version
                && left.archive_sha256 == right.archive_sha256
                && same_edges(&left.dependencies, &right.dependencies)
        }
        _ => false,
    }
}

fn satisfies_constraints(record: &Release, constraints: &[Constraint]) -> bool {
    constraints.iter().all(|constraint| {
        satisfies_range(&record.version, &constraint.requested)
            && constraint
                .exact_version
                .as_ref()
                .is_none_or(|version| *version == record.version)
            && constraint
                .exact_digest
                .as_ref()
                .is_none_or(|digest| *digest == record.archive_sha256)
    })
}

fn source_fields(source: &DependencyConstraintSource) -> Vec<&str> {
    match source {
        DependencyConstraintSource::Root { identifier } => vec!["root", identifier],
        DependencyConstraintSource::PackageEdge {
            from_canonical_iri,
            from_version,
        } => vec!["package-edge", from_canonical_iri, from_version],
    }
}

/// `conflictDetails`.
fn conflict_details(canonical_iri: &str, constraints: &[Constraint]) -> DependencyConflictDetails {
    let compare =
        |left: &DependencyConflictConstraint, right: &DependencyConflictConstraint| -> Ordering {
            let left_fields = source_fields(&left.source);
            let right_fields = source_fields(&right.source);
            let mut fields: Vec<(&str, &str)> = left_fields
                .iter()
                .enumerate()
                .map(|(index, field)| (*field, right_fields.get(index).copied().unwrap_or("")))
                .collect();
            fields.push((&left.requested, &right.requested));
            fields.push((
                left.exact_version.as_deref().unwrap_or(""),
                right.exact_version.as_deref().unwrap_or(""),
            ));
            fields.push((
                left.archive_sha256.as_deref().unwrap_or(""),
                right.archive_sha256.as_deref().unwrap_or(""),
            ));
            for (left, right) in fields {
                let compared = compare_utf16(left, right);
                if compared != Ordering::Equal {
                    return compared;
                }
            }
            Ordering::Equal
        };
    let mut values: Vec<DependencyConflictConstraint> = constraints
        .iter()
        .map(|constraint| DependencyConflictConstraint {
            source: constraint.source.clone(),
            requested: constraint.requested.clone(),
            exact_version: constraint.exact_version.clone(),
            archive_sha256: constraint.exact_digest.clone(),
        })
        .collect();
    values.sort_by(compare);
    DependencyConflictDetails {
        canonical_iri: canonical_iri.to_owned(),
        depth: constraints
            .iter()
            .map(|constraint| constraint.depth)
            .max()
            .unwrap_or(0),
        constraints: values,
    }
}

/// `compareConflicts`.
fn compare_conflicts(
    left: &DependencyConflictDetails,
    right: &DependencyConflictDetails,
) -> Ordering {
    let identity = compare_utf16(&left.canonical_iri, &right.canonical_iri);
    if identity != Ordering::Equal {
        return identity;
    }
    for (left_constraint, right_constraint) in left.constraints.iter().zip(&right.constraints) {
        let parts = |source: &DependencyConstraintSource| -> (String, String, String) {
            match source {
                DependencyConstraintSource::Root { identifier } => {
                    ("root".to_owned(), identifier.clone(), String::new())
                }
                DependencyConstraintSource::PackageEdge {
                    from_canonical_iri,
                    from_version,
                } => (
                    "package-edge".to_owned(),
                    from_canonical_iri.clone(),
                    from_version.clone(),
                ),
            }
        };
        let (left_kind, left_from, left_version) = parts(&left_constraint.source);
        let (right_kind, right_from, right_version) = parts(&right_constraint.source);
        let fields = [
            (left_kind.as_str(), right_kind.as_str()),
            (left_from.as_str(), right_from.as_str()),
            (left_version.as_str(), right_version.as_str()),
            (
                left_constraint.requested.as_str(),
                right_constraint.requested.as_str(),
            ),
            (
                left_constraint.exact_version.as_deref().unwrap_or(""),
                right_constraint.exact_version.as_deref().unwrap_or(""),
            ),
            (
                left_constraint.archive_sha256.as_deref().unwrap_or(""),
                right_constraint.archive_sha256.as_deref().unwrap_or(""),
            ),
        ];
        for (left_field, right_field) in fields {
            let compared = compare_utf16(left_field, right_field);
            if compared != Ordering::Equal {
                return compared;
            }
        }
    }
    left.constraints.len().cmp(&right.constraints.len())
}

/// `versionList`: up to five versions, oldest first.
fn version_list(versions: &[String]) -> String {
    let mut sorted = versions.to_vec();
    sorted.sort_by(|left, right| compare_releases(right, left));
    sorted.truncate(5);
    sorted.join(", ")
}

fn toolchain_refusal(
    canonical_iri: &str,
    releases: &[Rc<Release>],
    compatible: &[Rc<Release>],
    constraints: &[Constraint],
    toolchain: &LockToolchain,
) -> Option<DependencyResolutionError> {
    let current = format!(
        "reasoner {}, validator {}",
        toolchain.reasoner.version, toolchain.validator.version
    );
    if compatible.is_empty() {
        return Some(DependencyResolutionError::new(
            Code::ToolchainIncompatible,
            format!(
                "No release of {canonical_iri} was published under the current Erden toolchain ({current}); the dependency must be republished as a new version under the current toolchain before it can be installed, because a published version cannot be replaced"
            ),
        ));
    }
    let earlier: Vec<String> = releases
        .iter()
        .filter(|release| {
            !same_toolchain(&release.toolchain, toolchain)
                && satisfies_constraints(release, constraints)
        })
        .map(|release| release.version.clone())
        .collect();
    if earlier.is_empty()
        || compatible
            .iter()
            .any(|release| satisfies_constraints(release, constraints))
    {
        return None;
    }
    let compatible_versions: Vec<String> = compatible
        .iter()
        .map(|release| release.version.clone())
        .collect();
    Some(DependencyResolutionError::new(
        Code::ToolchainIncompatible,
        format!(
            "Only releases of {canonical_iri} published under an earlier Erden toolchain ({}) meet its requirements; the current toolchain ({current}) has {}, so widen the requirement to a version published under it",
            version_list(&earlier),
            version_list(&compatible_versions)
        ),
    ))
}

fn version_conflict(canonical_iri: &str, constraints: &[Constraint]) -> DependencyResolutionError {
    let conflict = conflict_details(canonical_iri, constraints);
    let mut error = DependencyResolutionError::new(
        Code::VersionConflict,
        format!(
            "No one-version dependency solution exists for {canonical_iri} with {} contributing constraints",
            conflict.constraints.len()
        ),
    );
    error.conflict = Some(conflict);
    error
}

fn branch_error(
    canonical_iri: &str,
    errors: Vec<DependencyResolutionError>,
    constraints: &[Constraint],
) -> DependencyResolutionError {
    let priorities = [
        Code::DependencyCycle,
        Code::SelfDependency,
        Code::VersionConflict,
        Code::MissingVersion,
        Code::ToolchainIncompatible,
    ];
    for code in priorities {
        let mut matching: Vec<&DependencyResolutionError> =
            errors.iter().filter(|error| error.code == code).collect();
        if matching.is_empty() {
            continue;
        }
        if code != Code::VersionConflict {
            return matching[0].clone();
        }
        matching.sort_by(|left, right| match (&left.conflict, &right.conflict) {
            (Some(left), Some(right)) => {
                if left.depth != right.depth {
                    right.depth.cmp(&left.depth)
                } else {
                    compare_conflicts(left, right)
                }
            }
            (None, _) => Ordering::Greater,
            (_, None) => Ordering::Less,
        });
        return matching[0].clone();
    }
    version_conflict(canonical_iri, constraints)
}

/// The cycle evidence of `cycleAt`.
struct CycleEvidence {
    at: String,
    length: usize,
    path: Option<String>,
}

fn cycle_at(selected: &HashMap<String, Rc<Release>>) -> Option<CycleEvidence> {
    let mut complete: HashSet<String> = HashSet::new();
    let mut roots: Vec<&String> = selected.keys().collect();
    roots.sort_by(|a, b| compare_utf16(a, b));
    for root in roots {
        if complete.contains(root) {
            continue;
        }
        let mut active: HashSet<String> = HashSet::from([root.clone()]);
        let mut stack: Vec<(String, usize)> = vec![(root.clone(), 0)];
        while let Some(frame) = stack.last_mut() {
            let edges: &[LockPackageEdge] = selected
                .get(&frame.0)
                .map(|release| release.dependencies.as_slice())
                .unwrap_or(&[]);
            while frame.1 < edges.len() && !selected.contains_key(&edges[frame.1].canonical_iri) {
                frame.1 += 1;
            }
            let Some(edge) = edges.get(frame.1) else {
                let (finished, _) = stack.pop().expect("frame");
                active.remove(&finished);
                complete.insert(finished);
                continue;
            };
            frame.1 += 1;
            let target = edge.canonical_iri.clone();
            if active.contains(&target) {
                let start = stack
                    .iter()
                    .position(|(iri, _)| *iri == target)
                    .unwrap_or(0);
                let length = stack.len() - start;
                let mut path_bytes = 0usize;
                for (iri, _) in &stack[start..] {
                    path_bytes += iri.len() + 4;
                    if path_bytes > MAX_RESOLUTION_MESSAGE_BYTES {
                        break;
                    }
                }
                path_bytes += target.len();
                let candidate = (path_bytes <= MAX_RESOLUTION_MESSAGE_BYTES).then(|| {
                    let mut parts: Vec<&str> =
                        stack[start..].iter().map(|(iri, _)| iri.as_str()).collect();
                    parts.push(&target);
                    parts.join(" -> ")
                });
                let path = candidate.filter(|path| {
                    format!("The selected package graph cycles ({length} edges): {path}").len()
                        <= MAX_RESOLUTION_MESSAGE_BYTES
                });
                return Some(CycleEvidence {
                    at: target,
                    length,
                    path,
                });
            }
            if !complete.contains(&target) {
                active.insert(target.clone());
                stack.push((target, 0));
            }
        }
    }
    None
}

fn projection_sha256(
    manifest: &ManifestSnapshot,
    registry_origin: Option<&String>,
) -> Result<String, Fail> {
    manifest_dependency_projection_sha256(&ProjectionInput {
        canonical_iri: manifest.canonical_iri.clone(),
        alias: manifest.alias.clone(),
        registry_origin: registry_origin.cloned(),
        dependencies: manifest.dependencies.clone(),
    })
    .map_err(|error| Fail::Foreign(ResolutionCause::Lockfile(error)))
}

fn build_lock(
    manifest: &ManifestSnapshot,
    toolchain: &LockToolchain,
    direct: &[DirectIdentity],
    selected: &HashMap<String, Rc<Release>>,
) -> Result<LockfileV1, Fail> {
    let registry_origin = if direct.is_empty() {
        None
    } else {
        manifest.registry.clone()
    };
    let mut direct_dependencies = Vec::with_capacity(direct.len());
    for dependency in direct {
        let Some(record) = selected.get(&dependency.canonical_iri) else {
            return Err(error(
                Code::VersionConflict,
                "The dependency solution is incomplete",
            ));
        };
        direct_dependencies.push(LockDirectDependency {
            identifier: dependency.identifier.clone(),
            requested: dependency.requested.clone(),
            canonical_iri: dependency.canonical_iri.clone(),
            version: record.version.clone(),
            archive_sha256: record.archive_sha256.clone(),
        });
    }
    let alias_mappings: Vec<LockAliasMapping> = direct_dependencies
        .iter()
        .filter(|dependency| is_scoped_alias(&dependency.identifier))
        .map(|dependency| LockAliasMapping {
            alias: dependency.identifier.clone(),
            canonical_iri: dependency.canonical_iri.clone(),
        })
        .collect();
    let mut records: Vec<&Rc<Release>> = selected.values().collect();
    records.sort_by(|left, right| compare_utf16(&left.canonical_iri, &right.canonical_iri));
    let packages: Vec<LockPackageNode> = records
        .into_iter()
        .map(|record| {
            let mut dependencies = record.dependencies.clone();
            dependencies
                .sort_by(|left, right| compare_utf16(&left.canonical_iri, &right.canonical_iri));
            LockPackageNode {
                canonical_iri: record.canonical_iri.clone(),
                version: record.version.clone(),
                archive_sha256: record.archive_sha256.clone(),
                dependencies,
            }
        })
        .collect();
    let manifest_dependency_sha256 = projection_sha256(manifest, registry_origin.as_ref())?;
    let counts = LockCounts {
        direct_dependencies: direct_dependencies.len() as u64,
        alias_mappings: alias_mappings.len() as u64,
        packages: packages.len() as u64,
        edges: packages
            .iter()
            .map(|node| node.dependencies.len() as u64)
            .sum(),
    };
    let lock = LockfileV1 {
        registry_origin,
        manifest_dependency_sha256,
        root: LockRoot {
            canonical_iri: manifest.canonical_iri.clone(),
            alias: manifest.alias.clone(),
        },
        direct_dependencies,
        alias_mappings,
        packages,
        toolchain: toolchain.clone(),
        counts,
    };
    decode_lockfile_value(lock).map_err(|cause| {
        Fail::Resolution(
            DependencyResolutionError::new(
                Code::ResolutionInvariant,
                "The dependency solution could not be represented by the closed lockfile contract",
            )
            .with_cause(ResolutionCause::Lockfile(cause)),
        )
    })
}

fn resolved_result(lock: LockfileV1) -> Result<ResolvedDependencies, Fail> {
    match serialize_lockfile(&lock) {
        Ok(lockfile_text) => Ok(ResolvedDependencies {
            lock,
            lockfile_text,
        }),
        Err(cause) => Err(Fail::Resolution(
            DependencyResolutionError::new(
                Code::ResolutionInvariant,
                "The dependency solution could not be serialized by the closed lockfile contract",
            )
            .with_cause(ResolutionCause::Lockfile(cause)),
        )),
    }
}

struct TargetedClosure {
    target: LockPackageNode,
    frozen: HashSet<String>,
}

fn frozen_closure_for_target(lock: &LockfileV1, identifier: &str) -> Result<TargetedClosure, Fail> {
    let Some(direct) = lock
        .direct_dependencies
        .iter()
        .find(|candidate| candidate.identifier == identifier)
    else {
        return Err(error(
            Code::InvalidResolverInput,
            "The targeted update identifier is not one exact authored dependency",
        ));
    };
    let nodes: HashMap<&str, &LockPackageNode> = lock
        .packages
        .iter()
        .map(|node| (node.canonical_iri.as_str(), node))
        .collect();
    let Some(target) = nodes.get(direct.canonical_iri.as_str()) else {
        return Err(error(
            Code::ResolutionInvariant,
            "The targeted update lock graph is incomplete",
        ));
    };
    let mut frozen: HashSet<String> = HashSet::new();
    let mut pending: Vec<String> = lock
        .direct_dependencies
        .iter()
        .filter(|candidate| candidate.identifier != identifier)
        .map(|candidate| candidate.canonical_iri.clone())
        .collect();
    pending.sort_by(|a, b| compare_utf16(a, b));
    pending.reverse();
    while let Some(canonical_iri) = pending.pop() {
        if frozen.contains(&canonical_iri) {
            continue;
        }
        let Some(node) = nodes.get(canonical_iri.as_str()) else {
            return Err(error(
                Code::ResolutionInvariant,
                "The targeted update lock graph is incomplete",
            ));
        };
        frozen.insert(canonical_iri);
        let mut edges: Vec<&LockPackageEdge> = node.dependencies.iter().collect();
        edges.sort_by(|left, right| compare_utf16(&left.canonical_iri, &right.canonical_iri));
        for edge in edges.into_iter().rev() {
            pending.push(edge.canonical_iri.clone());
        }
    }
    Ok(TargetedClosure {
        target: (*target).clone(),
        frozen,
    })
}

struct Graph {
    selected: HashMap<String, Rc<Release>>,
    constraints: HashMap<String, Vec<Constraint>>,
    selected_edge_count: u64,
}

struct Resolution<'s> {
    source: RegistrySource<'s>,
    limits: DependencyResolverLimits,
    registry_origin: String,
    manifest_canonical_iri: String,
    toolchain: LockToolchain,
    current_nodes: HashMap<String, LockPackageNode>,
    catalog_calls: u64,
    catalog_metadata_bytes: u64,
    release_cache: HashMap<String, Rc<Vec<Rc<Release>>>>,
    search_states: u64,
    initial_constraints: HashMap<String, Vec<Constraint>>,
}

/// `addConstraint`.
fn add_constraint(
    constraints: &mut HashMap<String, Vec<Constraint>>,
    canonical_iri: &str,
    constraint: Constraint,
    maximum_constraints: u64,
    maximum_conflict_bytes: u64,
) -> Result<(), Fail> {
    let values = constraints
        .get(canonical_iri)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if values.len() as u64 >= maximum_constraints {
        return Err(error(
            Code::ResolutionLimit,
            format!("The dependency constraint fan-in bound was exhausted for {canonical_iri}"),
        ));
    }
    let mut prospective = values.to_vec();
    prospective.push(constraint.clone());
    if conflict_details(canonical_iri, &prospective)
        .to_json()
        .len() as u64
        > maximum_conflict_bytes
    {
        return Err(error(
            Code::ResolutionLimit,
            format!(
                "The dependency conflict evidence byte bound was exhausted for {canonical_iri}"
            ),
        ));
    }
    constraints
        .entry(canonical_iri.to_owned())
        .or_default()
        .push(constraint);
    Ok(())
}

impl Resolution<'_> {
    /// `callRemote`: counts the call against its bound, then maps a non-resolution failure to `catalog-failure`.
    fn call_remote<A>(&mut self, operation: impl FnOnce() -> Result<A, Fail>) -> Result<A, Fail> {
        self.catalog_calls += 1;
        if self.catalog_calls > self.limits.max_catalog_calls {
            return Err(error(
                Code::SearchExhausted,
                "The dependency catalog call bound was exhausted",
            ));
        }
        operation().map_err(|failure| match failure {
            Fail::Resolution(error) => Fail::Resolution(error),
            Fail::Foreign(cause) => Fail::Resolution(
                DependencyResolutionError::new(
                    Code::CatalogFailure,
                    "The dependency catalog operation failed",
                )
                .with_cause(cause),
            ),
        })
    }

    fn account_release(&mut self, release: &Release) -> Result<(), Fail> {
        let encoded = encode_registry_index_release(&RegistryIndexRelease {
            version: release.version.clone(),
            archive_sha256: release.archive_sha256.clone(),
            toolchain: release.toolchain.clone(),
            dependencies: release.dependencies.clone(),
        })
        .map_err(|error| Fail::Foreign(ResolutionCause::ReleaseIndex(error)))?;
        self.catalog_metadata_bytes += encoded.len() as u64;
        if self.catalog_metadata_bytes > self.limits.max_catalog_metadata_bytes {
            return Err(error(
                Code::ResolutionLimit,
                "The compact registry metadata byte bound was exhausted",
            ));
        }
        Ok(())
    }

    fn resolve_alias(&mut self, identifier: &str) -> Result<Option<String>, Fail> {
        let registry_origin = self.registry_origin.clone();
        match self.source {
            RegistrySource::LegacyCatalog(catalog) => {
                let result = self.call_remote(|| {
                    catalog
                        .resolve_alias(&registry_origin, identifier)
                        .map_err(|cause| Fail::Foreign(ResolutionCause::Registry(cause)))
                })?;
                match result {
                    None | Some(JsonValue::Null) => Ok(None),
                    Some(value) => validate_alias_resolution(&value, identifier).map(Some),
                }
            }
            RegistrySource::ReleaseIndex(index) => self.call_remote(|| {
                let raw = index
                    .resolve_alias(&registry_origin, identifier)
                    .map_err(|cause| Fail::Foreign(ResolutionCause::Registry(cause)))?;
                let raw = match raw {
                    None | Some(JsonValue::Null) => return Ok(None),
                    Some(raw) => raw,
                };
                let decoded = decode_registry_alias_resolution(&raw)
                    .map_err(|cause| Fail::Foreign(ResolutionCause::ReleaseIndex(cause)))?;
                if decoded.registry_origin != registry_origin || decoded.alias != identifier {
                    return Err(error(
                        Code::CatalogIncoherent,
                        format!("The release index returned an invalid identity for {identifier}"),
                    ));
                }
                Ok(Some(decoded.canonical_iri))
            }),
        }
    }

    fn releases_for(&mut self, canonical_iri: &str) -> Result<Rc<Vec<Rc<Release>>>, Fail> {
        if let Some(cached) = self.release_cache.get(canonical_iri) {
            return Ok(Rc::clone(cached));
        }
        let registry_origin = self.registry_origin.clone();
        let mut releases: Vec<Release> = Vec::new();
        match self.source {
            RegistrySource::LegacyCatalog(catalog) => {
                let raw = self.call_remote(|| {
                    catalog
                        .list_published(&registry_origin, canonical_iri)
                        .map_err(|cause| Fail::Foreign(ResolutionCause::Registry(cause)))
                })?;
                let values = match &raw {
                    JsonValue::Array(items)
                        if items.len() as u64 <= self.limits.max_releases_per_package =>
                    {
                        items
                    }
                    _ => {
                        return Err(Fail::Resolution(
                            DependencyResolutionError::new(
                                Code::CatalogIncoherent,
                                format!(
                                    "The catalog release set for {canonical_iri} is not one closed dense release array"
                                ),
                            )
                            .with_cause(ResolutionCause::Other("not a plain array".to_owned())),
                        ));
                    }
                };
                for value in values {
                    releases.push(validate_package_record(
                        value,
                        canonical_iri,
                        self.limits.max_edges,
                    )?);
                }
                for release in &releases {
                    self.account_release(release)?;
                }
            }
            RegistrySource::ReleaseIndex(index) => {
                let mut cursor: Option<String> = None;
                let mut expected_ordinal: u64 = 0;
                let mut expected_watermark: Option<String> = None;
                let mut expected_release_count: Option<u64> = None;
                let mut prior_version: Option<String> = None;
                let mut observed_cursors: HashSet<String> = HashSet::new();
                loop {
                    if expected_ordinal as f64 >= index_limits::MAX_PAGES {
                        return Err(error(
                            Code::ResolutionLimit,
                            "The registry release-index page bound was exhausted",
                        ));
                    }
                    let current_cursor = cursor.clone();
                    let raw_page = self.call_remote(|| {
                        index
                            .list_page(&registry_origin, canonical_iri, current_cursor.as_deref())
                            .map_err(|cause| Fail::Foreign(ResolutionCause::Registry(cause)))
                    })?;
                    let raw_page = match raw_page {
                        None | Some(JsonValue::Null) => {
                            if cursor.is_none() {
                                break;
                            }
                            return Err(error(
                                Code::CatalogIncoherent,
                                "The registry release index disappeared during pagination",
                            ));
                        }
                        Some(raw) => raw,
                    };
                    let page = decode_registry_release_index_page(&raw_page).map_err(|cause| {
                        Fail::Resolution(
                            DependencyResolutionError::new(
                                Code::CatalogIncoherent,
                                "The registry returned an invalid compact release-index page",
                            )
                            .with_cause(ResolutionCause::ReleaseIndex(cause)),
                        )
                    })?;
                    if page.registry_origin != registry_origin
                        || page.canonical_iri != canonical_iri
                        || page.page_ordinal != expected_ordinal
                        || expected_watermark
                            .as_ref()
                            .is_some_and(|watermark| *watermark != page.watermark)
                        || expected_release_count.is_some_and(|count| count != page.release_count)
                    {
                        return Err(error(
                            Code::CatalogIncoherent,
                            "The registry release-index page context changed",
                        ));
                    }
                    expected_watermark.get_or_insert_with(|| page.watermark.clone());
                    expected_release_count.get_or_insert(page.release_count);
                    let total = (releases.len() + page.releases.len()) as u64;
                    if total > self.limits.max_releases_per_package || total > page.release_count {
                        return Err(error(
                            Code::ResolutionLimit,
                            "The registry release history exceeds the resolver bound",
                        ));
                    }
                    for release in page.releases {
                        let compact = Release {
                            canonical_iri: canonical_iri.to_owned(),
                            version: release.version,
                            archive_sha256: release.archive_sha256,
                            toolchain: release.toolchain,
                            dependencies: release.dependencies,
                        };
                        if let Some(prior) = &prior_version
                            && compare_releases(prior, &compact.version) != Ordering::Less
                        {
                            return Err(error(
                                Code::CatalogIncoherent,
                                "The registry release-index pages overlap or do not progress",
                            ));
                        }
                        self.account_release(&compact)?;
                        prior_version = Some(compact.version.clone());
                        releases.push(compact);
                    }
                    let Some(next_cursor) = page.next_cursor else {
                        if releases.len() as u64 != page.release_count {
                            return Err(error(
                                Code::CatalogIncoherent,
                                "The registry release-index count does not match its terminal page",
                            ));
                        }
                        break;
                    };
                    if cursor.as_ref() == Some(&next_cursor)
                        || observed_cursors.contains(&next_cursor)
                    {
                        return Err(error(
                            Code::CatalogIncoherent,
                            "The registry release-index cursor repeated",
                        ));
                    }
                    observed_cursors.insert(next_cursor.clone());
                    cursor = Some(next_cursor);
                    expected_ordinal += 1;
                }
            }
        }
        if let Some(current) = self.current_nodes.get(canonical_iri) {
            let mut current_published = false;
            for release in &releases {
                if release.version != current.version {
                    continue;
                }
                if !record_matches_locked_node(release, current, &self.toolchain) {
                    return Err(error(
                        Code::CatalogIdentityMismatch,
                        format!(
                            "The catalog changed the authenticated identity of {canonical_iri} at {}",
                            current.version
                        ),
                    ));
                }
                current_published = true;
            }
            if !current_published {
                releases.push(record_from_locked_node(current, &self.toolchain));
            }
        }
        releases.sort_by(|left, right| compare_releases(&left.version, &right.version));
        let mut seen: HashSet<&str> = HashSet::new();
        for release in &releases {
            if !seen.insert(&release.version) {
                return Err(error(
                    Code::CatalogIncoherent,
                    format!(
                        "The catalog returned duplicate release {} for {canonical_iri}",
                        release.version
                    ),
                ));
            }
        }
        let frozen = Rc::new(releases.into_iter().map(Rc::new).collect::<Vec<_>>());
        self.release_cache
            .insert(canonical_iri.to_owned(), Rc::clone(&frozen));
        Ok(frozen)
    }

    fn solve_graph(
        &mut self,
        frozen: &HashSet<String>,
    ) -> Result<HashMap<String, Rc<Release>>, Fail> {
        let mut graph = Graph {
            selected: HashMap::new(),
            constraints: self.initial_constraints.clone(),
            selected_edge_count: 0,
        };
        self.solve(&mut graph, frozen)
    }

    fn solve(
        &mut self,
        graph: &mut Graph,
        frozen: &HashSet<String>,
    ) -> Result<HashMap<String, Rc<Release>>, Fail> {
        let canonical_iri = graph
            .constraints
            .keys()
            .filter(|iri| !graph.selected.contains_key(*iri))
            .min_by(|left, right| compare_utf16(left, right))
            .cloned();
        let Some(canonical_iri) = canonical_iri else {
            if let Some(cycle) = cycle_at(&graph.selected) {
                return Err(error(
                    Code::DependencyCycle,
                    match cycle.path {
                        None => format!(
                            "The selected package graph contains a cycle at {} with {} edges",
                            cycle.at, cycle.length
                        ),
                        Some(path) => {
                            format!(
                                "The selected package graph cycles ({} edges): {path}",
                                cycle.length
                            )
                        }
                    },
                ));
            }
            return Ok(graph.selected.clone());
        };
        let constraints = graph
            .constraints
            .get(&canonical_iri)
            .cloned()
            .unwrap_or_default();
        let releases = self.releases_for(&canonical_iri)?;
        if releases.is_empty() {
            return Err(error(
                Code::MissingVersion,
                format!("No published versions exist for {canonical_iri}"),
            ));
        }
        let current = self.current_nodes.get(&canonical_iri).cloned();
        let current_record = current
            .as_ref()
            .map(|node| record_from_locked_node(node, &self.toolchain));
        let compatible: Vec<Rc<Release>> = releases
            .iter()
            .filter(|release| same_toolchain(&release.toolchain, &self.toolchain))
            .cloned()
            .collect();
        let candidates: Vec<Rc<Release>> = compatible
            .iter()
            .filter(|release| {
                satisfies_constraints(release, &constraints)
                    && current_record.as_ref().is_none_or(|record| {
                        compare_releases(&release.version, &record.version) != Ordering::Greater
                    })
                    && (!frozen.contains(&canonical_iri)
                        || current.as_ref().is_some_and(|node| {
                            record_matches_locked_node(release, node, &self.toolchain)
                        }))
            })
            .cloned()
            .collect();
        if candidates.is_empty() {
            return Err(Fail::Resolution(
                toolchain_refusal(
                    &canonical_iri,
                    &releases,
                    &compatible,
                    &constraints,
                    &self.toolchain,
                )
                .unwrap_or_else(|| version_conflict(&canonical_iri, &constraints)),
            ));
        }
        let mut errors: Vec<DependencyResolutionError> = Vec::new();
        for candidate in candidates {
            self.search_states += 1;
            if self.search_states > self.limits.max_search_states {
                return Err(error(
                    Code::SearchExhausted,
                    "The deterministic dependency search bound was exhausted",
                ));
            }
            if graph.selected.len() as u64 + 1 > self.limits.max_packages {
                return Err(error(
                    Code::SearchExhausted,
                    "The dependency package count exceeds the resolver bound",
                ));
            }
            if graph.selected_edge_count + candidate.dependencies.len() as u64
                > self.limits.max_edges
            {
                return Err(error(
                    Code::SearchExhausted,
                    "The dependency edge count exceeds the resolver bound",
                ));
            }
            let candidate_depth = constraints
                .iter()
                .map(|constraint| constraint.depth)
                .max()
                .unwrap_or(0)
                + 1;
            let previous_edge_count = graph.selected_edge_count;
            let mut touched: Vec<String> = Vec::new();
            graph
                .selected
                .insert(canonical_iri.clone(), Rc::clone(&candidate));
            graph.selected_edge_count += candidate.dependencies.len() as u64;
            let outcome = self.try_candidate(
                graph,
                frozen,
                &canonical_iri,
                &candidate,
                candidate_depth,
                &mut touched,
            );
            for touched_iri in touched.iter().rev() {
                if let Some(values) = graph.constraints.get_mut(touched_iri) {
                    values.pop();
                    if values.is_empty() {
                        graph.constraints.remove(touched_iri);
                    }
                }
            }
            graph.selected_edge_count = previous_edge_count;
            graph.selected.remove(&canonical_iri);
            match outcome {
                Ok(Ok(solution)) => return Ok(solution),
                Ok(Err(failure)) => errors.push(failure),
                Err(Fail::Resolution(failure)) => {
                    if matches!(
                        failure.code,
                        Code::SearchExhausted
                            | Code::ResolutionLimit
                            | Code::CatalogFailure
                            | Code::CatalogIncoherent
                            | Code::CatalogIdentityMismatch
                            | Code::ResolutionInvariant
                    ) {
                        return Err(Fail::Resolution(failure));
                    }
                    errors.push(failure);
                }
                Err(foreign) => return Err(foreign),
            }
        }
        Err(Fail::Resolution(branch_error(
            &canonical_iri,
            errors,
            &constraints,
        )))
    }

    /// The `try` block of one candidate: its edges as constraints, the selected packages they touch rechecked, then the
    /// rest of the search. `Ok(Err(..))` is a candidate failure that the loop records and moves past.
    #[allow(clippy::type_complexity)]
    fn try_candidate(
        &mut self,
        graph: &mut Graph,
        frozen: &HashSet<String>,
        canonical_iri: &str,
        candidate: &Release,
        candidate_depth: u64,
        touched: &mut Vec<String>,
    ) -> Result<Result<HashMap<String, Rc<Release>>, DependencyResolutionError>, Fail> {
        let mut candidate_failure: Option<DependencyResolutionError> = None;
        for edge in &candidate.dependencies {
            if edge.canonical_iri == canonical_iri {
                candidate_failure = Some(DependencyResolutionError::new(
                    Code::SelfDependency,
                    format!("Package {canonical_iri} cannot depend on itself"),
                ));
                break;
            }
            if edge.canonical_iri == self.manifest_canonical_iri {
                candidate_failure = Some(DependencyResolutionError::new(
                    Code::SelfDependency,
                    format!("Package {canonical_iri} depends on the root project"),
                ));
                break;
            }
            add_constraint(
                &mut graph.constraints,
                &edge.canonical_iri,
                Constraint {
                    requested: edge.requested.clone(),
                    exact_version: Some(edge.version.clone()),
                    exact_digest: Some(edge.archive_sha256.clone()),
                    source: DependencyConstraintSource::PackageEdge {
                        from_canonical_iri: canonical_iri.to_owned(),
                        from_version: candidate.version.clone(),
                    },
                    depth: candidate_depth,
                },
                self.limits.max_constraints_per_package,
                self.limits.max_conflict_bytes,
            )?;
            touched.push(edge.canonical_iri.clone());
        }
        if candidate_failure.is_none() {
            for touched_iri in touched.iter() {
                let touched_constraints = graph
                    .constraints
                    .get(touched_iri)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                if let Some(record) = graph.selected.get(touched_iri)
                    && !satisfies_constraints(record, touched_constraints)
                {
                    candidate_failure = Some(version_conflict(touched_iri, touched_constraints));
                    break;
                }
            }
        }
        if let Some(failure) = candidate_failure {
            return Ok(Err(failure));
        }
        self.solve(graph, frozen).map(Ok)
    }
}

fn resolve_with_registry(
    input: ResolveDependenciesInput<'_>,
    source: RegistrySource<'_>,
) -> Result<ResolvedDependencies, Fail> {
    let limits = normalize_limits(&input.limits)?;
    let manifest = snapshot_manifest(input.manifest, limits.max_direct_dependencies)?;
    decode_lock_toolchain(input.toolchain)
        .map_err(|error| Fail::Foreign(ResolutionCause::Lockfile(error)))?;
    let toolchain = input.toolchain.clone();
    let existing_lock = match input.existing_lock {
        None => None,
        Some(lock) => Some(
            decode_lockfile_value(lock.clone())
                .map_err(|error| Fail::Foreign(ResolutionCause::Lockfile(error)))?,
        ),
    };
    let selection = snapshot_selection(input.selection)?;
    if selection.is_some() {
        let Some(existing) = &existing_lock else {
            return Err(error(
                Code::InvalidResolverInput,
                "Update selection requires one authenticated existing lock",
            ));
        };
        let registry_origin = if manifest.dependencies.is_empty() {
            None
        } else {
            manifest.registry.clone()
        };
        let projection = projection_sha256(&manifest, registry_origin.as_ref())?;
        if existing.root.canonical_iri != manifest.canonical_iri
            || existing.root.alias != manifest.alias
            || existing.registry_origin != registry_origin
            || existing.manifest_dependency_sha256 != projection
            || !same_toolchain(&existing.toolchain, &toolchain)
        {
            return Err(error(
                Code::ExistingLockMismatch,
                "Update selection requires a manifest- and toolchain-consistent existing lock",
            ));
        }
    }
    if manifest.dependencies.is_empty() {
        if matches!(
            selection,
            Some(DependencySelectionPolicy::UpdateTargetedFrozen { .. })
        ) {
            return Err(error(
                Code::InvalidResolverInput,
                "The targeted update identifier is not one exact authored dependency",
            ));
        }
        let lock = build_lock(&manifest, &toolchain, &[], &HashMap::new())?;
        return resolved_result(lock);
    }
    if manifest.dependencies.len() as u64 > limits.max_direct_dependencies {
        return Err(error(
            Code::SearchExhausted,
            "The direct dependency count exceeds the resolver bound",
        ));
    }
    let Some(registry_origin) = manifest.registry.clone() else {
        return Err(error(
            Code::RegistryRequired,
            "A registry origin is required to resolve manifest dependencies",
        ));
    };
    if let Some(existing) = &existing_lock
        && let Some(previous) = &existing.registry_origin
        && *previous != registry_origin
    {
        return Err(error(
            Code::ExistingLockMismatch,
            format!(
                "erden.lock was resolved against registry {previous}, but the manifest now names {registry_origin}; delete erden.lock and run the command again to resolve against the new registry"
            ),
        ));
    }
    let current_nodes: HashMap<String, LockPackageNode> = match (&selection, &existing_lock) {
        (Some(_), Some(existing)) => existing
            .packages
            .iter()
            .map(|node| (node.canonical_iri.clone(), node.clone()))
            .collect(),
        _ => HashMap::new(),
    };
    let mut resolution = Resolution {
        source,
        limits,
        registry_origin: registry_origin.clone(),
        manifest_canonical_iri: manifest.canonical_iri.clone(),
        toolchain: toolchain.clone(),
        current_nodes,
        catalog_calls: 0,
        catalog_metadata_bytes: 0,
        release_cache: HashMap::new(),
        search_states: 0,
        initial_constraints: HashMap::new(),
    };
    let mut direct: Vec<DirectIdentity> = Vec::new();
    let mut aliases = 0u64;
    for (identifier, requested) in &manifest.dependencies {
        let canonical_iri = if is_scoped_alias(identifier) {
            aliases += 1;
            if aliases > limits.max_alias_lookups {
                return Err(error(
                    Code::SearchExhausted,
                    "The alias lookup bound was exhausted",
                ));
            }
            let Some(canonical_iri) = resolution.resolve_alias(identifier)? else {
                return Err(error(
                    Code::AliasNotFound,
                    format!(
                        "The registry {registry_origin} has no published ontology with the alias {identifier}"
                    ),
                ));
            };
            let previous = existing_lock.as_ref().and_then(|lock| {
                lock.alias_mappings
                    .iter()
                    .find(|mapping| mapping.alias == *identifier)
            });
            if let Some(previous) = previous
                && previous.canonical_iri != canonical_iri
            {
                return Err(error(
                    Code::AliasRetarget,
                    format!("Authored alias {identifier} changed canonical identity"),
                ));
            }
            canonical_iri
        } else {
            identifier.clone()
        };
        if canonical_iri == manifest.canonical_iri {
            return Err(error(
                Code::SelfDependency,
                format!("The root project cannot depend on itself through {identifier}"),
            ));
        }
        direct.push(DirectIdentity {
            identifier: identifier.clone(),
            requested: requested.clone(),
            canonical_iri,
        });
    }
    let targeted = match (&selection, &existing_lock) {
        (Some(DependencySelectionPolicy::UpdateTargetedFrozen { identifier }), Some(existing)) => {
            Some(frozen_closure_for_target(existing, identifier)?)
        }
        _ => None,
    };
    if let Some(DependencySelectionPolicy::UpdateTargetedFrozen { identifier }) = &selection
        && !direct.iter().any(|dependency| {
            dependency.identifier == *identifier
                && targeted.as_ref().is_some_and(|targeted| {
                    dependency.canonical_iri == targeted.target.canonical_iri
                })
        })
    {
        return Err(error(
            Code::ExistingLockMismatch,
            "The targeted authored dependency changed identity during update planning",
        ));
    }
    for dependency in &direct {
        add_constraint(
            &mut resolution.initial_constraints,
            &dependency.canonical_iri,
            Constraint {
                requested: dependency.requested.clone(),
                source: DependencyConstraintSource::Root {
                    identifier: dependency.identifier.clone(),
                },
                depth: 0,
                exact_version: None,
                exact_digest: None,
            },
            limits.max_constraints_per_package,
            limits.max_conflict_bytes,
        )?;
    }
    let no_frozen = HashSet::new();
    let solution = resolution.solve_graph(
        targeted
            .as_ref()
            .map_or(&no_frozen, |targeted| &targeted.frozen),
    )?;
    let lock = build_lock(&manifest, &toolchain, &direct, &solution)?;
    if let Some(targeted) = &targeted {
        let Some(pinned_target) = lock
            .packages
            .iter()
            .find(|node| node.canonical_iri == targeted.target.canonical_iri)
        else {
            return Err(error(
                Code::ResolutionInvariant,
                "The targeted update solution omitted its direct package",
            ));
        };
        if same_locked_node(Some(pinned_target), Some(&targeted.target)) {
            let unpinned_solution = resolution.solve_graph(&no_frozen)?;
            let unpinned_lock = build_lock(&manifest, &toolchain, &direct, &unpinned_solution)?;
            let Some(unpinned_target) = unpinned_lock
                .packages
                .iter()
                .find(|node| node.canonical_iri == targeted.target.canonical_iri)
            else {
                return Err(error(
                    Code::ResolutionInvariant,
                    "The unpinned update solution omitted its direct package",
                ));
            };
            let target_order = compare_releases(&unpinned_target.version, &targeted.target.version);
            if target_order == Ordering::Less {
                let unpinned_nodes: HashMap<&str, &LockPackageNode> = unpinned_lock
                    .packages
                    .iter()
                    .map(|node| (node.canonical_iri.as_str(), node))
                    .collect();
                let mut changed_frozen: Vec<String> = targeted
                    .frozen
                    .iter()
                    .filter(|iri| {
                        !same_locked_node(
                            resolution.current_nodes.get(iri.as_str()),
                            unpinned_nodes.get(iri.as_str()).copied(),
                        )
                    })
                    .cloned()
                    .collect();
                changed_frozen.sort_by(|a, b| compare_utf16(a, b));
                if changed_frozen.is_empty() {
                    return Err(error(
                        Code::ResolutionInvariant,
                        "Pinned update selection omitted an otherwise compatible newer target",
                    ));
                }
                let evidence = format!(
                    "[{}]",
                    changed_frozen
                        .iter()
                        .map(|iri| json_string(iri))
                        .collect::<Vec<_>>()
                        .join(",")
                );
                if evidence.len() as u64 > limits.max_conflict_bytes {
                    return Err(error(
                        Code::ResolutionLimit,
                        "The frozen update conflict evidence exceeds the resolver bound",
                    ));
                }
                let mut failure = DependencyResolutionError::new(
                    Code::FrozenSharedConflict,
                    "A newer target release requires changing packages frozen by another authored dependency",
                );
                failure.frozen_canonical_iris = Some(changed_frozen);
                return Err(Fail::Resolution(failure));
            }
            if target_order == Ordering::Greater {
                return Err(error(
                    Code::ResolutionInvariant,
                    "Update selection attempted to downgrade the target package",
                ));
            }
        } else if compare_releases(&pinned_target.version, &targeted.target.version)
            != Ordering::Less
        {
            return Err(error(
                Code::ResolutionInvariant,
                "Update selection changed the target without choosing a newer release",
            ));
        }
    }
    resolved_result(lock)
}
