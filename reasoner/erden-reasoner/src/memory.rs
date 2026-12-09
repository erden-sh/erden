//! The worker's memory budget: a hard ceiling on the bytes the worker's heap holds at once.
//!
//! The request's own limits (axioms, inferences, wall time) do not bound memory: a saturation can
//! fill the host's memory long before its time is up, and the operating system then kills the
//! worker, or whatever else it picks. The worker therefore counts every allocation, and when the
//! count would pass the budget it stops itself with [`MEMORY_EXIT_CODE`]; the supervisor turns
//! that into a `budget-exhausted` refusal with the diagnostic `memory-budget`. The budget is a
//! deployment setting like the other limits, read from [`MAX_MEMORY_ENV`], and never part of a
//! request or of any identity.
//!
//! The count is of requested bytes. The process's resident size is a little above it (allocator
//! bookkeeping, thread stacks, the executable), by an amount that does not grow with the budget.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The variable that sets the budget, in bytes.
pub const MAX_MEMORY_ENV: &str = "ERDEN_REASONER_MAX_MEMORY_BYTES";
/// The budget when the variable is unset: 4 GiB, above what a 64 MiB request and its answer need.
pub const DEFAULT_MAX_MEMORY_BYTES: u64 = 4 * 1024 * 1024 * 1024;
pub const MIN_MAX_MEMORY_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_MAX_MEMORY_BYTES: u64 = 64 * 1024 * 1024 * 1024;
/// The worker's exit code when it stops itself at the budget.
pub const MEMORY_EXIT_CODE: i32 = 4;

static ALLOCATED: AtomicUsize = AtomicUsize::new(0);
static LIMIT: AtomicUsize = AtomicUsize::new(usize::MAX);

/// The system allocator, counting. Without [`set_limit`] it never refuses.
pub struct BoundedAllocator;

/// Counts `size` more bytes, and ends the process if that passes the budget.
fn charge(size: usize) {
    let held = ALLOCATED.fetch_add(size, Ordering::Relaxed);
    if held.saturating_add(size) > LIMIT.load(Ordering::Relaxed) {
        exhausted();
    }
}

fn release(size: usize) {
    ALLOCATED.fetch_sub(size, Ordering::Relaxed);
}

/// Ends the process with [`MEMORY_EXIT_CODE`]. The budget is lifted first, so nothing the exit
/// itself allocates comes back here.
fn exhausted() -> ! {
    LIMIT.store(usize::MAX, Ordering::Relaxed);
    std::process::exit(MEMORY_EXIT_CODE)
}

// SAFETY: every call is passed to `System` unchanged; the counters only observe the sizes.
unsafe impl GlobalAlloc for BoundedAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        charge(layout.size());
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract.
        let pointer = unsafe { System.alloc(layout) };
        if pointer.is_null() && LIMIT.load(Ordering::Relaxed) != usize::MAX {
            exhausted();
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        charge(layout.size());
        // SAFETY: the caller upholds `GlobalAlloc::alloc_zeroed`'s contract.
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if pointer.is_null() && LIMIT.load(Ordering::Relaxed) != usize::MAX {
            exhausted();
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: the caller upholds `GlobalAlloc::dealloc`'s contract.
        unsafe { System.dealloc(pointer, layout) };
        release(layout.size());
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let old_size = layout.size();
        if new_size > old_size {
            charge(new_size - old_size);
        }
        // SAFETY: the caller upholds `GlobalAlloc::realloc`'s contract.
        let moved = unsafe { System.realloc(pointer, layout, new_size) };
        if moved.is_null() {
            if LIMIT.load(Ordering::Relaxed) != usize::MAX {
                exhausted();
            }
            if new_size > old_size {
                release(new_size - old_size);
            }
        } else if new_size < old_size {
            release(old_size - new_size);
        }
        moved
    }
}

/// From here on, the process ends with [`MEMORY_EXIT_CODE`] rather than hold more than `bytes`.
pub fn set_limit(bytes: u64) {
    LIMIT.store(
        usize::try_from(bytes).unwrap_or(usize::MAX),
        Ordering::Relaxed,
    );
}

/// The budget the environment sets: the default when the variable is unset, else whole decimal
/// digits inside the bounds, the grammar of the other `ERDEN_REASONER_MAX_*` settings.
pub fn configured_limit() -> Result<u64, String> {
    match std::env::var_os(MAX_MEMORY_ENV) {
        None => Ok(DEFAULT_MAX_MEMORY_BYTES),
        Some(value) => parse_limit(value.to_str()),
    }
}

fn parse_limit(text: Option<&str>) -> Result<u64, String> {
    let canonical = |text: &&str| {
        !text.is_empty()
            && text.bytes().all(|byte| byte.is_ascii_digit())
            && (*text == "0" || !text.starts_with('0'))
    };
    text.filter(canonical)
        .and_then(|text| text.parse::<u64>().ok())
        .filter(|bytes| (MIN_MAX_MEMORY_BYTES..=MAX_MAX_MEMORY_BYTES).contains(bytes))
        .ok_or_else(|| {
            format!(
                "{MAX_MEMORY_ENV} must be a whole number of bytes from {MIN_MAX_MEMORY_BYTES} to {MAX_MAX_MEMORY_BYTES}"
            )
        })
}

/// What the supervisor says when the worker stopped itself at `limit` bytes.
pub fn exhausted_message(limit: u64) -> String {
    format!(
        "The reasoner needed more than its memory budget of {limit} bytes; {MAX_MEMORY_ENV} sets it ({MIN_MAX_MEMORY_BYTES} to {MAX_MAX_MEMORY_BYTES} bytes)"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_budget_setting_has_the_grammar_and_bounds_of_the_other_limits() {
        assert_eq!(parse_limit(Some("16777216")), Ok(MIN_MAX_MEMORY_BYTES));
        assert_eq!(parse_limit(Some("68719476736")), Ok(MAX_MAX_MEMORY_BYTES));
        assert_eq!(parse_limit(Some("2147483648")), Ok(2 * 1024 * 1024 * 1024));
        for refused in [
            None,
            Some(""),
            Some("0"),
            Some("16777215"),
            Some("68719476737"),
            Some("016777216"),
            Some("+16777216"),
            Some("16777216 "),
            Some("1e9"),
            Some("2G"),
            Some("99999999999999999999999999"),
        ] {
            let error = parse_limit(refused).expect_err("an invalid budget is refused");
            assert!(error.contains(MAX_MEMORY_ENV), "{error}");
        }
    }
}
