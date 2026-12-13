//! packages/project/src/project-dependency-state: discovering the project manifest and reading it together with
//! `erden.lock` as one authenticated revision (`inspect`), and rechecking that revision later (`recheck`). The
//! transactional `write` and crash `recover` are in [`write`].

pub mod write;

use crate::store::error::Syscall;
use std::fs::{File, Metadata};
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;

use crate::contracts::lock::consistency::{ManifestLockProjection, check_lock_consistency};
use crate::contracts::lock::model::limits as lock_limits;
use crate::contracts::lock::{
    LockToolchain, decode_lock_toolchain, parse_lockfile, serialize_lockfile,
};
use crate::contracts::manifest::rules::{
    MANIFEST_FILENAMES, manifest_format_for_explicit_filename,
};
use crate::contracts::manifest::{
    LoadedManifestV1, ManifestSerializationFormat, ManifestV1, parse_manifest_text,
};
use crate::js::compare_utf16;
use crate::node_path::posix;
use crate::project_lock::{EntryKind, LOCK_NAME, LockIdentity, ProjectLockInspection};
use crate::store::error::Cause;
use crate::store::fsops::{ctime_ns, mtime_ns, portable_name_key};

pub const ACTIVE_MARKER_NAME: &str = ".erden.dependencies.transaction.json";
pub const TRANSACTION_PREFIX: &str = ".erden.dependencies.";
const MAX_ROOT_ENTRIES: usize = 100_000;
const MAX_ROOT_NAME_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;

/// `ProjectDependencyStateErrorCode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateErrorCode {
    InvalidInput,
    ManifestUnavailable,
    LockInvalid,
    TransactionPresent,
    StaleRevision,
    IoFailure,
    RollbackUnsafe,
}

impl StateErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidInput => "PROJECT_DEPENDENCY_STATE_INVALID_INPUT",
            Self::ManifestUnavailable => "PROJECT_DEPENDENCY_STATE_MANIFEST_UNAVAILABLE",
            Self::LockInvalid => "PROJECT_DEPENDENCY_STATE_LOCK_INVALID",
            Self::TransactionPresent => "PROJECT_DEPENDENCY_STATE_TRANSACTION_PRESENT",
            Self::StaleRevision => "PROJECT_DEPENDENCY_STATE_STALE_REVISION",
            Self::IoFailure => "PROJECT_DEPENDENCY_STATE_IO_FAILURE",
            Self::RollbackUnsafe => "PROJECT_DEPENDENCY_STATE_ROLLBACK_UNSAFE",
        }
    }
}

/// `ProjectDependencyStateError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateError {
    pub code: StateErrorCode,
    pub message: String,
    /// The errors below it (`cause`), outermost first.
    pub causes: Vec<Cause>,
}

impl StateError {
    /// This error and the errors below it, as the cause chain of an error that wraps it.
    pub fn chain(&self) -> Vec<Cause> {
        let mut chain = vec![Cause::new(self.code.as_str(), self.message.clone())];
        chain.extend(self.causes.iter().cloned());
        chain
    }
}

/// A coded failure, or anything else (an I/O error), which `stateError` turns into `IO_FAILURE`.
#[derive(Debug)]
pub enum StateFail {
    Coded(StateError),
    Other(Option<io::Error>),
}

impl From<io::Error> for StateFail {
    fn from(error: io::Error) -> Self {
        StateFail::Other(Some(error))
    }
}

impl StateFail {
    pub fn is_not_found(&self) -> bool {
        matches!(self, StateFail::Other(Some(error)) if error.kind() == io::ErrorKind::NotFound)
    }

    /// This failure and the errors below it, as the cause chain of an error that wraps it: an I/O error is a
    /// Node.js system error, anything else a plain `Error`.
    pub fn chain(&self) -> Vec<Cause> {
        match self {
            StateFail::Coded(error) => error.chain(),
            StateFail::Other(Some(error)) => vec![Cause::io(error)],
            StateFail::Other(None) => vec![Cause::new("", "")],
        }
    }

    /// A coded failure with `cause` below it; any other failure is returned as it is.
    pub fn caused_by(self, cause: &StateFail) -> StateFail {
        self.with_causes(cause.chain())
    }

    /// A coded failure with the errors `causes` below it; any other failure is returned as it is.
    pub fn with_causes(self, causes: Vec<Cause>) -> StateFail {
        match self {
            StateFail::Coded(mut error) => {
                error.causes = causes;
                StateFail::Coded(error)
            }
            other => other,
        }
    }

