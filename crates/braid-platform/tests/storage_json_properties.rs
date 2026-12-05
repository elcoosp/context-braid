//! M25 property suite — VS Code `storage.json` parser seam
//! (`docs/milestones/M25.md`).
//!
//! Pins the plan line (M25 **T1**, fuzz targets): "Fuzz targets: native-messaging
//! frame reader, JSON line codec, protocol deserialization, `remote_to_github_url`,
//! `sanitize_zip_name`, VS Code `storage.json` parser." The parser previously only
//! existed inline inside the `#[cfg(target_os = "macos")]` workspace scanner, so it
//! could not be property-tested or fuzzed on Linux; M25 extracts it as a
//! platform-independent, total seam (`braid_platform::workspace_parse`).
//!
//! Pins the M25 **T2** totality intent and INV-11 ("untrusted content is data"):
//! arbitrary byte input never panics, and the scanner only ever returns paths
//! strictly inside the repos root.

use braid_platform::workspace_parse::{decode_file_uri_path, opened_windows_from_storage_json};
use proptest::prelude::*;

/// Any valid UTF-8 text up to 80 chars, newlines included. Falls back to an
/// empty strategy only if the fixed regex itself fails to compile.
fn arbitrary_text() -> impl Strategy<Value = String> {
    match proptest::string::string_regex("(?s).{0,80}") {
        Ok(strategy) => strategy.boxed(),
        Err(_) => Just(String::new()).boxed(),
    }
}

proptest! {
    // INV-11 / M25 T2: the parser is total — no input shape panics.
    #[test]
    fn parser_is_total_on_arbitrary_input(raw in arbitrary_text(), root in arbitrary_text()) {
        let root = std::path::PathBuf::from(root);
        let _opened = opened_windows_from_storage_json(&raw, &root); // result unconstrained; totality is the assertion
    }

    // Determinism: the same document always yields the same windows.
    #[test]
    fn parser_is_deterministic(raw in arbitrary_text(), root in arbitrary_text()) {
        let root = std::path::PathBuf::from(root);
        let first = opened_windows_from_storage_json(&raw, &root);
        let second = opened_windows_from_storage_json(&raw, &root);
        prop_assert_eq!(first, second);
    }

    // Every returned window stays strictly inside the repos root (INV-11:
    // the untrusted `folder` URI can never widen the scan).
    #[test]
    fn results_stay_inside_repos_root(raw in arbitrary_text(), root in arbitrary_text()) {
        let root = std::path::PathBuf::from(root);
        for path in opened_windows_from_storage_json(&raw, &root) {
            let escaped = format!("{path:?}");
            prop_assert!(path.starts_with(&root), "{}", format!("{escaped} escaped the repos root"));
            prop_assert_ne!(path.clone(), root.clone(), "the root itself is not a workspace");
        }
    }

    // M0 H-041 seam: a URI without percent escapes decodes to itself.
    #[test]
    fn plain_uri_decode_is_identity(path in arbitrary_text()) {
        prop_assume!(!path.contains('%'));
        prop_assert_eq!(decode_file_uri_path(&path), path);
    }
}

/// Fixed-shape documents: only plain in-root `file://` folders survive the
/// `vscode-remote`/outside-root filters (behavior ported from the former
/// macOS-only scanner, unchanged).
#[test]
fn valid_document_filters_remote_and_outside_roots()
-> Result<(), proptest::test_runner::TestCaseError> {
    let doc = serde_json::json!({
        "windowsState": {
            "openedWindows": [
                {"folder": "file:///repos/alpha"},
                {"folder": "file:///vscode-remote/ssh-remote+host/repos/beta"},
                {"folder": "file:///outside/beta"},
                {"folder": "file:///repos/alpha%20lab"},
                {"folder": "https://example.com/x"},
                {"no_folder": true}
            ]
        }
    });
    let root = std::path::PathBuf::from("/repos");
    let got = opened_windows_from_storage_json(&doc.to_string(), &root);
    prop_assert_eq!(
        got,
        vec![
            std::path::PathBuf::from("/repos/alpha"),
            std::path::PathBuf::from("/repos/alpha lab")
        ]
    );
    Ok(())
}
