//! M38 A1/T2 — the shared test-vector replay against the Rust machine
//! (`docs/milestones/M38.md`).
//!
//! The plan pins, quoted verbatim from `docs/milestones/M38.md`:
//!
//! - **T2** "Implement the machine once in TypeScript (extension) and once
//!   in Rust (daemon revalidation) from a shared test-vector file"
//! - **A1** "Shared test vectors (≥ 80) pass in both implementations."
//! - **A2** "Network completion can never downgrade `completed` or
//!   `needs_attention`."
//!
//! The vector file (`packages/testkit/src/vectors/agent-status-v2.json`) is
//! the single source of truth; the TypeScript counterpart lives in
//! `packages/extension/tests/unit/status_machine.test.ts` and replays the
//! same file against `packages/extension/src/core/status_machine.ts`.

use braid_model::status_machine::{
    AttentionKind, CompletionKind, MachineConfig, ObservedKind, ObservedStatus, Source,
    StatusMachineV2, StatusObservation, StatusV2,
};
use serde_json::Value;

const VECTORS: &str = include_str!("../../../packages/testkit/src/vectors/agent-status-v2.json");

fn parse_source(value: &str) -> Source {
    match value {
        "dom" => Source::Dom,
        "network" => Source::Network,
        "title" => Source::Title,
        "visibility" => Source::Visibility,
        "reported" => Source::Reported,
        "artifact" => Source::Artifact,
        other => unreachable!("unknown vector source: {other}"),
    }
}

fn parse_observed(value: &str) -> ObservedStatus {
    match value {
        "idle" => ObservedStatus::Idle,
        "working" => ObservedStatus::Working,
        "needs_attention" => ObservedStatus::NeedsAttention,
        "completed" => ObservedStatus::Completed,
        other => unreachable!("unknown observed status: {other}"),
    }
}

fn parse_attention(value: &str) -> AttentionKind {
    match value {
        "captcha" => AttentionKind::Captcha,
        "login" => AttentionKind::Login,
        "rate_limit" => AttentionKind::RateLimit,
        "error" => AttentionKind::Error,
        "approval" => AttentionKind::Approval,
        other => unreachable!("unknown attention kind: {other}"),
    }
}

fn parse_completion(value: &str) -> CompletionKind {
    match value {
        "response" => CompletionKind::Response,
        "artifact" => CompletionKind::Artifact,
        other => unreachable!("unknown completion kind: {other}"),
    }
}

fn vector_events(vector: &Value) -> &Vec<Value> {
    match vector["events"].as_array() {
        Some(events) => events,
        None => unreachable!("every vector carries an events array"),
    }
}

fn vector_id(vector: &Value) -> &str {
    match vector["id"].as_str() {
        Some(id) => id,
        None => unreachable!("every vector carries an id"),
    }
}

fn replay(vector: &Value) -> StatusV2 {
    let mut machine = match vector.get("config") {
        Some(config) => StatusMachineV2::with_config(MachineConfig {
            completed_focus_clear_ms: config
                .get("completedFocusClearMs")
                .and_then(Value::as_u64)
                .unwrap_or(MachineConfig::default().completed_focus_clear_ms),
        }),
        None => StatusMachineV2::new(),
    };
    for event in vector_events(vector) {
        let Some(at_ms) = event["atMs"].as_u64() else {
            unreachable!("every event carries atMs");
        };
        let Some(raw_status) = event["status"].as_str() else {
            unreachable!("every event carries a status");
        };
        let status = parse_observed(raw_status);
        let kind = event
            .get("kind")
            .and_then(Value::as_str)
            .map(|raw| match status {
                ObservedStatus::NeedsAttention => ObservedKind::Attention(parse_attention(raw)),
                ObservedStatus::Completed => ObservedKind::Completion(parse_completion(raw)),
                _ => unreachable!("kind on a non-attention/completed observation"),
            });
        let observation = StatusObservation {
            at_ms,
            source: parse_source(event["source"].as_str().unwrap_or("dom")),
            status,
            kind,
            turn_id: event
                .get("turnId")
                .and_then(Value::as_str)
                .map(str::to_owned),
            hidden: event.get("hidden").and_then(Value::as_bool),
        };
        machine.observe(&observation);
    }
    let tick = match vector.get("tickAtMs").and_then(Value::as_u64) {
        Some(tick) => tick,
        None => vector_events(vector)
            .last()
            .and_then(|event| event["atMs"].as_u64())
            .unwrap_or(0),
    };
    machine.tick(tick);
    machine.status().clone()
}

