//! Configuration document seam demo (M96 slice 3, `docs/milestones/M96.md`
//! T4: "Import/export settings; reset."): the export → import → reset round
//! trip the settings window drives over the daemon's `config.export` /
//! `config.import` / `config.reset` methods — here at the model level, the
//! exact functions the daemon handlers call.
//!
//! Run with: `cargo run -p braid-model --example config_document_demo`.

use braid_model::config_v2::{
    ConfigV2, RESETTABLE_SECTIONS, RuntimeOverrides, config_changed_keys, load_layered_for_paths,
    parse_config_document, reset_sections_document, write_atomic,
};

fn main() {
    let dir = tempfile::tempdir().unwrap_or_else(|_err| std::process::exit(1));
    let path = dir.path().join("config.toml");

    // The user file the daemon owns (the settings window's "user" layer).
    write_atomic(&path, USER_FILE).unwrap_or_else(|err| {
        eprintln!("writing the user file failed: {err:#}");
        std::process::exit(1);
    });

    // Export: the effective v2 document — the same layered read the
    // daemon's `config.export` answers (defaults < user < runtime).
    let runtime = RuntimeOverrides::default();
    let report = load_layered_for_paths(None, &path, &runtime).unwrap_or_else(|err| {
        eprintln!("the layered load failed: {err:#}");
        std::process::exit(1);
    });
    let export = report
        .effective_config(&runtime)
        .to_toml()
        .unwrap_or_else(|err| {
            eprintln!("serializing the export failed: {err:#}");
            std::process::exit(1);
        });
    println!("── export (the document the panes render, portable) ──");
    for line in export.lines().take(12) {
        println!("{line}");
    }
    println!("… ({} bytes, every effective section)", export.len());

    // Import: the same parse+validate the daemon's `config.import` runs —
    // a v2 document verbatim, a v1 document migrated, everything else the
    // coded rejection. The honest changed-keys answer rides
    // `config_changed_keys`; re-importing the export verbatim is the
    // no-op the panes rely on (no phantom edit).
    let before = report.effective_config(&runtime).to_v1();
    let (config, _document) = parse_config_document(&export).unwrap_or_else(|err| {
        eprintln!("the import was rejected: {err:#}");
        std::process::exit(1);
    });
    let changed = config_changed_keys(&before, &config.to_v1());
    println!("\n── import (the export, verbatim) ──");
    println!("validate: clean; changed keys: {changed:?}");

    // An edited import lands: flip the privacy gate in the document and
    // the changed-keys answer names exactly what moved.
    let edited = export.replace("auto_download_zip = true", "auto_download_zip = false");
    let (config, _document) = parse_config_document(&edited).unwrap_or_else(|err| {
        eprintln!("the edited import was rejected: {err:#}");
        std::process::exit(1);
    });
    let changed = config_changed_keys(&before, &config.to_v1());
    println!("── import (privacy flipped) ──");
    println!("changed keys: {changed:?}");

    // Reset: the named sections leave the user document so their defaults
    // inherit through the layering — `[daemon]` is never resettable.
    let raw = std::fs::read_to_string(&path).unwrap_or_else(|err| {
        eprintln!("reading the user file failed: {err:#}");
        std::process::exit(1);
    });
    let edited = reset_sections_document(&raw, &["privacy"]).unwrap_or_else(|err| {
        eprintln!("the reset edit failed: {err:#}");
        std::process::exit(1);
    });
    write_atomic(&path, &edited).unwrap_or_else(|err| {
        eprintln!("persisting the reset failed: {err:#}");
        std::process::exit(1);
    });
    println!("\n── reset [privacy] ──");
    println!(
        "the section left the file: {}",
        !edited.contains("[privacy]")
    );
    let after = load_layered_for_paths(None, &path, &runtime)
        .unwrap_or_else(|err| {
            eprintln!("the reload failed: {err:#}");
            std::process::exit(1);
        })
        .effective_config(&runtime);
    println!(
        "privacy.auto_download_zip back to default: {}",
        !after.privacy.auto_download_zip
    );
    let (reparsed, _) = parse_config_document(&edited).unwrap_or_else(|err| {
        eprintln!("the edited document no longer parses: {err:#}");
        std::process::exit(1);
    });
    let _ = ConfigV2::default(); // the defaults the reset inherits from
    println!(
        "the edited document re-validates: schema v{} with {} resettable sections in the catalogue",
        reparsed.schema_version,
        RESETTABLE_SECTIONS.len()
    );
    println!("\nthe daemon wires the same three functions over the AF_UNIX socket —");
    println!("the settings window calls them as config.export / config.import / config.reset.");
}

const USER_FILE: &str = r#"# ContextBraid configuration (v2).
schema_version = 2

[daemon]
socket_path = "/tmp/braid.sock"
protocol_v1_shim = true

[privacy]
auto_download_zip = true

[repos]
roots = ["~/Documents/Repos"]
ignore = [".git", "target"]
"#;
