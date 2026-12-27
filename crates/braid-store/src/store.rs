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

/// One persisted project group (M71 T4, `docs/milestones/M71.md`): the
/// row stores the serialized [`braid_model::ProjectGroup`] document plus
/// its update stamp — the daemon owns (de)serialization, the store stays
/// model-agnostic (the `RepoBinding` seam shape).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredProjectGroup {
    /// The unique group name (the primary key).
    pub name: String,
    /// The serialized group document (JSON).
    pub document: String,
    /// When the group last changed (epoch ms).
    pub updated_ms: u64,
}

/// One persisted user correction (M70 T1, `docs/milestones/M70.md`):
/// keyed by `(platform, conversation_id)` so it survives tab-id reuse and
/// restarts. The `action` column carries the serialized
/// [`braid_model::corrections::CorrectionAction`] JSON — the daemon owns
/// (de)serialization (the `StoredProjectGroup` seam shape).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCorrection {
    /// The reporting platform id (`chrome`, `brave`, an ASP agent name).
    pub platform: String,
    /// The conversation id or URL fallback.
    pub conversation_id: String,
    /// The serialized `CorrectionAction` document (JSON).
    pub action: String,
    /// When the user corrected it (epoch ms).
    pub updated_ms: u64,
}

/// One persisted artifact (M131 T1/T3, `docs/milestones/M131.md`): the
/// serialized [`braid_model::artifact::Artifact`] document plus the filter
/// columns the list/prune paths use (the `StoredSessionRecord` seam
/// shape — the store stays model-agnostic, callers own (de)serialization
/// through `braid_store::artifacts::{to_row, from_row}`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredArtifact {
    /// The stable artifact id (`art-<sha12>-<slug>` — the primary key).
    pub id: String,
    /// The content hash (the CAS blob name).
    pub sha256: String,
    /// The content size in bytes.
    pub size: u64,
    /// The capture name.
    pub name: String,
    /// The artifact kind vocabulary (`archive`/`patch`/`file`/…).
    pub kind: String,
    /// The lifecycle state vocabulary (`received`/`inspected`/…).
    pub state: String,
    /// The repository the artifact belongs to (`None` = unassigned).
    pub repo: Option<String>,
    /// The owning session id (`None` = unassigned).
    pub session_id: Option<String>,
    /// The serialized artifact document (JSON).
    pub document: String,
    /// When the artifact was ingested (epoch ms; upserts keep the first).
    pub created_ms: u64,
    /// When the row last changed (epoch ms — the retention stamp).
    pub updated_ms: u64,
}

/// One persisted session note (M152 T1, `docs/milestones/M152.md`): the
/// user's Markdown annotation anchored to a session or a workspace. The
/// `links_json` column carries the serialized
/// [`braid_model::notes::NoteLink`] metadata the T2 auto-linker derived —
/// the store stays model-agnostic (the `StoredHandoffLink` seam shape),
/// `braid_store::notes::{to_row, from_row}` own the mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSessionNote {
    /// The stable note id (the primary key).
    pub id: String,
    /// The anchored session id (`None` for a workspace note).
    pub session_id: Option<String>,
    /// The anchored workspace label (`None` for a session note).
    pub repo: Option<String>,
    /// The Markdown body.
    pub body: String,
    /// The serialized derived-link metadata (JSON array).
    pub links_json: String,
    /// When the note was created (epoch ms; edits keep the stamp).
    pub created_ms: u64,
    /// When the note last changed (epoch ms — the retention stamp).
    pub updated_ms: u64,
}

/// One persisted session bookmark (M152 T1): the metadata-only address
/// (conversation URL or turn marker) keyed by the
/// `(session, kind, target)` triple — the primary key, so re-bookmarking
/// the same target upserts in place (INV-14 exactly-once).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSessionBookmark {
    /// The stable bookmark id (`bm-<8 hex>` of the triple).
    pub id: String,
    /// The session the bookmark belongs to.
    pub session_id: String,
    /// The bookmark-kind wire token (`conversation_url`/`turn_marker`).
    pub kind: String,
    /// The addressed conversation URL or turn id (metadata only, INV-11).
    pub target: String,
    /// The optional user label.
    pub label: Option<String>,
    /// When the bookmark was first recorded (epoch ms).
    pub created_ms: u64,
    /// When the bookmark last changed (epoch ms).
    pub updated_ms: u64,
}

