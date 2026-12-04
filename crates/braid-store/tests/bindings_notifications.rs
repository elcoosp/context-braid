//! M13 store-layer tests (`docs/milestones/M13.md`): the durable families the
//! daemon migrates onto the store — tab→repo bindings keyed by the stable
//! `TabKey{browser, profile, window, tab, session_epoch}` (T1) and the
//! notification dedup keys (T2/A2) — plus the v1→v2 schema migration.
//!
//! Acceptance criteria pinned here (quoting `docs/milestones/M13.md`):
//! > **A2.** Daemon restart preserves mutes and does not re-notify for
//! > already-notified turns.
//! > **A3.** Tab-id reuse after browser restart cannot inherit a stale repo
//! > binding.

use braid_store::{BindingKey, BraidStore, InMemoryStore, RepoBinding, WriteOp};

fn binding(browser: &str, window: i64, tab: i64, epoch: u64, repo: &str) -> RepoBinding {
    RepoBinding {
        key: BindingKey {
            browser: browser.into(),
            profile: braid_daemon_profile(),
            window_id: window,
            tab_id: tab,
            session_epoch: epoch,
        },
        repo: repo.into(),
        updated_ms: 1_000,
    }
}

/// The single profile the daemon assigns until per-browser profile reporting
/// lands (M46).
fn braid_daemon_profile() -> String {
    "default".into()
}

#[test]
fn bindings_roundtrip_recency_and_forget() -> anyhow::Result<()> {
    let store = InMemoryStore::new();
    store.remember_binding(&binding("brave", 1, 5, 0, "alpha"))?;
    store.remember_binding(&binding("brave", 1, 9, 0, "beta"))?;

    let recent = store.recent_bindings(10)?;
    assert_eq!(recent.len(), 2, "both bindings stored");
    assert!(
        recent
            .iter()
            .any(|b| b.repo == "alpha" && b.key.tab_id == 5),
        "binding row carries repo and key"
    );

    // Same key overwrites (upsert), not duplicates.
    store.remember_binding(&binding("brave", 1, 5, 0, "gamma"))?;
    let recent = store.recent_bindings(10)?;
    assert_eq!(recent.len(), 2, "upsert by full TabKey");
    assert!(
        recent.iter().any(|b| b.repo == "gamma"),
        "the relearned binding wins"
    );

    // A binding under a different session epoch is a distinct row (A3).
    store.remember_binding(&binding("brave", 1, 5, 1, "delta"))?;
    assert_eq!(store.recent_bindings(10)?.len(), 3);

    store.forget_binding(&binding("brave", 1, 5, 1, "").key)?;
    assert_eq!(store.recent_bindings(10)?.len(), 2);

    // Forget every binding learned before the bump (epoch restart purge).
    let purged = store.forget_browser_bindings("brave", "default", 1)?;
    assert_eq!(purged, 2, "both epoch-0 rows removed");
    assert_eq!(
        store.recent_bindings(10)?,
        [] as [braid_store::RepoBinding; 0]
    );
    Ok(())
}

#[test]
fn binding_limit_orders_most_recent_first() -> anyhow::Result<()> {
    let store = InMemoryStore::new();
    for tab in 0..8i64 {
        let mut b = binding("brave", 1, tab, 0, "repo");
        b.updated_ms = 100 + u64::try_from(tab).unwrap_or(0);
        store.remember_binding(&b)?;
    }
    let recent = store.recent_bindings(3)?;
    assert_eq!(recent.len(), 3, "limit applies");
    assert_eq!(recent[0].key.tab_id, 7, "most recent first");
    assert_eq!(recent[2].key.tab_id, 5);
    Ok(())
}

