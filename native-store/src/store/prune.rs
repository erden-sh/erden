//! `pruneStore` (store/operation.ts): plan, publish the administration marker, quarantine and delete, and resume an
//! interrupted prune from its marker. Each step re-proves the filesystem against the authenticated plan.

use crate::commit::Committed;
use crate::store::error::Descriptor;
use std::collections::{BTreeSet, HashMap};
use std::os::unix::fs::MetadataExt;

use super::admin::{
    DirectoryIdentity, FileIdentity, ObjectPlanEntry, PruneBasis, RegistrationPlanEntry,
    StoreAdminMarker, StoredIdentity, decode_store_admin_marker, encode_store_admin_marker,
};
use super::error::{StoreError, StoreErrorCode};
use super::fsops::*;
use super::marker::{
    ProjectIdentity, decode_store_project_reference_marker, limits as marker_limits,
};
use super::object::{
    AdminInspection, REGISTRATIONS_DIRECTORY, STORE_ADMIN_MARKER, VerifiedObject,
    VerifiedProjectReference, admin_inspection, admin_stage, assert_absolute_root,
    scan_registrations, verify_object_at,
};
use crate::js::{compare_utf16, is_sha256_hex, sha256_hex};
use crate::jsonv::JsonValue;
use crate::node_path::posix;

pub const STALE_OBJECT_STAGE_MILLISECONDS: i128 = 10 * 60 * 1000;

/// The injected effects of a store transaction: its token source and clock.
pub struct Effects<'a> {
    pub token: &'a mut dyn FnMut() -> String,
    pub now_ms: i128,
}

/// `PruneStoreInput`, already typed.
#[derive(Debug, Clone)]
pub struct PruneStoreInput {
    pub store_root: String,
    pub registration_generations: Vec<(String, String)>,
    pub archive_sha256s: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrunedRegistration {
    pub registration_id: String,
    pub generation_sha256: String,
    pub project: ProjectIdentity,
}

/// `PruneStoreResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PruneStoreResult {
    /// `pruned` or `hit`.
    pub status: &'static str,
    pub registrations: usize,
    pub objects: usize,
    pub logical_bytes: String,
    pub registration_generations: Vec<PrunedRegistration>,
    pub archive_sha256s: Vec<String>,
}

fn hit() -> PruneStoreResult {
    PruneStoreResult {
        status: "hit",
        registrations: 0,
        objects: 0,
        logical_bytes: "0".to_owned(),
        registration_generations: Vec::new(),
        archive_sha256s: Vec::new(),
    }
}

fn interrupted(message: &str) -> Fail {
    store_fail(StoreErrorCode::StorePruneInterrupted, message)
}

fn blocked(message: &str) -> Fail {
    store_fail(StoreErrorCode::StorePruneBlocked, message)
}

fn is_token(value: &str) -> bool {
    (16..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

// ---------------------------------------------------------------------------------------------------------------
// Stored identities

pub fn stored_directory_identity(input: &Identity) -> Outcome<DirectoryIdentity> {
    if input.kind != Kind::Directory {
        return Err(blocked("A prune parent is not one authenticated directory"));
    }
    Ok(DirectoryIdentity {
        dev: input.dev.to_string(),
        ino: input.ino.to_string(),
        mode: input.mode.to_string(),
    })
}

pub fn stored_file_identity(input: &Identity) -> Outcome<FileIdentity> {
    if input.kind != Kind::File {
        return Err(blocked("A prune source is not one authenticated file"));
    }
    Ok(FileIdentity {
        dev: input.dev.to_string(),
        ino: input.ino.to_string(),
        mode: input.mode.to_string(),
        size: input.size.to_string(),
        mtime_ns: input.mtime_ns.to_string(),
        ctime_ns: input.ctime_ns.to_string(),
    })
}

fn is_plain_dir(meta: &std::fs::Metadata) -> bool {
    meta.is_dir() && !meta.file_type().is_symlink()
}

fn is_plain_file(meta: &std::fs::Metadata) -> bool {
    meta.is_file() && !meta.file_type().is_symlink()
}

fn same_stored_directory(expected: &DirectoryIdentity, meta: &std::fs::Metadata) -> bool {
    is_plain_dir(meta)
        && meta.dev().to_string() == expected.dev
        && meta.ino().to_string() == expected.ino
        && meta.mode().to_string() == expected.mode
}

pub(crate) fn same_renamed_stored_file(expected: &FileIdentity, meta: &std::fs::Metadata) -> bool {
    is_plain_file(meta)
        && meta.dev().to_string() == expected.dev
        && meta.ino().to_string() == expected.ino
        && meta.mode().to_string() == expected.mode
        && meta.size().to_string() == expected.size
        && mtime_ns(meta).to_string() == expected.mtime_ns
}

pub(crate) fn same_stored_file(expected: &FileIdentity, meta: &std::fs::Metadata) -> bool {
    same_renamed_stored_file(expected, meta) && ctime_ns(meta).to_string() == expected.ctime_ns
}

/// `directoryNamesSha256`.
pub fn directory_names_sha256(names: &[String]) -> String {
    let mut sorted_names = names.to_vec();
    sorted_names.sort_by(|left, right| compare_utf16(left, right));
    let mut text = crate::jsonv::strings(&sorted_names).stringify();
    text.push('\n');
    sha256_hex(text.as_bytes())
}

fn planned_size(identity: &FileIdentity) -> u64 {
    identity.size.parse().unwrap_or(u64::MAX)
}

// ---------------------------------------------------------------------------------------------------------------
// Administration inspection with the decoded marker

/// `AuthenticatedAdminInspection`.
pub struct ActiveAdmin {
    pub marker: StoreAdminMarker,
    pub inspection: AdminInspection,
}

fn decode_admin(bytes: &[u8]) -> Result<(), StoreError> {
    decode_store_admin_marker(bytes).map(|_| ())
}

/// `adminInspection`.
pub fn active_admin(store_root: &str) -> Outcome<Option<ActiveAdmin>> {
    let Some(inspection) = admin_inspection(store_root, &decode_admin)? else {
        return Ok(None);
    };
    let marker = decode_store_admin_marker(&inspection.bytes)?;
    Ok(Some(ActiveAdmin { marker, inspection }))
}

/// `scanStoreAdminResidues`.
pub fn scan_admin(store_root: &str) -> Outcome<(Option<ActiveAdmin>, Vec<String>)> {
    let (_, stages) = super::object::scan_store_admin_residues(store_root, &decode_admin)?;
    // The scan above already authenticated the marker; read it once more with its decoded form, as the TypeScript
    // returns the one inspection it made.
    Ok((active_admin(store_root)?, stages))
}

pub(crate) fn admin_bytes(marker: &StoreAdminMarker) -> Outcome<Vec<u8>> {
    Ok(encode_store_admin_marker(marker)?)
}

// ---------------------------------------------------------------------------------------------------------------
// File transactions

/// `removeAuthenticatedFile`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn remove_authenticated_file(
    committed: &Committed,
    ops: &Ops,
    path: &str,
    expected_identity: &Identity,
    expected_sha256: &str,
    expected_bytes: &[u8],
    maximum: u64,
    validate: &dyn Fn(&[u8]) -> Outcome<()>,
) -> Outcome<()> {
    let parent = posix::dirname(path);
    let name = posix::basename(path);
    let parent_snapshot = snapshot_directory_root(
        ops,
        &parent,
        StoreErrorCode::StoreRootUnavailable,
        Some(0o700),
    )?;
    assert_no_portable_sibling(&parent, &name, true, StoreErrorCode::StoreRollbackUnsafe)?;
    let read = read_file_verified(
        path,
        Some(expected_bytes.len() as u64),
        maximum,
        Some(expected_identity),
    )?;
    if !same_snapshot(expected_identity, &identity(&read.meta)?)
        || read.sha256 != expected_sha256
        || read.bytes != expected_bytes
    {
        return Err(store_fail(
            StoreErrorCode::StoreRollbackUnsafe,
            "A store transaction file changed before cleanup",
        ));
    }
    validate(&read.bytes)?;
    if !same_snapshot(expected_identity, &identity(&lstat(path)?)?) {
        return Err(store_fail(
            StoreErrorCode::StoreRollbackUnsafe,
            "A store transaction file changed at the cleanup boundary",
        ));
    }
    recheck_directory_root(&parent, &parent_snapshot)?;
    if let Err(error) = committed.remove_file(path)
        && lstat_or_null(path)?.is_some()
    {
        return Err(Fail::Io(error));
    }
    if lstat_or_null(path)?.is_some() {
        return Err(store_fail(
            StoreErrorCode::StoreRollbackUnsafe,
            "A store transaction file reappeared after cleanup",
        ));
    }
    assert_no_portable_sibling(&parent, &name, false, StoreErrorCode::StoreRollbackUnsafe)?;
    recheck_directory_root(&parent, &parent_snapshot)?;
    Ok(())
}

pub(crate) fn validate_admin_cleanup(
    expected: &StoreAdminMarker,
) -> impl Fn(&[u8]) -> Outcome<()> + '_ {
    move |bytes: &[u8]| {
        let decoded = decode_store_admin_marker(bytes)?;
        if decoded.kind() != expected.kind()
            || decoded.token() != expected.token()
            || admin_bytes(&decoded)? != admin_bytes(expected)?
        {
            return Err(store_fail(
                StoreErrorCode::StoreRollbackUnsafe,
                "A store administration file changed semantic identity before cleanup",
            ));
        }
        Ok(())
    }
}