/// One persisted hand-off link (M150 T3, `docs/milestones/M150.md`): the
/// provenance edge between a source session and a target session, anchored
/// to the hand-off artifact's id and SHA-256. Listed from either endpoint
/// so a linked session is visible in both timelines (A2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredHandoffLink {
    /// The session the hand-off left from (T3 source).
    pub source_session: String,
    /// The session the hand-off continued into (T3 target).
    pub target_session: String,
    /// The artifact id of the ingested hand-off pack (`None` when the pack
    /// was written to a file or clipboard without ingestion).
    pub handoff_artifact_id: Option<String>,
    /// The reproducible SHA-256 of the hand-off pack bytes (T3 anchor).
    pub handoff_sha256: String,
    /// When the link was recorded (epoch ms).
    pub created_ms: u64,
}

/// One prompt-library index row (M149 T1, `docs/milestones/M149.md`):
/// the store-side mirror of one Markdown document in the user's prompt
/// folder. The folder stays the source of truth (git-friendly); the
/// index only mirrors it — sync upserts by name and prunes stale rows,
/// and rows carry metadata plus the content hash, never the prompt body
/// (INV-13: the folder owns the bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredPromptIndex {
    /// The prompt's identity (the frontmatter `name`, the primary key).
    pub name: String,
    /// The scope vocabulary (`global` / `project` / `repo`).
    pub scope: String,
    /// The source file inside the library folder.
    pub path: String,
    /// The one-line description (search metadata).
    pub description: String,
    /// The tags as a JSON array (search metadata).
    pub tags_json: String,
    /// The SHA-256 of the source bytes.
    pub sha256: String,
    /// When the row was synced (epoch ms).
    pub updated_ms: u64,
}

impl StoredPromptIndex {
    /// Builds the index row for one scanned document (M149 T1): the
    /// metadata mirror — the prompt body never enters the store (INV-13:
    /// the folder owns the bytes).
    #[must_use]
    pub fn of(document: &crate::prompt_library::PromptDocument, updated_ms: u64) -> Self {
        Self {
            name: document.frontmatter.name.clone(),
            scope: document.frontmatter.scope.as_str().to_string(),
            path: document.source_path.display().to_string(),
            description: document.frontmatter.description.clone(),
            tags_json: serde_json::to_string(&document.frontmatter.tags)
                .unwrap_or_else(|_| "[]".to_string()),
            sha256: document.sha256.clone(),
            updated_ms,
        }
    }
}

/// One durable apply mapping (M140 T3, `docs/milestones/M140.md`):
/// artifact ↔ worktree ↔ branch — the row the pipeline upserts each time
/// an artifact lands in its isolated worktree. Upserted on
/// `artifact_id`, so a re-apply (T3 idempotent/resumable) advances the
/// same row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredArtifactApply {
    /// The applied artifact id (the primary key).
    pub artifact_id: String,
    /// The repository the artifact was applied into.
    pub repo: String,
    /// The applied branch (`braid/<session>/<short>`).
    pub branch: String,
    /// The isolated worktree directory.
    pub worktree: String,
    /// The base commit the branch split from.
    pub base_sha: String,
    /// The branch HEAD after the apply.
    pub head_sha: String,
    /// The deletion-semantics mode (`overlay`/`replace`/`patch_only`).
    pub mode: String,
    /// When the apply was recorded (epoch ms; upserts advance it).
    pub applied_ms: u64,
}

/// One provenance-ledger entry (M144 T1, `docs/milestones/M144.md`):
/// what happened, when, and the commits/worktree it touched. The shape
/// carries ids, shas, branch names, paths and urls only — never file
/// contents (M144 A2: "Audit entries never include file contents").
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct StoredLedgerEntry {
    /// The artifact the operation belongs to.
    pub artifact_id: String,
    /// The operation family (`apply` / `review` / `publish` / `undo`).
    pub operation: String,
    /// The bounded, content-free detail line (branch names, urls,
    /// verdicts).
    pub detail: String,
    /// The base commit the operation split from (empty where
    /// meaningless).
    pub base_sha: String,
    /// The resulting commit (empty where meaningless).
    pub result_sha: String,
    /// The worktree the operation ran in (empty where meaningless).
    pub worktree: String,
    /// Epoch-ms the operation landed.
    pub at_ms: u64,
}

