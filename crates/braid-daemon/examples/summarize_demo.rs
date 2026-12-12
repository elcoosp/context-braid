//! M188 demo (`docs/milestones/M188.md`): drives the on-device
//! summarization seam with the heuristic runtime — a Title, Handoff and
//! Digest over user-approved metadata with the gate ON; then shows the
//! A1 deny (`FeatureOff`) when the opt-in gate is closed, so no inference
//! runs.
//!
//! ```sh
//! cargo run -p braid-daemon --example summarize_demo
//! ```

use braid_daemon::summarize::Summarizer;
use braid_model::summarize::{
    ApprovedMetadata, HeuristicRuntime, ModelSource, SummaryError, SummaryKind, SummaryRequest,
    TokenBudget,
};
use std::sync::Arc;

const T0: u64 = 1_760_000_000_000;

fn fixture() -> ApprovedMetadata {
    ApprovedMetadata {
        repo: Some("context-braid".to_string()),
        branch: Some("feat/summarization".to_string()),
        turn_count: 4,
        file_groups: vec!["crates/engine".to_string(), "docs".to_string()],
        failing_tests: Vec::new(),
        session_kind: Some("coding".to_string()),
    }
}

fn main() {
    let summarizer = Summarizer::new(Arc::new(HeuristicRuntime::new()));
    // T1: strict opt-in — flip the gate ON after the user grants on-device
    // inference (A1: off by default).
    summarizer.set_enabled(true);

    println!("M188 on-device summarization (heuristic fallback)\n");

    for kind in [
        SummaryKind::Title,
        SummaryKind::Handoff,
        SummaryKind::Digest,
    ] {
        let request = SummaryRequest {
            kind,
            metadata: fixture(),
            token_budget: TokenBudget { max_tokens: 256 },
        };
        match summarizer.summarize(&request, T0) {
            Ok(output) => {
                println!(
                    "{:>7} [{:?}, {} tokens, {} ms]: {}",
                    kind.as_str(),
                    output.model_source,
                    output.token_estimate,
                    output.elapsed_ms,
                    output.text
                );
            }
            Err(error) => println!("{kind:?}: {error}"),
        }
    }

    // T1/A1: the heuristic source is reported — no on-device model file.
    println!(
        "\nprovenance: source={:?} (no on-device model file)",
        summarizer.provenance().source
    );
    assert_eq!(summarizer.provenance().source, ModelSource::Heuristic);

    // A1: closing the opt-in gate short-circuits to FeatureOff before the
    // runtime is touched ("no inference runs").
    summarizer.set_enabled(false);
    let request = SummaryRequest {
        kind: SummaryKind::Title,
        metadata: fixture(),
        token_budget: TokenBudget { max_tokens: 256 },
    };
    match summarizer.summarize(&request, T0) {
        Err(SummaryError::FeatureOff) => {
            println!("\ngate off → FeatureOff (no inference runs — A1)");
        }
        other => println!("\nunexpected: {other:?}"),
    }
}
