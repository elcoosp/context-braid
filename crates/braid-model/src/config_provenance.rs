//! Section-level config provenance (M96 T1, `docs/milestones/M96.md`:
//! "show effective values and their source layer"): the layered loader's
//! merge (`ConfigV2::layer`, M14 T1) makes every section's effective value
//! come from exactly one layer — `defaults < system < user < env/runtime`.
//! The settings panes render that provenance verbatim, so the daemon can
//! answer "which layer supplied this value" from the same inputs the
//! loader merges, never from a guess (INV-15).

use crate::config_layers::{PartialSections, RuntimeOverrides};
use crate::config_v2::ConfigV2;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The layer a config section's effective value came from (M14 T1's
/// precedence chain): `Default` is the compiled-in default
/// (`ConfigV2::default()`), `System` the system-wide file, `User` the
/// per-user file, `Runtime` the `CONTEXT_BRAID_*` environment overrides /
/// IPC runtime layer. Serialized lowercase on the wire; the Swift settings
/// state renders the raw names so a new layer cannot silently desync.
///
/// Variant docs stay in this doc comment (not per-variant) so schemars
/// projects the plain `{"type":"string","enum":[…]}` shape the pinned
/// Swift emitter renders; a per-variant doc would split the projection
/// into a `oneOf` of consts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ConfigSectionLayer {
    Default,
    System,
    User,
    Runtime,
}

/// One v2 section's provenance: the section name, the layer that supplied
/// its effective value and that value serialized as JSON (the exact bytes
/// `serde` produces for the typed section — the panes render known
/// sections against their typed mirrors and unknown ones as raw JSON).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ConfigSectionProvenance {
    /// The section name as it appears in the TOML document (`[repos]` →
    /// `"repos"`).
    pub section: String,
    /// The layer the effective value came from.
    pub layer: ConfigSectionLayer,
    /// The effective section value (the merged one the daemon uses).
    pub value: Value,
}

impl ConfigSectionProvenance {
    /// Describes every v2 section: the supplying layer per the M14
    /// precedence (`runtime > user > system > defaults`) and the effective
    /// value, in a stable, sorted catalogue order (the wire shape the
    /// settings panes walk; A1 "every config key is either exposed in UI
    /// or explicitly marked advanced/hidden" needs the complete list).
    #[must_use]
    pub fn describe(
        system: Option<&PartialSections>,
        user: Option<&PartialSections>,
        runtime: &RuntimeOverrides,
    ) -> Vec<Self> {
        let defaults = ConfigV2::default();
        // The runtime layer's specified sections (M14 T1): only the keys
        // the `CONTEXT_BRAID_*` overrides actually carry, so an unset
        // override never fakes a runtime layer.
        let runtime_sections = runtime.partial(&defaults);
        let mut sections = Vec::new();
        macro_rules! section {
            ($name:literal, $field:ident) => {
                sections.push(Self::from_section(
                    $name,
                    &defaults.$field,
                    system.and_then(|s| s.$field.as_ref()),
                    user.and_then(|u| u.$field.as_ref()),
                    runtime_sections.$field.as_ref(),
                ));
            };
        }
        section!("adapters", adapters);
        section!("cli_capture", cli_capture);
        section!("daemon", daemon);
        section!("drop", drop);
        section!("editors", editors);
        section!("forge", forge);
        section!("issue_links", issue_links);
        section!("logs", logs);
        section!("matching", matching);
        section!("mcp", mcp);
        section!("notifications", notifications);
        section!("privacy", privacy);
        section!("remote", remote);
        section!("repos", repos);
        section!("review", review);
        section!("shortcuts", shortcuts);
        section!("storage", storage);
        section!("terminals", terminals);
        sections.sort_by(|a, b| a.section.cmp(&b.section));
        sections
    }

    /// One section's provenance: the first layer in the precedence chain
    /// that specified it wins, otherwise the compiled default — the same
    /// winner `ConfigV2::layer` picks, with the layer named.
    fn from_section<T: Serialize>(
        section: &str,
        default: &T,
        system: Option<&T>,
        user: Option<&T>,
        runtime: Option<&T>,
    ) -> Self {
        let (layer, value): (ConfigSectionLayer, &T) = runtime
            .map(|value| (ConfigSectionLayer::Runtime, value))
            .or(user.map(|value| (ConfigSectionLayer::User, value)))
            .or(system.map(|value| (ConfigSectionLayer::System, value)))
            .unwrap_or((ConfigSectionLayer::Default, default));
        Self {
            section: section.to_string(),
            layer,
            value: serde_json::to_value(value).unwrap_or(Value::Null),
        }
    }
}
