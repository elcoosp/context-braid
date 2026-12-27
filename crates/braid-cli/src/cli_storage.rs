//! The `braid storage` verb (M156, `docs/milestones/M156.md` T1/T2): the
//! CLI operator surface for the retention/cleanup engine — the usage
//! report, the cleanup preview/apply/undo and the artifact-store
//! export/import (the operator's local paths, the same trust model as
//! `braid db export`).
//!
//! The destructive apply carries the same A1 gate as the wire: a plan
//! holding consent-gated items (active-session / unapplied artifacts)
//! refuses without `--consent`, and every reversible item stages into the
//! undo window's trash (`--undo <token>` restores).

use anyhow::{Context as _, Result};
use braid_model::storage_policy::StorageCategory;
use braid_store::artifacts::ArtifactService;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The parsed `braid storage` arguments (clap-free, the artifacts-verb
/// convention: the flat dispatcher owns the flags).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct StorageArgs {
    pub usage: bool,
    pub preview: bool,
    pub apply: bool,
    pub consent: bool,
    pub undo: Option<String>,
    pub export: Option<String>,
    pub import: Option<String>,
    /// M163 T3: the delete-all (`--wipe`), gated by `--confirm`.
    pub wipe: bool,
    pub confirm: bool,
}

/// Parses the verb's argv (`storage --usage` …).
///
/// # Errors
///
/// A message naming the unknown flag or the missing value.
pub fn parse_storage_args(args: &[String]) -> Result<StorageArgs> {
    let mut parsed = StorageArgs::default();
    let mut index = 0;
    while index < args.len() {
        let flag = args[index].as_str();
        match flag {
            "--usage" => parsed.usage = true,
            "--preview" => parsed.preview = true,
            "--apply" => parsed.apply = true,
            "--consent" => parsed.consent = true,
            "--undo" => {
                index += 1;
                let value = args.get(index).context("--undo needs a token")?;
                parsed.undo = Some(value.clone());
            }
            "--wipe" => parsed.wipe = true,
            "--confirm" => parsed.confirm = true,
            "--export" => {
                index += 1;
                let value = args.get(index).context("--export needs a destination")?;
                parsed.export = Some(value.clone());
            }
            "--import" => {
                index += 1;
                let value = args
                    .get(index)
                    .context("--import needs a transfer directory")?;
                parsed.import = Some(value.clone());
            }
            other => anyhow::bail!("unknown storage flag {other:?} — see `braid storage --help`"),
        }
        index += 1;
    }
    Ok(parsed)
}

/// The dispatcher entry (the localized errors ride the CLI's i18n seam).
///
/// # Errors
///
/// [`anyhow::Error`] for storage and filesystem failures.
pub fn run_storage_command(args: &[String]) -> Result<()> {
    let parsed = parse_storage_args(args)?;
    let action_count = usize::from(parsed.usage)
        + usize::from(parsed.preview)
        + usize::from(parsed.apply)
        + usize::from(parsed.undo.is_some())
        + usize::from(parsed.export.is_some())
        + usize::from(parsed.import.is_some())
        + usize::from(parsed.wipe);
    if action_count != 1 {
        anyhow::bail!(
            "braid storage takes exactly one action — \
             --usage | --preview | --apply [--consent] | --undo <token> | --export <dir> | \
             --import <dir> | --wipe [--confirm]"
        );
    }
    let (db, _notice) = braid_store::SqliteStore::open(&braid_store::default_db_path())?;
    let service = ArtifactService::new(
        &ArtifactService::default_root(),
        Arc::new(Mutex::new(Box::new(db))),
        None,
        Arc::new(braid_store::artifacts::DesktopOpener),
    )?;
    run_storage(&parsed, &service)
}

/// The testable runner over an injected service (the M24 seam).
///
/// # Errors
///
/// [`anyhow::Error`] for storage and filesystem failures.
pub fn run_storage(parsed: &StorageArgs, service: &ArtifactService) -> Result<()> {
    if parsed.usage {
        return run_usage(service);
    }
    if parsed.preview {
        return run_preview(service);
    }
    if parsed.apply {
        return run_apply(service, parsed.consent);
    }
    if let Some(token) = &parsed.undo {
        return run_undo(service, token);
    }
    if parsed.wipe {
        return run_wipe(service, parsed.confirm);
    }
    if let Some(dest) = &parsed.export {
        return run_export(service, &PathBuf::from(dest));
    }
    if let Some(src) = &parsed.import {
        return run_import(service, &PathBuf::from(src));
    }
    anyhow::bail!("unreachable: the dispatcher checked exactly one action")
}

