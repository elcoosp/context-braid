//! Criterion benches for the snapshot pipeline (M27 T1,
//! `docs/milestones/M27.md`): the dashboard assembly (the "snapshot rebuild"
//! off-lock path, M11) and the delta diffing between two dashboard payloads
//! (the M8 subscription path). Runs with
//! `cargo bench -p braid-daemon --bench snapshot_criterion`.

use braid_daemon::state::{DashboardInputs, assemble_dashboard};
use braid_daemon::subscription::diff_dashboards;
use braid_model::BraidConfig;
use braid_model::domain::{AgentStatus, ProjectWorkspace, TabContextPayload};
use braid_platform::FakePlatform;
use criterion::{Criterion, criterion_group, criterion_main};
use std::collections::HashMap;
use std::hint::black_box;
use std::path::PathBuf;
use std::sync::Arc;

fn synthetic_tabs(count: usize) -> Vec<TabContextPayload> {
    (0..count)
        .map(|i| TabContextPayload {
            browser: "chrome".into(),
            window_id: i64::try_from(i % 9).unwrap_or(0),
            tab_id: i64::try_from(i).unwrap_or(0),
            opener_tab_id: None,
            incognito: false,
            url: format!("https://chat.example.com/c/task-{i}"),
            title: format!("Build repo-{} — implement feature", i % 25),
            context_snippet: format!("Path: /repos/repo-{} — diff applied", i % 25),
            status: if i % 4 == 0 {
                AgentStatus::Working
            } else {
                AgentStatus::Idle
            },
            is_focused: i == 0,
            window_bounds: None,
            updated_at_ms: 1_760_000_000_000,
            adapter_health: None,
            task: None,
            tty: None,
            branch: None,
            conversation_id: None,
            remote_host: None,
        })
        .collect()
}

fn synthetic_projects(count: usize, drift: usize) -> Vec<ProjectWorkspace> {
    (0..count)
        .map(|i| ProjectWorkspace {
            repo_name: format!("repo-{i}"),
            repo_path: format!("/repos/repo-{i}"),
            git_branch: if i < drift {
                "feature/next".into()
            } else {
                "main".into()
            },
            dirty_files: i % 7,
            favorite_editor: "zed".into(),
            last_commit_sha: format!("{i:040}"),
            last_commit_msg: "synthetic commit".into(),
            last_commit_ts: 1_760_000_000,
            commit_sparkline: vec![1, 2, 3, 4, 5, 6, 7, 8],
            sparkline_png_path: String::new(),
            sparkline_png_path_dark: String::new(),
            repo_url: String::new(),
            recent_prs: Vec::new(),
            main_ci_status: String::new(),
            tabs: Vec::new(),
            has_alert: false,
            muted_until_ms: 0,
            worktree_of: None,
            worktree_branch: None,
            branch_ci: None,
            pull_request: None,
            receipts_stale: false,
            forge_capabilities: None,
            child_repos: Vec::new(),
            forge_freshness: Vec::new(),
            match_details: Vec::new(),
            project: None,
            issue_links: Vec::new(),
            sub_projects: Vec::new(),
        })
        .collect()
}

/// The synthetic scanner: no disk walk, pure list — isolates the assembly
/// cost from the repository scan (the scan is benched separately as
/// `git_status` in `braid-git`).
fn scanner(
    _roots: &[braid_git::discovery::RepoRoot],
    _pinned: &[std::path::PathBuf],
    _auto: &[std::path::PathBuf],
) -> Vec<(String, PathBuf)> {
    (0..25)
        .map(|i| {
            (
                format!("repo-{i}"),
                PathBuf::from(format!("/repos/repo-{i}")),
            )
        })
        .collect()
}

fn inputs_for(tabs: usize) -> DashboardInputs {
    DashboardInputs {
        config: {
            let mut cfg = BraidConfig::default();
            // Point the roots at a scan-friendly temp dir placeholder; the
            // bench-scanner closure below never calls the engine (H-026
            // seam), so the expansion result is only structural.
            cfg.repos.root_dir = std::env::temp_dir().to_string_lossy().into_owned();
            cfg
        },
        repos_root: PathBuf::from("/repos"),
        tabs: synthetic_tabs(tabs),
        history: HashMap::new(),

        recency: braid_model::RepoRecency::default(),
        editor_favorite: "zed".into(),
        muted_until_ms: HashMap::new(),
        receipts_last_visit: HashMap::new(),
        // M71 T3: the project directory rides the input snapshot; the bench
        // measures the snapshot pipeline over the synthetic tabs, so the
        // directory stays empty.
        project_directory: braid_model::projects::ProjectDirectory::new(),
        corrections: braid_model::corrections::CorrectionLayer::new(),
        learned_aliases: braid_model::corrections::LearnedAliases::new(),
        match_embeddings: std::sync::Arc::new(
            braid_daemon::match_embedding::MatchEmbeddingIndex::new(),
        ),
        // M182: tests/benches keep the pre-M182 behaviour (no detection input).
        ci_loop: None,
        now_millis: 1_760_000_000_000,
        platform: FakePlatform::new().handles(),
        roots: Vec::new(),
        pinned: Vec::new(),
        discovery: {
            let fn_ptr = |roots: &[braid_git::discovery::RepoRoot],
                          pinned: &[std::path::PathBuf],
                          auto: &[std::path::PathBuf]|
             -> anyhow::Result<Vec<(String, PathBuf)>> {
                Ok(scanner(roots, pinned, auto))
            };
            Arc::new(fn_ptr) as braid_daemon::state::RepoDiscovery
        },
        auto: None,
    }
}

fn bench_snapshot_pipeline(c: &mut Criterion) {
    let mut group = c.benchmark_group("snapshot");

    for tabs in [10usize, 50] {
        group.bench_function(format!("assemble_dashboard/{tabs}_tabs"), |b| {
            b.iter(|| {
                let inputs = inputs_for(black_box(tabs));
                let built: anyhow::Result<(Vec<_>, Vec<_>)> = assemble_dashboard(inputs);
                black_box(built.is_ok());
            });
        });
    }

    let old = synthetic_projects(50, 0);
    let new = synthetic_projects(50, 8);
    group.bench_function("diff_dashboards/50_projects_8_changed", |b| {
        b.iter(|| black_box(diff_dashboards(black_box(&old), black_box(&new))));
    });

    group.finish();
}

criterion_group!(benches, bench_snapshot_pipeline);
criterion_main!(benches);
