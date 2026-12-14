//! `putPackage` and `repairPackage` (store/operation.ts): extract one archive into an owned object stage while teeing
//! its bytes to the stage's archive file, prove the stage, and publish it (`put`) or swap it for a quarantined corrupt
//! object (`repair`). Every failure removes only what the transaction can prove it owns.
//!
//! Divergences: there is no `AbortSignal`; the extractor's transaction token is drawn from the same injected token
//! source as the store's (the TypeScript's port has a separate `extractionOperations.token`).

use crate::commit::Committed;
use crate::store::error::Descriptor;
use std::cell::RefCell;
use std::fs::File;

use erden_package_format::codec::{PACKAGE_CODEC_LIMITS, SourceChunk, ValidatedArchive};
use erden_package_format::contract::GENERATED_MANIFEST_PATH;
use erden_package_format::extract::{
    ExtractOptions, ExtractionOps, NodeOps, Stat, extract_package_archive_with,
};

use super::error::{StoreError, StoreErrorCode};
use super::fsops::*;
use super::marker::{
    StoreMarkerFile, StoreObjectMarker, encode_store_object_marker, validated_identity,
};
use super::object::{
    ARCHIVE_FILE, PACKAGE_DIRECTORY, STORE_MARKER, assert_absolute_root, implied_directories,
    manifest_edges, manifest_toolchain, verify_object_at,
};
use super::prune::{Effects, ensure_directory};
use super::txn::*;
use crate::contracts::lock::schema::decode_lock_toolchain;
use crate::contracts::lock::{LockPackageEdge, LockPackageNode, LockToolchain};
use crate::js::is_sha256_hex;

/// `PackageArchiveSource`: the archive's bytes, or its chunks as an async iterable would yield them.
pub enum ArchiveSource {
    Bytes(Vec<u8>),
    Chunks(Box<dyn Iterator<Item = SourceChunk>>),
}

/// `PutPackageInput`, already typed.
pub struct PutPackageInput {
    pub store_root: String,
    pub expected: LockPackageNode,
    pub toolchain: LockToolchain,
    pub archive: ArchiveSource,
}

/// `PutPackageResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PutPackageResult {
    /// `stored` or `hit`.
    pub status: &'static str,
    pub archive_sha256: String,
    pub canonical_iri: String,
    pub version: String,
    pub file_count: usize,
}

/// `RepairPackageResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairPackageResult {
    /// Always `repaired`.
    pub status: &'static str,
    /// `clean` or `cleanup-residue-retained`.
    pub cleanup: &'static str,
    pub archive_sha256: String,
    pub canonical_iri: String,
    pub version: String,
    pub file_count: usize,
}

/// The validated expectation: `snapshotExpectedPackageNode` with the decoded toolchain.
struct Expected {
    canonical_iri: String,
    version: String,
    archive_sha256: String,
    dependencies: Vec<LockPackageEdge>,
    toolchain: LockToolchain,
}

impl Expected {
    fn tuple(&self) -> Option<(&str, &str, &[LockPackageEdge], &LockToolchain)> {
        Some((
            &self.canonical_iri,
            &self.version,
            &self.dependencies,
            &self.toolchain,
        ))
    }

    fn matches(&self, marker: &StoreObjectMarker) -> bool {
        marker.canonical_iri == self.canonical_iri
            && marker.version == self.version
            && marker.dependencies == self.dependencies
            && marker.toolchain == self.toolchain
    }
}

/// The checks both operations make before touching the filesystem.
fn validate_input(input: &PutPackageInput) -> Result<(String, Expected), StoreError> {
    let store_root = assert_absolute_root(&input.store_root, "The store root")?;
    decode_lock_toolchain(&input.toolchain)
        .map_err(|_| Fail::Plain("toolchain").into_store_error())?;
    let invalid = || {
        StoreError::new(
            StoreErrorCode::StoreInvalidInput,
            "The expected locked package node is invalid",
        )
    };
    if !is_sha256_hex(&input.expected.archive_sha256) {
        return Err(invalid());
    }
    let (canonical_iri, version, dependencies, _) = validated_identity(
        &input.expected.canonical_iri,
        &input.expected.version,
        &input.expected.dependencies,
        &input.toolchain,
    )
    .ok_or_else(invalid)?;
    if let ArchiveSource::Bytes(bytes) = &input.archive
        && bytes.len() as u64 > PACKAGE_CODEC_LIMITS.max_compressed_bytes
    {
        return Err(StoreError::new(
            StoreErrorCode::StoreInvalidInput,
            "The package archive exceeds the closed compressed-byte bound",
        ));
    }
    Ok((
        store_root,
        Expected {
            canonical_iri,
            version,
            archive_sha256: input.expected.archive_sha256.clone(),
            dependencies,
            toolchain: input.toolchain.clone(),
        },
    ))
}

