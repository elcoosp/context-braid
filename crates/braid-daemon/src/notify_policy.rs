//! The notification policy gate (M110, `docs/milestones/M110.md`): the
//! daemon half of the engine — every delivery path with daemon-state
//! access routes its notification through the pure
//! [`braid_model::notify_policy::evaluate`] decision and records the
//! outcome, so one policy set decides what notifies, when, how and where.
//!
//! Path coverage: sync status/task alerts (`crate::alert_delivery`), the
//! M193 usage-limit resets (`crate::rate_limit`), the M184 shell
//! long-command alerts (`crate::actors::registry_shell`) and the M75/M76/
//! M81 forge events (`crate::repo_alerts`, via the stateless [`NotifyGate`]
//! the assembly builds per pass). The Drop Inbox artifact banner (M135,
//! `spawn_sync_drop_inbox`) is gated with a [`NotifyGate`] snapshot
//! captured at spawn: the task runs detached with no state access (INV-01),
//! so a suppress decision holds the banner while the archive ingestion
//! itself stays INV-06 exactly-once.
//!
//! The daemon state pieces here are all INV-13-bounded:
//! - [`DecisionLog`] — the recorded reasons (A1), ring-capped.
//! - [`NotifyRecent`] — the per-repo notify timestamps the engine's rate
//!   limits read, capped per key.
//! - [`DigestBuffer`] — the coalescing buckets (T3), capped.
//! - [`Escalations`] — the unacknowledged critical-alert state (T3),
//!   keyed by the alert dedup id, capped.
//!
//! Focus mode and low-power contexts are honest `false` until a probe
//! exists (the M183 context provider owns both); the engine conditions are
//! fully modelled and table-tested in `braid-model`.

use crate::state::DaemonState;
use braid_model::notify_policy::{
    Decision, NotificationKind, NotificationPolicy, PolicyAction, PolicyContext,
};
use braid_platform::{AlertKind, NotificationPayload};
use std::collections::HashMap;

/// The decision-log ring cap (INV-13).
pub const DECISION_LOG_CAP: usize = 128;
/// The per-repo notify-timestamp window cap (INV-13).
pub const NOTIFY_RECENT_CAP: usize = 32;
/// The number of repos the notify windows track (INV-13).
pub const NOTIFY_RECENT_KEYS_CAP: usize = 128;
/// The digest bucket cap (INV-13); the oldest bucket drops first.
pub const DIGEST_BUCKETS_CAP: usize = 32;
/// The escalation-tracking cap (INV-13).
pub const ESCALATIONS_CAP: usize = 64;
/// The digest deferral for a `Digest` action whose policy declares no
/// window: five minutes, documented here, not invented per call site.
pub const DEFAULT_DIGEST_MS: u64 = 300_000;

/// The metric the decisions feed (the M17 counter family).
pub const DECISIONS_METRIC: &str = "notify.decisions";

/// Maps a platform alert category onto the policy-engine kind set (M110
/// T1): task/PR notifications collapse onto `pr`, CI events onto `ci`,
/// the artifact inbox onto `artifact`.
#[must_use]
pub fn kind_of(alert: AlertKind) -> NotificationKind {
    match alert {
        AlertKind::NeedsAttention => NotificationKind::NeedsAttention,
        AlertKind::TurnComplete => NotificationKind::TurnComplete,
        AlertKind::ZipReady => NotificationKind::ZipReady,
        AlertKind::DropInboxZip => NotificationKind::Artifact,
        AlertKind::TaskReview | AlertKind::TaskFailed | AlertKind::PrUpdate => NotificationKind::Pr,
        AlertKind::CiFailed | AlertKind::CiSucceeded => NotificationKind::Ci,
    }
}

