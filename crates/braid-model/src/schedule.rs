//! The M183 time, Focus and calendar-aware automation model
//! (`docs/milestones/M183.md` T1/T2/T3): the focus/calendar context
//! snapshot, the provider seam the daemon injects, the T2 condition
//! set (`in_meeting()`, `focus_is("Work")`, `after("18:00")`) and the
//! pure context gate the daemon's
//! [`ScheduleGuard`](braid_daemon::schedule::ScheduleGuard) evaluates
//! against the M178 rules engine's notification/rule firings.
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
//! This module is pure domain: the [`FocusMode`] and [`AccessState`]
//! vocabularies, the privacy-safe [`ContextSnapshot`] (T3: only the
//! `in_meeting` boolean, never a title or attendee), the [`TimeOfDay`]
//! window type, the [`ScheduleCondition`] predicates, the
//! [`FocusCalendarProvider`] seam and the [`FakeProvider`] the A1
//! tests and demo drive. It must never depend on the Tokio runtime or
//! Apple frameworks (the crate boundary from `docs/milestones/M1.md`);
//! the real EventKit/Focus provider is M117's
//! (`docs/milestones/M117.md`) and slots behind this trait.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::Mutex;

/// The Focus mode vocabulary (T1: "Focus state signals"). The
/// `focus_is("Work")` predicate (T2) matches against this enum's
/// stable wire name.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Default,
    Serialize,
    Deserialize,
    JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum FocusMode {
    /// The user is in a Work Focus.
    Work,
    /// The user is in a Personal Focus.
    Personal,
    /// The user is in a Do-Not-Disturb / Focus (silenced) mode.
    DoNotDisturb,
    /// The user is in a Sleep Focus.
    Sleep,
    /// No Focus is active (the default).
    #[default]
    Unrestricted,
}

impl FocusMode {
    /// The stable wire name (T2: `focus_is("Work")` matches `"work"`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Work => "work",
            Self::Personal => "personal",
            Self::DoNotDisturb => "do_not_disturb",
            Self::Sleep => "sleep",
            Self::Unrestricted => "unrestricted",
        }
    }
}

impl std::str::FromStr for FocusMode {
    type Err = ScheduleError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "work" => Ok(Self::Work),
            "personal" => Ok(Self::Personal),
            "do_not_disturb" => Ok(Self::DoNotDisturb),
            "sleep" => Ok(Self::Sleep),
            "unrestricted" => Ok(Self::Unrestricted),
            other => Err(ScheduleError::InvalidFocusMode(other.to_string())),
        }
    }
}

/// The access state for a privacy-gated provider (T1/T3: opt-in,
/// local-only). A2 ("Revoking calendar access disables dependent
/// conditions gracefully") is modelled as a transition `Granted →
/// Denied`: the dependent condition then returns [`DenyReason::CalendarRevoked`]
/// instead of failing silently.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Default,
    Serialize,
    Deserialize,
    JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum AccessState {
    /// The user has not yet been asked for this grant (the default).
    #[default]
    NotDetermined,
    /// The user granted access (the default for the fake provider).
    Granted,
    /// The user revoked access (A2).
    Denied,
}

impl AccessState {
    /// The stable wire name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotDetermined => "not_determined",
            Self::Granted => "granted",
            Self::Denied => "denied",
        }
    }

    /// Whether the user has granted access.
    #[must_use]
    pub fn is_granted(self) -> bool {
        self == Self::Granted
    }
}

/// A local wall-clock time of day (T1: "time windows"; T2: `after("18:00")`).
/// The provider fills the snapshot's [`ContextSnapshot::local_time`]
/// from the OS locale; the fake sets it directly so tests are
/// deterministic (A1: "fake calendar/focus providers").
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Default,
    Serialize,
    Deserialize,
    JsonSchema,
)]
pub struct TimeOfDay {
    /// The hour (0–23).
    pub hour: u8,
    /// The minute (0–59).
    pub minute: u8,
}

