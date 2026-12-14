//! M153 (`docs/milestones/M153.md`) — the capture planner's hot path
//! (INV-16): the exactly-once per-boundary planning (anchor, commit-link
//! cursor, session cap) runs in memory once per ASP turn signal, so its
//! cost must stay trivial. The fixture snapshots are plain data — no git
//! subprocess rides this bench (the plumbing's own timing lives in
//! `braid-git/benches/cli_capture_criterion.rs`).

use braid_daemon::cli_capture::{CliCaptureState, CliTurnSignal};
use braid_git::cli_capture::{CliTurnSnapshot, CommitRef};
use criterion::{Criterion, criterion_group, criterion_main};
use std::path::PathBuf;

/// One capture-shaped snapshot: `files` changed entries and `commits`
/// agent commits since the base.
fn snapshot(files: usize, commits: usize) -> CliTurnSnapshot {
    CliTurnSnapshot {
        repo: PathBuf::from("/repos/bench"),
        base_sha: "a".repeat(40),
        head_sha: "b".repeat(40),
        patch: vec![0x64; files * 64],
        patch_truncated: false,
        files_changed: files,
        untracked_files: 1,
        commits: (0..commits)
            .map(|index| CommitRef {
                sha: format!("{index:040x}"),
                subject: format!("feat: bench commit {index}"),
            })
            .collect(),
    }
}

/// The signal for one bench session (`session` varies so the planner
/// tracks fresh sessions).
fn signal(session: usize) -> CliTurnSignal {
    CliTurnSignal {
        session_id: format!("bench-session-{session}"),
        agent: "codex-cli".to_string(),
        repo: PathBuf::from("/repos/bench"),
        branch: Some("main".to_string()),
        boundary: true,
        at_ms: 1_000 + u64::try_from(session).unwrap_or(0),
    }
}

fn bench_plan_capture(group: &mut Criterion) {
    let mut group = group.benchmark_group("cli_capture_plan");
    group.throughput(criterion::Throughput::Elements(1));
    let snapshot = snapshot(40, 4);
    group.bench_function("plan_capture_first_boundary", |b| {
        b.iter_batched(
            CliCaptureState::new,
            |mut state| {
                let _ = state.plan_capture(&signal(0), Some(&snapshot), 1_000);
            },
            criterion::BatchSize::SmallInput,
        );
    });
    group.bench_function("plan_capture_repeat_boundary", |b| {
        b.iter_batched(
            || {
                let mut state = CliCaptureState::new();
                let _ = state.plan_capture(&signal(0), Some(&snapshot), 1_000);
                state
            },
            |mut state| {
                let _ = state.plan_capture(&signal(0), Some(&snapshot), 2_000);
            },
            criterion::BatchSize::SmallInput,
        );
    });
    group.finish();
}

criterion_group!(benches, bench_plan_capture);
criterion_main!(benches);
