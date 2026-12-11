//! Transparent huge pages for the CLI process heap (Linux, glibc).
//!
//! One check touches tens of megabytes of fresh memory once. With 4 KiB pages that is thousands
//! of page faults, a measurable share of a tier-3 check. This does in-process what
//! `GLIBC_TUNABLES=glibc.malloc.hugetlb=1` does at startup: large buffers are served from the
//! main heap instead of their own mappings, the heap is padded once, and the padded range is
//! advised as huge-page eligible. Where the kernel does not use transparent huge pages (`never`)
//! the advice has no effect. Allocation results and program output do not change.

#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn prefer_huge_pages() {
    use std::ffi::{c_int, c_void};

    unsafe extern "C" {
        fn mallopt(param: c_int, value: c_int) -> c_int;
        fn malloc(size: usize) -> *mut c_void;
        fn free(pointer: *mut c_void);
        fn sbrk(increment: isize) -> *mut c_void;
        fn madvise(address: *mut c_void, length: usize, advice: c_int) -> c_int;
    }
    // glibc malloc.h and Linux mman.h.
    const M_TRIM_THRESHOLD: c_int = -1;
    const M_TOP_PAD: c_int = -2;
    const M_MMAP_THRESHOLD: c_int = -3;
    const MADV_HUGEPAGE: c_int = 14;
    const HUGE_PAGE: usize = 2 << 20;
    const PAD: c_int = 64 << 20;
    // The largest threshold glibc accepts on 64-bit targets.
    const MMAP_THRESHOLD: c_int = 32 << 20;

    // SAFETY: mallopt, sbrk(0) and madvise with MADV_HUGEPAGE change tuning and advice only; no
    // memory is handed out or taken back. The malloc/free pair is balanced.
    unsafe {
        mallopt(M_MMAP_THRESHOLD, MMAP_THRESHOLD);
        mallopt(M_TRIM_THRESHOLD, PAD);
        mallopt(M_TOP_PAD, PAD);
        let start = sbrk(0) as usize;
        // Grow the heap once now, so the pad exists and can be advised.
        // black_box: the compiler may drop an unused malloc/free pair, and then the heap
        // would not grow here.
        let probe = std::hint::black_box(malloc(1 << 20));
        free(probe);
        let end = sbrk(0) as usize;
        let from = start.next_multiple_of(HUGE_PAGE);
        let to = end - end % HUGE_PAGE;
        if probe.is_null() || start == usize::MAX || to <= from {
            return;
        }
        madvise(from as *mut c_void, to - from, MADV_HUGEPAGE);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn prefer_huge_pages() {}
