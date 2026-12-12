//! The M188 on-device summarization seam
//! (`docs/milestones/M188.md`): the daemon-side twin of
//! [`braid_model::summarize`]. It injects a
//! [`ModelRuntime`](braid_model::summarize::ModelRuntime) as
//! `Arc<dyn …>` (the M2 platform-injection convention), enforces the
//! strict opt-in gate (T1) before any inference runs, and produces a
//! [`SummaryOutput`](braid_model::summarize::SummaryOutput) for the
//! requested [`SummaryKind`](braid_model::summarize::SummaryKind).
//!
//! > **T1.** Model runtime abstraction over Apple's Foundation Models
//! > framework (where available), MLX, and llama.cpp with a small
//! > downloadable model; strict opt-in with model provenance and
//! > checksum.
//! > **T2.** Prompt templates operating on metadata the user approves;
//! > token/time budgets; battery-aware scheduling.
//! > **T3.** Evaluate quality with a regression set; fall back to
//! > heuristics when unavailable.
//!
//! > **A1.** With the feature off, no model files exist and no inference
//! > runs (test).
//! > **A2.** Summaries for the eval set meet a defined quality threshold
//! > and run within 2 s on Apple silicon.
//!
//! The guard holds no Apple state and no model files: the real
//! Foundation/MLX/llama runtime lands behind the same trait after M188,
//! so every summary path here is testable with
//! [`HeuristicRuntime`](braid_model::summarize::HeuristicRuntime) and the
//! deterministic `now_ms` (A1). A closed gate short-circuits to
//! [`SummaryError::FeatureOff`] *before* the runtime is touched (A1: "no
//! inference runs"); a `tracing::debug!` line records the decision at
//! the observability seam (the M15/M17 convention).

use braid_model::summarize::{
    ModelRuntime, SummaryError, SummaryFeatureGate, SummaryOutput, SummaryRequest,
};

/// The M188 summarizer (T1/T2/T3, A1/A2). Holds the injected runtime and
/// the strict opt-in [`SummaryFeatureGate`]. The daemon constructs one
/// per summary source (title/handoff/digest) and calls [`Self::summarize`]
/// only after the user opts in (T1; INV-09: least privilege).
pub struct Summarizer {
    runtime: std::sync::Arc<dyn ModelRuntime>,
    gate: SummaryFeatureGate,
}

impl Summarizer {
    /// Builds a summarizer over `runtime` with the opt-in gate OFF (T1/A1
    /// default). The daemon flips the gate ON only after the user grants
    /// on-device inference.
    #[must_use]
    pub fn new(runtime: std::sync::Arc<dyn ModelRuntime>) -> Self {
        Self {
            runtime,
            gate: SummaryFeatureGate::new(),
        }
    }

    /// The opt-in gate (T1). Lets callers inspect the feature state
    /// without flipping it (A1: the explain/audit surface).
    #[must_use]
    pub fn gate(&self) -> &SummaryFeatureGate {
        &self.gate
    }

    /// Flips the opt-in switch (T1). ON lets inference through; OFF
    /// re-establishes the A1 deny without rebuilding the runtime.
    pub fn set_enabled(&self, on: bool) {
        self.gate.set_enabled(on);
    }

    /// Produces a summary for `request` at the deterministic `now_ms`
    /// (A1/A2). The gate is checked first: a closed gate returns
    /// [`SummaryError::FeatureOff`] and the runtime is never called (A1:
    /// "no inference runs"). `now_ms` is the deterministic clock the
    /// daemon passes (the event's `at_ms`); the guard never reads a wall
    /// clock for the decision. The runtime measures its own `elapsed_ms`.
    ///
    /// # Errors
    ///
    /// Returns [`SummaryError::FeatureOff`] when the gate is closed, or
    /// whatever the runtime returns otherwise (T2: `BudgetExceeded`,
    /// `NoMetadata`, `InvalidRequest`).
    pub fn summarize(
        &self,
        request: &SummaryRequest,
        now_ms: u64,
    ) -> Result<SummaryOutput, SummaryError> {
        if !self.gate.enabled() {
            tracing::debug!(
                target: "braid::summarize",
                now_ms,
                kind = request.kind.as_str(),
                outcome = "feature_off",
                "summarize skipped: opt-in gate closed"
            );
            return Err(SummaryError::FeatureOff);
        }
        let outcome = self.runtime.infer(request);
        tracing::debug!(
            target: "braid::summarize",
            now_ms,
            kind = request.kind.as_str(),
            outcome = %outcome_label(&outcome),
            "summarize decision"
        );
        outcome
    }

    /// The injected runtime's provenance (T1: model id + checksum; A1:
    /// the heuristic reports no on-device model file).
    #[must_use]
    pub fn provenance(&self) -> braid_model::summarize::ModelProvenance {
        self.runtime.provenance()
    }
}

/// Maps an outcome to a stable `tracing` field label (the M15/M17
/// observability convention).
fn outcome_label(outcome: &Result<SummaryOutput, SummaryError>) -> &'static str {
    if outcome.is_ok() { "ok" } else { "err" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use braid_model::summarize::{
        ApprovedMetadata, HeuristicRuntime, ModelSource, SummaryKind, TokenBudget,
    };
    use std::sync::Arc;

    const T0: u64 = 1_760_000_000_000;

    fn request(kind: SummaryKind) -> SummaryRequest {
        SummaryRequest {
            kind,
            metadata: ApprovedMetadata {
                repo: Some("context-braid".to_string()),
                branch: Some("feat/x".to_string()),
                turn_count: 4,
                file_groups: vec!["crates/engine".to_string()],
                failing_tests: Vec::new(),
                session_kind: Some("coding".to_string()),
            },
            token_budget: TokenBudget { max_tokens: 256 },
        }
    }

    #[test]
    fn a1_gate_off_returns_feature_off_without_inference() {
        // A1: "With the feature off, … no inference runs". The guard
        // defaults OFF and short-circuits before the runtime is touched.
        let summarizer = Summarizer::new(Arc::new(HeuristicRuntime::new()));
        assert!(!summarizer.gate().enabled());
        assert_eq!(
            summarizer.summarize(&request(SummaryKind::Title), T0),
            Err(SummaryError::FeatureOff)
        );
        // T1/A1: the heuristic source is reported, never an on-device model.
        assert_eq!(summarizer.provenance().source, ModelSource::Heuristic);
    }

    #[test]
    fn a2_gate_on_produces_a_heuristic_summary_within_budget() {
        // A2: with the gate ON the heuristic produces a summary that meets
        // the quality bar and runs within the 2 s budget.
        let summarizer = Summarizer::new(Arc::new(HeuristicRuntime::new()));
        summarizer.set_enabled(true);
        let out = summarizer
            .summarize(&request(SummaryKind::Title), T0)
            .expect("heuristic title");
        assert_eq!(out.model_source, ModelSource::Heuristic);
        assert!(out.elapsed_ms < 2_000);
        assert!(out.text.contains("context-braid"));
    }
}
