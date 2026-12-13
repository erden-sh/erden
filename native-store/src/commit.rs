//! The boundary between deciding and committing. A command that may still hand the Node.js CLI the run decides first,
//! reading only; then it calls [`commit`], the one way to get a [`Committed`]. Every operation in this crate that
//! writes, chmods, renames, links, creates or deletes is a method of [`Committed`] or takes one (the descriptor writes
//! and chmods of `store::error::Descriptor`, and the extractor's filesystem in `store::put`, which holds one), and
//! clippy.toml disallows the standard library's and the package format's mutating calls everywhere else, and
//! [`commit`] itself: no code path in this crate can change a store, a project, its lock or its install without a
//! token its caller made. native-cli calls [`commit`] in one place (`commands::install::common::commit`), which its own
//! clippy.toml enforces.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;

/// Proof that the caller has decided: nothing after it hands the run off. Only [`commit`] makes one.
#[derive(Debug)]
pub struct Committed {
    _sealed: (),
}

/// The end of the decide phase: from here the caller may write.
pub const fn commit() -> Committed {
    Committed { _sealed: () }
}

#[allow(clippy::disallowed_methods)]
impl Committed {
    /// `fs.rename`.
    pub fn rename(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
        fs::rename(from, to)
    }

    /// `fs.link`.
    pub fn hard_link(&self, original: impl AsRef<Path>, link: impl AsRef<Path>) -> io::Result<()> {
        fs::hard_link(original, link)
    }

    /// `fs.unlink`.
    pub fn remove_file(&self, path: impl AsRef<Path>) -> io::Result<()> {
        fs::remove_file(path)
    }

    /// `fs.rmdir`.
    pub fn remove_dir(&self, path: impl AsRef<Path>) -> io::Result<()> {
        fs::remove_dir(path)
    }

    /// `fs.rm(path, { recursive: true })`.
    pub fn remove_dir_all(&self, path: impl AsRef<Path>) -> io::Result<()> {
        fs::remove_dir_all(path)
    }

    /// `fs.mkdir(path, { mode })`: one directory, created exclusively.
    pub fn create_dir(&self, path: impl AsRef<Path>, mode: u32) -> io::Result<()> {
        fs::DirBuilder::new().mode(mode).create(path)
    }

    /// `fs.mkdir(path, { recursive: true, mode })`.
    pub fn create_dir_all(&self, path: impl AsRef<Path>, mode: u32) -> io::Result<()> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(mode)
            .create(path)
    }

    /// `fs.open(path, 'wx', mode)`: a new file, created exclusively and opened for writing.
    pub fn create_new(&self, path: impl AsRef<Path>, mode: u32) -> io::Result<File> {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(path)
    }
}
