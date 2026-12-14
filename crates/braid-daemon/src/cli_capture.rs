//! The M153 daemon capture seam (`docs/milestones/M153.md`): "Watch
//! worktrees of CLI sessions; snapshot changes at turn boundaries as
//! artifacts (diff against session base); offer review/apply/undo."
//!
//! ## Signal path
//!
//! CLI agents report through the ASP pipeline (M54/M55/M56); an ASP
//! session leaving `Working` **is** the turn boundary. The registry actor
//! detects the transition while applying the report (the sticky session
//! store remembers the previous state) and publishes a
//! [`CliTurnSignal`] on this module's bounded ring; the worker below
//! turns each signal into a reviewable patch artifact.
//!
//! ## Exactly-once (INV-14)
//!
//! One boundary produces at most one capture: the boundary is detected at
//! the state transition (a repeated `Idle` report is not a boundary), the
//! content-addressed artifact id dedupes identical re-captures, and the
//! T2 commit links are tracked per session so a cumulative snapshot never
//! links the same commit twice.
//!
//! ## Quotas (A2, INV-13)
//!
//! "Disk usage stays within configured quotas": the ingest rides the
//! artifact store's quota seam, the per-turn patch is capped by
//! [`CliCapturePolicy::max_patch_bytes`], and the tracked-session map is
//! bounded by [`MAX_TRACKED_SESSIONS`] with stalest-first eviction.
//!
//! ## INV-01
//!
//! The git plumbing is blocking subprocess work: the worker moves it to
//! `spawn_blocking` and never holds a lock or the runtime across it.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use braid_git::cli_capture::{CaptureCaps, CliTurnSnapshot, CommitRef, capture_turn, head_sha};
use braid_model::artifact::{ArtifactKind, ArtifactOrigin};
use braid_store::StoredLedgerEntry;
use braid_store::artifacts::{ArtifactService, IngestRequest, now_ms};
use tokio::sync::watch;

/// The bounded signal ring (INV-13): at most this many turn boundaries in
/// flight; a captured-out worker drops the oldest instead of growing.
pub const SIGNALS_CHANNEL_CAP: usize = 256;

/// The bounded tracked-session map (INV-13): stalest-first eviction.
pub const MAX_TRACKED_SESSIONS: usize = 64;

/// The ledger operation vocabulary extension (M153 T2): the M144 audit
/// trail links artifact → commit → agent with one `cli_commit` entry per
/// agent commit, alongside the `apply|review|publish|undo` operations.
pub const LEDGER_OPERATION_CLI_COMMIT: &str = "cli_commit";

/// One CLI session sighting: every ASP report with a bound repository
/// flows through here. `boundary` marks the turn end (a session leaving
/// `Working` — the moment the capture snaps); the other sightings anchor
/// the turn base (the HEAD the turn started from) so the boundary's diff
/// covers exactly what the agent did this turn. Everything here is
/// metadata the reporter already published — no argv, no conversation
/// content (M53 A2 privacy posture).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CliTurnSignal {
    /// The ASP session id (the stable conversation identity, M72).
    pub session_id: String,
    /// The reporting agent id (`claude-code`, `codex-cli`, …).
    pub agent: String,
    /// The repository the session is bound to (the resolved git root).
    pub repo: PathBuf,
    /// The sticky branch hint, when the reporter published one.
    pub branch: Option<String>,
    /// `true` when the session left `Working` (the turn boundary).
    pub boundary: bool,
    /// When the sighting was observed (epoch ms).
    pub at_ms: u64,
}

/// The bounded CLI turn-boundary ring (the twin of the agent-event and
/// turn-event handles; the registry actor publishes, the worker
/// subscribes).
#[derive(Clone)]
pub struct CliTurnSignalsHandle {
    tx: tokio::sync::broadcast::Sender<CliTurnSignal>,
}