// ---------------------------------------------------------------------------------------------------------------
// Extraction with a fixed token

/// The real filesystem with an injected extraction token.
/// The extractor's filesystem, which writes the package into the stage: it holds the commit token, so it exists only
/// once the caller has committed.
struct TokenOps<'a> {
    token: String,
    _committed: &'a Committed,
}

// It forwards the extractor's writes to the package format's own filesystem.
#[allow(clippy::disallowed_methods)]
impl ExtractionOps for TokenOps<'_> {
    fn lstat(&self, path: &str) -> std::io::Result<Stat> {
        NodeOps.lstat(path)
    }
    fn mkdir(&self, path: &str, mode: u32) -> std::io::Result<()> {
        NodeOps.mkdir(path, mode)
    }
    fn open_read(&self, path: &str) -> std::io::Result<File> {
        NodeOps.open_read(path)
    }
    fn open_exclusive(&self, path: &str, mode: u32) -> std::io::Result<File> {
        NodeOps.open_exclusive(path, mode)
    }
    fn fstat(&self, file: &File) -> std::io::Result<Stat> {
        NodeOps.fstat(file)
    }
    fn read_at(&self, file: &File, buffer: &mut [u8], position: u64) -> std::io::Result<usize> {
        NodeOps.read_at(file, buffer, position)
    }
    fn write(&self, file: &mut File, bytes: &[u8]) -> std::io::Result<usize> {
        NodeOps.write(file, bytes)
    }
    fn sync(&self, file: &File) -> std::io::Result<()> {
        NodeOps.sync(file)
    }
    fn readdir(&self, path: &str) -> std::io::Result<Vec<String>> {
        NodeOps.readdir(path)
    }
    fn realpath(&self, path: &str) -> std::io::Result<String> {
        NodeOps.realpath(path)
    }
    fn rename(&self, from: &str, to: &str) -> std::io::Result<()> {
        NodeOps.rename(from, to)
    }
    fn rm(&self, path: &str) -> std::io::Result<()> {
        NodeOps.rm(path)
    }
    fn rmdir(&self, path: &str) -> std::io::Result<()> {
        NodeOps.rmdir(path)
    }
    fn open_directory(&self, path: &str) -> std::io::Result<(File, Stat)> {
        NodeOps.open_directory(path)
    }
    fn fchmod(&self, file: &File, mode: u32) -> std::io::Result<()> {
        NodeOps.fchmod(file, mode)
    }
    fn token(&self) -> String {
        self.token.clone()
    }
}

/// `teeArchive`'s shared state.
struct Tee {
    file: RefCell<File>,
    bytes: RefCell<u64>,
    hash: RefCell<Option<sha2::Sha256>>,
    digest: RefCell<Option<String>>,
    bound_failure: RefCell<bool>,
}

fn archive_chunks(source: ArchiveSource) -> Box<dyn Iterator<Item = SourceChunk>> {
    match source {
        ArchiveSource::Bytes(bytes) => Box::new(std::iter::once(Ok(bytes))),
        ArchiveSource::Chunks(chunks) => chunks,
    }
}

