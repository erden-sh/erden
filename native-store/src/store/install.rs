//! The installed `.erden/` closure (store/operation.ts): `verifyInstallAt`, `inspectInstall`, `pathForLayer`,
//! `resolveInstalledClosure` and the closure reader's authenticated file reads.

use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;

use erden_package_format::codec::PACKAGE_CODEC_LIMITS;
use erden_package_format::contract::{GENERATED_MANIFEST_PATH, normalize_package_path};
use erden_package_format::manifest::decode_canonical_package_manifest;

use super::error::{StoreError, StoreErrorCode};
use super::fsops::*;
use super::marker::{
    InstallMarker, StoreMarkerFile, StoreObjectMarker, decode_install_marker, lock_sha256,
};
use super::object::{implied_directories, manifest_edges, manifest_toolchain, verify_package_tree};
use crate::contracts::lock::{
    LockToolchain, LockfileV1, decode_lock_toolchain, decode_lockfile_value,
};
use crate::js::compare_utf16;

pub const INSTALL_MARKER: &str = "install.json";
pub const LAYERS_DIRECTORY: &str = "layers";

/// `VerifiedInstall`.
#[derive(Debug, Clone)]
pub struct VerifiedInstall {
    pub marker: InstallMarker,
    pub root: Identity,
    pub closure: Closure,
    pub object_markers: HashMap<String, StoreObjectMarker>,
    pub read_only_directories: bool,
}

/// `expectedInstalledClosure`.
fn expected_installed_closure(
    marker: &InstallMarker,
    objects: &HashMap<String, StoreObjectMarker>,
) -> Outcome<HashSet<String>> {
    let mut expected = HashSet::from([INSTALL_MARKER.to_owned(), LAYERS_DIRECTORY.to_owned()]);
    for layer in &marker.layers {
        let base = format!("{LAYERS_DIRECTORY}/{}", layer.directory);
        expected.insert(base.clone());
        let Some(object) = objects.get(&layer.archive_sha256) else {
            return plain("missing object marker");
        };
        for directory in implied_directories(&object.files) {
            expected.insert(format!("{base}/{directory}"));
        }
        for file in &object.files {
            expected.insert(format!("{base}/{}", file.path));
        }
        expected.insert(format!("{base}/{GENERATED_MANIFEST_PATH}"));
    }
    Ok(expected)
}

