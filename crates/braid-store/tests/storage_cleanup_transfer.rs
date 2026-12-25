//! The M156 executor/transfer tests (`docs/milestones/M156.md` T1/T2):
//! the trash-staged cleanup (apply → undo within the window → purge past
//! it) and the hash-verified whole-store transfer (export → wipe →
//! import round trip, idempotent re-import, refused corruption).

use braid_model::artifact::{ArtifactKind, ArtifactOrigin};
use braid_model::storage_policy::{CleanupItem, CleanupReason, StorageCategory};
use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::cleanup::{
    self, CleanupApplied, DiscardedArtifact, StagedBlob, apply_cleanup, pending_receipts,
    purge_expired, undo_staged,
};
use braid_store::store_transfer::{export_store, import_store};
use braid_store::{BraidStore, SqliteStore};
use std::sync::{Arc, Mutex};

fn service(tag: &str) -> anyhow::Result<(tempfile::TempDir, Arc<ArtifactService>)> {
    let tmp = tempfile::tempdir()?;
    let (db, _notice) = SqliteStore::open(&tmp.path().join(format!("{tag}.db")))?;
    let cas_root = tmp.path().join("artifacts").join("cas");
    let service = Arc::new(ArtifactService::new(
        &cas_root,
        Arc::new(Mutex::new(Box::new(db))),
        None,
        Arc::new(NoopOpener),
    )?);
    Ok((tmp, service))
}

fn ingest_request(name: &str, seed: u8) -> IngestRequest {
    IngestRequest {
        name: name.to_string(),
        kind: ArtifactKind::Archive,
        bytes: seed_payload(seed),
        session: Some("sess-1".to_string()),
        platform: "zai".to_string(),
        url: None,
        repo: None,
        worktree: None,
        origin: ArtifactOrigin::Adapter,
    }
}

fn seed_payload(seed: u8) -> Vec<u8> {
    let mut bytes = vec![b'P', b'K', 0x03, 0x04];
    bytes.extend(std::iter::repeat_n(seed, 64));
    bytes
}

fn artifact_item(id: &str, bytes: u64) -> CleanupItem {
    CleanupItem {
        category: StorageCategory::Artifacts,
        target: id.to_string(),
        name: format!("{id}.zip"),
        bytes,
        reason: CleanupReason::RetentionAge { keep_days: 30 },
        consent_required: false,
        reversible: true,
    }
}

/// T1 apply: the settled artifact's blob stages into the trash, the row
/// moves to `discarded`, and the receipt is discoverable.
#[test]
fn apply_stages_the_blob_and_discards_the_row() -> anyhow::Result<()> {
    let (_tmp, service) = service("apply")?;
    let ingested = service.ingest(&ingest_request("build.zip", 1))?;
    // The M134 archive inspection settles the ingest to `inspected` — the
    // planner's applied-only default would not select it, so the executor
    // test moves it to `applied` first (the M140 lifecycle verb).
    service.mark_applied(&braid_store::StoredArtifactApply {
        artifact_id: ingested.id.clone(),
        repo: "repo".to_string(),
        branch: "braid/art-1".to_string(),
        worktree: "/tmp/wt".to_string(),
        base_sha: "abc".to_string(),
        head_sha: "def".to_string(),
        mode: "overlay".to_string(),
        applied_ms: 900,
    })?;

    let applied: CleanupApplied = apply_cleanup(
        &service,
        &[artifact_item(&ingested.id, 68)],
        false,
        1_000,
        3_600_000,
    )?;
    assert_eq!(applied.staged_blobs, 1);
    assert_eq!(applied.discarded_artifacts, 1);
    assert_eq!(applied.reclaimed_bytes, 68);
    assert!(applied.deadline_ms >= 1_000 + 3_600_000 - 1);

    // The blob left the CAS and sits in the trash with its receipt.
    assert!(!service.cas().has(&ingested.sha256));
    let receipts = pending_receipts(&service)?;
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].token, applied.token);
    assert_eq!(
        receipts[0].staged_blobs,
        vec![StagedBlob {
            sha256: ingested.sha256.clone(),
            size: 68,
        }]
    );
    assert_eq!(
        receipts[0].discarded,
        vec![DiscardedArtifact {
            id: ingested.id.clone(),
            prior_state: "applied".to_string(),
        }]
    );
    // The row is discarded; the events landed.
    let row = service
        .store()
        .lock()
        .map_err(|_| anyhow::anyhow!("poisoned"))?
        .artifact(&ingested.id)?
        .expect("the row survives");
    assert_eq!(row.state, "discarded");
    let events = service
        .store()
        .lock()
        .map_err(|_| anyhow::anyhow!("poisoned"))?
        .recent_events(64)?;
    assert!(
        events
            .iter()
            .any(|event| event.kind == cleanup::EVENT_STORAGE_CLEANED),
        "the storage.cleaned event landed"
    );
    Ok(())
}

