//! M130 T1/A1 upgrade regression (`docs/milestones/M130.md`) and the
//! Definition-of-Done row "Upgrade path verified (old config/state → new)":
//!
//! > **T1.** "Run full regression, accessibility audit, localization
//! > review, upgrade tests from v0.5/v0.7, and 72 h soak with the app
//! > running."
//!
//! The v0.5.0-beta.1 release train (M32, tree `186fd940`) shipped the v2
//! config file (`schema_version = 2`) and the store at `user_version` **13**
//! — migrations 1–13, through the M149 prompt-library index; the current
//! tree adds migration 14 (M116's `attention_items`) and 15 (M152's
//! `session_notes` / `session_bookmarks`). The golden SQL below is copied
//! verbatim from `git show 186fd940:crates/braid-store/src/migrations.rs`,
//! so the seeded store is byte-faithful to what the shipped v0.5 binary
//! wrote. No v0.7 release ever shipped (the trains released v0.2.0 and
//! v0.5.0-beta.1; the plan's "v0.7" leg assumed a Phase-B/C release that
//! never tagged), so the newest shipped state is v0.5.0-beta.1 — the drift
//! is recorded in the gate checklist (docs/gate/m130-checklist.md).
//!
//! The tests drive the real upgrade seams the shipped binary uses, not a
//! mirror:
//!
//! - `braid_store::SqliteStore::open` — the exact entry point the daemon
//!   startup uses (crates/braid-daemon/src/server.rs): the v0.5 store
//!   migrates 13 → 14 → 15 through the real forward-only runner, the v0.5
//!   rows survive verbatim, the new families are usable through the same
//!   `BraidStore` API (notes via the real `NoteService`), and reopening is
//!   stable (INV-14: no re-migration, no re-notify).
//! - `braid_model::config_v2::load_layered_for_paths` — the exact loader
//!   `braid config` / `braid remote` call: the v0.5 config parses unchanged
//!   and the sections added since (M156 `storage`, the spotlight toggle)
//!   default cleanly.

use braid_model::config_v2::{RuntimeOverrides, load_layered_for_paths};
use braid_store::notes::{NoteService, SaveNoteRequest};
use braid_store::{BraidStore, LATEST_VERSION, RecoveryNotice, SqliteStore};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// The store schema exactly as the v0.5.0-beta.1 binary created it
/// (migrations 1–13 applied in order, `user_version` left at 13). Copied
/// verbatim from the historical tree so the upgrade cannot depend on a
/// re-derivation of the old format.
const GOLDEN_V05_SCHEMA: &str = include_str!("fixtures/v0_5_store_schema.sql");

/// The v0.5.0-beta.1 on-disk config format (`schema_version = 2` at the
/// M32 train): the sections that existed before the Phase-D additions
/// (storage, spotlight indexing) — comment style included, the way the
/// released migration template wrote it.
const GOLDEN_V05_CONFIG: &str = r#"# ContextBraid configuration.
schema_version = 2

[repos]
roots = ["~/Documents/Repos"]
ignore = [".git", "node_modules", "target"]

[daemon]
socket_path = "/tmp/braid.sock"
protocol_v1_shim = true

[editors]
favorite = "zed"

[privacy]
auto_download_zip = false

[notifications]
min_working_ms = 1200
"#;