/// `writeVerifiedFile`: the published file's digest and identity.
pub fn write_verified_file(
    committed: &Committed,
    ops: &Ops,
    path: &str,
    bytes: &[u8],
    mode: u32,
) -> Outcome<(String, Identity)> {
    let parent = posix::dirname(path);
    let name = posix::basename(path);
    let parent_snapshot = snapshot_directory_root(
        ops,
        &parent,
        StoreErrorCode::StoreRootUnavailable,
        Some(0o700),
    )?;
    assert_no_portable_sibling(&parent, &name, false, StoreErrorCode::StoreRepairRequired)?;
    let mut created: Option<Identity> = None;
    let attempt = (|| -> Outcome<(String, Identity)> {
        let file = committed.create_new(path, 0o600)?;
        created = Some(identity(&file.fstat()?)?);
        file.write_every(committed, bytes)?;
        file.fsync()?;
        recheck_directory_root(&parent, &parent_snapshot)?;
        // Through the handle: a path-based chmod would follow a symlink swapped in for the file.
        file.fchmod(committed, mode)?;
        drop(file);
        recheck_directory_root(&parent, &parent_snapshot)?;
        let read = read_file_verified(
            path,
            Some(bytes.len() as u64),
            bytes.len() as u64,
            created.as_ref(),
        )?;
        let sha256 = sha256_hex(bytes);
        let last = identity(&lstat(path)?)?;
        if read.sha256 != sha256
            || !same_snapshot(&identity(&read.meta)?, &last)
            || !ops.mode_matches(&read.meta, mode)
        {
            return plain("published file truth");
        }
        assert_no_portable_sibling(&parent, &name, true, StoreErrorCode::StoreRepairRequired)?;
        recheck_directory_root(&parent, &parent_snapshot)?;
        Ok((sha256, last))
    })();
    let cause = match attempt {
        Ok(published) => return Ok(published),
        Err(cause) => cause,
    };
    let Some(created) = created else {
        let clean = (|| -> Outcome<()> {
            recheck_directory_root(&parent, &parent_snapshot)?;
            assert_no_portable_sibling(&parent, &name, false, StoreErrorCode::StoreRepairRequired)?;
            recheck_directory_root(&parent, &parent_snapshot)
        })();
        if clean.is_err() {
            return Err(store_fail_caused(
                StoreErrorCode::StoreRollbackUnsafe,
                "A store transaction file may have been created without authenticated ownership",
                &cause,
            ));
        }
        return Err(cause);
    };
    let removed = (|| -> Outcome<()> {
        recheck_directory_root(&parent, &parent_snapshot)?;
        assert_no_portable_sibling(&parent, &name, true, StoreErrorCode::StoreRepairRequired)?;
        let current = lstat(path)?;
        if !same_identity(&created, &current) || current.size() > bytes.len() as u64 {
            return plain("created file identity or size changed");
        }
        let length = current.size();
        let read = read_file_verified(path, Some(length), bytes.len() as u64, Some(&created))?;
        let last = identity(&lstat(path)?)?;
        if read.bytes != bytes[..length as usize] || !same_snapshot(&identity(&read.meta)?, &last) {
            return plain("created file content changed");
        }
        recheck_directory_root(&parent, &parent_snapshot)?;
        if let Err(error) = committed.remove_file(path)
            && lstat_or_null(path)?.is_some()
        {
            return Err(Fail::Io(error));
        }
        assert_no_portable_sibling(&parent, &name, false, StoreErrorCode::StoreRepairRequired)?;
        recheck_directory_root(&parent, &parent_snapshot)
    })();
    if removed.is_err() {
        return Err(store_fail_caused(
            StoreErrorCode::StoreRollbackUnsafe,
            "A store transaction file could not be cleaned with authenticated ownership",
            &cause,
        ));
    }
    Err(cause)
}

/// `ensureDirectory`.
pub fn ensure_directory(
    committed: &Committed,
    ops: &Ops,
    path: &str,
    mode: u32,
) -> Outcome<Identity> {
    assert_no_symlink_ancestors(&posix::dirname(path))?;
    if lstat_or_null(path)?.is_none() {
        committed.create_dir_all(path, mode)?;
        chmod_owned(committed, path, mode, &identity(&lstat(path)?)?)?;
    }
    let meta = lstat(path)?;
    if !is_plain_dir(&meta) || !ops.mode_matches(&meta, mode) {
        return Err(store_fail(
            StoreErrorCode::StoreRootUnavailable,
            "A local package store directory is not private and regular",
        ));
    }
    identity(&meta)
}

