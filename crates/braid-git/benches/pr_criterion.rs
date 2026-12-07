//! M76 (`docs/milestones/M76.md`): the PR-awareness pure-path costs — the
//! snapshot→event derivation (T3) and the dashboard payload conversion
//! (T1) — the per-refresh work the forge worker adds to the M75 cycle.
//! A bench never panics (workspace lints deny `expect`/`panic!`).

use braid_git::forge::{ForgePullRequest, PrMergeState, PrReviewDecision, PrState, pr_events};
use braid_git::forge_worker::{pr_event_payloads, pr_payload};
use criterion::{Criterion, criterion_group, criterion_main};

/// A synthetic PR snapshot (the shape the provider builds per refresh).
fn synthetic_pr(
    number: u64,
    reviewers: usize,
    decision: Option<PrReviewDecision>,
) -> ForgePullRequest {
    ForgePullRequest {
        number,
        title: format!("Add PR awareness #{number}"),
        html_url: format!("https://github.com/acme/widgets/pull/{number}"),
        state: if number % 10 == 0 {
            PrState::Merged
        } else {
            PrState::Open
        },
        review_decision: decision,
        requested_reviewers: (0..reviewers)
            .map(|index| format!("reviewer-{index}"))
            .collect(),
        unresolved_comment_threads: Some(3),
        merge_state: PrMergeState::Mergeable,
        labels: vec!["agent".into(), "needs-review".into()],
        head_branch: "feature/x".into(),
    }
}

fn bench_event_derivation(c: &mut Criterion) {
    // 64 watched repos: previous snapshot with 4 reviewers, fresh one with
    // 8 (a realistic review-request wave) and an approval transition.
    let previous: Vec<ForgePullRequest> = (0..64)
        .map(|index| synthetic_pr(index, 4, Some(PrReviewDecision::ChangesRequested)))
        .collect();
    let fresh: Vec<ForgePullRequest> = (0..64)
        .map(|index| synthetic_pr(index, 8, Some(PrReviewDecision::Approved)))
        .collect();
    c.bench_function("pr_events_snapshot_wave", |b| {
        b.iter(|| {
            previous
                .iter()
                .zip(fresh.iter())
                .map(|(previous, fresh)| pr_events(Some(previous), fresh).len())
                .fold(0_usize, |acc, count| acc + count)
        });
    });
    // The steady-state refresh: unchanged snapshots derive nothing.
    c.bench_function("pr_events_steady_state", |b| {
        b.iter(|| {
            fresh
                .iter()
                .map(|pr| pr_events(Some(pr), pr).len())
                .fold(0_usize, |acc, count| acc + count)
        });
    });
}

fn bench_payload_conversion(c: &mut Criterion) {
    let prs: Vec<ForgePullRequest> = (0..64).map(|index| synthetic_pr(index, 4, None)).collect();
    c.bench_function("pr_payload_conversion", |b| {
        b.iter(|| {
            prs.iter()
                .map(|pr| {
                    let payload = pr_payload(pr);
                    payload.title.len() + payload.labels.len()
                })
                .fold(0_usize, |acc, cost| acc + cost)
        });
    });
    let events = prs
        .iter()
        .flat_map(|pr| pr_events(None, pr))
        .collect::<Vec<_>>();
    c.bench_function("pr_event_payloads", |b| {
        b.iter(|| {
            prs.iter()
                .map(|pr| pr_event_payloads(&events, pr).len())
                .fold(0_usize, |acc, count| acc + count)
        });
    });
}

criterion_group!(benches, bench_event_derivation, bench_payload_conversion);
criterion_main!(benches);