    /// `stateError`.
    pub fn into_error(self) -> StateError {
        match self {
            StateFail::Coded(error) => error,
            other => StateError {
                code: StateErrorCode::IoFailure,
                message: "The project dependency state operation could not complete".to_owned(),
                causes: other.chain(),
            },
        }
    }

    pub fn code(&self) -> Option<StateErrorCode> {
        match self {
            StateFail::Coded(error) => Some(error.code),
            StateFail::Other(_) => None,
        }
    }
}

pub type StateOutcome<T> = Result<T, StateFail>;

pub fn fail(code: StateErrorCode, message: &str) -> StateFail {
    StateFail::Coded(StateError {
        code,
        message: message.to_owned(),
        causes: Vec::new(),
    })
}

/// The kind of document a read concerns (`DocumentKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentKind {
    Manifest,
    Lock,
    Marker,
}

impl DocumentKind {
    fn name(self) -> &'static str {
        match self {
            Self::Manifest => "manifest",
            Self::Lock => "lock",
            Self::Marker => "marker",
        }
    }

    fn unavailable(self) -> StateErrorCode {
        if self == Self::Manifest {
            StateErrorCode::ManifestUnavailable
        } else {
            StateErrorCode::LockInvalid
        }
    }
}

pub fn identity(meta: &Metadata) -> StateOutcome<LockIdentity> {
    let kind = if meta.is_file() {
        EntryKind::File
    } else if meta.is_dir() {
        EntryKind::Directory
    } else {
        return Err(fail(
            StateErrorCode::IoFailure,
            "A project dependency state path is not a regular filesystem entry",
        ));
    };
    Ok(LockIdentity {
        dev: meta.dev(),
        ino: meta.ino(),
        mode: meta.mode(),
        size: meta.size(),
        mtime_ns: mtime_ns(meta),
        ctime_ns: ctime_ns(meta),
        kind,
    })
}

/// `sameNode`.
pub fn same_node(expected: &LockIdentity, actual: &Metadata) -> bool {
    let kind = if actual.is_file() {
        Some(EntryKind::File)
    } else if actual.is_dir() {
        Some(EntryKind::Directory)
    } else {
        None
    };
    expected.dev == actual.dev() && expected.ino == actual.ino() && Some(expected.kind) == kind
}

/// `sameOwnedSnapshot`: everything but the change time.
pub fn same_owned_snapshot(expected: &LockIdentity, actual: &LockIdentity) -> bool {
    expected.dev == actual.dev
        && expected.ino == actual.ino
        && expected.mode == actual.mode
        && expected.size == actual.size
        && expected.mtime_ns == actual.mtime_ns
        && expected.kind == actual.kind
}

pub fn lstat(path: &str) -> StateOutcome<Metadata> {
    Ok(std::fs::symlink_metadata(path)?)
}

pub fn lstat_or_null(path: &str) -> StateOutcome<Option<Metadata>> {
    match lstat(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(error) if error.is_not_found() => Ok(None),
        Err(error) => Err(error),
    }
}

/// `readDirectory`: the names in UTF-16 code-unit order.
pub fn read_directory(path: &str) -> StateOutcome<Vec<String>> {
    let mut names = Vec::new();
    let mut name_bytes = 0usize;
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        if names.len() >= MAX_ROOT_ENTRIES {
            return Err(fail(
                StateErrorCode::IoFailure,
                "The project root exceeds the closed directory-entry bound",
            ));
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        name_bytes += name.len();
        if name_bytes > MAX_ROOT_NAME_BYTES {
            return Err(fail(
                StateErrorCode::IoFailure,
                "The project root exceeds the closed directory-name bound",
            ));
        }
        names.push(name);
    }
    names.sort_by(|left, right| compare_utf16(left, right));
    Ok(names)
}

/// `RootSnapshot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateRootSnapshot {
    pub root: LockIdentity,
    pub chain: Vec<(String, LockIdentity)>,
    pub real_path_key: String,
}

fn real_path_key(path: &str) -> StateOutcome<String> {
    let real = std::fs::canonicalize(path)?;
    let text = real.to_string_lossy().into_owned();
    Ok(portable_name_key(
        &posix::resolve(&[text.as_str()]).unwrap_or(text),
    ))
}