/// `verifyInstallAt`.
pub fn verify_install_at(
    ops: &Ops,
    install_root: &str,
    expected_lock: Option<&LockfileV1>,
) -> Outcome<VerifiedInstall> {
    let root_meta = lstat(install_root)?;
    if !root_meta.is_dir()
        || root_meta.file_type().is_symlink()
        || !ops.directory_mode_matches(&root_meta, true)
    {
        return plain("install root");
    }
    let mut read_only = ops.read_only_install_directory(&root_meta);
    let marker_path = join(install_root, INSTALL_MARKER);
    let marker_identity = identity(&lstat(&marker_path)?)?;
    let marker_read =
        read_file_verified(&marker_path, None, 64 * 1024 * 1024, Some(&marker_identity))?;
    if !ops.mode_matches(&marker_read.meta, 0o444) {
        return plain("install marker mode");
    }
    let marker = decode_install_marker(&marker_read.bytes)?;
    if let Some(lock) = expected_lock {
        if marker.lock_sha256 != lock_sha256(lock)?
            || marker.manifest_dependency_sha256 != lock.manifest_dependency_sha256
            || marker.toolchain != lock.toolchain
        {
            return plain("install lock binding");
        }
        if marker.layers.len() != lock.packages.len() {
            return plain("install layer count");
        }
    }
    let nodes: HashMap<&str, &crate::contracts::lock::LockPackageNode> = expected_lock
        .map(|lock| {
            lock.packages
                .iter()
                .map(|node| (node.canonical_iri.as_str(), node))
                .collect()
        })
        .unwrap_or_default();
    let mut object_markers = HashMap::new();
    let mut aggregate: Vec<(String, Identity)> = vec![(INSTALL_MARKER.to_owned(), marker_identity)];
    let layers_path = join(install_root, LAYERS_DIRECTORY);
    let layers_identity = identity(&lstat(&layers_path)?)?;
    if layers_identity.kind != Kind::Directory {
        return plain("layers container");
    }
    aggregate.push((LAYERS_DIRECTORY.to_owned(), layers_identity));
    let mut projected_entries = 2usize;
    for layer in &marker.layers {
        let package_root = join(&layers_path, &layer.directory);
        let manifest_path = safe_join(&package_root, GENERATED_MANIFEST_PATH)?;
        let manifest_identity = identity(&lstat(&manifest_path)?)?;
        let manifest_read = read_file_verified(
            &manifest_path,
            None,
            PACKAGE_CODEC_LIMITS.max_entry_bytes,
            Some(&manifest_identity),
        )?;
        if manifest_read.sha256 != layer.manifest_sha256 {
            return plain("install manifest digest");
        }
        let manifest = decode_canonical_package_manifest(&manifest_read.bytes)
            .map_err(|_| Fail::Plain("install manifest decode"))?;
        let (version, archive_sha256, dependencies) = match nodes.get(layer.canonical_iri.as_str())
        {
            Some(node) => (
                node.version.clone(),
                node.archive_sha256.clone(),
                node.dependencies.clone(),
            ),
            None => (
                layer.version.clone(),
                layer.archive_sha256.clone(),
                manifest_edges(&manifest.dependencies),
            ),
        };
        if version != layer.version || archive_sha256 != layer.archive_sha256 {
            return plain("install layer identity");
        }
        if manifest.canonical_iri != layer.canonical_iri
            || manifest.version != version
            || manifest_edges(&manifest.dependencies) != dependencies
            || manifest_toolchain(&manifest.toolchain) != marker.toolchain
        {
            return Err(store_fail(
                StoreErrorCode::StorePackageIdentityMismatch,
                "The package archive does not match its locked identity and toolchain",
            ));
        }
        let store_marker = StoreObjectMarker {
            archive_sha256: archive_sha256.clone(),
            archive_byte_size: 1,
            manifest_sha256: layer.manifest_sha256.clone(),
            canonical_iri: layer.canonical_iri.clone(),
            version,
            dependencies,
            toolchain: marker.toolchain.clone(),
            files: manifest
                .files
                .iter()
                .map(|file| StoreMarkerFile {
                    path: file.path.clone(),
                    byte_size: file.byte_size,
                    sha256: file.sha256.clone(),
                    logical_mode: if file.executable { 0o755 } else { 0o644 },
                })
                .collect(),
        };
        projected_entries +=
            1 + store_marker.files.len() + implied_directories(&store_marker.files).len() + 1;
        if projected_entries > limits::MAX_INSTALL_ENTRIES {
            return plain("install aggregate entry bound");
        }
        let tree = verify_package_tree(ops, &package_root, &store_marker, true)?;
        read_only = read_only || tree.read_only_directories;
        let base = format!("{LAYERS_DIRECTORY}/{}", layer.directory);
        aggregate.push((base.clone(), tree.root));
        for (path, entry) in tree.closure.iter() {
            aggregate.push((format!("{base}/{path}"), entry.identity));
        }
        object_markers.insert(archive_sha256, store_marker);
    }
    // The TypeScript aggregate is a Map: a later entry for the same path replaces an earlier one.
    let mut aggregate_map: HashMap<String, Identity> = HashMap::new();
    for (path, captured) in aggregate {
        aggregate_map.insert(path, captured);
    }
    let expected = expected_installed_closure(&marker, &object_markers)?;
    let closure = collect_closure(install_root, expected.len())?;
    if closure.len() != expected.len()
        || expected.iter().any(|path| closure.get(path).is_none())
        || aggregate_map.len() != expected.len()
    {
        return plain("install closure");
    }
    for (path, captured) in &aggregate_map {
        match closure.get(path) {
            Some(entry) if same_snapshot(&entry.identity, captured) => {}
            _ => return plain("install aggregate identity"),
        }
    }
    let Some(layers_entry) = closure
        .get(LAYERS_DIRECTORY)
        .filter(|entry| entry.identity.kind == Kind::Directory)
    else {
        return plain("layers container");
    };
    let layers_meta = lstat(&layers_entry.path)?;
    if !same_identity(&layers_entry.identity, &layers_meta)
        || !ops.directory_mode_matches(&layers_meta, true)
    {
        return plain("layers container identity");
    }
    read_only = read_only || ops.read_only_install_directory(&layers_meta);
    let root_after = lstat(install_root)?;
    if !same_identity(&identity(&root_meta)?, &root_after) || root_meta.mode() != root_after.mode()
    {
        return plain("install root changed");
    }
    Ok(VerifiedInstall {
        marker,
        root: identity(&root_after)?,
        closure,
        object_markers,
        read_only_directories: read_only,
    })
}

