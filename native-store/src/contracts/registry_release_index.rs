//! The parts of packages/contracts/src/registry-release-index (model.ts) the dependency resolver uses: the plain JSON
//! value a registry answers with ([`JsonValue`]), the compact release-index decoders, the canonical registry JSON bytes
//! and the release-index reader boundary ([`RegistryReleaseIndexReader`]).
//!
//! A registry answer is untrusted data, so the decoders take a [`JsonValue`] (the value `JSON.parse` would give) rather
//! than a typed record: an extra key, a wrong type or a hostile shape is refused exactly where the TypeScript refuses it.

use std::cmp::Ordering;

use erden_package_format::{semver, version_order};

use crate::contracts::identity::{
    is_canonical_ontology_iri, is_registry_origin, is_scoped_alias, normalize_registry_origin,
};
use crate::contracts::lock::{LockPackageEdge, LockToolRequirement, LockToolchain, limits};
use crate::js::{compare_utf16, is_safe_integer, is_sha256_hex, json_string, number_to_string};

// ---------------------------------------------------------------------------------------------------------------
// JSON values

/// A JavaScript plain data value as `JSON.parse` produces it. Objects keep JavaScript's own-property order: build them
/// with [`JsonValue::object`], which puts integer-index keys first in ascending order and lets a repeated key replace
/// the earlier value in place.
#[derive(Debug, Clone, PartialEq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

/// Whether a property name is an array index (a canonical decimal below 2^32 - 1), which JavaScript orders first.
fn array_index(key: &str) -> Option<u32> {
    if key.is_empty()
        || (key.len() > 1 && key.starts_with('0'))
        || !key.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    key.parse::<u64>()
        .ok()
        .filter(|value| *value < u64::from(u32::MAX))
        .map(|value| value as u32)
}

impl JsonValue {
    /// An object with JavaScript's property order.
    pub fn object<K: Into<String>>(entries: impl IntoIterator<Item = (K, JsonValue)>) -> Self {
        let mut ordered: Vec<(String, JsonValue)> = Vec::new();
        for (key, value) in entries {
            let key = key.into();
            if let Some(existing) = ordered.iter_mut().find(|(name, _)| *name == key) {
                existing.1 = value;
            } else {
                ordered.push((key, value));
            }
        }
        let (mut indexed, named): (Vec<_>, Vec<_>) = ordered
            .into_iter()
            .partition(|(key, _)| array_index(key).is_some());
        indexed.sort_by_key(|(key, _)| array_index(key));
        indexed.extend(named);
        JsonValue::Object(indexed)
    }

    pub fn string(value: impl Into<String>) -> Self {
        JsonValue::String(value.into())
    }

