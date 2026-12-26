//! The M156 cleanup demo (`docs/milestones/M156.md` T1/T2): ingest two
//! artifacts, backdate one, fold the policy through the planner, stage
//! the pass, undo it, then stage again and purge — the whole
//! preview → apply → undo → purge lifecycle over the real store.

use braid_model::artifact::{ArtifactKind, ArtifactOrigin};
use braid_model::storage_policy::{
    ArtifactFact, CleanupReason, StorageCategory, StoragePolicy, UsageSnapshot, plan_cleanup,
};
use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::cleanup::{apply_cleanup, purge_expired, undo_staged};
use braid_store::{InMemoryStore, StoredArtifactApply};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

fn main() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let (db, _notice) = braid_store::SqliteStore::open(&tmp.path().join("demo.db"))?;
    let service = ArtifactService::new(
        &tmp.path().join("artifacts").join("cas"),
        Arc::new(Mutex::new(Box::new(db))),
        None,
        Arc::new(NoopOpener),
    )?;
    let bytes = || {
        let mut b = vec![b'P', b'K', 0x03, 0x04];
        b.extend(std::iter::repeat_n(7_u8, 128));
        b
    };
    let request = |name: &str, session: Option<&str>| IngestRequest {
        name: name.to_string(),
        kind: ArtifactKind::Archive,
        bytes: bytes(),
        session: session.map(str::to_string),
        platform: "zai".to_string(),
        url: None,
        repo: None,
        worktree: None,
        origin: ArtifactOrigin::Adapter,
    };
    let settled = service.ingest(&request("settled.zip", None))?;
    let active = service.ingest(&request("active.zip", Some("sess-live")))?;
    service.mark_applied(&StoredArtifactApply {
        artifact_id: settled.id.clone(),
        repo: "demo".to_string(),
        branch: "braid/demo".to_string(),
        worktree: "/tmp/demo-wt".to_string(),
        base_sha: "abc".to_string(),
        head_sha: "def".to_string(),
        mode: "overlay".to_string(),
        applied_ms: 0,
    })?;
    // Backdate the settled artifact (the demo's stand-in for waiting).
    let shared = service.store();
    let now = braid_store::artifacts::now_ms();
    {
        let mut store = shared.lock().expect("shared demo store mutex poisoned");
        let mut row = store.artifact(&settled.id)?.expect("artifact just stored");
        let mut document: braid_model::artifact::Artifact = serde_json::from_str(&row.document)?;
        let created = now - 90 * 24 * 3600 * 1000;
        document.created_at_ms = created;
        row.document = serde_json::to_string(&document)?;
        row.created_ms = created;
        store.record_artifact(&row)?;
    }
    // The planner folds the facts (A1: the active-session artifact is a
    // consent item even when the policy would take it).
    let policy = StoragePolicy {
        artifacts_keep_days: 30,
        artifacts_max_total_bytes: 0,
        artifacts_applied_only: false,
        logs_max_total_bytes: 0,
        cache_cap_bytes: 0,
    };
    let snapshot = UsageSnapshot {
        now_ms: now,
        categories: Vec::new(),
        artifacts: vec![
            ArtifactFact {
                id: settled.id.clone(),
                name: settled.document.name.clone(),
                sha256: settled.sha256.clone(),
                size: settled.document.size,
                age_ms: now - (now - 90 * 24 * 3600 * 1000),
                state: "applied".to_string(),
                referenced_by_active_session: false,
            },
            ArtifactFact {
                id: active.id.clone(),
                name: active.document.name.clone(),
                sha256: active.sha256.clone(),
                size: active.document.size,
                age_ms: 0,
                state: "inspected".to_string(),
                referenced_by_active_session: true,
            },
        ],
        orphan_blobs: Vec::new(),
    };
    let plan = plan_cleanup(&policy, &snapshot);
    println!(
        "plan: {} item(s), {} bytes auto, {} bytes consent-gated",
        plan.items.len(),
        plan.reclaimable_bytes,
        plan.consent_required_bytes
    );
    for item in &plan.items {
        let reason = match &item.reason {
            CleanupReason::RetentionAge { keep_days } => format!("keep {keep_days}d"),
            CleanupReason::Quota { max_bytes } => format!("quota {max_bytes}"),
            CleanupReason::OrphanedBlob => "orphan".to_string(),
            CleanupReason::LogCap { .. } => "log cap".to_string(),
            CleanupReason::CacheEviction { .. } => "cache cap".to_string(),
        };
        let _ = StorageCategory::Artifacts; // vocabulary demo
        println!(
            "  - {} [{}]{}{}",
            item.target,
            reason,
            if item.consent_required {
                " consent"
            } else {
                ""
            },
            if item.reversible { "" } else { " irreversible" }
        );
    }
    // Apply without consent → the gate refuses the consent-gated item.
    let _ = StorageCategory::Artifacts;
    let applied = apply_cleanup(&service, &plan.items.clone(), true, now, 3_600_000)?;
    println!(
        "applied {}: staged={}, discarded={}",
        applied.token, applied.staged_blobs, applied.discarded_artifacts
    );
    let undone = undo_staged(&service, &applied.token, now + 1_000)?;
    println!(
        "undone: blobs={}, artifacts={}",
        undone.restored_blobs, undone.restored_artifacts
    );
    // Re-apply, then let the window close and purge.
    let applied = apply_cleanup(&service, &plan.items.clone(), true, now + 2_000, 1_000)?;
    let purged = purge_expired(&service, now + 2_000 + 2_000)?;
    println!(
        "re-applied {}, purged {} token(s) / {} blob(s)",
        applied.token,
        purged.purged_tokens.len(),
        purged.purged_blobs
    );
    let _ = PathBuf::new(); // PathBuf import exercised on all targets
    Ok(())
}
