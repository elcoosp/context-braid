//! The M156 artifact-store export/import (`docs/milestones/M156.md` T2:
//! "export/import of the artifact store"): a deterministic, hash-verified
//! transfer of the whole M131 store — every metadata row plus every CAS
//! blob — into (and back out of) a plain directory tree.
//!
//! Layout (one transfer directory):
//!
//! ```text
//! manifest.json          — the transfer manifest (version, rows, blob list)
//! blobs/<sha256>         — the CAS blobs, named by their hash
//! ```
//!
//! - **Integrity travels with the bytes** — export reads every blob
//!   through [`CasStore::read`] (the hash re-verification) and import
//!   re-hashes every file before it enters the CAS (INV-11: a renamed or
//!   corrupted file is refused, never ingested).
//! - **Import is idempotent** (INV-14) — a blob already in the CAS and a
//!   row already recorded are skips, never duplicates; re-importing the
//!   same transfer converges.
//! - **INV-13** — one transfer walks at most
//!   [`crate::cleanup::MAX_TRANSFER_ITEMS`] rows.
//!
//! The destination and the source are operator-provided local paths (the
//! `braid storage --export/--import` verb runs as the owning user, the
//! same trust model as `braid db export`); the wire never names a peer
//! path (INV-10).

use crate::artifacts::{ArtifactService, to_row};
use crate::cas::CasStore;
use anyhow::{Context, Result, anyhow};
use braid_model::artifact::Artifact;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The transfer manifest's format version (bumped only on a breaking
/// shape change; additive fields keep the version).
pub const TRANSFER_VERSION: u32 = 1;

/// The store event one export records.
pub const EVENT_STORAGE_EXPORTED: &str = "storage.exported";
/// The store event one import records.
pub const EVENT_STORAGE_IMPORTED: &str = "storage.imported";

/// The transfer manifest (`manifest.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferManifest {
    /// The format version.
    pub version: u32,
    /// When the export ran (epoch ms).
    pub exported_at_ms: u64,
    /// The exported artifact documents (the M131 metadata rows).
    pub artifacts: Vec<Artifact>,
    /// The blob list (hash + size) — the import verifies both.
    pub blobs: Vec<ManifestBlob>,
}

/// One blob entry in the manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestBlob {
    pub sha256: String,
    pub size: u64,
}

/// The export outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportReport {
    /// The transfer directory written.
    pub path: PathBuf,
    /// The exported rows.
    pub artifacts: usize,
    /// The exported blobs.
    pub blobs: usize,
    /// The bytes written (blobs + manifest).
    pub bytes: u64,
}

/// The import outcome.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    /// Blobs copied into the CAS (dedupe hits excluded).
    pub imported_blobs: usize,
    /// Blobs already present (the dedupe skip, INV-14).
    pub skipped_blobs: usize,
    /// Rows recorded (missing-only).
    pub imported_artifacts: usize,
    /// Rows already recorded (the idempotent skip).
    pub skipped_artifacts: usize,
}

