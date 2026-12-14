//! packages/project/src/project-lock: reading the project's `erden.lock` with the root, residue and identity checks
//! of `ProjectLockService.inspect`.

use crate::commit::Committed;
use crate::store::error::Descriptor;
use std::fs::{File, Metadata};
use std::io;
use std::os::unix::fs::MetadataExt;

use crate::contracts::lock::consistency::{
    LockConsistencyReason, ManifestLockProjection, check_lock_consistency,
};
use crate::contracts::lock::model::limits as lock_limits;
use crate::contracts::lock::{
    LockToolchain, LockfileV1, decode_lock_toolchain, parse_lockfile, serialize_lockfile,
};
use crate::node_path::posix;
use crate::store::fsops::portable_name_key;

pub const LOCK_NAME: &str = "erden.lock";
const MAX_ROOT_ENTRIES: usize = 100_000;
const MAX_ROOT_NAME_BYTES: usize = 16 * 1024 * 1024;

/// `ProjectLockErrorCode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectLockErrorCode {
    InvalidInput,
    RootUnavailable,
    Invalid,
    IoFailure,
    RollbackUnsafe,
}

impl ProjectLockErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidInput => "PROJECT_LOCK_INVALID_INPUT",
            Self::RootUnavailable => "PROJECT_LOCK_ROOT_UNAVAILABLE",
            Self::Invalid => "PROJECT_LOCK_INVALID",
            Self::IoFailure => "PROJECT_LOCK_IO_FAILURE",
            Self::RollbackUnsafe => "PROJECT_LOCK_ROLLBACK_UNSAFE",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectLockError {
    pub code: ProjectLockErrorCode,
    pub message: String,
}

/// A failure inside the module: a coded error or anything else (an I/O error, a lock error), which the service
/// boundary turns into `PROJECT_LOCK_IO_FAILURE`.
#[derive(Debug)]
pub enum LockFail {
    Coded(ProjectLockError),
    Other(Option<io::Error>),
}

impl From<io::Error> for LockFail {
    fn from(error: io::Error) -> Self {
        LockFail::Other(Some(error))
    }
}

impl LockFail {
    fn is_not_found(&self) -> bool {
        matches!(self, LockFail::Other(Some(error)) if error.kind() == io::ErrorKind::NotFound)
    }

    /// `projectLockError`.
    pub fn into_error(self) -> ProjectLockError {
        match self {
            LockFail::Coded(error) => error,
            LockFail::Other(_) => ProjectLockError {
                code: ProjectLockErrorCode::IoFailure,
                message: "The project lock operation could not complete".to_owned(),
            },
        }
    }
}

pub type LockOutcome<T> = Result<T, LockFail>;

pub fn coded(code: ProjectLockErrorCode, message: &str) -> LockFail {
    LockFail::Coded(ProjectLockError {
        code,
        message: message.to_owned(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Directory,
}

/// The module's `Identity`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockIdentity {
    pub dev: u64,
    pub ino: u64,
    pub mode: u32,
    pub size: u64,
    pub mtime_ns: i128,
    pub ctime_ns: i128,
    pub kind: EntryKind,
}

pub fn identity(meta: &Metadata) -> LockOutcome<LockIdentity> {
    let kind = if meta.is_file() {
        EntryKind::File
    } else if meta.is_dir() {
        EntryKind::Directory
    } else {
        return Err(coded(
            ProjectLockErrorCode::RootUnavailable,
            "The project lock path is not a regular filesystem entry",
        ));
    };
    Ok(LockIdentity {
        dev: meta.dev(),
        ino: meta.ino(),
        mode: meta.mode(),
        size: meta.size(),
        mtime_ns: crate::store::fsops::mtime_ns(meta),
        ctime_ns: crate::store::fsops::ctime_ns(meta),
        kind,
    })
}

pub fn same_identity(expected: &LockIdentity, actual: &Metadata) -> bool {
    let kind = if actual.is_file() {
        Some(EntryKind::File)
    } else if actual.is_dir() {
        Some(EntryKind::Directory)
    } else {
        None
    };
    expected.dev == actual.dev() && expected.ino == actual.ino() && Some(expected.kind) == kind
}

pub fn lstat(path: &str) -> LockOutcome<Metadata> {
    Ok(std::fs::symlink_metadata(path)?)
}

pub fn lstat_or_null(path: &str) -> LockOutcome<Option<Metadata>> {
    match lstat(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(error) if error.is_not_found() => Ok(None),
        Err(error) => Err(error),
    }
}

/// `readDirectory`.
pub fn read_directory(path: &str) -> LockOutcome<Vec<String>> {
    let mut names = Vec::new();
    let mut name_bytes = 0usize;
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        if names.len() >= MAX_ROOT_ENTRIES {
            return Err(coded(
                ProjectLockErrorCode::RootUnavailable,
                "The project root exceeds the closed directory-entry bound",
            ));
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        name_bytes += name.len();
        if name_bytes > MAX_ROOT_NAME_BYTES {
            return Err(coded(
                ProjectLockErrorCode::RootUnavailable,
                "The project root exceeds the closed directory-name bound",
            ));
        }
        names.push(name);
    }
    Ok(names)
}

/// `assertCanonicalEntry`.
pub fn assert_canonical_entry(root: &str, expected: &str, required: bool) -> LockOutcome<bool> {
    let key = portable_name_key(expected);
    let mut found = false;
    for entry in read_directory(root)? {
        if portable_name_key(&entry) != key {
            continue;
        }
        if entry != expected || found {
            return Err(coded(
                ProjectLockErrorCode::Invalid,
                "A portable filesystem-name collision makes erden.lock ambiguous",
            ));
        }
        found = true;
    }
    if required && !found {
        return Err(coded(
            ProjectLockErrorCode::Invalid,
            "The canonical erden.lock entry changed during the operation",
        ));
    }
    Ok(found)
}

/// One `.erden.lock.(stage|backup)-TOKEN` residue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Residue {
    pub name: String,
    pub token: String,
}

/// `LockTransactionResidues`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Residues {
    pub stages: Vec<Residue>,
    pub backups: Vec<Residue>,
}

