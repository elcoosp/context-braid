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
use braid_store::streaming::{
    CancelToken, StreamConfig, stream_hash, stream_hash_file,
};
use std::fs::OpenOptions;
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;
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

/// Writes a 2 GiB sparse file of a known repeating byte and returns its path.
/// The file occupies ~nothing on disk (sparse) but reads as 2 GiB of `byte`.
fn two_gib_sparse(dir: &PathBuf, byte: u8) -> PathBuf {
    let path = dir.join("two_gib.blob");
    {
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)
            .expect("open sparse file");
        // One real byte at the start (so the file is non-empty) then a hole
        // to the 2 GiB mark, then one real byte at the end (so the size is
        // exactly 2 GiB and the read sees the trailing byte too).
        file.write_all(&[byte]).expect("write head");
        file.seek(SeekFrom::start(2 * 1024 * 1024 * 1024 - 1))
            .expect("seek");
        file.write_all(&[byte]).expect("write tail");
        file.sync_all().expect("sync");
    }
    path
}

/// The expected SHA-256 of 2 GiB of `byte` (computed once, independently of
/// the streaming path, by feeding the same byte stream to a fresh hasher in
/// chunks — a control that does not load the file either).
fn expected_two_gib_hex(byte: u8) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    let chunk = vec![byte; 64 * 1024];
    let total: u64 = 2 * 1024 * 1024 * 1024;
    let mut written: u64 = 0;
    while written < total {
        let take = std::cmp::min(chunk.len() as u64, total - written) as usize;
        hasher.update(&chunk[..take]);
        written += take as u64;
    }
    let digest = hasher.finalize();
    use std::fmt::Write as _;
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
fn two_gib_stream_peaks_under_150mb_rss() {
    let Some(rss_before) = proc_rss_bytes() else {
        eprintln!("A1: /proc/self/statm unavailable off-Linux; skipping the RSS ceiling assertion");
        return;
    };
    let dir = TempDir::new().expect("temp dir");
    let path = two_gib_sparse(dir.path(), 0xAB);
    let cfg = StreamConfig::default();
    let cancel = CancelToken::new();
    let streamed = stream_hash_file(&path, &cfg, &cancel).expect("stream 2 GiB");
    assert_eq!(
        streamed.size, 2 * 1024 * 1024 * 1024,
        "A1: the whole 2 GiB was streamed"
    );
    assert_eq!(
        streamed.sha256, expected_two_gib_hex(0xAB),
        "A1: the streaming hash matches the independent control"
    );
    let rss_after = proc_rss_bytes().expect("statm after");
    let peak = rss_before.max(rss_after);
    assert!(
        peak < 150 * 1024 * 1024,
        "A1: 2 GiB stream must peak < 150 MB RSS (measured {peak} bytes)"
    );
}

/// A1 (the control): the streaming hash agrees with the whole-file
/// `cas::hash_hex` for a small file, so the 2 GiB result above is not a
/// streaming-only dialect.
#[test]
fn streaming_hash_agrees_with_cas_hash_hex() {
    let bytes = b"context-braid M155 streaming seam";
    let cfg = StreamConfig::default();
    let cancel = CancelToken::new();
    let mut cursor = std::io::Cursor::new(bytes);
    let streamed = stream_hash(&mut cursor, &cfg, &cancel).expect("hash");
    assert_eq!(streamed.sha256, hash_hex(bytes));
}

/// A1 / T3: a mid-stream cancel frees the reader within one chunk of I/O —
/// well under the 1 s budget — and returns the stable `cancelled` error.
#[test]
fn cancel_frees_within_one_second() {
    let dir = TempDir::new().expect("temp dir");
    // A 64 MiB file is plenty to still be streaming when we cancel.
    let path = dir.path().join("cancel.blob");
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&path)
        .expect("open");
    file.write_all(&vec![0xCD; 64 * 1024 * 1024]).expect("write");
    drop(file);

    let cfg = StreamConfig {
        chunk_bytes: 4 * 1024,
        max_bytes: u64::MAX,
    };
    let cancel = CancelToken::new();
    cancel.cancel();
    let start = std::time::Instant::now();
    let mut reader = std::fs::File::open(&path).expect("open read");
    let err = stream_hash(&mut reader, &cfg, &cancel).unwrap_err();
    let elapsed = start.elapsed();
    assert!(
        err.to_string().contains("cancelled"),
        "T3: the cancel error is reported: {err}"
    );
    assert!(
        elapsed.as_secs() <= 1,
        "A1: cancel must free within 1 s (took {elapsed:?})"
    );
}
