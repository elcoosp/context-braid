//! The repository traits (M12 T3, `docs/milestones/M12.md`): the durable
//! state families the daemon keeps today, behind one trait so the SQLite
//! implementation and the in-memory test implementation are interchangeable.

use anyhow::Result;

/// One entry of the bounded event log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredEvent {
    pub id: i64,
    pub kind: String,
    pub subject: String,
    pub at_ms: u64,
}

/// One operation inside a [`BraidStore::write_batch`] — committed together
/// with its siblings in a single transaction (M12 A3).
#[derive(Debug, Clone)]
pub enum WriteOp {
    SetSetting {
        key: String,
        value: String,
    },
    DeleteSetting {
        key: String,
    },
    SetMute {
        repo: String,
        until_ms: u64,
    },
    ClearMute {
        repo: String,
    },
    RecordEvent {
        kind: String,
        subject: String,
        at_ms: u64,
    },
}

/// The durable-state repository (M12 T3): settings, mute windows and the
/// bounded event log. Implementations: [`crate::SqliteStore`] (production,
/// WAL + migrations) and [`crate::InMemoryStore`] (tests, doctor tooling).
pub trait BraidStore: Send + Sync {
    /// Reads one setting value.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn get_setting(&self, key: &str) -> Result<Option<String>>;

    /// Upserts one setting value.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn set_setting(&self, key: &str, value: &str) -> Result<()>;

    /// Deletes one setting value (no-op when absent).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn delete_setting(&self, key: &str) -> Result<()>;

    /// Arms (or re-arms) the mute window for `repo` until `until_ms`.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn set_mute(&self, repo: &str, until_ms: u64) -> Result<()>;

    /// Clears the mute window for `repo` (no-op when absent).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn clear_mute(&self, repo: &str) -> Result<()>;

    /// Lists the still-active mute windows at `now_ms`, sorted by repo.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn active_mutes(&self, now_ms: u64) -> Result<Vec<(String, u64)>>;

    /// Appends one event to the bounded log.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn record_event(&self, kind: &str, subject: &str, at_ms: u64) -> Result<()>;

    /// Reads up to `limit` most recent events, newest first.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn recent_events(&self, limit: usize) -> Result<Vec<StoredEvent>>;

    /// Retention job: deletes events older than `older_than_ms` relative to
    /// `now_ms` and returns how many rows were removed.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn prune_events(&self, older_than_ms: u64, now_ms: u64) -> Result<usize>;

    /// Applies every operation in one transaction (M12 A3: batched writes)
    /// and returns the number of operations applied.
    ///
    /// # Errors
    ///
    /// Returns an error when any operation fails; the batch is rolled back
    /// and no partial state is visible.
    fn write_batch(&self, ops: &[WriteOp]) -> Result<usize>;
}
