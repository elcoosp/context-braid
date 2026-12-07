//! Git engine for `ContextBraid`: per-repository status, commit-velocity
//! sparklines, the repository discovery engine (M66), the watched git
//! state engine (M67), worktrees as first-class workspaces (M68) and the
//! async forge abstraction with its GitHub provider (M73) and the
//! credential vault with its device flow (M74).
//!
//! Extracted from the former `crates/braid/src/macos.rs` by the workspace
//! restructure (`docs/milestones/M1.md`). Since M67
//! (`docs/milestones/M67.md`) the daemon's status reads go through the
//! fingerprint-gated [`GitEngine`] instead of the 4-second TTL reader in
//! [`crate::status`].

pub mod chart_png;
pub mod device_flow;
pub mod discovery;
pub mod engine;
pub mod forge;
pub mod forge_github;
pub mod forge_worker;
pub mod sparkline;
pub mod status;
pub mod vault;
pub mod worktrees;

pub use discovery::{DiscoveredRepo, DiscoveryReport, RepoRoot, discover, repo_pairs};
pub use engine::{
    DirtyBreakdown, GitEngine, InProgressOp, RepoGitState, compute_git_state, repo_fingerprint,
};
pub use forge::{
    ForgeError, ForgePrActions, ForgePullRequest, ForgeRepoRef, PrEvent, PrEventKind, PrMergeState,
    PrReviewDecision, PrState, parse_remote, pr_events, remote_to_github_url,
};
pub use forge_worker::{
    MergedPrReceipt, PrCache, cached_branch_ci, cached_branch_pr, cached_branch_pr_events,
    cached_pr_receipts, pr_event_payloads, pr_payload, receipts_stale, refresh_receipts_if_due,
    trigger_async_pr_fetch,
};
pub use status::{GitRepoMeta, git_repo_stats};
pub use vault::{CredentialSource, ForgeVault, ResolvedCredential, StoredGithubToken, VaultError};
pub use worktrees::{
    RemovedWorktree, WorktreeInfo, WorktreeParent, classify_worktree, create_worktree,
    list_worktrees, prune_stale, remove_worktree, worktree_name,
};