impl Default for CliTurnSignalsHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl CliTurnSignalsHandle {
    /// A fresh ring with no subscribers.
    #[must_use]
    pub fn new() -> Self {
        let (tx, _rx) = tokio::sync::broadcast::channel(SIGNALS_CHANNEL_CAP);
        Self { tx }
    }

    /// Publishes one boundary; a missing subscriber (the worker is off)
    /// simply drops the signal — publishing is never an error here.
    pub fn publish(&self, signal: &CliTurnSignal) {
        let _ = self.tx.send(signal.clone()); // no receiver: capture stays off.
    }

    /// Subscribes to the boundary ring.
    #[must_use]
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<CliTurnSignal> {
        self.tx.subscribe()
    }

    /// The current subscriber count (tests / diagnostics).
    #[must_use]
    pub fn receiver_count(&self) -> usize {
        self.tx.receiver_count()
    }
}

/// The capture policy (INV-09 posture: local-only git reads are the
/// product's core function, so capture is on by default; the `[cli_capture]`
/// section turns it off and bounds the patch size).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CliCapturePolicy {
    /// Capture turn boundaries at all (the config's `enabled`).
    pub enabled: bool,
    /// The per-turn patch cap in bytes (the config's `max_patch_bytes`).
    pub max_patch_bytes: usize,
}

impl Default for CliCapturePolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            max_patch_bytes: braid_git::cli_capture::DEFAULT_MAX_PATCH_BYTES,
        }
    }
}

impl CliCapturePolicy {
    /// The capture caps the policy implies (T3).
    #[must_use]
    pub fn caps(&self) -> CaptureCaps {
        CaptureCaps {
            max_patch_bytes: self.max_patch_bytes,
        }
    }
}

/// One tracked CLI session: the anchored base and the exactly-once cursor
/// for the T2 commit links.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedCliSession {
    /// The reporting agent id.
    pub agent: String,
    /// The bound repository.
    pub repo: PathBuf,
    /// The session base (HEAD at the first sighting); `None` until the
    /// first capture anchored it.
    pub base_sha: Option<String>,
    /// The newest agent commit already linked into the ledger (T2,
    /// exactly-once). Commits after this one in a snapshot are new.
    pub linked_through: Option<String>,
    /// How many snapshots this session produced (artifact naming).
    pub captures: usize,
    /// The last capture or sighting time (the eviction clock).
    pub last_seen_ms: u64,
}

/// What the planner decided for one boundary (INV-15: skips carry their
/// reason).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureDecision {
    /// Ingest one snapshot (the worker performs the side effects). Boxed:
    /// the plan dwarfs the `Skip` variant (pedantic `large_enum_variant`).
    Capture(Box<CapturePlan>),
    /// Nothing to do, with the visible reason.
    Skip {
        /// Why the boundary produced no artifact.
        reason: String,
    },
}

/// One planned capture: everything the ingest needs, side-effect free.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturePlan {
    /// The ASP session id.
    pub session_id: String,
    /// The reporting agent id.
    pub agent: String,
    /// The bound repository.
    pub repo: PathBuf,
    /// The artifact file name (`cli-<agent>-turn-<n>.patch`).
    pub artifact_name: String,
    /// The snapshot to ingest.
    pub snapshot: CliTurnSnapshot,
    /// Only the agent commits not linked yet (T2, exactly-once).
    pub new_commits: Vec<CommitRef>,
}

/// The per-session capture planner: anchors bases, dedupes commit links
/// and bounds the tracked map. Pure — the worker supplies the snapshot.
#[derive(Debug, Default)]
pub struct CliCaptureState {
    sessions: BTreeMap<String, TrackedCliSession>,
}

impl CliCaptureState {
    /// An empty planner.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// How many sessions are tracked (INV-13 evidence).
    #[must_use]
    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    /// Whether the map is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    /// Whether one session id is tracked.
    #[must_use]
    pub fn tracks(&self, session_id: &str) -> bool {
        self.sessions.contains_key(session_id)
    }