/// `teeArchive`: every chunk is written to the stage's archive file and hashed before extraction sees it.
fn tee<'a>(
    committed: &'a Committed,
    source: ArchiveSource,
    state: &'a Tee,
) -> impl Iterator<Item = SourceChunk> + 'a {
    use sha2::Digest;
    let mut chunks = archive_chunks(source);
    let mut finished = false;
    std::iter::from_fn(move || {
        if finished {
            return None;
        }
        let step = (|| -> Result<Option<Vec<u8>>, String> {
            match chunks.next() {
                Some(Ok(chunk)) => {
                    let total = *state.bytes.borrow();
                    if chunk.len() as u64 > PACKAGE_CODEC_LIMITS.max_compressed_bytes - total {
                        *state.bound_failure.borrow_mut() = true;
                        return Err("archive bound".to_owned());
                    }
                    state
                        .file
                        .borrow()
                        .write_every(committed, &chunk)
                        .map_err(|error| error.to_string())?;
                    if let Some(hash) = state.hash.borrow_mut().as_mut() {
                        hash.update(&chunk);
                    }
                    *state.bytes.borrow_mut() += chunk.len() as u64;
                    Ok(Some(chunk))
                }
                Some(Err(error)) => Err(error),
                None => {
                    state
                        .file
                        .borrow()
                        .fsync()
                        .map_err(|error| error.to_string())?;
                    if let Some(hash) = state.hash.borrow_mut().take() {
                        *state.digest.borrow_mut() = Some(crate::js::hex(&hash.finalize()));
                    }
                    Ok(None)
                }
            }
        })();
        match step {
            Ok(Some(chunk)) => Some(Ok(chunk)),
            Ok(None) => {
                finished = true;
                None
            }
            Err(error) => {
                finished = true;
                Some(Err(error))
            }
        }
    })
}

/// `buildStoreObjectMarker`.
fn build_object_marker(
    expected: &Expected,
    validated: &ValidatedArchive,
) -> Outcome<StoreObjectMarker> {
    let Some((canonical_iri, version, dependencies, toolchain)) = validated_identity(
        &expected.canonical_iri,
        &expected.version,
        &expected.dependencies,
        &expected.toolchain,
    ) else {
        return plain("validated identity");
    };
    let marker = StoreObjectMarker {
        archive_sha256: validated.archive_sha256.clone(),
        archive_byte_size: validated.compressed_bytes,
        manifest_sha256: validated.manifest_sha256.clone(),
        canonical_iri,
        version,
        dependencies,
        toolchain,
        files: validated
            .files
            .iter()
            .map(|file| StoreMarkerFile {
                path: file.file.path.clone(),
                byte_size: file.file.byte_size,
                sha256: file.file.sha256.clone(),
                logical_mode: file.mode,
            })
            .collect(),
    };
    encode_store_object_marker(&marker)?;
    Ok(marker)
}

/// `protectExtractedPackage`: each mode through a handle checked against the identity the stage captured.
fn protect_extracted_package(
    committed: &Committed,
    stage_root: &str,
    owned: &OwnedTree,
    marker: &StoreObjectMarker,
) -> Outcome<()> {
    let logical = |path: &str| format!("{PACKAGE_DIRECTORY}/{path}");
    for file in &marker.files {
        let mode = if file.logical_mode == 0o755 {
            0o555
        } else {
            0o444
        };
        chmod_owned_path(committed, owned, stage_root, &logical(&file.path), mode)?;
    }
    chmod_owned_path(
        committed,
        owned,
        stage_root,
        &logical(GENERATED_MANIFEST_PATH),
        0o444,
    )?;
    let mut directories: Vec<String> = implied_directories(&marker.files).into_iter().collect();
    // A stable sort by descending depth; the set's order is the TypeScript's insertion order, which only matters
    // between directories of the same depth, where chmod order has no observable effect.
    directories.sort_by_key(|directory| std::cmp::Reverse(directory.split('/').count()));
    for directory in directories {
        chmod_owned_path(committed, owned, stage_root, &logical(&directory), 0o555)?;
    }
    chmod_owned_path(committed, owned, stage_root, PACKAGE_DIRECTORY, 0o555)
}

