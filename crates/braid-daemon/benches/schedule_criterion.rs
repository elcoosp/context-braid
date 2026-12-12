//! Criterion bench for the M183 time/Focus/calendar context gate
//! (`docs/milestones/M183.md`): the decide hot path so the gate stays
//! inside the M27 budget as the condition set grows. Runs with
//! `cargo bench -p braid-daemon --bench schedule_criterion`.

use braid_daemon::schedule::ScheduleGuard;
use braid_model::schedule::{AccessState, FakeProvider, FocusMode, ScheduleCondition, TimeOfDay};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::sync::Arc;

const T0: u64 = 1_760_000_000_000;

/// A valid `TimeOfDay` for the bench fixtures (the values are literals,
/// so the struct literal avoids the fallible constructor in non-test
/// code; range validation is covered by the model's inline tests).
fn tod(hour: u8, minute: u8) -> TimeOfDay {
    TimeOfDay { hour, minute }
}

fn bench_decide_allow(c: &mut Criterion) {
    // The common path: every condition satisfied → Allow.
    let provider = Arc::new(FakeProvider::default());
    provider.set_in_meeting(true);
    provider.set_focus(FocusMode::Work);
    provider.set_local_time(tod(18, 30));
    let guard = ScheduleGuard::new(provider);
    guard.add_condition(ScheduleCondition::InMeeting);
    guard.add_condition(ScheduleCondition::FocusIs(FocusMode::Work));
    guard.add_condition(ScheduleCondition::After(tod(18, 0)));
    c.bench_function("schedule/decide_allow", |b| {
        b.iter(|| {
            black_box(guard.decide(black_box(T0)));
        });
    });
}

fn bench_decide_calendar_revoked(c: &mut Criterion) {
    // The A2 deny path: a revoked calendar short-circuits to
    // CalendarRevoked on the first condition.
    let provider = Arc::new(FakeProvider::default());
    provider.set_in_meeting(true);
    provider.set_calendar_access(AccessState::Denied);
    let guard = ScheduleGuard::new(provider);
    guard.add_condition(ScheduleCondition::InMeeting);
    guard.add_condition(ScheduleCondition::FocusIs(FocusMode::Work));
    guard.add_condition(ScheduleCondition::After(tod(18, 0)));
    c.bench_function("schedule/decide_revoked", |b| {
        b.iter(|| {
            black_box(guard.decide(black_box(T0)));
        });
    });
}

criterion_group!(benches, bench_decide_allow, bench_decide_calendar_revoked);
criterion_main!(benches);
