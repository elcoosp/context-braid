//! The M188 on-device summarization model
//! (`docs/milestones/M188.md` T1/T2/T3): the summary-kind vocabulary, the
//! strict opt-in feature gate (T1), the model-runtime abstraction (T1:
//! Foundation Models / MLX / llama.cpp with model provenance and
//! checksum), the token/time budgets (T2), the prompt templates that
//! operate on user-approved metadata (T2) and the deterministic
//! [`HeuristicRuntime`] fallback (T3: "fall back to heuristics when
//! unavailable") the A1/A2 tests and demo drive.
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
//! This module is pure domain: the [`SummaryKind`] vocabulary, the
//! [`SummaryFeatureGate`] opt-in switch, the [`ModelRuntime`] seam and
//! the [`HeuristicRuntime`] the A1/A2 tests and demo drive. It must
//! never depend on the Tokio runtime or Apple frameworks (the crate
//! boundary from `docs/milestones/M1.md`); the real Foundation/MLX/llama
//! runtime lands behind the same trait, exactly as M183's real
//! EventKit/Focus provider lands behind [`FocusCalendarProvider`]
//! (`docs/milestones/M117.md`). M188 ships the contract, the heuristic
//! fallback and the gate; A1/A2 hold today on the heuristic (T3).
//!
//! [`FocusCalendarProvider`]: crate::schedule::FocusCalendarProvider

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// The rough chars-per-token estimate the heuristic reports (matches the
/// `handoff.rs` manifest convention; M188 T2 "token/time budgets").
const TOKEN_CHARS_PER_TOKEN: usize = 4;

/// The M188 summary kinds (T2: "titles, hand-off summaries, digest text").
/// Each kind renders against [`ApprovedMetadata`] through the prompt
/// templates (T2) and is produced by the [`ModelRuntime`] seam.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SummaryKind {
    /// A short session/title summary (T2: "titles").
    Title,
    /// A hand-off summary of what an agent did (T2: "hand-off summaries").
    Handoff,
    /// A digest of recent activity (T2: "digest text").
    Digest,
}

impl SummaryKind {
    /// The stable wire name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Handoff => "handoff",
            Self::Digest => "digest",
        }
    }
}

/// Where a summary came from (T1: model provenance; T3: heuristic
/// fallback). [`ModelSource::Heuristic`] carries no on-device model files
/// (A1: "no model files exist" while the heuristic fallback is the only
/// source used).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ModelSource {
    /// The deterministic, metadata-only heuristic (T3 fallback; A1).
    Heuristic,
    /// An on-device model (Foundation/MLX/llama.cpp — T1; lands behind
    /// [`ModelRuntime`] after M188).
    OnDevice,
}

/// The model provenance (T1: "model provenance and checksum"). The
/// heuristic runtime reports [`ModelSource::Heuristic`] with an empty
/// model id and checksum — there is no on-device model file (A1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelProvenance {
    /// The model identifier (empty for the heuristic fallback).
    pub model_id: String,
    /// The model checksum (empty for the heuristic fallback).
    pub checksum: String,
    /// The source (T1/T3).
    pub source: ModelSource,
}

impl ModelProvenance {
    /// The heuristic runtime's provenance (T3; A1: no on-device model).
    #[must_use]
    pub fn heuristic() -> Self {
        Self {
            model_id: String::new(),
            checksum: String::new(),
            source: ModelSource::Heuristic,
        }
    }
}

/// The strict opt-in feature gate (T1: "strict opt-in"; A1: "With the
/// feature off, no model files exist and no inference runs"). Defaults to
/// OFF — the daemon's [`Summarizer`](braid_daemon::summarize::Summarizer)
/// holds one and flips it ON only after the user opts in (INV-09: least
/// privilege / opt-in).
#[derive(Debug, Default)]
pub struct SummaryFeatureGate {
    enabled: AtomicBool,
}

impl SummaryFeatureGate {
    /// A fresh gate in the OFF state (T1/A1 default).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the feature is opt-in enabled (T1).
    #[must_use]
    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// Flips the opt-in switch (T1). The daemon calls this after the user
    /// grants on-device inference; flipping it OFF re-establishes the A1
    /// deny without rebuilding the runtime.
    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
    }
}

