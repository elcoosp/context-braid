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

/// The entry-page budget for `artifact.preview` (INV-13): the tree page
/// is bounded and honest (`total_entries` + `entries_truncated` carry the
/// rest) — a 5 000-entry archive previews in one bounded answer.
pub const MAX_ARTIFACT_PREVIEW_ENTRIES: usize = 1000;

/// The text budget for `artifact.preview` (INV-13, the M100 manifest
/// inflate precedent): text previews larger than this truncate with
/// `text_truncated`.
pub const MAX_ARTIFACT_PREVIEW_TEXT_BYTES: usize = 256 * 1024;

/// `artifact.preview` params (M139 T1, `docs/milestones/M139.md`: "preview
/// (tree, diff, markdown, text)"): the bounded preview payload for one
/// artifact — the archive's central-directory tree, or the bounded text
/// content for the text-flavored kinds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactPreviewParams {
    /// The stable artifact id to preview.
    pub id: String,
}

impl ArtifactPreviewParams {
    /// Whether the untrusted id respects the field budget (INV-10).
    #[must_use]
    pub fn fields_bounded(&self) -> bool {
        self.id.len() <= MAX_ARTIFACT_WIRE_FIELD_LEN
    }
}

/// One tree row of an `artifact.preview` answer (T1: "tree" — the M134
/// `EntryInfo` projection: name + claimed uncompressed size + the
/// directory flag).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactPreviewEntry {
    /// The entry name (the inspector's bounded form).
    pub name: String,
    /// The claimed uncompressed size in bytes.
    pub size: u64,
    /// `true` for directory entries.
    pub is_dir: bool,
}

/// `artifact.preview` result (M139 T1): the bounded preview payload. The
/// `preview_kind` vocabulary is `tree` (archives, M134 central directory) /
/// `diff` (patches) / `markdown` | `text` (text-flavored kinds) /
/// `unsupported` (non-UTF-8 bytes — honest absence, INV-15). Exactly one
/// payload field is populated per kind: `entries` for `tree`, `text` for
/// the text kinds, neither for `unsupported`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactPreviewResult {
    /// The previewed artifact id (echoed for correlation).
    pub artifact_id: String,
    /// The preview vocabulary (`tree` / `diff` / `markdown` / `text` /
    /// `unsupported`).
    pub preview_kind: String,
    /// The bounded tree page (tree previews only; empty otherwise).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<ArtifactPreviewEntry>,
    /// The claimed entry count of the whole archive (the honest total
    /// behind the page).
    #[serde(default)]
    pub total_entries: u64,
    /// `true` when `entries` is a prefix of the full tree (INV-13).
    #[serde(default)]
    pub entries_truncated: bool,
    /// The bounded text payload (text previews only; `None` otherwise).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// `true` when `text` truncates the artifact content (INV-13).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub text_truncated: bool,
}

/// `artifact.path` params (M139 T2 "Copy path"/drag-out): the stored file
/// path of one artifact, resolved without side effects (Read scope).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactPathParams {
    /// The stable artifact id.
    pub id: String,
}

impl ArtifactPathParams {
    /// Whether the untrusted id respects the field budget (INV-10).
    #[must_use]
    pub fn fields_bounded(&self) -> bool {
        self.id.len() <= MAX_ARTIFACT_WIRE_FIELD_LEN
    }
}

/// `artifact.path` result (M139 T2): the stored blob path, or an honest
/// `null` when the id is unknown (INV-15, the `artifact.get` convention).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactPathResult {
    /// The CAS landing path, when the artifact exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// `artifact.open` params (M139 T2 "Open in editor"): opens one artifact's
/// stored file with the platform default handler (Act scope, the daemon's
/// opener seam).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactOpenParams {
    /// The stable artifact id.
    pub id: String,
}

impl ArtifactOpenParams {
    /// Whether the untrusted id respects the field budget (INV-10).
    #[must_use]
    pub fn fields_bounded(&self) -> bool {
        self.id.len() <= MAX_ARTIFACT_WIRE_FIELD_LEN
    }
}

/// `artifact.open` result (M139 T2): the path that was handed to the
/// platform opener (the UI's copy-path/status affordance rides it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactOpenResult {
    /// The stored path the opener received.
    pub path: String,
}

/// `artifact.reveal` params (M139 T2 "Reveal"): reveals one artifact's
/// stored file in the platform file manager (Act scope).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactRevealParams {
    /// The stable artifact id.
    pub id: String,
}

impl ArtifactRevealParams {
    /// Whether the untrusted id respects the field budget (INV-10).
    #[must_use]
    pub fn fields_bounded(&self) -> bool {
        self.id.len() <= MAX_ARTIFACT_WIRE_FIELD_LEN
    }
}

/// `artifact.reveal` result (M139 T2): the revealed path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactRevealResult {
    /// The stored path that was revealed.
    pub path: String,
}

/// `artifact.export` params (M139 T2 "Export"): copies one artifact's blob
/// out of the CAS into the daemon's Downloads directory with its
/// sanitized capture name (Act scope; the peer never names the
/// destination — INV-10/INV-12: no arbitrary peer paths over the wire).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactExportParams {
    /// The stable artifact id.
    pub id: String,
}

impl ArtifactExportParams {
    /// Whether the untrusted id respects the field budget (INV-10).
    #[must_use]
    pub fn fields_bounded(&self) -> bool {
        self.id.len() <= MAX_ARTIFACT_WIRE_FIELD_LEN
    }
}

/// `artifact.export` result (M139 T2): the exported file's path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactExportResult {
    /// The exported file path (inside the daemon's Downloads directory).
    pub path: String,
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

    /// M139: the preview/path/open/reveal/export params share the same
    /// INV-10 id budget (each surface validates before any store touch).
    #[test]
    fn m139_params_share_the_id_budget() {
        let id = "art-0123456789ab";
        assert!(super::ArtifactPreviewParams { id: id.into() }.fields_bounded());
        assert!(super::ArtifactPathParams { id: id.into() }.fields_bounded());
        assert!(super::ArtifactOpenParams { id: id.into() }.fields_bounded());
        assert!(super::ArtifactRevealParams { id: id.into() }.fields_bounded());
        assert!(super::ArtifactExportParams { id: id.into() }.fields_bounded());
        let oversized = "a".repeat(MAX_ARTIFACT_WIRE_FIELD_LEN + 1);
        assert!(
            !super::ArtifactPreviewParams {
                id: oversized.clone()
            }
            .fields_bounded()
        );
        assert!(
            !super::ArtifactPathParams {
                id: oversized.clone()
            }
            .fields_bounded()
        );
        assert!(
            !super::ArtifactOpenParams {
                id: oversized.clone()
            }
            .fields_bounded()
        );
        assert!(
            !super::ArtifactRevealParams {
                id: oversized.clone()
            }
            .fields_bounded()
        );
        assert!(!super::ArtifactExportParams { id: oversized }.fields_bounded());
        // The INV-13 budgets are part of the wire contract (the handler
        // pages/truncates against them; never silently clamps bounds).
        assert_eq!(super::MAX_ARTIFACT_PREVIEW_ENTRIES, 1000);
        assert_eq!(super::MAX_ARTIFACT_PREVIEW_TEXT_BYTES, 256 * 1024);
    }
}
