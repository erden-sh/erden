//! `materialize` (store/operation.ts `materializePromise`): authenticate the locked closure in the store, recover an
//! interrupted materialization, build the project's `.erden/` install in an owned stage by cloning, hardlinking or
//! copying each object file, and swap it in with an authenticated backup of the previous install.
//!
//! Divergences: there is no `AbortSignal`. The import primitives mirror Node's `copyFile` (libuv): a clone is
//! `ioctl(FICLONE)` on Linux and unsupported elsewhere (Node uses `clonefile` on macOS), so clone counts can differ on
//! macOS; on Linux they agree, and on a filesystem without reflinks (ext4) both fall through to hardlinks.

use crate::commit::Committed;
use crate::store::error::Descriptor;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};

use erden_package_format::contract::GENERATED_MANIFEST_PATH;

use super::error::{StoreError, StoreErrorCode};
use super::fsops::*;
use super::install::{
    INSTALL_MARKER, LAYERS_DIRECTORY, VerifiedInstall, inspect_install_detailed, verify_install_at,
};
use super::marker::{StoreObjectMarker, build_install_marker, encode_install_marker};
use super::object::{
    PACKAGE_DIRECTORY, assert_absolute_root, implied_directories, verify_object_at,
    verify_package_tree,
};
use super::prune::Effects;
use super::txn::*;
use crate::contracts::lock::LockfileV1;
use crate::js::compare_utf16;
use crate::node_path::posix;

/// `INSTALL_DIRECTORY_MODE`.
pub const INSTALL_DIRECTORY_MODE: u32 = 0o755;

/// `LOCAL_PACKAGE_STORE_LIMITS.maxInstallEntries`.
const MAX_INSTALL_ENTRIES: usize = limits::MAX_INSTALL_ENTRIES;

/// How each installed file was imported.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Strategies {
    pub clone: usize,
    pub hardlink: usize,
    pub copy: usize,
}

/// `MaterializeLockInput`, already typed.
#[derive(Debug, Clone)]
pub struct MaterializeLockInput {
    pub store_root: String,
    pub project_root: String,
    pub lock: LockfileV1,
}

/// `MaterializeLockResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializeLockResult {
    /// `materialized` or `hit`.
    pub status: &'static str,
    /// `clean` or `cleanup-residue-retained`.
    pub cleanup: &'static str,
    pub manifest_dependency_sha256: String,
    pub packages: usize,
    pub strategies: Strategies,
}

// ---------------------------------------------------------------------------------------------------------------
// Import primitives (`makeNodeStoreFileSystemPort().importFile`)

#[derive(Clone, Copy, PartialEq, Eq)]
enum Strategy {
    Clone,
    Hardlink,
    Copy,
}

fn errno_in(error: &io::Error, codes: &[i32]) -> bool {
    error
        .raw_os_error()
        .is_some_and(|code| codes.contains(&code))
}

fn clone_unsupported(error: &io::Error) -> bool {
    errno_in(
        error,
        &[
            libc::ENOSYS,
            libc::ENOTSUP,
            libc::EOPNOTSUPP,
            libc::EINVAL,
            libc::ENOTTY,
            libc::EXDEV,
            libc::EPERM,
        ],
    )
}

fn hardlink_unsupported(error: &io::Error) -> bool {
    errno_in(
        error,
        &[
            libc::ENOSYS,
            libc::ENOTSUP,
            libc::EOPNOTSUPP,
            libc::EXDEV,
            libc::EPERM,
            libc::EACCES,
        ],
    )
}

