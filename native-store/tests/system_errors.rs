//! A failed descriptor operation's cause has Node.js's message (`<code>: <description>, <syscall>`). The operations
//! here go through `Descriptor`, the methods the store itself calls for every descriptor operation (its clippy.toml
//! disallows the untagged ones), and fail on /dev/null and /dev/full as they did in Node.js when
//! scripts/capture-system-errors.mjs captured tests/goldens/system-error-probes.json. A path operation's cause keeps
//! only the code (`causesBelow` blanks the message, which holds the absolute path).
#![cfg(target_os = "linux")]

use std::fs::{File, OpenOptions};

use erden_store::commit::{Committed, commit};
use erden_store::store::error::{Cause, Descriptor};

/// The probes write on purpose.
#[allow(clippy::disallowed_methods)]
const COMMITTED: Committed = commit();

fn golden(name: &str) -> String {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/goldens/system-error-probes.json"
    ))
    .expect("the probes golden");
    let probes: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    probes[name].as_str().expect(name).to_owned()
}

fn cause_of<T: std::fmt::Debug>(result: std::io::Result<T>) -> Cause {
    Cause::io(&result.expect_err("the operation fails"))
}

/// Opens an existing device for writing: the probe writes nothing that persists.
#[allow(clippy::disallowed_methods)]
fn write_only(path: &str) -> File {
    OpenOptions::new().write(true).open(path).expect(path)
}

#[test]
fn descriptor_failures_have_node_messages() {
    let read_only = File::open("/dev/null").expect("/dev/null");
    let fsync = cause_of(read_only.fsync());
    assert_eq!(fsync.code, "EINVAL");
    assert_eq!(fsync.message, golden("fsync"));
    let write = cause_of(read_only.write_every(&COMMITTED, b"x"));
    assert_eq!(write.code, "EBADF");
    assert_eq!(write.message, golden("write"));
    let read = cause_of(write_only("/dev/null").read_some(&mut [0u8; 1]));
    assert_eq!(read.code, "EBADF");
    assert_eq!(read.message, golden("read"));
    // The dependency-state and lock stages write with `write_some`, the store's files with `write_every`.
    for result in [
        write_only("/dev/full")
            .write_some(&COMMITTED, b"x")
            .map(|_| ()),
        write_only("/dev/full").write_every(&COMMITTED, b"x"),
    ] {
        let enospc = cause_of(result);
        assert_eq!(enospc.code, "ENOSPC");
        assert_eq!(enospc.message, golden("enospc"));
    }
    // The error keeps its kind.
    let error = read_only.fsync().expect_err("fails");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
}

#[test]
fn path_failures_keep_only_the_code() {
    let cause = cause_of(File::open("/var/empty/no-such-file"));
    assert_eq!(cause.code, "ENOENT");
    assert_eq!(cause.message, "");
}