impl Residues {
    pub fn is_empty(&self) -> bool {
        self.stages.is_empty() && self.backups.is_empty()
    }
}

fn is_token(value: &str) -> bool {
    (16..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `scanTransactionResidues`.
pub fn scan_transaction_residues(root: &str) -> LockOutcome<Residues> {
    let folded_prefix = portable_name_key(".erden.lock.");
    let dependencies_prefix = portable_name_key(".erden.dependencies.");
    let mut residues = Residues::default();
    for name in read_directory(root)? {
        let key = portable_name_key(&name);
        if key.starts_with(&dependencies_prefix) {
            return Err(coded(
                ProjectLockErrorCode::Invalid,
                "A project dependency transaction blocks direct lock access",
            ));
        }
        if !key.starts_with(&folded_prefix) {
            continue;
        }
        let parsed = name.strip_prefix(".erden.lock.").and_then(|rest| {
            [("stage", true), ("backup", false)]
                .iter()
                .find_map(|(kind, stage)| {
                    rest.strip_prefix(kind)
                        .and_then(|rest| rest.strip_prefix('-'))
                        .filter(|token| is_token(token))
                        .map(|token| (*stage, token.to_owned()))
                })
        });
        let Some((stage, token)) = parsed else {
            return Err(coded(
                ProjectLockErrorCode::Invalid,
                "A noncanonical project-lock transaction residue requires explicit repair",
            ));
        };
        let item = Residue { name, token };
        if stage {
            residues.stages.push(item);
        } else {
            residues.backups.push(item);
        }
    }
    Ok(residues)
}

/// `RootSnapshot`.
#[derive(Debug, Clone)]
pub struct LockRootSnapshot {
    pub root: LockIdentity,
    pub chain: Vec<(String, LockIdentity)>,
    pub real_path_key: String,
}

fn real_path_key(path: &str) -> LockOutcome<String> {
    let real = std::fs::canonicalize(path)?;
    let text = real.to_string_lossy().into_owned();
    Ok(portable_name_key(
        &posix::resolve(&[text.as_str()]).unwrap_or(text),
    ))
}

/// `snapshotRoot`: the resolved root path and its snapshot.
pub fn snapshot_root(value: &str) -> LockOutcome<(String, LockRootSnapshot)> {
    if value.is_empty() || !value.starts_with('/') || value.contains('\0') {
        return Err(coded(
            ProjectLockErrorCode::InvalidInput,
            "The project root must be one absolute filesystem path",
        ));
    }
    let path = posix::resolve(&[value]).unwrap_or_else(|| value.to_owned());
    let root_meta = lstat("/")?;
    if !root_meta.is_dir() || root_meta.file_type().is_symlink() {
        return Err(coded(
            ProjectLockErrorCode::RootUnavailable,
            "The filesystem root is not one regular directory",
        ));
    }
    let mut chain = vec![("/".to_owned(), identity(&root_meta)?)];
    let mut current = "/".to_owned();
    for part in path.split('/').filter(|part| !part.is_empty()) {
        current = posix::join(&[current.as_str(), part]);
        let meta = lstat(&current)?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(coded(
                ProjectLockErrorCode::RootUnavailable,
                "A symbolic, reparse, or non-directory project ancestor is not allowed",
            ));
        }
        chain.push((current.clone(), identity(&meta)?));
    }
    let root = chain.last().map(|(_, identity)| *identity).ok_or_else(|| {
        coded(
            ProjectLockErrorCode::RootUnavailable,
            "The project root could not be authenticated",
        )
    })?;
    let key = real_path_key(&path)?;
    if key != portable_name_key(&path) {
        return Err(coded(
            ProjectLockErrorCode::RootUnavailable,
            "A symbolic or reparse project-root spelling is not allowed",
        ));
    }
    Ok((
        path,
        LockRootSnapshot {
            root,
            chain,
            real_path_key: key,
        },
    ))
}

/// `recheckRoot`.
pub fn recheck_root(snapshot: &LockRootSnapshot) -> LockOutcome<()> {
    for (path, captured) in &snapshot.chain {
        let meta = lstat(path)?;
        if !meta.is_dir() || meta.file_type().is_symlink() || !same_identity(captured, &meta) {
            return Err(coded(
                ProjectLockErrorCode::RootUnavailable,
                "The authenticated project root changed during the lock operation",
            ));
        }
    }
    let last = snapshot
        .chain
        .last()
        .map(|(path, _)| path.as_str())
        .unwrap_or("");
    if real_path_key(last)? != snapshot.real_path_key {
        return Err(coded(
            ProjectLockErrorCode::RootUnavailable,
            "The authenticated project root target changed during the lock operation",
        ));
    }
    Ok(())
}

/// `AuthenticatedFile`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedFile {
    pub identity: LockIdentity,
    pub bytes: Vec<u8>,
}

