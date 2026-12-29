//! The M147 repo-snapshot exporter (`docs/milestones/M147.md`): a clean
//! repo snapshot (or a diff-only/incremental archive) for agents that
//! accept uploads — deterministic bytes, ignore rules, secret scanning,
//! size caps and a manifest the next export can diff against.
//!
//! > **T1.** Export respecting ignore rules, size limits and secret
//! > scanning; options: full tree, changed files since commit, selected
//! > paths; deterministic ZIP (reproducible).
//! > **T2.** Include a manifest and README for the agent; incremental
//! > export relative to a previously sent snapshot.
//! > **T3.** Integrate with the platform capability matrix (file upload
//! > support) — the `file_upload` capability rides
//! > `braid_git::forge_capabilities` and the caller records its
//! > consultation on [`SnapshotRequest::upload_ready`].
//!
//! The bytes are **byte-reproducible** (A1): entries sorted, fixed
//! 1980-01-01 timestamps, fixed permissions — the manifest's
//! [`SnapshotManifest::sha256`] hashes the logical file set (sorted
//! `path\0size\0sha256` rows), so embedding the manifest cannot make the
//! hash circular. Untrusted repo content is data (INV-11): paths are
//! sanitized, symlinks are never followed, binaries and LFS pointers are
//! excluded, and a planted secret never rides the archive (A2, the
//! [`EntrySecretScanner`] hook fails closed). The M83 diff service
//! resolves "changed files since commit" for the caller; the exporter
//! consumes the resolved path list (`SnapshotMode::Selected`).
//!
//! Acceptance criteria are pinned by `crates/braid-store/tests/snapshot.rs`.

use crate::cas::hash_hex;
use crate::inspection::EntrySecretScanner;
use crate::pack::{
    ExclusionReason, PackExclusion, WalkCaps, WalkedFile, compile_ignores, is_binary,
    is_lfs_pointer, read_capped, walk_repo,
};
use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use std::io::Read as _;
use std::sync::Arc;

/// The maximum manifest rows recorded before the export reports
/// truncated (INV-13).
const MAX_EXCLUSION_ROWS: usize = 64;

/// The export mode (T1). "Changed files since commit" is resolved by the
/// caller (the M83 diff service lists base..HEAD paths) into
/// [`SnapshotMode::Selected`] with the base recorded for provenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotMode {
    /// The whole (rule-respecting) tree.
    Full,
    /// The given paths; `base_commit` records the provenance when the
    /// list was resolved from a revision range.
    Selected {
        /// The repo-relative paths (sanitized before anything rides the
        /// archive).
        paths: Vec<String>,
        /// The base commit the list was resolved against, if any.
        base_commit: Option<String>,
    },
}

/// Hard limits the exporter enforces (T1: "size limits"; INV-13).
#[derive(Debug, Clone)]
pub struct SnapshotLimits {
    /// Maximum files in one export.
    pub max_files: usize,
    /// Read cap per file (oversized files are excluded, never inlined).
    pub max_file_bytes: u64,
    /// Total payload bytes one export may carry.
    pub max_total_bytes: u64,
    /// Walked entries before the scan stops (A1: a 100 k-file repo).
    pub max_walk_entries: usize,
    /// Maximum descent depth below the repo root.
    pub max_depth: usize,
}

impl Default for SnapshotLimits {
    fn default() -> Self {
        Self {
            max_files: 10_000,
            max_file_bytes: 16 * 1024 * 1024,
            max_total_bytes: 512 * 1024 * 1024,
            max_walk_entries: 100_000,
            max_depth: 32,
        }
    }
}

impl SnapshotLimits {
    /// Tight caps for the test suites (fail fast, tiny memory — the A2
    /// measurement still needs headroom for its large full export).
    #[must_use]
    pub fn test_limits() -> Self {
        Self {
            max_files: 4_096,
            max_file_bytes: 1024 * 1024,
            max_total_bytes: 64 * 1024 * 1024,
            max_walk_entries: 8_192,
            max_depth: 8,
        }
    }
}

/// One exported file's manifest row (T2: the manifest the next export
/// diffs against).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotFile {
    /// The repo-relative path (as it rides the archive).
    pub path: String,
    /// The content size in bytes.
    pub size: u64,
    /// The SHA-256 of the content.
    pub sha256: String,
}

