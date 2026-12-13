//! M40 demo (`docs/milestones/M40.md` T3): drives a synthetic status trace
//! through the daemon's sync path on the `FakePlatform` and prints the
//! derived `turn.started/turn.completed` events with their durations.
//!
//! ```sh
//! cargo run -p braid-daemon --example turn_events_demo
//! ```

use braid_daemon::{DaemonState, process_sync_tabs};
use braid_model::domain::{AgentStatus, TabContextPayload};
use braid_model::{BraidConfig, TurnEvent};
use braid_platform::FakePlatform;
use tokio::sync::broadcast;

const T0: u64 = 1_760_000_000_000;

fn payload(status: AgentStatus, at_ms: u64) -> TabContextPayload {
    TabContextPayload {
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
        updated_at_ms: at_ms,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

fn main() {
    // The confirmed completion spawns the drop-inbox task: enter a runtime
    // so the spawn has a context on this thread.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok();
    let _guard = rt.as_ref().map(|rt| rt.enter());
    let fake = FakePlatform::new();
    fake.clock.set_millis(T0);
    let (push_tx, _) = broadcast::channel(64);
    let mut st = DaemonState::new(BraidConfig::default(), push_tx, fake.handles());
    let mut events = st.turn_events.subscribe();
    println!("M40 turn events — driving a two-turn trace through process_sync_tabs\n");

    let steps: Vec<(AgentStatus, u64)> = vec![
        (AgentStatus::Idle, 0),
        (AgentStatus::Working, 1_000),
        (AgentStatus::Working, 3_000),
        (AgentStatus::Idle, 4_500),
        (AgentStatus::Idle, 10_000),
        (AgentStatus::Working, 11_000),
        (AgentStatus::Working, 14_000),
        (AgentStatus::Idle, 20_000),
    ];
    for (status, delta) in steps {
        let now = T0 + delta;
        fake.clock.set_millis(now);
        process_sync_tabs(
            &mut st,
            vec![payload(status, now)],
            braid_daemon::session::DEFAULT_PROFILE,
        );
    }
    while let Ok(event) = events.try_recv() {
        match event {
            TurnEvent::TurnStarted { turn_id, at_ms } => {
                println!("  t={at_ms:>6} turn.started    turn={turn_id} (t = {at_ms})");
            }
            TurnEvent::TurnCompleted {
                turn_id,
                at_ms,
                duration_ms,
            } => {
                println!("  t={at_ms:>6} turn.completed  turn={turn_id} duration={duration_ms} ms");
            }
        }
    }
    println!("\nthe events carry the payload status the machine validated (M38 T2)");
}
