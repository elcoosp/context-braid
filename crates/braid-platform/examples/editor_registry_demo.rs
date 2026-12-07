//! M59 example — the editor registry and discovery
//! (`docs/milestones/M59.md`).
//!
//! Prints the registry-driven editor catalogue against the fake platform:
//! the T4 entries, the A1 validation (registry + custom, coded rejection
//! for unknown ids) and the T3 custom-editor launch plan (the sandboxed
//! argv template with `{path}` substituted).
//!
//! Run with `cargo run -p braid-platform --example editor_registry_demo`.

use braid_model::CustomEditor;
use braid_platform::editor::{EditorChoice, is_known_editor, resolve_editor_choice};

fn main() {
    println!("registry editors (M59 T4):");
    for entry in braid_platform::platform_registry::EDITORS {
        let spec = braid_platform::editor::resolve_editor_spec(entry.id);
        println!(
            "  {:<16} label={:<22} bundle={:<38} cli={:?}",
            entry.id, entry.display_name, spec.bundle_id, spec.cli_names
        );
    }

    println!("\nA1 validation (registry-driven):");
    for favorite in ["zed", "emacs", "helix", "not-an-editor"] {
        println!("  {favorite:<16} known={} ", is_known_editor(favorite));
    }

    println!("\nT3 custom editor (sandboxed argv template, no shell):");
    let custom = CustomEditor {
        id: "mycode".to_string(),
        label: "My Code".to_string(),
        command: vec!["/opt/bin/mycode".to_string(), "{path}".to_string()],
    };
    match resolve_editor_choice("mycode", std::slice::from_ref(&custom)) {
        Ok(EditorChoice::Custom(plan)) => {
            println!(
                "  launch: {:?}",
                plan.launch_argv(std::path::Path::new("/repos/demo"))
            );
        }
        _ => println!("  resolution failed"),
    }
    match resolve_editor_choice("totally-unknown", std::slice::from_ref(&custom)) {
        Err(reason) => println!("  unknown id -> E3003 reason: {reason}"),
        Ok(_) => println!("  unexpectedly accepted"),
    }
}
