//! The in-memory [`BraidStore`] implementation (M12 T3): same semantics as
//! the SQLite store, for tests and doctor tooling — no disk, no WAL.

use crate::store::{BraidStore, StoredEvent, WriteOp};
use anyhow::Result;
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Default)]
struct MemoryState {
    settings: HashMap<String, String>,
    mutes: HashMap<String, u64>,
    events: Vec<StoredEvent>,
    next_event_id: i64,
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
            }
        }
        Ok(ops.len())
    }
}