// ---------------------------------------------------------------------------------------------------------------
// Stale object stages

/// `^\.([0-9a-f]{64})\.stage-TOKEN$`.
fn object_stage_digest(name: &str) -> Option<&str> {
    let rest = name.strip_prefix('.')?;
    let digest = rest.get(..64)?;
    let token = rest.get(64..)?.strip_prefix(".stage-")?;
    (is_sha256_hex(digest) && is_token(token)).then_some(digest)
}

fn newest_stage_change(root: &str) -> Outcome<Option<i128>> {
    let mut budget = Budget {
        entries: limits::MAX_INSTALL_ENTRIES,
        name_bytes: limits::MAX_TRAVERSAL_NAME_BYTES,
    };
    let mut newest: i128 = 0;
    let mut pending = vec![root.to_owned()];
    while let Some(path) = pending.pop() {
        let meta = lstat(&path)?;
        if meta.file_type().is_symlink() || (!meta.is_dir() && !meta.is_file()) {
            return Ok(None);
        }
        newest = newest.max(mtime_ns(&meta).div_euclid(1_000_000));
        if meta.is_dir() {
            for name in read_directory_bounded(&path, &mut budget)? {
                pending.push(join(&path, &name));
            }
        }
    }
    Ok(Some(newest))
}

fn remove_stage_tree(committed: &Committed, root: &str) -> Outcome<()> {
    let mut pending = vec![root.to_owned()];
    while let Some(path) = pending.pop() {
        let meta = lstat(&path)?;
        if meta.file_type().is_symlink() || (!meta.is_dir() && !meta.is_file()) {
            return Err(store_fail(
                StoreErrorCode::StoreRepairRequired,
                "An abandoned object stage is not a plain tree",
            ));
        }
        chmod_owned(
            committed,
            &path,
            if meta.is_dir() { 0o700 } else { 0o600 },
            &identity(&meta)?,
        )?;
        if meta.is_dir() {
            for name in read_directory(&path)? {
                pending.push(join(&path, &name));
            }
        }
    }
    match committed.remove_dir_all(root) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(Fail::Io(error)),
        _ => Ok(()),
    }
}

/// `reclaimStaleObjectStages`: the count removed.
pub fn reclaim_stale_object_stages(
    committed: &Committed,
    objects_root: &str,
    archive_sha256: Option<&str>,
    now_ms: i128,
) -> Outcome<usize> {
    if lstat_or_null(objects_root)?.is_none() {
        return Ok(0);
    }
    let mut reclaimed = 0;
    for name in read_directory(objects_root)? {
        let Some(digest) = object_stage_digest(&name) else {
            continue;
        };
        if archive_sha256.is_some_and(|wanted| wanted != digest) {
            continue;
        }
        let path = join(objects_root, &name);
        let newest = match newest_stage_change(&path) {
            Ok(newest) => newest,
            Err(error) if error.is_not_found() => continue,
            Err(error) => return Err(error),
        };
        let Some(newest) = newest else {
            continue;
        };
        if now_ms - newest < STALE_OBJECT_STAGE_MILLISECONDS {
            continue;
        }
        match remove_stage_tree(committed, &path) {
            Ok(()) => {}
            Err(error) if error.is_not_found() => continue,
            Err(error) => return Err(error),
        }
        reclaimed += 1;
    }
    Ok(reclaimed)
}

// ---------------------------------------------------------------------------------------------------------------
// Registration history

fn key_of(reference: &VerifiedProjectReference) -> String {
    format!(
        "{}.{}",
        reference.marker.registration_id, reference.generation_sha256
    )
}

/// `registrationHead`: the index of the current generation of a project root.
pub fn registration_head(
    references: &[VerifiedProjectReference],
    project_root: &str,
) -> Outcome<Option<usize>> {
    let same_root: Vec<usize> = (0..references.len())
        .filter(|index| references[*index].marker.project_root == project_root)
        .collect();
    if same_root.is_empty() {
        return Ok(None);
    }
    let all_by_key: HashMap<String, usize> = (0..references.len())
        .map(|index| (key_of(&references[index]), index))
        .collect();
    let same_by_key: HashMap<String, usize> = same_root
        .iter()
        .map(|index| (key_of(&references[*index]), *index))
        .collect();
    let invalid = |message: &str| store_fail(StoreErrorCode::StoreReferenceInvalid, message);
    let mut predecessors = std::collections::HashSet::new();
    for index in &same_root {
        let item = &references[*index];
        let Some(previous) = &item.marker.previous else {
            continue;
        };
        let previous_key = previous.joined();
        if previous_key == key_of(item) {
            return Err(invalid(
                "A store registration generation cannot name itself as predecessor",
            ));
        }
        if let Some(found) = all_by_key.get(&previous_key)
            && references[*found].marker.project_root != project_root
        {
            return Err(invalid(
                "A store registration predecessor belongs to a different project root",
            ));
        }
        if same_by_key.contains_key(&previous_key) {
            predecessors.insert(previous_key);
        }
    }
    for start in &same_root {
        let mut visited = std::collections::HashSet::new();
        let mut current = Some(*start);
        while let Some(index) = current {
            let Some(previous) = &references[index].marker.previous else {
                break;
            };
            if !visited.insert(key_of(&references[index])) {
                return Err(invalid("The store registration history contains a cycle"));
            }
            current = same_by_key.get(&previous.joined()).copied();
        }
    }
    let heads: Vec<usize> = same_root
        .into_iter()
        .filter(|index| !predecessors.contains(&key_of(&references[*index])))
        .collect();
    if heads.len() != 1 {
        return Err(invalid(
            "The store registration history has ambiguous current generations",
        ));
    }
    Ok(Some(heads[0]))
}

/// `pathStatus`.
pub fn path_status(path: &str) -> &'static str {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if is_plain_dir(&meta) => "present",
        Ok(_) => "unavailable",
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => "missing",
        Err(_) => "unavailable",
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Executing a prune marker

/// `conceptualProjection`.
fn conceptual_projection(names: &[String], entries: &[(&str, &str)]) -> Outcome<Vec<String>> {
    let mut output: BTreeSet<String> = names.iter().cloned().collect();
    for (source_name, quarantine_name) in entries {
        let source = output.contains(*source_name);
        let quarantine = output.contains(*quarantine_name);
        if source && quarantine {
            return Err(interrupted(
                "A prune source and quarantine are both present",
            ));
        }
        if quarantine {
            output.remove(*quarantine_name);
        }
        if !source {
            output.insert((*source_name).to_owned());
        }
    }
    let mut sorted_names: Vec<String> = output.into_iter().collect();
    sorted_names.sort_by(|left, right| compare_utf16(left, right));
    Ok(sorted_names)
}

struct PrunePlan<'a> {
    token: &'a str,
    basis: &'a PruneBasis,
    registrations: &'a [RegistrationPlanEntry],
    objects: &'a [ObjectPlanEntry],
}

