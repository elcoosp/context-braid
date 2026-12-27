//! The [`BraidStore`] trait implementation for [`SqliteStore`] — moved
//! verbatim out of `sqlite.rs` by the M131 work so both files stay under
//! the 600-line source budget (`braid-model/tests/source_file_budget.rs`)
//! — with the M131 artifact arms (`docs/milestones/M131.md`) appended.
//! The single-writer transaction convention and the method semantics are
//! unchanged.

use crate::sqlite::SqliteStore;
use crate::sqlite_artifacts::{
    artifact, artifact_apply, artifact_review, delete_artifact, handoff_links_for_session,
    ledger_entries, list_artifacts, provenance_entries, provenance_patch_ids, prune_ledger,
    record_artifact, record_artifact_apply, record_artifact_review, record_handoff_link,
    record_ledger_entry, record_provenance, relink_provenance, set_artifact_state,
};
use crate::sqlite_notes::{
    bookmarks_for_session, delete_bookmark, delete_note, note_by_id, notes_for_repo,
    notes_for_session, search_notes, upsert_bookmark, upsert_note,
};
use crate::sqlite_ops::{
    apply_binding_upsert, apply_op, attention_items, prompt_index, prune_attention,
    sync_prompt_index,
};
use crate::sqlite_sync as sync_sql;
use crate::store::{
    BindingKey, BraidStore, ProvenancePatchId, ProvenanceQuery, ProvenanceRelink, RepoBinding,
    StoredAlias, StoredArtifact, StoredArtifactApply, StoredArtifactReview, StoredAttentionItem,
    StoredCorrection, StoredEvent, StoredHandoffLink, StoredLedgerEntry, StoredNotification,
    StoredProjectGroup, StoredPromptIndex, StoredProvenance, StoredSessionBookmark,
    StoredSessionNote, StoredSessionRecord, StoredSyncDevice, StoredSyncRecord, WipeCounts,
    WriteOp,
};
use anyhow::{Context, Result};
use rusqlite::Connection;