/// The part of `putPackage` and `repairPackage` that fills a reserved stage: the teed archive, the extracted and
/// protected package, and the object marker. Records each created path in `owned`.
fn fill_stage(
    committed: &Committed,
    stage_root: &str,
    archive: ArchiveSource,
    expected: &Expected,
    extraction_token: String,
    owned: &mut OwnedTree,
    digest_message: &str,
) -> Outcome<StoreObjectMarker> {
    use sha2::Digest;
    let archive_path = join(stage_root, ARCHIVE_FILE);
    let file = committed.create_new(&archive_path, 0o600)?;
    owned
        .entries
        .insert(ARCHIVE_FILE.to_owned(), identity(&file.fstat()?)?);
    let state = Tee {
        file: RefCell::new(file),
        bytes: RefCell::new(0),
        hash: RefCell::new(Some(sha2::Sha256::new())),
        digest: RefCell::new(None),
        bound_failure: RefCell::new(false),
    };
    let options = ExtractOptions {
        destination: join(stage_root, PACKAGE_DIRECTORY),
        limits: Default::default(),
    };
    let extraction_ops = TokenOps {
        token: extraction_token,
        _committed: committed,
    };
    let validated = match extract_package_archive_with(
        tee(committed, archive, &state),
        &options,
        &extraction_ops,
    ) {
        Ok(validated) => validated,
        Err(_) if *state.bound_failure.borrow() => {
            return Err(store_fail(
                StoreErrorCode::StoreInvalidInput,
                "The package archive exceeds the closed compressed-byte bound",
            ));
        }
        Err(error) => return Err(foreign(error.code.as_str(), error.message)),
    };
    capture_owned_subtree(owned, stage_root, PACKAGE_DIRECTORY)?;
    let Tee { file, digest, .. } = state;
    drop(file);
    if digest.into_inner().as_deref() != Some(expected.archive_sha256.as_str())
        || validated.archive_sha256 != expected.archive_sha256
    {
        return Err(store_fail(
            StoreErrorCode::StoreArchiveDigestMismatch,
            digest_message,
        ));
    }
    if validated.manifest.canonical_iri != expected.canonical_iri
        || validated.manifest.version != expected.version
        || manifest_edges(&validated.manifest.dependencies) != expected.dependencies
        || manifest_toolchain(&validated.manifest.toolchain) != expected.toolchain
    {
        return Err(store_fail(
            StoreErrorCode::StorePackageIdentityMismatch,
            "The package archive does not match its locked identity and toolchain",
        ));
    }
    let marker = build_object_marker(expected, &validated)?;
    chmod_owned_path(committed, owned, stage_root, ARCHIVE_FILE, 0o444)?;
    protect_extracted_package(committed, stage_root, owned, &marker)?;
    let marker_path = join(stage_root, STORE_MARKER);
    let handle = committed.create_new(&marker_path, 0o600)?;
    owned
        .entries
        .insert(STORE_MARKER.to_owned(), identity(&handle.fstat()?)?);
    handle.write_every(committed, &encode_store_object_marker(&marker)?)?;
    handle.fsync()?;
    // Through the handle: a path-based chmod would follow a symlink swapped in for the marker.
    handle.fchmod(committed, 0o444)?;
    drop(handle);
    chmod_owned(committed, stage_root, 0o555, &owned.root)?;
    Ok(marker)
}

// ---------------------------------------------------------------------------------------------------------------
// putPackage

/// `putPackage`.
pub fn put_package(
    committed: &Committed,
    ops: &Ops,
    input: PutPackageInput,
    effects: &mut Effects<'_>,
) -> Result<PutPackageResult, StoreError> {
    let (store_root, expected) = validate_input(&input)?;
    put(
        committed,
        ops,
        &store_root,
        &expected,
        input.archive,
        effects,
    )
    .map_err(Fail::into_store_error)
}

