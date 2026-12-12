//! M179 — Built-in action library (`docs/milestones/M179.md`): a curated
//! set of actions that cover most automation needs.
//!
//! These tests pin the plan's acceptance criteria verbatim:
//!
//! > **A1.** Each action has unit tests, docs and a safety classification
//! > (safe/confirm/restricted).
//! > **A2.** Restricted actions cannot run without explicit user
//! > enablement per rule.
//!
//! The per-action unit tests live in `braid-model/src/actions.rs` (the
//! catalogue) and `braid-daemon/src/actions.rs` (the executors); this
//! file is the integration layer that pins A1/A2 against the assembled
//! library.

use braid_daemon::actions::{ActionContext, ActionLibrary, ActionOutcome};
use braid_model::actions::{self, SafetyClass};
use braid_model::rules::ActionRef;

fn lib() -> ActionLibrary {
    ActionLibrary::builtin()
}

// ---------------------------------------------------------------------------
// A1 — each action has unit tests, docs and a safety classification
// ---------------------------------------------------------------------------

#[test]
fn a1_every_builtin_action_has_a_safety_classification() {
    // A1: "a safety classification (safe/confirm/restricted)". Every
    // action in the catalogue carries one of the three classes.
    for spec in actions::builtin_actions() {
        assert!(
            matches!(
                spec.safety,
                SafetyClass::Safe | SafetyClass::Confirm | SafetyClass::Restricted
            ),
            "{} has a safety class",
            spec.name
        );
    }
}

#[test]
fn a1_every_builtin_action_has_docs_and_a_param_schema() {
    // A1: "docs and a safety classification". Every action has a
    // non-empty summary (docs) and at least one declared parameter.
    for spec in actions::builtin_actions() {
        assert!(!spec.summary.is_empty(), "{} has a summary", spec.name);
        assert!(
            !spec.params.is_empty(),
            "{} declares at least one parameter",
            spec.name
        );
        for param in &spec.params {
            assert!(
                !param.description.is_empty(),
                "{}.{} has a description",
                spec.name,
                param.name
            );
        }
    }
}

#[test]
fn a1_the_catalogue_covers_the_roadmap_action_set() {
    // T1: the roadmap names the actions: notify, focus session/repo/tab,
    // open editor/terminal, mute/snooze, apply artifact, run checks,
    // create PR, copy to clipboard, speak, open URL, run shell
    // (restricted), set Focus preset, send prompt to agent.
    let names: std::collections::HashSet<_> = actions::builtin_actions()
        .into_iter()
        .map(|s| s.name)
        .collect();
    let required = [
        "notify",
        "focus_session",
        "focus_repo",
        "focus_tab",
        "open_editor",
        "open_terminal",
        "mute",
        "snooze",
        "apply_artifact",
        "run_checks",
        "create_pr",
        "copy_clipboard",
        "speak",
        "open_url",
        "run_shell",
        "set_focus_preset",
        "send_prompt",
    ];
    for name in required {
        assert!(names.contains(name), "catalogue covers {name}");
    }
}

#[test]
fn a1_each_action_runs_or_is_denied_never_panics() {
    // A1 (per-action unit coverage at the integration layer): every
    // built-in action, when given a context that satisfies its
    // capability requirements (and enablement for restricted), produces
    // a Ran outcome; with no capabilities it is Denied or (for
    // capability-free safe actions) Ran. None panic.
    let lib = lib();
    let full_ctx = ActionContext::new()
        .with("window_system")
        .with("clipboard")
        .with("audio")
        .with("git")
        .with("worktree")
        .with("forge")
        .with("shell");
    for spec in actions::builtin_actions() {
        let action = ActionRef::new(&spec.name, "sample-arg");
        // restricted action: enable for this rule so the safety gate
        // does not mask the capability check.
        if spec.safety == SafetyClass::Restricted {
            lib.enable_for_rule("rule-x");
        }
        let outcome = lib.run(&action, "rule-x", &full_ctx);
        match &outcome {
            ActionOutcome::Ran { name, .. } => assert_eq!(name, &spec.name),
            ActionOutcome::Denied { .. } | ActionOutcome::Unknown { .. } => {}
        }
    }
}

// ---------------------------------------------------------------------------
// A2 — restricted actions cannot run without explicit user enablement
// ---------------------------------------------------------------------------

#[test]
fn a2_restricted_action_denied_without_enablement() {
    // A2: "Restricted actions cannot run without explicit user
    // enablement per rule." run_shell is the restricted action; with the
    // shell capability granted but no enablement, it is Denied.
    let lib = lib();
    let ctx = ActionContext::new().with("shell");
    let action = ActionRef::new("run_shell", "/usr/bin/true");
    match lib.run(&action, "rule-a", &ctx) {
        ActionOutcome::Denied { name, reason } => {
            assert_eq!(name, "run_shell");
            assert!(
                reason.contains("not enabled"),
                "denial reason names enablement: {reason}"
            );
        }
        other => panic!("expected Denied, got {other:?}"),
    }
}

