//! Editor catalogue and the favorite-editor mapping (portable, no Apple
//! frameworks). The catalogue itself lives in `registry/editors.yaml` and is
//! compiled into [`crate::platform_registry`] (M35 T2/T3) — this module
//! maps the user's `editor.favorite` setting onto it.
//!
//! M59 (`docs/milestones/M59.md`) extends the mapping in three ways: the
//! known-editor validation is registry-driven (A1 — unknown ids are
//! rejected with a coded error, never a silent fallback), every entry
//! carries CLI probe names for the registry-driven open path (T1/T2), and
//! user-defined editors from `[editors.custom]` resolve through
//! [`resolve_editor_choice`] with a sandboxed argv template (T3).

use braid_model::CustomEditor;

/// Static description of a supported editor (used for window discovery,
/// activation and CLI opening).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditorSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub bundle_id: &'static str,
    pub cli_app: &'static str,
    /// CLI probe names of the registry-driven open path (M59 T1): the
    /// activator tries them on the search path before `open -a`.
    pub cli_names: &'static [&'static str],
}

/// The resolved launch plan for a favorite editor (M59 T2/T3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorChoice {
    /// A registry editor (the activator opens it through the CLI probe or
    /// `open -a`).
    Registry(EditorSpec),
    /// A user-defined editor: the validated argv template with `{path}`
    /// substituted at launch time (direct process spawn, never a shell).
    Custom(CustomEditor),
}

/// The registry entry matching `favorite` (exact alias match,
/// case-insensitive), or `None` when the id is unknown (M59 A1: callers
/// reject unknown ids with a coded error instead of a silent fallback).
#[must_use]
pub fn editor_entry(favorite: &str) -> Option<&'static crate::platform_registry::EditorEntry> {
    let key = favorite.trim().to_lowercase();
    crate::platform_registry::EDITORS
        .iter()
        .find(|editor| editor.aliases.contains(&key.as_str()))
}

/// Resolves the user's `editor.favorite` setting to a concrete [`EditorSpec`]
/// through the registry (M35 T3): aliases come from `registry/editors.yaml`,
/// and the single `default: true` entry is the fallback for unknown values.
/// Config *updates* must validate through [`resolve_editor_choice`] (M59 A1)
/// — this mapping stays the last-resort defense for already-persisted
/// configs, so a corrupted favorite can never crash the daemon.
#[must_use]
pub fn resolve_editor_spec(favorite: &str) -> EditorSpec {
    let entry = editor_entry(favorite).unwrap_or(crate::platform_registry::default_editor());
    EditorSpec {
        id: entry.id,
        label: entry.display_name,
        bundle_id: entry.bundle_id.unwrap_or(""),
        cli_app: entry.cli_app.unwrap_or(""),
        cli_names: entry.cli_names,
    }
}

/// Resolves `favorite` against the registry and the user-defined editors
/// (M59 T2/T3). Unknown ids return `Err` with the supported list — the
/// caller wraps it in the coded `E3003` error (`REQ-049`).
///
/// # Errors
///
/// Returns a human-readable reason when the favorite is empty, unknown, or
/// names a custom editor whose template violates the sandbox contract.
pub fn resolve_editor_choice(
    favorite: &str,
    custom: &[CustomEditor],
) -> Result<EditorChoice, String> {
    let key = favorite.trim().to_lowercase();
    if key.is_empty() {
        return Err("favorite_editor must not be empty".to_string());
    }
    if let Some(entry) = editor_entry(&key) {
        return Ok(EditorChoice::Registry(EditorSpec {
            id: entry.id,
            label: entry.display_name,
            bundle_id: entry.bundle_id.unwrap_or(""),
            cli_app: entry.cli_app.unwrap_or(""),
            cli_names: entry.cli_names,
        }));
    }
    if let Some(editor) = custom.iter().find(|editor| editor.id.to_lowercase() == key) {
        editor
            .validate()
            .map_err(|reason| format!("custom editor '{}': {reason}", editor.id))?;
        return Ok(EditorChoice::Custom(editor.clone()));
    }
    let mut supported: Vec<String> = crate::platform_registry::EDITORS
        .iter()
        .map(|editor| editor.id.to_string())
        .collect();
    supported.extend(custom.iter().map(|editor| editor.id.to_lowercase()));
    Err(format!(
        "unknown editor '{key}' (supported: {})",
        supported.join(", ")
    ))
}

