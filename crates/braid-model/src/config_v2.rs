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
    /// M100 T1/T3 (`docs/milestones/M100.md`): the Spotlight donation
    /// gate — titles/metadata only, opt-in (defaults **off**, T4),
    /// deletion on removal.
    #[serde(default)]
    pub spotlight_indexing: bool,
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

/// `[review]` in v2 — M142 T3 (`docs/milestones/M142.md`: "Trigger
/// options: manual, on apply, on artifact received (if opted in)"):
/// the daemon's auto-review opt-in. Defaults **off** (INV-09 least
/// privilege) — artifacts arriving never spawn subprocesses until the
/// user opts in; the CLI's manual verb and `apply --review` stay
/// always available.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewV2 {
    /// Run the M142 review loop for artifacts that carry an apply
    /// mapping when `artifact.applied` / `artifact.received` events
    /// land. Defaults **off**.
    #[serde(default)]
    pub auto_trigger: bool,
}

/// `[cli_capture]` in v2 — M153 (`docs/milestones/M153.md`: "Watch
/// worktrees of CLI sessions; snapshot changes at turn boundaries as
/// artifacts"): the daemon turns each ASP turn boundary (a CLI session
/// leaving `Working`) into a reviewable patch artifact. On by default —
/// the capture is a read-only git snapshot of work the agent already
/// did, bounded by the patch cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliCaptureV2 {
    /// Capture CLI turn boundaries at all. Defaults **on** (`true`).
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// The per-turn patch cap in bytes (T3: "Respect large/binary
    /// limits"); an over-cap snapshot is truncated with a visible marker.
    #[serde(default = "default_max_patch_bytes")]
    pub max_patch_bytes: usize,
}

impl Default for CliCaptureV2 {
    fn default() -> Self {
        Self {
            enabled: true,
            max_patch_bytes: default_max_patch_bytes(),
        }
    }
}

/// The `enabled` default (`true` — the M153 core behavior).
fn default_true() -> bool {
    true
}

/// The patch-cap default: 8 MiB per turn snapshot.
const fn default_max_patch_bytes() -> usize {
    8 * 1024 * 1024
}

impl CliCaptureV2 {
    /// Validates the section (T2): the cap must be a real bound.
    ///
    /// # Errors
    ///
    /// A message naming the offending field when a bound is violated.
    pub fn validate(&self) -> Result<(), String> {
        const MAX_PATCH_BYTES_CEILING: usize = 64 * 1024 * 1024;
        if self.max_patch_bytes == 0 {
            return Err("cli_capture.max_patch_bytes: must be greater than zero".to_string());
        }
        if self.max_patch_bytes > MAX_PATCH_BYTES_CEILING {
            return Err(format!(
                "cli_capture.max_patch_bytes: must not exceed {MAX_PATCH_BYTES_CEILING}"
            ));
        }
        Ok(())
    }
}

/// `[mcp]` in v2 — M197 T1 (`docs/milestones/M197.md`: "Configure
/// servers (stdio/HTTP) with sandboxing and per-tool permissions"):
/// the user-configured MCP servers rules may call through the
/// `mcp.call` action. Empty by default — the bridge is off until an
/// operator lists servers, and every listed tool call stays local
/// (INV-08).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpV2 {
    /// The user-configured MCP servers (T1). Empty = the bridge denies
    /// every `mcp.call` (A1/A2: nothing runs without configuration).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<McpServerV2>,
}

impl McpV2 {
    /// Validates the section (T1): unique non-empty server names,
    /// transport endpoints well-formed, and the T1 timeouts and output
    /// limits inside their mandatory bounds.
    ///
    /// # Errors
    ///
    /// A message naming the offending field when any server entry is
    /// malformed.
    pub fn validate(&self) -> Result<(), String> {
        let mut seen = std::collections::BTreeSet::new();
        for server in &self.servers {
            if server.name.trim().is_empty() {
                return Err("mcp.servers[].name must not be empty".to_string());
            }
            if !seen.insert(server.name.clone()) {
                return Err(format!(
                    "mcp.servers: duplicate server name {:?}",
                    server.name
                ));
            }
            match &server.transport {
                McpTransportV2::Stdio { command, .. } => {
                    if command.trim().is_empty() {
                        return Err(format!(
                            "mcp.servers.{}.transport.stdio: command must not be empty",
                            server.name
                        ));
                    }
                }
                McpTransportV2::Http { url } => {
                    if !(url.starts_with("http://") || url.starts_with("https://")) {
                        return Err(format!(
                            "mcp.servers.{}.transport.http: url must be http(s), got {url:?}",
                            server.name
                        ));
                    }
                }
            }
            if server.timeout_ms == 0 || server.timeout_ms > MCP_MAX_TIMEOUT_MS {
                return Err(format!(
                    "mcp.servers.{}.timeout_ms must be 1..={} (got {})",
                    server.name, MCP_MAX_TIMEOUT_MS, server.timeout_ms
                ));
            }
            if server.max_output_bytes == 0 || server.max_output_bytes > MCP_MAX_OUTPUT_BYTES {
                return Err(format!(
                    "mcp.servers.{}.max_output_bytes must be 1..={} (got {})",
                    server.name, MCP_MAX_OUTPUT_BYTES, server.max_output_bytes
                ));
            }
        }
        Ok(())
    }
}