/// `snapshotRoot`.
pub fn snapshot_root(value: &str) -> StateOutcome<(String, StateRootSnapshot)> {
    if value.is_empty() || !value.starts_with('/') || value.contains('\0') {
        return Err(fail(
            StateErrorCode::InvalidInput,
            "The project root must be one absolute filesystem path",
        ));
    }
    let path = posix::resolve(&[value]).unwrap_or_else(|| value.to_owned());
    let root_meta = lstat("/")?;
    if !root_meta.is_dir() || root_meta.file_type().is_symlink() {
        return Err(fail(
            StateErrorCode::ManifestUnavailable,
            "The filesystem root is not one regular directory",
        ));
    }
    let mut chain = vec![("/".to_owned(), identity(&root_meta)?)];
    let mut current = "/".to_owned();
    for part in path.split('/').filter(|part| !part.is_empty()) {
        current = posix::join(&[current.as_str(), part]);
        let meta = lstat(&current)?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(fail(
                StateErrorCode::ManifestUnavailable,
                "A symbolic, reparse, or non-directory project ancestor is not allowed",
            ));
        }
        chain.push((current.clone(), identity(&meta)?));
    }
    let root = chain.last().map(|(_, identity)| *identity).ok_or_else(|| {
        fail(
            StateErrorCode::ManifestUnavailable,
            "The project root could not be authenticated",
        )
    })?;
    let key = real_path_key(&path)?;
    if key != portable_name_key(&path) {
        return Err(fail(
            StateErrorCode::ManifestUnavailable,
            "A symbolic or reparse project-root spelling is not allowed",
        ));
    }
    Ok((
        path,
        StateRootSnapshot {
            root,
            chain,
            real_path_key: key,
        },
    ))
}

/// `recheckRoot`.
pub fn recheck_root(snapshot: &StateRootSnapshot) -> StateOutcome<()> {
    for (path, captured) in &snapshot.chain {
        let meta = lstat(path)?;
        if !meta.is_dir() || meta.file_type().is_symlink() || !same_node(captured, &meta) {
            return Err(fail(
                StateErrorCode::StaleRevision,
                "The authenticated project root changed during the dependency state operation",
            ));
        }
    }
    let Some((root_path, _)) = snapshot.chain.last() else {
        return Err(fail(
            StateErrorCode::StaleRevision,
            "The authenticated project root is unavailable",
        ));
    };
    if real_path_key(root_path)? != snapshot.real_path_key {
        return Err(fail(
            StateErrorCode::StaleRevision,
            "The authenticated project root target changed during the dependency state operation",
        ));
    }
    Ok(())
}

/// `assertCanonicalEntry`.
pub fn assert_canonical_entry(root: &str, expected: &str, required: bool) -> StateOutcome<bool> {
    let expected_key = portable_name_key(expected);
    let mut found = false;
    for name in read_directory(root)? {
        if portable_name_key(&name) != expected_key {
            continue;
        }
        if name != expected || found {
            return Err(fail(
                StateErrorCode::TransactionPresent,
                "A portable filesystem-name collision makes project dependency state ambiguous",
            ));
        }
        found = true;
    }
    if required && !found {
        return Err(fail(
            StateErrorCode::StaleRevision,
            "A canonical project dependency state entry changed during the operation",
        ));
    }
    Ok(found)
}

/// `AuthenticatedFile`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateFile {
    pub identity: LockIdentity,
    pub bytes: Vec<u8>,
}

/// `readFile`.
pub fn read_file(path: &str, maximum: u64, kind: DocumentKind) -> StateOutcome<StateFile> {
    let name = kind.name();
    let before = lstat(path)?;
    if !before.is_file() || before.file_type().is_symlink() {
        return Err(fail(
            kind.unavailable(),
            &format!("The project {name} is not a regular file"),
        ));
    }
    let expected = identity(&before)?;
    if expected.size > maximum {
        return Err(fail(
            kind.unavailable(),
            &format!("The project {name} exceeds its closed byte bound"),
        ));
    }
    let mut file = File::open(path)?;
    let opened = file.metadata().syscall("fstat")?;
    if !same_node(&expected, &opened) || opened.size() > maximum {
        return Err(fail(
            StateErrorCode::StaleRevision,
            &format!("The project {name} changed before it could be read"),
        ));
    }
    let mut bytes = vec![0u8; opened.size() as usize];
    let mut offset = 0;
    while offset < bytes.len() {
        let read = file.read(&mut bytes[offset..]).syscall("read")?;
        if read == 0 {
            return Err(fail(
                StateErrorCode::IoFailure,
                &format!("The project {name} could not be read completely"),
            ));
        }
        offset += read;
    }
    let after_handle = identity(&file.metadata().syscall("fstat")?)?;
    let after_path = identity(&lstat(path)?)?;
    if expected != after_handle || expected != after_path {
        return Err(fail(
            StateErrorCode::StaleRevision,
            &format!("The project {name} changed while it was being read"),
        ));
    }
    Ok(StateFile {
        identity: expected,
        bytes,
    })
}

