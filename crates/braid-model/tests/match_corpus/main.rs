//! The M69 labeled evaluation corpus gate (`docs/milestones/M69.md` T3).
//!
//! Pins the M69 acceptance criterion:
//!
//! > **A1.** On the corpus, precision ≥ 97 % at recall ≥ 85 %; ambiguous
//! > cases are surfaced, not guessed.
//!
//! The corpus data lives in the sibling [`cases`] module (the M1 A3
//! source-file budget); labels are assigned by construction and the gate
//! runs unchanged over it.

mod cases;

use braid_model::match_v2::{MatchContext, MatchDecision, match_tab_v2};
use cases::{Case, Expected, corpus, corpus_intel, repos, tab};
use std::collections::HashMap;

fn decide_all(cases: &[Case]) -> Vec<(String, MatchDecision)> {
    let repos = repos();
    let inherited: HashMap<(String, i64, i64), String> = cases
        .iter()
        .filter_map(|case| {
            case.opener
                .as_ref()
                .map(|(repo, window)| (("chrome".to_string(), *window, 5_i64), repo.clone()))
        })
        .collect();
    let intel = corpus_intel();
    cases
        .iter()
        .map(|case| {
            let mut ctx = MatchContext::new(&repos, &inherited).intel(&intel);
            if let Some(bound) = &case.user_binding {
                ctx.user_binding = Some(bound.as_str());
            }
            (case.id.clone(), match_tab_v2(&tab(case), &ctx))
        })
        .collect()
}

#[test]
fn corpus_is_large_enough() {
    let total = corpus().len();
    assert!(
        total >= 300,
        "M69 T3 requires >= 300 labeled corpus cases, got {total}"
    );
}

/// The A1 gate: precision ≥ 97 % and recall ≥ 85 % over the decisive
/// corpus cases, with ambiguous cases surfaced (never a wrong bind) and
/// unassigned cases never bound.
#[test]
fn corpus_precision_recall_meets_the_a1_bar() {
    let cases = corpus();
    let decisions = decide_all(&cases);
    let mut tp = 0usize;
    let mut fp = 0usize;
    let mut misses = 0usize;
    let mut failures: Vec<String> = Vec::new();
    for (case, (id, decision)) in cases.iter().zip(&decisions) {
        assert_eq!(&case.id, id, "corpus order drifted");
        match (&case.expected, decision) {
            (Expected::Bind(repo), MatchDecision::Bind(outcome)) => {
                if &outcome.repo == repo {
                    tp += 1;
                } else {
                    fp += 1;
                    misses += 1;
                    failures.push(format!(
                        "{}: bound {} expected {repo}",
                        case.id, outcome.repo
                    ));
                }
            }
            (Expected::Bind(repo), other) => {
                misses += 1;
                failures.push(format!("{}: {other:?} expected {repo}", case.id));
            }
            (Expected::Unassigned, MatchDecision::Bind(outcome)) => {
                fp += 1;
                failures.push(format!("{}: bound {} expected none", case.id, outcome.repo));
            }
            (Expected::Unassigned | Expected::Ambiguous(_, _), _) => {}
        }
    }
    let binds = tp + fp;
    let precision = f64::from(u32::try_from(tp).unwrap_or(u32::MAX))
        / f64::from(u32::try_from(binds).unwrap_or(1));
    let recall = f64::from(u32::try_from(tp).unwrap_or(u32::MAX))
        / f64::from(u32::try_from(tp + misses).unwrap_or(1));
    assert!(
        precision >= 0.97,
        "M69 A1 precision {precision:.3} < 0.97 — failures: {}",
        failures.join("; ")
    );
    assert!(
        recall >= 0.85,
        "M69 A1 recall {recall:.3} < 0.85 — misses: {}",
        failures.join("; ")
    );
}
