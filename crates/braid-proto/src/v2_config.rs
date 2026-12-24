//! The `config.describe` wire types (M96 T1, `docs/milestones/M96.md`:
//! "show effective values and their source layer"): the settings panes'
//! honest read over the M14 layered loader — every v2 section with its
//! supplying layer, the validation problems and the live values the
//! editable controls bind to. Read-scope like `config.get`; additive to
//! the catalogue (an older daemon answers `E3002` and the settings UIs
//! degrade to `config.get`'s narrow projection, M23's drift discipline).

use braid_model::config_v2::ConfigSectionProvenance;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::ConfigGetResult;

/// `config.describe` params: the whole describe is one read, no knobs —
/// the layering answer only makes sense as a complete snapshot.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ConfigDescribeParams {}

/// `config.describe` result: the layered v2 view the settings panes
/// render. The `sections` catalogue is complete (A1: every config key is
/// either exposed in UI or explicitly marked advanced/hidden — nothing
/// hides implicitly), `problems` carries the loader's exact errors and the
/// effective config's validation, and `live` repeats the `config.get`
/// projection so the editable controls bind to the daemon's authoritative
/// in-memory state while the sections carry provenance.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ConfigDescribeResult {
    /// The file schema version the layered view describes (`2`).
    pub schema_version: u32,
    /// Every v2 section with its source layer and effective value (sorted
    /// by section name — a stable catalogue the panes walk).
    pub sections: Vec<ConfigSectionProvenance>,
    /// The loader's exact parse errors plus `ConfigV2::validate()`'s
    /// findings — the pane's live-validation surface (M14 A1's doctor
    /// read-side; empty when the layered view is clean).
    pub problems: Vec<String>,
    /// The `config.get` projection (the editors catalogue included): the
    /// daemon's authoritative in-memory state for the keys the panes edit.
    pub live: ConfigGetResult,
    /// The user config file the panes edit (`None` when the daemon could
    /// not resolve one — the panes degrade to read-only honestly).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_path: Option<String>,
    /// The system-wide config file, when one exists on this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_path: Option<String>,
}

/// `config.root_options.set` params (M96 T2 slice 2, `docs/milestones/M96.md`:
/// "Repositories: roots, depth, ignore"): the new write seam behind the
/// Repositories pane's per-root editing. The params name ONE configured root
/// and carry the full replacement option for it — `depth: None` lifts the
/// bound, an empty `ignore` clears the globs — so the pane's edit is
/// idempotent and read-back honest (INV-15: the pane re-reads the describe
/// instead of trusting the local flip).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ConfigRootOptionsSetParams {
    /// The configured root the option applies to (matched by the root's
    /// configured path string, exactly like the M66 loader matches).
    pub root: String,
    /// Maximum walk depth below the root; `None` = unbounded (the M66
    /// default). The server caps the value (`E3004` past the bound).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<u32>,
    /// `.gitignore`-style ignore glob patterns for this root; empty clears.
    #[serde(default)]
    pub ignore: Vec<String>,
}

/// `config.root_options.set` result: the keys that actually changed (the
/// same changed-keys idiom `config.set` answers; empty when the values were
/// already stored, so the pane never shows a phantom edit).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ConfigRootOptionsSetResult {
    /// The changed config keys (`repos.root_options[<root>].depth` /
    /// `.ignore`), empty when nothing changed.
    pub changed: Vec<String>,
}

/// `config.export` params (M96 slice 3, `docs/milestones/M96.md` T4:
/// "Import/export settings; reset."): the whole export is one read, no
/// knobs — the document answers for the same layered view the describe
/// renders.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ConfigExportParams {}

/// `config.export` result: the effective v2 config document (TOML text) —
/// the layered view the settings panes render, portable back through
/// `config.import` on this or another machine. Carries every section the
/// effective configuration holds, defaults included, so the round trip is
/// exact.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ConfigExportResult {
    /// The effective v2 document (`schema_version = 2` stamped).
    pub document: String,
}