impl PrunePlan<'_> {
    fn object_pairs(&self) -> Vec<(&str, &str)> {
        self.objects
            .iter()
            .map(|entry| (entry.source_name.as_str(), entry.quarantine_name.as_str()))
            .collect()
    }

    fn registration_pairs(&self) -> Vec<(&str, &str)> {
        self.registrations
            .iter()
            .map(|entry| (entry.source_name.as_str(), entry.quarantine_name.as_str()))
            .collect()
    }
}

fn plan_of(marker: &StoreAdminMarker) -> Option<PrunePlan<'_>> {
    match marker {
        StoreAdminMarker::Prune {
            token,
            basis,
            registrations,
            objects,
        } => Some(PrunePlan {
            token,
            basis,
            registrations,
            objects,
        }),
        StoreAdminMarker::Registration { .. } => None,
    }
}

fn store_names(store_root: &str) -> Outcome<Vec<String>> {
    read_directory_bounded(
        store_root,
        &mut Budget {
            entries: 16,
            name_bytes: 8192,
        },
    )
}

fn assert_parents(store_root: &str, plan: &PrunePlan<'_>, message: &str) -> Outcome<()> {
    let objects_root = join(store_root, "objects");
    let registrations_root = join(store_root, REGISTRATIONS_DIRECTORY);
    if !same_stored_directory(&plan.basis.store, &lstat(store_root)?)
        || !same_stored_directory(&plan.basis.objects, &lstat(&objects_root)?)
        || !same_stored_directory(&plan.basis.registrations, &lstat(&registrations_root)?)
    {
        return Err(interrupted(message));
    }
    Ok(())
}

/// `assertPruneProgress`.
fn assert_prune_progress(store_root: &str, plan: &PrunePlan<'_>) -> Outcome<()> {
    assert_parents(
        store_root,
        plan,
        "A prune parent directory changed during the transaction",
    )?;
    let stage_name = format!(".erden.store-admin.stage-{}.json", plan.token);
    let conceptual: Vec<String> = store_names(store_root)?
        .into_iter()
        .filter(|name| name != STORE_ADMIN_MARKER && *name != stage_name)
        .collect();
    if directory_names_sha256(&conceptual) != plan.basis.store_entries_sha256
        || directory_names_sha256(&conceptual_projection(
            &read_directory(&join(store_root, "objects"))?,
            &plan.object_pairs(),
        )?) != plan.basis.objects_entries_sha256
        || directory_names_sha256(&conceptual_projection(
            &read_directory(&join(store_root, REGISTRATIONS_DIRECTORY))?,
            &plan.registration_pairs(),
        )?) != plan.basis.registrations_entries_sha256
    {
        return Err(interrupted(
            "The store projection changed outside the authenticated prune plan",
        ));
    }
    let fixed = read_file_verified(
        &join(store_root, STORE_ADMIN_MARKER),
        None,
        marker_limits::MAX_ADMIN_MARKER_BYTES as u64,
        None,
    )?;
    let decoded = decode_store_admin_marker(&fixed.bytes)?;
    if decoded.kind() != "prune" || decoded.token() != plan.token {
        return Err(interrupted(
            "The active prune marker changed during the transaction",
        ));
    }
    Ok(())
}

/// `assertPruneFinal`.
fn assert_prune_final(store_root: &str, plan: &PrunePlan<'_>) -> Outcome<()> {
    assert_parents(
        store_root,
        plan,
        "A completed prune parent directory changed",
    )?;
    let names = store_names(store_root)?;
    if names
        .iter()
        .any(|name| name == STORE_ADMIN_MARKER || admin_stage(name))
        || directory_names_sha256(&names) != plan.basis.store_entries_sha256
    {
        return Err(interrupted(
            "A completed prune retained administration residue",
        ));
    }
    let object_names = read_directory(&join(store_root, "objects"))?;
    let registration_names = read_directory(&join(store_root, REGISTRATIONS_DIRECTORY))?;
    let present = |names: &[String], pairs: &[(&str, &str)]| {
        pairs.iter().any(|(source, quarantine)| {
            names
                .iter()
                .any(|name| name == source || name == quarantine)
        })
    };
    if present(&object_names, &plan.object_pairs())
        || present(&registration_names, &plan.registration_pairs())
        || directory_names_sha256(&conceptual_projection(&object_names, &plan.object_pairs())?)
            != plan.basis.objects_entries_sha256
        || directory_names_sha256(&conceptual_projection(
            &registration_names,
            &plan.registration_pairs(),
        )?) != plan.basis.registrations_entries_sha256
    {
        return Err(interrupted("The completed prune projection is not exact"));
    }
    Ok(())
}

/// `reproveRegistrationPlan`.
fn reprove_registration_plan(
    registrations_root: &str,
    entry: &RegistrationPlanEntry,
) -> Outcome<()> {
    if entry.reason == "orphaned" {
        if path_status(&entry.record.project_root) != "missing" {
            return Err(blocked("A registered project is no longer proven absent"));
        }
        return Ok(());
    }
    let head_path = join(
        registrations_root,
        &format!("{}.{}.json", entry.current_head.0, entry.current_head.1),
    );
    let head = read_file_verified(
        &head_path,
        None,
        marker_limits::MAX_PROJECT_REFERENCE_BYTES as u64,
        None,
    )?;
    if head.sha256 != entry.current_head.2 {
        return Err(blocked(
            "The current project registration changed before superseded cleanup",
        ));
    }
    let marker = decode_store_project_reference_marker(&head.bytes)?;
    if marker.project_root != entry.record.project_root {
        return Err(blocked(
            "A superseded registration no longer belongs to the authenticated current project",
        ));
    }
    Ok(())
}

/// `renamePlannedEntry`.
fn rename_planned_entry(
    committed: &Committed,
    source: &str,
    quarantine: &str,
    verify: &dyn Fn(&str) -> Outcome<()>,
) -> Outcome<()> {
    if lstat_or_null(quarantine)?.is_some() {
        if lstat_or_null(source)?.is_some() {
            return Err(interrupted("Both prune source and quarantine exist"));
        }
        return verify(quarantine);
    }
    if lstat_or_null(source)?.is_none() {
        return Ok(());
    }
    verify(source)?;
    if let Err(error) = committed.rename(source, quarantine) {
        let source_after = lstat_or_null(source)?;
        let quarantine_after = lstat_or_null(quarantine)?;
        if source_after.is_some() || quarantine_after.is_none() {
            return Err(Fail::Io(error));
        }
    }
    verify(quarantine)?;
    if lstat_or_null(source)?.is_some() {
        return Err(interrupted("A prune source reappeared after quarantine"));
    }
    Ok(())
}

