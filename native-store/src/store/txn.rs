//! The shared transaction helpers of store/operation.ts: owned trees (`captureOwnedPath`, `removeOwnedTree`, the
//! `pathTreeMatches*` checks), `reserveTransactionDirectory`, `assertStoreAdministrationIdle`,
//! `hasObjectTransactionResidue` and `inspectObject`, plus the read-mostly `inspectPackage` and
//! `verifyLockAvailability` built on them. Both of the latter reclaim stale object stages, as the TypeScript does.

use std::collections::{HashMap, HashSet};

use super::error::{StoreError, StoreErrorCode};
use super::fsops::*;
use super::marker::StoreObjectMarker;
use super::object::{VerifiedObject, assert_absolute_root, verify_object_at};
use super::prune::{reclaim_stale_object_stages, scan_admin};
use crate::commit::Committed;
use crate::contracts::lock::{LockfileV1, decode_lockfile_value};
use crate::js::{compare_utf16, is_sha256_hex};

/// `TOKEN`: `^[0-9A-Za-z_-]{16,128}$`.
pub fn is_token(value: &str) -> bool {
    (16..=128).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// `objectPath`.
pub fn object_path(store_root: &str, digest: &str) -> String {
    join(&join(store_root, "objects"), digest)
}

// ---------------------------------------------------------------------------------------------------------------
// Owned trees

/// `OwnedTree`: the root identity and the identity of every logical path the transaction created.
#[derive(Debug, Clone)]
pub struct OwnedTree {
    pub root: Identity,
    pub entries: HashMap<String, Identity>,
}

impl OwnedTree {
    pub fn new(root: Identity) -> Self {
        Self {
            root,
            entries: HashMap::new(),
        }
    }

    /// `ownedFromObject` / `ownedFromInstall`.
    pub fn from_closure(root: Identity, closure: &Closure) -> Self {
        Self {
            root,
            entries: closure
                .iter()
                .map(|(path, entry)| (path.clone(), entry.identity))
                .collect(),
        }
    }
}

/// `captureOwnedPath`.
pub fn capture_owned_path(tree: &mut OwnedTree, root: &str, logical: &str) -> Outcome<()> {
    let meta = lstat(&safe_join(root, logical)?)?;
    if meta.file_type().is_symlink() {
        return plain("owned path became a link");
    }
    tree.entries.insert(logical.to_owned(), identity(&meta)?);
    Ok(())
}

/// `chmodOwnedPath`: [`chmod_owned`] of a logical path of the tree, against the identity captured for it.
pub fn chmod_owned_path(
    committed: &Committed,
    tree: &OwnedTree,
    root: &str,
    logical: &str,
    mode: u32,
) -> Outcome<()> {
    let Some(expected) = tree.entries.get(logical) else {
        return plain("an owned path has no captured identity");
    };
    chmod_owned(committed, &safe_join(root, logical)?, mode, expected)
}

/// `captureOwnedSubtree`.
pub fn capture_owned_subtree(tree: &mut OwnedTree, root: &str, logical_root: &str) -> Outcome<()> {
    capture_owned_path(tree, root, logical_root)?;
    let subtree = collect_closure(&safe_join(root, logical_root)?, default_closure_maximum())?;
    for (path, entry) in subtree.iter() {
        tree.entries
            .insert(format!("{logical_root}/{path}"), entry.identity);
    }
    Ok(())
}

fn depth(path: &str) -> usize {
    path.split('/').count()
}

/// `removeOwnedTree`: whether the whole owned tree was removed. Like the TypeScript it reports every failure as
/// `false`, and forgets each entry it deletes.
pub fn remove_owned_tree(
    committed: &Committed,
    root: &str,
    owned: &mut OwnedTree,
    require_mutation_snapshot: bool,
) -> bool {
    remove_owned_tree_inner(committed, root, owned, require_mutation_snapshot).unwrap_or(false)
}

fn remove_owned_tree_inner(
    committed: &Committed,
    root: &str,
    owned: &mut OwnedTree,
    require_snapshot: bool,
) -> Outcome<bool> {
    if !same_identity(&owned.root, &lstat(root)?) {
        return Ok(false);
    }
    let actual = collect_closure(
        root,
        (owned.entries.len() + 1).min(limits::MAX_INSTALL_ENTRIES),
    )?;
    for (path, entry) in actual.iter() {
        let Some(expected) = owned.entries.get(path) else {
            return Ok(false);
        };
        let matches = if require_snapshot {
            same_snapshot(expected, &entry.identity)
        } else {
            expected.kind == entry.identity.kind
                && expected.dev == entry.identity.dev
                && expected.ino == entry.identity.ino
        };
        if !matches {
            return Ok(false);
        }
    }
    let mut directories: Vec<(&String, &ClosureEntry)> = actual
        .iter()
        .filter(|(_, entry)| entry.identity.kind == Kind::Directory)
        .collect();
    directories.sort_by(|(left, _), (right, _)| {
        depth(left)
            .cmp(&depth(right))
            .then_with(|| compare_utf16(left, right))
    });
    if !same_identity(&owned.root, &lstat(root)?) {
        return Ok(false);
    }
    chmod_owned(committed, root, 0o700, &owned.root)?;
    for (_, entry) in &directories {
        if !same_identity(&entry.identity, &lstat(&entry.path)?) {
            return Ok(false);
        }
        chmod_owned(committed, &entry.path, 0o700, &entry.identity)?;
    }
    let mut ordered: Vec<(&String, &ClosureEntry)> = actual.iter().collect();
    ordered.sort_by(|(left_path, left), (right_path, right)| {
        if left.identity.kind != right.identity.kind {
            return if left.identity.kind == Kind::File {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Greater
            };
        }
        depth(right_path)
            .cmp(&depth(left_path))
            .then_with(|| compare_utf16(right_path, left_path))
    });
    for (path, entry) in ordered {
        if !same_identity(&entry.identity, &lstat(&entry.path)?) {
            return Ok(false);
        }
        if entry.identity.kind == Kind::File {
            committed.remove_file(&entry.path)?;
        } else {
            committed.remove_dir(&entry.path)?;
        }
        owned.entries.remove(path);
    }
    if !same_identity(&owned.root, &lstat(root)?) || !read_directory(root)?.is_empty() {
        return Ok(false);
    }
    committed.remove_dir(root)?;
    Ok(true)
}

/// `pathTreeMatchesSnapshot`: the same root (with its mode) and the same snapshot of every entry.
pub fn path_tree_matches_snapshot(root: &str, expected: &OwnedTree) -> Outcome<bool> {
    let root_meta = lstat(root)?;
    if !same_identity(&expected.root, &root_meta)
        || expected.root.mode != root_meta_mode(&root_meta)
    {
        return Ok(false);
    }
    let closure = collect_closure(root, expected.entries.len() + 1)?;
    Ok(closure.len() == expected.entries.len()
        && closure.iter().all(|(path, entry)| {
            expected
                .entries
                .get(path)
                .is_some_and(|captured| same_snapshot(captured, &entry.identity))
        }))
}

fn root_meta_mode(meta: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::MetadataExt;
    meta.mode()
}

/// `pathTreeMatchesOwned`: the same root and the same kind, device and inode at every owned path.
pub fn path_tree_matches_owned(root: &str, owned: &OwnedTree) -> Outcome<bool> {
    if !same_identity(&owned.root, &lstat(root)?) {
        return Ok(false);
    }
    let closure = collect_closure(root, owned.entries.len())?;
    Ok(closure.len() == owned.entries.len()
        && closure.iter().all(|(path, entry)| {
            owned.entries.get(path).is_some_and(|expected| {
                expected.dev == entry.identity.dev
                    && expected.ino == entry.identity.ino
                    && expected.kind == entry.identity.kind
            })
        }))
}

/// `captureBoundedOwnedTree`.
pub fn capture_bounded_owned_tree(root: &str) -> Outcome<OwnedTree> {
    let meta = lstat(root)?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(store_fail(
            StoreErrorCode::StoreRepairRequired,
            "The corrupt store object is not one bounded regular directory",
        ));
    }
    let closure = collect_closure(root, default_closure_maximum())?;
    Ok(OwnedTree::from_closure(identity(&meta)?, &closure))
}

