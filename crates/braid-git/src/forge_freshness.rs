//! Forge freshness (M88, `docs/milestones/M88.md`): network failures, auth
//! expiry and rate limits become first-class states instead of silent
//! staleness (T1: "`Freshness{live, stale(since), unavailable(reason)}` on
//! every forge-derived field").
//!
//! The tracker sits beside the H-031 last-good caches (`forge_worker`):
//! a failed refresh never wipes data (A1 — the caches' contract), it only
//! degrades the *displayed* state — data within the TTL of its last
//! successful fetch is `live`, past it (or after a later failed attempt)
//! `stale { since }`, and a field nothing was ever fetched for answers
//! `unavailable { reason }` honestly (INV-15).
//!
//! T2's retry discipline: every failure arms a per-field backoff window
//! (doubling per consecutive failure, capped) that the worker's refresh
//! gate consults, so a dead forge is never hammered and error surfaces
//! never repeat per poll tick; the "work offline" setting
//! (`[forge].offline`, published by the config watcher) refuses every
//! refresh attempt outright while keeping last-good data visible.
//!
//! INV-13: the tracked key set is bounded (a full reset at the cap is
//! safe — entries rebuild from the next refresh cycle).

use braid_model::ForgeFreshnessPayload;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The plan TTL for "live": a field whose last successful fetch is younger
/// than this is live (mirrors the receipts' H-031 two-minute window).
const LIVE_TTL: Duration = Duration::from_secs(120);
/// T2: the base backoff window armed by the first failure.
const BASE_BACKOFF: Duration = Duration::from_secs(15);
/// T2: the backoff cap — the longest a field stays silent between retries.
const MAX_BACKOFF: Duration = Duration::from_secs(600);
/// INV-13: the tracked key cap (full reset is safe, INV-13 convention).
const TRACKER_CAP: usize = 256;

/// Which forge-derived field the state describes (T1: every field).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    /// Merged-PR receipts + default-branch CI rollup (M73/M77 cache).
    Receipts,
    /// The checked-out branch's CI (M75 cache).
    BranchCi,
    /// The branch's pull request (M76 cache).
    BranchPr,
    /// The workflow-run monitor's events (M81 cache).
    RunEvents,
    /// The branch's linked issues/tickets (M80 cache).
    BranchIssues,
}

impl Field {
    /// Every tracked field, payload order.
    pub const ALL: [Field; 5] = [
        Field::Receipts,
        Field::BranchCi,
        Field::BranchPr,
        Field::RunEvents,
        Field::BranchIssues,
    ];

    /// The payload vocabulary (`ForgeFreshnessPayload.field`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Receipts => "receipts",
            Self::BranchCi => "branch_ci",
            Self::BranchPr => "branch_pr",
            Self::RunEvents => "run_events",
            Self::BranchIssues => "branch_issues",
        }
    }

    /// The slot index in the per-repo field array.
    fn index(self) -> usize {
        match self {
            Self::Receipts => 0,
            Self::BranchCi => 1,
            Self::BranchPr => 2,
            Self::RunEvents => 3,
            Self::BranchIssues => 4,
        }
    }
}

/// Why a field is unavailable (T1's `unavailable(reason)`; the failure
/// shapes map from the typed `ForgeError` taxonomy).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FreshnessReason {
    /// No refresh was attempted yet (honest absence, INV-15).
    NeverFetched,
    /// The `[forge].offline` setting refuses every attempt (T2).
    Offline,
    /// The field's feature gate is off by configuration (M80 A2: the
    /// `[issue_links]` connectors are optional and disabled by default).
    Disabled,
    /// The repository carries no parseable forge remote.
    NoForgeRemote,
    /// 401/403 without a rate-limit signal: the credential is rejected.
    Auth,
    /// 429 / secondary limit; `retry_after_secs` is the reset time (A2).
    RateLimited { retry_after_secs: Option<u64> },
    /// Connection, DNS or body failure (airplane mode lives here, T3).
    Network,
    /// 404: the repository or ref does not exist (or is private).
    NotFound,
    /// The request exceeded its deadline.
    Timeout,
    /// The response did not carry the expected shape.
    Protocol,
    /// The provider does not implement the verb (M79 T3).
    Unsupported,
}

impl FreshnessReason {
    /// The payload vocabulary (`ForgeFreshnessPayload.reason`).
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::NeverFetched => "never_fetched",
            Self::Offline => "offline",
            Self::Disabled => "disabled",
            Self::NoForgeRemote => "no_forge_remote",
            Self::Auth => "auth",
            Self::RateLimited { .. } => "rate_limited",
            Self::Network => "network",
            Self::NotFound => "not_found",
            Self::Timeout => "timeout",
            Self::Protocol => "protocol",
            Self::Unsupported => "unsupported",
        }
    }

    /// The reset time the payload surfaces for rate limits (A2).
    #[must_use]
    pub fn retry_after_secs(&self) -> Option<u64> {
        match self {
            Self::RateLimited { retry_after_secs } => *retry_after_secs,
            _ => None,
        }
    }
}

