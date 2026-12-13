//! The init commit transaction, `makeNodeInitProjectFileSystemPort`'s `commit` of
//! packages/project/src/init/operation.ts from its staging directory on, step for step: the same file operations in
//! the same order, the same identity captures (device, inode and mode), the same content authentication, the same
//! entry checks before publication, and the same rollback, which removes only what is still exactly what init wrote
//! and otherwise preserves it and reports `INIT_ROLLBACK_UNSAFE`.
//!
//! What the transaction changes, it changes through directory handles where the CLI goes through paths. The parent
//! is held open (`O_DIRECTORY | O_NOFOLLOW`), and so are the staging directory and the target once created and
//! checked against the identity the transaction captures for them. A file is created, rewritten, renamed or removed
//! relative to the handle of its directory, never through a path a concurrent rename could redirect, and the changes
//! that follow a final symbolic link in Node.js (`chmod`, `writeFile` with `r+`) open it with `O_NOFOLLOW` and change
//! nothing when it is one. What the transaction observes (`lstat`, `readFile`, `readdir`) it observes by path from the
//! parent, as the CLI does, so every check sees what the CLI's would and fails where the CLI's fails. Where nothing is
//! swapped the outcome is the CLI's byte for byte (the fault cases of src/generated/init.rs); where a directory is
//! swapped the front still writes only into the directories it created and checked.

use std::ffi::{CStr, CString};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};

use crate::contracts::recovery::Cause;

/// An `InitProjectError`: its code, message and the coded errors below it, outermost first.
#[derive(Debug)]
pub struct InitError {
    pub code: &'static str,
    pub message: &'static str,
    pub causes: Vec<Cause>,
}

impl InitError {
    pub fn new(code: &'static str, message: &'static str, causes: Vec<Cause>) -> Self {
        InitError {
            code,
            message,
            causes,
        }
    }

    fn unsafe_rollback(message: &'static str) -> Raised {
        Raised::Init(InitError::new("INIT_ROLLBACK_UNSAFE", message, Vec::new()))
    }
}

/// What the CLI's transaction throws: a file system error (as `causesBelow` reads it), or its own error.
pub enum Raised {
    Fs(Cause),
    Init(InitError),
}

/// The name Node.js gives an `errno` (libuv's), for the errors a file operation here meets.
pub fn errno_name(error: &io::Error) -> Option<&'static str> {
    Some(match error.raw_os_error()? {
        libc::EPERM => "EPERM",
        libc::ENOENT => "ENOENT",
        libc::EIO => "EIO",
        libc::EBADF => "EBADF",
        libc::EACCES => "EACCES",
        libc::EBUSY => "EBUSY",
        libc::EEXIST => "EEXIST",
        libc::EXDEV => "EXDEV",
        libc::ENOTDIR => "ENOTDIR",
        libc::EISDIR => "EISDIR",
        libc::EINVAL => "EINVAL",
        libc::ENFILE => "ENFILE",
        libc::EMFILE => "EMFILE",
        libc::EFBIG => "EFBIG",
        libc::ENOSPC => "ENOSPC",
        libc::EROFS => "EROFS",
        libc::EMLINK => "EMLINK",
        libc::ENAMETOOLONG => "ENAMETOOLONG",
        libc::ENOTEMPTY => "ENOTEMPTY",
        libc::ELOOP => "ELOOP",
        libc::EDQUOT => "EDQUOT",
        _ => return None,
    })
}

/// A Node.js file system error as `causesBelow` reads it: its code, and a message that names the absolute path (so
/// `causesBelow` leaves the message out, as it does for the CLI's).
pub fn fs_cause(error: &io::Error, syscall: &str, path: &Path) -> Cause {
    let code = errno_name(error).unwrap_or("UNKNOWN");
    Cause {
        code: code.to_owned(),
        message: format!("{code}: {error}, {syscall} '{}'", path.display()),
    }
}

/// The directories the transaction works in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Parent,
    Staging,
    Target,
}

/// An entry of one of those directories, by name.
#[derive(Clone, Copy, Debug)]
pub struct At<'a>(pub Dir, pub &'a str);

/// What `lstat` gives the transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stat {
    pub dev: u64,
    pub ino: u64,
    pub mode: u32,
}

impl Stat {
    fn is_file(self) -> bool {
        self.mode & libc::S_IFMT == libc::S_IFREG
    }
    fn is_dir(self) -> bool {
        self.mode & libc::S_IFMT == libc::S_IFDIR
    }
}

/// The file operations of `InitNodeFileOperations` the transaction calls, one call here for each call there.
pub trait Ops {
    /// `lstat`.
    fn lstat(&mut self, at: At) -> io::Result<Stat>;
    /// `mkdir`, not recursive. `opens` is the directory it creates, whose handle the operations then use.
    fn mkdir(&mut self, at: At, mode: u32, opens: Dir) -> io::Result<()>;
    /// `writeFile` with flag `wx` and mode 0600.
    fn write_new(&mut self, at: At, bytes: &[u8]) -> io::Result<()>;
    /// `writeFile` with flag `r+`: from the start, not truncated.
    fn write_over(&mut self, at: At, bytes: &[u8]) -> io::Result<()>;
    /// `chmod`.
    fn chmod(&mut self, at: At, mode: u32) -> io::Result<()>;
    /// `readFile`.
    fn read_file(&mut self, at: At) -> io::Result<Vec<u8>>;
    /// `rename`.
    fn rename(&mut self, from: At, to: At) -> io::Result<()>;
    /// `readdir`: the names, without `.` and `..`, as Node.js decodes them.
    fn readdir(&mut self, dir: Dir) -> io::Result<Vec<String>>;
    /// `rm` of one file, not recursive, not forced.
    fn rm(&mut self, at: At) -> io::Result<()>;
    /// `rmdir`.
    fn rmdir(&mut self, at: At) -> io::Result<()>;
    /// Not an operation of the CLI: after the transaction captures the identity of the staging directory or the
    /// target, the handle opened when it was created is kept only if it is that directory.
    fn bind(&mut self, dir: Dir, identity: Stat);
}