/// `reserveTransactionDirectory`.
pub fn reserve_transaction_directory(
    committed: &Committed,
    path: &str,
    code: StoreErrorCode,
    message: &str,
) -> Outcome<Identity> {
    if let Err(error) = committed.create_dir(path, 0o700) {
        let error = Fail::Io(error);
        return match lstat_or_null(path) {
            Err(_) | Ok(Some(_)) => Err(store_fail_caused(code, message, &error)),
            Ok(None) => Err(error),
        };
    }
    let reserved = (|| -> Outcome<Identity> {
        let meta = lstat(path)?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return plain("reservation type");
        }
        identity(&meta)
    })();
    reserved.map_err(|error| store_fail_caused(code, message, &error))
}

/// `assertStoreAdministrationIdle`.
pub fn assert_store_administration_idle(store_root: &str) -> Outcome<()> {
    let (active, stages) = scan_admin(store_root)?;
    if active.is_some() || !stages.is_empty() {
        return Err(store_fail(
            StoreErrorCode::StoreObjectBusy,
            "A store administration transaction is active",
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// Object inspection

/// Whether an object inspection may reclaim the stale stages it finds (the TypeScript always does), or only reads.
#[derive(Debug, Clone, Copy)]
pub enum Reclaim<'a> {
    /// `hasObjectTransactionResidue`: a stage older than ten minutes is deleted first, which takes the commit token.
    Stale(&'a Committed),
    /// Nothing is written: every stage or backup, stale or not, counts as residue (busy, where the object is missing).
    Never,
}

/// `hasObjectTransactionResidue`: reclaims the digest's stale stages (with [`Reclaim::Stale`]), then reports any stage
/// or backup left.
pub fn has_object_transaction_residue(
    objects_root: &str,
    archive_sha256: &str,
    now_ms: i128,
    reclaim: Reclaim<'_>,
) -> Outcome<bool> {
    if let Reclaim::Stale(committed) = reclaim {
        reclaim_stale_object_stages(committed, objects_root, Some(archive_sha256), now_ms)?;
    }
    let exact_stage = format!(".{archive_sha256}.stage-");
    let exact_backup = format!(".{archive_sha256}.backup-");
    let folded_stage = portable_name_key(&exact_stage);
    let folded_backup = portable_name_key(&exact_backup);
    let mut busy = false;
    for name in read_directory(objects_root)? {
        let folded = portable_name_key(&name);
        let stage = folded.starts_with(&folded_stage);
        let backup = folded.starts_with(&folded_backup);
        if !stage && !backup {
            continue;
        }
        let exact = if stage { &exact_stage } else { &exact_backup };
        let token = name.get(exact.len()..).unwrap_or("");
        if !name.starts_with(exact.as_str()) || !is_token(token) {
            return Err(store_fail(
                StoreErrorCode::StoreRepairRequired,
                "A noncanonical store transaction name requires explicit repair",
            ));
        }
        let meta = lstat_or_null(&join(objects_root, &name))?;
        if !meta.is_some_and(|meta| meta.is_dir() && !meta.file_type().is_symlink()) {
            return Err(store_fail(
                StoreErrorCode::StoreRepairRequired,
                "A store transaction residue is not one regular directory",
            ));
        }
        busy = true;
    }
    Ok(busy)
}

/// `PackageInspection`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageInspection {
    /// `missing`, `busy`, `available` or `repair-required`.
    pub status: &'static str,
    pub archive_sha256: String,
    pub canonical_iri: Option<String>,
    pub version: Option<String>,
    pub file_count: Option<usize>,
}

impl PackageInspection {
    fn bare(status: &'static str, archive_sha256: &str) -> Self {
        Self {
            status,
            archive_sha256: archive_sha256.to_owned(),
            canonical_iri: None,
            version: None,
            file_count: None,
        }
    }
}

/// `inspectObject`: the inspection and, when available, the verified object.
pub fn inspect_object(
    ops: &Ops,
    store_root: &str,
    archive_sha256: &str,
    now_ms: i128,
    reclaim: Reclaim<'_>,
) -> Outcome<(PackageInspection, Option<VerifiedObject>)> {
    if !is_sha256_hex(archive_sha256) {
        return Err(store_fail(
            StoreErrorCode::StoreInvalidInput,
            "A locked archive digest must be lowercase SHA-256",
        ));
    }
    if lstat_or_null(store_root)?.is_none() {
        return Ok((PackageInspection::bare("missing", archive_sha256), None));
    }
    let store_snapshot = snapshot_directory_root(
        ops,
        store_root,
        StoreErrorCode::StoreRootUnavailable,
        Some(0o700),
    )?;
    let objects = join(store_root, "objects");
    let objects_meta = lstat_or_null(&objects)?;
    assert_no_portable_sibling(
        store_root,
        "objects",
        objects_meta.is_some(),
        StoreErrorCode::StoreRootUnavailable,
    )?;
    if objects_meta.is_none() {
        recheck_directory_root(store_root, &store_snapshot)?;
        return Ok((PackageInspection::bare("missing", archive_sha256), None));
    }
    let objects_snapshot = snapshot_directory_root(
        ops,
        &objects,
        StoreErrorCode::StoreRootUnavailable,
        Some(0o700),
    )?;
    let busy = has_object_transaction_residue(&objects, archive_sha256, now_ms, reclaim)?;
    let finish = |exact_object_exists: bool| -> Outcome<()> {
        assert_no_portable_sibling(
            &objects,
            archive_sha256,
            exact_object_exists,
            StoreErrorCode::StoreRepairRequired,
        )?;
        recheck_directory_root(store_root, &store_snapshot)?;
        recheck_directory_root(&objects, &objects_snapshot)
    };
    let root = object_path(store_root, archive_sha256);
    let existing = lstat_or_null(&root)?;
    assert_no_portable_sibling(
        &objects,
        archive_sha256,
        existing.is_some(),
        StoreErrorCode::StoreRepairRequired,
    )?;
    if existing.is_none() {
        finish(false)?;
        let status = if busy { "busy" } else { "missing" };
        return Ok((PackageInspection::bare(status, archive_sha256), None));
    }
    match verify_object_at(ops, &root, archive_sha256, None) {
        Ok(verified) => {
            finish(true)?;
            let inspection = PackageInspection {
                status: "available",
                archive_sha256: archive_sha256.to_owned(),
                canonical_iri: Some(verified.marker.canonical_iri.clone()),
                version: Some(verified.marker.version.clone()),
                file_count: Some(verified.marker.files.len()),
            };
            Ok((inspection, Some(verified)))
        }
        Err(_) => {
            finish(true)?;
            Ok((
                PackageInspection::bare("repair-required", archive_sha256),
                None,
            ))
        }
    }
}

/// `inspectPackage`. `now_ms` is the clock the stale-stage reclamation reads; reclaiming deletes, so it takes the
/// commit token.
pub fn inspect_package(
    committed: &Committed,
    ops: &Ops,
    store_root: &str,
    archive_sha256: &str,
    now_ms: i128,
) -> Result<PackageInspection, StoreError> {
    let store_root = assert_absolute_root(store_root, "The store root")?;
    (|| -> Outcome<PackageInspection> {
        let snapshot = match lstat_or_null(&store_root)? {
            None => None,
            Some(_) => Some(snapshot_directory_root(
                ops,
                &store_root,
                StoreErrorCode::StoreRootUnavailable,
                Some(0o700),
            )?),
        };
        let (inspection, _) = inspect_object(
            ops,
            &store_root,
            archive_sha256,
            now_ms,
            Reclaim::Stale(committed),
        )?;
        if let Some(snapshot) = &snapshot {
            recheck_directory_root(&store_root, snapshot)?;
        }
        Ok(inspection)
    })()
    .map_err(Fail::into_store_error)
}

/// `LockAvailability`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockAvailability {
    /// `available` or `unavailable`.
    pub status: &'static str,
    pub packages: usize,
    pub missing: Vec<String>,
    pub corrupt: Vec<String>,
    pub busy: Vec<String>,
}

/// `availabilityPromise`: the availability and the verified marker of every available object. `lock` is decoded
/// already.
pub(crate) fn availability(
    ops: &Ops,
    store_root: &str,
    lock: &LockfileV1,
    now_ms: i128,
    reclaim: Reclaim<'_>,
) -> Outcome<(LockAvailability, HashMap<String, StoreObjectMarker>)> {
    let root_meta = lstat_or_null(store_root)?;
    let store_snapshot = match root_meta {
        None => None,
        Some(_) => Some(snapshot_directory_root(
            ops,
            store_root,
            StoreErrorCode::StoreRootUnavailable,
            Some(0o700),
        )?),
    };
    let objects_root = join(store_root, "objects");
    let objects_meta = match root_meta {
        None => None,
        Some(_) => lstat_or_null(&objects_root)?,
    };
    let objects_snapshot = match objects_meta {
        None => None,
        Some(_) => Some(snapshot_directory_root(
            ops,
            &objects_root,
            StoreErrorCode::StoreRootUnavailable,
            Some(0o700),
        )?),
    };
    let mut missing = Vec::new();
    let mut corrupt = Vec::new();
    let mut busy = Vec::new();
    let mut objects = HashMap::new();
    let mut seen = HashSet::new();
    let mut digests: Vec<String> = lock
        .packages
        .iter()
        .filter(|node| seen.insert(node.archive_sha256.clone()))
        .map(|node| node.archive_sha256.clone())
        .collect();
    digests.sort_by(|left, right| compare_utf16(left, right));
    for digest in &digests {
        let (inspection, object) = inspect_object(ops, store_root, digest, now_ms, reclaim)?;
        match inspection.status {
            "missing" => missing.push(digest.clone()),
            "busy" => busy.push(digest.clone()),
            "repair-required" => corrupt.push(digest.clone()),
            _ => {
                let Some(object) = object else {
                    continue;
                };
                let verified = lock
                    .packages
                    .iter()
                    .filter(|node| &node.archive_sha256 == digest)
                    .try_for_each(|node| {
                        verify_object_at(
                            ops,
                            &object.root,
                            digest,
                            Some((
                                &node.canonical_iri,
                                &node.version,
                                &node.dependencies,
                                &lock.toolchain,
                            )),
                        )
                        .map(|_| ())
                    });
                match verified {
                    Ok(()) => {
                        objects.insert(digest.clone(), object.marker);
                    }
                    Err(_) => corrupt.push(digest.clone()),
                }
            }
        }
    }
    if let Some(snapshot) = &store_snapshot {
        recheck_directory_root(store_root, snapshot)?;
    }
    if let Some(snapshot) = &objects_snapshot {
        recheck_directory_root(&objects_root, snapshot)?;
    }
    let available = missing.is_empty() && corrupt.is_empty() && busy.is_empty();
    Ok((
        LockAvailability {
            status: if available {
                "available"
            } else {
                "unavailable"
            },
            packages: digests.len(),
            missing,
            corrupt,
            busy,
        },
        objects,
    ))
}

/// `decodeLockfileValue` as the store reports its failure.
pub(crate) fn decode_lock(lock: &LockfileV1) -> Outcome<LockfileV1> {
    decode_lockfile_value(lock.clone()).map_err(|_| Fail::Plain("lock decode"))
}

/// `verifyLockAvailability`. `now_ms` is the clock the stale-stage reclamation reads; reclaiming deletes, so it takes
/// the commit token.
pub fn verify_lock_availability(
    committed: &Committed,
    ops: &Ops,
    store_root: &str,
    lock: &LockfileV1,
    now_ms: i128,
) -> Result<LockAvailability, StoreError> {
    lock_availability(ops, store_root, lock, now_ms, Reclaim::Stale(committed))
}

/// `verifyLockAvailability` without writing anything: a stale stage is not reclaimed. A residue counts only where its
/// object is missing, and the lock is unavailable then either way, so the answer is [`verify_lock_availability`]'s.
pub fn inspect_lock_availability(
    ops: &Ops,
    store_root: &str,
    lock: &LockfileV1,
) -> Result<LockAvailability, StoreError> {
    lock_availability(ops, store_root, lock, 0, Reclaim::Never)
}

fn lock_availability(
    ops: &Ops,
    store_root: &str,
    lock: &LockfileV1,
    now_ms: i128,
    reclaim: Reclaim<'_>,
) -> Result<LockAvailability, StoreError> {
    let lock = decode_lock(lock).map_err(Fail::into_store_error)?;
    let store_root = assert_absolute_root(store_root, "The store root")?;
    availability(ops, &store_root, &lock, now_ms, reclaim)
        .map(|(availability, _)| availability)
        .map_err(Fail::into_store_error)
}
