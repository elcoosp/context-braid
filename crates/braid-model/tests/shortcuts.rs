//! M98 — Global hotkeys and shortcut customization (`docs/milestones/M98.md`):
//! the pure model half — the accelerator grammar, the action catalogue and
//! the `[shortcuts]` document edit the daemon's `shortcuts.set` rides.
//!
//! Plan lines pinned here, quoting `docs/milestones/M98.md`:
//! > **T2.** Recorder UI, conflict detection with system and common apps,
//! > per-action enable.
//! > **T3.** Export to config; expose equivalent Raycast hotkey
//! > instructions.
//! > **A2.** Conflicts are flagged before saving.
//!
//! The daemon test (`braid-daemon/tests/shortcuts_config.rs`) pins the
//! wire; these pin the grammar decisions the wire serves: the canonical
//! text form the config stores (user-editable TOML, so a plain-text
//! grammar — never a key-code integer), the action vocabulary the
//! validation checks membership against, and the duplicate-binding
//! conflict the set path rejects *before* anything is written (A2's
//! daemon half; the recorder UI's own pre-save gate rides the same
//! derivation the Swift model mirrors).

use braid_model::config_v2::{ConfigV2, parse_config_document, set_shortcut_binding};
use braid_model::shortcuts::{Accelerator, HotKeyAction, find_duplicate_bindings};

const DOC_WITH_COMMENTS: &str = "# user config\nschema_version = 2\n\n# privacy note\n[privacy]\nauto_download_zip = true\n\n[shortcuts.global]\n\"open_cockpit\" = \"Alt+Cmd+C\"\n";

/// Every action id parses; the vocabulary is exactly the six main actions
/// the plan's T1 lists (open cockpit, palette, cycle project, jump alert,
/// toggle mute, pause).
#[test]
fn action_vocabulary_is_the_plan_six() {
    let ids: Vec<&str> = HotKeyAction::ALL.iter().map(|a| a.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "open_cockpit",
            "open_palette",
            "cycle_project",
            "jump_alert",
            "toggle_mute",
            "pause",
        ],
        "T1: the six main actions are the catalogue"
    );
    for action in HotKeyAction::ALL {
        assert_eq!(
            HotKeyAction::parse(action.as_str()),
            Some(*action),
            "every id round-trips: {}",
            action.as_str()
        );
    }
    assert_eq!(
        HotKeyAction::parse("open_cockpit"),
        Some(HotKeyAction::OpenCockpit)
    );
    assert_eq!(
        HotKeyAction::parse("cycle_project"),
        Some(HotKeyAction::CycleProject)
    );
    assert_eq!(
        HotKeyAction::parse("m97_toggle"),
        None,
        "unknown ids parse to None"
    );
}

/// The canonical grammar: modifiers in the fixed order Ctrl, Alt, Shift,
/// Cmd (the ⌃⌥⇧⌘ convention) whatever order the input used, and the key
/// as a letter, digit, F-key or named key.
#[test]
fn accelerator_parse_normalizes_modifier_order() {
    let acc = Accelerator::parse("Cmd+Alt+K").expect("a valid accelerator");
    assert_eq!(
        acc.to_string(),
        "Alt+Cmd+K",
        "canonical order is Ctrl,Alt,Shift,Cmd"
    );
    let acc = Accelerator::parse("Shift+Ctrl+F9").expect("a valid F-key accelerator");
    assert_eq!(acc.to_string(), "Ctrl+Shift+F9");
    let acc = Accelerator::parse("Cmd+5").expect("digits bind");
    assert_eq!(acc.to_string(), "Cmd+5");
    let acc = Accelerator::parse("Alt+Cmd+Space").expect("named keys bind");
    assert_eq!(acc.to_string(), "Alt+Cmd+Space");
    // A single-character key is stored uppercase (kVK codes are
    // case-insensitive; the canonical form is the capital).
    let acc = Accelerator::parse("Cmd+k").expect("lowercase input");
    assert_eq!(acc.to_string(), "Cmd+K");
}

