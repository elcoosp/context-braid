//! Agent Status Protocol registry (M54, `docs/milestones/M54.md`,
//! `docs/asp.md`): the pure state machines behind the `asp.report` method.
//!
//! Any local tool reports agent state with one call (M54 goal); this module
//! owns the session bookkeeping that makes the reports trustworthy:
//!
//! - **T3 sessions expire by TTL** when heartbeats stop: every report
//!   refreshes a [`ASP_SESSION_TTL_MS`] window; [`AspRegistry::sweep`]
//!   expires stale sessions and reports the cockpit tabs to close.
//! - **T3 rate limiting**: a per-peer-uid token bucket
//!   ([`ASP_RATE_BURST`]/[`ASP_RATE_REFILL_PER_SEC`]) bounds the cost one
//!   runaway reporter can inflict (A2); refusal carries the registry code
//!   `E4005` so scripts see the actionable remedy.
//! - **INV-10 bounds**: every payload is size-bounded
//!   ([`validate_report`]) and the session map carries a hard cap
//!   ([`ASP_MAX_SESSIONS`]) with a least-recently-seen eviction policy
//!   (INV-13).
//! - **Cockpit wiring**: each accepted report synthesizes the
//!   [`TabContextPayload`] the dashboard/notification/menubar pipeline
//!   already consumes — states map one-to-one onto
//!   [`braid_model::domain::AgentStatus`], so ASP sessions are visible in
//!   the cockpit and notify exactly like browser tabs (M54 A1), with the
//!   same exactly-once policy (INV-14) and no duplicated policy code.
//!
//! Everything here is pure: no clock, no I/O, no locks (INV-01) — the
//! registry actor feeds it the current time and the connection layer passes
//! the peer uid it audited at admission (M9 T2).

use crate::state::RepoMatch;
use braid_model::domain::{AgentStatus, TabContextPayload};
use braid_proto::v2::{AspProgress, AspReportParams, AspReportResult, AspState};
use std::collections::HashMap;

/// Heartbeat window (M54 T3, `docs/asp.md` §6): a session expires when no
/// report arrives within this TTL.
pub const ASP_SESSION_TTL_MS: u64 = 60_000;

/// Hard cap on tracked ASP sessions (INV-13); over the cap the
/// least-recently-seen session is evicted.
pub const ASP_MAX_SESSIONS: usize = 256;

/// Token-bucket burst budget per peer uid (M54 T3/A2, `docs/asp.md` §6).
pub const ASP_RATE_BURST: u32 = 30;

/// Steady-state refill rate per second per peer uid (M54 T3/A2).
pub const ASP_RATE_REFILL_PER_SEC: u64 = 10;

/// Cap on concurrently tracked reporters (INV-13); over the cap the stalest
/// bucket is evicted (its next report starts a fresh budget).
pub const ASP_MAX_REPORTERS: usize = 64;

/// Wire bounds (`docs/asp.md` §6, INV-10): every string field is bounded and
/// every count range-checked before any side effect (REQ-022).
const LIMIT_AGENT: usize = 64;
const LIMIT_SESSION_ID: usize = 64;
const LIMIT_TITLE: usize = 200;
const LIMIT_URL: usize = 2_048;
const LIMIT_PATH: usize = 4_096;
const LIMIT_LABEL: usize = 120;
/// M58 T2 (`docs/milestones/M58.md`): the branch name the companion
/// extension publishes (≤ 200 chars — git allows long branch names).
const LIMIT_BRANCH: usize = 200;
const LIMIT_PROGRESS_TOTAL: u32 = 10_000;

/// Registry code for a rejected payload (`E3004` params violation).
pub const CODE_PARAMS_INVALID: u16 = 3004;
/// Registry code for a rate-limited report (M54 T3, appended `E4005`).
pub const CODE_ASP_RATE_LIMITED: u16 = 4005;

/// A refusal with its registry code; the actor turns it into the wire's
/// `Ennnn message` string so the router maps it to the coded error envelope
/// (M29 T3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AspRejection {
    pub code: u16,
    pub message: String,
}