/// One agent-provenance row (M195 T1, `docs/milestones/M195.md`): which
/// agent produced which commit. The identity is `(artifact_id,
/// patch_id)` — the patch-id survives history rewrites (A1's re-link
/// key) — and the shape carries ids, shas, platform labels and repo
/// paths only, never prompt or response content (the M144 A2 ledger
/// discipline, T2's privacy-safe default).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct StoredProvenance {
    /// The artifact the commit came from.
    pub artifact_id: String,
    /// The commit the artifact landed as (moves on history rewrites).
    pub commit_sha: String,
    /// The stable `git patch-id` of the commit (the re-link identity).
    pub patch_id: String,
    /// The repository the commit landed in.
    pub repo: String,
    /// The agent platform id (`zai`, `claude`, …).
    pub platform: String,
    /// The session identity (M72) the artifact belongs to.
    pub session_id: String,
    /// The optional commit trailer used at publish time (`''` = none).
    pub trailer: String,
    /// Epoch-ms the provenance was recorded.
    pub at_ms: u64,
}

/// The provenance query (T1's "reports per repo/time range"): every
/// filter is optional, `limit` bounds the read (INV-13).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenanceQuery {
    /// Only rows for this repository.
    pub repo: Option<String>,
    /// Only rows recorded at or after this epoch-ms.
    pub since_ms: Option<u64>,
    /// Only rows recorded at or before this epoch-ms.
    pub until_ms: Option<u64>,
    /// The newest-first read cap.
    pub limit: usize,
}

/// One stored patch-id identity (T3's rebuild input): the three fields
/// the re-link matcher consumes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenancePatchId {
    /// The artifact the row belongs to.
    pub artifact_id: String,
    /// The commit the row currently points at.
    pub commit_sha: String,
    /// The stable patch-id.
    pub patch_id: String,
}

/// One re-link update (T3): the row identified by `(artifact_id,
/// patch_id)` follows its commit to the rewritten sha.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenanceRelink {
    /// The artifact the row belongs to.
    pub artifact_id: String,
    /// The stable patch-id (the identity).
    pub patch_id: String,
    /// The rewritten commit sha.
    pub new_commit_sha: String,
}

/// One artifact's review result (M142 T2, `docs/milestones/M142.md`):
/// the loop's outcome as the artifact's status. The log is the loop's
/// bounded, ANSI-stripped capture (INV-13 lives with the caller); the
/// excerpt is the first failure's marker line plus context (A1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredArtifactReview {
    /// The reviewed artifact id (the primary key).
    pub artifact_id: String,
    /// The loop verdict vocabulary (`passed` / `failed` /
    /// `no_commands`).
    pub status: String,
    /// The one-line summary the cockpit renders.
    pub summary: String,
    /// The first failure excerpt when the run failed.
    pub first_failure: Option<String>,
    /// The bounded log of the run.
    pub log: String,
    /// Total wall-clock cost of the loop.
    pub duration_ms: u64,
    /// When the review was recorded (epoch ms; upserts advance it).
    pub reviewed_ms: u64,
}

/// One paired sync device (M207 T1/T2): the trust registry row a
/// handshake must match before any state moves. `revoked` devices lose
/// access immediately (A1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSyncDevice {
    /// The stable device id (derived from the device's identity key).
    pub device_id: String,
    /// The operator-facing name (e.g. "studio", "laptop").
    pub name: String,
    /// The device's Ed25519 public key bytes.
    pub pubkey: Vec<u8>,
    /// When the pairing was recorded (epoch ms).
    pub paired_at_ms: u64,
    /// Whether the device is revoked (T2: "revoke devices").
    pub revoked: bool,
}

/// One replicated sync record row (M207 T1): the durable state of one
/// `(category, key)` pair with its vector clock. `clock_json` carries
/// the device→counter map (`braid_model::sync::VectorClock`), `value`
/// the category-shaped JSON payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSyncRecord {
    /// The syncable category name (`settings`/`bindings`/`prompts`/`rules`).
    pub category: String,
    /// The key within the category.
    pub key: String,
    /// The category-shaped JSON value.
    pub value: String,
    /// The serialized vector clock (`{"device": counter, …}`).
    pub clock_json: String,
    /// The device id of the last writer.
    pub device: String,
    /// The writer's epoch-ms at the change (T3: skew-tolerant tiebreak).
    pub updated_ms: u64,
}
/// token that keeps meaning `repo` for this user, with its inspectable
/// logistic weight.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredAlias {
    /// The learned token (e.g. the product name).
    pub alias: String,
    /// The repository it stands for.
    pub repo: String,
    /// The weight in `[floor, ceiling]`.
    pub weight: f64,
    /// When the weight last moved (epoch ms).
    pub updated_ms: u64,
}