/// The local minute-of-day for quiet-hours checks: the epoch instant
/// shifted by the platform clock's UTC offset (the M193 seam), folded into
/// 0–1439. Deterministic under the fake clock (offset 0).
#[must_use]
pub fn minute_of_day(now_ms: u64, utc_offset_seconds: i64) -> u16 {
    let shifted_ms = utc_offset_seconds.saturating_mul(1_000);
    let shifted = if shifted_ms >= 0 {
        now_ms.saturating_add(u64::try_from(shifted_ms).unwrap_or(0))
    } else {
        now_ms.saturating_sub(u64::try_from(-shifted_ms).unwrap_or(0))
    };
    u16::try_from((shifted / 60_000) % 1_440).unwrap_or(0)
}

/// One recorded decision (A1: "every suppression has a recorded reason").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedDecision {
    /// Epoch-ms the decision was made.
    pub at_ms: u64,
    /// The decided kind.
    pub kind: NotificationKind,
    /// The notification's repo label.
    pub repo: String,
    /// `notify` | `digest` | `suppress`.
    pub outcome: &'static str,
    /// The stable reason: the policy id, `escalated:<n>`, `digest:<id>` or
    /// the [`SuppressReason::code`] token.
    pub reason: String,
}

/// The bounded decision ring (INV-13): the newest `DECISION_LOG_CAP`
/// decisions, oldest dropped first.
#[derive(Debug, Default)]
pub struct DecisionLog {
    ring: std::collections::VecDeque<RecordedDecision>,
}

impl DecisionLog {
    /// Builds an empty ring.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records one decision, dropping the oldest past the cap.
    pub fn record(&mut self, decision: RecordedDecision) {
        if self.ring.len() >= DECISION_LOG_CAP {
            self.ring.pop_front();
        }
        self.ring.push_back(decision);
    }

    /// The most recent decisions, oldest first (the cockpit/debug seam).
    #[must_use]
    pub fn recent(&self) -> Vec<RecordedDecision> {
        self.ring.iter().cloned().collect()
    }

    /// The ring's current size.
    #[must_use]
    pub fn len(&self) -> usize {
        self.ring.len()
    }

    /// Whether nothing was recorded yet.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ring.is_empty()
    }
}

/// The per-repo sliding notify windows the engine's rate limits read.
#[derive(Debug, Default)]
pub struct NotifyRecent {
    windows: HashMap<(String, NotificationKind), std::collections::VecDeque<u64>>,
}

impl NotifyRecent {
    /// Builds empty windows.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records one delivered notification for the repo/kind rate window.
    pub fn record(&mut self, repo: &str, kind: NotificationKind, at_ms: u64) {
        if self.windows.len() > NOTIFY_RECENT_KEYS_CAP {
            self.windows.clear(); // INV-13: full reset, worst case re-limits
        }
        let window = self.windows.entry((repo.to_string(), kind)).or_default();
        if window.len() >= NOTIFY_RECENT_CAP {
            window.pop_front();
        }
        window.push_back(at_ms);
    }

    /// The recorded timestamps for one repo/kind (the engine filters by
    /// its own window).
    #[must_use]
    pub fn recent(&self, repo: &str, kind: NotificationKind) -> Vec<u64> {
        self.windows
            .get(&(repo.to_string(), kind))
            .map_or_else(Vec::new, |window| window.iter().copied().collect())
    }

    /// Drops entries past the retention horizon (called from the burst
    /// prune with the dedup retention).
    pub fn prune(&mut self, now_ms: u64, older_than_ms: u64) {
        let cutoff = now_ms.saturating_sub(older_than_ms);
        self.windows.retain(|_, window| {
            window.retain(|at| *at >= cutoff);
            !window.is_empty()
        });
    }
}

/// One coalescing bucket (T3): the representative payload plus the event
/// count for one `(kind, repo)` pair, due at `due_ms`.
#[derive(Debug, Clone)]
pub struct DigestBucket {
    /// The coalesced kind.
    pub kind: NotificationKind,
    /// The coalesced repo label.
    pub repo: String,
    /// Epoch-ms the bucket becomes deliverable.
    pub due_ms: u64,
    /// How many notifications the bucket absorbed.
    pub count: u32,
    /// The representative payload (the latest absorbed event).
    pub last: NotificationPayload,
}

