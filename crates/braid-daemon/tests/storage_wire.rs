//! M156 — Retention, cleanup and storage dashboard
//! (`docs/milestones/M156.md`).
//!
//! Acceptance criteria pinned here, quoting the plan:
//! > **A1.** Janitor never deletes artifacts referenced by active
//! > sessions or unapplied items without consent.
//! > **A2.** Policy changes take effect without restart.
//!
//! and the task lines the tests exercise:
//! > **T1.** Storage view per category … safe cleanup with preview and
//! > undo window.
//! > **T2.** Background janitor honoring policies; export/import of the
//! > artifact store.
//! > **T3.** Low-disk warnings tied to doctor.
//!
//! The store-backed verbs run here over the REAL service seam (a real
//! SQLite store + CAS in a temp root, the M24 discipline); the transport
//! gates run over a real `AF_UNIX` protocol v2 server (the extension
//! denial and the INV-10 field budget both fire before any store is
//! built, so the socket legs never touch a filesystem outside the rig).

use braid_daemon::storage_janitor::{self, JanitorPolicy};
use braid_daemon::storage_wire::{
    ScanPaths, handle_storage_cleanup_apply_with_paths, handle_storage_cleanup_preview_with_paths,
    handle_storage_undo, handle_storage_usage_with_paths,
};
use braid_model::artifact::{ArtifactKind, ArtifactOrigin};
use braid_model::storage_policy::StoragePolicy;
use braid_proto::v2::{StorageCleanupApplyParams, StorageUndoParams, StorageUsageParams};
use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::{BraidStore, SqliteStore, WriteOp};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The janitor's policy cell is process-global (the A2 seam): the tests
/// that publish policies serialize on this lock so parallel tests never
/// race the shared cell.
static POLICY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The plan lines this milestone pins (M156).
const M156_GOAL: &str =
    "Keep disk use predictable and visible with policies and one-click cleanup.";
const M156_A1: &str = "Janitor never deletes artifacts referenced by active sessions or unapplied items without consent.";
const M156_A2: &str = "Policy changes take effect without restart.";

struct Rig {
    _dir: tempfile::TempDir,
    service: Arc<ArtifactService>,
    paths: ScanPaths,
    shared: Arc<Mutex<Box<dyn BraidStore>>>,
}

fn rig(tag: &str) -> anyhow::Result<Rig> {
    let dir = tempfile::Builder::new()
        .prefix(&format!("braid-m156-{tag}-"))
        .tempdir()?;
    let (db, _notice) = SqliteStore::open(&dir.path().join("braid.db"))?;
    let shared: Arc<Mutex<Box<dyn BraidStore>>> = Arc::new(Mutex::new(Box::new(db)));
    let cas_root = dir.path().join("artifacts").join("cas");
    let service = Arc::new(ArtifactService::new(
        &cas_root,
        Arc::clone(&shared),
        None,
        Arc::new(NoopOpener),
    )?);
    let paths = ScanPaths {
        log_dir: dir.path().join("logs"),
        chart_cache_dir: dir.path().join("charts"),
        db_path: dir.path().join("braid.db"),
    };
    Ok(Rig {
        _dir: dir,
        service,
        paths,
        shared,
    })
}

fn ingest_request(name: &str, seed: u8, session: Option<&str>) -> IngestRequest {
    IngestRequest {
        name: name.to_string(),
        kind: ArtifactKind::Archive,
        bytes: {
            let mut bytes = vec![b'P', b'K', 0x03, 0x04];
            bytes.extend(std::iter::repeat_n(seed, 64));
            bytes
        },
        session: session.map(str::to_string),
        platform: "zai".to_string(),
        url: None,
        repo: None,
        worktree: None,
        origin: ArtifactOrigin::Adapter,
    }
}