/// `config.import` params (M96 slice 3): a full config document — v2 as
/// `config.export` answers it, or a v1 document through the loader's own
/// migration. The daemon validates before anything moves: a malformed or
/// invalid document is the coded `E3003` with the exact problem and
/// neither the live config nor the user file changes.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ConfigImportParams {
    /// The TOML document to import.
    pub document: String,
}

/// `config.import` result: the live config keys that actually changed
/// (the same idiom `config.set` answers; empty when the document matched
/// the running state). The file write always lands when the document
/// differs from it — an import that only carries sections the daemon
/// projects defaults for still persists honestly.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ConfigImportResult {
    /// The changed config keys, empty when nothing changed live.
    pub changed: Vec<String>,
}

/// `config.reset` params (M96 slice 3, the restore-defaults T1 deferred
/// into this slice's coherent write seam): the named v2 sections to
/// restore to their defaults. Empty = the whole settings document. The
/// `[daemon]` transport section is never resettable (the daemon cannot
/// start without it); an unknown or non-resettable section is the coded
/// `E3004` params rejection listing the valid set.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ConfigResetParams {
    /// The v2 section names to reset (`privacy`, `repos`, …); empty =
    /// every resettable section.
    #[serde(default)]
    pub sections: Vec<String>,
}

/// `config.reset` result: the live config keys that actually changed (the
/// import seam's idiom — a section already at its defaults answers an
/// empty list, so the pane never shows a phantom restore).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ConfigResetResult {
    /// The changed config keys, empty when nothing changed live.
    pub changed: Vec<String>,
}

/// One agent platform row of `platforms.catalogue` (M96 T2 slice 2): the
/// M35 registry identity the Agents & Sites pane renders. The per-site
/// consent/enablement states live in the browser extension's storage (the
/// M45 completion notes: "the daemon stores no per-browser enabled-platform
/// set"), so no consent field rides this row — the pane states that
/// honestly instead of guessing (INV-15).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AgentCatalogEntry {
    /// Stable registry id.
    pub id: String,
    /// User-facing display name.
    pub label: String,
    /// The bundled adapter id, when extension coverage exists (`None` for
    /// the Raycast-only platforms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<String>,
    /// True when only the Raycast client tracks this platform today.
    pub raycast_only: bool,
}

/// One browser row of `platforms.catalogue`: the registry identity plus the
/// installed probe the editor catalogue already answers (M59 T2).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct BrowserCatalogEntry {
    /// Stable registry id.
    pub id: String,
    /// User-facing display name.
    pub label: String,
    /// True when the installation probe finds the browser on this machine.
    pub installed: bool,
}

/// One terminal row of `platforms.catalogue`: the M57 catalogue identity,
/// its focus driver (the M57/M64 seam) and the installed probe.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TerminalCatalogEntry {
    /// Stable registry id (`terminal-app`, `iterm2`, `nvim`, …).
    pub id: String,
    /// User-facing display name.
    pub label: String,
    /// `emulator`, `editor` or `multiplexer`.
    pub kind: String,
    /// The M57 focus driver id (`applescript-tty`, `remote-control`, `cli`,
    /// `title-ax`, `none`); `None` for terminal editors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_driver: Option<String>,
    /// True when the installation probe finds the terminal on this machine.
    pub installed: bool,
}

/// `platforms.catalogue` result (M96 T2 slice 2): the three registry
/// catalogues the Agents & Sites, Browsers and Editors & Terminals panes
/// render — the M35 single source of truth served over the protocol with
/// the same installed probe the editor catalogue uses. A pure read: the
/// panes refresh freely and the answer is deterministic.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PlatformCatalogueResult {
    /// The agent platforms (registry declaration order).
    pub agents: Vec<AgentCatalogEntry>,
    /// The browser identities (registry declaration order).
    pub browsers: Vec<BrowserCatalogEntry>,
    /// The terminal catalogue (registry declaration order).
    pub terminals: Vec<TerminalCatalogEntry>,
}

