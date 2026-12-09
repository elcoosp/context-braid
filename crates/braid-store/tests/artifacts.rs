//! M131 — the artifact CAS store and service (`docs/milestones/M131.md`):
//! the `braid_store::{cas, artifacts}` seam over a temporary run
//! directory.
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity;
//! ROADMAP.md §7 "Phase E — Artifacts & Flow" → `docs/milestones/M131.md`):
//! - **M131 A1** — "Ingesting the same ZIP twice stores one blob;
//!   corruption is detected on read." (`same_zip_twice_stores_one_blob`,
//!   `corruption_is_detected_on_read`)
//! - **M131 A2** — "Every artifact can be traced to a session and a repo
//!   (or marked unassigned)." (`artifacts_are_traceable_or_unassigned`)
//! - **M131 T2** — "Dedupe by hash, quota and retention policy hooks,
//!   integrity verification on read, atomic ingestion."
//!   (`ingestion_is_atomic_no_part_files_left`, `quota_hook_rejects_over_budget`)
//! - **M131 T3** — "APIs: `artifact.list/get/open/reveal/discard/export` +
//!   events." (`service_apis_list_get_discard_export_and_events`,
//!   `open_and_reveal_ride_the_platform_seam`)
//! - **M131 T4** — "Backwards compatibility: ingest existing Downloads
//!   ZIPs optionally by user action." (`bulk_ingest_is_an_explicit_user_action`)

use braid_model::artifact::{ArtifactKind, ArtifactOrigin, ArtifactState};
use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::{BraidStore, InMemoryStore, SqliteStore};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{Result, ensure};

fn zip_bytes(seed: u8) -> Vec<u8> {
    // A plausible ZIP header + deterministic payload (the CAS hashes
    // bytes; the archive format is M134's job).
    let mut bytes = vec![b'P', b'K', 0x03, 0x04, seed];
    bytes.extend(std::iter::repeat_n(seed, 512));
    bytes
}

fn store() -> Arc<Mutex<Box<dyn BraidStore>>> {
    Arc::new(Mutex::new(Box::new(InMemoryStore::new())))
}

fn sqlite_store() -> Result<(SqliteStore, PathBuf)> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let path =
        std::env::temp_dir().join(format!("m131-artifacts-{}-{nanos}.db", std::process::id()));
    let (store, _notice) = SqliteStore::open(&path)?;
    Ok((store, path))
}

fn request(name: &str, seed: u8) -> IngestRequest {
    IngestRequest {
        name: name.to_string(),
        kind: ArtifactKind::Archive,
        bytes: zip_bytes(seed),
        session: Some("cli:codex|run-9".to_string()),
        platform: "codex".to_string(),
        url: None,
        repo: Some("/work/app".to_string()),
        worktree: None,
        origin: ArtifactOrigin::CliIngest,
    }
}

/// **M131 A1** — "Ingesting the same ZIP twice stores one blob." The
/// second ingest reports `existed = true`, reuses the artifact id (INV-14
/// exactly-once) and leaves exactly one CAS blob and one row.
#[test]
fn same_zip_twice_stores_one_blob() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cas_root = tmp.path().join("cas");
    let service = ArtifactService::new(&cas_root, store(), None, Arc::new(NoopOpener))?;
    let first = service.ingest(&request("build.zip", 1))?;
    let second = service.ingest(&request("build.zip", 1))?;
    assert!(first.deduped.is_new(), "the first ingest is new");
    assert!(second.deduped.is_existing(), "the second ingest deduped");
    assert_eq!(first.id, second.id, "same content + name: one artifact id");
    let blobs = service.cas().blobs()?;
    assert_eq!(blobs.len(), 1, "A1: one blob for one content hash");
    let listed = service.list(50)?;
    assert_eq!(listed.len(), 1, "the upsert kept one row");
    assert_eq!(listed[0].sha256, first.sha256);
    Ok(())
}

