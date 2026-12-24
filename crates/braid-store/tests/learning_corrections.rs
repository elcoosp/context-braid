//! The M70 durable learning families (`docs/milestones/M70.md`).
//!
//! Pins the acceptance criteria:
//!
//! > **A1.** A corrected binding persists across browser/daemon restarts
//! > and applies to the same conversation URL.
//! > **A3.** No learned data leaves the device.
//!
//! A1's durable half lives here: corrections and learned aliases survive a
//! SQLite close/reopen through the v5 schema (the same store contract the
//! bindings and sessions already follow), and both implementations stay in
//! parity. A3 is structural: the stored columns are the local learning
//! tables — nothing here touches the network.

use braid_store::{
    BraidStore, InMemoryStore, RecoveryNotice, StoredAlias, StoredCorrection, WriteOp,
};

fn correction(
    platform: &str,
    conversation_id: &str,
    action_json: &str,
    updated_ms: u64,
) -> StoredCorrection {
    StoredCorrection {
        platform: platform.to_string(),
        conversation_id: conversation_id.to_string(),
        action: action_json.to_string(),
        updated_ms,
    }
}

fn alias(token: &str, repo: &str, weight: f64, updated_ms: u64) -> StoredAlias {
    StoredAlias {
        alias: token.to_string(),
        repo: repo.to_string(),
        weight,
        updated_ms,
    }
}

