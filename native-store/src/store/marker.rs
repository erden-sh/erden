//! store/marker.ts: the store object marker (`object.json`), the project install marker (`.erden/install.json`) and the
//! store project reference (a registration). Each is canonical `JSON.stringify(marker, null, 2)` plus a newline, and a
//! decode re-renders what it read and requires the same bytes.

use erden_package_format::codec::PACKAGE_CODEC_LIMITS;
use erden_package_format::contract::{
    PathKind, PortablePathRecord, assert_no_portable_path_conflicts, normalize_package_path,
};
use erden_package_format::manifest::{
    PackageManifest, ResolvedDependency, ToolRequirement, Toolchain,
    decode_canonical_package_manifest, encode_canonical_package_manifest,
};

use super::error::{StoreError, StoreErrorCode};
use crate::contracts::identity::{is_canonical_ontology_iri, is_scoped_alias};
use crate::contracts::lock::{
    LockPackageEdge, LockToolRequirement, LockToolchain, LockfileV1, decode_lock_toolchain,
    decode_lockfile_value, serialize_lockfile_bytes,
};
use crate::js::{compare_utf16, is_sha256_hex, is_terminal_unsafe, sha256_hex};
use crate::jsonv::{JsonValue, number, object, string, strings};
use crate::node_path::{posix, win32};

pub const STORE_OBJECT_MARKER_FORMAT: &str = "erden.store-object/v1";
pub const INSTALL_MARKER_FORMAT: &str = "erden.install/v1";
pub const STORE_PROJECT_REFERENCE_FORMAT: &str = "erden.store-project-reference/v1";

/// `STORE_MARKER_LIMITS`.
pub mod limits {
    pub const MAX_OBJECT_MARKER_BYTES: usize = 16 * 1024 * 1024;
    pub const MAX_INSTALL_MARKER_BYTES: usize = 64 * 1024 * 1024;
    pub const MAX_INSTALL_LAYERS: usize = 4_096;
    pub const MAX_IDENTIFIERS: usize = 1_024 + 4_096;
    pub const MAX_PROJECT_REFERENCE_BYTES: usize = 1024 * 1024;
    pub const MAX_ADMIN_MARKER_BYTES: usize = 64 * 1024 * 1024;
    pub const MAX_PRUNE_CLOSURE_ENTRIES: usize = 250_000;
}

