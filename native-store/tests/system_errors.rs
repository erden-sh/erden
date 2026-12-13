//! A failed descriptor operation's cause has Node.js's message (`<code>: <description>, <syscall>`): the operations
//! here fail on /dev/null as they did in Node.js when scripts/capture-system-errors.mjs captured
//! tests/goldens/system-error-probes.json. A path operation's cause keeps only the code (`causesBelow` blanks the
//! message, which holds the absolute path).
#![cfg(target_os = "linux")]

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};

use erden_store::store::error::{Cause, Syscall};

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

#[test]
fn descriptor_failures_have_node_messages() {
    let read_only = File::open("/dev/null").expect("/dev/null");
    let mut write_only = OpenOptions::new()
        .write(true)
        .open("/dev/null")
        .expect("/dev/null");
    let fsync = cause_of(read_only.sync_all().syscall("fsync"));
    assert_eq!(fsync.code, "EINVAL");
    assert_eq!(fsync.message, golden("fsync"));
    let write = cause_of((&read_only).write_all(b"x").syscall("write"));
    assert_eq!(write.code, "EBADF");
    assert_eq!(write.message, golden("write"));
    let read = cause_of(write_only.read(&mut [0u8; 1]).syscall("read"));
    assert_eq!(read.code, "EBADF");
    assert_eq!(read.message, golden("read"));
    // The error keeps its kind.
    let error = read_only.sync_all().syscall("fsync").expect_err("fails");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
}

#[test]
fn path_failures_keep_only_the_code() {
    let cause = cause_of(File::open("/var/empty/no-such-file"));
    assert_eq!(cause.code, "ENOENT");
    assert_eq!(cause.message, "");
}
