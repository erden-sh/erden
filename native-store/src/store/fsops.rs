//! The filesystem primitives of store/operation.ts: identities, bounded directory reads, root snapshots, verified file
//! reads and closures. Each keeps the TypeScript's checks and their order, since which check fails first decides the
//! error a caller reports.

use crate::commit::Committed;
use crate::store::error::Descriptor;
use std::collections::HashMap;
use std::fs::{self, File, Metadata};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use super::error::{Cause, StoreError, StoreErrorCode};
use crate::js::{compare_utf16, sha256_hex};
use crate::node_path::posix;

/// `LOCAL_PACKAGE_STORE_LIMITS`.
pub mod limits {
    pub const MAX_INSTALL_ENTRIES: usize = 250_000;
    pub const MAX_DIRECTORY_ENTRIES: usize = 100_000;
    pub const MAX_TRAVERSAL_NAME_BYTES: usize = 64 * 1024 * 1024;
    pub const MAX_REGISTRATIONS: usize = 16_384;
    pub const MAX_STORE_OBJECTS: usize = 100_000;
}

/// A failure inside an operation: a coded store error, an I/O error (kept for its errno), or one of the TypeScript's
/// plain `Error`s. Callers that catch everything turn the last two into `STORE_IO_FAILURE`.
#[derive(Debug)]
pub enum Fail {
    Store(StoreError),
    Io(io::Error),
    Plain(&'static str),
    /// A coded error of another module (the package format's codec and path rules), thrown through as it is.
    Foreign(Cause),
}

impl From<StoreError> for Fail {
    fn from(error: StoreError) -> Self {
        Fail::Store(error)
    }
}

impl From<io::Error> for Fail {
    fn from(error: io::Error) -> Self {
        Fail::Io(error)
    }
}

impl Fail {
    pub fn is_not_found(&self) -> bool {
        matches!(self, Fail::Io(error) if error.kind() == io::ErrorKind::NotFound)
    }

    /// This failure and the errors below it, as the cause chain of an error that wraps it.
    pub fn chain(&self) -> Vec<Cause> {
        match self {
            Fail::Store(error) => error.chain(),
            Fail::Io(error) => vec![Cause::io(error)],
            Fail::Plain(message) => vec![Cause::new("", *message)],
            Fail::Foreign(cause) => vec![cause.clone()],
        }
    }

    /// A coded store failure with `cause` below it (the TypeScript's third constructor argument); any other failure
    /// is returned as it is.
    pub fn caused_by(self, cause: &Fail) -> Fail {
        match self {
            Fail::Store(error) => Fail::Store(error.caused_by(cause.chain())),
            other => other,
        }
    }

    /// `storeError`.
    pub fn into_store_error(self) -> StoreError {
        match self {
            Fail::Store(error) => error,
            _ => StoreError::new(
                StoreErrorCode::StoreIoFailure,
                "The local package store operation could not complete",
            )
            .caused_by(self.chain()),
        }
    }
}

/// A coded error of another module, as the TypeScript throws it through.
pub fn foreign(code: impl Into<String>, message: impl Into<String>) -> Fail {
    Fail::Foreign(Cause::new(code, message))
}

/// `new LocalPackageStoreError(code, message, cause)`.
pub fn store_fail_caused(code: StoreErrorCode, message: &str, cause: &Fail) -> Fail {
    Fail::Store(StoreError::new(code, message).caused_by(cause.chain()))
}

pub type Outcome<T> = Result<T, Fail>;

pub fn store_fail(code: StoreErrorCode, message: &str) -> Fail {
    Fail::Store(StoreError::new(code, message))
}

pub fn plain<T>(message: &'static str) -> Outcome<T> {
    Err(Fail::Plain(message))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Directory,
    File,
}

/// `FileIdentity`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    pub dev: u64,
    pub ino: u64,
    pub mode: u32,
    pub size: u64,
    pub mtime_ns: i128,
    pub ctime_ns: i128,
    pub kind: Kind,
}

fn kind_of(meta: &Metadata) -> Option<Kind> {
    let file_type = meta.file_type();
    if file_type.is_dir() {
        Some(Kind::Directory)
    } else if file_type.is_file() {
        Some(Kind::File)
    } else {
        None
    }
}

pub fn mtime_ns(meta: &Metadata) -> i128 {
    i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec())
}