fn c_name(name: &str) -> io::Result<CString> {
    CString::new(name).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
}

fn result(value: libc::c_int) -> io::Result<libc::c_int> {
    if value < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(value)
    }
}

/// The operations on the real file system, through directory handles.
pub struct RealOps {
    parent: OwnedFd,
    staging: Option<OwnedFd>,
    target: Option<OwnedFd>,
    /// The names of the staging directory and the target in the parent, once created.
    staging_name: Option<String>,
    target_name: Option<String>,
}

impl RealOps {
    /// Opens `parent` without following a final symbolic link.
    pub fn open(parent: &Path) -> io::Result<RealOps> {
        let path = CString::new(parent.as_os_str().as_encoded_bytes())
            .map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
        // SAFETY: open reads the NUL-terminated path; the descriptor it returns is owned here.
        let fd = result(unsafe {
            libc::open(
                path.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        })?;
        Ok(RealOps {
            // SAFETY: fd is a new descriptor nothing else owns.
            parent: unsafe { OwnedFd::from_raw_fd(fd) },
            staging: None,
            target: None,
            staging_name: None,
            target_name: None,
        })
    }

    /// Where an observation (`lstat`, `readFile`, `readdir`) looks: by path from the parent, as the CLI looks, so it
    /// sees what the CLI would see even where a directory was swapped. Observations change nothing.
    fn observed(&self, dir: Dir, name: &str) -> io::Result<CString> {
        let directory = match dir {
            Dir::Parent => return c_name(if name.is_empty() { "." } else { name }),
            Dir::Staging => self.staging_name.as_deref(),
            Dir::Target => self.target_name.as_deref(),
        }
        .ok_or_else(|| io::Error::from_raw_os_error(libc::EBADF))?;
        c_name(&if name.is_empty() {
            directory.to_owned()
        } else {
            format!("{directory}/{name}")
        })
    }

    /// The handle a change goes through.
    fn fd(&self, dir: Dir) -> io::Result<RawFd> {
        match dir {
            Dir::Parent => Some(&self.parent),
            Dir::Staging => self.staging.as_ref(),
            Dir::Target => self.target.as_ref(),
        }
        .map(AsRawFd::as_raw_fd)
        .ok_or_else(|| io::Error::from_raw_os_error(libc::EBADF))
    }

    fn open_at(&self, at: At, flags: libc::c_int, mode: libc::c_uint) -> io::Result<std::fs::File> {
        let dir = self.fd(at.0)?;
        let name = c_name(at.1)?;
        // SAFETY: openat reads the NUL-terminated name relative to an open directory; the descriptor is owned here.
        let fd = result(unsafe {
            libc::openat(
                dir,
                name.as_ptr(),
                flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                mode,
            )
        })?;
        // SAFETY: fd is a new descriptor nothing else owns.
        Ok(unsafe { std::fs::File::from_raw_fd(fd) })
    }

    /// Opens a following-link operation's file; None when it is a symbolic link, which the CLI's operation would
    /// follow and the front leaves alone.
    fn open_unless_link(&self, at: At, flags: libc::c_int) -> io::Result<Option<std::fs::File>> {
        match self.open_at(at, flags, 0) {
            Err(error) if error.raw_os_error() == Some(libc::ELOOP) => Ok(None),
            other => other.map(Some),
        }
    }

    /// A directory of the parent by name, not following a link, if it is `identity`.
    fn directory_if(&self, name: &str, identity: Stat) -> Option<OwnedFd> {
        let handle = self.open_directory(At(Dir::Parent, name))?;
        (fstat(handle.as_raw_fd()).ok()? == identity).then_some(handle)
    }

    fn open_directory(&self, at: At) -> Option<OwnedFd> {
        let file = self
            .open_at(at, libc::O_RDONLY | libc::O_DIRECTORY, 0)
            .ok()?;
        Some(OwnedFd::from(file))
    }
}

fn stat_of(stat: &libc::stat) -> Stat {
    Stat {
        dev: stat.st_dev,
        ino: stat.st_ino,
        mode: stat.st_mode,
    }
}

fn fstat(fd: RawFd) -> io::Result<Stat> {
    // SAFETY: an all-zero stat is a valid value for fstat to fill.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: fd is an open descriptor and stat a valid buffer.
    result(unsafe { libc::fstat(fd, &mut stat) })?;
    Ok(stat_of(&stat))
}

impl Ops for RealOps {
    fn lstat(&mut self, at: At) -> io::Result<Stat> {
        let dir = self.parent.as_raw_fd();
        let name = self.observed(at.0, at.1)?;
        // SAFETY: an all-zero stat is a valid value for fstatat to fill.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: the name is NUL-terminated, dir an open directory and stat a valid buffer.
        result(unsafe {
            libc::fstatat(dir, name.as_ptr(), &mut stat, libc::AT_SYMLINK_NOFOLLOW)
        })?;
        Ok(stat_of(&stat))
    }

    fn mkdir(&mut self, at: At, mode: u32, opens: Dir) -> io::Result<()> {
        let dir = self.fd(at.0)?;
        let name = c_name(at.1)?;
        // SAFETY: the name is NUL-terminated and dir an open directory.
        result(unsafe { libc::mkdirat(dir, name.as_ptr(), mode as libc::mode_t) })?;
        // The handle the transaction's own operations use, checked against the identity it captures next (`bind`).
        let handle = self.open_directory(at);
        match opens {
            Dir::Staging => (self.staging, self.staging_name) = (handle, Some(at.1.to_owned())),
            Dir::Target => (self.target, self.target_name) = (handle, Some(at.1.to_owned())),
            Dir::Parent => {}
        }
        Ok(())
    }

    fn write_new(&mut self, at: At, bytes: &[u8]) -> io::Result<()> {
        let mut file = self.open_at(
            at,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
            0o600,
        )?;
        file.write_all(bytes)
    }

    fn write_over(&mut self, at: At, bytes: &[u8]) -> io::Result<()> {
        match self.open_unless_link(at, libc::O_RDWR)? {
            Some(mut file) => file.write_all(bytes),
            None => Ok(()),
        }
    }

