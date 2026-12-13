//! `refreshProjectReference` (store/operation.ts): record the project's current lock as a new registration
//! generation, published through the store administration marker so an interrupted publication is recovered (or
//! retired) by the next refresh.
//!
//! Divergences: there is no `AbortSignal`; the path style is always POSIX (the module is Unix only).

use crate::commit::Committed;
use std::os::unix::fs::MetadataExt;

use super::admin::{StoreAdminMarker, decode_store_admin_marker};
use super::error::{StoreError, StoreErrorCode};
use super::fsops::*;
use super::marker::{
    GenerationKey, PathStyle, ProjectIdentity, StoreProjectReferenceMarker,
    decode_store_project_reference_marker, encode_store_project_reference_marker,
    limits as marker_limits, lock_sha256, registration_id_for,
    store_project_reference_generation_sha256,
};
use super::object::{
    REGISTRATIONS_DIRECTORY, STORE_ADMIN_MARKER, VerifiedProjectReference, assert_absolute_root,
    scan_registrations,
};
use super::prune::{
    ActiveAdmin, Effects, active_admin, admin_bytes, ensure_directory, registration_head,
    remove_authenticated_file, same_renamed_stored_file, same_stored_file, scan_admin,
    stored_file_identity, validate_admin_cleanup, write_verified_file,
};
use super::txn::is_token;
use crate::contracts::lock::{LockfileV1, decode_lockfile_value};
use crate::js::{compare_utf16, is_sha256_hex};
use crate::node_path::posix;

const MAX_REFERENCE: u64 = marker_limits::MAX_PROJECT_REFERENCE_BYTES as u64;
const MAX_ADMIN: u64 = marker_limits::MAX_ADMIN_MARKER_BYTES as u64;

/// `RefreshProjectReferenceInput`, already typed.
#[derive(Debug, Clone)]
pub struct RefreshProjectReferenceInput {
    pub store_root: String,
    pub project_root: String,
    pub manifest_path: String,
    pub manifest_sha256: String,
    pub lock: LockfileV1,
}

/// `RefreshProjectReferenceResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefreshProjectReferenceResult {
    /// `registered` or `hit`.
    pub status: &'static str,
    pub registration_id: String,
    pub generation_sha256: String,
    pub lock_sha256: String,
    pub packages: usize,
}

fn fail(code: StoreErrorCode, message: &str) -> Fail {
    store_fail(code, message)
}

fn rollback(message: &str) -> Fail {
    fail(StoreErrorCode::StoreRollbackUnsafe, message)
}

/// `exactReferenceInput`.
fn exact_reference_input(
    input: &RefreshProjectReferenceInput,
) -> Result<RefreshProjectReferenceInput, StoreError> {
    let invalid = || {
        StoreError::new(
            StoreErrorCode::StoreInvalidInput,
            "The project reference input is invalid",
        )
    };
    if !is_sha256_hex(&input.manifest_sha256) {
        return Err(invalid());
    }
    let store_root = assert_absolute_root(&input.store_root, "The store root")?;
    let project_root = assert_absolute_root(&input.project_root, "The project root")?;
    let manifest_path = assert_absolute_root(&input.manifest_path, "The manifest path")?;
    let lock = decode_lockfile_value(input.lock.clone()).map_err(|_| invalid())?;
    Ok(RefreshProjectReferenceInput {
        store_root,
        project_root,
        manifest_path,
        manifest_sha256: input.manifest_sha256.clone(),
        lock,
    })
}

/// `referenceMatchesLock`, for the resolved project and manifest paths.
fn reference_matches_lock(
    marker: &StoreProjectReferenceMarker,
    input: &RefreshProjectReferenceInput,
    manifest_real: &str,
) -> Result<bool, StoreError> {
    Ok(marker.manifest_path == manifest_real
        && marker.manifest_sha256 == input.manifest_sha256
        && marker.lock_sha256 == lock_sha256(&input.lock)?
        && marker.project.canonical_iri == input.lock.root.canonical_iri
        && marker.project.alias == input.lock.root.alias)
}

/// `validateRegistrationCleanup`.
fn validate_registration_cleanup<'a>(
    registration_id: &'a str,
    generation_sha256: &'a str,
) -> impl Fn(&[u8]) -> Outcome<()> + 'a {
    move |bytes: &[u8]| {
        let decoded = decode_store_project_reference_marker(bytes)?;
        if decoded.registration_id != registration_id
            || store_project_reference_generation_sha256(&decoded)? != generation_sha256
        {
            return Err(rollback(
                "A registration transaction file changed semantic identity before cleanup",
            ));
        }
        Ok(())
    }
}

