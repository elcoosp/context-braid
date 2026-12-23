//! M110 — Notification engine v2: policy rules, daemon gate
//! (`docs/milestones/M110.md`).
//!
//! The daemon-side tests pin the acceptance criteria, quoted for
//! plan-fidelity:
//!
//! > **A1.** Table-driven tests (≥ 100 cases) cover decisions; every
//! > suppression has a recorded reason.
//! > **A2.** Mute duration is configurable everywhere and consistent.
//! > **A3.** Same event never notifies twice across daemon restarts.
//!
//! A1's ≥ 100-case decision table lives in
//! `braid-model/tests/notify_policy.rs`; these tests pin the daemon
//! behaviour: the legacy defaults are behaviour-preserving (T4 migration)
//! with every suppression recorded in the bounded decision log, the mute
//! default comes from the config (A2), the digest windows coalesce and
//! flush on the burst cadence (T3), escalation re-notifies critical
//! alerts with round-tagged ids (T3), and the rate limits hold a flood
//! with a recorded reason. A3's restart suppression rides the M13 durable
//! dedup (rehydrated in `state.rs::rehydrate_from_store`, exercised by
//! `tests/durable_state.rs`).

use braid_daemon::commands::handle_toggle_repo_mute;
use braid_daemon::sync::process_sync_tabs;
use braid_model::config::NotificationsConfig;
use braid_model::notify_policy::{
    DigestWindow, Escalation, NotificationKind, NotificationPolicy, PolicyAction, PolicyScope,
    RateLimit,
};
use braid_model::{AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::{AlertKind, FakePlatform};
use tokio::sync::broadcast;

/// 2026-12-13T10:30:00Z.
const T0: u64 = 1_797_157_800_000;

struct Harness {
    fake: FakePlatform,
    st: braid_daemon::state::DaemonState,
}

impl Harness {
    fn with_config(notifications: NotificationsConfig) -> Self {
        let fake = FakePlatform::new();
        fake.clock.set_millis(T0);
        let (push_tx, _) = broadcast::channel(8);
        let config = BraidConfig {
            notifications,
            ..BraidConfig::default()
        };
        let st = braid_daemon::state::DaemonState::new(config, push_tx, fake.handles());
        Self { fake, st }
    }

    fn default() -> Self {
        Self::with_config(NotificationsConfig::default())
    }

    fn advance(&self, ms: u64) {
        let current = self.st.platform.clock.now_millis();
        self.fake.clock.set_millis(current.saturating_add(ms));
    }

    /// One sync burst for the tab; `focused` composes with the empty fake
    /// window stack into the focused-visible predicate.
    fn sync(&mut self, status: AgentStatus, focused: bool) {
        let now = self.st.platform.clock.now_millis();
        let payload = TabContextPayload {
            browser: "chrome".into(),
            window_id: 301,
            tab_id: 402,
            opener_tab_id: None,
            incognito: false,
            url: "https://chat.example/c/abc123".into(),
            title: "agent".into(),
            context_snippet: "Working".into(),
            status,
            is_focused: focused,
            window_bounds: None,
            updated_at_ms: now,
            adapter_health: None,
            task: None,
            tty: None,
            branch: None,
            conversation_id: None,
            remote_host: None,
        };
        process_sync_tabs(&mut self.st, vec![payload], "default");
    }

    /// The tab-establishing burst (first seen → alerts suppressed) plus a
    /// second in-window Working burst so the working window is *confirmed*
    /// (the M38 guard needs two Working observations past `min_working_ms`)
    /// and the next non-working status is a real transition.
    fn establish(&mut self) {
        self.sync(AgentStatus::Working, false);
        self.advance(1_500);
        self.sync(AgentStatus::Working, false);
    }

    /// Re-establishes a fresh confirmed turn after an attention alert:
    /// advances past the M38 attention hold (`MIN_STABLE_MS`), clears the
    /// machine back to Working and re-confirms the daemon's working window,
    /// so the next non-working claim is a real new turn.
    fn reconfirm(&mut self) {
        self.advance(1_300);
        self.sync(AgentStatus::Working, false);
        self.advance(1_500);
        self.sync(AgentStatus::Working, false);
    }

    fn recorded(&self) -> Vec<AlertKind> {
        self.fake
            .notifier
            .recorded()
            .iter()
            .map(|payload| payload.kind)
            .collect()
    }

    fn played(&self) -> Vec<AlertKind> {
        self.fake
            .sound
            .played()
            .into_iter()
            .map(|(kind, _)| kind)
            .collect()
    }

    fn decisions(&self) -> Vec<(String, String)> {
        self.st
            .notify_decisions
            .recent()
            .into_iter()
            .map(|recorded| (recorded.outcome.to_string(), recorded.reason))
            .collect()
    }
}

/// A minimal policy with one override applied.
fn policy(id: &str, edit: impl FnOnce(&mut NotificationPolicy)) -> NotificationPolicy {
    let mut p = NotificationPolicy {
        id: id.to_string(),
        scope: PolicyScope::Global,
        kinds: None,
        conditions: braid_model::notify_policy::PolicyConditions::default(),
        actions: vec![PolicyAction::Banner, PolicyAction::Sound],
        digest: None,
        rate_limit: None,
        escalation: None,
        sound: None,
        enabled: true,
    };
    edit(&mut p);
    p
}

/// The legacy defaults are behaviour-preserving (T4 migration): an
/// unfocused alert notifies through the synthesized legacy policy, and
/// the focused-visible tab is held with the recorded `focused_tab`
/// reason (A1 — every suppression has a recorded reason).
#[tokio::test]
async fn legacy_defaults_preserve_behaviour_and_record_reasons() {
    let mut h = Harness::default();
    h.establish();
    h.sync(AgentStatus::NeedsAttention, false);
    assert_eq!(
        h.recorded(),
        vec![AlertKind::NeedsAttention],
        "the unfocused alert notifies through the legacy policy"
    );
    assert_eq!(
        h.decisions(),
        vec![("notify".to_string(), "legacy-global".to_string())],
        "the notify decision is recorded with the winning policy id"
    );

    // A fresh turn on a visibly focused tab: no banner, recorded reason.
    // The M38 machine holds attention for MIN_STABLE_MS, so the new turn
    // re-establishes through `reconfirm` and ends on an Idle observation.
    h.reconfirm();
    h.sync(AgentStatus::Idle, true);
    assert_eq!(
        h.recorded().len(),
        1,
        "the focused-visible alert never delivers"
    );
    assert!(
        h.decisions()
            .iter()
            .any(|(outcome, reason)| outcome == "suppress" && reason == "focused_tab"),
        "A1: the suppression records the focused_tab reason; decisions: {:?}",
        h.decisions()
    );
}

/// A2: the mute default comes from the configured
/// `notifications.mute_duration_ms` — a mute request without an explicit
/// duration defers to it, and the muted repo is held with the recorded
/// `muted` reason.
#[tokio::test]
async fn mute_default_is_configured_and_mutes_are_recorded() {
    let notifications = NotificationsConfig {
        mute_duration_ms: 45 * 60 * 1000,
        ..NotificationsConfig::default()
    };
    let mut h = Harness::with_config(notifications);
    h.establish();
    let ops = handle_toggle_repo_mute(&mut h.st, "Workspace", 0);
    let until =
        h.st.muted_until_ms
            .get("Workspace")
            .copied()
            .expect("the mute window is armed");
    assert_eq!(
        until,
        T0 + 1_500 + 45 * 60 * 1000,
        "A2: the configured default duration applies to a 0-duration request"
    );
    assert!(matches!(
        ops.last(),
        Some(braid_store::WriteOp::SetMute { .. })
    ));

    h.sync(AgentStatus::NeedsAttention, false);
    assert!(
        h.recorded().is_empty(),
        "the muted repo never notifies during the window"
    );
    assert!(
        h.decisions()
            .iter()
            .any(|(outcome, reason)| outcome == "suppress" && reason == "muted"),
        "A1: the suppression records the muted reason"
    );
}

/// T3: a digest-window policy coalesces the alert into its bucket — no
/// immediate banner — and the next burst past the window flushes one
/// localized coalesced delivery (INV-07: the copy is a locale key).
#[tokio::test]
async fn digest_window_coalesces_and_flushes_on_the_burst() {
    let notifications = NotificationsConfig {
        policies: vec![policy("digest", |p| {
            p.kinds = Some(vec![NotificationKind::ZipReady]);
            p.actions = vec![PolicyAction::Digest];
            p.digest = Some(DigestWindow { every_ms: 100_000 });
        })],
        ..NotificationsConfig::default()
    };
    let mut h = Harness::with_config(notifications);
    h.establish();
    h.sync(AgentStatus::Completed, false);
    assert!(
        h.recorded().is_empty(),
        "the digest decision defers the banner"
    );
    assert_eq!(
        h.st.notify_digest.pending(),
        1,
        "the alert joined its coalescing bucket"
    );
    assert!(
        h.decisions()
            .iter()
            .any(|(outcome, reason)| outcome == "digest" && reason == "digest:digest"),
        "the digest decision is recorded with the policy id"
    );

    // The flush rides the burst cadence: past the window, one coalesced
    // banner delivers (the localized copy names the count and repo).
    h.advance(150_000);
    h.sync(AgentStatus::Idle, false);
    let recorded = h.fake.notifier.recorded();
    assert_eq!(recorded.len(), 1, "one coalesced digest delivery");
    assert_eq!(recorded[0].kind, AlertKind::ZipReady);
    assert!(
        recorded[0].raw_title.contains('1') && recorded[0].raw_title.contains("Workspace"),
        "the localized digest copy carries the count and repo, got: {}",
        recorded[0].raw_title
    );
    assert_eq!(h.st.notify_digest.pending(), 0, "the bucket drained");
}

/// T3: an unacknowledged critical alert escalates past the configured
/// threshold — the re-notify carries the escalated action set (the sound
/// plays) under a fresh round-tagged dedup id, and the rounds cap stops
/// the loop (INV-13/INV-14).
#[tokio::test]
async fn critical_alerts_escalate_until_the_rounds_cap() {
    let notifications = NotificationsConfig {
        policies: vec![policy("esc", |p| {
            p.kinds = Some(vec![NotificationKind::NeedsAttention]);
            p.actions = vec![PolicyAction::Banner];
            p.escalation = Some(Escalation {
                after_ms: 5_000,
                add_actions: vec![PolicyAction::Sound, PolicyAction::Badge],
                max_rounds: 1,
            });
        })],
        ..NotificationsConfig::default()
    };
    let mut h = Harness::with_config(notifications);
    h.establish();
    h.sync(AgentStatus::NeedsAttention, false);
    assert_eq!(h.recorded().len(), 1, "the first delivery is the banner");
    assert!(
        h.played().is_empty(),
        "no escalation sound before the threshold"
    );

    // Past the threshold, the same alert re-notifies escalated (round 1).
    h.advance(6_000);
    h.sync(AgentStatus::NeedsAttention, false);
    assert_eq!(
        h.recorded().len(),
        2,
        "the escalation re-notifies the critical alert"
    );
    assert_eq!(h.played().len(), 1, "the escalation adds the sound action");
    assert_eq!(
        h.st.notify_recent
            .recent("Workspace", NotificationKind::NeedsAttention)
            .len(),
        2,
        "both deliveries feed the repo's rate window"
    );

    // The rounds cap stops the loop: no third banner.
    h.advance(6_000);
    h.sync(AgentStatus::NeedsAttention, false);
    assert_eq!(h.recorded().len(), 2, "the rounds cap ends the escalation");
}

/// T3: a rate-limited policy holds a flood with the recorded
/// `rate_limited` reason — the second turn inside the window never
/// banners.
#[tokio::test]
async fn rate_limited_kinds_hold_the_flood() {
    let notifications = NotificationsConfig {
        policies: vec![policy("limited", |p| {
            p.kinds = Some(vec![NotificationKind::NeedsAttention]);
            p.actions = vec![PolicyAction::Banner];
            p.rate_limit = Some(RateLimit {
                max_per_window: 1,
                window_ms: 60_000,
            });
        })],
        ..NotificationsConfig::default()
    };
    let mut h = Harness::with_config(notifications);
    h.establish();
    h.sync(AgentStatus::NeedsAttention, false);
    assert_eq!(h.recorded().len(), 1, "the first turn notifies");

    // A new turn inside the rate window: held with a recorded reason.
    // The turn completed on the first alert, so this one re-establishes a
    // confirmed working window before the second claim.
    h.reconfirm();
    h.sync(AgentStatus::NeedsAttention, false);
    assert_eq!(
        h.recorded().len(),
        1,
        "the second turn inside the window is rate-limited"
    );
    assert!(
        h.decisions()
            .iter()
            .any(|(outcome, reason)| outcome == "suppress" && reason == "rate_limited"),
        "A1: the rate-limited suppression records its reason; decisions: {:?}",
        h.decisions()
    );

    // Past the window the limit resets.
    h.advance(61_000);
    h.reconfirm();
    h.sync(AgentStatus::NeedsAttention, false);
    assert_eq!(h.recorded().len(), 2, "the window slid: the turn notifies");
}

/// Explicit policies replace the legacy synthesis: a policy scoped to one
/// kind means every other kind has no candidate and is held with the
/// recorded `no_policy` reason (the honest default for a scoped policy
/// set).
#[tokio::test]
async fn explicit_policy_sets_scope_the_kinds() {
    let notifications = NotificationsConfig {
        policies: vec![policy("zip-only", |p| {
            p.kinds = Some(vec![
                NotificationKind::ZipReady,
                NotificationKind::TurnComplete,
            ]);
        })],
        ..NotificationsConfig::default()
    };
    let mut h = Harness::with_config(notifications);
    h.establish();
    h.sync(AgentStatus::NeedsAttention, false);
    assert!(
        h.recorded().is_empty(),
        "a kind outside the explicit policy set has no candidate"
    );
    assert!(
        h.decisions()
            .iter()
            .any(|(outcome, reason)| outcome == "suppress" && reason == "no_policy"),
        "A1: the uncovered kind records the no_policy reason"
    );
    // The first alert completed the turn; re-establish through the M38
    // hold and finish the fresh turn — the covered kind then notifies.
    h.reconfirm();
    h.sync(AgentStatus::Idle, false);
    assert_eq!(
        h.recorded(),
        vec![AlertKind::TurnComplete],
        "a covered kind notifies through the explicit policy"
    );
}