fn lock_input(lock: &LockfileV1) -> Outcome<LockfileV1> {
    decode_lockfile_value(lock.clone()).map_err(|_| Fail::Plain("lock decode"))
}

/// `InstallInspection`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallInspection {
    /// `available`, `stale`, `missing`, `busy` or `repair-required`.
    pub status: &'static str,
    pub manifest_dependency_sha256: Option<String>,
    pub packages: Option<usize>,
}

fn is_token(value: &str) -> bool {
    (16..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `inspectInstallDetailed`: the inspection and whether an earlier release left its directories read-only.
pub fn inspect_install_detailed(
    ops: &Ops,
    project_root: &str,
    lock: &LockfileV1,
) -> Result<(InstallInspection, bool), StoreError> {
    let project_root = super::object::assert_absolute_root(project_root, "The project root")?;
    inspect_install_inner(ops, &project_root, lock).map_err(Fail::into_store_error)
}

/// `inspectInstall`.
pub fn inspect_install(
    ops: &Ops,
    project_root: &str,
    lock: &LockfileV1,
) -> Result<InstallInspection, StoreError> {
    inspect_install_detailed(ops, project_root, lock).map(|(inspection, _)| inspection)
}

fn inspect_install_inner(
    ops: &Ops,
    project_root: &str,
    lock: &LockfileV1,
) -> Outcome<(InstallInspection, bool)> {
    let project_snapshot = snapshot_directory_root(
        ops,
        project_root,
        StoreErrorCode::InstallRepairRequired,
        None,
    )?;
    let lock = lock_input(lock)?;
    let install_root = join(project_root, ".erden");
    let present = lstat_or_null(&install_root)?.is_some();
    assert_no_portable_sibling(
        project_root,
        ".erden",
        present,
        StoreErrorCode::InstallRepairRequired,
    )?;
    let finish =
        |value: InstallInspection, read_only: bool| -> Outcome<(InstallInspection, bool)> {
            assert_no_portable_sibling(
                project_root,
                ".erden",
                present,
                StoreErrorCode::InstallRepairRequired,
            )?;
            recheck_directory_root(project_root, &project_snapshot)?;
            Ok((value, read_only))
        };
    if !present {
        let mut busy = false;
        for name in read_directory(project_root)? {
            let Some(token) = name.strip_prefix(".erden.stage-") else {
                continue;
            };
            if !is_token(token) {
                continue;
            }
            if let Some(entry) = lstat_or_null(&join(project_root, &name))?
                && entry.is_dir()
                && !entry.file_type().is_symlink()
            {
                busy = true;
            }
        }
        return finish(
            InstallInspection {
                status: if busy { "busy" } else { "missing" },
                manifest_dependency_sha256: None,
                packages: None,
            },
            false,
        );
    }
    let (result, read_only) = match verify_install_at(ops, &install_root, Some(&lock)) {
        Ok(verified) => (
            InstallInspection {
                status: "available",
                manifest_dependency_sha256: Some(
                    verified.marker.manifest_dependency_sha256.clone(),
                ),
                packages: Some(verified.marker.layers.len()),
            },
            verified.read_only_directories,
        ),
        Err(_) => match verify_install_at(ops, &install_root, None) {
            Ok(verified) => (
                InstallInspection {
                    status: "stale",
                    manifest_dependency_sha256: Some(
                        verified.marker.manifest_dependency_sha256.clone(),
                    ),
                    packages: Some(verified.marker.layers.len()),
                },
                false,
            ),
            Err(_) => (
                InstallInspection {
                    status: "repair-required",
                    manifest_dependency_sha256: None,
                    packages: None,
                },
                false,
            ),
        },
    };
    finish(result, read_only)
}

/// `ResolvedLayerPath`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedLayerPath {
    pub identifier: String,
    pub canonical_iri: String,
    pub version: String,
    pub archive_sha256: String,
    pub path: String,
}

/// `pathForLayer`.
pub fn path_for_layer(
    ops: &Ops,
    project_root: &str,
    lock: &LockfileV1,
    identifier: &str,
) -> Result<ResolvedLayerPath, StoreError> {
    let project_root = super::object::assert_absolute_root(project_root, "The project root")?;
    (|| -> Outcome<ResolvedLayerPath> {
        let snapshot = snapshot_directory_root(
            ops,
            &project_root,
            StoreErrorCode::InstallRepairRequired,
            None,
        )?;
        let lock = lock_input(lock)?;
        if identifier.is_empty() {
            return Err(store_fail(
                StoreErrorCode::StoreInvalidInput,
                "A dependency layer identifier must be one well-formed nonempty string",
            ));
        }
        let install_root = join(&project_root, ".erden");
        let present = lstat_or_null(&install_root)?.is_some();
        assert_no_portable_sibling(
            &project_root,
            ".erden",
            present,
            StoreErrorCode::InstallRepairRequired,
        )?;
        let verified = verify_install_at(ops, &install_root, Some(&lock)).map_err(|error| {
            store_fail_caused(
                StoreErrorCode::InstallRepairRequired,
                "The project install cannot be authenticated",
                &error,
            )
        })?;
        assert_no_portable_sibling(
            &project_root,
            ".erden",
            true,
            StoreErrorCode::InstallRepairRequired,
        )?;
        recheck_directory_root(&project_root, &snapshot)?;
        let Some(layer) = verified
            .marker
            .layers
            .iter()
            .find(|layer| layer.identifiers.iter().any(|item| item == identifier))
        else {
            return Err(store_fail(
                StoreErrorCode::LayerNotFound,
                "The requested dependency layer is not present in the authenticated install",
            ));
        };
        Ok(ResolvedLayerPath {
            identifier: identifier.to_owned(),
            canonical_iri: layer.canonical_iri.clone(),
            version: layer.version.clone(),
            archive_sha256: layer.archive_sha256.clone(),
            path: join(&join(&install_root, LAYERS_DIRECTORY), &layer.directory),
        })
    })()
    .map_err(Fail::into_store_error)
}

/// `ResolvedInstalledFile`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedInstalledFile {
    pub path: String,
    pub byte_size: u64,
    pub sha256: String,
    pub logical_mode: u32,
}