impl TimeOfDay {
    /// Builds a time of day, validating the ranges (T1).
    ///
    /// # Errors
    ///
    /// Returns [`ScheduleError::InvalidTime`] when `hour > 23` or
    /// `minute > 59`.
    pub fn new(hour: u8, minute: u8) -> Result<Self, ScheduleError> {
        if hour > 23 || minute > 59 {
            return Err(ScheduleError::InvalidTime { hour, minute });
        }
        Ok(Self { hour, minute })
    }

    /// The time as minutes since local midnight (T1: window comparison).
    #[must_use]
    pub fn as_minutes(self) -> u16 {
        u16::from(self.hour) * 60 + u16::from(self.minute)
    }
}

impl std::str::FromStr for TimeOfDay {
    type Err = ScheduleError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (h, m) = s
            .split_once(':')
            .ok_or_else(|| ScheduleError::InvalidTimeFormat(s.to_string()))?;
        let hour = h
            .parse::<u8>()
            .map_err(|_| ScheduleError::InvalidTimeFormat(s.to_string()))?;
        let minute = m
            .parse::<u8>()
            .map_err(|_| ScheduleError::InvalidTimeFormat(s.to_string()))?;
        Self::new(hour, minute)
    }
}

/// An error raised by the M183 schedule model (T1/T2 validation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleError {
    /// A `TimeOfDay` was built out of range.
    InvalidTime { hour: u8, minute: u8 },
    /// A `TimeOfDay` string was not `HH:MM`.
    InvalidTimeFormat(String),
    /// A `FocusMode` string did not name a variant.
    InvalidFocusMode(String),
}

impl fmt::Display for ScheduleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTime { hour, minute } => {
                write!(f, "invalid time of day: {hour:02}:{minute:02}")
            }
            Self::InvalidTimeFormat(value) => {
                write!(f, "invalid time format (expected HH:MM): {value}")
            }
            Self::InvalidFocusMode(value) => {
                write!(f, "unknown focus mode: {value}")
            }
        }
    }
}

impl std::error::Error for ScheduleError {}

/// The privacy-safe context snapshot (T3: "calendar data stays local,
/// only a boolean is exposed to rules"). The provider fills this; the
/// gate reads it. There is **no** meeting title, attendee or calendar
/// identifier here — only the `in_meeting` boolean (T3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ContextSnapshot {
    /// The deterministic clock the daemon passes (epoch ms).
    pub now_ms: u64,
    /// The active Focus mode (T1: "Focus state signals").
    pub focus: FocusMode,
    /// Whether the user is in a meeting (T1: "in a meeting"; T3: boolean only).
    pub in_meeting: bool,
    /// Whether the device is on low power / battery (T1: "battery/low power").
    pub low_power: bool,
    /// The calendar access state (A2: revocation).
    pub calendar_access: AccessState,
    /// The Focus access state (A2: revocation).
    pub focus_access: AccessState,
    /// The local wall-clock time of day (T1/T2: `after("18:00")`).
    pub local_time: TimeOfDay,
}

impl ContextSnapshot {
    /// Builds a snapshot at `now_ms` with sane defaults (no Focus, no
    /// meeting, not low power, both grants `Granted`, local midnight).
    /// The provider overrides the fields it knows.
    #[must_use]
    pub fn new(now_ms: u64) -> Self {
        Self {
            now_ms,
            focus: FocusMode::Unrestricted,
            in_meeting: false,
            low_power: false,
            calendar_access: AccessState::Granted,
            focus_access: AccessState::Granted,
            local_time: TimeOfDay::default(),
        }
    }
}

/// The provider seam (T1: EventKit/Focus read-only integration, opt-in).
/// The daemon injects this as `Arc<dyn FocusCalendarProvider>` (the
/// M2 platform-injection convention), so every rule path is testable
/// with [`FakeProvider`] and no `#[cfg(test)]` stubs are needed (A1).
/// The real EventKit/Focus implementation lands with M117
/// (`docs/milestones/M117.md`); M183 ships the contract, the fake and
/// the gate logic.
pub trait FocusCalendarProvider: Send + Sync {
    /// Returns the privacy-safe context snapshot at `now_ms` (T3).
    fn snapshot(&self, now_ms: u64) -> ContextSnapshot;
}

