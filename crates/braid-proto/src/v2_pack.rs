//! The `pack.build` wire types (M95 T2, `docs/milestones/M95.md`: the
//! detail view's "copy context pack" action): the M145 pack builder over
//! the protocol — the app copies the rendered pack without shelling out
//! to the `braid pack` verb (ADR 0020: the app is a pure protocol client;
//! INV-07's localized copy never rides this surface — the pack text is
//! repository content, not UI copy).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// `pack.build` params: the repository to pack plus the budget knob the
/// detail view exposes (the A1 default rides when omitted).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PackBuildParams {
    /// The repository root to pack (any path `gix::discover` accepts).
    pub repo_path: String,
    /// The token budget; `None` serves the M145 A1 default (30 k).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
}

/// `pack.build` result: the rendered pack plus the manifest accounting the
/// M145 A3 contract pins (every inclusion/explanation rides the manifest).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PackBuildResult {
    /// The rendered pack text (Markdown — the T3 default format).
    pub content: String,
    /// The manifest's content hash (the T4 provenance key the UI shows).
    pub sha256: String,
    /// How many files the pack included (the budgeted walk's count).
    pub file_count: u32,
    /// How many budget/limit exclusions the manifest recorded (INV-13's
    /// aggregate `budget_skipped` plus the typed ones).
    pub excluded_count: u32,
}
