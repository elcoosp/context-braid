//! The content-addressed blob store (M131 T1/T2, `docs/milestones/M131.md`):
//! "blobs in `~/Library/Application Support/ContextBraid/artifacts/cas/<sha256>`"
//! — [`crate::artifacts::ArtifactService::default_root`] resolves the run
//! directory; this module owns the bytes.
//!
//! - **T2 "Dedupe by hash"** — [`CasStore::ingest`] hashes once, and an
//!   existing non-empty blob short-circuits the write (the INV-02
//!   content-addressed chart convention).
//! - **T2 "integrity verification on read"** — [`CasStore::read`]
//!   re-hashes the bytes and refuses mismatches ([`CasError::Corruption`],
//!   A1's corruption detection).
//! - **T2 "atomic ingestion"** — the payload lands in `.part/<sha>-<pid>-
//!   <seq>.part`, is flushed, then renamed onto the final path — a crash
//!   mid-write can never publish a half blob, and no `.part` file survives
//!   a completed ingest.
//! - **T2 "quota and retention policy hooks"** — [`CasStore::usage`]
//!   reports the total bytes the caller checks against its quota before
//!   ingesting; [`CasStore::remove`]/[`CasStore::blobs`] are the retention
//!   seam ([`crate::artifacts::ArtifactService::prune`]).
//!
//! Blob names are validated against the lowercase hex alphabet before any
//! path is built (INV-11: hashes arrive from documents, i.e. untrusted
//! data — traversal is impossible by construction).

use anyhow::Result;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The staging directory under the CAS root (same filesystem, so the
/// rename is atomic).
const PART_DIR: &str = ".part";

/// One ingest outcome (T2/A1 evidence for callers and tests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CasEntry {
    /// The lowercase hex SHA-256 of the payload.
    pub sha256: String,
    /// The payload size in bytes.
    pub size: u64,
    /// Whether a non-empty blob with this hash already existed (dedupe
    /// hit — the write was short-circuited).
    pub existed: bool,
}

impl CasEntry {
    /// `true` when this ingest created a new blob.
    #[must_use]
    pub fn is_new(&self) -> bool {
        !self.existed
    }

    /// `true` when the blob already existed (dedupe hit).
    #[must_use]
    pub fn is_existing(&self) -> bool {
        self.existed
    }
}

/// The typed CAS failures (actionable for the CLI and the cockpit).
#[derive(Debug)]
pub enum CasError {
    /// A hash that is not 64 lowercase hex chars — the caller passed
    /// something that is not a blob name (INV-11 guard).
    InvalidHash(String),
    /// The stored bytes do not hash back to their name (A1 corruption).
    Corruption {
        /// The hash whose blob failed verification.
        sha256: String,
    },
    /// A quota refusal (`max_bytes` exceeded by `needed`).
    QuotaExceeded {
        /// The configured budget.
        max_bytes: u64,
        /// The bytes the operation needed.
        needed: u64,
    },
}

impl std::fmt::Display for CasError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidHash(hash) => {
                write!(
                    f,
                    "invalid CAS hash {hash:?} — expected 64 lowercase hex chars"
                )
            }
            Self::Corruption { sha256 } => write!(
                f,
                "CAS blob {sha256} failed integrity verification — content does not hash to its name"
            ),
            Self::QuotaExceeded { max_bytes, needed } => write!(
                f,
                "artifact quota exceeded: {needed} bytes needed, budget is {max_bytes} — prune discarded artifacts and retry"
            ),
        }
    }
}

impl std::error::Error for CasError {}

/// The content-addressed store over one directory (T1/T2).
pub struct CasStore {
    root: PathBuf,
    /// The staging-file counter (process-unique part names, INV-14).
    next_part: AtomicU64,
}