/// `readHandle`.
pub fn read_handle(path: &str, maximum: u64) -> LockOutcome<AuthenticatedFile> {
    let before = lstat(path)?;
    if !before.is_file() || before.file_type().is_symlink() {
        return Err(coded(
            ProjectLockErrorCode::Invalid,
            "erden.lock is not a regular file",
        ));
    }
    let expected = identity(&before)?;
    if expected.size > maximum {
        return Err(coded(
            ProjectLockErrorCode::Invalid,
            "erden.lock exceeds the closed byte bound",
        ));
    }
    let file = File::open(path)?;
    let opened = file.fstat()?;
    if !same_identity(&expected, &opened) || opened.size() > maximum {
        return Err(coded(
            ProjectLockErrorCode::Invalid,
            "erden.lock changed before it could be read",
        ));
    }
    let mut bytes = vec![0u8; opened.size() as usize];
    let mut offset = 0;
    while offset < bytes.len() {
        let read = file.read_some(&mut bytes[offset..])?;
        if read == 0 {
            return Err(coded(
                ProjectLockErrorCode::IoFailure,
                "erden.lock could not be read completely",
            ));
        }
        offset += read;
    }
    let after_handle = identity(&file.fstat()?)?;
    let after_path = identity(&lstat(path)?)?;
    if expected != after_handle || expected != after_path {
        return Err(coded(
            ProjectLockErrorCode::Invalid,
            "erden.lock changed while it was being read",
        ));
    }
    Ok(AuthenticatedFile {
        identity: expected,
        bytes,
    })
}

/// `matchesFile`.
pub fn matches_file(path: &str, expected: &AuthenticatedFile) -> bool {
    read_handle(path, expected.bytes.len().max(1) as u64)
        .is_ok_and(|actual| actual.identity == expected.identity && actual.bytes == expected.bytes)
}

/// `InspectProjectLockInput`: the loaded project's root and the manifest fields the lock depends on.
#[derive(Debug, Clone)]
pub struct InspectProjectLockInput {
    pub project_root: String,
    pub manifest: ManifestLockProjection,
    pub toolchain: LockToolchain,
}

/// `ProjectLockInspection`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectLockInspection {
    Missing,
    Stale {
        lock: LockfileV1,
        canonical_bytes: Vec<u8>,
        reasons: Vec<LockConsistencyReason>,
    },
    Available {
        lock: LockfileV1,
        canonical_bytes: Vec<u8>,
    },
}

fn interrupted_residues() -> LockFail {
    coded(
        ProjectLockErrorCode::Invalid,
        "An interrupted project-lock transaction requires install recovery",
    )
}

/// `ProjectLockService.inspect`.
pub fn inspect_project_lock(
    input: &InspectProjectLockInput,
) -> Result<ProjectLockInspection, ProjectLockError> {
    inspect(input).map_err(LockFail::into_error)
}

fn inspect(input: &InspectProjectLockInput) -> LockOutcome<ProjectLockInspection> {
    decode_lock_toolchain(&input.toolchain).map_err(|_| LockFail::Other(None))?;
    let (root, snapshot) = snapshot_root(&input.project_root)?;
    if !scan_transaction_residues(&root)?.is_empty() {
        return Err(interrupted_residues());
    }
    if !assert_canonical_entry(&root, LOCK_NAME, false)? {
        recheck_root(&snapshot)?;
        if assert_canonical_entry(&root, LOCK_NAME, false)? {
            return Err(coded(
                ProjectLockErrorCode::Invalid,
                "erden.lock appeared during the final missing-lock validation",
            ));
        }
        recheck_root(&snapshot)?;
        if !scan_transaction_residues(&root)?.is_empty() {
            return Err(interrupted_residues());
        }
        return Ok(ProjectLockInspection::Missing);
    }
    let lock_path = posix::join(&[root.as_str(), LOCK_NAME]);
    let source = read_handle(&lock_path, lock_limits::MAX_BYTES as u64)?;
    if !cfg!(windows) && source.identity.mode & 0o7777 != 0o644 {
        return Err(coded(
            ProjectLockErrorCode::Invalid,
            "erden.lock does not have the exact canonical file mode",
        ));
    }
    let invalid = || {
        coded(
            ProjectLockErrorCode::Invalid,
            "erden.lock is not a valid canonical v1 lockfile",
        )
    };
    let lock = parse_lockfile(&source.bytes).map_err(|_| invalid())?;
    let canonical = serialize_lockfile(&lock)
        .map_err(|_| invalid())?
        .into_bytes();
    if source.bytes != canonical {
        return Err(coded(
            ProjectLockErrorCode::Invalid,
            "erden.lock is not the exact canonical v1 serialization",
        ));
    }
    let reasons = check_lock_consistency(&input.manifest, &input.toolchain, &lock)
        .map_err(|_| LockFail::Other(None))?;
    if !scan_transaction_residues(&root)?.is_empty() {
        return Err(interrupted_residues());
    }
    assert_canonical_entry(&root, LOCK_NAME, true)?;
    recheck_root(&snapshot)?;
    if !matches_file(&lock_path, &source) {
        return Err(coded(
            ProjectLockErrorCode::Invalid,
            "erden.lock changed during final consistency validation",
        ));
    }
    if !scan_transaction_residues(&root)?.is_empty() {
        return Err(interrupted_residues());
    }
    Ok(if reasons.is_empty() {
        ProjectLockInspection::Available {
            lock,
            canonical_bytes: canonical,
        }
    } else {
        ProjectLockInspection::Stale {
            lock,
            canonical_bytes: canonical,
            reasons,
        }
    })
}

