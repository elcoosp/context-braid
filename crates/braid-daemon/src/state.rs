//! Daemon session state, the dashboard builder and the H-026 off-lock
//! refresh pipeline.
//!
//! M0 hardening (`docs/milestones/M0.md` WP-3): bounded per-tab maps with
//! pruning alongside the 180 s expiry (H-021), blocking dashboard work run
//! outside the state write lock from an input snapshot (H-026) and a
//! window-scoped tab→repo history key (H-061).
//!
//! M13 (`docs/milestones/M13.md`): the per-tab maps are replaced by bounded
//! TTL/LRU caches keyed by the stable [`session::TabKey`] (T1), durable
//! families (mutes, bindings, notification dedup) mirror into the
//! [`braid_store::BraidStore`] behind the effects executor (T2) and the
//! per-browser `session_epoch` detaches reused tab ids after a restart
//! (A3).

use anyhow::Result;
use braid_git::discovery::DiscoveredRepo;
use braid_model::remote_host::{RemoteHostPolicy, RemoteHostRegistry};
use braid_model::{BraidConfig, ProjectDirectory, RepoRecency, TabContextPayload};
use braid_platform::PlatformHandles;
use braid_store::{BindingKey, BraidStore, RepoBinding, WriteOp};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{broadcast, watch};

use crate::remote_ingress::RemoteReporterRates;
use crate::session::{
    AlertDedup, BindingCache, DEDUP_RETENTION_MS, DEFAULT_PROFILE, TAB_TTL_MS, TabKey,
    TabSessionCache,
};

pub use crate::catalogue::RepoDiscovery;

/// One learned tab→repo match from a dashboard assembly pass.
pub type RepoMatch = (String, i64, i64, String);

/// Hard cap for the peer audit ring (M9 T2, INV-13: bounded audit trail).
pub const PEER_AUDIT_CAP: usize = 256;

/// Bounded capture-ledger size (M132 T4, INV-13): the most recent capture
/// outcomes the extension reported, oldest dropped first.
pub const CAPTURE_EVENT_CAP: usize = 256;
/// The bounded deliver ledger (M146): the most recent
/// `DELIVER_EVENT_CAP` composer-delivery outcomes reported by the
/// extension, oldest dropped first (INV-13).
pub const DELIVER_EVENT_CAP: usize = 256;

/// Settings key holding the per-browser session epochs as a JSON map
/// (`browser|profile → epoch`), persisted on every bump (M13 A3).
pub const BROWSER_EPOCHS_KEY: &str = "browser_epochs";

/// Peer audit record (M9 T2, INV-10): every IPC connection attempt is
/// recorded with the peer's credentials, the best-effort executable path and
/// the admission decision, so a compromised peer is traceable after the fact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerAudit {
    /// Peer pid when the platform exposes it (`SO_PEERCRED` on Linux,
    /// `LOCAL_PEERPID` on macOS).
    pub pid: Option<u32>,
    /// Peer uid when the kernel reported peer credentials; `None` means the
    /// check itself was unavailable (and the peer was refused, fail-closed).
    pub uid: Option<u32>,
    /// Best-effort executable path of the peer process (M9 T2 audit).
    pub executable: Option<String>,
    /// Whether the connection was admitted by the M9 admission predicate.
    pub admitted: bool,
    /// Epoch-ms timestamp from the daemon clock.
    pub at_ms: u64,
}

pub struct DaemonState {
    /// M64: the live terminal-editor tab ids booked by `terminal_editors`.
    pub terminal_editor_pids: std::collections::BTreeSet<i64>,
    /// M64: booked tab id → editor registry id (for tab-close bookkeeping).
    pub terminal_editor_browsers: std::collections::HashMap<i64, String>,