/// Backdates one artifact's creation stamp (both the row column and the
/// serialized document — the M131 invariant that they agree) so the
/// planner's age horizon sees it as old. The honest stand-in for waiting:
/// the M24 determinism rule forbids sleeps.
fn backdate(r: &Rig, id: &str, days_ago: u64) -> anyhow::Result<()> {
    use braid_model::artifact::Artifact;
    let shared = r.service.store();
    let store = shared.lock().map_err(|_| anyhow::anyhow!("poisoned"))?;
    let mut row = store
        .artifact(id)?
        .ok_or_else(|| anyhow::anyhow!("artifact {id} missing"))?;
    let mut document: Artifact = serde_json::from_str(&row.document)?;
    let created = braid_store::artifacts::now_ms().saturating_sub(days_ago * 24 * 3600 * 1000);
    document.created_at_ms = created;
    row.document = serde_json::to_string(&document)?;
    row.created_ms = created;
    store.record_artifact(&row)?;
    Ok(())
}

fn small_policy(keep_days: u32) -> StoragePolicy {
    StoragePolicy {
        artifacts_keep_days: keep_days,
        artifacts_max_total_bytes: 0,
        artifacts_applied_only: true,
        logs_max_total_bytes: 0,
        cache_cap_bytes: 0,
    }
}

/// The pinned plan lines still say what the tests pin (the roadmap's
/// ratchet — a wording change must update the pins consciously).
#[test]
fn the_pinned_plan_lines_hold() -> anyhow::Result<()> {
    let raw = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/milestones/M156.md"
    ))?;
    for line in [M156_GOAL, M156_A1, M156_A2] {
        assert!(raw.contains(line), "the plan line drifted: {line}");
    }
    Ok(())
}

/// T1 over the real seam: the usage read answers the per-category lines
/// (artifacts from the CAS, logs/caches from the walks, the DB file) and
/// the policy echo rides the same answer.
#[tokio::test]
async fn usage_answers_the_per_category_view() -> anyhow::Result<()> {
    let mut r = rig("usage")?;
    r.service
        .ingest(&ingest_request("build.zip", 1, Some("sess-1")))?;
    std::fs::create_dir_all(&r.paths.log_dir)?;
    std::fs::write(r.paths.log_dir.join("daemon.log"), vec![b'x'; 2_048])?;

    let result = handle_storage_usage_with_paths(
        &r.service,
        &StorageUsageParams { limit: Some(16) },
        &r.paths,
    )
    .await?;
    let categories: Vec<(String, u64)> = result
        .snapshot
        .categories
        .iter()
        .map(|c| (c.category.as_str().to_string(), c.bytes))
        .collect();
    let artifacts = categories
        .iter()
        .find(|(name, _)| name == "artifacts")
        .map(|(_, bytes)| *bytes)
        .ok_or_else(|| anyhow::anyhow!("the artifacts category is in the view"))?;
    assert!(artifacts >= 68, "the CAS bytes are the real scan");
    let logs = categories
        .iter()
        .find(|(name, _)| name == "logs")
        .map(|(_, bytes)| *bytes)
        .ok_or_else(|| anyhow::anyhow!("the logs category is in the view"))?;
    assert!(logs >= 2_048, "the log walk is real");
    assert!(
        categories
            .iter()
            .any(|(name, _)| name == "database" && *name == "database"),
        "the DB category is in the view"
    );
    // The artifact fact rides the bounded page with its state and the
    // honest liveness probe (the session row does not exist yet → not
    // referenced by an *active* session).
    let fact = &result.snapshot.artifacts[0];
    assert_eq!(fact.state, "inspected");
    assert!(
        !fact.referenced_by_active_session,
        "an unknown session is not an active one (INV-15)"
    );
    // Record the session row → the probe flips (the M72 store seam).
    r.shared
        .lock()
        .map_err(|_| anyhow::anyhow!("poisoned"))?
        .write_batch(&[WriteOp::UpsertSession {
            record: braid_store::StoredSessionRecord {
                id: "sess-1".to_string(),
                document: "{}".to_string(),
                last_activity_ms: braid_store::artifacts::now_ms(),
                archived: false,
            },
        }])?;
    let again = handle_storage_usage_with_paths(
        &r.service,
        &StorageUsageParams { limit: Some(16) },
        &r.paths,
    )
    .await?;
    assert!(
        again.snapshot.artifacts[0].referenced_by_active_session,
        "a live, unarchived session row references its artifact"
    );
    Ok(())
}

