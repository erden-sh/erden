//! Store object verification (store/operation.ts: `verifyPackageTree`, `verifyObjectAt`) and the store index
//! (`inspectStoreIndex`).

use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;

use erden_package_format::codec::{
    CodecLimitOverrides, PACKAGE_CODEC_LIMITS, validate_package_archive,
};
use erden_package_format::contract::GENERATED_MANIFEST_PATH;
use erden_package_format::manifest::decode_canonical_package_manifest;

use super::error::{StoreError, StoreErrorCode};
use super::fsops::*;
use super::marker::{
    StoreMarkerFile, StoreObjectMarker, StoreProjectReferenceMarker, decode_store_object_marker,
    decode_store_project_reference_marker, limits as marker_limits,
    store_project_reference_generation_sha256,
};
use crate::contracts::lock::{LockPackageEdge, LockToolRequirement, LockToolchain};
use crate::js::{compare_utf16, is_sha256_hex};

pub const STORE_MARKER: &str = "object.json";
pub const ARCHIVE_FILE: &str = "archive.erdenpkg";
pub const PACKAGE_DIRECTORY: &str = "package";
pub const REGISTRATIONS_DIRECTORY: &str = "registrations";
pub const STORE_ADMIN_MARKER: &str = ".erden.store-admin.transaction.json";

/// `impliedDirectories`.
pub fn implied_directories(files: &[StoreMarkerFile]) -> HashSet<String> {
    let mut directories = HashSet::from([".erden".to_owned()]);
    for file in files {
        let parts: Vec<&str> = file.path.split('/').collect();
        for index in 1..parts.len() {
            directories.insert(parts[..index].join("/"));
        }
    }
    directories
}

/// `VerifiedPackageTree`.
#[derive(Debug, Clone)]
pub struct VerifiedPackageTree {
    pub root: Identity,
    pub closure: Closure,
    pub read_only_directories: bool,
}

