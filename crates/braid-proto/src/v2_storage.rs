//! The `storage.*` catalogue methods (M156, `docs/milestones/M156.md`):
//! the wire surface for the retention/cleanup engine — the storage view's
//! usage read, the cleanup preview/apply/undo and the whole-store export.
//!
//! - `storage.usage` (Read) — the per-category sizes/ages the T1 view
//!   renders, with the live policy echo and the pending (un-purged)
//!   cleanup receipts;
//! - `storage.cleanup.preview` (Read) — the pure planner's plan over a
//!   real scan (the A1 consent split is part of the answer);
//! - `storage.cleanup.apply` (Act) — the executor's staging pass; A1's
//!   consent-gated items are refused unless the user's consent flag rides
//!   the request (the wire re-checks, fail-closed);
//! - `storage.undo` (Act) — the undo window's restore;
//! - `storage.export` (Act) — the whole-store transfer written into the
//!   daemon's Downloads directory (the peer never names a path, INV-10).
//!
//! INV-10: the untrusted peer fields (the undo token) are size-bounded
//! and rejected wholesale with the coded validation error. INV-13: the
//! artifact-fact page is bounded.

use braid_model::storage_policy::{CleanupPlan, StoragePolicy, UsageSnapshot};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The field budget for the untrusted undo token (INV-10): the daemon
/// mints `cu-<epoch>-<pid>`; anything longer is rejected before any path
/// is built.
pub const MAX_STORAGE_TOKEN_LEN: usize = 64;

/// The artifact-fact page budget (`storage.usage`, INV-13: bounded
/// resources — a request past it is rejected, never silently clamped).
pub const MAX_STORAGE_FACTS: u32 = 2000;

/// The default artifact-fact page size.
pub const DEFAULT_STORAGE_FACTS: u32 = 500;

/// `storage.usage` params (M156 T1): the storage view's read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StorageUsageParams {
    /// The artifact-fact page size (INV-13 bound; defaults to
    /// [`DEFAULT_STORAGE_FACTS`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

impl StorageUsageParams {
    /// Whether the request respects the fact-page budget (INV-13).
    #[must_use]
    pub fn limit_bounded(&self) -> bool {
        self.limit
            .is_none_or(|limit| limit > 0 && limit <= MAX_STORAGE_FACTS)
    }
}

/// One pending (un-purged) cleanup receipt, the wire's lean mirror of the
/// executor's receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PendingCleanup {
    /// The undo token (`storage.undo`'s argument).
    pub token: String,
    /// When the undo window closes (epoch ms).
    pub deadline_ms: u64,
    /// The staged blobs awaiting purge.
    pub staged_blobs: usize,
    /// The artifact rows the pass discarded.
    pub discarded_artifacts: usize,
    /// The bytes the pass reclaimed (CAS only).
    pub reclaimed_bytes: u64,
}

/// `storage.usage` result (M156 T1): the snapshot, the live policy echo,
/// and the pending cleanups.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StorageUsageResult {
    /// The usage snapshot (categories, artifact facts, orphan blobs).
    pub snapshot: UsageSnapshot,
    /// The live cleanup policy the janitor enforces (the view's policy
    /// column; the echo, never a second source of truth).
    pub policy: StoragePolicy,
    /// The undo window the executor stages into (ms).
    pub undo_window_ms: u64,
    /// The un-purged cleanup receipts (the view's "pending cleanup" rows).
    pub pending: Vec<PendingCleanup>,
}

/// `storage.cleanup.preview` params (M156 T1): empty — the plan is the
/// server's own scan folded through the live policy (the client never
/// supplies facts).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StorageCleanupPreviewParams {}

/// `storage.cleanup.preview` result: the plan with the A1 consent split.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StorageCleanupPreviewResult {
    /// The planned items (auto first, consent-gated flagged).
    pub plan: CleanupPlan,
}

/// `storage.cleanup.apply` params (M156 T1): the consent flag is the
/// user's explicit confirmation for the consent-gated items (A1). A plan
/// carrying such items without the flag is refused wholesale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StorageCleanupApplyParams {
    /// The user's explicit consent for the consent-gated items.
    #[serde(default)]
    pub consent: bool,
}

/// The apply outcome, the wire's lean mirror of the executor's receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StorageCleanupApplyResult {
    /// The undo token (`storage.undo`'s argument).
    pub token: String,
    /// When the undo window closes (epoch ms).
    pub deadline_ms: u64,
    /// How many blobs staged out of the CAS.
    pub staged_blobs: usize,
    /// How many artifact rows moved to `discarded`.
    pub discarded_artifacts: usize,
    /// The bytes reclaimed from the CAS (restorable within the window).
    pub reclaimed_bytes: u64,
    /// The bytes reclaimed by the irreversible bulk items (log rolls,
    /// cache charts — flagged irreversible in the plan, INV-12).
    pub reclaimed_bytes_irreversible: u64,
}

/// `storage.undo` params (M156): one staged pass by its token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StorageUndoParams {
    /// The undo token from the apply answer.
    pub token: String,
}

impl StorageUndoParams {
    /// Whether the untrusted token respects the field budget (INV-10).
    #[must_use]
    pub fn fields_bounded(&self) -> bool {
        !self.token.is_empty() && self.token.len() <= MAX_STORAGE_TOKEN_LEN
    }
}

/// `storage.undo` result (M156).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StorageUndoResult {
    /// How many blobs were restored into the CAS.
    pub restored_blobs: usize,
    /// How many artifact rows moved back to their prior states.
    pub restored_artifacts: usize,
}

/// `storage.export` params (M156 T2): empty — the daemon picks the
/// destination (its Downloads directory, INV-10).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StorageExportParams {}

/// `storage.export` result (M156 T2): the transfer metadata (the bytes
/// never ride the wire — the app reveals the path).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StorageExportResult {
    /// The transfer directory the daemon wrote.
    pub path: String,
    /// The exported rows.
    pub artifacts: usize,
    /// The exported blobs.
    pub blobs: usize,
    /// The bytes written.
    pub bytes: u64,
}

/// `storage.wipe` params (M163 T3): the destructive delete-all the
/// Privacy pane drives. The explicit confirmation is mandatory — the
/// method answers `E4002` without it (INV-12: irreversible actions are
/// clearly flagged and confirmed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StorageWipeParams {
    /// The user's explicit confirmation; `false` is always refused.
    pub confirm: bool,
}

/// One wiped category's receipt row (the "what was deleted" answer).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WipedCategory {
    /// The category name (the data inventory's vocabulary,
    /// `docs/privacy/data-inventory.md`).
    pub category: String,
    /// The rows or blobs removed.
    pub items: u64,
    /// The bytes reclaimed (files and blobs; 0 for row-only categories).
    pub bytes: u64,
}

/// `storage.wipe` result (M163 T3): the per-category delete-all receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StorageWipeResult {
    /// One row per wiped category (metadata rows, CAS blobs, logs,
    /// chart cache).
    pub categories: Vec<WipedCategory>,
    /// The bytes reclaimed across every category.
    pub reclaimed_bytes: u64,
}
