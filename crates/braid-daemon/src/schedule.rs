//! The M183 time, Focus and calendar-aware context gate
//! (`docs/milestones/M183.md`): the daemon-side twin of
//! [`braid_model::schedule`]. It injects a
//! [`FocusCalendarProvider`](braid_model::schedule::FocusCalendarProvider)
//! as `Arc<dyn …>` (the M2 platform-injection convention), reads a
//! privacy-safe snapshot at the deterministic clock, and decides
//! whether a rule or notification may fire against the T2 condition
//! set (`in_meeting()`, `focus_is("Work")`, `after("18:00")`).
//!
//! > **T1.** EventKit read-only integration (opt-in) for "in a
//! > meeting" conditions; time windows; Focus state signals;
//! > battery/low power.
//! > **T2.** Condition functions `in_meeting()`, `focus_is("Work")`,
//! > `after("18:00")`.
//! > **T3.** Privacy: calendar data stays local, only a boolean is
//! > exposed to rules.
//!
//! > **A1.** Rules using these conditions behave correctly in tests
//! > with fake calendar/focus providers.
//! > **A2.** Revoking calendar access disables dependent conditions
//! > gracefully with UI explanation.
//!
//! The guard holds no Apple state: the real EventKit/Focus provider
//! lands with M117 (`docs/milestones/M117.md`) behind the same trait,
//! so every rule path here is testable with
//! [`FakeProvider`](braid_model::schedule::FakeProvider) and the
//! deterministic `now_ms` (A1). Deny outcomes carry a
//! [`DenyReason`](braid_model::schedule::DenyReason) so the daemon can
//! surface the A2 UI explanation; a `tracing::debug!` line records the
//! decision at the observability seam (the M15/M17 convention).

use braid_model::schedule::{
    ContextGate, ContextSnapshot, DenyReason, FocusCalendarProvider, GateOutcome, ScheduleCondition,
};
use std::sync::{Arc, Mutex};

/// The M183 context gate (T1/T2/T3, A1/A2). Holds the injected provider
/// and a [`ContextGate`] (the condition set + global off switch). The
/// daemon constructs one per rule/notification source and calls
/// [`Self::decide`] before firing.
pub struct ScheduleGuard {
    provider: Arc<dyn FocusCalendarProvider>,
    gate: Mutex<ContextGate>,
}

impl ScheduleGuard {
    /// Builds a guard over `provider` with an empty condition set (T1).
    #[must_use]
    pub fn new(provider: Arc<dyn FocusCalendarProvider>) -> Self {
        Self {
            provider,
            gate: Mutex::new(ContextGate::new()),
        }
    }

    /// Adds a T2 condition the guard evaluates on every decision.
    pub fn add_condition(&self, condition: ScheduleCondition) {
        if let Ok(mut guard) = self.gate.lock() {
            guard.add(condition);
        }
    }

    /// Sets the global off switch (T1): when on, every decision denies
    /// with [`DenyReason::GlobalOff`].
    pub fn set_global_off(&self, on: bool) {
        if let Ok(mut guard) = self.gate.lock() {
            guard.set_global_off(on);
        }
    }

    /// Reads a snapshot from the provider at `now_ms` and decides
    /// against the configured condition set (A1/A2). `now_ms` is the
    /// deterministic clock the daemon passes (the event's `at_ms`); the
    /// guard never reads a wall clock so it is testable on recorded
    /// traces (A1). Returns the [`GateOutcome`] and records the decision
    /// at the observability seam.
    #[must_use]
    pub fn decide(&self, now_ms: u64) -> GateOutcome {
        let snapshot = self.provider.snapshot(now_ms);
        let outcome = self
            .gate
            .lock()
            .map_or(GateOutcome::Deny(DenyReason::ConditionFailed), |g| {
                g.decide(&snapshot)
            });
        tracing::debug!(
            target: "braid::schedule",
            now_ms,
            focus = %snapshot.focus.as_str(),
            in_meeting = snapshot.in_meeting,
            outcome = %outcome_label(outcome),
            "schedule gate decision"
        );
        outcome
    }

    /// Returns the snapshot the guard would decide against at `now_ms`
    /// (T3: the explain/audit surface — the privacy-safe view only).
    #[must_use]
    pub fn snapshot(&self, now_ms: u64) -> ContextSnapshot {
        self.provider.snapshot(now_ms)
    }
}

/// Maps an outcome to a stable `tracing` field label (the M15/M17
/// observability convention).
fn outcome_label(outcome: GateOutcome) -> &'static str {
    if outcome.is_allowed() {
        "allow"
    } else {
        "deny"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use braid_model::schedule::{AccessState, FakeProvider, FocusMode, TimeOfDay};

    const T0: u64 = 1_760_000_000_000;

    #[test]
    fn a1_allow_when_every_condition_holds() {
        // A1: "Rules using these conditions behave correctly in tests
        // with fake calendar/focus providers".
        let provider = Arc::new(FakeProvider::default());
        provider.set_in_meeting(true);
        provider.set_focus(FocusMode::Work);
        provider.set_local_time(TimeOfDay::new(18, 30).expect("valid"));
        let guard = ScheduleGuard::new(provider);
        guard.add_condition(ScheduleCondition::InMeeting);
        guard.add_condition(ScheduleCondition::FocusIs(FocusMode::Work));
        guard.add_condition(ScheduleCondition::After(
            TimeOfDay::new(18, 0).expect("valid"),
        ));
        assert_eq!(guard.decide(T0), GateOutcome::Allow);
    }

    #[test]
    fn a2_calendar_revoked_denies_with_explanation() {
        // A2: "Revoking calendar access disables dependent conditions
        // gracefully with UI explanation".
        let provider = Arc::new(FakeProvider::default());
        provider.set_in_meeting(true);
        let guard = ScheduleGuard::new(provider.clone());
        guard.add_condition(ScheduleCondition::InMeeting);
        assert_eq!(guard.decide(T0), GateOutcome::Allow);
        provider.set_calendar_access(AccessState::Denied);
        assert_eq!(
            guard.decide(T0),
            GateOutcome::Deny(DenyReason::CalendarRevoked)
        );
    }

    #[test]
    fn t1_global_off_denies_everything() {
        // T1: the global off switch.
        let provider = Arc::new(FakeProvider::default());
        provider.set_in_meeting(true);
        let guard = ScheduleGuard::new(provider);
        guard.add_condition(ScheduleCondition::InMeeting);
        assert_eq!(guard.decide(T0), GateOutcome::Allow);
        guard.set_global_off(true);
        assert_eq!(guard.decide(T0), GateOutcome::Deny(DenyReason::GlobalOff));
    }
}
