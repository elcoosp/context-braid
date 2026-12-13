//! Criterion timing bench for the M71 project-group layer
//! (`docs/milestones/M71.md`): directory upsert/membership lookups, the
//! deterministic suggester and the project-alias match channel over a
//! synthetic catalogue. Runs with
//! `cargo bench -p braid-model --bench projects_criterion`.

use braid_model::domain::{AgentStatus, TabContextPayload};
use braid_model::match_v2::{MatchContext, match_tab_v2};
use braid_model::projects::{ProjectDirectory, ProjectGroup, RepoDescriptor, suggest_groups};
use criterion::{Criterion, criterion_group, criterion_main};
use std::collections::HashMap;
use std::hint::black_box;
use std::path::PathBuf;

const REPO_COUNT: usize = 120;

fn synthetic_directory() -> ProjectDirectory {
    let mut directory = ProjectDirectory::new();
    for group_index in 0..12 {
        let repos: Vec<String> = (0..10)
            .map(|member| format!("repo-{}", group_index * 10 + member))
            .collect();
        // A bench never panics (workspace lints deny `expect`): the
        // synthetic groups are valid by construction, so a rejection just
        // skips the leg and the reported membership count shows it.
        if let Ok(group) = ProjectGroup::new(
            &format!("group-{group_index:02}"),
            repos,
            "",
            "",
            vec![format!("alias-{group_index:02}")],
            group_index == 0,
            1_000,
        ) {
            directory.upsert(group).ok();
        }
    }
    directory
}

fn synthetic_tab(idx: usize) -> TabContextPayload {
    TabContextPayload {
        browser: "chrome".into(),
        window_id: 1,
        tab_id: i64::try_from(idx).unwrap_or(0),
        opener_tab_id: None,
        incognito: false,
        url: format!("https://chat.example.com/c/task-{idx}"),
        title: format!(
            "Build repo-{} — alias-{} review",
            idx % REPO_COUNT,
            idx / 10
        ),
        context_snippet: format!(
            "Path: /code/packages/repo-{} diff applied",
            idx % REPO_COUNT
        ),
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

fn bench_directory_ops(c: &mut Criterion) {
    let mut group = c.benchmark_group("m71_projects");
    group.bench_function("upsert_and_membership_over_120_repos", |b| {
        b.iter(|| {
            let directory = synthetic_directory();
            for index in 0..REPO_COUNT {
                let _ = black_box(
                    directory
                        .group_of(black_box(&format!("repo-{index}")))
                        .is_some(),
                );
            }
            let _ = black_box(directory.ref_for(black_box("repo-7")));
            let _ = black_box(directory.binding_for(black_box("repo-99")));
            directory
        });
    });
    group.finish();
}

fn bench_suggester(c: &mut Criterion) {
    let mut group = c.benchmark_group("m71_projects");
    let repos: Vec<RepoDescriptor> = (0..REPO_COUNT)
        .map(|index| RepoDescriptor {
            name: format!("repo-{index}"),
            path: PathBuf::from(format!("/code/acme/packages/repo-{index}")),
            org: Some("acme".to_string()),
        })
        .collect();
    let co_edits: Vec<(String, String, u32)> = (0..REPO_COUNT - 1)
        .map(|index| {
            (
                format!("repo-{index}"),
                format!("repo-{}", index + 1),
                u32::try_from(index % 5).unwrap_or(0) + 1,
            )
        })
        .collect();
    let existing = synthetic_directory();
    group.bench_function("suggest_groups_over_120_repos", |b| {
        b.iter(|| {
            suggest_groups(
                black_box(&repos),
                black_box(&co_edits),
                black_box(&existing),
                0,
            )
        });
    });
    group.finish();
}

fn bench_alias_channel(c: &mut Criterion) {
    let mut group = c.benchmark_group("m71_projects");
    let directory = synthetic_directory();
    let repos: Vec<(String, PathBuf)> = (0..REPO_COUNT)
        .map(|index| {
            (
                format!("repo-{index}"),
                PathBuf::from(format!("/code/repo-{index}")),
            )
        })
        .collect();
    let inherited: HashMap<(String, i64, i64), String> = HashMap::new();
    let ctx = MatchContext::new(&repos, &inherited).projects(&directory);
    group.bench_function("match_tab_with_project_aliases", |b| {
        b.iter(|| match_tab_v2(black_box(&synthetic_tab(77)), black_box(&ctx)));
    });
    group.finish();
}

criterion_group!(
    benches,
    bench_directory_ops,
    bench_suggester,
    bench_alias_channel
);
criterion_main!(benches);
