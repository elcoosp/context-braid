//! M12 store behavior tests (`docs/milestones/M12.md`).
//!
//! Milestone acceptance criteria pinned here (quote for plan-fidelity):
//! - **M12 A1** — "Corrupting the DB file results in a clean start with a
//!   backup and a doctor warning, not a crash loop." Opening a garbage file
//!   must quarantine it (`.corrupt-…` backup keeps the original bytes) and
//!   return a usable, freshly migrated store.
//! - **M12 A2** — "Schema migrations are forward-only, tested from every
//!   previous version fixture." Opening a database pinned at every historical
//!   `user_version` migrates forward to the latest version; a database that
//!   claims a *newer* schema than this build knows is refused.
//! - **M12 T1** — connection pool (single writer, multiple readers),
//!   `PRAGMA user_version` tracking and WAL journal mode on file-backed
//!   stores.
//! - **M12 T3** — repository traits so tests can run the same scenario
//!   against the SQLite store and the in-memory store.

use braid_store::migrations::LATEST_VERSION;
use braid_store::{BraidStore, InMemoryStore, RecoveryNotice, SqliteStore, WriteOp};
use rusqlite::Connection;
use std::path::{Path, PathBuf};

fn temp_db(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m12-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir.join("braid.db"))
}

/// Builds a database fixture pinned at `version` by applying the first
/// `version` migrations and stamping `PRAGMA user_version` (M12 A2).
fn fixture_at_version(path: &Path, version: i64) -> anyhow::Result<()> {
    let mut conn = Connection::open(path)?;
    let tx = conn.transaction()?;
    for migration in braid_store::migrations::MIGRATIONS
        .iter()
        .take(usize::try_from(version)?)
    {
        tx.execute_batch(migration.sql)?;
    }
    tx.pragma_update(None, "user_version", version)?;
    tx.commit()?;
    Ok(())
}

/// The shared trait scenario (M12 T3): identical expectations for the SQLite
/// and in-memory stores.
fn exercise_repository_trait<S: BraidStore>(store: &S) -> anyhow::Result<()> {
    // Settings: set, read, overwrite, delete.
    store.set_setting("favorite_editor", "zed")?;
    assert_eq!(
        store.get_setting("favorite_editor")?.as_deref(),
        Some("zed"),
        "setting must round-trip"
    );
    store.set_setting("favorite_editor", "cursor")?;
    assert_eq!(
        store.get_setting("favorite_editor")?.as_deref(),
        Some("cursor")
    );
    store.delete_setting("favorite_editor")?;
    assert_eq!(store.get_setting("favorite_editor")?, None);

    // Mutes: set, list active, clear; expiry is evaluated against now_ms.
    store.set_mute("alpharepo", 1_000)?;
    store.set_mute("betarepo", 9_000)?;
    let active = store.active_mutes(5_000)?;
    assert_eq!(
        active,
        vec![("betarepo".to_string(), 9_000_u64)],
        "only unexpired mutes are active"
    );
    store.clear_mute("betarepo")?;
    assert!(
        store.active_mutes(5_000)?.is_empty(),
        "cleared mute is gone"
    );

    // Events: record, read newest-first with a limit, prune by age.
    for i in 0..12_u64 {
        store.record_event("notification", &format!("event-{i}"), 100 + i)?;
    }
    let recent = store.recent_events(5)?;
    assert_eq!(recent.len(), 5, "limit is respected");
    assert_eq!(recent[0].subject, "event-11", "newest event first");
    let pruned = store.prune_events(10, 120)?;
    assert_eq!(pruned, 10, "events at or below now-10 are pruned");
    let kept = store.recent_events(100)?;
    assert!(kept.iter().all(|e| e.at_ms > 109), "kept events are fresh");

    // Batched writes (M12 A3): every op lands, exactly once.
    let applied = store.write_batch(&[
        WriteOp::SetSetting {
            key: "auto_download_zip".to_string(),
            value: "true".to_string(),
        },
        WriteOp::SetMute {
            repo: "gamarepo".to_string(),
            until_ms: 7_000,
        },
        WriteOp::RecordEvent {
            kind: "capture".to_string(),
            subject: "batch".to_string(),
            at_ms: 900,
        },
    ])?;
    assert_eq!(applied, 3, "every batch op is applied");
    assert_eq!(
        store.get_setting("auto_download_zip")?.as_deref(),
        Some("true")
    );
    assert_eq!(store.active_mutes(1_000)?.len(), 1, "batch mute present");
    assert_eq!(store.recent_events(1)?[0].subject, "batch");
    Ok(())
}