    /// Anchors (or refreshes) one session sighting, evicting the stalest
    /// entry when the cap is exceeded (INV-13).
    pub fn observe_session(&mut self, signal: &CliTurnSignal, now_ms: u64) {
        if self.sessions.len() >= MAX_TRACKED_SESSIONS
            && !self.sessions.contains_key(&signal.session_id)
            && let Some(stalest) = self
                .sessions
                .iter()
                .min_by_key(|(_, session)| session.last_seen_ms)
                .map(|(session_id, _)| session_id.clone())
        {
            let _ = self.sessions.remove(&stalest); // INV-13 eviction; nothing to handle.
        }
        let entry = self
            .sessions
            .entry(signal.session_id.clone())
            .or_insert_with(|| TrackedCliSession {
                agent: signal.agent.clone(),
                repo: signal.repo.clone(),
                base_sha: None,
                linked_through: None,
                captures: 0,
                last_seen_ms: now_ms,
            });
        entry.agent.clone_from(&signal.agent);
        entry.repo.clone_from(&signal.repo);
        entry.last_seen_ms = entry.last_seen_ms.max(now_ms);
    }

    /// Anchors one session's turn base at `head_sha` (the HEAD the turn
    /// started from), evicting the stalest entry when the cap is exceeded
    /// (INV-13). Non-boundary sightings land here.
    pub fn anchor(&mut self, signal: &CliTurnSignal, head_sha: &str, now_ms: u64) {
        self.observe_session(signal, now_ms);
        if let Some(entry) = self.sessions.get_mut(&signal.session_id) {
            entry.base_sha = Some(head_sha.to_string());
        }
    }

    /// Plans one boundary (pure). A `None` snapshot (clean tree) still
    /// anchors the session so its next boundary diffs from the right base.
    ///
    /// The turn base comes from the anchor path (the turn's starting HEAD);
    /// a session seen only at its boundary anchors from the snapshot's own
    /// base (the plumbing's HEAD-at-capture) — later turns re-anchor at
    /// their first sighting, so the diff stays scoped to the turn's work.
    pub fn plan_capture(
        &mut self,
        signal: &CliTurnSignal,
        snapshot: Option<&CliTurnSnapshot>,
        now_ms: u64,
    ) -> CaptureDecision {
        let Some(snapshot) = snapshot else {
            self.observe_session(signal, now_ms);
            return CaptureDecision::Skip {
                reason: "the working tree matches the turn base — nothing to capture".to_string(),
            };
        };
        self.observe_session(signal, now_ms);
        let Some(entry) = self.sessions.get_mut(&signal.session_id) else {
            // Unreachable in practice — observe_session just anchored the
            // session — but the honest fallback never panics (INV-15).
            return CaptureDecision::Skip {
                reason: "the capture session vanished between anchor and plan".to_string(),
            };
        };
        if entry.base_sha.is_none() {
            entry.base_sha = Some(snapshot.base_sha.clone());
        }

        // T2, exactly-once: only commits after the already-linked cursor
        // are proposed. The cursor filter applies only when the snapshot
        // still lists the cursor (a session without re-anchors produces
        // cumulative snapshots); turn-scoped snapshots (the anchor path
        // re-bases every turn) never list it, and every commit they list
        // is new by construction.
        let new_commits = match entry.linked_through.as_ref() {
            Some(cursor) if snapshot.commits.iter().any(|commit| commit.sha == *cursor) => snapshot
                .commits
                .iter()
                .skip_while(|commit| commit.sha != *cursor)
                .skip(1)
                .cloned()
                .collect(),
            _ => snapshot.commits.clone(),
        };
        if snapshot.is_empty() && new_commits.is_empty() {
            return CaptureDecision::Skip {
                reason: "the snapshot carries no patch and no new commits".to_string(),
            };
        }
        entry.captures = entry.captures.saturating_add(1);
        entry.last_seen_ms = entry.last_seen_ms.max(now_ms);
        let captures = entry.captures;
        entry.linked_through = Some(snapshot.head_sha.clone());
        CaptureDecision::Capture(Box::new(CapturePlan {
            session_id: signal.session_id.clone(),
            agent: signal.agent.clone(),
            repo: signal.repo.clone(),
            artifact_name: format!("cli-{}-turn-{captures}.patch", slug(&signal.agent)),
            snapshot: snapshot.clone(),
            new_commits,
        }))
    }
}