    fn chmod(&mut self, at: At, mode: u32) -> io::Result<()> {
        let Some(file) = self.open_unless_link(at, libc::O_RDONLY)? else {
            return Ok(());
        };
        // SAFETY: the descriptor is open for the duration of the call.
        result(unsafe { libc::fchmod(file.as_raw_fd(), mode as libc::mode_t) }).map(|_| ())
    }

    fn read_file(&mut self, at: At) -> io::Result<Vec<u8>> {
        let name = self.observed(at.0, at.1)?;
        // SAFETY: openat reads the NUL-terminated path relative to the parent; the descriptor is owned here. A FIFO
        // swapped in does not block the open.
        let fd = result(unsafe {
            libc::openat(
                self.parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        })?;
        // SAFETY: fd is a new descriptor nothing else owns.
        let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    fn rename(&mut self, from: At, to: At) -> io::Result<()> {
        let (from_dir, to_dir) = (self.fd(from.0)?, self.fd(to.0)?);
        let (from_name, to_name) = (c_name(from.1)?, c_name(to.1)?);
        // SAFETY: both names are NUL-terminated, relative to open directories.
        result(unsafe { libc::renameat(from_dir, from_name.as_ptr(), to_dir, to_name.as_ptr()) })
            .map(|_| ())
    }

    fn readdir(&mut self, dir: Dir) -> io::Result<Vec<String>> {
        let fd = self.parent.as_raw_fd();
        let dot = self.observed(dir, "")?;
        // A descriptor of its own, so the listing starts at the beginning and closedir closes only it.
        // SAFETY: "." is NUL-terminated and fd an open directory.
        let own = result(unsafe {
            libc::openat(
                fd,
                dot.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        })?;
        // SAFETY: own is an open directory descriptor, which the stream takes over.
        let stream = unsafe { libc::fdopendir(own) };
        if stream.is_null() {
            let error = io::Error::last_os_error();
            // SAFETY: fdopendir failed, so own is still this function's to close.
            unsafe { libc::close(own) };
            return Err(error);
        }
        let mut names = Vec::new();
        loop {
            // SAFETY: stream is an open directory stream; errno is cleared to tell the end from an error.
            unsafe { *libc::__errno_location() = 0 };
            // SAFETY: stream is open.
            let entry = unsafe { libc::readdir(stream) };
            if entry.is_null() {
                let error = io::Error::last_os_error();
                // SAFETY: stream is open and closed once.
                unsafe { libc::closedir(stream) };
                if error.raw_os_error().unwrap_or(0) != 0 {
                    return Err(error);
                }
                return Ok(names);
            }
            // SAFETY: d_name of a returned entry is NUL-terminated.
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
            if name != b"." && name != b".." {
                names.push(String::from_utf8_lossy(name).into_owned());
            }
        }
    }

    fn rm(&mut self, at: At) -> io::Result<()> {
        let dir = self.fd(at.0)?;
        let name = c_name(at.1)?;
        // A directory is refused as `rm` without `recursive` refuses it.
        // SAFETY: an all-zero stat is a valid value for fstatat to fill.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: the name is NUL-terminated, dir an open directory and stat a valid buffer.
        result(unsafe { libc::fstatat(dir, name.as_ptr(), &mut stat, libc::AT_SYMLINK_NOFOLLOW) })?;
        if stat_of(&stat).is_dir() {
            return Err(io::Error::from_raw_os_error(libc::EISDIR));
        }
        // SAFETY: the name is NUL-terminated and dir an open directory.
        result(unsafe { libc::unlinkat(dir, name.as_ptr(), 0) }).map(|_| ())
    }

    fn rmdir(&mut self, at: At) -> io::Result<()> {
        let dir = self.fd(at.0)?;
        let name = c_name(at.1)?;
        // SAFETY: the name is NUL-terminated and dir an open directory.
        result(unsafe { libc::unlinkat(dir, name.as_ptr(), libc::AT_REMOVEDIR) }).map(|_| ())
    }

    fn bind(&mut self, dir: Dir, identity: Stat) {
        let (handle, name) = match dir {
            Dir::Parent => return,
            Dir::Staging => (&self.staging, &self.staging_name),
            Dir::Target => (&self.target, &self.target_name),
        };
        if handle
            .as_ref()
            .is_some_and(|handle| fstat(handle.as_raw_fd()).ok() == Some(identity))
        {
            return;
        }
        // Another directory took the name between its creation and the capture: the CLI goes on with the directory
        // it captured, so the front does too, if it is a directory and not a link.
        let rebound = name
            .as_deref()
            .and_then(|name| self.directory_if(name, identity));
        match dir {
            Dir::Staging => self.staging = rebound,
            Dir::Target => self.target = rebound,
            Dir::Parent => {}
        }
    }
}

/// One of the three files, by its name in the staging directory and the target.
pub struct File<'a> {
    pub path: &'a str,
    pub bytes: &'a [u8],
}

/// The names and tokens of one transaction.
pub struct Plan<'a> {
    /// The parent's absolute path, for the paths error messages name.
    pub parent: &'a Path,
    pub target: &'a str,
    pub temp_token: &'a str,
    pub ownership_token: &'a str,
    /// Sorted by path, as the CLI's `outputs`.
    pub files: &'a [File<'a>],
}

/// `portableIdentity` of a name the front compares: NFC, then lowercase. The front decides only ASCII target names, so
/// what matters is which entries can equal one: an ASCII entry, and the three characters whose NFC form is ASCII
/// (KELVIN SIGN, GREEK QUESTION MARK, GREEK VARIA); every other non-ASCII character stays non-ASCII. None for an entry
/// that cannot equal an ASCII name.
pub fn ascii_identity(entry: &str) -> Option<String> {
    let mut identity = String::with_capacity(entry.len());
    for character in entry.chars() {
        identity.push(match character {
            '\u{212a}' => 'k',
            '\u{37e}' => ';',
            '\u{1fef}' => '`',
            other if other.is_ascii() => other.to_ascii_lowercase(),
            _ => return None,
        });
    }
    Some(identity)
}

/// The transaction from the staging directory on; Ok(()) once the manifest is published.
pub fn commit(ops: &mut dyn Ops, plan: &Plan) -> Result<(), InitError> {
    let mut state = State::default();
    let mut run = Run { ops, plan, state: &mut state };
    let raised = match run.publish() {
        Ok(()) => return Ok(()),
        Err(raised) => raised,
    };
    run.recover(raised)
}

/// The manifest among the files.
fn manifest_of<'b>(files: &'b [File<'b>]) -> &'b File<'b> {
    files
        .iter()
        .find(|file| file.path.starts_with("erden.config."))
        .expect("init writes a manifest")
}

/// `[ontology, lock]`, the CLI's `supports`.
fn supports_of<'b>(files: &'b [File<'b>]) -> [&'b File<'b>; 2] {
    let find = |path: &str| {
        files
            .iter()
            .find(|file| file.path == path)
            .expect("init writes the lock and the ontology")
    };
    [find("ontology.ttl"), find("erden.lock")]
}

#[derive(Default)]
struct State {
    staging_created: bool,
    target_created: bool,
    sentinel_created: bool,
    sentinel_rewritten: bool,
    staging_identity: Option<Stat>,
    target_identity: Option<Stat>,
    sentinel_identity: Option<Stat>,
    identities: Vec<(String, Stat)>,
    rollback_unsafe: bool,
}

struct Run<'a, 'b> {
    ops: &'a mut dyn Ops,
    plan: &'a Plan<'b>,
    state: &'a mut State,
}

const IDENTITY_UNAVAILABLE: &str = "The filesystem cannot provide safe init ownership identity";
const FILE_CHANGED: &str = "Init stopped because an installed file changed before publication";
const TARGET_CHANGED: &str = "Init stopped because the reserved target changed before publication";

impl Run<'_, '_> {
    fn staging(&self) -> String {
        format!(".{}.erden-init-{}", self.plan.target, self.plan.temp_token)
    }

