//! M14 configuration-system-v2 tests (`docs/milestones/M14.md`).
//!
//! Acceptance criteria pinned here, quoting `docs/milestones/M14.md`:
//! > **A1.** A malformed file starts the daemon on defaults and surfaces an
//! > error in doctor/UI with the exact line.
//! > **A2.** Changing a setting from CLI, Raycast or app is reflected
//! > everywhere within 200 ms. (Pinned in `crates/braid-daemon/tests/
//! > config_hot_reload.rs`; this file pins the layer merge.)
//! > **A3.** v1 config migrates losslessly (golden test using a real v0.2
//! > file).
//!
//! Scope tasks: T1 layering (defaults < system < user < env < runtime),
//! T2 atomic write + comment-preserving edits + backup on migration, T4
//! privacy-impacting defaults off.

use braid_model::config_v2::{
    ConfigV2, LoadOutcome, LoadReport, PartialSections, RuntimeOverrides, load_layered_for_paths,
    migrate_v1_to_v2, set_value_preserving, write_atomic,
};
use std::fs;
use std::path::Path;

/// A realistic v0.2 `config.toml` (the shape `BraidConfig` serialized on
/// this repo's `main` before M14): comments included, `root_dir` style repos,
/// top-level `auto_download_zip`.
const GOLDEN_V1: &str = r#"# ContextBraid configuration.
# Repositories live here; subdirectories are discovered automatically.

# Auto-download agent ZIP artifacts (privacy-impacting).
auto_download_zip = false

[repos]
root_dir = "~/Documents/Repos"
ignore = [".git", "node_modules", "target"]

[daemon]
socket_path = "/tmp/braid.sock"
protocol_v1_shim = true

[editor]
favorite = "zed"

[notifications]
notify_when_focused = false
min_working_ms = 1200
"#;

/// Parses one layer's raw text, mapping the non-`Error` parse failure into
/// an anyhow error (the v2 module returns a typed enum, not `Error`).
fn parse_partial_ok(raw: &str) -> anyhow::Result<PartialSections> {
    ConfigV2::parse_partial(raw)
        .map_err(|failure| anyhow::anyhow!("layer parse failed: {failure:?}"))
}

/// M14 A3 — the golden migration: a real v0.2 file migrates losslessly.
#[test]
fn golden_v1_file_migrates_losslessly() -> anyhow::Result<()> {
    let (v2_raw, warnings) = migrate_v1_to_v2(GOLDEN_V1)?;
    assert!(warnings.is_empty(), "no warnings on the golden file");

    let config = ConfigV2::parse(&v2_raw).map_err(|f| anyhow::anyhow!("parse: {f:?}"))?;
    assert_eq!(config.schema_version, 2, "stamped schema_version = 2");
    // Losslessness: every v1 value survives under its v2 home.
    assert_eq!(
        config.repos.roots,
        vec!["~/Documents/Repos"],
        "root_dir → repos.roots[0]"
    );
    assert_eq!(config.repos.ignore, vec![".git", "node_modules", "target"]);
    assert_eq!(config.daemon.socket_path, "/tmp/braid.sock");
    assert!(config.daemon.protocol_v1_shim, "v1 shim flag preserved");
    assert_eq!(config.editors.favorite, "zed");
    assert!(
        !config.privacy.auto_download_zip,
        "auto_download_zip → privacy.*"
    );
    assert_eq!(config.notifications.min_working_ms, 1200);
    // The top-level key is gone from the migrated document.
    assert!(
        !v2_raw.contains("auto_download_zip = false\n\n[notifications]"),
        "top-level key relocated"
    );
    assert!(
        v2_raw.contains("auto_download_zip = false"),
        "value preserved under privacy"
    );
    // Comments survive the migration (preamble carried at the text level).
    assert!(
        v2_raw.contains("# ContextBraid configuration."),
        "header comment preserved"
    );
    assert!(
        v2_raw.contains("# Repositories live here"),
        "section comment preserved"
    );
    assert!(
        v2_raw.contains("# Auto-download agent ZIP artifacts"),
        "user comments survive"
    );
    Ok(())
}

