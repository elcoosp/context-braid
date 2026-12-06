//! M38 demo (`docs/milestones/M38.md` T2/T4): replays the shared status
//! test vectors through the Rust machine and prints the transitions, so
//! the spec's behaviour can be inspected without a daemon or a browser.
//!
//! ```sh
//! cargo run -p braid-model --example status_machine_demo
//! ```

use braid_model::status_machine::{
    AttentionKind, CompletionKind, MachineConfig, ObservedKind, ObservedStatus, Source,
    StatusMachineV2, StatusObservation,
};

/// The shared vector file — the same bytes both implementations replay.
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

fn label(status: &braid_model::status_machine::StatusV2) -> String {
    match status {
        braid_model::status_machine::StatusV2::Unknown => "unknown".into(),
        braid_model::status_machine::StatusV2::Idle => "idle".into(),
        braid_model::status_machine::StatusV2::Working => "working".into(),
        braid_model::status_machine::StatusV2::NeedsAttention(kind) => {
            format!("needs_attention({kind:?})")
        }
        braid_model::status_machine::StatusV2::Completed { kind, turn_id } => {
            format!("completed({kind:?}, turn={turn_id:?})")
        }
    }
}

fn drive(vector: &serde_json::Value, machine: &mut StatusMachineV2) {
    let Some(events) = vector["events"].as_array() else {
        unreachable!("every vector carries events");
    };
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
        if outcome.changed {
            println!("  transition → {}", label(&outcome.current));
        }
    }
}

fn main() {
    let Ok(doc) = serde_json::de::from_str::<serde_json::Value>(VECTORS) else {
        unreachable!("the shared vector file parses");
    };
    let Some(vectors) = doc["vectors"].as_array() else {
        unreachable!("the shared vector file carries a vectors array");
    };
    println!(
        "M38 status machine — {} shared vectors (spec {})",
        vectors.len(),
        doc["meta"]["spec"].as_str().unwrap_or("?")
    );

    let Some(showcase) = vectors
        .iter()
        .find(|v| v["id"].as_str() == Some("trace-full-turn-zip"))
    else {
        unreachable!("the showcase vector is part of the shared corpus");
    };
    println!(
        "\nreplaying `{}`: {}",
        showcase["id"].as_str().unwrap_or("?"),
        showcase["why"].as_str().unwrap_or("")
    );
    let mut machine = StatusMachineV2::with_config(MachineConfig::default());
    drive(showcase, &mut machine);

    let mut ok = 0usize;
    let mut failed = 0usize;
    for vector in vectors {
        let config = vector.get("config");
        let mut machine = match config {
            Some(config) => StatusMachineV2::with_config(MachineConfig {
                completed_focus_clear_ms: config
                    .get("completedFocusClearMs")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(5_000),
            }),
            None => StatusMachineV2::with_config(MachineConfig::default()),
        };
        drive(vector, &mut machine);
        let tick = vector
            .get("tickAtMs")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or_default();
        machine.tick(tick);
        let expected = vector["expect"]["state"].as_str().unwrap_or("unknown");
        let actual = label(machine.status());
        if actual.starts_with(expected) {
            ok += 1;
        } else {
            failed += 1;
            println!(
                "  MISMATCH {}: expected {expected}, got {actual}",
                vector["id"].as_str().unwrap_or("?")
            );
        }
    }
    println!("\nreplay: {ok} vectors matched, {failed} mismatched");
}