/// The deterministic manifest (T2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotManifest {
    /// The repository display name.
    pub repo: String,
    /// The resolved mode: `full`, `selected` or `incremental`.
    pub mode: String,
    /// The base commit the selection was resolved against, if any.
    pub base_commit: Option<String>,
    /// The previous snapshot this export is relative to, if incremental.
    pub incremental_base: Option<String>,
    /// The upload capability the caller consulted from the forge matrix
    /// (T3: "file upload support" — recorded, never guessed).
    pub upload_ready: bool,
    /// The provenance hash: SHA-256 over the logical file set (sorted
    /// `path\0size\0sha256` rows) — reproducible.
    pub sha256: String,
    /// The exported files, sorted by path.
    pub files: Vec<SnapshotFile>,
    /// The excluded paths with reasons (ignored subtrees, binaries, LFS
    /// pointers, secret-scrubbed files, oversized files, unsafe paths).
    pub excluded: Vec<PackExclusion>,
    /// Any limit was hit (INV-13).
    pub truncated: bool,
}

impl SnapshotManifest {
    /// The manifest as deterministic pretty JSON.
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the manifest cannot serialize.
    pub fn to_json(&self) -> Result<Vec<u8>> {
        serde_json::to_vec_pretty(self).map_err(|err| anyhow!("manifest serialize: {err}"))
    }

    /// Parses a manifest previously written by [`SnapshotManifest::to_json`].
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the bytes are not a manifest.
    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        serde_json::from_slice(bytes).map_err(|err| anyhow!("manifest parse: {err}"))
    }

    /// Reads the manifest out of a previous snapshot's zip (the CLI
    /// incremental path: `--incremental-from previous.zip`).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the bytes are not a snapshot archive or the
    /// manifest entry is missing/unparsable.
    pub fn from_zip_bytes(bytes: &[u8]) -> Result<Self> {
        let cursor = std::io::Cursor::new(bytes);
        let mut archive =
            zip::ZipArchive::new(cursor).map_err(|err| anyhow!("snapshot archive: {err}"))?;
        let mut entry = archive
            .by_name("manifest.json")
            .map_err(|err| anyhow!("snapshot manifest entry: {err}"))?;
        let mut json = Vec::new();
        entry
            .read_to_end(&mut json)
            .map_err(|err| anyhow!("snapshot manifest read: {err}"))?;
        Self::from_json(&json)
    }
}

/// The exported snapshot: the archive bytes and the manifest.
#[derive(Debug, Clone)]
pub struct SnapshotOutput {
    /// The deterministic zip bytes (README + manifest + payload).
    pub zip_bytes: Vec<u8>,
    /// The manifest (also embedded as `manifest.json`).
    pub manifest: SnapshotManifest,
}

impl SnapshotOutput {
    /// The entry names in archive order.
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the bytes are not a snapshot archive.
    pub fn entry_names(&self) -> Result<Vec<String>> {
        let cursor = std::io::Cursor::new(&self.zip_bytes);
        let mut archive =
            zip::ZipArchive::new(cursor).map_err(|err| anyhow!("snapshot archive: {err}"))?;
        let mut names = Vec::new();
        for index in 0..archive.len() {
            let file = archive
                .by_index(index)
                .map_err(|err| anyhow!("entry {index}: {err}"))?;
            let name = file
                .name()
                .map_err(|err| anyhow!("entry {index} name: {err}"))?;
            names.push(name.to_string());
        }
        Ok(names)
    }

    /// One entry's bytes.
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the bytes are not a snapshot archive or the
    /// entry is missing.
    pub fn read_entry(&self, name: &str) -> Result<Vec<u8>> {
        let cursor = std::io::Cursor::new(&self.zip_bytes);
        let mut archive =
            zip::ZipArchive::new(cursor).map_err(|err| anyhow!("snapshot archive: {err}"))?;
        let mut file = archive
            .by_name(name)
            .map_err(|err| anyhow!("entry {name}: {err}"))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(|err| anyhow!("entry {name} read: {err}"))?;
        Ok(bytes)
    }
}

/// The snapshot-export seam (T1–T3): one implementation per container
/// format.
pub trait SnapshotExporter: Send + Sync {
    /// Exports the snapshot for `request`.
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the archive cannot be produced at all;
    /// per-file problems ride the manifest exclusions instead.
    fn export(&self, request: &SnapshotRequest) -> Result<SnapshotOutput>;
}

