//! Configuration system v2 (M14, `docs/milestones/M14.md`): a validated,
//! versioned, layered configuration with atomic writes, comment-preserving
//! edits, automatic backup on migration and one source of truth owned by the
//! daemon.
//!
//! Layer precedence (T1): **defaults < system < user < env < runtime**.
//! Layering is section-level: the highest layer that specifies a section
//! wins for that whole section, so a partial file never half-overrides a
//! section. The `daemon` section (socket path, v1 shim flag) carries over
//! from v1 unchanged — the daemon cannot start without it.
//!
//! Privacy defaults (T4): privacy-impacting features (`privacy.
//! auto_download_zip`) default **off** until explicitly enabled.
//!
//! The sections `terminals`, `adapters`, `drop` and `shortcuts` are
//! forward-declared with neutral defaults for their owning milestones
//! (M57/M82, M33/M204, M135–M138, M98); v2 defines and validates them
//! without wiring new behavior.

use crate::config::{default_ignore, default_socket_path};

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The schema version this module reads and writes.
pub const CONFIG_SCHEMA_VERSION: u32 = 2;

/// `[repos]` in v2: multiple roots (T1 `repos.roots[]`) plus the M66
/// pinned repos and per-root options.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReposV2 {
    /// Repository roots to discover (first entry is the primary root).
    #[serde(default = "default_roots")]
    pub roots: Vec<String>,
    /// Explicitly pinned repositories (M66 T1): listed even outside any
    /// root, deduplicated against discovery.
    #[serde(default)]
    pub pinned: Vec<String>,
    /// Per-root depth and ignore-glob options (M66 T1), matched by the
    /// root's configured path string.
    #[serde(default)]
    pub root_options: Vec<crate::config::RootOption>,
    #[serde(default = "default_ignore")]
    pub ignore: Vec<String>,
}

fn default_roots() -> Vec<String> {
    vec!["~/Documents/Repos".to_string()]
}

impl Default for ReposV2 {
    fn default() -> Self {
        Self {
            roots: default_roots(),
            pinned: Vec::new(),
            root_options: Vec::new(),
            ignore: default_ignore(),
        }
    }
}

/// `[editors]` in v2.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditorsV2 {
    #[serde(default = "crate::config::default_favorite_editor")]
    pub favorite: String,
    /// User-defined editors (M59 T3): direct argv templates, no shell.
    #[serde(default)]
    pub custom: Vec<crate::config::CustomEditor>,
}

impl Default for EditorsV2 {
    fn default() -> Self {
        Self {
            favorite: crate::config::default_favorite_editor(),
            custom: Vec::new(),
        }
    }
}

/// `[terminals]` in v2 — M57 T4 (`docs/milestones/M57.md`) wires it: the
/// preferred terminal resolves through the platform registry; unknown ids
/// are rejected with `E3003`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalsV2 {
    /// Terminal emulator id used by open-in-terminal and focus actions.
    #[serde(default)]
    pub default: String,
}

impl Default for TerminalsV2 {
    fn default() -> Self {
        Self {
            default: "terminal-app".to_string(),
        }
    }
}

/// `[privacy]` in v2 — privacy-impacting switches live here (T4).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacyV2 {
    /// Auto-download agent ZIP artifacts. Defaults **off** (T4) until
    /// explicitly enabled in onboarding.
    #[serde(default)]
    pub auto_download_zip: bool,
}

/// `[adapters]` in v2 — forward-declared for M33/M204 (INV-08: any registry
/// fetch is a static, opt-out file fetch; unset means zero egress).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdaptersV2 {
    /// Optional adapter-registry URL; `None` disables all adapter fetches.
    #[serde(default)]
    pub registry: Option<String>,
}

/// `[matching]` in v2 — M190 T3 (`docs/milestones/M190.md`: "Strictly
/// opt-in and local"): the matcher's embedding-signal opt-in. Off by
/// default; when enabled, the daemon folds per-repo README/package/
/// commit vocabulary into local hashed embeddings and attaches them to
/// the M69 scorer as a weak topical channel — no network, no model
/// download (INV-08).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchingV2 {
    /// Enable the M190 vocabulary-embedding signal in the matcher.
    /// Defaults **off** (T3/A1) — the engine scores identically to the
    /// M69 baseline until this is set.
    #[serde(default)]
    pub embedding_signal: bool,
}

/// `[drop]` in v2 — forward-declared for M135–M138.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DropV2 {
    /// Explicit Drop Inbox configuration file; `None` keeps the platform
    /// default location.
    #[serde(default)]
    pub config_path: Option<String>,
}

/// `[shortcuts]` in v2 — forward-declared for M98.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutsV2 {
    /// Global shortcut bindings (`action → accelerator`), empty by default.
    #[serde(default)]
    pub global: BTreeMap<String, String>,
}

/// One `[forge]` per-host override (M78 T3, `docs/milestones/M78.md`):
/// "Provider autodetection from remotes with per-host overrides in
/// config." A host whose API does not match what its name suggests is
/// pinned explicitly.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgeHostOverrideV2 {
    /// The provider vocabulary: `github` or `gitlab`; anything else is
    /// ignored by the registry (never guessed, INV-15).
    #[serde(default)]
    pub provider: String,
    /// Optional API-root replacement (self-managed deployments behind a
    /// non-default path); `None` keeps the vendor default.
    #[serde(default)]
    pub base: Option<String>,
}