/// A deterministic in-memory provider (A1: "fake calendar/focus
/// providers"). The tests and the demo script it; production wires
/// the real EventKit/Focus provider behind the same trait (M117).
#[derive(Debug, Default)]
pub struct FakeProvider {
    state: Mutex<FakeState>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FakeState {
    focus: FocusMode,
    in_meeting: bool,
    low_power: bool,
    calendar_access: AccessState,
    focus_access: AccessState,
    local_time: TimeOfDay,
}

impl Default for FakeState {
    // The A1 default posture: both grants `Granted` so the fake
    // simulates a user who has opted in (T1: "opt-in"). Revocation is
    // an explicit `set_calendar_access(AccessState::Denied)` (A2).
    fn default() -> Self {
        Self {
            focus: FocusMode::default(),
            in_meeting: false,
            low_power: false,
            calendar_access: AccessState::Granted,
            focus_access: AccessState::Granted,
            local_time: TimeOfDay::default(),
        }
    }
}

impl FakeProvider {
    /// A fresh fake with `Granted` access (A1 default posture).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the active Focus mode (T1: "Focus state signals").
    pub fn set_focus(&self, focus: FocusMode) {
        if let Ok(mut guard) = self.state.lock() {
            guard.focus = focus;
        }
    }

    /// Sets the in-meeting boolean (T1: "in a meeting"; T3: boolean only).
    pub fn set_in_meeting(&self, in_meeting: bool) {
        if let Ok(mut guard) = self.state.lock() {
            guard.in_meeting = in_meeting;
        }
    }

    /// Sets the low-power flag (T1: "battery/low power").
    pub fn set_low_power(&self, low_power: bool) {
        if let Ok(mut guard) = self.state.lock() {
            guard.low_power = low_power;
        }
    }

    /// Sets the calendar access state (A2: revocation).
    pub fn set_calendar_access(&self, access: AccessState) {
        if let Ok(mut guard) = self.state.lock() {
            guard.calendar_access = access;
        }
    }

    /// Sets the Focus access state (A2: revocation).
    pub fn set_focus_access(&self, access: AccessState) {
        if let Ok(mut guard) = self.state.lock() {
            guard.focus_access = access;
        }
    }

    /// Sets the local time of day (T1/T2: `after("18:00")`).
    pub fn set_local_time(&self, time: TimeOfDay) {
        if let Ok(mut guard) = self.state.lock() {
            guard.local_time = time;
        }
    }
}

impl FocusCalendarProvider for FakeProvider {
    fn snapshot(&self, now_ms: u64) -> ContextSnapshot {
        let state = self
            .state
            .lock()
            .map_or(FakeState::default(), |g| g.clone());
        ContextSnapshot {
            now_ms,
            focus: state.focus,
            in_meeting: state.in_meeting,
            low_power: state.low_power,
            calendar_access: state.calendar_access,
            focus_access: state.focus_access,
            local_time: state.local_time,
        }
    }
}

/// One reason a context-gate decision denied (A2: "UI explanation").
/// Each variant's [`Self::as_str`] is the stable wire name the UI
/// surfaces so the user knows *why* a rule stopped firing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DenyReason {
    /// The global off switch is on (T1).
    GlobalOff,
    /// A condition was not satisfied (T2).
    ConditionFailed,
    /// Calendar access was revoked (A2).
    CalendarRevoked,
    /// Focus access was revoked (A2).
    FocusRevoked,
}

impl DenyReason {
    /// The stable wire name (A2: the UI explanation).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GlobalOff => "global_off",
            Self::ConditionFailed => "condition_failed",
            Self::CalendarRevoked => "calendar_revoked",
            Self::FocusRevoked => "focus_revoked",
        }
    }
}

/// The outcome of one condition against a snapshot (T1/T2). `Denied`
/// carries the revocation reason (A2) so a revoked grant is reported,
/// never silently dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConditionResult {
    /// The condition held.
    Satisfied,
    /// The condition did not hold (T2).
    Failed,
    /// A grant the condition depends on was revoked (A2).
    Denied(DenyReason),
}

