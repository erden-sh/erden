//! schema.ts: the closed v1 schema of erden.lock, applied to a decoded YAML value or to a typed [`LockfileV1`].
//!
//! Every schema failure of the TypeScript carries one message, so the checks here only decide pass or fail. One
//! filter throws instead of failing: `normalizeRegistryOrigin` runs on every string registry origin (Effect runs all
//! the filters of a check), and throws on a string that is not an origin at all. That throw escapes the schema and
//! becomes "could not be decoded safely", whatever else is wrong with the document.

use erden_package_format::semver;
use erden_package_format::version_order::is_supported_range;

use super::model::*;
use crate::contracts::identity::{
    is_bounded_lockfile_scalar, is_canonical_ontology_iri, is_registry_origin, is_scoped_alias,
    normalize_registry_origin,
};
use crate::js::{compare_utf16, is_safe_integer, is_sha256_hex, trim};
use crate::yaml::{Key, Value};

pub(crate) const DOES_NOT_MATCH: &str =
    "The erden.lock document does not match the closed v1 schema";
pub(crate) const UNSAFE: &str = "The erden.lock document could not be decoded safely";

fn schema(message: &str) -> LockfileError {
    LockfileError::new(LockfileErrorCode::Schema, message)
}

fn truth(message: &str) -> LockfileError {
    LockfileError::new(LockfileErrorCode::Truth, message)
}

