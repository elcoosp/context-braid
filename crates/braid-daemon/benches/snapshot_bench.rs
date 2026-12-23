//! Snapshot-store benchmark (M11 A1/T3, `docs/milestones/M11.md`): pins the
//! per-request cost of the published-snapshot read path. "dashboard.get
//! p99 < 1 ms with 100 repos" is served by an O(1) `arc-swap` load — this
//! bench measures that load with 100 projects plus the cost of a
//! content-equal recomposition (structural-sharing check). Runs with
//! `cargo test -p braid-daemon --bench snapshot_bench`.

use braid_daemon::snapshot::SnapshotStore;
use braid_model::{AgentStatus, ProjectWorkspace, TabContextPayload};
use std::time::{Duration, Instant};

fn bench_tab(i: i64) -> TabContextPayload {
    TabContextPayload {
        browser: "brave".into(),
        window_id: 1,
        tab_id: i,
        opener_tab_id: None,
        incognito: false,
        url: "https://z.ai".into(),
        title: "bench turn".into(),
        context_snippet: String::new(),
        status: AgentStatus::Idle,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 1,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

fn bench_project(i: usize) -> ProjectWorkspace {
    ProjectWorkspace {
        repo_name: format!("repo-{i:03}"),
        repo_path: format!("/repos/repo-{i:03}"),
        git_branch: "main".into(),
        dirty_files: i % 7,
        favorite_editor: "zed".into(),
        last_commit_sha: "abc123".into(),
        last_commit_msg: "bench commit".into(),
        last_commit_ts: 1_700_000_000,
        commit_sparkline: vec![1, 2, 3, 4, 5, 6, 7],
        sparkline_png_path: String::new(),
        sparkline_png_path_dark: String::new(),
        repo_url: "https://example.com".into(),
        recent_prs: Vec::new(),
        main_ci_status: "passing".into(),
        tabs: vec![bench_tab(i64::try_from(i).unwrap_or(1))],
        has_alert: i.is_multiple_of(5),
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
    }
}

/// Percentile by permille (e.g. 990 = p99): integer math, no float casts.
fn percentile(mut samples: Vec<Duration>, permille: usize) -> Duration {
    samples.sort();
    let index = (samples.len() * permille)
        .div_ceil(1_000)
        .saturating_sub(1)
        .min(samples.len() - 1);
    samples[index]
}

fn main() {
    // A1 path: the per-request snapshot read is an Arc load.
    const LOADS: usize = 10_000;
    let repos: Vec<ProjectWorkspace> = (0..100).map(bench_project).collect();
    let store = SnapshotStore::new(0);
    store.mark_refreshed(1, repos.clone(), Vec::new(), 0);

    let mut load_samples = Vec::with_capacity(LOADS);
    for _ in 0..LOADS {
        let started = Instant::now();
        std::hint::black_box(store.load());
        load_samples.push(started.elapsed());
    }
    let (p50, p99, p999) = (
        percentile(load_samples.clone(), 500),
        percentile(load_samples.clone(), 990),
        percentile(load_samples, 999),
    );
    println!(
        "snapshot.load() × {LOADS} (100 repos): p50 = {p50:?}, p99 = {p99:?}, p99.9 = {p999:?} (M11 A1 budget: p99 < 1 ms)"
    );
    assert!(
        p99 < Duration::from_millis(1),
        "M11 A1: snapshot load p99 must stay under 1 ms (measured {p99:?})"
    );

    // Structural-sharing path: a content-equal recomposition keeps the same
    // payload Arc (one equality check per refresh, never per read).
    let before = store.load();
    let started = Instant::now();
    store.mark_refreshed(2, repos, Vec::new(), 1);
    let publish_unchanged = started.elapsed();

    assert!(
        std::sync::Arc::ptr_eq(&before.projects, &store.load().projects),
        "content-equal recomposition must keep the payload Arc"
    );
    println!(
        "content-equal recomposition (100 repos): {publish_unchanged:?} — payload Arc reused, version unchanged"
    );
}
