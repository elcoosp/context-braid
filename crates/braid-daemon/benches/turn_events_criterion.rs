//! Criterion bench for the M40 turn-event derivation
//! (`docs/milestones/M40.md` T3): `process_sync_tabs` over a tab trace that
//! repeatedly enters confirmed working streaks and completes turns, so the
//! streak bookkeeping + machine revalidation + event publish stay inside
//! the M27 budget as the spec evolves. Runs with
//! `cargo bench -p braid-daemon --bench turn_events_criterion`.

use braid_daemon::{DaemonState, process_sync_tabs};
use braid_model::BraidConfig;
use braid_model::domain::{AgentStatus, TabContextPayload};
use braid_platform::FakePlatform;
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use tokio::sync::broadcast;

const T0: u64 = 1_760_000_000_000;
/// Turn shape per cycle: idle -> working (streak opens) -> working (window
/// elapses, confirmed) -> idle (confirmed end completes the turn).
const CYCLE_MS: u64 = 6_000;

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

/// Drives `turns` full cycles through the sync path, consuming the
/// published events, so one iteration ≈ `turns` derived turns.
fn derive_turns(turns: usize) -> usize {
    let fake = FakePlatform::new();
    fake.clock.set_millis(T0);
    let (push_tx, _) = broadcast::channel(64);
    let mut st = DaemonState::new(BraidConfig::default(), push_tx, fake.handles());
    let mut events = st.turn_events.subscribe();
    let mut now = T0;
    let mut count = 0usize;
    for _ in 0..turns {
        fake.clock.set_millis(now);
        process_sync_tabs(
            &mut st,
            vec![payload(AgentStatus::Idle, now)],
            braid_daemon::session::DEFAULT_PROFILE,
        );
        now += 1_000;
        fake.clock.set_millis(now);
        process_sync_tabs(
            &mut st,
            vec![payload(AgentStatus::Working, now)],
            braid_daemon::session::DEFAULT_PROFILE,
        );
        while events.try_recv().is_ok() {
            count += 1;
        }
        now += CYCLE_MS;
        fake.clock.set_millis(now);
        process_sync_tabs(
            &mut st,
            vec![payload(AgentStatus::Working, now)],
            braid_daemon::session::DEFAULT_PROFILE,
        );
        now += 1_500;
        fake.clock.set_millis(now);
        process_sync_tabs(
            &mut st,
            vec![payload(AgentStatus::Idle, now)],
            braid_daemon::session::DEFAULT_PROFILE,
        );
        while events.try_recv().is_ok() {
            count += 1;
        }
    }
    count
}

fn turn_event_derivation(c: &mut Criterion) {
    // The confirmed-turn path spawns the drop-inbox task: enter a runtime
    // once so the spawn has a context on this thread.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok();
    let _guard = rt.as_ref().map(|rt| rt.enter());
    c.bench_function("turn_event_derivation_32_turns", |b| {
        b.iter(|| black_box(derive_turns(black_box(32))));
    });
}

criterion_group!(benches, turn_event_derivation);
criterion_main!(benches);
