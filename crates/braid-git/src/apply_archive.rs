//! The M140 archive-extraction half of the apply pipeline
//! (`docs/milestones/M140.md` T1: "extract into a fresh worktree/branch"):
//! bounded, fail-closed archive → overlay-plan extraction.
//!
//! Split from the pipeline module for the M1 A3 source-file budget (600
//! lines); the public surface rides `crate::apply` re-exports.
//!
//! Bounds are enforced before any decompression (INV-13); directory
//! entries are skipped, symlink entries are never materialized, and a
//! hostile entry name fails the whole extraction (INV-11, fail closed).

use crate::apply::{PlannedFile, normalize_entry_path};
use anyhow::{Context, Result, bail};
use std::io::Read as _;

/// The archive-entry cap (INV-13): a 10 k-file archive is the plan's A2
/// scale; 20× that is refused before any byte is read.
pub const MAX_ARCHIVE_ENTRIES: usize = 20_000;

/// The total decompressed-bytes cap (INV-13): bounded memory for the
/// overlay materialization.
pub const MAX_ARCHIVE_TOTAL_BYTES: u64 = 512 * 1024 * 1024;

/// The per-file decompressed-bytes cap (INV-13).
pub const MAX_ARCHIVE_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// The extraction bounds (INV-13). The defaults are the M140 constants;
/// tests and callers may tighten them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApplyLimits {
    /// The maximum number of archive entries.
    pub max_entries: usize,
    /// The maximum total decompressed bytes.
    pub max_total_bytes: u64,
    /// The maximum per-file decompressed bytes.
    pub max_file_bytes: u64,
}

impl Default for ApplyLimits {
    fn default() -> Self {
        Self {
            max_entries: MAX_ARCHIVE_ENTRIES,
            max_total_bytes: MAX_ARCHIVE_TOTAL_BYTES,
            max_file_bytes: MAX_ARCHIVE_FILE_BYTES,
        }
    }
}

/// Extracts an archive's file entries into a [`PlannedFile`] overlay plan
/// (T1: "extract into a fresh worktree"). Bounds are enforced before any
/// decompression (INV-13); directory entries are skipped, symlink
/// entries are never materialized, and a hostile entry name fails the
/// whole extraction (INV-11, fail closed).
///
/// # Errors
///
/// [`anyhow::Error`] when the archive is unreadable, over any
/// [`ApplyLimits`] bound, or carries a hostile entry name.
pub fn extract_archive(bytes: &[u8], limits: &ApplyLimits) -> Result<Vec<PlannedFile>> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .context("E3004: artifact is not a readable archive")?;
    let entries = archive.len();
    if entries > limits.max_entries {
        bail!(
            "E3004: archive carries {entries} entries over the {} cap",
            limits.max_entries
        );
    }
    let mut total: u64 = 0;
    let mut files = Vec::new();
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .context("E3004: archive entry is unreadable")?;
        let name = entry
            .name()
            .map_err(|err| anyhow::anyhow!("E3004: archive entry name is unreadable: {err}"))?
            .to_string();
        if name.ends_with('/') {
            continue;
        }
        // Symlinks are never materialized (INV-11): a link is a pointer,
        // and pointers are how archives escape worktrees.
        if entry.is_symlink() {
            continue;
        }
        let size = entry.size();
        if size > limits.max_file_bytes {
            bail!("E3004: archive entry {name:?} is {size} bytes over the per-file cap");
        }
        total = total.saturating_add(size);
        if total > limits.max_total_bytes {
            bail!(
                "E3004: archive decompresses past the {} byte total cap",
                limits.max_total_bytes
            );
        }
        let Some(safe) = entry.enclosed_name() else {
            bail!("E3004: archive entry {name:?} escapes the archive root");
        };
        let path = normalize_entry_path(&safe.to_string_lossy())
            .with_context(|| format!("E3004: archive entry {name:?} is hostile"))?;
        // `take` bounds the actual read even when the header lies.
        let mut buf = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
        entry
            .take(limits.max_file_bytes + 1)
            .read_to_end(&mut buf)
            .with_context(|| format!("archive entry {name:?} is unreadable"))?;
        if buf.len() > usize::try_from(limits.max_file_bytes).unwrap_or(usize::MAX) {
            bail!("E3004: archive entry {name:?} exceeded the per-file cap");
        }
        files.push(PlannedFile {
            path,
            bytes: Some(buf),
        });
    }
    Ok(files)
}
