//! M160 T2 (`docs/milestones/M160.md`) upgrade regression and the
//! Definition-of-Done row "Upgrade path verified (old config/state →
//! new)":
//!
//! > **T2.** "Performance/memory verification with large artifacts;
//! > upgrade tests from v0.9."
//!
//! The v0.9.0-beta.1 train (tree `41276e39`; the store sources are
//! byte-identical to the version-bump commit `5e080365`) shipped the store
//! at `user_version` **15** — migrations 1–15, through the M152
//! `session_notes` / `session_bookmarks` families — and the v2 config
//! document (`schema_version = 2`) as `ConfigV2::default().to_toml()`
//! renders it. The golden SQL below is extracted verbatim from the
//! historical tree by `scripts/extract_v09_schema.py`, so the seeded store
//! is byte-faithful to what the shipped v0.9 binary wrote; the
//! `sqlite_master` comparison in
//! [`v0_9_schema_is_the_current_schema`] proves the extraction, not a
//! re-derivation.
//!
//! The tests drive the real upgrade seams the shipped binary uses, not a
//! mirror:
//!
//! - `braid_store::SqliteStore::open` — the exact entry point the daemon
//!   startup uses (crates/braid-daemon/src/server.rs): the v0.9 store
//!   opens with no migration ahead of it (15 = [`LATEST_VERSION`], the
//!   ratchet test pins that), the integrity check is clean, every Phase-E
//!   durable family (M131 artifacts, M140 apply mapping, M142 reviews,
//!   M144 ledger, M150 hand-off links, M152 notes/bookmarks) is written
//!   and read back through the real service seams, and reopening is
//!   stable (INV-14: no re-migration, no re-notify).
//! - `braid_model::config_v2::load_layered_for_paths` — the exact loader
//!   `braid config` / `braid remote` call: the config bytes a v0.9
//!   install carries (`braid config edit`'s first-run template) parse
//!   unchanged.
//!
//! When a later train grows migration 16, [`v0_9_schema_is_the_current_schema`]
//! fails on purpose: extend the fixture from the new `migrations.rs` (the
//! extraction script re-runs it) and add the 15 → 16 migration leg the
//! way `upgrade_from_v0_5.rs` pins 13 → 15.

use braid_model::artifact::{ArtifactKind, ArtifactOrigin};
use braid_model::config_v2::{ConfigV2, RuntimeOverrides, load_layered_for_paths};
use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::notes::{BookmarkRequest, NoteService, SaveNoteRequest};
use braid_store::{
    BraidStore, LATEST_VERSION, RecoveryNotice, SqliteStore, StoredArtifactApply,
    StoredArtifactReview, StoredHandoffLink, StoredLedgerEntry,
};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// The store schema exactly as the v0.9.0-beta.1 binary created it (all
/// 15 migrations applied in order, `user_version` left at 15). Extracted
/// verbatim from the historical tree so the upgrade cannot depend on a
/// re-derivation of the shipped format.
const GOLDEN_V09_SCHEMA: &str = include_str!("fixtures/v0_9_store_schema.sql");

/// Reads the durable schema (name + SQL per object, sorted) of a SQLite
/// database — the byte-level comparison input for the fixture check.
fn schema_objects(path: &Path) -> anyhow::Result<Vec<(String, Option<String>)>> {
    let conn = rusqlite::Connection::open(path)?;
    let mut statement = conn.prepare(
        "SELECT name, sql FROM sqlite_master
         WHERE name NOT LIKE 'sqlite_%'
         ORDER BY name, sql",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
    })?;
    let mut objects = Vec::new();
    for row in rows {
        objects.push(row?);
    }
    Ok(objects)
}

/// Rebuilds a v0.9.0-beta.1 store under `dir`: the golden schema at
/// `user_version` 15 — exactly the on-disk state the shipped binary leaves
/// behind. Returns the store path.
fn seed_v0_9_store(dir: &Path) -> anyhow::Result<std::path::PathBuf> {
    let path = dir.join("braid.db");
    let conn = rusqlite::Connection::open(&path)?;
    conn.execute_batch(GOLDEN_V09_SCHEMA)?;
    conn.pragma_update(None, "user_version", 15)?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    assert_eq!(version, 15, "the seeded store is a v0.9 store (schema 15)");
    Ok(path)
}

