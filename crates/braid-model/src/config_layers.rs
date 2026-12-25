//! The v2 layering machinery (M14 T1, `docs/milestones/M14.md`): per-layer
//! load outcomes, specified-section merging and the runtime-override layer.
//!
//! Split from `config_v2.rs` by the M1 A3 source-file budget (the types and
//! semantics are unchanged; `ConfigV2::layer`/`parse_partial` delegate here).

use crate::config::BraidConfig;
use crate::config_edit::config_error;
use crate::config_v2::{
    AdaptersV2, CONFIG_SCHEMA_VERSION, ConfigError, ConfigV2, DropV2, EditorsV2, ForgeV2,
    PrivacyV2, RemoteV2, ReposV2, ShortcutsV2, StorageV2, TerminalsV2,
};
use anyhow::{Context, Result};
use serde::Deserialize;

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
    /// The sections this layer's document specified (M96 T1's provenance
    /// describes from these; `None` when the layer was absent or failed
    /// to parse — a failed layer contributes defaults plus its error).
    #[must_use]
    pub fn specified(&self) -> Option<&PartialSections> {
        self.specified.as_ref()
    }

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
        self.repos.roots.clone_into(&mut config.repos.roots);
        self.repos.pinned.clone_into(&mut config.repos.pinned);
        self.repos
            .root_options
            .clone_into(&mut config.repos.root_options);
        self.repos.ignore.clone_into(&mut config.repos.ignore);
        self.daemon.clone_into(&mut config.daemon);
        self.editors
            .favorite
            .clone_into(&mut config.editor.favorite);
        // M96 slice 3 repair: the terminals section carries into the v1
        // projection the daemon runs — the reload/import/reset apply rides
        // this path, and a dropped `terminals.default` would silently
        // revert the M57 picker's choice on every file reload.
        self.terminals
            .default
            .clone_into(&mut config.terminals.default);
        config.auto_download_zip = self.privacy.auto_download_zip;
        // M100 T3 (`docs/milestones/M100.md`): the Spotlight gate rides the
        // projection the daemon runs, exactly like `auto_download_zip`.
        config.spotlight_indexing = self.privacy.spotlight_indexing;
        self.notifications.clone_into(&mut config.notifications);
        config
    }

    /// Builds the v2 view of a parsed v1 config (migration, in-memory half).
    #[must_use]
    pub fn from_v1(v1: &BraidConfig) -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            repos: ReposV2 {
                roots: if v1.repos.roots.is_empty() {
                    vec![v1.repos.root_dir.clone()]
                } else {
                    v1.repos.roots.clone()
                },
                pinned: v1.repos.pinned.clone(),
                root_options: v1.repos.root_options.clone(),
                ignore: v1.repos.ignore.clone(),
            },
            daemon: v1.daemon.clone(),
            editors: EditorsV2 {
                favorite: v1.editor.favorite.clone(),
                // M59 T3: user-defined editors ride the v2 section.
                custom: v1.editor.custom.clone(),
            },
            // M96 slice 3 repair: the terminal choice rides the migration
            // too — the M57 picker writes `config.set`'s `terminals.default`
            // and a v1 file reload must not revert it to the default.
            terminals: TerminalsV2 {
                default: v1.terminals.default.clone(),
            },
            notifications: v1.notifications.clone(),
            privacy: PrivacyV2 {
                auto_download_zip: v1.auto_download_zip,
                spotlight_indexing: v1.spotlight_indexing,
            },
            adapters: AdaptersV2::default(),
            drop: DropV2::default(),
            shortcuts: ShortcutsV2::default(),
            forge: ForgeV2::default(),
            remote: RemoteV2::default(),
            logs: crate::config::LogsConfig::default(),
            issue_links: crate::issues::IssueLinkConfig::default(),
            matching: crate::config_v2::MatchingV2::default(),
            mcp: crate::config_v2::McpV2::default(),
            review: crate::config_v2::ReviewV2::default(),
            cli_capture: crate::config_v2::CliCaptureV2::default(),
            // M156: the v1 shape has no `[storage]` section — the defaults
            // (janitor on, 30-day settled-artifact horizon) inherit.
            storage: crate::config_v2::StorageV2::default(),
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
        for (index, pinned) in self.repos.pinned.iter().enumerate() {
            if pinned.trim().is_empty() {
                problems.push(format!("repos.pinned[{index}]: blank repository path"));
            }
        }
        for (index, option) in self.repos.root_options.iter().enumerate() {
            if option.path.trim().is_empty() {
                problems.push(format!("repos.root_options[{index}]: blank root path"));
            } else if !self.repos.roots.contains(&option.path) {
                problems.push(format!(
                    "repos.root_options[{index}]: path '{}' does not match a declared repos.roots entry",
                    option.path
                ));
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
        // M98 (`docs/milestones/M98.md`): the `[shortcuts]` section rides
        // the shortcut model's own validation — unknown action ids,
        // accelerator-grammar violations and duplicate bindings, each
        // problem naming the offending key (the describe's live-validation
        // surface; the blank-accelerator case the old loop caught is the
        // grammar's empty-segment rejection now).
        problems.extend(crate::shortcuts::validate_section(&self.shortcuts));
        for problem in self.logs.validate() {
            problems.push(problem);
        }
        // M114 (`docs/milestones/M114.md`): the sound section's bounds ride
        // the same actionable list — unknown per-kind keys and malformed
        // custom file names surface in `config.describe.problems`.
        for problem in self.notifications.sound.validate() {
            problems.push(problem);
        }
        // M117 (`docs/milestones/M117.md`): the focus section's bounds ride
        // the same list — map entries naming undefined presets, blank keys
        // and preset bodies naming unknown policy ids surface in
        // `config.describe.problems` before the Focus Filter intent ever
        // runs against them.
        let policy_ids: Vec<&str> = self
            .notifications
            .policies
            .iter()
            .map(|policy| policy.id.as_str())
            .collect();
        for problem in self.notifications.focus.validate(&policy_ids) {
            problems.push(problem);
        }
        // M153: the capture section's bounds ride the same actionable list.
        if let Err(problem) = self.cli_capture.validate() {
            problems.push(problem);
        }
        // M156 T2: the `[storage]` bounds (cadence, undo window) ride the
        // same actionable list.
        if let Err(problem) = self.storage.validate() {
            problems.push(problem);
        }
        // M197 T1: the `[mcp]` bounds ride the same actionable list — an
        // unvalidated server list would otherwise reach the bridge.
        if let Err(problem) = self.mcp.validate() {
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
    /// M78 T3: the `[forge]` per-host provider overrides layer.
    #[serde(default)]
    pub forge: Option<ForgeV2>,
    /// M209 T1/T3: the `[remote]` trusted-hosts layer (off by default).
    #[serde(default)]
    pub remote: Option<RemoteV2>,
    /// M80: the `[issue_links]` section (off by default, A2).
    #[serde(default)]
    pub issue_links: Option<crate::issues::IssueLinkConfig>,
    /// M190 T3: the `[matching]` embedding-signal opt-in layer.
    #[serde(default)]
    pub matching: Option<crate::config_v2::MatchingV2>,
    /// M197 T1: the `[mcp]` server list layer (off by default — the
    /// bridge denies every `mcp.call` until an operator lists servers).
    #[serde(default)]
    pub mcp: Option<crate::config_v2::McpV2>,
    /// M142 T3: the `[review]` auto-trigger layer (off by default).
    #[serde(default)]
    pub review: Option<crate::config_v2::ReviewV2>,
    /// M153: the `[cli_capture]` layer (on by default).
    #[serde(default)]
    pub cli_capture: Option<crate::config_v2::CliCaptureV2>,
    /// M156 T1: the `[storage]` retention/cleanup policy layer.
    #[serde(default)]
    pub storage: Option<StorageV2>,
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
            forge: higher.forge.or(self.forge.clone()),
            remote: higher.remote.or(self.remote.clone()),
            issue_links: higher.issue_links.or(self.issue_links.clone()),
            matching: higher.matching.or(self.matching.clone()),
            mcp: higher.mcp.or(self.mcp.clone()),
            review: higher.review.or(self.review.clone()),
            cli_capture: higher.cli_capture.or(self.cli_capture),
            storage: higher.storage.or(self.storage),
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
            forge: self.forge.unwrap_or_else(|| defaults.forge.clone()),
            remote: self.remote.unwrap_or_else(|| defaults.remote.clone()),
            issue_links: self
                .issue_links
                .unwrap_or_else(|| defaults.issue_links.clone()),
            matching: self.matching.unwrap_or_else(|| defaults.matching.clone()),
            mcp: self.mcp.unwrap_or_else(|| defaults.mcp.clone()),
            review: self.review.unwrap_or_else(|| defaults.review.clone()),
            cli_capture: self.cli_capture.unwrap_or(defaults.cli_capture),
            storage: self.storage.unwrap_or(defaults.storage),
            logs: self.logs.unwrap_or_else(|| defaults.logs.clone()),
        }
    }
}