/// `matchesFile`.
pub fn matches_file(path: &str, expected: &StateFile, maximum: u64, kind: DocumentKind) -> bool {
    read_file(path, maximum, kind)
        .is_ok_and(|actual| actual.identity == expected.identity && actual.bytes == expected.bytes)
}

/// `matchesOwnedFile`.
pub fn matches_owned_file(
    path: &str,
    expected: &StateFile,
    maximum: u64,
    kind: DocumentKind,
) -> bool {
    read_file(path, maximum, kind).is_ok_and(|actual| {
        same_owned_snapshot(&expected.identity, &actual.identity) && actual.bytes == expected.bytes
    })
}

/// `serializationFormat`.
pub fn serialization_format(filename: &str) -> StateOutcome<ManifestSerializationFormat> {
    Ok(if filename.ends_with(".jsonc") {
        ManifestSerializationFormat::Jsonc
    } else if filename.ends_with(".json") {
        ManifestSerializationFormat::Json
    } else if filename.ends_with(".yml") {
        ManifestSerializationFormat::Yml
    } else if filename.ends_with(".yaml") {
        ManifestSerializationFormat::Yaml
    } else if filename.ends_with(".toml") {
        ManifestSerializationFormat::Toml
    } else {
        return Err(fail(
            StateErrorCode::ManifestUnavailable,
            "The selected manifest format is unsupported",
        ));
    })
}

/// One `.erden.dependencies.<role>.<phase>-<token>` residue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResidueEntry {
    pub name: String,
    pub role: &'static str,
    pub phase: &'static str,
    pub token: String,
}

/// `ResidueScan`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResidueScan {
    pub active_marker: Option<String>,
    pub entries: Vec<ResidueEntry>,
}