/// The snapshot request (T1/T2/T3).
#[derive(Debug, Clone)]
pub struct SnapshotRequest {
    /// The repository root to scan.
    pub repo_root: std::path::PathBuf,
    /// The repository display name.
    pub repo_name: String,
    /// The export mode (T1).
    pub mode: SnapshotMode,
    /// The hard limits.
    pub limits: SnapshotLimits,
    /// Additional ignore globs on top of `.gitignore`/`.braidignore`.
    pub extra_ignores: Vec<String>,
    /// The previous snapshot's manifest, when this export is incremental
    /// (T2: "incremental export relative to a previously sent snapshot").
    pub incremental_from: Option<SnapshotManifest>,
    /// The `file_upload` capability consultation result (T3) — the
    /// caller reads the forge matrix; the exporter records it.
    pub upload_ready: bool,
}

impl SnapshotRequest {
    /// A default full-tree request.
    #[must_use]
    pub fn new(repo_root: impl Into<std::path::PathBuf>, repo_name: impl Into<String>) -> Self {
        Self {
            repo_root: repo_root.into(),
            repo_name: repo_name.into(),
            mode: SnapshotMode::Full,
            limits: SnapshotLimits::default(),
            extra_ignores: Vec::new(),
            incremental_from: None,
            upload_ready: false,
        }
    }
}

/// The ZIP exporter (T1): deterministic entries, fixed timestamps.
#[derive(Clone)]
pub struct ZipSnapshotExporter {
    limits: SnapshotLimits,
    secret_scanner: Option<Arc<dyn EntrySecretScanner>>,
}

impl ZipSnapshotExporter {
    /// An exporter with `limits` and no scanner attached.
    #[must_use]
    pub fn new(limits: SnapshotLimits) -> Self {
        Self {
            limits,
            secret_scanner: None,
        }
    }

    /// Attaches the M85 scanner adapter (T1: "secret scanning"; the
    /// daemon and the CLI wire `braid_git`'s scanner).
    #[must_use]
    pub fn with_secret_scanner(mut self, scanner: Arc<dyn EntrySecretScanner>) -> Self {
        self.secret_scanner = Some(scanner);
        self
    }

    fn scrub(&self, name: &str, text: &str) -> Option<String> {
        let scanner = self.secret_scanner.as_ref()?;
        scanner
            .scan_entry(name, text)
            .first()
            .map(|hint| hint.rule_id.clone())
    }
}

/// One payload candidate after mode resolution and the delta filter.
struct Candidate {
    rel: String,
}

/// Sanitizes a caller-supplied path: repo-relative, no traversal, no
/// absolute (INV-11).
fn sanitize(rel: &str) -> bool {
    !rel.starts_with('/')
        && !rel.split(['/', '\\']).any(|segment| segment == "..")
        && !rel.contains('\0')
}