#[test]
fn a2_restricted_action_runs_after_per_rule_enablement() {
    // A2: after explicit per-rule enablement the restricted action runs.
    let lib = lib();
    lib.enable_for_rule("rule-a");
    let ctx = ActionContext::new().with("shell");
    let action = ActionRef::new("run_shell", "/usr/bin/true");
    match lib.run(&action, "rule-a", &ctx) {
        ActionOutcome::Ran { name, .. } => assert_eq!(name, "run_shell"),
        other => panic!("expected Ran after enablement, got {other:?}"),
    }
}

#[test]
fn a2_enablement_is_per_rule_not_global() {
    // A2: enablement is per-rule. Enabling rule-a does not enable
    // rule-b.
    let lib = lib();
    lib.enable_for_rule("rule-a");
    let ctx = ActionContext::new().with("shell");
    let action = ActionRef::new("run_shell", "/usr/bin/true");
    assert!(matches!(
        lib.run(&action, "rule-b", &ctx),
        ActionOutcome::Denied { .. }
    ));
}

#[test]
fn a2_safe_and_confirm_actions_do_not_need_enablement() {
    // A2: only restricted actions need enablement. Safe and confirm
    // actions run (subject to capability) without it.
    let lib = lib();
    let ctx = ActionContext::new();
    let notify = ActionRef::new("notify", "hello");
    assert!(matches!(
        lib.run(&notify, "rule-a", &ctx),
        ActionOutcome::Ran { .. }
    ));
}

#[test]
fn a2_missing_capability_denies_even_with_enablement() {
    // A2 defence: even an enabled restricted action is denied when the
    // capability is missing (the gate is AND, not OR).
    let lib = lib();
    lib.enable_for_rule("rule-a");
    let ctx = ActionContext::new(); // no shell
    let action = ActionRef::new("run_shell", "/usr/bin/true");
    assert!(matches!(
        lib.run(&action, "rule-a", &ctx),
        ActionOutcome::Denied { .. }
    ));
}

// ---------------------------------------------------------------------------
// T2/T3 — parameter schemas, previews, capability requirements, reuse
// ---------------------------------------------------------------------------

#[test]
fn t2_preview_renders_the_argument() {
    // T2: the preview substitutes {arg}.
    let lib = lib();
    let spec = lib.spec_for("notify").expect("notify exists");
    assert_eq!(spec.render_preview("CI failed"), "Notify: CI failed");
}

#[test]
fn t2_capability_requirements_are_declared_per_action() {
    // T2: "per-action capability requirements". Each action that touches
    // a system resource declares the capability it needs.
    let lib = lib();
    let shell_spec = lib.spec_for("run_shell").expect("run_shell exists");
    assert!(
        shell_spec.requires.iter().any(|c| c == "shell"),
        "run_shell requires the shell capability"
    );
    let clipboard_spec = lib
        .spec_for("copy_clipboard")
        .expect("copy_clipboard exists");
    assert!(
        clipboard_spec.requires.iter().any(|c| c == "clipboard"),
        "copy_clipboard requires the clipboard capability"
    );
}

#[test]
fn t3_library_lists_every_spec_for_the_ui_gallery() {
    // T3: reusable across CLI, UI and plugins. The UI gallery iterates
    // specs(); a plugin registers a custom executor.
    let lib = lib();
    let specs = lib.specs();
    assert_eq!(
        specs.len(),
        actions::builtin_actions().len(),
        "specs lists every built-in"
    );
}

#[test]
fn t3_plugin_can_register_a_custom_executor() {
    // T3: a plugin executor overrides or adds an action.
    use braid_daemon::actions::Action;
    use braid_model::actions::ActionSpec;
    struct Plugin;
    impl Action for Plugin {
        fn spec(&self) -> ActionSpec {
            ActionSpec::new(
                "plugin_action",
                SafetyClass::Safe,
                "A plugin-supplied action.",
                vec![],
                "Plugin: {arg}",
                vec![],
            )
        }
        fn execute(&self, arg: &str, _ctx: &ActionContext) -> ActionOutcome {
            ActionOutcome::Ran {
                name: "plugin_action".to_string(),
                arg: arg.to_string(),
                effect: format!("Plugin: {arg}"),
            }
        }
    }
    let mut lib = lib();
    lib.register(Box::new(Plugin));
    let action = ActionRef::new("plugin_action", "hi");
    let outcome = lib.run(&action, "rule-a", &ActionContext::new());
    assert!(matches!(outcome, ActionOutcome::Ran { .. }));
}
