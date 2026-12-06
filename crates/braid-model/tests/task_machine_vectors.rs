//! M43 T1 — the shared test-vector replay against the Rust task machine
//! (`docs/milestones/M43.md`).
//!
//! The plan pins, quoted verbatim from `docs/milestones/M43.md`:
//!
//! - **T1** "Extend the state machine with long-running task states and
//!   `task_url`, repo/branch hints and PR links extracted from the page; map
//!   them to local repos through the matcher."
//! - **A1** "A task that completes while the tab is in the background
//!   triggers exactly one notification with the PR link." (The sticky
//!   terminal phases in these vectors are the exactly-once guarantee.)
//! - **A2** "Local repo matching uses the extracted `owner/repo` with
//!   ≥ 95 % accuracy on fixtures."
//!
//! The vector file (`packages/testkit/src/vectors/agent-task-v1.json`) is
//! the single source of truth; the TypeScript counterpart lives in
//! `packages/extension/tests/unit/m43_wave3.test.ts` and replays the same
//! file against `packages/extension/src/core/task_machine.ts`.

use braid_model::task_machine::{TaskMachineV1, TaskObservation, TaskPhase};
use serde_json::Value;

const VECTORS: &str = include_str!("../../../packages/testkit/src/vectors/agent-task-v1.json");

/// `None` is the explicit `unknown` state the decay vectors pin (INV-15).
fn parse_phase(value: &str) -> Option<TaskPhase> {
    match value {
        "queued" => Some(TaskPhase::Queued),
        "running" => Some(TaskPhase::Running),
        "waiting_review" => Some(TaskPhase::WaitingReview),
        "pr_opened" => Some(TaskPhase::PrOpened),
        "failed" => Some(TaskPhase::Failed),
        "unknown" => None,
        other => unreachable!("unknown vector phase: {other}"),
    }
}

fn vector_events(vector: &Value) -> &Vec<Value> {
    vector["events"]
        .as_array()
        .unwrap_or_else(|| unreachable!("every vector carries an events array"))
}

fn vector_id(vector: &Value) -> &str {
    vector["id"]
        .as_str()
        .unwrap_or_else(|| unreachable!("every vector carries an id"))
}

fn optional_str(event: &Value, key: &str) -> Option<String> {
    event[key].as_str().map(str::to_string)
}

/// Replays one vector through a fresh machine and returns it, so each
/// assertion reads the pinned part of the final state.
fn replay(vector: &Value) -> TaskMachineV1 {
    let mut machine = TaskMachineV1::new();
    for event in vector_events(vector) {
        machine.observe(&TaskObservation {
            at_ms: event["atMs"]
                .as_u64()
                .unwrap_or_else(|| unreachable!("every event carries atMs")),
            task_id: event["taskId"]
                .as_str()
                .unwrap_or_else(|| unreachable!("every event carries taskId"))
                .to_string(),
            phase: parse_phase(event["phase"].as_str().unwrap_or("running"))
                .unwrap_or_else(|| unreachable!("an event phase is never unknown")),
            pr_url: optional_str(event, "prUrl"),
            repo_ref: optional_str(event, "repoRef"),
        });
    }
    if let Some(tick_at) = vector["tickAtMs"].as_u64() {
        machine.tick(tick_at);
    }
    machine
}

#[test]
fn shared_task_vectors_pass_in_the_rust_implementation() {
    let doc: Value = serde_json::de::from_str(VECTORS)
        .unwrap_or_else(|error| unreachable!("the shared vector file parses: {error}"));
    let vectors = doc["vectors"]
        .as_array()
        .unwrap_or_else(|| unreachable!("the vector doc carries a vectors array"));
    assert!(
        vectors.len() >= 16,
        "M43 pins the shared task-vector corpus at >= 16 vectors, got {}",
        vectors.len()
    );
    assert_eq!(
        vectors.len(),
        usize::try_from(doc["meta"]["count"].as_u64().unwrap_or_default()).unwrap_or_default(),
        "meta.count must match the corpus"
    );
    assert_eq!(
        doc["meta"]["spec"].as_str(),
        Some("context-braid/task-machine-v1"),
        "the vector doc is the M43 spec"
    );
    for vector in vectors {
        let expected = &vector["expect"];
        let machine = replay(vector);
        let expected_phase = expected["phase"].as_str().and_then(parse_phase);
        assert_eq!(
            machine.phase(),
            expected_phase,
            "vector {} ({}) — expected {:?}",
            vector_id(vector),
            vector["why"].as_str().unwrap_or(""),
            expected_phase
        );
        if let Some(expected_task_id) = expected["taskId"].as_str() {
            assert_eq!(
                machine.task_id(),
                Some(expected_task_id),
                "vector {}: the task id survives the lifecycle",
                vector_id(vector)
            );
        }
        if let Some(expected_pr) = expected["prUrl"].as_str() {
            assert_eq!(
                machine.pr_url(),
                Some(expected_pr),
                "vector {}: the PR deep link rides on the state (M43 A1)",
                vector_id(vector)
            );
        }
        if let Some(expected_repo) = expected["repoRef"].as_str() {
            assert_eq!(
                machine.repo_ref(),
                Some(expected_repo),
                "vector {}: the owner/repo hint rides on the state (M43 A2)",
                vector_id(vector)
            );
        }
    }
}
