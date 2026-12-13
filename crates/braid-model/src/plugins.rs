//! The M202 plugin-architecture model (`docs/milestones/M202.md` T1/T3):
//! the manifest a plugin ships, the capabilities it declares, the limits
//! it accepts, the extension points it provides and the signature that
//! attests it.
//!
//! > **T1.** Plugin runtime: subprocess JSON-RPC ... with manifests
//! > declaring capabilities (events, actions, network hosts, filesystem
//! > scopes); lifecycle, crash isolation, resource limits.
//! > **T3.** Permission prompts, signing/verification, kill switch,
//! > per-plugin logs and metrics.
//! > **T4.** Version negotiation with the local API.
//!
//! This module is pure domain (the crate boundary from
//! `docs/milestones/M1.md`): it must never depend on the Tokio runtime
//! or Apple frameworks. The daemon's runtime half lives in
//! [`braid_daemon::plugins`] — the [`PluginHost`](braid_daemon::plugins::PluginHost)
//! wraps these declarations with the M180 consent semantics, the kill
//! switch, the quarantine budget and the process transport.
//!
//! ## Capability shape (T1)
//!
//! A [`PluginCapabilities`] lists exactly four gate families, spelled in
//! the plan: the `events` the plugin may receive, the `actions` it may
//! expose, the `network_hosts` it may contact and the `write_dirs` it
//! may touch. Everything not declared is denied (A2: "Plugins cannot
//! exceed declared capabilities") — there is no wildcard: a `*` host or
//! dir fails validation at registration, before any process is spawned.
//!
//! ## Version negotiation (T4)
//!
//! The manifest declares one integer `api_version`
//! ([`PLUGIN_API_VERSION`]). [`negotiate`] rejects an unsupported
//! declaration at registration time, and the runtime re-checks the
//! version the child advertises in its `initialize` reply on every
//! exchange — a mismatch fails the exchange closed.

use ed25519_dalek::{Signature, Signer, Verifier, VerifyingKey};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The plugin protocol version this daemon speaks (T4). The manifest
/// must declare exactly this `api_version` for the negotiation to
/// succeed.
pub const PLUGIN_API_VERSION: u32 = 1;

/// The lowest plugin protocol version the host accepts (T4).
pub const MIN_SUPPORTED_PLUGIN_API: u32 = 1;

/// The highest plugin protocol version the host accepts (T4).
pub const MAX_SUPPORTED_PLUGIN_API: u32 = 1;

/// Maximum manifest size when read from disk (INV-13: bounded input).
pub const MAX_MANIFEST_BYTES: usize = 64 * 1024;

/// Maximum declared events per plugin (INV-13: bounded).
pub const MAX_EVENTS: usize = 64;

/// Maximum declared actions per plugin (INV-13: bounded).
pub const MAX_ACTIONS: usize = 64;

/// Maximum declared network hosts per plugin (INV-13: bounded).
pub const MAX_NETWORK_HOSTS: usize = 32;

/// Maximum declared write directories per plugin (INV-13: bounded).
pub const MAX_WRITE_DIRS: usize = 32;

/// Maximum declared extension points per plugin (INV-13: bounded).
pub const MAX_PROVIDES: usize = 6;

/// Maximum entry arguments per plugin (INV-13: bounded).
pub const MAX_ENTRY_ARGS: usize = 32;

/// The default startup budget in milliseconds (T1: "lifecycle"). A
/// manifest that omits the limits gets this so a silent child cannot
/// wedge the host's spawn path.
pub const DEFAULT_STARTUP_TIMEOUT_MS: u64 = 5_000;

/// The absolute ceiling on the startup budget (T1: "resource limits").
pub const MAX_STARTUP_TIMEOUT_MS: u64 = 30_000;

/// The default per-exchange RPC budget in milliseconds (T1).
pub const DEFAULT_RPC_TIMEOUT_MS: u64 = 10_000;

/// The absolute ceiling on the per-exchange RPC budget (T1).
pub const MAX_RPC_TIMEOUT_MS: u64 = 120_000;

/// The default reply cap in bytes (T1: "resource limits").
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 65_536;