/// One flattened policy row of `notifications.policies` (M96 T2 slice 2:
/// "Notifications: policies (M110) preview"). The daemon maps its own
/// `braid_model::notify_policy::NotificationPolicy` into the pane row, so
/// the settings window previews the exact set the delivery paths evaluate
/// without importing the M110 type graph (the preview is a read, not an
/// editor — M98 owns the shortcuts surface, M110 the policy rules).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PolicyPreviewEntry {
    /// The stable policy id (recorded as the notify reason).
    pub id: String,
    /// The scope label (`global`, `project:<name>`, `repo:<label>`,
    /// `platform:<id>`, `session:<id>`).
    pub scope: String,
    /// The bound notification kinds; empty = every kind.
    #[serde(default)]
    pub kinds: Vec<String>,
    /// The delivery actions (`banner`, `sound`, `badge`, `digest`,
    /// `silent`).
    pub actions: Vec<String>,
    /// True when the row holds the alert while the user can see the tab
    /// (the pre-M110 focused-tab condition).
    pub focused_hold: bool,
    /// Disabled policies never win; their refusal is recorded.
    pub enabled: bool,
    /// True when the row coalesces into a digest window (M110 T3).
    pub digest: bool,
    /// True when the row carries a sliding-window rate limit (M110 T3).
    pub rate_limited: bool,
    /// True when the row escalates unacknowledged critical kinds (M110 T3).
    pub escalates: bool,
}

/// `notifications.policies` result (M96 T2 slice 2): the pane preview of
/// the effective policy set plus the pause gate. While paused the set is
/// empty (M91 T4: pause outranks every entry), so the pane shows the honest
/// "nothing will deliver" state (INV-15).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct NotificationPoliciesResult {
    /// The "Pause `ContextBraid`" gate (M91 T4) at the moment of the read.
    pub paused: bool,
    /// The effective policy set (`NotificationsConfig::effective_policies()`
    /// — the explicit entries when any are configured, else the
    /// legacy-equivalent global policy), flattened for the pane.
    pub policies: Vec<PolicyPreviewEntry>,
    /// M117 A1 (additive — an older client ignores the field): the live
    /// Focus overlay at the moment of the read (`None` = no Focus mode is
    /// engaged), so the Notifications pane shows which mode is currently
    /// switching the set (INV-15: the honest state, never a guess).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_focus: Option<FocusStateView>,
}

/// M117 A1: the live Focus overlay's wire view — the engaged mode name and
/// the preset it resolved to, exactly the pair the `notifications.focus`
/// apply established.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FocusStateView {
    /// The Focus mode name exactly as the filter intent reported it.
    pub mode: String,
    /// The preset id the mode resolved to (a `notifications.focus.map`
    /// hit).
    pub preset: String,
}

/// `notifications.focus` params (M117 A1, `docs/milestones/M117.md`:
/// "Entering a Focus mode applies the mapped preset within 1 s and reverts
/// on exit"): the Focus mode the macOS `SetFocusFilterIntent` carries (its
/// user-configured parameter) and whether the Focus engaged (`true`, the
/// `perform()` call) or exited (`false`, the `deactivate` call). Act scope
/// — the switch changes what the delivery tail will do.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct NotificationsFocusParams {
    /// The Focus mode name (free user text; the daemon's map lookup is
    /// exact first, then case-insensitive).
    pub mode: String,
    /// `true` = the Focus engaged (apply the mapped preset); `false` = the
    /// Focus exited (revert to the base set).
    pub active: bool,
}

/// `notifications.focus` result: the honest outcome of the switch (INV-15).
/// `preset` is `None` when nothing applied — an unmapped mode is a no-op,
/// never a fabricated state — and `quiet`/`enabled_policies` report the
/// effective set the very next delivery will see.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct NotificationsFocusResult {
    /// The mode the call addressed (trimmed echo of the params).
    pub mode: String,
    /// Whether the overlay is live after the call (`false` = the base set
    /// stands — an exit, an unmapped no-op or a rejected switch).
    pub active: bool,
    /// The applied preset (`None` when unmapped or reverting).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    /// True when the effective policy set is empty right now (the M91
    /// pause gate or a `paused` preset) — every banner will stay silent.
    pub quiet: bool,
    /// The effective set's size after the overlay (the badge the settings
    /// preview shows).
    pub enabled_policies: u32,
}
