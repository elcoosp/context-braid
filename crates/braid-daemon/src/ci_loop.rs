//! The M182 CI-failure-to-agent-loop daemon
//! (`docs/milestones/M182.md`): when CI fails on an agent's branch,
//! assemble the failure context pack and propose sending it to the right
//! agent session with one confirmation, behind a loop guard.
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
//! The loop is the daemon-side twin of [`braid_model::ci_loop`]: it
//! holds the branch→session registry, the per-branch attempt counter,
//! the cooldown ledger and the stop switch (T2), folds a
//! [`CiFailureContext`](braid_model::ci_loop::CiFailureContext) through
//! the [`Self::ingest_failure`] guard into a
//! [`CiLoopProposal`](braid_model::ci_loop::CiLoopProposal) (T1), and —
//! on user confirmation — delivers the pack to an
//! [`ComposerSink`] (A1: "inserted into the mock agent composer after
//! confirmation"). The sink is a trait object so the production daemon
//! wires the real agent-tab delivery (M146) while tests wire a
//! [`MockAgentComposer`] that records the insertion. Fix successes
//! (T3) reset the branch's attempt counter so a re-flake gets a fresh
//! allowance.
//!
//! ## Loop guard (A2)
//!
//! The guard answers *before* the pack is assembled, so the user
//! always sees why a loop was suppressed (INV-15). The order is
//! `Stopped` → `NoSession` → `AttemptsExhausted` → `Cooldown`: a stop
//! switch wins over everything, a missing session short-circuits
//! before any attempt accounting, and the attempt cap wins over the
//! cooldown (a branch that has burned all attempts stays denied even
//! after the cooldown elapses). An allowed attempt bumps the counter
//! and stamps `last_attempt_ms`; a denied attempt touches neither, so
//! a cooldown denial does not silently extend itself.

