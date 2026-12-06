//! Git engine for `ContextBraid`: per-repository status, commit-velocity
//! sparklines, the repository discovery engine (M66) and the watched git
//! state engine (M67), plus the provisional GitHub forge reader.
//!
//! Extracted from the former `crates/braid/src/macos.rs` by the workspace
//! restructure (`docs/milestones/M1.md`). Since M67
//! (`docs/milestones/M67.md`) the daemon's status reads go through the
//! fingerprint-gated [`GitEngine`] instead of the 4-second TTL reader in
//! [`crate::status`].

pub mod chart_png;
pub mod discovery;
pub mod engine;
pub mod forge_stub;
pub mod sparkline;
pub mod status;

pub use discovery::{DiscoveredRepo, DiscoveryReport, RepoRoot, discover, repo_pairs};
pub use engine::{
    DirtyBreakdown, GitEngine, InProgressOp, RepoGitState, compute_git_state, repo_fingerprint,
};
pub use forge_stub::remote_to_github_url;
pub use status::{GitRepoMeta, git_repo_stats};