    pub config: BraidConfig,
    /// Explicit config file override (tests); `None` uses the standard path.
    pub config_path: Option<PathBuf>,
    /// The home directory the M66 auto-detection sources resolve against
    /// (tests point it at a throwaway tree; production uses the user's).
    pub home: PathBuf,
    pub platform: PlatformHandles,
    /// Injectable discovery used by dashboard builds (H-026/M66 seam).
    pub discovery: RepoDiscovery,
    /// Bounded TTL memo over [`discovery`](Self::discovery) shared by the
    /// dashboard builds and the sync-path label prefilter (a large repos
    /// root made every fresh walk dominate).
    pub discovery_cache: std::sync::Arc<crate::catalogue::DiscoveryCache>,
    /// Last-known repository catalogue (M66 T2): refreshed by `repo.list`,
    /// the pin mutations and the root watcher; mirrored into the store.
    pub catalogue: Vec<DiscoveredRepo>,
    /// Live tab payloads with their last-seen timestamps (180 s TTL).
    pub tabs: HashMap<TabKey, (TabContextPayload, u64)>,
    /// Bounded TTL/LRU session cache (M13 T1): first-seen, working window,
    /// confirmation flag and turn epoch per [`TabKey`].
    pub sessions: TabSessionCache,
    /// Bounded notification dedup set (M13 T2/A2), mirrored into the store.
    pub alert_dedup: AlertDedup,
    /// Bounded binding mirror (M13 T2), persisted through the store.
    pub bindings: BindingCache,
    /// Per-browser session epochs (`browser|profile → epoch`); bumped on
    /// detected browser restarts (M13 A3).
    pub browser_epochs: HashMap<(String, String), u64>,
    /// Repo → mute window end (epoch-ms); persisted through the store (T2).
    pub muted_until_ms: HashMap<String, u64>,
    /// M110 T2: the bounded decision log every gated delivery path records
    /// into (A1: every suppression has a recorded reason).
    pub notify_decisions: crate::notify_policy::DecisionLog,
    /// M110 T3: the per-repo notify windows the policy rate limits read.
    pub notify_recent: crate::notify_policy::NotifyRecent,
    /// M110 T3: the digest coalescing buckets.
    pub notify_digest: crate::notify_policy::DigestBuffer,
    /// M110 T3: the unacknowledged critical-alert escalation state.
    pub notify_escalations: crate::notify_policy::Escalations,
    /// M114 T2 (`docs/milestones/M114.md`): the rapid-repeat sound gate's
    /// per-`(kind, repo)` last-played windows — in-memory only (a restart
    /// may sound the next alert; the dedup gate owns cross-restart
    /// suppression), pruned with the same INV-13 sweep.
    pub sound_recent: crate::sound::SoundRecent,
    /// M115 T1 (`docs/milestones/M115.md`): the live-notification ledger —
    /// the daemon-stamped `(session, turn, kind)` identifiers the
    /// withdrawal triggers (focus, resume, mute, session end) and the
    /// transient expiry (T2) clear through the notifier. In-memory only:
    /// after a restart the banners the old process delivered are unknown
    /// (the system ages them out), the same honesty as the sound windows.
    pub notification_ledger: crate::notification_lifecycle::NotificationLedger,
    /// M116 T1 (`docs/milestones/M116.md`): the attention inbox — the
    /// `AttentionItem{session, reason, since, state}` queue raised by the
    /// delivery tail, resolved by the focus/resume/session-end triggers,
    /// triaged over `inbox.ack`/`inbox.snooze` and persisted through the
    /// store mirror (A1: handled items stay gone across restarts).
    pub attention_inbox: crate::attention_inbox::AttentionInbox,
    /// Repo → last receipts visit (epoch-ms); persisted through the store
    /// (M77 T3: the "since last visit" receipts highlight).
    pub receipts_last_visit: HashMap<String, u64>,
    /// Optional durable store (M13 T2): production wires the SQLite store,
    /// tests run store-less or with the in-memory store.
    pub store: Option<Arc<dyn BraidStore>>,
    pub active_repo: Option<String>,
    pub last_focused_tab: Option<(String, i64, i64)>,
    pub cycle_cursor: usize,
    pub push_tx: broadcast::Sender<String>,
    /// Bounded peer audit ring (M9 T2): the most recent `PEER_AUDIT_CAP`
    /// connection attempts, oldest dropped first (INV-13).
    pub peer_audit: std::collections::VecDeque<PeerAudit>,
    /// Bounded capture ledger (M132 T4): the most recent
    /// `CAPTURE_EVENT_CAP` artifact-capture outcomes reported by the
    /// extension, oldest dropped first (INV-13).
    pub capture_events: std::collections::VecDeque<braid_proto::CaptureOutcome>,
    /// Bounded deliver ledger (M146): the most recent
    /// `DELIVER_EVENT_CAP` composer-delivery outcomes reported by the
    /// extension for the pushed `deliver_context` commands, oldest dropped
    /// first (INV-13).
    pub deliver_events: std::collections::VecDeque<braid_proto::DeliverContextOutcome>,
    /// Bounded turn-event channel (M40 T3): the sync path publishes
    /// `turn.started/turn.completed` here for later analytics (M185).
    pub turn_events: crate::turn::TurnEventsHandle,
    /// ASP session registry (M54, `docs/milestones/M54.md`): bounded
    /// reporter budgets and TTL'd sessions feeding the tab pipeline.
    pub asp: crate::asp::AspRegistry,
    /// M153 (`docs/milestones/M153.md`): the bounded CLI turn-boundary
    /// ring — the registry actor publishes one signal per ASP session
    /// leaving `Working`, the capture worker turns them into reviewable
    /// patch artifacts.
    pub cli_turns: crate::cli_capture::CliTurnSignalsHandle,
    /// M209 T1/T3 (`docs/milestones/M209.md`): the remote-host trust policy —
    /// built from the `[remote]` v2 section at startup and swapped on every
    /// config reload. The forwarded-socket ingress admits a remote reporter
    /// through this; a local report never consults it.
    pub remote_hosts: Arc<dyn RemoteHostPolicy>,
    /// M209 T3: the per-remote-host token bucket (mirrors the ASP per-uid
    /// `ReporterRates`); a flood from one trusted host cannot starve the
    /// daemon or disguise itself as another host.
    pub remote_rates: RemoteReporterRates,
    /// M71 T1 (`docs/milestones/M71.md`): the user's project groups — the
    /// in-memory authority rehydrated from the store (T4) and mirrored
    /// into every dashboard assembly (A2).
    pub project_directory: ProjectDirectory,
    /// M70 T1 (`docs/milestones/M70.md`): the user's match corrections —
    /// the in-memory authority rehydrated from the store and fed into
    /// every dashboard assembly (pin/never/ignore decide in the engine).
    pub corrections: braid_model::corrections::CorrectionLayer,
    /// M70 T2: the learned aliases (product-name ↔ repo), rehydrated from
    /// the store and fed into the matcher's alias channel.
    pub learned_aliases: braid_model::corrections::LearnedAliases,
    /// M190 (`docs/milestones/M190.md`): the vocabulary-embedding index
    /// behind the `[matching].embedding_signal` opt-in — disabled by
    /// default (T3); the dashboard assembly consults it per pass.
    pub match_embeddings: Arc<crate::match_embedding::MatchEmbeddingIndex>,
    /// M182 (`docs/milestones/M182.md`): the CI-failure-to-agent-loop
    /// service — the assembly feeds `observe_branch_ci`, the `ci_loop.*`
    /// methods drive the status/confirm surface.
    pub ci_loop: Arc<crate::ci_loop_service::CiLoopService>,
    /// M182: the branch → push-target records the `ci_loop.bind` callers
    /// declared (the §7 `deliver_context` command's routing identity);
    /// bounded by the same INV-13 discipline as the pending proposals.
    pub ci_loop_targets: std::collections::BTreeMap<String, crate::ci_loop_service::CiLoopTarget>,
    /// M184 (`docs/milestones/M184.md`): the long-command tracker the
    /// `shell.report` reports fold through (A2: one notification per
    /// long command in an unfocused terminal).
    pub shell_tracker: crate::shell::CommandTracker,
    /// M193 (`docs/milestones/M193.md`): the per-platform rate-limit
    /// schedule — banner observations fold here and the once-per-reset
    /// marks survive restarts through the T3 settings persistence.
    pub rate_limit: crate::rate_limit::RateLimitGuard,
    /// M72 T1/T2 (`docs/milestones/M72.md`): the durable session registry —
    /// web/CLI/editor records keyed by the stable identity grammar, capped
    /// (INV-13), mirrored into the store behind the effects executor.
    pub session_registry: crate::agent_sessions::SessionRegistry,
    /// Monotonic dashboard version (M8 T1): every mutation that can change
    /// the dashboard payload bumps it; `dashboard.subscribe` tasks coalesce
    /// on it instead of polling (M8 A1: zero polling wakeups). Shared with
    /// the registry handle so subscribers can watch without touching the
    /// actor (M10).
    pub dashboard_changes: Arc<watch::Sender<u64>>,
    /// M112 T2 (`docs/milestones/M112.md`): the M11 snapshot store the
    /// delivery tail reads notification attachments (the M109 chart paths)
    /// from — a lock-free `arc-swap` read, never a render (INV-01). `None`
    /// in tests that build [`DaemonState`] directly; the notification then
    /// posts without an image (honest degrade).
    pub snapshot_charts: Option<Arc<crate::snapshot::SnapshotStore>>,
}

