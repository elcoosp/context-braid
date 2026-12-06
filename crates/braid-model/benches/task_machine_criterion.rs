//! Criterion bench for the M43 task machine (`docs/milestones/M43.md` T1):
//! replays the shared task-vector file through the Rust machine — the same
//! replay the daemon performs per coding-agent tab on every `sync_tabs`
//! burst — so the revalidation path stays inside the M27 perf budget as the
//! spec evolves. Runs with
//! `cargo bench -p braid-model --bench task_machine_criterion`.

use braid_model::task_machine::{TaskMachineV1, TaskObservation, TaskPhase};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

/// The shared vector file (the same bytes the TypeScript twin replays).
const VECTORS: &str = include_str!("../../../packages/testkit/src/vectors/agent-task-v1.json");

fn phase(value: &str) -> TaskPhase {
    match value {
        "queued" => TaskPhase::Queued,
        "running" => TaskPhase::Running,
        "waiting_review" => TaskPhase::WaitingReview,
        "pr_opened" => TaskPhase::PrOpened,
        _ => TaskPhase::Failed,
    }
}

/// Builds one machine per vector and replays the full corpus — the daemon
/// runs this shape of work per task tab on every `sync_tabs` burst, so one
/// iteration ≈ one full revalidation sweep of the shared spec.
fn replay_all() -> usize {
    let Ok(doc) = serde_json::de::from_str::<serde_json::Value>(VECTORS) else {
        unreachable!("the shared vector file parses");
    };
    let Some(vectors) = doc["vectors"].as_array() else {
        unreachable!("the vector doc carries a vectors array");
    };
    let mut transitions = 0;
    for vector in vectors {
        let mut machine = TaskMachineV1::new();
        let Some(events) = vector["events"].as_array() else {
            unreachable!("every vector carries an events array");
        };
        for event in events {
            let outcome = machine.observe(&TaskObservation {
                at_ms: event["atMs"].as_u64().unwrap_or(0),
                task_id: event["taskId"].as_str().unwrap_or_default().to_string(),
                phase: phase(event["phase"].as_str().unwrap_or("running")),
                pr_url: event["prUrl"].as_str().map(str::to_owned),
                repo_ref: event["repoRef"].as_str().map(str::to_owned),
            });
            transitions += usize::from(outcome.changed);
        }
        let tick = vector
            .get("tickAtMs")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or_default();
        machine.tick(black_box(tick));
        black_box(machine.phase());
    }
    transitions
}

fn task_machine_replay(c: &mut Criterion) {
    c.bench_function("task_machine_replay_all_vectors", |b| {
        b.iter(|| black_box(replay_all()));
    });
}

criterion_group!(benches, task_machine_replay);
criterion_main!(benches);
