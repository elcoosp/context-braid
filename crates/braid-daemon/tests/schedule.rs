//! Integration tests for the M183 time/focus/calendar-aware context
//! gate (`docs/milestones/M183.md`). Pins the plan's acceptance
//! criteria against the daemon's [`ScheduleGuard`] driven by a fake
//! provider, so the gate is deterministic and runs on the
//! platform-independent subset (Linux CI) — the M183 A1 posture.
//!
//! > **A1.** Rules using these conditions behave correctly in tests
//! > with fake calendar/focus providers.
//! > **A2.** Revoking calendar access disables dependent conditions
//! > gracefully with UI explanation.

use braid_daemon::schedule::ScheduleGuard;
use braid_model::schedule::{
    AccessState, ContextGate, ContextSnapshot, DenyReason, FakeProvider, FocusCalendarProvider,
    FocusMode, GateOutcome, ScheduleCondition, TimeOfDay,
};
use std::sync::Arc;

const T0: u64 = 1_760_000_000_000;

/// A valid `TimeOfDay` for the test fixtures (T1 validation is covered
/// in the model's inline tests). Uses the struct literal so the helper
/// stays panic-free in non-`#[test]` code (clippy scopes `expect` to
/// `#[test]` functions, not free helpers).
fn tod(hour: u8, minute: u8) -> TimeOfDay {
    TimeOfDay { hour, minute }
}

/// A1 — "Rules using these conditions behave correctly in tests with
/// fake calendar/focus providers": the M183 T2 condition set
/// (`in_meeting()`, `focus_is("Work")`, `after("18:00")`) evaluates
/// correctly against a scripted fake provider snapshot.
#[test]
fn a1_conditions_behave_correctly_with_fake_provider() {
    // T2: `in_meeting()`, `focus_is("Work")`, `after("18:00")`.
    let provider = Arc::new(FakeProvider::default());
    provider.set_in_meeting(true);
    provider.set_focus(FocusMode::Work);
    // Local 18:30 — past the 18:00 `after` gate.
    provider.set_local_time(tod(18, 30));
    let guard = ScheduleGuard::new(provider.clone());
    guard.add_condition(ScheduleCondition::InMeeting);
    guard.add_condition(ScheduleCondition::FocusIs(FocusMode::Work));
    guard.add_condition(ScheduleCondition::After(tod(18, 0)));

    // All three satisfied → Allow.
    assert_eq!(guard.decide(T0), GateOutcome::Allow);

    // Flip one condition false (T1: focus state signals): the gate
    // denies with `ConditionFailed`.
    provider.set_focus(FocusMode::Personal);
    assert_eq!(
        guard.decide(T0),
        GateOutcome::Deny(DenyReason::ConditionFailed)
    );

    // `after("18:00")` is false before 18:00 (T2).
    provider.set_focus(FocusMode::Work);
    provider.set_local_time(tod(9, 0));
    assert_eq!(
        guard.decide(T0),
        GateOutcome::Deny(DenyReason::ConditionFailed)
    );
}

/// A1 (pure-model half) — the pure [`ContextGate`] evaluates against
/// a [`ContextSnapshot`] without a provider, so rules can be unit-tested
/// deterministically (the A1 "fake calendar/focus providers" path).
#[test]
fn a1_context_gate_evaluates_a_snapshot_directly() {
    let mut gate = ContextGate::new();
    gate.add(ScheduleCondition::LowPower);
    let mut snap = ContextSnapshot::new(T0);
    snap.low_power = true;
    assert_eq!(gate.decide(&snap), GateOutcome::Allow);
    snap.low_power = false;
    assert_eq!(
        gate.decide(&snap),
        GateOutcome::Deny(DenyReason::ConditionFailed)
    );
}

/// A2 — "Revoking calendar access disables dependent conditions
/// gracefully with UI explanation": a revoked calendar makes the
/// `InMeeting` condition return `CalendarRevoked` (the explanation),
/// not `ConditionFailed`, so the UI can tell the user *why* it stopped.
#[test]
fn a2_revoking_calendar_disables_in_meeting_gracefully() {
    let provider = Arc::new(FakeProvider::default());
    provider.set_in_meeting(true);
    provider.set_calendar_access(AccessState::Granted);
    let guard = ScheduleGuard::new(provider.clone());
    guard.add_condition(ScheduleCondition::InMeeting);
    assert_eq!(guard.decide(T0), GateOutcome::Allow);

    // Revoke calendar access (A2): the dependent condition is disabled
    // with a UI explanation, never a bare false.
    provider.set_calendar_access(AccessState::Denied);
    match guard.decide(T0) {
        GateOutcome::Deny(DenyReason::CalendarRevoked) => {}
        other => panic!("expected CalendarRevoked, got {other:?}"),
    }
    assert_eq!(
        DenyReason::CalendarRevoked.as_str(),
        "calendar_revoked",
        "the deny reason carries a stable UI explanation"
    );
}

/// A2 (symmetric) — revoking *focus* access disables `FocusIs` with
/// `FocusRevoked`; time-only conditions (`after`) stay usable because
/// they need no calendar/focus grant (T1: "time windows").
#[test]
fn a2_revoking_focus_disables_focus_is_but_not_time_conditions() {
    let provider = Arc::new(FakeProvider::default());
    provider.set_local_time(tod(19, 0));
    let guard = ScheduleGuard::new(provider.clone());
    guard.add_condition(ScheduleCondition::FocusIs(FocusMode::Work));
    guard.add_condition(ScheduleCondition::After(tod(18, 0)));

    // Revoke focus access (A2): the FocusIs arm denies with FocusRevoked
    // even though the time condition would pass on its own.
    provider.set_focus_access(AccessState::Denied);
    assert_eq!(
        guard.decide(T0),
        GateOutcome::Deny(DenyReason::FocusRevoked)
    );

    // A time-only rule keeps working with every access revoked (T1).
    let mut time_only = ContextGate::new();
    time_only.add(ScheduleCondition::After(tod(18, 0)));
    let mut snap = ContextSnapshot::new(T0);
    snap.local_time = tod(19, 0);
    snap.calendar_access = AccessState::Denied;
    snap.focus_access = AccessState::Denied;
    assert_eq!(time_only.decide(&snap), GateOutcome::Allow);
}

/// T3 — "calendar data stays local, only a boolean is exposed to
/// rules": the [`ContextSnapshot`] exposes `in_meeting: bool`, never a
/// meeting title/attendee, so a rule cannot leak calendar content.
#[test]
fn t3_snapshot_exposes_only_a_boolean_for_calendar() {
    let provider = Arc::new(FakeProvider::default());
    provider.set_in_meeting(true);
    let snap = provider.snapshot(T0);
    // The only calendar-derived field is the boolean (T3); there is no
    // title/attendee field on the snapshot.
    assert!(snap.in_meeting);
    assert_eq!(snap.calendar_access, AccessState::Granted);
}

/// T1 — "battery/low power" plus the global off switch (T1/T2 budget
/// posture): the global off switch denies everything with `GlobalOff`.
#[test]
fn t1_global_off_switch_denies_everything() {
    let provider = Arc::new(FakeProvider::default());
    provider.set_in_meeting(true);
    let guard = ScheduleGuard::new(provider);
    guard.add_condition(ScheduleCondition::InMeeting);
    assert_eq!(guard.decide(T0), GateOutcome::Allow);
    guard.set_global_off(true);
    assert_eq!(guard.decide(T0), GateOutcome::Deny(DenyReason::GlobalOff));
}