pub(crate) fn is_token(value: &str) -> bool {
    (16..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `TRANSACTION_NAME_PATTERN`: role, phase and token of a canonical residue name.
fn parse_transaction_name(name: &str) -> Option<(&'static str, &'static str, String)> {
    let rest = name.strip_prefix(TRANSACTION_PREFIX)?;
    for role in ["marker", "manifest", "lock"] {
        let Some(rest) = rest
            .strip_prefix(role)
            .and_then(|rest| rest.strip_prefix('.'))
        else {
            continue;
        };
        for phase in ["stage", "backup"] {
            if let Some(token) = rest
                .strip_prefix(phase)
                .and_then(|rest| rest.strip_prefix('-'))
                && is_token(token)
            {
                return Some((role, phase, token.to_owned()));
            }
        }
    }
    None
}

/// `scanResidues`.
pub fn scan_residues(root: &str) -> StateOutcome<ResidueScan> {
    let folded_prefix = portable_name_key(TRANSACTION_PREFIX);
    let active_key = portable_name_key(ACTIVE_MARKER_NAME);
    let mut scan = ResidueScan::default();
    for name in read_directory(root)? {
        let folded = portable_name_key(&name);
        if folded == active_key {
            if name != ACTIVE_MARKER_NAME || scan.active_marker.is_some() {
                return Err(fail(
                    StateErrorCode::TransactionPresent,
                    "A noncanonical dependency transaction marker requires explicit repair",
                ));
            }
            scan.active_marker = Some(name);
            continue;
        }
        if !folded.starts_with(&folded_prefix) {
            continue;
        }
        let Some((role, phase, token)) = parse_transaction_name(&name) else {
            return Err(fail(
                StateErrorCode::TransactionPresent,
                "A noncanonical dependency transaction residue requires explicit repair",
            ));
        };
        if role == "marker" && phase != "stage" {
            return Err(fail(
                StateErrorCode::TransactionPresent,
                "A dependency transaction residue has an invalid role",
            ));
        }
        scan.entries.push(ResidueEntry {
            name,
            role,
            phase,
            token,
        });
    }
    Ok(scan)
}

/// `assertNoResidues`.
pub fn assert_no_residues(root: &str) -> StateOutcome<()> {
    let scan = scan_residues(root)?;
    if scan.active_marker.is_some() || !scan.entries.is_empty() {
        return Err(fail(
            StateErrorCode::TransactionPresent,
            "An interrupted project dependency transaction requires writer recovery",
        ));
    }
    Ok(())
}

/// `InspectProjectDependencyStateInput` (with `ManifestDiscoveryOptions`). `cwd` stands in for `process.cwd()` and
/// `tools_version` is the version the manifest's `requires.cli` is checked against.
#[derive(Debug, Clone)]
pub struct InspectStateInput {
    pub from: Option<String>,
    pub explicit_path: Option<String>,
    pub cwd: String,
    pub toolchain: LockToolchain,
    pub tools_version: Option<String>,
}

/// `DiscoveredLocation`.
#[derive(Debug, Clone)]
pub struct DiscoveredLocation {
    pub file_path: String,
    pub project_root: String,
    pub manifest_name: String,
    pub serialization_format: ManifestSerializationFormat,
}

pub(crate) fn resolve_against(cwd: &str, parts: &[&str]) -> String {
    let mut all = vec![cwd];
    all.extend_from_slice(parts);
    posix::resolve(&all).unwrap_or_else(|| "/".to_owned())
}

/// `initialDirectory`.
pub(crate) fn initial_directory(from: &str) -> StateOutcome<String> {
    let mut current = from.to_owned();
    loop {
        if let Some(meta) = lstat_or_null(&current)? {
            return Ok(if meta.is_dir() {
                current
            } else {
                posix::dirname(&current)
            });
        }
        let parent = posix::dirname(&current);
        if parent == current {
            return Ok(current);
        }
        current = parent;
    }
}

/// `recognizedCandidates`.
pub(crate) fn recognized_candidates(names: &[String]) -> StateOutcome<Vec<String>> {
    let mut candidates = Vec::new();
    for name in names {
        let key = portable_name_key(name);
        let Some(recognized) = MANIFEST_FILENAMES
            .iter()
            .find(|candidate| portable_name_key(candidate) == key)
        else {
            continue;
        };
        if name != recognized {
            return Err(fail(
                StateErrorCode::ManifestUnavailable,
                "A portable manifest-name collision makes project selection ambiguous",
            ));
        }
        candidates.push(name.clone());
    }
    if candidates.len() > 1 {
        return Err(fail(
            StateErrorCode::ManifestUnavailable,
            "More than one recognized root manifest makes project selection ambiguous",
        ));
    }
    Ok(candidates)
}

/// `discoverLocation`; `from` is already resolved.
pub(crate) fn discover_location(
    from: &str,
    explicit_path: Option<&str>,
) -> StateOutcome<DiscoveredLocation> {
    if let Some(explicit) = explicit_path {
        let file_path = resolve_against(from, &[explicit]);
        let manifest_name = posix::basename(&file_path);
        if manifest_format_for_explicit_filename(&manifest_name).is_none() {
            return Err(fail(
                StateErrorCode::ManifestUnavailable,
                "The explicit manifest does not use one supported extension",
            ));
        }
        let (path, _) = snapshot_root(&posix::dirname(&file_path))?;
        assert_canonical_entry(&path, &manifest_name, true)?;
        return Ok(DiscoveredLocation {
            file_path: posix::join(&[path.as_str(), &manifest_name]),
            project_root: path,
            serialization_format: serialization_format(&manifest_name)?,
            manifest_name,
        });
    }
    let mut directory = initial_directory(from)?;
    loop {
        let names = read_directory(&directory)?;
        if let Some(candidate) = recognized_candidates(&names)?.into_iter().next() {
            let (path, _) = snapshot_root(&directory)?;
            assert_canonical_entry(&path, &candidate, true)?;
            return Ok(DiscoveredLocation {
                file_path: posix::join(&[path.as_str(), &candidate]),
                project_root: path,
                serialization_format: serialization_format(&candidate)?,
                manifest_name: candidate,
            });
        }
        let parent = posix::dirname(&directory);
        if parent == directory {
            return Err(fail(
                StateErrorCode::ManifestUnavailable,
                "No recognized project manifest was found",
            ));
        }
        directory = parent;
    }
}

/// `decodeManifestBytes`.
pub(crate) fn decode_manifest_bytes(
    file_path: &str,
    bytes: &[u8],
    cwd: &str,
    tools_version: Option<&str>,
) -> StateOutcome<LoadedManifestV1> {
    let text = std::str::from_utf8(bytes).map_err(|_| {
        // Below it: the fatal `TextDecoder`'s error.
        fail(
            StateErrorCode::ManifestUnavailable,
            "The project manifest is not valid UTF-8",
        )
        .with_causes(vec![Cause::new(
            "ERR_ENCODING_INVALID_ENCODED_DATA",
            "The encoded data was not valid for encoding utf-8",
        )])
    })?;
    parse_manifest_text(file_path, text, cwd, tools_version).map_err(|_| {
        fail(
            StateErrorCode::ManifestUnavailable,
            "The project manifest is invalid",
        )
    })
}

/// The manifest fields `checkLockConsistency` reads.
pub fn lock_projection(manifest: &ManifestV1) -> ManifestLockProjection {
    ManifestLockProjection {
        canonical_iri: manifest.canonical_iri.clone(),
        alias: manifest.alias.clone(),
        registry: manifest.registry.clone(),
        dependencies: manifest.dependencies.clone(),
    }
}

/// `lockInspection`.
pub fn lock_inspection(
    project: &LoadedManifestV1,
    toolchain: &LockToolchain,
    source: Option<&StateFile>,
) -> StateOutcome<ProjectLockInspection> {
    let Some(source) = source else {
        return Ok(ProjectLockInspection::Missing);
    };
    let invalid = || {
        fail(
            StateErrorCode::LockInvalid,
            "erden.lock is not one valid canonical v1 lock",
        )
    };
    let lock = parse_lockfile(&source.bytes).map_err(|error| {
        invalid().with_causes(vec![Cause::new(error.code.as_str(), error.message)])
    })?;
    let canonical_bytes = serialize_lockfile(&lock)
        .map_err(|error| {
            invalid().with_causes(vec![Cause::new(error.code.as_str(), error.message)])
        })?
        .into_bytes();
    if source.bytes != canonical_bytes {
        return Err(fail(
            StateErrorCode::LockInvalid,
            "erden.lock is not the exact canonical v1 serialization",
        ));
    }
    let reasons = check_lock_consistency(&lock_projection(&project.manifest), toolchain, &lock)
        .map_err(|_| StateFail::Other(None))?;
    Ok(if reasons.is_empty() {
        ProjectLockInspection::Available {
            lock,
            canonical_bytes,
        }
    } else {
        ProjectLockInspection::Stale {
            lock,
            canonical_bytes,
            reasons,
        }
    })
}

/// `InternalRevision`: the filesystem evidence behind a `ProjectDependencyStateRevision`. Only this module builds one.
#[derive(Debug, Clone)]
pub struct StateRevision {
    pub(crate) root: String,
    pub(crate) root_snapshot: StateRootSnapshot,
    pub(crate) manifest_name: String,
    pub(crate) serialization_format: ManifestSerializationFormat,
    pub(crate) manifest: StateFile,
    pub(crate) project: LoadedManifestV1,
    pub(crate) lock: Option<StateFile>,
    pub(crate) lock_inspection: ProjectLockInspection,
    pub(crate) toolchain: LockToolchain,
    /// The context `decodeManifestBytes` runs in, for a replacement manifest.
    pub(crate) cwd: String,
    pub(crate) tools_version: Option<String>,
}

/// `ProjectDependencyStateInspection`.
#[derive(Debug, Clone)]
pub struct StateInspection {
    pub project: LoadedManifestV1,
    pub manifest_bytes: Vec<u8>,
    pub lock_inspection: ProjectLockInspection,
    pub revision: StateRevision,
}

pub(crate) fn public_inspection(revision: StateRevision) -> StateInspection {
    StateInspection {
        project: revision.project.clone(),
        manifest_bytes: revision.manifest.bytes.clone(),
        lock_inspection: revision.lock_inspection.clone(),
        revision,
    }
}

pub(crate) const MAX_LOCK_BYTES: u64 = lock_limits::MAX_BYTES as u64;

/// `inspectAtLocation`.
pub fn inspect_at_location(
    location: &DiscoveredLocation,
    toolchain: &LockToolchain,
    cwd: &str,
    tools_version: Option<&str>,
) -> StateOutcome<StateInspection> {
    let (root, root_snapshot) = snapshot_root(&location.project_root)?;
    assert_no_residues(&root)?;
    assert_canonical_entry(&root, &location.manifest_name, true)?;
    let manifest_path = posix::join(&[root.as_str(), &location.manifest_name]);
    let manifest = read_file(&manifest_path, MAX_MANIFEST_BYTES, DocumentKind::Manifest)?;
    if manifest.identity.mode & 0o7777 != 0o644 {
        return Err(fail(
            StateErrorCode::ManifestUnavailable,
            "The project manifest does not have exact canonical file mode 0644",
        ));
    }
    let project = decode_manifest_bytes(&manifest_path, &manifest.bytes, cwd, tools_version)?;
    let lock_path = posix::join(&[root.as_str(), LOCK_NAME]);
    let lock = if assert_canonical_entry(&root, LOCK_NAME, false)? {
        Some(read_file(&lock_path, MAX_LOCK_BYTES, DocumentKind::Lock)?)
    } else {
        None
    };
    if let Some(lock) = &lock
        && lock.identity.mode & 0o7777 != 0o644
    {
        return Err(fail(
            StateErrorCode::LockInvalid,
            "erden.lock does not have exact canonical file mode 0644",
        ));
    }
    let inspection = lock_inspection(&project, toolchain, lock.as_ref())?;
    assert_no_residues(&root)?;
    assert_canonical_entry(&root, &location.manifest_name, true)?;
    assert_canonical_entry(&root, LOCK_NAME, lock.is_some())?;
    recheck_root(&root_snapshot)?;
    if !matches_file(
        &manifest_path,
        &manifest,
        MAX_MANIFEST_BYTES,
        DocumentKind::Manifest,
    ) || lock
        .as_ref()
        .is_some_and(|lock| !matches_file(&lock_path, lock, MAX_LOCK_BYTES, DocumentKind::Lock))
    {
        return Err(fail(
            StateErrorCode::StaleRevision,
            "The project dependency state changed during final inspection",
        ));
    }
    if lock.is_none() && assert_canonical_entry(&root, LOCK_NAME, false)? {
        return Err(fail(
            StateErrorCode::StaleRevision,
            "erden.lock appeared during final missing-lock validation",
        ));
    }
    recheck_root(&root_snapshot)?;
    assert_no_residues(&root)?;
    Ok(public_inspection(StateRevision {
        root,
        root_snapshot,
        manifest_name: location.manifest_name.clone(),
        serialization_format: location.serialization_format,
        manifest,
        project,
        lock,
        lock_inspection: inspection,
        toolchain: toolchain.clone(),
        cwd: cwd.to_owned(),
        tools_version: tools_version.map(str::to_owned),
    }))
}

/// `ProjectDependencyStateService.inspect`.
pub fn inspect_project_dependency_state(
    input: &InspectStateInput,
) -> Result<StateInspection, StateError> {
    inspect(input).map_err(StateFail::into_error)
}

fn inspect(input: &InspectStateInput) -> StateOutcome<StateInspection> {
    let invalid = || {
        fail(
            StateErrorCode::InvalidInput,
            "The project dependency state options are invalid",
        )
    };
    let from = input.from.as_deref().unwrap_or(&input.cwd);
    if from.is_empty()
        || from.contains('\0')
        || input
            .explicit_path
            .as_deref()
            .is_some_and(|path| path.is_empty() || path.contains('\0'))
    {
        return Err(invalid());
    }
    let from = resolve_against(&input.cwd, &[from]);
    decode_lock_toolchain(&input.toolchain).map_err(|error| {
        invalid().with_causes(vec![Cause::new(error.code.as_str(), error.message)])
    })?;
    let location = discover_location(&from, input.explicit_path.as_deref())?;
    inspect_at_location(
        &location,
        &input.toolchain,
        &input.cwd,
        input.tools_version.as_deref(),
    )
}

/// `recheckInternal`; `allow_token` admits residues of the caller's own transaction.
pub fn recheck_internal(revision: &StateRevision, allow_token: Option<&str>) -> StateOutcome<()> {
    recheck_root(&revision.root_snapshot)?;
    let scan = scan_residues(&revision.root)?;
    match allow_token {
        None => {
            if scan.active_marker.is_some() || !scan.entries.is_empty() {
                return Err(fail(
                    StateErrorCode::StaleRevision,
                    "A dependency transaction began after the state was inspected",
                ));
            }
        }
        Some(token) => {
            if scan.entries.iter().any(|entry| entry.token != token) {
                return Err(fail(
                    StateErrorCode::RollbackUnsafe,
                    "A concurrent dependency transaction residue is ambiguous",
                ));
            }
        }
    }
    assert_canonical_entry(&revision.root, &revision.manifest_name, true)?;
    assert_canonical_entry(&revision.root, LOCK_NAME, revision.lock.is_some())?;
    let matches = |path: &str, file: &StateFile, maximum: u64, kind: DocumentKind| {
        if allow_token.is_none() {
            matches_file(path, file, maximum, kind)
        } else {
            matches_owned_file(path, file, maximum, kind)
        }
    };
    let manifest_path = posix::join(&[revision.root.as_str(), &revision.manifest_name]);
    let lock_path = posix::join(&[revision.root.as_str(), LOCK_NAME]);
    if !matches(
        &manifest_path,
        &revision.manifest,
        MAX_MANIFEST_BYTES,
        DocumentKind::Manifest,
    ) || revision
        .lock
        .as_ref()
        .is_some_and(|lock| !matches(&lock_path, lock, MAX_LOCK_BYTES, DocumentKind::Lock))
    {
        return Err(fail(
            StateErrorCode::StaleRevision,
            "The project dependency state no longer matches the inspected revision",
        ));
    }
    if revision.lock.is_none() && assert_canonical_entry(&revision.root, LOCK_NAME, false)? {
        return Err(fail(
            StateErrorCode::StaleRevision,
            "erden.lock appeared after the state was inspected",
        ));
    }
    recheck_root(&revision.root_snapshot)
}

/// `ProjectDependencyStateService.recheck`.
pub fn recheck_project_dependency_state(revision: &StateRevision) -> Result<(), StateError> {
    recheck_internal(revision, None).map_err(StateFail::into_error)
}

impl StateRevision {
    pub fn root(&self) -> &str {
        &self.root
    }

    pub fn manifest_name(&self) -> &str {
        &self.manifest_name
    }

    pub fn serialization_format(&self) -> ManifestSerializationFormat {
        self.serialization_format
    }

    pub fn toolchain(&self) -> &LockToolchain {
        &self.toolchain
    }
}

/// The node `ProjectDependencyStateService` as the store-maintenance state port.
pub struct NodeStateInspector {
    /// `process.cwd()`.
    pub cwd: String,
    pub tools_version: Option<String>,
}

impl crate::store_maintenance::ProjectStateInspector for NodeStateInspector {
    type Revision = StateRevision;

    fn inspect(
        &self,
        manifest_path: &str,
        toolchain: &LockToolchain,
    ) -> Result<
        crate::store_maintenance::InspectedProjectState<StateRevision>,
        crate::store_maintenance::ProjectStateFailure,
    > {
        let inspection = inspect_project_dependency_state(&InspectStateInput {
            from: None,
            explicit_path: Some(manifest_path.to_owned()),
            cwd: self.cwd.clone(),
            toolchain: toolchain.clone(),
            tools_version: self.tools_version.clone(),
        })
        .map_err(|error| crate::store_maintenance::ProjectStateFailure {
            code: Some(error.code.as_str().to_owned()),
            chain: error.chain(),
        })?;
        Ok(crate::store_maintenance::InspectedProjectState {
            project_root: inspection.project.project_root.clone(),
            file_path: inspection.project.file_path.clone(),
            canonical_iri: inspection.project.manifest.canonical_iri.clone(),
            alias: inspection.project.manifest.alias.clone(),
            manifest_bytes: inspection.manifest_bytes,
            lock: match inspection.lock_inspection {
                ProjectLockInspection::Available { lock, .. } => Some(lock),
                _ => None,
            },
            revision: inspection.revision,
        })
    }

    fn recheck(
        &self,
        revision: &StateRevision,
    ) -> Result<(), crate::store_maintenance::ProjectStateFailure> {
        recheck_project_dependency_state(revision).map_err(|error| {
            crate::store_maintenance::ProjectStateFailure {
                code: Some(error.code.as_str().to_owned()),
                chain: error.chain(),
            }
        })
    }
}