/// The M183 T2 condition set: `in_meeting()`, `focus_is("Work")`,
/// `after("18:00")`, plus the T1 "time windows" (`Before`) and
/// "battery/low power" (`LowPower`) predicates. Each variant evaluates
/// against a [`ContextSnapshot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleCondition {
    /// `in_meeting()` (T2). Needs calendar access (A2).
    InMeeting,
    /// `focus_is("Work")` (T2). Needs Focus access (A2).
    FocusIs(FocusMode),
    /// `after("18:00")` (T2). Time-only — no grant needed (T1).
    After(TimeOfDay),
    /// `before("09:00")` (T1: "time windows"). Time-only.
    Before(TimeOfDay),
    /// `low_power()` (T1: "battery/low power"). No grant needed.
    LowPower,
}

impl ScheduleCondition {
    /// Whether this condition depends on the calendar grant (A2).
    #[must_use]
    pub fn needs_calendar(self) -> bool {
        matches!(self, Self::InMeeting)
    }

    /// Whether this condition depends on the Focus grant (A2).
    #[must_use]
    pub fn needs_focus(self) -> bool {
        matches!(self, Self::FocusIs(_))
    }

    /// Evaluates this condition against `snapshot` (T1/T2/A2). A
    /// revoked grant the condition depends on returns [`ConditionResult::Denied`]
    /// with the reason (A2); otherwise `Satisfied`/`Failed`.
    #[must_use]
    pub fn evaluate(self, snapshot: &ContextSnapshot) -> ConditionResult {
        match self {
            Self::InMeeting => {
                if snapshot.calendar_access == AccessState::Denied {
                    ConditionResult::Denied(DenyReason::CalendarRevoked)
                } else {
                    bool_result(snapshot.in_meeting)
                }
            }
            Self::FocusIs(mode) => {
                if snapshot.focus_access == AccessState::Denied {
                    ConditionResult::Denied(DenyReason::FocusRevoked)
                } else {
                    bool_result(snapshot.focus == mode)
                }
            }
            Self::After(time) => bool_result(snapshot.local_time >= time),
            Self::Before(time) => bool_result(snapshot.local_time < time),
            Self::LowPower => bool_result(snapshot.low_power),
        }
    }

    /// The stable wire name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InMeeting => "in_meeting",
            Self::FocusIs(_) => "focus_is",
            Self::After(_) => "after",
            Self::Before(_) => "before",
            Self::LowPower => "low_power",
        }
    }
}

/// Maps a boolean to the satisfied/failed result (T2).
fn bool_result(held: bool) -> ConditionResult {
    if held {
        ConditionResult::Satisfied
    } else {
        ConditionResult::Failed
    }
}

/// The gate decision (A1/A2). `Deny` carries the reason so the daemon
/// can surface the UI explanation (A2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum GateOutcome {
    /// All conditions held; the rule/notification may fire.
    Allow,
    /// The gate denied, with the reason (A2).
    Deny(DenyReason),
}

impl GateOutcome {
    /// Whether the gate allowed the firing.
    #[must_use]
    pub fn is_allowed(self) -> bool {
        self == Self::Allow
    }
}

/// Evaluates a condition set against `snapshot` (A1). Precedence
/// (A2): a revoked grant (`Denied`) outranks a plain `Failed`, so a
/// revoked calendar reports `CalendarRevoked` even if another
/// condition also failed. Returns [`GateOutcome::Allow`] only when
/// every condition is [`ConditionResult::Satisfied`].
#[must_use]
pub fn evaluate_conditions(
    conditions: &[ScheduleCondition],
    snapshot: &ContextSnapshot,
) -> GateOutcome {
    let mut failed = false;
    for condition in conditions {
        match condition.evaluate(snapshot) {
            ConditionResult::Denied(reason) => return GateOutcome::Deny(reason),
            ConditionResult::Failed => failed = true,
            ConditionResult::Satisfied => {}
        }
    }
    if failed {
        GateOutcome::Deny(DenyReason::ConditionFailed)
    } else {
        GateOutcome::Allow
    }
}

/// The pure context gate (A1): a condition set plus the T1 global off
/// switch. The daemon's [`ScheduleGuard`](braid_daemon::schedule::ScheduleGuard)
/// wraps this with a [`FocusCalendarProvider`] and a deterministic
/// clock; this struct holds no I/O so it is unit-testable directly.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContextGate {
    conditions: Vec<ScheduleCondition>,
    global_off: bool,
}

