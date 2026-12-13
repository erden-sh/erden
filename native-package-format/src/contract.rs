//! `contract.ts`: the V1 constants, the portable path rules and the collision rules.

use std::cmp::Ordering;
use std::collections::HashMap;

use crate::error::{ErrorCode, FixtureError};
use crate::js;

pub const PACKAGE_FORMAT_VERSION: u32 = 1;
pub const ARCHIVE_ROOT: &str = "package/";
pub const GENERATED_MANIFEST_PATH: &str = ".erden/package-manifest.json";
pub const GENERATED_MANIFEST_ARCHIVE_PATH: &str = "package/.erden/package-manifest.json";
pub const TAR_BLOCK_SIZE: usize = 512;

/// `ReferenceExtractionLimits`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReferenceExtractionLimits {
    pub max_entries: u64,
    pub max_entry_bytes: u64,
    pub max_decompressed_bytes: u64,
    pub max_compression_ratio: f64,
    pub max_path_depth: u64,
    pub max_path_bytes: u64,
}

pub const REFERENCE_EXTRACTION_LIMITS: ReferenceExtractionLimits = ReferenceExtractionLimits {
    max_entries: 10_000,
    max_entry_bytes: 64 * 1024 * 1024,
    max_decompressed_bytes: 512 * 1024 * 1024,
    max_compression_ratio: 200.0,
    max_path_depth: 32,
    max_path_bytes: 240,
};

fn is_forbidden_character(character: char) -> bool {
    matches!(
        character,
        '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\u{0}'..='\u{1F}' | '\u{7F}'
    )
}

/// `/^(?:CON|PRN|AUX|NUL|COM[1-9¹²³]|LPT[1-9¹²³]|CONIN\$|CONOUT\$)(?:\..*)?$/iu`. Under `/iu` only ASCII letters
/// fold onto these names, and `.` stops at a line terminator.
fn is_reserved_basename(segment: &str) -> bool {
    fn rest_is_extension(rest: &str) -> bool {
        match rest.strip_prefix('.') {
            None => rest.is_empty(),
            Some(tail) => !tail
                .chars()
                .any(|c| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')),
        }
    }
    fn strip_ascii_ci<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
        let head = value.get(..prefix.len())?;
        head.eq_ignore_ascii_case(prefix)
            .then(|| &value[prefix.len()..])
    }
    for name in ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"] {
        if strip_ascii_ci(segment, name).is_some_and(rest_is_extension) {
            return true;
        }
    }
    for name in ["COM", "LPT"] {
        if let Some(rest) = strip_ascii_ci(segment, name) {
            let mut chars = rest.chars();
            if let Some(digit) = chars.next()
                && matches!(digit, '1'..='9' | '\u{B9}' | '\u{B2}' | '\u{B3}')
                && rest_is_extension(chars.as_str())
            {
                return true;
            }
        }
    }
    false
}

fn assert_portable_segment(segment: &str, original: &str) -> Result<(), FixtureError> {
    if segment == ".." {
        return Err(FixtureError::new(
            ErrorCode::TraversalPath,
            format!(
                "Package path traverses its root: {}",
                js::json_string(original)
            ),
        ));
    }
    if segment == "." || segment.is_empty() {
        return Err(FixtureError::new(
            ErrorCode::NonNormalizedPath,
            format!(
                "Package path has an empty or dot segment: {}",
                js::json_string(original)
            ),
        ));
    }
    if segment.ends_with('.') || segment.ends_with(' ') {
        return Err(FixtureError::new(
            ErrorCode::ReservedName,
            format!(
                "Package path has a segment ending in a dot or space: {}",
                js::json_string(original)
            ),
        ));
    }
    if segment.chars().any(is_forbidden_character) || is_reserved_basename(segment) {
        return Err(FixtureError::new(
            ErrorCode::ReservedName,
            format!(
                "Package path is not portable to Windows: {}",
                js::json_string(original)
            ),
        ));
    }
    Ok(())
}

/// `normalizePackagePath`: the sole V1 representation of a logical package path, or the rule it breaks.
///
/// A Rust string cannot hold an unpaired surrogate, so the TypeScript `invalid-utf8` check has no input here; the
/// manifest decoder reports that case itself.
pub fn normalize_package_path(input: &str) -> Result<String, FixtureError> {
    if input.is_empty() {
        return Err(FixtureError::new(
            ErrorCode::EmptyPath,
            "Package path must not be empty",
        ));
    }
    if input.starts_with('/') || input.starts_with('\\') {
        return Err(FixtureError::new(
            ErrorCode::AbsolutePath,
            format!("Package path must be relative: {}", js::json_string(input)),
        ));
    }
    let bytes = input.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(FixtureError::new(
            ErrorCode::DrivePath,
            format!(
                "Package path must not use a Windows drive prefix: {}",
                js::json_string(input)
            ),
        ));
    }
    let normalized = js::nfc(&input.replace('\\', "/")).into_owned();
    if normalized.starts_with("//") {
        return Err(FixtureError::new(
            ErrorCode::AbsolutePath,
            format!(
                "Package path must not use a UNC root: {}",
                js::json_string(input)
            ),
        ));
    }
    let segments: Vec<&str> = normalized.split('/').collect();
    for segment in &segments {
        assert_portable_segment(segment, input)?;
    }
    if segments.len() as u64 > REFERENCE_EXTRACTION_LIMITS.max_path_depth {
        return Err(FixtureError::new(
            ErrorCode::LimitDepth,
            format!(
                "Package path exceeds {} segments: {}",
                REFERENCE_EXTRACTION_LIMITS.max_path_depth,
                js::json_string(input)
            ),
        ));
    }
    if normalized.len() as u64 > REFERENCE_EXTRACTION_LIMITS.max_path_bytes {
        return Err(FixtureError::new(
            ErrorCode::LimitPathSize,
            format!(
                "Package path exceeds {} UTF-8 bytes: {}",
                REFERENCE_EXTRACTION_LIMITS.max_path_bytes,
                js::json_string(input)
            ),
        ));
    }
    Ok(normalized)
}

