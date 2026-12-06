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

use crate::config::{BraidConfig, default_ignore, default_socket_path};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The schema version this module reads and writes.
pub const CONFIG_SCHEMA_VERSION: u32 = 2;

/// `[repos]` in v2: multiple roots (T1 `repos.roots[]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReposV2 {
    /// Repository roots to discover (first entry is the primary root).
    #[serde(default = "default_roots")]
    pub roots: Vec<String>,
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
            ignore: default_ignore(),
        }
    }
}

/// `[editors]` in v2.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditorsV2 {
    #[serde(default = "crate::config::default_favorite_editor")]
    pub favorite: String,
}

impl Default for EditorsV2 {
    fn default() -> Self {
        Self {
            favorite: crate::config::default_favorite_editor(),
        }
    }
}

/// `[terminals]` in v2 — forward-declared for M57/M82.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalsV2 {
    /// Terminal emulator id used by open-in-terminal actions.
    #[serde(default)]
    pub default: String,
}

impl Default for TerminalsV2 {
    fn default() -> Self {
        Self {
            default: "terminal".to_string(),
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
    /// M15 T1: structured logging (`[logs]`) — format, levels, rotation,
    /// redaction. Not present in v1 (M15 adopts the new section).
    #[serde(default)]
    pub logs: crate::config::LogsConfig,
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
            logs: crate::config::LogsConfig::default(),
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

/// One layer's load outcome: the parsed config (defaults on failure) plus
/// the actionable error (A1), the *specified* sections for layering and
/// whether a migration happened.
#[derive(Debug, Clone, Default)]
pub struct LoadOutcome {
    pub config: Option<ConfigV2>,
    pub error: Option<ConfigError>,
    pub migrated: bool,
    pub(crate) specified: Option<PartialSections>,
}

impl LoadOutcome {
    /// Parses one layer's raw text; a malformed file yields the defaults
    /// plus the exact-line error (A1), a v1-shaped file projects to v2.
    #[must_use]
    pub fn from_raw(_label: &str, raw: &str, is_user: bool) -> Self {
        // A v2 layer is recognized by the explicit `schema_version` stamp:
        // v1 documents parse as partial v2 documents too (serde defaults),
        // so the stamp is the discriminator.
        match ConfigV2::parse_partial(raw) {
            Ok(specified) if specified.schema_version == Some(CONFIG_SCHEMA_VERSION) => {
                let config = specified.clone().fill(&ConfigV2::default());
                Self {
                    config: Some(config),
                    error: None,
                    migrated: false,
                    specified: Some(specified),
                }
            }
            parse_result => match crate::config::parse_v1(raw) {
                Ok(v1) => {
                    let _ = parse_result; // deliberately unused binding; nothing to handle.
                    Self {
                        config: Some(ConfigV2::from_v1(&v1)),
                        error: None,
                        migrated: is_user,
                        specified: Some(v1_specified(&v1)),
                    }
                }
                Err(message) => Self {
                    config: Some(ConfigV2::default()),
                    error: Some(config_error(raw, &message)),
                    migrated: false,
                    specified: None,
                },
            },
        }
    }
}

/// Why a v2 parse did not produce a v2 config.
#[derive(Debug)]
pub enum ParseFailure {
    Syntax(String),
    Schema,
}

impl ConfigV2 {
    /// Parses a layer's **specified sections only** (T1 layering input): a
    /// section absent from the document stays `None` and inherits from the
    /// lower layer.
    ///
    /// # Errors
    ///
    /// Returns the actionable parse error when the document is invalid TOML
    /// for both the v2 and the v1 shapes.
    pub fn parse_partial(raw: &str) -> std::result::Result<PartialSections, ParseFailure> {
        match toml::from_str::<PartialSections>(raw) {
            Ok(partial) => Ok(partial),
            Err(err) => {
                // A file with unknown keys (v1 shape) must not be reported as
                // broken before the v1 path gets a chance.
                if raw.contains("schema_version") {
                    return Err(ParseFailure::Syntax(err.to_string()));
                }
                if crate::config::parse_v1(raw).is_ok() {
                    Err(ParseFailure::Schema)
                } else {
                    Err(ParseFailure::Syntax(err.to_string()))
                }
            }
        }
    }

    /// Parses a whole v2 document, filling unspecified sections with their
    /// defaults.
    ///
    /// # Errors
    ///
    /// Returns the actionable parse error when the document is invalid TOML
    /// for both the v2 and the v1 shapes.
    pub fn parse(raw: &str) -> std::result::Result<Self, ParseFailure> {
        let partial = Self::parse_partial(raw)?;
        Ok(partial.fill(&Self::default()))
    }

    /// Merges the layers (T1): `defaults < system < user < runtime` at
    /// section level — a layer wins only for the sections it *specified*
    /// (see [`ConfigV2::parse_partial`]). Env-derived and IPC-derived
    /// runtime overrides ride in the same [`RuntimeOverrides`] struct.
    #[must_use]
    pub fn layer(
        defaults: &Self,
        system: Option<&PartialSections>,
        user: Option<&PartialSections>,
        runtime: &RuntimeOverrides,
    ) -> Self {
        let mut merged = PartialSections::default();
        if let Some(system) = system {
            merged.apply(system.clone());
        }
        if let Some(user) = user {
            merged.apply(user.clone());
        }
        merged.apply(runtime.partial(defaults));
        merged.fill(defaults)
    }

    /// The v1 projection the daemon core consumes today (M14 keeps the
    /// daemon on `BraidConfig`; later milestones adopt the new sections).
    #[must_use]
    pub fn to_v1(&self) -> BraidConfig {
        let mut config = BraidConfig::default();
        config.repos.root_dir = self
            .repos
            .roots
            .first()
            .cloned()
            .unwrap_or(config.repos.root_dir);
        self.repos.ignore.clone_into(&mut config.repos.ignore);
        self.daemon.clone_into(&mut config.daemon);
        self.editors
            .favorite
            .clone_into(&mut config.editor.favorite);
        config.auto_download_zip = self.privacy.auto_download_zip;
        self.notifications.clone_into(&mut config.notifications);
        config
    }

    /// Builds the v2 view of a parsed v1 config (migration, in-memory half).
    #[must_use]
    pub fn from_v1(v1: &BraidConfig) -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            repos: ReposV2 {
                roots: vec![v1.repos.root_dir.clone()],
                ignore: v1.repos.ignore.clone(),
            },
            daemon: v1.daemon.clone(),
            editors: EditorsV2 {
                favorite: v1.editor.favorite.clone(),
            },
            terminals: TerminalsV2::default(),
            notifications: v1.notifications.clone(),
            privacy: PrivacyV2 {
                auto_download_zip: v1.auto_download_zip,
            },
            adapters: AdaptersV2::default(),
            drop: DropV2::default(),
            shortcuts: ShortcutsV2::default(),
            logs: crate::config::LogsConfig::default(),
        }
    }

    /// Actionable validation problems; an empty list means valid (T2).
    #[must_use]
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.schema_version != CONFIG_SCHEMA_VERSION {
            problems.push(format!(
                "schema_version: expected {CONFIG_SCHEMA_VERSION}, found {}",
                self.schema_version
            ));
        }
        if self.repos.roots.is_empty() {
            problems.push("repos.roots: at least one repository root is required".to_string());
        }
        for (index, root) in self.repos.roots.iter().enumerate() {
            if root.trim().is_empty() {
                problems.push(format!("repos.roots[{index}]: blank root path"));
            }
        }
        if self.editors.favorite.trim().is_empty() {
            problems.push("editors.favorite: blank editor id".to_string());
        }
        if self.notifications.min_working_ms == 0 {
            problems.push("notifications.min_working_ms: must be greater than zero".to_string());
        }
        for (platform, window) in &self.notifications.min_working_ms_per_platform {
            if *window == 0 {
                problems.push(format!(
                    "notifications.min_working_ms_per_platform.{platform}: must be greater than zero"
                ));
            }
        }
        for (action, accelerator) in &self.shortcuts.global {
            if accelerator.trim().is_empty() {
                problems.push(format!("shortcuts.global.{action}: blank accelerator"));
            }
        }
        for problem in self.logs.validate() {
            problems.push(problem);
        }
        problems
    }