/// The artifact-name-safe form of an agent id (ids are kebab by
/// convention; anything else loses its punctuation here).
fn slug(agent: &str) -> String {
    agent
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' {
                ch
            } else {
                '-'
            }
        })
        .collect()
}

/// The worker body for one signal: capture (blocking, INV-01) → plan →
/// ingest → ledger. Returns the decision for logging.
///
/// # Errors
///
/// Returns the ingest error only for diagnostics; the caller logs it and
/// keeps the worker alive (a failed capture must not stop the loop).
pub async fn handle_turn_signal(
    service: &Arc<ArtifactService>,
    state: &mut CliCaptureState,
    policy: &CliCapturePolicy,
    signal: &CliTurnSignal,
) -> Result<CaptureDecision> {
    if !policy.enabled {
        return Ok(CaptureDecision::Skip {
            reason: "[cli_capture] enabled is false".to_string(),
        });
    }
    // The anchoring pass: a mid-turn sighting pins the turn base at the
    // current HEAD so the boundary's diff covers exactly this turn's work.
    if signal.boundary {
        // An unknown session passes the empty base: the plumbing anchors
        // the first snapshot at HEAD (the "session start" semantics).
        let base = state.base_of(&signal.session_id).unwrap_or_default();
        let repo = signal.repo.clone();
        let caps = policy.caps();
        let snapshot = tokio::task::spawn_blocking(move || capture_turn(&repo, &base, &caps))
            .await
            .map_err(|err| anyhow::anyhow!("capture task panicked: {err}"))??;
        let decision = state.plan_capture(signal, snapshot.as_ref(), now_ms());
        if let CaptureDecision::Capture(plan) = &decision {
            ingest_plan(service, plan.as_ref()).await?;
        }
        Ok(decision)
    } else {
        let repo = signal.repo.clone();
        let head = tokio::task::spawn_blocking(move || head_sha(&repo))
            .await
            .map_err(|err| anyhow::anyhow!("anchor task panicked: {err}"))?;
        match head {
            Ok(head) => {
                state.anchor(signal, &head, now_ms());
                Ok(CaptureDecision::Skip {
                    reason: "the turn is running — the base is anchored".to_string(),
                })
            }
            Err(err) => Err(anyhow::anyhow!("anchoring the turn base: {err:#}")),
        }
    }
}

impl CliCaptureState {
    /// The anchored base of one tracked session (`None` when unanchored).
    #[must_use]
    pub fn base_of(&self, session_id: &str) -> Option<String> {
        self.sessions
            .get(session_id)
            .and_then(|session| session.base_sha.clone())
    }
}

