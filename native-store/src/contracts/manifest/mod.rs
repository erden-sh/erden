//! packages/contracts/src/manifest: the project manifest (erden.config.*): its model, the parsers of each format
//! with their diagnostics, normalization and the canonical serializers.

pub mod diagnostics;
pub mod jsonc;
pub mod model;
pub mod parsers;
pub mod rules;
pub mod serializers;
pub mod toml;
pub mod value;
pub mod yaml;

pub use diagnostics::{
    DiagnosticCode, ManifestDiagnostic, ManifestParseError, PathSegment, PathText, SourceLocation,
    format_manifest_diagnostic,
};
pub use model::*;
pub use parsers::{
    LoadedManifestV1, ManifestTextError, ResolvedManifestSources, normalize_manifest_v1,
    parse_manifest_text,
};
pub use rules::{ManifestFormat, ManifestSerializationFormat};
pub use serializers::serialize_manifest_v1;