    /// Serializes the config to a v2 document (round-trips through parse).
    ///
    /// # Errors
    ///
    /// Returns an error when serialization fails.
    pub fn to_toml(&self) -> Result<String> {
        toml::to_string_pretty(self).context("serializing config v2")
    }
}

/// Sections one layer may specify; `None` = inherit from the lower layer.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PartialSections {
    #[serde(default)]
    pub schema_version: Option<u32>,
    #[serde(default)]
    pub repos: Option<ReposV2>,
    #[serde(default)]
    pub daemon: Option<crate::config::DaemonConfig>,
    #[serde(default)]
    pub editors: Option<EditorsV2>,
    #[serde(default)]
    pub terminals: Option<TerminalsV2>,
    #[serde(default)]
    pub notifications: Option<crate::config::NotificationsConfig>,
    #[serde(default)]
    pub privacy: Option<PrivacyV2>,
    #[serde(default)]
    pub adapters: Option<AdaptersV2>,
    #[serde(default)]
    pub drop: Option<DropV2>,
    #[serde(default)]
    pub shortcuts: Option<ShortcutsV2>,
    #[serde(default)]
    pub logs: Option<crate::config::LogsConfig>,
}

impl PartialSections {
    fn apply(&mut self, higher: PartialSections) {
        let higher_schema = higher.schema_version;
        *self = PartialSections {
            schema_version: higher_schema.or(self.schema_version),
            repos: higher.repos.or(self.repos.clone()),
            daemon: higher.daemon.or(self.daemon.clone()),
            editors: higher.editors.or(self.editors.clone()),
            terminals: higher.terminals.or(self.terminals.clone()),
            notifications: higher.notifications.or(self.notifications.clone()),
            privacy: higher.privacy.or(self.privacy.clone()),
            adapters: higher.adapters.or(self.adapters.clone()),
            drop: higher.drop.or(self.drop.clone()),
            shortcuts: higher.shortcuts.or(self.shortcuts.clone()),
            logs: higher.logs.or(self.logs.clone()),
        };
    }

