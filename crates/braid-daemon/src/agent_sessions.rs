//! The agent-session registry (M72, `docs/milestones/M72.md`): the durable
//! `Session` layer unifying browser conversations, CLI agent runs and
//! editor agents with stable ids and lifecycle events.
//!
//! > **T1.** Derive from adapters, ASP and process signals.
//! > **T2.** Persist sessions and turns (bounded retention) in the store;
//! > reconcile on restart (resume vs new), merge duplicates, expire with
//! > TTL.
//! > **T3.** Notification dedup, mutes and bindings operate on sessions;
//! > tab keys stay transport identifiers.
//! > **T4.** `session.list/get/archive` methods and events.
//!
//! The registry is pure state (the actor owns it); persistence rides the
//! effects executor as [`braid_store::WriteOp`] batches, and the events
//! flow through a bounded broadcast ring (the M40 turn-channel pattern,
//! INV-13).

use braid_model::session_identity::{
    SESSION_TTL_MS, SessionKind, SessionRecord, SessionStatus, compose_session_id,
};
use braid_store::{StoredSessionRecord, WriteOp};
use std::collections::BTreeMap;
use tokio::sync::broadcast;

/// Hard cap for the live registry (INV-13: bounded; the oldest-activity
/// non-archived record evicts first).
pub const SESSION_REGISTRY_CAP: usize = 512;
/// Durable retention (T2 "bounded retention"): unarchived sessions whose
/// last activity ages past this window are pruned from the store.
pub const SESSION_RETENTION_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// The lifecycle event kinds (T4): started, updated, archived, expired.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEventKind {
    /// First observation of the session.
    Started,
    /// Any observation that changed the record.
    Updated,
    /// The user archived the session.
    Archived,
    /// The TTL sweep expired the session.
    Expired,
}

/// One lifecycle event (T4).
#[derive(Debug, Clone)]
pub struct SessionEvent {
    /// The stable session id.
    pub session_id: String,
    /// What happened.
    pub kind: SessionEventKind,
    /// Epoch-ms when the event fired.
    pub at_ms: u64,
}

/// The bounded publish/subscribe handle for session events (T4; the
/// [`crate::turn::TurnEventsHandle`] pattern).
pub struct SessionEventsHandle {
    tx: broadcast::Sender<SessionEvent>,
}

impl Default for SessionEventsHandle {
    fn default() -> Self {
        Self::new(256)
    }
}

impl SessionEventsHandle {
    /// A handle with a bounded ring of `cap`.
    #[must_use]
    pub fn new(cap: usize) -> Self {
        let (tx, _rx) = broadcast::channel(cap.max(1));
        Self { tx }
    }

    /// Subscribes to the lifecycle events.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<SessionEvent> {
        self.tx.subscribe()
    }

    /// Publishes one event; with no subscribers the event is dropped
    /// (bounded ring back-pressure, INV-13).
    pub fn publish(&self, event: SessionEvent) {
        let _ = self.tx.send(event); // no-subscriber drops are the designed back-pressure.
    }
}

/// The dashboard summary one session renders as (A3: one uniform shape
/// for web, CLI and editor sessions).
#[derive(Debug, Clone, PartialEq)]
pub struct SessionSummary {
    /// The stable session id.
    pub id: String,
    /// The reporting kind (`web` / `cli` / `editor` via [`SessionKind`]).
    pub kind: SessionKind,
    /// The agent/platform id.
    pub agent_id: String,
    /// The profile scope.
    pub profile: String,
    /// The conversation id or URL/ASP-session fallback.
    pub conversation_id: String,
    /// The bound repository, when known.
    pub repo: Option<String>,
    /// The reporter title, when published (titles only, T4).
    pub title: Option<String>,
    /// The start stamp (survives merges and restarts, A1).
    pub started_at_ms: u64,
    /// The last activity stamp.
    pub last_activity_ms: u64,
    /// The honest aged status (INV-15).
    pub status: SessionStatus,
    /// The bounded turn count.
    pub turn_count: usize,
    /// The announced artifact count.
    pub artifact_count: u32,
    /// The user-actioned terminal state.
    pub archived: bool,
}

/// The in-memory registry (T2): keyed by the stable session id, capped,
/// with the durable mirror ops the caller batches into the store.
#[derive(Default)]
pub struct SessionRegistry {
    records: BTreeMap<String, SessionRecord>,
    events: SessionEventsHandle,
}