/// A1 end-to-end: the preview marks the active-session artifact as
/// consent-gated, the apply refuses it without the flag, and the executor
/// leaves every byte in place; with the flag it stages, and the undo
/// window restores.
#[tokio::test]
async fn a1_consent_gate_end_to_end() -> anyhow::Result<()> {
    let _serial = POLICY_LOCK.lock().expect("the policy lock never poisons");
    let mut r = rig("a1")?;
    let active = r
        .service
        .ingest(&ingest_request("active.zip", 2, Some("sess-live")))?;
    r.shared
        .lock()
        .map_err(|_| anyhow::anyhow!("poisoned"))?
        .write_batch(&[WriteOp::UpsertSession {
            record: braid_store::StoredSessionRecord {
                id: "sess-live".to_string(),
                document: "{}".to_string(),
                last_activity_ms: braid_store::artifacts::now_ms(),
                archived: false,
            },
        }])?;
    // The active artifact is unapplied (the M134 ingest state) — the plan
    // only carries it under `applied_only = false`, and A1 still gates it
    // behind consent. Backdate it so the 1-day horizon sees it as old.
    backdate(&r, &active.id, 3)?;
    let mut planner = small_policy(1);
    planner.artifacts_applied_only = false;
    // Publish the horizon; the policy is the only lever (the artifact
    // never moves state).
    storage_janitor::publish_policy(JanitorPolicy {
        enabled: true,
        interval: Duration::from_secs(3600),
        planner,
        undo_window_ms: 1_000_000,
    });

    let preview = handle_storage_cleanup_preview_with_paths(&r.service, &r.paths).await?;
    let item = preview
        .plan
        .items
        .iter()
        .find(|item| item.target == active.id)
        .ok_or_else(|| anyhow::anyhow!("the old active artifact plans"))?;
    assert!(item.consent_required, "A1: the preview gates it");
    assert_eq!(preview.plan.reclaimable_bytes, 0);

    // Without consent the wire refuses (fail-closed) and nothing moves.
    let error = handle_storage_cleanup_apply_with_paths(
        &r.service,
        &StorageCleanupApplyParams { consent: false },
        &r.paths,
    )
    .await
    .expect_err("the unconsented apply refuses");
    assert!(error.to_string().contains("consent"));
    assert!(r.service.cas().has(&active.sha256), "the blob stayed");

    // With consent it stages; the undo window restores.
    let applied = handle_storage_cleanup_apply_with_paths(
        &r.service,
        &StorageCleanupApplyParams { consent: true },
        &r.paths,
    )
    .await?;
    assert_eq!(applied.staged_blobs, 1);
    assert!(!r.service.cas().has(&active.sha256));
    let undo = handle_storage_undo(
        &r.service,
        &StorageUndoParams {
            token: applied.token.clone(),
        },
    )
    .await?;
    assert_eq!(undo.restored_blobs, 1);
    assert_eq!(undo.restored_artifacts, 1);
    assert!(r.service.cas().has(&active.sha256), "the blob is back");
    Ok(())
}