impl DaemonState {
    /// Builds daemon state over the given platform capability bundle.
    #[must_use]
    pub fn new(
        config: BraidConfig,
        push_tx: broadcast::Sender<String>,
        platform: PlatformHandles,
    ) -> Self {
        Self::with_config_path(config, push_tx, platform, None)
    }

    /// Like [`new`](Self::new) but pins the configuration file path (tests).
    #[must_use]
    pub fn with_config_path(
        config: BraidConfig,
        push_tx: broadcast::Sender<String>,
        platform: PlatformHandles,
        config_path: Option<PathBuf>,
    ) -> Self {
        Self {
            terminal_editor_pids: std::collections::BTreeSet::new(),
            terminal_editor_browsers: std::collections::HashMap::new(),
            config,
            config_path,
            home: dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")),
            platform,
            discovery: Arc::new(crate::catalogue::discover_pairs),
            discovery_cache: Arc::new(crate::catalogue::DiscoveryCache::new()),
            catalogue: Vec::new(),
            tabs: HashMap::new(),
            sessions: TabSessionCache::new(),
            alert_dedup: AlertDedup::new(),
            bindings: BindingCache::new(),
            browser_epochs: HashMap::new(),
            muted_until_ms: HashMap::new(),
            notify_decisions: crate::notify_policy::DecisionLog::new(),
            notify_recent: crate::notify_policy::NotifyRecent::new(),
            notify_digest: crate::notify_policy::DigestBuffer::new(),
            notify_escalations: crate::notify_policy::Escalations::new(),
            sound_recent: crate::sound::SoundRecent::default(),
            notification_ledger: crate::notification_lifecycle::NotificationLedger::default(),
            attention_inbox: crate::attention_inbox::AttentionInbox::default(),
            receipts_last_visit: HashMap::new(),
            snapshot_charts: None,
            store: None,
            active_repo: None,
            last_focused_tab: None,
            cycle_cursor: 0,
            push_tx,
            peer_audit: std::collections::VecDeque::with_capacity(PEER_AUDIT_CAP),
            capture_events: std::collections::VecDeque::with_capacity(CAPTURE_EVENT_CAP),
            deliver_events: std::collections::VecDeque::with_capacity(DELIVER_EVENT_CAP),
            turn_events: crate::turn::TurnEventsHandle::default(),
            asp: crate::asp::AspRegistry::new(),
            cli_turns: crate::cli_capture::CliTurnSignalsHandle::new(),
            remote_hosts: Arc::new(RemoteHostRegistry::empty()),
            remote_rates: RemoteReporterRates::default(),
            project_directory: ProjectDirectory::new(),
            corrections: braid_model::corrections::CorrectionLayer::new(),
            learned_aliases: braid_model::corrections::LearnedAliases::new(),
            match_embeddings: Arc::new(crate::match_embedding::MatchEmbeddingIndex::new()),
            ci_loop: Arc::new(crate::ci_loop_service::CiLoopService::new(
                braid_model::ci_loop::CiLoopConfig::default(),
            )),
            ci_loop_targets: std::collections::BTreeMap::new(),
            shell_tracker: crate::shell::CommandTracker::new(
                braid_model::shell::LongCommandConfig::default(),
            ),
            rate_limit: crate::rate_limit::RateLimitGuard::new(),
            session_registry: crate::agent_sessions::SessionRegistry::new(),
            dashboard_changes: Arc::new(watch::Sender::new(0)),
        }
    }