/// `--usage`: the per-category storage view (sizes, ages, policies).
fn run_usage(service: &ArtifactService) -> Result<()> {
    let paths = braid_daemon_storage_paths()?;
    let snapshot = braid_daemon_scan(service, &paths)?;
    println!("storage usage (snapshot at {}):", snapshot.now_ms);
    for category in &snapshot.categories {
        println!(
            "  {:<10} {:>12} bytes  {:>5} items",
            category.category.as_str(),
            category.bytes,
            category.items
        );
    }
    println!(
        "  artifacts: {} tracked, {} orphaned blob(s)",
        snapshot.artifacts.len(),
        snapshot.orphan_blobs.len()
    );
    Ok(())
}

/// `--preview`: the plan the janitor/apply would run (A1's consent split
/// visible before anything moves).
fn run_preview(service: &ArtifactService) -> Result<()> {
    let paths = braid_daemon_storage_paths()?;
    let policy = braid_daemon::storage_janitor::current_policy().planner;
    let snapshot = braid_daemon_scan(service, &paths)?;
    let plan = braid_model::storage_policy::plan_cleanup(&policy, &snapshot);
    println!(
        "cleanup plan: {} item(s), {} bytes auto-reclaimable, {} bytes behind consent",
        plan.items.len(),
        plan.reclaimable_bytes,
        plan.consent_required_bytes
    );
    for item in &plan.items {
        println!(
            "  {:<10} {:<40} {:>10} bytes{}{}",
            item.category.as_str(),
            item.target,
            item.bytes,
            if item.consent_required {
                "  [consent]"
            } else {
                ""
            },
            if item.reversible {
                ""
            } else {
                "  [irreversible]"
            },
        );
    }
    Ok(())
}

/// `--apply [--consent]`: stages the reversible items and prunes the
/// irreversible caps (A1's gate re-checked).
fn run_apply(service: &ArtifactService, consent: bool) -> Result<()> {
    let paths = braid_daemon_storage_paths()?;
    let policy_cell = braid_daemon::storage_janitor::current_policy();
    let (policy, undo_window_ms) = (policy_cell.planner, policy_cell.undo_window_ms);
    let snapshot = braid_daemon_scan(service, &paths)?;
    let plan = braid_model::storage_policy::plan_cleanup(&policy, &snapshot);
    if !consent && plan.items.iter().any(|item| item.consent_required) {
        anyhow::bail!(
            "the plan contains consent-gated items (artifacts referenced by active sessions \
             or not yet applied) — pass --consent to include them"
        );
    }
    let reversible: Vec<braid_model::storage_policy::CleanupItem> = plan
        .items
        .iter()
        .filter(|item| item.category == StorageCategory::Artifacts)
        .cloned()
        .collect();
    let now_ms = braid_store::artifacts::now_ms();
    let applied =
        braid_store::cleanup::apply_cleanup(service, &reversible, consent, now_ms, undo_window_ms)?;
    let mut irreversible = 0_u64;
    if plan
        .items
        .iter()
        .any(|item| item.category == StorageCategory::Logs && !item.consent_required)
    {
        irreversible += braid_daemon::storage_janitor::prune_log_rolls(
            &paths.log_dir,
            policy.logs_max_total_bytes,
        )?;
    }
    if plan
        .items
        .iter()
        .any(|item| item.category == StorageCategory::Caches && !item.consent_required)
    {
        irreversible += braid_daemon::storage_janitor::evict_chart_cache(
            &paths.chart_cache_dir,
            policy.cache_cap_bytes,
        )?;
    }
    println!(
        "applied: token {} (undo until {}), {} blob(s) staged, {} artifact(s) discarded, \
         {} bytes CAS-reclaimable, {irreversible} bytes irreversible",
        applied.token,
        applied.deadline_ms,
        applied.staged_blobs,
        applied.discarded_artifacts,
        applied.reclaimed_bytes,
    );
    Ok(())
}