fn coded_err(code: ProjectLockErrorCode, message: &str) -> LockFail {
    coded(code, message)
}

fn unsafe_rollback(message: &str) -> LockFail {
    coded_err(ProjectLockErrorCode::RollbackUnsafe, message)
}

fn canonical_mode_ok(identity: &LockIdentity) -> bool {
    identity.mode & 0o7777 == 0o644
}

/// The owner-bound comparison shared by `matchesOwnedFile`, `removeOwnedFile` and the post-link checks: same inode,
/// kind, mode, size, modification time and bytes (the change time may differ, since linking updates it).
fn owned_match(expected: &AuthenticatedFile, actual: &AuthenticatedFile) -> bool {
    expected.identity.dev == actual.identity.dev
        && expected.identity.ino == actual.identity.ino
        && expected.identity.kind == actual.identity.kind
        && expected.identity.mode == actual.identity.mode
        && expected.identity.size == actual.identity.size
        && expected.identity.mtime_ns == actual.identity.mtime_ns
        && expected.bytes == actual.bytes
}

/// The four-field comparison `movePreviousToBackup`, `publishStage` and recovery use (no size or kind).
fn linked_match(expected: &AuthenticatedFile, actual: &AuthenticatedFile) -> bool {
    expected.identity.dev == actual.identity.dev
        && expected.identity.ino == actual.identity.ino
        && expected.identity.mode == actual.identity.mode
        && expected.identity.mtime_ns == actual.identity.mtime_ns
        && expected.bytes == actual.bytes
}

/// `matchesOwnedFile`.
fn matches_owned_file(path: &str, expected: &AuthenticatedFile) -> bool {
    read_handle(path, expected.bytes.len().max(1) as u64)
        .is_ok_and(|actual| owned_match(expected, &actual))
}

/// `removeOwnedFile`.
fn remove_owned_file(committed: &Committed, path: &str, expected: &AuthenticatedFile) -> bool {
    let attempt = || -> LockOutcome<bool> {
        let captured = read_handle(path, expected.bytes.len().max(1) as u64)?;
        if !owned_match(expected, &captured) {
            return Ok(false);
        }
        if identity(&lstat(path)?)? != captured.identity {
            return Ok(false);
        }
        committed.remove_file(path)?;
        Ok(true)
    };
    attempt().unwrap_or(false)
}

/// `removeCreatedFile`.
fn remove_created_file(
    committed: &Committed,
    path: &str,
    created: &LockIdentity,
    expected_prefix: &[u8],
) -> bool {
    let attempt = || -> LockOutcome<bool> {
        let current = lstat(path)?;
        if !same_identity(created, &current) || current.size() != expected_prefix.len() as u64 {
            return Ok(false);
        }
        let captured = read_handle(path, expected_prefix.len() as u64)?;
        if captured.identity.dev != created.dev
            || captured.identity.ino != created.ino
            || captured.bytes != expected_prefix
        {
            return Ok(false);
        }
        if identity(&lstat(path)?)? != captured.identity {
            return Ok(false);
        }
        committed.remove_file(path)?;
        Ok(true)
    };
    attempt().unwrap_or(false)
}

/// `writeHandle`.
fn write_handle(committed: &Committed, path: &str, bytes: &[u8]) -> LockOutcome<AuthenticatedFile> {
    let mut file = match committed.create_new(path, 0o600) {
        Ok(file) => file,
        Err(error) => {
            if lstat_or_null(path)?.is_some() {
                return Err(unsafe_rollback(
                    "A lock transaction file appeared without authenticated ownership",
                ));
            }
            return Err(error.into());
        }
    };
    let mut created: Option<LockIdentity> = None;
    let mut written_bytes = 0usize;
    let mut handle = Some(&mut file);
    let mut body = || -> LockOutcome<AuthenticatedFile> {
        let opened = handle.as_ref().expect("open").fstat()?;
        if !opened.is_file() {
            return Err(coded_err(
                ProjectLockErrorCode::IoFailure,
                "The staged erden.lock is not a regular file",
            ));
        }
        let created_identity = identity(&opened)?;
        created = Some(created_identity);
        let mut offset = 0;
        while offset < bytes.len() {
            let wrote = handle
                .as_mut()
                .expect("open")
                .write_some(committed, &bytes[offset..])?;
            if wrote == 0 {
                return Err(coded_err(
                    ProjectLockErrorCode::IoFailure,
                    "The canonical erden.lock bytes could not be written completely",
                ));
            }
            offset += wrote;
            written_bytes = offset;
        }
        let stage = handle.take().expect("open");
        stage.fsync()?;
        #[cfg(test)]
        tests::after_stage_sync(path);
        // Through the handle: a path-based chmod would follow a symlink swapped in for the stage.
        stage.fchmod(committed, 0o644)?;
        let written = read_handle(path, bytes.len() as u64)?;
        if created_identity.dev != written.identity.dev
            || created_identity.ino != written.identity.ino
            || written.bytes != bytes
        {
            return Err(coded_err(
                ProjectLockErrorCode::IoFailure,
                "The staged erden.lock bytes did not verify",
            ));
        }
        if !canonical_mode_ok(&written.identity) {
            return Err(coded_err(
                ProjectLockErrorCode::IoFailure,
                "The staged erden.lock mode did not verify",
            ));
        }
        Ok(written)
    };
    let result = body();
    drop(file);
    match result {
        Ok(written) => Ok(written),
        Err(cause) => {
            let Some(created) = created else {
                return Err(unsafe_rollback(
                    "A staged lock file was created without authenticated ownership",
                ));
            };
            if !remove_created_file(committed, path, &created, &bytes[..written_bytes]) {
                return Err(unsafe_rollback(
                    "The staged lock file changed before authenticated cleanup",
                ));
            }
            Err(cause)
        }
    }
}

