//! Criterion timing bench for the tab→repo matching engine (M27 T1,
//! `docs/milestones/M27.md`: "Add criterion benches for matcher, snapshot
//! rebuild, delta diffing, codec, git status on synthetic repos").
//! Runs with `cargo bench -p braid-model --bench matcher_criterion`.

use braid_model::domain::{AgentStatus, TabContextPayload};
use braid_model::match_tab_to_repo;
use braid_model::match_v2::{MatchContext, RepoIntel, RepoRecency, match_tab_v2};
use criterion::{Criterion, criterion_group, criterion_main};
use std::collections::HashMap;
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
        title: format!("Build repo-{} — implement matching", idx % 50),
        context_snippet: format!("Path: /Users/dev/repos/repo-{} diff applied", idx % 50),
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

fn bench_matcher(c: &mut Criterion) {
    let repos: Vec<(String, PathBuf)> = (0..50)
        .map(|i| {
            (
                format!("repo-{i}"),
                PathBuf::from(format!("/Users/dev/repos/repo-{i}")),
            )
        })
        .collect();
    let inherited: HashMap<(String, i64, i64), String> = HashMap::new();
    let tab = synthetic_tab(11);

    let mut group = c.benchmark_group("matcher");
    group.bench_function("match_tab_to_repo/50_repos", |b| {
        b.iter(|| {
            black_box(match_tab_to_repo(
                black_box(&tab),
                black_box(&repos),
                black_box(&inherited),
            ))
        });
    });
    // M69 T1 (`docs/milestones/M69.md`): the multi-signal engine over the
    // same 50-repo corpus — the dashboard assembly calls this per tab.
    group.bench_function("match_tab_v2/50_repos", |b| {
        let recency = RepoRecency {
            now_ms: 1_760_000_000_000,
            last_activity_ms: repos
                .iter()
                .take(10)
                .map(|(name, _)| (name.clone(), 1_760_000_000_000 - 3_600_000))
                .collect(),
        };
        let intel = RepoIntel::default();
        let ctx = MatchContext::new(&repos, &inherited)
            .recency(&recency)
            .intel(&intel);
        b.iter(|| black_box(match_tab_v2(black_box(&tab), black_box(&ctx))));
    });
    group.finish();
}

criterion_group!(benches, bench_matcher);
criterion_main!(benches);