/// `portablePathCollisionKey`: NFC, full upper case, full lower case (with final sigma), NFC.
pub fn portable_path_collision_key(path: &str) -> String {
    let folded = js::nfc(path).to_uppercase().to_lowercase();
    js::nfc(&folded).into_owned()
}

/// `comparePortablePaths`: UTF-8 bytewise order.
pub fn compare_portable_paths(left: &str, right: &str) -> Ordering {
    left.as_bytes().cmp(right.as_bytes())
}

pub fn is_package_format_version_compatible(version: f64) -> bool {
    version == f64::from(PACKAGE_FORMAT_VERSION)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathKind {
    Directory,
    File,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortablePathRecord {
    pub path: String,
    pub kind: PathKind,
}

fn ancestors(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/')
        .map(move |(index, _)| &path[..index])
}

/// `PortablePathConflictTracker`: the rules of [`assert_no_portable_path_conflicts`], one record at a time.
#[derive(Default)]
pub struct PortablePathConflictTracker {
    exact: HashMap<String, PathKind>,
    canonical: HashMap<String, String>,
    folded: HashMap<String, String>,
    descendants: HashMap<String, String>,
}

impl PortablePathConflictTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, path: &str, kind: PathKind) -> Result<(), FixtureError> {
        if self.exact.contains_key(path) {
            return Err(FixtureError::new(
                ErrorCode::DuplicatePath,
                format!("Duplicate normalized package path: {path}"),
            ));
        }
        let nfc = js::nfc(path).into_owned();
        if let Some(conflicting) = self.canonical.get(&nfc) {
            return Err(FixtureError::new(
                ErrorCode::UnicodeConflict,
                format!("Unicode-equivalent package paths conflict: {conflicting} and {path}"),
            ));
        }
        let key = portable_path_collision_key(&nfc);
        if let Some(conflicting) = self.folded.get(&key) {
            return Err(FixtureError::new(
                ErrorCode::CaseConflict,
                format!("Case-insensitive package paths conflict: {conflicting} and {path}"),
            ));
        }
        for ancestor in ancestors(path) {
            if self.exact.get(ancestor) == Some(&PathKind::File) {
                return Err(FixtureError::new(
                    ErrorCode::ConflictingPath,
                    format!("File path {ancestor} conflicts with descendant {path}"),
                ));
            }
        }
        if kind == PathKind::File
            && let Some(descendant) = self.descendants.get(path)
        {
            return Err(FixtureError::new(
                ErrorCode::ConflictingPath,
                format!("File path {path} conflicts with descendant {descendant}"),
            ));
        }
        self.exact.insert(path.to_owned(), kind);
        self.canonical.insert(nfc, path.to_owned());
        self.folded.insert(key, path.to_owned());
        for ancestor in ancestors(path) {
            self.descendants
                .insert(ancestor.to_owned(), path.to_owned());
        }
        Ok(())
    }
}

/// `assertNoPortablePathConflicts`: reject exact, NFC, case-folded, and file-vs-descendant collisions.
pub fn assert_no_portable_path_conflicts(
    records: &[PortablePathRecord],
) -> Result<(), FixtureError> {
    let mut exact: HashMap<&str, PathKind> = HashMap::new();
    let mut canonical: HashMap<String, &str> = HashMap::new();
    let mut folded: HashMap<String, &str> = HashMap::new();
    for record in records {
        if exact.contains_key(record.path.as_str()) {
            return Err(FixtureError::new(
                ErrorCode::DuplicatePath,
                format!("Duplicate normalized package path: {}", record.path),
            ));
        }
        exact.insert(&record.path, record.kind);
        let nfc = js::nfc(&record.path).into_owned();
        if let Some(conflicting) = canonical.get(&nfc)
            && *conflicting != record.path
        {
            return Err(FixtureError::new(
                ErrorCode::UnicodeConflict,
                format!(
                    "Unicode-equivalent package paths conflict: {conflicting} and {}",
                    record.path
                ),
            ));
        }
        let key = portable_path_collision_key(&nfc);
        canonical.insert(nfc, &record.path);
        if let Some(conflicting) = folded.get(&key)
            && *conflicting != record.path
        {
            return Err(FixtureError::new(
                ErrorCode::CaseConflict,
                format!(
                    "Case-insensitive package paths conflict: {conflicting} and {}",
                    record.path
                ),
            ));
        }
        folded.insert(key, &record.path);
    }
    for record in records {
        for ancestor in ancestors(&record.path) {
            if exact.get(ancestor) == Some(&PathKind::File) {
                return Err(FixtureError::new(
                    ErrorCode::ConflictingPath,
                    format!(
                        "File path {ancestor} conflicts with descendant {}",
                        record.path
                    ),
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_names() {
        assert!(is_reserved_basename("con"));
        assert!(is_reserved_basename("Com\u{B9}.txt"));
        assert!(is_reserved_basename("CONIN$"));
        assert!(!is_reserved_basename("CONINX"));
        assert!(!is_reserved_basename("con.\u{2028}"));
        assert!(!is_reserved_basename("COM0"));
    }
}
