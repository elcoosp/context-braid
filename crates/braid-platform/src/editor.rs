//! Editor catalogue and the favorite-editor mapping (portable, no Apple
//! frameworks).

/// Static description of a supported editor (used for window discovery,
/// activation and CLI opening).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditorSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub bundle_id: &'static str,
    pub cli_app: &'static str,
}

/// Resolves the user's `editor.favorite` setting to a concrete [`EditorSpec`].
#[must_use]
pub fn resolve_editor_spec(favorite: &str) -> EditorSpec {
    match favorite.trim().to_lowercase().as_str() {
        "cursor" => EditorSpec {
            id: "cursor",
            label: "Cursor",
            bundle_id: "com.todesktop.230313mzl4w4u92",
            cli_app: "Cursor",
        },
        "vscode" | "code" | "visual studio code" => EditorSpec {
            id: "vscode",
            label: "VS Code",
            bundle_id: "com.microsoft.VSCode",
            cli_app: "Visual Studio Code",
        },
        "windsurf" => EditorSpec {
            id: "windsurf",
            label: "Windsurf",
            bundle_id: "com.exafunction.windsurf",
            cli_app: "Windsurf",
        },
        "neovim" | "nvim" => EditorSpec {
            id: "neovim",
            label: "Neovim",
            bundle_id: "com.mitchellh.ghostty",
            cli_app: "Ghostty",
        },
        _ => EditorSpec {
            id: "zed",
            label: "Zed",
            bundle_id: "dev.zed.Zed",
            cli_app: "Zed",
        },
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
