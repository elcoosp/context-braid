//! Integration tests for the M188 on-device summarization seam
//! (`docs/milestones/M188.md`). Pins the plan's acceptance criteria
//! against the daemon's [`Summarizer`] driven by the heuristic runtime,
//! so the seam is deterministic and runs on the platform-independent
//! subset (Linux CI) — the M188 posture: the real Foundation/MLX/llama
//! runtime lands behind the same [`ModelRuntime`](braid_model::summarize::ModelRuntime)
//! trait (the M117→M183 contract+fake convention); A1/A2 hold today on
//! the heuristic fallback (T3: "fall back to heuristics when unavailable").
//!
//! > **A1.** With the feature off, no model files exist and no inference
//! > runs (test).
//! > **A2.** Summaries for the eval set meet a defined quality threshold
//! > and run within 2 s on Apple silicon.

use braid_daemon::summarize::Summarizer;
use braid_model::summarize::{
    ApprovedMetadata, HeuristicRuntime, ModelProvenance, ModelRuntime, ModelSource, SummaryError,
    SummaryKind, SummaryOutput, SummaryRequest, TokenBudget,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const T0: u64 = 1_760_000_000_000;

/// A counting runtime wrapper: it delegates to [`HeuristicRuntime`] but
/// records every `infer` call so the A1 test can prove no inference ran
/// while the feature gate was off.
struct CountingRuntime {
    inner: HeuristicRuntime,
    infer_calls: AtomicUsize,
}

impl CountingRuntime {
    fn new() -> Self {
        Self {
            inner: HeuristicRuntime::new(),
            infer_calls: AtomicUsize::new(0),
        }
    }

    fn infer_calls(&self) -> usize {
        self.infer_calls.load(Ordering::Relaxed)
    }
}

impl ModelRuntime for CountingRuntime {
    fn is_available(&self) -> bool {
        self.inner.is_available()
    }

    fn provenance(&self) -> ModelProvenance {
        self.inner.provenance()
    }

    fn infer(&self, request: &SummaryRequest) -> Result<SummaryOutput, SummaryError> {
        self.infer_calls.fetch_add(1, Ordering::Relaxed);
        self.inner.infer(request)
    }
}

/// One eval-set fixture (A2: "Summaries for the eval set meet a defined
/// quality threshold").
fn eval_fixture(idx: usize) -> ApprovedMetadata {
    let repo = match idx % 3 {
        0 => "context-braid",
        1 => "braid-cli",
        _ => "braid-store",
    };
    ApprovedMetadata {
        repo: Some(repo.to_string()),
        branch: Some("feat/summarization".to_string()),
        turn_count: 4 + u32::try_from(idx).unwrap_or(0),
        file_groups: vec!["crates/engine".to_string(), "docs".to_string()],
        failing_tests: if idx.is_multiple_of(2) {
            Vec::new()
        } else {
            vec!["schedule::a1_allow".to_string()]
        },
        session_kind: Some("coding".to_string()),
    }
}

/// A token budget for the fixtures (T2: "token/time budgets"). Generous
/// enough that the heuristic never hits `BudgetExceeded` on the eval set.
fn eval_budget() -> TokenBudget {
    TokenBudget { max_tokens: 256 }
}

/// A1 — "With the feature off, no model files exist and no inference runs
/// (test)": the [`Summarizer`] defaults to the gate OFF (T1: "strict
/// opt-in"), so a summarize call returns [`SummaryError::FeatureOff`] and
/// the runtime's `infer` is never called. The heuristic runtime's
/// provenance is [`ModelSource::Heuristic`] — no on-device model files.
#[test]
fn a1_feature_off_runs_no_inference_and_has_no_model_files() {
    let runtime = Arc::new(CountingRuntime::new());
    // The heuristic runtime is "available" (T3 fallback) but its
    // provenance is heuristic — no on-device model id or checksum.
    assert_eq!(runtime.provenance().source, ModelSource::Heuristic);
    assert!(runtime.is_available());

    let summarizer = Summarizer::new(runtime.clone());
    // A1: the gate defaults OFF (T1 strict opt-in).
    assert!(!summarizer.gate().enabled());

    let request = SummaryRequest {
        kind: SummaryKind::Title,
        metadata: eval_fixture(0),
        token_budget: eval_budget(),
    };
    let outcome = summarizer.summarize(&request, T0);
    assert_eq!(outcome, Err(SummaryError::FeatureOff));
    // A1: "no inference runs" — the runtime was never asked.
    assert_eq!(runtime.infer_calls(), 0);
}

/// A2 — "Summaries for the eval set meet a defined quality threshold and
/// run within 2 s on Apple silicon": with the gate ON (T1 opt-in) the
/// heuristic runtime produces a Title, Handoff and Digest for every
/// fixture that meet the defined quality bars and complete well inside
/// the 2 s budget (the heuristic is local and synchronous — T3 fallback).
#[test]
fn a2_eval_set_meets_quality_threshold_within_budget() {
    let runtime = Arc::new(CountingRuntime::new());
    let summarizer = Summarizer::new(runtime);
    summarizer.set_enabled(true);

    for idx in 0..6 {
        let metadata = eval_fixture(idx);
        for kind in [
            SummaryKind::Title,
            SummaryKind::Handoff,
            SummaryKind::Digest,
        ] {
            let request = SummaryRequest {
                kind,
                metadata: metadata.clone(),
                token_budget: eval_budget(),
            };
            let output = summarizer
                .summarize(&request, T0)
                .unwrap_or_else(|e| panic!("heuristic summary for {kind:?} #{idx}: {e}"));
            assert_quality(&output, kind, &metadata);
            // A2: "run within 2 s" — the heuristic is instant; cap at 2_000 ms.
            assert!(
                output.elapsed_ms < 2_000,
                "{kind:?} #{idx} took {} ms (> 2 s budget)",
                output.elapsed_ms
            );
            // T3: the heuristic source is recorded (no on-device model ran).
            assert_eq!(output.model_source, ModelSource::Heuristic);
        }
    }
}

/// The defined quality threshold (A2): a Title is 3–12 words and mentions
/// the repo; a Handoff covers every file group (or the turn count) and
/// stays within the token budget; a Digest is non-empty and within budget.
fn assert_quality(output: &SummaryOutput, kind: SummaryKind, metadata: &ApprovedMetadata) {
    let words = output.text.split_whitespace().count();
    match kind {
        SummaryKind::Title => {
            assert!(
                (3..=12).contains(&words),
                "title word count {words} outside 3–12: {:?}",
                output.text
            );
            if let Some(repo) = &metadata.repo {
                assert!(
                    output.text.contains(repo.as_str()),
                    "title does not mention the repo {repo:?}: {:?}",
                    output.text
                );
            }
        }
        SummaryKind::Handoff => {
            for group in &metadata.file_groups {
                assert!(
                    output.text.contains(group.as_str()),
                    "handoff missing file group {group:?}: {:?}",
                    output.text
                );
            }
            assert!(
                output.token_estimate <= eval_budget().max_tokens,
                "handoff exceeded the token budget"
            );
        }
        SummaryKind::Digest => {
            assert!(
                output.text.starts_with("Digest"),
                "digest text missing: {:?}",
                output.text
            );
            assert!(
                output.token_estimate <= eval_budget().max_tokens,
                "digest exceeded the token budget"
            );
        }
    }
}

/// T1 — "strict opt-in": the gate is the [`SummaryFeatureGate`] the
/// daemon owns; flipping it ON lets inference through, flipping it OFF
/// re-establishes the A1 deny without rebuilding the runtime.
#[test]
fn t1_opt_in_gate_flips_between_allow_and_feature_off() {
    let runtime = Arc::new(CountingRuntime::new());
    let summarizer = Summarizer::new(runtime.clone());
    let request = SummaryRequest {
        kind: SummaryKind::Title,
        metadata: eval_fixture(1),
        token_budget: eval_budget(),
    };
    // Off → FeatureOff, no inference.
    assert_eq!(
        summarizer.summarize(&request, T0),
        Err(SummaryError::FeatureOff)
    );
    assert_eq!(runtime.infer_calls(), 0);
    // On → inference runs and the heuristic summary comes back.
    summarizer.set_enabled(true);
    assert!(summarizer.summarize(&request, T0).is_ok());
    assert_eq!(runtime.infer_calls(), 1);
    // Off again → FeatureOff, inference count unchanged.
    summarizer.set_enabled(false);
    assert_eq!(
        summarizer.summarize(&request, T0),
        Err(SummaryError::FeatureOff)
    );
    assert_eq!(runtime.infer_calls(), 1);
}
