//! Versioned, forward-only schema migrations keyed on `PRAGMA user_version`
//! (M12 T1/T2, `docs/milestones/M12.md`).
//!
//! Each [`MIGRATIONS`] entry owns one integer schema version and the SQL that
//! upgrades a database from the previous version to it. `open` applies every
//! entry whose version is newer than the stored `user_version`, each inside
//! its own transaction (a failed migration leaves the previous schema
//! intact), and refuses a database stamped with a version this build does
//! not know — forward-only, never a silent downgrade.

use anyhow::{Context, Result};
use rusqlite::Connection;

/// One forward-only schema migration.
pub struct Migration {
    /// The `PRAGMA user_version` value *after* this migration applies.
    pub version: i64,
    /// The upgrade SQL (runs inside one transaction).
    pub sql: &'static str,
}

/// The schema history, in order. Version 1 is the initial M12 schema:
/// `settings`, `repo_bindings`, `mutes`, `sessions`, `notifications`, the
/// `artifacts_stub` placeholder (M131 replaces it) and the events log with
/// its time index.
///
/// Version 2 (M13 T1, `docs/milestones/M13.md`): `repo_bindings` gains the
/// stable `TabKey` identity — `profile` and `session_epoch` columns — so
/// tab-id reuse after a browser restart cannot alias a stale binding (A3).
/// v1 rows are preserved with `profile='default'` and `session_epoch=0`.
pub static MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        sql: "CREATE TABLE settings (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
              );
              CREATE TABLE repo_bindings (
                browser    TEXT    NOT NULL,
                window_id  INTEGER NOT NULL,
                tab_id     INTEGER NOT NULL,
                repo       TEXT    NOT NULL,
                updated_ms INTEGER NOT NULL,
                PRIMARY KEY (browser, window_id, tab_id)
              );
              CREATE TABLE mutes (
                repo           TEXT    PRIMARY KEY,
                muted_until_ms INTEGER NOT NULL
              );
              CREATE TABLE sessions (
                session_key   TEXT PRIMARY KEY,
                browser       TEXT NOT NULL,
                window_id     INTEGER NOT NULL,
                tab_id        INTEGER NOT NULL,
                repo          TEXT,
                first_seen_ms INTEGER NOT NULL,
                last_seen_ms  INTEGER NOT NULL
              );
              CREATE TABLE notifications (
                dedup_key TEXT    PRIMARY KEY,
                kind      INTEGER NOT NULL,
                at_ms     INTEGER NOT NULL
              );
              CREATE TABLE artifacts_stub (
                id   INTEGER PRIMARY KEY,
                note TEXT NOT NULL
              );
              CREATE TABLE events (
                id      INTEGER PRIMARY KEY AUTOINCREMENT,
                kind    TEXT    NOT NULL,
                subject TEXT    NOT NULL,
                at_ms   INTEGER NOT NULL
              );
              CREATE INDEX events_at ON events(at_ms);",
    },
    Migration {
        version: 2,
        sql: "CREATE TABLE repo_bindings_v2 (
                browser       TEXT    NOT NULL,
                profile       TEXT    NOT NULL,
                window_id     INTEGER NOT NULL,
                tab_id        INTEGER NOT NULL,
                session_epoch INTEGER NOT NULL,
                repo          TEXT    NOT NULL,
                updated_ms    INTEGER NOT NULL,
                PRIMARY KEY (browser, profile, window_id, tab_id, session_epoch)
              );
              INSERT INTO repo_bindings_v2
                (browser, profile, window_id, tab_id, session_epoch, repo, updated_ms)
                SELECT browser, 'default', window_id, tab_id, 0, repo, updated_ms
                FROM repo_bindings;
              DROP TABLE repo_bindings;
              ALTER TABLE repo_bindings_v2 RENAME TO repo_bindings;
              CREATE INDEX repo_bindings_updated ON repo_bindings(updated_ms);",
    },
    Migration {
        version: 3,
        sql: "CREATE TABLE project_groups (
                name       TEXT    PRIMARY KEY,
                document   TEXT    NOT NULL,
                updated_ms INTEGER NOT NULL
              );",
    },
    // M72 T2 (`docs/milestones/M72.md`): the durable session mirror with
    // the retention columns (INV-13: bounded, pruned unarchived rows).
    Migration {
        version: 4,
        sql: "CREATE TABLE agent_sessions (
                id              TEXT    PRIMARY KEY,
                document        TEXT    NOT NULL,
                last_activity_ms INTEGER NOT NULL,
                archived        INTEGER NOT NULL DEFAULT 0,
                updated_ms      INTEGER NOT NULL
              );
              CREATE INDEX agent_sessions_activity ON agent_sessions(last_activity_ms);",
    },
    // M70 T1/T2 (`docs/milestones/M70.md`): the corrections and the
    // learned aliases, keyed by `(platform, conversation_id)` so they
    // survive tab-id reuse (A1) and by the alias token (the settings
    // list). The action column carries the serialized
    // `braid_model::corrections::CorrectionAction` document — the daemon
    // owns (de)serialization (the M71 project-group seam shape).
    Migration {
        version: 5,
        sql: "CREATE TABLE match_corrections (
                platform        TEXT    NOT NULL,
                conversation_id TEXT    NOT NULL,
                action          TEXT    NOT NULL,
                updated_ms      INTEGER NOT NULL,
                PRIMARY KEY (platform, conversation_id)
              );
              CREATE INDEX match_corrections_updated ON match_corrections(updated_ms);
              CREATE TABLE learned_aliases (
                alias      TEXT    PRIMARY KEY,
                repo       TEXT    NOT NULL,
                weight     REAL    NOT NULL,
                updated_ms INTEGER NOT NULL
              );",
    },
    // M131 T1 (`docs/milestones/M131.md`): the real artifact rows replace
    // the M12 `artifacts_stub` placeholder; blobs live in the CAS
    // (`<run dir>/artifacts/cas/<sha256>`), the rows carry the filter
    // columns plus the serialized document. `created_ms` keeps the first
    // ingest stamp (upserts never regress it, INV-14); `updated_ms` is the
    // retention stamp (T2).
    Migration {
        version: 6,
        sql: "CREATE TABLE artifacts (
                id         TEXT    PRIMARY KEY,
                sha256     TEXT    NOT NULL,
                size       INTEGER NOT NULL,
                name       TEXT    NOT NULL,
                kind       TEXT    NOT NULL,
                state      TEXT    NOT NULL,
                repo       TEXT,
                session_id TEXT,
                document   TEXT    NOT NULL,
                created_ms INTEGER NOT NULL,
                updated_ms INTEGER NOT NULL
              );
              CREATE INDEX artifacts_created ON artifacts(created_ms);
              DROP TABLE artifacts_stub;",
    },
    // M150 T3 (`docs/milestones/M150.md`): the hand-off provenance edge —
    // one row per `(source_session, target_session, handoff_sha256)` link,
    // idempotent on that triple (INV-14 exactly-once). The two indexed
    // session columns let `handoff_links_for_session` answer from either
    // endpoint so a link is visible in both timelines (A2).
    Migration {
        version: 7,
        sql: "CREATE TABLE handoff_links (
                source_session       TEXT    NOT NULL,
                target_session       TEXT    NOT NULL,
                handoff_artifact_id  TEXT,
                handoff_sha256       TEXT    NOT NULL,
                created_ms           INTEGER NOT NULL,
                PRIMARY KEY (source_session, target_session, handoff_sha256)
              );
              CREATE INDEX handoff_links_source ON handoff_links(source_session);
              CREATE INDEX handoff_links_target ON handoff_links(target_session);",
    },
    // M207 T1/T2 (`docs/milestones/M207.md`): the multi-Mac sync state —
    // the paired-device trust registry (A1: revoked devices lose access
    // immediately), the replicated records (LWW by key with vector
    // clocks) and the per-category toggles (T2: never sessions, artifacts
    // or logs).
    Migration {
        version: 8,
        sql: "CREATE TABLE sync_devices (
                device_id    TEXT    NOT NULL PRIMARY KEY,
                name         TEXT    NOT NULL,
                pubkey       BLOB    NOT NULL,
                paired_at_ms INTEGER NOT NULL,
                revoked      INTEGER NOT NULL DEFAULT 0
              );
              CREATE TABLE sync_records (
                category   TEXT    NOT NULL,
                key        TEXT    NOT NULL,
                value      TEXT    NOT NULL,
                clock_json TEXT    NOT NULL,
                device     TEXT    NOT NULL,
                updated_ms INTEGER NOT NULL,
                PRIMARY KEY (category, key)
              );
              CREATE INDEX sync_records_category ON sync_records(category);
              CREATE TABLE sync_category_enableds (
                category TEXT    NOT NULL PRIMARY KEY,
                enabled  INTEGER NOT NULL
              );",
    },
    // M140 T3 (`docs/milestones/M140.md`): the durable
    // artifact ↔ worktree ↔ branch mapping — one row per applied
    // artifact, upserted on re-apply (INV-14 exactly-once: the same
    // artifact keeps one mapping row whose `head_sha`/`applied_ms`
    // advance together).
    Migration {
        version: 9,
        sql: "CREATE TABLE artifact_applies (
                artifact_id TEXT    PRIMARY KEY,
                repo        TEXT    NOT NULL,
                branch      TEXT    NOT NULL,
                worktree    TEXT    NOT NULL,
                base_sha    TEXT    NOT NULL,
                head_sha    TEXT    NOT NULL,
                mode        TEXT    NOT NULL,
                applied_ms  INTEGER NOT NULL
              );",
    },
    // M142 T2 (`docs/milestones/M142.md`): the review-result status —
    // one row per reviewed artifact, upserted on re-review (INV-14
    // exactly-once: the artifact carries one current review status whose
    // `status`/`reviewed_ms` advance together). The log rides the row
    // under the caller's cap (INV-13).
    Migration {
        version: 10,
        sql: "CREATE TABLE artifact_reviews (
                artifact_id    TEXT    PRIMARY KEY,
                status         TEXT    NOT NULL,
                summary        TEXT    NOT NULL,
                first_failure  TEXT,
                log            TEXT    NOT NULL,
                duration_ms    INTEGER NOT NULL,
                reviewed_ms    INTEGER NOT NULL
              );",
    },
    // M144 T1 (`docs/milestones/M144.md`): the provenance ledger — an
    // append-only audit trail (one row per artifact operation, INV-14
    // per operation). The row shape carries ids/shas/branches/paths
    // only, never file contents (A2); retention prunes by age (T3).
    Migration {
        version: 11,
        sql: "CREATE TABLE artifact_ledger (
                seq          INTEGER PRIMARY KEY AUTOINCREMENT,
                artifact_id  TEXT    NOT NULL,
                operation    TEXT    NOT NULL,
                detail       TEXT    NOT NULL,
                base_sha     TEXT    NOT NULL,
                result_sha   TEXT    NOT NULL,
                worktree     TEXT    NOT NULL,
                at_ms        INTEGER NOT NULL
              );
              CREATE INDEX artifact_ledger_artifact ON artifact_ledger(artifact_id, seq);
              CREATE INDEX artifact_ledger_age ON artifact_ledger(at_ms);",
    },
    // M195 T1 (`docs/milestones/M195.md`): the agent provenance ledger —
    // which agent produced which commit, keyed on the stable
    // `(artifact_id, patch_id)` identity so history rewrites re-link
    // instead of duplicating (T3, INV-14). Rows carry ids/shas/platform
    // labels/repo paths only — never prompt or response content (T2's
    // privacy-safe default, the M144 A2 discipline).
    Migration {
        version: 12,
        sql: "CREATE TABLE agent_provenance (
                artifact_id  TEXT    NOT NULL,
                commit_sha   TEXT    NOT NULL,
                patch_id     TEXT    NOT NULL,
                repo         TEXT    NOT NULL,
                platform     TEXT    NOT NULL,
                session_id   TEXT    NOT NULL,
                trailer      TEXT    NOT NULL,
                at_ms        INTEGER NOT NULL,
                PRIMARY KEY (artifact_id, patch_id)
              );
              CREATE INDEX agent_provenance_repo ON agent_provenance(repo, at_ms);
              CREATE INDEX agent_provenance_age ON agent_provenance(at_ms);",
    },
    // M149 T1 (`docs/milestones/M149.md`): the prompt-library index — one
    // row per Markdown document in the user's prompt folder, upserted by
    // name and pruned to the live scan (the folder stays the source of
    // truth; the index only mirrors it). Rows carry metadata and the
    // content hash only — never the prompt body (INV-13: the folder owns
    // the bytes).
    Migration {
        version: 13,
        sql: "CREATE TABLE prompt_library (
                name        TEXT    NOT NULL PRIMARY KEY,
                scope       TEXT    NOT NULL,
                path        TEXT    NOT NULL,
                description TEXT    NOT NULL,
                tags_json   TEXT    NOT NULL,
                sha256      TEXT    NOT NULL,
                updated_ms  INTEGER NOT NULL
              );",
    },
    // M116 T1 (`docs/milestones/M116.md`): the attention inbox — the
    // durable `AttentionItem{session, reason, since, state}` queue keyed by
    // the delivered alert's stable dedup id. Every transition rewrites the
    // same row (the resolved state persists, A1: handled items stay gone
    // across restarts); resolved rows age out on the daemon's retention
    // sweep, live rows never age here.
    Migration {
        version: 14,
        sql: "CREATE TABLE attention_items (
                id              TEXT    NOT NULL PRIMARY KEY,
                session_id      TEXT,
                reason          TEXT    NOT NULL,
                repo            TEXT    NOT NULL,
                browser         TEXT    NOT NULL,
                window_id       INTEGER NOT NULL,
                tab_id          INTEGER NOT NULL,
                title           TEXT    NOT NULL,
                since_ms        INTEGER NOT NULL,
                state           TEXT    NOT NULL,
                snooze_until_ms INTEGER NOT NULL,
                updated_ms      INTEGER NOT NULL
              );
              CREATE INDEX attention_items_state ON attention_items(state, since_ms);
              CREATE INDEX attention_items_age ON attention_items(updated_ms);",
    },
    // M152 T1 (`docs/milestones/M152.md`): the session notes and
    // bookmarks. Notes are the user's Markdown annotations anchored to
    // exactly one thing — a session id or a workspace (repo) label (A1:
    // they persist across restarts, so the rows are durable, never
    // memory-only); `links_json` carries the derived T2 commit/PR
    // metadata. Bookmarks are the T1 metadata-only addresses keyed by the
    // `(session, kind, target)` triple so re-bookmarking the same target
    // upserts in place (INV-14 exactly-once).
    Migration {
        version: 15,
        sql: "CREATE TABLE session_notes (
                id          TEXT    PRIMARY KEY,
                session_id  TEXT,
                repo        TEXT,
                body        TEXT    NOT NULL,
                links_json  TEXT    NOT NULL,
                created_ms  INTEGER NOT NULL,
                updated_ms  INTEGER NOT NULL
              );
              CREATE INDEX notes_session ON session_notes(session_id, updated_ms);
              CREATE INDEX notes_repo ON session_notes(repo, updated_ms);
              CREATE INDEX notes_age ON session_notes(updated_ms);
              CREATE TABLE session_bookmarks (
                id          TEXT    NOT NULL UNIQUE,
                session_id  TEXT    NOT NULL,
                kind        TEXT    NOT NULL,
                target      TEXT    NOT NULL,
                label       TEXT,
                created_ms  INTEGER NOT NULL,
                updated_ms  INTEGER NOT NULL,
                PRIMARY KEY (session_id, kind, target)
              );
              CREATE INDEX bookmarks_session ON session_bookmarks(session_id, updated_ms);",
    },
];

