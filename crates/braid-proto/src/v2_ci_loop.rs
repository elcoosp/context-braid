//! The `ci_loop.*` methods (M182, `docs/milestones/M182.md`): the
//! CI-failure-to-agent-loop surface on the v2 catalogue — the status/explain
//! read, the branch→session binding and the confirm/stop/resume actions.
//! Split out of `v2.rs` for the M1 A3 source budget; re-exported through
//! `v2` so the schema projection and the wire stay in one namespace.
//!
//! INV-10: the untrusted peer fields are size-bounded and rejected
//! wholesale. INV-12/INV-14: a confirm consumes the pending proposal
//! exactly once and never fabricates a delivery (the daemon answers an
//! honest error when nothing is pending).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Field-length budget for one request (INV-10): the branch and the
/// session id are untrusted peer input; anything longer is rejected with
/// the coded validation error.
pub const MAX_CI_LOOP_FIELD_LEN: usize = 512;

/// `ci_loop.bind` params (M182 T1: "send it to the right agent"): binds a
/// branch to the agent session that owns it. The optional tab identity is
/// the push target for the confirmed pack (the §7 `deliver_context`
/// command); a terminal-only session binds without one.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CiLoopBindParams {
    /// The agent branch the loop watches (the M75 vocabulary).
    pub branch: String,
    /// The session the pack is delivered to (M72 identity).
    pub session_id: String,
    /// The hosting browser, when the session is a web-agent tab.
    #[serde(default)]
    pub browser: String,
    /// The hosting profile (M46 identity).
    #[serde(default = "crate::default_profile_id")]
    pub profile_id: String,
    /// The hosting window id.
    #[serde(default)]
    pub window_id: i64,
    /// The hosting tab id.
    #[serde(default)]
    pub tab_id: i64,
}

impl CiLoopBindParams {
    /// Whether every untrusted field respects the string budgets (INV-10);
    /// the handler rejects the whole request otherwise.
    #[must_use]
    pub fn fields_bounded(&self) -> bool {
        self.branch.len() <= MAX_CI_LOOP_FIELD_LEN
            && self.session_id.len() <= MAX_CI_LOOP_FIELD_LEN
            && self.browser.len() <= MAX_CI_LOOP_FIELD_LEN
    }
}

/// `ci_loop.status` params (T2/T3: the explain surface).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CiLoopStatusParams {
    /// The branch to inspect.
    pub branch: String,
}

impl CiLoopStatusParams {
    /// INV-10 string budget.
    #[must_use]
    pub fn fields_bounded(&self) -> bool {
        self.branch.len() <= MAX_CI_LOOP_FIELD_LEN
    }
}

/// `ci_loop.status` result: the guard's decision, the consumed attempts,
/// the cooldown remainder and the pending proposal, if any. `decision` is
/// the stable wire vocabulary: `allow` | `stopped` | `no_session` |
/// `attempts_exhausted` | `cooldown`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CiLoopStatusResult {
    /// The inspected branch (echoed).
    pub branch: String,
    /// The guard decision right now (wire vocabulary above).
    pub decision: String,
    /// Attempts consumed so far (T2).
    pub attempts: u32,
    /// Cooldown remaining in ms (`0` when eligible).
    pub cooldown_remaining_ms: u64,
    /// Whether a proposal is pending.
    pub proposed: bool,
    /// The bound session id (empty when unbound).
    pub session_id: String,
    /// The pending proposal's preview (empty when none pending).
    pub preview: String,
}

/// `ci_loop.confirm` params (A1: the user's one confirmation).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CiLoopConfirmParams {
    /// The branch whose pending proposal is confirmed.
    pub branch: String,
}

impl CiLoopConfirmParams {
    /// INV-10 string budget.
    #[must_use]
    pub fn fields_bounded(&self) -> bool {
        self.branch.len() <= MAX_CI_LOOP_FIELD_LEN
    }
}

/// `ci_loop.confirm` result (A1): whether the pack was accepted for
/// delivery and to which session/attempt. `note` is empty on a full
/// delivery; a bind without a push target answers `no_push_target` (the
/// pack was accepted by the loop, the §7 command is skipped — INV-15:
/// honest state, never a fabricated push).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CiLoopConfirmResult {
    /// Whether the pack was accepted by the composer sink.
    pub delivered: bool,
    /// The confirmed branch (echoed).
    pub branch: String,
    /// The session the pack is bound to.
    pub session_id: String,
    /// The 1-based attempt this confirmation consumed.
    pub attempt: u32,
    /// The honest delivery note (empty when the §7 push went out).
    #[serde(default)]
    pub note: String,
}

/// `ci_loop.stop` params (T2: the stop switch).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CiLoopStopParams {
    /// The branch to stop.
    pub branch: String,
}

impl CiLoopStopParams {
    /// INV-10 string budget.
    #[must_use]
    pub fn fields_bounded(&self) -> bool {
        self.branch.len() <= MAX_CI_LOOP_FIELD_LEN
    }
}

/// `ci_loop.resume` params (T2): clears the stop switch; the attempt
/// allowance is kept.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CiLoopResumeParams {
    /// The branch to resume.
    pub branch: String,
}

impl CiLoopResumeParams {
    /// INV-10 string budget.
    #[must_use]
    pub fn fields_bounded(&self) -> bool {
        self.branch.len() <= MAX_CI_LOOP_FIELD_LEN
    }
}
