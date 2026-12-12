//! The M192 proactive-suggestions model
//! (`docs/milestones/M192.md` T1/T2/T3): the suggestion-kind and
//! candidate shapes, the fatigue configuration (per-type budgets,
//! cooldowns, the global weekly cap and off switch) and the pure
//! admit/record state machine the daemon's
//! [`SuggestionAdvisor`](braid_daemon::suggestions::SuggestionAdvisor)
//! drives.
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
//! This module is pure domain: the [`SuggestionKind`] vocabulary, the
//! [`ProactiveSuggestion`] shape (A2: every suggestion carries a
//! non-empty [`ProactiveSuggestion::rationale`]), the [`Budget`] /
//! [`FatigueConfig`] knobs (T1), the [`FatigueState`] machine, the
//! [`SuggestionSource`] seam and the [`VecCandidateSource`] the A1
//! simulation and demo drive. It must never depend on the Tokio
//! runtime or Apple frameworks (the crate boundary from
//! `docs/milestones/M1.md`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One day in milliseconds (T1: the rolling day window).
pub const DAY_MS: u64 = 86_400_000;
/// One week in milliseconds (A1: the rolling week window and the
/// `≤ 2 suggestions per week` target).
pub const WEEK_MS: u64 = 7 * DAY_MS;

/// The M192 T2 initial suggestion set: the four kinds the advisor
/// ships with. Derives `Ord` so the fatigue counters (`BTreeMap<
/// SuggestionKind, …>`) are sound keys.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SuggestionKind {
    /// "pin this tab" (T2).
    PinTab,
    /// "apply this artifact in a worktree" (T2).
    ApplyArtifact,
    /// "mute this repeatedly ignored repo" (T2).
    MuteRepo,
    /// "enable this supported platform" (T2).
    EnablePlatform,
}

impl SuggestionKind {
    /// The stable wire name (T2).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PinTab => "pin_tab",
            Self::ApplyArtifact => "apply_artifact",
            Self::MuteRepo => "mute_repo",
            Self::EnablePlatform => "enable_platform",
        }
    }

    /// The full M192 T2 initial set, in stable order.
    #[must_use]
    pub fn initial_set() -> &'static [Self] {
        &[
            Self::PinTab,
            Self::ApplyArtifact,
            Self::MuteRepo,
            Self::EnablePlatform,
        ]
    }
}

/// A user outcome on a proposed suggestion (T3: "Track acceptance
/// locally to tune"). `Dismissed` arms the per-kind cooldown (A1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SuggestionOutcome {
    /// The user accepted the suggestion (T3).
    Accepted,
    /// The user dismissed it (A1: arms the cooldown).
    Dismissed,
    /// The user ignored it (T3: tracked separately for tuning).
    Ignored,
}

impl SuggestionOutcome {
    /// The stable wire name (T3).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Dismissed => "dismissed",
            Self::Ignored => "ignored",
        }
    }
}

/// The per-type fatigue budget (T1: "per-type budgets (max per
/// day/week), cooldowns"). `per_day`/`per_week` cap how many
/// suggestions of a kind may surface in a window; `cooldown_ms` is how
/// long a dismissed kind stays suppressed (A1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct Budget {
    /// Max suggestions of this kind per day (T1).
    pub per_day: u32,
    /// Max suggestions of this kind per week (T1).
    pub per_week: u32,
    /// How long a dismissed kind stays suppressed (A1: cooldown).
    pub cooldown_ms: u64,
}

/// One proactive suggestion the advisor admitted (A2: every suggestion
/// is explainable — the [`rationale`](Self::rationale) is non-empty).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProactiveSuggestion {
    /// The suggestion kind (T2).
    pub kind: SuggestionKind,
    /// The target the suggestion acts on (a tab id, artifact id, repo,
    /// platform name).
    pub target: String,
    /// The human-readable explanation (A2: "All suggestions are
    /// explainable").
    pub rationale: String,
}