    /// Current session epoch of one browser (0 before the first bump).
    #[must_use]
    pub fn browser_epoch(&self, browser: &str) -> u64 {
        self.browser_epoch_in(browser, DEFAULT_PROFILE)
    }

    /// Current session epoch of one `(browser, profile)` identity (M46 A3).
    #[must_use]
    pub fn browser_epoch_in(&self, browser: &str, profile: &str) -> u64 {
        self.browser_epochs
            .get(&(browser.to_string(), profile.to_string()))
            .copied()
            .unwrap_or(0)
    }

    /// Bumps the browser's session epoch, drops its in-memory bookkeeping and
    /// returns the durable ops for the purge (M13 A3: tab-id reuse after a
    /// restart cannot inherit a stale binding).
    pub fn bump_browser_epoch(&mut self, browser: &str) -> Vec<WriteOp> {
        self.bump_browser_epoch_in(browser, DEFAULT_PROFILE)
    }

    /// Profile-scoped [`DaemonState::bump_browser_epoch`] (M46 T2/A3): only
    /// the restarted identity forgets its sessions, tabs and bindings.
    pub fn bump_browser_epoch_in(&mut self, browser: &str, profile: &str) -> Vec<WriteOp> {
        let key = (browser.to_string(), profile.to_string());
        let next = self.browser_epochs.entry(key).or_insert(0);
        *next = next.saturating_add(1);
        self.sessions.evict_browser_profile(browser, profile);
        self.bindings.evict_browser_profile(browser, profile);
        self.tabs
            .retain(|tab_key, _| !(tab_key.browser == browser && tab_key.profile == profile));
        vec![WriteOp::ForgetBrowserBindings {
            browser: browser.to_string(),
            profile: profile.to_string(),
            before_epoch: *next,
        }]
    }