/// Whether `favorite` names a supported editor — registry-driven (M59 A1:
/// every alias in `registry/editors.yaml` is known; the hard-coded match
/// list is gone). Custom editors need [`is_known_editor_with_custom`].
#[must_use]
pub fn is_known_editor(favorite: &str) -> bool {
    editor_entry(favorite).is_some()
}

/// [`is_known_editor`] extended with the user-defined editors (M59 T3):
/// a favorite may name any `[editors.custom]` id.
#[must_use]
pub fn is_known_editor_with_custom(favorite: &str, custom: &[CustomEditor]) -> bool {
    is_known_editor(favorite)
        || custom
            .iter()
            .any(|editor| editor.id == favorite.trim().to_lowercase())
}

/// Every editor id the daemon can synthesize as an editor tab, including the
/// generic `"editor"` synthetic id (M0 H-053: the shared role/status/filter
/// helper must cover all of them, not just `editor`/`zed`).
pub const EDITOR_BROWSER_IDS: [&str; 6] =
    ["zed", "cursor", "vscode", "windsurf", "neovim", "editor"];

/// Shared editor-tab role test (M0 H-053): true for every editor id the
/// daemon emits (specific editors and the synthetic `editor` tab).
#[must_use]
pub fn is_editor_browser(browser: &str) -> bool {
    let b = browser.trim().to_lowercase();
    EDITOR_BROWSER_IDS.contains(&b.as_str())
}