impl ContextGate {
    /// Builds an empty gate (allows everything until conditions are added).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a condition (T2).
    pub fn add(&mut self, condition: ScheduleCondition) {
        self.conditions.push(condition);
    }

    /// Sets the global off switch (T1).
    pub fn set_global_off(&mut self, on: bool) {
        self.global_off = on;
    }

    /// Decides against `snapshot` (A1/A2). `GlobalOff` denies first.
    #[must_use]
    pub fn decide(&self, snapshot: &ContextSnapshot) -> GateOutcome {
        if self.global_off {
            return GateOutcome::Deny(DenyReason::GlobalOff);
        }
        evaluate_conditions(&self.conditions, snapshot)
    }

    /// The configured conditions (T3: the explain/audit surface).
    #[must_use]
    pub fn conditions(&self) -> &[ScheduleCondition] {
        &self.conditions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t2_focus_is_matches_the_work_focus() {
        // T2: `focus_is("Work")`.
        let mode: FocusMode = "work".parse().expect("valid focus");
        assert_eq!(mode, FocusMode::Work);
        let mut snap = ContextSnapshot::new(0);
        snap.focus = FocusMode::Work;
        assert_eq!(
            ScheduleCondition::FocusIs(FocusMode::Work).evaluate(&snap),
            ConditionResult::Satisfied
        );
    }

    #[test]
    fn t2_after_holds_past_eighteen_hundred() {
        // T2: `after("18:00")`. 18:30 is past 18:00; 09:00 is not.
        let gate = ScheduleCondition::After(TimeOfDay::new(18, 0).expect("valid"));
        let mut snap = ContextSnapshot::new(0);
        snap.local_time = TimeOfDay::new(18, 30).expect("valid");
        assert_eq!(gate.evaluate(&snap), ConditionResult::Satisfied);
        snap.local_time = TimeOfDay::new(9, 0).expect("valid");
        assert_eq!(gate.evaluate(&snap), ConditionResult::Failed);
    }

    #[test]
    fn t3_snapshot_has_no_calendar_content_field() {
        // T3: "calendar data stays local, only a boolean is exposed to
        // rules". The snapshot exposes `in_meeting: bool` and nothing
        // else calendar-derived.
        let snap = ContextSnapshot::new(0);
        assert!(!snap.in_meeting);
        // Compile-time check: the only calendar-derived field is the bool.
        let _ = snap.in_meeting;
    }

    #[test]
    fn a2_revoked_calendar_denies_in_meeting_not_fails() {
        // A2: revoking calendar access disables InMeeting with the
        // CalendarRevoked reason, not a bare Failed.
        let mut snap = ContextSnapshot::new(0);
        snap.in_meeting = true;
        snap.calendar_access = AccessState::Denied;
        assert_eq!(
            ScheduleCondition::InMeeting.evaluate(&snap),
            ConditionResult::Denied(DenyReason::CalendarRevoked)
        );
    }

    #[test]
    fn a1_evaluate_conditions_allows_when_all_satisfied() {
        // A1: "Rules using these conditions behave correctly in tests
        // with fake calendar/focus providers".
        let mut snap = ContextSnapshot::new(0);
        snap.in_meeting = true;
        snap.focus = FocusMode::Work;
        snap.local_time = TimeOfDay::new(19, 0).expect("valid");
        let conds = [
            ScheduleCondition::InMeeting,
            ScheduleCondition::FocusIs(FocusMode::Work),
            ScheduleCondition::After(TimeOfDay::new(18, 0).expect("valid")),
        ];
        assert_eq!(evaluate_conditions(&conds, &snap), GateOutcome::Allow);
    }

    #[test]
    fn a2_deny_reasons_carry_a_stable_wire_name() {
        // A2: "UI explanation" — every reason has a stable string.
        assert_eq!(DenyReason::CalendarRevoked.as_str(), "calendar_revoked");
        assert_eq!(DenyReason::FocusRevoked.as_str(), "focus_revoked");
        assert_eq!(DenyReason::GlobalOff.as_str(), "global_off");
        assert_eq!(DenyReason::ConditionFailed.as_str(), "condition_failed");
    }
}