    fn sentinel(&self) -> String {
        format!(".erden-init-owner-{}", self.plan.ownership_token)
    }


    fn identity(&self, path: &str) -> Option<Stat> {
        self.state
            .identities
            .iter()
            .find(|(name, _)| name == path)
            .map(|(_, identity)| *identity)
    }

    /// The absolute path of an entry, for an error message.
    fn path_of(&self, at: At) -> PathBuf {
        match at.0 {
            Dir::Parent => self.plan.parent.join(at.1),
            Dir::Staging => self.plan.parent.join(self.staging()).join(at.1),
            Dir::Target => self.plan.parent.join(self.plan.target).join(at.1),
        }
    }

    fn fs(&self, error: io::Error, syscall: &str, at: At) -> Raised {
        Raised::Fs(fs_cause(&error, syscall, &self.path_of(at)))
    }

    /// `captureIdentity`.
    fn capture(&mut self, at: At, directory: bool) -> Result<Stat, Raised> {
        let stat = self
            .ops
            .lstat(at)
            .map_err(|error| self.fs(error, "lstat", at))?;
        let kind = if directory {
            stat.is_dir()
        } else {
            stat.is_file()
        };
        if !kind || stat.dev == 0 || stat.ino == 0 {
            return Err(Raised::Init(InitError::new(
                "INIT_TRANSACTION_FAILED",
                IDENTITY_UNAVAILABLE,
                Vec::new(),
            )));
        }
        Ok(stat)
    }

    /// `sameIdentity`.
    fn same(&mut self, at: At, identity: Stat, directory: bool) -> bool {
        self.capture(at, directory)
            .is_ok_and(|actual| actual == identity)
    }

    /// `matchesFile`.
    fn matches(&mut self, at: At, identity: Stat, expected: &[u8]) -> bool {
        if !self.same(at, identity, false) {
            return false;
        }
        match self.ops.read_file(at) {
            Ok(actual) => actual == expected && self.same(at, identity, false),
            Err(_) => false,
        }
    }

    /// `removeOwned`.
    fn remove_owned(&mut self, dir: Dir, path: &str, bytes: &[u8], identity: Stat) -> bool {
        let at = At(dir, path);
        if !self.matches(at, identity, bytes) || !self.same(at, identity, false) {
            self.state.rollback_unsafe = true;
            return false;
        }
        if self.ops.rm(at).is_err() {
            self.state.rollback_unsafe = true;
            return false;
        }
        true
    }

    /// The entries of the parent with the target's portable identity, and the target's entries, as expected.
    fn reserved(&mut self, entries: &[&str]) -> Result<bool, Raised> {
        let wanted = ascii_identity(self.plan.target);
        let parent = self
            .ops
            .readdir(Dir::Parent)
            .map_err(|error| self.fs(error, "scandir", At(Dir::Parent, "")))?;
        let collisions: Vec<&String> = parent
            .iter()
            .filter(|entry| wanted.is_some() && ascii_identity(entry) == wanted)
            .collect();
        let target = self
            .ops
            .readdir(Dir::Target)
            .map_err(|error| self.fs(error, "scandir", At(Dir::Parent, self.plan.target)))?;
        Ok(collisions.len() == 1
            && collisions[0] == self.plan.target
            && target.len() == entries.len()
            && target.iter().all(|entry| entries.contains(&entry.as_str())))
    }