use braid_model::ci_loop::{
    AttemptDecision, CiFailureContext, CiLoopConfig, CiLoopMetrics, CiLoopOutcome, CiLoopProposal,
    DenyReason,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

/// The M182 CI-failure-to-agent loop (T1/T2/T3). Holds the
/// branch→session registry, the per-branch attempt state, the stop
/// switch and the fix-success metrics ledger. The daemon's forge worker
/// (M81) calls [`Self::ingest_failure`] when a `CiFailed` event lands;
/// the cockpit calls [`Self::confirm`] when the user accepts the
/// proposal.
pub struct CiLoop {
    config: Mutex<CiLoopConfig>,
    /// Branch → owning agent session (T1: "send it to the right agent").
    branch_session: Mutex<BTreeMap<String, String>>,
    /// Branch → attempt count consumed so far (T2: "max N attempts").
    attempts: Mutex<BTreeMap<String, u32>>,
    /// Branch → epoch-ms of the last allowed attempt (T2: "cooldown").
    last_attempt: Mutex<BTreeMap<String, u64>>,
    /// Branches the user hit the stop switch on (T2: "a 'stop' switch").
    stopped: Mutex<BTreeSet<String>>,
    /// The fix-success metrics ledger (T3).
    metrics: Mutex<CiLoopMetrics>,
}

impl CiLoop {
    /// Builds a loop with `config` and empty state.
    #[must_use]
    pub fn new(config: CiLoopConfig) -> Self {
        Self {
            config: Mutex::new(config),
            branch_session: Mutex::new(BTreeMap::new()),
            attempts: Mutex::new(BTreeMap::new()),
            last_attempt: Mutex::new(BTreeMap::new()),
            stopped: Mutex::new(BTreeSet::new()),
            metrics: Mutex::new(CiLoopMetrics::default()),
        }
    }

    /// Registers the agent session that owns `branch` (T1: "send it to
    /// the right agent"). The daemon calls this when a session owns a
    /// branch (the M66 repository-discovery + M72 session-identity
    /// seam).
    pub fn register_branch_session(&self, branch: &str, session_id: &str) {
        if let Ok(mut guard) = self.branch_session.lock() {
            guard.insert(branch.to_string(), session_id.to_string());
        }
    }

    /// Returns the agent session mapped to `branch`, if any (T1).
    #[must_use]
    pub fn session_for(&self, branch: &str) -> Option<String> {
        self.branch_session
            .lock()
            .ok()
            .and_then(|g| g.get(branch).cloned())
    }

    /// Returns the loop guard's decision for `branch` at `now_ms` (A2).
    /// Pure and side-effect-free: the caller may inspect the decision
    /// before committing to the pack build. `now_ms` is the
    /// deterministic clock (the daemon passes the event's `at_ms`); the
    /// loop never reads a wall clock so it is testable on recorded
    /// traces.
    #[must_use]
    pub fn guard_decision(&self, branch: &str, now_ms: u64) -> AttemptDecision {
        // T2: "a 'stop' switch" — wins over everything.
        if self.is_stopped(branch) {
            return AttemptDecision::Denied(DenyReason::Stopped);
        }
        // T1: "send it to the right agent" — a missing session
        // short-circuits before any attempt accounting.
        if self.session_for(branch).is_none() {
            return AttemptDecision::Denied(DenyReason::NoSession);
        }
        let config = self
            .config
            .lock()
            .ok()
            .map_or(CiLoopConfig::default(), |g| *g);
        let attempts = self
            .attempts
            .lock()
            .ok()
            .and_then(|g| g.get(branch).copied())
            .unwrap_or(0);
        // T2: "max N attempts per branch" — wins over the cooldown.
        if attempts >= config.max_attempts {
            return AttemptDecision::Denied(DenyReason::AttemptsExhausted);
        }
        // T2: "cooldown".
        if let Some(last) = self
            .last_attempt
            .lock()
            .ok()
            .and_then(|g| g.get(branch).copied())
        {
            let elapsed = now_ms.saturating_sub(last);
            let remaining = config.cooldown_ms.saturating_sub(elapsed);
            if remaining > 0 {
                return AttemptDecision::Denied(DenyReason::Cooldown {
                    remaining_ms: remaining,
                });
            }
        }
        AttemptDecision::Allow
    }

    /// Hits the stop switch for `branch` (T2: "a 'stop' switch").
    /// Further failures are denied with [`DenyReason::Stopped`] until
    /// [`Self::resume`] clears the switch.
    pub fn stop(&self, branch: &str) {
        if let Ok(mut guard) = self.stopped.lock() {
            guard.insert(branch.to_string());
        }
    }

    /// Clears the stop switch for `branch` (T2). Does not reset the
    /// attempt counter — a resumed branch keeps its allowance.
    pub fn resume(&self, branch: &str) {
        if let Ok(mut guard) = self.stopped.lock() {
            guard.remove(branch);
        }
    }

    /// Returns whether `branch` is under the stop switch (T2).
    #[must_use]
    pub fn is_stopped(&self, branch: &str) -> bool {
        self.stopped.lock().is_ok_and(|g| g.contains(branch))
    }

    /// Returns the attempt count consumed for `branch` (T2 / the
    /// explain surface).
    #[must_use]
    pub fn attempts(&self, branch: &str) -> u32 {
        self.attempts
            .lock()
            .ok()
            .and_then(|g| g.get(branch).copied())
            .unwrap_or(0)
    }

    /// Returns the cooldown remaining for `branch` at `now_ms`, in ms
    /// (T2). `0` when the branch is eligible.
    #[must_use]
    pub fn cooldown_remaining(&self, branch: &str, now_ms: u64) -> u64 {
        let config = self
            .config
            .lock()
            .ok()
            .map_or(CiLoopConfig::default(), |g| *g);
        let Some(last) = self
            .last_attempt
            .lock()
            .ok()
            .and_then(|g| g.get(branch).copied())
        else {
            return 0;
        };
        let elapsed = now_ms.saturating_sub(last);
        config.cooldown_ms.saturating_sub(elapsed)
    }

    /// Ingests a CI-failure context pack for `branch` and returns a
    /// proposal when the guard allows it (T1/A1). `now_ms` is the
    /// deterministic clock. Returns `None` when the guard denies (A2:
    /// "Loop guard prevents more than the configured attempts") or no
    /// session is mapped — the daemon surfaces the deny reason via
    /// [`Self::guard_decision`] so the user sees why the loop was
    /// suppressed.
    ///
    /// The context pack is the M81 branch-CI answer (failing checks +
    /// `head_sha`) plus the M83 diff excerpt and the on-demand log
    /// excerpt the forge worker fetched (T1: "fetch relevant log
    /// excerpts on demand"). The branch on the pack must match
    /// `branch`; a mismatch returns `None` (the forge worker wired the
    /// wrong pack).
    #[must_use]
    pub fn ingest_failure(
        &self,
        branch: &str,
        context: &CiFailureContext,
        now_ms: u64,
    ) -> Option<CiLoopProposal> {
        if context.branch != branch {
            return None;
        }
        let decision = self.guard_decision(branch, now_ms);
        if !decision.is_allowed() {
            if let Ok(mut metrics) = self.metrics.lock() {
                metrics.suppressed = metrics.suppressed.saturating_add(1);
            }
            return None;
        }
        // Consume the attempt: bump the counter and stamp the clock.
        let attempt = self.bump_attempt(branch, now_ms);
        let session_id = self.session_for(branch).unwrap_or_default();
        let preview = build_preview(context, attempt);
        if let Ok(mut metrics) = self.metrics.lock() {
            metrics.proposed = metrics.proposed.saturating_add(1);
        }
        Some(CiLoopProposal {
            branch: branch.to_string(),
            session_id,
            context: context.clone(),
            preview,
            attempt,
        })
    }

    /// Confirms `proposal` and delivers the pack to `sink` (A1:
    /// "inserted into the mock agent composer after confirmation").
    /// Returns the outcome with `delivered = true` when the sink
    /// accepted the pack.
    pub fn confirm(
        &self,
        proposal: &CiLoopProposal,
        sink: &mut dyn ComposerSink,
        _now_ms: u64,
    ) -> CiLoopOutcome {
        sink.insert_pack(&proposal.session_id, &proposal.context);
        let delivered = sink.last_insert_ok();
        if delivered && let Ok(mut metrics) = self.metrics.lock() {
            metrics.delivered = metrics.delivered.saturating_add(1);
        }
        CiLoopOutcome {
            branch: proposal.branch.clone(),
            session_id: proposal.session_id.clone(),
            delivered,
            attempt: proposal.attempt,
        }
    }

    /// Records a fix success for `branch` (T3: "Metrics on fix success
    /// for insights (M187)"). Resets the branch's attempt counter so a
    /// re-flake gets a fresh allowance, and bumps the fix-success
    /// ledger. Returns the updated metrics.
    pub fn record_fix_success(&self, branch: &str) -> CiLoopMetrics {
        if let Ok(mut attempts) = self.attempts.lock() {
            attempts.remove(branch);
        }
        if let Ok(mut last) = self.last_attempt.lock() {
            last.remove(branch);
        }
        if let Ok(mut metrics) = self.metrics.lock() {
            metrics.fix_successes = metrics.fix_successes.saturating_add(1);
            *metrics
        } else {
            CiLoopMetrics::default()
        }
    }

    /// Returns a snapshot of the fix-success metrics ledger (T3).
    #[must_use]
    pub fn metrics(&self) -> CiLoopMetrics {
        self.metrics
            .lock()
            .ok()
            .map_or(CiLoopMetrics::default(), |g| *g)
    }

    /// Swaps the loop-guard config (T2: hot-reload of `max_attempts` /
    /// `cooldown_ms`). Does not reset existing attempt counters.
    pub fn set_config(&self, config: CiLoopConfig) {
        if let Ok(mut guard) = self.config.lock() {
            *guard = config;
        }
    }

    /// Bumps the attempt counter for `branch` and stamps `last_attempt`
    /// (T2). Returns the 1-based attempt index for this attempt.
    fn bump_attempt(&self, branch: &str, now_ms: u64) -> u32 {
        let attempt = if let Ok(mut guard) = self.attempts.lock() {
            let entry = guard.entry(branch.to_string()).or_insert(0);
            *entry = entry.saturating_add(1);
            *entry
        } else {
            0
        };
        if let Ok(mut guard) = self.last_attempt.lock() {
            guard.insert(branch.to_string(), now_ms);
        }
        attempt
    }
}

/// The agent-composer sink the loop delivers a confirmed pack to (A1:
/// "inserted into the mock agent composer after confirmation"). The
/// production daemon wires the M146 deliver-context-to-agent-tab seam;
/// tests wire [`MockAgentComposer`].
pub trait ComposerSink {
    /// Inserts the failure pack for `session_id` into the agent
    /// composer (A1).
    fn insert_pack(&mut self, session_id: &str, context: &CiFailureContext);
    /// Whether the last `insert_pack` was accepted (A1: `delivered`).
    fn last_insert_ok(&self) -> bool;
}

/// A recording agent-composer sink for tests and the demo (A1: "the
/// mock agent composer"). Captures every inserted pack so the test can
/// assert the end-to-end path landed.
#[derive(Debug, Default, Clone)]
pub struct MockAgentComposer {
    /// `(session_id, branch)` for every pack inserted.
    pub inserted: Vec<(String, String)>,
}

impl MockAgentComposer {
    /// Builds an empty composer.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The number of packs inserted (A1).
    #[must_use]
    pub fn len(&self) -> usize {
        self.inserted.len()
    }

    /// Whether no pack was inserted.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.inserted.is_empty()
    }
}

