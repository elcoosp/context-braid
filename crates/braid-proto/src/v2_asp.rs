//! The Agent Status Protocol payload types (M54, `docs/milestones/M54.md`):
//! one report, one session upsert. Split out of `v2.rs` by the M1 A3
//! source-file budget (the mechanical `v2_receipts.rs` pattern);
//! re-exported through `v2` so the schema projection and the wire stay in
//! one namespace.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One ASP agent state (`docs/asp.md` §3, M54 T1). The four states are the
/// same grammar the cockpit's [`braid_model::domain::AgentStatus`] uses, so a
/// report maps one-to-one onto dashboard/notifications.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AspState {
    Working,
    NeedsAttention,
    Completed,
    Idle,
}

/// Optional progress readout (`docs/asp.md` §3): bounded counts plus an
/// optional label. Bounded on the wire by the ASP limits (INV-10).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct AspProgress {
    /// Completed steps; never greater than [`AspProgress::total`].
    pub done: u32,
    /// Total steps (≤ 10 000 per the ASP limits).
    pub total: u32,
    /// Optional short label (≤ 120 chars).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// `asp.report` params (`docs/asp.md` §3, M54 T1/T2): one status report for
/// one agent session. `repo`/`cwd` are optional location hints — the daemon
/// resolves the session's repository from `repo`, else from the git root
/// containing `cwd` (the M53 resolver seam).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AspReportParams {
    /// The agent's state.
    pub state: AspState,
    /// Reporter identity, e.g. `claude-code` (≤ 64 chars).
    pub agent: String,
    /// Stable session identity the reporter owns (≤ 64 chars); reports with
    /// the same id refresh one session.
    pub session_id: String,
    /// Absolute repository path hint (≤ 4 096 chars), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// Working-directory hint (≤ 4 096 chars), resolved through the git root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Human title (≤ 200 chars); the cockpit and notifications show it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional progress readout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<AspProgress>,
    /// Optional URL the session works on (≤ 2 048 chars).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// M58 T2 (`docs/milestones/M58.md`): the git branch the reporter's
    /// workspace has checked out (≤ 200 chars). The companion editor
    /// extension publishes it with every report; the registry keeps it as
    /// a sticky session hint like `repo`/`url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// M58 T2: whether the reporter's editor window is focused. The
    /// companion extension publishes the window focus state; the cockpit
    /// tab is synthesized with the same `is_focused` flag browser tabs
    /// carry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focused: Option<bool>,
}

/// `asp.report` result (M54 T2): the session's effective expiry — the TTL
/// window the reporter should heartbeat within (`docs/asp.md` §6).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AspReportResult {
    /// Echoed session id.
    pub session_id: String,
    /// Always `true` on a result (refusals are error envelopes).
    pub accepted: bool,
    /// Milliseconds until this session expires without a further heartbeat.
    pub expires_in_ms: u64,
}