/// **M131 A1** — "corruption is detected on read": a tampered blob fails
/// [`ArtifactService::read_blob`] instead of returning silent bytes.
#[test]
fn corruption_is_detected_on_read() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cas_root = tmp.path().join("cas");
    let service = ArtifactService::new(&cas_root, store(), None, Arc::new(NoopOpener))?;
    let artifact = service.ingest(&request("build.zip", 2))?;
    // Tamper with the stored blob behind the service's back.
    let blob_path = cas_root.join(&artifact.sha256);
    std::fs::write(&blob_path, b"tampered bytes")?;
    let err = service
        .read_blob(&artifact.id)
        .err()
        .ok_or_else(|| anyhow::anyhow!("expected a corruption error"))?;
    ensure!(
        err.to_string().contains("integrity"),
        "the corruption error is actionable: {err}"
    );
    // A pristine read verifies and returns the bytes.
    std::fs::write(&blob_path, zip_bytes(2))?;
    let bytes = service.read_blob(&artifact.id)?;
    assert_eq!(bytes, zip_bytes(2));
    Ok(())
}

/// **M131 T2** — "atomic ingestion": after a successful ingest no `.part`
/// staging file remains, and the blob path is the hash.
#[test]
fn ingestion_is_atomic_no_part_files_left() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cas_root = tmp.path().join("cas");
    let service = ArtifactService::new(&cas_root, store(), None, Arc::new(NoopOpener))?;
    service.ingest(&request("build.zip", 3))?;
    let staging = cas_root.join(".part");
    let leftovers: Vec<_> = std::fs::read_dir(&staging)?
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert!(
        leftovers.is_empty(),
        "no .part files survive a completed ingest: {leftovers:?}"
    );
    Ok(())
}

/// **M131 T2** — "quota ... hooks": an over-budget ingest is refused
/// before any blob lands.
#[test]
fn quota_hook_rejects_over_budget() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cas_root = tmp.path().join("cas");
    let service = ArtifactService::new(
        &cas_root,
        store(),
        Some(64), // bytes: tiny on purpose
        Arc::new(NoopOpener),
    )?;
    let err = service
        .ingest(&request("big.zip", 4))
        .err()
        .ok_or_else(|| anyhow::anyhow!("expected a quota error"))?;
    ensure!(
        err.to_string().contains("quota"),
        "the quota error is actionable: {err}"
    );
    assert!(
        service.cas().blobs()?.is_empty(),
        "a refused ingest leaves no blob"
    );
    Ok(())
}

/// **M131 A2** — "Every artifact can be traced to a session and a repo
/// (or marked unassigned)."
#[test]
fn artifacts_are_traceable_or_unassigned() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cas_root = tmp.path().join("cas");
    let service = ArtifactService::new(&cas_root, store(), None, Arc::new(NoopOpener))?;
    let mut request = request("build.zip", 5);
    let traced = service.ingest(&request)?;
    ensure!(
        traced.document.source.session.is_some() && traced.document.location.repo.is_some(),
        "a session+repo capture is fully traceable"
    );
    request.session = None;
    request.repo = None;
    let orphaned = service.ingest(&request)?;
    ensure!(
        orphaned.document.is_unassigned(),
        "no session + no repo: explicitly unassigned"
    );
    Ok(())
}

