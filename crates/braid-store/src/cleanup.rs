//! The M156 cleanup executor (`docs/milestones/M156.md` T1: "safe cleanup
//! with preview and undo window"): the real delete edge behind the pure
//! planner (`braid_model::storage_policy::plan_cleanup`) — artifact items
//! and orphan-blob items stage into a per-run trash directory with a
//! receipt, stay restorable until the undo window closes (INV-12:
//! reversible by default), and are purged by the janitor once past it.
//!
//! - **Staging is a rename, not a copy** — the trash lives under
//!   `<cas root>/../trash/<token>/`, the same volume as the CAS, so a
//!   staged blob never double-occupies disk and the move is atomic.
//! - **Undo restores bytes and lifecycle** — the receipt carries each
//!   artifact's prior state; `undo_staged` renames the blobs back and
//!   moves the rows to their prior states (INV-14: undo never duplicates).
//! - **Purge is the only hard delete** — `purge_expired` removes trash
//!   past its deadline; rows already sit in `discarded`, the state the
//!   M131 retention prune owns.
//!
//! A1 (`docs/milestones/M156.md`): the executor *refuses* a plan item
//! marked `consent_required` unless the caller passes the user's consent
//! flag — the decision core never marks a settled, unreferenced artifact
//! as consent-gated, and the daemon's wire handler re-checks the flag
//! (fail-closed) before calling here.

use crate::artifacts::{ArtifactService, to_row};
use crate::cas::CasStore;
use crate::store::BraidStore;
use anyhow::{Context, Result, anyhow};
use braid_model::artifact::ArtifactState;
use braid_model::storage_policy::{CleanupItem, StorageCategory};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// The store event the executor records for one staged cleanup pass
/// (the M12 event log; the M177 bus carries `config.changed`-style
/// pushes separately).
pub const EVENT_STORAGE_CLEANED: &str = "storage.cleaned";
/// The store event one successful undo records.
pub const EVENT_STORAGE_UNDONE: &str = "storage.undone";

/// The export cap the whole-store transfer re-checks (INV-13: bounded
/// resources — one export/import walks at most this many rows).
pub const MAX_TRANSFER_ITEMS: usize = 10_000;

/// One staged cleanup receipt (the trash directory's `receipt.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupReceipt {
    /// The opaque undo token (the wire's `storage.undo` argument).
    pub token: String,
    /// When the undo window closes (epoch ms); past this the janitor
    /// purges the trash.
    pub deadline_ms: u64,
    /// The staged blobs (hash + size), for the restore and the purge.
    pub staged_blobs: Vec<StagedBlob>,
    /// The artifact rows the pass moved to `discarded`, with their prior
    /// states for the restore.
    pub discarded: Vec<DiscardedArtifact>,
    /// The estimated bytes the pass reclaimed (the receipt's summary).
    pub reclaimed_bytes: u64,
}

/// One blob staged into the trash (the CAS identity + its size).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedBlob {
    pub sha256: String,
    pub size: u64,
}

/// One artifact row the pass discarded (A1's undo payload).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscardedArtifact {
    pub id: String,
    /// The lifecycle state the artifact had before the pass.
    pub prior_state: String,
}

/// The outcome of one staged cleanup pass (the wire's `storage.cleanup.apply`
/// answer).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CleanupApplied {
    /// The undo token.
    pub token: String,
    /// When the undo window closes (epoch ms).
    pub deadline_ms: u64,
    /// How many blobs were staged out of the CAS.
    pub staged_blobs: usize,
    /// How many artifact rows moved to `discarded`.
    pub discarded_artifacts: usize,
    /// The bytes the pass reclaimed from the CAS.
    pub reclaimed_bytes: u64,
    /// The bytes the pass reclaimed outside the CAS (log rolls, cache
    /// charts — irreversible items the daemon executed directly).
    pub reclaimed_bytes_irreversible: u64,
}

/// The outcome of one undo (`storage.undo`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UndoReport {
    /// The token that was undone.
    pub token: String,
    /// How many blobs were restored into the CAS.
    pub restored_blobs: usize,
    /// How many artifact rows moved back to their prior states.
    pub restored_artifacts: usize,
}

