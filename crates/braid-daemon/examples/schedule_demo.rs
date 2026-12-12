//! M183 demo (`docs/milestones/M183.md`): drives the time/Focus/
//! calendar context gate with a fake provider — a rule that fires
//! only in a meeting, in the Work Focus, after 18:00 local; then
//! shows the A2 graceful deny when the calendar grant is revoked.
//!
//! ```sh
//! cargo run -p braid-daemon --example schedule_demo
//! ```

use braid_daemon::schedule::ScheduleGuard;
use braid_model::schedule::{
    AccessState, DenyReason, FakeProvider, FocusMode, GateOutcome, ScheduleCondition, TimeOfDay,
};
use std::sync::Arc;

const T0: u64 = 1_760_000_000_000;

/// A valid `TimeOfDay` for the demo fixtures (literal values, so the
/// struct literal avoids the fallible constructor in non-test code).
fn tod(hour: u8, minute: u8) -> TimeOfDay {
    TimeOfDay { hour, minute }
}

fn main() {
    let provider = Arc::new(FakeProvider::default());
    provider.set_in_meeting(true);
    provider.set_focus(FocusMode::Work);
    provider.set_local_time(tod(18, 30));

    let guard = ScheduleGuard::new(provider.clone());
    // T2: `in_meeting()`, `focus_is("Work")`, `after("18:00")`.
    guard.add_condition(ScheduleCondition::InMeeting);
    guard.add_condition(ScheduleCondition::FocusIs(FocusMode::Work));
    guard.add_condition(ScheduleCondition::After(tod(18, 0)));

    println!("M183 time/Focus/calendar context gate\n");

    match guard.decide(T0) {
        GateOutcome::Allow => println!("after 18:00, in a meeting, Work focus → allow"),
        GateOutcome::Deny(reason) => {
            println!("unexpected deny: {}", reason.as_str());
        }
    }

    // Flip the focus away from Work (T1: Focus state signals).
    provider.set_focus(FocusMode::Personal);
    match guard.decide(T0) {
        GateOutcome::Deny(DenyReason::ConditionFailed) => {
            println!("Personal focus (not Work) → deny: condition_failed");
        }
        other => println!("unexpected: {other:?}"),
    }
    provider.set_focus(FocusMode::Work);

    // Before 18:00 (T2: `after("18:00")` is false).
    provider.set_local_time(tod(9, 0));
    match guard.decide(T0) {
        GateOutcome::Deny(DenyReason::ConditionFailed) => {
            println!("09:00 (before 18:00) → deny: condition_failed");
        }
        other => println!("unexpected: {other:?}"),
    }
    provider.set_local_time(tod(18, 30));

    // A2: revoke the calendar grant — the in_meeting condition denies
    // with an explanation, not a bare false.
    provider.set_calendar_access(AccessState::Denied);
    match guard.decide(T0) {
        GateOutcome::Deny(DenyReason::CalendarRevoked) => {
            println!(
                "calendar revoked → deny: calendar_revoked (UI: explain the grant was revoked)"
            );
        }
        other => println!("unexpected: {other:?}"),
    }

    // T1: the global off switch denies everything.
    provider.set_calendar_access(AccessState::Granted);
    guard.set_global_off(true);
    match guard.decide(T0) {
        GateOutcome::Deny(DenyReason::GlobalOff) => println!("global off → deny: global_off"),
        other => println!("unexpected: {other:?}"),
    }
}