    /// Records one connection attempt in the bounded audit ring (M9 T2):
    /// entries beyond [`PEER_AUDIT_CAP`] are dropped oldest-first (INV-13).
    pub fn record_peer_audit(&mut self, audit: PeerAudit) {
        while self.peer_audit.len() >= PEER_AUDIT_CAP {
            self.peer_audit.pop_front();
        }
        self.peer_audit.push_back(audit);
    }

    /// Snapshot of the audit ring, oldest first (M9 T2 test/operator seam).
    #[must_use]
    pub fn peer_audit_ring(&self) -> Vec<PeerAudit> {
        self.peer_audit.iter().cloned().collect()
    }

    /// Records one artifact-capture outcome in the bounded ledger (M132 T4):
    /// entries beyond [`CAPTURE_EVENT_CAP`] are dropped oldest-first
    /// (INV-13).
    pub fn record_capture_event(&mut self, outcome: braid_proto::CaptureOutcome) {
        while self.capture_events.len() >= CAPTURE_EVENT_CAP {
            self.capture_events.pop_front();
        }
        self.capture_events.push_back(outcome);
    }

    /// Snapshot of the capture ledger, oldest first (M132 T4 operator seam).
    #[must_use]
    pub fn capture_event_ring(&self) -> Vec<braid_proto::CaptureOutcome> {
        self.capture_events.iter().cloned().collect()
    }

    /// Records one composer-delivery outcome (M146): entries beyond
    /// [`DELIVER_EVENT_CAP`] are dropped oldest-first (INV-13).
    pub fn record_deliver_event(&mut self, outcome: braid_proto::DeliverContextOutcome) {
        while self.deliver_events.len() >= DELIVER_EVENT_CAP {
            self.deliver_events.pop_front();
        }
        self.deliver_events.push_back(outcome);
    }

    /// Snapshot of the deliver ledger, oldest first (M146 operator seam).
    #[must_use]
    pub fn deliver_event_ring(&self) -> Vec<braid_proto::DeliverContextOutcome> {
        self.deliver_events.iter().cloned().collect()
    }

    /// Bumps the dashboard version (M8): subscription tasks wake on this and
    /// rebuild/diff off the state lock. Cheap and non-blocking.
    pub fn mark_dashboard_changed(&self) {
        let next = self.dashboard_changes.borrow().wrapping_add(1);
        let _ = self.dashboard_changes.send(next); // best-effort: the receiver may be gone.
    }