impl AspRejection {
    fn params(message: impl Into<String>) -> Self {
        Self {
            code: CODE_PARAMS_INVALID,
            message: format!("asp.report: {}", message.into()),
        }
    }

    fn rate_limited() -> Self {
        Self {
            code: CODE_ASP_RATE_LIMITED,
            message: "the reporter exceeded the ASP burst budget; slow down to one report per state change (docs/asp.md §6)".to_string(),
        }
    }

    /// The `Ennnn message` wire form the registry error path parses
    /// (`code_from_anyhow`) into the coded envelope.
    #[must_use]
    pub fn to_wire_string(&self) -> String {
        format!("E{} {}", self.code, self.message)
    }
}

/// FNV-1a 64 over the session id: the stable, positive dashboard tab id of
/// an ASP session (deterministic across daemon restarts, so re-reports
/// refresh one cockpit tab instead of leaking new ones).
#[must_use]
pub fn stable_tab_id(session_id: &str) -> i64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in session_id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let positive = hash & !(1_u64 << 63);
    i64::from_ne_bytes(positive.to_ne_bytes()).max(1)
}

/// Checks one bounded string field (INV-10): non-empty, within `max`, no
/// control characters (newlines would break the cockpit layout).
fn bounded_str(value: &str, field: &str, max: usize) -> Result<(), AspRejection> {
    if value.is_empty() {
        return Err(AspRejection::params(format!("{field} must not be empty")));
    }
    if value.len() > max {
        return Err(AspRejection::params(format!(
            "{field} exceeds the {max}-character limit"
        )));
    }
    if value.chars().any(char::is_control) {
        return Err(AspRejection::params(format!(
            "{field} must not contain control characters"
        )));
    }
    Ok(())
}

/// Validates the payload bounds before any side effect (REQ-022).
///
/// # Errors
///
/// Returns the `E3004` rejection naming the first violating field.
pub fn validate_report(params: &AspReportParams) -> Result<(), AspRejection> {
    bounded_str(&params.agent, "agent", LIMIT_AGENT)?;
    bounded_str(&params.session_id, "session_id", LIMIT_SESSION_ID)?;
    if let Some(title) = &params.title {
        bounded_str(title, "title", LIMIT_TITLE)?;
    }
    if let Some(url) = &params.url {
        bounded_str(url, "url", LIMIT_URL)?;
    }
    if let Some(repo) = &params.repo {
        bounded_str(repo, "repo", LIMIT_PATH)?;
    }
    if let Some(cwd) = &params.cwd {
        bounded_str(cwd, "cwd", LIMIT_PATH)?;
    }
    if let Some(branch) = &params.branch {
        bounded_str(branch, "branch", LIMIT_BRANCH)?;
    }
    if let Some(progress) = &params.progress {
        validate_progress(progress)?;
    }
    Ok(())
}

/// Validates the optional progress readout: counts ordered, total bounded,
/// label bounded.
///
/// # Errors
///
/// Returns the `E3004` rejection naming the violation.
pub fn validate_progress(progress: &AspProgress) -> Result<(), AspRejection> {
    if progress.total > LIMIT_PROGRESS_TOTAL {
        return Err(AspRejection::params(format!(
            "progress.total exceeds the {LIMIT_PROGRESS_TOTAL} limit"
        )));
    }
    if progress.done > progress.total {
        return Err(AspRejection::params(
            "progress.done must not exceed progress.total",
        ));
    }
    if let Some(label) = &progress.label {
        bounded_str(label, "progress.label", LIMIT_LABEL)?;
    }
    Ok(())
}

/// Maps an ASP state onto the cockpit's status grammar (one-to-one by
/// design, `docs/asp.md` §3).
#[must_use]
pub fn asp_state_to_status(state: AspState) -> AgentStatus {
    match state {
        AspState::Working => AgentStatus::Working,
        AspState::NeedsAttention => AgentStatus::NeedsAttention,
        AspState::Completed => AgentStatus::Completed,
        AspState::Idle => AgentStatus::Idle,
    }
}

/// The human fallback title when the reporter omits one.
#[must_use]
pub fn asp_state_label(state: AspState) -> &'static str {
    match state {
        AspState::Working => "working",
        AspState::NeedsAttention => "needs attention",
        AspState::Completed => "completed",
        AspState::Idle => "idle",
    }
}

