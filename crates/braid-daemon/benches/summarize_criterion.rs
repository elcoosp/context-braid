//! Criterion bench for the M188 on-device summarization seam
//! (`docs/milestones/M188.md`): the summarize hot path so the gate and
//! the heuristic render stay inside the M27 budget as the request set
//! grows. Runs with `cargo bench -p braid-daemon --bench summarize_criterion`.

use braid_daemon::summarize::Summarizer;
use braid_model::summarize::{
    ApprovedMetadata, HeuristicRuntime, SummaryKind, SummaryRequest, TokenBudget,
};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::sync::Arc;

const T0: u64 = 1_760_000_000_000;

/// The approved-metadata fixture (T2: templates operate on metadata the
/// user approves). Generous enough to exercise every template branch.
fn fixture() -> ApprovedMetadata {
    ApprovedMetadata {
        repo: Some("context-braid".to_string()),
        branch: Some("feat/summarization".to_string()),
        turn_count: 4,
        file_groups: vec!["crates/engine".to_string(), "docs".to_string()],
        failing_tests: vec!["schedule::a1_allow".to_string()],
        session_kind: Some("coding".to_string()),
    }
}

fn bench_summarize_title_heuristic(c: &mut Criterion) {
    // The common path: gate ON, heuristic Title for a fresh request.
    let summarizer = Summarizer::new(Arc::new(HeuristicRuntime::new()));
    summarizer.set_enabled(true);
    let request = SummaryRequest {
        kind: SummaryKind::Title,
        metadata: fixture(),
        token_budget: TokenBudget { max_tokens: 256 },
    };
    c.bench_function("summarize/title_heuristic", |b| {
        b.iter(|| {
            // `.is_ok()` consumes the `#[must_use]` `Result`; the bool is
            // black-boxed so the render is not dead-code eliminated.
            black_box(
                summarizer
                    .summarize(black_box(&request), black_box(T0))
                    .is_ok(),
            );
        });
    });
}

fn bench_summarize_feature_off_short_circuit(c: &mut Criterion) {
    // The A1 short-circuit path: gate OFF → FeatureOff before the runtime
    // is touched (A1: "no inference runs").
    let summarizer = Summarizer::new(Arc::new(HeuristicRuntime::new()));
    // Gate stays OFF (the default).
    let request = SummaryRequest {
        kind: SummaryKind::Digest,
        metadata: fixture(),
        token_budget: TokenBudget { max_tokens: 256 },
    };
    c.bench_function("summarize/feature_off", |b| {
        b.iter(|| {
            // `.is_ok()` consumes the `#[must_use]` `Result` (the A1 path
            // returns `Err(FeatureOff)`, so this is `false`).
            black_box(
                summarizer
                    .summarize(black_box(&request), black_box(T0))
                    .is_ok(),
            );
        });
    });
}

criterion_group!(
    benches,
    bench_summarize_title_heuristic,
    bench_summarize_feature_off_short_circuit
);
criterion_main!(benches);
