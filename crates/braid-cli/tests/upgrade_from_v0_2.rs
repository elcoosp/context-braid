//! M32 T1/A2 upgrade regression (`docs/milestones/M32.md`):
//!
//! > **T1.** "Run full regression: … upgrade tests from v0.2.0 and v0.3.0."
//! > **A2.** "Upgrade from v0.2.0 verified on a clean and a 'dirty' user
//! > profile."
//!
//! The v0.2.0 / v0.3.0 releases (`a5e9dd3` … M0) kept durable state in two
//! places: the legacy **v1 config file** (comments included, `root_dir`
//! style repos, top-level `auto_download_zip`) and **nothing else** — the
//! daemon state was memory-only, so the profile has no store to migrate.
//! This test drives the real upgrade seams the shipped binary uses, not a
//! mirror:
//!
//! - `braid_model::config_v2::load_layered_for_paths` — the exact loader
//!   `braid config` / `braid remote` call (`crates/braid-cli/src/config_cmd.rs`,
//!   `cli_remote.rs`): migrates the v1 file in place with the `.v1.bak` backup
//!   (M14 T2).
//! - `braid_store::SqliteStore::open` — the exact entry point the daemon
//!   startup uses (crates/braid-daemon/src/server.rs): a v0.2.0 profile has
//!   no database, so the first open creates the current schema; reopening is
//!   stable; the store is usable through the same `BraidStore` API the
//!   daemon's registry flush uses.
//!
//! The golden v1 bytes are copied verbatim from the M14 fixture
//! (crates/braid-model/tests/config_v2.rs `GOLDEN_V1`) so both sides pin the
//! same historical file format.

use braid_model::config_v2::{RuntimeOverrides, load_layered_for_paths};
use braid_store::{BindingKey, BraidStore, RecoveryNotice, RepoBinding, SqliteStore};
use std::fs;
use std::path::Path;

/// The exact v0.2.0 on-disk config format (`config.toml` before M14):
/// comments included, `root_dir` style repos, top-level `auto_download_zip`,
/// `/tmp/braid.sock` as the (then-default) socket location.
const GOLDEN_V1: &str = r#"# ContextBraid configuration.
# Repositories live here; subdirectories are discovered automatically.

# Auto-download agent ZIP artifacts (privacy-impacting).
auto_download_zip = false

[repos]
root_dir = "~/Documents/Repos"
ignore = [".git", "node_modules", "target"]

[daemon]
socket_path = "/tmp/braid.sock"
protocol_v1_shim = true

[editor]
favorite = "zed"

[notifications]
notify_when_focused = false
min_working_ms = 1200
"#;

/// A "dirty" profile: the user edited the file after install (comments
/// stripped, reordered tables, an extra unknown-but-harmless key kept as a
/// comment) — the upgrade must not depend on byte-exact input.
const DIRTY_V1: &str = r#"auto_download_zip = false
[notifications]
min_working_ms = 1200
notify_when_focused = false
[repos]
ignore = [".git", "node_modules", "target"]
root_dir = "~/Documents/Repos"
[daemon]
socket_path = "/tmp/braid.sock"
"#;

/// Writes a v0.2.0-era profile layout into `dir`: the legacy config file and
/// *no* store (v0.2.0 kept daemon state in memory only).
fn write_v0_2_profile(dir: &Path, body: &str) -> anyhow::Result<()> {
    fs::create_dir_all(dir.join("run"))?;
    fs::write(dir.join("config.toml"), body)?;
    Ok(())
}

