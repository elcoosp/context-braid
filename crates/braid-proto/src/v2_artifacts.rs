//! The `artifact.*` catalogue methods (M132, `docs/milestones/M132.md`):
//! the wire surface for the M131 artifact store. Split out of `v2.rs` for
//! the M1 A3 source budget; re-exported through `v2` so the schema
//! projection and the wire stay in one namespace.
//!
//! M131's completion notes pin the contract: "the protocol `artifact.*`
//! wire methods land with M132 (the browser capture milestone) — the M131
//! APIs are the in-process surface those methods serve." The browser
//! capture pipeline (the extension's queue, the Drop Inbox sink and the
//! `artifact.zip_fetch` transport) lands artifacts through the M131
//! service; `artifact.list` / `artifact.get` are the honest catalogue reads
//! (INV-15) and `artifact.discard` is the user action (M9 Act scope).
//!
//! INV-10: the untrusted peer fields are size-bounded and rejected
//! wholesale with the coded validation error.

use braid_model::artifact::Artifact;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Field-length budget for one untrusted peer field (INV-10): the artifact
/// id is client-supplied; anything longer is rejected with the coded
/// validation error before any store touch.
pub const MAX_ARTIFACT_WIRE_FIELD_LEN: usize = 256;

/// The page-size budget for `artifact.list` (INV-13: bounded resources) —
/// a request past it is rejected, never silently clamped.
pub const MAX_ARTIFACT_LIST_LIMIT: u32 = 200;

/// The page size used when `artifact.list` omits `limit`.
pub const DEFAULT_ARTIFACT_LIST_LIMIT: u32 = 50;

/// `artifact.list` params (M132): one bounded page over the captured
/// artifacts, newest first (the store's list order).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactListParams {
    /// The page size (INV-13 bound; defaults to
    /// [`DEFAULT_ARTIFACT_LIST_LIMIT`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

impl ArtifactListParams {
    /// Whether the request respects the page budget (INV-13); the handler
    /// rejects the whole request otherwise (REQ-022).
    #[must_use]
    pub fn limit_bounded(&self) -> bool {
        self.limit
            .is_none_or(|limit| limit <= MAX_ARTIFACT_LIST_LIMIT)
    }
}

/// `artifact.list` result (M132): the captured artifacts with their full
/// M131 metadata documents — no blob bytes (content stays in the CAS,
/// INV-11).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactListResult {
    /// The artifacts on this page (newest first, the store's order).
    pub artifacts: Vec<Artifact>,
}

/// `artifact.get` params (M132): one artifact by its stable id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactGetParams {
    /// The stable artifact id (`art-<sha12>-<slug>`).
    pub id: String,
}

impl ArtifactGetParams {
    /// Whether the untrusted id respects the field budget (INV-10).
    #[must_use]
    pub fn fields_bounded(&self) -> bool {
        self.id.len() <= MAX_ARTIFACT_WIRE_FIELD_LEN
    }
}

/// `artifact.get` result (M132): the document, or an honest `null` when the
/// id is unknown (INV-15 — a missing artifact is a result, not an error).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactGetResult {
    /// The artifact document, absent when the id is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<Artifact>,
}

/// `artifact.discard` params (M132): the user action that moves one
/// artifact into the `discarded` lifecycle state (M9 Act scope).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactDiscardParams {
    /// The stable artifact id to discard.
    pub id: String,
}

impl ArtifactDiscardParams {
    /// Whether the untrusted id respects the field budget (INV-10).
    #[must_use]
    pub fn fields_bounded(&self) -> bool {
        self.id.len() <= MAX_ARTIFACT_WIRE_FIELD_LEN
    }
}

/// `artifact.discard` result (M132): `true` when this call moved the state,
/// `false` when it was already discarded (or the id is unknown) — the
/// idempotent, honest report (INV-14).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactDiscardResult {
    /// `true` exactly when this call moved the lifecycle state.
    pub discarded: bool,
}

#[cfg(test)]
mod tests {
    use super::{
        ArtifactDiscardParams, ArtifactGetParams, ArtifactListParams, DEFAULT_ARTIFACT_LIST_LIMIT,
        MAX_ARTIFACT_LIST_LIMIT, MAX_ARTIFACT_WIRE_FIELD_LEN,
    };

    /// INV-13: the page budget rejects oversized limits (the handler turns
    /// a `false` budget into the coded validation error).
    #[test]
    fn list_limits_past_the_budget_are_rejected() {
        let ok = ArtifactListParams {
            limit: Some(MAX_ARTIFACT_LIST_LIMIT),
        };
        assert!(ok.limit_bounded());
        let oversized = ArtifactListParams {
            limit: Some(MAX_ARTIFACT_LIST_LIMIT + 1),
        };
        assert!(!oversized.limit_bounded());
        let default = ArtifactListParams { limit: None };
        assert!(default.limit_bounded());
        assert_eq!(DEFAULT_ARTIFACT_LIST_LIMIT, 50);
    }

    /// INV-10: the untrusted peer ids are size-bounded; the handler rejects
    /// the whole request when the budget is exceeded.
    #[test]
    fn ids_past_the_field_budget_are_rejected() {
        let ok = ArtifactGetParams {
            id: "art-0123456789ab-build-zip".into(),
        };
        assert!(ok.fields_bounded());
        let oversized = ArtifactGetParams {
            id: "a".repeat(MAX_ARTIFACT_WIRE_FIELD_LEN + 1),
        };
        assert!(!oversized.fields_bounded());
        let discard = ArtifactDiscardParams { id: oversized.id };
        assert!(!discard.fields_bounded());
    }
}

/// `artifact.apply` params (M95 T2, `docs/milestones/M95.md`: the detail
/// view's "apply artifact" action): the M140 pipeline over the protocol —
/// the same seams the `braid artifacts apply` verb drives, without the
/// app shelling out (ADR 0020: the app is a pure protocol client).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactApplyParams {
    /// The artifact id.
    pub id: String,
    /// The repository to apply into.
    pub repo_path: String,
    /// The deletion semantics: `overlay` (default) | `replace` |
    /// `patch_only` (the M140/M141 vocabulary).
    #[serde(default = "default_apply_mode")]
    pub mode: String,
    /// Preview the plan without writing anything (INV-12).
    #[serde(default)]
    pub dry_run: bool,
    /// Confirm credential-shaped paths (M141 T3).
    #[serde(default)]
    pub confirm_sensitive: bool,
    /// Confirm pipeline-critical paths (M158 T2: blocked by default).
    #[serde(default)]
    pub confirm_pipeline_critical: bool,
}

fn default_apply_mode() -> String {
    "overlay".to_string()
}

/// One planned file of a dry-run preview (INV-12: the plan precedes the
/// write).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactApplyPlanEntry {
    /// The destination path (normalized, bounded).
    pub path: String,
}

/// `artifact.apply` result: the applied branch facts (honest absence on a
/// dry run — the plan rides `plan` instead) or the coded failure.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactApplyResult {
    /// Whether anything was applied (`false` on a dry run).
    pub applied: bool,
    /// The worktree branch (`braid/<session>/<short>`), when applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The worktree path, when applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    /// Abbreviated base commit, when applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_sha: Option<String>,
    /// Abbreviated HEAD commit, when applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    /// The bounded numstat summary the pipeline renders (T1's diff stat).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_stat: Option<String>,
    /// The dry-run preview: the first planned paths, bounded (INV-13).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plan: Vec<ArtifactApplyPlanEntry>,
}