/// Writes the whole artifact store into `dest` (T2 export): the blobs are
/// verified on read, copied atomically (`.part` + rename, the INV-06
/// convention) and the manifest lands last, so a partially-written
/// directory never presents itself as complete (no `manifest.json` = no
/// import).
///
/// # Errors
///
/// [`anyhow::Error`] when the store or the destination fails.
pub fn export_store(service: &ArtifactService, dest: &Path, now_ms: u64) -> Result<ExportReport> {
    let cas = service.cas();
    // The service's list returns the parsed M131 documents (a corrupt
    // stored document errors here — never silently skipped).
    let documents = service.list(crate::cleanup::MAX_TRANSFER_ITEMS)?;
    if documents.len() >= crate::cleanup::MAX_TRANSFER_ITEMS {
        return Err(anyhow!(
            "E4002: the artifact store holds the transfer cap — export in stages"
        ));
    }
    let mut manifest = TransferManifest {
        version: TRANSFER_VERSION,
        exported_at_ms: now_ms,
        artifacts: documents,
        blobs: Vec::new(),
    };
    let blobs_dir = dest.join("blobs");
    std::fs::create_dir_all(&blobs_dir).context("creating the export blob directory")?;
    let mut bytes = 0_u64;
    for sha256 in cas.blobs()? {
        // The read re-verifies the hash (A1's integrity bar travels with
        // the export).
        let payload = cas.read(&sha256)?;
        let target = blobs_dir.join(&sha256);
        let part = blobs_dir.join(format!("{sha256}.part-{}", std::process::id()));
        let staged: Result<()> = (|| {
            use std::io::Write as _;
            let mut file = std::fs::File::create(&part)?;
            file.write_all(&payload)?;
            file.sync_all()?;
            Ok(())
        })();
        staged.with_context(|| format!("staging blob {sha256}"))?;
        std::fs::rename(&part, &target).with_context(|| format!("publishing blob {sha256}"))?;
        bytes += u64::try_from(payload.len()).unwrap_or(u64::MAX);
        manifest.blobs.push(ManifestBlob {
            sha256: sha256.clone(),
            size: u64::try_from(payload.len()).unwrap_or(u64::MAX),
        });
    }
    bytes += u64::try_from(serde_json::to_vec(&manifest)?.len()).unwrap_or(0);
    let manifest_path = dest.join("manifest.json");
    let part = dest.join(format!("manifest.json.part-{}", std::process::id()));
    std::fs::write(&part, serde_json::to_vec_pretty(&manifest)?)?;
    std::fs::rename(&part, &manifest_path)?;

    service
        .store()
        .lock()
        .map_err(|_| anyhow!("store lock poisoned"))?
        .record_event(
            EVENT_STORAGE_EXPORTED,
            &format!(
                "{} blobs={} artifacts={}",
                dest.display(),
                manifest.blobs.len(),
                manifest.artifacts.len()
            ),
            now_ms,
        )?;
    Ok(ExportReport {
        path: dest.to_path_buf(),
        artifacts: manifest.artifacts.len(),
        blobs: manifest.blobs.len(),
        bytes,
    })
}

/// Imports a transfer directory into the store (T2 import): every blob is
/// re-hashed before it enters the CAS and every row is recorded only when
/// missing — re-importing the same transfer is a no-op (INV-14).
///
/// # Errors
///
/// [`anyhow::Error`] when the manifest is missing/malformed, a blob fails
/// verification or the store refuses a row.
pub fn import_store(
    cas_root: &Path,
    service_store: &crate::cleanup::SharedStore,
    src: &Path,
    now_ms: u64,
) -> Result<ImportReport> {
    let manifest_path = src.join("manifest.json");
    if !manifest_path.exists() {
        return Err(anyhow!(
            "E3004: {} has no manifest.json — a partial export cannot import",
            src.display()
        ));
    }
    let raw = std::fs::read(&manifest_path).context("reading the transfer manifest")?;
    let manifest: TransferManifest =
        serde_json::from_slice(&raw).context("parsing the transfer manifest")?;
    if manifest.version != TRANSFER_VERSION {
        return Err(anyhow!(
            "E3004: transfer version {} is not supported (expected {TRANSFER_VERSION})",
            manifest.version
        ));
    }
    let cas = CasStore::open(cas_root)?;
    let mut report = ImportReport::default();
    for blob in &manifest.blobs {
        let path = src.join("blobs").join(&blob.sha256);
        let payload = std::fs::read(&path)
            .with_context(|| format!("reading transfer blob {}", blob.sha256))?;
        // INV-11: the file's name is untrusted data — the bytes must hash
        // back to it before anything enters the CAS.
        let actual = crate::cas::hash_hex(&payload);
        if actual != blob.sha256 {
            return Err(anyhow!(
                "E3004: transfer blob {} does not hash to its name (found {actual})",
                blob.sha256
            ));
        }
        if u64::try_from(payload.len()).unwrap_or(u64::MAX) != blob.size {
            return Err(anyhow!(
                "E3004: transfer blob {} size mismatch (manifest {}, found {})",
                blob.sha256,
                blob.size,
                payload.len()
            ));
        }
        if cas.ingest(&payload)?.is_new() {
            report.imported_blobs += 1;
        } else {
            report.skipped_blobs += 1;
        }
    }
    {
        let store = service_store
            .lock()
            .map_err(|_| anyhow!("store lock poisoned"))?;
        for document in &manifest.artifacts {
            if store.artifact(&document.id)?.is_some() {
                report.skipped_artifacts += 1;
                continue;
            }
            store.record_artifact(&to_row(document, now_ms))?;
            report.imported_artifacts += 1;
        }
        store.record_event(
            EVENT_STORAGE_IMPORTED,
            &format!(
                "{} blobs={} artifacts={}",
                src.display(),
                report.imported_blobs,
                report.imported_artifacts
            ),
            now_ms,
        )?;
    }
    Ok(report)
}
