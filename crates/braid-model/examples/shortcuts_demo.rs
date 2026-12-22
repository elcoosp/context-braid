//! Global-shortcut seam demo (M98, `docs/milestones/M98.md` T3: "Export
//! to config"): the describe → set → conflict → removal round trip the
//! shortcuts pane drives over the daemon's `shortcuts.describe` /
//! `shortcuts.set` methods — here at the model level, the exact functions
//! the daemon handlers call.
//!
//! Run with: `cargo run -p braid-model --example shortcuts_demo`.

use braid_model::config_v2::{set_shortcut_binding, write_atomic};
use braid_model::shortcuts::{Accelerator, HotKeyAction, validate_section};

fn main() {
    let dir = tempfile::tempdir().unwrap_or_else(|_err| std::process::exit(1));
    let path = dir.path().join("config.toml");

    // The user file the daemon owns (the settings window's "user" layer).
    write_atomic(&path, USER_FILE).unwrap_or_else(|err| {
        eprintln!("writing the user file failed: {err:#}");
        std::process::exit(1);
    });
    let raw = std::fs::read_to_string(&path).unwrap_or_default();

    // The describe half: the layered view of the section (the daemon's
    // `shortcuts.describe` filters the same problems out of the layered
    // answer) — here the effective bindings straight from the document.
    println!("── describe: the catalogue and the effective bindings ──");
    let document = std::fs::read_to_string(&path).unwrap_or_default();
    for action in HotKeyAction::ALL {
        let bound = document.lines().find_map(|line| {
            let value = line
                .trim()
                .strip_prefix(&format!("\"{}\" = \"", action.as_str()))?;
            value.strip_suffix('"')
        });
        println!(
            "  {:<14} → {}",
            action.as_str(),
            bound.unwrap_or("(not bound — the default)")
        );
    }

    // The set half, upsert: an unknown order normalizes to the canonical
    // form (the recorder formats whatever the user typed the same way).
    let edited =
        set_shortcut_binding(&raw, "cycle_project", Some("Cmd+Alt+P")).unwrap_or_else(|err| {
            eprintln!("the upsert failed: {err:#}");
            std::process::exit(1);
        });
    println!("── set cycle_project = Cmd+Alt+P (canonical) ──");
    for line in edited.lines().filter(|l| l.contains("cycle_project")) {
        println!("  {line}");
    }

    // A2, daemon half: the second action on the same accelerator is the
    // conflict rejection — flagged before saving, the file never moves.
    println!("── set pause = Cmd+Alt+P (the conflict) ──");
    match set_shortcut_binding(&edited, "pause", Some("Cmd+Alt+P")) {
        Ok(_) => println!("  unexpected: the conflict passed"),
        Err(err) => println!("  rejected: {err}"),
    }

    // Removal: the binding leaves the document, defaults inherit.
    let removed = set_shortcut_binding(&edited, "cycle_project", None).unwrap_or_else(|err| {
        eprintln!("the removal failed: {err:#}");
        std::process::exit(1);
    });
    println!("── remove cycle_project ──");
    println!(
        "  the section still carries open_cockpit: {}",
        removed.contains("open_cockpit")
    );

    // The layered validation view (what the describe's `problems` carry):
    // a clean section answers nothing.
    let (config, _) =
        braid_model::config_v2::parse_config_document(USER_FILE).unwrap_or_else(|err| {
            eprintln!("the golden document failed to parse: {err:#}");
            std::process::exit(1);
        });
    println!(
        "── validate() on the golden section: {:?} problems ──",
        validate_section(&config.shortcuts).len()
    );

    // The grammar, standalone (the recorder's parse→format contract).
    let acc = Accelerator::parse("cmd+alt+k").unwrap_or_else(|err| {
        eprintln!("the grammar rejected the sample: {err}");
        std::process::exit(1);
    });
    println!("── grammar: \u{201c}cmd+alt+k\u{201d} parses to {acc} ──");
}

const USER_FILE: &str = r#"# ContextBraid configuration.
schema_version = 2

[privacy]
auto_download_zip = true

[shortcuts.global]
"open_cockpit" = "Alt+Cmd+C"
"#;