/// The outcome of one janitor purge pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PurgeReport {
    /// The tokens purged (their undo windows had closed).
    pub purged_tokens: Vec<String>,
    /// The blobs hard-deleted.
    pub purged_blobs: usize,
}

/// The trash directory: `<cas root>/../trash` (one token per pass).
fn trash_root(cas: &CasStore) -> PathBuf {
    cas.root()
        .parent()
        .map_or_else(|| cas.root().to_path_buf(), PathBuf::from)
        .join("trash")
}

fn parse_state(state: &str) -> ArtifactState {
    ArtifactState::parse(state).unwrap_or(ArtifactState::Received)
}

/// Stages one plan into the trash and moves the rows (the executor's
/// apply edge). `consent` is the user's explicit confirmation — when
/// `false`, any plan item carrying `consent_required` aborts the whole
/// pass before the first byte moves (A1, fail-closed; INV-14: a refused
/// pass has no side effects). Irreversible items (the logs/cache bulk
/// categories) are the daemon's edges, not the CAS executor's — they are
/// counted into `reclaimed_bytes_irreversible` and assumed already done.
///
/// # Errors
///
/// [`anyhow::Error`] for storage failures and a consent-gated item
/// without the consent flag.
pub fn apply_cleanup(
    service: &ArtifactService,
    items: &[CleanupItem],
    consent: bool,
    now_ms: u64,
    undo_window_ms: u64,
) -> Result<CleanupApplied> {
    // A1 fail-closed gate: inspect before any side effect.
    if !consent && items.iter().any(|item| item.consent_required) {
        return Err(anyhow!(
            "E3004: the plan contains consent-gated items (artifacts referenced by active \
             sessions or not yet applied) — pass the user's consent to clean them"
        ));
    }
    let cas = service.cas();
    let token = format!("cu-{}-{}", now_ms, std::process::id());
    let deadline_ms = now_ms.saturating_add(undo_window_ms);
    let mut staged_blobs: Vec<StagedBlob> = Vec::new();
    let mut discarded: Vec<DiscardedArtifact> = Vec::new();
    let mut reclaimed = 0_u64;
    let mut reclaimed_irreversible = 0_u64;

    // The dedupe map (M131 A1: one hash can back several ids) — a blob is
    // staged out only when no other row shares it.
    let hash_refs: std::collections::BTreeMap<String, usize> = {
        let shared = service.store();
        let store = shared.lock().map_err(|_| anyhow!("store lock poisoned"))?;
        let mut map: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
        for row in store.list_artifacts(MAX_TRANSFER_ITEMS)? {
            *map.entry(row.sha256).or_default() += 1;
        }
        map
    };

    let trash_dir = trash_root(cas).join(&token);
    std::fs::create_dir_all(&trash_dir).context("creating the cleanup trash directory")?;

    let outcome: Result<()> = (|| {
        for item in items {
            match item.category {
                StorageCategory::Artifacts => {
                    let is_artifact_row = item.target.starts_with("art-");
                    if is_artifact_row {
                        let shared = service.store();
                        let store = shared.lock().map_err(|_| anyhow!("store lock poisoned"))?;
                        let row = store
                            .artifact(&item.target)?
                            .ok_or_else(|| anyhow!("artifact {} is not recorded", item.target))?;
                        let prior_state = row.state.clone();
                        // Stage the blob out of the CAS (same-volume rename)
                        // only when no other row references the hash.
                        let shared = hash_refs.get(&row.sha256).is_some_and(|count| *count > 1);
                        drop(store);
                        let size = cas
                            .size(&row.sha256)?
                            .ok_or_else(|| anyhow!("blob {} is missing", row.sha256))?;
                        if !shared && size > 0 {
                            let from = cas.blob_path(&row.sha256)?;
                            let to = trash_dir.join(&row.sha256);
                            std::fs::rename(from, to)
                                .with_context(|| format!("staging blob {}", row.sha256))?;
                            staged_blobs.push(StagedBlob {
                                sha256: row.sha256.clone(),
                                size,
                            });
                        }
                        // The row moves to `discarded` (the receipt carries
                        // the prior state; the row and its document move
                        // together — the M131 convention).
                        if let Some(document) = service.get(&item.target)? {
                            let mut moved = document;
                            moved.state = ArtifactState::Discarded;
                            let now = crate::artifacts::now_ms();
                            let shared = service.store();
                            let store =
                                shared.lock().map_err(|_| anyhow!("store lock poisoned"))?;
                            store.record_artifact(&to_row(&moved, now))?;
                            store.set_artifact_state(
                                &item.target,
                                ArtifactState::Discarded.as_str(),
                                now,
                            )?;
                        }
                        discarded.push(DiscardedArtifact {
                            id: item.target.clone(),
                            prior_state,
                        });
                        reclaimed = reclaimed.saturating_add(item.bytes);
                    } else {
                        // The orphan-blob repair: no row references the
                        // hash (the scan proved it), so staging is safe.
                        let size = cas
                            .size(&item.target)?
                            .ok_or_else(|| anyhow!("blob {} is missing", item.target))?;
                        let from = cas.blob_path(&item.target)?;
                        let to = trash_dir.join(&item.target);
                        std::fs::rename(&from, &to)
                            .with_context(|| format!("staging orphan blob {}", item.target))?;
                        staged_blobs.push(StagedBlob {
                            sha256: item.target.clone(),
                            size,
                        });
                        reclaimed = reclaimed.saturating_add(item.bytes);
                    }
                }
                // The daemon executes the irreversible bulk items against
                // its own directories (M15 log dir, M109 chart cache); the
                // CAS executor only counts what was already reclaimed.
                StorageCategory::Logs | StorageCategory::Caches => {
                    reclaimed_irreversible = reclaimed_irreversible.saturating_add(item.bytes);
                }
                // Report-only categories never plan items (the planner
                // pins it; the executor refuses one that smuggles in).
                StorageCategory::Worktrees | StorageCategory::Database => {
                    return Err(anyhow!(
                        "the {:?} category is report-only — its cleanup verbs are the \
                         owning milestones' surfaces",
                        item.category
                    ));
                }
            }
        }
        Ok(())
    })();

    if let Err(error) = outcome {
        // Best-effort rollback: anything already staged for THIS pass goes
        // back before the error surfaces (a refused/failed pass leaves no
        // side effects behind — INV-14's retries-never-regress).
        // Deliberately discarded: the original error surfaces unchanged; a
        // rollback failure only means trash remains for the next pass (M29 T2).
        let _ = restore_blobs(cas, &trash_dir, &staged_blobs);
        let _ = std::fs::remove_dir_all(&trash_dir); // trash is retried next pass (M29 T2)
        return Err(error);
    }

    let receipt = CleanupReceipt {
        token: token.clone(),
        deadline_ms,
        staged_blobs: staged_blobs.clone(),
        discarded: discarded.clone(),
        reclaimed_bytes: reclaimed,
    };
    let receipt_path = trash_dir.join("receipt.json");
    let part = trash_dir.join("receipt.json.part");
    std::fs::write(&part, serde_json::to_vec(&receipt)?)?;
    std::fs::rename(&part, &receipt_path)?;

    service
        .store()
        .lock()
        .map_err(|_| anyhow!("store lock poisoned"))?
        .record_event(
            EVENT_STORAGE_CLEANED,
            &format!(
                "{token} staged={} discarded={} bytes={reclaimed}",
                staged_blobs.len(),
                discarded.len()
            ),
            crate::artifacts::now_ms(),
        )?;

    Ok(CleanupApplied {
        token,
        deadline_ms,
        staged_blobs: staged_blobs.len(),
        discarded_artifacts: discarded.len(),
        reclaimed_bytes: reclaimed,
        reclaimed_bytes_irreversible: reclaimed_irreversible,
    })
}