/// The newest schema version this build understands.
pub const LATEST_VERSION: i64 = match MIGRATIONS.last() {
    Some(migration) => migration.version,
    None => 0,
};

/// Applies every migration newer than the stored `user_version` and stamps
/// the final version. A database stamped beyond [`LATEST_VERSION`] is
/// refused (M12 A2: forward-only, never a downgrade).
///
/// # Errors
///
/// Returns an error when the version stamp cannot be read, the database is
/// from a newer build, or a migration fails (leaving the previous schema).
pub fn run_migrations(conn: &mut Connection) -> Result<i64> {
    let current: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .context("reading PRAGMA user_version")?;
    if current > LATEST_VERSION {
        // M29 T3: §9-corrected code — the downgrade guard is a state
        // conflict (`E4002`), not a dashboard-build failure (`E4001`).
        anyhow::bail!(anyhow::Error::new(
            braid_proto::error_codes::CodedError::new(
                braid_proto::error_codes::ErrorCode::StateConflict,
                format!(
                    "database schema v{current} is newer than this build's v{LATEST_VERSION}; refusing to downgrade"
                ),
            )
        ));
    }
    for migration in MIGRATIONS {
        if migration.version <= current {
            continue;
        }
        let tx = conn
            .transaction()
            .context("beginning schema migration transaction")?;
        tx.execute_batch(migration.sql)
            .with_context(|| format!("applying schema migration v{}", migration.version))?;
        tx.pragma_update(None, "user_version", migration.version)
            .with_context(|| format!("stamping schema v{}", migration.version))?;
        tx.commit().context("committing schema migration")?;
    }
    Ok(LATEST_VERSION)
}
