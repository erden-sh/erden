//! constants.ts, requires.ts and the field rules of schema.ts.

use std::cmp::Ordering;

use erden_package_format::semver;

use super::value::{JsStr, compare_js};
use crate::js::is_js_space;

pub const MANIFEST_SCHEMA_VERSION: u32 = 1;
pub const MANIFEST_JSON_SCHEMA_URL: &str = "https://erden.dev/schemas/manifest/v1.json";

/// `MANIFEST_FILENAMES`.
pub const MANIFEST_FILENAMES: [&str; 5] = [
    "erden.config.json",
    "erden.config.jsonc",
    "erden.config.yml",
    "erden.config.yaml",
    "erden.config.toml",
];

/// `ManifestFormat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestFormat {
    Json,
    Jsonc,
    Yaml,
    Toml,
}

impl ManifestFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Jsonc => "jsonc",
            Self::Yaml => "yaml",
            Self::Toml => "toml",
        }
    }
}

/// `ManifestSerializationFormat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestSerializationFormat {
    Json,
    Jsonc,
    Yml,
    Yaml,
    Toml,
}

/// `manifestFormatForFilename`.
pub fn manifest_format_for_filename(filename: &str) -> Option<ManifestFormat> {
    Some(match filename {
        "erden.config.json" => ManifestFormat::Json,
        "erden.config.jsonc" => ManifestFormat::Jsonc,
        "erden.config.yml" | "erden.config.yaml" => ManifestFormat::Yaml,
        "erden.config.toml" => ManifestFormat::Toml,
        _ => return None,
    })
}

/// `manifestFormatForExplicitFilename`.
pub fn manifest_format_for_explicit_filename(filename: &str) -> Option<ManifestFormat> {
    if filename.ends_with(".json") {
        Some(ManifestFormat::Json)
    } else if filename.ends_with(".jsonc") {
        Some(ManifestFormat::Jsonc)
    } else if filename.ends_with(".yml") || filename.ends_with(".yaml") {
        Some(ManifestFormat::Yaml)
    } else if filename.ends_with(".toml") {
        Some(ManifestFormat::Toml)
    } else {
        None
    }
}

/// `MANIFEST_REQUIRES_SINCE`.
pub const MANIFEST_REQUIRES_SINCE: &str = "0.3.0";

/// `MANIFEST_FIELD_SINCE`, sorted by field.
pub const MANIFEST_FIELD_SINCE: [(&str, &str); 4] = [
    ("futureFlags", "0.4.0"),
    ("lint", "0.3.0"),
    ("provides", "0.3.0"),
    ("requires", MANIFEST_REQUIRES_SINCE),
];

/// `isExactToolsVersion`: `semver.valid(value) === value`.
pub fn is_exact_tools_version(value: &str) -> bool {
    semver::valid(value).as_deref() == Some(value)
}

/// `semver.gt(left, right)` for valid versions.
pub fn semver_gt(left: &str, right: &str) -> bool {
    semver::compare(left, right) == Some(Ordering::Greater)
}

/// `requiresNewerTools`.
pub fn requires_newer_tools(required: &str, tools: &str) -> bool {
    semver_gt(required, tools)
}

/// `minimumToolsVersionForFields`: the newest release among the fields, with the field that needs it.
pub fn minimum_tools_version_for_fields(
    fields: &[JsStr],
    since: &[(&str, &str)],
) -> Option<(String, String)> {
    let mut sorted: Vec<&JsStr> = fields.iter().collect();
    sorted.sort_by(|left, right| compare_js(left, right));
    let mut newest: Option<(String, String)> = None;
    for field in sorted {
        let Some(name) = String::from_utf16(field).ok() else {
            continue;
        };
        let Some((_, version)) = since.iter().find(|(key, _)| *key == name) else {
            continue;
        };
        if !semver_gt(version, MANIFEST_REQUIRES_SINCE) {
            continue;
        }
        if newest
            .as_ref()
            .is_none_or(|(current, _)| semver_gt(version, current))
        {
            newest = Some(((*version).to_owned(), name));
        }
    }
    newest
}

/// `isCitationRootName`: well formed, first and last characters not JavaScript white space.
pub fn is_citation_root_name(value: &str) -> bool {
    match (value.chars().next(), value.chars().last()) {
        (Some(first), Some(last)) => !is_js_space(first) && !is_js_space(last),
        _ => false,
    }
}

/// `isLintRuleName`: `/^erden\/[a-z][a-z0-9]*(?:-[a-z0-9]+)*$/u`.
pub fn is_lint_rule_name(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("erden/") else {
        return false;
    };
    let mut parts = rest.split('-');
    let first = parts.next().unwrap_or("");
    let first_ok = first.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && first
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit());
    first_ok
        && parts.all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
}

/// `isFutureFlagName`: `/^[a-z][A-Za-z0-9]*$/u`.
pub fn is_future_flag_name(value: &str) -> bool {
    value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

/// Schema `isTrimmed`: `value.trim() === value`.
pub fn is_trimmed(value: &str) -> bool {
    crate::js::trim(value) == value
}
