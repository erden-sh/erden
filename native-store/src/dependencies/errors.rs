//! dependencies/errors.ts: `DependencyResolutionError` with its conflict evidence, plus the causes a resolution error
//! can carry (the TypeScript keeps them as a non-enumerable `cause`; callers look through it for the unavailable
//! registry transport).

use crate::contracts::lock::LockfileError;
use crate::contracts::registry_release_index::RegistryReleaseIndexError;
use crate::dependencies::registry::RegistryError;

/// `DependencyResolutionErrorCode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DependencyResolutionErrorCode {
    AliasNotFound,
    AliasRetarget,
    CatalogFailure,
    CatalogIdentityMismatch,
    CatalogIncoherent,
    DependencyCycle,
    ExistingLockMismatch,
    FrozenSharedConflict,
    InvalidResolverInput,
    MissingVersion,
    RegistryRequired,
    ResolutionLimit,
    ResolutionInvariant,
    SearchExhausted,
    SelfDependency,
    ToolchainIncompatible,
    VersionConflict,
}

impl DependencyResolutionErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AliasNotFound => "alias-not-found",
            Self::AliasRetarget => "alias-retarget",
            Self::CatalogFailure => "catalog-failure",
            Self::CatalogIdentityMismatch => "catalog-identity-mismatch",
            Self::CatalogIncoherent => "catalog-incoherent",
            Self::DependencyCycle => "dependency-cycle",
            Self::ExistingLockMismatch => "existing-lock-mismatch",
            Self::FrozenSharedConflict => "frozen-shared-conflict",
            Self::InvalidResolverInput => "invalid-resolver-input",
            Self::MissingVersion => "missing-version",
            Self::RegistryRequired => "registry-required",
            Self::ResolutionLimit => "resolution-limit",
            Self::ResolutionInvariant => "resolution-invariant",
            Self::SearchExhausted => "search-exhausted",
            Self::SelfDependency => "self-dependency",
            Self::ToolchainIncompatible => "toolchain-incompatible",
            Self::VersionConflict => "version-conflict",
        }
    }
}

/// `DependencyConstraintSource`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DependencyConstraintSource {
    Root {
        identifier: String,
    },
    PackageEdge {
        from_canonical_iri: String,
        from_version: String,
    },
}

/// `DependencyConflictConstraint`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyConflictConstraint {
    pub source: DependencyConstraintSource,
    pub requested: String,
    pub exact_version: Option<String>,
    pub archive_sha256: Option<String>,
}

/// `DependencyConflictDetails`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyConflictDetails {
    pub canonical_iri: String,
    pub depth: u64,
    pub constraints: Vec<DependencyConflictConstraint>,
}

impl DependencyConflictDetails {
    /// `JSON.stringify(details)`.
    pub fn to_json(&self) -> String {
        use crate::js::json_string;
        let optional = |value: &Option<String>| {
            value
                .as_deref()
                .map_or_else(|| "null".to_owned(), json_string)
        };
        let mut out = format!(
            "{{\"canonicalIri\":{},\"depth\":{},\"constraints\":[",
            json_string(&self.canonical_iri),
            self.depth
        );
        for (index, constraint) in self.constraints.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str("{\"source\":");
            match &constraint.source {
                DependencyConstraintSource::Root { identifier } => {
                    out.push_str(&format!(
                        "{{\"kind\":\"root\",\"identifier\":{}}}",
                        json_string(identifier)
                    ));
                }
                DependencyConstraintSource::PackageEdge {
                    from_canonical_iri,
                    from_version,
                } => {
                    out.push_str(&format!(
                        "{{\"kind\":\"package-edge\",\"fromCanonicalIri\":{},\"fromVersion\":{}}}",
                        json_string(from_canonical_iri),
                        json_string(from_version)
                    ));
                }
            }
            out.push_str(&format!(
                ",\"requested\":{},\"exactVersion\":{},\"archiveSha256\":{}}}",
                json_string(&constraint.requested),
                optional(&constraint.exact_version),
                optional(&constraint.archive_sha256)
            ));
        }
        out.push_str("]}");
        out
    }
}

/// What a resolution error wraps, where the TypeScript passes a `cause`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolutionCause {
    /// A registry transport failure (the catalog, archive reader or release index rejected).
    Registry(RegistryError),
    Lockfile(LockfileError),
    ReleaseIndex(RegistryReleaseIndexError),
    /// A package-format manifest failure: code and message.
    PackageFormat {
        code: String,
        message: String,
    },
    /// Any other failure, described.
    Other(String),
}

/// `DependencyResolutionError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyResolutionError {
    pub code: DependencyResolutionErrorCode,
    pub message: String,
    pub conflict: Option<DependencyConflictDetails>,
    pub frozen_canonical_iris: Option<Vec<String>>,
    pub cause: Option<Box<ResolutionCause>>,
}

impl DependencyResolutionError {
    pub fn new(code: DependencyResolutionErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            conflict: None,
            frozen_canonical_iris: None,
            cause: None,
        }
    }

    pub fn with_cause(mut self, cause: ResolutionCause) -> Self {
        self.cause = Some(Box::new(cause));
        self
    }

    /// This error and the errors below it, as the cause chain of an error that wraps it.
    pub fn chain(&self) -> Vec<crate::store::error::Cause> {
        use crate::store::error::Cause;
        let mut chain = vec![Cause::new(self.code.as_str(), self.message.clone())];
        match self.cause.as_deref() {
            None => {}
            Some(ResolutionCause::Registry(error)) => {
                chain.push(Cause::new(error.code(), error.message()));
            }
            Some(ResolutionCause::Lockfile(error)) => {
                chain.push(Cause::new(error.code.as_str(), error.message.clone()));
            }
            Some(ResolutionCause::ReleaseIndex(error)) => {
                chain.push(Cause::new(error.code.as_str(), error.message.clone()));
            }
            Some(ResolutionCause::PackageFormat { code, message }) => {
                chain.push(Cause::new(code.clone(), message.clone()));
            }
            Some(ResolutionCause::Other(message)) => chain.push(Cause::new("", message.clone())),
        }
        chain
    }

    /// Whether the cause is the unavailable registry transport (`isDependencyRegistryUnavailableError` on the cause).
    pub fn caused_by_unavailable_registry(&self) -> bool {
        matches!(
            self.cause.as_deref(),
            Some(ResolutionCause::Registry(RegistryError::Unavailable))
        )
    }
}

impl std::fmt::Display for DependencyResolutionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for DependencyResolutionError {}