    /// `JSON.parse` of a text, through the package-format parser (V8 semantics). Unpaired surrogates read as U+FFFD.
    pub fn parse(text: &str) -> Option<Self> {
        use erden_package_format::json::{self, Node};
        let document = json::parse(text).ok()?;
        fn convert(document: &json::Document, id: json::NodeId) -> JsonValue {
            match document.node(id) {
                Node::Null => JsonValue::Null,
                Node::Bool(value) => JsonValue::Bool(*value),
                Node::Number(value) => JsonValue::Number(*value),
                Node::String(units) => JsonValue::String(String::from_utf16_lossy(units)),
                Node::Array(items) => {
                    JsonValue::Array(items.iter().map(|item| convert(document, *item)).collect())
                }
                Node::Object(entries) => JsonValue::object(entries.iter().map(|(key, value)| {
                    (String::from_utf16_lossy(key), convert(document, *value))
                })),
            }
        }
        Some(convert(&document, document.root))
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            JsonValue::String(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&[(String, JsonValue)]> {
        match self {
            JsonValue::Object(entries) => Some(entries),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[JsonValue]> {
        match self {
            JsonValue::Array(items) => Some(items),
            _ => None,
        }
    }

    /// An object's own property.
    pub fn get(&self, key: &str) -> Option<&JsonValue> {
        self.as_object()?
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }

    /// `JSON.stringify(value)`.
    pub fn stringify(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, None, 0);
        out
    }

    /// `JSON.stringify(value, null, indent)`.
    pub fn stringify_pretty(&self, indent: usize) -> String {
        let mut out = String::new();
        self.write(&mut out, Some(indent), 0);
        out
    }

    fn write(&self, out: &mut String, indent: Option<usize>, depth: usize) {
        let newline = |out: &mut String, level: usize| {
            if let Some(width) = indent {
                out.push('\n');
                out.extend(std::iter::repeat_n(' ', width * level));
            }
        };
        match self {
            JsonValue::Null => out.push_str("null"),
            JsonValue::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
            JsonValue::Number(value) => {
                if value.is_finite() {
                    out.push_str(&number_to_string(*value));
                } else {
                    out.push_str("null");
                }
            }
            JsonValue::String(value) => out.push_str(&json_string(value)),
            JsonValue::Array(items) => {
                if items.is_empty() {
                    out.push_str("[]");
                    return;
                }
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    newline(out, depth + 1);
                    item.write(out, indent, depth + 1);
                }
                newline(out, depth);
                out.push(']');
            }
            JsonValue::Object(entries) => {
                if entries.is_empty() {
                    out.push_str("{}");
                    return;
                }
                out.push('{');
                for (index, (key, value)) in entries.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    newline(out, depth + 1);
                    out.push_str(&json_string(key));
                    out.push(':');
                    if indent.is_some() {
                        out.push(' ');
                    }
                    value.write(out, indent, depth + 1);
                }
                newline(out, depth);
                out.push('}');
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Errors and limits

/// `REGISTRY_RELEASE_INDEX_LIMITS`.
pub mod index_limits {
    pub const FIXED_PAGE_ITEMS: usize = 32;
    pub const MAX_DEPENDENCIES_PER_RELEASE: usize = 1_024;
    pub const MAX_DEPENDENCY_EDGES_PER_PAGE: usize = 32 * 1_024;
    pub const MAX_RELEASE_HISTORY: f64 = 2_048.0;
    pub const MAX_RELEASE_ENCODED_BYTES: usize = 14 * 1024 * 1024;
    pub const MAX_PAGE_ENCODED_BYTES: usize = 16 * 1024 * 1024;
    pub const MAX_ENVELOPE_ENCODED_BYTES: usize = 64 * 1024;
    pub const MAX_CURSOR_BYTES: usize = 1_024;
    pub const MAX_WATERMARK_BYTES: usize = 256;
    pub const MAX_PAGES: f64 = 64.0;
    pub const MAX_RESOLVER_METADATA_BYTES: u64 = 128 * 1024 * 1024;
}

/// `RegistryReleaseIndexErrorCode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryReleaseIndexErrorCode {
    CursorInvalid,
    InputInvalid,
    LimitExceeded,
    StateConflict,
    Unavailable,
}

impl RegistryReleaseIndexErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CursorInvalid => "REGISTRY_INDEX_CURSOR_INVALID",
            Self::InputInvalid => "REGISTRY_INDEX_INPUT_INVALID",
            Self::LimitExceeded => "REGISTRY_INDEX_LIMIT_EXCEEDED",
            Self::StateConflict => "REGISTRY_INDEX_STATE_CONFLICT",
            Self::Unavailable => "REGISTRY_INDEX_UNAVAILABLE",
        }
    }
}

/// `RegistryReleaseIndexError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryReleaseIndexError {
    pub code: RegistryReleaseIndexErrorCode,
    pub message: String,
}

/// `registryIndexInputInvalid()`.
pub fn registry_index_input_invalid() -> RegistryReleaseIndexError {
    RegistryReleaseIndexError {
        code: RegistryReleaseIndexErrorCode::InputInvalid,
        message: "The registry release-index input is invalid".to_owned(),
    }
}