    /// Saves the daemon configuration to the pinned path when set, otherwise
    /// to the standard location.
    ///
    /// # Errors
    ///
    /// Returns an error when serialization or the atomic write fails.
    pub fn save_config(&self) -> Result<()> {
        match &self.config_path {
            Some(path) => self.config.save_to(path),
            None => self.config.save(),
        }
    }

    /// Evicts expired/bounded state (H-021, M13 T1): tabs older than the TTL
    /// plus their session and binding entries, the dedup set expired past its
    /// retention window, dropped mutes and ASP sessions whose heartbeats
    /// stopped (M54 T3 — the store stays flat even when no further report
    /// would trigger the lazy sweep; their durable binding ops ride the next
    /// report's batch). Returns the attention-inbox persist ops the pass
    /// produced (M116: the due snoozed items' returns and the resolved
    /// retention drops — the caller folds them into its store batch, INV-01
    /// keeps this function I/O-free).
    pub fn prune_stale(&mut self) -> Vec<WriteOp> {
        let now = self.platform.clock.now_millis();
        let cutoff = now.saturating_sub(TAB_TTL_MS);
        self.tabs.retain(|_, (_, ts)| *ts >= cutoff);
        self.sessions.expire(now, TAB_TTL_MS);
        self.alert_dedup.expire(now, DEDUP_RETENTION_MS);
        // M110 T3: the rate windows and escalation state age out with the
        // dedup retention (INV-13 bounded).
        self.notify_recent.prune(now, DEDUP_RETENTION_MS);
        self.notify_escalations.prune(now, DEDUP_RETENTION_MS);
        // M114 T2: the rapid-repeat sound windows age out on the same
        // lifetime (INV-13 bounded).
        self.sound_recent.prune(now, DEDUP_RETENTION_MS);
        self.muted_until_ms.retain(|_, until| *until > now);
        for (agent, session_id) in self.asp.sweep(now) {
            let key = crate::session::TabKey::new(
                &agent,
                0,
                crate::asp::stable_tab_id(&session_id),
                self.browser_epoch(&agent),
            );
            self.sessions.evict(&key);
            self.tabs.remove(&key);
            self.bindings.evict(&key);
        }
        // M115 T1/T2 (`docs/milestones/M115.md`): the live-notification
        // ledger ages with the same pass (no new timers, INV-01) — banners
        // of sessions the TTL sweep ended withdraw (`session_end`), then
        // transient kinds past the configured window withdraw (`expired`).
        let expired_sessions = self.session_registry.sweep(now);
        for session_id in &expired_sessions {
            crate::notification_lifecycle::withdraw_for_session(self, session_id);
        }
        crate::notification_lifecycle::expire_stale(self, now);
        // M116 T1/A1 (`docs/milestones/M116.md`): the attention inbox ages
        // with the same pass — sessions the sweep ended auto-resolve their
        // live items (the completion trigger), due snoozed items return
        // (A1) and stale resolved rows drop (INV-13).
        let mut ops = Vec::new();
        for session_id in &expired_sessions {
            ops.extend(crate::attention_inbox::resolve_for_session(
                self, session_id, now,
            ));
        }
        ops.extend(crate::attention_inbox::sweep(self, now));
        ops
    }