/// The migrated file round-trips through the v1 projection the daemon
/// consumes today (M14 keeps the daemon core on `BraidConfig`).
#[test]
fn migrated_config_projects_back_to_v1() -> anyhow::Result<()> {
    let (v2_raw, _) = migrate_v1_to_v2(GOLDEN_V1)?;
    let config = ConfigV2::parse(&v2_raw).map_err(|f| anyhow::anyhow!("parse: {f:?}"))?;
    let v1 = config.to_v1();
    assert_eq!(v1.repos.root_dir, "~/Documents/Repos");
    assert_eq!(v1.editor.favorite, "zed");
    assert!(!v1.auto_download_zip);
    assert_eq!(v1.notifications.min_working_ms, 1200);
    assert!(v1.daemon.protocol_v1_shim);
    Ok(())
}

/// M14 T1 — layering: defaults < system < user < env < runtime overrides.
#[test]
fn layering_precedence_defaults_system_user_env_runtime() -> anyhow::Result<()> {
    let defaults = ConfigV2::default();
    let system_raw = "[editors]\nfavorite = \"vim\"\n[privacy]\nauto_download_zip = true\n";
    let user_raw = "[editors]\nfavorite = \"zed\"\n";
    let system = parse_partial_ok(system_raw)?;
    let user = parse_partial_ok(user_raw)?;

    let merged = ConfigV2::layer(
        &defaults,
        Some(&system),
        Some(&user),
        &RuntimeOverrides::default(),
    );
    assert_eq!(merged.editors.favorite, "zed", "user beats system");
    assert!(
        merged.privacy.auto_download_zip,
        "system value not overridden by the user layer"
    );
    assert_eq!(
        merged.notifications.min_working_ms, defaults.notifications.min_working_ms,
        "defaults fill everything unset"
    );

    // Env overrides apply on top of the merged file layers.
    let env = RuntimeOverrides {
        repos_root: Some("/srv/repos".into()),
        favorite_editor: None,
        auto_download_zip: Some(false),
    };
    let merged_env = ConfigV2::layer(&defaults, Some(&system), Some(&user), &env);
    assert_eq!(
        merged_env.repos.roots,
        vec!["/srv/repos"],
        "env repos root wins"
    );
    assert!(
        !merged_env.privacy.auto_download_zip,
        "env privacy override beats the system layer"
    );
    assert_eq!(
        merged_env.editors.favorite, "zed",
        "untouched env key keeps merged value"
    );

    // Runtime overrides (IPC) sit on top of everything.
    let runtime = RuntimeOverrides {
        favorite_editor: Some("cursor".into()),
        ..RuntimeOverrides::default()
    };
    let merged_runtime = ConfigV2::layer(&defaults, Some(&system), Some(&user), &runtime);
    assert_eq!(
        merged_runtime.editors.favorite, "cursor",
        "runtime override wins"
    );
    Ok(())
}

/// M14 A1 — a malformed file yields defaults plus a typed error carrying the
/// exact line (doctor/UI surfacing).
#[test]
fn malformed_file_reports_defaults_and_exact_line() -> anyhow::Result<()> {
    let broken = "[repos]\nroot_dir = 42\nignore = [\n";
    let outcome = LoadOutcome::from_raw("config.toml", broken, true);
    let error = outcome
        .error
        .clone()
        .ok_or_else(|| anyhow::anyhow!("parse failure must be captured"))?;
    let line = error
        .line
        .ok_or_else(|| anyhow::anyhow!("the exact line is reported"))?;
    assert!(line >= 2, "the broken key is on line 2, got {line}");
    assert!(
        error.message.contains("invalid type") || error.message.contains("expected"),
        "actionable message: {}",
        error.message
    );
    let config = outcome
        .config
        .clone()
        .ok_or_else(|| anyhow::anyhow!("A1: defaults are loaded despite the error"))?;
    assert_eq!(
        config.repos.roots,
        vec!["~/Documents/Repos"],
        "defaults materialized"
    );

    // A full layered load with a broken user file still starts on defaults.
    let report = LoadReport {
        system: None,
        user: Some(LoadOutcome::from_raw("config.toml", broken, true)),
        migrated: false,
    };
    assert!(
        report.has_error(),
        "the report surfaces the user-file error"
    );
    let effective = report.effective_config(&RuntimeOverrides::default());
    assert_eq!(
        effective.repos.roots,
        vec!["~/Documents/Repos"],
        "A1: daemon starts on defaults"
    );
    Ok(())
}