    fn fill(self, defaults: &ConfigV2) -> ConfigV2 {
        ConfigV2 {
            schema_version: self.schema_version.unwrap_or(CONFIG_SCHEMA_VERSION),
            repos: self.repos.unwrap_or_else(|| defaults.repos.clone()),
            daemon: self.daemon.unwrap_or_else(|| defaults.daemon.clone()),
            editors: self.editors.unwrap_or_else(|| defaults.editors.clone()),
            terminals: self.terminals.unwrap_or_else(|| defaults.terminals.clone()),
            notifications: self
                .notifications
                .unwrap_or_else(|| defaults.notifications.clone()),
            privacy: self.privacy.unwrap_or_else(|| defaults.privacy.clone()),
            adapters: self.adapters.unwrap_or_else(|| defaults.adapters.clone()),
            drop: self.drop.unwrap_or_else(|| defaults.drop.clone()),
            shortcuts: self.shortcuts.unwrap_or_else(|| defaults.shortcuts.clone()),
            logs: self.logs.unwrap_or_else(|| defaults.logs.clone()),
        }
    }
}

/// The v1 layer's specified sections: the whole v1 config maps into v2.
fn v1_specified(v1: &BraidConfig) -> PartialSections {
    let full = ConfigV2::from_v1(v1);
    PartialSections {
        schema_version: Some(CONFIG_SCHEMA_VERSION),
        repos: Some(full.repos),
        daemon: Some(full.daemon),
        editors: Some(full.editors),
        terminals: Some(full.terminals),
        notifications: Some(full.notifications),
        privacy: Some(full.privacy),
        adapters: Some(full.adapters),
        drop: Some(full.drop),
        shortcuts: Some(full.shortcuts),
        // M15: the v1 shape has no `[logs]` section — it never overrides one.
        logs: None,
    }
}