pub(crate) fn manifest_toolchain(
    toolchain: &erden_package_format::manifest::Toolchain,
) -> LockToolchain {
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

pub(crate) fn manifest_edges(
    dependencies: &[erden_package_format::manifest::ResolvedDependency],
) -> Vec<LockPackageEdge> {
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

/// `verifyPackageTree`.
pub fn verify_package_tree(
    ops: &Ops,
    package_root: &str,
    marker: &StoreObjectMarker,
    install: bool,
) -> Outcome<VerifiedPackageTree> {
    let root_meta = lstat(package_root)?;
    if !root_meta.is_dir()
        || root_meta.file_type().is_symlink()
        || !ops.directory_mode_matches(&root_meta, install)
    {
        return plain("package root");
    }
    let mut read_only = ops.read_only_install_directory(&root_meta);
    let expected_directories = implied_directories(&marker.files);
    let maximum = marker.files.len() + expected_directories.len() + 1;
    let closure = collect_closure(package_root, maximum)?;
    let manifest_path = safe_join(package_root, GENERATED_MANIFEST_PATH)?;
    let Some(manifest_entry) = closure
        .get(GENERATED_MANIFEST_PATH)
        .filter(|entry| entry.identity.kind == Kind::File)
    else {
        return plain("manifest entry");
    };
    let manifest_read = read_file_verified(
        &manifest_path,
        None,
        PACKAGE_CODEC_LIMITS.max_entry_bytes,
        Some(&manifest_entry.identity),
    )?;
    if manifest_read.sha256 != marker.manifest_sha256
        || !ops.mode_matches(&manifest_read.meta, 0o444)
    {
        return plain("manifest binding");
    }
    let manifest = decode_canonical_package_manifest(&manifest_read.bytes)
        .map_err(|error| foreign(error.code.as_str(), error.message))?;
    let files_match = manifest.files.len() == marker.files.len()
        && manifest
            .files
            .iter()
            .zip(&marker.files)
            .all(|(file, expected)| {
                file.unpaired_surrogate_path.is_none()
                    && file.path == expected.path
                    && file.byte_size == expected.byte_size
                    && file.sha256 == expected.sha256
                    && (if file.executable { 0o755 } else { 0o644 }) == expected.logical_mode
            });
    if manifest.canonical_iri != marker.canonical_iri
        || manifest.version != marker.version
        || manifest_edges(&manifest.dependencies) != marker.dependencies
        || manifest_toolchain(&manifest.toolchain) != marker.toolchain
        || !files_match
    {
        return plain("package manifest truth");
    }
    let mut expected_files: HashSet<&str> =
        marker.files.iter().map(|file| file.path.as_str()).collect();
    expected_files.insert(GENERATED_MANIFEST_PATH);
    if closure.len() != expected_files.len() + expected_directories.len() {
        return plain("package closure size");
    }
    let mut directories: Vec<&String> = expected_directories.iter().collect();
    directories.sort_by(|left, right| compare_utf16(left, right));
    for directory in directories {
        let Some(entry) = closure
            .get(directory)
            .filter(|entry| entry.identity.kind == Kind::Directory)
        else {
            return plain("package directory");
        };
        let meta = lstat(&entry.path)?;
        if !same_identity(&entry.identity, &meta) || !ops.directory_mode_matches(&meta, install) {
            return plain("package directory identity");
        }
        read_only = read_only || ops.read_only_install_directory(&meta);
    }
    for file in &marker.files {
        let Some(entry) = closure
            .get(&file.path)
            .filter(|entry| entry.identity.kind == Kind::File)
        else {
            return plain("package file");
        };
        let read = read_file_verified(
            &entry.path,
            Some(file.byte_size),
            file.byte_size,
            Some(&entry.identity),
        )?;
        let expected_physical = if file.logical_mode == 0o755 {
            0o555
        } else {
            0o444
        };
        if read.sha256 != file.sha256 || !ops.mode_matches(&read.meta, expected_physical) {
            return plain("package file binding");
        }
    }
    let final_closure = collect_closure(package_root, maximum)?;
    let root_after = lstat(package_root)?;
    if !same_closure(&closure, &final_closure)
        || !same_identity(&identity(&root_meta)?, &root_after)
        || root_meta.mode() != root_after.mode()
    {
        return plain("package closure changed");
    }
    Ok(VerifiedPackageTree {
        root: identity(&root_after)?,
        closure: final_closure,
        read_only_directories: read_only,
    })
}

/// `VerifiedObject`.
#[derive(Debug, Clone)]
pub struct VerifiedObject {
    pub marker: StoreObjectMarker,
    pub root: String,
    pub identity: Identity,
    pub closure: Closure,
}

/// `verifyObjectAt`; `expected` is the locked node's identity and toolchain when the caller has one.
pub fn verify_object_at(
    ops: &Ops,
    root: &str,
    archive_sha256: &str,
    expected: Option<(&str, &str, &[LockPackageEdge], &LockToolchain)>,
) -> Outcome<VerifiedObject> {
    let root_meta = lstat(root)?;
    if !root_meta.is_dir()
        || root_meta.file_type().is_symlink()
        || !ops.mode_matches(&root_meta, 0o555)
    {
        return plain("object root");
    }
    let names = sorted(read_directory_bounded(
        root,
        &mut Budget {
            entries: 4,
            name_bytes: 1024,
        },
    )?);
    let wanted = sorted(vec![
        ARCHIVE_FILE.to_owned(),
        STORE_MARKER.to_owned(),
        PACKAGE_DIRECTORY.to_owned(),
    ]);
    if names != wanted {
        return plain("object closure");
    }
    let marker_path = join(root, STORE_MARKER);
    let marker_identity = identity(&lstat(&marker_path)?)?;
    let marker_read =
        read_file_verified(&marker_path, None, 16 * 1024 * 1024, Some(&marker_identity))?;
    if !ops.mode_matches(&marker_read.meta, 0o444) {
        return plain("marker mode");
    }
    let marker = decode_store_object_marker(&marker_read.bytes)?;
    if marker.archive_sha256 != archive_sha256 {
        return plain("object digest directory");
    }
    let closure_limit = marker.files.len() + implied_directories(&marker.files).len() + 4;
    let initial = collect_closure(root, closure_limit)?;
    if let Some((canonical_iri, version, dependencies, toolchain)) = expected
        && (marker.canonical_iri != canonical_iri
            || marker.version != version
            || marker.dependencies != dependencies
            || marker.toolchain != *toolchain)
    {
        return plain("object expected identity");
    }
    let archive_path = join(root, ARCHIVE_FILE);
    let archive_identity = identity(&lstat(&archive_path)?)?;
    let bound = |name: &str, captured: &Identity| {
        initial.get(name).is_some_and(|entry| {
            entry.identity.dev == captured.dev && entry.identity.ino == captured.ino
        })
    };
    if !bound(STORE_MARKER, &marker_identity) || !bound(ARCHIVE_FILE, &archive_identity) {
        return plain("object closure identity");
    }
    let archive_read = read_file_verified(
        &archive_path,
        Some(marker.archive_byte_size),
        PACKAGE_CODEC_LIMITS.max_compressed_bytes,
        Some(&archive_identity),
    )?;
    if archive_read.sha256 != archive_sha256 || !ops.mode_matches(&archive_read.meta, 0o444) {
        return plain("archive binding");
    }
    let validated = validate_package_archive(&archive_read.bytes, &CodecLimitOverrides::default())
        .map_err(|error| foreign(error.code.as_str(), error.message))?;
    let files_match = validated.files.len() == marker.files.len()
        && validated
            .files
            .iter()
            .zip(&marker.files)
            .all(|(file, expected)| {
                file.file.path == expected.path
                    && file.file.byte_size == expected.byte_size
                    && file.file.sha256 == expected.sha256
                    && file.mode == expected.logical_mode
            });
    if validated.archive_sha256 != marker.archive_sha256
        || validated.manifest_sha256 != marker.manifest_sha256
        || validated.compressed_bytes != marker.archive_byte_size
        || !files_match
    {
        return plain("archive marker truth");
    }
    if validated.manifest.canonical_iri != marker.canonical_iri
        || validated.manifest.version != marker.version
        || manifest_edges(&validated.manifest.dependencies) != marker.dependencies
        || manifest_toolchain(&validated.manifest.toolchain) != marker.toolchain
    {
        return Err(store_fail(
            StoreErrorCode::StorePackageIdentityMismatch,
            "The package archive does not match its locked identity and toolchain",
        ));
    }
    verify_package_tree(ops, &join(root, PACKAGE_DIRECTORY), &marker, false)?;
    let final_closure = collect_closure(root, closure_limit)?;
    let root_after = lstat(root)?;
    if !same_closure(&initial, &final_closure)
        || !same_identity(&identity(&root_meta)?, &root_after)
        || root_meta.mode() != root_after.mode()
        || !ops.mode_matches(&root_after, 0o555)
    {
        return plain("object changed");
    }
    Ok(VerifiedObject {
        marker,
        root: root.to_owned(),
        identity: identity(&root_after)?,
        closure: final_closure,
    })
}

// ---------------------------------------------------------------------------------------------------------------
// Registrations and the administration marker (the read side)

/// `VerifiedProjectReference`.
#[derive(Debug, Clone)]
pub struct VerifiedProjectReference {
    pub marker: StoreProjectReferenceMarker,
    pub generation_sha256: String,
    pub path: String,
    pub identity: Identity,
    pub root_status: &'static str,
}

/// `RegistrationScan`.
#[derive(Debug, Clone, Default)]
pub struct RegistrationScan {
    pub references: Vec<VerifiedProjectReference>,
    pub corrupt_registration_ids: Vec<String>,
    pub busy_registration_ids: Vec<String>,
}

/// `pathStatus`.
fn path_status(path: &str) -> &'static str {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.is_dir() && !meta.file_type().is_symlink() {
                "present"
            } else {
                "unavailable"
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => "missing",
        Err(_) => "unavailable",
    }
}