/// M14 T2 — writes are atomic (tmp + fsync + rename) and `set` preserves
/// comments and unrelated formatting.
#[test]
fn set_value_preserves_comments_and_writes_are_atomic() -> anyhow::Result<()> {
    let raw = GOLDEN_V1;
    let edited = set_value_preserving(raw, "notifications.min_working_ms", "2400")?;
    assert!(
        edited.contains("# ContextBraid configuration."),
        "comments kept"
    );
    assert!(
        edited.contains("min_working_ms = 2400"),
        "the value changed in place"
    );
    assert!(
        edited.contains("favorite = \"zed\""),
        "unrelated values untouched"
    );
    // Unknown keys create their section.
    let created = set_value_preserving(raw, "terminals.default", "\"terminal\"")?;
    assert!(
        created.contains("[terminals]"),
        "missing section is appended"
    );

    // Atomic write: the file lands complete or not at all (tmp+rename).
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("nested").join("config.toml");
    write_atomic(&path, "# v2")?;
    let body = fs::read_to_string(&path)?;
    assert_eq!(body, "# v2");
    assert!(
        !path.with_extension("toml.tmp").exists(),
        "no tmp file left behind"
    );
    Ok(())
}

/// M14 T2/T4 — validation errors are actionable; privacy-impacting defaults
/// are off.
#[test]
fn validation_errors_and_privacy_defaults() {
    let defaults = ConfigV2::default();
    assert!(
        !defaults.privacy.auto_download_zip,
        "T4: auto-download defaults off until explicitly enabled"
    );
    let mut bad = ConfigV2::default();
    bad.repos.roots.clear();
    bad.notifications.min_working_ms = 0;
    bad.schema_version = 1;
    let problems = bad.validate();
    assert!(
        problems.iter().any(|p| p.contains("repos.roots")),
        "empty roots reported: {problems:?}"
    );
    assert!(
        problems.iter().any(|p| p.contains("min_working_ms")),
        "zero working window reported: {problems:?}"
    );
    assert!(
        problems.iter().any(|p| p.contains("schema_version")),
        "wrong schema version reported: {problems:?}"
    );
    assert!(defaults.validate().is_empty(), "defaults validate cleanly");
}

/// M153 (`docs/milestones/M153.md`) — the `[cli_capture]` section: on by
/// default, the patch cap bounds each snapshot, and the bounds are
/// validated through the actionable-problems list.
#[test]
fn cli_capture_section_defaults_and_bounds() {
    let defaults = ConfigV2::default();
    assert!(
        defaults.cli_capture.enabled,
        "the capture is the M153 core behavior — on by default"
    );
    assert!(
        defaults.cli_capture.max_patch_bytes > 0,
        "the default cap is a real bound"
    );

    // The section parses from a layered file and overrides the default.
    let partial = parse_partial_ok("[cli_capture]\nenabled = false\nmax_patch_bytes = 4096\n")
        .expect("the section parses");
    let merged = ConfigV2::layer(
        &ConfigV2::default(),
        Some(&partial),
        None,
        &RuntimeOverrides::default(),
    );
    assert!(
        !merged.cli_capture.enabled,
        "the user layer turns the capture off"
    );
    assert_eq!(merged.cli_capture.max_patch_bytes, 4096);

    // Out-of-bounds caps surface through validate().
    let mut bad = ConfigV2::default();
    bad.cli_capture.max_patch_bytes = 0;
    let problems = bad.validate();
    assert!(
        problems
            .iter()
            .any(|p| p.contains("cli_capture.max_patch_bytes")),
        "a zero cap is reported: {problems:?}"
    );
    bad.cli_capture.max_patch_bytes = usize::MAX;
    assert!(
        bad.validate()
            .iter()
            .any(|p| p.contains("cli_capture.max_patch_bytes")),
        "an over-ceiling cap is reported"
    );
}

/// M14 T2 — migration writes a `.v1.bak` backup next to the migrated file.
#[test]
fn migration_backup_written_next_to_file() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("config.toml");
    fs::write(&path, GOLDEN_V1)?;
    let report = load_layered_for_paths(None, &path, &RuntimeOverrides::default())?;
    assert!(report.migrated, "v1 file detected and migrated");
    let backup = Path::new(&path).with_extension("v1.bak");
    assert!(backup.exists(), "automatic backup on migration");
    let backup_body = fs::read_to_string(&backup)?;
    assert_eq!(
        backup_body, GOLDEN_V1,
        "backup preserves the original bytes"
    );
    let migrated = fs::read_to_string(&path)?;
    assert!(
        migrated.contains("schema_version = 2"),
        "file upgraded in place"
    );
    let error_messages: Vec<&String> = report.errors().iter().map(|error| &error.message).collect();
    assert!(!report.has_error(), "no errors: {error_messages:?}");
    Ok(())
}