/// `verifyRegistrationPlanFile`.
fn verify_registration_plan_file(
    path: &str,
    entry: &RegistrationPlanEntry,
    renamed: bool,
) -> Outcome<()> {
    let read = read_file_verified(
        path,
        Some(planned_size(&entry.identity)),
        marker_limits::MAX_PROJECT_REFERENCE_BYTES as u64,
        None,
    )?;
    let same = if renamed {
        same_renamed_stored_file(&entry.identity, &read.meta)
    } else {
        same_stored_file(&entry.identity, &read.meta)
    };
    if !same || read.sha256 != entry.sha256 {
        return Err(interrupted("A prune registration file changed"));
    }
    Ok(())
}

fn read_planned_file(path: &str, identity: &FileIdentity) -> Outcome<VerifiedRead> {
    let size = planned_size(identity);
    read_file_verified(path, Some(size), size, None)
}

/// `verifyObjectPlanRoot`.
fn verify_object_plan_root(path: &str, entry: &ObjectPlanEntry) -> Outcome<()> {
    if !same_stored_directory(&entry.identity, &lstat(path)?) {
        return Err(interrupted("A prune object directory changed"));
    }
    let closure = collect_closure(path, entry.closure.len() + 1)?;
    if closure.len() != entry.closure.len() {
        return Err(interrupted(
            "A prune object closure changed before quarantine",
        ));
    }
    for planned in &entry.closure {
        let Some(actual) = closure.get(&planned.path) else {
            return Err(interrupted(
                "A prune object entry disappeared before quarantine",
            ));
        };
        match &planned.identity {
            StoredIdentity::Directory(identity) => {
                if !same_stored_directory(identity, &lstat(&actual.path)?) {
                    return Err(interrupted("A prune object directory entry changed"));
                }
            }
            StoredIdentity::File(identity) => {
                let read = read_planned_file(&actual.path, identity)?;
                if !same_stored_file(identity, &read.meta)
                    || Some(&read.sha256) != planned.sha256.as_ref()
                {
                    return Err(interrupted("A prune object file changed"));
                }
            }
        }
    }
    Ok(())
}

fn depth(path: &str) -> usize {
    path.split('/').count()
}

/// `removePlannedObject`.
fn remove_planned_object(
    committed: &Committed,
    ops: &Ops,
    quarantine: &str,
    entry: &ObjectPlanEntry,
) -> Outcome<()> {
    let Some(root) = lstat_or_null(quarantine)? else {
        return Ok(());
    };
    if !root.is_dir()
        || root.dev().to_string() != entry.identity.dev
        || root.ino().to_string() != entry.identity.ino
    {
        return Err(interrupted("A prune quarantine directory changed"));
    }
    let planned: HashMap<&str, &super::admin::ClosureEntry> = entry
        .closure
        .iter()
        .map(|item| (item.path.as_str(), item))
        .collect();
    let actual = collect_closure(quarantine, entry.closure.len() + 1)?;
    let marker_present = actual.get("object.json").is_some();
    if !marker_present && !actual.is_empty() {
        return Err(interrupted(
            "A prune quarantine lost its ownership sentinel",
        ));
    }
    for (path, item) in actual.iter() {
        let Some(expected) = planned.get(path.as_str()) else {
            return Err(interrupted(
                "A foreign entry appeared in a prune quarantine",
            ));
        };
        let meta = lstat(&item.path)?;
        match &expected.identity {
            StoredIdentity::Directory(identity) => {
                if !meta.is_dir()
                    || meta.dev().to_string() != identity.dev
                    || meta.ino().to_string() != identity.ino
                    || (meta.mode().to_string() != identity.mode && !ops.mode_matches(&meta, 0o700))
                {
                    return Err(interrupted("A prune quarantine directory entry changed"));
                }
            }
            StoredIdentity::File(identity) => {
                let read = read_planned_file(&item.path, identity)?;
                if !same_stored_file(identity, &read.meta)
                    || Some(&read.sha256) != expected.sha256.as_ref()
                {
                    return Err(interrupted("A prune quarantine file entry changed"));
                }
            }
        }
    }
    if actual.is_empty() {
        committed.remove_dir(quarantine)?;
        return Ok(());
    }
    if root.mode().to_string() != entry.identity.mode && !ops.mode_matches(&root, 0o700) {
        return Err(interrupted("A prune quarantine root mode changed"));
    }
    chmod_owned(committed, quarantine, 0o700, &identity(&root)?)?;
    let mut directories: Vec<(&String, &ClosureEntry)> = actual
        .iter()
        .filter(|(_, item)| item.identity.kind == Kind::Directory)
        .collect();
    directories.sort_by(|(left, _), (right, _)| {
        depth(left)
            .cmp(&depth(right))
            .then_with(|| compare_utf16(left, right))
    });
    for (_, item) in &directories {
        chmod_owned(committed, &item.path, 0o700, &item.identity)?;
    }
    let mut files: Vec<(&String, &ClosureEntry)> = actual
        .iter()
        .filter(|(path, item)| item.identity.kind == Kind::File && *path != "object.json")
        .collect();
    files.sort_by(|(left, _), (right, _)| compare_utf16(left, right));
    for (path, item) in files {
        let Some(StoredIdentity::File(identity)) =
            planned.get(path.as_str()).map(|planned| &planned.identity)
        else {
            return Err(interrupted("A prune file plan is incomplete"));
        };
        let read = read_planned_file(&item.path, identity)?;
        if !same_stored_file(identity, &read.meta)
            || Some(&read.sha256) != planned[path.as_str()].sha256.as_ref()
        {
            return Err(interrupted("A prune file changed before deletion"));
        }
        committed.remove_file(&item.path)?;
    }
    directories.sort_by(|(left, _), (right, _)| {
        depth(right)
            .cmp(&depth(left))
            .then_with(|| compare_utf16(right, left))
    });
    for (_, item) in &directories {
        let meta = lstat(&item.path)?;
        if !meta.is_dir() || !read_directory(&item.path)?.is_empty() {
            return Err(interrupted("A prune directory is not empty at deletion"));
        }
        committed.remove_dir(&item.path)?;
    }
    let marker_path = join(quarantine, "object.json");
    if lstat_or_null(&marker_path)?.is_some() {
        let Some(expected) = planned.get("object.json") else {
            return Err(interrupted("The prune ownership sentinel is not planned"));
        };
        let StoredIdentity::File(identity) = &expected.identity else {
            return Err(interrupted("The prune ownership sentinel is not planned"));
        };
        let read = read_planned_file(&marker_path, identity)?;
        if !same_stored_file(identity, &read.meta) || Some(&read.sha256) != expected.sha256.as_ref()
        {
            return Err(interrupted("The prune ownership sentinel changed"));
        }
        committed.remove_file(&marker_path)?;
    }
    let last = lstat(quarantine)?;
    if last.dev().to_string() != entry.identity.dev
        || last.ino().to_string() != entry.identity.ino
        || !read_directory(quarantine)?.is_empty()
    {
        return Err(interrupted(
            "The prune quarantine root is not authenticated and empty",
        ));
    }
    committed.remove_dir(quarantine)?;
    Ok(())
}