fn is_token(value: &str) -> bool {
    (16..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `^([0-9a-f]{64})\.([0-9a-f]{64})\.json$`.
pub fn registration_final(name: &str) -> Option<(String, String)> {
    let stem = name.strip_suffix(".json")?;
    let (id, generation) = stem.split_once('.')?;
    (is_sha256_hex(id) && is_sha256_hex(generation)).then(|| (id.to_owned(), generation.to_owned()))
}

/// `^\.([0-9a-f]{64})\.([0-9a-f]{64})\.(stage|prune)-TOKEN\.json$`: the registration id.
pub fn registration_transaction(name: &str, kind: &str) -> Option<(String, String, String)> {
    let rest = name.strip_prefix('.')?.strip_suffix(".json")?;
    let id = rest.get(..64)?;
    let rest = rest.get(64..)?.strip_prefix('.')?;
    let generation = rest.get(..64)?;
    let token = rest
        .get(64..)?
        .strip_prefix('.')?
        .strip_prefix(kind)?
        .strip_prefix('-')?;
    (is_sha256_hex(id) && is_sha256_hex(generation) && is_token(token))
        .then(|| (id.to_owned(), generation.to_owned(), token.to_owned()))
}

/// `^\.erden\.store-admin\.stage-TOKEN\.json$`.
pub fn admin_stage(name: &str) -> bool {
    name.strip_prefix(".erden.store-admin.stage-")
        .and_then(|rest| rest.strip_suffix(".json"))
        .is_some_and(is_token)
}

/// `^\.([0-9a-f]{64})\.(stage|backup|prune)-TOKEN$`: the digest and kind.
pub fn object_transaction(name: &str) -> Option<(String, &'static str, String)> {
    let rest = name.strip_prefix('.')?;
    let digest = rest.get(..64)?;
    let rest = rest.get(64..)?.strip_prefix('.')?;
    for kind in ["stage", "backup", "prune"] {
        if let Some(token) = rest.strip_prefix(kind).and_then(|r| r.strip_prefix('-'))
            && is_sha256_hex(digest)
            && is_token(token)
        {
            return Some((digest.to_owned(), kind, token.to_owned()));
        }
    }
    None
}

/// `scanRegistrations`.
pub fn scan_registrations(ops: &Ops, registrations_root: &str) -> Outcome<RegistrationScan> {
    let names = sorted(read_directory(registrations_root)?);
    if names.len() > limits::MAX_REGISTRATIONS * 2 {
        return Err(store_fail(
            StoreErrorCode::StoreReferenceInvalid,
            "The store registration index exceeds its closed entry bound",
        ));
    }
    let mut portable = HashSet::new();
    let mut references = Vec::new();
    let mut corrupt = std::collections::BTreeSet::new();
    let mut busy = std::collections::BTreeSet::new();
    for name in names {
        if !portable.insert(portable_name_key(&name)) {
            return Err(store_fail(
                StoreErrorCode::StoreReferenceInvalid,
                "A portable registration-name collision requires repair",
            ));
        }
        if let Some((id, _, _)) = registration_transaction(&name, "stage") {
            busy.insert(id);
            continue;
        }
        if let Some((id, _, _)) = registration_transaction(&name, "prune") {
            busy.insert(id);
            continue;
        }
        let Some((registration_id, generation_sha256)) = registration_final(&name) else {
            return Err(store_fail(
                StoreErrorCode::StoreReferenceInvalid,
                "An unknown registration entry requires repair",
            ));
        };
        let path = join(registrations_root, &name);
        let verified = (|| -> Outcome<VerifiedProjectReference> {
            let read = read_file_verified(
                &path,
                None,
                marker_limits::MAX_PROJECT_REFERENCE_BYTES as u64,
                None,
            )?;
            let marker = decode_store_project_reference_marker(&read.bytes)?;
            if marker.registration_id != registration_id
                || store_project_reference_generation_sha256(&marker)? != generation_sha256
                || !ops.mode_matches(&read.meta, 0o444)
            {
                return plain("registration binding");
            }
            let root_status = path_status(&marker.project_root);
            Ok(VerifiedProjectReference {
                marker,
                generation_sha256: generation_sha256.clone(),
                path: path.clone(),
                identity: identity(&read.meta)?,
                root_status,
            })
        })();
        match verified {
            Ok(reference) => references.push(reference),
            Err(_) => {
                corrupt.insert(registration_id);
            }
        }
    }
    references.sort_by(|left, right| {
        compare_utf16(
            &format!("{}.{}", left.marker.registration_id, left.generation_sha256),
            &format!(
                "{}.{}",
                right.marker.registration_id, right.generation_sha256
            ),
        )
    });
    Ok(RegistrationScan {
        references,
        corrupt_registration_ids: corrupt.into_iter().collect(),
        busy_registration_ids: busy.into_iter().collect(),
    })
}

/// What `adminInspection` authenticates (the marker itself is decoded by the prune module).
#[derive(Debug, Clone)]
pub struct AdminInspection {
    pub bytes: Vec<u8>,
    pub sha256: String,
    pub identity: Identity,
}

/// `adminInspection`: the administration marker's authenticated bytes; `decode` is `decodeStoreAdminMarker`.
pub fn admin_inspection(
    store_root: &str,
    decode: &dyn Fn(&[u8]) -> Result<(), StoreError>,
) -> Outcome<Option<AdminInspection>> {
    let path = join(store_root, STORE_ADMIN_MARKER);
    let present = lstat_or_null(&path)?;
    assert_no_portable_sibling(
        store_root,
        STORE_ADMIN_MARKER,
        present.is_some(),
        StoreErrorCode::StoreRepairRequired,
    )?;
    if present.is_none() {
        return Ok(None);
    }
    let maximum = marker_limits::MAX_ADMIN_MARKER_BYTES as u64;
    let first = read_file_verified(&path, None, maximum, None)?;
    let captured = identity(&first.meta)?;
    decode(&first.bytes)?;
    assert_no_portable_sibling(
        store_root,
        STORE_ADMIN_MARKER,
        true,
        StoreErrorCode::StoreRepairRequired,
    )?;
    let last = read_file_verified(
        &path,
        Some(first.bytes.len() as u64),
        maximum,
        Some(&captured),
    )?;
    if !same_snapshot(&captured, &identity(&last.meta)?)
        || last.sha256 != first.sha256
        || last.bytes != first.bytes
    {
        return Err(store_fail(
            StoreErrorCode::StoreRepairRequired,
            "The store administration marker changed during inspection",
        ));
    }
    Ok(Some(AdminInspection {
        bytes: last.bytes,
        sha256: last.sha256,
        identity: captured,
    }))
}

/// `scanStoreAdminResidues`: the active marker (if any) and the administration stage names.
pub fn scan_store_admin_residues(
    store_root: &str,
    decode: &dyn Fn(&[u8]) -> Result<(), StoreError>,
) -> Outcome<(Option<AdminInspection>, Vec<String>)> {
    let names = sorted(read_directory_bounded(
        store_root,
        &mut Budget {
            entries: 16,
            name_bytes: 8192,
        },
    )?);
    let mut portable = HashSet::new();
    let mut stages = Vec::new();
    for name in names {
        if !portable.insert(portable_name_key(&name)) {
            return Err(store_fail(
                StoreErrorCode::StoreRepairRequired,
                "A portable store administration-name collision requires repair",
            ));
        }
        if name == "objects" || name == REGISTRATIONS_DIRECTORY || name == STORE_ADMIN_MARKER {
            continue;
        }
        if !admin_stage(&name) {
            return Err(store_fail(
                StoreErrorCode::StoreRepairRequired,
                "An unknown store-root entry requires repair",
            ));
        }
        stages.push(name);
    }
    let active = admin_inspection(store_root, decode)?;
    Ok((active, stages))
}

// ---------------------------------------------------------------------------------------------------------------
// inspectStoreIndex

/// `StoreObjectIndexEntry`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreObjectIndexEntry {
    pub archive_sha256: String,
    /// `available`, `busy` or `corrupt`.
    pub status: &'static str,
    pub archive_byte_size: Option<u64>,
    pub logical_byte_size: Option<String>,
}

/// `StoreProjectReferenceGeneration`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreProjectReferenceGeneration {
    pub registration_id: String,
    pub generation_sha256: String,
    pub marker: StoreProjectReferenceMarker,
    pub root_status: &'static str,
}

