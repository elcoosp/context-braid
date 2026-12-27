//! The in-memory [`BraidStore`] implementation (M12 T3): same semantics as
//! the SQLite store, for tests and doctor tooling — no disk, no WAL.

use crate::store::{
    BindingKey, BraidStore, ProvenancePatchId, ProvenanceQuery, ProvenanceRelink, RepoBinding,
    StoredAlias, StoredArtifact, StoredArtifactApply, StoredArtifactReview, StoredAttentionItem,
    StoredCorrection, StoredEvent, StoredHandoffLink, StoredLedgerEntry, StoredNotification,
    StoredProjectGroup, StoredPromptIndex, StoredProvenance, StoredSessionBookmark,
    StoredSessionNote, StoredSessionRecord, StoredSyncDevice, StoredSyncRecord, WipeCounts,
    WriteOp,
};
use anyhow::Result;
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

#[derive(Default)]
struct MemoryState {
    settings: HashMap<String, String>,
    mutes: HashMap<String, u64>,
    events: Vec<StoredEvent>,
    next_event_id: i64,
    bindings: HashMap<BindingKey, (String, u64)>,
    notifications: HashMap<String, (i64, u64)>,
    /// M116 T1: the attention items keyed by the delivered alert's stable
    /// id (every transition rewrites the same row, INV-14).
    attention_items: BTreeMap<String, StoredAttentionItem>,
    project_groups: BTreeMap<String, StoredProjectGroup>,
    sessions: BTreeMap<String, StoredSessionRecord>,
    corrections: BTreeMap<(String, String), StoredCorrection>,
    aliases: BTreeMap<String, StoredAlias>,
    artifacts: BTreeMap<String, StoredArtifact>,
    /// M140 T3: the artifact ↔ worktree ↔ branch apply mappings.
    artifact_applies: BTreeMap<String, StoredArtifactApply>,
    /// M142 T2: the artifact review results (the current status per
    /// artifact — a re-review advances the same row, INV-14).
    artifact_reviews: BTreeMap<String, StoredArtifactReview>,
    /// M144 T1: the append-only provenance ledger (insertion order =
    /// seq order; the query reads the tail backwards).
    ledger: Vec<StoredLedgerEntry>,
    /// M195 T1: the agent provenance rows, keyed on the stable
    /// `(artifact_id, patch_id)` identity (INV-14 upserts).
    provenance: BTreeMap<(String, String), StoredProvenance>,
    handoff_links: Vec<StoredHandoffLink>,
    /// M152 T1: the session notes (the `session_notes` table's mirror).
    notes: Vec<StoredSessionNote>,
    /// M152 T1: the session bookmarks (the `session_bookmarks` mirror).
    bookmarks: Vec<StoredSessionBookmark>,
    /// M149 T1: the prompt-library index mirror (the folder is the
    /// source of truth; the rows carry metadata only).
    prompt_index: Vec<StoredPromptIndex>,
    /// M207: the sync trust registry (device id → row).
    sync_devices: HashMap<String, StoredSyncDevice>,
    /// M207: the replicated records ((category, key) → row).
    sync_records: HashMap<(String, String), StoredSyncRecord>,
    /// M207: the per-category toggles (absent = enabled).
    sync_category_toggles: HashMap<String, bool>,
}

/// Thread-safe in-memory store.
pub struct InMemoryStore {
    state: Mutex<MemoryState>,
}

impl InMemoryStore {
    /// Creates an empty store.
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: Mutex::new(MemoryState::default()),
        }
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, MemoryState>> {
        self.state
            .lock()
            .map_err(|_| anyhow::anyhow!("in-memory store state poisoned"))
    }
}

impl Default for InMemoryStore {
    fn default() -> Self {
        Self::new()
    }
}

