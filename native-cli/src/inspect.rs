//! The project-state inspection `nativeGateProject` (packages/project/src/check/native-gate.ts) runs before the native
//! gate, ported from packages/project/src/project-dependency-state/operation.ts: manifest discovery, the ancestor and
//! real-path checks of the project root, transaction residues, canonical entry names, the authenticated reads of the
//! manifest and lock with their 0644 modes, the manifest and the canonical, current lock, and the final rechecks.
//!
//! Every function returns None where the TypeScript inspection throws or reports the project as unsupported, and also
//! wherever this port does not decide exactly: a non-ASCII name the Unicode case folding of `portableKey` would have
//! to see, a manifest outside `manifest::accepted`. None hands the command to the Node.js CLI, which decides.

use std::fs::{self, File, Metadata};
use std::io::Read;
use std::os::unix::fs::MetadataExt;

use crate::contracts::manifest;
use crate::paths;

const MANIFEST_FILENAMES: [&str; 5] = [
    "erden.config.json",
    "erden.config.jsonc",
    "erden.config.yml",
    "erden.config.yaml",
    "erden.config.toml",
];
const EXPLICIT_EXTENSIONS: [&str; 5] = [".json", ".jsonc", ".yml", ".yaml", ".toml"];
/// The only manifest the native gate reads.
pub const NATIVE_GATE_MANIFEST: &str = "erden.config.json";
const LOCK_NAME: &str = "erden.lock";
const ACTIVE_MARKER_NAME: &str = ".erden.dependencies.transaction.json";
const TRANSACTION_PREFIX: &str = ".erden.dependencies.";
const MAX_ROOT_ENTRIES: usize = 100_000;
const MAX_ROOT_NAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
/// `LOCKFILE_LIMITS.maxBytes`.
const MAX_LOCK_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Directory,
}

/// `Identity` of operation.ts: what `sameSnapshot` compares.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity {
    dev: u64,
    ino: u64,
    mode: u32,
    size: u64,
    mtime_ns: i128,
    ctime_ns: i128,
    kind: Kind,
}

fn identity(meta: &Metadata) -> Option<Identity> {
    let file_type = meta.file_type();
    let kind = if file_type.is_file() {
        Kind::File
    } else if file_type.is_dir() {
        Kind::Directory
    } else {
        return None;
    };
    Some(Identity {
        dev: meta.dev(),
        ino: meta.ino(),
        mode: meta.mode(),
        size: meta.size(),
        mtime_ns: i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec()),
        ctime_ns: i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec()),
        kind,
    })
}

/// `sameNode`: the same device, inode and kind.
fn same_node(expected: &Identity, actual: &Metadata) -> bool {
    let kind = if actual.file_type().is_file() {
        Some(Kind::File)
    } else if actual.file_type().is_dir() {
        Some(Kind::Directory)
    } else {
        None
    };
    expected.dev == actual.dev() && expected.ino == actual.ino() && Some(expected.kind) == kind
}

/// `portableKey` of a name, decided only for ASCII: for ASCII text NFC changes nothing and the case round trip is
/// ASCII lower case. Characters outside ASCII can fold onto ASCII ones (U+212A to `k`, U+017F to `s`), so they are
/// not decided here.
fn portable_key(name: &str) -> Option<String> {
    name.is_ascii().then(|| name.to_ascii_lowercase())
}

/// `readDirectory`: every entry name, within the closed bounds. A name that is not UTF-8 is not decided here.
fn read_directory(path: &str) -> Option<Vec<String>> {
    let mut names = Vec::new();
    let mut bytes = 0usize;
    for entry in fs::read_dir(path).ok()? {
        let name = entry.ok()?.file_name().into_string().ok()?;
        if names.len() >= MAX_ROOT_ENTRIES {
            return None;
        }
        bytes += name.len();
        if bytes > MAX_ROOT_NAME_BYTES {
            return None;
        }
        names.push(name);
    }
    Some(names)
}

/// The chain of directories from `/` to a project root, and the root's real-path key, as `snapshotRoot` records them.
struct RootSnapshot {
    chain: Vec<(String, Identity)>,
    real_path_key: String,
}

