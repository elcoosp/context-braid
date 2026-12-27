//! M163 T3 (`docs/milestones/M163.md`) — the delete-all seam on the
//! stores: `BraidStore::wipe_user_data` removes every collected-data
//! category (sessions, events, notifications, corrections, aliases,
//! artifacts + their apply/review/ledger rows, provenance, hand-off
//! links, notes, bookmarks, the prompt-library index, sync records and
//! attention items) in one call and reports what it removed, while the
//! user-owned configuration rows (settings, mutes, repo bindings, project
//! groups, sync devices) survive so the daemon stays usable after the
//! wipe. The Privacy pane's delete-all drives this method.
//!
//! Plan contract pinned here (quoted for plan-fidelity):
//! > **T3.** "Update `PRIVACY.md`, store privacy answers,
//! > `PrivacyInfo.xcprivacy`, in-app Privacy pane and 'What's stored'
//! > viewer with delete-all."

#![forbid(unsafe_code)]

use braid_model::artifact::{ArtifactKind, ArtifactOrigin};
use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::store::{StoredSessionBookmark, StoredSessionNote};
use braid_store::{BraidStore, InMemoryStore, SqliteStore};
use std::sync::{Arc, Mutex};

fn ingest_request() -> IngestRequest {
    IngestRequest {
        name: "wipe-me.zip".to_string(),
        kind: ArtifactKind::Archive,
        bytes: vec![b'P', b'K', 0x03, 0x04, 0x00, 0x01],
        session: Some("wipe-session".to_string()),
        platform: "zai".to_string(),
        url: None,
        repo: None,
        worktree: None,
        origin: ArtifactOrigin::Adapter,
    }
}

/// A seeded store: one event, one notification, one note, one bookmark and
/// one artifact row (+ its CAS blob) — the categories the receipt must
/// account for.
fn seed(
    shared: &Arc<Mutex<Box<dyn BraidStore>>>,
    cas_root: &std::path::Path,
) -> anyhow::Result<Arc<ArtifactService>> {
    let service = Arc::new(ArtifactService::new(
        cas_root,
        Arc::clone(shared),
        None,
        Arc::new(NoopOpener),
    )?);
    service.ingest(&ingest_request())?;
    let store = shared
        .lock()
        .map_err(|_| anyhow::anyhow!("poisoned store lock"))?;
    store.record_event("test.seed", "wipe", 1)?;
    store.record_notification("n1", 0, 1)?;
    store.upsert_note(&StoredSessionNote {
        id: "note-1".to_string(),
        session_id: Some("wipe-session".to_string()),
        repo: None,
        body: "kept until wiped".to_string(),
        links_json: "[]".to_string(),
        created_ms: 1,
        updated_ms: 1,
    })?;
    store.upsert_bookmark(&StoredSessionBookmark {
        id: "bm-1".to_string(),
        session_id: "wipe-session".to_string(),
        kind: "conversation_url".to_string(),
        target: "https://chat.example/c/1".to_string(),
        label: None,
        created_ms: 1,
        updated_ms: 1,
    })?;
    Ok(service)
}

/// The wipe receipt must name every category it removed, the content must
/// actually be gone, and the configuration rows must survive.
#[test]
fn in_memory_wipe_reports_and_clears_every_category() -> anyhow::Result<()> {
    let cas = std::env::temp_dir().join(format!("braid-m163-cas-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cas);
    let shared: Arc<Mutex<Box<dyn BraidStore>>> =
        Arc::new(Mutex::new(Box::new(InMemoryStore::new())));
    let service = seed(&shared, &cas)?;
    anyhow::ensure!(service.cas().usage()? > 0, "the fixture must seed a blob");
    store_roundtrip(&shared)?;
    let _ = std::fs::remove_dir_all(&cas);
    Ok(())
}

/// The SQLite store wipes the same categories transactionally and keeps
/// the schema intact (reads keep working, settings survive).
#[test]
fn sqlite_wipe_reports_and_clears_every_category() -> anyhow::Result<()> {
    let dir = tempfile::Builder::new()
        .prefix("braid-m163-sqlite-wipe-")
        .tempdir()?;
    let (db, _notice) = SqliteStore::open(&dir.path().join("braid.db"))?;
    let shared: Arc<Mutex<Box<dyn BraidStore>>> = Arc::new(Mutex::new(Box::new(db)));
    let cas = dir.path().join("cas");
    let service = seed(&shared, &cas)?;
    anyhow::ensure!(service.cas().usage()? > 0, "the fixture must seed a blob");
    store_roundtrip(&shared)?;
    Ok(())
}

fn store_roundtrip(shared: &Arc<Mutex<Box<dyn BraidStore>>>) -> anyhow::Result<()> {
    let store = shared.lock().map_err(|_| anyhow::anyhow!("poisoned"))?;
    store.set_setting("m163", "kept")?;
    let receipt = store.wipe_user_data()?;
    // Two events: the fixture's own and the artifact ingest's
    // `artifact.captured` row (M131 A3 — the store logs its pipeline).
    anyhow::ensure!(receipt.events == 2, "events: {receipt:?}");
    anyhow::ensure!(receipt.notifications == 1, "notifications: {receipt:?}");
    anyhow::ensure!(receipt.artifacts == 1, "artifacts: {receipt:?}");
    anyhow::ensure!(receipt.notes == 1, "notes: {receipt:?}");
    anyhow::ensure!(receipt.bookmarks == 1, "bookmarks: {receipt:?}");

    // The content is gone from every wiped category; reads still work.
    anyhow::ensure!(
        store.recent_notifications(10)?.is_empty(),
        "notifications must be empty"
    );
    anyhow::ensure!(store.note("note-1")?.is_none(), "notes must be empty");
    anyhow::ensure!(
        store.list_artifacts(10)?.is_empty(),
        "artifact rows must be empty"
    );
    anyhow::ensure!(
        store.get_setting("m163")?.as_deref() == Some("kept"),
        "settings must survive the wipe"
    );
    let again = store.wipe_user_data()?;
    anyhow::ensure!(
        again.events == 0,
        "the second wipe finds nothing: {again:?}"
    );
    Ok(())
}