impl BraidStore for InMemoryStore {
    fn get_setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self.lock()?.settings.get(key).cloned())
    }

    fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.lock()?
            .settings
            .insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn delete_setting(&self, key: &str) -> Result<()> {
        self.lock()?.settings.remove(key);
        Ok(())
    }

    fn set_mute(&self, repo: &str, until_ms: u64) -> Result<()> {
        self.lock()?.mutes.insert(repo.to_string(), until_ms);
        Ok(())
    }

    fn clear_mute(&self, repo: &str) -> Result<()> {
        self.lock()?.mutes.remove(repo);
        Ok(())
    }

    fn active_mutes(&self, now_ms: u64) -> Result<Vec<(String, u64)>> {
        let mut state = self.lock()?;
        state.mutes.retain(|_, until| *until > now_ms);
        let mut rows: Vec<(String, u64)> = state
            .mutes
            .iter()
            .map(|(repo, until)| (repo.clone(), *until))
            .collect();
        rows.sort();
        Ok(rows)
    }

    fn record_event(&self, kind: &str, subject: &str, at_ms: u64) -> Result<i64> {
        let mut state = self.lock()?;
        let id = state.next_event_id;
        state.next_event_id = state.next_event_id.saturating_add(1);
        state.events.push(StoredEvent {
            id,
            kind: kind.to_string(),
            subject: subject.to_string(),
            at_ms,
        });
        Ok(id)
    }

    fn events_after(&self, after_seq: i64, limit: usize) -> Result<Vec<StoredEvent>> {
        let state = self.lock()?;
        let mut events: Vec<StoredEvent> = state
            .events
            .iter()
            .filter(|event| event.id > after_seq)
            .cloned()
            .collect();
        events.sort_by_key(|event| event.id);
        events.truncate(limit);
        Ok(events)
    }

    fn recent_events(&self, limit: usize) -> Result<Vec<StoredEvent>> {
        let state = self.lock()?;
        let mut events = state.events.clone();
        events.sort_by_key(|event| std::cmp::Reverse(event.id));
        events.truncate(limit);
        Ok(events)
    }

    fn prune_events(&self, older_than_ms: u64, now_ms: u64) -> Result<usize> {
        let cutoff = now_ms.saturating_sub(older_than_ms);
        let mut state = self.lock()?;
        let before = state.events.len();
        state.events.retain(|event| event.at_ms >= cutoff);
        Ok(before - state.events.len())
    }

    fn remember_binding(&self, binding: &RepoBinding) -> Result<()> {
        self.lock()?.bindings.insert(
            binding.key.clone(),
            (binding.repo.clone(), binding.updated_ms),
        );
        Ok(())
    }

    fn forget_binding(&self, key: &BindingKey) -> Result<()> {
        self.lock()?.bindings.remove(key);
        Ok(())
    }

    fn forget_browser_bindings(
        &self,
        browser: &str,
        profile: &str,
        before_epoch: u64,
    ) -> Result<usize> {
        let mut state = self.lock()?;
        let before = state.bindings.len();
        state.bindings.retain(|key, _| {
            key.browser != browser || key.profile != profile || key.session_epoch >= before_epoch
        });
        Ok(before - state.bindings.len())
    }

    fn recent_bindings(&self, limit: usize) -> Result<Vec<RepoBinding>> {
        let state = self.lock()?;
        let mut rows: Vec<RepoBinding> = state
            .bindings
            .iter()
            .map(|(key, (repo, updated_ms))| RepoBinding {
                key: key.clone(),
                repo: repo.clone(),
                updated_ms: *updated_ms,
            })
            .collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.updated_ms));
        rows.truncate(limit);
        Ok(rows)
    }

    fn prune_bindings(&self, older_than_ms: u64, now_ms: u64) -> Result<usize> {
        let cutoff = now_ms.saturating_sub(older_than_ms);
        let mut state = self.lock()?;
        let before = state.bindings.len();
        state
            .bindings
            .retain(|_, (_, updated_ms)| *updated_ms >= cutoff);
        Ok(before - state.bindings.len())
    }

    fn record_notification(&self, dedup_key: &str, kind: i64, at_ms: u64) -> Result<()> {
        self.lock()?
            .notifications
            .entry(dedup_key.to_string())
            .or_insert((kind, at_ms));
        Ok(())
    }

    fn recent_notifications(&self, limit: usize) -> Result<Vec<StoredNotification>> {
        let state = self.lock()?;
        let mut rows: Vec<StoredNotification> = state
            .notifications
            .iter()
            .map(|(dedup_key, (kind, at_ms))| StoredNotification {
                dedup_key: dedup_key.clone(),
                kind: *kind,
                at_ms: *at_ms,
            })
            .collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.at_ms));
        rows.truncate(limit);
        Ok(rows)
    }

    fn prune_notifications(&self, older_than_ms: u64, now_ms: u64) -> Result<usize> {
        let cutoff = now_ms.saturating_sub(older_than_ms);
        let mut state = self.lock()?;
        let before = state.notifications.len();
        state.notifications.retain(|_, (_, at_ms)| *at_ms >= cutoff);
        Ok(before - state.notifications.len())
    }

    fn recent_attention_items(&self, limit: usize) -> Result<Vec<StoredAttentionItem>> {
        let state = self.lock()?;
        let mut rows: Vec<StoredAttentionItem> = state.attention_items.values().cloned().collect();
        rows.sort_by_key(|row| (row.since_ms, row.id.clone()));
        rows.truncate(limit);
        Ok(rows)
    }

    fn prune_attention(&self, older_than_ms: u64, now_ms: u64) -> Result<usize> {
        let cutoff = now_ms.saturating_sub(older_than_ms);
        let mut state = self.lock()?;
        let before = state.attention_items.len();
        state
            .attention_items
            .retain(|_, row| row.state != "resolved" || row.updated_ms >= cutoff);
        Ok(before - state.attention_items.len())
    }

    fn project_groups(&self) -> Result<Vec<StoredProjectGroup>> {
        Ok(self.lock()?.project_groups.values().cloned().collect())
    }

    fn match_corrections(&self) -> Result<Vec<StoredCorrection>> {
        Ok(self.lock()?.corrections.values().cloned().collect())
    }

    fn learned_aliases(&self) -> Result<Vec<StoredAlias>> {
        Ok(self.lock()?.aliases.values().cloned().collect())
    }

    fn recent_sessions(&self, limit: usize) -> Result<Vec<StoredSessionRecord>> {
        let mut rows: Vec<StoredSessionRecord> = self.lock()?.sessions.values().cloned().collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.last_activity_ms));
        rows.truncate(limit);
        Ok(rows)
    }

    fn prune_sessions(&self, older_than_ms: u64, now_ms: u64) -> Result<usize> {
        let cutoff = now_ms.saturating_sub(older_than_ms);
        let mut state = self.lock()?;
        let before = state.sessions.len();
        state
            .sessions
            .retain(|_, row| row.archived || row.last_activity_ms >= cutoff);
        Ok(before - state.sessions.len())
    }

    fn write_batch(&self, ops: &[WriteOp]) -> Result<usize> {
        let mut state = self.lock()?;
        for op in ops {
            match op {
                WriteOp::SetSetting { key, value } => {
                    state.settings.insert(key.clone(), value.clone());
                }
                WriteOp::DeleteSetting { key } => {
                    state.settings.remove(key);
                }
                WriteOp::SetMute { repo, until_ms } => {
                    state.mutes.insert(repo.clone(), *until_ms);
                }
                WriteOp::ClearMute { repo } => {
                    state.mutes.remove(repo);
                }
                WriteOp::RecordEvent {
                    kind,
                    subject,
                    at_ms,
                } => {
                    let id = state.next_event_id;
                    state.next_event_id = state.next_event_id.saturating_add(1);
                    state.events.push(StoredEvent {
                        id,
                        kind: kind.clone(),
                        subject: subject.clone(),
                        at_ms: *at_ms,
                    });
                }
                WriteOp::RememberBinding { binding } => {
                    state.bindings.insert(
                        binding.key.clone(),
                        (binding.repo.clone(), binding.updated_ms),
                    );
                }
                WriteOp::ForgetBinding { key } => {
                    state.bindings.remove(key);
                }
                WriteOp::ForgetBrowserBindings {
                    browser,
                    profile,
                    before_epoch,
                } => {
                    state.bindings.retain(|key, _| {
                        key.browser != *browser
                            || key.profile != *profile
                            || key.session_epoch >= *before_epoch
                    });
                }
                WriteOp::RecordNotification {
                    dedup_key,
                    kind,
                    at_ms,
                } => {
                    state
                        .notifications
                        .entry(dedup_key.clone())
                        .or_insert((*kind, *at_ms));
                }
                WriteOp::UpsertAttention { item } => {
                    state.attention_items.insert(item.id.clone(), item.clone());
                }
                WriteOp::DeleteAttention { id } => {
                    state.attention_items.remove(id);
                }
                WriteOp::SetProjectGroup { group } => {
                    state
                        .project_groups
                        .insert(group.name.clone(), group.clone());
                }
                WriteOp::DeleteProjectGroup { name } => {
                    state.project_groups.remove(name);
                }
                WriteOp::RememberCorrection { correction } => {
                    state.corrections.insert(
                        (
                            correction.platform.clone(),
                            correction.conversation_id.clone(),
                        ),
                        correction.clone(),
                    );
                }
                WriteOp::ForgetCorrection {
                    platform,
                    conversation_id,
                } => {
                    state
                        .corrections
                        .remove(&(platform.clone(), conversation_id.clone()));
                }
                WriteOp::RememberAlias { alias } => {
                    state.aliases.insert(alias.alias.clone(), alias.clone());
                }
                WriteOp::DeleteAlias { alias } => {
                    state.aliases.remove(alias);
                }
                WriteOp::ClearCorrections => {
                    state.corrections.clear();
                }
                WriteOp::ClearAliases => {
                    state.aliases.clear();
                }
                WriteOp::UpsertSession { record } => {
                    state.sessions.insert(record.id.clone(), record.clone());
                }
                WriteOp::DeleteSession { id } => {
                    state.sessions.remove(id);
                }
            }
        }
        Ok(ops.len())
    }
    /// M131 T3 (upsert by id — INV-14 exactly-once).
    fn record_artifact(&self, artifact: &StoredArtifact) -> Result<bool> {
        let mut state = self.lock()?;
        Ok(state
            .artifacts
            .insert(artifact.id.clone(), artifact.clone())
            .is_none())
    }

    /// M131 T3 (`get`).
    fn artifact(&self, id: &str) -> Result<Option<StoredArtifact>> {
        let state = self.lock()?;
        Ok(state.artifacts.get(id).cloned())
    }

    /// M131 T3 (`list`, newest first).
    fn list_artifacts(&self, limit: usize) -> Result<Vec<StoredArtifact>> {
        let state = self.lock()?;
        let mut rows: Vec<StoredArtifact> = state.artifacts.values().cloned().collect();
        rows.sort_by(|a, b| {
            b.created_ms
                .cmp(&a.created_ms)
                .then_with(|| a.id.cmp(&b.id))
        });
        rows.truncate(limit);
        Ok(rows)
    }

    /// M131 T3 (state move + retention stamp).
    fn set_artifact_state(&self, id: &str, state_name: &str, updated_ms: u64) -> Result<bool> {
        let mut state = self.lock()?;
        match state.artifacts.get_mut(id) {
            Some(row) => {
                row.state = state_name.to_string();
                row.updated_ms = updated_ms;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// M131 T2 (retention delete).
    fn delete_artifact(&self, id: &str) -> Result<bool> {
        let mut state = self.lock()?;
        Ok(state.artifacts.remove(id).is_some())
    }

    /// M140 T3 (upsert on `artifact_id` — INV-14 exactly-once).
    fn record_artifact_apply(&self, apply: &StoredArtifactApply) -> Result<bool> {
        let mut state = self.lock()?;
        Ok(state
            .artifact_applies
            .insert(apply.artifact_id.clone(), apply.clone())
            .is_none())
    }

    /// M140 T3 (`get`).
    fn artifact_apply(&self, artifact_id: &str) -> Result<Option<StoredArtifactApply>> {
        let state = self.lock()?;
        Ok(state.artifact_applies.get(artifact_id).cloned())
    }

    /// M142 T2 (upsert on `artifact_id` — INV-14 exactly-once).
    fn record_artifact_review(&self, review: &StoredArtifactReview) -> Result<bool> {
        let mut state = self.lock()?;
        Ok(state
            .artifact_reviews
            .insert(review.artifact_id.clone(), review.clone())
            .is_none())
    }

    /// M142 T2 (`get`).
    fn artifact_review(&self, artifact_id: &str) -> Result<Option<StoredArtifactReview>> {
        let state = self.lock()?;
        Ok(state.artifact_reviews.get(artifact_id).cloned())
    }

    /// M144 T1 (append-only).
    fn record_ledger_entry(&self, entry: &StoredLedgerEntry) -> Result<()> {
        let mut state = self.lock()?;
        state.ledger.push(entry.clone());
        Ok(())
    }

    /// M144 T2 (newest first, bounded).
    fn ledger_entries(&self, limit: usize) -> Result<Vec<StoredLedgerEntry>> {
        let state = self.lock()?;
        Ok(state.ledger.iter().rev().take(limit).cloned().collect())
    }

    /// M144 T3 (retention by age).
    fn prune_ledger(&self, older_than_ms: u64, now_ms: u64) -> Result<usize> {
        let mut state = self.lock()?;
        let horizon = now_ms.saturating_sub(older_than_ms);
        let before = state.ledger.len();
        state.ledger.retain(|entry| entry.at_ms > horizon);
        Ok(before - state.ledger.len())
    }

    /// M195 T1 (upsert on the stable identity, INV-14).
    fn record_provenance(&self, entry: &StoredProvenance) -> Result<()> {
        let mut state = self.lock()?;
        state.provenance.insert(
            (entry.artifact_id.clone(), entry.patch_id.clone()),
            entry.clone(),
        );
        Ok(())
    }

    /// M195 T1 (newest first, filters composed, bounded).
    fn provenance_entries(&self, query: &ProvenanceQuery) -> Result<Vec<StoredProvenance>> {
        let state = self.lock()?;
        let mut rows: Vec<StoredProvenance> = state
            .provenance
            .values()
            .filter(|row| query.repo.as_deref().is_none_or(|repo| row.repo == repo))
            .filter(|row| query.since_ms.is_none_or(|since| row.at_ms >= since))
            .filter(|row| query.until_ms.is_none_or(|until| row.at_ms <= until))
            .cloned()
            .collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.at_ms));
        rows.truncate(query.limit);
        Ok(rows)
    }

    /// M195 T3 (the rebuild input).
    fn provenance_patch_ids(&self) -> Result<Vec<ProvenancePatchId>> {
        let state = self.lock()?;
        Ok(state
            .provenance
            .values()
            .map(|row| ProvenancePatchId {
                artifact_id: row.artifact_id.clone(),
                commit_sha: row.commit_sha.clone(),
                patch_id: row.patch_id.clone(),
            })
            .collect())
    }

    /// M195 T3 (re-link on the stable identity).
    fn relink_provenance(&self, updates: &[ProvenanceRelink]) -> Result<usize> {
        let mut state = self.lock()?;
        let mut moved = 0usize;
        for update in updates {
            let key = (update.artifact_id.clone(), update.patch_id.clone());
            if let Some(row) = state.provenance.get_mut(&key)
                && row.commit_sha != update.new_commit_sha
            {
                row.commit_sha.clone_from(&update.new_commit_sha);
                moved += 1;
            }
        }
        Ok(moved)
    }

    /// M163 T3 (the delete-all receipt): clears every collected-data
    /// category, keeps the configuration rows, reports the counts.
    fn wipe_user_data(&self) -> Result<WipeCounts> {
        let mut state = self.lock()?;
        let counts = WipeCounts {
            events: u64::try_from(state.events.len()).unwrap_or(u64::MAX),
            notifications: u64::try_from(state.notifications.len()).unwrap_or(u64::MAX),
            sessions: u64::try_from(state.sessions.len()).unwrap_or(u64::MAX),
            attention_items: u64::try_from(state.attention_items.len()).unwrap_or(u64::MAX),
            corrections: u64::try_from(state.corrections.len()).unwrap_or(u64::MAX),
            aliases: u64::try_from(state.aliases.len()).unwrap_or(u64::MAX),
            artifacts: u64::try_from(state.artifacts.len()).unwrap_or(u64::MAX),
            artifact_applies: u64::try_from(state.artifact_applies.len()).unwrap_or(u64::MAX),
            artifact_reviews: u64::try_from(state.artifact_reviews.len()).unwrap_or(u64::MAX),
            ledger_entries: u64::try_from(state.ledger.len()).unwrap_or(u64::MAX),
            handoff_links: u64::try_from(state.handoff_links.len()).unwrap_or(u64::MAX),
            notes: u64::try_from(state.notes.len()).unwrap_or(u64::MAX),
            bookmarks: u64::try_from(state.bookmarks.len()).unwrap_or(u64::MAX),
            prompt_index: u64::try_from(state.prompt_index.len()).unwrap_or(u64::MAX),
            sync_records: u64::try_from(state.sync_records.len()).unwrap_or(u64::MAX),
            provenance: u64::try_from(state.provenance.len()).unwrap_or(u64::MAX),
        };
        state.events.clear();
        state.next_event_id = 0;
        state.notifications.clear();
        state.attention_items.clear();
        state.sessions.clear();
        state.corrections.clear();
        state.aliases.clear();
        state.artifacts.clear();
        state.artifact_applies.clear();
        state.artifact_reviews.clear();
        state.ledger.clear();
        state.handoff_links.clear();
        state.notes.clear();
        state.bookmarks.clear();
        state.prompt_index.clear();
        state.sync_records.clear();
        state.provenance.clear();
        Ok(counts)
    }

    /// M150 T3 (record link; idempotent on the source/target/sha triple,
    /// INV-14 exactly-once — a retry inserts nothing).
    fn record_handoff_link(&self, link: &StoredHandoffLink) -> Result<bool> {
        let mut state = self.lock()?;
        let already = state.handoff_links.iter().any(|existing| {
            existing.source_session == link.source_session
                && existing.target_session == link.target_session
                && existing.handoff_sha256 == link.handoff_sha256
        });
        if already {
            return Ok(false);
        }
        state.handoff_links.push(link.clone());
        Ok(true)
    }

    /// M150 T3 A2 (links visible from either endpoint, newest first).
    fn handoff_links_for_session(&self, session_id: &str) -> Result<Vec<StoredHandoffLink>> {
        let state = self.lock()?;
        let mut rows: Vec<StoredHandoffLink> = state
            .handoff_links
            .iter()
            .filter(|link| link.source_session == session_id || link.target_session == session_id)
            .cloned()
            .collect();
        rows.sort_by(|a, b| {
            b.created_ms
                .cmp(&a.created_ms)
                .then_with(|| a.source_session.cmp(&b.source_session))
        });
        Ok(rows)
    }

    /// M152 T1 (upsert note by id; the caller owns the stamps).
    fn upsert_note(&self, note: &StoredSessionNote) -> Result<bool> {
        let mut state = self.lock()?;
        if let Some(existing) = state.notes.iter_mut().find(|row| row.id == note.id) {
            *existing = note.clone();
            return Ok(false);
        }
        state.notes.push(note.clone());
        Ok(true)
    }

    /// M152 T3 (read one note by id; `None` when unknown — INV-15).
    fn note(&self, id: &str) -> Result<Option<StoredSessionNote>> {
        let state = self.lock()?;
        Ok(state.notes.iter().find(|row| row.id == id).cloned())
    }

    /// M152 T3 (delete note by id).
    fn delete_note(&self, id: &str) -> Result<bool> {
        let mut state = self.lock()?;
        let before = state.notes.len();
        state.notes.retain(|row| row.id != id);
        Ok(state.notes.len() < before)
    }

    /// M152 T1 (per-session note page, newest first).
    fn notes_for_session(&self, session_id: &str, limit: usize) -> Result<Vec<StoredSessionNote>> {
        Ok(notes_page(
            &self.lock()?.notes,
            |row| row.session_id.as_deref() == Some(session_id),
            limit,
        ))
    }

    /// M152 T1 (per-workspace note page, newest first).
    fn notes_for_repo(&self, repo: &str, limit: usize) -> Result<Vec<StoredSessionNote>> {
        Ok(notes_page(
            &self.lock()?.notes,
            |row| row.repo.as_deref() == Some(repo),
            limit,
        ))
    }

    /// M152 A1 (bounded case-insensitive substring search over the note
    /// bodies; the query is data — no wildcard semantics beyond the SQL
    /// LIKE's literalized form).
    fn search_notes(&self, query: &str, limit: usize) -> Result<Vec<StoredSessionNote>> {
        let needle = query.to_lowercase();
        Ok(notes_page(
            &self.lock()?.notes,
            |row| row.body.to_lowercase().contains(&needle),
            limit,
        ))
    }

    /// M152 T1 (upsert bookmark on the `(session, kind, target)` triple;
    /// INV-14 — a re-bookmark rewrites the row, never duplicates).
    fn upsert_bookmark(&self, bookmark: &StoredSessionBookmark) -> Result<bool> {
        let mut state = self.lock()?;
        if let Some(existing) = state.bookmarks.iter_mut().find(|row| {
            row.session_id == bookmark.session_id
                && row.kind == bookmark.kind
                && row.target == bookmark.target
        }) {
            *existing = bookmark.clone();
            return Ok(false);
        }
        state.bookmarks.push(bookmark.clone());
        Ok(true)
    }

    /// M152 T1 (delete bookmark by id).
    fn delete_bookmark(&self, id: &str) -> Result<bool> {
        let mut state = self.lock()?;
        let before = state.bookmarks.len();
        state.bookmarks.retain(|row| row.id != id);
        Ok(state.bookmarks.len() < before)
    }

    /// M152 T1 (per-session bookmark page, newest first).
    fn bookmarks_for_session(
        &self,
        session_id: &str,
        limit: usize,
    ) -> Result<Vec<StoredSessionBookmark>> {
        let state = self.lock()?;
        let mut rows: Vec<StoredSessionBookmark> = state
            .bookmarks
            .iter()
            .filter(|row| row.session_id == session_id)
            .cloned()
            .collect();
        rows.sort_by(|a, b| {
            b.updated_ms
                .cmp(&a.updated_ms)
                .then_with(|| a.id.cmp(&b.id))
        });
        rows.truncate(limit);
        Ok(rows)
    }

    /// M149 T1 (mirror the scan: upsert by name, prune stale rows;
    /// idempotent — INV-14). Returns the live row count.
    fn sync_prompt_index(&self, rows: &[StoredPromptIndex]) -> Result<usize> {
        let mut state = self.lock()?;
        for row in rows {
            if let Some(existing) = state
                .prompt_index
                .iter_mut()
                .find(|existing| existing.name == row.name)
            {
                *existing = row.clone();
            } else {
                state.prompt_index.push(row.clone());
            }
        }
        state
            .prompt_index
            .retain(|existing| rows.iter().any(|row| row.name == existing.name));
        state.prompt_index.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(state.prompt_index.len())
    }

    /// M149 T1/T2 (name-ordered index listing).
    fn prompt_index(&self) -> Result<Vec<StoredPromptIndex>> {
        let state = self.lock()?;
        Ok(state.prompt_index.clone())
    }

    fn save_sync_record(&self, record: &StoredSyncRecord) -> Result<()> {
        self.lock()?.sync_records.insert(
            (record.category.clone(), record.key.clone()),
            record.clone(),
        );
        Ok(())
    }

    fn load_sync_records(&self) -> Result<Vec<StoredSyncRecord>> {
        let mut records: Vec<StoredSyncRecord> =
            self.lock()?.sync_records.values().cloned().collect();
        records.sort_by(|a, b| a.category.cmp(&b.category).then_with(|| a.key.cmp(&b.key)));
        Ok(records)
    }

    fn remember_sync_device(&self, device: &StoredSyncDevice) -> Result<()> {
        self.lock()?
            .sync_devices
            .insert(device.device_id.clone(), device.clone());
        Ok(())
    }

    fn list_sync_devices(&self) -> Result<Vec<StoredSyncDevice>> {
        let mut devices: Vec<StoredSyncDevice> =
            self.lock()?.sync_devices.values().cloned().collect();
        devices.sort_by(|a, b| {
            a.paired_at_ms
                .cmp(&b.paired_at_ms)
                .then_with(|| a.device_id.cmp(&b.device_id))
        });
        Ok(devices)
    }

    fn revoke_sync_device(&self, device_id: &str, _revoked_at_ms: u64) -> Result<bool> {
        let mut state = self.lock()?;
        Ok(match state.sync_devices.get_mut(device_id) {
            Some(device) if !device.revoked => {
                device.revoked = true;
                true
            }
            _ => false,
        })
    }

    fn set_sync_category_enabled(&self, category: &str, enabled: bool) -> Result<()> {
        self.lock()?
            .sync_category_toggles
            .insert(category.to_string(), enabled);
        Ok(())
    }

    fn sync_category_enableds(&self) -> Result<Vec<(String, bool)>> {
        let mut toggles: Vec<(String, bool)> = self
            .lock()?
            .sync_category_toggles
            .iter()
            .map(|(category, enabled)| (category.clone(), *enabled))
            .collect();
        toggles.sort();
        Ok(toggles)
    }
}

/// The shared newest-first note page (M152 T1/A1): filters, sorts by
/// `updated_ms DESC` with the id tiebreak and truncates to `limit` — the
/// exact order the SQLite arms' `ORDER BY` produces, so both backends
/// answer identically (the M12 T3 interchange rule).
fn notes_page(
    rows: &[StoredSessionNote],
    keep: impl Fn(&StoredSessionNote) -> bool,
    limit: usize,
) -> Vec<StoredSessionNote> {
    let mut matched: Vec<StoredSessionNote> =
        rows.iter().filter(|row| keep(row)).cloned().collect();
    matched.sort_by(|a, b| {
        b.updated_ms
            .cmp(&a.updated_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    matched.truncate(limit);
    matched
}