/// One per-peer-uid token bucket (`docs/asp.md` §6): [`ASP_RATE_BURST`]
/// reports at once, [`ASP_RATE_REFILL_PER_SEC`] per second steady state.
#[derive(Debug, Clone)]
struct TokenBucket {
    tokens: u32,
    last_ms: u64,
}

impl TokenBucket {
    fn new(now_ms: u64) -> Self {
        Self {
            tokens: ASP_RATE_BURST,
            last_ms: now_ms,
        }
    }

    /// Refills proportionally to the elapsed time, then consumes one token.
    fn take(&mut self, now_ms: u64) -> bool {
        let elapsed_ms = now_ms.saturating_sub(self.last_ms);
        let refill = u32::try_from(elapsed_ms.saturating_mul(ASP_RATE_REFILL_PER_SEC) / 1_000)
            .unwrap_or(u32::MAX);
        self.tokens = self.tokens.saturating_add(refill).min(ASP_RATE_BURST);
        self.last_ms = now_ms;
        if self.tokens > 0 {
            self.tokens -= 1;
            true
        } else {
            false
        }
    }
}

/// The bounded per-reporter budget map (INV-13): stalest bucket evicted over
/// [`ASP_MAX_REPORTERS`].
#[derive(Debug, Default)]
struct ReporterRates {
    buckets: HashMap<u32, TokenBucket>,
}

impl ReporterRates {
    /// Consumes one report of `uid`'s budget; `false` when limited.
    fn take(&mut self, uid: u32, now_ms: u64) -> bool {
        if self.buckets.len() >= ASP_MAX_REPORTERS
            && !self.buckets.contains_key(&uid)
            && let Some(stalest) = self
                .buckets
                .iter()
                .min_by_key(|(_, bucket)| bucket.last_ms)
                .map(|(uid, _)| *uid)
        {
            let _ = self.buckets.remove(&stalest); // INV-13 eviction; nothing to handle.
        }
        self.buckets
            .entry(uid)
            .or_insert_with(|| TokenBucket::new(now_ms))
            .take(now_ms)
    }
}

/// One tracked ASP session (M54 T1 payload + bookkeeping). No argv, no
/// command content beyond the reporter-supplied title (M53 A2 privacy
/// posture: the reporter owns what it shares). The location hints are
/// sticky: a report that omits `repo`/`url` keeps the session's last known
/// location, so intermittent reporters never fall out of the cockpit.
#[derive(Debug, Clone)]
struct AspSession {
    agent: String,
    last_seen_ms: u64,
    repo: Option<std::path::PathBuf>,
    url: Option<String>,
    /// M58 T2: the workspace branch the reporter published (sticky like the
    /// location hints — an intermittent reporter keeps its last branch).
    branch: Option<String>,
    /// M153: the previous report's state — the turn-boundary detector (a
    /// session leaving `Working` is the boundary the CLI capture snaps at).
    last_state: AspState,
}

/// The bounded ASP session map (INV-13): TTL'd by [`ASP_SESSION_TTL_MS`] and
/// capped at [`ASP_MAX_SESSIONS`] with least-recently-seen eviction.
#[derive(Debug, Default)]
struct AspSessionStore {
    sessions: HashMap<String, AspSession>,
}

/// One report's identity payload (the fields [`AspSessionStore::upsert`]
/// stores) — grouped so the store method stays under the pedantic
/// argument-count budget.
struct AspSighting {
    agent: String,
    repo: Option<std::path::PathBuf>,
    url: Option<String>,
    branch: Option<String>,
    state: AspState,
}

impl AspSessionStore {
    /// The session's sticky hints (`(repo, url, branch)`), empty when the
    /// session is unknown.
    #[must_use]
    fn hints(
        &self,
        session_id: &str,
    ) -> (Option<std::path::PathBuf>, Option<String>, Option<String>) {
        self.sessions
            .get(session_id)
            .map_or((None, None, None), |session| {
                (
                    session.repo.clone(),
                    session.url.clone(),
                    session.branch.clone(),
                )
            })
    }