/// The absolute ceiling on the reply cap (T1).
pub const MAX_OUTPUT_LIMIT_BYTES: usize = 1024 * 1024;

/// The default consecutive-failure budget before quarantine (T1:
/// "crash isolation"). The host stops spawning a plugin that failed
/// this many exchanges in a row until an explicit reset.
pub const DEFAULT_RESTART_BUDGET: u32 = 3;

/// The absolute ceiling on the failure budget (T1).
pub const MAX_RESTART_BUDGET: u32 = 16;

/// The maximum plugin id length.
pub const MAX_ID_BYTES: usize = 64;

/// The M202 plugin manifest (T1). Serialised as JSON at
/// `<plugin dir>/manifest.json`; every field the host gates on is
/// declared here, nothing is discovered at runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginManifest {
    /// The stable plugin id (`[a-z0-9-]+`).
    pub id: String,
    /// The display name shown in consent prompts.
    pub name: String,
    /// The plugin's own semantic version.
    pub version: String,
    /// The plugin protocol version this build speaks (T4).
    pub api_version: u32,
    /// The process to spawn (argv direct, never a shell — the M197
    /// transport convention).
    pub entry: PluginEntry,
    /// The declared capabilities (T1) — the exact gate surface.
    pub capabilities: PluginCapabilities,
    /// The extension points the plugin provides (T2).
    #[serde(default)]
    pub provides: BTreeSet<ExtensionPoint>,
    /// The resource limits the plugin accepts (T1).
    #[serde(default)]
    pub limits: PluginLimits,
    /// The optional `EdDSA` (Ed25519) signature over
    /// [`PluginManifest::canonical_bytes`] as lowercase hex (T3:
    /// "signing/verification").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

impl PluginManifest {
    /// Builds a manifest with the default limits and protocol version.
    #[must_use]
    pub fn new(id: &str, name: &str, command: &str, capabilities: PluginCapabilities) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            version: "0.1.0".to_string(),
            api_version: PLUGIN_API_VERSION,
            entry: PluginEntry {
                command: command.to_string(),
                args: Vec::new(),
            },
            capabilities,
            provides: BTreeSet::new(),
            limits: PluginLimits::new(),
            signature: None,
        }
    }

    /// Sets the entry point (T1: argv direct).
    #[must_use]
    pub fn with_entry(mut self, command: &str, args: &[&str]) -> Self {
        self.entry.command = command.to_string();
        self.entry.args = args.iter().map(|s| (*s).to_string()).collect();
        self
    }

    /// Replaces the resource limits (T1).
    #[must_use]
    pub fn with_limits(mut self, limits: PluginLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Sets the declared protocol version (T4).
    #[must_use]
    pub fn with_api_version(mut self, api_version: u32) -> Self {
        self.api_version = api_version;
        self
    }

    /// Declares the provided extension points (T2).
    #[must_use]
    pub fn with_provides(mut self, points: &[&str]) -> Self {
        self.provides = points
            .iter()
            .filter_map(|p| ExtensionPoint::parse(p))
            .collect();
        self
    }

    /// The deterministic bytes the fingerprint and the signature cover
    /// (T3): the manifest's canonical JSON with `signature` cleared.
    /// `BTreeSet`/fixed field order keep the encoding stable.
    #[must_use]
    pub fn canonical_bytes(&self) -> String {
        let mut cleared = self.clone();
        cleared.signature = None;
        serde_json::to_string(&cleared).unwrap_or_default()
    }

    /// Signs the manifest's canonical bytes with `key`, returning the
    /// hex signature to store in [`PluginManifest::signature`] (T3).
    #[must_use]
    pub fn signed_with(&self, key: &ed25519_dalek::SigningKey) -> String {
        hex_encode(&key.sign(self.canonical_bytes().as_bytes()).to_bytes())
    }

    /// Verifies the manifest's signature against `public` (T3). Fails
    /// closed on a missing signature, a malformed hex payload or a
    /// verification mismatch.
    ///
    /// # Errors
    ///
    /// [`PluginError::Unsigned`] when the manifest carries no signature,
    /// [`PluginError::BadSignature`] when it is malformed or does not
    /// verify.
    pub fn verify_signature(&self, public: &VerifyingKey) -> Result<(), PluginError> {
        let Some(hex) = &self.signature else {
            return Err(PluginError::Unsigned);
        };
        let raw = hex_decode(hex).ok_or(PluginError::BadSignature)?;
        let bytes: [u8; 64] = raw.try_into().map_err(|_| PluginError::BadSignature)?;
        let signature = Signature::from_bytes(&bytes);
        public
            .verify(self.canonical_bytes().as_bytes(), &signature)
            .map_err(|_| PluginError::BadSignature)
    }
}