/// `restoreBackup`.
fn restore_backup(
    committed: &Committed,
    root: &str,
    backup_path: &str,
    backup: &AuthenticatedFile,
) -> LockOutcome<()> {
    let lock_path = posix::join(&[root, LOCK_NAME]);
    if assert_canonical_entry(root, LOCK_NAME, false)? {
        return Err(unsafe_rollback(
            "A foreign erden.lock blocks authenticated restoration",
        ));
    }
    if committed.hard_link(backup_path, &lock_path).is_err()
        && !matches_owned_file(&lock_path, backup)
    {
        return Err(unsafe_rollback(
            "The previous erden.lock could not be restored without overwrite",
        ));
    }
    if !matches_owned_file(&lock_path, backup) {
        return Err(unsafe_rollback(
            "The restored erden.lock identity is not the authenticated backup",
        ));
    }
    if !remove_owned_file(committed, backup_path, backup) {
        return Err(unsafe_rollback(
            "The authenticated backup could not be retired after restoration",
        ));
    }
    Ok(())
}

/// `ProjectLockWriteResult.cleanup`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockCleanup {
    Clean,
    CleanupResidueRetained,
}

impl LockCleanup {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::CleanupResidueRetained => "cleanup-residue-retained",
        }
    }
}

/// `recoverTransactionResidues`.
fn recover_transaction_residues(
    committed: &Committed,
    root: &str,
    snapshot: &LockRootSnapshot,
    desired: &[u8],
) -> LockOutcome<LockCleanup> {
    let residues = scan_transaction_residues(root)?;
    if residues.is_empty() {
        return Ok(LockCleanup::Clean);
    }
    if residues.stages.len() > 1 || residues.backups.len() > 1 {
        return Err(coded_err(
            ProjectLockErrorCode::Invalid,
            "Multiple interrupted project-lock transactions require explicit repair",
        ));
    }
    let stage_entry = residues.stages.first();
    let backup_entry = residues.backups.first();
    if let (Some(stage), Some(backup)) = (stage_entry, backup_entry)
        && stage.token != backup.token
    {
        return Err(coded_err(
            ProjectLockErrorCode::Invalid,
            "Interrupted project-lock stage and backup tokens do not match",
        ));
    }
    let lock_path = posix::join(&[root, LOCK_NAME]);
    let current = if assert_canonical_entry(root, LOCK_NAME, false)? {
        Some(read_handle(&lock_path, desired.len() as u64)?)
    } else {
        None
    };
    if let Some(current) = &current
        && (current.bytes != desired || !canonical_mode_ok(&current.identity))
    {
        return Err(coded_err(
            ProjectLockErrorCode::Invalid,
            "An interrupted transaction coexists with an unrecognized erden.lock",
        ));
    }
    let stage = match stage_entry {
        Some(entry) => {
            let stage = read_handle(&posix::join(&[root, &entry.name]), desired.len() as u64)?;
            if stage.bytes != desired || !canonical_mode_ok(&stage.identity) {
                return Err(unsafe_rollback(
                    "An interrupted lock stage cannot be authenticated as the requested canonical lock",
                ));
            }
            Some((posix::join(&[root, &entry.name]), stage))
        }
        None => None,
    };
    let backup = match backup_entry {
        Some(entry) => {
            let path = posix::join(&[root, &entry.name]);
            let backup = read_handle(&path, lock_limits::MAX_BYTES as u64)?;
            let canonical = parse_lockfile(&backup.bytes)
                .ok()
                .and_then(|lock| serialize_lockfile(&lock).ok())
                .is_some_and(|text| text.as_bytes() == backup.bytes.as_slice());
            if !canonical || !canonical_mode_ok(&backup.identity) {
                return Err(unsafe_rollback(
                    "The interrupted lock backup is not one authenticated canonical lock",
                ));
            }
            Some((path, backup))
        }
        None => None,
    };
    recheck_root(snapshot)?;
    let mut cleanup_residue = false;
    if let Some((path, stage)) = &stage
        && !remove_owned_file(committed, path, stage)
    {
        if current.is_some() && matches_owned_file(path, stage) {
            cleanup_residue = true;
        } else {
            return Err(unsafe_rollback(
                "The interrupted lock stage changed before recovery",
            ));
        }
    }
    if let Some((path, backup)) = &backup {
        if current.is_none() {
            restore_backup(committed, root, path, backup)?;
        } else if !remove_owned_file(committed, path, backup) {
            if matches_owned_file(path, backup) {
                cleanup_residue = true;
            } else {
                return Err(unsafe_rollback(
                    "The authenticated completed-publication backup changed during retirement",
                ));
            }
        }
    }
    if !cleanup_residue && !scan_transaction_residues(root)?.is_empty() {
        return Err(unsafe_rollback(
            "Interrupted project-lock residue remained after authenticated recovery",
        ));
    }
    if let Some(current) = &current {
        let after = read_handle(&lock_path, desired.len() as u64)?;
        if !linked_match(current, &after) {
            return Err(unsafe_rollback(
                "The completed erden.lock changed during transaction recovery",
            ));
        }
    }
    recheck_root(snapshot)?;
    Ok(if cleanup_residue {
        LockCleanup::CleanupResidueRetained
    } else {
        LockCleanup::Clean
    })
}

