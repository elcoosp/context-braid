//! Editor catalogue and the favorite-editor mapping (portable, no Apple
//! frameworks). The catalogue itself lives in `registry/editors.yaml` and is
//! compiled into [`crate::platform_registry`] (M35 T2/T3) — this module only
//! maps the user's `editor.favorite` setting onto it.

/// Static description of a supported editor (used for window discovery,
/// activation and CLI opening).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditorSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub bundle_id: &'static str,
    pub cli_app: &'static str,
}

/// Resolves the user's `editor.favorite` setting to a concrete [`EditorSpec`]
/// through the registry (M35 T3): aliases come from `registry/editors.yaml`,
/// and the single `default: true` entry is the fallback for unknown values.
#[must_use]
pub fn resolve_editor_spec(favorite: &str) -> EditorSpec {
    let key = favorite.trim().to_lowercase();
    let entry = crate::platform_registry::EDITORS
        .iter()
        .find(|editor| editor.aliases.contains(&key.as_str()))
        .unwrap_or(crate::platform_registry::default_editor());
    EditorSpec {
        id: entry.id,
        label: entry.display_name,
        bundle_id: entry.bundle_id.unwrap_or(""),
        cli_app: entry.cli_app.unwrap_or(""),
    }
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

/// Whether `favorite` names a supported editor (M0 H-025): unknown values are
/// rejected by `update_config` instead of silently falling back to Zed.
#[must_use]
pub fn is_known_editor(favorite: &str) -> bool {
    let f = favorite.trim().to_lowercase();
    matches!(
        f.as_str(),
        "zed"
            | "cursor"
            | "vscode"
            | "code"
            | "visual studio code"
            | "windsurf"
            | "neovim"
            | "nvim"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favorite_editor_names_map_to_known_specs() {
        assert_eq!(resolve_editor_spec("Cursor").id, "cursor");
        assert_eq!(resolve_editor_spec("code").id, "vscode");
        assert_eq!(resolve_editor_spec(" nvim ").id, "neovim");
        assert_eq!(resolve_editor_spec("unknown-thing").id, "zed");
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

    /// M0 H-025: known editors validate; unknown values must be rejected by
    /// `update_config` instead of silently falling back to Zed.
    #[test]
    fn known_editor_validation() {
        for known in [
            "zed",
            "cursor",
            "vscode",
            "code",
            "windsurf",
            "neovim",
            "nvim",
            "visual studio code",
        ] {
            assert!(is_known_editor(known), "{known} must be known");
        }
        assert!(!is_known_editor("emacs"));
        assert!(!is_known_editor(""));
        assert!(!is_known_editor("  "));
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
        assert_eq!(resolve_editor_spec("emacs").id, "zed");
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