    /// The `try` block.
    fn publish(&mut self) -> Result<(), Raised> {
        let staging = self.staging();
        let sentinel = self.sentinel();
        let target = self.plan.target;
        let token = self.plan.ownership_token.as_bytes();
        let manifest = manifest_of(self.plan.files);
        let (manifest_path, manifest_bytes) = (manifest.path, manifest.bytes);
        let [ontology, lock] = supports_of(self.plan.files);
        let (ontology_path, ontology_bytes) = (ontology.path, ontology.bytes);
        let (lock_path, lock_bytes) = (lock.path, lock.bytes);

        self.ops
            .mkdir(At(Dir::Parent, &staging), 0o700, Dir::Staging)
            .map_err(|error| self.fs(error, "mkdir", At(Dir::Parent, &staging)))?;
        self.state.staging_created = true;
        let identity = self.capture(At(Dir::Parent, &staging), true)?;
        self.ops.bind(Dir::Staging, identity);
        self.state.staging_identity = Some(identity);
        let files = self.plan.files;
        for file in files {
            let at = At(Dir::Staging, file.path);
            self.ops
                .write_new(at, file.bytes)
                .map_err(|error| self.fs(error, "open", at))?;
            if file.path == lock_path {
                self.ops
                    .chmod(at, 0o644)
                    .map_err(|error| self.fs(error, "chmod", at))?;
            }
            let identity = self.capture(at, false)?;
            self.state.identities.push((file.path.to_owned(), identity));
        }
        if let Err(error) = self.ops.mkdir(At(Dir::Parent, target), 0o755, Dir::Target) {
            return Err(if error.raw_os_error() == Some(libc::EEXIST) {
                Raised::Init(InitError::new(
                    "INIT_TARGET_EXISTS",
                    "The target appeared during initialization; Erden did not overwrite it",
                    Vec::new(),
                ))
            } else {
                self.fs(error, "mkdir", At(Dir::Parent, target))
            });
        }
        self.state.target_created = true;
        let identity = self.capture(At(Dir::Parent, target), true)?;
        self.ops.bind(Dir::Target, identity);
        self.state.target_identity = Some(identity);
        self.ops
            .write_new(At(Dir::Target, &sentinel), token)
            .map_err(|error| self.fs(error, "open", At(Dir::Target, &sentinel)))?;
        self.state.sentinel_created = true;
        let sentinel_identity = self.capture(At(Dir::Target, &sentinel), false)?;
        self.state.sentinel_identity = Some(sentinel_identity);
        for path in [ontology_path, lock_path] {
            self.ops
                .rename(At(Dir::Staging, path), At(Dir::Target, path))
                .map_err(|error| self.fs(error, "rename", At(Dir::Staging, path)))?;
        }
        let (Some(ontology_identity), Some(lock_identity), Some(manifest_identity)) = (
            self.identity(ontology_path),
            self.identity(lock_path),
            self.identity(manifest_path),
        ) else {
            return Err(InitError::unsafe_rollback(FILE_CHANGED));
        };
        if !self.matches(At(Dir::Target, ontology_path), ontology_identity, ontology_bytes)
            || !self.matches(At(Dir::Target, lock_path), lock_identity, lock_bytes)
            || !self.matches(At(Dir::Target, &sentinel), sentinel_identity, token)
        {
            return Err(InitError::unsafe_rollback(FILE_CHANGED));
        }
        let expected = [ontology_path, lock_path, sentinel.as_str()];
        if !self.reserved(&expected)?
            || !self.matches(At(Dir::Target, &sentinel), sentinel_identity, token)
        {
            return Err(InitError::unsafe_rollback(TARGET_CHANGED));
        }
        self.ops
            .write_over(At(Dir::Target, &sentinel), manifest_bytes)
            .map_err(|error| self.fs(error, "open", At(Dir::Target, &sentinel)))?;
        self.state.sentinel_rewritten = true;
        if !self.matches(At(Dir::Target, &sentinel), sentinel_identity, manifest_bytes) {
            return Err(InitError::unsafe_rollback(
                "Init stopped because the publication sentinel changed",
            ));
        }
        if !self.remove_owned(Dir::Staging, manifest_path, manifest_bytes, manifest_identity) {
            return Err(InitError::unsafe_rollback(
                "Init could not retire its staging manifest safely",
            ));
        }
        let staging_identity = self.state.staging_identity.unwrap_or(identity);
        let target_identity = self.state.target_identity.unwrap_or(identity);
        if !self.same(At(Dir::Parent, &staging), staging_identity, true) {
            return Err(InitError::unsafe_rollback(
                "Init stopped because its staging directory ownership changed",
            ));
        }
        self.ops
            .rmdir(At(Dir::Parent, &staging))
            .map_err(|error| self.fs(error, "rmdir", At(Dir::Parent, &staging)))?;
        self.state.staging_created = false;
        if !self.reserved(&expected)?
            || !self.same(At(Dir::Parent, target), target_identity, true)
            || !self.matches(At(Dir::Target, &sentinel), sentinel_identity, manifest_bytes)
        {
            return Err(InitError::unsafe_rollback(TARGET_CHANGED));
        }
        // The support files are the last observations before publication, as in the CLI.
        for (path, identity, bytes) in [
            (ontology_path, ontology_identity, ontology_bytes),
            (lock_path, lock_identity, lock_bytes),
        ] {
            if !self.matches(At(Dir::Target, path), identity, bytes) {
                return Err(InitError::unsafe_rollback(FILE_CHANGED));
            }
        }
        self.ops
            .chmod(At(Dir::Target, &sentinel), 0o644)
            .map_err(|error| self.fs(error, "chmod", At(Dir::Target, &sentinel)))?;
        let canonical = self.capture(At(Dir::Target, &sentinel), false)?;
        if sentinel_identity.dev != canonical.dev
            || sentinel_identity.ino != canonical.ino
            || canonical.mode & 0o7777 != 0o644
            || !self.matches(At(Dir::Target, &sentinel), canonical, manifest_bytes)
        {
            return Err(InitError::unsafe_rollback(
                "Init stopped because the manifest could not be authenticated at canonical mode 0644",
            ));
        }
        self.state.sentinel_identity = Some(canonical);
        self.ops
            .rename(At(Dir::Target, &sentinel), At(Dir::Target, manifest_path))
            .map_err(|error| self.fs(error, "rename", At(Dir::Target, &sentinel)))?;
        if !self.matches(At(Dir::Target, manifest_path), canonical, manifest_bytes) {
            return Err(InitError::unsafe_rollback(
                "Init stopped because the published manifest changed",
            ));
        }
        Ok(())
    }

