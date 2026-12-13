//! `errors.ts` and the error codes of `contract.ts`.

use std::fmt;

/// Every `PackageFixtureErrorCode` and `PackageCodecErrorCode`, spelled as the TypeScript string literals.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    AbsolutePath,
    ArchiveRoot,
    CaseConflict,
    ConflictingPath,
    DeviceEntry,
    DrivePath,
    DuplicatePath,
    EmptyPath,
    GeneratedPath,
    GzipProfile,
    InvalidHeader,
    InvalidUtf8,
    LimitCompressionRatio,
    LimitDecompressedTotal,
    LimitDepth,
    LimitEntries,
    LimitEntrySize,
    LimitPathSize,
    LinkEntry,
    ManifestIntegrity,
    MissingManifest,
    NonNormalizedPath,
    ReservedName,
    TraversalPath,
    UnicodeConflict,
    UnsupportedEntry,
    UnsupportedVersion,
    InvalidLimits,
    CompressedLimit,
    SourceRead,
    SinkWrite,
    DestinationConflict,
    DestinationUnsafe,
    ExtractionIo,
    InvalidLocation,
    ExtractionRollbackUnsafe,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::AbsolutePath => "absolute-path",
            ErrorCode::ArchiveRoot => "archive-root",
            ErrorCode::CaseConflict => "case-conflict",
            ErrorCode::ConflictingPath => "conflicting-path",
            ErrorCode::DeviceEntry => "device-entry",
            ErrorCode::DrivePath => "drive-path",
            ErrorCode::DuplicatePath => "duplicate-path",
            ErrorCode::EmptyPath => "empty-path",
            ErrorCode::GeneratedPath => "generated-path",
            ErrorCode::GzipProfile => "gzip-profile",
            ErrorCode::InvalidHeader => "invalid-header",
            ErrorCode::InvalidUtf8 => "invalid-utf8",
            ErrorCode::LimitCompressionRatio => "limit-compression-ratio",
            ErrorCode::LimitDecompressedTotal => "limit-decompressed-total",
            ErrorCode::LimitDepth => "limit-depth",
            ErrorCode::LimitEntries => "limit-entries",
            ErrorCode::LimitEntrySize => "limit-entry-size",
            ErrorCode::LimitPathSize => "limit-path-size",
            ErrorCode::LinkEntry => "link-entry",
            ErrorCode::ManifestIntegrity => "manifest-integrity",
            ErrorCode::MissingManifest => "missing-manifest",
            ErrorCode::NonNormalizedPath => "non-normalized-path",
            ErrorCode::ReservedName => "reserved-name",
            ErrorCode::TraversalPath => "traversal-path",
            ErrorCode::UnicodeConflict => "unicode-conflict",
            ErrorCode::UnsupportedEntry => "unsupported-entry",
            ErrorCode::UnsupportedVersion => "unsupported-version",
            ErrorCode::InvalidLimits => "invalid-limits",
            ErrorCode::CompressedLimit => "compressed-limit",
            ErrorCode::SourceRead => "source-read",
            ErrorCode::SinkWrite => "sink-write",
            ErrorCode::DestinationConflict => "destination-conflict",
            ErrorCode::DestinationUnsafe => "destination-unsafe",
            ErrorCode::ExtractionIo => "extraction-io",
            ErrorCode::InvalidLocation => "invalid-location",
            ErrorCode::ExtractionRollbackUnsafe => "extraction-rollback-unsafe",
        }
    }

    /// `packageCodecErrorCode`: the code when it is one of the format's own (fixture) codes.
    pub fn is_fixture_code(self) -> bool {
        !matches!(
            self,
            ErrorCode::InvalidLimits
                | ErrorCode::CompressedLimit
                | ErrorCode::SourceRead
                | ErrorCode::SinkWrite
                | ErrorCode::DestinationConflict
                | ErrorCode::DestinationUnsafe
                | ErrorCode::ExtractionIo
                | ErrorCode::InvalidLocation
                | ErrorCode::ExtractionRollbackUnsafe
        )
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `PackageFixtureError`: the reference oracle's and the path rules' failure, with its diagnostic message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FixtureError {
    pub code: ErrorCode,
    pub message: String,
}

impl FixtureError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        FixtureError {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for FixtureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for FixtureError {}

/// `PackageCodecError`: a deterministic, physical-path-free failure. `cause` keeps the underlying error's text for
/// diagnostics only, as the TypeScript `cause` does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodecError {
    pub code: ErrorCode,
    pub message: String,
    pub cause: Option<String>,
}

impl CodecError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        CodecError {
            code,
            message: message.into(),
            cause: None,
        }
    }

    pub fn with_cause(
        code: ErrorCode,
        message: impl Into<String>,
        cause: impl fmt::Display,
    ) -> Self {
        CodecError {
            code,
            message: message.into(),
            cause: Some(cause.to_string()),
        }
    }
}

/// `codecError` for a fixture error: the message names only the rule.
impl From<FixtureError> for CodecError {
    fn from(error: FixtureError) -> Self {
        CodecError {
            code: error.code,
            message: format!("Package data violates the {} rule", error.code.as_str()),
            cause: Some(error.message),
        }
    }
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CodecError {}