/// The bounded digest buffer (T3 coalescing): buckets keyed by
/// `(kind, repo)`; a flush drains the due ones. The alert dedup id is
/// consumed at offer time, so the digest never re-notifies a consumed
/// alert (INV-14); a restart loses at most the pending coalescing window
/// (the alerts themselves were durable).
#[derive(Debug, Default)]
pub struct DigestBuffer {
    buckets: Vec<DigestBucket>,
}

impl DigestBuffer {
    /// Builds an empty buffer.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Offers one payload into its bucket; the bucket keeps the earliest
    /// due time and the latest representative payload. Past the cap the
    /// oldest bucket drops (INV-13) and the drop is counted.
    pub fn offer(&mut self, bucket: DigestBucket) {
        if let Some(existing) = self
            .buckets
            .iter_mut()
            .find(|b| b.kind == bucket.kind && b.repo == bucket.repo)
        {
            existing.count = existing.count.saturating_add(bucket.count);
            if bucket.due_ms < existing.due_ms {
                existing.due_ms = bucket.due_ms;
            }
            existing.last = bucket.last;
            return;
        }
        if self.buckets.len() >= DIGEST_BUCKETS_CAP {
            self.buckets.remove(0);
            crate::metrics::increment(
                crate::metrics::DROPPED_EVENTS,
                &[("kind", "notify_digest")],
                1,
            );
        }
        self.buckets.push(bucket);
    }

    /// Drains the due buckets (oldest first).
    pub fn flush(&mut self, now_ms: u64) -> Vec<DigestBucket> {
        let (due, pending): (Vec<DigestBucket>, Vec<DigestBucket>) = self
            .buckets
            .drain(..)
            .partition(|bucket| bucket.due_ms <= now_ms);
        self.buckets = pending;
        due
    }

    /// How many buckets are pending.
    #[must_use]
    pub fn pending(&self) -> usize {
        self.buckets.len()
    }
}

/// The escalation state for one unacknowledged critical alert (T3), keyed
/// by the base alert dedup id: `(since_ms, round)`.
#[derive(Debug, Default)]
pub struct Escalations {
    active: HashMap<String, (u64, u32)>,
}

impl Escalations {
    /// Builds empty escalation state.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Notes the first delivery of a critical alert.
    pub fn note(&mut self, dedup_id: &str, at_ms: u64) {
        if self.active.len() >= ESCALATIONS_CAP {
            self.active.clear(); // INV-13: bounded
        }
        self.active
            .entry(dedup_id.to_string())
            .or_insert((at_ms, 0));
    }

    /// The escalation context for one alert: `(since_ms, round)` when
    /// tracked.
    #[must_use]
    pub fn context(&self, dedup_id: &str) -> Option<(u64, u32)> {
        self.active.get(dedup_id).copied()
    }

    /// Advances the round after an escalated delivery.
    pub fn advance(&mut self, dedup_id: &str) {
        if let Some((_, round)) = self.active.get_mut(dedup_id) {
            *round = round.saturating_add(1);
        }
    }

    /// Drops alerts whose ids aged out with the dedup retention.
    pub fn prune(&mut self, now_ms: u64, older_than_ms: u64) {
        let cutoff = now_ms.saturating_sub(older_than_ms);
        self.active.retain(|_, (since, _)| *since >= cutoff);
    }
}

/// The stateless gate for delivery paths that run without `&mut` state
/// (the dashboard assembly's forge events, the spawned Drop Inbox task):
/// a policy snapshot plus the mute map, captured once per pass/spawn.
#[derive(Debug, Clone)]
pub struct NotifyGate {
    policies: Vec<NotificationPolicy>,
    now_ms: u64,
    minute_of_day: u16,
    focus_mode: bool,
    low_power: bool,
    muted: HashMap<String, u64>,
}

