//! The M182 CI-failure-to-agent-loop model
//! (`docs/milestones/M182.md`): the failure context pack, the loop-guard
//! configuration, the proposal shape and the fix-success metrics the
//! daemon's [`CiLoop`](braid_daemon::ci_loop::CiLoop) emits when a CI run
//! fails on an agent's branch.
//!
//! > **T1.** Detect failing run → fetch relevant log excerpts on demand
//! > → build a context pack (failing tests, diff, error) → propose "Send
//! > to <agent session>" with preview.
//! > **T2.** Loop guard: max N attempts per branch, cooldown, and a
//! > "stop" switch.
//! > **T3.** Metrics on fix success for insights (M187).
//!
//! > **A1.** End-to-end test: failing CI event → pack → inserted into
//! > the mock agent composer after confirmation.
//! > **A2.** Loop guard prevents more than the configured attempts.
//!
//! This module is pure domain: the [`CiFailureContext`] context pack
//! (T1: "failing tests, diff, error"), the [`CiLoopConfig`] loop-guard
//! knobs (T2: "max N attempts per branch, cooldown"), the
//! [`CiLoopProposal`] the daemon surfaces as a "Send to <agent session>"
//! confirmation (T1), and the [`CiLoopMetrics`] fix-success ledger (T3).
//! It must never depend on the Tokio runtime, Apple frameworks or the
//! forge worker (the crate boundary from `docs/milestones/M1.md`); the
//! daemon converts the forge's `FailingCheck` rows into [`FailedCheck`]
//! at the seam.
//!
//! ## Loop guard (A2)
//!
//! The guard is a *deny-list* over `(branch)` state: once a branch has
//! consumed `max_attempts` proposals, further failures are denied with
//! [`DenyReason::AttemptsExhausted`]; a failure inside `cooldown_ms` of
//! the last attempt is denied with [`DenyReason::Cooldown`]; an explicit
//! [`CiLoop::stop`](braid_daemon::ci_loop::CiLoop::stop) mark denies with
//! [`DenyReason::Stopped`] (T2: "a 'stop' switch"). The guard never
//! silently kills a proposal the daemon already built — it answers
//! before the pack is assembled, so the user always sees *why* a loop
//! was suppressed (INV-15: honest about state).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One failed check carried in the context pack (T1: "failing tests").
/// The model-side twin of the forge worker's `FailingCheck` — name +
/// deep link only, no log body (INV-08: no scraped content).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FailedCheck {
    /// The check's display name (`lint`, `tests`, …).
    pub name: String,
    /// The check run's URL (deep link for the cockpit and the pack).
    pub html_url: String,
}

impl FailedCheck {
    /// Builds a failed-check reference.
    #[must_use]
    pub fn new(name: &str, html_url: &str) -> Self {
        Self {
            name: name.to_string(),
            html_url: html_url.to_string(),
        }
    }
}

/// The CI-failure context pack (T1: "build a context pack (failing
/// tests, diff, error)"). The daemon assembles this from the M81
/// branch-CI answer (`failing_checks` + `head_sha`) and the M83 diff
/// service (`diff_excerpt`), plus the on-demand log fetch the M81
/// workflow-run monitor drives (`error_excerpt`). The pack is the
/// payload the mock agent composer receives on confirmation (A1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CiFailureContext {
    /// The branch the failure is on.
    pub branch: String,
    /// The head commit the forge reported (`head_sha`).
    pub head_sha: String,
    /// The failed checks with names and URLs (T1: "failing tests").
    pub failing_checks: Vec<FailedCheck>,
    /// A bounded diff excerpt (T1: "diff"). The daemon truncates to the
    /// pack budget; the raw diff never leaves the forge worker.
    pub diff_excerpt: String,
    /// A bounded error/log excerpt (T1: "error"). Fetched on demand
    /// (T1: "fetch relevant log excerpts on demand") — never the full
    /// log body.
    pub error_excerpt: String,
}

impl CiFailureContext {
    /// Builds a context pack.
    #[must_use]
    pub fn new(
        branch: &str,
        head_sha: &str,
        failing_checks: Vec<FailedCheck>,
        diff_excerpt: &str,
        error_excerpt: &str,
    ) -> Self {
        Self {
            branch: branch.to_string(),
            head_sha: head_sha.to_string(),
            failing_checks,
            diff_excerpt: diff_excerpt.to_string(),
            error_excerpt: error_excerpt.to_string(),
        }
    }

    /// The number of failed checks in the pack (T1: "failing tests").
    #[must_use]
    pub fn failing_check_count(&self) -> usize {
        self.failing_checks.len()
    }
}

/// The loop-guard configuration (T2: "max N attempts per branch,
/// cooldown, and a 'stop' switch"). The guard denies a proposal once a
/// branch has consumed `max_attempts` attempts, or a failure lands
/// inside `cooldown_ms` of the last attempt. The stop switch is
/// per-branch state on the daemon, not a config field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CiLoopConfig {
    /// The maximum attempts per branch (T2: "max N attempts per
    /// branch"). The (N+1)th failure is denied with
    /// [`DenyReason::AttemptsExhausted`].
    pub max_attempts: u32,
    /// The minimum gap between attempts for the same branch, in
    /// milliseconds (T2: "cooldown"). A failure inside the window is
    /// denied with [`DenyReason::Cooldown`].
    pub cooldown_ms: u64,
}