/// `ResolvedInstalledLayer`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedInstalledLayer {
    pub canonical_iri: String,
    pub version: String,
    pub archive_sha256: String,
    pub identifiers: Vec<String>,
    pub root: String,
    pub files: Vec<ResolvedInstalledFile>,
}

/// `ResolvedInstalledClosure` with the reader capability the TypeScript keeps in a WeakMap: only a closure this
/// module resolved can read files.
#[derive(Debug, Clone)]
pub struct ResolvedInstalledClosure {
    pub lock_sha256: String,
    pub manifest_dependency_sha256: String,
    pub toolchain: LockToolchain,
    pub layers: Vec<ResolvedInstalledLayer>,
    capability: Capability,
}

#[derive(Debug, Clone)]
struct Capability {
    project_root: String,
    project_snapshot: RootSnapshot,
    install_root: String,
    verified: VerifiedInstall,
    layer_directories: HashMap<String, String>,
}

/// `resolveInstalledClosure`.
pub fn resolve_installed_closure(
    ops: &Ops,
    project_root: &str,
    lock: &LockfileV1,
) -> Result<ResolvedInstalledClosure, StoreError> {
    let project_root = super::object::assert_absolute_root(project_root, "The project root")?;
    resolve_closure(ops, &project_root, lock).map_err(Fail::into_store_error)
}

