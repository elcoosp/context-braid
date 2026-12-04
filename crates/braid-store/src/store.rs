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

/// The stable identity of one browser tab (M13 T1): browser + profile +
/// window + tab id scoped by the per-browser `session_epoch`, so tab-id reuse
/// after a browser restart (epoch bump) can never alias an older binding
/// (`docs/milestones/M13.md` A3).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BindingKey {
    pub browser: String,
    pub profile: String,
    pub window_id: i64,
    pub tab_id: i64,
    pub session_epoch: u64,
}

/// One persisted tab→repo binding (M13 T2): the durable mirror of the
/// daemon's learned `tab_repo_history` matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoBinding {
    pub key: BindingKey,
    pub repo: String,
    pub updated_ms: u64,
}

/// One persisted notification dedup id (M13 T2/A2): after a daemon restart
/// the rehydrated set suppresses re-notification for already-notified turns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredNotification {
    pub dedup_key: String,
    pub kind: i64,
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
    /// Persist one learned tab→repo binding (M13 T2).
    RememberBinding {
        binding: RepoBinding,
    },
    /// Remove one binding row (tab closed / relearned elsewhere).
    ForgetBinding {
        key: BindingKey,
    },
    /// Remove every binding of one browser whose session epoch is older than
    /// `before_epoch` (M13 T1/A3: restart purge).
    ForgetBrowserBindings {
        browser: String,
        profile: String,
        before_epoch: u64,
    },
    /// Persist one notification dedup id (M13 T2/A2).
    RecordNotification {
        dedup_key: String,
        kind: i64,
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

    /// Persists one learned tab→repo binding (M13 T2; upsert by full key).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn remember_binding(&self, binding: &RepoBinding) -> Result<()>;

    /// Removes one binding row (no-op when absent).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn forget_binding(&self, key: &BindingKey) -> Result<()>;

    /// Removes every binding of `browser`/`profile` with a session epoch
    /// strictly older than `before_epoch` and returns the row count
    /// (M13 A3 restart purge).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn forget_browser_bindings(
        &self,
        browser: &str,
        profile: &str,
        before_epoch: u64,
    ) -> Result<usize>;

    /// Reads up to `limit` most recently updated bindings, newest first
    /// (M13 T2 rehydration).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn recent_bindings(&self, limit: usize) -> Result<Vec<RepoBinding>>;

    /// Retention job: deletes bindings not updated since `now_ms -
    /// older_than_ms` and returns how many rows were removed (INV-13).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn prune_bindings(&self, older_than_ms: u64, now_ms: u64) -> Result<usize>;

    /// Persists one notification dedup id (idempotent on the dedup key).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn record_notification(&self, dedup_key: &str, kind: i64, at_ms: u64) -> Result<()>;

    /// Reads up to `limit` most recent dedup ids, newest first (M13 A2
    /// rehydration).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn recent_notifications(&self, limit: usize) -> Result<Vec<StoredNotification>>;

    /// Retention job: deletes dedup ids recorded before `now_ms -
    /// older_than_ms` and returns how many rows were removed (INV-13).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn prune_notifications(&self, older_than_ms: u64, now_ms: u64) -> Result<usize>;
}