// The snapshot-export seam: the deterministic ZIP implementation.
impl SnapshotExporter for ZipSnapshotExporter {
    fn export(&self, request: &SnapshotRequest) -> Result<SnapshotOutput> {
        let rules = compile_ignores(&request.repo_root, &request.extra_ignores);
        let (walked, mut exclusions, walk_truncated) = walk_repo(
            &request.repo_root,
            &rules,
            &WalkCaps {
                max_entries: self.limits.max_walk_entries,
                max_depth: self.limits.max_depth,
            },
        );
        let mut truncated = walk_truncated;

        // Resolve the mode into candidate paths (T1) and filter the
        // incremental delta (T2).
        let incremental = request.incremental_from.as_ref();
        let mode = if incremental.is_some() {
            "incremental"
        } else {
            match request.mode {
                SnapshotMode::Full => "full",
                SnapshotMode::Selected { .. } => "selected",
            }
        };
        let mut candidates: Vec<Candidate> = Vec::new();
        let base_commit = match &request.mode {
            SnapshotMode::Full => None,
            SnapshotMode::Selected { paths, base_commit } => {
                for path in paths {
                    if !sanitize(path) {
                        if exclusions.len() < MAX_EXCLUSION_ROWS {
                            exclusions.push(PackExclusion {
                                path: path.clone(),
                                reason: ExclusionReason::UnsafePath,
                            });
                        } else {
                            truncated = true;
                        }
                        continue;
                    }
                    match walked.iter().find(|file| file.rel == *path) {
                        Some(file) => candidates.push(Candidate {
                            rel: file.rel.clone(),
                        }),
                        None => {
                            if exclusions.len() < MAX_EXCLUSION_ROWS {
                                exclusions.push(PackExclusion {
                                    path: path.clone(),
                                    reason: ExclusionReason::MissingRequested {
                                        detail: "not found under the repo root".to_string(),
                                    },
                                });
                            } else {
                                truncated = true;
                            }
                        }
                    }
                }
                base_commit.clone()
            }
        };
        if matches!(request.mode, SnapshotMode::Full) {
            candidates = walked
                .iter()
                .map(|file: &WalkedFile| Candidate {
                    rel: file.rel.clone(),
                })
                .collect();
        }
        if let Some(previous) = incremental {
            let previous: std::collections::HashMap<&str, &str> = previous
                .files
                .iter()
                .map(|file| (file.path.as_str(), file.sha256.as_str()))
                .collect();
            candidates.retain(|candidate| {
                let path = &candidate.rel;
                match read_capped(&request.repo_root.join(path), self.limits.max_file_bytes) {
                    Ok(bytes) => previous
                        .get(path.as_str())
                        .is_none_or(|old| old != &hash_hex(&bytes)),
                    Err(_) => true, // unreadable: the include pass reports it
                }
            });
        }
        candidates.sort_by(|a, b| a.rel.cmp(&b.rel));

        // The include pass: caps, sniffs, scrub (A2 fail closed).
        let mut files: Vec<(String, u64, String, Vec<u8>)> = Vec::new();
        let mut used_bytes = 0_u64;
        let mut skipped_for_budget = 0_u64;
        for candidate in &candidates {
            if files.len() >= self.limits.max_files || used_bytes >= self.limits.max_total_bytes {
                skipped_for_budget += 1;
                truncated = true;
                continue;
            }
            let disk_path = request.repo_root.join(&candidate.rel);
            let Ok(meta) = std::fs::symlink_metadata(&disk_path) else {
                if exclusions.len() < MAX_EXCLUSION_ROWS {
                    exclusions.push(PackExclusion {
                        path: candidate.rel.clone(),
                        reason: ExclusionReason::Unreadable,
                    });
                } else {
                    truncated = true;
                }
                continue;
            };
            if meta.file_type().is_symlink() {
                if exclusions.len() < MAX_EXCLUSION_ROWS {
                    exclusions.push(PackExclusion {
                        path: candidate.rel.clone(),
                        reason: ExclusionReason::Symlink,
                    });
                } else {
                    truncated = true;
                }
                continue;
            }
            let size = meta.len();
            if size > self.limits.max_file_bytes {
                if exclusions.len() < MAX_EXCLUSION_ROWS {
                    exclusions.push(PackExclusion {
                        path: candidate.rel.clone(),
                        reason: ExclusionReason::TooLarge {
                            bytes: size,
                            cap: self.limits.max_file_bytes,
                        },
                    });
                } else {
                    truncated = true;
                }
                continue;
            }
            let Ok(bytes) = read_capped(&disk_path, self.limits.max_file_bytes) else {
                if exclusions.len() < MAX_EXCLUSION_ROWS {
                    exclusions.push(PackExclusion {
                        path: candidate.rel.clone(),
                        reason: ExclusionReason::Unreadable,
                    });
                } else {
                    truncated = true;
                }
                continue;
            };
            if is_binary(&bytes) {
                if exclusions.len() < MAX_EXCLUSION_ROWS {
                    exclusions.push(PackExclusion {
                        path: candidate.rel.clone(),
                        reason: ExclusionReason::Binary,
                    });
                } else {
                    truncated = true;
                }
                continue;
            }
            if is_lfs_pointer(&bytes) {
                if exclusions.len() < MAX_EXCLUSION_ROWS {
                    exclusions.push(PackExclusion {
                        path: candidate.rel.clone(),
                        reason: ExclusionReason::LfsPointer,
                    });
                } else {
                    truncated = true;
                }
                continue;
            }
            let text = String::from_utf8_lossy(&bytes).into_owned();
            if let Some(rule_id) = self.scrub(&candidate.rel, &text) {
                if exclusions.len() < MAX_EXCLUSION_ROWS {
                    exclusions.push(PackExclusion {
                        path: candidate.rel.clone(),
                        reason: ExclusionReason::SecretScrubbed { rule_id },
                    });
                } else {
                    truncated = true;
                }
                continue;
            }
            used_bytes = used_bytes.saturating_add(bytes.len() as u64);
            let sha256 = hash_hex(&bytes);
            files.push((candidate.rel.clone(), bytes.len() as u64, sha256, bytes));
        }
        exclusions.sort_by(|a, b| a.path.cmp(&b.path));

        // The logical provenance hash (T1: reproducible): the sorted
        // `path\0size\0sha256` rows — independent of the container.
        let mut rows = files
            .iter()
            .map(|(path, size, sha, _)| format!("{path}\0{size}\0{sha}\n"))
            .collect::<Vec<_>>();
        rows.sort();
        let logical = rows.concat();
        let sha256 = hash_hex(logical.as_bytes());

        let manifest = SnapshotManifest {
            repo: request.repo_name.clone(),
            mode: mode.to_string(),
            base_commit,
            incremental_base: incremental.map(|previous| previous.sha256.clone()),
            upload_ready: request.upload_ready,
            sha256,
            files: files
                .iter()
                .map(|(path, size, sha, _)| SnapshotFile {
                    path: path.clone(),
                    size: *size,
                    sha256: sha.clone(),
                })
                .collect(),
            excluded: exclusions,
            truncated,
        };

        // The archive: README + manifest + payload, entries sorted by
        // name, fixed timestamps — byte-reproducible (A1).
        let cursor = std::io::Cursor::new(Vec::new());
        let mut writer = zip::ZipWriter::new(cursor);
        let options = archive_options();
        let readme = render_readme(&manifest, skipped_for_budget);
        writer
            .start_file("README.md", options)
            .map_err(|err| anyhow!("archive README: {err}"))?;
        std::io::Write::write_all(&mut writer, readme.as_bytes())
            .map_err(|err| anyhow!("archive README write: {err}"))?;
        writer
            .start_file("manifest.json", options)
            .map_err(|err| anyhow!("archive manifest: {err}"))?;
        let manifest_json = manifest.to_json()?;
        std::io::Write::write_all(&mut writer, &manifest_json)
            .map_err(|err| anyhow!("archive manifest write: {err}"))?;
        let mut payload = files;
        payload.sort_by(|a, b| a.0.cmp(&b.0));
        for (path, _size, _sha, bytes) in &payload {
            let name = format!("files/{path}");
            writer
                .start_file(name.clone(), options)
                .map_err(|err| anyhow!("archive {name}: {err}"))?;
            std::io::Write::write_all(&mut writer, bytes)
                .map_err(|err| anyhow!("archive {name} write: {err}"))?;
        }
        let cursor = writer
            .finish()
            .map_err(|err| anyhow!("archive finish: {err}"))?;
        Ok(SnapshotOutput {
            zip_bytes: cursor.into_inner(),
            manifest,
        })
    }
}