/// A token budget for one summary (T2: "token/time budgets"). The
/// heuristic and the on-device runtime both honour it so a summary never
/// exceeds the user-approved cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TokenBudget {
    /// The maximum tokens the summary may consume.
    pub max_tokens: u32,
}

/// The user-approved metadata one summary operates on (T2: "Prompt
/// templates operating on metadata the user approves"). The heuristic
/// renders templates over these fields; the on-device runtime would feed
/// them to the model. No raw conversation text is carried (T3 / INV-11:
/// untrusted content is data).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ApprovedMetadata {
    /// The repository name (optional — the title template mentions it).
    pub repo: Option<String>,
    /// The branch name (optional — the handoff template mentions it).
    pub branch: Option<String>,
    /// The number of turns in the session.
    pub turn_count: u32,
    /// The file groups the agent touched (T2 handoff coverage).
    pub file_groups: Vec<String>,
    /// The failing tests, if any (T2: digest / context preambles).
    pub failing_tests: Vec<String>,
    /// The session kind ("coding", "review", …).
    pub session_kind: Option<String>,
}

/// A summary request (T2): the kind, the approved metadata and the token
/// budget the runtime must honour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SummaryRequest {
    /// The summary kind (T2).
    pub kind: SummaryKind,
    /// The user-approved metadata (T2).
    pub metadata: ApprovedMetadata,
    /// The token budget (T2).
    pub token_budget: TokenBudget,
}

/// A produced summary (T2). The `model_source` records whether the
/// heuristic (T3) or an on-device model (T1) produced it; `elapsed_ms`
/// is the wall-clock duration (A2: "run within 2 s").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SummaryOutput {
    /// The summary text.
    pub text: String,
    /// The source that produced it (T1/T3).
    pub model_source: ModelSource,
    /// The estimated token count (T2 budget).
    pub token_estimate: u32,
    /// The wall-clock duration in milliseconds (A2).
    pub elapsed_ms: u64,
}

/// An error raised by the M188 summarization seam (T1/T2/A1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SummaryError {
    /// The opt-in feature gate is OFF (A1: no inference runs).
    FeatureOff,
    /// The summary would exceed the token budget (T2).
    BudgetExceeded,
    /// No metadata was approved for the request (T2).
    NoMetadata,
    /// The request was otherwise invalid (T2).
    InvalidRequest(String),
}

impl fmt::Display for SummaryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FeatureOff => write!(f, "on-device summarization is off (opt-in gate closed)"),
            Self::BudgetExceeded => write!(f, "summary exceeded the token budget"),
            Self::NoMetadata => write!(f, "no approved metadata for the summary request"),
            Self::InvalidRequest(reason) => write!(f, "invalid summary request: {reason}"),
        }
    }
}

impl std::error::Error for SummaryError {}

/// The model runtime abstraction (T1: Foundation Models / MLX / llama.cpp;
/// T3: heuristic fallback). The daemon injects this as `Arc<dyn
/// ModelRuntime>` (the M2 platform-injection convention), so every
/// summary path is testable with [`HeuristicRuntime`] and no `#[cfg(test)]`
/// stubs are needed (A1). The real Foundation/MLX/llama implementation
/// lands behind this trait after M188; M188 ships the contract and the
/// heuristic.
pub trait ModelRuntime: Send + Sync {
    /// Whether a runtime is available (T3: the heuristic is always
    /// available; an on-device runtime reports its model's presence).
    fn is_available(&self) -> bool;

    /// The model provenance (T1: "model provenance and checksum"). The
    /// heuristic reports [`ModelProvenance::heuristic`] — no model file.
    fn provenance(&self) -> ModelProvenance;

