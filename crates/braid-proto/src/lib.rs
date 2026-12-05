//! IPC protocol types for `ContextBraid`: the line-delimited JSON messages
//! exchanged over the Unix socket between the daemon and its clients
//! (extension host, Raycast, CLI).
//!
//! Split out of `braid-core/src/ipc.rs` by the workspace restructure
//! (`docs/milestones/M1.md`). Schema-first code generation for TypeScript and
//! Swift arrives with M6; until then these types are the single Rust source of
//! truth for the wire format.
//!
//! The v2 envelope types live in [`v2`] (schema-first, M6); the legacy
//! `IpcMessage` enum below is the v1 surface served by the M5 shim. The
//! coded error taxonomy shared by every surface lives in [`error_codes`]
//! (M29, generated from `schema/error_codes.yaml`).

rust_i18n::i18n!();

pub mod error_codes;
pub mod v2;

use braid_model::domain::{ProjectWorkspace, TabContextPayload};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct BrowserCommand {
    pub action: String,
    pub window_id: i64,
    pub tab_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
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
    /// M0 H-054: lets the Raycast empty state point the daemon at a new
    /// repositories root without hand-editing `config.toml`.
    SetReposRoot {
        root_dir: String,
    },
    /// M13 T1 (`docs/milestones/M13.md`): the peer announces that one tab
    /// closed; the daemon evicts the tab's session, payload and binding
    /// immediately instead of waiting for the TTL.
    TabClosed {
        browser: String,
        window_id: i64,
        tab_id: i64,
    },
    /// M13 A3: the peer announces that a browser restarted; the daemon bumps
    /// the browser's session epoch so reused tab ids cannot inherit stale
    /// bindings.
    BrowserRestarted {
        browser: String,
    },
    BrowserCommand {
        commands: Vec<BrowserCommand>,
    },
    Ack,
    /// M0 H-020: the daemon answers malformed/failed requests with a typed
    /// error reply instead of staying silent, and never closes the connection
    /// on a handler error. Error codes follow the M5 registry
    /// (`docs/protocol/v2.md`): `E1xxx` transport, `E3xxx` validation,
    /// `E4xxx` state.
    Error {
        code: u16,
        message: String,
    },
}

/// Convenience re-export so protocol consumers see the domain payloads they
/// appear alongside on the wire.
pub use braid_model::domain::WindowBounds;
