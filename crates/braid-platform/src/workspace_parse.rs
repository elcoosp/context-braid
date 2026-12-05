//! Platform-independent parsing of VS Code family `storage.json`
//! (`docs/milestones/M25.md` T1: the "VS Code `storage.json` parser" fuzz
//! target and T2's totality properties).
//!
//! Extracted from the macOS-only workspace scanner so the parsing rules are
//! testable and fuzzable on every OS: the raw JSON text is untrusted content
//! (INV-11 — data, never instructions), so the parser is total (no panic on
//! any input) and can only ever return paths strictly inside the repos root
//! that were declared with a plain `file://` URI.

use percent_encoding::percent_decode_str;
use std::path::{Path, PathBuf};

/// M0 H-041: full percent-decoding for `file://` URIs (the old code only
/// replaced `%20`, so unicode, `#`, parentheses and `+` all broke).
///
/// `+` is a literal plus in file URIs; only `%XX` escapes are decoded.
#[must_use]
pub fn decode_file_uri_path(raw: &str) -> String {
    percent_decode_str(raw).decode_utf8_lossy().into_owned()
}

/// Parses the `windowsState.openedWindows` entries of a VS Code family
/// `storage.json` document and returns the workspace folders that are local
/// directories strictly inside `repos_root`.
///
/// Total on every input: malformed JSON, missing fields and non-string
/// folders all yield an empty result instead of a panic (M25 T2). Remote
/// workspaces (`vscode-remote` authority variants) and folders outside the
/// repos root are filtered out, mirroring the macOS scanner's behavior.
#[must_use]
pub fn opened_windows_from_storage_json(raw: &str, repos_root: &Path) -> Vec<PathBuf> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Vec::new();
    };
    opened_windows_from_value(&value, repos_root)
}

/// [`opened_windows_from_storage_json`] over an already-parsed document —
/// shared by the raw-text entry point and the macOS scanner, which reads the
/// file straight into a [`serde_json::Value`].
#[must_use]
pub fn opened_windows_from_value(value: &serde_json::Value, repos_root: &Path) -> Vec<PathBuf> {
    let Some(opened) = value
        .pointer("/windowsState/openedWindows")
        .and_then(serde_json::Value::as_array)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for win in opened {
        let Some(folder_uri) = win.get("folder").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if let Some(raw_path) = folder_uri.strip_prefix("file://") {
            // VS Code appends the scheme authority variant `vscode-remote` for
            // remote workspaces; skip anything that is not a plain file path.
            if raw_path.starts_with("vscode") || !raw_path.starts_with('/') {
                continue;
            }
            let decoded = decode_file_uri_path(raw_path);
            let p = Path::new(&decoded);
            if p.starts_with(repos_root) && p != repos_root {
                let pb = p.to_path_buf();
                if !out.contains(&pb) {
                    out.push(pb);
                }
            }
        }
    }
    out
}