/// A1, executor side: a consent-gated item with no consent flag aborts
/// the whole pass — no byte moves, no row changes, no receipt.
#[test]
fn apply_without_consent_refuses_consented_items() -> anyhow::Result<()> {
    let (_tmp, service) = service("consent")?;
    let ingested = service.ingest(&ingest_request("report.zip", 2))?;
    let mut item = artifact_item(&ingested.id, 68);
    item.consent_required = true; // A1: active-session / unapplied artifact
    let error = apply_cleanup(&service, &[item.clone()], false, 1_000, 1_000)
        .expect_err("the executor refuses the unconsented plan");
    assert!(error.to_string().contains("consent"));
    // INV-14: the refused pass had no side effects.
    assert!(service.cas().has(&ingested.sha256), "the blob stayed");
    let row = service
        .store()
        .lock()
        .map_err(|_| anyhow::anyhow!("poisoned"))?
        .artifact(&ingested.id)?;
    assert_eq!(row.expect("row").state, "inspected", "the state stayed");
    assert!(pending_receipts(&service)?.is_empty());
    // With the consent flag the same plan runs.
    let applied = apply_cleanup(&service, &[item], true, 1_000, 1_000)?;
    assert_eq!(applied.discarded_artifacts, 1);
    Ok(())
}

/// INV-12: undo within the window restores the blob and the prior state;
/// the trash token disappears.
#[test]
fn undo_within_the_window_restores_blob_and_state() -> anyhow::Result<()> {
    let (_tmp, service) = service("undo")?;
    let ingested = service.ingest(&ingest_request("patch.txt", 3))?;
    let applied = apply_cleanup(
        &service,
        &[artifact_item(&ingested.id, 68)],
        false,
        1_000,
        1_000_000,
    )?;
    assert!(!service.cas().has(&ingested.sha256));

    let report = undo_staged(&service, &applied.token, 1_000 + 500)?;
    assert_eq!(report.restored_blobs, 1);
    assert_eq!(report.restored_artifacts, 1);
    assert!(service.cas().has(&ingested.sha256), "the blob came back");
    let row = service
        .store()
        .lock()
        .map_err(|_| anyhow::anyhow!("poisoned"))?
        .artifact(&ingested.id)?
        .expect("row");
    assert_eq!(row.state, "inspected", "the prior state came back");
    assert!(pending_receipts(&service)?.is_empty(), "the token closed");
    // The undo event landed.
    let events = service
        .store()
        .lock()
        .map_err(|_| anyhow::anyhow!("poisoned"))?
        .recent_events(64)?;
    assert!(
        events
            .iter()
            .any(|event| event.kind == cleanup::EVENT_STORAGE_UNDONE)
    );
    Ok(())
}

/// Past the deadline the undo refuses (the janitor owns the trash), and
/// the purge hard-deletes the staged bytes.
#[test]
fn undo_after_the_window_refuses_and_purge_hard_deletes() -> anyhow::Result<()> {
    let (_tmp, service) = service("purge")?;
    let ingested = service.ingest(&ingest_request("old.zip", 4))?;
    let applied = apply_cleanup(
        &service,
        &[artifact_item(&ingested.id, 68)],
        false,
        1_000,
        500,
    )?;
    let token = applied.token.clone();

    let error = undo_staged(&service, &token, 1_000 + 600).expect_err("the window had closed");
    assert!(error.to_string().contains("undo window"));
    let report = purge_expired(&service, 1_000 + 600)?;
    assert_eq!(report.purged_tokens, vec![token.clone()]);
    assert_eq!(report.purged_blobs, 1);
    assert!(pending_receipts(&service)?.is_empty());
    // A second purge is a no-op (INV-14).
    let again = purge_expired(&service, 1_000 + 700)?;
    assert!(again.purged_tokens.is_empty());
    // A malformed token is refused, never probed (INV-11).
    assert!(undo_staged(&service, "../escape", 1_000).is_err());
    Ok(())
}