/// `MAX_PACKAGE_COMPRESSED_BYTES`.
const MAX_PACKAGE_COMPRESSED_BYTES: f64 = 513.0 * 1024.0 * 1024.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreMarkerFile {
    pub path: String,
    pub byte_size: u64,
    pub sha256: String,
    /// 0o644 or 0o755.
    pub logical_mode: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreObjectMarker {
    pub archive_sha256: String,
    pub archive_byte_size: u64,
    pub manifest_sha256: String,
    pub canonical_iri: String,
    pub version: String,
    pub dependencies: Vec<LockPackageEdge>,
    pub toolchain: LockToolchain,
    pub files: Vec<StoreMarkerFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallMarkerLayer {
    pub directory: String,
    pub canonical_iri: String,
    pub version: String,
    pub archive_sha256: String,
    pub manifest_sha256: String,
    pub identifiers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallMarker {
    pub lock_sha256: String,
    pub manifest_dependency_sha256: String,
    pub toolchain: LockToolchain,
    pub layers: Vec<InstallMarkerLayer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathStyle {
    Posix,
    Win32,
}

impl PathStyle {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Posix => "posix",
            Self::Win32 => "win32",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GenerationKey {
    pub registration_id: String,
    pub generation_sha256: String,
}

impl GenerationKey {
    /// `${registrationId}.${generationSha256}`.
    pub fn joined(&self) -> String {
        format!("{}.{}", self.registration_id, self.generation_sha256)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectIdentity {
    pub canonical_iri: String,
    pub alias: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreProjectReferenceMarker {
    pub registration_id: String,
    pub path_style: PathStyle,
    pub previous: Option<GenerationKey>,
    pub project_root: String,
    pub manifest_path: String,
    pub project: ProjectIdentity,
    pub manifest_sha256: String,
    pub lock_sha256: String,
    pub manifest_dependency_sha256: String,
    pub toolchain: LockToolchain,
    pub archive_sha256s: Vec<String>,
}

/// A decode failure inside a marker module: the TypeScript's plain `Error`s (which the caller wraps with its own
/// message) or an already coded store error.
pub(crate) enum Failure {
    Plain,
    Store(StoreError),
}

impl From<StoreError> for Failure {
    fn from(error: StoreError) -> Self {
        Failure::Store(error)
    }
}

type Check<T> = Result<T, Failure>;

fn plain<T>() -> Check<T> {
    Err(Failure::Plain)
}

fn ensure(condition: bool) -> Check<()> {
    if condition { Ok(()) } else { plain() }
}

// ---------------------------------------------------------------------------------------------------------------
// JSON projections

pub(crate) fn toolchain_json(toolchain: &LockToolchain) -> JsonValue {
    let tool = |tool: &LockToolRequirement| {
        object(vec![
            ("version", string(&tool.version)),
            ("sha256", string(&tool.sha256)),
        ])
    };
    object(vec![
        ("validator", tool(&toolchain.validator)),
        ("reasoner", tool(&toolchain.reasoner)),
    ])
}

pub(crate) fn edges_json(edges: &[LockPackageEdge]) -> JsonValue {
    JsonValue::Array(
        edges
            .iter()
            .map(|edge| {
                object(vec![
                    ("requested", string(&edge.requested)),
                    ("canonicalIri", string(&edge.canonical_iri)),
                    ("version", string(&edge.version)),
                    ("archiveSha256", string(&edge.archive_sha256)),
                ])
            })
            .collect(),
    )
}

pub(crate) fn files_json(files: &[StoreMarkerFile]) -> JsonValue {
    JsonValue::Array(
        files
            .iter()
            .map(|file| {
                object(vec![
                    ("path", string(&file.path)),
                    ("byteSize", number(file.byte_size as f64)),
                    ("sha256", string(&file.sha256)),
                    ("logicalMode", number(f64::from(file.logical_mode))),
                ])
            })
            .collect(),
    )
}

pub(crate) fn object_marker_json(marker: &StoreObjectMarker) -> JsonValue {
    object(vec![
        ("format", string(STORE_OBJECT_MARKER_FORMAT)),
        ("archiveSha256", string(&marker.archive_sha256)),
        ("archiveByteSize", number(marker.archive_byte_size as f64)),
        ("manifestSha256", string(&marker.manifest_sha256)),
        ("canonicalIri", string(&marker.canonical_iri)),
        ("version", string(&marker.version)),
        ("dependencies", edges_json(&marker.dependencies)),
        ("toolchain", toolchain_json(&marker.toolchain)),
        ("files", files_json(&marker.files)),
    ])
}

fn install_marker_json(marker: &InstallMarker) -> JsonValue {
    object(vec![
        ("format", string(INSTALL_MARKER_FORMAT)),
        ("lockSha256", string(&marker.lock_sha256)),
        (
            "manifestDependencySha256",
            string(&marker.manifest_dependency_sha256),
        ),
        ("toolchain", toolchain_json(&marker.toolchain)),
        (
            "layers",
            JsonValue::Array(
                marker
                    .layers
                    .iter()
                    .map(|layer| {
                        object(vec![
                            ("directory", string(&layer.directory)),
                            ("canonicalIri", string(&layer.canonical_iri)),
                            ("version", string(&layer.version)),
                            ("archiveSha256", string(&layer.archive_sha256)),
                            ("manifestSha256", string(&layer.manifest_sha256)),
                            ("identifiers", strings(&layer.identifiers)),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}

pub(crate) fn generation_key_json(key: &GenerationKey) -> JsonValue {
    object(vec![
        ("registrationId", string(&key.registration_id)),
        ("generationSha256", string(&key.generation_sha256)),
    ])
}

pub(crate) fn reference_marker_json(marker: &StoreProjectReferenceMarker) -> JsonValue {
    object(vec![
        ("format", string(STORE_PROJECT_REFERENCE_FORMAT)),
        ("registrationId", string(&marker.registration_id)),
        ("pathStyle", string(marker.path_style.as_str())),
        (
            "previous",
            marker
                .previous
                .as_ref()
                .map_or(JsonValue::Null, generation_key_json),
        ),
        ("projectRoot", string(&marker.project_root)),
        ("manifestPath", string(&marker.manifest_path)),
        (
            "project",
            object(vec![
                ("canonicalIri", string(&marker.project.canonical_iri)),
                ("alias", string(&marker.project.alias)),
            ]),
        ),
        ("manifestSha256", string(&marker.manifest_sha256)),
        ("lockSha256", string(&marker.lock_sha256)),
        (
            "manifestDependencySha256",
            string(&marker.manifest_dependency_sha256),
        ),
        ("toolchain", toolchain_json(&marker.toolchain)),
        ("archiveSha256s", strings(&marker.archive_sha256s)),
    ])
}

/// `rawCanonicalBytes`.
pub(crate) fn raw_canonical_bytes(value: &JsonValue) -> Vec<u8> {
    let mut text = value.stringify_pretty();
    text.push('\n');
    text.into_bytes()
}

/// `decodeUtf8Json`: Err carries the store error the TypeScript throws ("`label` is not one canonical marker").
pub(crate) fn decode_utf8_json(
    bytes: &[u8],
    label: &str,
    maximum: usize,
    code: StoreErrorCode,
) -> Result<JsonValue, StoreError> {
    let fail = || StoreError::new(code, format!("{label} is not one canonical marker"));
    if bytes.is_empty() || bytes.len() > maximum {
        return Err(fail());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| fail())?;
    if text.starts_with('\u{feff}') || text.contains('\r') || !text.ends_with('\n') {
        return Err(fail());
    }
    let value = JsonValue::parse(text).ok_or_else(fail)?;
    if raw_canonical_bytes(&value) != bytes {
        return Err(fail());
    }
    Ok(value)
}

// ---------------------------------------------------------------------------------------------------------------
// Field readers

fn str_field(value: &JsonValue, key: &str) -> Check<String> {
    value
        .get(key)
        .and_then(JsonValue::as_str)
        .map_or_else(plain, Ok)
}

fn sha_field(value: &JsonValue, key: &str) -> Check<String> {
    let text = str_field(value, key)?;
    ensure(is_sha256_hex(&text))?;
    Ok(text)
}

fn safe_integer(value: Option<&JsonValue>) -> Option<f64> {
    value
        .and_then(JsonValue::as_f64)
        .filter(|number| erden_package_format::js::is_safe_integer(*number))
}

fn lock_toolchain_from(value: Option<&JsonValue>) -> Check<LockToolchain> {
    let value = value.map_or_else(plain, Ok)?;
    let tool = |key: &str| -> Check<LockToolRequirement> {
        let item = value.get(key).map_or_else(plain, Ok)?;
        ensure(item.has_exact_keys(&["version", "sha256"]))?;
        Ok(LockToolRequirement {
            version: str_field(item, "version")?,
            sha256: str_field(item, "sha256")?,
        })
    };
    ensure(value.has_exact_keys(&["validator", "reasoner"]))?;
    let toolchain = LockToolchain {
        validator: tool("validator")?,
        reasoner: tool("reasoner")?,
    };
    decode_lock_toolchain(&toolchain).map_err(|_| Failure::Plain)?;
    Ok(toolchain)
}

fn edges_from(value: Option<&JsonValue>) -> Check<Vec<ResolvedDependency>> {
    let items = value.and_then(JsonValue::as_array).map_or_else(plain, Ok)?;
    items
        .iter()
        .map(|item| {
            Ok(ResolvedDependency {
                requested: str_field(item, "requested")?,
                canonical_iri: str_field(item, "canonicalIri")?,
                version: str_field(item, "version")?,
                archive_sha256: str_field(item, "archiveSha256")?,
            })
        })
        .collect()
}

fn package_toolchain(toolchain: &LockToolchain) -> Toolchain {
    Toolchain {
        validator: ToolRequirement {
            version: toolchain.validator.version.clone(),
            sha256: toolchain.validator.sha256.clone(),
        },
        reasoner: ToolRequirement {
            version: toolchain.reasoner.version.clone(),
            sha256: toolchain.reasoner.sha256.clone(),
        },
    }
}

fn lock_toolchain(toolchain: &Toolchain) -> LockToolchain {
    LockToolchain {
        validator: LockToolRequirement {
            version: toolchain.validator.version.clone(),
            sha256: toolchain.validator.sha256.clone(),
        },
        reasoner: LockToolRequirement {
            version: toolchain.reasoner.version.clone(),
            sha256: toolchain.reasoner.sha256.clone(),
        },
    }
}

fn lock_edges(dependencies: &[ResolvedDependency]) -> Vec<LockPackageEdge> {
    dependencies
        .iter()
        .map(|edge| LockPackageEdge {
            requested: edge.requested.clone(),
            canonical_iri: edge.canonical_iri.clone(),
            version: edge.version.clone(),
            archive_sha256: edge.archive_sha256.clone(),
        })
        .collect()
}

/// `validatedIdentity`: the identity re-encoded and decoded as a generated package manifest.
pub(crate) fn validated_identity(
    canonical_iri: &str,
    version: &str,
    dependencies: &[LockPackageEdge],
    toolchain: &LockToolchain,
) -> Option<(String, String, Vec<LockPackageEdge>, LockToolchain)> {
    decode_lock_toolchain(toolchain).ok()?;
    let manifest = PackageManifest {
        canonical_iri: canonical_iri.to_owned(),
        version: version.to_owned(),
        dependencies: dependencies
            .iter()
            .map(|edge| ResolvedDependency {
                requested: edge.requested.clone(),
                canonical_iri: edge.canonical_iri.clone(),
                version: edge.version.clone(),
                archive_sha256: edge.archive_sha256.clone(),
            })
            .collect(),
        toolchain: package_toolchain(toolchain),
        files: Vec::new(),
    };
    let decoded =
        decode_canonical_package_manifest(&encode_canonical_package_manifest(&manifest)).ok()?;
    let toolchain = lock_toolchain(&decoded.toolchain);
    decode_lock_toolchain(&toolchain).ok()?;
    Some((
        decoded.canonical_iri,
        decoded.version,
        lock_edges(&decoded.dependencies),
        toolchain,
    ))
}

/// `decodeFiles`.
fn decode_files(value: Option<&JsonValue>) -> Check<Vec<StoreMarkerFile>> {
    let items = value.and_then(JsonValue::as_array).map_or_else(plain, Ok)?;
    ensure(items.len() as u64 <= PACKAGE_CODEC_LIMITS.max_entries)?;
    let mut files = Vec::with_capacity(items.len());
    for item in items {
        ensure(item.has_exact_keys(&["path", "byteSize", "sha256", "logicalMode"]))?;
        let path = match item.get("path") {
            Some(JsonValue::String(units)) => {
                String::from_utf16(units).map_err(|_| Failure::Plain)?
            }
            _ => return plain(),
        };
        let byte_size = safe_integer(item.get("byteSize")).map_or_else(plain, Ok)?;
        ensure(byte_size >= 0.0 && byte_size <= PACKAGE_CODEC_LIMITS.max_entry_bytes as f64)?;
        let sha256 = sha_field(item, "sha256")?;
        let logical_mode = match item.get("logicalMode").and_then(JsonValue::as_f64) {
            Some(420.0) => 0o644,
            Some(493.0) => 0o755,
            _ => return plain(),
        };
        let normalized = normalize_package_path(&path).map_err(|_| Failure::Plain)?;
        ensure(normalized == path)?;
        files.push(StoreMarkerFile {
            path,
            byte_size: byte_size as u64,
            sha256,
            logical_mode,
        });
    }
    let records: Vec<PortablePathRecord> = files
        .iter()
        .map(|file| PortablePathRecord {
            path: file.path.clone(),
            kind: PathKind::File,
        })
        .collect();
    assert_no_portable_path_conflicts(&records).map_err(|_| Failure::Plain)?;
    for pair in files.windows(2) {
        ensure(compare_utf16(&pair[0].path, &pair[1].path).is_lt())?;
    }
    Ok(files)
}

// ---------------------------------------------------------------------------------------------------------------
// Store object marker

/// `decodeStoreObjectMarker`.
pub fn decode_store_object_marker(bytes: &[u8]) -> Result<StoreObjectMarker, StoreError> {
    let violation = || {
        StoreError::new(
            StoreErrorCode::StoreRepairRequired,
            "The store object marker violates the closed v1 contract",
        )
    };
    let value = decode_utf8_json(
        bytes,
        "The store object marker",
        limits::MAX_OBJECT_MARKER_BYTES,
        StoreErrorCode::StoreRepairRequired,
    )?;
    let decoded = (|| -> Check<StoreObjectMarker> {
        ensure(value.has_exact_keys(&[
            "format",
            "archiveSha256",
            "archiveByteSize",
            "manifestSha256",
            "canonicalIri",
            "version",
            "dependencies",
            "toolchain",
            "files",
        ]))?;
        ensure(
            value.get("format").and_then(JsonValue::as_str).as_deref()
                == Some(STORE_OBJECT_MARKER_FORMAT),
        )?;
        let archive_sha256 = sha_field(&value, "archiveSha256")?;
        let size = safe_integer(value.get("archiveByteSize")).map_or_else(plain, Ok)?;
        ensure(size > 0.0 && size <= MAX_PACKAGE_COMPRESSED_BYTES)?;
        let manifest_sha256 = sha_field(&value, "manifestSha256")?;
        let dependencies = edges_from(value.get("dependencies"))?;
        let canonical_iri = str_field(&value, "canonicalIri")?;
        let version = str_field(&value, "version")?;
        let toolchain = lock_toolchain_from(value.get("toolchain"))?;
        let (canonical_iri, version, dependencies, toolchain) = validated_identity(
            &canonical_iri,
            &version,
            &lock_edges(&dependencies),
            &toolchain,
        )
        .map_or_else(plain, Ok)?;
        let marker = StoreObjectMarker {
            archive_sha256,
            archive_byte_size: size as u64,
            manifest_sha256,
            canonical_iri,
            version,
            dependencies,
            toolchain,
            files: decode_files(value.get("files"))?,
        };
        ensure(raw_canonical_bytes(&object_marker_json(&marker)) == bytes)?;
        Ok(marker)
    })();
    decoded.map_err(|failure| match failure {
        Failure::Store(error) => error,
        Failure::Plain => violation(),
    })
}

/// `encodeStoreObjectMarker`.
pub fn encode_store_object_marker(marker: &StoreObjectMarker) -> Result<Vec<u8>, StoreError> {
    let bytes = raw_canonical_bytes(&object_marker_json(marker));
    if bytes.len() > limits::MAX_OBJECT_MARKER_BYTES {
        return Err(StoreError::new(
            StoreErrorCode::StoreInvalidInput,
            "The store object marker exceeds the closed v1 byte bound",
        ));
    }
    decode_store_object_marker(&bytes).map_err(|_| {
        StoreError::new(
            StoreErrorCode::StoreInvalidInput,
            "The store object marker could not be encoded safely",
        )
    })?;
    Ok(bytes)
}

// ---------------------------------------------------------------------------------------------------------------
// Install marker

/// `layerDirectoryFor`.
pub fn layer_directory_for(canonical_iri: &str) -> String {
    sha256_hex(canonical_iri.as_bytes())
}

/// `lockSha256`.
pub fn lock_sha256(lock: &LockfileV1) -> Result<String, StoreError> {
    let bytes = serialize_lockfile_bytes(lock)
        .map_err(|error| StoreError::new(StoreErrorCode::StoreInvalidInput, error.message))?;
    Ok(sha256_hex(&bytes))
}

/// `decodeInstallMarker`.
pub fn decode_install_marker(bytes: &[u8]) -> Result<InstallMarker, StoreError> {
    let violation = || {
        StoreError::new(
            StoreErrorCode::InstallRepairRequired,
            "The project install marker violates the closed v1 contract",
        )
    };
    let value = decode_utf8_json(
        bytes,
        "The project install marker",
        limits::MAX_INSTALL_MARKER_BYTES,
        StoreErrorCode::InstallRepairRequired,
    )?;
    let decoded = (|| -> Check<InstallMarker> {
        ensure(value.has_exact_keys(&[
            "format",
            "lockSha256",
            "manifestDependencySha256",
            "toolchain",
            "layers",
        ]))?;
        ensure(
            value.get("format").and_then(JsonValue::as_str).as_deref()
                == Some(INSTALL_MARKER_FORMAT),
        )?;
        let lock_sha256 = sha_field(&value, "lockSha256")?;
        let manifest_dependency_sha256 = sha_field(&value, "manifestDependencySha256")?;
        let items = value
            .get("layers")
            .and_then(JsonValue::as_array)
            .map_or_else(plain, Ok)?;
        ensure(items.len() <= limits::MAX_INSTALL_LAYERS)?;
        let mut identifier_count = 0usize;
        let mut seen = std::collections::HashSet::new();
        let mut layers = Vec::with_capacity(items.len());
        for item in items {
            ensure(item.has_exact_keys(&[
                "directory",
                "canonicalIri",
                "version",
                "archiveSha256",
                "manifestSha256",
                "identifiers",
            ]))?;
            let directory = sha_field(item, "directory")?;
            let canonical_iri = str_field(item, "canonicalIri")?;
            ensure(
                is_canonical_ontology_iri(&canonical_iri)
                    && layer_directory_for(&canonical_iri) == directory,
            )?;
            let version = str_field(item, "version")?;
            let archive_sha256 = sha_field(item, "archiveSha256")?;
            let manifest_sha256 = sha_field(item, "manifestSha256")?;
            let raw_identifiers = item
                .get("identifiers")
                .and_then(JsonValue::as_array)
                .map_or_else(plain, Ok)?;
            let mut identifiers = Vec::with_capacity(raw_identifiers.len());
            for identifier in raw_identifiers {
                let text = identifier.as_str().map_or_else(plain, Ok)?;
                ensure(is_scoped_alias(&text) || is_canonical_ontology_iri(&text))?;
                identifiers.push(text);
            }
            // `validatedIdentity(item.canonicalIri, item.version, [], value.toolchain)`.
            let toolchain = lock_toolchain_from(value.get("toolchain"))?;
            validated_identity(&canonical_iri, &version, &[], &toolchain).map_or_else(plain, Ok)?;
            identifier_count += identifiers.len();
            ensure(identifier_count <= limits::MAX_IDENTIFIERS)?;
            for pair in identifiers.windows(2) {
                ensure(compare_utf16(&pair[0], &pair[1]).is_lt())?;
            }
            ensure(identifiers.contains(&canonical_iri))?;
            for identifier in &identifiers {
                ensure(seen.insert(identifier.clone()))?;
            }
            layers.push(InstallMarkerLayer {
                directory,
                canonical_iri,
                version,
                archive_sha256,
                manifest_sha256,
                identifiers,
            });
        }
        for pair in layers.windows(2) {
            ensure(compare_utf16(&pair[0].canonical_iri, &pair[1].canonical_iri).is_lt())?;
        }
        let marker = InstallMarker {
            lock_sha256,
            manifest_dependency_sha256,
            toolchain: lock_toolchain_from(value.get("toolchain"))?,
            layers,
        };
        ensure(raw_canonical_bytes(&install_marker_json(&marker)) == bytes)?;
        Ok(marker)
    })();
    decoded.map_err(|failure| match failure {
        Failure::Store(error) => error,
        Failure::Plain => violation(),
    })
}

/// `encodeInstallMarker`.
pub fn encode_install_marker(marker: &InstallMarker) -> Result<Vec<u8>, StoreError> {
    let bytes = raw_canonical_bytes(&install_marker_json(marker));
    if bytes.len() > limits::MAX_INSTALL_MARKER_BYTES {
        return Err(StoreError::new(
            StoreErrorCode::StoreInvalidInput,
            "The project install marker exceeds the closed v1 byte bound",
        ));
    }
    decode_install_marker(&bytes).map_err(|_| {
        StoreError::new(
            StoreErrorCode::StoreInvalidInput,
            "The project install marker could not be encoded safely",
        )
    })?;
    Ok(bytes)
}

/// `buildInstallMarker`: `objects` maps an archive digest to its verified object marker.
pub fn build_install_marker(
    lock: &LockfileV1,
    objects: &std::collections::HashMap<String, StoreObjectMarker>,
) -> Result<InstallMarker, StoreError> {
    let lock = decode_lockfile_value(lock.clone())
        .map_err(|error| StoreError::new(StoreErrorCode::StoreInvalidInput, error.message))?;
    let mut layers = Vec::with_capacity(lock.packages.len());
    for node in &lock.packages {
        let Some(object) = objects.get(&node.archive_sha256) else {
            return Err(StoreError::new(
                StoreErrorCode::StoreObjectMissing,
                "A locked package object is unavailable",
            ));
        };
        let mut identifiers = vec![node.canonical_iri.clone()];
        for direct in &lock.direct_dependencies {
            if direct.canonical_iri == node.canonical_iri
                && !identifiers.contains(&direct.identifier)
            {
                identifiers.push(direct.identifier.clone());
            }
        }
        identifiers.sort_by(|left, right| compare_utf16(left, right));
        layers.push(InstallMarkerLayer {
            directory: layer_directory_for(&node.canonical_iri),
            canonical_iri: node.canonical_iri.clone(),
            version: node.version.clone(),
            archive_sha256: node.archive_sha256.clone(),
            manifest_sha256: object.manifest_sha256.clone(),
            identifiers,
        });
    }
    let marker = InstallMarker {
        lock_sha256: lock_sha256(&lock)?,
        manifest_dependency_sha256: lock.manifest_dependency_sha256.clone(),
        toolchain: lock.toolchain.clone(),
        layers,
    };
    encode_install_marker(&marker)?;
    Ok(marker)
}

// ---------------------------------------------------------------------------------------------------------------
// Store project reference

/// `path.win32.resolve` of an absolute path with a drive or a UNC root; None for a rooted path without one, which
/// Node resolves against the working directory's drive.
fn win32_resolve_absolute(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let drive = bytes.len() > 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\');
    let unc =
        bytes.len() > 2 && matches!(bytes[0], b'/' | b'\\') && matches!(bytes[1], b'/' | b'\\');
    if !drive && !unc {
        return None;
    }
    let mut normalized = win32::normalize(value);
    let root = if drive {
        3
    } else {
        normalized
            .match_indices('\\')
            .nth(3)
            .map_or(normalized.len(), |(i, _)| i + 1)
    };
    while normalized.len() > root && normalized.ends_with('\\') {
        normalized.pop();
    }
    Some(normalized)
}

fn style_is_absolute(style: PathStyle, value: &str) -> bool {
    match style {
        PathStyle::Posix => posix::is_absolute(value),
        PathStyle::Win32 => win32::is_absolute(value),
    }
}

fn style_resolve(style: PathStyle, value: &str) -> Option<String> {
    match style {
        PathStyle::Posix => posix::resolve(&[value]),
        PathStyle::Win32 => win32_resolve_absolute(value),
    }
}

fn nfc(value: &str) -> String {
    erden_package_format::js::nfc(value).into_owned()
}

/// `canonicalRegistrationPath`.
fn canonical_registration_path(style: PathStyle, value: &str) -> Option<String> {
    if value.is_empty() || value.chars().any(is_terminal_unsafe) || !style_is_absolute(style, value)
    {
        return None;
    }
    let resolved = nfc(&style_resolve(style, value)?);
    Some(match style {
        PathStyle::Posix => resolved,
        PathStyle::Win32 => nfc(&resolved.replace('\\', "/").to_uppercase().to_lowercase()),
    })
}

/// `registrationIdFor`.
pub fn registration_id_for(style: PathStyle, manifest_path: &str) -> Option<String> {
    canonical_registration_path(style, manifest_path).map(|path| sha256_hex(path.as_bytes()))
}

fn style_dirname(style: PathStyle, value: &str) -> String {
    match style {
        PathStyle::Posix => posix::dirname(value),
        PathStyle::Win32 => {
            // Only absolute, resolved paths reach here: the parent is everything before the last separator, kept
            // down to the root.
            let index = value.rfind(['\\', '/']).unwrap_or(0);
            let root = if value.as_bytes().get(1) == Some(&b':') {
                3
            } else {
                0
            };
            value[..index.max(root).min(value.len())].to_owned()
        }
    }
}

/// `referenceMarker`: the checked, normalized reference from its JSON fields.
fn reference_marker(value: &JsonValue) -> Check<StoreProjectReferenceMarker> {
    let path_style = match value
        .get("pathStyle")
        .and_then(JsonValue::as_str)
        .as_deref()
    {
        Some("posix") => PathStyle::Posix,
        Some("win32") => PathStyle::Win32,
        _ => return plain(),
    };
    let project_root = str_field(value, "projectRoot")?;
    let manifest_path = str_field(value, "manifestPath")?;
    let registration_id = sha_field(value, "registrationId")?;
    ensure(
        registration_id_for(path_style, &manifest_path).as_deref()
            == Some(registration_id.as_str()),
    )?;
    let manifest_sha256 = sha_field(value, "manifestSha256")?;
    let lock_sha256 = sha_field(value, "lockSha256")?;
    let manifest_dependency_sha256 = sha_field(value, "manifestDependencySha256")?;
    let project = value.get("project").map_or_else(plain, Ok)?;
    ensure(project.has_exact_keys(&["canonicalIri", "alias"]))?;
    let canonical_iri = str_field(project, "canonicalIri")?;
    let alias = str_field(project, "alias")?;
    ensure(is_canonical_ontology_iri(&canonical_iri) && is_scoped_alias(&alias))?;
    let root = nfc(&style_resolve(path_style, &project_root).map_or_else(plain, Ok)?);
    let manifest = nfc(&style_resolve(path_style, &manifest_path).map_or_else(plain, Ok)?);
    ensure(
        canonical_registration_path(path_style, &root).is_some()
            && canonical_registration_path(path_style, &root)
                == canonical_registration_path(path_style, &style_dirname(path_style, &manifest)),
    )?;
    let previous = match value.get("previous") {
        Some(JsonValue::Null) => None,
        Some(link) => {
            ensure(link.has_exact_keys(&["registrationId", "generationSha256"]))?;
            Some(GenerationKey {
                registration_id: sha_field(link, "registrationId")?,
                generation_sha256: sha_field(link, "generationSha256")?,
            })
        }
        None => return plain(),
    };
    let toolchain = lock_toolchain_from(value.get("toolchain"))?;
    let digests = value
        .get("archiveSha256s")
        .and_then(JsonValue::as_array)
        .map_or_else(plain, Ok)?;
    ensure(digests.len() <= limits::MAX_INSTALL_LAYERS)?;
    let mut archive_sha256s = Vec::with_capacity(digests.len());
    for digest in digests {
        let text = digest.as_str().map_or_else(plain, Ok)?;
        ensure(is_sha256_hex(&text))?;
        archive_sha256s.push(text);
    }
    for pair in archive_sha256s.windows(2) {
        ensure(pair[0] < pair[1])?;
    }
    Ok(StoreProjectReferenceMarker {
        registration_id,
        path_style,
        previous,
        project_root: root,
        manifest_path: manifest,
        project: ProjectIdentity {
            canonical_iri,
            alias,
        },
        manifest_sha256,
        lock_sha256,
        manifest_dependency_sha256,
        toolchain,
        archive_sha256s,
    })
}

/// `decodeStoreProjectReferenceMarker`.
pub fn decode_store_project_reference_marker(
    bytes: &[u8],
) -> Result<StoreProjectReferenceMarker, StoreError> {
    let violation = || {
        StoreError::new(
            StoreErrorCode::StoreRepairRequired,
            "The store project reference violates the closed v1 contract",
        )
    };
    let value = decode_utf8_json(
        bytes,
        "The store project reference",
        limits::MAX_PROJECT_REFERENCE_BYTES,
        StoreErrorCode::StoreRepairRequired,
    )?;
    let decoded = (|| -> Check<StoreProjectReferenceMarker> {
        ensure(value.has_exact_keys(&[
            "format",
            "registrationId",
            "pathStyle",
            "previous",
            "projectRoot",
            "manifestPath",
            "project",
            "manifestSha256",
            "lockSha256",
            "manifestDependencySha256",
            "toolchain",
            "archiveSha256s",
        ]))?;
        ensure(
            value.get("format").and_then(JsonValue::as_str).as_deref()
                == Some(STORE_PROJECT_REFERENCE_FORMAT),
        )?;
        let marker = reference_marker(&value)?;
        ensure(raw_canonical_bytes(&reference_marker_json(&marker)) == bytes)?;
        Ok(marker)
    })();
    decoded.map_err(|failure| match failure {
        Failure::Store(error) => error,
        Failure::Plain => violation(),
    })
}

/// `encodeStoreProjectReferenceMarker`.
pub fn encode_store_project_reference_marker(
    marker: &StoreProjectReferenceMarker,
) -> Result<Vec<u8>, StoreError> {
    let unsafe_encode = || {
        StoreError::new(
            StoreErrorCode::StoreInvalidInput,
            "The store project reference could not be encoded safely",
        )
    };
    let checked = reference_marker(&reference_marker_json(marker)).map_err(|_| unsafe_encode())?;
    let bytes = raw_canonical_bytes(&reference_marker_json(&checked));
    if bytes.len() > limits::MAX_PROJECT_REFERENCE_BYTES {
        return Err(unsafe_encode());
    }
    Ok(bytes)
}

/// `storeProjectReferenceGenerationSha256`.
pub fn store_project_reference_generation_sha256(
    marker: &StoreProjectReferenceMarker,
) -> Result<String, StoreError> {
    Ok(sha256_hex(&encode_store_project_reference_marker(marker)?))
}
