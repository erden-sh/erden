//! The generated manifest of `reference-fixture.ts`: its types, canonical JSON bytes, strict decoder and semantic
//! rules (canonical IRIs, exact versions, coherent requested ranges, digests).

use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use sha2::{Digest, Sha256};

use crate::contract::{
    ARCHIVE_ROOT, GENERATED_MANIFEST_PATH, PACKAGE_FORMAT_VERSION, compare_portable_paths,
    is_package_format_version_compatible,
};
use crate::error::{ErrorCode, FixtureError};
use crate::json::{self, Document, Node, NodeId};
use crate::{js, semver, version_order};

/// `ReferenceResolvedDependency`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedDependency {
    pub requested: String,
    pub canonical_iri: String,
    pub version: String,
    pub archive_sha256: String,
}

/// `ReferenceToolRequirement`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolRequirement {
    pub version: String,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toolchain {
    pub validator: ToolRequirement,
    pub reasoner: ToolRequirement,
}

/// `PackageManifestFile`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestFile {
    /// The path as read; an unpaired surrogate (possible only in a decoded manifest) reads as U+FFFD here.
    pub path: String,
    pub byte_size: u64,
    pub sha256: String,
    pub executable: bool,
    /// The path's exact UTF-16 code units when a decoded manifest wrote an unpaired surrogate (`\udxxx`) in it, which
    /// JavaScript keeps and which [`crate::contract::normalize_package_path`] then rejects as `invalid-utf8`.
    pub unpaired_surrogate_path: Option<Vec<u16>>,
}

/// `PackageManifestV1`. `formatVersion`, `archiveRoot` and `generatedManifestPath` are the V1 constants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageManifest {
    pub canonical_iri: String,
    pub version: String,
    pub dependencies: Vec<ResolvedDependency>,
    pub toolchain: Toolchain,
    /// Shipped regular files except this generated manifest.
    pub files: Vec<ManifestFile>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[usize::from(byte >> 4)] as char);
        out.push(DIGITS[usize::from(byte & 15)] as char);
    }
    out
}

static SHA256_HEX: LazyLock<Regex> = LazyLock::new(|| Regex::new("^[0-9a-f]{64}$").expect("regex"));
static EXACT_SEMVER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-((?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)(?:\.(?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*))*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$",
    )
    .expect("regex")
});

fn integrity(message: impl Into<String>) -> FixtureError {
    FixtureError::new(ErrorCode::ManifestIntegrity, message)
}

pub(crate) fn is_sha256_hex(value: &str) -> bool {
    SHA256_HEX.is_match(value)
}

/// `compareDependencies`: canonical IRI, version, then requested constraint, bytewise.
pub fn compare_dependencies(left: &ResolvedDependency, right: &ResolvedDependency) -> Ordering {
    compare_portable_paths(&left.canonical_iri, &right.canonical_iri)
        .then_with(|| compare_portable_paths(&left.version, &right.version))
        .then_with(|| compare_portable_paths(&left.requested, &right.requested))
}

fn require_nonempty<'a>(value: &'a str, label: &str) -> Result<&'a str, FixtureError> {
    if value.is_empty() {
        return Err(integrity(format!("{label} must be a nonempty string")));
    }
    Ok(value)
}

fn parse_exact_semantic_version<'a>(value: &'a str, label: &str) -> Result<&'a str, FixtureError> {
    let text = require_nonempty(value, label)?;
    let Some(captures) = EXACT_SEMVER.captures(text) else {
        return Err(integrity(format!(
            "{label} must be an exact canonical semantic version"
        )));
    };
    if semver::valid(text).is_none() {
        return Err(integrity(format!(
            "{label} must be an exact canonical semantic version"
        )));
    }
    for index in 1..=3 {
        let component = captures.get(index).map_or("", |m| m.as_str());
        if !js::is_safe_integer(js::digits_to_number(component)) {
            return Err(integrity(format!(
                "{label} has a component outside the safe integer range"
            )));
        }
    }
    Ok(text)
}

