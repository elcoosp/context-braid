//! Git engine for `ContextBraid`: per-repository status, commit-velocity
//! sparklines and the provisional GitHub forge reader.
//!
//! Extracted from the former `crates/braid/src/macos.rs` by the workspace
//! restructure (`docs/milestones/M1.md`); `docs/milestones/M67.md` replaces
//! this synchronous reader with the gix-based watching engine.

pub mod chart_png;
pub mod forge_stub;
pub mod sparkline;
pub mod status;

pub use forge_stub::remote_to_github_url;
pub use status::{GitRepoMeta, git_repo_stats};