/// `executePruneMarker`.
fn execute_prune_marker(
    committed: &Committed,
    ops: &Ops,
    store_root: &str,
    marker: &StoreAdminMarker,
) -> Outcome<()> {
    let plan = plan_of(marker).ok_or(Fail::Plain("not a prune marker"))?;
    let objects_root = join(store_root, "objects");
    let registrations_root = join(store_root, REGISTRATIONS_DIRECTORY);
    let stage_path = join(
        store_root,
        &format!(".erden.store-admin.stage-{}.json", plan.token),
    );
    let store_window = snapshot_directory_root(
        ops,
        store_root,
        StoreErrorCode::StoreRootUnavailable,
        Some(0o700),
    )?;
    let objects_window = snapshot_directory_root(
        ops,
        &objects_root,
        StoreErrorCode::StoreRootUnavailable,
        Some(0o700),
    )?;
    let registrations_window = snapshot_directory_root(
        ops,
        &registrations_root,
        StoreErrorCode::StoreRootUnavailable,
        Some(0o700),
    )?;
    assert_prune_progress(store_root, &plan)?;
    for entry in plan.registrations {
        reprove_registration_plan(&registrations_root, entry)?;
        assert_prune_progress(store_root, &plan)?;
        rename_planned_entry(
            committed,
            &join(&registrations_root, &entry.source_name),
            &join(&registrations_root, &entry.quarantine_name),
            &|path: &str| {
                verify_registration_plan_file(path, entry, path.ends_with(&entry.quarantine_name))
            },
        )?;
        assert_prune_progress(store_root, &plan)?;
    }
    for entry in plan.objects {
        assert_prune_progress(store_root, &plan)?;
        let source = join(&objects_root, &entry.source_name);
        let quarantine = join(&objects_root, &entry.quarantine_name);
        let source_meta = lstat_or_null(&source)?;
        let quarantine_meta = lstat_or_null(&quarantine)?;
        if let (None, Some(meta)) = (&source_meta, &quarantine_meta) {
            if !is_plain_dir(meta)
                || meta.dev().to_string() != entry.identity.dev
                || meta.ino().to_string() != entry.identity.ino
            {
                return Err(interrupted(
                    "A progressive prune object quarantine changed identity",
                ));
            }
        } else {
            rename_planned_entry(committed, &source, &quarantine, &|path: &str| {
                verify_object_plan_root(path, entry)
            })?;
        }
        assert_prune_progress(store_root, &plan)?;
    }
    for entry in plan.registrations {
        reprove_registration_plan(&registrations_root, entry)?;
        let quarantine = join(&registrations_root, &entry.quarantine_name);
        if lstat_or_null(&quarantine)?.is_some() {
            verify_registration_plan_file(&quarantine, entry, true)?;
            committed.remove_file(&quarantine)?;
        }
        assert_prune_progress(store_root, &plan)?;
    }
    for entry in plan.objects {
        remove_planned_object(
            committed,
            ops,
            &join(&objects_root, &entry.quarantine_name),
            entry,
        )?;
        assert_prune_progress(store_root, &plan)?;
    }
    for entry in plan.registrations {
        reprove_registration_plan(&registrations_root, entry)?;
    }
    assert_prune_progress(store_root, &plan)?;
    let validate = validate_admin_cleanup(marker);
    if lstat_or_null(&stage_path)?.is_some() {
        let stage = read_file_verified(
            &stage_path,
            None,
            marker_limits::MAX_ADMIN_MARKER_BYTES as u64,
            None,
        )?;
        let fixed = active_admin(store_root)?;
        let matches = fixed.as_ref().is_some_and(|fixed| {
            fixed.marker.kind() == "prune"
                && fixed.marker.token() == plan.token
                && stage.sha256 == fixed.inspection.sha256
                && stage.bytes == fixed.inspection.bytes
                && stage.meta.dev() == fixed.inspection.identity.dev
                && stage.meta.ino() == fixed.inspection.identity.ino
        });
        if !matches {
            return Err(interrupted("The prune marker stage changed before cleanup"));
        }
        let stage_identity = identity(&stage.meta)?;
        remove_authenticated_file(
            committed,
            ops,
            &stage_path,
            &stage_identity,
            &stage.sha256,
            &stage.bytes,
            marker_limits::MAX_ADMIN_MARKER_BYTES as u64,
            &validate,
        )?;
    }
    assert_prune_progress(store_root, &plan)?;
    recheck_directory_root(store_root, &store_window)?;
    recheck_directory_root(&objects_root, &objects_window)?;
    recheck_directory_root(&registrations_root, &registrations_window)?;
    let fixed = active_admin(store_root)?;
    let Some(fixed) = fixed.filter(|fixed| {
        fixed.marker.kind() == "prune"
            && fixed.marker.token() == plan.token
            && admin_bytes(marker).is_ok_and(|bytes| bytes == fixed.inspection.bytes)
    }) else {
        return Err(interrupted(
            "The completed prune marker changed before retirement",
        ));
    };
    remove_authenticated_file(
        committed,
        ops,
        &join(store_root, STORE_ADMIN_MARKER),
        &fixed.inspection.identity,
        &fixed.inspection.sha256,
        &fixed.inspection.bytes,
        marker_limits::MAX_ADMIN_MARKER_BYTES as u64,
        &validate,
    )?;
    assert_prune_final(store_root, &plan)?;
    recheck_directory_root(store_root, &store_window)?;
    recheck_directory_root(&objects_root, &objects_window)?;
    recheck_directory_root(&registrations_root, &registrations_window)?;
    Ok(())
}