/// `[forge]` in v2 — M78 T3: per-host provider overrides keyed by the
/// remote host.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgeV2 {
    #[serde(default)]
    pub overrides: BTreeMap<String, ForgeHostOverrideV2>,
    /// M88 T2 (`docs/milestones/M88.md`): the "work offline" setting —
    /// while set, the forge worker schedules no refresh attempt and the
    /// last-good data stays visible with its degraded-mode indicator.
    #[serde(default)]
    pub offline: bool,
}

/// One `[remote.trusted_hosts]` entry (M209 T1/T3, `docs/milestones/M209.md`):
/// a trusted SSH-forwarded host's capability token and the optional local
/// repo alias its sessions bind to. The token is the secret the operator
/// mints with `braid remote install` and the remote reporter presents.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteHostV2 {
    /// The local repo name the host's sessions appear under (`None` keeps the
    /// reporter's own location hint).
    #[serde(default)]
    pub repo_alias: Option<String>,
    /// The per-host capability token (constant-time compared by the registry).
    #[serde(default)]
    pub token: String,
}

/// `[remote]` in v2 — M209 T1/T3: trusted SSH-forwarded hosts, gated off by
/// default (the privacy-impacting-features-default-off convention from
/// `PrivacyV2`). The daemon builds a [`crate::remote_host::RemoteHostRegistry`]
/// from this section at startup and on every config reload.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteV2 {
    /// Whether the remote-reporter ingress listens at all (T3 disable-by-
    /// default; `false` until the operator explicitly opts in).
    #[serde(default)]
    pub enabled: bool,
    /// Trusted hosts keyed by their normalized host id.
    #[serde(default)]
    pub trusted_hosts: BTreeMap<String, RemoteHostV2>,
}

/// The full, effective v2 configuration (all layers merged).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigV2 {
    /// File schema version; `2` for this format, `0` for unversioned files.
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub repos: ReposV2,
    /// The daemon transport section carried over from v1 (unchanged).
    #[serde(default = "default_daemon")]
    pub daemon: crate::config::DaemonConfig,
    #[serde(default)]
    pub editors: EditorsV2,
    #[serde(default)]
    pub terminals: TerminalsV2,
    #[serde(default)]
    pub notifications: crate::config::NotificationsConfig,
    #[serde(default)]
    pub privacy: PrivacyV2,
    #[serde(default)]
    pub adapters: AdaptersV2,
    #[serde(default)]
    pub drop: DropV2,
    #[serde(default)]
    pub shortcuts: ShortcutsV2,
    /// M78 T3: per-host forge provider overrides (`[forge]`).
    #[serde(default)]
    pub forge: ForgeV2,
    /// M209 T1/T3 (`docs/milestones/M209.md`): trusted SSH-forwarded hosts
    /// (`[remote]`), off by default — the daemon builds the remote host
    /// trust registry from this section.
    #[serde(default)]
    pub remote: RemoteV2,
    /// M15 T1: structured logging (`[logs]`) — format, levels, rotation,
    /// redaction. Not present in v1 (M15 adopts the new section).
    #[serde(default)]
    pub logs: crate::config::LogsConfig,
    /// M80 (`docs/milestones/M80.md`): issue and ticket linking
    /// (`[issue_links]`) — the configurable key patterns plus the
    /// optional Linear/Jira connectors. Every field defaults to off
    /// (M80 A2: connectors are optional and off by default).
    #[serde(default)]
    pub issue_links: crate::issues::IssueLinkConfig,
    /// M190 T3 (`docs/milestones/M190.md`): the matcher's embedding
    /// opt-in (`[matching]`) — off by default.
    #[serde(default)]
    pub matching: MatchingV2,
}

fn default_daemon() -> crate::config::DaemonConfig {
    crate::config::DaemonConfig {
        socket_path: default_socket_path(),
        protocol_v1_shim: true,
    }
}

impl Default for ConfigV2 {
    fn default() -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            repos: ReposV2::default(),
            daemon: default_daemon(),
            editors: EditorsV2::default(),
            terminals: TerminalsV2::default(),
            notifications: crate::config::NotificationsConfig::default(),
            privacy: PrivacyV2::default(),
            adapters: AdaptersV2::default(),
            drop: DropV2::default(),
            shortcuts: ShortcutsV2::default(),
            forge: ForgeV2::default(),
            remote: RemoteV2::default(),
            logs: crate::config::LogsConfig::default(),
            issue_links: crate::issues::IssueLinkConfig::default(),
            matching: MatchingV2::default(),
        }
    }
}

/// A typed parse/validation error with the exact source position (A1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    pub message: String,
    pub line: Option<usize>,
    pub column: Option<usize>,
}

pub use crate::config_edit::{
    load_layered_for_paths, migrate_v1_to_v2, persist_v1_projection, set_value_preserving,
    write_atomic,
};

// The layering machinery moved to [`crate::config_layers`] (M1 A3 budget
// split); the public paths stay on `config_v2` for compatibility.
pub use crate::config_layers::{
    LoadOutcome, LoadReport, PartialSections, RuntimeOverrides, v1_specified,
};