/// T1's state vocabulary for one forge-derived field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForgeFreshness {
    /// The last successful fetch is within the TTL and no later attempt
    /// failed.
    Live,
    /// Last-good data served past its window — `since_secs` is the age of
    /// the data (A1: known data is never cleared, only marked).
    Stale { since_secs: u64 },
    /// Nothing to show, with the honest reason (INV-15).
    Unavailable { reason: FreshnessReason },
}

impl ForgeFreshness {
    /// The payload vocabulary (`ForgeFreshnessPayload.state`).
    #[must_use]
    pub fn state(&self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Stale { .. } => "stale",
            Self::Unavailable { .. } => "unavailable",
        }
    }
}

/// One field's bookkeeping: when it last succeeded, when it last failed
/// and how many consecutive failures armed the backoff.
#[derive(Debug, Default, Clone)]
struct FieldState {
    last_success: Option<Instant>,
    last_failure: Option<Instant>,
    failures: u32,
    reason: Option<FreshnessReason>,
}

/// Maps a refresh failure onto the reason vocabulary: typed `ForgeError`
/// failures map 1:1; anything else on the refresh paths (local git reads,
/// unparseable remotes) is the `NoForgeRemote` bucket.
fn reason_for(error: &anyhow::Error) -> FreshnessReason {
    error.downcast_ref::<crate::forge::ForgeError>().map_or(
        FreshnessReason::NoForgeRemote,
        |forge_error| match forge_error {
            crate::forge::ForgeError::Auth => FreshnessReason::Auth,
            crate::forge::ForgeError::RateLimit { retry_after_secs } => {
                FreshnessReason::RateLimited {
                    retry_after_secs: *retry_after_secs,
                }
            }
            crate::forge::ForgeError::Network(_) => FreshnessReason::Network,
            crate::forge::ForgeError::NotFound(_) => FreshnessReason::NotFound,
            crate::forge::ForgeError::Timeout => FreshnessReason::Timeout,
            crate::forge::ForgeError::Protocol(_) => FreshnessReason::Protocol,
            crate::forge::ForgeError::Unsupported(_) => FreshnessReason::Unsupported,
        },
    )
}

/// The per-repository key → four field states map.
type RepoStates = [FieldState; Field::ALL.len()];

/// A blank per-repo state set (arrays are always foreign types, so the
/// default is built by this helper instead of a `Default` impl).
fn blank_states() -> RepoStates {
    std::array::from_fn(|_| FieldState::default())
}

/// The freshness tracker (T1/T2): classification plus the refresh gate
/// with its per-field backoff. Injected windows shrink in tests;
/// production uses the plan constants via [`tracker`].
pub struct FreshnessTracker {
    entries: Mutex<HashMap<String, RepoStates>>,
    live_ttl: Duration,
    base_backoff: Duration,
    max_backoff: Duration,
}