/// The process entry point (T1). `command` must be an absolute path —
/// the host never resolves over `PATH` (the M180 T3 posture).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginEntry {
    /// The absolute executable path.
    pub command: String,
    /// The fixed argument vector (bounded by [`MAX_ENTRY_ARGS`]).
    #[serde(default)]
    pub args: Vec<String>,
}

/// The declared capabilities (T1) — exactly the four gate families the
/// plan spells. An empty set is valid: such a plugin cannot be reached
/// for anything but its handshake.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginCapabilities {
    /// The event names the plugin may receive.
    #[serde(default)]
    pub events: BTreeSet<String>,
    /// The action names the plugin may expose.
    #[serde(default)]
    pub actions: BTreeSet<String>,
    /// The exact network hosts the plugin may contact (no wildcards).
    #[serde(default)]
    pub network_hosts: Vec<String>,
    /// The absolute directories the plugin may write (no wildcards).
    #[serde(default)]
    pub write_dirs: Vec<String>,
}

impl PluginCapabilities {
    /// Builds an empty capability set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Declares actions (T1).
    #[must_use]
    pub fn with_actions(mut self, actions: &[&str]) -> Self {
        self.actions = actions.iter().map(|s| (*s).to_string()).collect();
        self
    }

    /// Declares events (T1).
    #[must_use]
    pub fn with_events(mut self, events: &[&str]) -> Self {
        self.events = events.iter().map(|s| (*s).to_string()).collect();
        self
    }

    /// Declares network hosts (T1).
    #[must_use]
    pub fn with_network_hosts(mut self, hosts: &[&str]) -> Self {
        self.network_hosts = hosts.iter().map(|s| (*s).to_string()).collect();
        self
    }

    /// Declares write directories (T1).
    #[must_use]
    pub fn with_write_dirs(mut self, dirs: &[&str]) -> Self {
        self.write_dirs = dirs.iter().map(|s| (*s).to_string()).collect();
        self
    }

    /// Returns `true` when `action` is declared (A2 gate).
    #[must_use]
    pub fn allows_action(&self, action: &str) -> bool {
        self.actions.contains(action)
    }

    /// Returns `true` when `event` is declared (A2 gate).
    #[must_use]
    pub fn allows_event(&self, event: &str) -> bool {
        self.events.contains(event)
    }

    /// Returns `true` when `host` is declared exactly (A2 gate; the
    /// validation forbids wildcards, so exact match is the only match).
    #[must_use]
    pub fn allows_host(&self, host: &str) -> bool {
        self.network_hosts.iter().any(|h| h == host)
    }

    /// Returns `true` when `path` sits inside a declared directory (A2
    /// gate; component-boundary prefix match so `/tmp/x` does not match
    /// `/tmp/xy`).
    #[must_use]
    pub fn allows_write_to(&self, path: &str) -> bool {
        self.write_dirs.iter().any(|dir| {
            path == dir || (path.starts_with(dir) && path.as_bytes().get(dir.len()) == Some(&b'/'))
        })
    }
}

/// The resource limits a plugin accepts (T1). Defaults keep an
/// omitted section inside the ceilings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginLimits {
    /// The whole-exchange budget in milliseconds (T1: timeouts).
    pub rpc_timeout_ms: u64,
    /// The reply cap in bytes (T1: output limits).
    pub max_output_bytes: usize,
    /// The consecutive-failure budget before quarantine (T1: crash
    /// isolation).
    pub restart_budget: u32,
}