fn semantic_version_satisfies(
    version: &str,
    requested: &str,
    label: &str,
) -> Result<(), FixtureError> {
    let range = require_nonempty(requested, label)?;
    if range != js::trim(range) {
        return Err(integrity(format!(
            "{label} is not a canonical semantic-version range"
        )));
    }
    let candidate = parse_exact_semantic_version(version, &format!("{label} resolved version"))?;
    if !version_order::is_supported_range(range) {
        return Err(integrity(format!(
            "{label} is not a valid semantic-version range"
        )));
    }
    if !version_order::satisfies_range(candidate, range) {
        return Err(integrity(format!(
            "{label} does not contain resolved version {version}"
        )));
    }
    Ok(())
}

/// The rule of `isCanonicalOntologyIri`: the WHATWG URL serialization, except that the host's letters may be in any
/// ASCII case.
pub fn is_canonical_iri(iri: &str) -> bool {
    let Ok(canonical) = url::Url::parse(iri) else {
        return false;
    };
    let href = canonical.as_str();
    if href == iri {
        return true;
    }
    let host = match (canonical.host_str(), canonical.port()) {
        (None, _) => String::new(),
        (Some(host), None) => host.to_owned(),
        (Some(host), Some(port)) => format!("{host}:{port}"),
    };
    let lead = format!("{}://", canonical.scheme());
    if host.is_empty()
        || !canonical.username().is_empty()
        || canonical.password().is_some_and(|p| !p.is_empty())
        || !iri.starts_with(&lead)
    {
        return false;
    }
    let rest = &iri.as_bytes()[lead.len()..];
    if rest.len() < host.len() {
        return false;
    }
    let written = &rest[..host.len()];
    if !written.iter().all(|byte| (0x21..=0x7e).contains(byte)) {
        return false;
    }
    let written = std::str::from_utf8(written).expect("ASCII");
    written.to_ascii_lowercase() == host
        && format!("{lead}{host}{}", &iri[lead.len() + host.len()..]) == href
}

fn assert_canonical_iri<'a>(value: &'a str, label: &str) -> Result<&'a str, FixtureError> {
    let iri = require_nonempty(value, label)?;
    if url::Url::parse(iri).is_err() {
        return Err(integrity(format!(
            "{label} must be an absolute canonical IRI"
        )));
    }
    if !is_canonical_iri(iri) {
        return Err(integrity(format!(
            "{label} must use its canonical absolute IRI serialization"
        )));
    }
    Ok(iri)
}

/// `assertManifestSemantics`.
pub fn assert_manifest_semantics(manifest: &PackageManifest) -> Result<(), FixtureError> {
    let package_iri = assert_canonical_iri(&manifest.canonical_iri, "manifest.canonicalIri")?;
    parse_exact_semantic_version(&manifest.version, "manifest.version")?;
    parse_exact_semantic_version(
        &manifest.toolchain.validator.version,
        "toolchain.validator.version",
    )?;
    parse_exact_semantic_version(
        &manifest.toolchain.reasoner.version,
        "toolchain.reasoner.version",
    )?;
    if !is_sha256_hex(&manifest.toolchain.validator.sha256)
        || !is_sha256_hex(&manifest.toolchain.reasoner.sha256)
    {
        return Err(integrity(
            "Toolchain digests must be lowercase SHA-256 values",
        ));
    }
    let mut dependency_iris: HashSet<&str> = HashSet::new();
    for dependency in &manifest.dependencies {
        let dependency_iri =
            assert_canonical_iri(&dependency.canonical_iri, "dependency.canonicalIri")?;
        if dependency_iri == package_iri || dependency_iris.contains(dependency_iri) {
            return Err(integrity(format!(
                "Dependency canonical IRI is self-referential or duplicated: {dependency_iri}"
            )));
        }
        dependency_iris.insert(dependency_iri);
        parse_exact_semantic_version(&dependency.version, "dependency.version")?;
        semantic_version_satisfies(
            &dependency.version,
            &dependency.requested,
            "dependency.requested",
        )?;
        if !is_sha256_hex(&dependency.archive_sha256) {
            return Err(integrity(
                "Dependency archive digest must be lowercase SHA-256",
            ));
        }
    }
    Ok(())
}

fn push_indent(out: &mut String, depth: usize) {
    out.push('\n');
    for _ in 0..depth {
        out.push_str("  ");
    }
}

fn push_field(out: &mut String, depth: usize, key: &str, first: bool) {
    if !first {
        out.push(',');
    }
    push_indent(out, depth);
    out.push_str(&js::json_string(key));
    out.push_str(": ");
}

fn push_str_field(out: &mut String, depth: usize, key: &str, value: &str, first: bool) {
    push_field(out, depth, key, first);
    out.push_str(&js::json_string(value));
}