/// Builds the editor-CLI argv that opens a remote editor workspace (M210
/// T3, `docs/milestones/M210.md`: "Open/focus actions via editor CLIs").
/// VS Code-family CLIs address a remote workspace by its folder URI, not a
/// local path, so the argv is `['<cli>', '--folder-uri', '<uri>']` — the
/// workspace's round-tripped [`RemoteWorkspace::uri`] rides as ONE argument,
/// and a hostile authority can never split into extra argv elements
/// (INV-11). WSL is not applicable (T1) — `None` and the caller keeps its
/// local behavior.
#[must_use]
pub fn remote_workspace_open_argv(
    spec: &EditorSpec,
    workspace: &crate::workspace_parse::RemoteWorkspace,
) -> Option<Vec<String>> {
    if matches!(workspace.kind, crate::workspace_parse::RemoteKind::Wsl) {
        return None;
    }
    let program = spec.cli_names.first().copied().unwrap_or(spec.id);
    Some(vec![
        program.to_string(),
        "--folder-uri".to_string(),
        workspace.uri(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favorite_editor_names_map_to_known_specs() {
        assert_eq!(resolve_editor_spec("Cursor").id, "cursor");
        assert_eq!(resolve_editor_spec("code").id, "vscode");
        assert_eq!(resolve_editor_spec(" nvim ").id, "neovim");
    }

    /// M0 H-053: the shared role test must cover every editor id the daemon
    /// synthesizes (including the generic `editor` tab).
    #[test]
    fn editor_browser_test_covers_all_editor_ids() {
        for id in EDITOR_BROWSER_IDS {
            assert!(is_editor_browser(id), "{id} must count as editor");
        }
        assert!(!is_editor_browser("chrome"));
        assert!(!is_editor_browser("brave"));
        assert!(!is_editor_browser("edge"));
        assert!(!is_editor_browser(""));
        assert!(is_editor_browser(" Zed "), "case/whitespace tolerant");
    }

    /// M0 H-025 + M59 A1: known editors validate through the registry;
    /// unknown values are rejected by `update_config` (E3003) instead of
    /// silently falling back to Zed.
    #[test]
    fn known_editor_validation_is_registry_driven() {
        for known in [
            "zed", "cursor", "vscode", "code", "windsurf", "neovim", "nvim",
        ] {
            assert!(is_known_editor(known), "{known} must be known");
        }
        assert!(is_known_editor("emacs"), "M59 T4 adds emacs");
        assert!(is_known_editor("helix"), "M59 T4 adds helix");
        assert!(!is_known_editor("not-an-editor"));
        assert!(!is_known_editor(""));
        assert!(!is_known_editor("  "));
        // The synthetic `editor` tab id is not a launchable editor.
        assert!(!is_known_editor("editor"));
    }

    /// M59 T3: custom editors resolve with a sandboxed argv template;
    /// violations surface as errors, never as shell launches.
    #[test]
    fn custom_editors_resolve_with_sandbox_validation() {
        let ok = CustomEditor {
            id: "mycode".to_string(),
            label: "My Code".to_string(),
            command: vec!["/opt/bin/mycode".to_string(), "{path}".to_string()],
        };
        let choice =
            resolve_editor_choice("MyCode", std::slice::from_ref(&ok)).expect("valid custom");
        assert_eq!(choice, EditorChoice::Custom(ok.clone()));
        assert!(is_known_editor_with_custom(
            "mycode",
            std::slice::from_ref(&ok)
        ));
        assert_eq!(
            ok.launch_argv(std::path::Path::new("/repos/demo")),
            vec!["/opt/bin/mycode".to_string(), "/repos/demo".to_string()]
        );

        // Substitution inside a token (--file={path}).
        let inline = CustomEditor {
            id: "inline".to_string(),
            label: "Inline".to_string(),
            command: vec!["edit".to_string(), "--file={path}".to_string()],
        };
        assert_eq!(
            inline.launch_argv(std::path::Path::new("/r/d")),
            vec!["edit".to_string(), "--file=/r/d".to_string()]
        );

        for (bad, fragment) in [
            (
                CustomEditor {
                    id: "shelly".to_string(),
                    label: "Shelly".to_string(),
                    command: vec![
                        "sh".to_string(),
                        "-c".to_string(),
                        "code {path}".to_string(),
                    ],
                },
                "must not launch a shell",
            ),
            (
                CustomEditor {
                    id: "nopath".to_string(),
                    label: "NoPath".to_string(),
                    command: vec!["code".to_string()],
                },
                "exactly one {path}",
            ),
            (
                CustomEditor {
                    id: "Bad Id".to_string(),
                    label: "Bad".to_string(),
                    command: vec!["code".to_string(), "{path}".to_string()],
                },
                "slug",
            ),
            (
                CustomEditor {
                    id: "twice".to_string(),
                    label: "Twice".to_string(),
                    command: vec![
                        "code".to_string(),
                        "{path}".to_string(),
                        "{path}".to_string(),
                    ],
                },
                "exactly one {path}",
            ),
        ] {
            let reason = resolve_editor_choice(&bad.id, std::slice::from_ref(&bad))
                .expect_err("sandbox violation must fail");
            assert!(
                reason.contains(fragment),
                "{reason:?} must mention {fragment}"
            );
        }

        // Unknown favorites report the supported list.
        let reason = resolve_editor_choice("not-an-editor", std::slice::from_ref(&ok))
            .expect_err("unknown ids are rejected");
        assert!(reason.contains("not-an-editor") && reason.contains("zed"));
    }
}

#[cfg(test)]
mod registry_tests {
    use super::resolve_editor_spec;

    /// M35 A1/T3 (`docs/milestones/M35.md`): the editor catalogue is a
    /// registry lookup — aliases, bundle ids and the Zed fallback come from
    /// `registry/editors.yaml` via `platform_registry.gen.rs`.
    #[test]
    fn m35_editor_aliases_and_fallback() {
        let vscode = resolve_editor_spec("code");
        assert_eq!(vscode.id, "vscode");
        assert_eq!(vscode.bundle_id, "com.microsoft.VSCode");
        let neovim = resolve_editor_spec("NVIM");
        assert_eq!(neovim.label, "Neovim");
        let zed = resolve_editor_spec("");
        assert_eq!(zed.id, "zed");
        // M59: emacs is a registry editor now; the fallback only covers
        // genuinely unknown values.
        assert_eq!(resolve_editor_spec("definitely-not-an-editor").id, "zed");
    }

    /// The registry declares exactly one default editor (the fallback).
    #[test]
    fn m35_single_default_editor() {
        assert_eq!(
            crate::platform_registry::EDITORS
                .iter()
                .filter(|entry| entry.is_default)
                .count(),
            1
        );
    }

    /// M35 T1: the terminal registry compiles into the platform tables.
    #[test]
    fn m35_terminal_registry_entries() {
        let ghostty = crate::platform_registry::TERMINALS
            .iter()
            .find(|entry| entry.id == "ghostty");
        assert_eq!(
            ghostty.map(|entry| entry.bundle_id),
            Some(Some("com.mitchellh.ghostty"))
        );
        assert_eq!(ghostty.map(|entry| entry.kind), Some("emulator"));
        let helix = crate::platform_registry::TERMINALS
            .iter()
            .find(|entry| entry.id == "helix");
        assert_eq!(helix.map(|entry| entry.exe_names), Some(&["hx"][..]));
    }
}

#[cfg(test)]
mod m59_tests {
    use super::{EDITOR_BROWSER_IDS, is_editor_browser, is_known_editor, resolve_editor_spec};

    /// M59 A1 (`docs/milestones/M59.md`): "Unknown editor IDs are rejected
    /// with a coded error; the UI lists only installed editors." The
    /// validation is registry-driven — every alias in `registry/editors.yaml`
    /// is known, everything else is rejected by `update_config` (E3003).
    /// M59 T4 expands the catalogue: `Zed`, `Cursor`, `VS Code` (+Insiders),
    /// Windsurf, `VSCodium`, Sublime Text, Nova, `Xcode`, the `JetBrains` family
    /// and `Neovim`/`Helix`/`Emacs` via terminal.
    #[test]
    fn m59_registry_covers_the_milestone_catalogue() {
        for id in [
            "zed",
            "cursor",
            "vscode",
            "vscode-insiders",
            "vscodium",
            "windsurf",
            "sublime-text",
            "nova",
            "xcode",
            "intellij-idea",
            "pycharm",
            "webstorm",
            "neovim",
            "helix",
            "emacs",
        ] {
            assert!(is_known_editor(id), "{id} must be a known editor (M59 T4)");
        }
        assert!(
            !is_known_editor("not-an-editor"),
            "unknown ids stay unknown"
        );
    }

    /// M59 A2: "Opening a repo works for every registry editor in the
    /// fake-platform contract tests." Every registry entry resolves through
    /// at least one alias and carries a launch strategy — CLI probe names
    /// (the registry-driven open path) or a bundle id for `open -a`.
    #[test]
    fn m59_every_registry_editor_resolves_with_a_launch_strategy() {
        for entry in crate::platform_registry::EDITORS {
            let resolved = resolve_editor_spec(entry.id);
            assert_eq!(resolved.id, entry.id, "id alias resolves to itself");
            assert!(
                !resolved.cli_names.is_empty() || !resolved.bundle_id.is_empty(),
                "{} carries a launch strategy (cli_names or bundle_id)",
                entry.id
            );
        }
    }

    /// M59 A2: "Opening a repo works for every registry editor in the
    /// fake-platform contract tests." Every entry opens through the fake
    /// activator and the open is recorded with the right editor id.
    #[test]
    fn m59_every_registry_editor_opens_through_the_fake_platform() {
        use crate::traits::AppActivator as _;
        let fake = crate::fake::FakePlatform::new();
        for entry in crate::platform_registry::EDITORS {
            fake.activator
                .open_in_favorite_editor(entry.id, std::path::Path::new("/repos/demo"))
                .expect("the fake platform opens every registry editor");
        }
        let opened = fake.activator.opened_editors();
        assert!(
            opened.iter().any(|(favorite, path)| favorite == "vscode"
                && path == std::path::Path::new("/repos/demo")),
            "the vscode open is recorded: {opened:?}"
        );
        assert_eq!(opened.len(), crate::platform_registry::EDITORS.len());
    }

    /// M0 H-053 still holds under the expanded registry: the synthetic
    /// `editor` tab id is not a launchable editor id.
    #[test]
    fn m59_synthetic_editor_tab_is_not_a_registry_editor() {
        assert!(is_editor_browser("editor"));
        assert!(!is_known_editor("editor"));
        assert!(EDITOR_BROWSER_IDS.contains(&"editor"));
    }
}