fn limit_exceeded() -> RegistryReleaseIndexError {
    RegistryReleaseIndexError {
        code: RegistryReleaseIndexErrorCode::LimitExceeded,
        message: "The registry release-index document exceeds a closed limit".to_owned(),
    }
}

type Decoded<T> = Result<T, RegistryReleaseIndexError>;

// ---------------------------------------------------------------------------------------------------------------
// Models

/// `RegistryIndexRelease`; its dependencies have the lock edge's shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryIndexRelease {
    pub version: String,
    pub archive_sha256: String,
    pub toolchain: LockToolchain,
    pub dependencies: Vec<LockPackageEdge>,
}

/// `RegistryAliasResolutionV1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryAliasResolution {
    pub registry_origin: String,
    pub alias: String,
    pub canonical_iri: String,
}

/// `RegistryReleaseIndexPageV1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryReleaseIndexPage {
    pub registry_origin: String,
    pub canonical_iri: String,
    pub watermark: String,
    pub page_ordinal: u64,
    pub release_count: u64,
    pub releases: Vec<RegistryIndexRelease>,
    pub next_cursor: Option<String>,
}

// ---------------------------------------------------------------------------------------------------------------
// Field decoders

fn exact_keys<'a>(input: &'a JsonValue, names: &[&str]) -> Decoded<&'a [(String, JsonValue)]> {
    let entries = input.as_object().ok_or_else(registry_index_input_invalid)?;
    let mut actual: Vec<&str> = entries.iter().map(|(key, _)| key.as_str()).collect();
    let mut wanted: Vec<&str> = names.to_vec();
    actual.sort_by(|a, b| compare_utf16(a, b));
    wanted.sort_by(|a, b| compare_utf16(a, b));
    if actual != wanted {
        return Err(registry_index_input_invalid());
    }
    Ok(entries)
}

fn data<'a>(entries: &'a [(String, JsonValue)], name: &str) -> Decoded<&'a JsonValue> {
    entries
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
        .ok_or_else(registry_index_input_invalid)
}

fn bounded_string(input: &JsonValue, maximum: usize) -> Decoded<&str> {
    match input {
        JsonValue::String(value) if value.len() <= maximum => Ok(value),
        _ => Err(registry_index_input_invalid()),
    }
}