fn repair(message: &str) -> Fail {
    store_fail(StoreErrorCode::InstallRepairRequired, message)
}

fn resolve_closure(
    ops: &Ops,
    project_root: &str,
    lock: &LockfileV1,
) -> Outcome<ResolvedInstalledClosure> {
    let lock = lock_input(lock)?;
    let project_snapshot = snapshot_directory_root(
        ops,
        project_root,
        StoreErrorCode::InstallRepairRequired,
        None,
    )?;
    let install_root = join(project_root, ".erden");
    let present = lstat_or_null(&install_root)?.is_some();
    assert_no_portable_sibling(
        project_root,
        ".erden",
        present,
        StoreErrorCode::InstallRepairRequired,
    )?;
    if !present {
        return Err(store_fail(
            StoreErrorCode::InstallMissing,
            "The exact locked project installation is missing",
        ));
    }
    let verified = verify_install_at(ops, &install_root, Some(&lock)).map_err(|error| {
        repair("The exact locked project installation cannot be authenticated").caused_by(&error)
    })?;
    let layers_by_iri: HashMap<&str, &super::marker::InstallMarkerLayer> = verified
        .marker
        .layers
        .iter()
        .map(|layer| (layer.canonical_iri.as_str(), layer))
        .collect();
    let mut layers = Vec::with_capacity(lock.packages.len());
    for node in &lock.packages {
        let Some(layer) = layers_by_iri
            .get(node.canonical_iri.as_str())
            .filter(|layer| {
                layer.version == node.version && layer.archive_sha256 == node.archive_sha256
            })
        else {
            return Err(repair(
                "The authenticated install marker does not match canonical lock order",
            ));
        };
        let root = join(&join(&install_root, LAYERS_DIRECTORY), &layer.directory);
        let marker = verified.object_markers.get(&node.archive_sha256);
        let generated = verified
            .closure
            .get(&format!(
                "{LAYERS_DIRECTORY}/{}/{GENERATED_MANIFEST_PATH}",
                layer.directory
            ))
            .map(|entry| entry.identity);
        let (Some(marker), Some(generated)) = (
            marker,
            generated.filter(|identity| identity.kind == Kind::File),
        ) else {
            return Err(repair(
                "The authenticated dependency layer file index is incomplete",
            ));
        };
        let mut files: Vec<ResolvedInstalledFile> = marker
            .files
            .iter()
            .map(|file| ResolvedInstalledFile {
                path: file.path.clone(),
                byte_size: file.byte_size,
                sha256: file.sha256.clone(),
                logical_mode: file.logical_mode,
            })
            .collect();
        files.push(ResolvedInstalledFile {
            path: GENERATED_MANIFEST_PATH.to_owned(),
            byte_size: generated.size,
            sha256: layer.manifest_sha256.clone(),
            logical_mode: 0o644,
        });
        files.sort_by(|left, right| compare_utf16(&left.path, &right.path));
        layers.push(ResolvedInstalledLayer {
            canonical_iri: node.canonical_iri.clone(),
            version: node.version.clone(),
            archive_sha256: node.archive_sha256.clone(),
            identifiers: layer.identifiers.clone(),
            root,
            files,
        });
    }
    assert_no_portable_sibling(
        project_root,
        ".erden",
        true,
        StoreErrorCode::InstallRepairRequired,
    )?;
    recheck_directory_root(project_root, &project_snapshot)?;
    let final_closure = collect_closure(&install_root, verified.closure.len())?;
    let final_root = lstat(&install_root)?;
    if !same_closure(&verified.closure, &final_closure)
        || !same_identity(&verified.root, &final_root)
        || verified.root.mode != final_root.mode()
    {
        return Err(repair(
            "The authenticated project installation changed before its closure was returned",
        ));
    }
    decode_lock_toolchain(&verified.marker.toolchain)
        .map_err(|_| Fail::Plain("toolchain decode"))?;
    let toolchain = verified.marker.toolchain.clone();
    Ok(ResolvedInstalledClosure {
        lock_sha256: verified.marker.lock_sha256.clone(),
        manifest_dependency_sha256: verified.marker.manifest_dependency_sha256.clone(),
        toolchain,
        layers,
        capability: Capability {
            project_root: project_root.to_owned(),
            project_snapshot,
            install_root,
            layer_directories: verified
                .marker
                .layers
                .iter()
                .map(|layer| (layer.canonical_iri.clone(), layer.directory.clone()))
                .collect(),
            verified,
        },
    })
}

