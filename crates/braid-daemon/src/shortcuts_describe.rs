//! The shortcuts pane's describe assembly (M98, `docs/milestones/M98.md`):
//! the T1 action catalogue (the six main actions, their A1 locale keys and
//! help sentences, the T3 Raycast instructions), the effective
//! `[shortcuts]` bindings the layered loader reports, and the section's
//! validation problems.
//!
//! Seam ownership: the bindings come from the same layered read
//! `config.describe` renders (defaults < user < runtime over the
//! session-pinned user file), so the pane binds to what the app's hotkey
//! service will register — the file's answer, never a guess (INV-15).
//! The daemon does not register hotkeys itself: registration is the
//! app's macOS-only Carbon seam (`HotKeyService.swift`, the real
//! `RegisterEventHotKey`), fed by this describe's answer.

use braid_proto::v2::{ShortcutsActionEntry, ShortcutsBinding, ShortcutsDescribeResult};
use std::path::Path;

/// The catalogue prose: what each action does (one sentence) and the T3
/// Raycast instruction — the real Raycast command names for actions that
/// have an equivalent command (`Open Project Cockpit`, `Cycle Active
/// Project Windows`, `Jump to Next Agent Alert`), the honest note for the
/// ones only the app serves (the palette is the app's own switcher; the
/// mute quick toggle and the pause gate live in the menu bar popover, no
/// Raycast command targets them).
const CATALOGUE: &[(braid_model::shortcuts::HotKeyAction, &str, &str)] = &[
    (
        braid_model::shortcuts::HotKeyAction::OpenCockpit,
        "Open the ContextBraid cockpit window.",
        "In Raycast, set a Hotkey for the “Open Project Cockpit” command (Settings → Extensions → ContextBraid).",
    ),
    (
        braid_model::shortcuts::HotKeyAction::OpenPalette,
        "Open the command palette — the fuzzy switcher across repos, sessions, artifacts and actions.",
        "No Raycast command opens the palette (it is the app's own switcher); bind it here.",
    ),
    (
        braid_model::shortcuts::HotKeyAction::CycleProject,
        "Cycle the active project's windows to the next one.",
        "In Raycast, set a Hotkey for the “Cycle Active Project Windows” command (Settings → Extensions → ContextBraid).",
    ),
    (
        braid_model::shortcuts::HotKeyAction::JumpAlert,
        "Jump to the next agent alert — focus the window the attention queue points at.",
        "In Raycast, set a Hotkey for the “Jump to Next Agent Alert” command (Settings → Extensions → ContextBraid).",
    ),
    (
        braid_model::shortcuts::HotKeyAction::ToggleMute,
        "Toggle the active workspace's notification mute (the menu bar's quick toggle).",
        "No Raycast command mutes the active workspace; use the menu bar popover's mute toggle or bind it here.",
    ),
    (
        braid_model::shortcuts::HotKeyAction::Pause,
        "Toggle the “Pause ContextBraid” gate — while paused nothing delivers.",
        "No Raycast command toggles pause; use the menu bar popover's pause toggle or bind it here.",
    ),
];

/// The action catalogue the describe serves: one row per action in
/// declaration order, each with its locale key (`shortcuts.action.<id>` —
/// localized in all 14 daemon catalogues, A1), its help sentence and its
/// Raycast instruction (T3).
#[must_use]
pub fn action_catalogue() -> Vec<ShortcutsActionEntry> {
    CATALOGUE
        .iter()
        .map(|(action, help, raycast_hint)| ShortcutsActionEntry {
            id: action.as_str().to_string(),
            label_key: format!("shortcuts.action.{}", action.as_str()),
            help: (*help).to_string(),
            raycast_hint: (*raycast_hint).to_string(),
        })
        .collect()
}

/// The router-side finalize: the layered read runs here (`spawn_blocking` —
/// INV-01, the `config.describe` convention) over the session-pinned user
/// file, and the effective `[shortcuts]` bindings + the section's
/// validation problems ride the answer.
///
/// # Errors
///
/// Returns an error when the layered load itself fails (an unreadable
/// user file) — a load failure is surfaced, never silently defaulted
/// (INV-15; the M14 A1 problem-line discipline).
pub fn finalize(user: &Path) -> anyhow::Result<ShortcutsDescribeResult> {
    let runtime = braid_model::config_v2::RuntimeOverrides::from_env();
    let report = braid_model::config_v2::load_layered_for_paths(None, user, &runtime)?;
    let effective = report.effective_config(&runtime);
    let mut problems: Vec<String> = report
        .errors()
        .iter()
        .filter(|error| error.message.contains("shortcuts."))
        .map(|error| match error.line {
            Some(ln) => format!("{} (line {ln})", error.message),
            None => error.message.clone(),
        })
        .collect();
    problems.extend(
        effective
            .validate()
            .into_iter()
            .filter(|problem| problem.contains("shortcuts.")),
    );
    let bindings = effective
        .shortcuts
        .global
        .iter()
        .filter(|(id, _)| braid_model::shortcuts::HotKeyAction::parse(id).is_some())
        .map(|(id, accelerator)| ShortcutsBinding {
            action: id.clone(),
            accelerator: accelerator.clone(),
        })
        .collect();
    Ok(ShortcutsDescribeResult {
        actions: action_catalogue(),
        bindings,
        problems,
    })
}

#[cfg(test)]
mod tests {
    use super::{CATALOGUE, action_catalogue, finalize};
    use braid_model::shortcuts::HotKeyAction;
    use std::path::PathBuf;

    #[test]
    fn catalogue_covers_every_action_with_prose() {
        assert_eq!(CATALOGUE.len(), HotKeyAction::ALL.len());
        for (action, help, raycast_hint) in CATALOGUE {
            assert!(!help.is_empty(), "every action says what it does");
            assert!(
                !raycast_hint.is_empty(),
                "T3: every action carries its Raycast instruction"
            );
            // Positional destructure: `action` is covered by the
            // `CATALOGUE.len()` == `HotKeyAction::ALL.len()` assertion
            // above; the discard is deliberate (M29 T2 rationale).
            let _ = *action;
        }
        let rows = action_catalogue();
        for row in &rows {
            assert!(
                row.label_key.starts_with("shortcuts.action."),
                "A1: the locale key rides the row: {}",
                row.label_key
            );
        }
    }

    #[test]
    fn finalize_reports_bindings_sorted_and_problems() -> anyhow::Result<()> {
        let dir = tempfile::Builder::new()
            .prefix("braid-m98-finalize-")
            .tempdir()?;
        let user: PathBuf = dir.path().join("config.toml");
        std::fs::write(
            &user,
            "schema_version = 2\n\n[shortcuts.global]\n\"pause\" = \"Alt+Cmd+P\"\n\"open_cockpit\" = \"Cmd+F20\"\n",
        )?;
        let result = finalize(&user)?;
        let ids: Vec<&str> = result
            .bindings
            .iter()
            .map(|binding| binding.action.as_str())
            .collect();
        assert_eq!(ids, vec!["open_cockpit", "pause"], "sorted by action id");
        // The grammar violation rides the loader's error path (the boot
        // loader rejects the section honestly) — the problem is surfaced,
        // never silently defaulted (INV-15).
        assert!(
            result
                .problems
                .iter()
                .any(|p| p.contains("open_cockpit") && p.contains("F20")),
            "the grammar violation surfaces: {:?}",
            result.problems
        );
        Ok(())
    }
}