impl NotifyGate {
    /// Builds the gate snapshot from daemon state (policies, clock, mutes).
    #[must_use]
    pub fn from_state(st: &DaemonState) -> Self {
        let now_ms = st.platform.clock.now_millis();
        let offset = st.platform.clock.utc_offset_seconds();
        Self {
            policies: st.config.notifications.effective_policies(),
            now_ms,
            minute_of_day: minute_of_day(now_ms, offset),
            focus_mode: false,
            low_power: false,
            muted: st.muted_until_ms.clone(),
        }
    }

    /// Builds the gate from explicit parts — the snapshot the dashboard
    /// assembly and the spawned Drop Inbox task capture (no `&mut` state
    /// access there, INV-01).
    #[must_use]
    pub fn from_snapshot(
        notifications: &braid_model::config::NotificationsConfig,
        now_ms: u64,
        utc_offset_seconds: i64,
        muted: &HashMap<String, u64>,
    ) -> Self {
        Self {
            policies: notifications.effective_policies(),
            now_ms,
            minute_of_day: minute_of_day(now_ms, utc_offset_seconds),
            focus_mode: false,
            low_power: false,
            muted: muted.clone(),
        }
    }

    /// The legacy-behaviour gate for direct callers (tests and demos that
    /// drive the ingestor/assembly without a daemon): the default
    /// notification config synthesizes the unconditional legacy policy,
    /// so every banner delivers.
    #[must_use]
    pub fn unrestricted(now_ms: u64) -> Self {
        Self::from_snapshot(
            &braid_model::config::NotificationsConfig::default(),
            now_ms,
            0,
            &HashMap::new(),
        )
    }

    /// Evaluates one notification against the snapshot. A digest decision
    /// on this stateless path means "hold the banner" (there is no buffer
    /// to coalesce into — the artifact itself stays ingested and visible
    /// in the inbox).
    #[must_use]
    pub fn decide(
        &self,
        kind: NotificationKind,
        repo: &str,
        platform_id: &str,
        session_id: &str,
        focused_visible: bool,
        occluded: bool,
    ) -> Decision {
        let muted_until_ms = self
            .muted
            .get(repo)
            .copied()
            .filter(|&until| until > self.now_ms);
        let ctx = PolicyContext {
            kind,
            repo: repo.to_string(),
            project: String::new(),
            platform_id: platform_id.to_string(),
            session_id: session_id.to_string(),
            focused_visible,
            occluded,
            focus_mode: self.focus_mode,
            low_power: self.low_power,
            minute_of_day: self.minute_of_day,
            now_ms: self.now_ms,
            muted_until_ms,
            recent_notify_ms: Vec::new(),
            active_since_ms: None,
            escalation_round: 0,
        };
        braid_model::notify_policy::evaluate(&self.policies, &ctx)
    }
}

/// One notification handed to the state-backed gate ([`decide`]); the
/// struct keeps the helper under the pedantic arity limit (the M13 sink
/// convention).
#[derive(Debug, Clone, Copy)]
pub struct NotifyRequest<'a> {
    /// The decided kind.
    pub kind: NotificationKind,
    /// The notification's repo label.
    pub repo: &'a str,
    /// The reporter platform/browser id.
    pub platform_id: &'a str,
    /// The stable session id (`""` when the reporter published none).
    pub session_id: &'a str,
    /// The tab is focused and visibly unobstructed.
    pub focused_visible: bool,
    /// The tab's window is covered.
    pub occluded: bool,
    /// The escalation context for the alert: `(since_ms, round)` when the
    /// alert was already delivered once.
    pub active: Option<(u64, u32)>,
}

/// The outcome token for the decision log/metric.
fn outcome_of(decision: &Decision) -> &'static str {
    match decision {
        Decision::Notify { .. } => "notify",
        Decision::Digest { .. } => "digest",
        Decision::Suppress { .. } => "suppress",
    }
}

/// The recorded reason for one decision.
#[must_use]
pub fn reason_of(decision: &Decision) -> String {
    match decision {
        Decision::Notify { reason, .. } | Decision::Digest { reason, .. } => reason.clone(),
        Decision::Suppress { reason } => reason.code().to_string(),
    }
}