/// Modifier-less bindings are rejected: a global hotkey with no modifier
/// would fire on every ordinary keypress of that key.
#[test]
fn accelerator_requires_a_modifier() {
    let err = Accelerator::parse("K").expect_err("bare key is rejected");
    assert!(
        err.contains("at least one modifier"),
        "the rejection says why: {err}"
    );
}

/// Malformed accelerators are rejected with a reason the UI shows verbatim.
#[test]
fn accelerator_rejects_malformed_input() {
    for bad in [
        "",
        "Cmd+",
        "Cmd+K+K",
        "Cmd+Meta+K",
        "Cmd+F20",
        "Cmd+AB",
        "Cmd+Cmd+K",
        "Cmd+Spave",
    ] {
        assert!(
            Accelerator::parse(bad).is_err(),
            "{bad:?} must be rejected by the grammar"
        );
    }
}

/// The duplicate-binding scan (A2's daemon half): two actions bound to the
/// same accelerator are a conflict — the same global key would fire both.
#[test]
fn duplicate_bindings_are_detected() {
    let bindings = [
        ("open_cockpit".to_string(), "Alt+Cmd+C".to_string()),
        ("pause".to_string(), "Alt+Cmd+P".to_string()),
    ]
    .into_iter()
    .collect();
    assert_eq!(find_duplicate_bindings(&bindings), None);
    let bindings = [
        ("open_cockpit".to_string(), "Alt+Cmd+C".to_string()),
        ("pause".to_string(), "Cmd+Alt+C".to_string()),
    ]
    .into_iter()
    .collect();
    let dup = find_duplicate_bindings(&bindings).expect("same accelerator, different text form");
    assert_eq!(dup.0.as_str(), "open_cockpit");
    assert_eq!(dup.1.as_str(), "pause");
}

/// The set path: an upsert lands the canonical form comment-preservingly.
#[test]
fn set_shortcut_binding_upserts_comment_preservingly() {
    let edited =
        set_shortcut_binding(DOC_WITH_COMMENTS, "cycle_project", Some("Cmd+Alt+P")).expect("edits");
    assert!(
        edited.contains("# privacy note"),
        "the untouched sections keep their comments: {edited}"
    );
    assert!(
        edited.contains("cycle_project = \"Alt+Cmd+P\""),
        "the binding lands in canonical form: {edited}"
    );
    assert!(
        edited.contains("\"open_cockpit\" = \"Alt+Cmd+C\""),
        "the existing binding survives the edit: {edited}"
    );
    // The edited document re-validates through the same parse the import
    // rides (the daemon set handler's next step — pinned here so the
    // model cannot drift from the loader).
    let (config, _) = parse_config_document(&edited).expect("the edited document parses");
    assert_eq!(
        config
            .shortcuts
            .global
            .get("cycle_project")
            .map(String::as_str),
        Some("Alt+Cmd+P")
    );
}

/// A removal takes the key (and its now-empty parents) out so defaults
/// inherit, keeping the rest of the file verbatim.
#[test]
fn set_shortcut_binding_removes_comment_preservingly() {
    let edited = set_shortcut_binding(DOC_WITH_COMMENTS, "open_cockpit", None).expect("removes");
    assert!(
        !edited.contains("open_cockpit"),
        "the binding is gone: {edited}"
    );
    assert!(
        edited.contains("# privacy note"),
        "the untouched sections keep their comments: {edited}"
    );
    let (config, _) = parse_config_document(&edited).expect("the edited document parses");
    assert!(
        !config.shortcuts.global.contains_key("open_cockpit"),
        "defaults inherit through the layering after removal"
    );
}