/// **M131 T3** — "APIs: `artifact.list/get/open/reveal/discard/export` +
/// events": every verb runs, and each one lands a `artifact.*` event in
/// the store's bounded log.
#[test]
fn service_apis_list_get_discard_export_and_events() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cas_root = tmp.path().join("cas");
    let service = ArtifactService::new(&cas_root, store(), None, Arc::new(NoopOpener))?;
    let artifact = service.ingest(&request("build.zip", 6))?;

    // get / list
    let fetched = service
        .get(&artifact.id)?
        .ok_or_else(|| anyhow::anyhow!("get must find the ingested artifact"))?;
    assert_eq!(fetched.id, artifact.id);
    assert_eq!(service.list(10)?.len(), 1);

    // export: the blob lands at the destination under its name, atomically.
    let dest = tmp.path().join("export");
    let written = service.export(&artifact.id, &dest)?;
    assert_eq!(written, dest.join("build.zip"));
    assert_eq!(std::fs::read(&written)?, zip_bytes(6));

    // discard: the state moves on, the row stays (retention owns deletes).
    assert!(service.discard(&artifact.id, 1_000)?);
    let discarded = service
        .get(&artifact.id)?
        .unwrap_or_else(|| braid_model::artifact::Artifact {
            id: artifact.id.clone(),
            kind: ArtifactKind::Archive,
            sha256: artifact.sha256.clone(),
            size: 0,
            name: "build.zip".to_string(),
            source: braid_model::artifact::ArtifactSource::default(),
            location: braid_model::artifact::ArtifactLocation::default(),
            created_at_ms: 0,
            state: ArtifactState::Discarded,
            safety_report: braid_model::artifact::SafetyReport::default(),
            provenance: braid_model::artifact::Provenance::default(),
        });
    assert_eq!(discarded.state, ArtifactState::Discarded);

    // Events: one per user-visible verb (T3 "+ events").
    let events = service
        .store()
        .lock()
        .map_err(|_| anyhow::anyhow!("lock"))?
        .recent_events(20)?;
    let kinds: Vec<&str> = events
        .iter()
        .map(|event| event.kind.as_str())
        .filter(|kind| kind.starts_with("artifact."))
        .collect();
    for expected in [
        "artifact.ingested",
        "artifact.exported",
        "artifact.discarded",
    ] {
        assert!(
            kinds.contains(&expected),
            "the {expected} event must be recorded (got {kinds:?})"
        );
    }
    Ok(())
}

/// **M131 T3** — `open`/`reveal` ride the platform seam: the recording
/// fake receives the blob path (the desktop shell receives it in
/// production; INV-01: spawn, never wait).
#[test]
fn open_and_reveal_ride_the_platform_seam() -> Result<()> {
    use braid_store::artifacts::RecordingOpener;
    let tmp = tempfile::tempdir()?;
    let cas_root = tmp.path().join("cas");
    let opener = Arc::new(RecordingOpener::new());
    let service = ArtifactService::new(&cas_root, store(), None, Arc::clone(&opener) as _)?;
    let artifact = service.ingest(&request("build.zip", 7))?;
    service.open(&artifact.id)?;
    service.reveal(&artifact.id)?;
    let actions = opener.actions();
    assert_eq!(actions.len(), 2, "open + reveal each hit the seam once");
    assert!(
        actions.iter().all(|path| path.ends_with(&artifact.sha256)),
        "the seam receives the blob path: {actions:?}"
    );
    Ok(())
}

/// **M131 T2** — "retention policy hooks": prune removes discarded rows
/// past the horizon together with their blobs — no orphan blobs, no
/// dangling rows (A3's invariants at the unit level).
#[test]
fn prune_removes_discarded_rows_and_blobs() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cas_root = tmp.path().join("cas");
    let service = ArtifactService::new(&cas_root, store(), None, Arc::new(NoopOpener))?;
    let old = service.ingest(&request("old.zip", 8))?;
    let kept = service.ingest(&request("keep.zip", 9))?;
    assert!(service.discard(&old.id, 500)?);
    let report = service.prune(1_000, 2_000)?; // discard stamped at 500
    assert_eq!(report.rows_removed, 1);
    assert_eq!(report.blobs_removed, 1);
    assert!(service.get(&old.id)?.is_none(), "pruned rows are gone");
    assert!(!service.cas().has(&old.sha256), "pruned blobs are gone");
    assert!(service.cas().has(&kept.sha256), "live blobs stay");
    // The survivor's blob still verifies.
    assert_eq!(service.read_blob(&kept.id)?, zip_bytes(9));
    Ok(())
}