/// `movePreviousToBackup`.
fn move_previous_to_backup(
    committed: &Committed,
    root: &str,
    backup_path: &str,
    previous: &AuthenticatedFile,
) -> LockOutcome<AuthenticatedFile> {
    let lock_path = posix::join(&[root, LOCK_NAME]);
    if !matches_file(&lock_path, previous) {
        return Err(unsafe_rollback(
            "The previous erden.lock changed before backup",
        ));
    }
    if lstat_or_null(backup_path)?.is_some() {
        return Err(unsafe_rollback(
            "A backup target appeared before the lock transaction",
        ));
    }
    if let Err(error) = committed.hard_link(&lock_path, backup_path)
        && !matches_owned_file(backup_path, previous)
    {
        if lstat_or_null(backup_path)?.is_some() {
            return Err(unsafe_rollback(
                "A foreign backup entry blocked the lock transaction",
            ));
        }
        return Err(error.into());
    }
    let linked = read_handle(backup_path, lock_limits::MAX_BYTES as u64)?;
    if !linked_match(previous, &linked) {
        return Err(unsafe_rollback(
            "The previous lock backup is not identity-bound to erden.lock",
        ));
    }
    if let Err(error) = committed.remove_file(&lock_path) {
        let Some(current) = lstat_or_null(&lock_path)? else {
            return read_handle(backup_path, lock_limits::MAX_BYTES as u64);
        };
        if same_identity(&previous.identity, &current)
            && matches_owned_file(backup_path, &linked)
            && remove_owned_file(committed, backup_path, &linked)
        {
            return Err(error.into());
        }
        return Err(unsafe_rollback(
            "The previous erden.lock backup move has an ambiguous result",
        ));
    }
    read_handle(backup_path, lock_limits::MAX_BYTES as u64)
}

/// `publishStage`: the final file and whether the stage was left behind.
fn publish_stage(
    committed: &Committed,
    root: &str,
    stage_path: &str,
    stage: &AuthenticatedFile,
) -> LockOutcome<(AuthenticatedFile, bool)> {
    let lock_path = posix::join(&[root, LOCK_NAME]);
    if !matches_file(stage_path, stage) {
        return Err(unsafe_rollback(
            "The staged erden.lock changed before publication",
        ));
    }
    if assert_canonical_entry(root, LOCK_NAME, false)? {
        return Err(unsafe_rollback(
            "A foreign erden.lock appeared before publication",
        ));
    }
    if let Err(error) = committed.hard_link(stage_path, &lock_path)
        && !matches_owned_file(&lock_path, stage)
    {
        if lstat_or_null(&lock_path)?.is_some() {
            return Err(unsafe_rollback(
                "A foreign erden.lock blocked atomic publication",
            ));
        }
        return Err(error.into());
    }
    if !matches_owned_file(&lock_path, stage) {
        return Err(unsafe_rollback(
            "The published erden.lock is not the authenticated stage inode",
        ));
    }
    let cleanup_residue = !remove_owned_file(committed, stage_path, stage);
    let final_file = read_handle(&lock_path, stage.bytes.len() as u64)?;
    if !linked_match(stage, &final_file) {
        return Err(unsafe_rollback(
            "The final erden.lock identity or bytes changed during publication",
        ));
    }
    Ok((final_file, cleanup_residue))
}

/// `WriteProjectLockInput`.
#[derive(Debug, Clone)]
pub struct WriteProjectLockInput {
    pub project: InspectProjectLockInput,
    pub lock: LockfileV1,
}

/// `ProjectLockWriteResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectLockWriteResult {
    /// `true` for `written`, `false` for `hit`.
    pub written: bool,
    pub cleanup: LockCleanup,
    pub bytes: usize,
    pub sha256: String,
}

impl ProjectLockWriteResult {
    pub fn status(&self) -> &'static str {
        if self.written { "written" } else { "hit" }
    }
}

/// `ProjectLockService.write`; `token` is the filesystem port's transaction-token source.
pub fn write_project_lock(
    committed: &Committed,
    input: &WriteProjectLockInput,
    token: &mut dyn FnMut() -> String,
) -> Result<ProjectLockWriteResult, ProjectLockError> {
    write(committed, input, token).map_err(LockFail::into_error)
}