/// `/^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/u`.
pub fn is_exact_semver_text(value: &str) -> bool {
    fn numeric(part: &str) -> bool {
        !part.is_empty()
            && part.bytes().all(|b| b.is_ascii_digit())
            && (part == "0" || !part.starts_with('0'))
    }
    fn identifiers(part: &str) -> bool {
        part.split('.').all(|item| {
            !item.is_empty() && item.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    }
    let (rest, build) = match value.split_once('+') {
        Some((rest, build)) => (rest, Some(build)),
        None => (value, None),
    };
    if build.is_some_and(|build| !identifiers(build)) {
        return false;
    }
    let (core, prerelease) = match rest.split_once('-') {
        Some((core, prerelease)) => (core, Some(prerelease)),
        None => (rest, None),
    };
    if prerelease.is_some_and(|prerelease| !identifiers(prerelease)) {
        return false;
    }
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3 && parts.iter().all(|part| numeric(part))
}

/// `decodeRegistryExactVersion`.
pub fn decode_registry_exact_version(input: &JsonValue) -> Decoded<String> {
    let value = bounded_string(input, limits::MAX_SCALAR_BYTES)?;
    if !is_exact_semver_text(value) || semver::valid(value).is_none() {
        return Err(registry_index_input_invalid());
    }
    Ok(value.to_owned())
}

fn digest(input: &JsonValue) -> Decoded<String> {
    match input {
        JsonValue::String(value) if is_sha256_hex(value) => Ok(value.clone()),
        _ => Err(registry_index_input_invalid()),
    }
}

fn canonical_iri(input: &JsonValue) -> Decoded<String> {
    let value = bounded_string(input, limits::MAX_SCALAR_BYTES)?;
    if !is_canonical_ontology_iri(value) {
        return Err(registry_index_input_invalid());
    }
    Ok(value.to_owned())
}

fn registry_origin(input: &JsonValue) -> Decoded<String> {
    let value = bounded_string(input, limits::MAX_SCALAR_BYTES)?;
    if !is_registry_origin(value) || normalize_registry_origin(value).as_deref() != Some(value) {
        return Err(registry_index_input_invalid());
    }
    Ok(value.to_owned())
}

fn alias(input: &JsonValue) -> Decoded<String> {
    let value = bounded_string(input, limits::MAX_SCALAR_BYTES)?;
    if !is_scoped_alias(value) {
        return Err(registry_index_input_invalid());
    }
    Ok(value.to_owned())
}

fn cursor_value(input: &JsonValue, maximum: usize) -> Decoded<String> {
    let value = bounded_string(input, maximum)?;
    if value.is_empty()
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(registry_index_input_invalid());
    }
    Ok(value.to_owned())
}

fn nonnegative(input: &JsonValue) -> Decoded<u64> {
    match input {
        JsonValue::Number(value)
            if is_safe_integer(*value)
                && *value >= 0.0
                && !(*value == 0.0 && value.is_sign_negative()) =>
        {
            Ok(*value as u64)
        }
        _ => Err(registry_index_input_invalid()),
    }
}

/// `assertPlainDataTree` of model.ts: a JSON value is always plain, so only the object bound remains.
fn assert_plain_data_tree(input: &JsonValue, maximum_objects: usize) -> Decoded<()> {
    let mut pending = vec![input];
    let mut objects = 0usize;
    while let Some(value) = pending.pop() {
        match value {
            JsonValue::Array(items) => {
                objects += 1;
                if objects > maximum_objects {
                    return Err(registry_index_input_invalid());
                }
                pending.extend(items.iter());
            }
            JsonValue::Object(entries) => {
                objects += 1;
                if objects > maximum_objects {
                    return Err(registry_index_input_invalid());
                }
                pending.extend(entries.iter().map(|(_, value)| value));
            }
            _ => {}
        }
    }
    Ok(())
}

fn dense(input: &JsonValue, maximum: usize) -> Decoded<&[JsonValue]> {
    match input {
        JsonValue::Array(items) if items.len() <= maximum => Ok(items),
        _ => Err(registry_index_input_invalid()),
    }
}

fn decode_tool_requirement(input: &JsonValue) -> Decoded<LockToolRequirement> {
    let value = exact_keys(input, &["sha256", "version"])?;
    Ok(LockToolRequirement {
        version: decode_registry_exact_version(data(value, "version")?)?,
        sha256: digest(data(value, "sha256")?)?,
    })
}

fn decode_toolchain(input: &JsonValue) -> Decoded<LockToolchain> {
    let value = exact_keys(input, &["reasoner", "validator"])?;
    Ok(LockToolchain {
        validator: decode_tool_requirement(data(value, "validator")?)?,
        reasoner: decode_tool_requirement(data(value, "reasoner")?)?,
    })
}

fn decode_dependency(input: &JsonValue) -> Decoded<LockPackageEdge> {
    let value = exact_keys(
        input,
        &["archiveSha256", "canonicalIri", "requested", "version"],
    )?;
    let requested = bounded_string(data(value, "requested")?, limits::MAX_SCALAR_BYTES)?;
    if !semver::valid_range(requested) {
        return Err(registry_index_input_invalid());
    }
    Ok(LockPackageEdge {
        requested: requested.to_owned(),
        canonical_iri: canonical_iri(data(value, "canonicalIri")?)?,
        version: decode_registry_exact_version(data(value, "version")?)?,
        archive_sha256: digest(data(value, "archiveSha256")?)?,
    })
}

/// `preflightRegistryIndexReleaseCollections`.
fn preflight_release_collections(input: &JsonValue) -> Decoded<()> {
    let value = exact_keys(
        input,
        &["archiveSha256", "dependencies", "toolchain", "version"],
    )?;
    match data(value, "dependencies")? {
        JsonValue::Array(items) if items.len() <= index_limits::MAX_DEPENDENCIES_PER_RELEASE => {
            Ok(())
        }
        _ => Err(registry_index_input_invalid()),
    }
}

/// `decodeRegistryIndexRelease`.
pub fn decode_registry_index_release(input: &JsonValue) -> Decoded<RegistryIndexRelease> {
    preflight_release_collections(input)?;
    assert_plain_data_tree(input, 100_000)?;
    let value = exact_keys(
        input,
        &["archiveSha256", "dependencies", "toolchain", "version"],
    )?;
    let dependencies = dense(
        data(value, "dependencies")?,
        index_limits::MAX_DEPENDENCIES_PER_RELEASE,
    )?
    .iter()
    .map(decode_dependency)
    .collect::<Decoded<Vec<_>>>()?;
    for pair in dependencies.windows(2) {
        if compare_utf16(&pair[0].canonical_iri, &pair[1].canonical_iri) != Ordering::Less {
            return Err(registry_index_input_invalid());
        }
    }
    Ok(RegistryIndexRelease {
        version: decode_registry_exact_version(data(value, "version")?)?,
        archive_sha256: digest(data(value, "archiveSha256")?)?,
        toolchain: decode_toolchain(data(value, "toolchain")?)?,
        dependencies,
    })
}

/// `decodeRegistryAliasResolution`.
pub fn decode_registry_alias_resolution(input: &JsonValue) -> Decoded<RegistryAliasResolution> {
    assert_plain_data_tree(input, 100_000)?;
    let value = exact_keys(
        input,
        &["alias", "canonicalIri", "registryOrigin", "schema"],
    )?;
    if data(value, "schema")?.as_str() != Some("erden.registry-alias-resolution/v1") {
        return Err(registry_index_input_invalid());
    }
    Ok(RegistryAliasResolution {
        registry_origin: registry_origin(data(value, "registryOrigin")?)?,
        alias: alias(data(value, "alias")?)?,
        canonical_iri: canonical_iri(data(value, "canonicalIri")?)?,
    })
}

const PAGE_KEYS: [&str; 8] = [
    "canonicalIri",
    "nextCursor",
    "pageOrdinal",
    "registryOrigin",
    "releaseCount",
    "releases",
    "schema",
    "watermark",
];

/// `decodeRegistryReleaseIndexPage`.
pub fn decode_registry_release_index_page(input: &JsonValue) -> Decoded<RegistryReleaseIndexPage> {
    let preflight = exact_keys(input, &PAGE_KEYS)?;
    let raw_releases = dense(data(preflight, "releases")?, index_limits::FIXED_PAGE_ITEMS)?;
    let value = exact_keys(input, &PAGE_KEYS)?;
    if data(value, "schema")?.as_str() != Some("erden.registry-release-index-page/v1") {
        return Err(registry_index_input_invalid());
    }
    let next_cursor = data(value, "nextCursor")?;
    let release_count = nonnegative(data(value, "releaseCount")?)?;
    let page_ordinal = nonnegative(data(value, "pageOrdinal")?)?;
    let next_cursor = match next_cursor {
        JsonValue::Null => None,
        other => Some(cursor_value(other, index_limits::MAX_CURSOR_BYTES)?),
    };
    let registry_origin = registry_origin(data(value, "registryOrigin")?)?;
    let canonical_iri = canonical_iri(data(value, "canonicalIri")?)?;
    let watermark = cursor_value(data(value, "watermark")?, index_limits::MAX_WATERMARK_BYTES)?;
    let mut probe = RegistryReleaseIndexPage {
        registry_origin,
        canonical_iri,
        watermark,
        page_ordinal,
        release_count,
        releases: Vec::new(),
        next_cursor,
    };
    let mut envelope_bytes = canonical_page_bytes(&probe).len();
    if raw_releases.len() > 1 {
        envelope_bytes += raw_releases.len() - 1;
    }
    if envelope_bytes > index_limits::MAX_ENVELOPE_ENCODED_BYTES {
        return Err(limit_exceeded());
    }
    if release_count == 0
        || release_count as f64 > index_limits::MAX_RELEASE_HISTORY
        || page_ordinal as f64 >= index_limits::MAX_PAGES
        || raw_releases.is_empty()
    {
        return Err(registry_index_input_invalid());
    }
    let mut edges = 0usize;
    let mut page_bytes = envelope_bytes;
    let mut previous: Option<String> = None;
    for raw in raw_releases {
        let release = decode_registry_index_release(raw)?;
        let release_bytes = canonical_release_bytes(&release).len();
        if release_bytes > index_limits::MAX_RELEASE_ENCODED_BYTES {
            return Err(limit_exceeded());
        }
        page_bytes += release_bytes - 1;
        if page_bytes > index_limits::MAX_PAGE_ENCODED_BYTES {
            return Err(limit_exceeded());
        }
        edges += release.dependencies.len();
        if edges > index_limits::MAX_DEPENDENCY_EDGES_PER_PAGE {
            return Err(registry_index_input_invalid());
        }
        if let Some(previous) = &previous
            && compare_registry_versions(previous, &release.version) != Ordering::Less
        {
            return Err(registry_index_input_invalid());
        }
        previous = Some(release.version.clone());
        probe.releases.push(release);
    }
    Ok(probe)
}

/// `compareRegistryVersions` (`rcompareVersions`): newest first. Invalid versions, which the decoders never let
/// through, compare equal.
pub fn compare_registry_versions(left: &str, right: &str) -> Ordering {
    version_order::rcompare_versions(left, right).unwrap_or(Ordering::Equal)
}

// ---------------------------------------------------------------------------------------------------------------
// Canonical registry JSON

fn push_tool(out: &mut String, tool: &LockToolRequirement) {
    out.push_str("{\"sha256\":");
    out.push_str(&json_string(&tool.sha256));
    out.push_str(",\"version\":");
    out.push_str(&json_string(&tool.version));
    out.push('}');
}

fn push_release(out: &mut String, release: &RegistryIndexRelease) {
    out.push_str("{\"archiveSha256\":");
    out.push_str(&json_string(&release.archive_sha256));
    out.push_str(",\"dependencies\":[");
    for (index, dependency) in release.dependencies.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str("{\"archiveSha256\":");
        out.push_str(&json_string(&dependency.archive_sha256));
        out.push_str(",\"canonicalIri\":");
        out.push_str(&json_string(&dependency.canonical_iri));
        out.push_str(",\"requested\":");
        out.push_str(&json_string(&dependency.requested));
        out.push_str(",\"version\":");
        out.push_str(&json_string(&dependency.version));
        out.push('}');
    }
    out.push_str("],\"toolchain\":{\"reasoner\":");
    push_tool(out, &release.toolchain.reasoner);
    out.push_str(",\"validator\":");
    push_tool(out, &release.toolchain.validator);
    out.push_str("},\"version\":");
    out.push_str(&json_string(&release.version));
    out.push('}');
}

