//! Verified browser activation (M61 T2, `docs/milestones/M61.md`): the
//! portable focus-reliability seam that turns the fire-and-forget
//! `activate_browser_app` into an activation that is *observed* to work —
//! poll the frontmost app with timeouts and a retry strategy, and report
//! failures with coded errors instead of a silent no-op.
//!
//! Plan contracts pinned here, quoted for plan-fidelity:
//!
//! - **M61 T2** — "Verify success by polling the frontmost app/window with
//!   timeouts and retry strategy; report failures with coded errors."
//! - **M61 A2** — "Failed focus produces a visible, actionable message,
//!   never a silent no-op."
//!
//! The engine is a pure, clock-driven state machine ([`FocusVerifier`]) so
//! tests drive observations with explicit timestamps (INV-01: no sleeps in
//! tests); [`run_verified_activation`] is the thin orchestrator over the
//! [`WindowSystem`]/[`AppActivator`]/[`Clock`] handles that takes the
//! inter-observation wait as a closure — the daemon effects executor runs
//! it off the actor loop (INV-01) with a real bounded sleep, tests inject
//! a no-op.
//!
//! Honesty rules (INV-15): a frontmost probe that answers empty is "the
//! probe cannot answer", not "the wrong app is front" — the outcome says
//! [`VerificationNote::Unobservable`] and the caller must not claim a
//! failure it did not observe.

use crate::platform_registry::browser_bundle_id;
use crate::traits::{AppActivator, Clock, WindowSystem};
use serde::Serialize;

/// The coded error carried by every failed verified activation (M61 T2).
/// Continues the M29 §9 taxonomy after `E5000` (editor launch) and `E5001`
/// (terminal launch).
pub const FOCUS_ERROR_CODE: &str = "E5002";

/// The retry/timeout strategy of one verified activation (M61 T2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FocusPolicy {
    /// Total verification budget in milliseconds, measured from the first
    /// observation. Expiry ends the activation as timed out.
    pub verify_budget_ms: u64,
    /// Wait between consecutive frontmost observations.
    pub poll_interval_ms: u64,
    /// Hard cap on frontmost observations, whichever limit lands first.
    pub max_attempts: u32,
}

impl Default for FocusPolicy {
    /// tuned for the real activation settle time (~50–200 ms on macOS):
    /// four observations 80 ms apart inside a 400 ms budget.
    fn default() -> Self {
        Self {
            verify_budget_ms: 400,
            poll_interval_ms: 80,
            max_attempts: 4,
        }
    }
}

/// Why a verified activation ended the way it did (INV-15: the caller
/// renders the note, never a guess).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VerificationNote {
    /// The target browser was observed frontmost within budget.
    Verified,
    /// The registry carries no bundle id for the browser, so activation is
    /// a no-op by construction — reported, never silent (M61 A2).
    UnknownTarget,
    /// The budget/attempts ran out while another app stayed frontmost.
    TimedOut,
    /// The frontmost probe answers empty — observability is missing (AX /
    /// Screen Recording denied), so verification could not run. Unknown is
    /// not failure: no coded error is derived from this note.
    Unobservable,
}

/// The outcome of one verified activation (M61 T2). Serialized into the
/// daemon's `focus_report` push so clients see honest focus state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ActivationOutcome {
    /// Whether the browser was observed frontmost.
    pub verified: bool,
    /// Coded error for failed activations (`E5002`), empty when verified.
    pub code: String,
    /// Frontmost owner observed at the last attempt (lowercased), when the
    /// probe answered.
    pub observed_frontmost: Option<String>,
    /// The honest-state note for the outcome.
    pub note: VerificationNote,
    /// How many frontmost observations were made.
    pub attempts: u32,
    /// Milliseconds consumed between the first observation and the last.
    pub elapsed_ms: u64,
}

/// One step of the verification state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusPoll {
    /// Target observed frontmost — done.
    Verified,
    /// Not yet verified; wait `delay_ms` and observe again.
    RetryIn { delay_ms: u64 },
    /// Budget/attempts exhausted while the probe kept answering.
    Exhausted,
}

