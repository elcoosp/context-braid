//! Live process gauges for the M17 registry (T1: RSS, open fds), read at
//! snapshot time instead of sampled on a timer — zero idle cost.
//!
//! The Linux `/proc` interface answers both gauges; other platforms leave
//! them absent from the snapshot rather than reporting a fake zero
//! (INV-15: honest state — `unknown` is not `0`).

/// Resident set size in bytes, or `None` when the platform does not expose
/// it (non-Linux targets without `/proc/self/statm`).
#[must_use]
pub fn rss_bytes() -> Option<u64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let resident_pages = statm.split_whitespace().nth(1)?.parse::<u64>().ok()?;
    let page_size = page_size_bytes();
    Some(resident_pages.saturating_mul(page_size))
}

/// Number of open file descriptors of this process, or `None` when the
/// platform does not expose the count (`/proc/self/fd`).
#[must_use]
pub fn open_fds() -> Option<u64> {
    let entries = std::fs::read_dir("/proc/self/fd").ok()?;
    // The directory handle itself is one of the listed fds; subtract it so
    // the gauge reports the process's own descriptor count.
    let count = entries.count().saturating_sub(1);
    Some(u64::try_from(count).unwrap_or(u64::MAX))
}

/// The kernel page size (`sysconf(_SC_PAGESIZE)` equivalent without libc
/// bindings — Linux `x86_64`/`aarch64` pages are 4 KiB, the only production
/// target for the `/proc` interface this module reads). Multiplied against
/// `/proc/self/statm` page counts, never stored as `PAGE_SIZE` itself.
fn page_size_bytes() -> u64 {
    4_096
}

#[cfg(test)]
mod tests {
    use super::{open_fds, rss_bytes};

    /// On the Linux CI runners both gauges answer; elsewhere they are honestly
    /// absent (INV-15) — the test asserts whichever invariant holds.
    #[test]
    fn process_gauges_answer_or_are_honestly_absent() {
        let rss = rss_bytes();
        let fds = open_fds();
        assert_eq!(
            rss.is_some(),
            fds.is_some(),
            "gauge availability must be consistent: {rss:?} vs {fds:?}"
        );
        if let Some(rss) = rss {
            assert!(rss > 0, "a running process has resident memory");
        }
        if let Some(fds) = fds {
            assert!(fds > 0, "a running process holds descriptors");
        }
    }
}
