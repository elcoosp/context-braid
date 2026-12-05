//! Domain model for `ContextBraid`: agent session payloads, workspace shapes,
//! local configuration and the tab-to-repository matching engine.
//!
//! Split out of `braid-core` by the workspace restructure
//! (`docs/milestones/M1.md`). This crate is pure domain logic: it must never
//! depend on Apple frameworks, `libc`, or the Tokio runtime.

pub mod agent_registry;
pub mod config;
pub mod config_edit;
pub mod config_v2;
pub mod datafile;
pub mod discovery;
pub mod domain;
pub mod matching;

pub use agent_registry::{AgentProcessEvent, AgentSignature, AgentSignatureRegistry};
pub use config::{BraidConfig, default_run_dir};
pub use discovery::{git_root_containing, scan_repos};
pub use domain::{
    AdapterHealth, AdapterHealthState, AgentStatus, MergedPr, ProjectWorkspace, TabContextPayload,
    WindowBounds,
};
pub use matching::match_tab_to_repo;