impl ComposerSink for MockAgentComposer {
    fn insert_pack(&mut self, session_id: &str, context: &CiFailureContext) {
        self.inserted
            .push((session_id.to_string(), context.branch.clone()));
    }
    fn last_insert_ok(&self) -> bool {
        !self.inserted.is_empty()
    }
}

/// Builds the human-readable preview for a proposal (T1: "with
/// preview"). Kept short so the confirmation surface stays calm.
fn build_preview(context: &CiFailureContext, attempt: u32) -> String {
    let checks = context
        .failing_checks
        .iter()
        .map(|c| c.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "CI failed on `{}` ({}): failing checks: {}. Attempt {attempt}.",
        context.branch,
        context.head_sha,
        if checks.is_empty() { "none" } else { &checks }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use braid_model::ci_loop::{CiFailureContext, FailedCheck};

    const T0: u64 = 1_760_000_000_000;
    const COOLDOWN: u64 = 5 * 60 * 1000;

    fn pack(branch: &str) -> CiFailureContext {
        CiFailureContext::new(
            branch,
            "abc123",
            vec![FailedCheck::new("tests", "https://ci/run/1")],
            "diff --git a/src/lib.rs",
            "error: test failed",
        )
    }

    #[test]
    fn t1_ingest_failure_builds_a_proposal_with_preview() {
        // T1: "build a context pack ... propose 'Send to <agent
        // session>' with preview".
        let loop_ = CiLoop::new(CiLoopConfig::new(3, COOLDOWN));
        loop_.register_branch_session("feat/x", "session:s1@claude");
        let proposal = loop_
            .ingest_failure("feat/x", &pack("feat/x"), T0)
            .expect("proposal");
        assert_eq!(proposal.branch, "feat/x");
        assert_eq!(proposal.session_id, "session:s1@claude");
        assert_ne!(proposal.preview, "");
        assert!(proposal.preview.contains("feat/x"));
        assert_eq!(proposal.attempt, 1);
    }

    #[test]
    fn a1_end_to_end_pack_inserted_into_composer_after_confirmation() {
        // A1: "End-to-end test: failing CI event → pack → inserted into
        // the mock agent composer after confirmation."
        let loop_ = CiLoop::new(CiLoopConfig::new(3, COOLDOWN));
        loop_.register_branch_session("feat/x", "session:s1@claude");
        // Failing CI event → pack → proposal.
        let proposal = loop_
            .ingest_failure("feat/x", &pack("feat/x"), T0)
            .expect("proposal");
        // After confirmation → inserted into the mock agent composer.
        let mut composer = MockAgentComposer::new();
        assert!(composer.is_empty());
        let outcome = loop_.confirm(&proposal, &mut composer, T0);
        assert!(outcome.delivered, "A1 delivered");
        assert_eq!(composer.len(), 1);
        assert_eq!(
            composer.inserted[0],
            ("session:s1@claude".to_string(), "feat/x".to_string())
        );
    }

    #[test]
    fn a2_loop_guard_prevents_more_than_the_configured_attempts() {
        // A2: "Loop guard prevents more than the configured attempts".
        // max_attempts = 2: two proposals, the third is denied.
        let loop_ = CiLoop::new(CiLoopConfig::new(2, COOLDOWN));
        loop_.register_branch_session("feat/y", "session:s2@claude");
        // Cooldown would deny the second; advance past it.
        let t1 = T0;
        let t2 = T0 + COOLDOWN + 1;
        let t3 = t2 + COOLDOWN + 1;
        assert!(
            loop_
                .ingest_failure("feat/y", &pack("feat/y"), t1)
                .is_some()
        );
        assert_eq!(loop_.attempts("feat/y"), 1);
        assert!(
            loop_
                .ingest_failure("feat/y", &pack("feat/y"), t2)
                .is_some()
        );
        assert_eq!(loop_.attempts("feat/y"), 2);
        // A2: the third is prevented.
        assert!(
            loop_
                .ingest_failure("feat/y", &pack("feat/y"), t3)
                .is_none(),
            "A2 guard prevents the third attempt"
        );
        assert_eq!(loop_.attempts("feat/y"), 2, "denied attempt does not bump");
        // The deny reason is AttemptsExhausted.
        assert_eq!(
            loop_.guard_decision("feat/y", t3),
            AttemptDecision::Denied(DenyReason::AttemptsExhausted)
        );
    }

    #[test]
    fn t2_cooldown_denies_within_the_window() {
        // T2: "cooldown". A failure inside the cooldown window is
        // denied with the remaining time.
        let loop_ = CiLoop::new(CiLoopConfig::new(3, COOLDOWN));
        loop_.register_branch_session("feat/z", "session:s3@claude");
        // fixture warm-up: the ingest result is not the assertion target (M29 rationale)
        let _ = loop_.ingest_failure("feat/z", &pack("feat/z"), T0);
        // A second failure 1 ms later is inside the cooldown.
        let decision = loop_.guard_decision("feat/z", T0 + 1);
        assert_eq!(
            decision,
            AttemptDecision::Denied(DenyReason::Cooldown {
                remaining_ms: COOLDOWN - 1
            })
        );
    }

    #[test]
    fn t2_stop_switch_denies_and_resume_restores() {
        // T2: "a 'stop' switch".
        let loop_ = CiLoop::new(CiLoopConfig::new(3, COOLDOWN));
        loop_.register_branch_session("feat/s", "session:s4@claude");
        loop_.stop("feat/s");
        assert!(loop_.is_stopped("feat/s"));
        assert!(
            loop_
                .ingest_failure("feat/s", &pack("feat/s"), T0)
                .is_none()
        );
        assert_eq!(
            loop_.guard_decision("feat/s", T0),
            AttemptDecision::Denied(DenyReason::Stopped)
        );
        // Resume clears the switch (but keeps the attempt counter at 0
        // since no attempt was consumed while stopped).
        loop_.resume("feat/s");
        assert!(!loop_.is_stopped("feat/s"));
        assert!(
            loop_
                .ingest_failure("feat/s", &pack("feat/s"), T0)
                .is_some()
        );
    }

    #[test]
    fn t1_missing_session_denies_before_accounting() {
        // T1: "send it to the right agent". A branch with no session
        // mapped is denied with NoSession and consumes no attempt.
        let loop_ = CiLoop::new(CiLoopConfig::new(3, COOLDOWN));
        assert_eq!(
            loop_.guard_decision("feat/none", T0),
            AttemptDecision::Denied(DenyReason::NoSession)
        );
        assert!(
            loop_
                .ingest_failure("feat/none", &pack("feat/none"), T0)
                .is_none()
        );
        assert_eq!(loop_.attempts("feat/none"), 0);
    }

    #[test]
    fn t3_fix_success_resets_the_allowance_and_bumps_metrics() {
        // T3: "Metrics on fix success for insights (M187)". A fix
        // success resets the branch's attempt counter and bumps the
        // ledger.
        let loop_ = CiLoop::new(CiLoopConfig::new(2, COOLDOWN));
        loop_.register_branch_session("feat/f", "session:s5@claude");
        // fixture warm-up: the ingest result is not the assertion target (M29 rationale)
        let _ = loop_.ingest_failure("feat/f", &pack("feat/f"), T0);
        // fixture warm-up: the ingest result is not the assertion target (M29 rationale)
        let _ = loop_.ingest_failure("feat/f", &pack("feat/f"), T0 + COOLDOWN + 1);
        assert_eq!(loop_.attempts("feat/f"), 2);
        let metrics = loop_.record_fix_success("feat/f");
        assert_eq!(metrics.fix_successes, 1);
        assert_eq!(
            loop_.attempts("feat/f"),
            0,
            "fix success resets the allowance"
        );
        // A re-flake gets a fresh allowance.
        assert!(
            loop_
                .ingest_failure("feat/f", &pack("feat/f"), T0 + 2 * (COOLDOWN + 1))
                .is_some()
        );
    }

    #[test]
    fn t3_metrics_track_proposed_delivered_suppressed() {
        let loop_ = CiLoop::new(CiLoopConfig::new(1, COOLDOWN));
        loop_.register_branch_session("feat/m", "session:s6@claude");
        // One proposed + delivered.
        let p = loop_
            .ingest_failure("feat/m", &pack("feat/m"), T0)
            .expect("proposal");
        let mut composer = MockAgentComposer::new();
        loop_.confirm(&p, &mut composer, T0);
        // One suppressed (attempt cap hit).
        assert!(
            loop_
                .ingest_failure("feat/m", &pack("feat/m"), T0 + COOLDOWN + 1)
                .is_none()
        );
        let metrics = loop_.metrics();
        assert_eq!(metrics.proposed, 1);
        assert_eq!(metrics.delivered, 1);
        assert_eq!(metrics.suppressed, 1);
    }
}
