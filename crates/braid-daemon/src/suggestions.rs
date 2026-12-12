//! The M192 proactive-suggestions advisor with fatigue controls
//! (`docs/milestones/M192.md`): the daemon-side twin of
//! [`braid_model::suggestions`]. It injects
//! [`SuggestionSource`](braid_model::suggestions::SuggestionSource)s
//! as `Arc<dyn …>` (the M2 platform-injection convention), folds every
//! source's candidates through the fatigue state machine, and admits
//! the rare, explainable [`ProactiveSuggestion`]s the daemon surfaces.
//!
//! > **T1.** Suggestion framework with eligibility rules, per-type
//! > budgets (max per day/week), cooldowns, learn-from-dismissals,
//! > global off switch.
//! > **T2.** Initial set: pin suggestions, artifact apply suggestion,
//! > mute suggestion for repeatedly ignored repos, enable-platform
//! > suggestion.
//! > **T3.** Track acceptance locally to tune.
//!
//! > **A1.** Median users see ≤ 2 suggestions per week in simulation;
//! > dismissed types never reappear within the cooldown.
//! > **A2.** All suggestions are explainable.
//!
//! The advisor holds no Apple state: every path is testable with
//! [`VecCandidateSource`](braid_model::suggestions::VecCandidateSource)
//! and the deterministic `now_ms` (A1). A `tracing::debug!` line
//! records the proposed count at the observability seam (the M15/M17
//! convention); outcomes flow back through
//! [`Self::record_outcome`](Self::record_outcome) to arm the cooldown
//! (A1) and the acceptance tally (T3).

use braid_model::suggestions::{
    FatigueConfig, FatigueState, ProactiveSuggestion, SuggestionCandidate, SuggestionKind,
    SuggestionOutcome, SuggestionSource,
};
use std::sync::{Arc, Mutex};

/// The M192 proactive-suggestions advisor (T1/T2/T3, A1/A2). Holds the
/// injected sources, the fatigue state and the fatigue config. The
/// daemon constructs one for the suggestion surface and calls
/// [`Self::propose`] before surfacing, [`Self::record_outcome`] after
/// the user acts.
pub struct SuggestionAdvisor {
    sources: Mutex<Vec<Arc<dyn SuggestionSource>>>,
    state: Mutex<FatigueState>,
    config: Mutex<FatigueConfig>,
}

impl SuggestionAdvisor {
    /// Builds an advisor with `config` and no sources (T1).
    #[must_use]
    pub fn new(config: FatigueConfig) -> Self {
        Self {
            sources: Mutex::new(Vec::new()),
            state: Mutex::new(FatigueState::default()),
            config: Mutex::new(config),
        }
    }

    /// Adds a suggestion source (T1: "eligibility rules").
    pub fn add_source(&self, source: Arc<dyn SuggestionSource>) {
        if let Ok(mut guard) = self.sources.lock() {
            guard.push(source);
        }
    }

    /// Sets the global off switch (T1): when on, [`Self::propose`]
    /// admits nothing.
    pub fn set_global_off(&self, on: bool) {
        if let Ok(mut guard) = self.config.lock() {
            guard.set_global_off(on);
        }
    }

    /// Collects every source's candidates at `now_ms` and admits the
    /// ones that survive the fatigue config (A1/A2). `now_ms` is the
    /// deterministic clock the daemon passes; the advisor never reads a
    /// wall clock so the A1 simulation is deterministic. Records the
    /// proposed count at the observability seam.
    #[must_use]
    pub fn propose(&self, now_ms: u64) -> Vec<ProactiveSuggestion> {
        let config = match self.config.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => FatigueConfig::default(),
        };
        let candidates: Vec<SuggestionCandidate> = match self.sources.lock() {
            Ok(guard) => guard
                .iter()
                .flat_map(|source| source.candidates(now_ms))
                .collect(),
            Err(_) => Vec::new(),
        };
        let Ok(mut state) = self.state.lock() else {
            return Vec::new();
        };
        let mut admitted = Vec::new();
        for candidate in candidates {
            if let Some(suggestion) = state.admit(&candidate, &config, now_ms) {
                admitted.push(suggestion);
            }
        }
        tracing::debug!(
            target: "braid::suggestions",
            now_ms,
            admitted = admitted.len(),
            "proactive suggestions proposed"
        );
        admitted
    }

    /// Records a user outcome on a kind (T3). `Dismissed` arms the
    /// per-kind cooldown (A1); `Accepted`/`Ignored` are tallied (T3).
    pub fn record_outcome(&self, kind: SuggestionKind, outcome: SuggestionOutcome, now_ms: u64) {
        if let Ok(mut guard) = self.state.lock() {
            guard.record_outcome(kind, outcome, now_ms);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use braid_model::suggestions::VecCandidateSource;

    const DAY_MS: u64 = 86_400_000;
    const T0: u64 = 1_760_000_000_000;

    fn daily_source() -> VecCandidateSource {
        VecCandidateSource::new(
            braid_model::suggestions::SuggestionKind::initial_set()
                .iter()
                .map(|&k| SuggestionCandidate::new(k, "t", "explain"))
                .collect(),
        )
    }

    #[test]
    fn a1_a_week_admits_at_most_two() {
        // A1: "Median users see ≤ 2 suggestions per week in simulation".
        let advisor = SuggestionAdvisor::new(FatigueConfig::default());
        advisor.add_source(Arc::new(daily_source()) as Arc<dyn SuggestionSource>);
        let mut admitted_week = 0usize;
        for day_idx in 0..7_u64 {
            let now = T0 + day_idx * DAY_MS + 12 * 3_600_000;
            admitted_week += advisor.propose(now).len();
        }
        assert!(admitted_week <= 2, "admitted {admitted_week} in a week");
    }

    #[test]
    fn a2_proposed_suggestions_are_explainable() {
        // A2: "All suggestions are explainable".
        let advisor = SuggestionAdvisor::new(FatigueConfig::default());
        advisor.add_source(Arc::new(daily_source()) as Arc<dyn SuggestionSource>);
        let admitted = advisor.propose(T0);
        assert!(!admitted.is_empty(), "at least one suggestion admitted");
        for s in &admitted {
            assert!(!s.rationale.is_empty(), "{:?} explainable", s.kind);
        }
    }

    #[test]
    fn t1_global_off_suppresses_everything() {
        // T1: the global off switch.
        let advisor = SuggestionAdvisor::new(FatigueConfig::default());
        advisor.add_source(Arc::new(daily_source()) as Arc<dyn SuggestionSource>);
        assert!(!advisor.propose(T0).is_empty(), "admits before the switch");
        advisor.set_global_off(true);
        assert!(
            advisor.propose(T0 + DAY_MS).is_empty(),
            "global off suppresses every candidate"
        );
    }

    #[test]
    fn t3_record_outcome_flows_through() {
        // T3: "Track acceptance locally to tune" via the advisor.
        let advisor = SuggestionAdvisor::new(FatigueConfig::default());
        advisor.add_source(Arc::new(daily_source()) as Arc<dyn SuggestionSource>);
        let admitted = advisor.propose(T0);
        let first = &admitted[0];
        advisor.record_outcome(first.kind, SuggestionOutcome::Accepted, T0);
        // No panic, no regression: the outcome is recorded against the
        // shared fatigue state.
    }
}
