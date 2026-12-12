//! Integration tests for the M192 proactive-suggestions advisor with
//! fatigue controls (`docs/milestones/M192.md`). Pins the plan's
//! acceptance criteria against the daemon's [`SuggestionAdvisor`]
//! driven by a scripted candidate source, so the fatigue math is
//! deterministic and runs on the platform-independent subset (Linux
//! CI) — the M192 A1 posture.
//!
//! > **A1.** Median users see ≤ 2 suggestions per week in simulation;
//! > dismissed types never reappear within the cooldown.
//! > **A2.** All suggestions are explainable.

use braid_daemon::suggestions::SuggestionAdvisor;
use braid_model::suggestions::{
    FatigueConfig, FatigueState, SuggestionCandidate, SuggestionKind, SuggestionOutcome,
    SuggestionSource, VecCandidateSource,
};
use std::sync::Arc;

const DAY_MS: u64 = 86_400_000;
const T0: u64 = 1_760_000_000_000;

/// A scripted candidate source: one candidate per M192 T2 kind, every
/// call (a realistic sparse, high-value stream — four kinds, once a
/// day).
fn daily_source() -> VecCandidateSource {
    VecCandidateSource::new(vec![
        SuggestionCandidate::new(
            SuggestionKind::PinTab,
            "tab-1",
            "you keep returning to this Claude tab",
        ),
        SuggestionCandidate::new(
            SuggestionKind::ApplyArtifact,
            "art-7",
            "artifact applies cleanly in a fresh worktree",
        ),
        SuggestionCandidate::new(
            SuggestionKind::MuteRepo,
            "repo-noisy",
            "this repo fired 12 alerts you ignored",
        ),
        SuggestionCandidate::new(
            SuggestionKind::EnablePlatform,
            "gemini",
            "Gemini is supported but not enabled",
        ),
    ])
}

/// A1 — "Median users see ≤ 2 suggestions per week in simulation": a
/// week of daily candidate batches (four kinds a day) admits ≤ 2
/// suggestions total, because the global weekly cap is the A1 target.
#[test]
fn a1_median_user_sees_at_most_two_per_week() {
    let advisor = SuggestionAdvisor::new(FatigueConfig::default());
    advisor.add_source(Arc::new(daily_source()) as Arc<dyn SuggestionSource>);

    let mut admitted_week = 0usize;
    for day_idx in 0..7_u64 {
        // Noon each day — a deterministic, sleep-free clock.
        let now = T0 + day_idx * DAY_MS + 12 * 3_600_000;
        admitted_week += advisor.propose(now).len();
    }
    assert!(
        admitted_week <= 2,
        "median user sees <= 2 suggestions per week, got {admitted_week}"
    );
}

/// A1 — "dismissed types never reappear within the cooldown": after a
/// `Dismissed` outcome, the kind is suppressed until the cooldown
/// elapses, then re-admitted (with the global cap lifted to isolate
/// the cooldown path).
#[test]
fn a1_dismissed_types_never_reappear_within_cooldown() {
    // Lift the global cap so only the cooldown path is under test.
    let config = FatigueConfig {
        global_per_week: 100,
        ..FatigueConfig::default()
    };
    let cooldown = config.budget_for(SuggestionKind::PinTab).cooldown_ms;

    let mut state = FatigueState::default();
    let candidate =
        SuggestionCandidate::new(SuggestionKind::PinTab, "tab-1", "you return to this tab");

    // Admit once at T0, then dismiss it.
    assert!(
        state.admit(&candidate, &config, T0).is_some(),
        "first admit succeeds"
    );
    state.record_outcome(SuggestionKind::PinTab, SuggestionOutcome::Dismissed, T0);

    // Within the cooldown → never readmitted (A1).
    assert!(
        state
            .admit(&candidate, &config, T0 + cooldown / 2)
            .is_none(),
        "dismissed kind suppressed within cooldown"
    );
    // Past the cooldown → readmitted (A1: only *within* the cooldown).
    assert!(
        state
            .admit(&candidate, &config, T0 + cooldown + 1)
            .is_some(),
        "kind readmitted after cooldown"
    );
}

/// A2 — "All suggestions are explainable": every admitted
/// [`ProactiveSuggestion`] carries a non-empty rationale.
#[test]
fn a2_all_suggestions_are_explainable() {
    let advisor = SuggestionAdvisor::new(FatigueConfig::default());
    advisor.add_source(Arc::new(daily_source()) as Arc<dyn SuggestionSource>);
    let admitted = advisor.propose(T0);
    assert!(!admitted.is_empty(), "at least one suggestion admitted");
    for s in &admitted {
        assert!(
            !s.rationale.is_empty(),
            "suggestion {:?} is explainable (non-empty rationale)",
            s.kind
        );
    }
}

/// T1 — "per-type budgets (max per day/week), cooldowns,
/// learn-from-dismissals, global off switch": the global off switch
/// suppresses every candidate.
#[test]
fn t1_global_off_switch_suppresses_everything() {
    let advisor = SuggestionAdvisor::new(FatigueConfig::default());
    advisor.add_source(Arc::new(daily_source()) as Arc<dyn SuggestionSource>);
    assert!(!advisor.propose(T0).is_empty(), "admits before the switch");
    advisor.set_global_off(true);
    assert!(
        advisor.propose(T0 + DAY_MS).is_empty(),
        "global off suppresses every candidate"
    );
}

/// T2 — "Initial set: pin suggestions, artifact apply suggestion,
/// mute suggestion ..., enable-platform suggestion": the four kinds are
/// the roadmap's initial set.
#[test]
fn t2_initial_set_covers_the_four_kinds() {
    let kinds = [
        SuggestionKind::PinTab,
        SuggestionKind::ApplyArtifact,
        SuggestionKind::MuteRepo,
        SuggestionKind::EnablePlatform,
    ];
    for k in kinds {
        assert!(!k.as_str().is_empty(), "{} has a wire name", k.as_str());
    }
    // The source's candidates span exactly the four kinds.
    let src = daily_source();
    let emitted: Vec<_> = src.candidates(T0).into_iter().map(|c| c.kind).collect();
    assert_eq!(emitted.len(), 4, "four initial-set kinds");
}

/// T3 — "Track acceptance locally to tune": an `Accepted` outcome is
/// recorded against the kind, and an `Ignored` outcome is recorded
/// separately so the advisor can tune later.
#[test]
fn t3_acceptance_is_tracked_locally() {
    let mut state = FatigueState::default();
    state.record_outcome(SuggestionKind::PinTab, SuggestionOutcome::Accepted, T0);
    state.record_outcome(SuggestionKind::PinTab, SuggestionOutcome::Accepted, T0);
    state.record_outcome(SuggestionKind::MuteRepo, SuggestionOutcome::Ignored, T0);
    assert_eq!(state.accepted_count(SuggestionKind::PinTab), 2);
    assert_eq!(state.ignored_count(SuggestionKind::MuteRepo), 1);
}