    /// Refreshes (or creates) the session, evicting the least-recently-seen
    /// entry when the cap is exceeded.
    fn upsert(&mut self, session_id: &str, now_ms: u64, sighting: AspSighting) {
        if self.sessions.len() >= ASP_MAX_SESSIONS
            && !self.sessions.contains_key(session_id)
            && let Some(stalest) = self
                .sessions
                .iter()
                .min_by_key(|(_, session)| session.last_seen_ms)
                .map(|(session_id, _)| session_id.clone())
        {
            let _ = self.sessions.remove(&stalest); // INV-13 eviction; nothing to handle.
        }
        self.sessions.insert(
            session_id.to_string(),
            AspSession {
                agent: sighting.agent,
                last_seen_ms: now_ms,
                repo: sighting.repo,
                url: sighting.url,
                branch: sighting.branch,
                last_state: sighting.state,
            },
        );
    }

    /// The previous report's state of one session (`None` when the session
    /// is unknown — its first report can never be a boundary).
    #[must_use]
    fn state_of(&self, session_id: &str) -> Option<AspState> {
        self.sessions
            .get(session_id)
            .map(|session| session.last_state)
    }

    /// Drops sessions unseen past the TTL and returns their identities
    /// (`(agent, session_id)` pairs — the caller closes their cockpit tabs).
    fn sweep(&mut self, now_ms: u64) -> Vec<(String, String)> {
        let cutoff = now_ms.saturating_sub(ASP_SESSION_TTL_MS);
        let expired: Vec<(String, String)> = self
            .sessions
            .iter()
            .filter(|(_, session)| session.last_seen_ms < cutoff)
            .map(|(session_id, session)| (session.agent.clone(), session_id.clone()))
            .collect();
        for (_, session_id) in &expired {
            let _ = self.sessions.remove(session_id); // TTL expiry; nothing to handle.
        }
        expired
    }
}

/// Everything the registry actor needs to apply one accepted report: the
/// wire result, the synthesized cockpit tab and the resolved repository
/// name for the tab→repo binding (when the report carried a location hint).
#[derive(Debug, Clone)]
pub struct AspApplied {
    pub result: AspReportResult,
    pub tab: TabContextPayload,
    pub repo_name: Option<String>,
    /// M153: the resolved repository path (the capture seam binds the
    /// turn boundary to a working tree; the name alone is not enough).
    pub repo_path: Option<std::path::PathBuf>,
    /// M153: `true` when this report moved the session out of `Working`
    /// — the turn boundary the CLI capture snaps at (a repeated
    /// non-working report is not a boundary; INV-14 exactly-once).
    pub turn_boundary: bool,
    /// Sessions expired by the lazy sweep this report triggered; the caller
    /// closes their tabs (`(agent, session_id)` pairs).
    pub expired: Vec<(String, String)>,
}

/// The ASP registry: rate budgets plus the session store. Lives inside the
/// registry actor's state; every method is pure (INV-01).
#[derive(Debug, Default)]
pub struct AspRegistry {
    rates: ReporterRates,
    sessions: AspSessionStore,
}