/// Rebuilds a v0.5.0-beta.1 user profile under `dir`: the golden schema at
/// `user_version` 13 plus the durable rows a three-week-old install would
/// carry (bindings, sessions, notification dedup keys, mutes, the prompt
/// index). Returns the store path.
fn seed_v0_5_store(dir: &Path) -> anyhow::Result<std::path::PathBuf> {
    let path = dir.join("braid.db");
    let conn = rusqlite::Connection::open(&path)?;
    // The golden schema, block by block, in the historical order (the
    // runner the v0.5 binary used applied each migration inside one
    // transaction; on an empty database the batch is equivalent).
    conn.execute_batch(GOLDEN_V05_SCHEMA)?;
    // Durable state an upgraded install must carry across (INV-14: nothing
    // is lost or re-notified).
    conn.execute_batch(
        r#"
        INSERT INTO settings (key, value) VALUES
          ('notify_min_working_ms', '1200'),
          ('dashboard.section_order', '["sessions","repos"]');
        INSERT INTO repo_bindings
          (browser, profile, window_id, tab_id, session_epoch, repo, updated_ms)
          VALUES ('brave', 'default', 1, 5, 0, 'alpha', 1000),
                 ('brave', 'default', 1, 9, 2, 'beta', 1200);
        INSERT INTO agent_sessions (id, document, last_activity_ms, archived, updated_ms)
          VALUES ('sess-alpha',
                  '{"platform":"claude","conversation_id":"conv-1"}',
                  1200, 0, 1200);
        INSERT INTO notifications (dedup_key, kind, at_ms)
          VALUES ('conv-1:turn:9', 2, 1100);
        INSERT INTO mutes (repo, muted_until_ms) VALUES ('alpha', 5000);
        INSERT INTO prompt_library
          (name, scope, path, description, tags_json, sha256, updated_ms)
          VALUES ('review-checklist', 'global', 'prompts/review.md',
                  'The review pass checklist', '["review"]',
                  'deadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef',
                  900);
        "#,
    )?;
    conn.pragma_update(None, "user_version", 13)?;
    assert_eq!(
        conn.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))?,
        13,
        "the seeded store is a v0.5 store (schema 13)"
    );
    Ok(path)
}

/// T1 (the "from v0.5" leg): the v0.5.0-beta.1 store migrates 13 → 15
/// through the real runner on the daemon's real open seam; every durable
/// family survives and the new families are immediately usable.
#[test]
fn v0_5_store_upgrades_through_the_real_seams() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = seed_v0_5_store(dir.path())?;

    // The daemon-startup seam (crates/braid-daemon/src/server.rs).
    let (store, notice) = SqliteStore::open(&path)?;
    assert!(
        matches!(notice, RecoveryNotice::Clean),
        "the integrity check passes on the migrated store"
    );

    // Settings survive verbatim.
    assert_eq!(
        store.get_setting("notify_min_working_ms")?.as_deref(),
        Some("1200"),
        "settings survive the 13 → 15 migration"
    );
    assert_eq!(
        store.get_setting("dashboard.section_order")?.as_deref(),
        Some(r#"["sessions","repos"]"#),
    );

    // The tab→repo bindings survive with their stable TabKey identity
    // (M13's v2 shape, unchanged since).
    let bindings = store.recent_bindings(10)?;
    assert_eq!(bindings.len(), 2, "both bindings survive");
    assert_eq!(bindings[0].key.browser, "brave");
    assert_eq!(bindings[0].key.profile, "default");
    assert_eq!(bindings[0].key.tab_id, 9);
    assert_eq!(bindings[0].key.session_epoch, 2);
    assert_eq!(bindings[0].repo, "beta");
    assert_eq!(bindings[0].updated_ms, 1200);

    // Sessions and notification dedup keys survive (A2: no re-notify).
    let sessions = store.recent_sessions(10)?;
    assert_eq!(sessions.len(), 1, "the session record survives");
    assert_eq!(sessions[0].id, "sess-alpha");
    assert!(!sessions[0].archived);
    assert!(
        store
            .recent_notifications(10)?
            .iter()
            .any(|notification| notification.dedup_key == "conv-1:turn:9"),
        "the dedup key survives — the upgraded daemon must not re-notify"
    );

    // Mutes survive.
    let mutes = store.active_mutes(1_500)?;
    assert_eq!(mutes, vec![("alpha".to_string(), 5_000u64)]);

    // The prompt index survives (the newest family the v0.5 binary wrote).
    let prompts = store.prompt_index()?;
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0].name, "review-checklist");

    // Migration 14 ran: the M116 attention family is queryable (empty —
    // the v0.5 install predates it).
    assert!(
        store.recent_attention_items(10)?.is_empty(),
        "the attention table exists post-migration"
    );

    // Migration 15 ran: the M152 note family is immediately usable through
    // the real NoteService on the migrated store.
    let notes = NoteService::new(Arc::new(Mutex::new(Box::new(store))));
    let saved = notes.save(&SaveNoteRequest {
        id: None,
        session_id: Some("sess-alpha".to_string()),
        repo: None,
        body: "First note written after the upgrade.\n".to_string(),
        now_ms: 2_000,
    })?;
    assert_eq!(saved.note.session_id.as_deref(), Some("sess-alpha"));

    // Reopen is stable: the migrated store reopens clean and keeps both
    // the carried rows and the post-upgrade write.
    drop(notes);
    let (store, notice) = SqliteStore::open(&path)?;
    assert!(matches!(notice, RecoveryNotice::Clean), "reopen is clean");
    assert_eq!(store.recent_bindings(10)?.len(), 2);
    let notes = NoteService::new(Arc::new(Mutex::new(Box::new(store))));
    let listed = notes.list(Some("sess-alpha"), None, 50)?;
    assert_eq!(listed.len(), 1, "the post-upgrade note persists");
    assert_eq!(listed[0].body, saved.note.body);
    Ok(())
}