pub fn ctime_ns(meta: &Metadata) -> i128 {
    i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec())
}

/// `identity`.
pub fn identity(meta: &Metadata) -> Outcome<Identity> {
    let Some(kind) = kind_of(meta) else {
        return Err(store_fail(
            StoreErrorCode::StoreRepairRequired,
            "A store entry is not a regular file or directory",
        ));
    };
    Ok(Identity {
        dev: meta.dev(),
        ino: meta.ino(),
        mode: meta.mode(),
        size: meta.size(),
        mtime_ns: mtime_ns(meta),
        ctime_ns: ctime_ns(meta),
        kind,
    })
}

/// `sameIdentity`.
pub fn same_identity(left: &Identity, meta: &Metadata) -> bool {
    left.dev == meta.dev() && left.ino == meta.ino() && Some(left.kind) == kind_of(meta)
}

/// `sameSnapshot`.
pub fn same_snapshot(left: &Identity, right: &Identity) -> bool {
    left == right
}

pub fn physical_mode(meta: &Metadata) -> u32 {
    meta.mode() & 0o7777
}

/// The store's mode policy: POSIX modes are enforced except on Windows.
#[derive(Debug, Clone, Copy)]
pub struct Ops {
    pub enforce_posix_modes: bool,
}

impl Default for Ops {
    fn default() -> Self {
        Self {
            enforce_posix_modes: !cfg!(windows),
        }
    }
}

impl Ops {
    /// `modeMatches`.
    pub fn mode_matches(&self, meta: &Metadata, expected: u32) -> bool {
        !self.enforce_posix_modes || physical_mode(meta) == expected
    }

    /// `directoryModeMatches`.
    pub fn directory_mode_matches(&self, meta: &Metadata, install: bool) -> bool {
        if install {
            self.mode_matches(meta, 0o755) || self.mode_matches(meta, 0o555)
        } else {
            self.mode_matches(meta, 0o555)
        }
    }

    /// `readOnlyInstallDirectory`.
    pub fn read_only_install_directory(&self, meta: &Metadata) -> bool {
        self.enforce_posix_modes && physical_mode(meta) == 0o555
    }
}

pub fn lstat(path: &str) -> Outcome<Metadata> {
    Ok(fs::symlink_metadata(path)?)
}

/// `lstatOrNull`.
pub fn lstat_or_null(path: &str) -> Outcome<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Fail::Io(error)),
    }
}

/// `chmodOwned`: sets the mode of an entry this operation created or authenticated, through a handle. The path is
/// opened without following a final symlink (`O_NOFOLLOW`; `O_NONBLOCK` so a FIFO swapped in cannot block), and the
/// mode changes only when the open handle is the entry `expected` names. A path-based chmod would follow a symlink
/// swapped in for the entry and change a file outside the store or the project.
///
/// Opening needs read permission, so an entry without it fails here (EACCES) where a path-based chmod would not:
/// the store never makes an entry unreadable, so only a tampered entry can be one, and that stops the operation.
pub fn chmod_owned(
    committed: &Committed,
    path: &str,
    mode: u32,
    expected: &Identity,
) -> Outcome<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let handle = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)?;
    if !same_identity(expected, &handle.fstat()?) {
        return plain("an owned entry changed before its mode was set");
    }
    handle.fchmod(committed, mode)?;
    Ok(())
}

/// `portableNameKey`.
pub fn portable_name_key(value: &str) -> String {
    erden_package_format::contract::portable_path_collision_key(value)
}

/// `DirectoryBudget`.
#[derive(Debug, Clone, Copy)]
pub struct Budget {
    pub entries: usize,
    pub name_bytes: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            entries: limits::MAX_DIRECTORY_ENTRIES,
            name_bytes: limits::MAX_TRAVERSAL_NAME_BYTES,
        }
    }
}

/// `readDirectoryBounded`: names in the directory's own order (as `opendir` yields them).
pub fn read_directory_bounded(path: &str, budget: &mut Budget) -> Outcome<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if budget.entries == 0 {
            return plain("directory entry bound");
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let bytes = name.len();
        if bytes == 0 || bytes > budget.name_bytes {
            return plain("directory name byte bound");
        }
        budget.entries -= 1;
        budget.name_bytes -= bytes;
        names.push(name);
    }
    Ok(names)
}

