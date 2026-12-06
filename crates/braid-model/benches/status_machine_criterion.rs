//! Criterion bench for the M38 status machine (`docs/milestones/M38.md`
//! T2): replays the shared test-vector file through the Rust machine — the
//! same replay the daemon performs per tab on every `sync_tabs` burst — so
//! the revalidation path stays inside the M27 perf budget as the spec
//! evolves. Runs with
//! `cargo bench -p braid-model --bench status_machine_criterion`.

use braid_model::status_machine::{
    AttentionKind, CompletionKind, MachineConfig, ObservedKind, ObservedStatus, Source,
    StatusMachineV2, StatusObservation,
};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

/// The shared vector file (the same bytes the TypeScript twin replays).
const VECTORS: &str = include_str!("../../../packages/testkit/src/vectors/agent-status-v2.json");

fn observed(value: &str) -> (ObservedStatus, Option<ObservedKind>) {
    match value {
        "working" => (ObservedStatus::Working, None),
        "needs_attention" => (
            ObservedStatus::NeedsAttention,
            Some(ObservedKind::Attention(AttentionKind::Captcha)),
        ),
        "completed" => (
            ObservedStatus::Completed,
            Some(ObservedKind::Completion(CompletionKind::Artifact)),
        ),
        // The vectors only carry the four statuses above; idle is the rest.
        _ => (ObservedStatus::Idle, None),
    }
}

fn source(value: &str) -> Source {
    match value {
        "dom" => Source::Dom,
        "network" => Source::Network,
        "title" => Source::Title,
        "visibility" => Source::Visibility,
        "reported" => Source::Reported,
        _ => Source::Artifact,
    }
}

/// Builds one machine per vector and replays the full corpus — the daemon
/// runs this shape of work per tab on every `sync_tabs` burst, so one
/// iteration ≈ one full revalidation sweep of the shared spec.
fn replay_all() -> usize {
    let Ok(doc) = serde_json::de::from_str::<serde_json::Value>(VECTORS) else {
        unreachable!("the shared vector file parses");
    };
    let Some(vectors) = doc["vectors"].as_array() else {
        unreachable!("the shared vector file carries a vectors array");
    };
    let mut transitions = 0usize;
    for vector in vectors {
        let Some(events) = vector["events"].as_array() else {
            unreachable!("every vector carries events");
        };
        let mut machine = StatusMachineV2::with_config(MachineConfig::default());
        for event in events {
            let (status, kind) = observed(event["status"].as_str().unwrap_or("idle"));
            let outcome = machine.observe(&StatusObservation {
                at_ms: event["atMs"].as_u64().unwrap_or(0),
                source: source(event["source"].as_str().unwrap_or("dom")),
                status,
                kind,
                turn_id: event
                    .get("turnId")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
                hidden: event.get("hidden").and_then(serde_json::Value::as_bool),
            });
            transitions += usize::from(outcome.changed);
        }
        let tick = vector
            .get("tickAtMs")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or_default();
        machine.tick(black_box(tick));
        black_box(machine.status());
    }
    transitions
}

fn status_machine_replay(c: &mut Criterion) {
    c.bench_function("status_machine_replay_all_vectors", |b| {
        b.iter(|| black_box(replay_all()));
    });
}

criterion_group!(benches, status_machine_replay);
criterion_main!(benches);