fn write(
    committed: &Committed,
    input: &WriteProjectLockInput,
    token: &mut dyn FnMut() -> String,
) -> LockOutcome<ProjectLockWriteResult> {
    use sha2::{Digest, Sha256};
    let other = |_| LockFail::Other(None);
    let lock = crate::contracts::lock::decode_lockfile_value(input.lock.clone()).map_err(other)?;
    decode_lock_toolchain(&input.project.toolchain).map_err(other)?;
    let reasons = check_lock_consistency(&input.project.manifest, &input.project.toolchain, &lock)
        .map_err(other)?;
    if !reasons.is_empty() {
        return Err(coded_err(
            ProjectLockErrorCode::InvalidInput,
            "The supplied lock does not match the project manifest and current toolchain",
        ));
    }
    let bytes = serialize_lockfile(&lock).map_err(other)?.into_bytes();
    let sha256: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let (root, snapshot) = snapshot_root(&input.project.project_root)?;
    let lock_path = posix::join(&[root.as_str(), LOCK_NAME]);
    let recovery_cleanup = recover_transaction_residues(committed, &root, &snapshot, &bytes)?;
    let exact_exists = assert_canonical_entry(&root, LOCK_NAME, false)?;
    let initial_previous = if exact_exists {
        Some(read_handle(&lock_path, lock_limits::MAX_BYTES as u64)?)
    } else {
        None
    };
    if exact_exists {
        match inspect(&input.project) {
            Ok(ProjectLockInspection::Available {
                canonical_bytes, ..
            }) if canonical_bytes == bytes
                && initial_previous
                    .as_ref()
                    .is_some_and(|previous| matches_file(&lock_path, previous)) =>
            {
                return Ok(ProjectLockWriteResult {
                    written: false,
                    cleanup: recovery_cleanup,
                    bytes: bytes.len(),
                    sha256,
                });
            }
            Ok(_) => {}
            Err(LockFail::Coded(error)) if error.code != ProjectLockErrorCode::RootUnavailable => {}
            Err(error) => return Err(error),
        }
    }
    let token = token();
    if !is_token(&token) {
        return Err(coded_err(
            ProjectLockErrorCode::IoFailure,
            "The filesystem did not provide a safe lock transaction token",
        ));
    }
    let stage_name = format!(".erden.lock.stage-{token}");
    let backup_name = format!(".erden.lock.backup-{token}");
    let stage_path = posix::join(&[root.as_str(), &stage_name]);
    let backup_path = posix::join(&[root.as_str(), &backup_name]);
    for name in [&stage_name, &backup_name] {
        if assert_canonical_entry(&root, name, false)? {
            return Err(unsafe_rollback(
                "A lock transaction residue blocks safe publication",
            ));
        }
    }
    let mut state = WriteState::default();
    let result = write_transaction(
        committed,
        &root,
        &snapshot,
        &bytes,
        exact_exists,
        initial_previous,
        (&stage_name, &stage_path, &backup_path),
        &mut state,
    );
    match result {
        Ok(cleanup_residue) => Ok(ProjectLockWriteResult {
            written: true,
            cleanup: if cleanup_residue || recovery_cleanup == LockCleanup::CleanupResidueRetained {
                LockCleanup::CleanupResidueRetained
            } else {
                LockCleanup::Clean
            },
            bytes: bytes.len(),
            sha256,
        }),
        Err(cause) => {
            let mut unsafe_state = matches!(
                &cause,
                LockFail::Coded(error) if error.code == ProjectLockErrorCode::RollbackUnsafe
            );
            if let Some(published) = &state.published {
                if !remove_owned_file(committed, &lock_path, published) {
                    unsafe_state = true;
                }
            } else if let Some(stage) = &state.stage
                && lstat_or_null(&stage_path)?.is_some()
                && !remove_owned_file(committed, &stage_path, stage)
            {
                unsafe_state = true;
            }
            if let Some(previous) = state.moved_previous.as_ref() {
                let current = lstat_or_null(&lock_path).ok().flatten();
                if current.is_some()
                    || restore_backup(committed, &root, &backup_path, previous).is_err()
                {
                    unsafe_state = true;
                }
            }
            if unsafe_state {
                return Err(unsafe_rollback(
                    "The lock transaction retained inert evidence because rollback could not be authenticated",
                ));
            }
            Err(cause)
        }
    }
}

#[derive(Default)]
struct WriteState {
    stage: Option<AuthenticatedFile>,
    /// The backup, once the previous lock was moved to it.
    moved_previous: Option<AuthenticatedFile>,
    /// The final lock, once the stage was published and the transaction committed.
    published: Option<AuthenticatedFile>,
}