/// The migrated store is stamped with the current schema version — the
/// next daemon start must not re-run any migration (INV-14).
#[test]
fn v0_5_store_is_stamped_at_the_current_version() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = seed_v0_5_store(dir.path())?;
    let (store, _notice) = SqliteStore::open(&path)?;
    drop(store);
    let conn = rusqlite::Connection::open(&path)?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    assert_eq!(
        version, LATEST_VERSION,
        "the migrated store is stamped at LATEST_VERSION ({LATEST_VERSION})"
    );
    Ok(())
}

/// A v0.5.0-beta.1 config file loads through the real layered loader: the
/// pre-Phase-D sections carry over verbatim and the sections added since
/// (M156 `storage`, the spotlight toggle) default cleanly — the additive
/// evolution the plan promises (M14: "no behaviour change").
#[test]
fn v0_5_config_loads_through_the_real_loader() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("config.toml");
    std::fs::write(&path, GOLDEN_V05_CONFIG)?;

    let report = load_layered_for_paths(None, &path, &RuntimeOverrides::from_env())
        .map_err(|error| anyhow::anyhow!("loading the v0.5 config: {error}"))?;
    let outcome = report
        .user
        .as_ref()
        .expect("the user layer was written and must load");
    assert!(
        outcome.error.is_none(),
        "the v0.5 config parses without a layer error: {:?}",
        outcome.error
    );
    let config = outcome
        .config
        .as_ref()
        .expect("a parsed v0.5 config document");
    assert_eq!(config.schema_version, 2, "still a v2 document");
    assert_eq!(config.repos.roots, vec!["~/Documents/Repos"]);
    assert_eq!(config.repos.ignore, vec![".git", "node_modules", "target"]);
    assert_eq!(config.daemon.socket_path, "/tmp/braid.sock");
    assert!(config.daemon.protocol_v1_shim);
    assert_eq!(config.editors.favorite, "zed");
    assert!(!config.privacy.auto_download_zip);
    assert_eq!(config.notifications.min_working_ms, 1200);
    // The Phase-D additions default — the v0.5 file did not carry them.
    assert!(
        config.storage.janitor_enabled,
        "the M156 janitor defaults on for a v0.5 file"
    );
    assert_eq!(config.storage.artifacts_keep_days, 30);
    assert!(
        !config.privacy.spotlight_indexing,
        "the spotlight toggle defaults off for a v0.5 file"
    );
    Ok(())
}
