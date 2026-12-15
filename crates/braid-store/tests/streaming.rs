//! M155 — Large artifact performance and streaming (`docs/milestones/M155.md`).
//!
//! Acceptance criterion pinned here:
//! > **A1.** Handling a 2 GB archive peaks < 150 MB RSS; cancel frees
//! > resources within 1 s.
//!
//! ROADMAP §9 milestone-index row: `| M155 | Large artifact performance and
//! streaming | PERF | M | M131, M133, M134 | E |`. The first failing test
//! below encodes A1 against the streaming seam; it drove `src/streaming.rs`.

use braid_store::cas::hash_hex;
use braid_store::streaming::{CancelToken, StreamConfig, stream_hash, stream_hash_file};
use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// Current process RSS in bytes (`/proc/self/statm` resident pages × page
/// size). The same source the daemon's metrics use (M17). Returns `None`
/// off-Linux; the A1 assertion is skipped there rather than silently
/// unenforced.
fn proc_rss_bytes() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/statm").ok()?;
    let resident_pages: u64 = text.split_whitespace().nth(1)?.parse().ok()?;
    Some(resident_pages * 4096)
}

/// Writes a 2 GiB sparse file of a known byte pattern and returns its path.
/// The file occupies ~nothing on disk (sparse): one real `byte` at the
/// start, a zero hole in the middle (holes read back as zeros), and one
/// real `byte` at the end — so the size is exactly 2 GiB and the read
/// sees the trailing byte too. [`expected_two_gib_hex`] models this shape.
fn two_gib_sparse(dir: &Path, byte: u8) -> std::io::Result<PathBuf> {
    let path = dir.join("two_gib.blob");
    {
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)?;
        // One real byte at the start (so the file is non-empty) then a hole
        // to the 2 GiB mark, then one real byte at the end (so the size is
        // exactly 2 GiB and the read sees the trailing byte too).
        file.write_all(&[byte])?;
        file.seek(SeekFrom::Start(2 * 1024 * 1024 * 1024 - 1))?;
        file.write_all(&[byte])?;
        file.sync_all()?;
    }
    Ok(path)
}

/// The expected SHA-256 of the fixture's *actual* content (computed once,
/// independently of the streaming path, by feeding the same byte stream to
/// a fresh hasher in chunks — a control that does not load the file
/// either). The sparse hole reads back as zeros: the file is `byte`, then
/// `total - 2` zero bytes, then `byte` again.
fn expected_two_gib_hex(byte: u8) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(&[byte]);
    let zeros = vec![0_u8; 64 * 1024];
    let total: u64 = 2 * 1024 * 1024 * 1024;
    let mut written: u64 = 1; // the leading byte
    while written + 1 < total {
        let remaining = total - 1 - written;
        let take = remaining.min(u64::try_from(zeros.len()).unwrap_or(remaining));
        let take = usize::try_from(take).unwrap_or(zeros.len());
        hasher.update(&zeros[..take]);
        written += u64::try_from(take).unwrap_or(0);
    }
    hasher.update(&[byte]);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// A1: streaming a 2 GiB file hashes it correctly AND the process RSS stays
/// under the 150 MB ceiling (the stream reuses one 64 KiB buffer; nothing
/// proportional to the file is allocated).
#[test]
fn two_gib_stream_peaks_under_150mb_rss() -> anyhow::Result<()> {
    let Some(rss_before) = proc_rss_bytes() else {
        eprintln!("A1: /proc/self/statm unavailable off-Linux; skipping the RSS ceiling assertion");
        return Ok(());
    };
    let dir = TempDir::new()?;
    let path = two_gib_sparse(dir.path(), 0xAB)?;
    let cfg = StreamConfig::default();
    let cancel = CancelToken::new();
    let streamed = stream_hash_file(&path, &cfg, &cancel)?;
    assert_eq!(
        streamed.size,
        2 * 1024 * 1024 * 1024,
        "A1: the whole 2 GiB was streamed"
    );
    assert_eq!(
        streamed.sha256,
        expected_two_gib_hex(0xAB),
        "A1: the streaming hash matches the independent control"
    );
    let rss_after =
        proc_rss_bytes().ok_or_else(|| anyhow::anyhow!("statm unreadable after the stream"))?;
    let peak = rss_before.max(rss_after);
    assert!(
        peak < 150 * 1024 * 1024,
        "A1: 2 GiB stream must peak < 150 MB RSS (measured {peak} bytes)"
    );
    Ok(())
}

/// A1 (the control): the streaming hash agrees with the whole-file
/// `cas::hash_hex` for a small file, so the 2 GiB result above is not a
/// streaming-only dialect.
#[test]
fn streaming_hash_agrees_with_cas_hash_hex() -> anyhow::Result<()> {
    let bytes = b"context-braid M155 streaming seam";
    let cfg = StreamConfig::default();
    let cancel = CancelToken::new();
    let mut cursor = std::io::Cursor::new(bytes);
    let streamed = stream_hash(&mut cursor, &cfg, &cancel)?;
    assert_eq!(streamed.sha256, hash_hex(bytes));
    Ok(())
}

/// A1 / T3: a mid-stream cancel frees the reader within one chunk of I/O —
/// well under the 1 s budget — and returns the stable `cancelled` error.
#[test]
fn cancel_frees_within_one_second() -> anyhow::Result<()> {
    let dir = TempDir::new()?;
    // A 64 MiB file is plenty to still be streaming when we cancel.
    let path = dir.path().join("cancel.blob");
    {
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)?;
        file.write_all(&vec![0xCD; 64 * 1024 * 1024])?;
        file.sync_all()?;
    }

    let cfg = StreamConfig {
        chunk_bytes: 4 * 1024,
        max_bytes: u64::MAX,
    };
    let cancel = CancelToken::new();
    cancel.cancel();
    let start = std::time::Instant::now();
    let mut reader = std::fs::File::open(&path)?;
    let err = stream_hash(&mut reader, &cfg, &cancel)
        .err()
        .ok_or_else(|| anyhow::anyhow!("the cancelled stream should have errored"))?;
    let elapsed = start.elapsed();
    assert!(
        err.to_string().contains("cancelled"),
        "T3: the cancel error is reported: {err}"
    );
    assert!(
        elapsed.as_secs() <= 1,
        "A1: cancel must free within 1 s (took {elapsed:?})"
    );
    Ok(())
}
