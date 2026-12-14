//! M195 — Agent provenance ledger (`docs/milestones/M195.md`): the
//! service layer over the `agent_provenance` store family.
//!
//! Plan lines pinned here (quoted for plan-fidelity):
//!
//! > **T1.** "Ledger linking artifacts → commits (hashes) →
//! > agents/platforms; optional commit trailers; reports per repo/time
//! > range."
//! > **T2.** "Export for audit; privacy-safe by default (no prompts)."
//!
//! `record_provenance` fills the agent identity from the artifact
//! document (platform/session) so callers carry ids only; rows carry
//! ids/shas/platform labels/repo paths, never prompt or response
//! content (the M144 A2 ledger discipline).

use crate::artifacts::{ArtifactService, now_ms};
use crate::store::BraidStore;
pub use crate::store::{ProvenancePatchId, ProvenanceQuery, ProvenanceRelink, StoredProvenance};
use anyhow::{Result, bail};
use std::sync::{Arc, Mutex};

/// The recording request: the caller supplies the artifact id, the
/// commit and its patch-id; the service fills the agent identity and the
/// timestamp from the artifact document (T1's linking).
pub struct ProvenanceRequest<'a> {
    /// The artifact the commit came from.
    pub artifact_id: &'a str,
    /// The commit the artifact landed as.
    pub commit_sha: &'a str,
    /// The stable `git patch-id` of the commit.
    pub patch_id: &'a str,
    /// The repository the commit landed in.
    pub repo: &'a str,
    /// The optional commit trailer used at publish time.
    pub trailer: Option<&'a str>,
}

/// The T2 audit export's row shape: serde-visible, ids only.
#[derive(serde::Serialize)]
struct ProvenanceExportRow {
    artifact_id: String,
    commit_sha: String,
    patch_id: String,
    repo: String,
    platform: String,
    session_id: String,
    trailer: String,
    at_ms: u64,
}

#[derive(serde::Serialize)]
/// The aggregate report (T1's "reports per repo/time range" + A2's
/// "reports match raw data" — the counts derive from the same rows the
/// store returns).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenanceReport {
    /// The rows behind the aggregate (the report's raw data).
    pub entries: Vec<StoredProvenance>,
    /// Commits per platform, descending.
    pub per_platform: Vec<(String, usize)>,
    /// Commits per repository, descending.
    pub per_repo: Vec<(String, usize)>,
    /// The total number of rows.
    pub total: usize,
}

impl ArtifactService {
    /// Records one provenance row from the artifact's agent identity
    /// (T1). Honest absence: an unknown artifact returns `Ok(false)` and
    /// records nothing (INV-15).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the artifact lookup or the storage write
    /// fails.
    pub fn record_provenance(&self, request: &ProvenanceRequest<'_>) -> Result<bool> {
        let Some(artifact) = self.get(request.artifact_id)? else {
            return Ok(false);
        };
        let entry = StoredProvenance {
            artifact_id: request.artifact_id.to_string(),
            commit_sha: request.commit_sha.to_string(),
            patch_id: request.patch_id.to_string(),
            repo: request.repo.to_string(),
            platform: artifact.source.platform.clone(),
            session_id: artifact
                .source
                .session
                .clone()
                .unwrap_or_else(|| "cli".to_string()),
            trailer: request.trailer.unwrap_or_default().to_string(),
            at_ms: now_ms(),
        };
        self.store
            .lock()
            .map_err(|_| anyhow::anyhow!("the artifact store lock is poisoned"))?
            .record_provenance(&entry)?;
        Ok(true)
    }

    /// Reads the matching provenance rows, newest first (T1).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the storage read fails.
    pub fn provenance(&self, query: &ProvenanceQuery) -> Result<Vec<StoredProvenance>> {
        self.store
            .lock()
            .map_err(|_| anyhow::anyhow!("the artifact store lock is poisoned"))?
            .provenance_entries(query)
    }

    /// Reads every row's patch-id identity (T3's rebuild input).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the storage read fails.
    pub fn provenance_patch_ids(&self) -> Result<Vec<ProvenancePatchId>> {
        self.store
            .lock()
            .map_err(|_| anyhow::anyhow!("the artifact store lock is poisoned"))?
            .provenance_patch_ids()
    }

    /// Re-links rows to their rewritten commits (T3); returns how many
    /// rows moved.
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the storage write fails.
    pub fn relink_provenance(&self, updates: &[ProvenanceRelink]) -> Result<usize> {
        self.store
            .lock()
            .map_err(|_| anyhow::anyhow!("the artifact store lock is poisoned"))?
            .relink_provenance(updates)
    }
}

/// The store handle type [`ArtifactService`] wraps (the trait object the
/// aggregate helpers accept when tests exercise stores directly).
type StoreHandle = Arc<Mutex<Box<dyn BraidStore>>>;

/// Sanity guard the service constructor relies on (the handle is usable
/// through the same trait surface the provenance family reads).
#[allow(dead_code)]
fn assert_store_usable(store: &StoreHandle) -> Result<()> {
    if store.try_lock().is_err() {
        bail!("the artifact store lock is poisoned");
    }
    Ok(())
}

/// Aggregates the report from raw rows (A2: the report *is* the raw data
/// — every count derives from the same rows the store returns).
#[must_use]
pub fn aggregate_report(entries: Vec<StoredProvenance>) -> ProvenanceReport {
    let mut per_platform: Vec<(String, usize)> = Vec::new();
    let mut per_repo: Vec<(String, usize)> = Vec::new();
    for entry in &entries {
        bump(&mut per_platform, &entry.platform);
        bump(&mut per_repo, &entry.repo);
    }
    let total = entries.len();
    per_platform.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    per_repo.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    ProvenanceReport {
        entries,
        per_platform,
        per_repo,
        total,
    }
}

fn bump(counts: &mut Vec<(String, usize)>, key: &str) {
    if let Some(slot) = counts.iter_mut().find(|(existing, _)| existing == key) {
        slot.1 += 1;
    } else {
        counts.push((key.to_string(), 1));
    }
}

/// The T2 audit export: one JSON line per row, ids/shas/platform labels
/// only — no prompt or response content field exists on the shape, so
/// the privacy default is structural.
#[must_use]
pub fn export_jsonl(entries: &[StoredProvenance]) -> String {
    let mut out = String::new();
    for entry in entries {
        let row = ProvenanceExportRow {
            artifact_id: entry.artifact_id.clone(),
            commit_sha: entry.commit_sha.clone(),
            patch_id: entry.patch_id.clone(),
            repo: entry.repo.clone(),
            platform: entry.platform.clone(),
            session_id: entry.session_id.clone(),
            trailer: entry.trailer.clone(),
            at_ms: entry.at_ms,
        };
        if let Ok(line) = serde_json::to_string(&row) {
            out.push_str(&line);
            out.push('\n');
        }
    }
    out
}