/// `StoreIndexInspection`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreIndexInspection {
    /// `missing` or `available`.
    pub store: &'static str,
    /// `idle` or `busy`.
    pub transaction: &'static str,
    pub registrations: Vec<StoreProjectReferenceGeneration>,
    pub corrupt_registration_ids: Vec<String>,
    pub busy_registration_ids: Vec<String>,
    pub objects: Vec<StoreObjectIndexEntry>,
}

/// `assertAbsoluteRoot`.
pub fn assert_absolute_root(value: &str, label: &str) -> Result<String, StoreError> {
    if value.is_empty() || !value.starts_with('/') || value.contains('\0') {
        return Err(StoreError::new(
            StoreErrorCode::StoreInvalidInput,
            format!("{label} must be one absolute filesystem root"),
        ));
    }
    Ok(crate::node_path::posix::resolve(&[value]).unwrap_or_else(|| value.to_owned()))
}

/// `inspectStoreIndex`. `decode_admin` is `decodeStoreAdminMarker` (see the prune module).
pub fn inspect_store_index(
    ops: &Ops,
    store_root: &str,
    decode_admin: &dyn Fn(&[u8]) -> Result<(), StoreError>,
) -> Result<StoreIndexInspection, StoreError> {
    let store_root = assert_absolute_root(store_root, "The store root")?;
    inspect_index(ops, &store_root, decode_admin).map_err(Fail::into_store_error)
}

