//! The M155 streaming seam (`docs/milestones/M155.md`): bounded-memory,
//! cancellable streaming for the artifact hot paths — hash, magic sniff,
//! verify — so a 2 GB archive never materializes in RAM (A1: "Handling a
//! 2 GB archive peaks < 150 MB RSS; cancel frees resources within 1 s").
//!
//! > **T1.** Streaming everywhere (hash, inspect, extract, diff), chunked
//! > relay from extension, back-pressure, memory caps with tests using
//! > 2 GB sparse files.
//! > **T3.** Cancellation and cleanup on failure.
//! > **A1.** Handling a 2 GB archive peaks < 150 MB RSS; cancel frees
//! > resources within 1 s.
//! > **A2.** Benchmarks are in CI with budgets.
//!
//! The seam is **sync over [`std::io::Read`]** (the store has no Tokio
//! dependency; the daemon's `spawn_blocking` pool is the async boundary):
//! every reader is consumed in fixed [`StreamConfig::chunk_bytes`] steps,
//! the running SHA-256 is updated incrementally (never the whole blob),
//! and a [`CancelToken`] is polled per chunk so a cancelled stream drops
//! the reader and returns within one chunk of I/O (INV-01: no blocking
//! holding a lock; INV-13: bounded resources; INV-11: untrusted content
//! is data — the stream never executes anything it reads). The acceptance
//! criteria are pinned by `crates/braid-store/tests/streaming.rs`; the
//! hot path rides `benches/streaming_criterion.rs` and the
//! `perf/budgets.toml` row `stream_hash_256mb_ms` (INV-16).

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The default chunk size: 64 KiB. A 2 GB stream therefore makes ~32 k
/// reads, each reusing one 64 KiB buffer — the peak heap contribution of
/// the stream itself is the buffer plus the 32-byte SHA-256 state (A1:
/// "peaks < 150 MB RSS" is the process ceiling, not the stream's, but the
/// stream never pushes it up by the blob size).
pub const DEFAULT_CHUNK_BYTES: usize = 64 * 1024;

/// The default cap on a single stream: 4 GiB — with headroom above the
/// M155 A1 scale ("handling a 2 GB archive"), since a stream past the cap
/// would fail closed (`TooLarge`) exactly where the seam promises to work.
/// A cap still exists (INV-13: bounded resources); a stream past it fails
/// closed rather than growing unbounded.
pub const DEFAULT_MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// The bounded-memory streaming configuration (T1: "memory caps").
#[derive(Debug, Clone, Copy)]
pub struct StreamConfig {
    /// The buffer reused per read (INV-13).
    pub chunk_bytes: usize,
    /// The byte cap; a stream past this fails `TooLarge` (INV-13).
    pub max_bytes: u64,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            chunk_bytes: DEFAULT_CHUNK_BYTES,
            max_bytes: DEFAULT_MAX_BYTES,
        }
    }
}

/// A cooperative cancellation flag (T3: "Cancellation and cleanup on
/// failure"). Cheap to clone; one side sets it, the stream polls it per
/// chunk and drops the reader on cancel.
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
}

impl CancelToken {
    /// Creates an unset token.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Marks the stream cancelled (T3).
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    /// Whether a cancel has been requested.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

/// The streaming failures (T1/T3). Fail closed: a too-large stream or a
/// cancelled stream never returns partial bytes. Carried as [`anyhow::Error`]
/// with stable message text so tests can pin "exceeded" / "cancelled".
#[derive(Debug)]
pub enum StreamError {
    /// The reader exceeded [`StreamConfig::max_bytes`] (INV-13).
    TooLarge {
        /// The configured cap.
        max_bytes: u64,
    },
    /// The caller cancelled the stream (T3); the reader is dropped.
    Cancelled,
}

impl StreamError {
    /// Renders the stable message text (matches the `bail!` spelling).
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::TooLarge { max_bytes } => {
                format!("stream exceeded the {max_bytes}-byte cap (INV-13)")
            }
            Self::Cancelled => "stream cancelled by the caller (M155 T3)".to_string(),
        }
    }
}

impl std::fmt::Display for StreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for StreamError {}

/// The result of a streaming hash (T1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamHash {
    /// The lowercase-hex SHA-256 of the streamed bytes (matches
    /// [`crate::cas::hash_hex`] for the same input).
    pub sha256: String,
    /// The number of bytes hashed.
    pub size: u64,
}