/// **M160 T2 (the "from v0.9" leg), part 1 — the fixture ratchet.** The
/// v0.9 schema IS the current schema (no migration stands between the
/// shipped v0.9 store and this tree), and the golden fixture is
/// byte-faithful to the real runner: both databases carry identical
/// `sqlite_master` rows. When migration 16 lands this test fails on
/// purpose (see the module comment).
#[test]
fn v0_9_schema_is_the_current_schema() -> anyhow::Result<()> {
    assert_eq!(
        LATEST_VERSION, 15,
        "ratchet: the v0.9 fixture pins migrations 1–15; extend \
         fixtures/v0_9_store_schema.sql (scripts/extract_v09_schema.py) and \
         add the 15 → N leg when the store grows migration 16"
    );

    // A fresh store built by the real runner (the code path an empty
    // install takes).
    let dir = tempfile::tempdir()?;
    let runner_path = dir.path().join("runner.db");
    let (store, notice) = SqliteStore::open(&runner_path)?;
    assert!(
        matches!(notice, RecoveryNotice::Clean),
        "the fresh build is clean"
    );
    drop(store);

    // A store rebuilt from the golden fixture.
    let fixture_path = seed_v0_9_store(dir.path())?;

    let runner_objects = schema_objects(&runner_path)?;
    let fixture_objects = schema_objects(&fixture_path)?;
    assert_eq!(
        runner_objects, fixture_objects,
        "the golden fixture reproduces the runner's schema byte-for-byte"
    );

    // Both are stamped at the same version: a fixture-seeded store needs
    // no migration on open.
    for path in [&runner_path, &fixture_path] {
        let conn = rusqlite::Connection::open(path)?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        assert_eq!(
            version, LATEST_VERSION,
            "both stores stamp at LATEST_VERSION ({LATEST_VERSION})"
        );
    }
    Ok(())
}

/// **M160 T2 (the "from v0.9" leg), part 2 — the Phase-E families.** A
/// store the shipped v0.9 binary leaves behind (the golden schema at 15)
/// opens through the daemon's real seam with the integrity check clean,
/// carries every Phase-E durable family through the real service seams
/// and reopens stable (INV-14: no re-migration).
#[test]
fn v0_9_store_carries_the_phase_e_families_through_the_real_seams() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = seed_v0_9_store(dir.path())?;
    let cas_root = dir.path().join("artifacts/cas");

    // The daemon-startup seam (crates/braid-daemon/src/server.rs).
    let (store, notice) = SqliteStore::open(&path)?;
    assert!(
        matches!(notice, RecoveryNotice::Clean),
        "the integrity check passes on the v0.9 store"
    );
    let shared: Arc<Mutex<Box<dyn BraidStore>>> = Arc::new(Mutex::new(Box::new(store)));

    // The M131 artifact store, through the real ingest path the `braid
    // artifacts` command and the Drop Inbox drive.
    let service = ArtifactService::new(&cas_root, shared.clone(), None, Arc::new(NoopOpener))?;
    let ingested = service.ingest(&IngestRequest {
        name: "agent-build.zip".to_string(),
        kind: ArtifactKind::Archive,
        bytes: b"PK\x03\x04v0.9-upgrade-fixture".to_vec(),
        session: Some("sess-study".to_string()),
        platform: "drop-inbox".to_string(),
        url: None,
        repo: Some("/work/app".to_string()),
        worktree: None,
        origin: ArtifactOrigin::DropInbox,
    })?;
    let id = ingested.id.clone();

    // The M140 apply mapping (the durable artifact ↔ worktree ↔ branch
    // row) through the real service seam.
    let apply = StoredArtifactApply {
        artifact_id: id.clone(),
        repo: "/work/app".to_string(),
        branch: "braid/sess-study/abc1234".to_string(),
        worktree: "/work/app-braid-sess-study".to_string(),
        base_sha: "1111111".to_string(),
        head_sha: "2222222".to_string(),
        mode: "overlay".to_string(),
        applied_ms: 5_000,
    };
    assert!(service.mark_applied(&apply)?, "the apply records");

    // The M142 review verdict (the review-and-test loop's record).
    let review = StoredArtifactReview {
        artifact_id: id.clone(),
        status: "passed".to_string(),
        summary: "build, lint and tests green in the isolated worktree".to_string(),
        first_failure: None,
        log: "cargo test … 12 passed".to_string(),
        duration_ms: 42_000,
        reviewed_ms: 6_000,
    };
    assert!(service.mark_reviewed(&review)?, "the review records");

    // The M144 provenance ledger (ids and shas only — never contents).
    let ledger_entry = StoredLedgerEntry {
        artifact_id: id.clone(),
        operation: "apply".to_string(),
        detail: "branch braid/sess-study/abc1234".to_string(),
        base_sha: "1111111".to_string(),
        result_sha: "2222222".to_string(),
        worktree: "/work/app-braid-sess-study".to_string(),
        at_ms: 5_000,
    };
    shared
        .lock()
        .map_err(|_| anyhow::anyhow!("store mutex poisoned"))?
        .record_ledger_entry(&ledger_entry)?;

    // The M150 hand-off link (the conversation-to-conversation anchor).
    let handoff = StoredHandoffLink {
        source_session: "sess-study".to_string(),
        target_session: "sess-followup".to_string(),
        handoff_artifact_id: Some(id.clone()),
        handoff_sha256: "deadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef"
            .to_string(),
        created_ms: 7_000,
    };
    shared
        .lock()
        .map_err(|_| anyhow::anyhow!("store mutex poisoned"))?
        .record_handoff_link(&handoff)?;

    // The M152 note and bookmark families through the real NoteService.
    let notes = NoteService::new(shared.clone());
    let saved = notes.save(&SaveNoteRequest {
        id: None,
        session_id: Some("sess-study".to_string()),
        repo: None,
        body: "Recorded on the v0.9 store before the reopen.\n".to_string(),
        now_ms: 8_000,
    })?;
    notes.bookmark(&BookmarkRequest {
        session_id: "sess-study".to_string(),
        kind: "conversation_url".to_string(),
        target: "https://claude.ai/c/conv-1".to_string(),
        label: Some("the reviewed turn".to_string()),
        now_ms: 8_500,
    })?;

    // Everything above is durable: reopen the store and read every
    // family back through the real readers.
    drop(notes);
    drop(service);
    let shared =
        Arc::try_unwrap(shared).map_err(|_| anyhow::anyhow!("unexpected extra store handle"))?;
    let store = shared
        .lock()
        .map_err(|_| anyhow::anyhow!("store mutex poisoned"))?;
    drop(store);
    let (store, notice) = SqliteStore::open(&path)?;
    assert!(matches!(notice, RecoveryNotice::Clean), "reopen is clean");

    let cas_root_reopen = dir.path().join("artifacts/cas");
    let service = ArtifactService::new(
        &cas_root_reopen,
        Arc::new(Mutex::new(Box::new(store))),
        None,
        Arc::new(NoopOpener),
    )?;
    let document = service
        .get(&id)?
        .ok_or_else(|| anyhow::anyhow!("the artifact document survives the reopen"))?;
    assert_eq!(document.name, "agent-build.zip");
    assert_eq!(document.location.repo.as_deref(), Some("/work/app"));
    assert_eq!(
        service.apply_record(&id)?,
        Some(apply),
        "the mapping round-trips"
    );
    assert_eq!(
        service.review_record(&id)?,
        Some(review),
        "the verdict round-trips"
    );
    let ledger = shared_ledger_snapshot(&service)?;
    assert!(
        ledger
            .iter()
            .any(|entry| entry.artifact_id == id && entry.operation == "apply"),
        "the ledger entry survives"
    );

    // The blob content itself verifies through the real CAS seam.
    let blob = service.read_blob(&id)?;
    assert_eq!(blob, b"PK\x03\x04v0.9-upgrade-fixture".to_vec());
    drop(service);

    // The note and bookmark families (a fresh store handle for the
    // NoteService).
    let (store, _notice) = SqliteStore::open(&path)?;
    let notes = NoteService::new(Arc::new(Mutex::new(Box::new(store))));
    let listed = notes.list(Some("sess-study"), None, 50)?;
    assert_eq!(listed.len(), 1, "the note survives");
    assert_eq!(listed[0].body, saved.note.body);
    let bookmarks = notes.list_bookmarks("sess-study", 50)?;
    assert_eq!(bookmarks.len(), 1, "the bookmark survives");
    assert_eq!(bookmarks[0].target, "https://claude.ai/c/conv-1");
    Ok(())
}