fn inspect_index(
    ops: &Ops,
    store_root: &str,
    decode_admin: &dyn Fn(&[u8]) -> Result<(), StoreError>,
) -> Outcome<StoreIndexInspection> {
    if lstat_or_null(store_root)?.is_none() {
        return Ok(StoreIndexInspection {
            store: "missing",
            transaction: "idle",
            registrations: Vec::new(),
            corrupt_registration_ids: Vec::new(),
            busy_registration_ids: Vec::new(),
            objects: Vec::new(),
        });
    }
    let store_snapshot = snapshot_directory_root(
        ops,
        store_root,
        StoreErrorCode::StoreRootUnavailable,
        Some(0o700),
    )?;
    let (active, stage_names) = scan_store_admin_residues(store_root, decode_admin)?;
    let registrations_root = join(store_root, REGISTRATIONS_DIRECTORY);
    let registrations_meta = lstat_or_null(&registrations_root)?;
    assert_no_portable_sibling(
        store_root,
        REGISTRATIONS_DIRECTORY,
        registrations_meta.is_some(),
        StoreErrorCode::StoreRootUnavailable,
    )?;
    let scan = if registrations_meta.is_none() {
        RegistrationScan::default()
    } else {
        scan_registrations(ops, &registrations_root)?
    };
    let objects_root = join(store_root, "objects");
    let objects_meta = lstat_or_null(&objects_root)?;
    assert_no_portable_sibling(
        store_root,
        "objects",
        objects_meta.is_some(),
        StoreErrorCode::StoreRootUnavailable,
    )?;
    let mut objects = Vec::new();
    if objects_meta.is_some() {
        let objects_snapshot = snapshot_directory_root(
            ops,
            &objects_root,
            StoreErrorCode::StoreRootUnavailable,
            Some(0o700),
        )?;
        let names = sorted(read_directory(&objects_root)?);
        if names.len() > limits::MAX_STORE_OBJECTS * 3 {
            return Err(store_fail(
                StoreErrorCode::StoreRepairRequired,
                "The store object index exceeds its closed entry bound",
            ));
        }
        let mut busy = std::collections::BTreeSet::new();
        let mut finals = Vec::new();
        let mut portable = HashSet::new();
        for name in names {
            if !portable.insert(portable_name_key(&name)) {
                return Err(store_fail(
                    StoreErrorCode::StoreRepairRequired,
                    "A portable store-object collision requires repair",
                ));
            }
            if is_sha256_hex(&name) {
                finals.push(name);
                continue;
            }
            let Some((digest, _, _)) = object_transaction(&name) else {
                return Err(store_fail(
                    StoreErrorCode::StoreRepairRequired,
                    "An unknown store-object entry requires repair",
                ));
            };
            busy.insert(digest);
        }
        let unavailable = |digest: &str, status: &'static str| StoreObjectIndexEntry {
            archive_sha256: digest.to_owned(),
            status,
            archive_byte_size: None,
            logical_byte_size: None,
        };
        for digest in &finals {
            if busy.contains(digest) {
                objects.push(unavailable(digest, "busy"));
                continue;
            }
            match verify_object_at(ops, &join(&objects_root, digest), digest, None) {
                Ok(verified) => {
                    let logical: u128 = verified
                        .marker
                        .files
                        .iter()
                        .map(|file| u128::from(file.byte_size))
                        .sum::<u128>()
                        + u128::from(verified.marker.archive_byte_size);
                    objects.push(StoreObjectIndexEntry {
                        archive_sha256: digest.clone(),
                        status: "available",
                        archive_byte_size: Some(verified.marker.archive_byte_size),
                        logical_byte_size: Some(logical.to_string()),
                    });
                }
                Err(_) => objects.push(unavailable(digest, "corrupt")),
            }
        }
        for digest in busy.iter().filter(|digest| !finals.contains(digest)) {
            objects.push(unavailable(digest, "busy"));
        }
        objects.sort_by(|left, right| left.archive_sha256.cmp(&right.archive_sha256));
        recheck_directory_root(&objects_root, &objects_snapshot)?;
    }
    let registrations = scan
        .references
        .into_iter()
        .map(|reference| StoreProjectReferenceGeneration {
            registration_id: reference.marker.registration_id.clone(),
            generation_sha256: reference.generation_sha256,
            marker: reference.marker,
            root_status: reference.root_status,
        })
        .collect();
    recheck_directory_root(store_root, &store_snapshot)?;
    Ok(StoreIndexInspection {
        store: "available",
        transaction: if active.is_none() && stage_names.is_empty() {
            "idle"
        } else {
            "busy"
        },
        registrations,
        corrupt_registration_ids: scan.corrupt_registration_ids,
        busy_registration_ids: scan.busy_registration_ids,
        objects,
    })
}