/// One persisted agent session (M72 T2, `docs/milestones/M72.md`): the
/// serialized [`braid_model::session_identity::SessionRecord`] document
/// with the columns the retention prune filters on (INV-13).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSessionRecord {
    /// The stable session id (the primary key).
    pub id: String,
    /// The serialized session document (JSON).
    pub document: String,
    /// The last activity stamp the retention prune ages against.
    pub last_activity_ms: u64,
    /// Whether the user archived the session (kept past retention).
    pub archived: bool,
}

/// One persisted attention item (M116 T1, `docs/milestones/M116.md`): the
/// durable `AttentionItem{session, reason, since, state}` row keyed by the
/// delivered alert's stable dedup id. The `state`/`reason` columns carry
/// the stable wire tokens (`AttentionState::parse` /
/// `NotificationKind::parse`) — the store stays model-agnostic (the
/// `StoredNotification` seam shape).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredAttentionItem {
    /// The stable identity: the delivered alert's dedup id (the primary
    /// key).
    pub id: String,
    /// The M72 session id (`None` for the legacy tab-keyed alerts).
    pub session_id: Option<String>,
    /// The alert-kind wire name (`needs_attention`, `zip_ready`, …).
    pub reason: String,
    /// The resolved repo label.
    pub repo: String,
    /// The reporting browser id (the jump's tab matcher).
    pub browser: String,
    /// The reported window id (the jump's tab matcher).
    pub window_id: i64,
    /// The reported tab id (the jump's tab matcher).
    pub tab_id: i64,
    /// The delivered banner's title (the row's display text).
    pub title: String,
    /// When the attention was raised (epoch ms — the ordering clock).
    pub since_ms: u64,
    /// The state wire token (`new`/`seen`/`snoozed`/`resolved`).
    pub state: String,
    /// `snoozed` only: when the item returns (epoch ms); `0` otherwise.
    pub snooze_until_ms: u64,
    /// When the row last changed (epoch ms — the retention stamp).
    pub updated_ms: u64,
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
    /// Persist one attention item (M116 T1; upsert by the delivered alert's
    /// stable id — every state transition rewrites the same row).
    UpsertAttention {
        item: StoredAttentionItem,
    },
    /// Remove one attention-item row (M116: the bounded ledger's eviction
    /// mirror — a resolved row the in-memory cap dropped leaves the store
    /// too, INV-13).
    DeleteAttention {
        id: String,
    },
    /// Persist one project group (M71 T4; upsert by name).
    SetProjectGroup {
        group: StoredProjectGroup,
    },
    /// Remove one project group row (no-op when absent).
    DeleteProjectGroup {
        name: String,
    },
    /// Persist one agent session (M72 T2; upsert by id — the merge).
    UpsertSession {
        record: StoredSessionRecord,
    },
    /// Remove one session row (TTL expiry sweep / explicit cleanup).
    DeleteSession {
        id: String,
    },
    /// Persist one user correction (M70 T1; upsert by
    /// `(platform, conversation_id)` — the newest action wins).
    RememberCorrection {
        correction: StoredCorrection,
    },
    /// Remove one correction row (the unpin action, M70 T1).
    ForgetCorrection {
        platform: String,
        conversation_id: String,
    },
    /// Persist one learned alias (M70 T2; upsert by token).
    RememberAlias {
        alias: StoredAlias,
    },
    /// Remove one learned alias (the settings delete, M70 T2).
    DeleteAlias {
        alias: String,
    },
    /// Remove every correction row (M70 T3 reset-learning).
    ClearCorrections,
    /// Remove every learned alias (M70 T3 reset-learning).
    ClearAliases,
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

    /// Appends one event to the bounded log and returns the assigned
    /// monotonic id. The id is the replay currency — recovering it by
    /// re-reading "the newest row" would race concurrent appends into
    /// duplicate/crossed sequence ids.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn record_event(&self, kind: &str, subject: &str, at_ms: u64) -> Result<i64>;

    /// Reads up to `limit` events with `id > after_seq` in ascending order —
    /// the replay resume query (the *oldest* missed events first, so a
    /// reconnecting subscriber walks forward and never skips a window).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn events_after(&self, after_seq: i64, limit: usize) -> Result<Vec<StoredEvent>>;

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

    /// Reads every persisted attention item, oldest raise first (M116 T1
    /// rehydration). The table is INV-13-bounded by the daemon's inbox cap.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn recent_attention_items(&self, limit: usize) -> Result<Vec<StoredAttentionItem>>;

    /// Retention job: deletes `resolved` attention items last updated
    /// before `now_ms - older_than_ms` and returns how many rows were
    /// removed (M116 A1 retention — handled rows age out on the same
    /// window the dedup ids use; live rows never age here, INV-13).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn prune_attention(&self, older_than_ms: u64, now_ms: u64) -> Result<usize>;

    /// Lists every persisted project group, sorted by name (M71 T4
    /// rehydration).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn project_groups(&self) -> Result<Vec<StoredProjectGroup>>;

    /// Reads up to `limit` most recently active sessions, newest first
    /// (M72 T2 rehydration).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn recent_sessions(&self, limit: usize) -> Result<Vec<StoredSessionRecord>>;

    /// Retention job: deletes unarchived sessions whose last activity is
    /// older than `now_ms - older_than_ms` and returns how many rows were
    /// removed (M72 T2 bounded retention, INV-13; archived sessions stay).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn prune_sessions(&self, older_than_ms: u64, now_ms: u64) -> Result<usize>;

    /// Reads every persisted correction, oldest update first (M70 T1
    /// rehydration; the table is INV-13-bounded by the correction cap in
    /// the daemon).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn match_corrections(&self) -> Result<Vec<StoredCorrection>>;

    /// Reads every learned alias, alphabetically (M70 T2 rehydration and
    /// the settings list).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn learned_aliases(&self) -> Result<Vec<StoredAlias>>;

    /// Upserts one artifact row (M131 T3; the id is
    /// `compose_artifact_id(sha256, name)`, so re-ingesting the same
    /// capture reuses the row — INV-14 exactly-once). Returns whether a
    /// new row was created.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn record_artifact(&self, artifact: &StoredArtifact) -> Result<bool>;

    /// Reads one artifact row by id (M131 T3 `get`).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn artifact(&self, id: &str) -> Result<Option<StoredArtifact>>;

    /// Lists up to `limit` most recently created artifacts, newest first
    /// (M131 T3 `list`).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn list_artifacts(&self, limit: usize) -> Result<Vec<StoredArtifact>>;

    /// Moves one artifact's state forward (M131 T3 `discard` and the
    /// M134/M140 transitions) and stamps `updated_ms`. Returns whether a
    /// row moved.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn set_artifact_state(&self, id: &str, state: &str, updated_ms: u64) -> Result<bool>;

    /// Records the durable artifact ↔ worktree ↔ branch mapping of one
    /// apply (M140 T3). Upserted on `artifact_id` (INV-14 exactly-once:
    /// a re-apply advances the same row's `head_sha`/`applied_ms`, it
    /// never duplicates). Returns whether the row was new.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn record_artifact_apply(&self, apply: &StoredArtifactApply) -> Result<bool>;

    /// Reads the apply mapping of one artifact (M140 T3); `None` until
    /// the artifact is applied.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn artifact_apply(&self, artifact_id: &str) -> Result<Option<StoredArtifactApply>>;

    /// Records the review result of one artifact (M142 T2/T3,
    /// `docs/milestones/M142.md`): the loop's pass/fail status, summary,
    /// bounded log and first failure excerpt. Upserted on `artifact_id`
    /// (INV-14 exactly-once: a re-review advances the same row — the
    /// artifact carries one current review status, never a pile). The
    /// caller owns the log cap (the store stores what it receives).
    /// Returns whether the row was new.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn record_artifact_review(&self, review: &StoredArtifactReview) -> Result<bool>;

    /// Reads the latest review of one artifact (M142 T2); `None` until
    /// the artifact was reviewed.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn artifact_review(&self, artifact_id: &str) -> Result<Option<StoredArtifactReview>>;

    /// Appends one provenance-ledger entry (M144 T1): the audit trail is
    /// append-only — every operation lands exactly one row, and the
    /// caller carries the content-free vocabulary (A2: the store refuses
    /// nothing it receives, but the entry type has no content field).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn record_ledger_entry(&self, entry: &StoredLedgerEntry) -> Result<()>;

    /// Reads the newest ledger entries (M144 T2's aggregation source;
    /// newest first, bounded by `limit`, INV-13).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn ledger_entries(&self, limit: usize) -> Result<Vec<StoredLedgerEntry>>;

    /// Prunes ledger entries older than the retention horizon (M144 T3).
    /// Returns how many rows were removed.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn prune_ledger(&self, older_than_ms: u64, now_ms: u64) -> Result<usize>;

    /// Deletes one artifact row (M131 T2 retention; the CAS blob's delete
    /// rides the service, which checks remaining references first).
    /// Returns whether a row was removed.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn delete_artifact(&self, id: &str) -> Result<bool>;

    /// Records a hand-off link between two sessions (M150 T3). The link is
    /// queryable from either endpoint so it is visible in both timelines
    /// (A2). Re-recording the same `(source, target, sha256)` edge is
    /// idempotent (INV-14: exactly-once user-visible effect — one link row
    /// per hand-off, not one per retry).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn record_handoff_link(&self, link: &StoredHandoffLink) -> Result<bool>;

    /// Lists the hand-off links visible from `session_id` — both the links
    /// where it is the source and the links where it is the target (M150 T3
    /// A2: "Linked sessions are visible in both timelines"), newest first.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn handoff_links_for_session(&self, session_id: &str) -> Result<Vec<StoredHandoffLink>>;

    /// Upserts one session note (M152 T1; the id is the primary key, so an
    /// edit through the same id rewrites the row — the created stamp and
    /// the anchor stay caller-owned). Returns whether a new row was
    /// created.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn upsert_note(&self, note: &StoredSessionNote) -> Result<bool>;

    /// Reads one session note by id (M152 T3's honest single-document
    /// read); `None` when the id is unknown.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn note(&self, id: &str) -> Result<Option<StoredSessionNote>>;

    /// Deletes one session note by id (M152 T3's removal path). Returns
    /// whether a row was removed.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn delete_note(&self, id: &str) -> Result<bool>;

    /// Lists up to `limit` notes anchored to `session_id`, newest first
    /// (M152 T1's per-session read; INV-13 bounded page).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn notes_for_session(&self, session_id: &str, limit: usize) -> Result<Vec<StoredSessionNote>>;

    /// Lists up to `limit` notes anchored to the workspace label `repo`,
    /// newest first (M152 T1's per-workspace read; INV-13 bounded page).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn notes_for_repo(&self, repo: &str, limit: usize) -> Result<Vec<StoredSessionNote>>;

    /// Searches the note bodies for `query` (M152 A1 "searchable"): a
    /// bounded substring match over the Markdown text, newest first. The
    /// caller supplies the limit (INV-13) and pre-validates the query is
    /// non-empty.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn search_notes(&self, query: &str, limit: usize) -> Result<Vec<StoredSessionNote>>;

    /// Upserts one session bookmark (M152 T1): the
    /// `(session, kind, target)` triple is the primary key, so
    /// re-bookmarking the same target rewrites the row's label/stamps and
    /// never duplicates (INV-14 exactly-once). Returns whether a new row
    /// was created.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn upsert_bookmark(&self, bookmark: &StoredSessionBookmark) -> Result<bool>;

    /// Deletes one session bookmark by id (the un-bookmark action). Returns
    /// whether a row was removed.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn delete_bookmark(&self, id: &str) -> Result<bool>;

    /// Lists up to `limit` bookmarks of `session_id`, newest first (M152
    /// T1's per-session bookmark read; INV-13 bounded page).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn bookmarks_for_session(
        &self,
        session_id: &str,
        limit: usize,
    ) -> Result<Vec<StoredSessionBookmark>>;

    /// Mirrors one prompt-library scan into the index (M149 T1:
    /// "indexed in the store"): upserts every row by `name` and prunes
    /// the rows whose name is absent from `rows` (the folder stays the
    /// source of truth). Idempotent (INV-14): re-syncing the same scan
    /// rewrites nothing observable except the `updated_ms` stamp the
    /// caller supplied. Returns the live row count.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn sync_prompt_index(&self, rows: &[StoredPromptIndex]) -> Result<usize>;

    /// Lists the prompt-library index rows, name-ordered (M149 T1/T2 —
    /// the search and render surfaces read the mirror, the scan feeds
    /// it).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn prompt_index(&self) -> Result<Vec<StoredPromptIndex>>;

    /// Upserts one sync record (M207 T1: "conflict-free replication …
    /// last-writer-wins by key with vector clocks") — the durable
    /// per-`(category, key)` row the sync engine's anti-entropy rounds
    /// read and write.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn save_sync_record(&self, record: &StoredSyncRecord) -> Result<()>;

    /// Loads every sync record, ordered by `(category, key)` (M207 T1
    /// rehydration and the anti-entropy state snapshot).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn load_sync_records(&self) -> Result<Vec<StoredSyncRecord>>;

    /// Upserts one paired device (M207 T1 pairing; the trust registry the
    /// handshake checks before any state moves).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn remember_sync_device(&self, device: &StoredSyncDevice) -> Result<()>;

    /// Lists every paired device, oldest pairing first (M207 T2 device
    /// management).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn list_sync_devices(&self) -> Result<Vec<StoredSyncDevice>>;

    /// Revokes one paired device (M207 T2: "revoke devices"); returns
    /// whether a paired, not-yet-revoked row matched. A revoked device's
    /// next handshake is refused (A1).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn revoke_sync_device(&self, device_id: &str, revoked_at_ms: u64) -> Result<bool>;

    /// Enables or disables one sync category (M207 T2: "per-category
    /// toggles"); unknown categories are recorded as-is so the toggle
    /// list round-trips.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn set_sync_category_enabled(&self, category: &str, enabled: bool) -> Result<()>;

    /// Reads the per-category toggles (M207 T2); a category with no row
    /// defaults to enabled.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn sync_category_enableds(&self) -> Result<Vec<(String, bool)>>;

    /// Records one agent-provenance row (M195 T1, `docs/milestones/
    /// M195.md`). The `(artifact_id, patch_id)` identity upserts in place
    /// (INV-14: a re-apply refreshes the same row, never duplicates it).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn record_provenance(&self, entry: &StoredProvenance) -> Result<()>;

    /// Reads the provenance rows that match the query, newest first
    /// (T1's report source; bounded by the query's limit, INV-13).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn provenance_entries(&self, query: &ProvenanceQuery) -> Result<Vec<StoredProvenance>>;

    /// Reads every row's patch-id identity (T3's rebuild input).
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn provenance_patch_ids(&self) -> Result<Vec<ProvenancePatchId>>;

    /// Re-links rows to their rewritten commits (T3). Returns how many
    /// rows moved.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails.
    fn relink_provenance(&self, updates: &[ProvenanceRelink]) -> Result<usize>;

    /// Removes every collected-data category in one call (M163 T3's
    /// delete-all, `docs/milestones/M163.md`) and reports the per-category
    /// row counts. The user-owned configuration rows (settings, mutes,
    /// repo bindings, project groups, sync devices and toggles) are
    /// deliberately kept so the daemon stays usable after the wipe; the
    /// CAS blobs and the log/chart files are wiped by the caller — this
    /// method only owns the metadata rows.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying storage fails; the wipe is
    /// transactional (either every category is cleared or none is).
    fn wipe_user_data(&self) -> Result<WipeCounts>;
}