    /// Rehydrates the durable families from the store (M13 T2): mute
    /// windows, tab→repo bindings, notification dedup ids and the per-browser
    /// session epochs. Called once at daemon start before actors serve.
    ///
    /// # Errors
    ///
    /// Returns an error when a store read fails; the daemon then starts with
    /// empty durable state (the caller decides whether that is fatal).
    pub fn rehydrate_from_store(&mut self, store: &dyn BraidStore) -> Result<()> {
        let now = self.platform.clock.now_millis();
        for (repo, until_ms) in store.active_mutes(now)? {
            self.muted_until_ms.insert(repo, until_ms);
        }
        if let Some(raw) = store.get_setting(crate::receipts::RECEIPTS_LAST_VISIT_KEY)? {
            self.receipts_last_visit = crate::receipts::parse_visits(&raw);
        }
        for binding in store.recent_bindings(crate::session::BINDINGS_CAP)? {
            self.bindings.learn(
                TabKey {
                    browser: binding.key.browser,
                    profile: binding.key.profile,
                    window_id: binding.key.window_id,
                    tab_id: binding.key.tab_id,
                    session_epoch: binding.key.session_epoch,
                },
                binding.repo,
                binding.updated_ms,
            );
        }
        for notification in store.recent_notifications(crate::session::ALERTS_CAP)? {
            self.alert_dedup
                .insert(notification.dedup_key, notification.at_ms);
        }
        if let Some(raw) = store.get_setting(BROWSER_EPOCHS_KEY)? {
            let epochs: HashMap<String, u64> = serde_json::from_str(&raw)
                .map_err(|err| anyhow::anyhow!("parsing persisted browser epochs: {err}"))?;
            for (browser_profile, epoch) in epochs {
                let mut parts = browser_profile.split('|');
                let browser = parts.next().unwrap_or_default().to_string();
                let profile = parts.next().unwrap_or(DEFAULT_PROFILE).to_string();
                self.browser_epochs.insert((browser, profile), epoch);
            }
        }
        // M66 T2: catalogue rehydration lives in [`crate::catalogue`].
        crate::catalogue::rehydrate_catalogue(self, store)?;
        // M71 T4 (`docs/milestones/M71.md`): the project groups rehydrate
        // from their store mirror; invalid rows are logged and skipped, so
        // one bad document never blocks daemon start.
        for row in store.project_groups()? {
            match serde_json::from_str::<braid_model::ProjectGroup>(&row.document) {
                Ok(group) => {
                    if let Err(err) = self.project_directory.upsert(group) {
                        tracing::warn!(group = %row.name, "persisted project group rejected: {err}");
                    }
                }
                Err(err) => {
                    tracing::warn!(group = %row.name, "persisted project group unparsable: {err}");
                }
            }
        }
        // M70 T1/T2 (`docs/milestones/M70.md`): the corrections and the
        // learned aliases rehydrate from their store mirrors; invalid
        // action documents are logged and skipped, so one bad row never
        // blocks daemon start (the M71 project-group rehydrate shape).
        for row in store.match_corrections()? {
            match serde_json::from_str::<braid_model::corrections::CorrectionAction>(&row.action) {
                Ok(action) => {
                    self.corrections
                        .remember(braid_model::corrections::MatchCorrection {
                            key: braid_model::corrections::ConversationKey {
                                platform: row.platform,
                                conversation_id: row.conversation_id,
                            },
                            action,
                            updated_ms: row.updated_ms,
                        });
                }
                Err(err) => {
                    tracing::warn!("persisted correction unparsable: {err}");
                }
            }
        }
        for row in store.learned_aliases()? {
            self.learned_aliases
                .insert(braid_model::corrections::AliasEntry {
                    alias: row.alias,
                    repo: row.repo,
                    weight: row.weight,
                    updated_ms: row.updated_ms,
                });
        }

        // M72 T2: the session mirror rehydrates (merge duplicates), then
        // the TTL sweep expires what aged out while the daemon was down.
        for row in store.recent_sessions(crate::agent_sessions::SESSION_REGISTRY_CAP)? {
            match serde_json::from_str::<braid_model::SessionRecord>(&row.document) {
                Ok(record) => self.session_registry.rehydrate(record),
                Err(err) => {
                    tracing::warn!(session = %row.id, "persisted session unparsable: {err}");
                }
            }
        }
        let expired = self.session_registry.sweep(now);
        if !expired.is_empty() {
            tracing::debug!(count = expired.len(), "expired stale sessions on rehydrate");
        }
        // M116 T1/A1 (`docs/milestones/M116.md`): the attention inbox
        // rehydrates from its store mirror — handled (resolved) rows stay
        // gone, parked (snoozed) rows keep their bounds, live rows resume
        // their queue positions. Unparsable rows are logged and skipped, so
        // one bad row never blocks daemon start (the M71 convention).
        for row in store.recent_attention_items(crate::attention_inbox::INBOX_CAP)? {
            match crate::attention_inbox::from_row(&row) {
                Some(item) => self.attention_inbox.rehydrate(item),
                None => {
                    tracing::warn!(item = %row.id, "persisted attention item unparsable");
                }
            }
        }
        // Startup maintenance (INV-13): the durable tables age with the same
        // retention the in-memory mirrors use.
        store.prune_notifications(DEDUP_RETENTION_MS, now)?;
        store.prune_attention(crate::attention_inbox::RESOLVED_RETENTION_MS, now)?;
        store.prune_bindings(30 * 24 * 60 * 60 * 1000, now)?;
        store.prune_sessions(crate::agent_sessions::SESSION_RETENTION_MS, now)?;
        Ok(())
    }
}