/// Unknown actions and malformed accelerators are the coded rejections the
/// router maps to `E3003`/`E3004` — nothing is written on rejection.
#[test]
fn set_shortcut_binding_rejects_coded() {
    for (action, acc, code) in [
        ("m97_ghost", Some("Cmd+K"), "E3004"),
        ("open_cockpit", Some("bare"), "E3004"),
        ("open_cockpit", Some("Cmd+Meta+K"), "E3004"),
    ] {
        let err = set_shortcut_binding(DOC_WITH_COMMENTS, action, acc)
            .expect_err("the params rejection fires");
        assert!(
            err.to_string().contains(code),
            "{code} for ({action}, {acc:?}): {err}"
        );
        assert!(
            err.to_string().contains("valid: "),
            "the rejection lists the valid vocabulary: {err}"
        );
    }
}

/// A2, daemon half: binding a second action to an accelerator another
/// action already holds is the conflict rejection — flagged before saving,
/// nothing moves.
#[test]
fn set_shortcut_binding_flags_conflicts_before_saving() {
    let err = set_shortcut_binding(DOC_WITH_COMMENTS, "pause", Some("Cmd+Alt+C"))
        .expect_err("the conflict fires");
    assert!(
        err.to_string().contains("E3004") && err.to_string().contains("open_cockpit"),
        "the conflict names the colliding action: {err}"
    );
}

/// An empty document gains the v2 stamp before the section edit, so the
/// written file never parses as a broken v1 attempt (the config.reset
/// stamp convention).
#[test]
fn set_shortcut_binding_stamps_an_empty_document() {
    let edited = set_shortcut_binding("", "pause", Some("Alt+Cmd+P")).expect("edits");
    assert!(
        edited.contains("schema_version = 2"),
        "the stamp precedes the section: {edited}"
    );
    let (config, _) = parse_config_document(&edited).expect("the stamped document parses");
    assert_eq!(
        config.shortcuts.global.get("pause").map(String::as_str),
        Some("Alt+Cmd+P")
    );
}

/// A removal from an empty document is an honest no-op (nothing to write).
#[test]
fn set_shortcut_binding_removal_on_empty_document_is_a_no_op() {
    let edited = set_shortcut_binding("", "pause", None).expect("no-op removal answers");
    assert!(edited.is_empty(), "nothing was written: {edited:?}");
}

/// The layered `validate()` reports the shortcuts problems the describe
/// serves — unknown action, bad grammar and the duplicate conflict, each
/// naming the offending key. (The import path rejects such a document —
/// the loader's E3003 — so the problems surface from the constructed
/// config, the same view the daemon's describe filters.)
#[test]
fn validate_reports_shortcuts_problems() {
    let mut config = ConfigV2::default();
    config
        .shortcuts
        .global
        .insert("m97_ghost".to_string(), "Cmd+K".to_string());
    config
        .shortcuts
        .global
        .insert("open_cockpit".to_string(), "Cmd+F20".to_string());
    config
        .shortcuts
        .global
        .insert("pause".to_string(), "Alt+Cmd+K".to_string());
    config
        .shortcuts
        .global
        .insert("cycle_project".to_string(), "Cmd+Alt+K".to_string());
    let problems: Vec<String> = config
        .validate()
        .into_iter()
        .filter(|p| p.contains("shortcuts."))
        .collect();
    assert!(
        problems
            .iter()
            .any(|p| p.contains("m97_ghost") && p.contains("unknown action")),
        "unknown actions are reported: {problems:?}"
    );
    assert!(
        problems
            .iter()
            .any(|p| p.contains("open_cockpit") && p.contains("F20")),
        "grammar violations are reported: {problems:?}"
    );
    assert!(
        problems
            .iter()
            .any(|p| p.contains("duplicate") && p.contains("pause") && p.contains("cycle_project")),
        "duplicate bindings are reported (both actions named): {problems:?}"
    );
}

/// A clean `[shortcuts]` section yields no problems (the empty map is the
/// shipped default — no invented default bindings).
#[test]
fn validate_is_clean_for_well_formed_bindings() {
    let config = ConfigV2::default();
    assert!(
        config.validate().iter().all(|p| !p.contains("shortcuts.")),
        "the default section is clean: {:?}",
        config.validate()
    );
}