/// `canonicalRegistryJsonBytes(release)`.
pub fn canonical_release_bytes(release: &RegistryIndexRelease) -> Vec<u8> {
    let mut out = String::new();
    push_release(&mut out, release);
    out.push('\n');
    out.into_bytes()
}

/// `canonicalRegistryJsonBytes(page)`.
pub fn canonical_page_bytes(page: &RegistryReleaseIndexPage) -> Vec<u8> {
    let mut out = String::from("{\"canonicalIri\":");
    out.push_str(&json_string(&page.canonical_iri));
    out.push_str(",\"nextCursor\":");
    match &page.next_cursor {
        Some(cursor) => out.push_str(&json_string(cursor)),
        None => out.push_str("null"),
    }
    out.push_str(",\"pageOrdinal\":");
    out.push_str(&number_to_string(page.page_ordinal as f64));
    out.push_str(",\"registryOrigin\":");
    out.push_str(&json_string(&page.registry_origin));
    out.push_str(",\"releaseCount\":");
    out.push_str(&number_to_string(page.release_count as f64));
    out.push_str(",\"releases\":[");
    for (index, release) in page.releases.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        push_release(&mut out, release);
    }
    out.push_str("],\"schema\":\"erden.registry-release-index-page/v1\",\"watermark\":");
    out.push_str(&json_string(&page.watermark));
    out.push_str("}\n");
    out.into_bytes()
}