impl DaemonState {
    /// Cheap input snapshot taken under the lock (H-026): cloning tab payloads
    /// and config is O(tabs) allocations, no OS, git or network work.
    #[must_use]
    pub fn dashboard_inputs(&self) -> DashboardInputs {
        let now_ms = self.platform.clock.now_millis();
        DashboardInputs {
            config: self.config.clone(),
            repos_root: self.config.resolved_repos_root(),
            tabs: self.tabs.values().map(|(t, _)| t.clone()).collect(),
            history: self.bindings.flat_map(),
            // M69 T1: the decay bump ages against the same clock read the
            // snapshot used, so the assembly stays deterministic per pass.
            recency: RepoRecency {
                now_ms,
                last_activity_ms: self.bindings.repo_activity(),
            },
            editor_favorite: self.config.editor.favorite.clone(),
            muted_until_ms: self.muted_until_ms.clone(),
            receipts_last_visit: self.receipts_last_visit.clone(),
            // M71 T3: the project directory rides every assembly — the
            // membership stamp and the ordering key both read it.
            project_directory: self.project_directory.clone(),
            // M70: the corrections and learned aliases ride every
            // assembly — pin/never/ignore and the alias channel decide
            // inside the engine.
            corrections: self.corrections.clone(),
            learned_aliases: self.learned_aliases.clone(),
            // M190: the embedding index rides every assembly — the pass
            // consults it for the (opt-in) topical channel snapshot.
            match_embeddings: Arc::clone(&self.match_embeddings),
            // M182: the CI-failure detection rides every assembly — the
            // failing branch-CI payloads propose the pack (T1); `None`
            // keeps the pre-M182 behaviour for tests and benches.
            ci_loop: Some(Arc::clone(&self.ci_loop)),
            now_millis: now_ms,
            platform: self.platform.clone(),
            roots: crate::catalogue::config_roots(&self.config),
            pinned: self.config.resolved_pinned(),
            discovery: self.cached_discovery(now_ms),
            auto: crate::catalogue::auto_detect_inputs(&self.config, &self.home),
        }
    }

    /// Records the tab→repo matches learned by a dashboard assembly pass
    /// back into the shared state (short actor hold, H-026/M10) and returns
    /// the durable mirror ops (M13 T2) for the effects executor.
    pub fn learn_repo_matches(&mut self, matches: &[RepoMatch], now_ms: u64) -> Vec<WriteOp> {
        let mut ops = Vec::with_capacity(matches.len());
        for (browser, window_id, tab_id, repo) in matches {
            let key = TabKey::new(browser, *window_id, *tab_id, self.browser_epoch(browser));
            self.bindings.learn(key.clone(), repo.clone(), now_ms);
            ops.push(WriteOp::RememberBinding {
                binding: RepoBinding {
                    key: key.to_binding_key(),
                    repo: repo.clone(),
                    updated_ms: now_ms,
                },
            });
        }
        ops
    }

    /// Durable op forgetting one tab's binding (`tab.closed` eviction, T1).
    #[must_use]
    pub fn forget_binding_op(key: &TabKey) -> WriteOp {
        WriteOp::ForgetBinding {
            key: BindingKey {
                browser: key.browser.clone(),
                profile: key.profile.clone(),
                window_id: key.window_id,
                tab_id: key.tab_id,
                session_epoch: key.session_epoch,
            },
        }
    }
}

pub use crate::assembly::{DashboardInputs, TabGroups, assemble_dashboard};