/// The per-category row counts one `wipe_user_data` removed (the M163
/// delete-all receipt — the Privacy pane's "what was deleted" answer and
/// the `storage.wipe` wire result's backing counts).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct WipeCounts {
    /// The bounded event-log rows.
    pub events: u64,
    /// The delivered-notification receipts.
    pub notifications: u64,
    /// The session records (agent sessions and the v1 registry rows).
    pub sessions: u64,
    /// The attention-inbox rows.
    pub attention_items: u64,
    /// The user's matching corrections.
    pub corrections: u64,
    /// The learned aliases.
    pub aliases: u64,
    /// The artifact metadata rows (the blobs are the CAS's own wipe).
    pub artifacts: u64,
    /// The artifact ↔ worktree ↔ branch apply mappings.
    pub artifact_applies: u64,
    /// The artifact review results.
    pub artifact_reviews: u64,
    /// The append-only undo-ledger rows.
    pub ledger_entries: u64,
    /// The hand-off links.
    pub handoff_links: u64,
    /// The session notes.
    pub notes: u64,
    /// The session bookmarks.
    pub bookmarks: u64,
    /// The prompt-library index rows.
    pub prompt_index: u64,
    /// The replicated sync records.
    pub sync_records: u64,
    /// The agent provenance rows.
    pub provenance: u64,
}