/// `removeAuthenticatedFile` with `cleanupSnapshot(read)`.
fn remove_read(
    committed: &Committed,
    ops: &Ops,
    path: &str,
    read: &VerifiedRead,
    maximum: u64,
    validate: &dyn Fn(&[u8]) -> Outcome<()>,
) -> Outcome<()> {
    remove_authenticated_file(
        committed,
        ops,
        path,
        &identity(&read.meta)?,
        &read.sha256,
        &read.bytes,
        maximum,
        validate,
    )
}

/// `terminalRegistrationHead`.
#[allow(clippy::too_many_arguments)]
fn terminal_registration_head(
    ops: &Ops,
    registrations_root: &str,
    project_root: &str,
    expected_marker: &StoreProjectReferenceMarker,
    expected_generation_sha256: &str,
    expected_identity: Option<&Identity>,
    allow_link_ctime_drift: bool,
) -> Outcome<VerifiedProjectReference> {
    let invalid = |message: &str| fail(StoreErrorCode::StoreReferenceInvalid, message);
    let scan = scan_registrations(ops, registrations_root)?;
    if !scan.corrupt_registration_ids.is_empty() || !scan.busy_registration_ids.is_empty() {
        return Err(invalid(
            "The registration index changed before refresh completion",
        ));
    }
    let head = registration_head(&scan.references, project_root)?;
    let changed =
        || invalid("The current registration generation changed before refresh completion");
    let Some(head) = head.map(|index| scan.references[index].clone()) else {
        return Err(changed());
    };
    let expected_bytes = encode_store_project_reference_marker(expected_marker)?;
    let identity_differs = expected_identity.is_some_and(|expected| {
        if allow_link_ctime_drift {
            !(expected.kind == Kind::File
                && head.identity.kind == Kind::File
                && expected.dev == head.identity.dev
                && expected.ino == head.identity.ino
                && expected.mode == head.identity.mode
                && expected.size == head.identity.size
                && expected.mtime_ns == head.identity.mtime_ns)
        } else {
            !same_snapshot(expected, &head.identity)
        }
    });
    if head.generation_sha256 != expected_generation_sha256
        || encode_store_project_reference_marker(&head.marker)? != expected_bytes
        || identity_differs
    {
        return Err(changed());
    }
    let expected_names = sorted(
        scan.references
            .iter()
            .map(|reference| posix::basename(&reference.path))
            .collect(),
    );
    let final_names = sorted(read_directory(registrations_root)?);
    if expected_names != final_names {
        return Err(invalid(
            "The registration index changed at the refresh boundary",
        ));
    }
    let boundary = (|| -> Outcome<()> {
        assert_no_portable_sibling(
            registrations_root,
            &posix::basename(&head.path),
            true,
            StoreErrorCode::StoreReferenceInvalid,
        )?;
        let last = read_file_verified(
            &head.path,
            Some(head.identity.size),
            MAX_REFERENCE,
            Some(&head.identity),
        )?;
        if !same_snapshot(&head.identity, &identity(&last.meta)?) || last.bytes != expected_bytes {
            return plain("registration drift");
        }
        Ok(())
    })();
    boundary.map_err(|cause| {
        invalid("The current registration file changed at the refresh boundary").caused_by(&cause)
    })?;
    Ok(head)
}