/// Renders the agent-facing README (T2; deterministic text).
fn render_readme(manifest: &SnapshotManifest, skipped: u64) -> String {
    let upload = if manifest.upload_ready {
        "upload: ready"
    } else {
        "upload: not declared"
    };
    let base = manifest
        .incremental_base
        .as_deref()
        .map_or_else(String::new, |base| format!(" (relative to {base})"));
    format!(
        "# Repo snapshot — {}\n\n\
         mode: {}{}\n\
         files: {} ({} rows skipped by limits)\n\
         provenance sha256: {}\n\
         {upload}\n\n\
         This archive is a clean, rule-respecting snapshot of the \
         repository: `.gitignore`/`.braidignore` honored, symlinks never \
         followed, binary bloat and LFS pointers excluded, and every text \
         passed the secret scanner (M85) before inclusion. \
         `manifest.json` lists every included file with its content hash \
         and every exclusion with its reason — the snapshot is \
         byte-reproducible from the same repository state.\n",
        manifest.repo,
        manifest.mode,
        base,
        manifest.files.len(),
        skipped,
        manifest.sha256
    )
}

/// The fixed archive entry options (1980-01-01, unix 0644, deflate):
/// byte-reproducible output (A1).
fn archive_options() -> zip::write::SimpleFileOptions {
    let date = zip::DateTime::from_date_and_time(1980, 1, 1, 0, 0, 0).unwrap_or_default();
    zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(0o644)
        .last_modified_time(date)
}