/// Records one decision into the bounded ring and the M17 counter.
pub fn record_decision(
    st: &mut DaemonState,
    kind: NotificationKind,
    repo: &str,
    decision: &Decision,
    now_ms: u64,
) {
    let outcome = outcome_of(decision);
    let reason = reason_of(decision);
    crate::metrics::increment(
        DECISIONS_METRIC,
        &[("outcome", outcome), ("reason", reason.as_str())],
        1,
    );
    st.notify_decisions.record(RecordedDecision {
        at_ms: now_ms,
        kind,
        repo: repo.to_string(),
        outcome,
        reason,
    });
}

/// Evaluates the policy set for one notification with full state access:
/// the mute map, the repo's rate window and the escalation context all
/// come from `st`, and the decision is recorded (A1).
pub fn decide(st: &mut DaemonState, req: NotifyRequest<'_>, now_ms: u64) -> Decision {
    let decision = evaluate_request(st, req, now_ms);
    record_decision(st, req.kind, req.repo, &decision, now_ms);
    decision
}

/// The quiet evaluation for re-occurring contexts (the T3 escalation
/// check re-runs the gate every burst; only an escalated outcome is
/// recorded, by the caller, so the decision log stays one-record-per-
/// alert instead of one-record-per-burst).
pub fn decide_quiet(st: &mut DaemonState, req: NotifyRequest<'_>, now_ms: u64) -> Decision {
    evaluate_request(st, req, now_ms)
}

/// The shared evaluator: builds the context from `st` and runs the pure
/// engine.
fn evaluate_request(st: &mut DaemonState, req: NotifyRequest<'_>, now_ms: u64) -> Decision {
    let policies = st.config.notifications.effective_policies();
    let offset = st.platform.clock.utc_offset_seconds();
    let (active_since_ms, escalation_round) = req
        .active
        .map_or((None, 0), |(since, round)| (Some(since), round));
    let ctx = PolicyContext {
        kind: req.kind,
        repo: req.repo.to_string(),
        project: String::new(),
        platform_id: req.platform_id.to_string(),
        session_id: req.session_id.to_string(),
        focused_visible: req.focused_visible,
        occluded: req.occluded,
        focus_mode: false,
        low_power: false,
        minute_of_day: minute_of_day(now_ms, offset),
        now_ms,
        muted_until_ms: st
            .muted_until_ms
            .get(req.repo)
            .copied()
            .filter(|&until| until > now_ms),
        recent_notify_ms: st.notify_recent.recent(req.repo, req.kind),
        active_since_ms,
        escalation_round,
    };
    braid_model::notify_policy::evaluate(&policies, &ctx)
}

/// Delivers the winning action set: the banner through the notifier (its
/// sound is the daemon-stamped choice, M114), the sound through the
/// platform player with the same stamped choice (the fake/test transport;
/// the macOS player stays silent because the banner is the one sound path,
/// M0 H-046), the badge as a debug note (the native badge delivery lands
/// with M117), `Digest`/`Silent` as no-ops.
pub fn apply_actions(
    st: &DaemonState,
    alert: AlertKind,
    payload: &NotificationPayload,
    actions: &[PolicyAction],
) {
    for action in actions {
        match action {
            PolicyAction::Banner => st.platform.notifier.notify(payload),
            PolicyAction::Sound => st.platform.sound.play_alert_sound(alert, &payload.sound),
            PolicyAction::Badge => {
                tracing::debug!(
                    repo = %payload.repo_name,
                    "badge action: the native badge delivery lands with M117"
                );
            }
            PolicyAction::Digest | PolicyAction::Silent => {}
        }
    }
}

/// The digest due time for a winning policy: its declared window, else the
/// documented default.
#[must_use]
pub fn digest_due_ms(policies: &[NotificationPolicy], policy_id: &str, now_ms: u64) -> u64 {
    let every_ms = policies
        .iter()
        .find(|policy| policy.id == policy_id)
        .and_then(|policy| policy.digest)
        .map_or(DEFAULT_DIGEST_MS, |window| window.every_ms);
    now_ms.saturating_add(every_ms)
}