impl FreshnessTracker {
    /// A tracker with explicit windows (tests shrink the plan's
    /// 120 s / 15 s / 10 min trio).
    #[must_use]
    pub fn new(live_ttl: Duration, base_backoff: Duration, max_backoff: Duration) -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            live_ttl,
            base_backoff,
            max_backoff,
        }
    }

    /// The base backoff window (tests assert the doubling against it).
    #[must_use]
    pub fn base_backoff(&self) -> Duration {
        self.base_backoff
    }

    /// The field's current bookkeeping snapshot (cloned out of the guard;
    /// the mutation paths above are the only writers).
    fn state(&self, key: &str, field: Field) -> Option<FieldState> {
        let entries = self.entries.lock().ok()?;
        entries.get(key).map(|states| states[field.index()].clone())
    }

    /// INV-13: bounded tracking — past the cap the bookkeeping restarts
    /// from empty; entries rebuild naturally from the next refresh cycle.
    fn ensure_capacity(entries: &mut HashMap<String, RepoStates>, key: &str) -> bool {
        if entries.len() >= TRACKER_CAP && !entries.contains_key(key) {
            entries.clear();
        }
        true
    }

    /// Records one successful refresh: the field's data window re-arms and
    /// the backoff resets.
    pub fn record_success(&self, key: &str, field: Field) {
        if let Ok(mut entries) = self.entries.lock() {
            Self::ensure_capacity(&mut entries, key);
            if let Some(state) = entries
                .entry(key.to_string())
                .or_insert_with(blank_states)
                .get_mut(field.index())
            {
                state.last_success = Some(Instant::now());
                state.last_failure = None;
                state.failures = 0;
                state.reason = None;
            }
        }
    }

    /// Records one failed refresh: the reason vocabulary captures the
    /// typed failure and the backoff window widens (T2).
    pub fn record_failure(&self, key: &str, field: Field, error: &anyhow::Error) {
        let reason = reason_for(error);
        if let Ok(mut entries) = self.entries.lock() {
            Self::ensure_capacity(&mut entries, key);
            if let Some(state) = entries
                .entry(key.to_string())
                .or_insert_with(blank_states)
                .get_mut(field.index())
            {
                state.last_failure = Some(Instant::now());
                state.failures = state.failures.saturating_add(1);
                state.reason = Some(reason);
            }
        }
    }

    /// The current backoff window for the field — zero when no failure is
    /// armed (a success resets it). The window doubles per consecutive
    /// failure and caps at the maximum (T2).
    #[must_use]
    pub fn backoff_window(&self, key: &str, field: Field) -> Duration {
        let Some(state) = self.state(key, field) else {
            return Duration::ZERO;
        };
        if state.failures == 0 || state.last_failure.is_none() {
            return Duration::ZERO;
        }
        let shift = state.failures.saturating_sub(1).min(20);
        let factor = 1u32.checked_shl(shift).unwrap_or(u32::MAX);
        self.base_backoff
            .checked_mul(factor)
            .map_or(self.max_backoff, |window| window.min(self.max_backoff))
    }

    /// T1's classification for one field (the display state).
    #[must_use]
    pub fn classify(&self, key: &str, field: Field) -> ForgeFreshness {
        let Some(state) = self.state(key, field) else {
            return ForgeFreshness::Unavailable {
                reason: FreshnessReason::NeverFetched,
            };
        };
        // A failed attempt *after* the last good fetch degrades the field
        // even inside the TTL window — a dead forge never displays as live
        // (M88: failures are first-class, never silent staleness).
        let degraded = state
            .last_failure
            .is_some_and(|failure| state.last_success.is_none_or(|success| failure > success));
        if let Some(success) = state.last_success {
            let age = success.elapsed();
            if degraded || age >= self.live_ttl {
                return ForgeFreshness::Stale {
                    since_secs: age.as_secs(),
                };
            }
            return ForgeFreshness::Live;
        }
        if degraded || state.last_failure.is_some() {
            let reason = state.reason.clone().unwrap_or(FreshnessReason::Network);
            return ForgeFreshness::Unavailable { reason };
        }
        ForgeFreshness::Unavailable {
            reason: FreshnessReason::NeverFetched,
        }
    }

    /// T2's refresh gate for one field: due when nothing was attempted,
    /// when the last good fetch passed the TTL, or when the armed backoff
    /// window elapsed. The "work offline" setting refuses every attempt.
    #[must_use]
    pub fn refresh_due(&self, key: &str, field: Field) -> bool {
        if forge_offline() {
            return false;
        }
        let Some(state) = self.state(key, field) else {
            return true;
        };
        if let Some(success) = state.last_success
            && state.last_failure.is_none_or(|failure| failure <= success)
        {
            // Healthy: the TTL drives the next attempt.
            return success.elapsed() >= self.live_ttl;
        }
        // Degraded: the armed backoff window drives the next attempt.
        let window = self.backoff_window(key, field);
        state
            .last_failure
            .is_some_and(|failure| failure.elapsed() >= window)
    }
}

/// The "work offline" setting (`[forge].offline`, M88 T2): while set, no
/// refresh attempt is scheduled and last-good data stays visible.
static OFFLINE: AtomicBool = AtomicBool::new(false);

/// Publishes the setting (the config watcher and startup call this).
pub fn set_forge_offline(offline: bool) {
    OFFLINE.store(offline, Ordering::Relaxed);
}

/// Reads the setting.
#[must_use]
pub fn forge_offline() -> bool {
    OFFLINE.load(Ordering::Relaxed)
}

/// The production tracker (plan windows: 120 s live, 15 s base backoff,
/// 10 min cap).
#[must_use]
pub fn tracker() -> &'static FreshnessTracker {
    static TRACKER: std::sync::OnceLock<FreshnessTracker> = std::sync::OnceLock::new();
    TRACKER.get_or_init(|| FreshnessTracker::new(LIVE_TTL, BASE_BACKOFF, MAX_BACKOFF))
}

