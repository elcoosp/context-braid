//! M43 demo (`docs/milestones/M43.md` T1/T4): replays the shared task test
//! vectors through the Rust task machine and prints the lifecycle
//! transitions, so the long-running coding-agent spec can be inspected
//! without a daemon or a browser.
//!
//! ```sh
//! cargo run -p braid-model --example task_machine_demo
//! ```

use braid_model::task_machine::{TaskMachineV1, TaskObservation, TaskPhase};
use serde_json::Value;

/// The shared vector file — the same bytes both implementations replay.
const VECTORS: &str = include_str!("../../../packages/testkit/src/vectors/agent-task-v1.json");

fn phase(value: &str) -> TaskPhase {
    match value {
        "queued" => TaskPhase::Queued,
        "waiting_review" => TaskPhase::WaitingReview,
        "pr_opened" => TaskPhase::PrOpened,
        "failed" => TaskPhase::Failed,
        // `running` and anything unrecognized: the machine treats unknown
        // phase strings as active work (the demo only prints).
        _ => TaskPhase::Running,
    }
}

fn main() {
    let Ok(doc) = serde_json::de::from_str::<Value>(VECTORS) else {
        eprintln!("the shared task vector file does not parse");
        return;
    };
    let Some(vectors) = doc["vectors"].as_array() else {
        eprintln!("the vector doc carries no vectors array");
        return;
    };
    println!(
        "M43 task machine — {} shared vectors (spec {})",
        vectors.len(),
        doc["meta"]["spec"].as_str().unwrap_or("?")
    );
    for vector in vectors {
        let Some(events) = vector["events"].as_array() else {
            eprintln!(
                "vector {} carries no events array",
                vector["id"].as_str().unwrap_or("?")
            );
            continue;
        };
        let mut machine = TaskMachineV1::new();
        let mut trail: Vec<String> = Vec::new();
        let mut last: Option<String> = None;
        for event in events {
            let outcome = machine.observe(&TaskObservation {
                at_ms: event["atMs"].as_u64().unwrap_or_default(),
                task_id: event["taskId"].as_str().unwrap_or_default().to_string(),
                phase: phase(event["phase"].as_str().unwrap_or("running")),
                pr_url: event["prUrl"].as_str().map(str::to_string),
                repo_ref: event["repoRef"].as_str().map(str::to_string),
            });
            if outcome.changed {
                trail.push(format!(
                    "{}→{}",
                    last.unwrap_or_else(|| "unknown".to_string()),
                    event["phase"].as_str().unwrap_or("running")
                ));
            }
            last = Some(event["phase"].as_str().unwrap_or("running").to_string());
        }
        if let Some(tick_at) = vector["tickAtMs"].as_u64() {
            let outcome = machine.tick(tick_at);
            if outcome.changed {
                trail.push(format!("tick@{tick_at} → unknown"));
            }
        }
        let id = vector["id"].as_str().unwrap_or("?");
        let final_phase = machine.phase().map_or("unknown".to_string(), |phase| {
            format!("{phase:?}").to_lowercase()
        });
        println!("  {id}: {} ⇒ {final_phase}", trail.join(", "));
    }
}