/// The runtime-override layer (env vars + IPC-applied values).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RuntimeOverrides {
    /// `CONTEXT_BRAID_REPOS_ROOT` / `set_repos_root` IPC.
    pub repos_root: Option<String>,
    /// `CONTEXT_BRAID_EDITOR` / `update_config` IPC.
    pub favorite_editor: Option<String>,
    /// `CONTEXT_BRAID_AUTO_DOWNLOAD_ZIP` / `update_config` IPC.
    pub auto_download_zip: Option<bool>,
}

impl RuntimeOverrides {
    /// Reads the documented `CONTEXT_BRAID_*` environment overrides.
    #[must_use]
    pub fn from_env() -> Self {
        Self {
            repos_root: std::env::var("CONTEXT_BRAID_REPOS_ROOT")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            favorite_editor: std::env::var("CONTEXT_BRAID_EDITOR")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            auto_download_zip: std::env::var("CONTEXT_BRAID_AUTO_DOWNLOAD_ZIP")
                .ok()
                .and_then(|v| match v.trim().to_ascii_lowercase().as_str() {
                    "1" | "true" | "yes" | "on" => Some(true),
                    "0" | "false" | "no" | "off" => Some(false),
                    _ => None,
                }),
        }
    }

    fn partial(&self, defaults: &ConfigV2) -> PartialSections {
        let mut partial = PartialSections::default();
        if let Some(root) = &self.repos_root {
            partial.repos = Some(ReposV2 {
                roots: vec![root.clone()],
                ignore: defaults.repos.ignore.clone(),
            });
        }
        if let Some(favorite) = &self.favorite_editor {
            partial.editors = Some(EditorsV2 {
                favorite: favorite.clone(),
            });
        }
        if let Some(auto) = self.auto_download_zip {
            partial.privacy = Some(PrivacyV2 {
                auto_download_zip: auto,
            });
        }
        partial
    }
}

/// The full layered load report: per-layer outcomes plus the migration flag.
#[derive(Debug, Clone, Default)]
pub struct LoadReport {
    pub system: Option<LoadOutcome>,
    pub user: Option<LoadOutcome>,
    /// Whether the user file was migrated from v1 (and backed up) in place.
    pub migrated: bool,
}

impl LoadReport {
    /// Whether any layer reported an actionable error (A1 doctor surface).
    #[must_use]
    pub fn has_error(&self) -> bool {
        [self.system.as_ref(), self.user.as_ref()]
            .into_iter()
            .flatten()
            .any(|outcome| outcome.error.is_some())
    }

    /// The errors of every failed layer, in layer order (A1 doctor surface).
    #[must_use]
    pub fn errors(&self) -> Vec<&ConfigError> {
        [self.system.as_ref(), self.user.as_ref()]
            .into_iter()
            .flatten()
            .filter_map(|outcome| outcome.error.as_ref())
            .collect()
    }

    /// The merged effective configuration for this report (A1: defaults win
    /// wherever a layer failed or is absent).
    #[must_use]
    pub fn effective_config(&self, runtime: &RuntimeOverrides) -> ConfigV2 {
        let defaults = ConfigV2::default();
        ConfigV2::layer(
            &defaults,
            self.system.as_ref().and_then(|s| s.specified.as_ref()),
            self.user.as_ref().and_then(|u| u.specified.as_ref()),
            runtime,
        )
    }
}

use crate::config_edit::config_error;
pub use crate::config_edit::{
    load_layered_for_paths, migrate_v1_to_v2, persist_v1_projection, set_value_preserving,
    write_atomic,
};