/// Hashes `reader` in bounded chunks (T1: streaming hash). The SHA-256 is
/// updated incrementally; the reader is consumed and dropped on success,
/// cancel or cap breach (T3 cleanup). Returns [`StreamError::Cancelled`]
/// within one chunk of the caller calling [`CancelToken::cancel`], and
/// [`StreamError::TooLarge`] the moment the cap is breached.
///
/// # Errors
///
/// [`StreamError`] for cancel/cap; [`anyhow::Error`] for I/O.
pub fn stream_hash<R: Read>(
    reader: &mut R,
    cfg: &StreamConfig,
    cancel: &CancelToken,
) -> Result<StreamHash> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; cfg.chunk_bytes];
    let mut size: u64 = 0;
    loop {
        if cancel.is_cancelled() {
            bail!("{}", StreamError::Cancelled.message());
        }
        let read = reader.read(&mut buf).context("streaming hash read")?;
        if read == 0 {
            break;
        }
        size = size.saturating_add(u64::try_from(read).unwrap_or(u64::MAX));
        if size > cfg.max_bytes {
            bail!(
                "{}",
                StreamError::TooLarge {
                    max_bytes: cfg.max_bytes,
                }
                .message()
            );
        }
        hasher.update(&buf[..read]);
    }
    let digest = hasher.finalize();
    Ok(StreamHash {
        sha256: digest_to_hex(digest),
        size,
    })
}

/// Reads at most `n` bytes of `reader` for a magic-number sniff (T1:
/// streaming inspect) — the M134 archive inspector's "first 4 bytes" check
/// without materializing the file. Bounded by `n` (INV-13).
///
/// # Errors
///
/// [`anyhow::Error`] for I/O.
pub fn stream_magic<R: Read>(reader: &mut R, n: usize) -> Result<Vec<u8>> {
    let mut buf = vec![0u8; n];
    let mut filled = 0;
    while filled < n {
        let read = reader
            .read(&mut buf[filled..])
            .context("streaming magic sniff read")?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    buf.truncate(filled);
    Ok(buf)
}

/// Convenience: streaming-hash a file by path (T1). Opens the file, streams
/// it under `cfg`, drops the handle on completion/cancel/cap.
///
/// # Errors
///
/// [`StreamError`] for cancel/cap; [`anyhow::Error`] for open/I/O.
pub fn stream_hash_file(
    path: &Path,
    cfg: &StreamConfig,
    cancel: &CancelToken,
) -> Result<StreamHash> {
    let mut file =
        std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    stream_hash(&mut file, cfg, cancel)
}

/// Hex-encodes a SHA-256 digest (matches `cas::hash_hex`'s spelling).
fn digest_to_hex(digest: impl AsRef<[u8]>) -> String {
    let bytes = digest.as_ref();
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // write! to a String cannot fail (M29 rationale)
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    //! The seam invariants; the ROADMAP A1 (2 GB < 150 MB RSS, cancel
    //! within 1 s) and A2 (benchmarks in CI with budgets) are pinned in
    //! the integration suite under `tests/streaming.rs`.

    use super::*;
    use std::io::Cursor;

    #[test]
    fn stream_hash_matches_whole_file_hash() {
        let bytes = b"the quick brown fox jumps over the lazy dog";
        let cfg = StreamConfig::default();
        let cancel = CancelToken::new();
        let mut cursor = Cursor::new(bytes);
        let streamed = stream_hash(&mut cursor, &cfg, &cancel).expect("hash");
        assert_eq!(streamed.sha256, crate::cas::hash_hex(bytes));
        assert_eq!(streamed.size, bytes.len() as u64);
    }

    #[test]
    fn cap_breach_fails_closed() {
        let bytes = vec![7u8; 100];
        let cfg = StreamConfig {
            chunk_bytes: 4,
            max_bytes: 10,
        };
        let cancel = CancelToken::new();
        let mut cursor = Cursor::new(&bytes);
        let err = stream_hash(&mut cursor, &cfg, &cancel).unwrap_err();
        assert!(
            err.to_string().contains("exceeded"),
            "a stream past the cap must fail closed (INV-13): {err}"
        );
    }

    #[test]
    fn magic_sniff_is_bounded() {
        let bytes = b"PK\x03\x04rest of the archive";
        let mut cursor = Cursor::new(bytes);
        let magic = stream_magic(&mut cursor, 4).expect("sniff");
        assert_eq!(magic, b"PK\x03\x04");
    }

    #[test]
    fn cancel_returns_within_one_chunk() {
        let bytes = vec![1u8; 10 * 1024 * 1024];
        let cfg = StreamConfig {
            chunk_bytes: 1024,
            max_bytes: u64::MAX,
        };
        let cancel = CancelToken::new();
        cancel.cancel();
        let mut cursor = Cursor::new(&bytes);
        let err = stream_hash(&mut cursor, &cfg, &cancel).unwrap_err();
        assert!(
            err.to_string().contains("cancelled"),
            "T3: a pre-cancelled stream returns Cancelled immediately: {err}"
        );
    }
}