/// `snapshotRoot`: every ancestor of `path`, and the path itself, is a directory and not a symbolic link, and its real
/// path has the same portable key as the path.
fn snapshot_root(path: &str) -> Option<(String, RootSnapshot)> {
    if !path.starts_with('/') || path.contains('\0') {
        return None;
    }
    let path = paths::normalize(path);
    let mut chain = Vec::new();
    let root_meta = fs::symlink_metadata("/").ok()?;
    if !root_meta.is_dir() {
        return None;
    }
    chain.push(("/".to_owned(), identity(&root_meta)?));
    let mut current = String::from("/");
    for part in path.split('/').filter(|part| !part.is_empty()) {
        current = paths::join(&current, part);
        let meta = fs::symlink_metadata(&current).ok()?;
        if !meta.is_dir() {
            return None;
        }
        chain.push((current.clone(), identity(&meta)?));
    }
    let key = portable_key(&path)?;
    let real = fs::canonicalize(&path)
        .ok()?
        .into_os_string()
        .into_string()
        .ok()?;
    let real_key = portable_key(&paths::normalize(&real))?;
    if real_key != key {
        return None;
    }
    Some((
        path,
        RootSnapshot {
            chain,
            real_path_key: real_key,
        },
    ))
}

/// `recheckRoot`: the chain is still the same directories, and the real path has not moved.
fn recheck_root(snapshot: &RootSnapshot) -> Option<()> {
    for (path, expected) in &snapshot.chain {
        let meta = fs::symlink_metadata(path).ok()?;
        if !meta.is_dir() || !same_node(expected, &meta) {
            return None;
        }
    }
    let (root, _) = snapshot.chain.last()?;
    let real = fs::canonicalize(root)
        .ok()?
        .into_os_string()
        .into_string()
        .ok()?;
    (portable_key(&paths::normalize(&real))? == snapshot.real_path_key).then_some(())
}

/// `assertCanonicalEntry`: whether `expected` is in `root`, spelled exactly and once among the names with its
/// portable key. Missing when required is a refusal.
fn canonical_entry(root: &str, expected: &str, required: bool) -> Option<bool> {
    let expected_key = portable_key(expected)?;
    let mut found = false;
    for name in read_directory(root)? {
        if portable_key(&name)? != expected_key {
            continue;
        }
        if name != expected || found {
            return None;
        }
        found = true;
    }
    if required && !found {
        return None;
    }
    Some(found)
}

/// `assertNoResidues`: no transaction marker and no `.erden.dependencies.*` entry, in any spelling.
fn no_residues(root: &str) -> Option<()> {
    let marker = portable_key(ACTIVE_MARKER_NAME)?;
    let prefix = portable_key(TRANSACTION_PREFIX)?;
    for name in read_directory(root)? {
        let key = portable_key(&name)?;
        if key == marker || key.starts_with(&prefix) {
            return None;
        }
    }
    Some(())
}

struct AuthenticatedFile {
    identity: Identity,
    bytes: Vec<u8>,
}