pub fn read_directory(path: &str) -> Outcome<Vec<String>> {
    read_directory_bounded(path, &mut Budget::default())
}

pub fn sorted(mut names: Vec<String>) -> Vec<String> {
    names.sort_by(|left, right| compare_utf16(left, right));
    names
}

/// `assertNoPortableSibling`.
pub fn assert_no_portable_sibling(
    parent: &str,
    name: &str,
    allow_exact: bool,
    code: StoreErrorCode,
) -> Outcome<()> {
    let entries = read_directory(parent)?;
    let wanted = portable_name_key(name);
    let mut exact_found = false;
    for entry in entries {
        if portable_name_key(&entry) != wanted {
            continue;
        }
        if allow_exact && entry == name {
            exact_found = true;
            continue;
        }
        return Err(store_fail(
            code,
            "A portable filesystem-name collision blocks the store operation",
        ));
    }
    if allow_exact && !exact_found {
        return Err(store_fail(
            code,
            "The canonical filesystem entry disappeared during the store operation",
        ));
    }
    Ok(())
}

pub fn join(parent: &str, name: &str) -> String {
    posix::join(&[parent, name])
}

fn ancestors(target: &str) -> Vec<String> {
    let absolute = posix::resolve(&[target]).unwrap_or_else(|| target.to_owned());
    let mut out = Vec::new();
    let mut current = "/".to_owned();
    for part in absolute.split('/').filter(|part| !part.is_empty()) {
        current = join(&current, part);
        out.push(current.clone());
    }
    out
}

/// `assertNoSymlinkAncestors`.
pub fn assert_no_symlink_ancestors(target: &str) -> Outcome<()> {
    for current in ancestors(target) {
        let Some(meta) = lstat_or_null(&current)? else {
            break;
        };
        if meta.file_type().is_symlink() {
            return Err(store_fail(
                StoreErrorCode::StoreRootUnavailable,
                "A symbolic or reparse-point ancestor blocks the store operation",
            ));
        }
    }
    Ok(())
}

/// `DirectoryRootSnapshot`.
#[derive(Debug, Clone)]
pub struct RootSnapshot {
    pub target: Identity,
    pub chain: Vec<(String, Identity)>,
}

/// `snapshotDirectoryRoot`.
pub fn snapshot_directory_root(
    ops: &Ops,
    path: &str,
    code: StoreErrorCode,
    expected_mode: Option<u32>,
) -> Outcome<RootSnapshot> {
    assert_no_symlink_ancestors(path)?;
    let meta = lstat(path)?;
    if !meta.is_dir()
        || meta.file_type().is_symlink()
        || expected_mode.is_some_and(|mode| !ops.mode_matches(&meta, mode))
    {
        return Err(store_fail(
            code,
            "An operation root is not one regular directory",
        ));
    }
    let mut chain = vec![("/".to_owned(), identity(&lstat("/")?)?)];
    for current in ancestors(path) {
        let ancestor = lstat(&current)?;
        if !ancestor.is_dir() || ancestor.file_type().is_symlink() {
            return Err(store_fail(
                code,
                "An operation root ancestor is not one regular directory",
            ));
        }
        let captured = identity(&ancestor)?;
        chain.push((current, captured));
    }
    Ok(RootSnapshot {
        target: identity(&meta)?,
        chain,
    })
}

/// `recheckDirectoryRoot`.
pub fn recheck_directory_root(path: &str, expected: &RootSnapshot) -> Outcome<()> {
    for (ancestor, captured) in &expected.chain {
        let meta = lstat(ancestor)?;
        if !same_identity(captured, &meta) || captured.mode != meta.mode() {
            return Err(store_fail(
                StoreErrorCode::StoreRootUnavailable,
                "An operation root or ancestor changed during the transaction",
            ));
        }
    }
    let target = lstat(path)?;
    if !same_identity(&expected.target, &target) || expected.target.mode != target.mode() {
        return Err(store_fail(
            StoreErrorCode::StoreRootUnavailable,
            "An operation root changed during the transaction",
        ));
    }
    Ok(())
}

/// `safeJoin`.
pub fn safe_join(root: &str, logical: &str) -> Outcome<String> {
    let mut parts = vec![root];
    parts.extend(logical.split('/'));
    let target = posix::resolve(&parts).unwrap_or_default();
    let inside = if root == "/" {
        target.len() > 1
    } else {
        target.len() > root.len() + 1
            && target.starts_with(root)
            && target.as_bytes()[root.len()] == b'/'
    };
    if !inside {
        return Err(store_fail(
            StoreErrorCode::StoreRepairRequired,
            "A package marker path escapes its authenticated layer",
        ));
    }
    Ok(target)
}