fn result_of(marker: &StoreAdminMarker, logical_bytes: Option<u128>) -> PruneStoreResult {
    let plan = plan_of(marker).expect("a prune marker");
    let logical = logical_bytes.unwrap_or_else(|| {
        plan.objects
            .iter()
            .map(|object| object.logical_byte_size.parse::<u128>().unwrap_or(0))
            .sum()
    });
    PruneStoreResult {
        status: "pruned",
        registrations: plan.registrations.len(),
        objects: plan.objects.len(),
        logical_bytes: logical.to_string(),
        registration_generations: plan
            .registrations
            .iter()
            .map(|entry| PrunedRegistration {
                registration_id: entry.registration_id.clone(),
                generation_sha256: entry.generation_sha256.clone(),
                project: entry.record.project.clone(),
            })
            .collect(),
        archive_sha256s: plan
            .objects
            .iter()
            .map(|object| object.archive_sha256.clone())
            .collect(),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// pruneStore

/// `exactPruneInput`'s checks on typed input.
fn exact_prune_input(input: &PruneStoreInput) -> Result<String, StoreError> {
    let invalid = || {
        StoreError::new(
            StoreErrorCode::StoreInvalidInput,
            "The store prune input is invalid",
        )
    };
    if input.registration_generations.len() > limits::MAX_REGISTRATIONS
        || input.archive_sha256s.len() > limits::MAX_STORE_OBJECTS
    {
        return Err(invalid());
    }
    if input
        .registration_generations
        .iter()
        .any(|(id, generation)| !is_sha256_hex(id) || !is_sha256_hex(generation))
        || input
            .archive_sha256s
            .iter()
            .any(|digest| !is_sha256_hex(digest))
    {
        return Err(invalid());
    }
    let keys: Vec<String> = input
        .registration_generations
        .iter()
        .map(|(id, generation)| format!("{id}.{generation}"))
        .collect();
    if keys
        .windows(2)
        .any(|pair| compare_utf16(&pair[0], &pair[1]).is_ge())
        || input
            .archive_sha256s
            .windows(2)
            .any(|pair| compare_utf16(&pair[0], &pair[1]).is_ge())
    {
        return Err(invalid());
    }
    assert_absolute_root(&input.store_root, "The store root")
}

/// `closurePlan`.
fn closure_plan(verified: &VerifiedObject) -> Outcome<Vec<super::admin::ClosureEntry>> {
    let mut paths: Vec<&String> = verified.closure.iter().map(|(path, _)| path).collect();
    paths.sort_by(|left, right| compare_utf16(left, right));
    let mut entries = Vec::with_capacity(paths.len());
    for path in paths {
        let entry = verified.closure.get(path).expect("a closure path");
        if entry.identity.kind == Kind::Directory {
            entries.push(super::admin::ClosureEntry {
                path: path.clone(),
                identity: StoredIdentity::Directory(stored_directory_identity(&entry.identity)?),
                sha256: None,
            });
            continue;
        }
        if entry.identity.size
            > erden_package_format::codec::PACKAGE_CODEC_LIMITS.max_compressed_bytes
        {
            return Err(store_fail(
                StoreErrorCode::StorePruneLimit,
                "A prune source file exceeds the authenticated read bound",
            ));
        }
        let read = read_file_verified(
            &entry.path,
            Some(entry.identity.size),
            entry.identity.size,
            Some(&entry.identity),
        )?;
        entries.push(super::admin::ClosureEntry {
            path: path.clone(),
            identity: StoredIdentity::File(stored_file_identity(&identity(&read.meta)?)?),
            sha256: Some(read.sha256),
        });
    }
    Ok(entries)
}

/// `pruneStore`.
pub fn prune_store(
    committed: &Committed,
    ops: &Ops,
    input: &PruneStoreInput,
    effects: &mut Effects<'_>,
) -> Result<PruneStoreResult, StoreError> {
    let store_root = exact_prune_input(input)?;
    prune(committed, ops, &store_root, input, effects).map_err(Fail::into_store_error)
}

fn prune(
    committed: &Committed,
    ops: &Ops,
    store_root: &str,
    input: &PruneStoreInput,
    effects: &mut Effects<'_>,
) -> Outcome<PruneStoreResult> {
    let nothing = input.registration_generations.is_empty() && input.archive_sha256s.is_empty();
    if lstat_or_null(store_root)?.is_none() {
        if nothing {
            return Ok(hit());
        }
        return Err(store_fail(
            StoreErrorCode::StoreRootUnavailable,
            "The local package store is unavailable",
        ));
    }
    let store_snapshot = snapshot_directory_root(
        ops,
        store_root,
        StoreErrorCode::StoreRootUnavailable,
        Some(0o700),
    )?;
    let objects_root = join(store_root, "objects");
    let registrations_root = join(store_root, REGISTRATIONS_DIRECTORY);
    let (active, stage_names) = scan_admin(store_root)?;
    if let Some(active) = &active
        && active.marker.kind() == "prune"
    {
        return match execute_prune_marker(committed, ops, store_root, &active.marker) {
            Ok(()) => Ok(result_of(&active.marker, None)),
            Err(cause) => Err(interrupted(
                "The interrupted store prune could not be completed safely",
            )
            .caused_by(&cause)),
        };
    }
    if active.is_some() || !stage_names.is_empty() {
        return Err(blocked(
            "Another store administration transaction is active",
        ));
    }
    reclaim_stale_object_stages(committed, &objects_root, None, effects.now_ms)?;
    if nothing {
        return Ok(hit());
    }
    if lstat_or_null(&objects_root)?.is_none() {
        ensure_directory(committed, ops, &objects_root, 0o700)?;
    }
    if lstat_or_null(&registrations_root)?.is_none() {
        ensure_directory(committed, ops, &registrations_root, 0o700)?;
    }
    let objects_snapshot = snapshot_directory_root(
        ops,
        &objects_root,
        StoreErrorCode::StoreRootUnavailable,
        Some(0o700),
    )?;
    let registrations_snapshot = snapshot_directory_root(
        ops,
        &registrations_root,
        StoreErrorCode::StoreRootUnavailable,
        Some(0o700),
    )?;
    let scan = scan_registrations(ops, &registrations_root)?;
    if !scan.corrupt_registration_ids.is_empty() || !scan.busy_registration_ids.is_empty() {
        return Err(blocked("The store registration index is not safe to prune"));
    }
    let references = &scan.references;
    let reference_by_key: HashMap<String, usize> = (0..references.len())
        .map(|index| (key_of(&references[index]), index))
        .collect();
    let mut head_by_root: Vec<(String, usize)> = Vec::new();
    let mut absent_by_root: HashMap<String, bool> = HashMap::new();
    let mut roots_seen = std::collections::HashSet::new();
    for reference in references {
        let root = &reference.marker.project_root;
        if !roots_seen.insert(root.clone()) {
            continue;
        }
        if let Some(head) = registration_head(references, root)? {
            head_by_root.push((root.clone(), head));
            absent_by_root.insert(root.clone(), path_status(root) == "missing");
        }
    }
    let mut registration_plans = Vec::new();
    for (registration_id, generation_sha256) in &input.registration_generations {
        let Some(&reference_index) =
            reference_by_key.get(&format!("{registration_id}.{generation_sha256}"))
        else {
            return Err(blocked(
                "A requested registration generation is unavailable",
            ));
        };
        let reference = &references[reference_index];
        let root = &reference.marker.project_root;
        let head = head_by_root
            .iter()
            .find(|(candidate, _)| candidate == root)
            .map(|(_, head)| *head);
        let (Some(head_index), Some(&project_absent)) = (head, absent_by_root.get(root)) else {
            return Err(blocked(
                "A requested registration history has no authenticated head",
            ));
        };
        if head_index == reference_index && !project_absent {
            return Err(blocked(
                "A current registration may be retired only for a proven-absent project",
            ));
        }
        let head = &references[head_index];
        let maximum = marker_limits::MAX_PROJECT_REFERENCE_BYTES as u64;
        let source = read_file_verified(&reference.path, None, maximum, Some(&reference.identity))?;
        let head_read = read_file_verified(&head.path, None, maximum, Some(&head.identity))?;
        registration_plans.push(RegistrationPlanEntry {
            registration_id: reference.marker.registration_id.clone(),
            generation_sha256: reference.generation_sha256.clone(),
            reason: if project_absent {
                "orphaned"
            } else {
                "superseded"
            }
            .to_owned(),
            current_head: (
                head.marker.registration_id.clone(),
                head.generation_sha256.clone(),
                head_read.sha256,
            ),
            source_name: format!(
                "{}.{}.json",
                reference.marker.registration_id, reference.generation_sha256
            ),
            quarantine_name: String::new(),
            identity: stored_file_identity(&identity(&source.meta)?)?,
            sha256: source.sha256,
            record: reference.marker.clone(),
        });
    }
    let mut protected_digests = std::collections::HashSet::new();
    for (root, head) in &head_by_root {
        if absent_by_root.get(root) == Some(&false) {
            protected_digests.extend(references[*head].marker.archive_sha256s.iter().cloned());
        }
    }
    let mut object_plans = Vec::new();
    let mut logical_bytes: u128 = 0;
    for archive_sha256 in &input.archive_sha256s {
        if protected_digests.contains(archive_sha256) {
            return Err(blocked(
                "A requested object remains referenced by a registered project",
            ));
        }
        let verified = verify_object_at(
            ops,
            &join(&objects_root, archive_sha256),
            archive_sha256,
            None,
        )
        .map_err(|cause| {
            blocked("A requested object is not fully authenticated").caused_by(&cause)
        })?;
        let object_logical: u128 = verified
            .marker
            .files
            .iter()
            .map(|file| u128::from(file.byte_size))
            .sum::<u128>()
            + u128::from(verified.marker.archive_byte_size);
        logical_bytes += object_logical;
        object_plans.push(ObjectPlanEntry {
            archive_sha256: archive_sha256.clone(),
            source_name: archive_sha256.clone(),
            quarantine_name: String::new(),
            identity: stored_directory_identity(&verified.identity)?,
            marker: verified.marker.clone(),
            closure: closure_plan(&verified)?,
            logical_byte_size: object_logical.to_string(),
        });
    }
    let token = (effects.token)();
    if !is_token(&token) {
        return Err(store_fail(
            StoreErrorCode::StoreInvalidInput,
            "The prune transaction token is invalid",
        ));
    }
    for entry in &mut registration_plans {
        entry.quarantine_name = format!(
            ".{}.{}.prune-{token}.json",
            entry.registration_id, entry.generation_sha256
        );
    }
    for entry in &mut object_plans {
        entry.quarantine_name = format!(".{}.prune-{token}", entry.archive_sha256);
    }
    let marker = StoreAdminMarker::Prune {
        token: token.clone(),
        basis: PruneBasis {
            store: stored_directory_identity(&store_snapshot.target)?,
            objects: stored_directory_identity(&objects_snapshot.target)?,
            registrations: stored_directory_identity(&registrations_snapshot.target)?,
            store_entries_sha256: directory_names_sha256(&store_names(store_root)?),
            objects_entries_sha256: directory_names_sha256(&read_directory(&objects_root)?),
            registrations_entries_sha256: directory_names_sha256(&read_directory(
                &registrations_root,
            )?),
        },
        registrations: registration_plans,
        objects: object_plans,
    };
    let bytes = encode_store_admin_marker(&marker)?;
    let stage_name = format!(".erden.store-admin.stage-{token}.json");
    let stage_path = join(store_root, &stage_name);
    assert_no_portable_sibling(
        store_root,
        &stage_name,
        false,
        StoreErrorCode::StoreRepairRequired,
    )?;
    assert_no_portable_sibling(
        store_root,
        STORE_ADMIN_MARKER,
        false,
        StoreErrorCode::StoreRepairRequired,
    )?;
    let mut stage: Option<(String, Identity)> = None;
    let attempt = (|| -> Outcome<()> {
        stage = Some(write_verified_file(
            committed,
            ops,
            &stage_path,
            &bytes,
            0o444,
        )?);
        recheck_directory_root(store_root, &store_snapshot)?;
        recheck_directory_root(&objects_root, &objects_snapshot)?;
        recheck_directory_root(&registrations_root, &registrations_snapshot)?;
        committed.hard_link(&stage_path, join(store_root, STORE_ADMIN_MARKER))?;
        let active = active_admin(store_root)?;
        let (stage_sha256, stage_identity) = stage.as_ref().expect("a written stage");
        let Some(active) = active.filter(|active| {
            active.marker.kind() == "prune"
                && active.marker.token() == token
                && active.inspection.sha256 == *stage_sha256
                && active.inspection.identity.dev == stage_identity.dev
                && active.inspection.identity.ino == stage_identity.ino
        }) else {
            return plain("prune marker publication");
        };
        execute_prune_marker(committed, ops, store_root, &active.marker)
    })();
    let Err(cause) = attempt else {
        return Ok(result_of(&marker, Some(logical_bytes)));
    };
    let active = active_admin(store_root).map_err(|inspection_error| {
        interrupted("The store prune administration truth became ambiguous")
            .caused_by(&inspection_error)
    })?;
    let active_is_ours = match (&active, &stage) {
        (Some(active), Some((stage_sha256, stage_identity))) => {
            active.marker.kind() == "prune"
                && active.marker.token() == token
                && active.inspection.sha256 == *stage_sha256
                && active.inspection.identity.dev == stage_identity.dev
                && active.inspection.identity.ino == stage_identity.ino
        }
        _ => false,
    };
    if active_is_ours {
        return Err(interrupted(
            "The store prune was interrupted and retained authenticated recovery evidence",
        )
        .caused_by(&cause));
    }
    if let Some((stage_sha256, stage_identity)) = &stage
        && lstat_or_null(&stage_path)?.is_some()
    {
        let validate = validate_admin_cleanup(&marker);
        remove_authenticated_file(
            committed,
            ops,
            &stage_path,
            stage_identity,
            stage_sha256,
            &bytes,
            marker_limits::MAX_ADMIN_MARKER_BYTES as u64,
            &validate,
        )
        .map_err(|cleanup_error| {
            interrupted("The losing prune stage could not be retired safely")
                .caused_by(&cleanup_error)
        })?;
    }
    if active.is_some() {
        return Err(
            blocked("Another store administration transaction became active").caused_by(&cause),
        );
    }
    Err(cause)
}

/// The prune result as the TypeScript's JSON value (key order included).
pub fn prune_result_json(result: &PruneStoreResult) -> JsonValue {
    use crate::jsonv::{number, object, string, strings};
    object(vec![
        ("status", string(result.status)),
        ("registrations", number(result.registrations as f64)),
        ("objects", number(result.objects as f64)),
        ("logicalBytes", string(&result.logical_bytes)),
        (
            "registrationGenerations",
            JsonValue::Array(
                result
                    .registration_generations
                    .iter()
                    .map(|entry| {
                        object(vec![
                            ("registrationId", string(&entry.registration_id)),
                            ("generationSha256", string(&entry.generation_sha256)),
                            (
                                "project",
                                object(vec![
                                    ("canonicalIri", string(&entry.project.canonical_iri)),
                                    ("alias", string(&entry.project.alias)),
                                ]),
                            ),
                        ])
                    })
                    .collect(),
            ),
        ),
        ("archiveSha256s", strings(&result.archive_sha256s)),
        ("cleanup", string("clean")),
    ])
}
