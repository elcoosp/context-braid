//! `braid-store` (M12, `docs/milestones/M12.md`): the embedded SQLite
//! persistence layer for durable daemon state — WAL journal mode, versioned
//! forward-only migrations on `PRAGMA user_version`, integrity check on
//! open with automatic quarantine of a corrupt database (M12 A1), a
//! repository trait so tests and doctor tooling use an in-memory store
//! (M12 T3) and the `braid db {check,vacuum,export,reset}` CLI commands
//! (M12 T4).
//!
//! Durable state is **not yet migrated onto this store**: moving mutes,
//! tab↔repo history and notification dedup into it is M13's scope. The
//! schema (`settings`, `repo_bindings`, `mutes`, `sessions`,
//! `notifications`, `artifacts_stub`, `events`) is in place and exercised by
//! tests.

pub mod cli;
pub mod memory;
pub mod migrations;
pub mod sqlite;
pub mod store;

pub use memory::InMemoryStore;
pub use migrations::LATEST_VERSION;
pub use sqlite::{CheckReport, RecoveryNotice, SqliteStore};
pub use store::{BraidStore, StoredEvent, WriteOp};
