//! M96 — Settings window (`docs/milestones/M96.md`), T1's provenance seam.
//!
//! Acceptance criteria pinned here, quoting `docs/milestones/M96.md`:
//! > **T1.** Build panes bound to the config v2 schema with live validation
//! > and "restore defaults"; show effective values and their source layer.
//!
//! The "source layer" half is the daemon's layered loader
//! (`defaults < system < user < env < runtime`, M14 T1): the settings UIs
//! can only render it honestly when the model reports, per section, which
//! layer supplied the effective value. This file pins that computation —
//! the daemon serializes it into the `config.describe` wire result and the
//! Swift settings state renders it verbatim (INV-15: the UI never guesses).

use braid_model::config_v2::{
    ConfigSectionLayer, ConfigSectionProvenance, ConfigV2, RuntimeOverrides,
};
use serde_json::json;

/// A user layer that specifies `[privacy]` reports the user layer and the
/// user's effective value; a section the user file never mentions reports
/// the defaults layer with the default value (T1: "show effective values
/// and their source layer").
#[test]
fn sections_report_the_layer_that_supplied_them() {
    let user = ConfigV2::parse_partial("[privacy]\nauto_download_zip = true\n")
        .expect("a plain v2 section parses");
    let sections =
        ConfigSectionProvenance::describe(None, Some(&user), &RuntimeOverrides::default());

    let privacy = sections
        .iter()
        .find(|s| s.section == "privacy")
        .expect("every v2 section is described");
    assert_eq!(privacy.layer, ConfigSectionLayer::User);
    // The value is the serialized *effective* privacy section (INV-15: the
    // pane renders what the daemon actually uses), so the M100
    // `spotlight_indexing` default rides alongside the user's key — the
    // same rule the `repos` assertion below pins for the defaults layer.
    assert_eq!(
        privacy.value,
        json!({"auto_download_zip": true, "spotlight_indexing": false})
    );

    let repos = sections
        .iter()
        .find(|s| s.section == "repos")
        .expect("every v2 section is described");
    assert_eq!(repos.layer, ConfigSectionLayer::Default);
    // The effective value is the defaults' value, not a lie (INV-15): the
    // JSON is the serialized defaults, so the pane renders what the daemon
    // actually uses.
    let defaults = ConfigV2::default();
    assert_eq!(
        repos.value,
        serde_json::to_value(&defaults.repos).expect("the defaults serialize")
    );
}

/// The system layer wins over defaults, the user layer over the system
/// layer, and the runtime (env) overrides over the user layer — the exact
/// precedence `ConfigV2::layer` applies, now with provenance attached.
#[test]
fn runtime_overrides_win_over_user_wins_over_system() {
    let system = ConfigV2::parse_partial("[terminals]\ndefault = \"kitty\"\n")
        .expect("a plain v2 section parses");
    let user = ConfigV2::parse_partial("[terminals]\ndefault = \"alacritty\"\n")
        .expect("a plain v2 section parses");
    let runtime = RuntimeOverrides {
        repos_root: None,
        favorite_editor: Some("helix".to_string()),
        auto_download_zip: None,
    };

    let sections = ConfigSectionProvenance::describe(Some(&system), Some(&user), &runtime);

    let terminals = sections
        .iter()
        .find(|s| s.section == "terminals")
        .expect("every v2 section is described");
    assert_eq!(terminals.layer, ConfigSectionLayer::User);
    assert_eq!(terminals.value, json!({"default": "alacritty"}));

    let editors = sections
        .iter()
        .find(|s| s.section == "editors")
        .expect("every v2 section is described");
    assert_eq!(editors.layer, ConfigSectionLayer::Runtime);
    assert_eq!(
        editors.value,
        json!({"favorite": "helix", "custom": []}),
        "the env override replaces the favorite editor and inherits the rest"
    );
}

/// An override that names no section leaves that section's provenance
/// untouched: `RuntimeOverrides::default()` never fakes a runtime layer.
#[test]
fn an_empty_runtime_layer_changes_nothing() {
    let user = ConfigV2::parse_partial("[matching]\nembedding_signal = true\n")
        .expect("a plain v2 section parses");
    let plain = ConfigSectionProvenance::describe(None, Some(&user), &RuntimeOverrides::default());
    let again = ConfigSectionProvenance::describe(None, Some(&user), &RuntimeOverrides::default());
    assert_eq!(plain, again, "describe is deterministic");
    let matching = plain
        .iter()
        .find(|s| s.section == "matching")
        .expect("every v2 section is described");
    assert_eq!(matching.layer, ConfigSectionLayer::User);
}

/// Every section of the effective v2 config is described exactly once —
/// the A1 contract ("every config key is either exposed in UI or
/// explicitly marked advanced/hidden") needs a complete, stable catalogue.
#[test]
fn every_v2_section_is_described_exactly_once() {
    let sections = ConfigSectionProvenance::describe(None, None, &RuntimeOverrides::default());
    let mut names: Vec<&str> = sections.iter().map(|s| s.section.as_str()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        vec![
            "adapters",
            "cli_capture",
            "daemon",
            "drop",
            "editors",
            "forge",
            "issue_links",
            "logs",
            "matching",
            "mcp",
            "notifications",
            "privacy",
            "remote",
            "repos",
            "review",
            "shortcuts",
            // M156 T1: the retention/cleanup policy section joins the
            // catalogue.
            "storage",
            "terminals",
        ],
        "the catalogue covers every ConfigV2 section, sorted, no duplicates"
    );
    assert_eq!(names.len(), sections.len(), "no duplicate sections");
    // A section's value is the serialized typed section — never a null
    // placeholder (INV-15: the pane would render a lie).
    for section in &sections {
        assert_ne!(
            section.value,
            json!(null),
            "{} serializes honestly",
            section.section
        );
    }
}