/// `EXACT_SEMVER`: `MAJOR.MINOR.PATCH` without leading zeros, then optional `-pre` and `+build` identifiers.
fn exact_semver_shape(value: &str) -> bool {
    fn numeric(part: &str) -> bool {
        !part.is_empty()
            && part.bytes().all(|b| b.is_ascii_digit())
            && (part == "0" || !part.starts_with('0'))
    }
    fn identifiers(part: &str) -> bool {
        part.split('.').all(|identifier| {
            !identifier.is_empty()
                && identifier
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    }
    let (rest, build) = match value.split_once('+') {
        Some((rest, build)) => (rest, Some(build)),
        None => (value, None),
    };
    let (core, pre) = match rest.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (rest, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|part| numeric(part))
        && pre.is_none_or(identifiers)
        && build.is_none_or(identifiers)
}

/// `ExactSemver`.
pub fn is_exact_semver(value: &str) -> bool {
    is_bounded_lockfile_scalar(value) && exact_semver_shape(value) && semver::valid(value).is_some()
}

/// `LockSemverRange`: non-empty, trimmed, a supported range, bounded.
pub fn is_lock_semver_range(value: &str) -> bool {
    !value.is_empty()
        && trim(value) == value
        && is_supported_range(value)
        && is_bounded_lockfile_scalar(value)
}

/// `LockCanonicalOntologyIri`.
pub fn is_lock_canonical_iri(value: &str) -> bool {
    is_canonical_ontology_iri(value) && is_bounded_lockfile_scalar(value)
}

/// `LockScopedAlias`.
pub fn is_lock_scoped_alias(value: &str) -> bool {
    is_scoped_alias(value) && is_bounded_lockfile_scalar(value)
}

/// `LockRegistryOrigin`: Err(()) where `normalizeRegistryOrigin` throws.
fn lock_registry_origin(value: &str) -> Result<bool, ()> {
    if !is_registry_origin(value) {
        return Err(());
    }
    Ok(is_bounded_lockfile_scalar(value)
        && normalize_registry_origin(value).as_deref() == Some(value))
}

fn tool_ok(tool: &LockToolRequirement) -> bool {
    is_exact_semver(&tool.version) && is_sha256_hex(&tool.sha256)
}

fn toolchain_ok(toolchain: &LockToolchain) -> bool {
    tool_ok(&toolchain.validator) && tool_ok(&toolchain.reasoner)
}

fn edge_ok(edge: &LockPackageEdge) -> bool {
    is_lock_semver_range(&edge.requested)
        && is_lock_canonical_iri(&edge.canonical_iri)
        && is_exact_semver(&edge.version)
        && is_sha256_hex(&edge.archive_sha256)
}

fn node_ok(node: &LockPackageNode) -> bool {
    is_lock_canonical_iri(&node.canonical_iri)
        && is_exact_semver(&node.version)
        && is_sha256_hex(&node.archive_sha256)
        && node.dependencies.iter().all(edge_ok)
}

fn counts_ok(counts: &LockCounts) -> bool {
    [
        counts.direct_dependencies,
        counts.alias_mappings,
        counts.packages,
        counts.edges,
    ]
    .iter()
    .all(|count| *count <= 9_007_199_254_740_991)
}

/// The field rules of `LockfileV1Schema` on a typed value, with the registry-origin throw first.
fn check_fields(lock: &LockfileV1) -> Result<(), LockfileError> {
    let registry_ok = match &lock.registry_origin {
        None => true,
        Some(origin) => lock_registry_origin(origin).map_err(|()| schema(UNSAFE))?,
    };
    let ok = registry_ok
        && is_sha256_hex(&lock.manifest_dependency_sha256)
        && is_lock_canonical_iri(&lock.root.canonical_iri)
        && is_lock_scoped_alias(&lock.root.alias)
        && lock.direct_dependencies.iter().all(|direct| {
            (is_lock_scoped_alias(&direct.identifier) || is_lock_canonical_iri(&direct.identifier))
                && is_lock_semver_range(&direct.requested)
                && is_lock_canonical_iri(&direct.canonical_iri)
                && is_exact_semver(&direct.version)
                && is_sha256_hex(&direct.archive_sha256)
        })
        && lock.alias_mappings.iter().all(|mapping| {
            is_lock_scoped_alias(&mapping.alias) && is_lock_canonical_iri(&mapping.canonical_iri)
        })
        && lock.packages.iter().all(node_ok)
        && toolchain_ok(&lock.toolchain)
        && counts_ok(&lock.counts);
    if ok {
        Ok(())
    } else {
        Err(schema(DOES_NOT_MATCH))
    }
}

/// `preflightLockfileCollections` on a typed value.
fn preflight_typed(lock: &LockfileV1) -> Result<(), LockfileError> {
    preflight_lengths(
        Some(lock.direct_dependencies.len()),
        Some(lock.alias_mappings.len()),
        Some(lock.packages.len()),
    )?;
    let mut edges = 0usize;
    for node in &lock.packages {
        edges += node.dependencies.len();
        if edges > limits::MAX_EDGES {
            return Err(truth(
                "The lockfile exceeds the closed v1 dependency-edge bound",
            ));
        }
    }
    Ok(())
}

fn preflight_lengths(
    direct: Option<usize>,
    aliases: Option<usize>,
    packages: Option<usize>,
) -> Result<(), LockfileError> {
    if direct.is_some_and(|n| n > limits::MAX_DIRECT_DEPENDENCIES)
        || aliases.is_some_and(|n| n > limits::MAX_ALIAS_MAPPINGS)
        || packages.is_some_and(|n| n > limits::MAX_PACKAGES)
    {
        return Err(truth("The lockfile exceeds a closed v1 collection bound"));
    }
    Ok(())
}

/// `decodeLockfileStructure` on a typed value: the preflight bounds, then the schema.
pub fn decode_lockfile_structure_typed(lock: &LockfileV1) -> Result<(), LockfileError> {
    preflight_typed(lock)?;
    check_fields(lock)
}

/// `decodeLockToolchain`.
pub fn decode_lock_toolchain(toolchain: &LockToolchain) -> Result<(), LockfileError> {
    if toolchain_ok(toolchain) {
        Ok(())
    } else {
        Err(schema("The supplied dependency toolchain is invalid"))
    }
}

/// `decodeLockPackageNode`.
pub fn decode_lock_package_node(node: &LockPackageNode) -> Result<(), LockfileError> {
    if !node_ok(node) {
        return Err(schema("The supplied locked package node is invalid"));
    }
    if node.dependencies.len() > limits::MAX_EDGES {
        return Err(truth(
            "The supplied locked package node exceeds the edge bound",
        ));
    }
    for pair in node.dependencies.windows(2) {
        if compare_utf16(&pair[0].canonical_iri, &pair[1].canonical_iri).is_ge() {
            return Err(truth(
                "Locked package dependencies must be strictly UTF-16 ordered and unique",
            ));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// Decoding a YAML value

fn get<'a>(entries: &'a [(Key, Value)], key: &str) -> Option<&'a Value> {
    // A repeated key cannot reach here (the YAML parse refuses duplicates); the last one would win in JavaScript.
    entries
        .iter()
        .rev()
        .find(|(name, _)| *name == *key)
        .map(|(_, value)| value)
}

/// `preflightLockfileCollections` on a decoded value.
fn preflight_value(value: &Value) -> Result<(), LockfileError> {
    let Value::Map(entries) = value else {
        return Ok(());
    };
    let length = |key: &str| match get(entries, key) {
        Some(Value::Seq(items)) => Some(items.len()),
        _ => None,
    };
    preflight_lengths(
        length("directDependencies"),
        length("aliasMappings"),
        length("packages"),
    )?;
    let Some(Value::Seq(packages)) = get(entries, "packages") else {
        return Ok(());
    };
    let mut edges = 0usize;
    for node in packages {
        let Value::Map(fields) = node else { continue };
        let Some(Value::Seq(dependencies)) = get(fields, "dependencies") else {
            continue;
        };
        edges += dependencies.len();
        if edges > limits::MAX_EDGES {
            return Err(truth(
                "The lockfile exceeds the closed v1 dependency-edge bound",
            ));
        }
    }
    Ok(())
}

/// A closed struct: exactly these keys, each decoded by `field`. None on any mismatch.
fn closed<'a>(value: &'a Value, keys: &[&str]) -> Option<Vec<&'a Value>> {
    let Value::Map(entries) = value else {
        return None;
    };
    if entries.len() != keys.len() {
        return None;
    }
    let mut out = Vec::with_capacity(keys.len());
    for key in keys {
        out.push(get(entries, key)?);
    }
    // Every entry must be one of the keys (the counts are equal and the keys of a YAML map are unique).
    Some(out)
}

/// A string value as text, a lone surrogate read as U+FFFD: what `new URL` makes of it (a USVString), so the
/// preliminary registry-origin check sees what Node.js sees. The schema's fields go through [`checked`].
fn string(value: &Value) -> Option<std::borrow::Cow<'_, str>> {
    match value {
        Value::String(text) => Some(std::borrow::Cow::Borrowed(text)),
        Value::IllFormed(units) => Some(std::borrow::Cow::Owned(String::from_utf16_lossy(units))),
        _ => None,
    }
}

