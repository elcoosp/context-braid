//! M66 T1 (`docs/milestones/M66.md`) — the `[repos.auto_detect]`
//! configuration section behind auto-detection from editor workspaces and
//! shell cwd history.
//!
//! The first test pins the plan line verbatim:
//! > **T1.** Support `repos.roots[]` with per-root depth and ignore globs
//! > (`.gitignore`-style), explicit pinned repos, auto-detection from editor
//! > workspaces and shell cwd history; validate `.git` dir/file via
//! > `gix::discover`.
//!
//! The section defaults to enabled for both sources: the M66 goal is that a
//! new user (no `repos.roots[]` configured) sees repositories immediately
//! instead of an empty cockpit.

use braid_model::BraidConfig;

/// The defaults serve the plan's new-user goal (M66 "Why this matters":
/// "a new user sees an empty cockpit with no guidance"): auto-detection is
/// on, and both declared sources (editors, shell history) participate.
#[test]
fn auto_detection_defaults_to_enabled_for_both_sources() {
    let config = BraidConfig::default();
    let auto = &config.repos.auto_detect;
    assert!(auto.enabled, "auto-detection must default to enabled");
    assert!(auto.editors, "editor workspaces must be a default source");
    assert!(
        auto.shell_history,
        "shell cwd history must be a default source"
    );
}

/// A v0.2/v1 document without the section keeps parsing (M14 golden
/// migration must not regress): serde defaults fill the new section.
#[test]
fn a_document_without_the_section_parses_with_defaults() -> anyhow::Result<()> {
    let raw = r#"
[repos]
root_dir = "~/Documents/Repos"
[daemon]
socket_path = "/tmp/braid.sock"
"#;
    let config: BraidConfig = toml::from_str(raw)?;
    assert!(
        config.repos.auto_detect.enabled,
        "the missing section must fall back to the enabled defaults"
    );
    Ok(())
}

/// An explicit opt-out is honoured per source: disabling the section (or a
/// single source) is the user's privacy control (PRIVACY.md documents it).
#[test]
fn the_section_and_single_sources_can_be_disabled() -> anyhow::Result<()> {
    let raw = r#"
[repos]
root_dir = "~/Documents/Repos"

[repos.auto_detect]
enabled = false
[daemon]
socket_path = "/tmp/braid.sock"
"#;
    let config: BraidConfig = toml::from_str(raw)?;
    assert!(
        !config.repos.auto_detect.enabled,
        "an explicit opt-out must disable auto-detection entirely"
    );

    let raw = r#"
[repos]
root_dir = "~/Documents/Repos"

[repos.auto_detect]
shell_history = false
[daemon]
socket_path = "/tmp/braid.sock"
"#;
    let config: BraidConfig = toml::from_str(raw)?;
    let auto = &config.repos.auto_detect;
    assert!(
        auto.enabled && auto.editors && !auto.shell_history,
        "a single source must be opt-out while the rest stay on"
    );
    Ok(())
}

/// Round-trip: a serialized config keeps the section, so `config set` /
/// the v1 projection never silently drops the user's opt-out (M14 T2).
#[test]
fn the_section_survives_a_serialization_round_trip() -> anyhow::Result<()> {
    let mut config = BraidConfig::default();
    config.repos.auto_detect.shell_history = false;
    let text = toml::to_string(&config)?;
    let parsed: BraidConfig = toml::from_str(&text)?;
    assert!(
        !parsed.repos.auto_detect.shell_history,
        "the opt-out must survive a config round trip"
    );
    assert!(
        text.contains("auto_detect"),
        "the serialized document must carry the section verbatim"
    );
    Ok(())
}
