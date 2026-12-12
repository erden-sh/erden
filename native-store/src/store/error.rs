//! store/errors.ts.

/// `LocalPackageStoreErrorCode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StoreErrorCode {
    StoreInvalidInput,
    StoreRootUnavailable,
    StoreObjectMissing,
    StoreObjectBusy,
    StoreReferenceBusy,
    StoreReferenceInvalid,
    StorePruneBlocked,
    StorePruneLimit,
    StorePruneInterrupted,
    StoreRepairRequired,
    StoreArchiveDigestMismatch,
    StorePackageIdentityMismatch,
    StoreIoFailure,
    StoreRollbackUnsafe,
    InstallMissing,
    InstallRepairRequired,
    InstallBusy,
    InstallRollbackUnsafe,
    LayerNotFound,
}

impl StoreErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StoreInvalidInput => "STORE_INVALID_INPUT",
            Self::StoreRootUnavailable => "STORE_ROOT_UNAVAILABLE",
            Self::StoreObjectMissing => "STORE_OBJECT_MISSING",
            Self::StoreObjectBusy => "STORE_OBJECT_BUSY",
            Self::StoreReferenceBusy => "STORE_REFERENCE_BUSY",
            Self::StoreReferenceInvalid => "STORE_REFERENCE_INVALID",
            Self::StorePruneBlocked => "STORE_PRUNE_BLOCKED",
            Self::StorePruneLimit => "STORE_PRUNE_LIMIT",
            Self::StorePruneInterrupted => "STORE_PRUNE_INTERRUPTED",
            Self::StoreRepairRequired => "STORE_REPAIR_REQUIRED",
            Self::StoreArchiveDigestMismatch => "STORE_ARCHIVE_DIGEST_MISMATCH",
            Self::StorePackageIdentityMismatch => "STORE_PACKAGE_IDENTITY_MISMATCH",
            Self::StoreIoFailure => "STORE_IO_FAILURE",
            Self::StoreRollbackUnsafe => "STORE_ROLLBACK_UNSAFE",
            Self::InstallMissing => "INSTALL_MISSING",
            Self::InstallRepairRequired => "INSTALL_REPAIR_REQUIRED",
            Self::InstallBusy => "INSTALL_BUSY",
            Self::InstallRollbackUnsafe => "INSTALL_ROLLBACK_UNSAFE",
            Self::LayerNotFound => "LAYER_NOT_FOUND",
        }
    }
}

/// `LocalPackageStoreError`: a code and the TypeScript message. The underlying cause is not kept: the TypeScript
/// makes it non-enumerable and no renderer prints it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreError {
    pub code: StoreErrorCode,
    pub message: String,
}

impl StoreError {
    pub fn new(code: StoreErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for StoreError {}