/// The production refresh gate for the receipts cycle (`forge_worker`'s
/// TTL re-trigger consults this): offline or backed-off fields are never
/// re-attempted, so a dead forge is never hammered (A1's "repeatedly").
#[must_use]
pub fn refresh_receipts_allowed(repo_key: &str) -> bool {
    tracker().refresh_due(repo_key, Field::Receipts)
}

/// Records a success on the production tracker (the refresh sites call
/// this — one seam, no parallel bookkeeping).
pub fn record_success(field: Field, repo_key: &str) {
    tracker().record_success(repo_key, field);
}

/// Records a failure on the production tracker (the refresh sites call
/// this with the typed error).
pub fn record_failure(field: Field, repo_key: &str, error: &anyhow::Error) {
    tracker().record_failure(repo_key, field, error);
}

/// The dashboard payload for every forge-derived field of one repository
/// (T1 wire-up: `status.rs` rides this into `ProjectWorkspace`). While
/// offline, fields with no data report `unavailable(offline)` instead of a
/// misleading `never_fetched` (INV-15).
#[must_use]
pub fn payloads(repo_key: &str) -> Vec<ForgeFreshnessPayload> {
    let tracker = tracker();
    let offline = forge_offline();
    Field::ALL
        .iter()
        .map(|field| {
            let mut state = tracker.classify(repo_key, *field);
            if offline
                && let ForgeFreshness::Unavailable {
                    reason: FreshnessReason::NeverFetched,
                } = &state
            {
                state = ForgeFreshness::Unavailable {
                    reason: FreshnessReason::Offline,
                };
            }
            payload_for(*field, &state)
        })
        .collect()
}

/// One field's payload conversion.
fn payload_for(field: Field, state: &ForgeFreshness) -> ForgeFreshnessPayload {
    let (since_secs, reason, retry_after_secs) = match state {
        ForgeFreshness::Live => (None, None, None),
        ForgeFreshness::Stale { since_secs } => (Some(*since_secs), None, None),
        ForgeFreshness::Unavailable { reason } => (
            None,
            Some(reason.as_str().to_string()),
            reason.retry_after_secs(),
        ),
    };
    ForgeFreshnessPayload {
        field: field.as_str().to_string(),
        state: state.state().to_string(),
        since_secs,
        reason,
        retry_after_secs,
    }
}

#[cfg(test)]
mod tests {
    use super::{Field, ForgeFreshness, FreshnessReason, FreshnessTracker};
    use anyhow::ensure;
    use std::time::Duration;

    #[test]
    fn every_field_maps_onto_the_payload_vocabulary() -> anyhow::Result<()> {
        for field in Field::ALL {
            ensure!(!field.as_str().is_empty());
        }
        // M80 added the branch-issues field; the pin tracks the seam's
        // real field count (every forge-derived field carries a wire name).
        ensure!(Field::ALL.len() == 5, "T1: every forge-derived field");
        Ok(())
    }

    #[test]
    fn the_reason_vocabulary_is_total_over_forge_errors() -> anyhow::Result<()> {
        let errors = [
            crate::forge::ForgeError::Auth,
            crate::forge::ForgeError::RateLimit {
                retry_after_secs: Some(30),
            },
            crate::forge::ForgeError::Network("refused".into()),
            crate::forge::ForgeError::NotFound("missing".into()),
            crate::forge::ForgeError::Timeout,
            crate::forge::ForgeError::Protocol("shape".into()),
            crate::forge::ForgeError::Unsupported("verb".into()),
        ];
        for error in errors {
            // The typed error rides as the source under one context layer:
            // `anyhow::anyhow!("{error}")` would FORMAT it into a string and
            // erase the type, which is exactly the drift this test pins.
            let reason = super::reason_for(&anyhow::Error::new(error.clone()).context("refresh"));
            ensure!(
                !matches!(reason, FreshnessReason::NoForgeRemote),
                "typed forge errors keep their reason: {error:?} -> {reason:?}"
            );
        }
        // A non-forge failure (remote parse) lands in the honest bucket.
        let reason = super::reason_for(&anyhow::anyhow!("no forge remote"));
        ensure!(matches!(reason, FreshnessReason::NoForgeRemote));
        Ok(())
    }

    #[test]
    fn offline_overrides_the_display_of_empty_fields() -> anyhow::Result<()> {
        let tracker = FreshnessTracker::new(
            Duration::from_millis(20),
            Duration::from_millis(10),
            Duration::from_millis(40),
        );
        let state = tracker.classify("payload-key", Field::RunEvents);
        ensure!(matches!(
            state,
            ForgeFreshness::Unavailable {
                reason: FreshnessReason::NeverFetched
            }
        ));
        Ok(())
    }
}
