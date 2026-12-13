//! A port of `@erden/package-format` (packages/package-format): the deterministic `.erdenpkg` V1 codec, its portable
//! path and collision rules, both ignore evaluators, the manifest's semantic rules (with the node-semver ranges they
//! use), file locations inside an archive, and the transactional POSIX extractor.
//!
//! Every failure carries the TypeScript error code and, for codec failures, the TypeScript message. The differential
//! test in `tests/differential.rs` checks bytes, codes and messages against goldens captured from the TypeScript by
//! `scripts/capture-goldens.mjs`.

pub mod codec;
pub mod contract;
pub mod error;
#[cfg(unix)]
pub mod extract;
pub mod ignore;
pub mod js;
pub mod json;
pub mod location;
pub mod manifest;
pub mod reference;
pub mod semver;
pub mod version_order;

pub use codec::{
    ArchiveSink, CodecLimitOverrides, CodecLimits, EncodeInput, EncodedPackage, LogicalFile,
    PACKAGE_CODEC_LIMITS, ValidatedArchive, ValidatedFile, encode_package,
    validate_package_archive, validate_package_archive_stream,
};
pub use error::{CodecError, ErrorCode, FixtureError};
