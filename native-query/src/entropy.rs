//! Erden's deterministic engine entropy.
//!
//! The Node.js CLI's local query worker (packages/ontology/src/local-query/worker.ts) replaces
//! `crypto.getRandomValues` with an xorshift128 stream seeded from the SHA-256 of the dataset's N-Quads, one byte per
//! draw, before the pinned Oxigraph WebAssembly loads. Oxigraph draws every blank-node identifier it mints (the loader
//! renames each blank node, `BNODE()`, CONSTRUCT templates) from `rand`'s thread generator, which seeds itself, and
//! reseeds after 64 KiB of output, from getrandom; so the same stream gives the same labels.
//!
//! This crate is built with `--cfg getrandom_backend="custom"` (native-query/.cargo/config.toml here, RUSTFLAGS in
//! native-cli's builds), so getrandom 0.3 calls
//! `__getrandom_v03_custom` below. While the calling thread has a seed set ([`Seeded`]), it serves the xorshift
//! stream; otherwise it serves the operating system's entropy, so nothing else in a process that links this crate
//! becomes predictable. A batch runs on a fresh thread, so `rand`'s thread generator starts from the seed exactly as a
//! fresh worker's WebAssembly instance does.

use std::cell::Cell;

thread_local! {
    static STATE: Cell<Option<[u32; 4]>> = const { Cell::new(None) };
}

/// The xorshift128 state of a 64-hex-digit seed; a zero word becomes 0x9e3779b9, as in the worker.
pub fn seed_state(seed_hex: &str) -> [u32; 4] {
    let mut state = [0u32; 4];
    for (index, slot) in state.iter_mut().enumerate() {
        let word = seed_hex
            .get(index * 8..index * 8 + 8)
            .and_then(|text| u32::from_str_radix(text, 16).ok());
        *slot = match word {
            Some(0) | None => 0x9e37_79b9,
            Some(value) => value,
        };
    }
    state
}

fn next_random(state: &mut [u32; 4]) -> u32 {
    let mut t = state[3];
    let s = state[0];
    state[3] = state[2];
    state[2] = state[1];
    state[1] = s;
    t ^= t << 11;
    t ^= t >> 8;
    state[0] = t ^ s ^ (s >> 19);
    state[0]
}

/// The seed of the current thread while it lives; the thread's draws come from the stream until it is dropped.
pub struct Seeded(());

impl Seeded {
    pub fn new(seed_hex: &str) -> Self {
        STATE.with(|cell| cell.set(Some(seed_state(seed_hex))));
        Seeded(())
    }
}

impl Drop for Seeded {
    fn drop(&mut self) {
        STATE.with(|cell| cell.set(None));
    }
}

/// Fills `buffer` from the current thread's stream; false when the thread has no seed.
fn fill_seeded(buffer: &mut [u8]) -> bool {
    STATE.with(|cell| {
        let Some(mut state) = cell.get() else {
            return false;
        };
        for byte in buffer.iter_mut() {
            *byte = (next_random(&mut state) & 0xff) as u8;
        }
        cell.set(Some(state));
        true
    })
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn fill_os(buffer: &mut [u8]) -> bool {
    let mut filled = 0;
    while filled < buffer.len() {
        // SAFETY: the pointer and length name the unfilled tail of `buffer`.
        let read = unsafe {
            libc::getrandom(
                buffer[filled..].as_mut_ptr().cast(),
                buffer.len() - filled,
                0,
            )
        };
        if read < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return false;
        }
        filled += read as usize;
    }
    true
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
fn fill_os(buffer: &mut [u8]) -> bool {
    for chunk in buffer.chunks_mut(256) {
        // SAFETY: getentropy writes at most 256 bytes, the chunk's length.
        if unsafe { libc::getentropy(chunk.as_mut_ptr().cast(), chunk.len()) } != 0 {
            return false;
        }
    }
    true
}

#[cfg(windows)]
fn fill_os(buffer: &mut [u8]) -> bool {
    #[link(name = "bcryptprimitives", kind = "raw-dylib")]
    unsafe extern "system" {
        fn ProcessPrng(data: *mut u8, length: usize) -> i32;
    }
    // SAFETY: ProcessPrng fills exactly `length` bytes and always succeeds.
    unsafe { ProcessPrng(buffer.as_mut_ptr(), buffer.len()) };
    true
}

/// getrandom 0.3's custom backend.
///
/// # Safety
/// getrandom calls it with a writable buffer of `len` bytes.
#[unsafe(no_mangle)]
unsafe extern "Rust" fn __getrandom_v03_custom(
    dest: *mut u8,
    len: usize,
) -> Result<(), getrandom::Error> {
    if len == 0 {
        return Ok(());
    }
    // SAFETY: getrandom passes a valid, writable buffer of `len` bytes.
    let buffer = unsafe { std::slice::from_raw_parts_mut(dest, len) };
    if fill_seeded(buffer) || fill_os(buffer) {
        Ok(())
    } else {
        Err(getrandom::Error::UNSUPPORTED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_entropy_without_a_seed() {
        let mut first = [0u8; 32];
        let mut second = [0u8; 32];
        getrandom::fill(&mut first).unwrap();
        getrandom::fill(&mut second).unwrap();
        assert_ne!(first, second);
    }

    #[test]
    fn the_stream_with_a_seed() {
        let seed = "00000000".repeat(8);
        let _seeded = Seeded::new(&seed);
        let mut bytes = [0u8; 4];
        getrandom::fill(&mut bytes).unwrap();
        let mut state = [0x9e37_79b9; 4];
        let expected: Vec<u8> = (0..4)
            .map(|_| (next_random(&mut state) & 0xff) as u8)
            .collect();
        assert_eq!(bytes.to_vec(), expected);
    }
}
