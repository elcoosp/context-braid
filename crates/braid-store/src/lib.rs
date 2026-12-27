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
//! (A2), alongside the existing settings, mutes and event log. M131
//! (`docs/milestones/M131.md`) adds the artifact data layer: the
//! content-addressed blob store (`cas.rs`, schema v6 replaces the v1
//! `artifacts_stub`) and the artifact service (`artifacts.rs`) behind the
//! `artifact.list/get/export/discard/open/reveal` APIs and their
//! `artifact.*` events.

pub mod artifacts;
/// The M131 content-addressed blob store (`docs/milestones/M131.md` T2).
pub mod cas;
/// The M156 cleanup executor (`docs/milestones/M156.md` T1): the
/// trash-staged, undo-windowed delete edge behind the pure planner —
/// stage/undo/purge over the CAS + the metadata rows.
pub mod cleanup;
pub mod cli;
/// The M150 agent hand-off pack builder (`docs/milestones/M150.md`): a
/// bounded, deterministic hand-off — goal, decisions, current diff, open
/// questions and relevant files — with no raw conversation unless the user
/// pastes it (A1).
pub mod handoff;
/// The M134 archive-inspection seam (`docs/milestones/M134.md`): bounded
/// central-directory analysis, `ok|warn|block` safety reports, zero
/// extraction.
pub mod inspection;
pub mod memory;
pub mod migrations;
/// The M152 session-notes service (`docs/milestones/M152.md` T1/T2/T3):
/// validation, the derived T2 link metadata, events and the M189 index
/// join over any [`BraidStore`] — the in-process surface the `note.*` /
/// `bookmark.*` wire methods and the `braid notes` verb drive.
pub mod notes;
/// The M145 context-pack builder (`docs/milestones/M145.md`): budgeted,
/// deterministic, secret-scrubbed repo context in Markdown/XML/archive.
pub mod pack;
/// The M149 prompt library (`docs/milestones/M149.md`): Markdown +
/// frontmatter prompts with variables in a git-friendly folder, search,
/// import/export, the starter library and the store index mirror.
pub mod prompt_library;
/// M195 (`docs/milestones/M195.md`): the agent provenance ledger —
/// which agent produced which commit; reports/export/rebuild over the
/// `agent_provenance` store family.
pub mod provenance;
/// The M189 semantic-search index (`docs/milestones/M189.md`): a local
/// FTS5 full-text index over session metadata, artifact manifests and
/// commit subjects with a deterministic Jaccard semantic re-ranker
/// (T1), incremental indexing with budgets (T1), source deletion (A2)
/// and the T3 privacy bar (no raw conversation text).
pub mod search;
/// The M147 repo-snapshot exporter (`docs/milestones/M147.md`):
/// deterministic, rule-respecting, secret-scanned archive exports.
pub mod snapshot_export;
pub mod sqlite;
pub mod sqlite_admin;
/// The M131 artifact arms of the SQLite [`BraidStore`] impl
/// (`docs/milestones/M131.md`) — split out of `sqlite.rs` for the M1 A3
/// source-file budget.
pub mod sqlite_artifacts;
pub mod sqlite_impl;
/// The M152 note/bookmark SQL arms of the SQLite [`BraidStore`] impl
/// (`docs/milestones/M152.md`) — the `session_notes` /
/// `session_bookmarks` tables, own module for the M1 A3 source budget.
pub mod sqlite_notes;
pub mod sqlite_ops;
/// The M207 sync-table SQL arms of the SQLite [`BraidStore`] impl
/// (`docs/milestones/M207.md`) — split out of `sqlite_impl.rs` for the
/// M1 A3 source-file budget.
pub mod sqlite_sync;
pub mod store;
/// The M156 artifact-store transfer (`docs/milestones/M156.md` T2): the
/// hash-verified, idempotent export/import of the whole store.
pub mod store_transfer;
/// The M155 streaming seam (`docs/milestones/M155.md`): bounded-memory,
/// cancellable streaming hash / magic-sniff for the artifact hot paths,
/// so a 2 GB archive never materializes in RAM.
pub mod streaming;

pub use cli::default_db_path;
pub use handoff::{
    DefaultHandoffBuilder, HandoffLimits, HandoffManifest, HandoffPack, HandoffPackBuilder,
    HandoffRequest, HandoffSection, HandoffSectionKind,
};
pub use inspection::{
    ArchiveInspector, ArchiveReport, EntryInfo, EntrySecretScanner, FindingCode, FindingSeverity,
    InspectionLimits, ReadSeek, SafetyFinding, SafetyLevel, SecretHint, ZipInspector,
};
pub use memory::InMemoryStore;
pub use migrations::{LATEST_VERSION, MIGRATIONS};
pub use pack::{
    ContextPackBuilder, DefaultPackBuilder, ExclusionReason, HeuristicEstimator, HeuristicSymbols,
    InclusionKind, ModelFamily, PackBudget, PackCheck, PackCi, PackEntry, PackExclusion,
    PackFormat, PackLimits, PackManifest, PackOutput, PackRequest, PackSection, PackSelection,
    SectionWeights, Symbol, SymbolExtractor, SymbolKind, TokenEstimator,
};
pub use provenance::{ProvenanceReport, ProvenanceRequest};
pub use snapshot_export::{
    SnapshotExporter, SnapshotFile, SnapshotLimits, SnapshotManifest, SnapshotMode, SnapshotOutput,
    SnapshotRequest, ZipSnapshotExporter,
};
pub use sqlite::{RecoveryNotice, SqliteStore};
pub use sqlite_admin::{CheckReport, reset_database};
pub use store::{
    BindingKey, BraidStore, ProvenancePatchId, ProvenanceQuery, ProvenanceRelink, RepoBinding,
    StoredAlias, StoredArtifact, StoredArtifactApply, StoredArtifactReview, StoredAttentionItem,
    StoredCorrection, StoredEvent, StoredHandoffLink, StoredLedgerEntry, StoredNotification,
    StoredProjectGroup, StoredPromptIndex, StoredProvenance, StoredSessionRecord, StoredSyncDevice,
    StoredSyncRecord, WipeCounts, WriteOp,
};
pub use streaming::{
    CancelToken, DEFAULT_CHUNK_BYTES, DEFAULT_MAX_BYTES, StreamConfig, StreamError, StreamHash,
    stream_hash, stream_hash_file, stream_magic,
};