impl AspRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies one report (M54 T1/T2/T3): bounds, budget, sweep, upsert and
    /// the cockpit tab synthesis.
    ///
    /// # Errors
    ///
    /// Returns the [`AspRejection`] with its registry code (`E3004` bounds,
    /// `E4005` budget) — the caller converts it to the wire string.
    pub fn apply_report(
        &mut self,
        params: &AspReportParams,
        repo: Option<&std::path::Path>,
        url: Option<&str>,
        uid: Option<u32>,
        now_ms: u64,
    ) -> Result<AspApplied, AspRejection> {
        validate_report(params)?;
        // The admission layer (M9 T2) guarantees a verified peer uid on every
        // served connection; a `None` here means the caller bypassed
        // admission and is refused without exception.
        let Some(uid) = uid else {
            return Err(AspRejection::params("peer uid unavailable"));
        };
        if !self.rates.take(uid, now_ms) {
            return Err(AspRejection::rate_limited());
        }
        // Lazy TTL sweep (T3): heartbeats stop → the session expires and its
        // cockpit tab is closed by the caller.
        let expired = self.sessions.sweep(now_ms);
        // Sticky location (M54 T1): a report that omits the hints keeps the
        // session's last known location so the cockpit grouping never
        // flickers between reports of one session.
        let (previous_repo, previous_url, previous_branch) =
            self.sessions.hints(&params.session_id);
        let effective_repo = repo.map(std::path::Path::to_path_buf).or(previous_repo);
        let effective_url = url.map_or(previous_url, |raw| {
            if raw.is_empty() {
                None
            } else {
                Some(raw.to_string())
            }
        });
        // M58 T2: the branch is sticky like the location hints — a report
        // that omits it keeps the workspace's last known branch so the
        // cockpit never flickers between reports of one session.
        let effective_branch = params
            .branch
            .clone()
            .filter(|branch| !branch.is_empty())
            .or(previous_branch);
        // M153: the turn boundary is the transition — any report where the
        // session **leaves `Working`** closes one turn (Idle/Completed end
        // it; a NeedsAttention pause is a review point too: the agent
        // stopped producing and the user is about to look — its changes
        // deserve an artifact). A repeated non-working report or a
        // session's very first report is never a boundary (INV-14: at most
        // one snapshot per boundary).
        let turn_boundary = matches!(
            self.sessions.state_of(&params.session_id),
            Some(AspState::Working)
        ) && params.state != AspState::Working;
        self.sessions.upsert(
            &params.session_id,
            now_ms,
            AspSighting {
                agent: params.agent.clone(),
                repo: effective_repo.clone(),
                url: effective_url.clone(),
                branch: effective_branch.clone(),
                state: params.state,
            },
        );
        let status = asp_state_to_status(params.state);
        let title = params
            .title
            .clone()
            .unwrap_or_else(|| format!("{} — {}", params.agent, asp_state_label(params.state)));
        let url = effective_url.map_or_else(
            || {
                effective_repo
                    .as_ref()
                    .map(|repo| format!("file://{}", repo.display()))
            },
            Some,
        );
        let tab = TabContextPayload {
            browser: params.agent.clone(),
            window_id: 0,
            tab_id: stable_tab_id(&params.session_id),
            opener_tab_id: None,
            incognito: false,
            url: url.unwrap_or_default(),
            title,
            context_snippet: params
                .progress
                .as_ref()
                .and_then(|progress| progress.label.clone())
                .unwrap_or_default(),
            status,
            // M58 T2: the companion extension publishes the editor window
            // focus state; an absent flag keeps the honest default (the
            // browser tab convention treats unknown as unfocused).
            is_focused: params.focused.unwrap_or(false),
            window_bounds: None,
            updated_at_ms: now_ms,
            adapter_health: None,
            task: None,
            tty: None,
            branch: effective_branch,
            conversation_id: None,
            remote_host: None,
        };
        Ok(AspApplied {
            result: AspReportResult {
                session_id: params.session_id.clone(),
                accepted: true,
                expires_in_ms: ASP_SESSION_TTL_MS,
            },
            tab,
            repo_name: effective_repo.as_ref().and_then(|repo| {
                repo.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            }),
            repo_path: effective_repo.clone(),
            turn_boundary,
            expired,
        })
    }

    /// Expires stale sessions without a report to trigger the sweep (the
    /// actor's prune pass calls this so memory stays flat even when every
    /// reporter went silent, INV-13).
    pub fn sweep(&mut self, now_ms: u64) -> Vec<(String, String)> {
        self.sessions.sweep(now_ms)
    }

    #[must_use]
    pub fn session_count(&self) -> usize {
        self.sessions.sessions.len()
    }
}

/// Builds the `(browser, window_id, tab_id, repo)` match the binding cache
/// learns for an ASP session (the same [`RepoMatch`] shape the dashboard
/// assembly learns for browser tabs).
#[must_use]
pub fn asp_repo_match(agent: &str, session_id: &str, repo_name: &str) -> RepoMatch {
    (
        agent.to_string(),
        0,
        stable_tab_id(session_id),
        repo_name.to_string(),
    )
}

#[cfg(test)]
#[path = "asp_tests.rs"]
mod tests;
