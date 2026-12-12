//! diagnostics.ts: manifest diagnostics, their order and text, source locations and field suggestions.

use std::cmp::Ordering;

use super::value::{JsStr, compare_js, js, json_quote, lossy};

/// `ManifestDiagnosticCode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticCode {
    CliTooOld,
    DuplicateKey,
    InvalidDependencyIdentifier,
    InvalidSchemaVersion,
    MissingSchemaVersion,
    RequiresTooLow,
    Syntax,
    UnknownField,
    UnsupportedField,
    UnsupportedSchemaVersion,
    Validation,
}

impl DiagnosticCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CliTooOld => "cli-too-old",
            Self::DuplicateKey => "duplicate-key",
            Self::InvalidDependencyIdentifier => "invalid-dependency-identifier",
            Self::InvalidSchemaVersion => "invalid-schema-version",
            Self::MissingSchemaVersion => "missing-schema-version",
            Self::RequiresTooLow => "requires-too-low",
            Self::Syntax => "syntax",
            Self::UnknownField => "unknown-field",
            Self::UnsupportedField => "unsupported-field",
            Self::UnsupportedSchemaVersion => "unsupported-schema-version",
            Self::Validation => "validation",
        }
    }
}

/// `SourceLocation`; line, column and offset count UTF-16 code units, as JavaScript does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceLocation {
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub offset: usize,
}

/// A segment of a diagnostic path: a property name (UTF-16, as JavaScript holds it) or an array index.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PathSegment {
    Key(JsStr),
    Index(usize),
}

impl PathSegment {
    pub fn key(name: &str) -> Self {
        Self::Key(js(name))
    }
}

pub type ManifestPath = Vec<PathSegment>;

/// `ManifestDiagnostic`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestDiagnostic {
    pub code: DiagnosticCode,
    pub message: String,
    pub path: ManifestPath,
    pub location: SourceLocation,
    pub suggestion: Option<String>,
    pub minimum_cli_version: Option<String>,
}

impl ManifestDiagnostic {
    pub fn new(
        code: DiagnosticCode,
        message: String,
        path: ManifestPath,
        location: SourceLocation,
    ) -> Self {
        Self {
            code,
            message,
            path,
            location,
            suggestion: None,
            minimum_cli_version: None,
        }
    }

    /// The path's segments as text, lone surrogates as U+FFFD.
    pub fn path_text(&self) -> Vec<PathText> {
        self.path
            .iter()
            .map(|segment| match segment {
                PathSegment::Key(name) => PathText::Key(lossy(name)),
                PathSegment::Index(index) => PathText::Index(*index),
            })
            .collect()
    }
}

/// A path segment for callers: a property name or an index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathText {
    Key(String),
    Index(usize),
}

/// `pathKey`: `JSON.stringify(path)`.
pub fn path_key(path: &[PathSegment]) -> String {
    let mut out = String::from("[");
    for (index, segment) in path.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        match segment {
            PathSegment::Key(name) => out.push_str(&json_quote(name)),
            PathSegment::Index(position) => out.push_str(&position.to_string()),
        }
    }
    out.push(']');
    out
}

/// `compareManifestDiagnostics`.
pub fn compare_diagnostics(left: &ManifestDiagnostic, right: &ManifestDiagnostic) -> Ordering {
    compare_js(&js(&left.location.file), &js(&right.location.file))
        .then(left.location.line.cmp(&right.location.line))
        .then(left.location.column.cmp(&right.location.column))
        .then(left.code.as_str().cmp(right.code.as_str()))
        .then_with(|| compare_js(&js(&path_key(&left.path)), &js(&path_key(&right.path))))
        .then_with(|| compare_js(&js(&left.message), &js(&right.message)))
}

fn format_path(path: &[PathSegment]) -> String {
    if path.is_empty() {
        return "<root>".to_owned();
    }
    path.iter()
        .map(|segment| match segment {
            PathSegment::Key(name) => lossy(name),
            PathSegment::Index(index) => format!("[{index}]"),
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// `formatManifestDiagnostic`.
pub fn format_manifest_diagnostic(diagnostic: &ManifestDiagnostic) -> String {
    let suggestion = diagnostic
        .suggestion
        .as_ref()
        .map(|value| format!(" Did you mean {}?", json_quote(&js(value))))
        .unwrap_or_default();
    format!(
        "{}:{}:{} [{}] {}: {}{}",
        diagnostic.location.file,
        diagnostic.location.line,
        diagnostic.location.column,
        diagnostic.code.as_str(),
        format_path(&diagnostic.path),
        diagnostic.message,
        suggestion
    )
}

/// `ManifestParseError` (code `MANIFEST_PARSE_ERROR`): the diagnostics, sorted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestParseError {
    pub diagnostics: Vec<ManifestDiagnostic>,
}

impl ManifestParseError {
    pub const CODE: &'static str = "MANIFEST_PARSE_ERROR";

    pub fn new(mut diagnostics: Vec<ManifestDiagnostic>) -> Self {
        diagnostics.sort_by(compare_diagnostics);
        Self { diagnostics }
    }

    /// The error's message: every diagnostic formatted, one per line.
    pub fn message(&self) -> String {
        self.diagnostics
            .iter()
            .map(format_manifest_diagnostic)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

impl std::fmt::Display for ManifestParseError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message())
    }
}

impl std::error::Error for ManifestParseError {}

/// `locationAtOffset` over UTF-16 text.
pub fn location_at_offset(file: &str, text: &[u16], raw_offset: usize) -> SourceLocation {
    let offset = raw_offset.min(text.len());
    let mut line = 1;
    let mut line_start = 0;
    for (index, unit) in text[..offset].iter().enumerate() {
        if *unit == 10 {
            line += 1;
            line_start = index + 1;
        }
    }
    SourceLocation {
        file: file.to_owned(),
        line,
        column: offset - line_start + 1,
        offset,
    }
}

fn levenshtein_distance(left: &[u16], right: &[u16]) -> usize {
    let mut previous: Vec<usize> = (0..=right.len()).collect();
    for left_index in 1..=left.len() {
        let mut current = vec![left_index; right.len() + 1];
        for right_index in 1..=right.len() {
            let substitution = previous[right_index - 1]
                + usize::from(left[left_index - 1] != right[right_index - 1]);
            current[right_index] = (current[right_index - 1] + 1)
                .min(previous[right_index] + 1)
                .min(substitution);
        }
        previous = current;
    }
    previous[right.len()]
}

/// `suggestKnownField`.
pub fn suggest_known_field(unknown: &[u16], known_fields: &[&str]) -> Option<String> {
    let mut ranked: Vec<(&str, usize)> = known_fields
        .iter()
        .map(|field| (*field, levenshtein_distance(unknown, &js(field))))
        .collect();
    ranked.sort_by(|left, right| {
        left.1
            .cmp(&right.1)
            .then_with(|| compare_js(&js(left.0), &js(right.0)))
    });
    let (field, distance) = *ranked.first()?;
    let field_length = js(field).len();
    let threshold = 1.max(3.min(unknown.len().max(field_length) / 3));
    (distance <= threshold).then(|| field.to_owned())
}
