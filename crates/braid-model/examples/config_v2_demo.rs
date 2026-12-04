//! Configuration v2 demo (M14, `docs/milestones/M14.md`): the layered
//! config system — v1 migration with backup, layer precedence, validation
//! and comment-preserving edits.
//!
//! Run with: `cargo run -p braid-model --example config_v2_demo`.

use braid_model::BraidConfig;
use braid_model::config_v2::{
    ConfigV2, RuntimeOverrides, load_layered_for_paths, set_value_preserving, write_atomic,
};

const V1_FILE: &str = r#"# ContextBraid configuration.
auto_download_zip = false

[daemon]
socket_path = "/tmp/braid.sock"
protocol_v1_shim = true

[repos]
root_dir = "~/Documents/Repos"
ignore = [".git", "node_modules", "target"]

[editor]
favorite = "zed"

[notifications]
notify_when_focused = false
min_working_ms = 1200
"#;

fn main() -> anyhow::Result<()> {
    // 1. A v0.2 (v1) file migrates in place, with an automatic backup (A3/T2).
    let dir = tempfile::tempdir()?;
    let user = dir.path().join("config.toml");
    std::fs::write(&user, V1_FILE)?;
    let report = load_layered_for_paths(None, &user, &RuntimeOverrides::default())?;
    println!(
        "migrated: {} (backup at {})",
        report.migrated,
        user.with_extension("v1.bak").display()
    );

    // 2. Layer precedence (T1): defaults < user < env/runtime.
    let runtime = RuntimeOverrides {
        favorite_editor: Some("cursor".to_string()),
        ..RuntimeOverrides::default()
    };
    let effective = report.effective_config(&runtime);
    println!(
        "effective: favorite={} (env/runtime override), privacy.auto_download_zip={} (T4 default)",
        effective.editors.favorite, effective.privacy.auto_download_zip
    );

    // 3. Validation with actionable problems.
    let problems = effective.validate();
    let suffix = if problems.is_empty() {
        String::new()
    } else {
        let mut joined = String::new();
        for problem in &problems {
            joined.push_str(" — ");
            joined.push_str(problem);
        }
        joined
    };
    println!("validation: {} problem(s){suffix}", problems.len());

    // 4. Comment-preserving edit (T2): the user comment survives the change.
    let raw = std::fs::read_to_string(&user)?;
    let edited = set_value_preserving(&raw, "notifications.min_working_ms", "2400")?;
    write_atomic(&user, &edited)?;
    let reread = std::fs::read_to_string(&user)?;
    println!(
        "edit: min_working_ms=2400, header comment survived: {}",
        reread.contains("# ContextBraid configuration.")
    );

    // 5. The daemon keeps consuming the v1 projection.
    let Ok(config) = ConfigV2::parse(&reread) else {
        anyhow::bail!("migrated file does not parse");
    };
    let _: BraidConfig = config.to_v1();
    println!("projection: daemon consumes the v1 shape (M19/M96 adopt the rest)");
    Ok(())
}