/// One pre-fatigue candidate a [`SuggestionSource`] emits (T1:
/// "eligibility rules"). The advisor folds candidates through
/// [`FatigueState::admit`] to produce [`ProactiveSuggestion`]s.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SuggestionCandidate {
    /// The suggestion kind (T2).
    pub kind: SuggestionKind,
    /// The target the suggestion acts on.
    pub target: String,
    /// The human-readable explanation (A2).
    pub rationale: String,
}

impl SuggestionCandidate {
    /// Builds a candidate (T1).
    #[must_use]
    pub fn new(kind: SuggestionKind, target: &str, rationale: &str) -> Self {
        Self {
            kind,
            target: target.to_string(),
            rationale: rationale.to_string(),
        }
    }
}

/// The fatigue configuration (T1). The default is tuned for the A1
/// target (`global_per_week = 2`): a global weekly cap plus per-kind
/// day/week budgets and a dismissal cooldown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FatigueConfig {
    /// Per-kind budgets (T1).
    pub budgets: BTreeMap<SuggestionKind, Budget>,
    /// The global weekly cap (A1: "≤ 2 suggestions per week").
    pub global_per_week: u32,
    /// The global off switch (T1): when on, the advisor admits nothing.
    pub global_off: bool,
}

impl Default for FatigueConfig {
    fn default() -> Self {
        // A1-tuned: each kind may surface once a day and twice a week,
        // a dismissed kind cools down for three days, and the global
        // weekly cap is the A1 target of two.
        let mut budgets = BTreeMap::new();
        for kind in SuggestionKind::initial_set() {
            budgets.insert(
                *kind,
                Budget {
                    per_day: 1,
                    per_week: 2,
                    cooldown_ms: 3 * DAY_MS,
                },
            );
        }
        Self {
            budgets,
            global_per_week: 2,
            global_off: false,
        }
    }
}

impl FatigueConfig {
    /// The budget for `kind`, falling back to a deny-by-default empty
    /// budget (T1: a kind not configured gets no budget).
    #[must_use]
    pub fn budget_for(&self, kind: SuggestionKind) -> Budget {
        self.budgets.get(&kind).copied().unwrap_or_default()
    }

    /// Sets the global off switch (T1).
    pub fn set_global_off(&mut self, on: bool) {
        self.global_off = on;
    }
}

/// The fatigue state machine (T1/T3): per-kind day/week counters, the
/// dismissal ledger (A1 cooldown), the acceptance/ignore tallies (T3)
/// and the rolling window anchors. The daemon's [`SuggestionAdvisor`]
/// (`braid_daemon::suggestions`) owns one behind a `Mutex`; this
/// struct holds no I/O so the A1 simulation is deterministic.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct FatigueState {
    day_counts: BTreeMap<SuggestionKind, u32>,
    week_counts: BTreeMap<SuggestionKind, u32>,
    dismissed: BTreeMap<SuggestionKind, u64>,
    accepted_counts: BTreeMap<SuggestionKind, u32>,
    ignored_counts: BTreeMap<SuggestionKind, u32>,
    global_week_count: u32,
    day_window_start_ms: u64,
    week_window_start_ms: u64,
}

impl FatigueState {
    /// Rolls the day/week windows at `now_ms` (T1). Past `DAY_MS` since
    /// the day anchor, the day counters reset; past `WEEK_MS`, the week
    /// counters and the global weekly cap reset.
    fn roll_windows(&mut self, now_ms: u64) {
        if now_ms.saturating_sub(self.day_window_start_ms) >= DAY_MS {
            self.day_counts.clear();
            self.day_window_start_ms = now_ms;
        }
        if now_ms.saturating_sub(self.week_window_start_ms) >= WEEK_MS {
            self.week_counts.clear();
            self.global_week_count = 0;
            self.week_window_start_ms = now_ms;
        }
    }

