//! M179 demo (`docs/milestones/M179.md`): drives the built-in action
//! library — lists the catalogue with safety classes, runs a safe action,
//! shows the A2 gate denying a restricted action without enablement,
//! enables it per-rule and re-runs, and renders a preview (T2).
//!
//! ```sh
//! cargo run -p braid-daemon --example actions_demo
//! ```

use braid_daemon::actions::{ActionContext, ActionLibrary, ActionOutcome};
use braid_model::actions::SafetyClass;
use braid_model::rules::ActionRef;

fn main() {
    let lib = ActionLibrary::builtin();

    println!("M179 built-in action library — catalogue + safety gate\n");

    // 1. The catalogue with safety classes (A1).
    println!("catalogue ({} actions):", lib.specs().len());
    for spec in lib.specs() {
        println!(
            "  {:<16} [{:<10}] {}",
            spec.name,
            spec.safety.as_str(),
            spec.summary
        );
    }

    // 2. A safe action runs without any enablement.
    let ctx = ActionContext::new();
    let notify = ActionRef::new("notify", "CI failed on main");
    println!("\nrun notify → {:?}", lib.run(&notify, "rule-1", &ctx));

    // 3. A2: a restricted action is denied without per-rule enablement.
    let shell_ctx = ActionContext::new().with("shell");
    let shell = ActionRef::new("run_shell", "/usr/bin/true");
    println!(
        "run run_shell (not enabled) → {:?}",
        lib.run(&shell, "rule-1", &shell_ctx)
    );

    // 4. Enable per-rule (A2) and re-run.
    lib.enable_for_rule("rule-1");
    println!(
        "run run_shell (enabled for rule-1) → {:?}",
        lib.run(&shell, "rule-1", &shell_ctx)
    );
    // enablement is per-rule: rule-2 is still denied.
    println!(
        "run run_shell (rule-2, not enabled) → {:?}",
        lib.run(&shell, "rule-2", &shell_ctx)
    );

    // 5. T2: a missing capability denies even a safe action.
    let clipboard = ActionRef::new("copy_clipboard", "hello");
    println!(
        "run copy_clipboard (no clipboard capability) → {:?}",
        lib.run(&clipboard, "rule-1", &ctx)
    );
    let clipboard_ctx = ActionContext::new().with("clipboard");
    println!(
        "run copy_clipboard (with clipboard) → {:?}",
        lib.run(&clipboard, "rule-1", &clipboard_ctx)
    );

    // 6. T2: preview rendering for the explain / confirmation prompt.
    if let Some(spec) = lib.spec_for("apply_artifact") {
        println!(
            "\npreview (apply_artifact, safety={:?}): {}",
            SafetyClass::Confirm,
            spec.render_preview("sha-9f2a")
        );
    }

    // 7. An unknown action never crashes (A2 defence-in-depth).
    let unknown = ActionRef::new("definitely_not_an_action", "x");
    match lib.run(&unknown, "rule-1", &ctx) {
        ActionOutcome::Unknown { name } => println!("unknown action `{name}` did not crash"),
        other => println!("unexpected: {other:?}"),
    }
}