impl CasStore {
    /// Opens (and creates) the CAS root. The directories are created
    /// user-private on unix (INV-10: per-user 0700 state directories).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the directory cannot be created.
    pub fn open(root: &Path) -> Result<Self> {
        let part = root.join(PART_DIR);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::create_dir_all(&part)?;
            std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o700))?;
            if let Ok(meta) = std::fs::metadata(root)
                && meta.is_dir()
            {
                std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700))?;
            }
        }
        #[cfg(not(unix))]
        {
            std::fs::create_dir_all(&part)?;
        }
        Ok(Self {
            root: root.to_path_buf(),
            next_part: AtomicU64::new(1),
        })
    }

    /// The CAS root path.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Ingests `bytes` (T2): hash → dedupe → atomic `.part` rename. The
    /// same content always lands on the same path, so concurrent ingests
    /// converge (the rename is idempotent).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the filesystem refuses the write.
    pub fn ingest(&self, bytes: &[u8]) -> Result<CasEntry> {
        let sha256 = hash_hex(bytes);
        let final_path = self.path_for(&sha256)?;
        if self.has(&sha256) {
            return Ok(CasEntry {
                sha256,
                size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                existed: true,
            });
        }
        // T2: write the staging file, flush it, then rename — atomic. A
        // failure at either step removes the staging file (a leaked
        // `.part` would consume disk without ever counting toward the
        // quota, since `usage` only sums real blobs).
        let seq = self.next_part.fetch_add(1, Ordering::Relaxed);
        let part = self
            .root
            .join(PART_DIR)
            .join(format!("{sha256}-{}-{seq}.part", std::process::id()));
        let staged: Result<()> = (|| {
            use std::io::Write as _;
            let mut file = std::fs::File::create(&part)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            Ok(())
        })();
        if let Err(error) = staged {
            // best-effort cleanup of the staged .part; retention sweeps any leftover (M29 T2)
            let _ = std::fs::remove_file(&part);
            return Err(error);
        }
        if let Err(error) = std::fs::rename(&part, &final_path) {
            // best-effort cleanup of the staged .part; retention sweeps any leftover (M29 T2)
            let _ = std::fs::remove_file(&part);
            return Err(error.into());
        }
        Ok(CasEntry {
            sha256,
            size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            existed: false,
        })
    }

    /// Whether a non-empty blob with this hash exists (T2 dedupe probe).
    #[must_use]
    pub fn has(&self, sha256: &str) -> bool {
        self.path_for(sha256)
            .ok()
            .and_then(|path| std::fs::metadata(&path).ok())
            .is_some_and(|meta| meta.len() > 0)
    }

    /// The blob's size, when present.
    ///
    /// # Errors
    ///
    /// [`CasError::InvalidHash`] via [`anyhow::Error`] for a malformed
    /// hash; I/O errors surface as [`anyhow::Error`].
    pub fn size(&self, sha256: &str) -> Result<Option<u64>> {
        Self::check_hash(sha256)?;
        Ok(std::fs::metadata(self.path_for(sha256)?)
            .ok()
            .map(|meta| meta.len()))
    }

    /// Reads and verifies one blob (T2 "integrity verification on read",
    /// A1). A mismatched hash is [`CasError::Corruption`] — the bytes are
    /// never returned silently.
    ///
    /// # Errors
    ///
    /// [`CasError::Corruption`] when the content does not hash to its
    /// name; [`anyhow::Error`] for I/O and hash-shape failures.
    pub fn read(&self, sha256: &str) -> Result<Vec<u8>> {
        Self::check_hash(sha256)?;
        let path = self.path_for(sha256)?;
        let bytes = std::fs::read(&path)?;
        let actual = hash_hex(&bytes);
        if actual != sha256 {
            return Err(CasError::Corruption {
                sha256: sha256.to_string(),
            }
            .into());
        }
        Ok(bytes)
    }

    /// Removes one blob (T2 retention hook). Returns whether it existed.
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the hash is malformed or the delete fails.
    pub fn remove(&self, sha256: &str) -> Result<bool> {
        Self::check_hash(sha256)?;
        let path = self.path_for(sha256)?;
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(err.into()),
        }
    }

    /// Every blob hash currently stored (the retention/orphan sweep's
    /// input, A3).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the root cannot be read.
    pub fn blobs(&self) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(&self.root)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_valid_hash(&name) {
                out.push(name);
            }
        }
        out.sort();
        Ok(out)
    }

    /// The total bytes stored (T2 quota-hook input). Only real blobs count:
    /// the `.part` staging directory and stray files are excluded (the
    /// quota gate reads this number).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the root cannot be read.
    pub fn usage(&self) -> Result<u64> {
        let mut total = 0_u64;
        for entry in std::fs::read_dir(&self.root)? {
            let entry = entry?;
            let name = entry.file_name();
            if !entry.file_type().is_ok_and(|t| t.is_file())
                || !is_valid_hash(&name.to_string_lossy())
            {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                total = total.saturating_add(meta.len());
            }
        }
        Ok(total)
    }

    /// The public blob-path accessor (the `open`/`reveal` seam hands the
    /// path to the platform). Validates the hash first (INV-11).
    ///
    /// # Errors
    ///
    /// [`CasError::InvalidHash`] for a malformed hash.
    pub fn blob_path(&self, sha256: &str) -> Result<PathBuf> {
        self.path_for(sha256)
    }

    /// Builds the blob path after validating the hash (INV-11: the name
    /// is untrusted data — traversal cannot escape the root).
    fn path_for(&self, sha256: &str) -> Result<PathBuf> {
        Self::check_hash(sha256)?;
        Ok(self.root.join(sha256))
    }

    /// The hash-shape check (an associated function — it reads no state).
    fn check_hash(sha256: &str) -> Result<()> {
        if !is_valid_hash(sha256) {
            return Err(CasError::InvalidHash(sha256.to_string()).into());
        }
        Ok(())
    }
}

/// Whether `name` is a well-formed SHA-256 hex blob name.
fn is_valid_hash(name: &str) -> bool {
    name.len() == 64
        && name
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The lowercase hex SHA-256 of `bytes` (the CAS identity function).
#[must_use]
pub fn hash_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        write!(out, "{byte:02x}").ok();
    }
    out
}