impl BraidStore for SqliteStore {
    fn get_setting(&self, key: &str) -> Result<Option<String>> {
        self.read(|conn| {
            let row: Option<String> = conn
                .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                    row.get(0)
                })
                .map(Some)
                .or_else(|err| match err {
                    rusqlite::Error::QueryReturnedNoRows => Ok(None),
                    other => Err(other),
                })
                .context("reading setting")?;
            Ok(row)
        })
    }

    fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [key, value],
            )
            .context("upserting setting")?;
            Ok(())
        })
    }

    fn delete_setting(&self, key: &str) -> Result<()> {
        self.write(|tx| {
            tx.execute("DELETE FROM settings WHERE key = ?1", [key])
                .context("deleting setting")?;
            Ok(())
        })
    }

    fn set_mute(&self, repo: &str, until_ms: u64) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "INSERT INTO mutes (repo, muted_until_ms) VALUES (?1, ?2)
                 ON CONFLICT(repo) DO UPDATE SET muted_until_ms = excluded.muted_until_ms",
                rusqlite::params![repo, i64::try_from(until_ms).unwrap_or(i64::MAX)],
            )
            .context("upserting mute")?;
            Ok(())
        })
    }

    fn clear_mute(&self, repo: &str) -> Result<()> {
        self.write(|tx| {
            tx.execute("DELETE FROM mutes WHERE repo = ?1", [repo])
                .context("clearing mute")?;
            Ok(())
        })
    }

    fn active_mutes(&self, now_ms: u64) -> Result<Vec<(String, u64)>> {
        self.read(|conn| {
            let mut statement = conn
                .prepare("SELECT repo, muted_until_ms FROM mutes WHERE muted_until_ms > ?1 ORDER BY repo")
                .context("preparing active mutes query")?;
            let rows = statement
                .query_map([i64::try_from(now_ms).unwrap_or(i64::MAX)], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
                    ))
                })
                .context("querying active mutes")?
                .collect::<std::result::Result<Vec<_>, _>>()
                .context("reading active mutes")?;
            Ok(rows)
        })
    }

    fn record_event(&self, kind: &str, subject: &str, at_ms: u64) -> Result<i64> {
        self.write(|tx| {
            tx.execute(
                "INSERT INTO events (kind, subject, at_ms) VALUES (?1, ?2, ?3)",
                rusqlite::params![kind, subject, i64::try_from(at_ms).unwrap_or(i64::MAX)],
            )
            .context("recording event")?;
            Ok(tx.last_insert_rowid())
        })
    }

    fn events_after(&self, after_seq: i64, limit: usize) -> Result<Vec<StoredEvent>> {
        self.read(|conn| {
            let mut statement = conn
                .prepare(
                    "SELECT id, kind, subject, at_ms FROM events WHERE id > ?1 \
                     ORDER BY id ASC LIMIT ?2",
                )
                .context("preparing events-after query")?;
            let rows = statement
                .query_map(
                    rusqlite::params![after_seq, i64::try_from(limit).unwrap_or(i64::MAX)],
                    |row| {
                        Ok(StoredEvent {
                            id: row.get(0)?,
                            kind: row.get(1)?,
                            subject: row.get(2)?,
                            at_ms: u64::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
                        })
                    },
                )
                .context("querying events after cursor")?
                .collect::<std::result::Result<Vec<_>, _>>()
                .context("reading events after cursor")?;
            Ok(rows)
        })
    }

    fn recent_events(&self, limit: usize) -> Result<Vec<StoredEvent>> {
        self.read(|conn| {
            let mut statement = conn
                .prepare("SELECT id, kind, subject, at_ms FROM events ORDER BY id DESC LIMIT ?1")
                .context("preparing recent events query")?;
            let rows = statement
                .query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |row| {
                    Ok(StoredEvent {
                        id: row.get(0)?,
                        kind: row.get(1)?,
                        subject: row.get(2)?,
                        at_ms: u64::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
                    })
                })
                .context("querying recent events")?
                .collect::<std::result::Result<Vec<_>, _>>()
                .context("reading recent events")?;
            Ok(rows)
        })
    }

    fn prune_events(&self, older_than_ms: u64, now_ms: u64) -> Result<usize> {
        let cutoff = now_ms.saturating_sub(older_than_ms);
        self.write(|tx| {
            let pruned = tx
                .execute(
                    "DELETE FROM events WHERE at_ms < ?1",
                    [i64::try_from(cutoff).unwrap_or(i64::MAX)],
                )
                .context("pruning events")?;
            Ok(pruned)
        })
    }

    fn write_batch(&self, ops: &[WriteOp]) -> Result<usize> {
        self.write(|tx| {
            for op in ops {
                apply_op(tx, op)?;
            }
            Ok(ops.len())
        })
    }

    fn remember_binding(&self, binding: &RepoBinding) -> Result<()> {
        self.write(|tx| {
            apply_binding_upsert(tx, binding)?;
            Ok(())
        })
    }

    fn forget_binding(&self, key: &BindingKey) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "DELETE FROM repo_bindings WHERE browser = ?1 AND profile = ?2
                   AND window_id = ?3 AND tab_id = ?4 AND session_epoch = ?5",
                rusqlite::params![
                    key.browser,
                    key.profile,
                    key.window_id,
                    key.tab_id,
                    i64::try_from(key.session_epoch).unwrap_or(i64::MAX),
                ],
            )
            .context("forgetting binding")?;
            Ok(())
        })
    }

    fn forget_browser_bindings(
        &self,
        browser: &str,
        profile: &str,
        before_epoch: u64,
    ) -> Result<usize> {
        self.write(|tx| {
            let purged = tx
                .execute(
                    "DELETE FROM repo_bindings WHERE browser = ?1 AND profile = ?2
                       AND session_epoch < ?3",
                    rusqlite::params![
                        browser,
                        profile,
                        i64::try_from(before_epoch).unwrap_or(i64::MAX)
                    ],
                )
                .context("forgetting browser bindings")?;
            Ok(purged)
        })
    }

    fn recent_bindings(&self, limit: usize) -> Result<Vec<RepoBinding>> {
        self.read(|conn| {
            let mut statement = conn
                .prepare(
                    "SELECT browser, profile, window_id, tab_id, session_epoch, repo, updated_ms
                     FROM repo_bindings ORDER BY updated_ms DESC LIMIT ?1",
                )
                .context("preparing recent bindings query")?;
            let rows = statement
                .query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |row| {
                    Ok(RepoBinding {
                        key: BindingKey {
                            browser: row.get(0)?,
                            profile: row.get(1)?,
                            window_id: row.get(2)?,
                            tab_id: row.get(3)?,
                            session_epoch: u64::try_from(row.get::<_, i64>(4)?).unwrap_or(0),
                        },
                        repo: row.get(5)?,
                        updated_ms: u64::try_from(row.get::<_, i64>(6)?).unwrap_or(0),
                    })
                })
                .context("querying recent bindings")?
                .collect::<std::result::Result<Vec<_>, _>>()
                .context("reading recent bindings")?;
            Ok(rows)
        })
    }

    fn prune_bindings(&self, older_than_ms: u64, now_ms: u64) -> Result<usize> {
        let cutoff = now_ms.saturating_sub(older_than_ms);
        self.write(|tx| {
            let pruned = tx
                .execute(
                    "DELETE FROM repo_bindings WHERE updated_ms < ?1",
                    [i64::try_from(cutoff).unwrap_or(i64::MAX)],
                )
                .context("pruning bindings")?;
            Ok(pruned)
        })
    }

    fn record_notification(&self, dedup_key: &str, kind: i64, at_ms: u64) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "INSERT INTO notifications (dedup_key, kind, at_ms) VALUES (?1, ?2, ?3)
                 ON CONFLICT(dedup_key) DO NOTHING",
                rusqlite::params![dedup_key, kind, i64::try_from(at_ms).unwrap_or(i64::MAX)],
            )
            .context("recording notification dedup id")?;
            Ok(())
        })
    }

    fn recent_notifications(&self, limit: usize) -> Result<Vec<StoredNotification>> {
        self.read(|conn| {
            let mut statement = conn
                .prepare(
                    "SELECT dedup_key, kind, at_ms FROM notifications
                     ORDER BY at_ms DESC LIMIT ?1",
                )
                .context("preparing recent notifications query")?;
            let rows = statement
                .query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |row| {
                    Ok(StoredNotification {
                        dedup_key: row.get(0)?,
                        kind: row.get(1)?,
                        at_ms: u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
                    })
                })
                .context("querying recent notifications")?
                .collect::<std::result::Result<Vec<_>, _>>()
                .context("reading recent notifications")?;
            Ok(rows)
        })
    }

    fn prune_notifications(&self, older_than_ms: u64, now_ms: u64) -> Result<usize> {
        let cutoff = now_ms.saturating_sub(older_than_ms);
        self.write(|tx| {
            let pruned = tx
                .execute(
                    "DELETE FROM notifications WHERE at_ms < ?1",
                    [i64::try_from(cutoff).unwrap_or(i64::MAX)],
                )
                .context("pruning notifications")?;
            Ok(pruned)
        })
    }

    fn recent_attention_items(&self, limit: usize) -> Result<Vec<StoredAttentionItem>> {
        self.read(|conn| attention_items(conn, limit))
    }

    fn prune_attention(&self, older_than_ms: u64, now_ms: u64) -> Result<usize> {
        self.write(|tx| prune_attention(tx, older_than_ms, now_ms))
    }

    fn project_groups(&self) -> Result<Vec<StoredProjectGroup>> {
        self.read(|conn| {
            let mut statement = conn
                .prepare("SELECT name, document, updated_ms FROM project_groups ORDER BY name")
                .context("preparing project groups query")?;
            let rows = statement
                .query_map([], |row| {
                    Ok(StoredProjectGroup {
                        name: row.get(0)?,
                        document: row.get(1)?,
                        updated_ms: u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
                    })
                })
                .context("querying project groups")?
                .collect::<std::result::Result<Vec<_>, _>>()
                .context("reading project groups")?;
            Ok(rows)
        })
    }

    fn match_corrections(&self) -> Result<Vec<StoredCorrection>> {
        self.read(|conn| {
            let mut statement = conn
                .prepare(
                    "SELECT platform, conversation_id, action, updated_ms FROM match_corrections
                     ORDER BY updated_ms",
                )
                .context("preparing match corrections query")?;
            let rows = statement
                .query_map([], |row| {
                    Ok(StoredCorrection {
                        platform: row.get(0)?,
                        conversation_id: row.get(1)?,
                        action: row.get(2)?,
                        updated_ms: u64::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
                    })
                })
                .context("querying match corrections")?
                .collect::<std::result::Result<Vec<_>, _>>()
                .context("reading match corrections")?;
            Ok(rows)
        })
    }

    fn learned_aliases(&self) -> Result<Vec<StoredAlias>> {
        self.read(|conn| {
            let mut statement = conn
                .prepare(
                    "SELECT alias, repo, weight, updated_ms FROM learned_aliases ORDER BY alias",
                )
                .context("preparing learned aliases query")?;
            let rows = statement
                .query_map([], |row| {
                    Ok(StoredAlias {
                        alias: row.get(0)?,
                        repo: row.get(1)?,
                        weight: row.get(2)?,
                        updated_ms: u64::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
                    })
                })
                .context("querying learned aliases")?
                .collect::<std::result::Result<Vec<_>, _>>()
                .context("reading learned aliases")?;
            Ok(rows)
        })
    }

    fn recent_sessions(&self, limit: usize) -> Result<Vec<StoredSessionRecord>> {
        self.read(|conn| {
            let mut statement = conn
                .prepare(
                    "SELECT id, document, last_activity_ms, archived FROM agent_sessions
                     ORDER BY last_activity_ms DESC LIMIT ?1",
                )
                .context("preparing recent sessions query")?;
            let rows = statement
                .query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |row| {
                    Ok(StoredSessionRecord {
                        id: row.get(0)?,
                        document: row.get(1)?,
                        last_activity_ms: u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
                        archived: row.get::<_, i64>(3)? != 0,
                    })
                })
                .context("querying recent sessions")?
                .collect::<std::result::Result<Vec<_>, _>>()
                .context("reading recent sessions")?;
            Ok(rows)
        })
    }

    fn prune_sessions(&self, older_than_ms: u64, now_ms: u64) -> Result<usize> {
        let cutoff = now_ms.saturating_sub(older_than_ms);
        self.write(|tx| {
            let pruned = tx
                .execute(
                    "DELETE FROM agent_sessions WHERE archived = 0 AND last_activity_ms < ?1",
                    [i64::try_from(cutoff).unwrap_or(i64::MAX)],
                )
                .context("pruning sessions")?;
            Ok(pruned)
        })
    }

    /// Upserts one artifact row (M131 T3; id = `compose_artifact_id`, so
    /// re-ingesting the same capture reuses the row — INV-14).
    fn record_artifact(&self, artifact: &StoredArtifact) -> Result<bool> {
        self.write(|tx| record_artifact(tx, artifact))
    }

    /// Reads one artifact row by id (M131 T3 `get`).
    fn artifact(&self, id: &str) -> Result<Option<StoredArtifact>> {
        self.read(|conn| artifact(conn, id))
    }

    /// Lists up to `limit` most recently created artifacts, newest first
    /// (M131 T3 `list`).
    fn list_artifacts(&self, limit: usize) -> Result<Vec<StoredArtifact>> {
        self.read(|conn| list_artifacts(conn, limit))
    }

    /// Moves one artifact's state forward (M131 T3) and stamps the
    /// retention time.
    fn set_artifact_state(&self, id: &str, state: &str, updated_ms: u64) -> Result<bool> {
        self.write(|tx| set_artifact_state(tx, id, state, updated_ms))
    }

    /// Deletes one artifact row (M131 T2 retention; the CAS blob delete
    /// rides the service, which checks remaining references first).
    fn delete_artifact(&self, id: &str) -> Result<bool> {
        self.write(|tx| delete_artifact(tx, id))
    }

    /// Records the apply mapping (M140 T3), upserted on `artifact_id`
    /// (INV-14 exactly-once).
    fn record_artifact_apply(&self, apply: &StoredArtifactApply) -> Result<bool> {
        self.write(|tx| record_artifact_apply(tx, apply))
    }

    /// Reads the apply mapping (M140 T3); `None` until applied.
    fn artifact_apply(&self, artifact_id: &str) -> Result<Option<StoredArtifactApply>> {
        self.read(|conn| artifact_apply(conn, artifact_id))
    }

    /// Records the review result (M142 T2), upserted on `artifact_id`
    /// (INV-14 exactly-once).
    fn record_artifact_review(&self, review: &StoredArtifactReview) -> Result<bool> {
        self.write(|tx| record_artifact_review(tx, review))
    }

    /// Reads the latest review (M142 T2); `None` until reviewed.
    fn artifact_review(&self, artifact_id: &str) -> Result<Option<StoredArtifactReview>> {
        self.read(|conn| artifact_review(conn, artifact_id))
    }

    /// Appends one ledger entry (M144 T1).
    fn record_ledger_entry(&self, entry: &StoredLedgerEntry) -> Result<()> {
        self.write(|tx| record_ledger_entry(tx, entry))
    }

    /// Reads the newest ledger entries (M144 T2), newest first.
    fn ledger_entries(&self, limit: usize) -> Result<Vec<StoredLedgerEntry>> {
        self.read(|conn| ledger_entries(conn, limit))
    }

    /// Prunes ledger entries past the retention horizon (M144 T3).
    fn prune_ledger(&self, older_than_ms: u64, now_ms: u64) -> Result<usize> {
        self.write(|tx| prune_ledger(tx, older_than_ms, now_ms))
    }

    /// Upserts one agent-provenance row (M195 T1) on the stable
    /// `(artifact_id, patch_id)` identity (INV-14).
    fn record_provenance(&self, entry: &StoredProvenance) -> Result<()> {
        self.write(|tx| record_provenance(tx, entry))
    }

    /// Reads the matching provenance rows, newest first (M195 T1).
    fn provenance_entries(&self, query: &ProvenanceQuery) -> Result<Vec<StoredProvenance>> {
        self.read(|conn| provenance_entries(conn, query))
    }

    /// Reads every row's patch-id identity (M195 T3's rebuild input).
    fn provenance_patch_ids(&self) -> Result<Vec<ProvenancePatchId>> {
        self.read(provenance_patch_ids)
    }

    /// Re-links rows to their rewritten commits (M195 T3).
    fn relink_provenance(&self, updates: &[ProvenanceRelink]) -> Result<usize> {
        self.write(|tx| relink_provenance(tx, updates))
    }

    /// Records one hand-off link (M150 T3); idempotent on the
    /// `(source, target, sha256)` triple (INV-14).
    fn record_handoff_link(&self, link: &StoredHandoffLink) -> Result<bool> {
        self.write(|tx| record_handoff_link(tx, link))
    }

    /// Lists hand-off links visible from `session_id` (M150 T3 A2: both
    /// endpoints), newest first.
    fn handoff_links_for_session(&self, session_id: &str) -> Result<Vec<StoredHandoffLink>> {
        self.read(|conn| handoff_links_for_session(conn, session_id))
    }

    /// Upserts one session note (M152 T1); the id is the primary key, so
    /// an edit rewrites the row in place.
    fn upsert_note(&self, note: &StoredSessionNote) -> Result<bool> {
        self.write(|tx| upsert_note(tx, note))
    }

    /// Reads one session note by id (M152 T3's honest single-document
    /// read); `None` when the id is unknown.
    fn note(&self, id: &str) -> Result<Option<StoredSessionNote>> {
        self.read(|conn| note_by_id(conn, id))
    }

    /// Deletes one session note (M152 T3); `false` when the id is unknown.
    fn delete_note(&self, id: &str) -> Result<bool> {
        self.write(|tx| delete_note(tx, id))
    }

    /// Lists the notes anchored to one session (M152 T1), newest first.
    fn notes_for_session(&self, session_id: &str, limit: usize) -> Result<Vec<StoredSessionNote>> {
        self.read(|conn| notes_for_session(conn, session_id, limit))
    }

    /// Lists the notes anchored to one workspace label (M152 T1), newest
    /// first.
    fn notes_for_repo(&self, repo: &str, limit: usize) -> Result<Vec<StoredSessionNote>> {
        self.read(|conn| notes_for_repo(conn, repo, limit))
    }

    /// Searches the note bodies (M152 A1), newest first, bounded.
    fn search_notes(&self, query: &str, limit: usize) -> Result<Vec<StoredSessionNote>> {
        self.read(|conn| search_notes(conn, query, limit))
    }

    /// Upserts one session bookmark (M152 T1); the
    /// `(session, kind, target)` triple is the primary key (INV-14).
    fn upsert_bookmark(&self, bookmark: &StoredSessionBookmark) -> Result<bool> {
        self.write(|tx| upsert_bookmark(tx, bookmark))
    }

    /// Deletes one session bookmark (the un-bookmark action).
    fn delete_bookmark(&self, id: &str) -> Result<bool> {
        self.write(|tx| delete_bookmark(tx, id))
    }

    /// Lists the bookmarks of one session (M152 T1), newest first.
    fn bookmarks_for_session(
        &self,
        session_id: &str,
        limit: usize,
    ) -> Result<Vec<StoredSessionBookmark>> {
        self.read(|conn| bookmarks_for_session(conn, session_id, limit))
    }

    /// Mirrors one prompt-library scan into the index (M149 T1): upsert
    /// + prune in one write transaction, live row count returned.
    fn sync_prompt_index(&self, rows: &[StoredPromptIndex]) -> Result<usize> {
        self.write(|tx| sync_prompt_index(tx, rows))
    }

    /// Lists the prompt-library index rows (M149 T1/T2), name-ordered.
    fn prompt_index(&self) -> Result<Vec<StoredPromptIndex>> {
        self.read(prompt_index)
    }

    fn save_sync_record(&self, record: &StoredSyncRecord) -> Result<()> {
        self.write(|conn| sync_sql::save_sync_record(conn, record))
    }

    fn load_sync_records(&self) -> Result<Vec<StoredSyncRecord>> {
        self.read(sync_sql::load_sync_records)
    }

    fn remember_sync_device(&self, device: &StoredSyncDevice) -> Result<()> {
        self.write(|conn| sync_sql::remember_sync_device(conn, device))
    }

    fn list_sync_devices(&self) -> Result<Vec<StoredSyncDevice>> {
        self.read(sync_sql::list_sync_devices)
    }

    fn revoke_sync_device(&self, device_id: &str, revoked_at_ms: u64) -> Result<bool> {
        self.write(|conn| sync_sql::revoke_sync_device(conn, device_id, revoked_at_ms))
    }

    fn set_sync_category_enabled(&self, category: &str, enabled: bool) -> Result<()> {
        self.write(|conn| sync_sql::set_sync_category_enabled(conn, category, enabled))
    }

    fn sync_category_enableds(&self) -> Result<Vec<(String, bool)>> {
        self.read(sync_sql::sync_category_enableds)
    }

    /// M163 T3 (the delete-all receipt): one transaction clears every
    /// collected-data category; the configuration rows (settings, mutes,
    /// repo bindings, project groups, sync devices/toggles) survive. The
    /// CAS blobs and the log/chart files are the caller's wipe.
    fn wipe_user_data(&self) -> Result<WipeCounts> {
        self.write(wipe_user_data)
    }
}