/// The result of a verified read.
#[derive(Debug)]
pub struct VerifiedRead {
    pub bytes: Vec<u8>,
    pub sha256: String,
    pub meta: Metadata,
}

/// `readHandleBytes`.
fn read_handle_bytes(
    file: &mut File,
    expected_size: Option<u64>,
    maximum: u64,
) -> Outcome<VerifiedRead> {
    let before = file.fstat()?;
    if !before.is_file() {
        return plain("not file");
    }
    let size = before.size();
    if size > maximum || expected_size.is_some_and(|expected| size != expected) {
        return plain("file size");
    }
    let mut bytes = vec![0u8; size as usize];
    let mut offset = 0usize;
    while offset < bytes.len() {
        let end = (offset + 65536).min(bytes.len());
        let read = file.read_some(&mut bytes[offset..end])?;
        if read == 0 {
            return plain("short read");
        }
        offset += read;
    }
    let after = file.fstat()?;
    let captured = identity(&before)?;
    if !same_identity(&captured, &after)
        || before.size() != after.size()
        || before.mode() != after.mode()
    {
        return plain("file changed");
    }
    let sha256 = sha256_hex(&bytes);
    Ok(VerifiedRead {
        bytes,
        sha256,
        meta: after,
    })
}

/// `readFileVerified`.
pub fn read_file_verified(
    path: &str,
    expected_size: Option<u64>,
    maximum: u64,
    expected_identity: Option<&Identity>,
) -> Outcome<VerifiedRead> {
    let before = lstat(path)?;
    if !before.is_file()
        || before.file_type().is_symlink()
        || expected_identity.is_some_and(|expected| !same_identity(expected, &before))
        || before.size() > maximum
    {
        return plain("file path identity or size");
    }
    let mut file = File::open(Path::new(path))?;
    let opened = file.fstat()?;
    let before_identity = identity(&before)?;
    if !same_identity(&before_identity, &opened) {
        return plain("opened a different file");
    }
    let read = read_handle_bytes(&mut file, expected_size, maximum)?;
    let after = lstat(path)?;
    if !same_identity(&before_identity, &after) || !same_identity(&identity(&opened)?, &after) {
        return plain("file path changed");
    }
    Ok(read)
}

/// One entry of a closure: its physical path and identity.
#[derive(Debug, Clone)]
pub struct ClosureEntry {
    pub path: String,
    pub identity: Identity,
}

/// A closure keyed by logical path, in discovery order.
#[derive(Debug, Clone, Default)]
pub struct Closure {
    pub order: Vec<String>,
    pub entries: HashMap<String, ClosureEntry>,
}

impl Closure {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, path: &str) -> Option<&ClosureEntry> {
        self.entries.get(path)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &ClosureEntry)> {
        self.order.iter().map(|path| (path, &self.entries[path]))
    }

    fn insert(&mut self, path: String, entry: ClosureEntry) {
        if self.entries.insert(path.clone(), entry).is_none() {
            self.order.push(path);
        }
    }
}

/// `PACKAGE_CODEC_LIMITS.maxEntries + PACKAGE_CODEC_LIMITS.maxPathDepth + 8`.
pub fn default_closure_maximum() -> usize {
    let limits = erden_package_format::codec::PACKAGE_CODEC_LIMITS;
    (limits.max_entries + limits.max_path_depth + 8) as usize
}