/// T2: the janitor's auto pass honors the policy without any consent —
/// a settled artifact past the horizon stages (reversibly) while the
/// active-session and unapplied artifacts stay untouched (A1), and a
/// policy change applies to the next pass without a restart (A2).
#[tokio::test]
async fn janitor_pass_honors_policy_and_a1() -> anyhow::Result<()> {
    let _serial = POLICY_LOCK.lock().expect("the policy lock never poisons");
    let mut r = rig("janitor")?;
    let settled = r.service.ingest(&ingest_request("settled.zip", 3, None))?;
    r.service.mark_applied(&braid_store::StoredArtifactApply {
        artifact_id: settled.id.clone(),
        repo: "repo".to_string(),
        branch: "braid/art-1".to_string(),
        worktree: "/tmp/wt".to_string(),
        base_sha: "abc".to_string(),
        head_sha: "def".to_string(),
        mode: "overlay".to_string(),
        applied_ms: 900,
    })?;
    let active = r
        .service
        .ingest(&ingest_request("active.zip", 4, Some("sess-live")))?;
    let unapplied = r.service.ingest(&ingest_request("fresh.zip", 5, None))?;
    r.shared
        .lock()
        .map_err(|_| anyhow::anyhow!("poisoned"))?
        .write_batch(&[WriteOp::UpsertSession {
            record: braid_store::StoredSessionRecord {
                id: "sess-live".to_string(),
                document: "{}".to_string(),
                last_activity_ms: braid_store::artifacts::now_ms(),
                archived: false,
            },
        }])?;

    // The settled artifact is past the 1-day horizon (backdated); the
    // active and unapplied ones are fresh.
    backdate(&r, &settled.id, 3)?;
    // A2: publishing the tightened policy lands without a restart.
    storage_janitor::publish_policy(JanitorPolicy {
        enabled: true,
        interval: Duration::from_secs(3600),
        planner: small_policy(1),
        undo_window_ms: 10_000,
    });
    assert_eq!(storage_janitor::current_policy().planner, small_policy(1));

    let report = storage_janitor::run_pass(&r.service, &r.paths).await?;
    assert_eq!(report.discarded_artifacts, 1, "only the settled artifact");
    assert_eq!(report.cleaned_blobs, 1);
    assert!(
        !r.service.cas().has(&settled.sha256),
        "the settled blob staged"
    );
    assert!(r.service.cas().has(&active.sha256), "A1: the active stays");
    assert!(
        r.service.cas().has(&unapplied.sha256),
        "A1: the unapplied stays"
    );
    // The staged pass sits in a receipt the undo window owns.
    let receipts = braid_store::cleanup::pending_receipts(&r.service)?;
    assert_eq!(receipts.len(), 1);
    // The purge only fires past the window (the executor's clock is the
    // real epoch; the naive 10s-later stamp is the purge's now).
    let purged =
        braid_store::cleanup::purge_expired(&r.service, braid_store::artifacts::now_ms() + 20_000)?;
    assert_eq!(purged.purged_blobs, 1);
    Ok(())
}

/// T3: the doctor's low-disk check warns on the store's share and the
/// remedy mapping names it (the check registry is the one catalogue).
#[test]
fn doctor_low_disk_ties_to_the_storage_view() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut config = braid_model::BraidConfig::default();
    config.daemon.socket_path = dir.path().join("braid.sock").display().to_string();
    let context = braid_daemon::doctor::DoctorContext {
        config,
        handles: braid_platform::FakePlatform::new().handles(),
        log_dir: dir.path().to_path_buf(),
        home_dir: dir.path().to_path_buf(),
        search_path: String::new(),
        now_ms: 1,
        config_path: None,
        secrets_to_scrub: Vec::new(),
        drop_config_path: None,
        secret_store: None,
    };
    let results =
        braid_daemon::doctor::run_doctor(&context, &braid_daemon::doctor::DoctorOptions::default())
            .expect("the checks are total");
    let check = results
        .iter()
        .find(|check| check.id == "storage.low_disk")
        .ok_or_else(|| anyhow::anyhow!("the storage.low_disk check is in the catalogue"))?;
    assert!(
        braid_daemon::doctor::remedy_for("storage.low_disk").is_some(),
        "the check maps to its remedy"
    );
    assert!(
        check.status != braid_daemon::doctor::CheckStatus::Fail,
        "a healthy sandbox answers Pass/Skipped, never Fail"
    );
    Ok(())
}