    /// `pathExists`: any answer but ENOENT counts as present.
    fn exists(&mut self, at: At) -> bool {
        match self.ops.lstat(at) {
            Ok(_) => true,
            Err(error) => error.raw_os_error() != Some(libc::ENOENT),
        }
    }

    /// The `catch` block: Ok(()) when the manifest was in fact published, else the error to report.
    fn recover(&mut self, raised: Raised) -> Result<(), InitError> {
        let staging = self.staging();
        let sentinel = self.sentinel();
        let target = self.plan.target;
        let manifest = manifest_of(self.plan.files);
        let (manifest_path, manifest_bytes) = (manifest.path, manifest.bytes);
        let [ontology, lock] = supports_of(self.plan.files);
        let supports = [(ontology.path, ontology.bytes), (lock.path, lock.bytes)];
        let token = self.plan.ownership_token.as_bytes();

        if let (Some(published), Some(target_identity)) =
            (self.state.sentinel_identity, self.state.target_identity)
            && supports.iter().all(|(path, _)| self.identity(path).is_some())
            && !self.exists(At(Dir::Target, &sentinel))
            && self.same(At(Dir::Parent, target), target_identity, true)
            && self.matches(At(Dir::Target, manifest_path), published, manifest_bytes)
        {
            let mut supports_published = true;
            for (path, bytes) in supports {
                let identity = self.identity(path);
                if !identity.is_some_and(|identity| self.matches(At(Dir::Target, path), identity, bytes)) {
                    supports_published = false;
                    break;
                }
            }
            let entries = self.ops.readdir(Dir::Target).unwrap_or_default();
            let expected = [supports[0].0, supports[1].0, manifest_path];
            if supports_published
                && entries.len() == expected.len()
                && entries.iter().all(|entry| expected.contains(&entry.as_str()))
            {
                return Ok(());
            }
        }
        if self.state.target_created {
            let entries = self.ops.readdir(Dir::Target).unwrap_or_default();
            let owned: Vec<&str> = supports
                .iter()
                .map(|(path, _)| *path)
                .chain(self.state.sentinel_created.then_some(sentinel.as_str()))
                .collect();
            if entries.iter().any(|entry| !owned.contains(&entry.as_str())) {
                self.state.rollback_unsafe = true;
            }
            for (path, bytes) in supports {
                if let Some(identity) = self.identity(path)
                    && entries.iter().any(|entry| entry == path)
                {
                    self.remove_owned(Dir::Target, path, bytes, identity);
                }
            }
            let sentinel_bytes = if self.state.sentinel_rewritten {
                manifest_bytes
            } else {
                token
            };
            let listed = entries.contains(&sentinel);
            if listed
                && let Some(identity) = self.state.sentinel_identity
                && self.matches(At(Dir::Target, &sentinel), identity, sentinel_bytes)
            {
                if self.ops.rm(At(Dir::Target, &sentinel)).is_err() {
                    self.state.rollback_unsafe = true;
                }
            } else if listed || self.state.sentinel_created {
                self.state.rollback_unsafe = true;
            }
            let remaining = self
                .ops
                .readdir(Dir::Target)
                .unwrap_or_else(|_| vec!["<unreadable>".to_owned()]);
            if remaining.is_empty()
                && let Some(identity) = self.state.target_identity
                && self.same(At(Dir::Parent, target), identity, true)
            {
                if self.ops.rmdir(At(Dir::Parent, target)).is_err() {
                    self.state.rollback_unsafe = true;
                }
            } else {
                self.state.rollback_unsafe = true;
            }
        }
        if self.state.staging_created {
            let staged = self
                .ops
                .readdir(Dir::Staging)
                .unwrap_or_else(|_| vec!["<unreadable>".to_owned()]);
            let files = self.plan.files;
            for file in files {
                if !staged.iter().any(|entry| entry == file.path) {
                    continue;
                }
                match self.identity(file.path) {
                    None => self.state.rollback_unsafe = true,
                    Some(identity) => {
                        self.remove_owned(Dir::Staging, file.path, file.bytes, identity);
                    }
                }
            }
            let remaining = self
                .ops
                .readdir(Dir::Staging)
                .unwrap_or_else(|_| vec!["<unreadable>".to_owned()]);
            if remaining.is_empty()
                && let Some(identity) = self.state.staging_identity
                && self.same(At(Dir::Parent, &staging), identity, true)
            {
                if self.ops.rmdir(At(Dir::Parent, &staging)).is_err() {
                    self.state.rollback_unsafe = true;
                }
            } else {
                self.state.rollback_unsafe = true;
            }
        }
        let causes = |raised: Raised| match raised {
            Raised::Fs(cause) => vec![cause],
            Raised::Init(error) => {
                let mut causes = vec![Cause {
                    code: error.code.to_owned(),
                    message: error.message.to_owned(),
                }];
                causes.extend(error.causes);
                causes
            }
        };
        if self.state.rollback_unsafe {
            return Err(InitError::new(
                "INIT_ROLLBACK_UNSAFE",
                "Init left an inert target without a published manifest because ownership changed during rollback",
                causes(raised),
            ));
        }
        Err(match raised {
            Raised::Fs(cause) => InitError::new(
                "INIT_TRANSACTION_FAILED",
                "The project could not be initialized; no scaffold was retained",
                vec![cause],
            ),
            Raised::Init(error) => error,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs;
    use std::io;
    use std::io::Write;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::{Path, PathBuf};

    use sha2::{Digest, Sha256};

    use super::{At, Dir, File, Ops, Plan, RealOps, Stat, ascii_identity, commit};
    use crate::contracts::recovery::causes_below;
    use crate::generated::init::{
        TRANSACTION_CASES, TRANSACTION_FILES, TRANSACTION_OWNERSHIP_TOKEN, TRANSACTION_TARGET,
        TRANSACTION_TEMP_TOKEN, TRANSACTION_TRACE, TRANSACTION_TREE,
    };
    use crate::hex;

    fn staging() -> String {
        format!(".{TRANSACTION_TARGET}.erden-init-{TRANSACTION_TEMP_TOKEN}")
    }

    fn is_directory(path: &Path) -> bool {
        fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
    }

    /// `ownedFiles` of the generator.
    fn owned_files(parent: &Path) -> Vec<PathBuf> {
        let mut files = Vec::new();
        for name in [staging(), TRANSACTION_TARGET.to_owned()] {
            let directory = parent.join(name);
            if is_directory(&directory) {
                let mut entries: Vec<PathBuf> = fs::read_dir(&directory)
                    .unwrap()
                    .map(|entry| entry.unwrap().path())
                    .collect();
                entries.sort();
                files.extend(
                    entries
                        .into_iter()
                        .filter(|path| fs::symlink_metadata(path).unwrap().is_file()),
                );
            }
        }
        files
    }

    /// `tamper` of the generator.
    fn tamper(action: &str, parent: &Path) {
        match action {
            "overwrite" => {
                // Truncated and rewritten in place: the same inode, other bytes.
                for file in owned_files(parent) {
                    let mut handle = fs::OpenOptions::new()
                        .write(true)
                        .truncate(true)
                        .open(file)
                        .unwrap();
                    handle.write_all(b"tampered\n").unwrap();
                }
            }
            "extra" => {
                for name in [TRANSACTION_TARGET.to_owned(), staging()] {
                    if is_directory(&parent.join(&name)) {
                        fs::write(parent.join(name).join("extra"), "x").unwrap();
                        return;
                    }
                }
            }
            "chmod" => {
                for file in owned_files(parent) {
                    fs::set_permissions(file, fs::Permissions::from_mode(0o640)).unwrap();
                }
            }
            "swap-target" => {
                let target = parent.join(TRANSACTION_TARGET);
                if is_directory(&target) {
                    fs::rename(&target, parent.join("moved-target")).unwrap();
                    fs::create_dir(&target).unwrap();
                    fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
                }
            }
            "link-staging" => {
                let staging = parent.join(staging());
                if is_directory(&staging) {
                    fs::rename(&staging, parent.join("moved-staging")).unwrap();
                    symlink("moved-staging", &staging).unwrap();
                }
            }
            other => panic!("unknown action {other}"),
        }
    }

    /// `treeOf` of the generator.
    fn tree(parent: &Path) -> Vec<String> {
        fn walk(directory: &Path, prefix: &str, lines: &mut Vec<String>) {
            let mut names: Vec<String> = fs::read_dir(directory)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            for name in names {
                let path = directory.join(&name);
                let meta = fs::symlink_metadata(&path).unwrap();
                let mode = format!("{:04o}", meta.permissions().mode() & 0o7777);
                let relative = format!("{prefix}{name}");
                if meta.file_type().is_symlink() {
                    let link = fs::read_link(&path).unwrap();
                    lines.push(format!("{relative} link {}", link.display()));
                } else if meta.is_dir() {
                    lines.push(format!("{relative} dir {mode}"));
                    walk(&path, &format!("{relative}/"), lines);
                } else {
                    let digest = hex(&Sha256::digest(fs::read(&path).unwrap()));
                    lines.push(format!("{relative} file {mode} {digest}"));
                }
            }
        }
        let mut lines = Vec::new();
        walk(parent, "", &mut lines);
        lines
    }

    /// The real operations, each call counted under the CLI's name for it, with one fault.
    struct Traced<'a> {
        real: RealOps,
        parent: &'a Path,
        counts: HashMap<&'static str, u32>,
        trace: Vec<&'static str>,
        fault: Option<(&'static str, u32, &'static str)>,
    }

    impl Traced<'_> {
        fn call(&mut self, op: &'static str) -> io::Result<()> {
            let nth = self.counts.entry(op).or_insert(0);
            *nth += 1;
            let nth = *nth;
            self.trace.push(op);
            if let Some((fault_op, fault_nth, action)) = self.fault
                && fault_op == op
                && fault_nth == nth
            {
                if action == "fail" {
                    return Err(io::Error::from_raw_os_error(libc::EIO));
                }
                tamper(action, self.parent);
            }
            Ok(())
        }
    }

    impl Ops for Traced<'_> {
        fn lstat(&mut self, at: At) -> io::Result<Stat> {
            self.call("lstat")?;
            self.real.lstat(at)
        }
        fn mkdir(&mut self, at: At, mode: u32, opens: Dir) -> io::Result<()> {
            self.call("mkdir")?;
            self.real.mkdir(at, mode, opens)
        }
        fn write_new(&mut self, at: At, bytes: &[u8]) -> io::Result<()> {
            self.call("writeFile")?;
            self.real.write_new(at, bytes)
        }
        fn write_over(&mut self, at: At, bytes: &[u8]) -> io::Result<()> {
            self.call("writeFile")?;
            self.real.write_over(at, bytes)
        }
        fn chmod(&mut self, at: At, mode: u32) -> io::Result<()> {
            self.call("chmod")?;
            self.real.chmod(at, mode)
        }
        fn read_file(&mut self, at: At) -> io::Result<Vec<u8>> {
            self.call("readFile")?;
            self.real.read_file(at)
        }
        fn rename(&mut self, from: At, to: At) -> io::Result<()> {
            self.call("rename")?;
            self.real.rename(from, to)
        }
        fn readdir(&mut self, dir: Dir) -> io::Result<Vec<String>> {
            self.call("readdir")?;
            self.real.readdir(dir)
        }
        fn rm(&mut self, at: At) -> io::Result<()> {
            self.call("rm")?;
            self.real.rm(at)
        }
        fn rmdir(&mut self, at: At) -> io::Result<()> {
            self.call("rmdir")?;
            self.real.rmdir(at)
        }
        fn bind(&mut self, dir: Dir, identity: Stat) {
            self.real.bind(dir, identity);
        }
    }