fn push_tool(out: &mut String, depth: usize, key: &str, tool: &ToolRequirement, first: bool) {
    push_field(out, depth, key, first);
    out.push('{');
    push_str_field(out, depth + 1, "version", &tool.version, true);
    push_str_field(out, depth + 1, "sha256", &tool.sha256, false);
    push_indent(out, depth);
    out.push('}');
}

/// `encodeCanonicalPackageManifest`: `JSON.stringify(manifest, null, 2)` and a newline.
pub fn encode_canonical_package_manifest(manifest: &PackageManifest) -> Vec<u8> {
    let mut out = String::from("{");
    push_field(&mut out, 1, "formatVersion", true);
    out.push_str(&PACKAGE_FORMAT_VERSION.to_string());
    push_str_field(&mut out, 1, "archiveRoot", ARCHIVE_ROOT, false);
    push_str_field(
        &mut out,
        1,
        "generatedManifestPath",
        GENERATED_MANIFEST_PATH,
        false,
    );
    push_str_field(&mut out, 1, "canonicalIri", &manifest.canonical_iri, false);
    push_str_field(&mut out, 1, "version", &manifest.version, false);
    push_field(&mut out, 1, "dependencies", false);
    if manifest.dependencies.is_empty() {
        out.push_str("[]");
    } else {
        out.push('[');
        for (index, dependency) in manifest.dependencies.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            push_indent(&mut out, 2);
            out.push('{');
            push_str_field(&mut out, 3, "requested", &dependency.requested, true);
            push_str_field(
                &mut out,
                3,
                "canonicalIri",
                &dependency.canonical_iri,
                false,
            );
            push_str_field(&mut out, 3, "version", &dependency.version, false);
            push_str_field(
                &mut out,
                3,
                "archiveSha256",
                &dependency.archive_sha256,
                false,
            );
            push_indent(&mut out, 2);
            out.push('}');
        }
        push_indent(&mut out, 1);
        out.push(']');
    }
    push_field(&mut out, 1, "toolchain", false);
    out.push('{');
    push_tool(
        &mut out,
        2,
        "validator",
        &manifest.toolchain.validator,
        true,
    );
    push_tool(&mut out, 2, "reasoner", &manifest.toolchain.reasoner, false);
    push_indent(&mut out, 1);
    out.push('}');
    push_field(&mut out, 1, "files", false);
    if manifest.files.is_empty() {
        out.push_str("[]");
    } else {
        out.push('[');
        for (index, file) in manifest.files.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            push_indent(&mut out, 2);
            out.push('{');
            push_field(&mut out, 3, "path", true);
            match &file.unpaired_surrogate_path {
                Some(units) => json::push_json_utf16(&mut out, units),
                None => out.push_str(&js::json_string(&file.path)),
            }
            push_field(&mut out, 3, "byteSize", false);
            out.push_str(&file.byte_size.to_string());
            push_str_field(&mut out, 3, "sha256", &file.sha256, false);
            push_field(&mut out, 3, "executable", false);
            out.push_str(if file.executable { "true" } else { "false" });
            push_indent(&mut out, 2);
            out.push('}');
        }
        push_indent(&mut out, 1);
        out.push(']');
    }
    push_indent(&mut out, 0);
    out.push('}');
    out.push('\n');
    out.into_bytes()
}

struct Reader<'a> {
    document: &'a Document,
}

/// The decoded text of a UTF-16 string and, when it has an unpaired surrogate, its code units.
fn utf16_text(units: &[u16]) -> (String, Option<Vec<u16>>) {
    let text = String::from_utf16_lossy(units);
    let lone = char::decode_utf16(units.iter().copied()).any(|item| item.is_err());
    (text, lone.then(|| units.to_vec()))
}

