//! The learning methods (M70, `docs/milestones/M70.md`): the correction
//! and local-learning surface the cockpit settings and the correction
//! actions speak. Split out of `v2.rs` for the M1 A3 source budget;
//! re-exported through `v2` so the schema projection and the wire stay
//! in one namespace.

use braid_model::corrections::{AliasEntry, CorrectionAction, MatchCorrection};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// `learning.correct` params (M70 T1): one correction action for a
/// conversation, keyed by `(platform, conversation_id)` so it survives
/// tab-id reuse and restarts.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LearningCorrectParams {
    /// The reporting platform id (`chrome`, `brave`, an ASP agent name).
    pub platform: String,
    /// The conversation id or URL the reporter computed (M39 identity).
    pub conversation_id: String,
    /// The action: pin / not-repo-X / ignore.
    pub action: CorrectionAction,
}

/// `learning.correct` result (M70 T1/T2): the applied correction plus the
/// number of alias tokens the live evidence fed (T2's inspectable feed).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LearningCorrectResult {
    /// Whether the correction was accepted (re-correcting replaces).
    pub applied: bool,
    /// How many learned-alias tokens this correction updated.
    pub learned_aliases: u32,
}

/// `learning.unpin` params (M70 T1): the conversation to un-correct.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LearningUnpinParams {
    /// The reporting platform id.
    pub platform: String,
    /// The conversation id or URL fallback.
    pub conversation_id: String,
}

/// `learning.unpin` result (M70 T1): `false` when the conversation was
/// never corrected (idempotent).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LearningUnpinResult {
    /// Whether a correction row was removed.
    pub removed: bool,
}

/// `learning.list` result (M70 T2/T3): the settings data — every stored
/// correction and every learned alias with its weight.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LearningListResult {
    /// The corrections, oldest update first.
    pub corrections: Vec<MatchCorrection>,
    /// The learned aliases, alphabetically.
    pub aliases: Vec<AliasEntry>,
}

/// `learning.alias_remove` params (M70 T2): the alias token to delete.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LearningAliasRemoveParams {
    /// The learned token.
    pub alias: String,
}

/// `learning.alias_remove` result (M70 T2): `false` when the token was
/// never learned (idempotent).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LearningAliasRemoveResult {
    /// Whether an alias entry was removed.
    pub removed: bool,
}

/// `learning.reset` result (M70 T3): how many rows the reset-learning
/// cleared per family.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LearningResetResult {
    /// The removed correction rows.
    pub corrections_cleared: u32,
    /// The removed alias rows.
    pub aliases_cleared: u32,
}

/// `learning.export` result (M70 T3/A3): the local export document
/// (corrections + aliases + project groups) — a local JSON file, no
/// network type anywhere in the surface (INV-08).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LearningExportResult {
    /// The serialized [`braid_model::corrections::LearningExport`].
    pub document: String,
}

/// `learning.import` params (M70 T3): the export document to merge.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LearningImportParams {
    /// The serialized learning export document.
    pub document: String,
}

/// `learning.import` result (M70 T3): how many rows each family imported.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LearningImportResult {
    /// The imported correction rows.
    pub corrections: u32,
    /// The imported alias rows.
    pub aliases: u32,
    /// The imported project groups (M71 T4 rides the export).
    pub projects: u32,
}
