//! The M182 CI-failure-to-agent-loop service (`docs/milestones/M182.md`):
//! the daemon-owned wire-up around the [`CiLoop`] engine — the assembly
//! observation seam, the pending-proposal store, the honest status
//! surface and the sink-dispatched confirm.
//!
//! > **T1.** Detect failing run → fetch relevant log excerpts on demand
//! > → build a context pack (failing tests, diff, error) → propose "Send
//! > to <agent session>" with preview.
//! > **T2.** Loop guard: max N attempts per branch, cooldown, and a
//! > "stop" switch.
//! > **T3.** Metrics on fix success for insights (M187).
//!
//! ## Detection (T1)
//!
//! The blocking dashboard assembly (the same pass that raises the M75/M81
//! notifications, `repo_alerts.rs`) hands every repository's
//! [`BranchCiPayload`] to [`Self::observe_branch_ci`]. A `failure` payload
//! whose `(repo, branch, head_sha)` key was never seen folds through
//! [`CiLoop::ingest_failure`] into a pending
//! [`CiLoopProposal`](braid_model::ci_loop::CiLoopProposal) — the pack is
//! built from what the M81 forge worker already reported (failing checks +
//! head); the diff (M83 `diff.get`) and log excerpts (M81 jobs) are fetched
//! **on demand** by the client, so the daemon never downloads logs without
//! user action (M81 A1 discipline). A `success` payload clears the stale
//! proposal (INV-15: honest state — never offer a fix the CI already
//! greened) and records the fix success (T3), exactly the ledger the M187
//! comparison reads.
//!
//! ## Invariants carried here
//!
//! - **INV-14 (exactly-once)** — one proposal per `(repo, branch,
//!   head_sha)` for as long as the entry lives; the key matches the
//!   M75/M81 notification dedup contract in `repo_alerts.rs`.
//! - **INV-13 (bounded)** — the seen-head ledger and the pending map are
//!   capped; past the cap the seen set resets (the worst case is a
//!   re-proposal of an old head, never a lost one).
//! - **INV-15 (honest state)** — a confirm without a pending proposal is
//!   the [`CiLoopConfirmError::NoPendingProposal`] error, never a
//!   fabricated delivery.

use crate::ci_loop::{CiLoop, ComposerSink};
use braid_model::ci_loop::{
    AttemptDecision, CiFailureContext, CiLoopConfig, CiLoopMetrics, CiLoopOutcome, CiLoopProposal,
    DenyReason, FailedCheck,
};
use braid_model::domain::BranchCiPayload;
use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};

/// The seen-head ledger cap (INV-13) — mirrors `repo_alerts::DEDUP_CAP`.
const SEEN_CAP: usize = 256;
/// The pending-proposal map cap (INV-13); past it the oldest branch drops
/// (`BTreeMap` ordering = deterministic eviction).
const PENDING_CAP: usize = 64;
/// Untrusted-branch bound for keys built from peer payloads (INV-10).
const KEY_FIELD_MAX: usize = 512;

/// Why a confirm answered without a delivery (INV-15: honest state).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CiLoopConfirmError {
    /// No pending proposal exists for the branch (never confirmed or
    /// already consumed).
    NoPendingProposal,
}

/// The honest status report behind `ci_loop.status` (T2/T3: the explain
/// surface — why the loop fired, why it was suppressed, what is pending).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiLoopStatus {
    pub branch: String,
    /// The guard's decision right now (`allow` / the deny reason).
    pub decision: AttemptDecision,
    /// Attempts consumed so far (T2).
    pub attempts: u32,
    /// Cooldown remaining in ms (`0` when eligible).
    pub cooldown_remaining_ms: u64,
    /// Whether a proposal is pending for the branch.
    pub proposed: bool,
    /// The bound session id (empty when unbound).
    pub session_id: String,
    /// The pending proposal's preview (empty when none pending).
    pub preview: String,
}

/// The push target a `ci_loop.bind` caller declared (the §7
/// `deliver_context` command's routing identity). The optional tab fields
/// stay honest: a terminal-only session binds without them and the confirm
/// answers `no_push_target` instead of fabricating a push (INV-15).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiLoopTarget {
    /// The session the pack is delivered to (M72 identity).
    pub session_id: String,
    /// The hosting browser, when the session is a web-agent tab.
    pub browser: String,
    /// The hosting profile (M46 identity).
    pub profile_id: String,
    /// The hosting window id.
    pub window_id: i64,
    /// The hosting tab id.
    pub tab_id: i64,
}