/// A schema string: `isBoundedLockfileScalar` (or the field's pattern) refuses a string with a lone surrogate first.
fn checked(value: &Value, rule: fn(&str) -> bool) -> Option<String> {
    if matches!(value, Value::IllFormed(_)) {
        return None;
    }
    let text = string(value)?;
    rule(&text).then(|| text.into_owned())
}

fn sha(value: &Value) -> Option<String> {
    checked(value, is_sha256_hex)
}

fn count(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number)
            if is_safe_integer(*number)
                && *number >= 0.0
                && !(*number == 0.0 && number.is_sign_negative()) =>
        {
            Some(*number as u64)
        }
        _ => None,
    }
}

fn tool(value: &Value) -> Option<LockToolRequirement> {
    let fields = closed(value, &["version", "sha256"])?;
    Some(LockToolRequirement {
        version: checked(fields[0], is_exact_semver)?,
        sha256: sha(fields[1])?,
    })
}

fn toolchain(value: &Value) -> Option<LockToolchain> {
    let fields = closed(value, &["validator", "reasoner"])?;
    Some(LockToolchain {
        validator: tool(fields[0])?,
        reasoner: tool(fields[1])?,
    })
}

fn seq(value: &Value) -> Option<&[Value]> {
    match value {
        Value::Seq(items) => Some(items),
        _ => None,
    }
}

fn edge(value: &Value) -> Option<LockPackageEdge> {
    let fields = closed(
        value,
        &["requested", "canonicalIri", "version", "archiveSha256"],
    )?;
    Some(LockPackageEdge {
        requested: checked(fields[0], is_lock_semver_range)?,
        canonical_iri: checked(fields[1], is_lock_canonical_iri)?,
        version: checked(fields[2], is_exact_semver)?,
        archive_sha256: sha(fields[3])?,
    })
}