/// The M197 timeout ceiling (ms): a `mcp.call` never wedges a rule for
/// longer than two minutes (T1: "timeouts ... are mandatory").
pub const MCP_MAX_TIMEOUT_MS: u64 = 120_000;

/// The M197 output ceiling (bytes): tool output is data (A1) and is
/// capped before it ever reaches an audit line (T1: "output limits").
pub const MCP_MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;

/// One user-configured MCP server (T1): the transport, the per-tool
/// allowlist (A1: only allow-listed tools run) and the mandatory
/// timeout/output bounds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerV2 {
    /// The stable server name a rule's `mcp.call` argument references.
    pub name: String,
    /// The transport (T1: stdio or HTTP; the call runs locally).
    pub transport: McpTransportV2,
    /// The per-tool allowlist (A1). Empty = no tool may run.
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    /// The call timeout in ms (T1; default 10 s, bounded by
    /// [`MCP_MAX_TIMEOUT_MS`]).
    #[serde(default = "default_mcp_timeout_ms")]
    pub timeout_ms: u64,
    /// The output cap in bytes (T1; default 256 KiB, bounded by
    /// [`MCP_MAX_OUTPUT_BYTES`]).
    #[serde(default = "default_mcp_max_output_bytes")]
    pub max_output_bytes: usize,
}

fn default_mcp_timeout_ms() -> u64 {
    10_000
}

fn default_mcp_max_output_bytes() -> usize {
    256 * 1024
}

/// The M197 transport endpoint (T1: "stdio/HTTP"). Both stay local: the
/// stdio argv spawns a process directly (never a shell, INV-01), the
/// HTTP endpoint is the operator's own local server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum McpTransportV2 {
    /// Spawn the MCP server process and speak JSON-RPC over its stdio.
    Stdio {
        /// The executable path (argv direct, never a shell).
        command: String,
        /// The argv elements (no shell interpolation).
        #[serde(default)]
        args: Vec<String>,
    },
    /// POST JSON-RPC to a local HTTP endpoint.
    Http {
        /// The server URL (http/https; validated in [`McpV2::validate`]).
        url: String,
    },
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
    /// M197 T1 (`docs/milestones/M197.md`): the MCP client bridge's
    /// user-configured servers (`[mcp]`) — empty by default, the bridge
    /// denies every `mcp.call` until an operator lists servers.
    #[serde(default)]
    pub mcp: McpV2,
    /// M142 T3 (`docs/milestones/M142.md`): the review auto-trigger
    /// opt-in (`[review]`) — off by default.
    #[serde(default)]
    pub review: ReviewV2,
    /// M153 (`docs/milestones/M153.md`): the CLI turn-boundary capture
    /// (`[cli_capture]`) — on by default, the patch cap bounds each
    /// snapshot.
    #[serde(default)]
    pub cli_capture: CliCaptureV2,
    /// M156 T1 (`docs/milestones/M156.md`): the retention/cleanup
    /// policies, the janitor cadence and the undo window (`[storage]`).
    #[serde(default)]
    pub storage: StorageV2,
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
            mcp: McpV2::default(),
            review: ReviewV2::default(),
            cli_capture: CliCaptureV2::default(),
            storage: StorageV2::default(),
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
    RESETTABLE_SECTIONS, config_changed_keys, load_layered_for_paths, migrate_v1_to_v2,
    parse_config_document, persist_v1_projection, reset_sections_document, set_shortcut_binding,
    set_value_preserving, write_atomic,
};

// The layering machinery moved to [`crate::config_layers`] (M1 A3 budget
// split); the public paths stay on `config_v2` for compatibility.
pub use crate::config_layers::{
    LoadOutcome, LoadReport, PartialSections, RuntimeOverrides, v1_specified,
};

// M96 T1: the per-section provenance the settings panes render ("effective
// values and their source layer") rides the loader's own inputs.
pub use crate::config_provenance::{ConfigSectionLayer, ConfigSectionProvenance};

// M156 T1: the `[storage]` section lives in its own module (the M1 A3
// budget-split convention); the public path stays on `config_v2`.
pub use crate::config_storage::StorageV2;