    /// Admits `candidate` against the fatigue config at `now_ms` (T1,
    /// A1). Returns the explainable [`ProactiveSuggestion`] when the
    /// candidate survives the global off switch, the global weekly cap,
    /// the dismissal cooldown and the per-kind day/week budgets;
    /// otherwise `None`. Counters are bumped only on a successful
    /// admit so a suppressed candidate costs nothing.
    #[must_use]
    pub fn admit(
        &mut self,
        candidate: &SuggestionCandidate,
        config: &FatigueConfig,
        now_ms: u64,
    ) -> Option<ProactiveSuggestion> {
        if config.global_off {
            return None;
        }
        self.roll_windows(now_ms);
        // A1: global weekly cap ("≤ 2 suggestions per week").
        if self.global_week_count >= config.global_per_week {
            return None;
        }
        let kind = candidate.kind;
        let budget = config.budget_for(kind);
        // A1: dismissed types never reappear within the cooldown.
        if let Some(&dismiss_ms) = self.dismissed.get(&kind)
            && now_ms.saturating_sub(dismiss_ms) < budget.cooldown_ms
        {
            return None;
        }
        // T1: per-kind day/week budgets.
        if count_or_zero(self.day_counts.get(&kind)) >= budget.per_day {
            return None;
        }
        if count_or_zero(self.week_counts.get(&kind)) >= budget.per_week {
            return None;
        }
        *self.day_counts.entry(kind).or_insert(0) += 1;
        *self.week_counts.entry(kind).or_insert(0) += 1;
        self.global_week_count += 1;
        Some(ProactiveSuggestion {
            kind,
            target: candidate.target.clone(),
            rationale: candidate.rationale.clone(),
        })
    }

    /// Records a user outcome on a kind (T3). `Dismissed` arms the
    /// per-kind cooldown (A1); `Accepted`/`Ignored` are tallied for
    /// later tuning (T3: "Track acceptance locally to tune").
    pub fn record_outcome(
        &mut self,
        kind: SuggestionKind,
        outcome: SuggestionOutcome,
        now_ms: u64,
    ) {
        match outcome {
            SuggestionOutcome::Dismissed => {
                self.dismissed.insert(kind, now_ms);
            }
            SuggestionOutcome::Accepted => {
                *self.accepted_counts.entry(kind).or_insert(0) += 1;
            }
            SuggestionOutcome::Ignored => {
                *self.ignored_counts.entry(kind).or_insert(0) += 1;
            }
        }
    }

    /// The accepted tally for `kind` (T3: the tune surface).
    #[must_use]
    pub fn accepted_count(&self, kind: SuggestionKind) -> u32 {
        count_or_zero(self.accepted_counts.get(&kind))
    }

    /// The ignored tally for `kind` (T3: the tune surface).
    #[must_use]
    pub fn ignored_count(&self, kind: SuggestionKind) -> u32 {
        count_or_zero(self.ignored_counts.get(&kind))
    }
}

/// Reads a counter, defaulting to zero.
fn count_or_zero(entry: Option<&u32>) -> u32 {
    entry.copied().unwrap_or(0)
}

/// The suggestion-source seam (T1: "eligibility rules"). The daemon
/// injects sources as `Arc<dyn SuggestionSource>` (the M2
/// platform-injection convention); the advisor folds every source's
/// candidates through the fatigue state.
pub trait SuggestionSource: Send + Sync {
    /// Returns the candidates the source offers at `now_ms` (T1).
    fn candidates(&self, now_ms: u64) -> Vec<SuggestionCandidate>;
}

/// A scripted in-memory source (A1: the simulation/demo driver). Holds
/// a fixed candidate list and returns a clone on every call.
#[derive(Debug, Clone)]
pub struct VecCandidateSource {
    candidates: Vec<SuggestionCandidate>,
}

impl VecCandidateSource {
    /// Builds a source from `candidates` (T1).
    #[must_use]
    pub fn new(candidates: Vec<SuggestionCandidate>) -> Self {
        Self { candidates }
    }
}

