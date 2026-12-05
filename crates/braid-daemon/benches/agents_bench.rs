//! M53 T4 — detection-pipeline benches (`docs/milestones/M53.md`): the
//! per-poll cost of one 500-process sweep (snapshot + signature matching +
//! diff) against the ≤ 0.2 % CPU budget. At the adaptive 1 s floor a poll
//! gets ~2 ms of core time; the budget test in `tests/agent_detection.rs`
//! enforces that bound, this bench measures the real curve.

use braid_daemon::agents::{AgentDetectorState, detect_agent_changes};
use braid_model::agent_registry::AgentSignatureRegistry;
use braid_platform::{FakePlatform, ProcessSample, ProcessTable as _};
use criterion::{Criterion, criterion_group, criterion_main};
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn fixture_resolver(cwd: &Path) -> Option<PathBuf> {
    if cwd.starts_with("/repos") {
        Some(cwd.to_path_buf())
    } else {
        None
    }
}

fn samples(total: usize, agents: usize) -> Vec<ProcessSample> {
    (0..total)
        .map(|index| {
            let pid = u32::try_from(1_000 + index).unwrap_or(u32::MAX);
            let exe = if index < agents { "claude" } else { "worker" };
            ProcessSample {
                pid,
                ppid: 1,
                uid: 1_000,
                exe_path: Some(PathBuf::from(format!("/usr/local/bin/{exe}"))),
                args: vec![String::from("--flag"), String::from("value")],
                cwd: Some(PathBuf::from("/repos/demo")),
                tty: Some(String::from("/dev/pts/3")),
            }
        })
        .collect()
}

fn bench_agent_detection(c: &mut Criterion) {
    let mut group = c.benchmark_group("agent_detection");
    let registry = Arc::new(AgentSignatureRegistry::builtin().clone());
    for total in [500usize, 2_000] {
        let samples = samples(total, 20);
        group.bench_function(format!("detect_changes/{total}_samples"), |b| {
            b.iter_batched(
                AgentDetectorState::default,
                |mut state| {
                    detect_agent_changes(
                        &mut state,
                        &samples,
                        &registry,
                        &fixture_resolver,
                        1_000,
                        0,
                    )
                },
                criterion::BatchSize::SmallInput,
            );
        });
    }

    // FakeProcessTable snapshot cost at 500 samples: the fake mirrors the
    // sweep contract (clone-out per poll), bounding the detector's own share
    // of the poll budget.
    let platform = FakePlatform::new();
    platform.processes.set_samples(samples(500, 20));
    group.bench_function("fake_snapshot/500_samples", |b| {
        b.iter(|| platform.processes.snapshot());
    });
    group.finish();
}

criterion_group!(benches, bench_agent_detection);
criterion_main!(benches);