/// Offers one delivered notification into the digest buffer (T3): the
/// bucket coalesces by `(kind, repo)` and carries the representative
/// payload the flush re-delivers.
pub fn offer_digest(
    st: &mut DaemonState,
    kind: NotificationKind,
    payload: NotificationPayload,
    due_ms: u64,
) {
    let repo = payload.repo_name.clone();
    st.notify_digest.offer(DigestBucket {
        kind,
        repo,
        due_ms,
        count: 1,
        last: payload,
    });
}

/// Renders the localized digest copy for one bucket (INV-07: no
/// hard-coded language in user-visible strings). M112 T1: the count is
/// pluralized per locale through the catalog's `_one`/`_few`/`_many`/
/// `_other` key forms
/// ([`braid_platform::locale::plural_key_with_availability`]) and the
/// finalized copy is stamped onto the payload (`rendered`) so the app
/// channel and the one-shot argv transport serve byte-identical copy; the
/// digest rides the `Passive` interruption level (T3: a summary never
/// breaks through Focus).
#[must_use]
fn digest_payload(bucket: &DigestBucket) -> NotificationPayload {
    let locale = std::env::var("CONTEXT_BRAID_LOCALE")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "en".to_string());
    // The `notify.*` keys live in THIS crate's catalog (`locales/`), and
    // rust-i18n embeds translations per crate — the availability check must
    // run through this crate's own `t!`, not the platform catalog's (the
    // audited digest-title bug: the platform-side check never saw the
    // daemon keys, so the raw key leaked into every digest banner).
    let key = braid_platform::locale::plural_key_with_availability(
        "notify.digest.title",
        &locale,
        u64::from(bucket.count),
        &|key, locale| rust_i18n::t!(key, locale = locale) != key,
    );
    let body = rust_i18n::t!(
        key.as_str(),
        locale = locale.as_str(),
        count = bucket.count,
        repo = bucket.repo.as_str()
    )
    .to_string();
    let payload = NotificationPayload {
        repo_name: bucket.repo.clone(),
        browser: String::new(),
        window_id: 0,
        tab_id: 0,
        url: bucket.last.url.clone(),
        kind: bucket.last.kind,
        raw_title: body,
        interruption: braid_platform::InterruptionLevel::Passive,
        rendered: None,
        // M115 T1: the digest banner is one lifecycle-managed summary per
        // `(repo, kind)` — the stable id lets a mute (or the transient
        // expiry) withdraw the coalesced banner like any other.
        identifier: format!("digest|{}|{}", bucket.repo, bucket.kind.as_str()),
        summary_argument: None,
        ..NotificationPayload::default()
    };
    braid_platform::stamp_rendered_copy(payload)
}

/// Flushes the due digest buckets (banner; called once per sync burst),
/// recording each delivery in the decision log. M114 A1: the digest rides
/// the `Passive` interruption level, so its stamped sound is silent — the
/// standalone player receives the stamped choice and a silent stamp never
/// plays (T3: a summary never breaks through Focus).
pub fn flush_digests(st: &mut DaemonState, now_ms: u64) {
    let due = st.notify_digest.flush(now_ms);
    for bucket in due {
        let payload = digest_payload(&bucket);
        crate::metrics::increment(
            DECISIONS_METRIC,
            &[("outcome", "notify"), ("reason", "digest_flush")],
            1,
        );
        st.notify_decisions.record(RecordedDecision {
            at_ms: now_ms,
            kind: bucket.kind,
            repo: bucket.repo.clone(),
            outcome: "notify",
            reason: "digest_flush".to_string(),
        });
        st.platform.notifier.notify(&payload);
        // M115 T1: the digest banner enters the lifecycle ledger under its
        // `digest|<repo>|<kind>` id — the mute trigger withdraws it with
        // the repo's banners.
        crate::notification_lifecycle::record_delivery(st, &payload, now_ms);
        st.platform
            .sound
            .play_alert_sound(bucket.last.kind, &payload.sound);
    }
}