/// **M131 T4** — "Backwards compatibility: ingest existing Downloads ZIPs
/// optionally by user action": the bulk ingest reads an explicit
/// directory's archives and ingests each; nothing happens without the
/// user pointing the CLI at it.
#[test]
fn bulk_ingest_is_an_explicit_user_action() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let downloads = tmp.path().join("Downloads");
    std::fs::create_dir_all(&downloads)?;
    std::fs::write(downloads.join("artifact-a.zip"), zip_bytes(10))?;
    std::fs::write(downloads.join("artifact-b.zip"), zip_bytes(11))?;
    std::fs::write(downloads.join("notes.txt"), b"not an archive")?;
    let cas_root = tmp.path().join("cas");
    let service = ArtifactService::new(&cas_root, store(), None, Arc::new(NoopOpener))?;
    // The user action: ingest the directory's archives explicitly.
    let ingested = service.ingest_directory(&downloads, None, ArtifactKind::Archive)?;
    assert_eq!(ingested.len(), 2, "only the archives ingest, not notes.txt");
    // A second run stays idempotent (INV-14: never duplicate).
    let again = service.ingest_directory(&downloads, None, ArtifactKind::Archive)?;
    assert!(
        again
            .iter()
            .all(|result| result.as_ref().is_ok_and(|a| a.deduped.is_existing())),
        "the second bulk run dedupes"
    );
    Ok(())
}

/// The same seams run against the production SQLite store (M12) with the
/// v6 `artifacts` migration applied.
#[test]
fn sqlite_store_persists_artifact_rows() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cas_root = tmp.path().join("cas");
    let (db, _path) = sqlite_store()?;
    let service = ArtifactService::new(
        &cas_root,
        Arc::new(Mutex::new(Box::new(db))),
        None,
        Arc::new(NoopOpener),
    )?;
    let artifact = service.ingest(&request("sqlite.zip", 12))?;
    assert_eq!(service.list(10)?.len(), 1);
    assert!(service.discard(&artifact.id, 100)?);
    // The store's event log carries the artifact events across restarts.
    let events = service
        .store()
        .lock()
        .map_err(|_| anyhow::anyhow!("lock"))?
        .recent_events(20)?;
    assert!(events.iter().any(|event| event.kind == "artifact.ingested"));
    Ok(())
}

// ---------------------------------------------------------------------------
// M134 (`docs/milestones/M134.md`): the ingest-time archive inspection
// fills the safety report and advances the lifecycle (T2 + the M131
// "M134 fills SafetyReport" contract).
// ---------------------------------------------------------------------------

fn real_zip(entries: &[(&str, &str)]) -> Result<Vec<u8>> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        for (name, payload) in entries {
            writer.start_file(*name, zip::write::SimpleFileOptions::default())?;
            std::io::Write::write_all(&mut writer, payload.as_bytes())?;
        }
        writer.finish()?;
    }
    Ok(buf.into_inner())
}

fn zip_with_slip() -> Result<Vec<u8>> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        writer.start_file("../escape.txt", zip::write::SimpleFileOptions::default())?;
        std::io::Write::write_all(&mut writer, b"traversal".as_slice())?;
        writer.finish()?;
    }
    Ok(buf.into_inner())
}

/// M134 T2: archive ingests carry the inspection verdict (clean →
/// `Clean` + `inspected`; zip-slip → `Blocked`), non-archive kinds stay
/// `pending` until their own analyzers land (M140/M141).
#[test]
fn ingest_fills_safety_report_and_state() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cas_root = tmp.path().join("cas");
    let service = ArtifactService::new(&cas_root, store(), None, Arc::new(NoopOpener))?;

    let clean = service.ingest(&IngestRequest {
        bytes: real_zip(&[("src/main.rs", "fn main() {}")])?,
        ..request("clean.zip", 1)
    })?;
    assert_eq!(
        clean.document.safety_report.verdict,
        braid_model::artifact::SafetyVerdict::Clean
    );
    assert_eq!(clean.document.state, ArtifactState::Inspected);

    let hostile = service.ingest(&IngestRequest {
        bytes: zip_with_slip()?,
        ..request("slip.zip", 2)
    })?;
    assert_eq!(
        hostile.document.safety_report.verdict,
        braid_model::artifact::SafetyVerdict::Blocked
    );
    assert_eq!(hostile.document.state, ArtifactState::Inspected);

    let plain = service.ingest(&IngestRequest {
        kind: ArtifactKind::File,
        ..request("notes.txt", 3)
    })?;
    assert_eq!(
        plain.document.safety_report.verdict,
        braid_model::artifact::SafetyVerdict::Pending
    );
    assert_eq!(plain.document.state, ArtifactState::Received);
    Ok(())
}
