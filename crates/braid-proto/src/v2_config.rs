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
