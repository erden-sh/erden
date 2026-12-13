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

/// One error below another, as apps/cli's `causesBelow` walks the `cause` links: its code and its message. An error
/// without a code (a plain `Error`) has the empty code: the CLI does not print it, but it counts toward the depth the
/// CLI walks. A Node.js system error is its errno name with the empty message, as the CLI prints the message of a
/// path operation (which names the path).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cause {
    pub code: String,
    pub message: String,
}

impl Cause {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    /// The Node.js system error of a failed system call: `code` is libuv's errno name.
    #[cfg(unix)]
    pub fn io(error: &std::io::Error) -> Self {
        match error.raw_os_error() {
            Some(errno) => Self::new(errno_name(errno), ""),
            None => Self::new("", error.to_string()),
        }
    }
}

/// libuv's name of a Linux errno, as a Node.js system error's `code`.
#[cfg(unix)]
pub fn errno_name(errno: i32) -> &'static str {
    match errno {
        libc::EPERM => "EPERM",
        libc::ENOENT => "ENOENT",
        libc::ESRCH => "ESRCH",
        libc::EINTR => "EINTR",
        libc::EIO => "EIO",
        libc::ENXIO => "ENXIO",
        libc::E2BIG => "E2BIG",
        libc::EBADF => "EBADF",
        libc::EAGAIN => "EAGAIN",
        libc::ENOMEM => "ENOMEM",
        libc::EACCES => "EACCES",
        libc::EFAULT => "EFAULT",
        libc::EBUSY => "EBUSY",
        libc::EEXIST => "EEXIST",
        libc::EXDEV => "EXDEV",
        libc::ENODEV => "ENODEV",
        libc::ENOTDIR => "ENOTDIR",
        libc::EISDIR => "EISDIR",
        libc::EINVAL => "EINVAL",
        libc::ENFILE => "ENFILE",
        libc::EMFILE => "EMFILE",
        libc::ENOTTY => "ENOTTY",
        libc::ETXTBSY => "ETXTBSY",
        libc::EFBIG => "EFBIG",
        libc::ENOSPC => "ENOSPC",
        libc::ESPIPE => "ESPIPE",
        libc::EROFS => "EROFS",
        libc::EMLINK => "EMLINK",
        libc::EPIPE => "EPIPE",
        libc::ERANGE => "ERANGE",
        libc::ENAMETOOLONG => "ENAMETOOLONG",
        libc::ENOSYS => "ENOSYS",
        libc::ENOTEMPTY => "ENOTEMPTY",
        libc::ELOOP => "ELOOP",
        libc::EOVERFLOW => "EOVERFLOW",
        libc::EOPNOTSUPP => "ENOTSUP",
        libc::ECANCELED => "ECANCELED",
        libc::EDQUOT => "EDQUOT",
        libc::EILSEQ => "EILSEQ",
        _ => "UNKNOWN",
    }
}

/// `LocalPackageStoreError`: a code, the TypeScript message, and the errors below it (`cause`), outermost first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreError {
    pub code: StoreErrorCode,
    pub message: String,
    pub causes: Vec<Cause>,
}

impl StoreError {
    pub fn new(code: StoreErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            causes: Vec::new(),
        }
    }

    /// The same error, with `causes` below it.
    pub fn caused_by(mut self, causes: Vec<Cause>) -> Self {
        self.causes = causes;
        self
    }

    /// This error and the errors below it, as the cause chain of an error that wraps it.
    pub fn chain(&self) -> Vec<Cause> {
        let mut chain = vec![Cause::new(self.code.as_str(), self.message.clone())];
        chain.extend(self.causes.iter().cloned());
        chain
    }
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for StoreError {}
