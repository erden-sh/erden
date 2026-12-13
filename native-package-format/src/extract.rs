//! `extraction.ts`: transactional filesystem extraction (POSIX).
//!
//! The archive streams into an invocation-owned staging directory beside the destination. Only after the whole
//! archive is trusted does extraction reserve the destination, move the support files in, revalidate the exact tree,
//! and rename the generated manifest last as the publication point. Every created file and directory is bound to its
//! captured `(dev, ino)` identity and exact mode; cleanup removes only what still matches and reports
//! `extraction-rollback-unsafe` otherwise. The sequence of filesystem operations and checks is the TypeScript's, step
//! for step, behind the injectable [`ExtractionOps`] (the `PackageExtractionOperations` of the TypeScript).
//!
//! Not ported: Effect interruption (`AbortSignal`), which has no synchronous counterpart here.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt};

use sha2::{Digest, Sha256};

use crate::codec::{
    ArchiveSink, CodecLimitOverrides, SourceChunk, ValidatedArchive,
    validate_package_archive_stream,
};
use crate::contract::{GENERATED_MANIFEST_PATH, portable_path_collision_key};
use crate::error::{CodecError, ErrorCode};
use crate::js;
use crate::manifest::hex;

/// The parts of a `BigIntStats` extraction reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stat {
    pub dev: u64,
    pub ino: u64,
    /// The full `st_mode`.
    pub mode: u32,
    pub is_file: bool,
    pub is_dir: bool,
    pub is_symlink: bool,
}

impl Stat {
    pub fn from_metadata(metadata: &std::fs::Metadata) -> Stat {
        let file_type = metadata.file_type();
        Stat {
            dev: metadata.dev(),
            ino: metadata.ino(),
            mode: metadata.mode(),
            is_file: file_type.is_file(),
            is_dir: file_type.is_dir(),
            is_symlink: file_type.is_symlink(),
        }
    }
}

/// `PackageExtractionOperations`: every filesystem operation extraction performs, so tests can inject faults.
pub trait ExtractionOps {
    fn lstat(&self, path: &str) -> io::Result<Stat>;
    fn mkdir(&self, path: &str, mode: u32) -> io::Result<()>;
    fn open_read(&self, path: &str) -> io::Result<File>;
    /// `open(path, 'wx', mode)`.
    fn open_exclusive(&self, path: &str, mode: u32) -> io::Result<File>;
    fn fstat(&self, file: &File) -> io::Result<Stat>;
    fn read_at(&self, file: &File, buffer: &mut [u8], position: u64) -> io::Result<usize>;
    fn write(&self, file: &mut File, bytes: &[u8]) -> io::Result<usize>;
    fn sync(&self, file: &File) -> io::Result<()>;
    fn readdir(&self, path: &str) -> io::Result<Vec<String>>;
    fn realpath(&self, path: &str) -> io::Result<String>;
    fn rename(&self, from: &str, to: &str) -> io::Result<()>;
    /// `rm(path, { force: false, recursive: false })` of a file.
    fn rm(&self, path: &str) -> io::Result<()>;
    fn rmdir(&self, path: &str) -> io::Result<()>;
    /// Opens a directory without following a final symlink (`O_DIRECTORY | O_NOFOLLOW`) and stats the open handle, so
    /// a mode is only ever changed through a handle whose identity was checked first. (The TypeScript calls a
    /// path-based `chmod` instead, which follows a symlink swapped in for the directory.)
    fn open_directory(&self, path: &str) -> io::Result<(File, Stat)>;
    /// `fchmod` on an open handle (the TypeScript's `chmod`, counted in the same order).
    fn fchmod(&self, file: &File, mode: u32) -> io::Result<()>;
    fn enforce_posix_modes(&self) -> bool {
        true
    }
    /// A fresh transaction token (`randomUUID`).
    fn token(&self) -> String;
    /// `process.cwd()`, against which a relative destination resolves.
    fn cwd(&self) -> io::Result<String> {
        Ok(std::env::current_dir()?.to_string_lossy().into_owned())
    }
}

/// The real filesystem.
pub struct NodeOps;

impl ExtractionOps for NodeOps {
    fn lstat(&self, path: &str) -> io::Result<Stat> {
        Ok(Stat::from_metadata(&std::fs::symlink_metadata(path)?))
    }
    fn mkdir(&self, path: &str, mode: u32) -> io::Result<()> {
        std::fs::DirBuilder::new().mode(mode).create(path)
    }
    fn open_read(&self, path: &str) -> io::Result<File> {
        File::open(path)
    }
    fn open_exclusive(&self, path: &str, mode: u32) -> io::Result<File> {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(path)
    }
    fn fstat(&self, file: &File) -> io::Result<Stat> {
        Ok(Stat::from_metadata(&file.metadata()?))
    }
    fn read_at(&self, file: &File, buffer: &mut [u8], position: u64) -> io::Result<usize> {
        file.read_at(buffer, position)
    }
    fn write(&self, file: &mut File, bytes: &[u8]) -> io::Result<usize> {
        file.write(bytes)
    }
    fn sync(&self, file: &File) -> io::Result<()> {
        file.sync_all()
    }
    fn readdir(&self, path: &str) -> io::Result<Vec<String>> {
        std::fs::read_dir(path)?
            .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
            .collect()
    }
    fn realpath(&self, path: &str) -> io::Result<String> {
        Ok(std::fs::canonicalize(path)?.to_string_lossy().into_owned())
    }
    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        std::fs::rename(from, to)
    }
    fn rm(&self, path: &str) -> io::Result<()> {
        std::fs::remove_file(path)
    }
    fn rmdir(&self, path: &str) -> io::Result<()> {
        std::fs::remove_dir(path)
    }
    fn open_directory(&self, path: &str) -> io::Result<(File, Stat)> {
        let handle = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        let stats = Stat::from_metadata(&handle.metadata()?);
        Ok((handle, stats))
    }
    fn fchmod(&self, file: &File, mode: u32) -> io::Result<()> {
        file.set_permissions(std::fs::Permissions::from_mode(mode))
    }
    fn token(&self) -> String {
        random_uuid()
    }
}