/// The clock-driven retry engine of M61 T2. Created from a
/// [`FocusPolicy`], fed one observation at a time so tests script the
/// platform instead of sleeping.
#[derive(Debug)]
pub struct FocusVerifier {
    browser_low: String,
    budget_deadline_ms: u64,
    interval_ms: u64,
    max_attempts: u32,
    attempts: u32,
    last_frontmost: Option<String>,
    first_seen_ms: Option<u64>,
}

impl FocusVerifier {
    /// Starts a verification for `browser` at wall time `now_ms`.
    #[must_use]
    pub fn new(policy: &FocusPolicy, browser: &str, now_ms: u64) -> Self {
        Self {
            browser_low: browser.to_lowercase(),
            budget_deadline_ms: now_ms.saturating_add(policy.verify_budget_ms),
            interval_ms: policy.poll_interval_ms,
            max_attempts: policy.max_attempts.max(1),
            attempts: 0,
            last_frontmost: None,
            first_seen_ms: None,
        }
    }

    /// Records one frontmost observation at `now_ms` and decides the next
    /// step. Matching is the codebase's owner-substring convention (the
    /// same containment the occlusion math and the registry use).
    pub fn observe(&mut self, now_ms: u64, frontmost_owner: &str) -> FocusPoll {
        let owner_low = frontmost_owner.to_lowercase();
        if self.first_seen_ms.is_none() {
            self.first_seen_ms = Some(now_ms);
        }
        self.attempts = self.attempts.saturating_add(1);
        self.last_frontmost = Some(owner_low.clone());
        if !frontmost_owner.is_empty() && owner_low.contains(&self.browser_low) {
            return FocusPoll::Verified;
        }
        if frontmost_owner.is_empty() {
            // INV-15: an empty probe answer is "cannot observe", not "the
            // wrong app is front" — stop immediately, no retry can help.
            return FocusPoll::Exhausted;
        }
        if self.attempts >= self.max_attempts || now_ms >= self.budget_deadline_ms {
            return FocusPoll::Exhausted;
        }
        FocusPoll::RetryIn {
            delay_ms: self.interval_ms,
        }
    }

    /// The honest outcome for the observation series so far.
    #[must_use]
    pub fn outcome(&self, now_ms: u64) -> ActivationOutcome {
        let verified = matches!(self.verdict(), FocusPoll::Verified);
        let note = if verified {
            VerificationNote::Verified
        } else {
            match self.last_frontmost.as_deref() {
                None | Some("") => VerificationNote::Unobservable,
                Some(_) if self.browser_target_unknown() => VerificationNote::UnknownTarget,
                Some(_) => VerificationNote::TimedOut,
            }
        };
        let elapsed_ms = self
            .first_seen_ms
            .map_or(0, |first| now_ms.saturating_sub(first));
        ActivationOutcome {
            verified,
            code: if verified {
                String::new()
            } else if note == VerificationNote::Unobservable {
                // Unknown is not failure: no coded error (INV-15).
                String::new()
            } else {
                FOCUS_ERROR_CODE.to_string()
            },
            observed_frontmost: self
                .last_frontmost
                .clone()
                .filter(|owner| !owner.is_empty()),
            note,
            attempts: self.attempts,
            elapsed_ms,
        }
    }

    fn verdict(&self) -> FocusPoll {
        match self.last_frontmost.as_deref() {
            Some(owner) if !owner.is_empty() && owner.contains(&self.browser_low) => {
                FocusPoll::Verified
            }
            _ => FocusPoll::Exhausted,
        }
    }

    fn browser_target_unknown(&self) -> bool {
        browser_bundle_id(&self.browser_low).is_none()
    }
}

