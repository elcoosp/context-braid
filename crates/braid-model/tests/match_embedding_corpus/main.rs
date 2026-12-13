//! The M190 embedding-signal evaluation gate (`docs/milestones/M190.md`).
//!
//! Pins the acceptance criteria:
//!
//! > **A1.** Corpus recall improves ≥ 5 points at equal precision,
//! > otherwise the feature stays disabled by default.
//! > **A2.** Scoring cost < 5 ms per tab.
//!
//! over the labeled corpus in the sibling [`cases`] module (T2: "Evaluate
//! on the labeled corpus (M69); keep only if precision/recall improve
//! without latency cost"), plus the T3 opt-in posture: the signal only
//! exists when the caller attaches the embeddings explicitly — an
//! un-attached [`MatchContext`] scores exactly like the M69 engine.

mod cases;

use braid_model::domain::TabContextPayload;
use braid_model::match_embedding::RepoEmbeddings;
use braid_model::match_v2::{MatchContext, MatchDecision, RepoIntel, match_tab_v2};
use cases::{Case, Expected, Kind, corpus, repos};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Instant;

/// The candidate table the engine scores against (no vocabulary — the
/// vocabulary rides the [`RepoEmbeddings`] channel).
fn candidate_table() -> Vec<(String, PathBuf)> {
    repos()
        .into_iter()
        .map(|(name, path, _)| (name, path))
        .collect()
}

/// The per-repo vocabulary embeddings built from the corpus texts (T1).
fn corpus_embeddings() -> RepoEmbeddings {
    let mut embeddings = RepoEmbeddings::new();
    for (name, _, vocab) in repos() {
        embeddings.insert_repo_text(&name, &vocab);
    }
    embeddings.finalize();
    embeddings
}

/// Scores one case with the given (optional) embedding channel.
fn decide(case: &Case, embeddings: Option<&RepoEmbeddings>, intel: &RepoIntel) -> MatchDecision {
    let repos = candidate_table();
    let inherited: HashMap<(String, i64, i64), String> = HashMap::new();
    let mut ctx = MatchContext::new(&repos, &inherited).intel(intel);
    ctx.embeddings = embeddings;
    match_tab_v2(&case.tab, &ctx)
}

/// The M69 bind decision, if any.
fn bound_repo(decision: &MatchDecision) -> Option<&str> {
    match decision {
        MatchDecision::Bind(outcome) => Some(&outcome.repo),
        _ => None,
    }
}