/// `recoverRegistrationAdmin`: finishes or retires an interrupted registration publication.
fn recover_registration_admin(
    committed: &Committed,
    ops: &Ops,
    store_root: &str,
    registrations_root: &str,
) -> Outcome<()> {
    let Some(mut active) = active_admin(store_root)? else {
        return Ok(());
    };
    let StoreAdminMarker::Registration {
        token,
        stage_name,
        final_name,
        registration_id,
        generation_sha256,
        stage_identity,
    } = active.marker.clone()
    else {
        return Err(fail(
            StoreErrorCode::StoreReferenceBusy,
            "A store prune transaction must be recovered before registration refresh",
        ));
    };
    let marker = active.marker.clone();
    let stage_path = join(registrations_root, &stage_name);
    let final_path = join(registrations_root, &final_name);
    let authenticate_final = || -> Outcome<VerifiedRead> {
        assert_no_portable_sibling(
            registrations_root,
            &final_name,
            true,
            StoreErrorCode::StoreRollbackUnsafe,
        )?;
        let read = read_file_verified(&final_path, None, MAX_REFERENCE, None)?;
        let decoded = decode_store_project_reference_marker(&read.bytes)?;
        if decoded.registration_id != registration_id
            || store_project_reference_generation_sha256(&decoded)? != generation_sha256
            || !same_renamed_stored_file(&stage_identity, &read.meta)
        {
            return Err(rollback(
                "The interrupted registration destination is not the authenticated generation",
            ));
        }
        Ok(read)
    };
    let final_meta = lstat_or_null(&final_path)?;
    let mut final_read = match final_meta {
        Some(_) => Some(authenticate_final()?),
        None => None,
    };
    if lstat_or_null(&stage_path)?.is_some() {
        let stage = read_file_verified(&stage_path, None, MAX_REFERENCE, None)?;
        let decoded = decode_store_project_reference_marker(&stage.bytes)?;
        let identity_ok = match &final_read {
            None => same_stored_file(&stage_identity, &stage.meta),
            Some(last) => {
                same_renamed_stored_file(&stage_identity, &stage.meta)
                    && stage.meta.dev() == last.meta.dev()
                    && stage.meta.ino() == last.meta.ino()
            }
        };
        if decoded.registration_id != registration_id
            || store_project_reference_generation_sha256(&decoded)? != generation_sha256
            || !identity_ok
        {
            return Err(rollback(
                "The interrupted registration stage is not authenticated",
            ));
        }
        remove_read(
            committed,
            ops,
            &stage_path,
            &stage,
            MAX_REFERENCE,
            &validate_registration_cleanup(&registration_id, &generation_sha256),
        )?;
    }
    let admin_stage_path = join(
        store_root,
        &format!(".erden.store-admin.stage-{token}.json"),
    );
    if lstat_or_null(&admin_stage_path)?.is_some() {
        let admin_stage = read_file_verified(&admin_stage_path, None, MAX_ADMIN, None)?;
        let decoded = decode_store_admin_marker(&admin_stage.bytes)?;
        let semantic = matches!(
            &decoded,
            StoreAdminMarker::Registration { registration_id: id, generation_sha256: generation, .. }
                if *id == registration_id && *generation == generation_sha256
        );
        if !semantic
            || admin_stage.sha256 != active.inspection.sha256
            || admin_stage.meta.dev() != active.inspection.identity.dev
            || admin_stage.meta.ino() != active.inspection.identity.ino
        {
            return Err(rollback(
                "The interrupted administration stage is not authenticated",
            ));
        }
        remove_read(
            committed,
            ops,
            &admin_stage_path,
            &admin_stage,
            MAX_ADMIN,
            &validate_admin_cleanup(&marker),
        )?;
        let unchanged = active_admin(store_root)?.filter(|current| {
            current.marker.kind() == "registration"
                && current.marker.token() == token
                && current.inspection.bytes == admin_stage.bytes
        });
        let Some(current) = unchanged else {
            return Err(rollback(
                "The active registration marker changed during stage cleanup",
            ));
        };
        active = current;
    }
    if final_read.is_some() {
        final_read = Some(authenticate_final()?);
    }
    remove_authenticated_file(
        committed,
        ops,
        &join(store_root, STORE_ADMIN_MARKER),
        &active.inspection.identity,
        &active.inspection.sha256,
        &active.inspection.bytes,
        MAX_ADMIN,
        &validate_admin_cleanup(&marker),
    )?;
    let (recovered, stages) = scan_admin(store_root)?;
    if recovered.is_some() || !stages.is_empty() {
        return Err(rollback(
            "Registration recovery retained administration residue",
        ));
    }
    if final_read.is_some() {
        authenticate_final()?;
    }
    Ok(())
}

/// `refreshProjectReference`. The effects supply the transaction token.
pub fn refresh_project_reference(
    committed: &Committed,
    ops: &Ops,
    input: &RefreshProjectReferenceInput,
    effects: &mut Effects<'_>,
) -> Result<RefreshProjectReferenceResult, StoreError> {
    let input = exact_reference_input(input)?;
    refresh(committed, ops, &input, effects).map_err(Fail::into_store_error)
}

fn realpath(path: &str) -> Outcome<String> {
    Ok(std::fs::canonicalize(path)?.to_string_lossy().into_owned())
}