#[test]
fn notification_dedup_roundtrip_and_limit() -> anyhow::Result<()> {
    let store = InMemoryStore::new();
    store.record_notification("brave|default|1|5|0|0|1", 1, 100)?;
    store.record_notification("brave|default|1|6|0|0|2", 2, 200)?;
    // Duplicate id: idempotent insert (exactly-once, INV-14).
    store.record_notification("brave|default|1|5|0|0|1", 1, 300)?;

    let recent = store.recent_notifications(10)?;
    assert_eq!(recent.len(), 2, "duplicate dedup ids collapse");
    assert_eq!(
        recent[0].dedup_key, "brave|default|1|6|0|0|2",
        "newest first"
    );
    assert_eq!(recent[0].at_ms, 200, "first-seen time is preserved");
    Ok(())
}

#[test]
fn prune_removes_stale_rows_only() -> anyhow::Result<()> {
    let store = InMemoryStore::new();
    let mut old = binding("brave", 1, 1, 0, "old");
    old.updated_ms = 100;
    let mut fresh = binding("brave", 1, 2, 0, "fresh");
    fresh.updated_ms = 5_000;
    store.remember_binding(&old)?;
    store.remember_binding(&fresh)?;
    let pruned = store.prune_bindings(1_000, 6_000)?;
    assert_eq!(pruned, 1, "only the stale binding is removed");
    let left = store.recent_bindings(10)?;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].repo, "fresh");

    store.record_notification("k1", 1, 100)?;
    store.record_notification("k2", 2, 5_000)?;
    let pruned = store.prune_notifications(1_000, 6_000)?;
    assert_eq!(pruned, 1);
    assert_eq!(store.recent_notifications(10)?.len(), 1);
    Ok(())
}

#[test]
fn write_batch_applies_new_ops_atomically() -> anyhow::Result<()> {
    let store = InMemoryStore::new();
    let applied = store.write_batch(&[
        WriteOp::RememberBinding {
            binding: binding("brave", 1, 5, 0, "alpha"),
        },
        WriteOp::RecordNotification {
            dedup_key: "brave|default|1|5|0|0|1".into(),
            kind: 1,
            at_ms: 100,
        },
        WriteOp::ForgetBrowserBindings {
            browser: "firefox".into(),
            profile: "default".into(),
            before_epoch: 4,
        },
        WriteOp::SetMute {
            repo: "alpha".into(),
            until_ms: 5_000,
        },
    ])?;
    assert_eq!(applied, 4, "every op counts");
    assert_eq!(store.recent_bindings(10)?.len(), 1);
    assert_eq!(store.recent_notifications(10)?.len(), 1);
    assert_eq!(store.active_mutes(0)?.len(), 1);
    Ok(())
}

/// M12→M13 schema migration: a database created with the v1 schema migrates
/// to v2 and keeps its bindings (profile/epoch backfilled), forward-only.
#[test]
fn sqlite_migration_v1_to_v2_preserves_bindings() -> anyhow::Result<()> {
    use braid_store::SqliteStore;
    use rusqlite::Connection;

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("braid.db");
    // Stamp a v1 database with one binding row exactly as M12 wrote it.
    {
        let conn = Connection::open(&path)?;
        let v1 = braid_store::MIGRATIONS
            .first()
            .map_or(String::new(), |m| m.sql.to_string());
        conn.execute_batch(&v1)?;
        conn.execute(
            "INSERT INTO repo_bindings (browser, window_id, tab_id, repo, updated_ms)
             VALUES ('brave', 1, 5, 'alpha', 1000)",
            [],
        )?;
        // Stamp the v1 version so `open` applies only the v2 upgrade.
        conn.pragma_update(None, "user_version", 1)?;
    }
    let (store, notice) = SqliteStore::open(&path)?;
    assert_eq!(notice, braid_store::RecoveryNotice::Clean);
    let bindings = store.recent_bindings(10)?;
    assert_eq!(bindings.len(), 1, "v1 row survived the migration");
    let migrated = &bindings[0];
    assert_eq!(migrated.key.profile, "default", "backfilled profile");
    assert_eq!(migrated.key.session_epoch, 0, "backfilled epoch");
    assert_eq!(migrated.repo, "alpha");

    // Migrated store behaves like a fresh v2 store.
    store.remember_binding(&binding("brave", 1, 6, 3, "beta"))?;
    assert_eq!(store.recent_bindings(10)?.len(), 2);
    Ok(())
}
