//! The erden.lock v1 value (`LockfileV1` and its parts in schema.ts). Field names follow the TypeScript in snake case.

/// `LOCKFILE_VERSION`.
pub const LOCKFILE_VERSION: u32 = 1;

/// `LOCKFILE_LIMITS`.
pub mod limits {
    pub const MAX_BYTES: usize = 128 * 1024 * 1024;
    pub const MAX_SCALAR_BYTES: usize = 1_024;
    pub const MAX_YAML_NODES: usize = 500_000;
    pub const MAX_GRAPH_DEPTH: usize = 4_096;
    pub const MAX_DIRECT_DEPENDENCIES: usize = 1_024;
    pub const MAX_ALIAS_MAPPINGS: usize = 1_024;
    pub const MAX_PACKAGES: usize = 4_096;
    pub const MAX_EDGES: usize = 16_384;
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LockToolRequirement {
    pub version: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LockToolchain {
    pub validator: LockToolRequirement,
    pub reasoner: LockToolRequirement,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockDirectDependency {
    pub identifier: String,
    pub requested: String,
    pub canonical_iri: String,
    pub version: String,
    pub archive_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockAliasMapping {
    pub alias: String,
    pub canonical_iri: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockPackageEdge {
    pub requested: String,
    pub canonical_iri: String,
    pub version: String,
    pub archive_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockPackageNode {
    pub canonical_iri: String,
    pub version: String,
    pub archive_sha256: String,
    pub dependencies: Vec<LockPackageEdge>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockRoot {
    pub canonical_iri: String,
    pub alias: String,
}

/// `counts`. The TypeScript holds JavaScript numbers; the schema admits only safe non-negative integers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockCounts {
    pub direct_dependencies: u64,
    pub alias_mappings: u64,
    pub packages: u64,
    pub edges: u64,
}

/// `LockfileV1`; `lockfileVersion` is always [`LOCKFILE_VERSION`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockfileV1 {
    pub registry_origin: Option<String>,
    pub manifest_dependency_sha256: String,
    pub root: LockRoot,
    pub direct_dependencies: Vec<LockDirectDependency>,
    pub alias_mappings: Vec<LockAliasMapping>,
    pub packages: Vec<LockPackageNode>,
    pub toolchain: LockToolchain,
    pub counts: LockCounts,
}

/// `LockfileErrorCode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockfileErrorCode {
    Syntax,
    Schema,
    Noncanonical,
    Truth,
    Version,
}

impl LockfileErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Syntax => "lockfile-syntax",
            Self::Schema => "lockfile-schema",
            Self::Noncanonical => "lockfile-noncanonical",
            Self::Truth => "lockfile-truth",
            Self::Version => "lockfile-version",
        }
    }
}

/// `LockfileError`: a code and the TypeScript message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockfileError {
    pub code: LockfileErrorCode,
    pub message: String,
}

impl LockfileError {
    pub fn new(code: LockfileErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for LockfileError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for LockfileError {}
