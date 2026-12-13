//! Reading a file as `readCliQueryFile` (apps/cli/src/query.ts) does: a regular file only, never through a final
//! symbolic link, the opened file the one that was checked, and at most `maximum + 1` bytes read.
//!
//! The Node.js CLI reads a query file and a competency question's expected results this way. native-query reads every
//! project file it reads this way too (with no bound where the Node.js CLI reads the whole file), so that a symbolic
//! link, a FIFO, a device or a file replaced between the check and the read is refused instead of followed, waited on
//! or read past its check. Where the Node.js CLI would read such a file and native-query refuses, the caller runs the
//! Node.js CLI.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

fn refused(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, what.to_owned())
}

/// The file's bytes, at most `maximum + 1` of them when `maximum` is given (so a larger file is seen as larger, never
/// read whole). An error for anything but a regular file reached without a final symbolic link.
pub fn read_regular_file(path: &Path, maximum: Option<u64>) -> io::Result<Vec<u8>> {
    let before = fs::symlink_metadata(path)?;
    if !before.file_type().is_file() {
        return Err(refused("not a regular file"));
    }
    let file = open(path)?;
    let opened = file.metadata()?;
    if !opened.file_type().is_file() || !same_file(&before, &opened) {
        return Err(refused("the file changed while it was opened"));
    }
    let mut bytes = Vec::new();
    match maximum {
        Some(maximum) => {
            file.take(maximum.saturating_add(1))
                .read_to_end(&mut bytes)?;
        }
        None => {
            (&file).read_to_end(&mut bytes)?;
        }
    }
    Ok(bytes)
}

#[cfg(unix)]
fn open(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    // O_NONBLOCK: a FIFO swapped in after the check makes the open return instead of waiting for a writer; the
    // identity check then refuses it. A regular file ignores the flag.
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
}

#[cfg(unix)]
fn same_file(before: &fs::Metadata, opened: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    before.dev() == opened.dev() && before.ino() == opened.ino()
}

#[cfg(not(unix))]
fn open(_path: &Path) -> io::Result<File> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "guarded reads are ported for Unix only",
    ))
}

#[cfg(not(unix))]
fn same_file(_before: &fs::Metadata, _opened: &fs::Metadata) -> bool {
    false
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn reads_regular_files_only() {
        let scratch =
            std::env::temp_dir().join(format!("erden-query-guarded-{}", std::process::id()));
        let _ = fs::remove_dir_all(&scratch);
        fs::create_dir_all(&scratch).unwrap();
        let file = scratch.join("file");
        fs::write(&file, b"0123456789").unwrap();
        assert_eq!(read_regular_file(&file, None).unwrap(), b"0123456789");
        assert_eq!(read_regular_file(&file, Some(4)).unwrap(), b"01234");
        assert_eq!(read_regular_file(&file, Some(10)).unwrap(), b"0123456789");
        let link = scratch.join("link");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(read_regular_file(&link, None).is_err());
        let fifo = scratch.join("fifo");
        let name = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        // Refused at once, never waiting for a writer.
        assert!(read_regular_file(&fifo, None).is_err());
        assert!(read_regular_file(&scratch, None).is_err());
        assert!(read_regular_file(&scratch.join("missing"), None).is_err());
        let _ = fs::remove_dir_all(&scratch);
    }

    #[test]
    fn a_file_larger_than_the_bound_is_read_to_the_bound() {
        let scratch =
            std::env::temp_dir().join(format!("erden-query-guarded-grow-{}", std::process::id()));
        let _ = fs::remove_dir_all(&scratch);
        fs::create_dir_all(&scratch).unwrap();
        let file = scratch.join("large");
        // No size is checked before the read: however large the file is, or grows to, the read stops at the bound.
        fs::write(&file, vec![b'x'; 2_048_000]).unwrap();
        assert_eq!(read_regular_file(&file, Some(4096)).unwrap().len(), 4097);
        let _ = fs::remove_dir_all(&scratch);
    }
}

/// Every read of a file's content in this crate goes through [`read_regular_file`]: a test fails on any other. The
/// differential harness (src/harness.rs, src/bin/) reads the committed corpus and goldens, and is exempt; a line that
/// reads a pipe says so with a `guarded-reader: not a file` comment on it or the line before.
#[cfg(test)]
mod no_other_reads {
    use std::fs;
    use std::path::Path;

    const FORBIDDEN: [&str; 7] = [
        "fs::read(",
        "fs::read_to_string(",
        "File::open(",
        "OpenOptions::new()",
        ".read_to_end(",
        ".read_to_string(",
        "fs::File::open(",
    ];
    const EXEMPT: [&str; 2] = ["guarded.rs", "harness.rs"];

    fn visit(directory: &Path, found: &mut Vec<String>) {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if path.file_name().is_some_and(|name| name != "bin") {
                    visit(&path, found);
                }
                continue;
            }
            let name = path.file_name().unwrap().to_str().unwrap();
            if !name.ends_with(".rs") || EXEMPT.contains(&name) {
                continue;
            }
            // guarded-reader: not a file read of the crate (this test reads its own sources).
            let text = fs::read_to_string(&path).unwrap();
            let lines: Vec<&str> = text.lines().collect();
            for (index, line) in lines.iter().enumerate() {
                let allowed = |line: &str| line.contains("guarded-reader: not a file");
                if FORBIDDEN.iter().any(|pattern| line.contains(pattern))
                    && !allowed(line)
                    && !(index > 0 && allowed(lines[index - 1]))
                {
                    found.push(format!("{}:{}: {}", path.display(), index + 1, line.trim()));
                }
            }
        }
    }

    #[test]
    fn files_are_read_only_through_the_guarded_reader() {
        let mut found = Vec::new();
        visit(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
        );
        assert!(
            found.is_empty(),
            "read through crate::guarded::read_regular_file instead:\n{}",
            found.join("\n")
        );
    }
}