fn refresh(
    committed: &Committed,
    ops: &Ops,
    input: &RefreshProjectReferenceInput,
    effects: &mut Effects<'_>,
) -> Outcome<RefreshProjectReferenceResult> {
    let store_root = input.store_root.as_str();
    let project_real = realpath(&input.project_root)?;
    let manifest_real = realpath(&input.manifest_path)?;
    if posix::resolve(&[&posix::dirname(&manifest_real)]) != posix::resolve(&[&project_real]) {
        return Err(fail(
            StoreErrorCode::StoreInvalidInput,
            "The selected manifest is not one root-level project manifest",
        ));
    }
    let Some(registration_id) = registration_id_for(PathStyle::Posix, &manifest_real) else {
        return plain("registration id");
    };
    ensure_directory(committed, ops, store_root, 0o700)?;
    let store_snapshot = snapshot_directory_root(
        ops,
        store_root,
        StoreErrorCode::StoreRootUnavailable,
        Some(0o700),
    )?;
    let registrations_root = join(store_root, REGISTRATIONS_DIRECTORY);
    let registrations_before = lstat_or_null(&registrations_root)?;
    assert_no_portable_sibling(
        store_root,
        REGISTRATIONS_DIRECTORY,
        registrations_before.is_some(),
        StoreErrorCode::StoreRootUnavailable,
    )?;
    ensure_directory(committed, ops, &registrations_root, 0o700)?;
    let registrations_snapshot = snapshot_directory_root(
        ops,
        &registrations_root,
        StoreErrorCode::StoreRootUnavailable,
        Some(0o700),
    )?;
    let (administration, stage_names) = scan_admin(store_root)?;
    let expected_interrupted_stage = administration
        .as_ref()
        .filter(|active| active.marker.kind() == "registration")
        .map(|active| format!(".erden.store-admin.stage-{}.json", active.marker.token()));
    if !stage_names.is_empty()
        && (expected_interrupted_stage.is_none()
            || stage_names.len() != 1
            || Some(&stage_names[0]) != expected_interrupted_stage.as_ref())
    {
        return Err(fail(
            StoreErrorCode::StoreReferenceBusy,
            "A store administration stage requires recovery before registration refresh",
        ));
    }
    recover_registration_admin(committed, ops, store_root, &registrations_root)?;
    let (recovered, recovered_stages) = scan_admin(store_root)?;
    if recovered.is_some() || !recovered_stages.is_empty() {
        return Err(fail(
            StoreErrorCode::StoreReferenceBusy,
            "A store administration transaction remains active",
        ));
    }
    let scan = scan_registrations(ops, &registrations_root)?;
    if !scan.corrupt_registration_ids.is_empty() || !scan.busy_registration_ids.is_empty() {
        return Err(fail(
            StoreErrorCode::StoreReferenceInvalid,
            "The store registration index requires repair before refresh",
        ));
    }
    let head =
        registration_head(&scan.references, &project_real)?.map(|index| &scan.references[index]);
    if let Some(head) = head
        && reference_matches_lock(&head.marker, input, &manifest_real)?
    {
        recheck_directory_root(store_root, &store_snapshot)?;
        recheck_directory_root(&registrations_root, &registrations_snapshot)?;
        let terminal = terminal_registration_head(
            ops,
            &registrations_root,
            &project_real,
            &head.marker,
            &head.generation_sha256,
            Some(&head.identity),
            false,
        )?;
        return Ok(RefreshProjectReferenceResult {
            status: "hit",
            registration_id,
            generation_sha256: terminal.generation_sha256,
            lock_sha256: terminal.marker.lock_sha256.clone(),
            packages: terminal.marker.archive_sha256s.len(),
        });
    }
    let lock = &input.lock;
    let mut archive_sha256s: Vec<String> = lock
        .packages
        .iter()
        .map(|node| node.archive_sha256.clone())
        .collect();
    archive_sha256s.sort_by(|left, right| compare_utf16(left, right));
    archive_sha256s.dedup();
    let marker = StoreProjectReferenceMarker {
        registration_id: registration_id.clone(),
        path_style: PathStyle::Posix,
        previous: head.map(|head| GenerationKey {
            registration_id: head.marker.registration_id.clone(),
            generation_sha256: head.generation_sha256.clone(),
        }),
        project_root: project_real.clone(),
        manifest_path: manifest_real.clone(),
        project: ProjectIdentity {
            canonical_iri: lock.root.canonical_iri.clone(),
            alias: lock.root.alias.clone(),
        },
        manifest_sha256: input.manifest_sha256.clone(),
        lock_sha256: lock_sha256(lock)?,
        manifest_dependency_sha256: lock.manifest_dependency_sha256.clone(),
        toolchain: lock.toolchain.clone(),
        archive_sha256s,
    };
    let bytes = encode_store_project_reference_marker(&marker)?;
    let generation_sha256 = store_project_reference_generation_sha256(&marker)?;
    let token = (effects.token)();
    if !is_token(&token) {
        return Err(fail(
            StoreErrorCode::StoreInvalidInput,
            "The registration transaction token is invalid",
        ));
    }
    let stage_name = format!(".{registration_id}.{generation_sha256}.stage-{token}.json");
    let final_name = format!("{registration_id}.{generation_sha256}.json");
    let admin_stage_name = format!(".erden.store-admin.stage-{token}.json");
    let stage_path = join(&registrations_root, &stage_name);
    let final_path = join(&registrations_root, &final_name);
    let admin_stage_path = join(store_root, &admin_stage_name);
    let repair = StoreErrorCode::StoreRepairRequired;
    assert_no_portable_sibling(&registrations_root, &stage_name, false, repair)?;
    assert_no_portable_sibling(&registrations_root, &final_name, false, repair)?;
    assert_no_portable_sibling(store_root, &admin_stage_name, false, repair)?;
    assert_no_portable_sibling(store_root, STORE_ADMIN_MARKER, false, repair)?;
    let mut stage: Option<(String, Identity)> = None;
    let mut admin_stage: Option<(String, Identity)> = None;
    let mut admin: Option<(StoreAdminMarker, Vec<u8>)> = None;
    let attempt = (|| -> Outcome<RefreshProjectReferenceResult> {
        let (stage_sha256, stage_identity) = stage
            .insert(write_verified_file(
                committed,
                ops,
                &stage_path,
                &bytes,
                0o444,
            )?)
            .clone();
        let marker_admin = StoreAdminMarker::Registration {
            token: token.clone(),
            stage_name: stage_name.clone(),
            final_name: final_name.clone(),
            registration_id: registration_id.clone(),
            generation_sha256: generation_sha256.clone(),
            stage_identity: stored_file_identity(&stage_identity)?,
        };
        let encoded_admin = admin_bytes(&marker_admin)?;
        let (marker_admin, encoded_admin) = admin.insert((marker_admin, encoded_admin)).clone();
        let (_, admin_stage_identity) = admin_stage
            .insert(write_verified_file(
                committed,
                ops,
                &admin_stage_path,
                &encoded_admin,
                0o444,
            )?)
            .clone();
        recheck_directory_root(store_root, &store_snapshot)?;
        recheck_directory_root(&registrations_root, &registrations_snapshot)?;
        committed.hard_link(&admin_stage_path, join(store_root, STORE_ADMIN_MARKER))?;
        let published_admin = active_admin(store_root)?.filter(|active| {
            matches!(
                &active.marker,
                StoreAdminMarker::Registration { generation_sha256: generation, .. }
                    if *generation == generation_sha256
            ) && active.inspection.identity.dev == admin_stage_identity.dev
                && active.inspection.identity.ino == admin_stage_identity.ino
        });
        let Some(published_admin) = published_admin else {
            return plain("admin publication");
        };
        committed.hard_link(&stage_path, &final_path)?;
        let length = bytes.len() as u64;
        let published = read_file_verified(&final_path, Some(length), length, None)?;
        if published.sha256 != stage_sha256
            || published.meta.dev() != stage_identity.dev
            || published.meta.ino() != stage_identity.ino
        {
            return plain("reference publication");
        }
        assert_no_portable_sibling(&registrations_root, &final_name, true, repair)?;
        let stage_cleanup = read_file_verified(
            &stage_path,
            Some(length),
            MAX_REFERENCE,
            Some(&stage_identity),
        )?;
        if stage_cleanup.meta.dev() != published.meta.dev()
            || stage_cleanup.meta.ino() != published.meta.ino()
        {
            return Err(rollback(
                "The registration publication link changed before stage cleanup",
            ));
        }
        remove_read(
            committed,
            ops,
            &stage_path,
            &stage_cleanup,
            MAX_REFERENCE,
            &validate_registration_cleanup(&registration_id, &generation_sha256),
        )?;
        let admin_stage_cleanup = read_file_verified(
            &admin_stage_path,
            Some(encoded_admin.len() as u64),
            MAX_ADMIN,
            Some(&admin_stage_identity),
        )?;
        if admin_stage_cleanup.meta.dev() != published_admin.inspection.identity.dev
            || admin_stage_cleanup.meta.ino() != published_admin.inspection.identity.ino
        {
            return Err(rollback(
                "The administration publication link changed before stage cleanup",
            ));
        }
        remove_read(
            committed,
            ops,
            &admin_stage_path,
            &admin_stage_cleanup,
            MAX_ADMIN,
            &validate_admin_cleanup(&marker_admin),
        )?;
        let after_stage = active_admin(store_root)?.filter(|active| {
            active.marker.kind() == "registration"
                && active.marker.token() == token
                && active.inspection.identity.dev == published_admin.inspection.identity.dev
                && active.inspection.identity.ino == published_admin.inspection.identity.ino
                && active.inspection.bytes == encoded_admin
        });
        let Some(after_stage) = after_stage else {
            return Err(rollback(
                "The active registration marker changed before final cleanup",
            ));
        };
        remove_authenticated_file(
            committed,
            ops,
            &join(store_root, STORE_ADMIN_MARKER),
            &after_stage.inspection.identity,
            &after_stage.inspection.sha256,
            &after_stage.inspection.bytes,
            MAX_ADMIN,
            &validate_admin_cleanup(&marker_admin),
        )?;
        let (idle, idle_stages) = scan_admin(store_root)?;
        if idle.is_some() || !idle_stages.is_empty() {
            return Err(rollback(
                "Registration publication retained administration residue",
            ));
        }
        recheck_directory_root(store_root, &store_snapshot)?;
        recheck_directory_root(&registrations_root, &registrations_snapshot)?;
        let terminal = terminal_registration_head(
            ops,
            &registrations_root,
            &project_real,
            &marker,
            &generation_sha256,
            Some(&stage_identity),
            true,
        )?;
        Ok(RefreshProjectReferenceResult {
            status: "registered",
            registration_id: registration_id.clone(),
            generation_sha256: terminal.generation_sha256,
            lock_sha256: terminal.marker.lock_sha256.clone(),
            packages: terminal.marker.archive_sha256s.len(),
        })
    })();
    let error = match attempt {
        Ok(result) => return Ok(result),
        Err(error) => error,
    };
    let active: Option<ActiveAdmin> = match active_admin(store_root) {
        Ok(active) => active,
        Err(inspection_error) => {
            return Err(
                rollback("Registration administration truth became ambiguous")
                    .caused_by(&inspection_error),
            );
        }
    };
    let active_is_ours = active.as_ref().is_some_and(|active| {
        let ours = matches!(
            &active.marker,
            StoreAdminMarker::Registration {
                token: active_token,
                registration_id: id,
                generation_sha256: generation,
                ..
            } if *active_token == token && *id == registration_id && *generation == generation_sha256
        );
        ours && admin_stage.as_ref().is_some_and(|(sha256, identity)| {
            active.inspection.sha256 == *sha256
                && active.inspection.identity.dev == identity.dev
                && active.inspection.identity.ino == identity.ino
        })
    });
    if active_is_ours {
        return Err(
            rollback("Registration retained authenticated transaction evidence").caused_by(&error),
        );
    }
    if let Some((stage_sha256, stage_identity)) = &stage
        && lstat_or_null(&stage_path)?.is_some()
    {
        remove_authenticated_file(
            committed,
            ops,
            &stage_path,
            stage_identity,
            stage_sha256,
            &bytes,
            MAX_REFERENCE,
            &validate_registration_cleanup(&registration_id, &generation_sha256),
        )
        .map_err(|cleanup_error| {
            rollback("The losing registration stage could not be retired safely")
                .caused_by(&cleanup_error)
        })?;
    }
    if let Some((admin_sha256, admin_identity)) = &admin_stage
        && lstat_or_null(&admin_stage_path)?.is_some()
    {
        let Some((marker_admin, encoded_admin)) = &admin else {
            return Err(rollback(
                "The losing administration stage has no authenticated marker truth",
            ));
        };
        remove_authenticated_file(
            committed,
            ops,
            &admin_stage_path,
            admin_identity,
            admin_sha256,
            encoded_admin,
            MAX_ADMIN,
            &validate_admin_cleanup(marker_admin),
        )
        .map_err(|cleanup_error| {
            rollback("The losing administration stage could not be retired safely")
                .caused_by(&cleanup_error)
        })?;
    }
    if active.is_some() {
        return Err(fail(
            StoreErrorCode::StoreReferenceBusy,
            "Another store administration transaction became active",
        )
        .caused_by(&error));
    }
    Err(error)
}
