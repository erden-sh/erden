//! Directory watches for tier 1. A quiet watch means no metadata read and no parse.
//! Overflow, a failed watch, or a disappeared directory is dirty: the caller stats and,
//! if that is not enough, recomputes. This is Linux inotify via libc, which the binary
//! already links. No new crate.

use std::ffi::{CString, c_char, c_int};
use std::fs;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

const IN_NONBLOCK: c_int = 0x800;
const IN_CLOEXEC: c_int = 0x8_0000;
const IN_MODIFY: u32 = 0x2;
const IN_ATTRIB: u32 = 0x4;
const IN_CLOSE_WRITE: u32 = 0x8;
const IN_MOVED_FROM: u32 = 0x40;
const IN_MOVED_TO: u32 = 0x80;
const IN_CREATE: u32 = 0x100;
const IN_DELETE: u32 = 0x200;
const IN_DELETE_SELF: u32 = 0x400;
const IN_MOVE_SELF: u32 = 0x800;
const IN_Q_OVERFLOW: u32 = 0x4000;
const IN_IGNORED: u32 = 0x8000;
const IN_ONLYDIR: u32 = 0x100_0000;
const WATCH_MASK: u32 = IN_MODIFY
    | IN_ATTRIB
    | IN_CLOSE_WRITE
    | IN_MOVED_FROM
    | IN_MOVED_TO
    | IN_CREATE
    | IN_DELETE
    | IN_DELETE_SELF
    | IN_MOVE_SELF
    | IN_ONLYDIR;

unsafe extern "C" {
    fn inotify_init1(flags: c_int) -> c_int;
    fn inotify_add_watch(fd: c_int, pathname: *const c_char, mask: u32) -> c_int;
    fn read(fd: c_int, buf: *mut u8, count: usize) -> isize;
    fn close(fd: c_int) -> c_int;
}

pub struct Watch {
    fd: c_int,
}

impl Watch {
    /// Watch `root` and every directory under it. inotify is not recursive, and the scale
    /// and layer fixtures keep sources in subdirectories. A failed watch is `None`; the
    /// caller then stats instead of trusting silence.
    pub fn arm_tree(root: &Path) -> Option<Self> {
        let fd = unsafe { inotify_init1(IN_NONBLOCK | IN_CLOEXEC) };
        if fd < 0 {
            return None;
        }
        if !add_tree(fd, root) {
            unsafe { close(fd) };
            return None;
        }
        Some(Self { fd })
    }

    /// True when an event arrived, the queue overflowed, or the watch is unusable.
    pub fn dirty(&self) -> bool {
        let mut buf = [0u8; 4096];
        let mut dirty = false;
        loop {
            let read = unsafe { read(self.fd, buf.as_mut_ptr(), buf.len()) };
            if read < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == ErrorKind::WouldBlock {
                    return dirty;
                }
                return true;
            }
            if read == 0 {
                return true;
            }
            let mut offset = 0usize;
            let total = read as usize;
            while offset + 16 <= total {
                let mask =
                    u32::from_ne_bytes(buf[offset + 4..offset + 8].try_into().unwrap_or([0; 4]));
                let name =
                    u32::from_ne_bytes(buf[offset + 12..offset + 16].try_into().unwrap_or([0; 4]))
                        as usize;
                if mask & (IN_Q_OVERFLOW | IN_IGNORED) != 0 {
                    return true;
                }
                if mask & WATCH_MASK != 0 {
                    dirty = true;
                }
                offset = offset.saturating_add(16).saturating_add(name);
            }
        }
    }
}

fn add_tree(fd: c_int, dir: &Path) -> bool {
    let Ok(path) = CString::new(dir.as_os_str().as_bytes()) else {
        return false;
    };
    if unsafe { inotify_add_watch(fd, path.as_ptr(), WATCH_MASK) } < 0 {
        return false;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let Ok(file_type) = entry.file_type() else {
            return false;
        };
        if file_type.is_dir() && !add_tree(fd, &entry.path()) {
            return false;
        }
    }
    true
}

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe { close(self.fd) };
    }
}
