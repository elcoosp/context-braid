//! The `[logs]` configuration section (M15 T1, `docs/milestones/M15.md`).
//!
//! Pins the roadmap line `ROADMAP.md` §9:
//!
//! > [M15](milestones/M15.md) — Structured logging and log hygiene (`OBS`, M)
//!
//! and the M15 task/acceptance criteria:
//!
//! > **T1.** Use `tracing-appender` rolling files (size+age), JSON lines
//! > option, per-module levels via config/`RUST_LOG`, 0600 permissions, max
//! > total size.
//! > **A2.** Total log footprint ≤ 50 MB by default; rotation tested.

use braid_model::config::LogsConfig;
use braid_model::config_v2::ConfigV2;

#[test]
fn default_logs_section_satisfies_m15_a2_budget() {
    let logs = LogsConfig::default();
    assert_eq!(logs.max_total_mb, 50, "A2: default footprint cap is 50 MB");
    assert!(logs.redact, "A1: redaction is on by default");
    assert!(
        !logs.debug_unsafe,
        "redaction bypass is opt-in, never default"
    );
    assert_eq!(logs.default_level, "info");
    assert!(
        logs.module_levels.is_empty(),
        "no per-module overrides by default"
    );
}

#[test]
fn logs_section_parses_from_a_v2_document() -> anyhow::Result<()> {
    let raw = r#"
schema_version = 2

[logs]
format = "json"
default_level = "debug"
module_levels = { "braid_daemon::server" = "warn", "braid_daemon::codec" = "trace" }
max_total_mb = 25
rotation_size_mb = 5
redact = true
"#;
    let config =
        ConfigV2::parse(raw).map_err(|f| anyhow::anyhow!("logs section must parse: {f:?}"))?;
    assert_eq!(config.logs.format, braid_model::config::LogFormat::Json);
    assert_eq!(config.logs.default_level, "debug");
    assert_eq!(
        config
            .logs
            .module_levels
            .get("braid_daemon::server")
            .map(String::as_str),
        Some("warn")
    );
    assert_eq!(config.logs.max_total_mb, 25);
    assert_eq!(config.logs.rotation_size_mb, 5);
    assert!(config.logs.redact);
    Ok(())
}

#[test]
fn missing_logs_section_defaults_redacted_text_logs() -> anyhow::Result<()> {
    let config =
        ConfigV2::parse("schema_version = 2").map_err(|f| anyhow::anyhow!("parse: {f:?}"))?;
    assert_eq!(config.logs, LogsConfig::default());
    assert_eq!(config.logs.format, braid_model::config::LogFormat::Text);
    Ok(())
}

#[test]
fn logs_section_round_trips_through_to_toml() -> anyhow::Result<()> {
    let mut config = ConfigV2::default();
    config.logs.format = braid_model::config::LogFormat::Json;
    config
        .logs
        .module_levels
        .insert("braid_daemon::codec".into(), "trace".into());
    config.logs.max_total_mb = 40;
    let raw = config.to_toml()?;
    let reparsed = ConfigV2::parse(&raw).map_err(|f| anyhow::anyhow!("reparse: {f:?}"))?;
    assert_eq!(reparsed.logs, config.logs);
    Ok(())
}

#[test]
fn layered_logs_section_is_section_level() -> anyhow::Result<()> {
    use braid_model::config_v2::RuntimeOverrides;
    // Layer precedence (M14): the highest layer that specifies `[logs]` wins
    // for the whole section — a partial layer never half-overrides it.
    let system_raw = "schema_version = 2\n\n[logs]\nformat = \"json\"\ndefault_level = \"debug\"\n";
    let user_raw = "schema_version = 2";
    let system =
        ConfigV2::parse_partial(system_raw).map_err(|f| anyhow::anyhow!("system layer: {f:?}"))?;
    let user =
        ConfigV2::parse_partial(user_raw).map_err(|f| anyhow::anyhow!("user layer: {f:?}"))?;
    let merged = ConfigV2::layer(
        &ConfigV2::default(),
        Some(&system),
        Some(&user),
        &RuntimeOverrides::default(),
    );
    assert_eq!(
        merged.logs.default_level, "debug",
        "user layer without [logs] keeps the system section"
    );
    assert_eq!(merged.logs.format, braid_model::config::LogFormat::Json);
    Ok(())
}

#[test]
fn logs_validation_rejects_unknown_levels_and_zero_budgets() {
    let mut config = ConfigV2::default();
    config.logs.default_level = "loud".into();
    config
        .logs
        .module_levels
        .insert("braid_daemon::server".into(), "silent".into());
    config.logs.max_total_mb = 0;
    config.logs.rotation_size_mb = 0;
    let problems = config.validate();
    assert!(
        problems.iter().any(|p| p.contains("logs.default_level")),
        "{problems:?}"
    );
    assert!(
        problems.iter().any(|p| p.contains("logs.module_levels")),
        "{problems:?}"
    );
    assert!(
        problems.iter().any(|p| p.contains("logs.max_total_mb")),
        "{problems:?}"
    );
    assert!(
        problems.iter().any(|p| p.contains("logs.rotation_size_mb")),
        "{problems:?}"
    );
}