impl Reader<'_> {
    fn node(&self, id: NodeId) -> &Node {
        self.document.node(id)
    }

    fn expect_object(&self, id: Option<NodeId>, label: &str) -> Result<NodeId, FixtureError> {
        match id.map(|id| self.node(id)) {
            Some(Node::Object(_)) => Ok(id.expect("object")),
            _ => Err(integrity(format!("{label} must be an object"))),
        }
    }

    fn expect_exact_keys(
        &self,
        id: NodeId,
        keys: &[&str],
        label: &str,
    ) -> Result<(), FixtureError> {
        let Node::Object(entries) = self.node(id) else {
            return Err(integrity(format!("{label} has missing or unknown fields")));
        };
        let mut actual: Vec<String> = entries
            .iter()
            .map(|(key, _)| String::from_utf16_lossy(key))
            .collect();
        let lone = entries.iter().any(|(key, _)| utf16_text(key).1.is_some());
        let mut expected: Vec<String> = keys.iter().map(|key| (*key).to_owned()).collect();
        actual.sort_by(|a, b| compare_portable_paths(a, b));
        expected.sort_by(|a, b| compare_portable_paths(a, b));
        if lone || actual != expected {
            return Err(integrity(format!("{label} has missing or unknown fields")));
        }
        Ok(())
    }

    /// `expectString`: the text, and the UTF-16 units when it holds an unpaired surrogate.
    fn expect_string_raw(
        &self,
        id: NodeId,
        key: &str,
        label: &str,
    ) -> Result<(String, Option<Vec<u16>>), FixtureError> {
        match self.document.get(id, key).map(|value| self.node(value)) {
            Some(Node::String(units)) => Ok(utf16_text(units)),
            _ => Err(integrity(format!("{label}.{key} must be a string"))),
        }
    }

    /// A string field that later rules compare against ASCII patterns or canonical forms. An unpaired surrogate
    /// (U+FFFD here) fails those rules exactly as the JavaScript string does, since none of them accept U+FFFD
    /// differently from a lone surrogate.
    fn expect_string(&self, id: NodeId, key: &str, label: &str) -> Result<String, FixtureError> {
        let (text, lone) = self.expect_string_raw(id, key, label)?;
        Ok(match lone {
            // Keep the value unequal to any valid string while staying a Rust string.
            Some(_) => format!("{text}\u{FFFD}"),
            None => text,
        })
    }

    fn expect_digest(&self, id: NodeId, key: &str, label: &str) -> Result<String, FixtureError> {
        let digest = self.expect_string(id, key, label)?;
        if !is_sha256_hex(&digest) {
            return Err(integrity(format!(
                "{label}.{key} is not a lowercase SHA-256 digest"
            )));
        }
        Ok(digest)
    }

    fn dependency(&self, id: NodeId, index: usize) -> Result<ResolvedDependency, FixtureError> {
        let label = format!("dependencies[{index}]");
        let object = self.expect_object(Some(id), &label)?;
        self.expect_exact_keys(
            object,
            &["requested", "canonicalIri", "version", "archiveSha256"],
            &label,
        )?;
        Ok(ResolvedDependency {
            requested: self.expect_string(object, "requested", &label)?,
            canonical_iri: self.expect_string(object, "canonicalIri", &label)?,
            version: self.expect_string(object, "version", &label)?,
            archive_sha256: self.expect_digest(object, "archiveSha256", &label)?,
        })
    }

    fn tool(&self, id: Option<NodeId>, label: &str) -> Result<ToolRequirement, FixtureError> {
        let object = self.expect_object(id, label)?;
        self.expect_exact_keys(object, &["version", "sha256"], label)?;
        Ok(ToolRequirement {
            version: self.expect_string(object, "version", label)?,
            sha256: self.expect_digest(object, "sha256", label)?,
        })
    }

    fn file(&self, id: NodeId, index: usize) -> Result<ManifestFile, FixtureError> {
        let label = format!("files[{index}]");
        let object = self.expect_object(Some(id), &label)?;
        self.expect_exact_keys(
            object,
            &["path", "byteSize", "sha256", "executable"],
            &label,
        )?;
        let byte_size = match self
            .document
            .get(object, "byteSize")
            .map(|value| self.node(value))
        {
            Some(Node::Number(value)) if js::is_safe_integer(*value) && *value >= 0.0 => {
                *value as u64
            }
            _ => {
                return Err(integrity(format!(
                    "{label}.byteSize must be a non-negative safe integer"
                )));
            }
        };
        let executable = match self
            .document
            .get(object, "executable")
            .map(|value| self.node(value))
        {
            Some(Node::Bool(value)) => *value,
            _ => return Err(integrity(format!("{label}.executable must be boolean"))),
        };
        let (path, unpaired_surrogate_path) = self.expect_string_raw(object, "path", &label)?;
        Ok(ManifestFile {
            path,
            byte_size,
            sha256: self.expect_digest(object, "sha256", &label)?,
            executable,
            unpaired_surrogate_path,
        })
    }
}

