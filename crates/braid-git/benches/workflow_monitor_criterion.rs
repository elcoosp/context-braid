//! M81 (`docs/milestones/M81.md`): the workflow-monitor hot paths (INV-16)
//! — the run-transition derivation the worker pays per refresh (T1), the
//! adaptive-poll decision, and the payload conversion the notification
//! seam rides. A bench never panics (workspace lints deny
//! `expect`/`panic!`).

use braid_git::forge::ForgeWorkflowRun;
use braid_git::forge_runs::{ForgeRunJob, ci_run_events};
use braid_git::forge_runs::{ci_run_payload, next_poll_delay};
use criterion::{Criterion, criterion_group, criterion_main};
use std::collections::HashMap;

/// A recorded `/actions/runs` page in the shape GitHub answers for a busy
/// branch: nine terminal runs plus one active.
fn runs_document() -> Vec<ForgeWorkflowRun> {
    (0..10)
        .map(|index| ForgeWorkflowRun {
            id: 9000 + index,
            name: "CI".to_string(),
            status: if index == 9 {
                "in_progress".to_string()
            } else {
                "completed".to_string()
            },
            conclusion: if index == 9 {
                String::new()
            } else if index % 3 == 0 {
                "failure".to_string()
            } else {
                "success".to_string()
            },
            html_url: format!("https://gh/runs/{index}"),
        })
        .collect()
}

fn bench_monitor_hot_paths(c: &mut Criterion) {
    let current = runs_document();
    let mut jobs: HashMap<u64, Vec<ForgeRunJob>> = HashMap::new();
    for index in 0..10u64 {
        jobs.insert(
            9000 + index,
            vec![
                ForgeRunJob {
                    name: "lint".to_string(),
                    html_url: format!("https://gh/jobs/{index}/lint"),
                    failed: index % 3 == 0,
                },
                ForgeRunJob {
                    name: "tests".to_string(),
                    html_url: format!("https://gh/jobs/{index}/tests"),
                    failed: false,
                },
            ],
        );
    }
    c.bench_function("m81_run_transition_derivation", |b| {
        // The steady-state refresh: every run already terminal — the
        // derivation must answer empty at the per-refresh cost (INV-14
        // exactly-once stays cheap).
        b.iter(|| ci_run_events(&current, &current, &jobs).is_empty());
    });
    c.bench_function("m81_adaptive_poll_decision", |b| {
        b.iter(|| next_poll_delay(&current) == std::time::Duration::from_secs(60));
    });
    let mut monitor = braid_git::forge_runs::WorkflowMonitor::new();
    let empty_previous: Vec<ForgeWorkflowRun> = Vec::new();
    c.bench_function("m81_payload_conversion", |b| {
        b.iter(|| {
            let events = ci_run_events(&empty_previous, &current, &jobs);
            for event in &events {
                monitor.ingest("bench", "main", &current, &jobs);
                let _ = ci_run_payload(event, "main");
            }
        });
    });
}

criterion_group!(benches, bench_monitor_hot_paths);
criterion_main!(benches);