/// The INV-10 field budget and the M9 scope matrix over the REAL
/// transport: the extension role is denied before any service builds, and
/// an oversized token is the coded params error.
#[tokio::test]
async fn transport_gates_fire_on_the_real_socket() -> anyhow::Result<()> {
    let fake = Arc::new(braid_platform::FakePlatform::new());
    let (tx, _) = tokio::sync::broadcast::channel(16);
    let dir = tempfile::tempdir()?;
    let daemon =
        braid_daemon::Daemon::start(braid_model::BraidConfig::default(), tx, fake.handles())
            .await?;
    let sock = dir.path().join("braid.sock");
    let listener = tokio::net::UnixListener::bind(&sock)?;
    let served = daemon.registry.clone();
    tokio::spawn(async move {
        let _ = braid_daemon::server::serve(listener, served).await;
    });
    let stream = tokio::net::UnixStream::connect(&sock).await?;
    let mut reader = tokio::io::BufReader::new(stream);
    async fn round_trip(
        reader: &mut tokio::io::BufReader<tokio::net::UnixStream>,
        id: &str,
        method: &str,
        params: serde_json::Value,
    ) -> anyhow::Result<serde_json::Value> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        let line = serde_json::json!({
            "v": 2,
            "id": id,
            "kind": "request",
            "method": method,
            "params": params,
        });
        let stream = reader.get_mut();
        stream.write_all(format!("{line}\n").as_bytes()).await?;
        stream.flush().await?;
        let mut buf = Vec::new();
        // One reply per id; the handshake-less session answers the scope
        // gate before anything else runs.
        let n = reader.read_until(b'\n', &mut buf).await?;
        anyhow::ensure!(n > 0, "the connection closed");
        Ok(serde_json::from_slice(&buf)?)
    }
    // The extension session opens first (the handshake gate); then the
    // M9 matrix denies the storage reads — the E2003 answers before any
    // service could exist.
    let reply = round_trip(
        &mut reader,
        "h",
        "session.open",
        serde_json::json!({ "role": "extension", "accept": ["v2"] }),
    )
    .await?;
    assert_eq!(reply["kind"], "response", "the extension opens: {reply}");
    let reply = round_trip(&mut reader, "e1", "storage.usage", serde_json::json!({})).await?;
    assert_eq!(reply["kind"], "error", "the extension is denied: {reply}");
    assert_eq!(reply["error"]["code"], 2003, "the role gate answers E2003");
    drop(reader);

    // The app role holds Read+Act: an oversized undo token is the coded
    // E3004 (INV-10) — the field budget answers before any provider
    // builds.
    let stream = tokio::net::UnixStream::connect(&sock).await?;
    let mut reader = tokio::io::BufReader::new(stream);
    let reply = round_trip(
        &mut reader,
        "h2",
        "session.open",
        serde_json::json!({ "role": "app", "accept": ["v2"] }),
    )
    .await?;
    assert_eq!(reply["kind"], "response", "the app opens: {reply}");
    let reply = round_trip(
        &mut reader,
        "e2",
        "storage.undo",
        serde_json::json!({ "token": "x".repeat(65) }),
    )
    .await?;
    assert_eq!(reply["kind"], "error", "{reply}");
    assert_eq!(
        reply["error"]["code"], 3004,
        "the field budget answers E3004"
    );
    Ok(())
}

/// The unknown-token undo answers the honest coded error (never a guess,
/// INV-15) — handler level, so the run dir stays out of the test.
#[tokio::test]
async fn undo_of_an_unknown_token_answers_the_honest_error() -> anyhow::Result<()> {
    let r = rig("undo")?;
    let error = handle_storage_undo(
        &r.service,
        &StorageUndoParams {
            token: "cu-1-1".to_string(),
        },
    )
    .await
    .expect_err("the token is unknown");
    assert!(error.to_string().contains("unknown"));
    Ok(())
}
