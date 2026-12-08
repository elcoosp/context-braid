//! M81 demo (`docs/milestones/M81.md`): a local HTTP mock stands in for the
//! GitHub API while the real [`WorkflowMonitor`] watches one workflow run
//! across its lifecycle — the adaptive poll cadence (T1), the exactly-once
//! failure transition with the failing job names (A1), and the `ci.failed`
//! payload vocabulary the rules integrate against (T3).
//!
//! Run: `cargo run -p braid-git --example workflow_monitor_demo`

use braid_git::forge::ForgeWorkflowRun;
use braid_git::forge_runs::ForgeRunJob;
use braid_git::forge_runs::{WorkflowMonitor, ci_run_payload, next_poll_delay};
use std::collections::HashMap;

/// The two snapshots one watched branch moves through: active → failed
/// with two failing jobs.
fn active_runs() -> Vec<ForgeWorkflowRun> {
    vec![ForgeWorkflowRun {
        id: 5001,
        name: "CI".to_string(),
        status: "in_progress".to_string(),
        conclusion: String::new(),
        html_url: "https://github.com/o/r/actions/runs/5001".to_string(),
    }]
}

fn failed_runs() -> Vec<ForgeWorkflowRun> {
    vec![ForgeWorkflowRun {
        id: 5001,
        name: "CI".to_string(),
        status: "completed".to_string(),
        conclusion: "failure".to_string(),
        html_url: "https://github.com/o/r/actions/runs/5001".to_string(),
    }]
}

fn jobs() -> HashMap<u64, Vec<ForgeRunJob>> {
    let mut map = HashMap::new();
    map.insert(
        5001,
        vec![
            ForgeRunJob {
                name: "lint".to_string(),
                html_url: "https://github.com/o/r/jobs/1".to_string(),
                failed: true,
            },
            ForgeRunJob {
                name: "tests".to_string(),
                html_url: "https://github.com/o/r/jobs/2".to_string(),
                failed: true,
            },
            ForgeRunJob {
                name: "build".to_string(),
                html_url: "https://github.com/o/r/jobs/3".to_string(),
                failed: false,
            },
        ],
    );
    map
}

fn main() {
    let mut monitor = WorkflowMonitor::new();
    let empty: HashMap<u64, Vec<ForgeRunJob>> = HashMap::new();

    println!(
        "poll delay while the run is active (T1): {:?}",
        next_poll_delay(&active_runs())
    );
    let baseline = monitor.ingest("repo", "feature/x", &active_runs(), &empty);
    println!("first sight (baseline): {} events", baseline.len());

    let events = monitor.ingest("repo", "feature/x", &failed_runs(), &jobs());
    println!(
        "poll delay once quiet (T1): {:?}",
        next_poll_delay(&failed_runs())
    );
    for event in &events {
        let payload = ci_run_payload(event, "feature/x");
        println!(
            "event {} kind={} summary=\"{}\" url={}",
            payload.id, payload.kind, payload.summary, payload.url
        );
        for job in &payload.failing_jobs {
            println!("  failing job: {} ({})", job.name, job.url);
        }
    }
    let repeat = monitor.ingest("repo", "feature/x", &failed_runs(), &jobs());
    println!("re-ingest (INV-14): {} events", repeat.len());
}
