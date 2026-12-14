//! packages/contracts/src/lock/consistency.ts and empty.ts: whether a lock still matches its manifest and toolchain,
//! and the canonical empty lock.

use super::codec::decode_lockfile_value;
use super::model::{
    LockCounts, LockRoot, LockToolchain, LockfileError, LockfileErrorCode, LockfileV1,
};
use super::projection::{
    ProjectionInput, decode_projection_input, manifest_dependency_projection_sha256,
};
use super::schema::decode_lock_toolchain;

/// `LockConsistencyReason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockConsistencyReason {
    RootIdentityChanged,
    RegistryChanged,
    DependencyProjectionChanged,
    ToolchainChanged,
}

impl LockConsistencyReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RootIdentityChanged => "root-identity-changed",
            Self::RegistryChanged => "registry-changed",
            Self::DependencyProjectionChanged => "dependency-projection-changed",
            Self::ToolchainChanged => "toolchain-changed",
        }
    }
}

/// The manifest fields the lock depends on (`ManifestV1`'s `canonicalIri`, `alias`, `registry`, `dependencies`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestLockProjection {
    pub canonical_iri: String,
    pub alias: String,
    pub registry: Option<String>,
    pub dependencies: Vec<(String, String)>,
}

/// `checkLockConsistency`: the reasons a lock is stale (empty when consistent).
pub fn check_lock_consistency(
    manifest: &ManifestLockProjection,
    toolchain: &LockToolchain,
    lock: &LockfileV1,
) -> Result<Vec<LockConsistencyReason>, LockfileError> {
    let has_dependencies = !manifest.dependencies.is_empty();
    let projection = decode_projection_input(&ProjectionInput {
        canonical_iri: manifest.canonical_iri.clone(),
        alias: manifest.alias.clone(),
        registry_origin: if has_dependencies {
            manifest.registry.clone()
        } else {
            None
        },
        dependencies: manifest.dependencies.clone(),
    })?;
    let checked_lock = decode_lockfile_value(lock.clone())?;
    decode_lock_toolchain(toolchain)?;
    let mut reasons = Vec::new();
    if projection.canonical_iri != checked_lock.root.canonical_iri
        || projection.alias != checked_lock.root.alias
    {
        reasons.push(LockConsistencyReason::RootIdentityChanged);
    }
    if projection.registry_origin != checked_lock.registry_origin {
        reasons.push(LockConsistencyReason::RegistryChanged);
    }
    if manifest_dependency_projection_sha256(&projection)?
        != checked_lock.manifest_dependency_sha256
    {
        reasons.push(LockConsistencyReason::DependencyProjectionChanged);
    }
    if *toolchain != checked_lock.toolchain {
        reasons.push(LockConsistencyReason::ToolchainChanged);
    }
    Ok(reasons)
}

/// `makeEmptyLockfile`.
pub fn make_empty_lockfile(
    manifest: &ManifestLockProjection,
    toolchain: &LockToolchain,
) -> Result<LockfileV1, LockfileError> {
    decode_lock_toolchain(toolchain)?;
    let projection = decode_projection_input(&ProjectionInput {
        canonical_iri: manifest.canonical_iri.clone(),
        alias: manifest.alias.clone(),
        registry_origin: None,
        dependencies: manifest.dependencies.clone(),
    })?;
    if !projection.dependencies.is_empty() {
        // A TypeError in the TypeScript, which no caller distinguishes from a lock error.
        return Err(LockfileError {
            code: LockfileErrorCode::Schema,
            message: "A canonical empty lock requires an empty dependency map".to_owned(),
        });
    }
    decode_lockfile_value(LockfileV1 {
        registry_origin: None,
        manifest_dependency_sha256: manifest_dependency_projection_sha256(&projection)?,
        root: LockRoot {
            canonical_iri: projection.canonical_iri,
            alias: projection.alias,
        },
        direct_dependencies: Vec::new(),
        alias_mappings: Vec::new(),
        packages: Vec::new(),
        toolchain: toolchain.clone(),
        counts: LockCounts {
            direct_dependencies: 0,
            alias_mappings: 0,
            packages: 0,
            edges: 0,
        },
    })
}
