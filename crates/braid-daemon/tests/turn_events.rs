//! M40 T3 — the daemon's turn lifecycle events (`docs/milestones/M40.md`):
//! `process_sync_tabs` derives `turn.started` / `turn.completed` from the
//! validated status transitions and publishes them with duration on the
//! bounded channel. The deterministic `FakePlatform` (M2/M24) drives every
//! timestamp; no sleeps, no macOS.

use braid_daemon::{DaemonState, process_sync_tabs};
use braid_model::{AgentStatus, BraidConfig, TabContextPayload, TurnEvent};
use braid_platform::FakePlatform;
use tokio::sync::broadcast;

const T0: u64 = 1_760_000_000_000;

struct Harness {
    fake: FakePlatform,
    st: DaemonState,
}

impl Harness {
    fn new() -> Self {
        let fake = FakePlatform::new();
        fake.clock.set_millis(T0);
        let (push_tx, _) = broadcast::channel(8);
        let st = DaemonState::new(BraidConfig::default(), push_tx, fake.handles());
        Self { fake, st }
    }

    fn advance(&self, ms: u64) {
        let current = self.st.platform.clock.now_millis();
        self.fake.clock.set_millis(current.saturating_add(ms));
    }

    fn sync(&mut self, status: AgentStatus) {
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
}

/// T3: a confirmed turn emits `turn.started` at the streak start and
/// `turn.completed` with the streak's duration.
#[tokio::test]
async fn confirmed_turn_emits_started_and_completed_with_duration() {
    let mut h = Harness::new();
    let mut events = h.st.turn_events.subscribe();
    h.sync(AgentStatus::Idle);
    h.advance(1_000);
    h.sync(AgentStatus::Working);
    let started = events.try_recv();
    assert!(started.is_ok(), "the streak start publishes turn.started");
    let Ok(TurnEvent::TurnStarted {
        turn_id,
        at_ms: started_at,
    }) = started
    else {
        unreachable!("checked above");
    };
    assert_eq!(started_at, T0 + 1_000);
    assert_ne!(turn_id, "", "the id is present");

    // The anti-glitch window (1 200 ms) elapses -> the streak confirms.
    h.advance(2_000);
    h.sync(AgentStatus::Working);
    h.advance(1_500);
    h.sync(AgentStatus::Idle);
    let completed = events.try_recv();
    assert!(completed.is_ok(), "the completion publishes");
    let Ok(TurnEvent::TurnCompleted {
        turn_id: completed_id,
        at_ms,
        duration_ms,
    }) = completed
    else {
        unreachable!("checked above");
    };
    assert_eq!(completed_id, turn_id, "start and completion share the id");
    assert_eq!(at_ms, T0 + 4_500);
    assert_eq!(duration_ms, 3_500, "duration = completion - streak start");
}

/// An unconfirmed blip (below the anti-glitch window) never completes the
/// turn — the machine damps the flap, the streak continues, and only a
/// confirmed completion closes the turn with its full duration.
#[tokio::test]
async fn unconfirmed_streak_never_completes_a_turn() {
    let mut h = Harness::new();
    let mut events = h.st.turn_events.subscribe();
    h.sync(AgentStatus::Idle);
    h.advance(1_000);
    h.sync(AgentStatus::Working);
    let started = events.try_recv();
    assert!(started.is_ok(), "turn.started published");
    let Ok(TurnEvent::TurnStarted { turn_id, .. }) = started else {
        unreachable!("checked above");
    };
    // The working->idle blip inside the hold window is damped (M38 A3): the
    // streak continues, so nothing publishes — no completion, no re-start.
    h.advance(300);
    h.sync(AgentStatus::Working);
    h.advance(300);
    h.sync(AgentStatus::Idle);
    assert!(
        events.try_recv().is_err(),
        "a damped blip must not publish any turn event"
    );
    // The streak confirms once the window elapses, and its eventual end
    // completes the turn with the full streak duration.
    h.advance(5_000);
    h.sync(AgentStatus::Working);
    assert!(
        events.try_recv().is_err(),
        "the continuing streak does not re-start the turn"
    );
    h.advance(500);
    h.sync(AgentStatus::Idle);
    let completed = events.try_recv();
    assert!(completed.is_ok(), "the confirmed end completes");
    let Ok(TurnEvent::TurnCompleted {
        turn_id: completed_id,
        duration_ms,
        ..
    }) = completed
    else {
        unreachable!("checked above");
    };
    assert_eq!(
        completed_id, turn_id,
        "the id stays stable for alerts (H-071)"
    );
    assert_eq!(duration_ms, 6_100, "duration spans the whole streak");
}