/// The one-transaction delete-all (M163 T3): every collected-data
/// category is cleared and counted; the configuration rows (settings,
/// mutes, repo bindings, project groups, sync devices/toggles) survive.
/// The CAS blobs and the log/chart files are the caller's wipe.
fn wipe_user_data(conn: &Connection) -> Result<WipeCounts> {
    let mut counts = WipeCounts::default();
    wipe(
        conn,
        &mut counts.events,
        "DELETE FROM events",
        "wiping events",
    )?;
    wipe(
        conn,
        &mut counts.notifications,
        "DELETE FROM notifications",
        "wiping notifications",
    )?;
    // The v1 `sessions` registry rows join the agent-session wipe.
    let legacy_sessions = conn
        .execute("DELETE FROM sessions", [])
        .context("wiping sessions")?;
    wipe(
        conn,
        &mut counts.sessions,
        "DELETE FROM agent_sessions",
        "wiping agent sessions",
    )?;
    counts.sessions = counts
        .sessions
        .saturating_add(u64::try_from(legacy_sessions).unwrap_or(u64::MAX));
    wipe(
        conn,
        &mut counts.attention_items,
        "DELETE FROM attention_items",
        "wiping attention items",
    )?;
    wipe(
        conn,
        &mut counts.corrections,
        "DELETE FROM match_corrections",
        "wiping match corrections",
    )?;
    wipe(
        conn,
        &mut counts.aliases,
        "DELETE FROM learned_aliases",
        "wiping learned aliases",
    )?;
    wipe(
        conn,
        &mut counts.artifacts,
        "DELETE FROM artifacts",
        "wiping artifacts",
    )?;
    wipe(
        conn,
        &mut counts.artifact_applies,
        "DELETE FROM artifact_applies",
        "wiping artifact applies",
    )?;
    wipe(
        conn,
        &mut counts.artifact_reviews,
        "DELETE FROM artifact_reviews",
        "wiping artifact reviews",
    )?;
    wipe(
        conn,
        &mut counts.ledger_entries,
        "DELETE FROM artifact_ledger",
        "wiping the undo ledger",
    )?;
    wipe(
        conn,
        &mut counts.handoff_links,
        "DELETE FROM handoff_links",
        "wiping hand-off links",
    )?;
    wipe(
        conn,
        &mut counts.notes,
        "DELETE FROM session_notes",
        "wiping notes",
    )?;
    wipe(
        conn,
        &mut counts.bookmarks,
        "DELETE FROM session_bookmarks",
        "wiping bookmarks",
    )?;
    wipe(
        conn,
        &mut counts.prompt_index,
        "DELETE FROM prompt_library",
        "wiping the prompt-library index",
    )?;
    wipe(
        conn,
        &mut counts.sync_records,
        "DELETE FROM sync_records",
        "wiping sync records",
    )?;
    wipe(
        conn,
        &mut counts.provenance,
        "DELETE FROM agent_provenance",
        "wiping agent provenance",
    )?;
    Ok(counts)
}

/// Deletes every row of one static table and records the count (the
/// delete-all receipt).
fn wipe(conn: &Connection, count: &mut u64, sql: &'static str, what: &'static str) -> Result<()> {
    let rows = conn.execute(sql, []).context(what)?;
    *count = u64::try_from(rows).unwrap_or(u64::MAX);
    Ok(())
}