/// **A1 (keep gate):** corpus recall improves ≥ 5 points at equal
/// precision; otherwise the feature stays disabled by default — this test
/// pins the "keep" branch: with the channel enabled, the weak-lexical
/// cases bind and the lexical binds do not move.
#[test]
fn m190_a1_recall_improves_5_points_at_equal_precision() {
    /// The per-run corpus tally (true/false positives and misses).
    #[derive(Default)]
    struct Tally {
        tp: usize,
        fp: usize,
        misses: usize,
    }
    let cases = corpus();
    let intel = cases::repo_intel();
    let embeddings = corpus_embeddings();
    let mut baseline = Tally::default();
    let mut enabled = Tally::default();
    let mut failures: Vec<String> = Vec::new();

    for case in &cases {
        let baseline_decision = decide(case, None, &intel);
        let enabled_decision = decide(case, Some(&embeddings), &intel);
        match &case.expected {
            Expected::Bind(repo) => {
                // Bindable case: a correct bind is a true positive, a
                // wrong bind a false positive, anything else a miss.
                match bound_repo(&baseline_decision) {
                    Some(bound) if bound == repo.as_str() => baseline.tp += 1,
                    Some(bound) => {
                        baseline.fp += 1;
                        failures.push(format!(
                            "{}: baseline bound {bound}, expected {repo}",
                            case.id
                        ));
                    }
                    None => baseline.misses += 1,
                }
                match bound_repo(&enabled_decision) {
                    Some(bound) if bound == repo.as_str() => {
                        enabled.tp += 1;
                        // T1: the bind explanation names the README topic.
                        let MatchDecision::Bind(bound_outcome) = &enabled_decision else {
                            unreachable!("bound_repo returned Some")
                        };
                        if !bound_outcome
                            .reasons
                            .iter()
                            .any(|reason| reason.starts_with("similar to README topic:"))
                        {
                            failures.push(format!(
                                "{}: enabled bind lacks the README-topic explanation",
                                case.id
                            ));
                        }
                    }
                    Some(bound) => {
                        enabled.fp += 1;
                        failures.push(format!(
                            "{}: enabled bound {bound}, expected {repo}",
                            case.id
                        ));
                    }
                    None => {
                        enabled.misses += 1;
                        failures.push(format!("{}: enabled missed {repo}", case.id));
                    }
                }
            }
            Expected::Unchanged(repo) => {
                // Lexical binds: identical decisions with the channel on.
                match bound_repo(&baseline_decision) {
                    Some(bound) if bound == repo.as_str() => baseline.tp += 1,
                    Some(bound) => {
                        baseline.fp += 1;
                        failures.push(format!(
                            "{}: baseline bound {bound}, expected {repo}",
                            case.id
                        ));
                    }
                    None => {
                        baseline.misses += 1;
                        failures.push(format!("{}: baseline missed lexical bind {repo}", case.id));
                    }
                }
                match bound_repo(&enabled_decision) {
                    Some(bound) if bound == repo.as_str() => enabled.tp += 1,
                    Some(bound) => {
                        enabled.fp += 1;
                        failures.push(format!(
                            "{}: enabled bound {bound}, expected {repo}",
                            case.id
                        ));
                    }
                    None => {
                        enabled.misses += 1;
                        failures.push(format!(
                            "{}: lexical bind regressed with channel on",
                            case.id
                        ));
                    }
                }
            }
            Expected::NotBound(_) => {
                // Purpose-only: binding anything at all is a false
                // positive (the weak signal surfaces, never guesses).
                if let Some(bound) = bound_repo(&baseline_decision) {
                    baseline.fp += 1;
                    failures.push(format!(
                        "{}: baseline bound {bound}, expected none",
                        case.id
                    ));
                } else {
                    baseline.misses += 1;
                }
                if let Some(bound) = bound_repo(&enabled_decision) {
                    enabled.fp += 1;
                    failures.push(format!("{}: enabled bound {bound}, expected none", case.id));
                } else {
                    enabled.misses += 1;
                }
            }
        }
    }

    let bindable = cases
        .iter()
        .filter(|case| matches!(case.expected, Expected::Bind(_) | Expected::Unchanged(_)))
        .count();
    assert!(bindable >= 12, "corpus must carry the bindable cases");
    let precision_of = |t: &Tally| {
        f64::from(u32::try_from(t.tp).unwrap_or(u32::MAX))
            / f64::from(u32::try_from((t.tp + t.fp).max(1)).unwrap_or(u32::MAX))
    };
    // Recall is measured over the bindable cases only (the purpose-only
    // cases are the precision guards — they are not bindable by design).
    let recall_of = |t: &Tally| {
        f64::from(u32::try_from(t.tp).unwrap_or(u32::MAX))
            / f64::from(u32::try_from(bindable).unwrap_or(u32::MAX))
    };
    let baseline_precision = precision_of(&baseline);
    let enabled_precision = precision_of(&enabled);
    let baseline_recall = recall_of(&baseline);
    let enabled_recall = recall_of(&enabled);
    assert!(
        enabled_recall - baseline_recall >= 0.05,
        "M190 A1: recall improved {baseline_recall:.3} → {enabled_recall:.3}, needs ≥ 5 points — {failures:?}"
    );
    assert!(
        enabled_precision >= baseline_precision,
        "M190 A1: precision regressed — baseline {baseline_precision:.3}, enabled {enabled_precision:.3} — {failures:?}"
    );
    assert!(
        failures.is_empty(),
        "M190 A1 corpus failures: {}",
        failures.join("; ")
    );
}