    struct Outcome {
        trace: Vec<&'static str>,
        code: &'static str,
        message: &'static str,
        causes: Vec<(String, String)>,
        tree: Vec<String>,
    }

    fn run(scratch: &Path, fault: Option<(&'static str, u32, &'static str)>) -> Outcome {
        let parent = scratch.join("parent");
        let _ = fs::remove_dir_all(&parent);
        fs::create_dir(&parent).unwrap();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
        let files: Vec<File> = TRANSACTION_FILES
            .iter()
            .map(|(path, text)| File {
                path,
                bytes: text.as_bytes(),
            })
            .collect();
        let plan = Plan {
            parent: &parent,
            target: TRANSACTION_TARGET,
            temp_token: TRANSACTION_TEMP_TOKEN,
            ownership_token: TRANSACTION_OWNERSHIP_TOKEN,
            files: &files,
        };
        let mut ops = Traced {
            real: RealOps::open(&parent).unwrap(),
            parent: &parent,
            counts: HashMap::new(),
            trace: Vec::new(),
            fault,
        };
        let result = commit(&mut ops, &plan);
        let (code, message, causes) = match result {
            Ok(()) => ("", "", Vec::new()),
            Err(error) => (
                error.code,
                error.message,
                causes_below(&error.causes)
                    .unwrap()
                    .into_iter()
                    .map(|cause| (cause.code, cause.message))
                    .collect(),
            ),
        };
        Outcome {
            trace: ops.trace,
            code,
            message,
            causes,
            tree: tree(&parent),
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("erden-front-init-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    /// Without a fault: the CLI's operations in its order, and its tree.
    #[test]
    fn commits_as_the_cli_does() {
        // SAFETY: umask has no preconditions; the CLI's cases were recorded under 022.
        unsafe { libc::umask(0o022) };
        let scratch = scratch("commit");
        let outcome = run(&scratch, None);
        assert_eq!((outcome.code, outcome.message), ("", ""));
        assert_eq!(outcome.trace, TRANSACTION_TRACE);
        assert_eq!(outcome.tree, TRANSACTION_TREE);
        fs::remove_dir_all(scratch).unwrap();
    }

    /// The faults whose outcome has the CLI's code and message and another cause. In each the target was swapped
    /// for another directory between two changes the CLI makes by path: the CLI makes the change in the directory
    /// swapped in (creating its ownership sentinel there, or finding no sentinel there to rewrite or rename) and a
    /// later check fails, where the front makes it in the directory it created and the check that follows fails.
    const CAUSE_DIFFERS: &[(&str, u32, &str)] = &[
        ("writeFile", 4, "swap-target"),
        ("writeFile", 5, "swap-target"),
        ("rename", 3, "swap-target"),
    ];

    /// Every operation failing, and the tree tampered with before every operation: the CLI's error, causes and tree,
    /// except the tree where a directory was swapped, where the front works in its own directories.
    #[test]
    fn faults_end_as_the_cli_ends() {
        // SAFETY: as above.
        unsafe { libc::umask(0o022) };
        let scratch = scratch("faults");
        let mut differences = Vec::new();
        for case in TRANSACTION_CASES {
            let outcome = run(&scratch, Some((case.op, case.nth, case.action)));
            let expected_causes: Vec<(String, String)> = case
                .causes
                .iter()
                .map(|(code, message)| ((*code).to_owned(), (*message).to_owned()))
                .collect();
            let label = format!("{} #{} {}", case.op, case.nth, case.action);
            if (outcome.code, outcome.message) != (case.code, case.message) {
                differences.push(format!(
                    "{label}: {} {} != {} {}",
                    outcome.code, outcome.message, case.code, case.message
                ));
            } else if outcome.causes != expected_causes && !CAUSE_DIFFERS.contains(&(case.op, case.nth, case.action)) {
                differences.push(format!("{label}: causes {:?} != {expected_causes:?}", outcome.causes));
            } else if let Some(tree) = case.tree
                && outcome.tree != tree
            {
                differences.push(format!("{label}: tree {:?} != {tree:?}", outcome.tree));
            }
        }
        fs::remove_dir_all(scratch).unwrap();
        assert!(differences.is_empty(), "{}", differences.join("\n"));
    }

    /// A swapped target never receives the front's files, and what was swapped out is left as it was.
    #[test]
    fn writes_only_into_its_own_directories() {
        // SAFETY: as above.
        unsafe { libc::umask(0o022) };
        let scratch = scratch("swaps");
        // A target swapped in before the transaction captures its identity is the directory it captures, and works
        // in, as the CLI does; after that, a swapped-in target never receives a file.
        let position = |op: &str, nth: u32| {
            TRANSACTION_TRACE
                .iter()
                .enumerate()
                .filter(|(_, traced)| **traced == op)
                .nth(nth as usize - 1)
                .map(|(index, _)| index)
                .unwrap()
        };
        let captured = position("mkdir", 2) + 1;
        for case in TRANSACTION_CASES
            .iter()
            .filter(|case| case.action == "swap-target" && position(case.op, case.nth) > captured)
        {
            let outcome = run(&scratch, Some((case.op, case.nth, case.action)));
            let parent = scratch.join("parent");
            // The directory swapped in is the attacker's: the front put nothing there but what it removes again.
            if is_directory(&parent.join("moved-target")) {
                let swapped_in = parent.join(TRANSACTION_TARGET);
                let entries: Vec<_> = fs::read_dir(&swapped_in)
                    .map(|entries| entries.map(|entry| entry.unwrap().file_name()).collect())
                    .unwrap_or_default();
                assert!(
                    entries.is_empty(),
                    "{} #{}: the front wrote into the swapped-in target: {entries:?} ({})",
                    case.op,
                    case.nth,
                    outcome.code
                );
            }
        }
        fs::remove_dir_all(scratch).unwrap();
    }

    #[test]
    fn compares_entries_as_portable_identities() {
        assert_eq!(ascii_identity("Project"), Some("project".to_owned()));
        assert_eq!(ascii_identity("café"), None);
        assert_eq!(ascii_identity("\u{fffd}"), None);
        assert_eq!(ascii_identity("\u{212a}it"), Some("kit".to_owned()));
        assert_eq!(ascii_identity("a\u{37e}\u{1fef}"), Some("a;`".to_owned()));
    }
}