/// M32 T1/A2 — the v0.2.0 profile upgrades through the real seams: the v1
/// config migrates in place (backup preserved byte-for-byte), the first
/// store open creates the current schema from nothing, the reopened store
/// keeps what the previous run wrote, and the *new* default socket path is
/// the private run dir (H-003) while the migrated file keeps the user's
/// explicit v1 choice (lossless migration).
#[test]
fn v0_2_profile_upgrades_through_the_real_seams() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let profile = dir.path().join("profile");
    write_v0_2_profile(&profile, GOLDEN_V1)?;
    let user_config = profile.join("config.toml");
    let store_path = profile.join("run").join("braid.db");

    // Config upgrade: the loader the shipped binary calls.
    let report = load_layered_for_paths(None, &user_config, &RuntimeOverrides::default())?;
    assert!(report.migrated, "v1 file detected and migrated");
    assert!(!report.has_error(), "no upgrade error: {report:?}");
    let backup = user_config.with_extension("v1.bak");
    assert!(
        backup.exists(),
        "automatic backup next to the migrated file"
    );
    assert_eq!(
        fs::read_to_string(&backup)?,
        GOLDEN_V1,
        "backup preserves the original v0.2.0 bytes"
    );
    let migrated = fs::read_to_string(&user_config)?;
    assert!(
        migrated.contains("schema_version = 2"),
        "file upgraded in place"
    );
    let config = report
        .user
        .and_then(|outcome| outcome.config)
        .expect("migrated config parsed");
    assert_eq!(config.schema_version, 2);
    assert_eq!(config.repos.roots, vec!["~/Documents/Repos"]);
    assert_eq!(config.repos.ignore, vec![".git", "node_modules", "target"]);
    assert_eq!(
        config.daemon.socket_path, "/tmp/braid.sock",
        "the user's explicit v1 socket choice survives losslessly"
    );

    // Store upgrade: v0.2.0 had no database — the first daemon start creates
    // the current schema through the same `open` the daemon calls.
    assert!(!store_path.exists(), "a v0.2.0 profile carries no store");
    let (store, notice) = SqliteStore::open(&store_path)?;
    assert_eq!(notice, RecoveryNotice::Clean, "fresh store, no recovery");
    store.remember_binding(&RepoBinding {
        key: BindingKey {
            browser: "brave".into(),
            profile: "default".into(),
            window_id: 1,
            tab_id: 5,
            session_epoch: 0,
        },
        repo: "~/Documents/Repos/alpha".into(),
        updated_ms: 1_000,
    })?;
    drop(store);

    // Reopen (daemon restart): what the previous run wrote is still there.
    let (store, notice) = SqliteStore::open(&store_path)?;
    assert_eq!(notice, RecoveryNotice::Clean);
    let bindings = store.recent_bindings(10)?;
    assert_eq!(bindings.len(), 1, "binding survived the restart");
    assert_eq!(bindings[0].repo, "~/Documents/Repos/alpha");
    drop(store);

    // The schema is the current one: no migration entry left unapplied.
    let conn = rusqlite::Connection::open(&store_path)?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let latest = braid_store::MIGRATIONS
        .last()
        .map_or(0, |migration| migration.version);
    assert_eq!(version, latest, "store is at the current schema version");

    // H-003 upgrade effect: the *default* socket lives in the private run
    // dir, not `/tmp` — a profile that never pinned a socket moves off /tmp
    // by taking defaults, and the run dir layout this test used is that
    // private layout.
    let default_socket = braid_model::config_v2::ConfigV2::default()
        .daemon
        .socket_path;
    assert!(
        !default_socket.starts_with("/tmp"),
        "new defaults leave /tmp: {default_socket}"
    );
    assert!(
        default_socket.ends_with("braid.sock"),
        "default socket inside the run dir: {default_socket}"
    );
    Ok(())
}

/// M32 T1/A2 — the "dirty" v0.3.0 profile (user-edited file, reordered
/// tables) upgrades identically: v0.3.0 shipped the same v1 config format
/// and still no store (the SQLite store landed with M12), so the durable
/// upgrade surface is the config file and the first store open.
#[test]
fn v0_3_dirty_profile_upgrades_identically() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let profile = dir.path().join("profile");
    write_v0_2_profile(&profile, DIRTY_V1)?;
    let user_config = profile.join("config.toml");
    let store_path = profile.join("run").join("braid.db");

    let report = load_layered_for_paths(None, &user_config, &RuntimeOverrides::default())?;
    assert!(report.migrated, "dirty v1 file detected and migrated");
    assert!(!report.has_error(), "no upgrade error: {report:?}");
    assert!(
        user_config.with_extension("v1.bak").exists(),
        "backup written for the dirty file too"
    );
    let config = report
        .user
        .and_then(|outcome| outcome.config)
        .expect("migrated config parsed");
    assert_eq!(config.schema_version, 2);
    assert_eq!(config.repos.roots, vec!["~/Documents/Repos"]);
    assert_eq!(
        config.daemon.socket_path, "/tmp/braid.sock",
        "explicit v1 socket preserved through the dirty migration"
    );

    let (store, notice) = SqliteStore::open(&store_path)?;
    assert_eq!(notice, RecoveryNotice::Clean);
    assert!(
        store.recent_bindings(10)?.is_empty(),
        "a v0.3.0 profile starts with an empty (fresh) store"
    );
    Ok(())
}