impl CiLoopConfig {
    /// Builds a config.
    #[must_use]
    pub fn new(max_attempts: u32, cooldown_ms: u64) -> Self {
        Self {
            max_attempts,
            cooldown_ms,
        }
    }
}

impl Default for CiLoopConfig {
    /// The A2-tuned default: 3 attempts per branch, 5 min cooldown —
    /// enough retries to ride a flaky run without paste-spamming the
    /// agent on a genuinely broken branch.
    fn default() -> Self {
        Self {
            max_attempts: 3,
            cooldown_ms: 5 * 60 * 1000,
        }
    }
}

/// Why the loop guard denied a proposal (A2: the daemon surfaces the
/// reason so the user sees *why* a loop was suppressed — INV-15).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DenyReason {
    /// The branch already consumed `max_attempts` (T2: "max N attempts
    /// per branch").
    AttemptsExhausted,
    /// The failure landed inside the cooldown window; `remaining_ms` is
    /// how long until the next attempt is eligible (T2: "cooldown").
    Cooldown {
        /// Milliseconds until the branch is eligible again.
        remaining_ms: u64,
    },
    /// The user hit the stop switch for the branch (T2: "a 'stop'
    /// switch").
    Stopped,
    /// No agent session is mapped to the branch (T1: "send it to the
    /// right agent"). The daemon registers the branch→session mapping
    /// when a session owns a branch.
    NoSession,
}

/// The loop guard's decision for one failure (A2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AttemptDecision {
    /// The failure is eligible for a proposal (the guard allows it).
    Allow,
    /// The guard denies the proposal, with the reason (A2).
    Denied(DenyReason),
}

impl AttemptDecision {
    /// `true` when the guard allows the attempt.
    #[must_use]
    pub fn is_allowed(self) -> bool {
        matches!(self, Self::Allow)
    }
}

/// The "Send to <agent session>" proposal (T1: "propose 'Send to <agent
/// session>' with preview"). The daemon builds this after the guard
/// allows a failure; the user confirms it, at which point the pack is
/// inserted into the agent composer (A1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CiLoopProposal {
    /// The branch the failure is on.
    pub branch: String,
    /// The agent session the pack is proposed for (T1: "Send to <agent
    /// session>").
    pub session_id: String,
    /// The context pack (T1).
    pub context: CiFailureContext,
    /// A short human-readable preview of the pack (T1: "with preview"),
    /// shown in the confirmation surface before delivery.
    pub preview: String,
    /// The 1-based attempt index for this branch (T2: "max N attempts").
    pub attempt: u32,
}

/// The outcome of confirming a proposal (A1: "inserted into the mock
/// agent composer after confirmation"). `delivered` is `true` when the
/// composer sink accepted the pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CiLoopOutcome {
    /// The branch the failure is on.
    pub branch: String,
    /// The agent session the pack was delivered to.
    pub session_id: String,
    /// Whether the composer accepted the pack (A1).
    pub delivered: bool,
    /// The attempt index that was confirmed (T2).
    pub attempt: u32,
}

/// The fix-success metrics ledger (T3: "Metrics on fix success for
/// insights (M187)"). The daemon records one `fix_success` when a
/// branch that previously failed returns to green; the counters feed
/// the M187 insights surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct CiLoopMetrics {
    /// The total proposals the loop built (T1).
    pub proposed: u32,
    /// The total packs delivered to an agent composer (A1).
    pub delivered: u32,
    /// The total proposals the guard denied (A2).
    pub suppressed: u32,
    /// The total fix successes recorded (T3).
    pub fix_successes: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t1_context_pack_carries_failing_tests_diff_and_error() {
        // T1: "build a context pack (failing tests, diff, error)".
        let pack = CiFailureContext::new(
            "feat/x",
            "abc123",
            vec![FailedCheck::new("tests", "https://ci/run/1")],
            "diff --git a/src/lib.rs",
            "error: test failed",
        );
        assert_eq!(pack.failing_check_count(), 1);
        assert_eq!(pack.branch, "feat/x");
        assert_ne!(pack.diff_excerpt, "");
        assert_ne!(pack.error_excerpt, "");
    }

    #[test]
    fn t2_default_config_caps_attempts_and_sets_cooldown() {
        // T2: "max N attempts per branch, cooldown".
        let cfg = CiLoopConfig::default();
        assert!(cfg.max_attempts > 0, "max attempts is positive");
        assert!(cfg.cooldown_ms > 0, "cooldown is positive");
    }

    #[test]
    fn a2_decision_reports_the_deny_reason() {
        // A2: "Loop guard prevents more than the configured attempts".
        // The decision carries the reason the daemon surfaces.
        let denied = AttemptDecision::Denied(DenyReason::AttemptsExhausted);
        assert!(!denied.is_allowed());
        let allowed = AttemptDecision::Allow;
        assert!(allowed.is_allowed());
    }

    #[test]
    fn t3_metrics_default_to_zero() {
        // T3: "Metrics on fix success for insights (M187)". The ledger
        // starts empty.
        let m = CiLoopMetrics::default();
        assert_eq!(
            (m.proposed, m.delivered, m.suppressed, m.fix_successes),
            (0, 0, 0, 0)
        );
    }
}
