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

    /// The Node.js system error of a failed system call: `code` is libuv's errno name. Its message is Node.js's
    /// (`<code>: <description>, <syscall>`) for a descriptor operation tagged with [`Syscall::syscall`], which has no
    /// path; any other system call's message has the absolute path Node.js adds, which `causesBelow` blanks.
    #[cfg(unix)]
    pub fn io(error: &std::io::Error) -> Self {
        if let Some(failed) = error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<SyscallError>())
        {
            let (code, description) = system_error(failed.errno);
            return Self::new(code, format!("{code}: {description}, {}", failed.syscall));
        }
        match error.raw_os_error() {
            Some(errno) => Self::new(errno_name(errno), ""),
            None => Self::new("", error.to_string()),
        }
    }
}

/// A failed descriptor operation: the errno and Node.js's name of the system call.
#[cfg(unix)]
#[derive(Debug)]
pub struct SyscallError {
    pub errno: i32,
    pub syscall: &'static str,
}

#[cfg(unix)]
impl std::fmt::Display for SyscallError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (code, description) = system_error(self.errno);
        write!(formatter, "{code}: {description}, {}", self.syscall)
    }
}

#[cfg(unix)]
impl std::error::Error for SyscallError {}

/// Tags a descriptor operation's failure with the system call Node.js names in its message (`fsync`, `fchmod`,
/// `fstat`, `read`, `write`). The error keeps its kind.
#[cfg(unix)]
pub trait Syscall<T> {
    fn syscall(self, name: &'static str) -> std::io::Result<T>;
}

#[cfg(unix)]
impl<T> Syscall<T> for std::io::Result<T> {
    fn syscall(self, name: &'static str) -> std::io::Result<T> {
        self.map_err(|error| match error.raw_os_error() {
            Some(errno) => std::io::Error::new(
                error.kind(),
                SyscallError {
                    errno,
                    syscall: name,
                },
            ),
            None => error,
        })
    }
}

/// A file's descriptor operations (the ones that change it take the commit token), each failing with the system call Node.js names in its message ([`Syscall`]). The
/// store uses these instead of the standard methods, which native-store's clippy.toml disallows: an untagged failure
/// would lose Node.js's message.
#[cfg(unix)]
pub trait Descriptor {
    /// `filehandle.sync()`.
    fn fsync(&self) -> std::io::Result<()>;
    /// `filehandle.chmod(mode)`.
    fn fchmod(&self, committed: &crate::commit::Committed, mode: u32) -> std::io::Result<()>;
    /// `filehandle.stat()`.
    fn fstat(&self) -> std::io::Result<std::fs::Metadata>;
    /// One `filehandle.read()` into `buffer`.
    fn read_some(&self, buffer: &mut [u8]) -> std::io::Result<usize>;
    /// One `filehandle.write()` of `bytes`.
    fn write_some(
        &self,
        committed: &crate::commit::Committed,
        bytes: &[u8],
    ) -> std::io::Result<usize>;
    /// `filehandle.write()` until every byte of `bytes` is written.
    fn write_every(
        &self,
        committed: &crate::commit::Committed,
        bytes: &[u8],
    ) -> std::io::Result<()>;
}

#[cfg(unix)]
#[allow(clippy::disallowed_methods)]
impl Descriptor for std::fs::File {
    fn fsync(&self) -> std::io::Result<()> {
        self.sync_all().syscall("fsync")
    }

    fn fchmod(&self, _committed: &crate::commit::Committed, mode: u32) -> std::io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        self.set_permissions(std::fs::Permissions::from_mode(mode))
            .syscall("fchmod")
    }

    fn fstat(&self) -> std::io::Result<std::fs::Metadata> {
        self.metadata().syscall("fstat")
    }

    fn read_some(&self, buffer: &mut [u8]) -> std::io::Result<usize> {
        std::io::Read::read(&mut &*self, buffer).syscall("read")
    }

    fn write_some(
        &self,
        _committed: &crate::commit::Committed,
        bytes: &[u8],
    ) -> std::io::Result<usize> {
        std::io::Write::write(&mut &*self, bytes).syscall("write")
    }

    fn write_every(
        &self,
        _committed: &crate::commit::Committed,
        bytes: &[u8],
    ) -> std::io::Result<()> {
        std::io::Write::write_all(&mut &*self, bytes).syscall("write")
    }
}

/// libuv's name and description of a Linux errno (`util.getSystemErrorMap()`, src/store/system_errors.rs).
#[cfg(unix)]
fn system_error(errno: i32) -> (&'static str, &'static str) {
    super::system_errors::SYSTEM_ERRORS
        .iter()
        .find(|(number, _, _)| *number == errno)
        .map_or(("UNKNOWN", "unknown error"), |(_, code, description)| {
            (code, description)
        })
}

/// libuv's name of a Linux errno, as a Node.js system error's `code`.
#[cfg(unix)]
pub fn errno_name(errno: i32) -> &'static str {
    system_error(errno).0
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