fn temp_db(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("braid-m70-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // clippy 1.100's restriction-lint spans no longer exempt plain test
    // helper fns; the store open below fails loudly when this did not run.
    let _ = std::fs::create_dir_all(&dir);
    dir.join("braid.db")
}

/// The SQLite leg of the parity loop.
fn open_sqlite() -> anyhow::Result<braid_store::SqliteStore> {
    let (store, _notice) = braid_store::SqliteStore::open(":memory:".as_ref())?;
    Ok(store)
}

fn both_stores(sqlite: braid_store::SqliteStore) -> Vec<(String, Box<dyn BraidStore>)> {
    vec![
        ("memory".to_string(), Box::new(InMemoryStore::new())),
        ("sqlite".to_string(), Box::new(sqlite)),
    ]
}

/// M70 T1/T2 — the durable corrections + alias mirror round trips in every
/// store implementation: upsert (newest action wins per conversation),
/// replace, unpin, alias delete and the reset-learning clear.
#[test]
fn learning_families_round_trip_through_every_store() -> anyhow::Result<()> {
    for (kind, store) in both_stores(open_sqlite()?) {
        store
            .write_batch(&[
                WriteOp::RememberCorrection {
                    correction: correction(
                        "chrome",
                        "https://chat.example.com/c/77",
                        r#"{"kind":"pin","repo":"invoice-api"}"#,
                        100,
                    ),
                },
                WriteOp::RememberCorrection {
                    correction: correction(
                        "chrome",
                        "https://chat.example.com/c/88",
                        r#"{"kind":"ignore"}"#,
                        200,
                    ),
                },
                WriteOp::RememberAlias {
                    alias: alias("billflow", "invoice-api", 0.75, 300),
                },
            ])
            .expect("batch persists the learning families");

        let rows = store.match_corrections().expect("corrections list");
        assert_eq!(rows.len(), 2, "{kind}: both corrections survive");
        assert_eq!(rows[0].platform, "chrome");
        assert_eq!(rows[0].conversation_id, "https://chat.example.com/c/77");
        assert_eq!(
            rows[0].action, r#"{"kind":"pin","repo":"invoice-api"}"#,
            "{kind}: the action document rides the row verbatim"
        );

        let aliases = store.learned_aliases().expect("aliases list");
        assert_eq!(aliases.len(), 1, "{kind}: the alias survives");
        assert_eq!(aliases[0].alias, "billflow");
        assert_eq!(aliases[0].repo, "invoice-api");
        assert!((aliases[0].weight - 0.75).abs() < 1e-9);

        // The newest action wins per conversation: re-correcting replaces.
        store
            .write_batch(&[WriteOp::RememberCorrection {
                correction: correction(
                    "chrome",
                    "https://chat.example.com/c/77",
                    r#"{"kind":"never","repo":"invoice-api"}"#,
                    400,
                ),
            }])
            .expect("replace");
        let rows = store.match_corrections().expect("corrections list");
        assert_eq!(rows.len(), 2, "{kind}: replace does not grow the table");
        let replaced = rows
            .iter()
            .find(|row| row.conversation_id == "https://chat.example.com/c/77")
            .expect("row");
        assert!(replaced.action.contains("never"), "{kind}: newest wins");
        assert_eq!(replaced.updated_ms, 400);

        // Unpin removes the row; the settings delete removes the alias.
        store
            .write_batch(&[
                WriteOp::ForgetCorrection {
                    platform: "chrome".to_string(),
                    conversation_id: "https://chat.example.com/c/88".to_string(),
                },
                WriteOp::DeleteAlias {
                    alias: "billflow".to_string(),
                },
            ])
            .expect("forget");
        assert_eq!(store.match_corrections()?.len(), 1, "{kind}: unpinned");
        assert!(store.learned_aliases()?.is_empty(), "{kind}: alias deleted");

        // Reset-learning (T3) clears both families in one batch.
        store
            .write_batch(&[
                WriteOp::RememberCorrection {
                    correction: correction("brave", "conv-9", r#"{"kind":"ignore"}"#, 500),
                },
                WriteOp::RememberAlias {
                    alias: alias("mailhub", "notes-app-server", 0.5, 500),
                },
            ])
            .expect("seed for reset");
        store
            .write_batch(&[WriteOp::ClearCorrections, WriteOp::ClearAliases])
            .expect("reset");
        assert!(
            store.match_corrections()?.is_empty() && store.learned_aliases()?.is_empty(),
            "{kind}: reset-learning clears both families"
        );
    }
    Ok(())
}

/// M70 A1 — a correction written by one daemon generation survives the
/// database close and a reopen (the durable restart half).
#[test]
fn corrections_persist_across_a_sqlite_close_and_reopen() -> anyhow::Result<()> {
    let path = temp_db("reopen");
    {
        let (store, notice) = braid_store::SqliteStore::open(&path)?;
        assert_eq!(notice, RecoveryNotice::Clean);
        store
            .write_batch(&[
                WriteOp::RememberCorrection {
                    correction: correction(
                        "chrome",
                        "https://chat.example.com/c/77",
                        r#"{"kind":"pin","repo":"invoice-api"}"#,
                        100,
                    ),
                },
                WriteOp::RememberAlias {
                    alias: alias("billflow", "invoice-api", 0.95, 200),
                },
            ])
            .expect("seed");
    }
    // A new daemon generation opens the same file.
    let (store, notice) = braid_store::SqliteStore::open(&path)?;
    assert_eq!(notice, RecoveryNotice::Clean);
    let rows = store.match_corrections()?;
    assert_eq!(rows.len(), 1, "the correction survives the reopen");
    assert_eq!(rows[0].conversation_id, "https://chat.example.com/c/77");
    assert_eq!(rows[0].action, r#"{"kind":"pin","repo":"invoice-api"}"#);
    let aliases = store.learned_aliases()?;
    assert_eq!(aliases.len(), 1, "the alias survives the reopen");
    assert!((aliases[0].weight - 0.95).abs() < 1e-9);
    Ok(())
}

/// The latest schema stamps after open; forward-only stamping tracks the
/// migration history. The chain grew past M150's v7 (later milestones added
/// v8–v13: plugin grants, relay ledger, analytics, event log, provenance,
/// prompt library), so the pin tracks the shipped chain — the real
/// invariant is that `LATEST_VERSION` matches the last migration and a
/// fresh database opens Clean at that version.
#[test]
fn the_latest_migration_stamps_the_schema() -> anyhow::Result<()> {
    let latest = braid_store::migrations::MIGRATIONS
        .last()
        .map_or(0, |migration| migration.version);
    assert_eq!(
        braid_store::migrations::LATEST_VERSION,
        latest,
        "LATEST_VERSION tracks the last migration in the chain"
    );
    for (index, migration) in braid_store::migrations::MIGRATIONS.iter().enumerate() {
        assert_eq!(
            migration.version,
            i64::try_from(index + 1).unwrap_or_default(),
            "migration versions are contiguous from 1"
        );
    }
    let path = temp_db("latest");
    let (store, notice) = braid_store::SqliteStore::open(&path)?;
    assert_eq!(notice, RecoveryNotice::Clean);
    let report = store.check()?;
    assert_eq!(
        report.user_version,
        braid_store::migrations::LATEST_VERSION,
        "the latest schema is stamped after open"
    );
    assert_eq!(report.integrity, "ok");
    Ok(())
}