fn put(
    committed: &Committed,
    ops: &Ops,
    store_root: &str,
    expected: &Expected,
    archive: ArchiveSource,
    effects: &mut Effects<'_>,
) -> Outcome<PutPackageResult> {
    let sha = expected.archive_sha256.as_str();
    ensure_directory(committed, ops, store_root, 0o700)?;
    assert_store_administration_idle(store_root)?;
    let store_snapshot = snapshot_directory_root(
        ops,
        store_root,
        StoreErrorCode::StoreRootUnavailable,
        Some(0o700),
    )?;
    assert_store_administration_idle(store_root)?;
    let objects_root = join(store_root, "objects");
    let objects_before = lstat_or_null(&objects_root)?;
    assert_no_portable_sibling(
        store_root,
        "objects",
        objects_before.is_some(),
        StoreErrorCode::StoreRootUnavailable,
    )?;
    ensure_directory(committed, ops, &objects_root, 0o700)?;
    let objects_snapshot = snapshot_directory_root(
        ops,
        &objects_root,
        StoreErrorCode::StoreRootUnavailable,
        Some(0o700),
    )?;
    let (inspection, object) = inspect_object(
        ops,
        store_root,
        sha,
        effects.now_ms,
        Reclaim::Stale(committed),
    )?;
    match inspection.status {
        "available" => {
            let Some(object) = object.filter(|object| expected.matches(&object.marker)) else {
                return Err(store_fail(
                    StoreErrorCode::StorePackageIdentityMismatch,
                    "The existing store object does not match the requested locked package",
                ));
            };
            recheck_directory_root(store_root, &store_snapshot)?;
            recheck_directory_root(&objects_root, &objects_snapshot)?;
            return Ok(PutPackageResult {
                status: "hit",
                archive_sha256: sha.to_owned(),
                canonical_iri: expected.canonical_iri.clone(),
                version: expected.version.clone(),
                file_count: object.marker.files.len(),
            });
        }
        "busy" => {
            return Err(store_fail(
                StoreErrorCode::StoreObjectBusy,
                "The locked package object is being created by another operation",
            ));
        }
        "repair-required" => {
            return Err(store_fail(
                StoreErrorCode::StoreRepairRequired,
                "The locked package object is corrupt and requires explicit repair",
            ));
        }
        _ => {}
    }
    let token = (effects.token)();
    if !is_token(&token) {
        return Err(store_fail(
            StoreErrorCode::StoreInvalidInput,
            "The store transaction token is invalid",
        ));
    }
    let stage_name = format!(".{sha}.stage-{token}");
    assert_no_portable_sibling(
        &objects_root,
        &stage_name,
        false,
        StoreErrorCode::StoreRootUnavailable,
    )?;
    assert_no_portable_sibling(
        &objects_root,
        sha,
        false,
        StoreErrorCode::StoreRootUnavailable,
    )?;
    let stage_root = join(&objects_root, &stage_name);
    let stage_identity = reserve_transaction_directory(
        committed,
        &stage_root,
        StoreErrorCode::StoreRollbackUnsafe,
        "The store transaction reservation could not be authenticated",
    )?;
    let mut owned = OwnedTree::new(stage_identity);
    let extraction_token = (effects.token)();
    let attempt = (|| -> Outcome<PutPackageResult> {
        let marker = fill_stage(
            committed,
            &stage_root,
            archive,
            expected,
            extraction_token,
            &mut owned,
            "The package archive bytes do not match the locked digest",
        )?;
        recheck_directory_root(store_root, &store_snapshot)?;
        recheck_directory_root(&objects_root, &objects_snapshot)?;
        assert_no_portable_sibling(
            &objects_root,
            sha,
            false,
            StoreErrorCode::StoreRootUnavailable,
        )?;
        verify_object_at(ops, &stage_root, sha, expected.tuple())?;
        if !path_tree_matches_owned(&stage_root, &owned)? {
            return Err(store_fail(
                StoreErrorCode::StoreRollbackUnsafe,
                "The package object stage ownership changed before publication",
            ));
        }
        let final_root = object_path(store_root, sha);
        let rename_error = committed.rename(&stage_root, &final_root).err();
        if let Err(error) = verify_object_at(ops, &final_root, sha, expected.tuple()) {
            let final_meta = lstat_or_null(&final_root)?;
            if final_meta.is_some_and(|meta| same_identity(&owned.root, &meta))
                && !remove_owned_tree(committed, &final_root, &mut owned, false)
            {
                return Err(store_fail_caused(
                    StoreErrorCode::StoreRollbackUnsafe,
                    "A failed object publication left residue whose ownership changed",
                    &error,
                ));
            }
            return Err(rename_error.map_or(error, Fail::Io));
        }
        assert_no_portable_sibling(
            &objects_root,
            sha,
            true,
            StoreErrorCode::StoreRepairRequired,
        )?;
        recheck_directory_root(store_root, &store_snapshot)?;
        recheck_directory_root(&objects_root, &objects_snapshot)?;
        Ok(PutPackageResult {
            status: "stored",
            archive_sha256: sha.to_owned(),
            canonical_iri: expected.canonical_iri.clone(),
            version: expected.version.clone(),
            file_count: marker.files.len(),
        })
    })();
    let error = match attempt {
        Ok(result) => return Ok(result),
        Err(error) => error,
    };
    let stage_now = lstat_or_null(&stage_root).ok().flatten();
    if stage_now.is_some_and(|meta| same_identity(&stage_identity, &meta))
        && !remove_owned_tree(committed, &stage_root, &mut owned, false)
    {
        return Err(store_fail_caused(
            StoreErrorCode::StoreRollbackUnsafe,
            "Package ingest failed and left inert transaction residue whose ownership could not be proven",
            &error,
        ));
    }
    Err(error)
}