/// Ingests one planned snapshot (T1: the artifact lands in the shared
/// store — kind `patch`, origin `cli_ingest`, session-bound — so the
/// existing review/apply/undo surfaces apply unchanged) and records the
/// T2 commit links.
///
/// # Errors
///
/// [`anyhow::Error`] for ingest (quota, CAS) and ledger failures.
async fn ingest_plan(service: &Arc<ArtifactService>, plan: &CapturePlan) -> Result<()> {
    let request = IngestRequest {
        name: plan.artifact_name.clone(),
        kind: ArtifactKind::Patch,
        bytes: plan.snapshot.patch.clone(),
        session: Some(plan.session_id.clone()),
        platform: plan.agent.clone(),
        url: None,
        repo: plan
            .repo
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()),
        worktree: None,
        origin: ArtifactOrigin::CliIngest,
    };
    let service_for_ingest = Arc::clone(service);
    let request_clone = request;
    let ingested = tokio::task::spawn_blocking(move || service_for_ingest.ingest(&request_clone))
        .await
        .map_err(|err| anyhow::anyhow!("ingest task panicked: {err}"))??;
    tracing::info!(
        artifact = %ingested.id,
        session = %plan.session_id,
        agent = %plan.agent,
        truncated = plan.snapshot.patch_truncated,
        "cli turn captured (M153 T1)"
    );
    // T2: link the agent's commits (exactly-once, INV-14) through the
    // ledger — one `cli_commit` entry per new commit.
    if !plan.new_commits.is_empty() {
        let entries: Vec<StoredLedgerEntry> = plan
            .new_commits
            .iter()
            .map(|commit| StoredLedgerEntry {
                artifact_id: ingested.id.clone(),
                operation: LEDGER_OPERATION_CLI_COMMIT.to_string(),
                detail: format!("{} {}", commit.sha, commit.subject),
                base_sha: plan.snapshot.base_sha.clone(),
                result_sha: commit.sha.clone(),
                worktree: String::new(),
                at_ms: now_ms(),
            })
            .collect();
        emit_ledger_entries(service, entries).await?;
    }
    Ok(())
}

/// Records the T2 commit links through the store seam (the review
/// worker's direct-store pattern; no actor round-trip — the worker owns
/// the service handle).
///
/// # Errors
///
/// [`anyhow::Error`] when the store is poisoned or a write fails.
async fn emit_ledger_entries(
    service: &Arc<ArtifactService>,
    entries: Vec<StoredLedgerEntry>,
) -> Result<()> {
    let service_for_write = Arc::clone(service);
    tokio::task::spawn_blocking(move || -> Result<()> {
        let store_arc = service_for_write.store();
        let store = store_arc
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
        for entry in entries {
            store.record_ledger_entry(&entry)?;
        }
        Ok(())
    })
    .await
    .map_err(|err| anyhow::anyhow!("ledger task panicked: {err}"))??;
    Ok(())
}

/// Spawns the capture worker (INV-01: the loop owns its task). Exits on
/// shutdown. Signals published before the worker starts are not replayed
/// (the ring is live-only, like every other event handle here).
pub fn spawn_cli_capture_worker(
    service: Arc<ArtifactService>,
    policy: CliCapturePolicy,
    signals: CliTurnSignalsHandle,
    mut shutdown: watch::Receiver<bool>,
) {
    tokio::spawn(async move {
        let mut rx = signals.subscribe();
        let mut state = CliCaptureState::new();
        tracing::debug!("cli capture worker started (M153)");
        loop {
            let signal = tokio::select! {
                () = crate::actors::supervisor::shutdown_signal(&mut shutdown) => {
                    tracing::debug!("cli capture worker draining on shutdown");
                    break;
                }
                signal = rx.recv() => match signal {
                    Ok(signal) => signal,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(count)) => {
                        tracing::warn!(dropped = count, "cli capture ring lagged; boundaries skipped");
                        continue;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                },
            };
            match handle_turn_signal(&service, &mut state, &policy, &signal).await {
                Ok(CaptureDecision::Capture(plan)) => {
                    tracing::debug!(
                        session = %plan.session_id,
                        artifact = %plan.artifact_name,
                        "cli capture planned and ingested"
                    );
                }
                Ok(CaptureDecision::Skip { reason }) => {
                    tracing::debug!(session = %signal.session_id, reason = %reason, "cli capture skipped");
                }
                Err(err) => {
                    tracing::warn!(
                        session = %signal.session_id,
                        error = %err,
                        "cli capture failed; the turn keeps its state"
                    );
                }
            }
        }
    });
}
