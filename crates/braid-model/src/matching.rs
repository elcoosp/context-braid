//! Heuristic matching of a browser tab to a local repository.
//!
//! Since M69 (`docs/milestones/M69.md`) this is a thin compatibility
//! wrapper over the multi-signal engine in [`crate::match_v2`]: bind
//! decisions reduce to the repository name, ambiguous surfaces and
//! below-threshold evidence reduce to `None`. The M0/H-061 regression
//! corpus and the M43 task-hint expectations below stay pinned through
//! the wrapper, so the engine swap cannot drift the legacy callers
//! (`deliver_alert`, the v1 shim and the `braid-core` re-export).

use crate::domain::TabContextPayload;
use crate::match_v2::{MatchContext, MatchDecision};
use std::collections::HashMap;
use std::path::PathBuf;

pub use crate::match_signals::match_tab_by_path;

/// The legacy single-answer matcher. Delegates to [`crate::match_tab_v2`]:
/// the M69 threshold (θ) and ambiguity policies decide what "no match"
/// means (a tab whose evidence is symmetric between two candidates is
/// surfaced as ambiguous by the engine — A1 "ambiguous cases are surfaced,
/// not guessed" — and stays unassigned here).
#[must_use]
pub fn match_tab_to_repo<S: std::hash::BuildHasher>(
    tab: &TabContextPayload,
    repos: &[(String, PathBuf)],
    inherited: &HashMap<(String, i64, i64), String, S>,
) -> Option<String> {
    let ctx = MatchContext::new(repos, inherited);
    match crate::match_v2::match_tab_v2(tab, &ctx) {
        MatchDecision::Bind(outcome) => Some(outcome.repo),
        MatchDecision::Ambiguous(_) | MatchDecision::Unassigned => None,
    }
}

/// The M69 engine unit and pinned-corpus tests (`#[path]` module, same
/// tree as the wrapper).
#[cfg(test)]
#[path = "matching_tests.rs"]
mod tests;