impl CiLoopTarget {
    /// Whether the target carries a routable tab identity (the push needs
    /// the browser + tab pair the §7 routing double-checks).
    #[must_use]
    pub fn routable(&self) -> bool {
        !self.browser.is_empty() && self.window_id != 0 && self.tab_id != 0
    }
}

/// The M182 service (T1/T2/T3). The registry actor owns one; the assembly
/// feeds [`Self::observe_branch_ci`], the protocol methods drive the rest.
pub struct CiLoopService {
    engine: Arc<CiLoop>,
    /// Branch → pending proposal (bounded, INV-13).
    pending: Mutex<BTreeMap<String, CiLoopProposal>>,
    /// Seen `(repo, branch, head_sha)` keys, bounded (INV-13, INV-14).
    seen: Mutex<HashSet<String>>,
}

impl CiLoopService {
    /// Builds the service over `config` with empty state.
    #[must_use]
    pub fn new(config: CiLoopConfig) -> Self {
        Self {
            engine: Arc::new(CiLoop::new(config)),
            pending: Mutex::new(BTreeMap::new()),
            seen: Mutex::new(HashSet::new()),
        }
    }

    /// The engine behind the service (benches and the demo drive the
    /// guard/ledger directly).
    #[must_use]
    pub fn engine(&self) -> &Arc<CiLoop> {
        &self.engine
    }

    /// Binds `branch` → `session_id` (T1: "send it to the right agent").
    /// The cockpit binds the branch it is looking at to the session it
    /// wants the pack delivered to.
    pub fn bind(&self, branch: &str, session_id: &str) {
        self.engine.register_branch_session(branch, session_id);
    }

    /// Observes one repository's branch-CI payload from the assembly pass
    /// (T1). A `failure` state on a first-seen `(repo, branch, head)`
    /// proposes the pack; a `success` state clears the stale proposal and
    /// records the fix success (T3). Returns the fresh proposal, if any.
    #[must_use]
    pub fn observe_branch_ci(
        &self,
        repo_name: &str,
        ci: &BranchCiPayload,
        now_ms: u64,
    ) -> Option<CiLoopProposal> {
        let branch = bounded(&ci.branch);
        if branch.is_empty() {
            return None;
        }
        if ci.state == "success" {
            // INV-15: a greened branch never keeps a stale offer; T3: the
            // fix success resets the allowance and feeds the ledger.
            if let Ok(mut pending) = self.pending.lock() {
                pending.remove(branch);
            }
            self.engine.record_fix_success(branch);
            return None;
        }
        if ci.state != "failure" {
            return None;
        }
        let key = format!(
            "{repo}\u{1f}{branch}\u{1f}{head}",
            repo = bounded(repo_name),
            head = bounded(&ci.head_sha),
        );
        if !self.seen_first(key) {
            return None;
        }
        let context = CiFailureContext::new(
            branch,
            bounded(&ci.head_sha),
            ci.failing_checks
                .iter()
                .map(|check| FailedCheck::new(&check.name, &check.url))
                .collect(),
            // The diff (M83) and log excerpts (M81 jobs) are fetched on
            // demand by the client after the proposal is visible — the
            // daemon never downloads logs without user action (M81 A1).
            "",
            "",
        );
        let proposal = self.engine.ingest_failure(branch, &context, now_ms)?;
        if let Ok(mut pending) = self.pending.lock() {
            if pending.len() >= PENDING_CAP {
                pending.clear(); // INV-13: bounded map, deterministic reset
            }
            pending.insert(branch.to_string(), proposal.clone());
        }
        Some(proposal)
    }

    /// Returns the pending proposal for `branch`, if any.
    #[must_use]
    pub fn proposal(&self, branch: &str) -> Option<CiLoopProposal> {
        self.pending
            .lock()
            .ok()
            .and_then(|pending| pending.get(bounded(branch)).cloned())
    }

    /// Builds the honest status report for `branch` at `now_ms` (the
    /// explain surface behind `ci_loop.status`).
    #[must_use]
    pub fn status(&self, branch: &str, now_ms: u64) -> CiLoopStatus {
        let branch = bounded(branch);
        let decision = self.engine.guard_decision(branch, now_ms);
        let pending = self
            .pending
            .lock()
            .ok()
            .and_then(|pending| pending.get(branch).cloned());
        CiLoopStatus {
            branch: branch.to_string(),
            decision,
            attempts: self.engine.attempts(branch),
            cooldown_remaining_ms: self.engine.cooldown_remaining(branch, now_ms),
            proposed: pending.is_some(),
            session_id: self.engine.session_for(branch).unwrap_or_default(),
            preview: pending.map_or_else(String::new, |proposal| proposal.preview),
        }
    }