fn package(value: &Value) -> Option<LockPackageNode> {
    let fields = closed(
        value,
        &["canonicalIri", "version", "archiveSha256", "dependencies"],
    )?;
    Some(LockPackageNode {
        canonical_iri: checked(fields[0], is_lock_canonical_iri)?,
        version: checked(fields[1], is_exact_semver)?,
        archive_sha256: sha(fields[2])?,
        dependencies: seq(fields[3])?.iter().map(edge).collect::<Option<_>>()?,
    })
}

fn direct(value: &Value) -> Option<LockDirectDependency> {
    let fields = closed(
        value,
        &[
            "identifier",
            "requested",
            "canonicalIri",
            "version",
            "archiveSha256",
        ],
    )?;
    Some(LockDirectDependency {
        identifier: checked(fields[0], |text| {
            is_lock_scoped_alias(text) || is_lock_canonical_iri(text)
        })?,
        requested: checked(fields[1], is_lock_semver_range)?,
        canonical_iri: checked(fields[2], is_lock_canonical_iri)?,
        version: checked(fields[3], is_exact_semver)?,
        archive_sha256: sha(fields[4])?,
    })
}

fn alias_mapping(value: &Value) -> Option<LockAliasMapping> {
    let fields = closed(value, &["alias", "canonicalIri"])?;
    Some(LockAliasMapping {
        alias: checked(fields[0], is_lock_scoped_alias)?,
        canonical_iri: checked(fields[1], is_lock_canonical_iri)?,
    })
}

fn lockfile(value: &Value) -> Option<LockfileV1> {
    let fields = closed(
        value,
        &[
            "lockfileVersion",
            "registryOrigin",
            "manifestDependencySha256",
            "root",
            "directDependencies",
            "aliasMappings",
            "packages",
            "toolchain",
            "counts",
        ],
    )?;
    if !matches!(fields[0], Value::Number(number) if *number == 1.0) {
        return None;
    }
    let registry_origin = match fields[1] {
        Value::Null => None,
        Value::String(origin) if lock_registry_origin(origin) == Ok(true) => Some(origin.clone()),
        _ => return None,
    };
    let root = closed(fields[3], &["canonicalIri", "alias"])?;
    let counts = closed(
        fields[8],
        &["directDependencies", "aliasMappings", "packages", "edges"],
    )?;
    Some(LockfileV1 {
        registry_origin,
        manifest_dependency_sha256: sha(fields[2])?,
        root: LockRoot {
            canonical_iri: checked(root[0], is_lock_canonical_iri)?,
            alias: checked(root[1], is_lock_scoped_alias)?,
        },
        direct_dependencies: seq(fields[4])?.iter().map(direct).collect::<Option<_>>()?,
        alias_mappings: seq(fields[5])?
            .iter()
            .map(alias_mapping)
            .collect::<Option<_>>()?,
        packages: seq(fields[6])?.iter().map(package).collect::<Option<_>>()?,
        toolchain: toolchain(fields[7])?,
        counts: LockCounts {
            direct_dependencies: count(counts[0])?,
            alias_mappings: count(counts[1])?,
            packages: count(counts[2])?,
            edges: count(counts[3])?,
        },
    })
}

/// `decodeLockfileStructure` on a decoded YAML value.
pub fn decode_lockfile_structure(value: &Value) -> Result<LockfileV1, LockfileError> {
    preflight_value(value)?;
    if let Value::Map(entries) = value
        && let Some(origin) = get(entries, "registryOrigin").and_then(string)
        && !is_registry_origin(&origin)
    {
        return Err(schema(UNSAFE));
    }
    lockfile(value).ok_or_else(|| schema(DOES_NOT_MATCH))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_semver() {
        for good in ["1.0.0", "0.3.0+x.y-z", "1.0.0-rc.1+build.5", "10.20.30"] {
            assert!(is_exact_semver(good), "{good}");
        }
        for bad in [
            "01.0.0",
            "v1.0.0",
            "1.0",
            "1.0.0-01",
            "1.0.0-",
            "1.0.0+",
            "1.0.0-a..b",
        ] {
            assert!(!is_exact_semver(bad), "{bad}");
        }
    }
}