/// libuv's `uv_fs_copyfile` with `COPYFILE_EXCL` (and `COPYFILE_FICLONE_FORCE` when `clone`): the destination is
/// created exclusively with the source's mode and unlinked again when the copy fails. Node.js reports any failure in
/// it as `copyfile` with both paths, which `causesBelow` blanks, so its descriptor operations are not tagged.
#[allow(clippy::disallowed_methods)]
fn copy_file(
    committed: &Committed,
    source: &str,
    destination: &str,
    clone: bool,
) -> io::Result<()> {
    let input = File::open(source)?;
    let mode = input.metadata()?.mode() & 0o7777;
    let mut output = committed.create_new(destination, mode)?;
    let copied = (|| -> io::Result<()> {
        output.set_permissions(fs::Permissions::from_mode(mode))?;
        if clone {
            clone_into(&input, &output)
        } else {
            io::copy(&mut &input, &mut output).map(|_| ())
        }
    })();
    if let Err(error) = copied {
        drop(output);
        let _ = committed.remove_file(destination);
        return Err(error);
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn clone_into(input: &File, output: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: both descriptors are open for the duration of the call; FICLONE takes the source descriptor by value.
    let result = unsafe { libc::ioctl(output.as_raw_fd(), libc::FICLONE, input.as_raw_fd()) };
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn clone_into(_input: &File, _output: &File) -> io::Result<()> {
    Err(io::Error::from_raw_os_error(libc::ENOTSUP))
}

fn assert_destination_absent(destination: &str) -> Outcome<()> {
    match fs::symlink_metadata(destination) {
        Ok(_) => Err(store_fail(
            StoreErrorCode::InstallRollbackUnsafe,
            "An import primitive left an unauthenticated destination",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Fail::Io(error)),
    }
}

/// `importFile`: clone, else hardlink, else copy.
fn import_file(committed: &Committed, source: &str, destination: &str) -> Outcome<Strategy> {
    match copy_file(committed, source, destination, true) {
        Ok(()) => return Ok(Strategy::Clone),
        Err(error) if !clone_unsupported(&error) => return Err(Fail::Io(error)),
        Err(_) => assert_destination_absent(destination)?,
    }
    match committed.hard_link(source, destination) {
        Ok(()) => return Ok(Strategy::Hardlink),
        Err(error) if !hardlink_unsupported(&error) => return Err(Fail::Io(error)),
        Err(_) => assert_destination_absent(destination)?,
    }
    copy_file(committed, source, destination, false)?;
    Ok(Strategy::Copy)
}

// ---------------------------------------------------------------------------------------------------------------
// Owned installs

/// `installMatchesOwned`.
fn install_matches_owned(verified: &VerifiedInstall, owned: &OwnedTree) -> bool {
    verified.root.dev == owned.root.dev
        && verified.root.ino == owned.root.ino
        && verified.closure.len() == owned.entries.len()
        && verified.closure.iter().all(|(path, entry)| {
            owned.entries.get(path).is_some_and(|expected| {
                expected.dev == entry.identity.dev
                    && expected.ino == entry.identity.ino
                    && expected.kind == entry.identity.kind
                    && expected.mode == entry.identity.mode
            })
        })
}

fn owned_from_install(verified: &VerifiedInstall) -> OwnedTree {
    OwnedTree::from_closure(verified.root, &verified.closure)
}

/// `restoreAuthenticatedBackup`.
fn restore_authenticated_backup(
    committed: &Committed,
    ops: &Ops,
    backup_root: &str,
    install_root: &str,
    previous: &OwnedTree,
) -> Outcome<()> {
    // A failed rename is still a restore when the authenticated install is already in place; the rename's error is
    // then the cause of a failed restore, as in the TypeScript.
    let rename_error = committed
        .rename(backup_root, install_root)
        .err()
        .map(Fail::Io);
    let restored = (|| -> Outcome<()> {
        let restored = verify_install_at(ops, install_root, None)?;
        if !install_matches_owned(&restored, previous) {
            return plain("restored identity");
        }
        assert_no_portable_sibling(
            &posix::dirname(install_root),
            ".erden",
            true,
            StoreErrorCode::InstallRepairRequired,
        )
    })();
    restored.map_err(|error| {
        store_fail_caused(
            StoreErrorCode::InstallRollbackUnsafe,
            "The authenticated previous install could not be restored",
            rename_error.as_ref().unwrap_or(&error),
        )
    })
}

fn install_repair(message: &str) -> Fail {
    store_fail(StoreErrorCode::InstallRepairRequired, message)
}

/// `^\.erden\.(stage|backup)-TOKEN$`: the kind and token.
fn transaction_name(name: &str) -> Option<(&'static str, &str)> {
    for kind in ["stage", "backup"] {
        if let Some(token) = name.strip_prefix(&format!(".erden.{kind}-"))
            && is_token(token)
        {
            return Some((kind, token));
        }
    }
    None
}

/// `recoverInterruptedMaterialization`.
fn recover_interrupted_materialization(
    committed: &Committed,
    ops: &Ops,
    project_root: &str,
    project_snapshot: &RootSnapshot,
    lock: &LockfileV1,
) -> Outcome<&'static str> {
    let mut stages = Vec::new();
    let mut backups = Vec::new();
    for name in read_directory(project_root)? {
        let folded = name.to_lowercase();
        if !folded.starts_with(".erden.stage-") && !folded.starts_with(".erden.backup-") {
            continue;
        }
        let Some((kind, token)) = transaction_name(&name).filter(|(kind, token)| {
            portable_name_key(&name) == portable_name_key(&format!(".erden.{kind}-{token}"))
        }) else {
            return Err(install_repair(
                "A noncanonical materialization transaction name requires explicit repair",
            ));
        };
        let record = (name.clone(), token.to_owned());
        if kind == "stage" {
            stages.push(record);
        } else {
            backups.push(record);
        }
    }
    if stages.len() > 1 || backups.len() > 1 {
        return Err(install_repair(
            "Multiple interrupted materialization transactions require explicit repair",
        ));
    }
    if let (Some(stage), Some(backup)) = (stages.first(), backups.first())
        && stage.1 != backup.1
    {
        return Err(install_repair(
            "Interrupted materialization stage and backup tokens do not match",
        ));
    }
    let install_root = join(project_root, ".erden");
    let install_meta = lstat_or_null(&install_root)?;
    assert_no_portable_sibling(
        project_root,
        ".erden",
        install_meta.is_some(),
        StoreErrorCode::InstallRepairRequired,
    )?;
    let stage_root = stages.first().map(|(name, _)| join(project_root, name));
    let backup_root = backups.first().map(|(name, _)| join(project_root, name));
    if install_meta.is_some() {
        verify_install_at(ops, &install_root, None)?;
        if stage_root.is_some() {
            return Err(install_repair(
                "A current install and interrupted stage coexist and require explicit repair",
            ));
        }
        let Some(backup_root) = backup_root else {
            recheck_directory_root(project_root, project_snapshot)?;
            return Ok("clean");
        };
        let backup = verify_install_at(ops, &backup_root, None)?;
        recheck_directory_root(project_root, project_snapshot)?;
        let cleanup = cleanup_of(remove_owned_tree(
            committed,
            &backup_root,
            &mut owned_from_install(&backup),
            false,
        ));
        recheck_directory_root(project_root, project_snapshot)?;
        return Ok(cleanup);
    }
    let backup = match &backup_root {
        Some(backup_root) => Some(verify_install_at(ops, backup_root, None)?),
        None => None,
    };
    let backup_pair = backup.as_ref().zip(backup_root.as_deref());
    if let Some(stage_root) = &stage_root {
        let recovered = (|| -> Outcome<&'static str> {
            let stage = verify_install_at(ops, stage_root, Some(lock))?;
            let stage_at_commit = verify_install_at(ops, stage_root, Some(lock))?;
            if !install_matches_owned(&stage_at_commit, &owned_from_install(&stage)) {
                return plain("recovery stage changed");
            }
            recheck_directory_root(project_root, project_snapshot)?;
            if let Err(error) = committed.rename(stage_root, &install_root)
                && verify_install_at(ops, &install_root, Some(lock)).is_err()
            {
                if let Some((backup, backup_root)) = backup_pair {
                    restore_authenticated_backup(
                        committed,
                        ops,
                        backup_root,
                        &install_root,
                        &owned_from_install(backup),
                    )?;
                }
                return Err(Fail::Io(error));
            }
            verify_install_at(ops, &install_root, Some(lock))?;
            assert_no_portable_sibling(
                project_root,
                ".erden",
                true,
                StoreErrorCode::InstallRepairRequired,
            )?;
            recheck_directory_root(project_root, project_snapshot)?;
            let Some((backup, backup_root)) = backup_pair else {
                return Ok("clean");
            };
            recheck_directory_root(project_root, project_snapshot)?;
            let cleanup = cleanup_of(remove_owned_tree(
                committed,
                backup_root,
                &mut owned_from_install(backup),
                false,
            ));
            recheck_directory_root(project_root, project_snapshot)?;
            Ok(cleanup)
        })();
        return match recovered {
            Ok(cleanup) => Ok(cleanup),
            Err(error) => {
                if let Some((backup, backup_root)) = backup_pair {
                    recheck_directory_root(project_root, project_snapshot)?;
                    restore_authenticated_backup(
                        committed,
                        ops,
                        backup_root,
                        &install_root,
                        &owned_from_install(backup),
                    )?;
                    return Err(store_fail_caused(
                        StoreErrorCode::InstallBusy,
                        "The previous install was restored but an interrupted stage requires explicit repair",
                        &error,
                    ));
                }
                Err(store_fail_caused(
                    StoreErrorCode::InstallBusy,
                    "An interrupted materialization stage could not be authenticated",
                    &error,
                ))
            }
        };
    }
    if let Some((backup, backup_root)) = backup_pair {
        recheck_directory_root(project_root, project_snapshot)?;
        restore_authenticated_backup(
            committed,
            ops,
            backup_root,
            &install_root,
            &owned_from_install(backup),
        )?;
        assert_no_portable_sibling(
            project_root,
            ".erden",
            true,
            StoreErrorCode::InstallRepairRequired,
        )?;
        recheck_directory_root(project_root, project_snapshot)?;
    }
    Ok("clean")
}

fn cleanup_of(removed: bool) -> &'static str {
    if removed {
        "clean"
    } else {
        "cleanup-residue-retained"
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The install stage

/// `relative(stageRoot, path)` of a path inside the stage.
fn relative_to(stage_root: &str, path: &str) -> String {
    path.strip_prefix(stage_root)
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(path)
        .to_owned()
}

fn sorted_utf16(mut values: Vec<String>) -> Vec<String> {
    values.sort_by(|left, right| compare_utf16(left, right));
    values
}

/// `importPackageTree`.
fn import_package_tree(
    committed: &Committed,
    ops: &Ops,
    source_root: &str,
    destination_root: &str,
    marker: &StoreObjectMarker,
    stage_root: &str,
    owned: &mut OwnedTree,
) -> Outcome<Strategies> {
    let mut counts = Strategies::default();
    committed.create_dir(destination_root, 0o700)?;
    capture_owned_path(
        owned,
        stage_root,
        &relative_to(stage_root, destination_root),
    )?;
    let directories: Vec<String> = implied_directories(&marker.files).into_iter().collect();
    for directory in sorted_utf16(directories.clone()) {
        let physical = safe_join(destination_root, &directory)?;
        committed.create_dir_all(&physical, 0o700)?;
        let logical = relative_to(stage_root, &physical);
        let parts: Vec<&str> = logical.split('/').collect();
        for index in 1..=parts.len() {
            let part = parts[..index].join("/");
            if !owned.entries.contains_key(&part) {
                capture_owned_path(owned, stage_root, &part)?;
            }
        }
    }
    let mut files: Vec<String> = marker.files.iter().map(|file| file.path.clone()).collect();
    files.push(GENERATED_MANIFEST_PATH.to_owned());
    for path in sorted_utf16(files) {
        let source = safe_join(source_root, &path)?;
        let destination = safe_join(destination_root, &path)?;
        let strategy = import_file(committed, &source, &destination)?;
        capture_owned_path(owned, stage_root, &relative_to(stage_root, &destination))?;
        match strategy {
            Strategy::Clone => counts.clone += 1,
            Strategy::Hardlink => counts.hardlink += 1,
            Strategy::Copy => counts.copy += 1,
        }
        if strategy != Strategy::Hardlink {
            let logical = marker
                .files
                .iter()
                .find(|file| file.path == path)
                .map_or(0o644, |file| file.logical_mode);
            chmod_owned_path(
                committed,
                owned,
                stage_root,
                &relative_to(stage_root, &destination),
                if logical == 0o755 { 0o555 } else { 0o444 },
            )?;
        }
    }
    let mut by_length = directories;
    // The TypeScript sorts by descending string length; ties keep set order, and chmod order among them is not
    // observable.
    by_length.sort_by_key(|directory| std::cmp::Reverse(directory.encode_utf16().count()));
    for directory in by_length {
        let physical = safe_join(destination_root, &directory)?;
        chmod_owned_path(
            committed,
            owned,
            stage_root,
            &relative_to(stage_root, &physical),
            INSTALL_DIRECTORY_MODE,
        )?;
    }
    chmod_owned_path(
        committed,
        owned,
        stage_root,
        &relative_to(stage_root, destination_root),
        INSTALL_DIRECTORY_MODE,
    )?;
    verify_package_tree(ops, source_root, marker, false)?;
    verify_package_tree(ops, destination_root, marker, true)?;
    verify_package_tree(ops, source_root, marker, false)?;
    Ok(counts)
}

// ---------------------------------------------------------------------------------------------------------------
// materialize

/// `materialize`. The effects supply the transaction token and the clock the stale-stage reclamation reads.
pub fn materialize(
    committed: &Committed,
    ops: &Ops,
    input: &MaterializeLockInput,
    effects: &mut Effects<'_>,
) -> Result<MaterializeLockResult, StoreError> {
    let lock = decode_lock(&input.lock).map_err(Fail::into_store_error)?;
    let project_root = assert_absolute_root(&input.project_root, "The project root")?;
    let store_root = assert_absolute_root(&input.store_root, "The store root")?;
    run(committed, ops, &project_root, &store_root, &lock, effects).map_err(Fail::into_store_error)
}

fn run(
    committed: &Committed,
    ops: &Ops,
    project_root: &str,
    store_root: &str,
    lock: &LockfileV1,
    effects: &mut Effects<'_>,
) -> Outcome<MaterializeLockResult> {
    let project_snapshot = snapshot_directory_root(
        ops,
        project_root,
        StoreErrorCode::InstallRepairRequired,
        None,
    )?;
    if lstat_or_null(store_root)?.is_some() {
        assert_store_administration_idle(store_root)?;
    }
    let (available, objects) = availability(
        ops,
        store_root,
        lock,
        effects.now_ms,
        Reclaim::Stale(committed),
    )?;
    if available.status != "available" {
        if !available.busy.is_empty() {
            return Err(store_fail(
                StoreErrorCode::StoreObjectBusy,
                "The locked package closure contains busy store objects",
            ));
        }
        if !available.corrupt.is_empty() {
            return Err(store_fail(
                StoreErrorCode::StoreRepairRequired,
                "The locked package closure contains corrupt store objects that require repair",
            ));
        }
        return Err(store_fail(
            StoreErrorCode::StoreObjectMissing,
            "The locked package closure contains missing store objects",
        ));
    }
    let store_snapshot = if lock.packages.is_empty() {
        None
    } else {
        Some(snapshot_directory_root(
            ops,
            store_root,
            StoreErrorCode::StoreRootUnavailable,
            Some(0o700),
        )?)
    };
    let mut install_entries: usize = 2;
    // In the TypeScript's map order: sorted digests.
    let mut digests: Vec<&String> = objects.keys().collect();
    digests.sort_by(|left, right| compare_utf16(left, right));
    for digest in digests {
        let object = &objects[digest];
        install_entries += 1 + object.files.len() + implied_directories(&object.files).len() + 1;
        if install_entries > MAX_INSTALL_ENTRIES {
            return Err(store_fail(
                StoreErrorCode::StoreInvalidInput,
                "The locked install closure exceeds the local materialization entry bound",
            ));
        }
    }
    let recovery_cleanup =
        recover_interrupted_materialization(committed, ops, project_root, &project_snapshot, lock)?;
    let (current, read_only_directories) =
        inspect_install_detailed(ops, project_root, lock).map_err(Fail::Store)?;
    // A current install that an earlier release left with read-only directories is rebuilt once, through the same
    // authenticated swap as a stale one, so that its owner can remove .erden without a chmod.
    let replacing =
        current.status == "stale" || (current.status == "available" && read_only_directories);
    if current.status == "available" && !replacing {
        recheck_directory_root(project_root, &project_snapshot)?;
        if let Some(snapshot) = &store_snapshot {
            recheck_directory_root(store_root, snapshot)?;
        }
        return Ok(MaterializeLockResult {
            status: "hit",
            cleanup: recovery_cleanup,
            manifest_dependency_sha256: lock.manifest_dependency_sha256.clone(),
            packages: lock.packages.len(),
            strategies: Strategies::default(),
        });
    }
    if current.status == "busy" {
        return Err(store_fail(
            StoreErrorCode::InstallBusy,
            "A project materialization transaction is already active",
        ));
    }
    if current.status == "repair-required" {
        return Err(install_repair(
            "The existing project install is corrupt and requires explicit repair",
        ));
    }
    let token = (effects.token)();
    if !is_token(&token) {
        return Err(store_fail(
            StoreErrorCode::StoreInvalidInput,
            "The materialization transaction token is invalid",
        ));
    }
    let stage_name = format!(".erden.stage-{token}");
    let backup_name = format!(".erden.backup-{token}");
    let install_root = join(project_root, ".erden");
    let backup_root = join(project_root, &backup_name);
    let unavailable = StoreErrorCode::StoreRootUnavailable;
    assert_no_portable_sibling(project_root, &stage_name, false, unavailable)?;
    assert_no_portable_sibling(project_root, &backup_name, false, unavailable)?;
    assert_no_portable_sibling(project_root, ".erden", replacing, unavailable)?;
    let previous = if replacing {
        Some(owned_from_install(&verify_install_at(
            ops,
            &install_root,
            None,
        )?))
    } else {
        None
    };
    let stage_root = join(project_root, &stage_name);
    let stage_identity = reserve_transaction_directory(
        committed,
        &stage_root,
        StoreErrorCode::InstallRollbackUnsafe,
        "The materialization transaction reservation could not be authenticated",
    )?;
    let mut owned = OwnedTree::new(stage_identity);
    let mut totals = Strategies::default();
    let mut previous_backed_up = false;
    let attempt = (|| -> Outcome<MaterializeLockResult> {
        committed.create_dir(join(&stage_root, LAYERS_DIRECTORY), 0o700)?;
        capture_owned_path(&mut owned, &stage_root, LAYERS_DIRECTORY)?;
        let marker = build_install_marker(lock, &objects)?;
        for layer in &marker.layers {
            let object_root = object_path(store_root, &layer.archive_sha256);
            let source = join(&object_root, PACKAGE_DIRECTORY);
            let destination = join(&join(&stage_root, LAYERS_DIRECTORY), &layer.directory);
            let Some(object) = objects.get(&layer.archive_sha256) else {
                return plain("object vanished");
            };
            verify_object_at(ops, &object_root, &layer.archive_sha256, None)?;
            let counts = import_package_tree(
                committed,
                ops,
                &source,
                &destination,
                object,
                &stage_root,
                &mut owned,
            )?;
            totals.clone += counts.clone;
            totals.hardlink += counts.hardlink;
            totals.copy += counts.copy;
            verify_object_at(ops, &object_root, &layer.archive_sha256, None)?;
        }
        chmod_owned_path(
            committed,
            &owned,
            &stage_root,
            LAYERS_DIRECTORY,
            INSTALL_DIRECTORY_MODE,
        )?;
        let marker_path = join(&stage_root, INSTALL_MARKER);
        let handle = committed.create_new(&marker_path, 0o600)?;
        owned
            .entries
            .insert(INSTALL_MARKER.to_owned(), identity(&handle.fstat()?)?);
        handle.write_every(committed, &encode_install_marker(&marker)?)?;
        handle.fsync()?;
        // Through the handle: a path-based chmod would follow a symlink swapped in for the marker.
        handle.fchmod(committed, 0o444)?;
        drop(handle);
        chmod_owned(committed, &stage_root, INSTALL_DIRECTORY_MODE, &owned.root)?;
        recheck_directory_root(project_root, &project_snapshot)?;
        if let Some(snapshot) = &store_snapshot {
            recheck_directory_root(store_root, snapshot)?;
        }
        assert_no_portable_sibling(project_root, ".erden", previous.is_some(), unavailable)?;
        if let Some(previous) = &previous {
            let previous_at_commit = verify_install_at(ops, &install_root, None)?;
            if !install_matches_owned(&previous_at_commit, previous) {
                return Err(store_fail(
                    StoreErrorCode::InstallRollbackUnsafe,
                    "The authenticated previous install changed before the swap",
                ));
            }
            if let Err(error) = committed.rename(&install_root, &backup_root) {
                let old_now = lstat_or_null(&install_root)?;
                let backup_now = lstat_or_null(&backup_root)?;
                if old_now.is_some()
                    || !backup_now.is_some_and(|meta| same_identity(&previous.root, &meta))
                {
                    return Err(Fail::Io(error));
                }
            }
            if let Err(error) = verify_install_at(ops, &backup_root, None) {
                if lstat_or_null(&install_root)?.is_some() {
                    return Err(store_fail_caused(
                        StoreErrorCode::InstallRollbackUnsafe,
                        "The previous install move could not be authenticated",
                        &error,
                    ));
                }
                restore_authenticated_backup(
                    committed,
                    ops,
                    &backup_root,
                    &install_root,
                    previous,
                )?;
                return Err(error);
            }
            previous_backed_up = true;
        }
        verify_install_at(ops, &stage_root, Some(lock))?;
        if !path_tree_matches_owned(&stage_root, &owned)? {
            return Err(store_fail(
                StoreErrorCode::InstallRollbackUnsafe,
                "The materialization stage ownership changed before publication",
            ));
        }
        let rename_error = committed.rename(&stage_root, &install_root).err();
        if let Err(error) = verify_install_at(ops, &install_root, Some(lock)) {
            if let Some(published) = lstat_or_null(&install_root)?
                && (!same_identity(&owned.root, &published)
                    || !remove_owned_tree(committed, &install_root, &mut owned, false))
            {
                return Err(store_fail_caused(
                    StoreErrorCode::InstallRollbackUnsafe,
                    "The failed new install could not be removed with authenticated ownership",
                    &error,
                ));
            }
            if let Some(previous) = &previous {
                let backup_now = lstat_or_null(&backup_root)?;
                if !backup_now.is_some_and(|meta| same_identity(&previous.root, &meta)) {
                    return Err(store_fail_caused(
                        StoreErrorCode::InstallRollbackUnsafe,
                        "The authenticated previous install backup changed during the failed swap",
                        &error,
                    ));
                }
                restore_authenticated_backup(
                    committed,
                    ops,
                    &backup_root,
                    &install_root,
                    previous,
                )?;
                previous_backed_up = false;
            }
            return Err(rename_error.map_or(error, Fail::Io));
        }
        assert_no_portable_sibling(
            project_root,
            ".erden",
            true,
            StoreErrorCode::InstallRepairRequired,
        )?;
        recheck_directory_root(project_root, &project_snapshot)?;
        if let Some(snapshot) = &store_snapshot {
            recheck_directory_root(store_root, snapshot)?;
        }
        let cleanup = match &previous {
            Some(previous) => cleanup_of(remove_owned_tree(
                committed,
                &backup_root,
                &mut previous.clone(),
                false,
            )),
            None => "clean",
        };
        Ok(MaterializeLockResult {
            status: "materialized",
            cleanup,
            manifest_dependency_sha256: lock.manifest_dependency_sha256.clone(),
            packages: lock.packages.len(),
            strategies: totals,
        })
    })();
    let error = match attempt {
        Ok(result) => return Ok(result),
        Err(error) => error,
    };
    if let Some(previous) = &previous
        && previous_backed_up
        && lstat_or_null(&install_root).ok().flatten().is_none()
    {
        restore_authenticated_backup(committed, ops, &backup_root, &install_root, previous)?;
    }
    let current_stage = lstat_or_null(&stage_root).ok().flatten();
    if current_stage.is_some_and(|meta| same_identity(&stage_identity, &meta)) {
        if let Fail::Store(store) = &error
            && store.code == StoreErrorCode::InstallRollbackUnsafe
        {
            return Err(error);
        }
        if !remove_owned_tree(committed, &stage_root, &mut owned, false) {
            return Err(store_fail_caused(
                StoreErrorCode::InstallRollbackUnsafe,
                "Materialization failed and left inert transaction residue whose ownership could not be proven",
                &error,
            ));
        }
    }
    Err(error)
}