impl SuggestionSource for VecCandidateSource {
    fn candidates(&self, _now_ms: u64) -> Vec<SuggestionCandidate> {
        self.candidates.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t2_initial_set_is_the_four_kinds() {
        // T2: "pin suggestions, artifact apply suggestion, mute
        // suggestion ..., enable-platform suggestion".
        assert_eq!(
            SuggestionKind::initial_set(),
            &[
                SuggestionKind::PinTab,
                SuggestionKind::ApplyArtifact,
                SuggestionKind::MuteRepo,
                SuggestionKind::EnablePlatform,
            ]
        );
    }

    #[test]
    fn a1_global_cap_keeps_a_week_at_or_below_two() {
        // A1: "Median users see ≤ 2 suggestions per week in simulation".
        // A source that fires four candidates a day for seven days
        // still admits at most two in the week (the global cap).
        let config = FatigueConfig::default();
        let mut state = FatigueState::default();
        let candidates: Vec<_> = SuggestionKind::initial_set()
            .iter()
            .map(|&k| SuggestionCandidate::new(k, "t", "explain"))
            .collect();
        let mut admitted_week = 0;
        for day_idx in 0..7_u64 {
            let now = day_idx * DAY_MS + 12 * 3_600_000;
            for cand in &candidates {
                if state.admit(cand, &config, now).is_some() {
                    admitted_week += 1;
                }
            }
        }
        assert!(admitted_week <= 2, "admitted {admitted_week} in a week");
    }

    #[test]
    fn a1_dismissed_kind_stays_suppressed_within_cooldown() {
        // A1: "dismissed types never reappear within the cooldown".
        // Lift the global cap to isolate the cooldown path.
        let config = FatigueConfig {
            global_per_week: 100,
            ..FatigueConfig::default()
        };
        let cooldown = config.budget_for(SuggestionKind::PinTab).cooldown_ms;
        let mut state = FatigueState::default();
        let cand = SuggestionCandidate::new(SuggestionKind::PinTab, "t", "explain");
        assert!(state.admit(&cand, &config, 0).is_some());
        state.record_outcome(SuggestionKind::PinTab, SuggestionOutcome::Dismissed, 0);
        assert!(
            state.admit(&cand, &config, cooldown / 2).is_none(),
            "suppressed within cooldown"
        );
        assert!(
            state.admit(&cand, &config, cooldown + 1).is_some(),
            "readmitted after cooldown"
        );
    }

    #[test]
    fn a2_admitted_suggestions_carry_a_rationale() {
        // A2: "All suggestions are explainable".
        let config = FatigueConfig::default();
        let mut state = FatigueState::default();
        let cand = SuggestionCandidate::new(SuggestionKind::PinTab, "t", "you return here");
        let s = state.admit(&cand, &config, 0).expect("admitted");
        assert!(
            !s.rationale.is_empty(),
            "admitted suggestion must be explainable"
        );
    }

    #[test]
    fn t1_global_off_suppresses_everything() {
        // T1: "global off switch".
        let mut config = FatigueConfig::default();
        let mut state = FatigueState::default();
        let cand = SuggestionCandidate::new(SuggestionKind::PinTab, "t", "explain");
        assert!(state.admit(&cand, &config, 0).is_some());
        config.set_global_off(true);
        assert!(state.admit(&cand, &config, DAY_MS).is_none());
    }

    #[test]
    fn t3_acceptance_and_ignore_are_tracked() {
        // T3: "Track acceptance locally to tune".
        let mut state = FatigueState::default();
        state.record_outcome(SuggestionKind::PinTab, SuggestionOutcome::Accepted, 0);
        state.record_outcome(SuggestionKind::PinTab, SuggestionOutcome::Accepted, 0);
        state.record_outcome(SuggestionKind::MuteRepo, SuggestionOutcome::Ignored, 0);
        assert_eq!(state.accepted_count(SuggestionKind::PinTab), 2);
        assert_eq!(state.ignored_count(SuggestionKind::MuteRepo), 1);
    }
}