/// `readFile`: a regular file, not a symbolic link, within its byte bound, read through one descriptor that is the
/// same node, and unchanged (`sameSnapshot`, by descriptor and by path) after the read.
fn read_file(path: &str, maximum: u64) -> Option<AuthenticatedFile> {
    let before = fs::symlink_metadata(path).ok()?;
    if !before.file_type().is_file() {
        return None;
    }
    let expected = identity(&before)?;
    if expected.size > maximum {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let opened = file.metadata().ok()?;
    if !same_node(&expected, &opened) || opened.size() > maximum {
        return None;
    }
    let size = usize::try_from(opened.size()).ok()?;
    let mut bytes = vec![0u8; size];
    file.read_exact(&mut bytes).ok()?;
    let after_handle = identity(&file.metadata().ok()?)?;
    let after_path = identity(&fs::symlink_metadata(path).ok()?)?;
    if after_handle != expected || after_path != expected {
        return None;
    }
    Some(AuthenticatedFile {
        identity: expected,
        bytes,
    })
}

/// `matchesFile`: the file reads again as the same snapshot and the same bytes.
fn matches_file(path: &str, expected: &AuthenticatedFile, maximum: u64) -> bool {
    read_file(path, maximum).is_some_and(|actual| {
        actual.identity == expected.identity && actual.bytes == expected.bytes
    })
}

/// `initialDirectory`: the nearest existing path at or above `from`, or its parent when it is not a directory (a
/// symbolic link is not one, since this is `lstat`). Any error but a missing path is a refusal.
fn initial_directory(from: &str) -> Option<String> {
    let mut current = paths::normalize(from);
    loop {
        match fs::symlink_metadata(&current) {
            Ok(meta) => {
                return Some(if meta.is_dir() {
                    current
                } else {
                    paths::dirname(&current).to_owned()
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
        let parent = paths::dirname(&current).to_owned();
        if parent == current {
            return Some(current);
        }
        current = parent;
    }
}

struct Location {
    project_root: String,
    manifest_name: String,
}

/// `discoverLocation`: the explicit manifest (`--config`), or the nearest directory at or above `from` that holds
/// exactly one recognized manifest name, spelled canonically.
fn discover(from: &str, explicit: Option<&str>) -> Option<Location> {
    if let Some(file_path) = explicit {
        let file_path = paths::normalize(file_path);
        let manifest_name = paths::basename(&file_path).to_owned();
        if !EXPLICIT_EXTENSIONS
            .iter()
            .any(|extension| manifest_name.ends_with(extension))
        {
            return None;
        }
        let (path, _) = snapshot_root(paths::dirname(&file_path))?;
        canonical_entry(&path, &manifest_name, true)?;
        return Some(Location {
            project_root: path,
            manifest_name,
        });
    }
    let mut directory = initial_directory(from)?;
    loop {
        let mut candidates = Vec::new();
        for name in read_directory(&directory)? {
            let key = portable_key(&name)?;
            let Some(recognized) = MANIFEST_FILENAMES.iter().find(|known| **known == key) else {
                continue;
            };
            if name != *recognized {
                return None;
            }
            candidates.push(name);
        }
        if candidates.len() > 1 {
            return None;
        }
        if let Some(candidate) = candidates.pop() {
            let (path, _) = snapshot_root(&directory)?;
            canonical_entry(&path, &candidate, true)?;
            return Some(Location {
                project_root: path,
                manifest_name: candidate,
            });
        }
        let parent = paths::dirname(&directory).to_owned();
        if parent == directory {
            return None;
        }
        directory = parent;
    }
}

/// The 0644 mode the inspection requires of the manifest and the lock.
fn canonical_mode(file: &AuthenticatedFile) -> bool {
    file.identity.mode & 0o7777 == 0o644
}

/// A project the native gate checks.
#[derive(Debug, PartialEq, Eq)]
pub struct Project {
    pub root: String,
    /// The manifest's `futureFlags.nativeGate`, when it sets it.
    pub native_gate: Option<bool>,
}

/// `nativeGateProject`: the project the native gate checks, or None when the TypeScript inspection would refuse the
/// project or find it unsupported (another manifest name, a missing or stale lock, dependencies), or when this port
/// does not decide it. `from` is the resolved project directory (or the working directory) and `explicit` the resolved
/// `--config`, both absolute.
pub fn native_gate_project(from: &str, explicit: Option<&str>) -> Option<Project> {
    if from.contains('\0') || explicit.is_some_and(|path| path.contains('\0')) {
        return None;
    }
    let location = discover(from, explicit)?;
    if location.manifest_name != NATIVE_GATE_MANIFEST {
        return None;
    }
    let (root, snapshot) = snapshot_root(&location.project_root)?;
    no_residues(&root)?;
    canonical_entry(&root, &location.manifest_name, true)?;
    let manifest_path = paths::join(&root, &location.manifest_name);
    let manifest_file = read_file(&manifest_path, MAX_MANIFEST_BYTES)?;
    if !canonical_mode(&manifest_file) {
        return None;
    }
    let identity = manifest::accepted(&manifest_file.bytes, crate::CLI_VERSION)?;
    if !canonical_entry(&root, LOCK_NAME, false)? {
        return None;
    }
    let lock_path = paths::join(&root, LOCK_NAME);
    let lock_file = read_file(&lock_path, MAX_LOCK_BYTES)?;
    if !canonical_mode(&lock_file)
        || lock_file.bytes != crate::contracts::lock::empty_lock(&identity)
    {
        return None;
    }
    no_residues(&root)?;
    canonical_entry(&root, &location.manifest_name, true)?;
    canonical_entry(&root, LOCK_NAME, true)?;
    recheck_root(&snapshot)?;
    if !matches_file(&manifest_path, &manifest_file, MAX_MANIFEST_BYTES)
        || !matches_file(&lock_path, &lock_file, MAX_LOCK_BYTES)
    {
        return None;
    }
    recheck_root(&snapshot)?;
    no_residues(&root)?;
    Some(Project {
        root,
        native_gate: identity.native_gate,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::{Path, PathBuf};

    use super::native_gate_project;

    fn scratch(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "erden-front-inspect-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        fs::canonicalize(root).unwrap()
    }

    fn fixture(into: &Path) {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bench/latency/fixtures/pass");
        fs::create_dir_all(into).unwrap();
        for entry in fs::read_dir(source).unwrap() {
            let entry = entry.unwrap();
            let target = into.join(entry.file_name());
            fs::copy(entry.path(), &target).unwrap();
            fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        }
    }

    fn text(path: &Path) -> String {
        path.to_str().unwrap().to_owned()
    }

    #[test]
    fn takes_the_bench_project_and_refuses_what_the_inspection_refuses() {
        let root = scratch("cases");
        let project = root.join("project");
        fixture(&project);
        let expected = Some(super::Project {
            root: text(&project),
            native_gate: None,
        });
        assert_eq!(native_gate_project(&text(&project), None), expected);
        // From a directory below the project, and from a path that does not exist yet.
        fs::create_dir(project.join("sub")).unwrap();
        assert_eq!(
            native_gate_project(&text(&project.join("sub")), None),
            expected
        );
        assert_eq!(
            native_gate_project(&text(&project.join("sub/none/deeper")), None),
            expected
        );
        assert_eq!(
            native_gate_project(
                &text(&root),
                Some(&text(&project.join("erden.config.json")))
            ),
            expected
        );
        // Another manifest name, through --config.
        assert_eq!(
            native_gate_project(&text(&root), Some(&text(&project.join("other.json")))),
            None
        );
        // A 0664 manifest, then a 0600 lock.
        fs::set_permissions(
            project.join("erden.config.json"),
            fs::Permissions::from_mode(0o664),
        )
        .unwrap();
        assert_eq!(native_gate_project(&text(&project), None), None);
        fs::set_permissions(
            project.join("erden.config.json"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        fs::set_permissions(
            project.join("erden.lock"),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        assert_eq!(native_gate_project(&text(&project), None), None);
        fs::set_permissions(
            project.join("erden.lock"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        // A transaction residue, in any letter case.
        fs::write(project.join(".Erden.Dependencies.lock.stage-x"), b"").unwrap();
        assert_eq!(native_gate_project(&text(&project), None), None);
        fs::remove_file(project.join(".Erden.Dependencies.lock.stage-x")).unwrap();
        // A second manifest name, and a non-canonical spelling of the lock.
        fs::write(project.join("erden.config.yaml"), b"").unwrap();
        assert_eq!(native_gate_project(&text(&project), None), None);
        fs::remove_file(project.join("erden.config.yaml")).unwrap();
        fs::rename(project.join("erden.lock"), project.join("Erden.lock")).unwrap();
        assert_eq!(native_gate_project(&text(&project), None), None);
        fs::rename(project.join("Erden.lock"), project.join("erden.lock")).unwrap();
        // A stale lock.
        let lock = fs::read_to_string(project.join("erden.lock")).unwrap();
        fs::write(project.join("erden.lock"), lock.replace("1.0.0", "1.0.1")).unwrap();
        assert_eq!(native_gate_project(&text(&project), None), None);
        fs::write(project.join("erden.lock"), lock).unwrap();
        // A symbolic link on the way to the project.
        symlink(&project, root.join("link")).unwrap();
        assert_eq!(native_gate_project(&text(&root.join("link")), None), None);
        assert_eq!(native_gate_project(&text(&project), None), expected);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn special_files_are_not_identities() {
        assert!(super::identity(&fs::metadata("/dev/null").unwrap()).is_none());
    }
}