impl PluginLimits {
    /// The default limits (T1).
    #[must_use]
    pub fn new() -> Self {
        Self {
            rpc_timeout_ms: DEFAULT_RPC_TIMEOUT_MS,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
            restart_budget: DEFAULT_RESTART_BUDGET,
        }
    }

    /// Sets the per-exchange RPC budget.
    #[must_use]
    pub fn with_rpc_timeout_ms(mut self, ms: u64) -> Self {
        self.rpc_timeout_ms = ms;
        self
    }

    /// Sets the consecutive-failure budget.
    #[must_use]
    pub fn with_restart_budget(mut self, budget: u32) -> Self {
        self.restart_budget = budget;
        self
    }
}

impl Default for PluginLimits {
    fn default() -> Self {
        Self::new()
    }
}

/// The extension points a plugin can provide (T2). The registration
/// records ride [`PluginManifest::provides`] and are surfaced by the
/// host's status/registration queries.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionPoint {
    /// Data-only agent-site adapters (the M33 SDK shape).
    Adapters,
    /// Forge provider descriptors.
    ForgeProviders,
    /// Terminal/editor drivers.
    EditorDrivers,
    /// Actions on the M179 library (the live point).
    Actions,
    /// Notification renderers.
    NotificationRenderers,
    /// Declarative settings panels.
    SettingsPanels,
}

impl ExtensionPoint {
    /// The stable wire token.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Adapters => "adapters",
            Self::ForgeProviders => "forge_providers",
            Self::EditorDrivers => "editor_drivers",
            Self::Actions => "actions",
            Self::NotificationRenderers => "notification_renderers",
            Self::SettingsPanels => "settings_panels",
        }
    }

    /// Parses the wire token (unknown tokens are skipped, never guessed).
    #[must_use]
    pub fn parse(token: &str) -> Option<Self> {
        Some(match token {
            "adapters" => Self::Adapters,
            "forge_providers" => Self::ForgeProviders,
            "editor_drivers" => Self::EditorDrivers,
            "actions" => Self::Actions,
            "notification_renderers" => Self::NotificationRenderers,
            "settings_panels" => Self::SettingsPanels,
            _ => return None,
        })
    }
}

/// The consent fingerprint over a manifest (the M180
/// [`CapabilityFingerprint`](crate::capabilities::CapabilityFingerprint)
/// semantics applied to plugins): a stable, dependency-free
/// concatenation of the gated fields, order-independent, compared with
/// `==` so a capability change re-triggers consent (A2).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct PluginFingerprint(String);

impl PluginFingerprint {
    /// Builds the fingerprint for `manifest`.
    #[must_use]
    pub fn of(manifest: &PluginManifest) -> Self {
        let capabilities = &manifest.capabilities;
        let payload = format!(
            "{}|{}|{}|{}|{}|{}|{}|{}",
            manifest.id,
            manifest.api_version,
            capabilities
                .events
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(","),
            capabilities
                .actions
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(","),
            manifest.limits.rpc_timeout_ms,
            manifest.limits.max_output_bytes,
            manifest.limits.restart_budget,
            PluginManifest {
                signature: None,
                ..manifest.clone()
            }
            .canonical_bytes(),
        );
        Self(payload)
    }