/// The identity seed of one [`SessionRegistry::observe`] call (T1): the
/// identity-grammar inputs plus the optional binding/title the record
/// carries. Borrowed, so the caller keeps its strings.
pub struct SessionSeed<'a> {
    /// The reporting kind (`web` / `cli` / `editor`).
    pub kind: &'a SessionKind,
    /// The agent/platform id.
    pub agent_id: &'a str,
    /// The profile scope.
    pub profile: &'a str,
    /// The conversation id or URL/ASP-session fallback.
    pub conversation: &'a str,
    /// The bound repository, when known.
    pub repo: Option<&'a str>,
    /// The reporter title, when published (titles only, T4).
    pub title: Option<&'a str>,
}

impl SessionRegistry {
    /// An empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Observes one session (T1 derivation + T2 merge): the stable id
    /// comes from the identity grammar, an existing record merges (A1:
    /// restart-stable), a fresh record starts (publishes `Started`).
    /// `Ok(None)` when the record existed and nothing changed beyond
    /// activity — the caller can skip the store op.
    ///
    /// # Errors
    ///
    /// Returns an error only through the store-op serialization helper
    /// (`session_upsert_op`); the observation itself is infallible.
    pub fn observe(&mut self, seed: &SessionSeed<'_>, now_ms: u64) -> Option<&SessionRecord> {
        let SessionSeed {
            kind,
            agent_id,
            profile,
            conversation,
            repo,
            title,
        } = *seed;
        let id = compose_session_id(kind, agent_id, profile, conversation);
        let fresh = !self.records.contains_key(&id);
        if fresh && self.records.len() >= SESSION_REGISTRY_CAP {
            // INV-13: evict the oldest non-archived activity.
            let victim = self
                .records
                .values()
                .filter(|record| !record.archived)
                .min_by_key(|record| record.last_activity_ms)
                .map(|record| record.id.clone());
            if let Some(victim) = victim {
                self.records.remove(&victim);
            } else {
                self.records.pop_first();
            }
        }
        let event_kind = if fresh {
            SessionEventKind::Started
        } else {
            SessionEventKind::Updated
        };
        let record = self
            .records
            .entry(id.clone())
            .and_modify(|record| {
                record.observe(SessionStatus::Live, repo, title, now_ms);
            })
            .or_insert_with(|| {
                SessionRecord::new(*kind, agent_id, profile, conversation, repo, title, now_ms)
            });
        self.events.publish(SessionEvent {
            session_id: id,
            kind: event_kind,
            at_ms: now_ms,
        });
        Some(record)
    }

    /// Observes one CLI agent process (T1 process signals): the
    /// conversation key is the process identity, so a restarted process is
    /// honestly a new run.
    pub fn observe_cli_process(
        &mut self,
        agent_id: &str,
        pid: u32,
        repo: Option<&str>,
        title: Option<&str>,
        now_ms: u64,
    ) -> Option<&SessionRecord> {
        self.observe(
            &SessionSeed {
                kind: &SessionKind::Cli,
                agent_id,
                profile: braid_proto::DEFAULT_PROFILE_ID,
                conversation: &format!("pid-{pid}"),
                repo,
                title,
            },
            now_ms,
        )
    }

    /// Archives one session (T4): terminal, evented, persisted by the
    /// caller through the returned record change. `false` when unknown.
    pub fn archive(&mut self, id: &str, now_ms: u64) -> bool {
        let Some(record) = self.records.get_mut(id) else {
            return false;
        };
        record.archive();
        self.events.publish(SessionEvent {
            session_id: id.to_string(),
            kind: SessionEventKind::Archived,
            at_ms: now_ms,
        });
        true
    }

    /// The TTL sweep (T2): expires records whose last activity aged past
    /// [`SESSION_TTL_MS`] (archived sessions survive the sweep) and
    /// returns their ids for the durable delete ops.
    pub fn sweep(&mut self, now_ms: u64) -> Vec<String> {
        let expired: Vec<String> = self
            .records
            .values()
            .filter(|record| {
                !record.archived && now_ms.saturating_sub(record.last_activity_ms) > SESSION_TTL_MS
            })
            .map(|record| record.id.clone())
            .collect();
        for id in &expired {
            self.records.remove(id);
            self.events.publish(SessionEvent {
                session_id: id.clone(),
                kind: SessionEventKind::Expired,
                at_ms: now_ms,
            });
        }
        expired
    }

