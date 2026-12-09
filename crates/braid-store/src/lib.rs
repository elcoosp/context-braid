//! `braid-store` (M12, `docs/milestones/M12.md`): the embedded SQLite
//! persistence layer for durable daemon state — WAL journal mode, versioned
//! forward-only migrations on `PRAGMA user_version`, integrity check on
//! open with automatic quarantine of a corrupt database (M12 A1), a
//! repository trait so tests and doctor tooling use an in-memory store
//! (M12 T3) and the `braid db {check,vacuum,export,reset}` CLI commands
//! (M12 T4).
//!
//! M13 (`docs/milestones/M13.md`) migrates the daemon's durable families
//! onto this store: tab→repo bindings keyed by the stable
//! `TabKey{browser, profile, window, tab, session_epoch}` (schema v2) and
//! the notification dedup keys behind restart-surviving alert suppression
//! (A2), alongside the existing settings, mutes and event log.

pub mod cli;
pub mod memory;
pub mod migrations;
pub mod sqlite;
pub mod sqlite_admin;
pub mod sqlite_ops;
pub mod store;

pub use cli::default_db_path;
pub use memory::InMemoryStore;
pub use migrations::{LATEST_VERSION, MIGRATIONS};
pub use sqlite::{RecoveryNotice, SqliteStore};
pub use sqlite_admin::{CheckReport, reset_database};
pub use store::{
    BindingKey, BraidStore, RepoBinding, StoredAlias, StoredCorrection, StoredEvent,
    StoredNotification, StoredProjectGroup, StoredSessionRecord, WriteOp,
};