/// M12 T3: the repository trait scenario passes against both stores.
#[test]
fn repository_trait_scenario_passes_for_both_stores() -> anyhow::Result<()> {
    let path = temp_db("trait-sqlite")?;
    let (sqlite, notice) = SqliteStore::open(&path)?;
    assert_eq!(notice, RecoveryNotice::Clean);
    exercise_repository_trait(&sqlite)?;
    exercise_repository_trait(&InMemoryStore::new())?;
    Ok(())
}

/// M12 A1: a corrupted database file quarantines (backup keeps the original
/// bytes) and the store opens cleanly — no crash loop.
#[test]
fn corrupt_db_file_is_quarantined_and_replaced() -> anyhow::Result<()> {
    let path = temp_db("corrupt")?;
    std::fs::write(&path, b"this is definitely not a sqlite database")?;
    let (store, notice) = SqliteStore::open(&path)?;
    let RecoveryNotice::CorruptQuarantined { backup } = notice else {
        anyhow::bail!("a corrupt file must be quarantined, got {notice:?}");
    };
    assert_eq!(
        std::fs::read(&backup)?,
        b"this is definitely not a sqlite database",
        "the quarantine backup must keep the original bytes"
    );
    store.set_setting("after_recovery", "ok")?;
    assert_eq!(store.get_setting("after_recovery")?.as_deref(), Some("ok"));
    let report = store.check()?;
    assert_eq!(
        report.integrity, "ok",
        "the replacement database is healthy"
    );
    Ok(())
}

/// M12 A2: opening a fixture from every previous schema version migrates it
/// forward; a future schema version is refused (forward-only).
#[test]
fn migrations_are_forward_only_and_cover_every_version() -> anyhow::Result<()> {
    for version in 0..=LATEST_VERSION {
        let path = temp_db("migrate")?;
        fixture_at_version(&path, version)?;
        let (store, notice) = SqliteStore::open(&path)?;
        assert_eq!(
            notice,
            RecoveryNotice::Clean,
            "v{version} fixture is healthy"
        );
        let report = store.check()?;
        assert_eq!(
            report.user_version, LATEST_VERSION,
            "opening a v{version} fixture migrates to the latest schema"
        );
        store.set_setting("post_migration", "v")?;
        assert_eq!(store.get_setting("post_migration")?.as_deref(), Some("v"));
    }

    // A database written by a NEWER build is refused, never downgraded.
    let path = temp_db("future")?;
    fixture_at_version(&path, LATEST_VERSION)?;
    {
        let conn = Connection::open(&path)?;
        conn.pragma_update(None, "user_version", LATEST_VERSION + 1)?;
    }
    let opened = SqliteStore::open(&path);
    assert!(
        opened.is_err(),
        "a future schema version must be refused (forward-only)"
    );
    Ok(())
}

/// M12 T1: a file-backed store runs in WAL mode with the schema version
/// stamped, and `PRAGMA integrity_check` reports `ok`.
#[test]
fn file_store_runs_in_wal_with_version_stamp() -> anyhow::Result<()> {
    let path = temp_db("wal")?;
    let (store, notice) = SqliteStore::open(&path)?;
    assert_eq!(notice, RecoveryNotice::Clean);
    let report = store.check()?;
    assert_eq!(report.journal_mode, "wal", "M12 T1: WAL journal mode");
    assert_eq!(report.user_version, LATEST_VERSION);
    assert_eq!(report.integrity, "ok");
    store.vacuum()?;
    Ok(())
}

/// The CLI surface (M12 T4): `check`, `export`, `reset --yes` operate on a
/// given database path; `reset` without `--yes` refuses.
#[test]
fn db_cli_commands_check_export_and_reset() -> anyhow::Result<()> {
    let path = temp_db("cli")?;
    let (store, _) = SqliteStore::open(&path)?;
    store.set_setting("cli_probe", "1")?;
    drop(store);

    braid_store::cli::run_db_command_for_path("check", &path)?;
    let exported = braid_store::cli::export_to_string(&path)?;
    assert!(
        exported.contains("cli_probe"),
        "export must include stored settings: {exported}"
    );
    braid_store::cli::run_db_command_for_path("reset --yes", &path)?;
    assert!(!path.exists(), "reset removes the database file");
    assert!(braid_store::cli::run_db_command_for_path("reset", &path).is_err());
    Ok(())
}