    /// Confirms the pending proposal for `branch` and delivers the pack
    /// through `sink` (A1). Errors honestly when nothing is pending
    /// (INV-15); a delivered confirm consumes the pending proposal.
    ///
    /// # Errors
    ///
    /// [`CiLoopConfirmError::NoPendingProposal`] when the branch has no
    /// pending proposal.
    pub fn confirm(
        &self,
        branch: &str,
        sink: &mut dyn ComposerSink,
        now_ms: u64,
    ) -> Result<CiLoopOutcome, CiLoopConfirmError> {
        let branch = bounded(branch);
        let proposal = self
            .pending
            .lock()
            .ok()
            .and_then(|mut pending| pending.remove(branch))
            .ok_or(CiLoopConfirmError::NoPendingProposal)?;
        Ok(self.engine.confirm(&proposal, sink, now_ms))
    }

    /// Hits the stop switch for `branch` (T2).
    pub fn stop(&self, branch: &str) {
        self.engine.stop(bounded(branch));
    }

    /// Clears the stop switch for `branch` (T2).
    pub fn resume(&self, branch: &str) {
        self.engine.resume(bounded(branch));
    }

    /// Swaps the loop-guard config (T2 hot reload).
    pub fn set_config(&self, config: CiLoopConfig) {
        self.engine.set_config(config);
    }

    /// Returns the fix-success metrics snapshot (T3).
    #[must_use]
    pub fn metrics(&self) -> CiLoopMetrics {
        self.engine.metrics()
    }

    /// INV-14/INV-13: answers true exactly once per key; past the cap the
    /// set resets (the worst case is a re-proposal, never a lost one).
    fn seen_first(&self, key: String) -> bool {
        let Ok(mut seen) = self.seen.lock() else {
            return false;
        };
        if seen.len() > SEEN_CAP {
            seen.clear();
        }
        seen.insert(key)
    }
}

/// Bounds one untrusted string for key building (INV-10): longer fields
/// are truncated rather than rejected at the observation seam — the
/// protocol layer rejects oversized peer input wholesale before it ever
/// reaches the service.
fn bounded(field: &str) -> &str {
    field.get(..KEY_FIELD_MAX).unwrap_or(field)
}

/// The deny reason → wire vocabulary for `ci_loop.status.decision`
/// (`snake_case`, stable; the cockpit renders it, INV-07: no hard-coded
/// language in the daemon — the preview is the only data string).
#[must_use]
pub fn decision_wire(decision: &AttemptDecision) -> &'static str {
    match decision {
        AttemptDecision::Allow => "allow",
        AttemptDecision::Denied(DenyReason::Stopped) => "stopped",
        AttemptDecision::Denied(DenyReason::NoSession) => "no_session",
        AttemptDecision::Denied(DenyReason::AttemptsExhausted) => "attempts_exhausted",
        AttemptDecision::Denied(DenyReason::Cooldown { .. }) => "cooldown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bounded helper never panics on multibyte boundaries (INV-10).
    #[test]
    fn bounded_truncates_on_char_boundaries() {
        let long = "é".repeat(KEY_FIELD_MAX + 8);
        assert_eq!(bounded(&long).chars().count(), KEY_FIELD_MAX / 2);
        assert_eq!(bounded("short"), "short");
    }

    /// A non-failure, non-success state (M75 `pending`/`neutral`/
    /// `unknown`) never proposes and never touches the ledger.
    #[test]
    fn intermediate_states_never_propose() {
        let service = CiLoopService::new(CiLoopConfig::new(3, 60_000));
        service.bind("feat/i", "session:i@claude");
        let pending_payload = BranchCiPayload {
            branch: "feat/i".to_string(),
            state: "pending".to_string(),
            head_sha: "h1".to_string(),
            failing_checks: Vec::new(),
        };
        assert!(
            service
                .observe_branch_ci("r", &pending_payload, 0)
                .is_none()
        );
        assert_eq!(service.engine.attempts("feat/i"), 0);
        assert!(!service.status("feat/i", 0).proposed);
    }
}