    /// Merges one rehydrated record (T2 reconcile: resume vs new). The
    /// newer activity wins; duplicates (the same id from an older mirror
    /// and a newer report) collapse into one.
    pub fn rehydrate(&mut self, record: SessionRecord) {
        let merged = match self.records.get(&record.id) {
            Some(existing) if existing.last_activity_ms >= record.last_activity_ms => None,
            _ => Some(record),
        };
        if let Some(record) = merged {
            self.records.insert(record.id.clone(), record);
        }
    }

    /// The uniform summaries (A3), deterministic: live first by newest
    /// activity, archived last by newest activity. `kind` filters on the
    /// wire vocabulary (`web`/`cli`/`editor`), `status` on `archived` or
    /// the [`SessionStatus`] vocabulary.
    #[must_use]
    pub fn list(&self, kind: Option<&str>, status: Option<&str>) -> Vec<SessionSummary> {
        let mut summaries: Vec<SessionSummary> = self
            .records
            .values()
            .filter(|record| kind.is_none_or(|want| record.kind.as_str() == want))
            .filter(|record| match status {
                None => true,
                Some("archived") => record.archived,
                Some(want) => {
                    !record.archived
                        && SessionStatus::parse(want).is_some_and(|state| record.status == state)
                }
            })
            .map(SessionSummary::from_record)
            .collect();
        summaries.sort_by(|a, b| {
            a.archived
                .cmp(&b.archived)
                .then(b.last_activity_ms.cmp(&a.last_activity_ms))
                .then(a.id.cmp(&b.id))
        });
        summaries
    }

    /// One summary by id (T4 `session.get`); honest absence (`None`).
    #[must_use]
    pub fn summary(&self, id: &str) -> Option<SessionSummary> {
        self.records.get(id).map(SessionSummary::from_record)
    }

    /// One full record by id (M95 `session.timeline`'s read seam); honest
    /// absence (`None`). The caller must not mutate through it — the
    /// mutation seams ride [`Self::summary_mut`].
    #[must_use]
    pub fn record(&self, id: &str) -> Option<&SessionRecord> {
        self.records.get(id)
    }

    /// Mutable record access for the mutation seams (the sync-path turn
    /// stamps); the caller persists through `session_upsert_op`.
    pub fn summary_mut(&mut self, id: &str) -> Option<&mut SessionRecord> {
        self.records.get_mut(id)
    }

    /// Subscribes to the lifecycle events (T4).
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<SessionEvent> {
        self.events.subscribe()
    }

    /// The number of live records.
    #[must_use]
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether the registry is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

impl SessionSummary {
    /// Projects one record onto the uniform summary (A3).
    #[must_use]
    pub fn from_record(record: &SessionRecord) -> Self {
        Self {
            id: record.id.clone(),
            kind: record.kind,
            agent_id: record.agent_id.clone(),
            profile: record.profile.clone(),
            conversation_id: record.conversation_id.clone(),
            repo: record.repo.clone(),
            title: record.title.clone(),
            started_at_ms: record.started_at_ms,
            last_activity_ms: record.last_activity_ms,
            status: record.status,
            turn_count: record.turns.len(),
            artifact_count: record.artifact_count,
            archived: record.archived,
        }
    }

    /// The wire vocabulary of the kind.
    #[must_use]
    pub fn kind_str(&self) -> &'static str {
        self.kind.as_str()
    }
}

/// The session-scoped alert dedup id (A2): `(session, turn, kind)` — the
/// tab-id reuse across conversations cannot collide because the session
/// id, not the tab id, keys the exactly-once set (INV-14).
#[must_use]
pub fn session_alert_dedup_id(session_id: &str, turn_epoch: u64, kind: u8) -> String {
    format!("session|{session_id}|{turn_epoch}|{kind}")
}

/// The durable upsert op for one record (T2; the mirror the effects
/// executor batches into the store).
///
/// # Errors
///
/// Returns an error when the record fails to serialize (the caller logs
/// and skips; the in-memory registry stays authoritative).
pub fn session_upsert_op(record: &SessionRecord) -> Result<WriteOp, serde_json::Error> {
    let document = serde_json::to_string(record)?;
    Ok(WriteOp::UpsertSession {
        record: StoredSessionRecord {
            id: record.id.clone(),
            document,
            last_activity_ms: record.last_activity_ms,
            archived: record.archived,
        },
    })
}