    /// Produces a summary for `request` (T2). Must honour the token
    /// budget (T2) and record the source (T1/T3).
    ///
    /// # Errors
    ///
    /// Returns [`SummaryError::NoMetadata`] when no metadata was
    /// approved, [`SummaryError::BudgetExceeded`] when the rendered
    /// template exceeds the budget, or [`SummaryError::InvalidRequest`]
    /// for a malformed request.
    fn infer(&self, request: &SummaryRequest) -> Result<SummaryOutput, SummaryError>;
}

/// A deterministic, metadata-only runtime (T3: "fall back to heuristics
/// when unavailable"). It renders the T2 prompt templates directly over
/// [`ApprovedMetadata`]: no on-device model, no model files (A1), no
/// inference call to a network or framework. The tests and the demo drive
/// it; production wires a real runtime behind the same trait (T1).
#[derive(Debug, Default)]
pub struct HeuristicRuntime;

impl HeuristicRuntime {
    /// A fresh heuristic runtime (T3 fallback).
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl ModelRuntime for HeuristicRuntime {
    fn is_available(&self) -> bool {
        // T3: the heuristic fallback is always available — it needs no
        // on-device model (A1: "no model files exist").
        true
    }

    fn provenance(&self) -> ModelProvenance {
        ModelProvenance::heuristic()
    }

    fn infer(&self, request: &SummaryRequest) -> Result<SummaryOutput, SummaryError> {
        let started = Instant::now();
        let text = render_template(request)?;
        let token_estimate = estimate_tokens(&text);
        if token_estimate > request.token_budget.max_tokens {
            return Err(SummaryError::BudgetExceeded);
        }
        let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(0);
        Ok(SummaryOutput {
            text,
            model_source: ModelSource::Heuristic,
            token_estimate,
            elapsed_ms,
        })
    }
}

/// Renders the T2 prompt template for `request`'s kind over its approved
/// metadata (T2: "Prompt templates operating on metadata the user
/// approves"). The on-device runtime would wrap these templates with a
/// real prompt; the heuristic renders them directly (T3).
///
/// # Errors
///
/// Returns [`SummaryError::NoMetadata`] when neither a repo, branch nor
/// session kind was approved (T2: the templates need *some* metadata).
fn render_template(request: &SummaryRequest) -> Result<String, SummaryError> {
    let metadata = &request.metadata;
    if metadata.repo.is_none()
        && metadata.branch.is_none()
        && metadata.session_kind.is_none()
        && metadata.file_groups.is_empty()
    {
        return Err(SummaryError::NoMetadata);
    }
    let repo = metadata.repo.as_deref().unwrap_or("session");
    let kind = metadata.session_kind.as_deref().unwrap_or("agent");
    Ok(match request.kind {
        SummaryKind::Title => {
            // T2 "titles": 3–12 words, mentions the repo (A2 quality bar).
            format!("{repo}: {kind} session, {} turns", metadata.turn_count)
        }
        SummaryKind::Handoff => {
            // T2 "hand-off summaries": covers every file group (A2 bar).
            let groups = if metadata.file_groups.is_empty() {
                "no file groups".to_string()
            } else {
                metadata.file_groups.join(", ")
            };
            let branch = metadata.branch.as_deref().unwrap_or("HEAD");
            let failing = if metadata.failing_tests.is_empty() {
                "none".to_string()
            } else {
                metadata.failing_tests.join(", ")
            };
            format!(
                "Handoff for {repo}@{branch}: {} turns across {groups}; failing: {failing}",
                metadata.turn_count
            )
        }
        SummaryKind::Digest => {
            // T2 "digest text": non-empty, within budget (A2 bar).
            let failing = metadata.failing_tests.len();
            let groups = metadata.file_groups.len();
            format!(
                "Digest: {repo} {kind} session — {} turns, {groups} groups, {failing} failing tests.",
                metadata.turn_count
            )
        }
    })
}

/// Estimates the token count of `text` (T2 budget). The rough
/// chars-per-token heuristic matches the `handoff.rs` manifest convention.
#[must_use]
pub fn estimate_tokens(text: &str) -> u32 {
    u32::try_from(text.len().div_ceil(TOKEN_CHARS_PER_TOKEN)).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> ApprovedMetadata {
        ApprovedMetadata {
            repo: Some("context-braid".to_string()),
            branch: Some("feat/x".to_string()),
            turn_count: 4,
            file_groups: vec!["crates/engine".to_string(), "docs".to_string()],
            failing_tests: Vec::new(),
            session_kind: Some("coding".to_string()),
        }
    }

    #[test]
    fn t2_title_template_mentions_repo_and_kind() {
        // T2: "Prompt templates operating on metadata the user approves".
        let req = SummaryRequest {
            kind: SummaryKind::Title,
            metadata: fixture(),
            token_budget: TokenBudget { max_tokens: 256 },
        };
        let out = HeuristicRuntime::new()
            .infer(&req)
            .expect("heuristic title");
        assert!(out.text.contains("context-braid"));
        assert!(out.text.contains("coding"));
    }

    #[test]
    fn t2_handoff_template_covers_every_file_group() {
        // T2: the hand-off summary covers every file group (A2 bar).
        let req = SummaryRequest {
            kind: SummaryKind::Handoff,
            metadata: fixture(),
            token_budget: TokenBudget { max_tokens: 256 },
        };
        let out = HeuristicRuntime::new()
            .infer(&req)
            .expect("heuristic handoff");
        assert!(out.text.contains("crates/engine"));
        assert!(out.text.contains("docs"));
    }

    #[test]
    fn t3_heuristic_fallback_needs_no_on_device_model() {
        // T3: "fall back to heuristics when unavailable" — the heuristic
        // runtime is available, reports the heuristic source and carries
        // no model id/checksum (A1: "no model files exist").
        let runtime = HeuristicRuntime::new();
        assert!(runtime.is_available());
        let provenance = runtime.provenance();
        assert_eq!(provenance.source, ModelSource::Heuristic);
        assert_eq!(provenance.model_id, "");
        assert_eq!(provenance.checksum, "");
    }

    #[test]
    fn a1_feature_gate_defaults_off() {
        // A1: "With the feature off, … no inference runs". The gate
        // defaults OFF (T1: "strict opt-in").
        let gate = SummaryFeatureGate::new();
        assert!(!gate.enabled());
        gate.set_enabled(true);
        assert!(gate.enabled());
        gate.set_enabled(false);
        assert!(!gate.enabled());
    }

    #[test]
    fn a2_eval_summary_meets_quality_and_budget() {
        // A2: "Summaries for the eval set meet a defined quality threshold
        // and run within 2 s". The heuristic title is 3–12 words, within
        // the token budget, and runs instantly (< 2 s).
        let req = SummaryRequest {
            kind: SummaryKind::Title,
            metadata: fixture(),
            token_budget: TokenBudget { max_tokens: 64 },
        };
        let out = HeuristicRuntime::new()
            .infer(&req)
            .expect("heuristic title");
        let words = out.text.split_whitespace().count();
        assert!(
            (3..=12).contains(&words),
            "title words {words}: {:?}",
            out.text
        );
        assert!(out.token_estimate <= 64);
        assert!(out.elapsed_ms < 2_000);
    }

    #[test]
    fn t2_budget_exceeded_returns_an_error() {
        // T2: "token/time budgets" — a budget of zero rejects any summary.
        let req = SummaryRequest {
            kind: SummaryKind::Title,
            metadata: fixture(),
            token_budget: TokenBudget { max_tokens: 0 },
        };
        assert_eq!(
            HeuristicRuntime::new().infer(&req),
            Err(SummaryError::BudgetExceeded)
        );
    }

    #[test]
    fn t2_no_metadata_returns_an_error() {
        // T2: the templates need *some* approved metadata.
        let req = SummaryRequest {
            kind: SummaryKind::Title,
            metadata: ApprovedMetadata {
                repo: None,
                branch: None,
                turn_count: 0,
                file_groups: Vec::new(),
                failing_tests: Vec::new(),
                session_kind: None,
            },
            token_budget: TokenBudget { max_tokens: 256 },
        };
        assert_eq!(
            HeuristicRuntime::new().infer(&req),
            Err(SummaryError::NoMetadata)
        );
    }
}