/// `AuthenticatedInstalledFile`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedInstalledFile {
    pub file: ResolvedInstalledFile,
    pub bytes: Vec<u8>,
}

impl ResolvedInstalledClosure {
    /// `InstalledClosureReader.readFile` (`authenticatedInstalledFile`).
    pub fn read_file(
        &self,
        ops: &Ops,
        canonical_iri: &str,
        path: &str,
    ) -> Result<AuthenticatedInstalledFile, StoreError> {
        self.read(ops, canonical_iri, path)
            .map_err(Fail::into_store_error)
    }

    fn read(
        &self,
        ops: &Ops,
        canonical_iri: &str,
        raw_path: &str,
    ) -> Outcome<AuthenticatedInstalledFile> {
        let path = normalize_package_path(raw_path).map_err(|error| {
            store_fail_caused(
                StoreErrorCode::StoreInvalidInput,
                "The installed package file path is invalid",
                &foreign(error.code.as_str(), error.message),
            )
        })?;
        if path != raw_path {
            return Err(store_fail(
                StoreErrorCode::StoreInvalidInput,
                "The installed package file request is not canonical",
            ));
        }
        let capability = &self.capability;
        let layer = self
            .layers
            .iter()
            .find(|item| item.canonical_iri == canonical_iri);
        let directory = capability.layer_directories.get(canonical_iri);
        let expected = layer.and_then(|layer| layer.files.iter().find(|file| file.path == path));
        let (Some(directory), Some(expected)) = (directory, expected) else {
            return Err(store_fail(
                StoreErrorCode::LayerNotFound,
                "The authenticated installed package file is not present",
            ));
        };
        let closure_path = format!("{LAYERS_DIRECTORY}/{directory}/{path}");
        let Some(entry) = capability
            .verified
            .closure
            .get(&closure_path)
            .filter(|entry| entry.identity.kind == Kind::File)
        else {
            return Err(repair(
                "The authenticated installed package file is unavailable",
            ));
        };
        let read = read_file_verified(
            &entry.path,
            Some(expected.byte_size),
            expected.byte_size,
            Some(&entry.identity),
        )?;
        let expected_physical = if expected.logical_mode == 0o755 {
            0o555
        } else {
            0o444
        };
        if read.sha256 != expected.sha256 || !ops.mode_matches(&read.meta, expected_physical) {
            return Err(repair(
                "The authenticated installed package file changed before it was consumed",
            ));
        }
        assert_no_portable_sibling(
            &capability.project_root,
            ".erden",
            true,
            StoreErrorCode::InstallRepairRequired,
        )?;
        recheck_directory_root(&capability.project_root, &capability.project_snapshot)?;
        let install_after = lstat(&capability.install_root)?;
        if !same_identity(&capability.verified.root, &install_after)
            || capability.verified.root.mode != install_after.mode()
        {
            return Err(repair(
                "The authenticated project installation changed while a package file was consumed",
            ));
        }
        Ok(AuthenticatedInstalledFile {
            file: expected.clone(),
            bytes: read.bytes,
        })
    }
}
