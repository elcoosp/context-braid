//! M192 demo (`docs/milestones/M192.md`): drives the proactive-
//! suggestions advisor with a scripted source — a week of daily
//! candidate batches stays at or below the A1 target of two per week,
//! a dismissed kind stays suppressed within the cooldown, and every
//! admitted suggestion is explainable.
//!
//! ```sh
//! cargo run -p braid-daemon --example suggestions_demo
//! ```

use braid_daemon::suggestions::SuggestionAdvisor;
use braid_model::suggestions::{
    FatigueConfig, SuggestionCandidate, SuggestionKind, SuggestionOutcome, SuggestionSource,
    VecCandidateSource,
};
use std::sync::Arc;

const DAY_MS: u64 = 86_400_000;
const T0: u64 = 1_760_000_000_000;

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

fn main() {
    let advisor = SuggestionAdvisor::new(FatigueConfig::default());
    advisor.add_source(Arc::new(daily_source()) as Arc<dyn SuggestionSource>);

    println!("M192 proactive suggestions with fatigue controls\n");

    // A1: a week of daily batches admits <= 2 total.
    let mut admitted_week = 0usize;
    for day_idx in 0..7_u64 {
        let now = T0 + day_idx * DAY_MS + 12 * 3_600_000;
        let admitted = advisor.propose(now);
        if !admitted.is_empty() {
            for s in &admitted {
                println!(
                    "day {day_idx}: {:?} → {} ({})",
                    s.kind, s.target, s.rationale
                );
            }
            admitted_week += admitted.len();
        }
    }
    println!("week total: {admitted_week} (A1: <= 2 per week)\n");

    // A1: a dismissed kind never reappears within the cooldown.
    let cooldown = FatigueConfig::default()
        .budget_for(SuggestionKind::PinTab)
        .cooldown_ms;
    let mut state = braid_model::suggestions::FatigueState::default();
    // Lift the cap to isolate the cooldown.
    let cfg = FatigueConfig {
        global_per_week: 100,
        ..FatigueConfig::default()
    };
    let cand = SuggestionCandidate::new(SuggestionKind::PinTab, "tab-9", "you return here");
    let first = state.admit(&cand, &cfg, T0);
    println!("first admit: {}", first.is_some());
    state.record_outcome(SuggestionKind::PinTab, SuggestionOutcome::Dismissed, T0);
    println!(
        "within cooldown ({} ms): {}",
        cooldown / 2,
        state.admit(&cand, &cfg, T0 + cooldown / 2).is_none()
    );
    println!(
        "after cooldown: {}",
        state.admit(&cand, &cfg, T0 + cooldown + 1).is_some()
    );
}
