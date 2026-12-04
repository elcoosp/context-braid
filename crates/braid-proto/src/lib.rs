//! IPC protocol types for `ContextBraid`: the line-delimited JSON messages
//! exchanged over the Unix socket between the daemon and its clients
//! (extension host, Raycast, CLI).
//!
//! Split out of `braid-core/src/ipc.rs` by the workspace restructure
//! (`docs/milestones/M1.md`). Schema-first code generation for TypeScript and
//! Swift arrives with M6; until then these types are the single Rust source of
//! truth for the wire format.

use braid_model::domain::{ProjectWorkspace, TabContextPayload};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserCommand {
    pub action: String,
    pub window_id: i64,
    pub tab_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcMessage {
    SyncTabs {
        browser: String,
        tabs: Vec<TabContextPayload>,
    },
    GetDashboard,
    SubscribeHost {
        browser: String,
    },
    NotifyTabFocused {
        browser: String,
        window_id: i64,
        tab_id: i64,
    },
    DashboardResponse {
        projects: Vec<ProjectWorkspace>,
    },
    FocusTarget {
        browser: String,
        window_id: i64,
        tab_id: i64,
    },
    OpenEditor {
        repo_path: String,
    },
    OpenTerminal {
        repo_path: String,
    },
    JumpNextAlert,
    ToggleRepoMute {
        repo_name: String,
        duration_ms: u64,
    },
    CycleProject {
        repo_name: Option<String>,
    },
    UpdateConfig {
        auto_download_zip: Option<bool>,
        favorite_editor: Option<String>,
        #[serde(default)]
        notify_when_focused: Option<bool>,
    },
    BrowserCommand {
        commands: Vec<BrowserCommand>,
    },
    Ack,
}

/// Convenience re-export so protocol consumers see the domain payloads they
/// appear alongside on the wire.
pub use braid_model::domain::WindowBounds;