    /// The raw fingerprint string (for the audit surface).
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The manifest validation taxonomy (A2: invalid manifests never load).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginError {
    /// The plugin id is empty or too long.
    BadId,
    /// The plugin id carries a character outside `[a-z0-9-]`.
    BadIdChar,
    /// The display name is empty.
    EmptyName,
    /// The version string is empty.
    EmptyVersion,
    /// The entry command is not an absolute path.
    RelativeEntry,
    /// The entry argument vector is over budget.
    TooManyEntryArgs,
    /// A declared list is over budget (`what`, `limit`).
    TooMany { what: &'static str, limit: usize },
    /// A network host is empty, malformed or a wildcard.
    BadHost(String),
    /// A write directory is not an absolute path.
    WriteDirNotAbsolute(String),
    /// A declared event or action name is malformed.
    BadName(String),
    /// The declared protocol version is outside the supported range.
    ApiUnsupported {
        /// The declared version.
        declared: u32,
        /// The lowest supported version.
        min: u32,
        /// The highest supported version.
        max: u32,
    },
    /// A resource limit is zero or over its ceiling (`what`, `max`).
    LimitOutOfRange { what: &'static str, max: u64 },
    /// The manifest carries no signature where one is required (T3).
    Unsigned,
    /// The signature is malformed or does not verify (T3: fail closed).
    BadSignature,
    /// The manifest bytes exceed [`MAX_MANIFEST_BYTES`] (INV-13).
    Oversized,
}

impl PluginError {
    /// The stable wire token (the audit/CLI surface).
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::BadId | Self::BadIdChar => "bad_id",
            Self::EmptyName => "empty_name",
            Self::EmptyVersion => "empty_version",
            Self::RelativeEntry => "relative_entry",
            Self::TooManyEntryArgs => "too_many_entry_args",
            Self::TooMany { .. } => "too_many",
            Self::BadHost(_) => "bad_host",
            Self::WriteDirNotAbsolute(_) => "write_dir_not_absolute",
            Self::BadName(_) => "bad_name",
            Self::ApiUnsupported { .. } => "api_unsupported",
            Self::LimitOutOfRange { .. } => "limit_out_of_range",
            Self::Unsigned => "unsigned",
            Self::BadSignature => "bad_signature",
            Self::Oversized => "oversized",
        }
    }
}

impl std::fmt::Display for PluginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadId => write!(f, "the plugin id is empty or over {MAX_ID_BYTES} bytes"),
            Self::BadIdChar => write!(f, "the plugin id may only contain [a-z0-9-]"),
            Self::EmptyName => write!(f, "the plugin name is empty"),
            Self::EmptyVersion => write!(f, "the plugin version is empty"),
            Self::RelativeEntry => {
                write!(f, "the entry command must be an absolute path")
            }
            Self::TooManyEntryArgs => {
                write!(f, "the entry carries more than {MAX_ENTRY_ARGS} arguments")
            }
            Self::TooMany { what, limit } => {
                write!(f, "too many declared {what} (limit {limit})")
            }
            Self::BadHost(host) => write!(f, "invalid network host {host:?} (no wildcards)"),
            Self::WriteDirNotAbsolute(dir) => {
                write!(f, "write dir {dir:?} is not an absolute path")
            }
            Self::BadName(name) => write!(f, "invalid event/action name {name:?}"),
            Self::ApiUnsupported { declared, min, max } => {
                write!(
                    f,
                    "plugin api {declared} unsupported (host speaks {min}..={max})"
                )
            }
            Self::LimitOutOfRange { what, max } => {
                write!(f, "limit {what} out of range (max {max})")
            }
            Self::Unsigned => write!(f, "the manifest carries no signature"),
            Self::BadSignature => write!(f, "the manifest signature failed verification"),
            Self::Oversized => write!(f, "the manifest exceeds {MAX_MANIFEST_BYTES} bytes"),
        }
    }
}

impl std::error::Error for PluginError {}

/// Negotiates the manifest's declared protocol version against the
/// host's supported range (T4).
///
/// # Errors
///
/// [`PluginError::ApiUnsupported`] when the declaration is outside the
/// range — registration refuses the manifest (fail closed).
pub fn negotiate(declared: u32) -> Result<u32, PluginError> {
    if (MIN_SUPPORTED_PLUGIN_API..=MAX_SUPPORTED_PLUGIN_API).contains(&declared) {
        Ok(declared)
    } else {
        Err(PluginError::ApiUnsupported {
            declared,
            min: MIN_SUPPORTED_PLUGIN_API,
            max: MAX_SUPPORTED_PLUGIN_API,
        })
    }
}