/// `--undo <token>`: restores a staged pass within its window.
fn run_undo(service: &ArtifactService, token: &str) -> Result<()> {
    let report =
        braid_store::cleanup::undo_staged(service, token, braid_store::artifacts::now_ms())?;
    println!(
        "undone {token}: {} blob(s) restored, {} artifact(s) moved back",
        report.restored_blobs, report.restored_artifacts,
    );
    Ok(())
}

/// `--wipe [--confirm]`: the M163 delete-all. The refusal without
/// `--confirm` mirrors the wire's `E4002` gate (INV-12: the action is
/// irreversible, so it is confirmed first); the receipt prints the
/// per-category counts the Privacy pane shows.
fn run_wipe(service: &ArtifactService, confirm: bool) -> Result<()> {
    if !confirm {
        anyhow::bail!(
            "storage wipe deletes every stored category and is irreversible — pass --confirm"
        );
    }
    let paths = braid_daemon_storage_paths()?;
    let receipt = braid_daemon::storage_wire::wipe_everything(service, &paths)?;
    println!(
        "wiped: {} category/categories, {} bytes reclaimed",
        receipt.categories.len(),
        receipt.reclaimed_bytes
    );
    for category in &receipt.categories {
        println!(
            "  {:<32} {:>8} item(s) {:>12} bytes",
            category.category, category.items, category.bytes
        );
    }
    Ok(())
}

/// `--export <dir>`: the hash-verified whole-store transfer.
fn run_export(service: &ArtifactService, dest: &Path) -> Result<()> {
    let report =
        braid_store::store_transfer::export_store(service, dest, braid_store::artifacts::now_ms())?;
    println!(
        "exported to {}: {} artifact(s), {} blob(s), {} bytes",
        report.path.display(),
        report.artifacts,
        report.blobs,
        report.bytes,
    );
    Ok(())
}

/// `--import <dir>`: the idempotent restore from a transfer directory.
fn run_import(service: &ArtifactService, src: &Path) -> Result<()> {
    let report = braid_store::store_transfer::import_store(
        &ArtifactService::default_root(),
        &service.store(),
        src,
        braid_store::artifacts::now_ms(),
    )?;
    println!(
        "imported from {}: {} blob(s) added, {} blob(s) deduped, {} artifact(s) recorded, {} skipped",
        src.display(),
        report.imported_blobs,
        report.skipped_blobs,
        report.imported_artifacts,
        report.skipped_artifacts,
    );
    Ok(())
}

/// The daemon-side scan paths (the production log dir + chart cache +
/// DB path — the CLI reports the same dirs the daemon manages).
fn braid_daemon_storage_paths() -> Result<braid_daemon::storage_wire::ScanPaths> {
    Ok(braid_daemon::storage_wire::ScanPaths::default_paths(
        braid_daemon::logging::default_log_dir(),
    ))
}

/// The scan (sync — the CLI is a short-lived process; INV-01's
/// `spawn_blocking` concern is the daemon's async runtime, not here).
fn braid_daemon_scan(
    service: &ArtifactService,
    paths: &braid_daemon::storage_wire::ScanPaths,
) -> Result<braid_model::storage_policy::UsageSnapshot> {
    braid_daemon::storage_wire::scan_snapshot(service, 1_000, paths)
}

#[cfg(test)]
mod tests {
    use super::{StorageArgs, parse_storage_args, run_storage};

    /// The parser accepts every verb flag and the value-taking ones
    /// consume the next argv element.
    #[test]
    fn parse_storage_args_covers_the_verbs() {
        let parsed = parse_storage_args(&["--usage".to_string()]).expect("usage parses");
        assert_eq!(
            parsed,
            StorageArgs {
                usage: true,
                ..Default::default()
            }
        );
        let parsed = parse_storage_args(&["--undo".to_string(), "cu-1-2".to_string()])
            .expect("undo parses with its token");
        assert_eq!(parsed.undo.as_deref(), Some("cu-1-2"));
        let parsed = parse_storage_args(&["--apply".to_string(), "--consent".to_string()])
            .expect("apply + consent parse");
        assert!(parsed.apply && parsed.consent);
        let parsed = parse_storage_args(&["--wipe".to_string(), "--confirm".to_string()])
            .expect("wipe + confirm parse");
        assert!(parsed.wipe && parsed.confirm);
        assert!(parse_storage_args(&["--nonsense".to_string()]).is_err());
        assert!(
            parse_storage_args(&["--undo".to_string()]).is_err(),
            "a missing value refuses"
        );
    }

