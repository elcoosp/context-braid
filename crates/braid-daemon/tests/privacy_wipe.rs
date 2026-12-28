//! M163 T3 (`docs/milestones/M163.md`) — the `storage.wipe` wire method:
//! the delete-all the Privacy pane drives. The receipt accounting, the
//! confirm gate (INV-12) and the scoped admission all ride the real
//! storage wire.
//!
//! Plan contract pinned here (quoted for plan-fidelity):
//! > **T3.** "Update `PRIVACY.md`, store privacy answers,
//! > `PrivacyInfo.xcprivacy`, in-app Privacy pane and 'What's stored'
//! > viewer with delete-all."
//! > **A2.** "Every data field in the inventory has a UI control or an
//! > explicit 'required' justification."

#![forbid(unsafe_code)]

use braid_daemon::storage_wire::{ScanPaths, handle_storage_wipe_with_paths};
use braid_proto::v2::{StorageUsageParams, StorageWipeParams};
use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::{BraidStore, SqliteStore};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

struct Rig {
    _dir: TempDir,
    service: Arc<ArtifactService>,
    paths: ScanPaths,
    shared: Arc<Mutex<Box<dyn BraidStore>>>,
}

fn rig(tag: &str) -> anyhow::Result<Rig> {
    let dir = tempfile::Builder::new()
        .prefix(&format!("braid-m163-wire-{tag}-"))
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
    let log_dir = dir.path().join("logs");
    std::fs::create_dir_all(&log_dir)?;
    std::fs::write(log_dir.join("daemon.log"), vec![b'x'; 1_024])?;
    std::fs::write(log_dir.join("daemon.log.1.gz"), vec![b'x'; 512])?;
    let chart_dir = dir.path().join("charts");
    std::fs::create_dir_all(&chart_dir)?;
    std::fs::write(chart_dir.join("spark.png"), b"PNG".repeat(8))?;
    let paths = ScanPaths {
        log_dir,
        chart_cache_dir: chart_dir,
        db_path: dir.path().join("braid.db"),
    };
    Ok(Rig {
        _dir: dir,
        service,
        paths,
        shared,
    })
}

fn ingest_request() -> IngestRequest {
    IngestRequest {
        name: "wipe-wire.zip".to_string(),
        kind: braid_model::artifact::ArtifactKind::Archive,
        bytes: vec![b'P', b'K', 0x03, 0x04, 0x09, 0x09],
        session: Some("wipe-wire-session".to_string()),
        platform: "zai".to_string(),
        url: None,
        repo: None,
        worktree: None,
        origin: braid_model::artifact::ArtifactOrigin::Adapter,
    }
}

/// The unconfirmed delete-all refuses with the state-conflict code and
/// nothing moves (INV-12: irreversible actions are confirmed first).
#[tokio::test]
async fn unconfirmed_wipe_refuses_and_moves_nothing() -> anyhow::Result<()> {
    let r = rig("gate")?;
    r.service.ingest(&ingest_request())?;
    let error =
        handle_storage_wipe_with_paths(&r.service, &StorageWipeParams { confirm: false }, &r.paths)
            .await
            .expect_err("the unconfirmed wipe refuses");
    anyhow::ensure!(
        error.to_string().contains("confirm"),
        "the refusal names the confirm gate: {error}"
    );
    // Nothing was destroyed by the refusal.
    anyhow::ensure!(r.service.cas().usage()? > 0, "the blob must stay");
    anyhow::ensure!(
        r.paths.log_dir.join("daemon.log").exists(),
        "the logs must stay"
    );
    Ok(())
}

/// The confirmed delete-all wipes every category and reports the receipt:
/// the CAS empties, the rows go, the log rolls and the chart cache are
/// removed — and the store still answers reads (the schema survived).
#[tokio::test]
async fn confirmed_wipe_empties_every_category_with_a_receipt() -> anyhow::Result<()> {
    let r = rig("wipe")?;
    r.service.ingest(&ingest_request())?;
    let receipt =
        handle_storage_wipe_with_paths(&r.service, &StorageWipeParams { confirm: true }, &r.paths)
            .await?;

    anyhow::ensure!(
        receipt.reclaimed_bytes >= 1_024 + 512 + 24,
        "the receipt must count the logs, the chart and the blob: {receipt:?}"
    );
    let category = |name: &str| {
        receipt
            .categories
            .iter()
            .find(|row| row.category == name)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("missing category {name}: {receipt:?}"))
    };
    anyhow::ensure!(
        category("artifact blobs (CAS)")?.items == 1,
        "one blob wiped"
    );
    anyhow::ensure!(category("log files")?.items == 2, "both log rolls wiped");
    anyhow::ensure!(category("chart cache")?.items == 1, "the chart wiped");
    anyhow::ensure!(category("artifact records")?.items == 1, "the row wiped");

    // Everything is really gone.
    anyhow::ensure!(r.service.cas().usage()? == 0, "the CAS must be empty");
    anyhow::ensure!(
        r.service.cas().blobs()?.is_empty(),
        "the CAS must list no blobs"
    );
    anyhow::ensure!(
        std::fs::read_dir(&r.paths.log_dir)?.next().is_none(),
        "the log dir must be empty"
    );
    anyhow::ensure!(
        std::fs::read_dir(&r.paths.chart_cache_dir)?
            .next()
            .is_none(),
        "the chart cache must be empty"
    );

    // The store still answers (the schema survived the wipe) and the
    // second wipe finds nothing.
    // The guard is scoped so it is released before the await below
    // (clippy `await_holding_lock`): the store answers through a short
    // synchronous block.
    let again = {
        let store = r.shared.lock().map_err(|_| anyhow::anyhow!("poisoned"))?;
        anyhow::ensure!(
            store.list_artifacts(10)?.is_empty(),
            "the artifact rows must be gone"
        );
        store.wipe_user_data()?
    };
    anyhow::ensure!(
        again.events == 0,
        "the second wipe finds nothing: {again:?}"
    );
    let second =
        handle_storage_wipe_with_paths(&r.service, &StorageWipeParams { confirm: true }, &r.paths)
            .await?;
    anyhow::ensure!(
        second.categories.iter().all(|row| row.items == 0),
        "the second wipe is a no-op receipt: {second:?}"
    );
    Ok(())
}

/// The usage read keeps answering after the wipe (the "What's stored"
/// viewer outlives the data it shows).
#[tokio::test]
async fn usage_read_answers_after_the_wipe() -> anyhow::Result<()> {
    let r = rig("after")?;
    r.service.ingest(&ingest_request())?;
    handle_storage_wipe_with_paths(&r.service, &StorageWipeParams { confirm: true }, &r.paths)
        .await?;
    let usage = braid_daemon::storage_wire::handle_storage_usage_with_paths(
        &r.service,
        &StorageUsageParams { limit: None },
        &r.paths,
    )
    .await?;
    let artifacts = usage
        .snapshot
        .categories
        .iter()
        .find(|category| category.category == StorageCategory::Artifacts)
        .ok_or_else(|| anyhow::anyhow!("the artifacts category must exist"))?;
    anyhow::ensure!(
        artifacts.items == 0,
        "the artifacts category must be empty after the wipe"
    );
    Ok(())
}

use braid_model::storage_policy::StorageCategory;