/// The guarded part of `writePromise` (its `try` block); returns whether cleanup left residue.
#[allow(clippy::too_many_arguments)]
fn write_transaction(
    committed: &Committed,
    root: &str,
    snapshot: &LockRootSnapshot,
    bytes: &[u8],
    exact_exists: bool,
    initial_previous: Option<AuthenticatedFile>,
    (stage_name, stage_path, backup_path): (&str, &str, &str),
    state: &mut WriteState,
) -> LockOutcome<bool> {
    let lock_path = posix::join(&[root, LOCK_NAME]);
    scan_transaction_residues(root)?;
    let stage = write_handle(committed, stage_path, bytes)?;
    state.stage = Some(stage.clone());
    scan_transaction_residues(root)?;
    if assert_canonical_entry(root, LOCK_NAME, false)? != exact_exists {
        return Err(unsafe_rollback(
            "The initial erden.lock presence changed during staging",
        ));
    }
    let mut previous = None;
    if let Some(initial) = initial_previous {
        if !matches_file(&lock_path, &initial) {
            return Err(unsafe_rollback(
                "The initial erden.lock identity changed during staging",
            ));
        }
        previous = Some(initial);
    }
    recheck_root(snapshot)?;
    assert_canonical_entry(root, stage_name, true)?;
    if exact_exists {
        assert_canonical_entry(root, LOCK_NAME, true)?;
    }
    if let Some(initial) = previous {
        let moved = move_previous_to_backup(committed, root, backup_path, &initial)?;
        state.moved_previous = Some(moved);
    }
    scan_transaction_residues(root)?;
    recheck_root(snapshot)?;
    if let Some(moved) = &state.moved_previous
        && !matches_file(backup_path, moved)
    {
        return Err(unsafe_rollback(
            "The authenticated lock backup changed before publication",
        ));
    }
    if assert_canonical_entry(root, LOCK_NAME, false)? {
        return Err(unsafe_rollback(
            "An unrecognized erden.lock appeared before publication",
        ));
    }
    if !matches_file(stage_path, &stage) {
        return Err(unsafe_rollback(
            "The staged lock changed at the publication boundary",
        ));
    }
    scan_transaction_residues(root)?;
    let (published, mut cleanup_residue) = publish_stage(committed, root, stage_path, &stage)?;
    state.published = Some(published.clone());
    scan_transaction_residues(root)?;
    assert_canonical_entry(root, LOCK_NAME, true)?;
    recheck_root(snapshot)?;
    if !matches_file(&lock_path, &published) {
        return Err(unsafe_rollback(
            "The final erden.lock changed during final root validation",
        ));
    }
    if let Some(moved) = &state.moved_previous
        && !remove_owned_file(committed, backup_path, moved)
    {
        cleanup_residue = true;
    }
    scan_transaction_residues(root)?;
    assert_canonical_entry(root, LOCK_NAME, true)?;
    recheck_root(snapshot)?;
    if !matches_file(&lock_path, &published) {
        return Err(unsafe_rollback(
            "The final erden.lock changed during transaction cleanup",
        ));
    }
    Ok(cleanup_residue)
}

#[cfg(test)]
#[allow(clippy::disallowed_methods)]
pub(crate) mod tests {
    /// The tests write fixtures with the standard library, and pass this token to the APIs that take one.
    const COMMITTED: crate::commit::Committed = crate::commit::commit();

    use std::cell::RefCell;
    use std::os::unix::fs::PermissionsExt;

    use super::{InspectProjectLockInput, WriteProjectLockInput, write_project_lock};
    use crate::contracts::lock::consistency::{ManifestLockProjection, make_empty_lockfile};
    use crate::contracts::lock::{LockToolRequirement, LockToolchain};

    type Hook = Box<dyn Fn(&str)>;

    thread_local! {
        static AFTER_SYNC: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }

    /// Runs the test's hook between the stage's sync and its chmod: the window a symlink swap would use.
    pub(crate) fn after_stage_sync(path: &str) {
        AFTER_SYNC.with(|hook| {
            if let Some(hook) = hook.borrow().as_ref() {
                hook(path);
            }
        });
    }

    pub(crate) fn set_after_stage_sync(hook: Option<Hook>) {
        AFTER_SYNC.with(|slot| *slot.borrow_mut() = hook);
    }

    pub(crate) fn scratch(name: &str) -> std::path::PathBuf {
        let base =
            std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, std::path::PathBuf::from);
        let directory = base.join(format!("erden-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("scratch");
        directory
    }

    pub(crate) fn toolchain() -> LockToolchain {
        LockToolchain {
            validator: LockToolRequirement {
                version: "1.0.0".to_owned(),
                sha256: "a".repeat(64),
            },
            reasoner: LockToolRequirement {
                version: "1.0.0".to_owned(),
                sha256: "b".repeat(64),
            },
        }
    }

    /// A symlink swapped in for the stage after its bytes are written must not have its target's mode changed, and
    /// the write must fail without publishing.
    #[test]
    fn stage_swap_leaves_the_symlink_target_alone() {
        let directory = scratch("lock-swap");
        let project = directory.join("project");
        std::fs::create_dir(&project).expect("project");
        let outside = directory.join("outside");
        std::fs::write(&outside, "private\n").expect("outside");
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o600)).expect("mode");
        let manifest = ManifestLockProjection {
            canonical_iri: "https://example.test/root".to_owned(),
            alias: "@example/root".to_owned(),
            registry: None,
            dependencies: Vec::new(),
        };
        let lock = make_empty_lockfile(&manifest, &toolchain()).expect("lock");
        let target = outside.to_string_lossy().into_owned();
        set_after_stage_sync(Some(Box::new(move |path: &str| {
            std::fs::remove_file(path).expect("unlink stage");
            std::os::unix::fs::symlink(&target, path).expect("symlink");
        })));
        let result = write_project_lock(
            &COMMITTED,
            &WriteProjectLockInput {
                project: InspectProjectLockInput {
                    project_root: project.to_string_lossy().into_owned(),
                    manifest,
                    toolchain: toolchain(),
                },
                lock,
            },
            &mut || "tttttttttttttttt".to_owned(),
        );
        set_after_stage_sync(None);
        assert!(result.is_err(), "a swapped stage must not publish");
        let mode = std::fs::metadata(&outside)
            .expect("outside")
            .permissions()
            .mode()
            & 0o7777;
        assert_eq!(mode, 0o600, "the symlink target's mode changed");
        assert!(!project.join("erden.lock").exists());
        let _ = std::fs::remove_dir_all(&directory);
    }
}