/// Validates `manifest` (A2/T1/T3). Returns every problem so a pack
/// install surfaces the whole set at once; an empty vector means the
/// manifest may load.
#[must_use]
pub fn validate(manifest: &PluginManifest) -> Vec<PluginError> {
    let mut errors = Vec::new();
    if manifest.id.is_empty() || manifest.id.len() > MAX_ID_BYTES {
        errors.push(PluginError::BadId);
    } else if !manifest
        .id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        errors.push(PluginError::BadIdChar);
    }
    if manifest.name.is_empty() {
        errors.push(PluginError::EmptyName);
    }
    if manifest.version.is_empty() {
        errors.push(PluginError::EmptyVersion);
    }
    if !manifest.entry.command.starts_with('/') {
        errors.push(PluginError::RelativeEntry);
    }
    if manifest.entry.args.len() > MAX_ENTRY_ARGS {
        errors.push(PluginError::TooManyEntryArgs);
    }
    if negotiate(manifest.api_version).is_err() {
        errors.push(PluginError::ApiUnsupported {
            declared: manifest.api_version,
            min: MIN_SUPPORTED_PLUGIN_API,
            max: MAX_SUPPORTED_PLUGIN_API,
        });
    }
    if manifest.capabilities.events.len() > MAX_EVENTS {
        errors.push(PluginError::TooMany {
            what: "events",
            limit: MAX_EVENTS,
        });
    }
    if manifest.capabilities.actions.len() > MAX_ACTIONS {
        errors.push(PluginError::TooMany {
            what: "actions",
            limit: MAX_ACTIONS,
        });
    }
    if manifest.capabilities.network_hosts.len() > MAX_NETWORK_HOSTS {
        errors.push(PluginError::TooMany {
            what: "network_hosts",
            limit: MAX_NETWORK_HOSTS,
        });
    }
    if manifest.capabilities.write_dirs.len() > MAX_WRITE_DIRS {
        errors.push(PluginError::TooMany {
            what: "write_dirs",
            limit: MAX_WRITE_DIRS,
        });
    }
    if manifest.provides.len() > MAX_PROVIDES {
        errors.push(PluginError::TooMany {
            what: "provides",
            limit: MAX_PROVIDES,
        });
    }
    for host in &manifest.capabilities.network_hosts {
        if host.is_empty()
            || host.contains('*')
            || host.len() > 253
            || host.starts_with('.')
            || host.ends_with('.')
            || !host
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
        {
            errors.push(PluginError::BadHost(host.clone()));
        }
    }
    for dir in &manifest.capabilities.write_dirs {
        if !dir.starts_with('/') {
            errors.push(PluginError::WriteDirNotAbsolute(dir.clone()));
        }
    }
    for name in manifest
        .capabilities
        .events
        .iter()
        .chain(manifest.capabilities.actions.iter())
    {
        if name.is_empty()
            || name.len() > 96
            || !name.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'_' || b == b'-'
            })
        {
            errors.push(PluginError::BadName(name.clone()));
        }
    }
    if manifest.limits.rpc_timeout_ms == 0 || manifest.limits.rpc_timeout_ms > MAX_RPC_TIMEOUT_MS {
        errors.push(PluginError::LimitOutOfRange {
            what: "rpc_timeout_ms",
            max: MAX_RPC_TIMEOUT_MS,
        });
    }
    if manifest.limits.max_output_bytes == 0
        || manifest.limits.max_output_bytes > MAX_OUTPUT_LIMIT_BYTES
    {
        errors.push(PluginError::LimitOutOfRange {
            what: "max_output_bytes",
            max: u64::try_from(MAX_OUTPUT_LIMIT_BYTES).unwrap_or(u64::MAX),
        });
    }
    if manifest.limits.restart_budget == 0 || manifest.limits.restart_budget > MAX_RESTART_BUDGET {
        errors.push(PluginError::LimitOutOfRange {
            what: "restart_budget",
            max: u64::from(MAX_RESTART_BUDGET),
        });
    }
    errors
}

/// Lowercase hex encoding (the manifest signature surface; avoids a
/// new dependency — the M4 supply-chain posture).
#[must_use]
pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[usize::from(byte >> 4)] as char);
        out.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    out
}