/// Runs one verified activation end to end: activate, observe the
/// frontmost app, retry inside the policy budget, report the honest
/// [`ActivationOutcome`]. The `wait_ms` closure receives the
/// inter-observation delay — the daemon effects executor passes a real
/// bounded sleep (the executor is off the actor loop, INV-01); tests pass
/// a closure that only advances the fake clock, keeping the whole run
/// deterministic.
pub fn run_verified_activation(
    windows: &dyn WindowSystem,
    activator: &dyn AppActivator,
    clock: &dyn Clock,
    browser: &str,
    policy: &FocusPolicy,
    wait_ms: &mut dyn FnMut(u64),
) -> ActivationOutcome {
    let now = clock.now_millis();
    let mut verifier = FocusVerifier::new(policy, browser, now);
    // Activation first (M61 T3 ordering): the settle wait happens between
    // observations, never before the first one.
    activator.activate_browser_app(browser);
    loop {
        let now = clock.now_millis();
        let (owner, _title) = windows.frontmost_app_and_window();
        match verifier.observe(now, &owner) {
            FocusPoll::Verified | FocusPoll::Exhausted => break,
            FocusPoll::RetryIn { delay_ms } => wait_ms(delay_ms),
        }
    }
    verifier.outcome(clock.now_millis())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakePlatform;

    /// M61 T2: the first observation of the target frontmost verifies the
    /// activation with a single attempt and no coded error.
    #[test]
    fn first_observation_of_target_verifies() {
        let mut verifier = FocusVerifier::new(&FocusPolicy::default(), "brave", 1_000);
        assert_eq!(
            verifier.observe(1_000, "Brave Browser"),
            FocusPoll::Verified
        );
        let outcome = verifier.outcome(1_000);
        assert!(outcome.verified);
        assert_eq!(outcome.note, VerificationNote::Verified);
        assert_eq!(outcome.code, "");
        assert_eq!(outcome.attempts, 1);
        assert_eq!(outcome.observed_frontmost.as_deref(), Some("brave browser"));
    }

    /// M61 T2: the retry strategy keeps polling inside the budget and
    /// verifies once the target comes forward.
    #[test]
    fn retries_until_target_comes_forward() {
        let policy = FocusPolicy {
            verify_budget_ms: 400,
            poll_interval_ms: 80,
            max_attempts: 4,
        };
        let mut verifier = FocusVerifier::new(&policy, "arc", 0);
        assert_eq!(
            verifier.observe(0, "Finder"),
            FocusPoll::RetryIn { delay_ms: 80 }
        );
        assert_eq!(
            verifier.observe(80, "Safari"),
            FocusPoll::RetryIn { delay_ms: 80 }
        );
        assert_eq!(verifier.observe(160, "Arc"), FocusPoll::Verified);
        let outcome = verifier.outcome(160);
        assert!(outcome.verified);
        assert_eq!(outcome.attempts, 3);
        assert_eq!(outcome.elapsed_ms, 160);
    }

    /// M61 T2 + A2: exhausting budget/attempts with another app frontmost
    /// ends exhausted and reports the coded `E5002` failure — never a
    /// silent no-op.
    #[test]
    fn exhausted_budget_reports_coded_failure() {
        let policy = FocusPolicy {
            verify_budget_ms: 200,
            poll_interval_ms: 100,
            max_attempts: 3,
        };
        let mut verifier = FocusVerifier::new(&policy, "brave", 0);
        let mut steps = Vec::new();
        loop {
            match verifier.observe(0, "Finder") {
                FocusPoll::RetryIn { delay_ms } => steps.push(delay_ms),
                other => {
                    assert_eq!(other, FocusPoll::Exhausted);
                    break;
                }
            }
        }
        assert_eq!(steps.len(), 2, "three attempts, two retries");
        let outcome = verifier.outcome(200);
        assert!(!outcome.verified);
        assert_eq!(outcome.note, VerificationNote::TimedOut);
        assert_eq!(outcome.code, FOCUS_ERROR_CODE);
        assert_eq!(outcome.observed_frontmost.as_deref(), Some("finder"));
    }

    /// INV-15: an empty frontmost answer means the probe cannot observe —
    /// the outcome says so and carries no coded error (unknown ≠ failure).
    #[test]
    fn unobservable_probe_is_unknown_not_failure() {
        let mut verifier = FocusVerifier::new(&FocusPolicy::default(), "brave", 0);
        assert_eq!(verifier.observe(0, ""), FocusPoll::Exhausted);
        let outcome = verifier.outcome(0);
        assert!(!outcome.verified);
        assert_eq!(outcome.note, VerificationNote::Unobservable);
        assert_eq!(outcome.code, "");
        assert_eq!(outcome.observed_frontmost, None);
    }

    /// M61 A2 for the registry-miss path: a browser with no bundle id is a
    /// reported `UnknownTarget`, not a silent no-op.
    #[test]
    fn unknown_browser_target_is_reported() {
        let mut verifier = FocusVerifier::new(&FocusPolicy::default(), "not-a-browser", 0);
        verifier.observe(0, "Finder");
        let outcome = verifier.outcome(0);
        assert!(!outcome.verified);
        assert_eq!(outcome.note, VerificationNote::UnknownTarget);
        assert_eq!(outcome.code, FOCUS_ERROR_CODE);
    }

    /// The full orchestrator against the fake platform: scripted frontmost
    /// verifies immediately, one attempt, no injected waits consumed.
    #[test]
    fn orchestrator_verifies_against_fake_platform() {
        let platform = FakePlatform::new();
        platform.windows.set_frontmost("Brave Browser", "chat");
        let mut waited = Vec::new();
        let outcome = run_verified_activation(
            platform.windows.as_ref(),
            platform.activator.as_ref(),
            platform.clock.as_ref(),
            "brave",
            &FocusPolicy::default(),
            &mut |ms| waited.push(ms),
        );
        assert!(outcome.verified, "outcome: {outcome:?}");
        assert_eq!(outcome.attempts, 1);
        assert!(waited.is_empty(), "no retry waits on first-observe");
    }

    /// The orchestrator retries: the fake script flips the frontmost owner
    /// only after the first observation, the run consumes exactly one
    /// injected wait and ends verified.
    #[test]
    fn orchestrator_retries_until_scripted_success() {
        let platform = FakePlatform::new();
        platform.windows.set_frontmost("Finder", "Downloads");
        let mut waited = Vec::new();
        let flip = platform.windows.clone();
        let outcome = {
            let clock = platform.clock.clone();
            run_verified_activation(
                platform.windows.as_ref(),
                platform.activator.as_ref(),
                clock.as_ref(),
                "arc",
                &FocusPolicy::default(),
                &mut |ms| {
                    waited.push(ms);
                    // The activation lands between the first and second
                    // observation: flip the scripted frontmost once.
                    flip.set_frontmost("Arc", "chat");
                },
            )
        };
        assert!(outcome.verified, "outcome: {outcome:?}");
        assert_eq!(outcome.attempts, 2);
        assert_eq!(waited, vec![80]);
    }

    /// M61 A2: the fake records the activation so the orchestrator can be
    /// asserted to have actually asked the app to come forward.
    #[test]
    fn orchestrator_activates_before_observing() {
        let platform = FakePlatform::new();
        platform.windows.set_frontmost("Brave Browser", "chat");
        // The test's oracle is the fake's recorded activation below; the
        // return value carries no extra facts (M29 T2 rationale).
        let _ = run_verified_activation(
            platform.windows.as_ref(),
            platform.activator.as_ref(),
            platform.clock.as_ref(),
            "brave",
            &FocusPolicy::default(),
            &mut |_ms| {},
        );
        assert_eq!(platform.activator.activated_browsers(), vec!["brave"]);
    }

    /// The clock drives elapsed accounting: advancing the fake clock
    /// between observations is reflected in the outcome.
    #[test]
    fn elapsed_follows_injected_clock() {
        let platform = FakePlatform::new();
        platform.windows.set_frontmost("Finder", "x");
        let clock = platform.clock.clone();
        let outcome = run_verified_activation(
            platform.windows.as_ref(),
            platform.activator.as_ref(),
            clock.as_ref(),
            "brave",
            &FocusPolicy {
                verify_budget_ms: 1_000,
                poll_interval_ms: 100,
                max_attempts: 3,
            },
            &mut |ms| clock.advance(ms),
        );
        assert!(!outcome.verified);
        assert_eq!(outcome.note, VerificationNote::TimedOut);
        assert_eq!(outcome.attempts, 3);
        assert_eq!(outcome.elapsed_ms, 200);
    }
}
