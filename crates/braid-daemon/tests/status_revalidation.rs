//! M38 T2 — daemon-side revalidation through the shared status machine
//! (`docs/milestones/M38.md`): the daemon feeds every `sync_tabs` claim
//! into the per-tab machine and decides on the machine's view, with the
//! per-platform anti-glitch window as the second guard. The deterministic
//! `FakePlatform` (M2/M24) drives every timestamp; no sleeps, no macOS.

use braid_daemon::{DaemonState, TabKey, process_sync_tabs};
use braid_model::config::NotificationsConfig;
use braid_model::{AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use std::collections::BTreeMap;
use tokio::sync::broadcast;

const T0: u64 = 1_760_000_000_000;

struct Harness {
    fake: FakePlatform,
    st: DaemonState,
    browser: &'static str,
    window_id: i64,
    tab_id: i64,
}

impl Harness {
    fn new(browser: &'static str) -> Self {
        let fake = FakePlatform::new();
        fake.clock.set_millis(T0);
        let (push_tx, _) = broadcast::channel(8);
        let st = DaemonState::new(BraidConfig::default(), push_tx, fake.handles());
        Self {
            fake,
            st,
            browser,
            window_id: 301,
            tab_id: 402,
        }
    }

    fn with_config(browser: &'static str, notifications: NotificationsConfig) -> Self {
        let fake = FakePlatform::new();
        fake.clock.set_millis(T0);
        let (push_tx, _) = broadcast::channel(8);
        let config = BraidConfig {
            notifications,
            ..BraidConfig::default()
        };
        let st = DaemonState::new(config, push_tx, fake.handles());
        Self {
            fake,
            st,
            browser,
            window_id: 301,
            tab_id: 402,
        }
    }

    /// Advances the deterministic clock by `ms` (relative to the current
    /// scripted time).
    fn advance(&self, ms: u64) {
        let current = self.st.platform.clock.now_millis();
        self.fake.clock.set_millis(current.saturating_add(ms));
    }

    fn sync(&mut self, status: AgentStatus) {
        let now = self.st.platform.clock.now_millis();
        let payload = TabContextPayload {
            browser: self.browser.into(),
            window_id: self.window_id,
            tab_id: self.tab_id,
            opener_tab_id: None,
            incognito: false,
            url: "https://chat.example/c/abc123".into(),
            title: "agent".into(),
            context_snippet: "Working".into(),
            status,
            is_focused: false,
            window_bounds: None,
            updated_at_ms: now,
            adapter_health: None,
            task: None,
            tty: None,
            branch: None,
            conversation_id: None,
            remote_host: None,
        };
        process_sync_tabs(
            &mut self.st,
            vec![payload],
            braid_daemon::session::DEFAULT_PROFILE,
        );
    }

    fn key(&self) -> TabKey {
        TabKey::new(
            self.browser,
            self.window_id,
            self.tab_id,
            self.st.browser_epoch(self.browser),
        )
    }

    fn stored_status(&self) -> AgentStatus {
        self.st
            .tabs
            .get(&self.key())
            .map_or(AgentStatus::Idle, |(payload, _)| payload.status)
    }

    fn session(&mut self) -> &mut braid_daemon::session::TabSession {
        let key = self.key();
        self.st
            .sessions
            .edit(&key)
            .unwrap_or_else(|| unreachable!("session exists after a sync"))
    }
}

/// Hysteresis (M38 A3) through the wire: an unconfirmed working→idle flap
/// inside the hold window is damped — the stored payload keeps `Working`
/// instead of mirroring the flap.
#[tokio::test]
async fn unconfirmed_flap_is_damped() {
    let mut h = Harness::new("chrome");
    h.sync(AgentStatus::Idle);
    h.advance(1_000);
    h.sync(AgentStatus::Working);
    h.advance(300);
    h.sync(AgentStatus::Idle);
    assert_eq!(
        h.stored_status(),
        AgentStatus::Working,
        "the machine must hold working across the sub-hold-window flap"
    );
    h.advance(1_500);
    h.sync(AgentStatus::Idle);
    assert_eq!(
        h.stored_status(),
        AgentStatus::Idle,
        "confirmed idle evidence after the hold window applies"
    );
}

/// The confirmed-turn-end bypass: a working window confirmed by the
/// second guard (≥ the anti-glitch window) that reports idle is a genuine
/// turn end — the machine's hold window must not swallow it (the
/// `anti_glitch.rs` contract, INV-14 alert path).
#[tokio::test]
async fn confirmed_turn_end_bypasses_the_hold_window() {
    let mut h = Harness::new("chrome");
    h.sync(AgentStatus::Idle);
    h.advance(1_000);
    h.sync(AgentStatus::Working);
    // The daemon confirmation window (1 200 ms default) has elapsed.
    h.advance(2_000);
    h.sync(AgentStatus::Working);
    assert!(h.session().confirmed_working, "the second guard confirmed");
    h.advance(150);
    h.sync(AgentStatus::Idle);
    assert_eq!(
        h.stored_status(),
        AgentStatus::Idle,
        "a confirmed turn end applies immediately"
    );
}

/// M38 T2 per-platform override: the working-confirmation window is
/// per platform; an override delays confirmation for that browser only.
#[tokio::test]
async fn per_platform_working_window() {
    let notifications = NotificationsConfig {
        min_working_ms_per_platform: BTreeMap::from([("chrome".into(), 5_000)]),
        ..NotificationsConfig::default()
    };
    let mut h = Harness::with_config("chrome", notifications);
    h.sync(AgentStatus::Idle);
    h.advance(1_000);
    h.sync(AgentStatus::Working);
    h.advance(2_000);
    h.sync(AgentStatus::Working);
    assert!(
        !h.session().confirmed_working,
        "chrome's 5 s window must not confirm at 2 s"
    );
    h.advance(3_000);
    h.sync(AgentStatus::Working);
    assert!(h.session().confirmed_working, "confirmed at 5 s");
}

/// A2 through the wire: a completed turn survives later idle claims in the
/// stored payload (the machine holds it; network/claims never downgrade).
#[tokio::test]
async fn completed_claim_holds_against_idle_claims() {
    let mut h = Harness::new("chrome");
    h.sync(AgentStatus::Idle);
    h.advance(1_000);
    h.sync(AgentStatus::Working);
    h.advance(5_000);
    h.sync(AgentStatus::Completed);
    assert_eq!(h.stored_status(), AgentStatus::Completed);
    h.advance(1_500);
    h.sync(AgentStatus::Idle);
    assert_eq!(
        h.stored_status(),
        AgentStatus::Completed,
        "A2: an idle claim never downgrades a completed turn"
    );
}