/// `collectClosure`.
pub fn collect_closure(root: &str, maximum: usize) -> Outcome<Closure> {
    let codec = erden_package_format::codec::PACKAGE_CODEC_LIMITS;
    let mut found = Closure::default();
    let mut pending = vec![String::new()];
    let mut budget = Budget {
        entries: maximum.min(limits::MAX_INSTALL_ENTRIES),
        name_bytes: limits::MAX_TRAVERSAL_NAME_BYTES,
    };
    while let Some(logical_parent) = pending.pop() {
        let physical_parent = if logical_parent.is_empty() {
            root.to_owned()
        } else {
            safe_join(root, &logical_parent)?
        };
        let names = sorted(read_directory_bounded(&physical_parent, &mut budget)?);
        let mut portable = std::collections::HashSet::new();
        for name in names {
            if !portable.insert(portable_name_key(&name)) {
                return plain("portable closure collision");
            }
            let logical = if logical_parent.is_empty() {
                name
            } else {
                format!("{logical_parent}/{name}")
            };
            if logical.split('/').count() as u64 > codec.max_path_depth + 4 {
                return plain("closure depth bound");
            }
            let physical = safe_join(root, &logical)?;
            let meta = lstat(&physical)?;
            if meta.file_type().is_symlink() {
                return plain("symlink closure");
            }
            let captured = identity(&meta)?;
            found.insert(
                logical.clone(),
                ClosureEntry {
                    path: physical,
                    identity: captured,
                },
            );
            if found.len() > maximum {
                return plain("closure entry bound");
            }
            if captured.kind == Kind::Directory {
                pending.push(logical);
            }
        }
    }
    Ok(found)
}

/// `sameClosure`.
pub fn same_closure(left: &Closure, right: &Closure) -> bool {
    left.len() == right.len()
        && left.iter().all(|(path, entry)| {
            right
                .get(path)
                .is_some_and(|current| same_snapshot(&current.identity, &entry.identity))
        })
}

#[cfg(test)]
#[allow(clippy::disallowed_methods)]
mod tests {
    /// The tests write fixtures with the standard library, and pass this token to the APIs that take one.
    const COMMITTED: crate::commit::Committed = crate::commit::commit();

    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn scratch(name: &str) -> String {
        let base = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".to_owned());
        let path = format!("{base}/erden-store-chmod-{name}-{}", std::process::id());
        let _ = std::fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("scratch");
        path
    }

    fn mode_of(path: &str) -> u32 {
        fs::symlink_metadata(path)
            .expect("lstat")
            .permissions()
            .mode()
            & 0o7777
    }

    #[test]
    fn chmod_owned_changes_the_entry_it_was_given() {
        let root = scratch("plain");
        let file = format!("{root}/file");
        fs::write(&file, b"x").expect("write");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).expect("mode");
        let expected = identity(&lstat(&file).expect("lstat")).expect("identity");
        chmod_owned(&COMMITTED, &file, 0o444, &expected).expect("chmod");
        assert_eq!(mode_of(&file), 0o444);
        chmod_owned(
            &COMMITTED,
            &root,
            0o700,
            &identity(&lstat(&root).expect("lstat")).expect("identity"),
        )
        .expect("chmod directory");
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn chmod_owned_never_follows_a_swapped_in_symlink() {
        let root = scratch("symlink");
        let outside = format!("{root}-outside");
        fs::write(&outside, b"victim").expect("outside");
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o600)).expect("mode");
        for kind in ["file", "directory"] {
            let entry = format!("{root}/{kind}");
            if kind == "file" {
                fs::write(&entry, b"x").expect("write");
            } else {
                fs::create_dir(&entry).expect("mkdir");
            }
            let expected = identity(&lstat(&entry).expect("lstat")).expect("identity");
            // The swap: the entry moves away and a symlink to a file outside takes its name.
            std::fs::rename(&entry, format!("{entry}.moved")).expect("move");
            symlink(&outside, &entry).expect("symlink");
            assert!(chmod_owned(&COMMITTED, &entry, 0o444, &expected).is_err());
            assert_eq!(mode_of(&outside), 0o600);
        }
        std::fs::remove_dir_all(&root).expect("cleanup");
        std::fs::remove_file(&outside).expect("cleanup");
    }

    #[test]
    fn chmod_owned_refuses_another_entry_under_the_same_name() {
        let root = scratch("replaced");
        let entry = format!("{root}/directory");
        fs::create_dir(&entry).expect("mkdir");
        let expected = identity(&lstat(&entry).expect("lstat")).expect("identity");
        std::fs::rename(&entry, format!("{entry}.moved")).expect("move");
        fs::create_dir(&entry).expect("replacement");
        fs::set_permissions(&entry, fs::Permissions::from_mode(0o700)).expect("mode");
        assert!(chmod_owned(&COMMITTED, &entry, 0o555, &expected).is_err());
        assert_eq!(mode_of(&entry), 0o700);
        std::fs::remove_dir_all(&root).expect("cleanup");
    }
}