// ---------------------------------------------------------------------------------------------------------------
// repairPackage

/// The names of one repair transaction.
struct RepairNames<'a> {
    objects_root: &'a str,
    backup_root: &'a str,
    backup_name: &'a str,
    final_root: &'a str,
    archive_sha256: &'a str,
}

fn repair_sibling(parent: &str, name: &str, allow_exact: bool) -> Outcome<()> {
    assert_no_portable_sibling(
        parent,
        name,
        allow_exact,
        StoreErrorCode::StoreRepairRequired,
    )
}

/// `restoreObjectBackup`.
fn restore_object_backup(
    committed: &Committed,
    names: &RepairNames<'_>,
    previous: &OwnedTree,
) -> Outcome<()> {
    let restored = (|| -> Outcome<()> {
        repair_sibling(names.objects_root, names.backup_name, true)?;
        repair_sibling(names.objects_root, names.archive_sha256, false)?;
        if !path_tree_matches_snapshot(names.backup_root, previous)? {
            return plain("backup changed");
        }
        repair_sibling(names.objects_root, names.backup_name, true)?;
        repair_sibling(names.objects_root, names.archive_sha256, false)?;
        let rename_failure = committed.rename(names.backup_root, names.final_root).err();
        if !path_tree_matches_snapshot(names.final_root, previous)? {
            return Err(rename_failure.map_or(Fail::Plain("restore changed"), Fail::Io));
        }
        repair_sibling(names.objects_root, names.backup_name, false)?;
        repair_sibling(names.objects_root, names.archive_sha256, true)
    })();
    restored.map_err(|error| {
        store_fail_caused(
            StoreErrorCode::StoreRollbackUnsafe,
            "The quarantined corrupt store object could not be restored safely",
            &error,
        )
    })
}

/// `repairPackage`.
pub fn repair_package(
    committed: &Committed,
    ops: &Ops,
    input: PutPackageInput,
    effects: &mut Effects<'_>,
) -> Result<RepairPackageResult, StoreError> {
    let (store_root, expected) = validate_input(&input)?;
    repair(
        committed,
        ops,
        &store_root,
        &expected,
        input.archive,
        effects,
    )
    .map_err(Fail::into_store_error)
}