fn assert_expect(vector_id: &str, final_state: &StatusV2, expect: &Value) {
    let Some(expected_state) = expect["state"].as_str() else {
        unreachable!("every vector pins an expected state");
    };
    let ok = match (expected_state, final_state) {
        ("unknown", StatusV2::Unknown)
        | ("idle", StatusV2::Idle)
        | ("working", StatusV2::Working) => true,
        ("needs_attention", StatusV2::NeedsAttention(kind)) => {
            let expected_kind = expect
                .get("kind")
                .and_then(Value::as_str)
                .map_or(AttentionKind::Error, parse_attention);
            *kind == expected_kind
        }
        ("completed", StatusV2::Completed { kind, turn_id: _ }) => {
            let expected_kind = expect
                .get("kind")
                .and_then(Value::as_str)
                .map_or(CompletionKind::Artifact, parse_completion);
            *kind == expected_kind
        }
        _ => false,
    };
    assert!(
        ok,
        "vector {vector_id} expected {expected_state} (expect: {expect}), got {final_state:?}"
    );
    if let Some(expected_turn) = expect.get("turnId").and_then(Value::as_str) {
        assert_eq!(
            final_state.turn_id().unwrap_or_default(),
            expected_turn,
            "vector {vector_id} expected turnId {expected_turn}"
        );
    }
}

fn vector_doc() -> Value {
    let Ok(doc) = serde_json::de::from_str(VECTORS) else {
        unreachable!("the shared vector file parses");
    };
    doc
}

#[test]
fn shared_test_vectors_pass_in_the_rust_machine() {
    let doc = vector_doc();
    let Some(vectors) = doc["vectors"].as_array() else {
        unreachable!("the vector file carries a vectors array");
    };
    for vector in vectors {
        let id = vector_id(vector).to_owned();
        let final_state = replay(vector);
        assert_expect(&id, &final_state, &vector["expect"]);
    }
}

/// A1 pins the floor: "Shared test vectors (≥ 80) pass in both
/// implementations."
#[test]
fn vector_count_meets_the_a1_floor() {
    let doc = vector_doc();
    let Some(vectors) = doc["vectors"].as_array() else {
        unreachable!("the vector file carries a vectors array");
    };
    let count = vectors.len();
    assert!(
        count >= 80,
        "A1 requires ≥ 80 shared vectors, found {count}"
    );
}

/// A2, named for reviewer plan-fidelity: the network-family vectors that pin
/// "Network completion can never downgrade `completed` or `needs_attention`"
/// must exist in the shared file and pass.
#[test]
fn a2_network_never_downgrades_completed_or_attention() {
    let doc = vector_doc();
    let Some(vectors) = doc["vectors"].as_array() else {
        unreachable!("the vector file carries a vectors array");
    };
    let a2_ids = [
        "a2-network-idle-never-downgrades-completed",
        "a2-network-working-never-clears-completed",
        "a2-network-idle-never-downgrades-attention",
        "a2-network-working-never-downgrades-attention",
        "a2-network-request-end-never-forces-idle",
    ];
    for id in a2_ids {
        let Some(vector) = vectors.iter().find(|v| v["id"].as_str() == Some(id)) else {
            unreachable!("missing A2 vector {id}");
        };
        let final_state = replay(vector);
        assert_expect(id, &final_state, &vector["expect"]);
    }
}