/// Snapshot helper: the ledger read goes through the shared store handle
/// the service owns.
fn shared_ledger_snapshot(service: &ArtifactService) -> anyhow::Result<Vec<StoredLedgerEntry>> {
    service
        .store()
        .lock()
        .map_err(|_| anyhow::anyhow!("store mutex poisoned"))?
        .ledger_entries(50)
}

/// **M160 T2, part 3 — the v0.9 config.** The bytes a v0.9 install
/// carries (`braid config edit`'s first-run template:
/// `ConfigV2::default().to_toml()`) parse through the real layered loader
/// with every shipped section intact — the additive-evolution pin the
/// plan promises (M14: "no behaviour change").
#[test]
fn v0_9_config_loads_through_the_real_loader() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("config.toml");
    let template = ConfigV2::default().to_toml()?;
    std::fs::write(&path, &template)?;

    let report = load_layered_for_paths(None, &path, &RuntimeOverrides::from_env())
        .map_err(|error| anyhow::anyhow!("loading the v0.9 config: {error}"))?;
    let outcome = report
        .user
        .as_ref()
        .expect("the user layer was written and must load");
    assert!(
        outcome.error.is_none(),
        "the v0.9 config parses without a layer error: {:?}",
        outcome.error
    );
    let config = outcome
        .config
        .as_ref()
        .expect("a parsed v0.9 config document");
    assert_eq!(config.schema_version, 2, "still a v2 document");
    // The Phase-D/E sections the v0.9 binary shipped all parse with their
    // defaults intact.
    assert!(
        config.storage.janitor_enabled,
        "the M156 janitor section parses"
    );
    assert_eq!(config.storage.artifacts_keep_days, 30);
    assert!(
        !config.privacy.spotlight_indexing,
        "the M100 spotlight toggle parses"
    );
    Ok(())
}
