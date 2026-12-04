//! The in-memory [`BraidStore`] implementation (M12 T3): same semantics as
//! the SQLite store, for tests and doctor tooling — no disk, no WAL.

use crate::store::{BindingKey, BraidStore, RepoBinding, StoredEvent, StoredNotification, WriteOp};
use anyhow::Result;
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Default)]
struct MemoryState {
    settings: HashMap<String, String>,
    mutes: HashMap<String, u64>,
    events: Vec<StoredEvent>,
    next_event_id: i64,
    bindings: HashMap<BindingKey, (String, u64)>,
    notifications: HashMap<String, (i64, u64)>,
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

    fn record_event(&self, kind: &str, subject: &str, at_ms: u64) -> Result<()> {
        let mut state = self.lock()?;
        let id = state.next_event_id;
        state.next_event_id = state.next_event_id.saturating_add(1);
        state.events.push(StoredEvent {
            id,
            kind: kind.to_string(),
            subject: subject.to_string(),
            at_ms,
        });
        Ok(())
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
            }
        }
        Ok(ops.len())
    }
}