/// **A1 (default gate):** the feature stays disabled by default — an
/// un-attached channel scores exactly like the M69 engine over every
/// corpus case.
#[test]
fn m190_a1_stays_disabled_by_default() {
    let cases = corpus();
    let intel = cases::repo_intel();
    for case in &cases {
        let without = decide(case, None, &intel);
        // The default context attaches no embeddings: the decision is the
        // pure M69 one (asserted structurally — no channel, no bump).
        match &without {
            MatchDecision::Bind(outcome) => {
                assert!(
                    !outcome
                        .reasons
                        .iter()
                        .any(|reason| reason.starts_with("similar to README topic")),
                    "{}: default-off must never carry an embedding reason",
                    case.id
                );
            }
            MatchDecision::Ambiguous(list) => {
                for candidate in list {
                    assert!(
                        !candidate
                            .reasons
                            .iter()
                            .any(|reason| reason.starts_with("similar to README topic")),
                        "{}: default-off must never carry an embedding reason",
                        case.id
                    );
                }
            }
            MatchDecision::Unassigned => {}
        }
    }
    // The config knob defaults off (T3: "Strictly opt-in and local").
    assert!(
        !braid_model::config_v2::MatchingV2::default().embedding_signal,
        "M190 T3: [matching].embedding_signal defaults off"
    );
}

/// **T1 (weak-signal posture):** the contribution is capped below the
/// bind threshold θ — purpose-only evidence surfaces the repo but the
/// decision never binds on the embedding channel alone.
#[test]
fn m190_t1_embedding_signal_stays_below_theta() {
    let cases = corpus();
    let intel = cases::repo_intel();
    let embeddings = corpus_embeddings();
    for case in cases.iter().filter(|case| Kind::PurposeOnly == case.kind) {
        let enabled = decide(case, Some(&embeddings), &intel);
        assert!(
            bound_repo(&enabled).is_none(),
            "{}: embedding-only evidence must not bind (weak signal)",
            case.id
        );
    }
}

/// **A2:** scoring cost < 5 ms per tab. The criterion bench
/// (`benches/match_embedding_criterion.rs`) is the measurement
/// instrument; this smoke pins the order of magnitude (50 repos, 256-dim
/// hashed embeddings) so a quadratic blowup cannot land.
#[test]
fn m190_a2_scoring_cost_smoke() {
    let repos: Vec<(String, PathBuf)> = (0..50)
        .map(|i| {
            (
                format!("repo-{i}"),
                PathBuf::from(format!("/Users/dev/repos/repo-{i}")),
            )
        })
        .collect();
    let mut embeddings = RepoEmbeddings::new();
    for (idx, (name, _)) in repos.iter().enumerate() {
        let mut vocab = String::with_capacity(64 * 16);
        for j in 0..64 {
            let _ = std::write!(vocab, "token{idx}_{j} ");
        }
        embeddings.insert_repo_text(name, &vocab);
    }
    embeddings.finalize();
    let intel = RepoIntel::default();
    let inherited: HashMap<(String, i64, i64), String> = HashMap::new();
    let tab = TabContextPayload {
        browser: "chrome".to_string(),
        window_id: 1,
        tab_id: 1,
        opener_tab_id: None,
        incognito: false,
        url: "https://chat.example.com/c/topic".to_string(),
        title: "planning the monthly reconciliation".to_string(),
        context_snippet: "payments ledger vat statements export".to_string(),
        status: braid_model::domain::AgentStatus::Working,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 1_760_000_000_000,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    };
    let ctx = {
        let mut ctx = MatchContext::new(&repos, &inherited).intel(&intel);
        ctx.embeddings = Some(&embeddings);
        ctx
    };
    let started = Instant::now();
    for _ in 0..10 {
        let _ = black_box_decision(&tab, &ctx);
    }
    let per_tab = started.elapsed().as_secs_f64() * 1000.0 / 10.0;
    // The bench is the instrument; the smoke bound is deliberately
    // generous (50 repos in the per-tab budget) to catch blowups only.
    assert!(
        per_tab < 50.0,
        "M190 A2 smoke: 50-repo scoring took {per_tab:.3} ms/tab, budget order-of-magnitude exceeded"
    );
}

fn black_box_decision(
    tab: &TabContextPayload,
    ctx: &MatchContext<'_, std::collections::hash_map::RandomState>,
) -> MatchDecision {
    match_tab_v2(tab, ctx)
}