    /// The A1 gate at the CLI edge: a consent-gated item without
    /// `--consent` refuses before anything moves (the planner's split is
    /// the decision; the CLI re-checks). The fixture mirrors the wire
    /// rig (`crates/braid-daemon/tests/storage_wire.rs`): one old
    /// active-session artifact — a live session row (the M72 liveness
    /// probe), the creation stamp backdated past the horizon (the honest
    /// stand-in for waiting; the M24 determinism rule forbids sleeps) and
    /// the widened `applied_only = false` plan published through the
    /// janitor's reload seam. Without all three the plan is empty and the
    /// gate has nothing to refuse.
    #[test]
    fn apply_without_consent_refuses_consented_items() {
        use braid_daemon::storage_janitor::{self, JanitorPolicy};
        use braid_model::artifact::Artifact;
        use braid_model::config_v2::StorageV2;
        use braid_store::artifacts::now_ms;
        use braid_store::{StoredSessionRecord, WriteOp};

        static POLICY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _serial = POLICY_LOCK.lock().expect("the policy lock never poisons");

        let tmp = tempfile::tempdir().unwrap();
        let (db, _notice) = braid_store::SqliteStore::open(&tmp.path().join("t.db")).unwrap();
        let service = braid_store::artifacts::ArtifactService::new(
            &tmp.path().join("cas"),
            std::sync::Arc::new(std::sync::Mutex::new(Box::new(db))),
            None,
            std::sync::Arc::new(braid_store::artifacts::NoopOpener),
        )
        .unwrap();
        let args = StorageArgs {
            apply: true,
            consent: false,
            ..Default::default()
        };
        let ingested = service
            .ingest(&braid_store::artifacts::IngestRequest {
                name: "a.zip".to_string(),
                kind: braid_model::artifact::ArtifactKind::Archive,
                bytes: vec![1, 2, 3],
                session: Some("sess".to_string()),
                platform: "zai".to_string(),
                url: None,
                repo: None,
                worktree: None,
                origin: braid_model::artifact::ArtifactOrigin::Adapter,
            })
            .unwrap();
        {
            let shared = service.store();
            let store = shared.lock().unwrap();
            store
                .write_batch(&[WriteOp::UpsertSession {
                    record: StoredSessionRecord {
                        id: "sess".to_string(),
                        document: "{}".to_string(),
                        last_activity_ms: now_ms(),
                        archived: false,
                    },
                }])
                .unwrap();
            // Backdate past the default 30-day horizon; the row column and
            // the serialized document agree (the M131 invariant).
            let mut row = store.artifact(&ingested.id).unwrap().expect("row exists");
            let mut document: Artifact = serde_json::from_str(&row.document).unwrap();
            let created = now_ms().saturating_sub(40 * 24 * 3600 * 1000);
            document.created_at_ms = created;
            row.document = serde_json::to_string(&document).unwrap();
            row.created_ms = created;
            store.record_artifact(&row).unwrap();
        }
        // The widened plan: the default `applied_only = true` skips the
        // unapplied artifact, so the fixture publishes the same default
        // policy with the widening flag through the real reload seam.
        let mut policy = JanitorPolicy::from_config(
            &StorageV2::default(),
            braid_model::config::LogsConfig::default().max_total_mb,
        );
        policy.planner.artifacts_applied_only = false;
        assert!(
            storage_janitor::publish_policy(&policy),
            "the fixture widened the plan's candidate set"
        );
        let error = run_storage(&args, &service).unwrap_err();
        assert!(
            error.to_string().contains("consent-gated"),
            "the honest refusal: {error}"
        );
        assert!(service.cas().has(&ingested.sha256));
    }
}