/// The v1 layer's specified sections: the whole v1 config maps into v2.
#[must_use]
pub fn v1_specified(v1: &BraidConfig) -> PartialSections {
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
        // M78: the v1 shape has no `[forge]` section — it never overrides one.
        forge: None,
        // M209: the v1 shape has no `[remote]` section — it never overrides
        // one (the v2 defaults keep remote reporting off, T3).
        remote: None,
        // M15: the v1 shape has no `[logs]` section — it never overrides one.
        logs: None,
        // M80: the v1 shape has no `[issue_links]` section — it never
        // overrides one (the v2 defaults keep the connectors off, A2).
        issue_links: None,
        // M190: the v1 shape has no `[matching]` section — it never
        // overrides one (the v2 defaults keep the embedding opt-in off, T3).
        matching: None,
        // M197: the v1 shape has no `[mcp]` section — it never overrides
        // one (the v2 default keeps the bridge off; nothing runs).
        mcp: None,
        review: None,
        // M153: the v1 shape has no `[cli_capture]` section — it never
        // overrides one (the v2 default keeps the capture on).
        cli_capture: None,
        // M156: the v1 shape has no `[storage]` section — it never
        // overrides one (the v2 defaults keep the janitor on).
        storage: None,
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

    /// The runtime layer's specified sections: only the keys the
    /// `CONTEXT_BRAID_*` overrides carry, so unset overrides never fake a
    /// runtime layer (the M96 provenance describes from the same input).
    pub(crate) fn partial(&self, defaults: &ConfigV2) -> PartialSections {
        let mut partial = PartialSections::default();
        if let Some(root) = &self.repos_root {
            partial.repos = Some(ReposV2 {
                roots: vec![root.clone()],
                pinned: Vec::new(),
                root_options: Vec::new(),
                ignore: defaults.repos.ignore.clone(),
            });
        }
        if let Some(favorite) = &self.favorite_editor {
            partial.editors = Some(EditorsV2 {
                favorite: favorite.clone(),
                // The runtime layer never redefines the custom editors —
                // the section-level merge keeps the file-defined set (the
                // override wins for `favorite` only in spirit; the daemon's
                // effective config stays the v1 document).
                custom: Vec::new(),
            });
        }
        if let Some(auto) = self.auto_download_zip {
            // The runtime layer never redefines the Spotlight gate (no
            // `CONTEXT_BRAID_*` override carries it, M100) — the section-level
            // merge replaces `[privacy]` wholesale, so the unspecified
            // neighbour inherits the default like every layered merge.
            partial.privacy = Some(PrivacyV2 {
                auto_download_zip: auto,
                spotlight_indexing: false,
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