/// `encodeRegistryIndexRelease`: the release revalidated, then its canonical bytes.
pub fn encode_registry_index_release(release: &RegistryIndexRelease) -> Decoded<Vec<u8>> {
    let decoded = decode_registry_index_release(&release_to_json(release))?;
    let bytes = canonical_release_bytes(&decoded);
    if bytes.len() > index_limits::MAX_RELEASE_ENCODED_BYTES {
        return Err(limit_exceeded());
    }
    Ok(bytes)
}

fn tool_to_json(tool: &LockToolRequirement) -> JsonValue {
    JsonValue::object([
        ("version", JsonValue::string(&tool.version)),
        ("sha256", JsonValue::string(&tool.sha256)),
    ])
}

/// A typed release as the plain value a registry sends.
pub fn release_to_json(release: &RegistryIndexRelease) -> JsonValue {
    JsonValue::object([
        ("version", JsonValue::string(&release.version)),
        ("archiveSha256", JsonValue::string(&release.archive_sha256)),
        (
            "toolchain",
            JsonValue::object([
                ("validator", tool_to_json(&release.toolchain.validator)),
                ("reasoner", tool_to_json(&release.toolchain.reasoner)),
            ]),
        ),
        (
            "dependencies",
            JsonValue::Array(
                release
                    .dependencies
                    .iter()
                    .map(|edge| {
                        JsonValue::object([
                            ("requested", JsonValue::string(&edge.requested)),
                            ("canonicalIri", JsonValue::string(&edge.canonical_iri)),
                            ("version", JsonValue::string(&edge.version)),
                            ("archiveSha256", JsonValue::string(&edge.archive_sha256)),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}

// ---------------------------------------------------------------------------------------------------------------
// Reader boundary

pub use crate::dependencies::RegistryError;

/// `RegistryReleaseIndexReaderShape`: the compact release-index transport. Answers are untrusted plain values;
/// `Ok(None)` is the TypeScript `null` (no such alias, page or release).
pub trait RegistryReleaseIndexReader {
    fn resolve_alias(
        &self,
        registry_origin: &str,
        alias: &str,
    ) -> Result<Option<JsonValue>, RegistryError>;
    fn list_page(
        &self,
        registry_origin: &str,
        canonical_iri: &str,
        cursor: Option<&str>,
    ) -> Result<Option<JsonValue>, RegistryError>;
    fn get_exact_release(
        &self,
        registry_origin: &str,
        canonical_iri: &str,
        version: &str,
    ) -> Result<Option<JsonValue>, RegistryError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn javascript_property_order() {
        let value = JsonValue::object([
            ("b", JsonValue::Null),
            ("10", JsonValue::Null),
            ("a", JsonValue::Null),
            ("2", JsonValue::Null),
            ("b", JsonValue::Bool(true)),
            ("01", JsonValue::Null),
        ]);
        assert_eq!(
            value.stringify(),
            r#"{"2":null,"10":null,"b":true,"a":null,"01":null}"#
        );
        assert_eq!(
            JsonValue::object([("a", JsonValue::Array(vec![JsonValue::Number(1.0)]))])
                .stringify_pretty(2),
            "{\n  \"a\": [\n    1\n  ]\n}"
        );
    }

    #[test]
    fn exact_semver_text() {
        assert!(is_exact_semver_text("1.0.0-rc.1+build.5"));
        assert!(!is_exact_semver_text("01.0.0"));
        assert!(!is_exact_semver_text("1.0"));
        assert!(!is_exact_semver_text("1.0.0-"));
    }
}
