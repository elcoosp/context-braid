//! Deprecated compatibility shim for the pre-M1 two-crate layout.
//!
//! `docs/milestones/M1.md` T1 keeps this crate as a re-export of the new
//! `braid-model` (domain types, configuration, matching) and `braid-proto`
//! (IPC messages) for one release. New code must depend on those crates
//! directly; this shim will be removed after the next downstream cut-over.

#[deprecated(
    since = "0.2.0",
    note = "moved to braid_model; see docs/milestones/M1.md"
)]
pub use braid_model::{BraidConfig, match_tab_to_repo, scan_repos};

/// Deprecated re-exports of the configuration sub-tables.
#[deprecated(
    since = "0.2.0",
    note = "moved to braid_model::config; see docs/milestones/M1.md"
)]
pub mod config {
    #[deprecated(since = "0.2.0", note = "moved to braid_model::config")]
    pub use braid_model::config::{DaemonConfig, EditorConfig, NotificationsConfig, ReposConfig};
}

/// Deprecated namespace mirroring the former `braid_core::ipc` module.
#[deprecated(
    since = "0.2.0",
    note = "moved to braid_model / braid_proto; see docs/milestones/M1.md"
)]
pub mod ipc {
    #[deprecated(since = "0.2.0", note = "domain types moved to braid_model")]
    pub use braid_model::{
        AgentStatus, MergedPr, ProjectWorkspace, TabContextPayload, WindowBounds,
    };
    #[deprecated(since = "0.2.0", note = "message types moved to braid_proto")]
    pub use braid_proto::{BrowserCommand, IpcMessage};
}

#[deprecated(
    since = "0.2.0",
    note = "moved to braid_proto; see docs/milestones/M1.md"
)]
pub use braid_proto::{BrowserCommand, IpcMessage};

/// Deprecated alias preserved for downstream callers.
#[deprecated(since = "0.2.0", note = "use braid_model::TabContextPayload")]
pub use braid_model::TabContextPayload as TabContext;
