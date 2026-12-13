//! Criterion timing bench for the M190 vocabulary-embedding signal
//! (`docs/milestones/M190.md` A2: "Scoring cost < 5 ms per tab").
//! Measures the full engine pass over a 50-repository set with the
//! embedding channel attached, plus the raw cosine cost.
//! Runs with `cargo bench -p braid-model --bench match_embedding_criterion`.

use braid_model::domain::{AgentStatus, TabContextPayload};
use braid_model::match_embedding::RepoEmbeddings;
use braid_model::match_v2::{MatchContext, RepoIntel, match_tab_v2};
use criterion::{Criterion, criterion_group, criterion_main};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::hint::black_box;
use std::path::PathBuf;

fn synthetic_tab(idx: usize) -> TabContextPayload {
    TabContextPayload {
        browser: "chrome".into(),
        window_id: i64::try_from(idx % 7).unwrap_or(0),
        tab_id: i64::try_from(idx).unwrap_or(0),
        opener_tab_id: None,
        incognito: false,
        url: format!("https://chat.example.com/c/task-{idx}"),
        title: "planning the monthly reconciliation of customer payments".into(),
        context_snippet: "the invoices module should track vat statements and ledger \
                          exports for the quarterly report"
            .into(),
        status: AgentStatus::Working,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 1_760_000_000_000,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

fn bench_match_embedding(c: &mut Criterion) {
    // 50 repositories, each with a ~64-token vocabulary (the README-head
    // shape the daemon folds), hashed into the 256-bucket embedding.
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
    let tab = synthetic_tab(11);

    let mut group = c.benchmark_group("match_embedding");
    // The raw topical-similarity cost for one candidate (the per-repo
    // term the scorer pays per candidate).
    group.bench_function("similarity/one_candidate", |b| {
        b.iter(|| {
            black_box(embeddings.similarity(
                black_box("repo-11"),
                black_box("the invoices module should track vat statements and ledger exports"),
            ))
        });
    });
    // The A2 instrument: the full M69 engine pass over 50 repositories
    // with the embedding channel attached — the per-tab cost the budget
    // pins (< 5 ms).
    group.bench_function("match_tab_v2/50_repos_with_embeddings", |b| {
        b.iter(|| {
            let ctx = MatchContext::new(black_box(&repos), black_box(&inherited))
                .intel(&intel)
                .embeddings(black_box(&embeddings));
            black_box(match_tab_v2(black_box(&tab), &ctx))
        });
    });
    // The baseline pass (channel off) for the delta comparison.
    group.bench_function("match_tab_v2/50_repos_baseline", |b| {
        b.iter(|| {
            let ctx = MatchContext::new(black_box(&repos), black_box(&inherited)).intel(&intel);
            black_box(match_tab_v2(black_box(&tab), &ctx))
        });
    });
    group.finish();
}

criterion_group!(benches, bench_match_embedding);
criterion_main!(benches);