/// `crypto.randomUUID()`: a version 4 UUID from the kernel's random source.
pub fn random_uuid() -> String {
    let mut bytes = [0u8; 16];
    if File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .is_err()
    {
        // An unsafe token fails the SAFE_TOKEN check and so the extraction, never silently.
        return String::new();
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let h = hex(&bytes);
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

/// A failure inside the transaction: a typed codec error, or a raw filesystem error JavaScript would rethrow as is.
enum Fail {
    Codec(CodecError),
    Raw(io::Error),
}

impl From<CodecError> for Fail {
    fn from(error: CodecError) -> Self {
        Fail::Codec(error)
    }
}

impl From<io::Error> for Fail {
    fn from(error: io::Error) -> Self {
        Fail::Raw(error)
    }
}

type Step<T> = Result<T, Fail>;

fn codec(code: ErrorCode, message: &str) -> Fail {
    Fail::Codec(CodecError::new(code, message))
}

fn codec_cause(code: ErrorCode, message: &str, cause: impl std::fmt::Display) -> Fail {
    Fail::Codec(CodecError::with_cause(code, message, cause))
}

/// `extractionError`: a codec error as is, anything else as `extraction-io` with `message`.
fn extraction_error(error: Fail, message: &str) -> CodecError {
    match error {
        Fail::Codec(error) => error,
        Fail::Raw(error) => CodecError::with_cause(ErrorCode::ExtractionIo, message, error),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IdentityType {
    Directory,
    File,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileIdentity {
    dev: u64,
    ino: u64,
    kind: IdentityType,
}

#[derive(Clone, Debug)]
struct OwnedFile {
    logical_path: String,
    path: String,
    identity: FileIdentity,
    byte_size: u64,
    sha256: String,
    mode: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Created,
    ModeFinalized,
}

#[derive(Clone, Debug)]
struct OwnedDirectory {
    logical_path: String,
    path: String,
    identity: FileIdentity,
    mode: u32,
    phase: Phase,
}

const BUFFER_SIZE: usize = 64 * 1024;

fn is_safe_token(token: &str) -> bool {
    let bytes = token.as_bytes();
    (16..=128).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
}

// ---- POSIX path arithmetic, as Node's `path` module does it on strings. ----

fn normalize_absolute(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    format!("/{}", parts.join("/"))
}

/// `path.resolve(base, ...segments)` for an absolute `base`.
fn resolve(base: &str, segments: &[&str]) -> String {
    let mut joined = base.to_owned();
    for segment in segments {
        if segment.starts_with('/') {
            joined = (*segment).to_owned();
        } else if !segment.is_empty() {
            joined.push('/');
            joined.push_str(segment);
        }
    }
    normalize_absolute(&joined)
}

fn dirname(path: &str) -> &str {
    match path.rfind('/') {
        Some(0) | None => "/",
        Some(index) => &path[..index],
    }
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or("")
}

/// `path.relative(from, to)` for normalized absolute paths.
fn relative(from: &str, to: &str) -> String {
    let from_parts: Vec<&str> = from.split('/').filter(|part| !part.is_empty()).collect();
    let to_parts: Vec<&str> = to.split('/').filter(|part| !part.is_empty()).collect();
    let common = from_parts
        .iter()
        .zip(&to_parts)
        .take_while(|(a, b)| a == b)
        .count();
    let mut parts: Vec<&str> = vec![".."; from_parts.len() - common];
    parts.extend_from_slice(&to_parts[common..]);
    parts.join("/")
}

/// `childOf`.
fn child_of(parent: &str, child: &str) -> bool {
    let fragment = relative(parent, child);
    !fragment.is_empty()
        && !fragment.starts_with('/')
        && fragment != ".."
        && !fragment.starts_with("../")
}

fn portable_name(name: &str) -> String {
    portable_path_collision_key(&js::nfc(name))
}

fn logical_segments(path: &str) -> Vec<&str> {
    path.split('/').collect()
}

fn logical_parent(path: &str) -> String {
    let parts = logical_segments(path);
    if parts.len() == 1 {
        ".".to_owned()
    } else {
        parts[..parts.len() - 1].join("/")
    }
}

fn depth(path: &str) -> usize {
    path.split('/').count()
}

struct Extractor<'o> {
    ops: &'o dyn ExtractionOps,
}

impl Extractor<'_> {
    fn is_missing(error: &io::Error) -> bool {
        error.kind() == io::ErrorKind::NotFound
    }

    /// `classifyRejectedCreation`.
    fn classify_rejected_creation(&self, path: &str, operation_error: io::Error) -> Fail {
        match self.ops.lstat(path) {
            Err(probe) if Self::is_missing(&probe) => Fail::Raw(operation_error),
            Err(_) => codec_cause(
                ErrorCode::ExtractionRollbackUnsafe,
                "An extraction path could not be proven absent after a failed exclusive creation",
                operation_error,
            ),
            Ok(_) => codec_cause(
                ErrorCode::ExtractionRollbackUnsafe,
                "An extraction path appeared without a captured invocation ownership identity",
                operation_error,
            ),
        }
    }

    fn create_exclusive_directory(&self, path: &str, mode: u32) -> Step<()> {
        self.ops
            .mkdir(path, mode)
            .map_err(|error| self.classify_rejected_creation(path, error))
    }

    fn identity_from_stats(stats: &Stat, kind: IdentityType) -> Result<FileIdentity, CodecError> {
        let correct = match kind {
            IdentityType::File => stats.is_file,
            IdentityType::Directory => stats.is_dir,
        };
        if !correct || stats.is_symlink || stats.dev == 0 || stats.ino == 0 {
            return Err(CodecError::new(
                ErrorCode::DestinationUnsafe,
                "The filesystem cannot provide safe extraction ownership identity",
            ));
        }
        Ok(FileIdentity {
            dev: stats.dev,
            ino: stats.ino,
            kind,
        })
    }

    fn permission_bits(stats: &Stat) -> u32 {
        stats.mode & 0o7777
    }

    fn path_has_mode_identity(&self, path: &str, expected: &FileIdentity, mode: u32) -> bool {
        let Ok(stats) = self.ops.lstat(path) else {
            return false;
        };
        match Self::identity_from_stats(&stats, expected.kind) {
            Ok(identity) => {
                identity == *expected
                    && (!self.ops.enforce_posix_modes() || Self::permission_bits(&stats) == mode)
            }
            Err(_) => false,
        }
    }

    fn capture_created_directory(&self, path: &str, logical_path: &str) -> Step<OwnedDirectory> {
        let bound = self
            .ops
            .lstat(path)
            .map_err(|error| error.to_string())
            .and_then(|stats| {
                Self::identity_from_stats(&stats, IdentityType::Directory)
                    .map(|identity| (identity, Self::permission_bits(&stats)))
                    .map_err(|error| error.message)
            });
        match bound {
            Ok((identity, mode)) => Ok(OwnedDirectory {
                logical_path: logical_path.to_owned(),
                path: path.to_owned(),
                identity,
                mode,
                phase: Phase::Created,
            }),
            Err(cause) => Err(codec_cause(
                ErrorCode::ExtractionRollbackUnsafe,
                "A created extraction directory could not be bound to this invocation",
                cause,
            )),
        }
    }

    fn finalize_owned_directory_mode(&self, directory: &mut OwnedDirectory, mode: u32) -> Step<()> {
        // The mode changes only through a handle bound to the captured identity: a directory swapped for a symlink or
        // another directory is never touched, and the identity check below rejects it.
        let chmod_error = match self.ops.open_directory(&directory.path) {
            Ok((handle, stats)) => match Self::identity_from_stats(&stats, IdentityType::Directory)
            {
                Ok(identity) if identity == directory.identity => {
                    self.ops.fchmod(&handle, mode).err()
                }
                _ => Some(io::Error::other(
                    "the opened directory is not the created one",
                )),
            },
            Err(error) => Some(error),
        };
        let stats = self
            .ops
            .lstat(&directory.path)
            .map_err(|error| error.to_string())
            .and_then(
                |stats| match Self::identity_from_stats(&stats, IdentityType::Directory) {
                    Ok(identity) if identity == directory.identity => Ok(stats),
                    Ok(_) => Err("identity changed".to_owned()),
                    Err(error) => Err(error.message),
                },
            );
        let stats = stats.map_err(|cause| {
            codec_cause(
                ErrorCode::ExtractionRollbackUnsafe,
                "A created extraction directory changed before its mode was finalized",
                cause,
            )
        })?;
        directory.mode = Self::permission_bits(&stats);
        if let Some(error) = chmod_error {
            return Err(codec_cause(
                ErrorCode::ExtractionIo,
                "A created extraction directory mode could not be finalized",
                error,
            ));
        }
        if self.ops.enforce_posix_modes() && directory.mode != mode {
            return Err(codec(
                ErrorCode::ExtractionIo,
                "A created extraction directory did not retain its exact mode",
            ));
        }
        directory.mode = mode;
        directory.phase = Phase::ModeFinalized;
        Ok(())
    }

    fn path_has_finalized_directory(&self, directory: &OwnedDirectory) -> bool {
        directory.phase == Phase::ModeFinalized
            && self.path_has_mode_identity(&directory.path, &directory.identity, directory.mode)
    }

    fn path_has_identity(&self, path: &str, expected: &FileIdentity) -> bool {
        match self.ops.lstat(path) {
            Ok(stats) => Self::identity_from_stats(&stats, expected.kind)
                .is_ok_and(|identity| identity == *expected),
            Err(_) => false,
        }
    }

    fn hash_open_file(&self, handle: &File) -> io::Result<(u64, String)> {
        let mut hash = Sha256::new();
        let mut buffer = vec![0u8; BUFFER_SIZE];
        let mut position: u64 = 0;
        loop {
            let read = self.ops.read_at(handle, &mut buffer, position)?;
            if read == 0 {
                break;
            }
            hash.update(&buffer[..read]);
            position += read as u64;
        }
        Ok((position, hex(&hash.finalize())))
    }

    fn matches_owned_file(&self, file: &OwnedFile) -> bool {
        let check = || -> Option<bool> {
            if !self.path_has_mode_identity(&file.path, &file.identity, file.mode) {
                return Some(false);
            }
            let handle = self.ops.open_read(&file.path).ok()?;
            let before_stats = self.ops.fstat(&handle).ok()?;
            let before = Self::identity_from_stats(&before_stats, IdentityType::File).ok()?;
            if before != file.identity {
                return Some(false);
            }
            let enforce = self.ops.enforce_posix_modes();
            if enforce && Self::permission_bits(&before_stats) != file.mode {
                return Some(false);
            }
            let (byte_size, sha256) = self.hash_open_file(&handle).ok()?;
            let after_stats = self.ops.fstat(&handle).ok()?;
            let after = Self::identity_from_stats(&after_stats, IdentityType::File).ok()?;
            Some(
                after == file.identity
                    && (!enforce || Self::permission_bits(&after_stats) == file.mode)
                    && byte_size == file.byte_size
                    && sha256 == file.sha256
                    && self.path_has_mode_identity(&file.path, &file.identity, file.mode),
            )
        };
        check().unwrap_or(false)
    }

    fn write_all(&self, handle: &mut File, bytes: &[u8]) -> Step<()> {
        let mut offset = 0;
        while offset < bytes.len() {
            let written = self.ops.write(handle, &bytes[offset..])?;
            if written == 0 {
                return Err(codec(
                    ErrorCode::ExtractionIo,
                    "The package extraction file write made no progress",
                ));
            }
            offset += written;
        }
        Ok(())
    }

    fn verify_safe_parent(&self, destination: &str) -> Step<SafeParent> {
        let requested = resolve(&self.ops.cwd()?, &[destination]);
        let requested_parent = dirname(&requested).to_owned();
        let mut ancestor = "/".to_owned();
        for segment in relative("/", &requested_parent)
            .split('/')
            .filter(|segment| !segment.is_empty())
        {
            ancestor = resolve(&ancestor, &[segment]);
            let stats = self.ops.lstat(&ancestor).map_err(|error| {
                codec_cause(
                    ErrorCode::DestinationUnsafe,
                    "The extraction parent is unavailable",
                    error,
                )
            })?;
            if !stats.is_dir || stats.is_symlink {
                return Err(codec(
                    ErrorCode::DestinationUnsafe,
                    "The extraction parent may not traverse a symbolic or reparse path",
                ));
            }
        }
        let real_parent = self.ops.realpath(&requested_parent).map_err(|error| {
            codec_cause(
                ErrorCode::DestinationUnsafe,
                "The extraction parent is unavailable",
                error,
            )
        })?;
        if portable_name(&resolve(&real_parent, &[]))
            != portable_name(&resolve(&requested_parent, &[]))
        {
            return Err(codec(
                ErrorCode::DestinationUnsafe,
                "The extraction parent is not its own real path (for example a Windows 8.3 short name or a substituted drive); use the path it resolves to",
            ));
        }
        let target = resolve(&real_parent, &[basename(&requested)]);
        if !child_of(&real_parent, &target) || dirname(&target) != real_parent {
            return Err(codec(
                ErrorCode::DestinationUnsafe,
                "The extraction destination is not safely contained",
            ));
        }
        let parent_stats = self.ops.lstat(&real_parent)?;
        let parent_identity = Self::identity_from_stats(&parent_stats, IdentityType::Directory)?;
        Ok(SafeParent {
            parent: real_parent,
            target,
            parent_identity,
            parent_mode: Self::permission_bits(&parent_stats),
        })
    }

    fn assert_destination_absent(&self, parent: &str, target: &str) -> Step<()> {
        let target_identity = portable_name(basename(target));
        let entries = self.ops.readdir(parent).map_err(|error| {
            codec_cause(
                ErrorCode::DestinationUnsafe,
                "The extraction parent cannot be inspected",
                error,
            )
        })?;
        if entries
            .iter()
            .any(|entry| portable_name(entry) == target_identity)
        {
            return Err(codec(
                ErrorCode::DestinationConflict,
                "The extraction destination already exists or has a portable name collision",
            ));
        }
        Ok(())
    }

    fn assert_portable_sibling_state(&self, parent: &str, state: &[(&str, bool)]) -> Step<()> {
        let entries = self.ops.readdir(parent).map_err(|error| {
            codec_cause(
                ErrorCode::DestinationUnsafe,
                "The extraction parent cannot be inspected",
                error,
            )
        })?;
        for (name, present) in state {
            let key = portable_name(name);
            let matches: Vec<&String> = entries
                .iter()
                .filter(|entry| portable_name(entry) == key)
                .collect();
            let bad = if *present {
                matches.len() != 1 || matches[0] != name
            } else {
                !matches.is_empty()
            };
            if bad {
                return Err(codec(
                    ErrorCode::DestinationConflict,
                    "A package extraction transaction name already exists or has a portable collision",
                ));
            }
        }
        Ok(())
    }

    fn exact_directory_entries(&self, directory: &str, expected: &HashSet<String>) -> bool {
        match self.ops.readdir(directory) {
            Ok(entries) => {
                entries.len() == expected.len()
                    && entries.iter().all(|entry| expected.contains(entry))
            }
            Err(_) => false,
        }
    }

    fn exact_owned_tree_closure(
        &self,
        directories: &[&OwnedDirectory],
        files: &[&OwnedFile],
    ) -> bool {
        let tree = expected_children(directories, files, false);
        let directory_by_path: HashMap<&str, &OwnedDirectory> = directories
            .iter()
            .map(|directory| (directory.logical_path.as_str(), *directory))
            .collect();
        let file_by_path: HashMap<&str, &OwnedFile> = files
            .iter()
            .map(|file| (file.logical_path.as_str(), *file))
            .collect();
        let empty = HashSet::new();
        for directory in directories {
            let names = tree.get(&directory.logical_path).unwrap_or(&empty);
            if !self.path_has_finalized_directory(directory)
                || !self.exact_directory_entries(&directory.path, names)
            {
                return false;
            }
            for name in names {
                let logical_path = if directory.logical_path == "." {
                    name.clone()
                } else {
                    format!("{}/{name}", directory.logical_path)
                };
                if let Some(child) = directory_by_path.get(logical_path.as_str()) {
                    if !self.path_has_finalized_directory(child) {
                        return false;
                    }
                } else if let Some(child) = file_by_path.get(logical_path.as_str()) {
                    if !self.path_has_mode_identity(&child.path, &child.identity, child.mode) {
                        return false;
                    }
                } else {
                    return false;
                }
            }
        }
        true
    }

    fn remove_owned_file(&self, file: &OwnedFile) -> bool {
        if !self.matches_owned_file(file)
            || !self.path_has_mode_identity(&file.path, &file.identity, file.mode)
        {
            return false;
        }
        self.ops.rm(&file.path).is_ok()
    }

    fn remove_owned_directory(&self, directory: &OwnedDirectory) -> bool {
        let still_owned = if directory.phase == Phase::ModeFinalized {
            self.path_has_finalized_directory(directory)
        } else {
            self.path_has_identity(&directory.path, &directory.identity)
        };
        if !still_owned || !self.exact_directory_entries(&directory.path, &HashSet::new()) {
            return false;
        }
        self.ops.rmdir(&directory.path).is_ok()
    }

    fn remove_tree_owned(&self, files: &[OwnedFile], directories: &[OwnedDirectory]) -> bool {
        let mut safe = true;
        for file in files.iter().rev() {
            if !self.remove_owned_file(file) {
                safe = false;
            }
        }
        let mut ordered: Vec<&OwnedDirectory> = directories.iter().collect();
        ordered.sort_by_key(|directory| std::cmp::Reverse(depth(&directory.logical_path)));
        for directory in ordered {
            if !self.remove_owned_directory(directory) {
                safe = false;
            }
        }
        safe
    }
}

/// `expectedChildren`: each directory's expected entry names.
fn expected_children(
    directories: &[&OwnedDirectory],
    files: &[&OwnedFile],
    include_manifest: bool,
) -> HashMap<String, HashSet<String>> {
    let mut children: HashMap<String, HashSet<String>> =
        HashMap::from([(".".to_owned(), HashSet::new())]);
    for directory in directories {
        if directory.logical_path == "." {
            continue;
        }
        let parent = logical_parent(&directory.logical_path);
        let child = basename(&directory.logical_path).to_owned();
        if let Some(set) = children.get_mut(&parent) {
            set.insert(child.clone());
        }
        children
            .entry(parent)
            .or_insert_with(|| HashSet::from([child]));
        children.entry(directory.logical_path.clone()).or_default();
    }
    for file in files {
        if !include_manifest && file.logical_path == GENERATED_MANIFEST_PATH {
            continue;
        }
        let parent = logical_parent(&file.logical_path);
        children
            .entry(parent)
            .or_default()
            .insert(basename(&file.logical_path).to_owned());
    }
    for names in children.values_mut() {
        names.retain(|name| !name.is_empty());
    }
    children
}

struct SafeParent {
    parent: String,
    target: String,
    parent_identity: FileIdentity,
    parent_mode: u32,
}

/// `StagingSink`.
struct StagingSink<'e, 'o> {
    extractor: &'e Extractor<'o>,
    directories: Vec<OwnedDirectory>,
    files: Vec<OwnedFile>,
    cleanup_unsafe: bool,
    staging: String,
    manifest_temp: String,
    staging_root: OwnedDirectory,
    parent: String,
    parent_identity: FileIdentity,
    parent_mode: u32,
    target_name: String,
    handle: Option<File>,
    active_path: Option<String>,
    active_physical: Option<String>,
    active_identity: Option<FileIdentity>,
    active_mode: Option<u32>,
}

impl StagingSink<'_, '_> {
    fn assert_directory_owned(&self, path: &str) -> Step<()> {
        let owner = if path == "." {
            Some(&self.staging_root)
        } else {
            self.directories
                .iter()
                .find(|directory| directory.logical_path == path)
        };
        if !owner.is_some_and(|owner| self.extractor.path_has_finalized_directory(owner)) {
            return Err(codec(
                ErrorCode::ExtractionRollbackUnsafe,
                "Extraction staging ancestry changed during the transaction",
            ));
        }
        Ok(())
    }

    fn ensure_directory(&mut self, path: &str) -> Step<()> {
        if path == "."
            || self
                .directories
                .iter()
                .any(|directory| directory.logical_path == path)
        {
            return Ok(());
        }
        let physical = resolve(&self.staging, &logical_segments(path));
        self.assert_directory_owned(&logical_parent(path))?;
        self.extractor
            .create_exclusive_directory(&physical, 0o700)?;
        let directory = self.extractor.capture_created_directory(&physical, path)?;
        self.directories.push(directory);
        let index = self.directories.len() - 1;
        let mut directory = self.directories[index].clone();
        let result = self
            .extractor
            .finalize_owned_directory_mode(&mut directory, 0o700);
        self.directories[index] = directory;
        result
    }

    fn start_file_inner(&mut self, path: &str, mode: u32) -> Step<()> {
        if self.handle.is_some() {
            return Err(codec(
                ErrorCode::ExtractionIo,
                "Package extraction file state is invalid",
            ));
        }
        let is_manifest = path == GENERATED_MANIFEST_PATH;
        let physical = if is_manifest {
            self.manifest_temp.clone()
        } else {
            resolve(&self.staging, &logical_segments(path))
        };
        if !is_manifest && !child_of(&self.staging, &physical) {
            return Err(codec(
                ErrorCode::DestinationUnsafe,
                "Archive file escaped extraction staging",
            ));
        }
        if !is_manifest {
            let segments = logical_segments(path);
            for length in 1..segments.len() {
                self.ensure_directory(&segments[..length].join("/"))?;
            }
            self.assert_directory_owned(&logical_parent(path))?;
        } else if !self.extractor.path_has_mode_identity(
            &self.parent,
            &self.parent_identity,
            self.parent_mode,
        ) {
            return Err(codec(
                ErrorCode::ExtractionRollbackUnsafe,
                "Extraction parent changed during the transaction",
            ));
        }
        let staging_name = basename(&self.staging).to_owned();
        let manifest_name = basename(&self.manifest_temp).to_owned();
        if is_manifest {
            self.extractor.assert_portable_sibling_state(
                &self.parent,
                &[
                    (&self.target_name, false),
                    (&staging_name, true),
                    (&manifest_name, false),
                ],
            )?;
        }
        let opened = self
            .extractor
            .ops
            .open_exclusive(&physical, 0o600)
            .map_err(|error| self.extractor.classify_rejected_creation(&physical, error))?;
        let stats = self.extractor.ops.fstat(&opened);
        self.handle = Some(opened);
        self.active_identity = Some(Extractor::identity_from_stats(&stats?, IdentityType::File)?);
        self.active_path = Some(path.to_owned());
        self.active_physical = Some(physical);
        self.active_mode = Some(mode);
        if is_manifest {
            self.extractor.assert_portable_sibling_state(
                &self.parent,
                &[
                    (&self.target_name, false),
                    (&staging_name, true),
                    (&manifest_name, true),
                ],
            )?;
        }
        Ok(())
    }

    fn end_file_inner(
        &mut self,
        path: &str,
        byte_size: u64,
        sha256: &str,
        physical: &str,
    ) -> Step<()> {
        let handle = self.handle.as_ref().expect("handle");
        self.extractor.ops.sync(handle)?;
        let identity =
            Extractor::identity_from_stats(&self.extractor.ops.fstat(handle)?, IdentityType::File)?;
        let mode = self.active_mode.unwrap_or(0o600);
        // On the handle this invocation created exclusively, not the path, which a symlink may have replaced.
        let finalized = self.extractor.ops.fchmod(handle, mode);
        self.handle = None;
        finalized?;
        let file = OwnedFile {
            logical_path: path.to_owned(),
            path: physical.to_owned(),
            identity,
            byte_size,
            sha256: sha256.to_owned(),
            mode,
        };
        if !self.extractor.matches_owned_file(&file) {
            return Err(codec(
                ErrorCode::ExtractionIo,
                "A staged package file changed while it was written",
            ));
        }
        self.files.push(file);
        self.active_path = None;
        self.active_physical = None;
        self.active_identity = None;
        self.active_mode = None;
        Ok(())
    }

    fn close(&mut self) {
        let had_handle = self.handle.take().is_some();
        let path = self.active_path.clone();
        let physical = self.active_physical.clone();
        let identity = self.active_identity;
        if let (Some(path), Some(physical), Some(identity)) = (&path, &physical, identity) {
            let extractor = self.extractor;
            let recovered = (|| -> Option<OwnedFile> {
                if !extractor.path_has_identity(physical, &identity) {
                    return None;
                }
                let reader = extractor.ops.open_read(physical).ok()?;
                let first = Extractor::identity_from_stats(
                    &extractor.ops.fstat(&reader).ok()?,
                    IdentityType::File,
                )
                .ok()?;
                if first != identity {
                    return None;
                }
                let (byte_size, sha256) = extractor.hash_open_file(&reader).ok()?;
                let stats = extractor.ops.fstat(&reader).ok()?;
                let again = Extractor::identity_from_stats(
                    &extractor.ops.fstat(&reader).ok()?,
                    IdentityType::File,
                )
                .ok()?;
                if again != identity || !extractor.path_has_identity(physical, &identity) {
                    return None;
                }
                Some(OwnedFile {
                    logical_path: path.clone(),
                    path: physical.clone(),
                    identity,
                    mode: Extractor::permission_bits(&stats),
                    byte_size,
                    sha256,
                })
            })();
            match recovered {
                Some(file) => self.files.push(file),
                None => self.cleanup_unsafe = true,
            }
        } else if had_handle || path.is_some() || physical.is_some() || identity.is_some() {
            self.cleanup_unsafe = true;
        }
        self.active_path = None;
        self.active_physical = None;
        self.active_identity = None;
        self.active_mode = None;
    }
}

impl ArchiveSink for StagingSink<'_, '_> {
    fn directory(&mut self, path: &str) -> Result<(), CodecError> {
        if path == "." {
            return Ok(());
        }
        let result = (|| -> Step<()> {
            let physical = resolve(&self.staging, &logical_segments(path));
            if !child_of(&self.staging, &physical) {
                return Err(codec(
                    ErrorCode::DestinationUnsafe,
                    "Archive directory escaped extraction staging",
                ));
            }
            self.ensure_directory(path)
        })();
        result.map_err(|error| {
            extraction_error(
                error,
                "Package extraction could not create a staged directory",
            )
        })
    }

    fn start_file(&mut self, path: &str, mode: u32) -> Result<(), CodecError> {
        self.start_file_inner(path, mode).map_err(|error| {
            extraction_error(error, "Package extraction could not open a staged file")
        })
    }

    fn write_file(
        &mut self,
        path: &str,
        bytes: &[u8],
        _archive_offset: u64,
    ) -> Result<(), CodecError> {
        let result = (|| -> Step<()> {
            if self.handle.is_none() || self.active_path.as_deref() != Some(path) {
                return Err(codec(
                    ErrorCode::ExtractionIo,
                    "Package extraction file state is invalid",
                ));
            }
            let mut handle = self.handle.take().expect("handle");
            let written = self.extractor.write_all(&mut handle, bytes);
            self.handle = Some(handle);
            written
        })();
        result.map_err(|error| {
            extraction_error(error, "Package extraction could not write a staged file")
        })
    }

    fn end_file(&mut self, path: &str, byte_size: u64, sha256: &str) -> Result<(), CodecError> {
        let Some(physical) = self
            .active_physical
            .clone()
            .filter(|_| self.handle.is_some())
        else {
            return Err(CodecError::new(
                ErrorCode::ExtractionIo,
                "Package extraction file state is invalid",
            ));
        };
        if self.active_path.as_deref() != Some(path) {
            return Err(CodecError::new(
                ErrorCode::ExtractionIo,
                "Package extraction file state is invalid",
            ));
        }
        let result = self.end_file_inner(path, byte_size, sha256, &physical);
        if result.is_err() {
            self.handle = None;
        }
        result.map_err(|error| {
            extraction_error(error, "Package extraction could not finalize a staged file")
        })
    }
}

/// `ExtractPackageOptions`.
#[derive(Clone, Debug, Default)]
pub struct ExtractOptions {
    pub destination: String,
    pub limits: CodecLimitOverrides,
}

/// `extractPackageArchive` with the real filesystem.
pub fn extract_package_archive<I>(
    source: I,
    options: &ExtractOptions,
) -> Result<ValidatedArchive, CodecError>
where
    I: IntoIterator<Item = SourceChunk>,
{
    extract_package_archive_with(source, options, &NodeOps)
}

/// `extractPackageArchive` with injected operations.
pub fn extract_package_archive_with<I>(
    source: I,
    options: &ExtractOptions,
    ops: &dyn ExtractionOps,
) -> Result<ValidatedArchive, CodecError>
where
    I: IntoIterator<Item = SourceChunk>,
{
    let extractor = Extractor { ops };
    match extract_inner(&extractor, source, options) {
        Ok(validated) => Ok(validated),
        Err(Fail::Codec(error)) => Err(error),
        Err(Fail::Raw(error)) => Err(CodecError::with_cause(
            ErrorCode::ExtractionIo,
            "Package extraction could not complete",
            error,
        )),
    }
}

fn extract_inner<I>(
    extractor: &Extractor<'_>,
    source: I,
    options: &ExtractOptions,
) -> Step<ValidatedArchive>
where
    I: IntoIterator<Item = SourceChunk>,
{
    let ops = extractor.ops;
    let location = extractor.verify_safe_parent(&options.destination)?;
    extractor.assert_destination_absent(&location.parent, &location.target)?;
    let token = ops.token();
    if !is_safe_token(&token) {
        return Err(codec(
            ErrorCode::DestinationUnsafe,
            "The filesystem did not provide a safe extraction transaction token",
        ));
    }
    let target_name = basename(&location.target).to_owned();
    let staging = resolve(
        &location.parent,
        &[&format!(".{target_name}.erden-extract-{token}")],
    );
    let manifest_temp = resolve(
        &location.parent,
        &[&format!(".{target_name}.erden-manifest-{token}")],
    );
    if !child_of(&location.parent, &staging)
        || !child_of(&location.parent, &manifest_temp)
        || staging == location.target
        || manifest_temp == location.target
    {
        return Err(codec(
            ErrorCode::DestinationUnsafe,
            "The extraction transaction area is not safely contained",
        ));
    }
    let staging_name = basename(&staging).to_owned();
    let manifest_name = basename(&manifest_temp).to_owned();
    let names = |target: bool, staging: bool, manifest: bool| {
        [
            (target_name.clone(), target),
            (staging_name.clone(), staging),
            (manifest_name.clone(), manifest),
        ]
    };
    let sibling = |state: [(String, bool); 3]| {
        let borrowed: Vec<(&str, bool)> = state
            .iter()
            .map(|(name, present)| (name.as_str(), *present))
            .collect();
        extractor.assert_portable_sibling_state(&location.parent, &borrowed)
    };
    sibling(names(false, false, false))?;

    let mut tx = Transaction {
        staging_root: None,
        target_root: None,
        target_directories: Vec::new(),
        moved: Vec::new(),
        sink: None,
        validated: None,
    };
    let result = run_transaction(
        extractor,
        &mut tx,
        source,
        options,
        &location,
        &staging,
        &manifest_temp,
        &sibling,
        &names,
    );
    match result {
        Ok(validated) => Ok(validated),
        Err(error) => rollback(extractor, tx, &location, error),
    }
}

struct Transaction<'e, 'o> {
    staging_root: Option<OwnedDirectory>,
    target_root: Option<OwnedDirectory>,
    target_directories: Vec<OwnedDirectory>,
    /// Indices into the sink's files of those moved into the destination.
    moved: Vec<usize>,
    sink: Option<StagingSink<'e, 'o>>,
    validated: Option<ValidatedArchive>,
}

#[allow(clippy::too_many_arguments)]
fn run_transaction<'e, 'o, I>(
    extractor: &'e Extractor<'o>,
    tx: &mut Transaction<'e, 'o>,
    source: I,
    options: &ExtractOptions,
    location: &SafeParent,
    staging: &str,
    manifest_temp: &str,
    sibling: &dyn Fn([(String, bool); 3]) -> Step<()>,
    names: &dyn Fn(bool, bool, bool) -> [(String, bool); 3],
) -> Step<ValidatedArchive>
where
    I: IntoIterator<Item = SourceChunk>,
{
    if !extractor.path_has_mode_identity(
        &location.parent,
        &location.parent_identity,
        location.parent_mode,
    ) {
        return Err(codec(
            ErrorCode::DestinationUnsafe,
            "The extraction parent changed before staging",
        ));
    }
    sibling(names(false, false, false))?;
    extractor.create_exclusive_directory(staging, 0o700)?;
    tx.staging_root = Some(extractor.capture_created_directory(staging, ".")?);
    extractor
        .finalize_owned_directory_mode(tx.staging_root.as_mut().expect("staging root"), 0o700)?;
    sibling(names(false, true, false))?;
    tx.sink = Some(StagingSink {
        extractor,
        directories: Vec::new(),
        files: Vec::new(),
        cleanup_unsafe: false,
        staging: staging.to_owned(),
        manifest_temp: manifest_temp.to_owned(),
        staging_root: tx.staging_root.clone().expect("staging root"),
        parent: location.parent.clone(),
        parent_identity: location.parent_identity,
        parent_mode: location.parent_mode,
        target_name: basename(&location.target).to_owned(),
        handle: None,
        active_path: None,
        active_physical: None,
        active_identity: None,
        active_mode: None,
    });
    let sink = tx.sink.as_mut().expect("sink");
    let validated = validate_package_archive_stream(source, &options.limits, sink)?;
    tx.validated = Some(validated.clone());
    let sink = tx.sink.as_mut().expect("sink");
    sink.close();
    let Some(manifest_index) = sink
        .files
        .iter()
        .position(|file| file.logical_path == GENERATED_MANIFEST_PATH)
    else {
        return Err(codec(
            ErrorCode::ManifestIntegrity,
            "Extraction staging does not match the validated manifest",
        ));
    };
    let support: Vec<usize> = (0..sink.files.len())
        .filter(|index| sink.files[*index].logical_path != GENERATED_MANIFEST_PATH)
        .collect();
    if support.len() != validated.files.len() {
        return Err(codec(
            ErrorCode::ManifestIntegrity,
            "Extraction staging does not match the validated manifest",
        ));
    }
    for file in &sink.files {
        if !extractor.matches_owned_file(file) {
            return Err(codec(
                ErrorCode::ExtractionRollbackUnsafe,
                "A staged package file changed before publication",
            ));
        }
    }
    extractor.assert_destination_absent(&location.parent, &location.target)?;
    sibling(names(false, true, true))?;
    if !extractor.path_has_mode_identity(
        &location.parent,
        &location.parent_identity,
        location.parent_mode,
    ) {
        return Err(codec(
            ErrorCode::DestinationUnsafe,
            "The extraction parent changed before publication",
        ));
    }
    extractor.create_exclusive_directory(&location.target, 0o755)?;
    tx.target_root = Some(extractor.capture_created_directory(&location.target, ".")?);
    extractor
        .finalize_owned_directory_mode(tx.target_root.as_mut().expect("target root"), 0o755)?;
    sibling(names(true, true, true))?;
    let staged_directories: Vec<String> = tx
        .sink
        .as_ref()
        .expect("sink")
        .directories
        .iter()
        .map(|directory| directory.logical_path.clone())
        .collect();
    for logical_path in &staged_directories {
        let output = resolve(&location.target, &logical_segments(logical_path));
        let parent_logical = logical_parent(logical_path);
        let parent = if parent_logical == "." {
            tx.target_root.as_ref()
        } else {
            tx.target_directories
                .iter()
                .find(|candidate| candidate.logical_path == parent_logical)
        };
        if !parent.is_some_and(|parent| extractor.path_has_finalized_directory(parent)) {
            return Err(codec(
                ErrorCode::ExtractionRollbackUnsafe,
                "The reserved extraction ancestry changed before directory creation",
            ));
        }
        extractor.create_exclusive_directory(&output, 0o755)?;
        let directory = extractor.capture_created_directory(&output, logical_path)?;
        tx.target_directories.push(directory);
        let last = tx.target_directories.len() - 1;
        extractor.finalize_owned_directory_mode(&mut tx.target_directories[last], 0o755)?;
    }
    for index in &support {
        let sink = tx.sink.as_ref().expect("sink");
        let file = &sink.files[*index];
        let output = resolve(&location.target, &logical_segments(&file.logical_path));
        let parent_logical = logical_parent(&file.logical_path);
        let parent = if parent_logical == "." {
            tx.target_root.as_ref()
        } else {
            tx.target_directories
                .iter()
                .find(|candidate| candidate.logical_path == parent_logical)
        };
        if !parent.is_some_and(|parent| extractor.path_has_finalized_directory(parent)) {
            return Err(codec(
                ErrorCode::ExtractionRollbackUnsafe,
                "The reserved extraction ancestry changed before file installation",
            ));
        }
        extractor.ops.rename(&file.path, &output)?;
        tx.sink.as_mut().expect("sink").files[*index].path = output;
        tx.moved.push(*index);
    }
    let sink = tx.sink.as_ref().expect("sink");
    for index in &tx.moved {
        if !extractor.matches_owned_file(&sink.files[*index]) {
            return Err(codec(
                ErrorCode::ExtractionRollbackUnsafe,
                "An installed package file changed before publication",
            ));
        }
    }
    let mut staging_directories: Vec<OwnedDirectory> = sink.directories.clone();
    staging_directories.sort_by_key(|directory| std::cmp::Reverse(depth(&directory.logical_path)));
    for directory in &staging_directories {
        if !extractor.remove_owned_directory(directory) {
            return Err(codec(
                ErrorCode::ExtractionRollbackUnsafe,
                "Extraction could not retire its owned staging directories",
            ));
        }
    }
    tx.sink.as_mut().expect("sink").directories.clear();
    if !extractor.remove_owned_directory(tx.staging_root.as_ref().expect("staging root")) {
        return Err(codec(
            ErrorCode::ExtractionRollbackUnsafe,
            "Extraction could not retire its owned staging root",
        ));
    }
    tx.staging_root = None;
    sibling(names(true, false, true))?;
    let target_name = basename(&location.target);
    let aliases: Vec<String> = extractor
        .ops
        .readdir(&location.parent)?
        .into_iter()
        .filter(|entry| portable_name(entry) == portable_name(target_name))
        .collect();
    let target_root = tx.target_root.as_ref().expect("target root");
    if aliases.len() != 1
        || aliases[0] != target_name
        || !extractor.path_has_finalized_directory(target_root)
    {
        return Err(codec(
            ErrorCode::ExtractionRollbackUnsafe,
            "The reserved extraction destination changed before publication",
        ));
    }
    let sink = tx.sink.as_ref().expect("sink");
    let manifest_file = &sink.files[manifest_index];
    let all_directories: Vec<&OwnedDirectory> = std::iter::once(target_root)
        .chain(tx.target_directories.iter())
        .collect();
    let moved_files: Vec<&OwnedFile> = tx.moved.iter().map(|index| &sink.files[*index]).collect();
    let mut tree_files = moved_files.clone();
    tree_files.push(manifest_file);
    let tree = expected_children(&all_directories, &tree_files, false);
    let empty = HashSet::new();
    for directory in &all_directories {
        let expected = tree.get(&directory.logical_path).unwrap_or(&empty);
        if !extractor.path_has_finalized_directory(directory)
            || !extractor.exact_directory_entries(&directory.path, expected)
        {
            return Err(codec(
                ErrorCode::ExtractionRollbackUnsafe,
                "The reserved extraction destination changed before publication",
            ));
        }
    }
    for file in &moved_files {
        if !extractor.matches_owned_file(file) {
            return Err(codec(
                ErrorCode::ExtractionRollbackUnsafe,
                "An installed package file changed before publication",
            ));
        }
    }
    if !extractor.matches_owned_file(manifest_file) {
        return Err(codec(
            ErrorCode::ExtractionRollbackUnsafe,
            "The generated manifest changed before publication",
        ));
    }
    let manifest_output = resolve(&location.target, &logical_segments(GENERATED_MANIFEST_PATH));
    let manifest_directory = tx
        .target_directories
        .iter()
        .find(|directory| directory.logical_path == ".erden");
    if !manifest_directory
        .is_some_and(|directory| extractor.path_has_finalized_directory(directory))
        || !extractor.path_has_mode_identity(
            &location.parent,
            &location.parent_identity,
            location.parent_mode,
        )
    {
        return Err(codec(
            ErrorCode::ExtractionRollbackUnsafe,
            "The publication ancestry changed before manifest installation",
        ));
    }
    sibling(names(true, false, true))?;
    if !extractor.exact_owned_tree_closure(&all_directories, &moved_files)
        || !extractor.path_has_mode_identity(
            &location.parent,
            &location.parent_identity,
            location.parent_mode,
        )
    {
        return Err(codec(
            ErrorCode::ExtractionRollbackUnsafe,
            "The installed package tree changed at the publication boundary",
        ));
    }
    sibling(names(true, false, true))?;
    let manifest_path = manifest_file.path.clone();
    extractor.ops.rename(&manifest_path, &manifest_output)?;
    tx.sink.as_mut().expect("sink").files[manifest_index].path = manifest_output;
    Ok(validated)
}

fn rollback(
    extractor: &Extractor<'_>,
    mut tx: Transaction<'_, '_>,
    location: &SafeParent,
    error: Fail,
) -> Step<ValidatedArchive> {
    let mut rollback_unsafe = false;
    if let Some(sink) = tx.sink.as_mut() {
        sink.close();
        rollback_unsafe = sink.cleanup_unsafe || rollback_unsafe;
    }
    let manifest_file = tx.sink.as_ref().and_then(|sink| {
        sink.files
            .iter()
            .find(|file| file.logical_path == GENERATED_MANIFEST_PATH)
            .cloned()
    });
    let moved_files: Vec<OwnedFile> = match &tx.sink {
        Some(sink) => tx
            .moved
            .iter()
            .map(|index| sink.files[*index].clone())
            .collect(),
        None => Vec::new(),
    };
    let manifest_output = resolve(&location.target, &logical_segments(GENERATED_MANIFEST_PATH));
    if let (Some(validated), Some(manifest_file), Some(target_root)) =
        (&tx.validated, &manifest_file, &tx.target_root)
    {
        let published = OwnedFile {
            path: manifest_output.clone(),
            ..manifest_file.clone()
        };
        let mut all_files: Vec<&OwnedFile> = moved_files.iter().collect();
        all_files.push(&published);
        let all_directories: Vec<&OwnedDirectory> = std::iter::once(target_root)
            .chain(tx.target_directories.iter())
            .collect();
        let tree = expected_children(&all_directories, &all_files, true);
        let empty = HashSet::new();
        let mut complete = extractor.matches_owned_file(&published);
        for file in &moved_files {
            complete = complete && extractor.matches_owned_file(file);
        }
        for directory in &all_directories {
            complete = complete
                && extractor.path_has_finalized_directory(directory)
                && extractor.exact_directory_entries(
                    &directory.path,
                    tree.get(&directory.logical_path).unwrap_or(&empty),
                );
        }
        if complete {
            return Ok(validated.clone());
        }
    }
    if let Some(target_root) = &tx.target_root {
        let mut target_files = moved_files.clone();
        if let Some(manifest_file) = &manifest_file
            && extractor.path_has_identity(&manifest_output, &manifest_file.identity)
        {
            target_files.push(OwnedFile {
                path: manifest_output.clone(),
                ..manifest_file.clone()
            });
        }
        let mut directories = tx.target_directories.clone();
        directories.push(target_root.clone());
        rollback_unsafe =
            !extractor.remove_tree_owned(&target_files, &directories) || rollback_unsafe;
    }
    if let Some(sink) = &tx.sink {
        let staged: Vec<OwnedFile> = sink
            .files
            .iter()
            .enumerate()
            .filter(|(index, file)| !tx.moved.contains(index) && !file.path.is_empty())
            .map(|(_, file)| file.clone())
            .collect();
        rollback_unsafe =
            !extractor.remove_tree_owned(&staged, &sink.directories) || rollback_unsafe;
    }
    if let Some(staging_root) = tx.staging_root.take() {
        rollback_unsafe = !extractor.remove_owned_directory(&staging_root) || rollback_unsafe;
    }
    if rollback_unsafe {
        let cause = match &error {
            Fail::Codec(error) => error.message.clone(),
            Fail::Raw(error) => error.to_string(),
        };
        return Err(codec_cause(
            ErrorCode::ExtractionRollbackUnsafe,
            "Package extraction stopped because invocation-owned cleanup could not be proven safe",
            cause,
        ));
    }
    Err(error)
}

/// The archive file's chunks as Node's `createReadStream` yields them (64 KiB).
pub fn file_chunks(path: &std::path::Path) -> io::Result<impl Iterator<Item = SourceChunk>> {
    Ok(crate::codec::read_chunks(File::open(path)?, BUFFER_SIZE))
}
