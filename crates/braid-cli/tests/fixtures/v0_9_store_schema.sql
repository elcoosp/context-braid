-- ContextBraid store schema exactly as the v0.9.0-beta.1 train shipped it
-- (all 15 migrations in order; tree 41276e39, where the store
-- sources are byte-identical to the version-bump commit 5e080365). Extracted
-- verbatim from crates/braid-store/src/migrations.rs by
-- scripts/extract_v09_schema.py — re-run that script if the ratchet test
-- (upgrade_from_v0_9.rs::v0_9_schema_is_the_current_schema) demands a bump.

-- v1 — as shipped at the v0.9.0-beta.1 release train (tree 41276e39).
CREATE TABLE settings (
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
              CREATE INDEX events_at ON events(at_ms);
-- v2 — as shipped at the v0.9.0-beta.1 release train (tree 41276e39).
CREATE TABLE repo_bindings_v2 (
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
              CREATE INDEX repo_bindings_updated ON repo_bindings(updated_ms);
-- v3 — as shipped at the v0.9.0-beta.1 release train (tree 41276e39).
CREATE TABLE project_groups (
                name       TEXT    PRIMARY KEY,
                document   TEXT    NOT NULL,
                updated_ms INTEGER NOT NULL
              );
-- v4 — as shipped at the v0.9.0-beta.1 release train (tree 41276e39).
CREATE TABLE agent_sessions (
                id              TEXT    PRIMARY KEY,
                document        TEXT    NOT NULL,
                last_activity_ms INTEGER NOT NULL,
                archived        INTEGER NOT NULL DEFAULT 0,
                updated_ms      INTEGER NOT NULL
              );
              CREATE INDEX agent_sessions_activity ON agent_sessions(last_activity_ms);
-- v5 — as shipped at the v0.9.0-beta.1 release train (tree 41276e39).
CREATE TABLE match_corrections (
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
              );
-- v6 — as shipped at the v0.9.0-beta.1 release train (tree 41276e39).
CREATE TABLE artifacts (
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
              DROP TABLE artifacts_stub;
-- v7 — as shipped at the v0.9.0-beta.1 release train (tree 41276e39).
CREATE TABLE handoff_links (
                source_session       TEXT    NOT NULL,
                target_session       TEXT    NOT NULL,
                handoff_artifact_id  TEXT,
                handoff_sha256       TEXT    NOT NULL,
                created_ms           INTEGER NOT NULL,
                PRIMARY KEY (source_session, target_session, handoff_sha256)
              );
              CREATE INDEX handoff_links_source ON handoff_links(source_session);
              CREATE INDEX handoff_links_target ON handoff_links(target_session);
-- v8 — as shipped at the v0.9.0-beta.1 release train (tree 41276e39).
CREATE TABLE sync_devices (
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
              );
-- v9 — as shipped at the v0.9.0-beta.1 release train (tree 41276e39).
CREATE TABLE artifact_applies (
                artifact_id TEXT    PRIMARY KEY,
                repo        TEXT    NOT NULL,
                branch      TEXT    NOT NULL,
                worktree    TEXT    NOT NULL,
                base_sha    TEXT    NOT NULL,
                head_sha    TEXT    NOT NULL,
                mode        TEXT    NOT NULL,
                applied_ms  INTEGER NOT NULL
              );
-- v10 — as shipped at the v0.9.0-beta.1 release train (tree 41276e39).
CREATE TABLE artifact_reviews (
                artifact_id    TEXT    PRIMARY KEY,
                status         TEXT    NOT NULL,
                summary        TEXT    NOT NULL,
                first_failure  TEXT,
                log            TEXT    NOT NULL,
                duration_ms    INTEGER NOT NULL,
                reviewed_ms    INTEGER NOT NULL
              );
-- v11 — as shipped at the v0.9.0-beta.1 release train (tree 41276e39).
CREATE TABLE artifact_ledger (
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
              CREATE INDEX artifact_ledger_age ON artifact_ledger(at_ms);
-- v12 — as shipped at the v0.9.0-beta.1 release train (tree 41276e39).
CREATE TABLE agent_provenance (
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
              CREATE INDEX agent_provenance_age ON agent_provenance(at_ms);
-- v13 — as shipped at the v0.9.0-beta.1 release train (tree 41276e39).
CREATE TABLE prompt_library (
                name        TEXT    NOT NULL PRIMARY KEY,
                scope       TEXT    NOT NULL,
                path        TEXT    NOT NULL,
                description TEXT    NOT NULL,
                tags_json   TEXT    NOT NULL,
                sha256      TEXT    NOT NULL,
                updated_ms  INTEGER NOT NULL
              );
-- v14 — as shipped at the v0.9.0-beta.1 release train (tree 41276e39).
CREATE TABLE attention_items (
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
              CREATE INDEX attention_items_age ON attention_items(updated_ms);
-- v15 — as shipped at the v0.9.0-beta.1 release train (tree 41276e39).
CREATE TABLE session_notes (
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
              CREATE INDEX bookmarks_session ON session_bookmarks(session_id, updated_ms);