fn repair(
    committed: &Committed,
    ops: &Ops,
    store_root: &str,
    expected: &Expected,
    archive: ArchiveSource,
    effects: &mut Effects<'_>,
) -> Outcome<RepairPackageResult> {
    let sha = expected.archive_sha256.as_str();
    let store_snapshot = snapshot_directory_root(
        ops,
        store_root,
        StoreErrorCode::StoreRootUnavailable,
        Some(0o700),
    )?;
    assert_store_administration_idle(store_root)?;
    let objects_root = join(store_root, "objects");
    let objects_snapshot = snapshot_directory_root(
        ops,
        &objects_root,
        StoreErrorCode::StoreRootUnavailable,
        Some(0o700),
    )?;
    if has_object_transaction_residue(
        &objects_root,
        sha,
        effects.now_ms,
        Reclaim::Stale(committed),
    )? {
        return Err(store_fail(
            StoreErrorCode::StoreObjectBusy,
            "The corrupt store object already has transaction residue",
        ));
    }
    let (inspection, object) = inspect_object(
        ops,
        store_root,
        sha,
        effects.now_ms,
        Reclaim::Stale(committed),
    )?;
    match inspection.status {
        "missing" => {
            return Err(store_fail(
                StoreErrorCode::StoreObjectMissing,
                "The corrupt store object disappeared before repair",
            ));
        }
        "busy" => {
            return Err(store_fail(
                StoreErrorCode::StoreObjectBusy,
                "The corrupt store object is being changed by another operation",
            ));
        }
        "available" => {
            let Some(object) = object.filter(|object| expected.matches(&object.marker)) else {
                return Err(store_fail(
                    StoreErrorCode::StorePackageIdentityMismatch,
                    "The repaired store object does not match the requested locked package",
                ));
            };
            return Ok(RepairPackageResult {
                status: "repaired",
                cleanup: "clean",
                archive_sha256: sha.to_owned(),
                canonical_iri: expected.canonical_iri.clone(),
                version: expected.version.clone(),
                file_count: object.marker.files.len(),
            });
        }
        _ => {}
    }
    let final_root = object_path(store_root, sha);
    let previous = capture_bounded_owned_tree(&final_root)?;
    let token = (effects.token)();
    if !is_token(&token) {
        return Err(store_fail(
            StoreErrorCode::StoreInvalidInput,
            "The repair transaction token is invalid",
        ));
    }
    let stage_name = format!(".{sha}.stage-{token}");
    let backup_name = format!(".{sha}.backup-{token}");
    let stage_root = join(&objects_root, &stage_name);
    let backup_root = join(&objects_root, &backup_name);
    let names = RepairNames {
        objects_root: &objects_root,
        backup_root: &backup_root,
        backup_name: &backup_name,
        final_root: &final_root,
        archive_sha256: sha,
    };
    repair_sibling(&objects_root, &stage_name, false)?;
    repair_sibling(&objects_root, &backup_name, false)?;
    repair_sibling(&objects_root, sha, true)?;
    let stage_identity = reserve_transaction_directory(
        committed,
        &stage_root,
        StoreErrorCode::StoreRollbackUnsafe,
        "The repair stage reservation could not be authenticated",
    )?;
    let mut construction = OwnedTree::new(stage_identity);
    let mut replacement: Option<OwnedTree> = None;
    let mut previous_backed_up = false;
    let extraction_token = (effects.token)();
    let attempt = (|| -> Outcome<RepairPackageResult> {
        repair_sibling(&objects_root, &stage_name, true)?;
        let marker = fill_stage(
            committed,
            &stage_root,
            archive,
            expected,
            extraction_token,
            &mut construction,
            "The repair archive bytes do not match the locked digest",
        )?;
        let verified_stage = verify_object_at(ops, &stage_root, sha, expected.tuple())?;
        let replacement_owned = replacement.insert(OwnedTree::from_closure(
            verified_stage.identity,
            &verified_stage.closure,
        ));
        repair_sibling(&objects_root, &stage_name, true)?;
        if !path_tree_matches_snapshot(&stage_root, replacement_owned)? {
            return Err(store_fail(
                StoreErrorCode::StoreRollbackUnsafe,
                "The repair stage changed before the corrupt object was quarantined",
            ));
        }
        recheck_directory_root(store_root, &store_snapshot)?;
        recheck_directory_root(&objects_root, &objects_snapshot)?;
        repair_sibling(&objects_root, &stage_name, true)?;
        repair_sibling(&objects_root, &backup_name, false)?;
        repair_sibling(&objects_root, sha, true)?;
        if !path_tree_matches_snapshot(&final_root, &previous)? {
            return Err(store_fail(
                StoreErrorCode::StoreRollbackUnsafe,
                "The corrupt store object changed before quarantine",
            ));
        }
        repair_sibling(&objects_root, &stage_name, true)?;
        repair_sibling(&objects_root, &backup_name, false)?;
        repair_sibling(&objects_root, sha, true)?;
        let backup_rename_failure = committed.rename(&final_root, &backup_root).err();
        let final_after = lstat_or_null(&final_root)?;
        let backup_after = lstat_or_null(&backup_root)?;
        previous_backed_up = final_after.is_none();
        if final_after.is_some()
            || !backup_after.is_some_and(|meta| same_identity(&previous.root, &meta))
        {
            return Err(backup_rename_failure.map_or_else(
                || {
                    store_fail(
                        StoreErrorCode::StoreRollbackUnsafe,
                        "The corrupt store object quarantine could not be authenticated",
                    )
                },
                Fail::Io,
            ));
        }
        repair_sibling(&objects_root, &stage_name, true)?;
        repair_sibling(&objects_root, &backup_name, true)?;
        repair_sibling(&objects_root, sha, false)?;
        if !path_tree_matches_snapshot(&backup_root, &previous)? {
            return Err(store_fail(
                StoreErrorCode::StoreRollbackUnsafe,
                "The quarantined corrupt store object changed before replacement publication",
            ));
        }
        repair_sibling(&objects_root, sha, false)?;
        verify_object_at(ops, &stage_root, sha, expected.tuple())?;
        let replacement_owned = replacement.as_mut().expect("replacement captured");
        if !path_tree_matches_snapshot(&stage_root, replacement_owned)? {
            return Err(store_fail(
                StoreErrorCode::StoreRollbackUnsafe,
                "The verified repair stage changed before publication",
            ));
        }
        repair_sibling(&objects_root, &stage_name, true)?;
        repair_sibling(&objects_root, &backup_name, true)?;
        repair_sibling(&objects_root, sha, false)?;
        let publication_failure = committed.rename(&stage_root, &final_root).err();
        let published = (|| -> Outcome<()> {
            verify_object_at(ops, &final_root, sha, expected.tuple())?;
            if !path_tree_matches_snapshot(&final_root, replacement_owned)? {
                return plain("published replacement identity");
            }
            Ok(())
        })();
        if let Err(error) = published {
            if let Some(current) = lstat_or_null(&final_root)?
                && (!same_identity(&replacement_owned.root, &current)
                    || !remove_owned_tree(committed, &final_root, replacement_owned, true))
            {
                return Err(store_fail_caused(
                    StoreErrorCode::StoreRollbackUnsafe,
                    "The failed repaired object could not be removed safely",
                    &error,
                ));
            }
            restore_object_backup(committed, &names, &previous)?;
            previous_backed_up = false;
            return Err(publication_failure.map_or(error, Fail::Io));
        }
        repair_sibling(&objects_root, sha, true)?;
        repair_sibling(&objects_root, &stage_name, false)?;
        recheck_directory_root(store_root, &store_snapshot)?;
        recheck_directory_root(&objects_root, &objects_snapshot)?;
        let cleanup = match repair_sibling(&objects_root, &backup_name, true) {
            Ok(()) => {
                let mut quarantined = previous.clone();
                if remove_owned_tree(committed, &backup_root, &mut quarantined, true) {
                    "clean"
                } else {
                    "cleanup-residue-retained"
                }
            }
            Err(_) => "cleanup-residue-retained",
        };
        verify_object_at(ops, &final_root, sha, expected.tuple())?;
        repair_sibling(&objects_root, sha, true)?;
        recheck_directory_root(store_root, &store_snapshot)?;
        recheck_directory_root(&objects_root, &objects_snapshot)?;
        Ok(RepairPackageResult {
            status: "repaired",
            cleanup,
            archive_sha256: sha.to_owned(),
            canonical_iri: expected.canonical_iri.clone(),
            version: expected.version.clone(),
            file_count: marker.files.len(),
        })
    })();
    let error = match attempt {
        Ok(result) => return Ok(result),
        Err(error) => error,
    };
    if previous_backed_up {
        if let Some(current) = lstat_or_null(&final_root).ok().flatten() {
            let removable = replacement.as_mut().is_some_and(|owned| {
                same_identity(&owned.root, &current)
                    && remove_owned_tree(committed, &final_root, owned, true)
            });
            if !removable {
                return Err(store_fail_caused(
                    StoreErrorCode::StoreRollbackUnsafe,
                    "Repair failed with an unrecognized object at the canonical digest",
                    &error,
                ));
            }
        }
        restore_object_backup(committed, &names, &previous)?;
    }
    let stage_now = lstat_or_null(&stage_root).ok().flatten();
    let cleanup_owned = replacement.as_mut().unwrap_or(&mut construction);
    if stage_now.is_some_and(|meta| same_identity(&cleanup_owned.root, &meta)) {
        if let Err(name_error) = repair_sibling(&objects_root, &stage_name, true) {
            return Err(store_fail_caused(
                StoreErrorCode::StoreRollbackUnsafe,
                "Repair failed after the stage lost its canonical transaction name",
                &name_error,
            ));
        }
        if !remove_owned_tree(committed, &stage_root, cleanup_owned, false) {
            return Err(store_fail_caused(
                StoreErrorCode::StoreRollbackUnsafe,
                "Repair failed and left inert stage residue whose ownership could not be proven",
                &error,
            ));
        }
    }
    Err(error)
}