/// Renames the staged blobs back into the CAS (the shared undo step).
fn restore_blobs(
    cas: &CasStore,
    trash_dir: &std::path::Path,
    staged: &[StagedBlob],
) -> Result<usize> {
    let mut restored = 0;
    for blob in staged {
        let from = trash_dir.join(&blob.sha256);
        if !from.exists() {
            continue;
        }
        // The CAS path is already the verified-hash path (INV-11); the
        // rename is idempotent for a blob that never left.
        let to = cas.blob_path(&blob.sha256)?;
        if !to.exists() {
            std::fs::rename(&from, &to)
                .with_context(|| format!("restoring blob {}", blob.sha256))?;
        }
        restored += 1;
    }
    Ok(restored)
}

/// Undoes one staged pass within its undo window (`storage.undo`): the
/// blobs return to the CAS and the rows move back to their prior states.
/// Past the deadline the answer is an error — the janitor may already
/// have purged the trash (INV-15: the honest answer, never a guess).
///
/// # Errors
///
/// [`anyhow::Error`] when the token is unknown, the window has closed or
/// the restore fails.
pub fn undo_staged(service: &ArtifactService, token: &str, now_ms: u64) -> Result<UndoReport> {
    let cas = service.cas();
    let trash_dir = trash_root(cas).join(token);
    if token.contains('/') || token.contains('\\') || token != token.trim() {
        return Err(anyhow!("E3004: malformed cleanup token {token:?}"));
    }
    let receipt_path = trash_dir.join("receipt.json");
    let raw = std::fs::read(&receipt_path)
        .with_context(|| format!("cleanup token {token} is unknown"))?;
    let receipt: CleanupReceipt = serde_json::from_slice(&raw)?;
    if now_ms >= receipt.deadline_ms {
        return Err(anyhow!(
            "E4002: the undo window for {token} closed at {} — the trash is the janitor's now",
            receipt.deadline_ms
        ));
    }
    let restored_blobs = restore_blobs(cas, &trash_dir, &receipt.staged_blobs)?;
    let mut restored_artifacts = 0;
    {
        let shared = service.store();
        let store = shared.lock().map_err(|_| anyhow!("store lock poisoned"))?;
        for row in &receipt.discarded {
            let now = crate::artifacts::now_ms();
            let prior = parse_state(&row.prior_state);
            if store.set_artifact_state(&row.id, prior.as_str(), now)? {
                restored_artifacts += 1;
            }
        }
        store.record_event(
            EVENT_STORAGE_UNDONE,
            &format!("{token} blobs={restored_blobs} artifacts={restored_artifacts}"),
            crate::artifacts::now_ms(),
        )?;
    }
    std::fs::remove_dir_all(&trash_dir).with_context(|| format!("clearing trash {token}"))?;
    Ok(UndoReport {
        token: token.to_string(),
        restored_blobs,
        restored_artifacts,
    })
}

