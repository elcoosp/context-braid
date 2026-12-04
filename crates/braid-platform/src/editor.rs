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
}