/// `String(value)` of a parsed JSON value.
fn js_string_of(document: &Document, node: &Node) -> String {
    match node {
        Node::Null => "null".to_owned(),
        Node::Bool(value) => value.to_string(),
        Node::Number(value) => js::number_to_string(*value),
        Node::String(units) => String::from_utf16_lossy(units),
        Node::Object(_) => "[object Object]".to_owned(),
        Node::Array(items) => items
            .iter()
            .map(|id| match document.node(*id) {
                Node::Null => String::new(),
                other => js_string_of(document, other),
            })
            .collect::<Vec<_>>()
            .join(","),
    }
}

/// `decodeCanonicalPackageManifest`: strict UTF-8 (a leading BOM dropped, as `TextDecoder` does), `JSON.parse`, the
/// exact V1 shape, then [`assert_manifest_semantics`].
pub fn decode_canonical_package_manifest(bytes: &[u8]) -> Result<PackageManifest, FixtureError> {
    let not_json = || integrity("Generated package manifest is not valid UTF-8 JSON");
    let text = std::str::from_utf8(bytes).map_err(|_| not_json())?;
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let document = json::parse(text).map_err(|_| not_json())?;
    let reader = Reader {
        document: &document,
    };
    let object = reader.expect_object(Some(document.root), "manifest")?;
    match document
        .get(object, "formatVersion")
        .map(|id| document.node(id))
    {
        Some(Node::Number(version)) if is_package_format_version_compatible(*version) => {}
        other => {
            let shown = other.map_or_else(
                || "undefined".to_owned(),
                |node| js_string_of(&document, node),
            );
            return Err(FixtureError::new(
                ErrorCode::UnsupportedVersion,
                format!("Unsupported package format version: {shown}"),
            ));
        }
    }
    reader.expect_exact_keys(
        object,
        &[
            "formatVersion",
            "archiveRoot",
            "generatedManifestPath",
            "canonicalIri",
            "version",
            "dependencies",
            "toolchain",
            "files",
        ],
        "manifest",
    )?;
    let is_string =
        |key: &str, expected: &str| match document.get(object, key).map(|id| document.node(id)) {
            Some(Node::String(units)) => *units == expected.encode_utf16().collect::<Vec<_>>(),
            _ => false,
        };
    if !is_string("archiveRoot", ARCHIVE_ROOT)
        || !is_string("generatedManifestPath", GENERATED_MANIFEST_PATH)
    {
        return Err(integrity("Manifest archive paths do not match format V1"));
    }
    let array = |key: &str| match document.get(object, key).map(|id| document.node(id)) {
        Some(Node::Array(items)) => Some(items.clone()),
        _ => None,
    };
    let (Some(dependency_ids), Some(file_ids)) = (array("dependencies"), array("files")) else {
        return Err(integrity("Manifest dependencies and files must be arrays"));
    };
    let mut dependencies = Vec::with_capacity(dependency_ids.len());
    for (index, id) in dependency_ids.iter().enumerate() {
        dependencies.push(reader.dependency(*id, index)?);
    }
    for pair in dependencies.windows(2) {
        if compare_dependencies(&pair[0], &pair[1]) != Ordering::Less {
            return Err(integrity("Manifest dependencies are not uniquely sorted"));
        }
    }
    let toolchain = reader.expect_object(document.get(object, "toolchain"), "toolchain")?;
    reader.expect_exact_keys(toolchain, &["validator", "reasoner"], "toolchain")?;
    let canonical_iri = reader.expect_string(object, "canonicalIri", "manifest")?;
    let version = reader.expect_string(object, "version", "manifest")?;
    let toolchain = Toolchain {
        validator: reader.tool(document.get(toolchain, "validator"), "toolchain.validator")?,
        reasoner: reader.tool(document.get(toolchain, "reasoner"), "toolchain.reasoner")?,
    };
    let mut files = Vec::with_capacity(file_ids.len());
    for (index, id) in file_ids.iter().enumerate() {
        files.push(reader.file(*id, index)?);
    }
    let manifest = PackageManifest {
        canonical_iri,
        version,
        dependencies,
        toolchain,
        files,
    };
    assert_manifest_semantics(&manifest)?;
    Ok(manifest)
}