/// The dedupe guard: two ids sharing one blob (M131 A1) — the cleanup
/// stages nothing while the second row still references the hash, and the
/// undo puts the state back without touching the bytes.
#[test]
fn shared_blobs_stay_until_their_last_reference() -> anyhow::Result<()> {
    let (_tmp, service) = service("dedupe")?;
    let first = service.ingest(&ingest_request("a.zip", 5))?;
    let second = service.ingest(&ingest_request("b.zip", 5))?; // same bytes → same hash
    assert_eq!(first.sha256, second.sha256, "the M131 dedupe hit");
    let applied = apply_cleanup(
        &service,
        &[artifact_item(&first.id, 68)],
        false,
        1_000,
        1_000_000,
    )?;
    assert_eq!(applied.staged_blobs, 0, "the shared blob stayed in the CAS");
    assert!(service.cas().has(&first.sha256));
    assert_eq!(applied.discarded_artifacts, 1, "only the row moved");
    let report = undo_staged(&service, &applied.token, 1_500)?;
    assert_eq!(report.restored_blobs, 0, "nothing to restore");
    assert_eq!(report.restored_artifacts, 1);
    Ok(())
}

/// T2 export/import: a full round trip through a real SQLite store —
/// wipe the CAS, import, and every blob verifies and every row is back.
#[test]
fn export_import_round_trip_restores_the_store() -> anyhow::Result<()> {
    let (tmp, service) = service("transfer")?;
    let first = service.ingest(&ingest_request("one.zip", 6))?;
    let second = service.ingest(&ingest_request("two.zip", 7))?;
    let export_dir = tmp.path().join("export");
    let report = export_store(&service, &export_dir, 5_000)?;
    assert_eq!(report.artifacts, 2);
    assert_eq!(report.blobs, 2);
    assert!(export_dir.join("manifest.json").exists());

    // A fresh store + empty CAS imports the transfer.
    let (db, _notice) = SqliteStore::open(&tmp.path().join("import.db"))?;
    let cas_root = tmp.path().join("import-cas");
    let shared: Arc<Mutex<Box<dyn BraidStore>>> = Arc::new(Mutex::new(Box::new(db)));
    let import = import_store(&cas_root, &shared, &export_dir, 6_000)?;
    assert_eq!(import.imported_blobs, 2);
    assert_eq!(import.imported_artifacts, 2);
    assert_eq!(import.skipped_blobs + import.skipped_artifacts, 0);

    // The imported store serves both documents and both blobs.
    let cas = braid_store::cas::CasStore::open(&cas_root)?;
    assert!(cas.has(&first.sha256) && cas.has(&second.sha256));
    let rows = shared
        .lock()
        .map_err(|_| anyhow::anyhow!("poisoned"))?
        .list_artifacts(16)?;
    assert_eq!(rows.len(), 2);

    // Re-import is the idempotent no-op (INV-14).
    let again = import_store(&cas_root, &shared, &export_dir, 7_000)?;
    assert_eq!(again.imported_blobs + again.imported_artifacts, 0);
    assert_eq!(again.skipped_blobs, 2);
    assert_eq!(again.skipped_artifacts, 2);
    Ok(())
}

/// T2 integrity: a corrupted transfer blob is refused wholesale (INV-11 —
/// the hash travels with the bytes), and a partial export (no manifest)
/// never imports.
#[test]
fn import_refuses_corruption_and_partial_transfers() -> anyhow::Result<()> {
    let (tmp, service) = service("corrupt")?;
    service.ingest(&ingest_request("x.zip", 8))?;
    let export_dir = tmp.path().join("export");
    export_store(&service, &export_dir, 1_000)?;

    // Corrupt one blob in place.
    let blobs_dir = export_dir.join("blobs");
    let blob_path = std::fs::read_dir(&blobs_dir)?
        .next()
        .expect("one blob")?
        .path();
    std::fs::write(&blob_path, b"tampered")?;
    let (db, _notice) = SqliteStore::open(&tmp.path().join("victim.db"))?;
    let shared: Arc<Mutex<Box<dyn BraidStore>>> = Arc::new(Mutex::new(Box::new(db)));
    let cas_root = tmp.path().join("victim-cas");
    let error = import_store(&cas_root, &shared, &export_dir, 2_000)
        .expect_err("the corrupted blob must refuse the import");
    assert!(error.to_string().contains("does not hash to its name"));

    // A directory without a manifest is not a transfer.
    let partial = tmp.path().join("partial");
    std::fs::create_dir_all(&partial)?;
    let error = import_store(&cas_root, &shared, &partial, 2_000)
        .expect_err("a partial export must refuse");
    assert!(error.to_string().contains("no manifest.json"));
    Ok(())
}
