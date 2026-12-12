//! projection.ts: the manifest dependency projection whose digest a lock records as `manifestDependencySha256`.

use erden_package_format::version_order::is_supported_range;

use super::model::{LockfileError, LockfileErrorCode, limits};
use crate::contracts::identity::{
    is_bounded_lockfile_scalar, is_canonical_ontology_iri, is_registry_origin, is_scoped_alias,
    normalize_registry_origin,
};
use crate::js::{compare_utf16, json_string, sha256_hex, trim};

/// `ManifestDependencyProjectionInput`. `dependencies` is the record's entries; their order does not matter (the
/// projection sorts them), and a repeated identifier keeps its last value, as a JavaScript record would.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectionInput {
    pub canonical_iri: String,
    pub alias: String,
    pub registry_origin: Option<String>,
    pub dependencies: Vec<(String, String)>,
}

fn invalid() -> LockfileError {
    LockfileError::new(
        LockfileErrorCode::Schema,
        "The manifest dependency projection is invalid",
    )
}

/// `decodeManifestDependencyProjectionInput`: the checked input with its dependencies sorted by UTF-16 order.
pub fn decode_projection_input(input: &ProjectionInput) -> Result<ProjectionInput, LockfileError> {
    let identity_ok = is_canonical_ontology_iri(&input.canonical_iri)
        && is_bounded_lockfile_scalar(&input.canonical_iri)
        && is_scoped_alias(&input.alias)
        && is_bounded_lockfile_scalar(&input.alias)
        && input.registry_origin.as_deref().is_none_or(|origin| {
            is_registry_origin(origin)
                && normalize_registry_origin(origin).as_deref() == Some(origin)
                && is_bounded_lockfile_scalar(origin)
        });
    if !identity_ok {
        return Err(invalid());
    }
    let mut dependencies: Vec<(String, String)> = Vec::with_capacity(input.dependencies.len());
    for (identifier, requested) in &input.dependencies {
        if let Some(slot) = dependencies.iter_mut().find(|(name, _)| name == identifier) {
            slot.1 = requested.clone();
        } else {
            dependencies.push((identifier.clone(), requested.clone()));
        }
    }
    if dependencies.len() > limits::MAX_DIRECT_DEPENDENCIES {
        return Err(invalid());
    }
    dependencies.sort_by(|left, right| compare_utf16(&left.0, &right.0));
    for (identifier, requested) in &dependencies {
        if !(is_scoped_alias(identifier) || is_canonical_ontology_iri(identifier))
            || !is_bounded_lockfile_scalar(identifier)
            || !is_bounded_lockfile_scalar(requested)
            || trim(requested) != requested
            || !is_supported_range(requested)
        {
            return Err(invalid());
        }
    }
    Ok(ProjectionInput {
        canonical_iri: input.canonical_iri.clone(),
        alias: input.alias.clone(),
        registry_origin: input.registry_origin.clone(),
        dependencies,
    })
}

/// `encodeManifestDependencyProjection`.
pub fn encode_manifest_dependency_projection(
    input: &ProjectionInput,
) -> Result<Vec<u8>, LockfileError> {
    let checked = decode_projection_input(input)?;
    let mut out = String::new();
    out.push_str("{\"canonicalIri\":");
    out.push_str(&json_string(&checked.canonical_iri));
    out.push_str(",\"alias\":");
    out.push_str(&json_string(&checked.alias));
    out.push_str(",\"registryOrigin\":");
    match &checked.registry_origin {
        Some(origin) => out.push_str(&json_string(origin)),
        None => out.push_str("null"),
    }
    out.push_str(",\"dependencies\":[");
    for (index, (identifier, requested)) in checked.dependencies.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str("{\"identifier\":");
        out.push_str(&json_string(identifier));
        out.push_str(",\"requested\":");
        out.push_str(&json_string(requested));
        out.push('}');
    }
    out.push_str("]}\n");
    Ok(out.into_bytes())
}

/// `manifestDependencyProjectionSha256`.
pub fn manifest_dependency_projection_sha256(
    input: &ProjectionInput,
) -> Result<String, LockfileError> {
    Ok(sha256_hex(&encode_manifest_dependency_projection(input)?))
}
