//! M140 T3 (`docs/milestones/M140.md`) — the durable
//! artifact ↔ worktree ↔ branch mapping: the store seam behind the apply
//! pipeline.
//!
//! Roadmap task pinned here (quoted for plan-fidelity):
//! > **T3.** Idempotent re-apply, resumable, cancellable; stores mapping
//! > artifact ↔ worktree ↔ branch.
//!
//! The shared scenario runs against both backends (the M12 T3 trait
//! convention) and pins the INV-14 exactly-once semantics: a re-apply
//! advances the same mapping row and re-stamps the document, it never
//! duplicates side effects.

#![forbid(unsafe_code)]

use braid_model::artifact::{ArtifactKind, ArtifactState, compose_artifact_id};
use braid_store::artifacts::{ArtifactService, EVENT_APPLIED, IngestRequest, NoopOpener};
use braid_store::{BraidStore, InMemoryStore, StoredArtifactApply};
use std::sync::{Arc, Mutex};

/// The shared scenario (M12 T3): identical expectations for the SQLite
/// and in-memory stores.
fn exercise_apply_mapping<S: BraidStore + 'static>(store: S) -> anyhow::Result<()> {
    let service = ArtifactService::new(
        // The CAS root rides a scratch dir the test owns.
        &std::env::temp_dir().join(format!("braid-m140-{}", std::process::id())),
        Arc::new(Mutex::new(Box::new(store))),
        None,
        Arc::new(NoopOpener),
    )?;
    let ingested = service.ingest(&IngestRequest {
        name: "fix.patch".to_string(),
        kind: ArtifactKind::Patch,
        bytes: b"--- a/src/main.rs\n+++ b/src/main.rs\n".to_vec(),
        session: Some("sess-9".to_string()),
        platform: "drop-inbox".to_string(),
        url: None,
        repo: Some("/repo".to_string()),
        worktree: None,
        origin: braid_model::artifact::ArtifactOrigin::DropInbox,
    })?;
    let id = ingested.id.clone();

    // Before the apply: no mapping, `received` state, no worktree.
    anyhow::ensure!(service.apply_record(&id)?.is_none());

    let apply = StoredArtifactApply {
        artifact_id: id.clone(),
        repo: "/repo".to_string(),
        branch: "braid/sess-9/abc1234".to_string(),
        worktree: "/repo-braid-sess-9-abc1234".to_string(),
        base_sha: "1111111".to_string(),
        head_sha: "2222222".to_string(),
        mode: "overlay".to_string(),
        applied_ms: 5_000,
    };
    anyhow::ensure!(service.mark_applied(&apply)?, "the apply records");

    // The mapping is durable and the document moved to `applied` with the
    // worktree stamped (T3: "stores mapping artifact ↔ worktree ↔ branch").
    let record = service
        .apply_record(&id)?
        .ok_or_else(|| anyhow::anyhow!("mapping missing after mark_applied"))?;
    anyhow::ensure!(record == apply, "the mapping round-trips");
    let document = service
        .get(&id)?
        .ok_or_else(|| anyhow::anyhow!("document missing"))?;
    anyhow::ensure!(document.state == ArtifactState::Applied);
    anyhow::ensure!(
        document.location.worktree.as_deref() == Some("/repo-braid-sess-9-abc1234"),
        "the worktree location is stamped"
    );

    // The `artifact.applied` event landed (T3 "+ events").
    let events = service
        .store()
        .lock()
        .map_err(|_| anyhow::anyhow!("poisoned"))?
        .recent_events(50)?;
    anyhow::ensure!(
        events
            .iter()
            .any(|event| event.kind == EVENT_APPLIED && event.subject.contains(&id)),
        "the applied event is recorded"
    );

    // Idempotent re-apply (INV-14): the same artifact advances the same
    // row — no duplicate mapping, the document stays coherent.
    let re_apply = StoredArtifactApply {
        head_sha: "3333333".to_string(),
        applied_ms: 6_000,
        ..apply.clone()
    };
    anyhow::ensure!(service.mark_applied(&re_apply)?, "the re-apply records");
    let record = service
        .apply_record(&id)?
        .ok_or_else(|| anyhow::anyhow!("mapping missing after re-apply"))?;
    anyhow::ensure!(record.head_sha == "3333333" && record.applied_ms == 6_000);
    let document = service
        .get(&id)?
        .ok_or_else(|| anyhow::anyhow!("missing"))?;
    anyhow::ensure!(document.state == ArtifactState::Applied);

    // An unknown artifact records nothing (honest `false`, INV-15).
    let unknown = StoredArtifactApply {
        artifact_id: compose_artifact_id("deadbeefdead", "missing.zip"),
        ..apply.clone()
    };
    anyhow::ensure!(!service.mark_applied(&unknown)?);
    anyhow::ensure!(service.apply_record(&unknown.artifact_id)?.is_none());
    Ok(())
}

#[test]
fn apply_mapping_memory_store() -> anyhow::Result<()> {
    exercise_apply_mapping(InMemoryStore::new())
}

#[test]
fn apply_mapping_sqlite_store() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, _notice) = braid_store::SqliteStore::open(&dir.path().join("braid.db"))?;
    exercise_apply_mapping(store)
}