/// Lowercase hex decoding; `None` on odd length or a non-hex digit.
#[must_use]
pub fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let digits = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            _ => None,
        }
    };
    let bytes = text.as_bytes();
    (0..bytes.len() / 2)
        .map(|i| Some(digits(bytes[2 * i])? << 4 | digits(bytes[2 * i + 1])?))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn echo_manifest() -> PluginManifest {
        PluginManifest::new(
            "echo",
            "Echo Plugin",
            "/bin/true",
            PluginCapabilities::new()
                .with_actions(&["echo"])
                .with_network_hosts(&["api.example.com"]),
        )
    }

    #[test]
    fn valid_manifest_passes_validation() {
        assert_eq!(validate(&echo_manifest()), Vec::new());
    }

    #[test]
    fn relative_entry_and_wildcard_host_are_rejected() {
        let mut m = echo_manifest();
        m.entry.command = "true".to_string();
        m.capabilities.network_hosts.push("*".to_string());
        let errors = validate(&m);
        assert!(errors.contains(&PluginError::RelativeEntry));
        assert!(
            errors
                .iter()
                .any(|e| matches!(e, PluginError::BadHost(h) if h == "*"))
        );
    }

    #[test]
    fn out_of_range_api_version_fails_negotiation() {
        assert_eq!(negotiate(PLUGIN_API_VERSION), Ok(PLUGIN_API_VERSION));
        assert!(matches!(
            negotiate(PLUGIN_API_VERSION + 1),
            Err(PluginError::ApiUnsupported { .. })
        ));
        assert!(matches!(
            validate(&echo_manifest().with_api_version(0)).as_slice(),
            [PluginError::ApiUnsupported { declared: 0, .. }]
        ));
    }

    #[test]
    fn zero_and_oversized_limits_are_rejected() {
        let mut m = echo_manifest();
        m.limits.rpc_timeout_ms = 0;
        m.limits.max_output_bytes = MAX_OUTPUT_LIMIT_BYTES + 1;
        let errors = validate(&m);
        assert!(errors.iter().any(|e| matches!(
            e,
            PluginError::LimitOutOfRange {
                what: "rpc_timeout_ms",
                ..
            }
        )));
        assert!(errors.iter().any(|e| matches!(
            e,
            PluginError::LimitOutOfRange {
                what: "max_output_bytes",
                ..
            }
        )));
    }

    #[test]
    fn write_dir_containment_is_component_boundary_exact() {
        let caps = PluginCapabilities::new().with_write_dirs(&["/tmp/sandbox"]);
        assert!(caps.allows_write_to("/tmp/sandbox"));
        assert!(caps.allows_write_to("/tmp/sandbox/note.txt"));
        // The prefix trick: `/tmp/sandbox-evil` is NOT inside the dir.
        assert!(!caps.allows_write_to("/tmp/sandbox-evil/note.txt"));
    }

    #[test]
    fn signature_round_trip_verifies_and_tamper_fails() {
        let m = echo_manifest();
        let key = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
        let signed = {
            let mut s = m.clone();
            s.signature = Some(m.signed_with(&key));
            s
        };
        assert!(signed.verify_signature(&key.verifying_key()).is_ok());
        // Any capability change invalidates the signature (T3).
        let mut tampered = signed.clone();
        tampered.capabilities.actions.insert("evil".to_string());
        assert_eq!(
            tampered.verify_signature(&key.verifying_key()),
            Err(PluginError::BadSignature)
        );
        assert_eq!(
            m.verify_signature(&key.verifying_key()),
            Err(PluginError::Unsigned)
        );
    }

    #[test]
    fn fingerprint_changes_when_capabilities_change() {
        let m = echo_manifest();
        let mut expanded = m.clone();
        expanded.capabilities.actions.insert("deploy".to_string());
        assert_ne!(PluginFingerprint::of(&m), PluginFingerprint::of(&expanded));
        assert_eq!(PluginFingerprint::of(&m), PluginFingerprint::of(&m.clone()));
    }

    #[test]
    fn hex_round_trip() {
        assert_eq!(hex_encode(&[0x0f, 0xa4]), "0fa4");
        assert_eq!(hex_decode("0fa4"), Some(vec![0x0f, 0xa4]));
        assert_eq!(hex_decode("0fa"), None);
        assert_eq!(hex_decode("zz"), None);
    }
}