/// Purges every trash token whose undo window has closed (the janitor's
/// hard-delete pass — the only path that destroys staged bytes).
///
/// # Errors
///
/// [`anyhow::Error`] when the trash root cannot be read.
pub fn purge_expired(service: &ArtifactService, now_ms: u64) -> Result<PurgeReport> {
    let cas = service.cas();
    let root = trash_root(cas);
    let mut report = PurgeReport::default();
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Ok(report);
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(token) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        let receipt_path = path.join("receipt.json");
        let Ok(raw) = std::fs::read(&receipt_path) else {
            continue;
        };
        let Ok(receipt) = serde_json::from_slice::<CleanupReceipt>(&raw) else {
            continue;
        };
        if now_ms < receipt.deadline_ms {
            continue;
        }
        report.purged_blobs += receipt.staged_blobs.len();
        report.purged_tokens.push(receipt.token);
        std::fs::remove_dir_all(&path).with_context(|| format!("purging trash {token}"))?;
    }
    Ok(report)
}

/// Lists the live (un-purged) receipts — the storage view's "pending
/// cleanup" line. Returns `(token, deadline_ms, staged blobs, discarded
/// rows, reclaimed bytes)`.
///
/// # Errors
///
/// [`anyhow::Error`] when the trash root cannot be read.
pub fn pending_receipts(service: &ArtifactService) -> Result<Vec<CleanupReceipt>> {
    let cas = service.cas();
    let root = trash_root(cas);
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Ok(out);
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(raw) = std::fs::read(path.join("receipt.json")) else {
            continue;
        };
        if let Ok(receipt) = serde_json::from_slice::<CleanupReceipt>(&raw) {
            out.push(receipt);
        }
    }
    out.sort_by(|a, b| a.token.cmp(&b.token));
    Ok(out)
}

/// The executor's store handle type (the daemon's service construction
/// passes the same `Arc<Mutex<Box<dyn BraidStore>>>`).
pub type SharedStore = Arc<Mutex<Box<dyn BraidStore>>>;
