//! M25 property suite — Drop Inbox archive-name sanitizer
//! (`docs/milestones/M25.md`).
//!
//! Pins the plan line (M25 **T1**, fuzz targets): "… `sanitize_zip_name` …"
//! and **T2**'s totality intent; INV-11 ("untrusted content is data") — a
//! release-asset name arrives from a remote API and must never smuggle path
//! components into the downloads directory.

use braid_daemon::drop_inbox::sanitize_zip_name;
use proptest::prelude::*;

/// Any valid UTF-8 text up to 96 chars, separators included.
fn arbitrary_name() -> impl Strategy<Value = String> {
    match proptest::string::string_regex("(?s).{0,96}") {
        Ok(strategy) => strategy.boxed(),
        Err(_) => Just(String::new()).boxed(),
    }
}

proptest! {
    // Totality: no input shape panics; when a name is accepted it is a bare
    // zip file name (no directory traversal, no dotfile, no suffix games).
    #[test]
    fn sanitizer_is_total_and_yields_bare_zip_names(raw in arbitrary_name()) {
        if let Some(clean) = sanitize_zip_name(&raw) {
            let shown = format!("{clean:?}");
            prop_assert!(!clean.is_empty(), "empty names must be refused");
            prop_assert!(!clean.starts_with('.'), "{}", format!("dotfiles must be refused: {shown}"));
            prop_assert!(!clean.contains('/'), "{}", format!("path separators must be stripped: {shown}"));
            prop_assert!(
                clean.to_ascii_lowercase().ends_with(".zip"),
                "{}", format!("only .zip payloads pass: {shown}")
            );
            prop_assert_eq!(
                clean,
                std::path::Path::new(&raw)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map_or_else(String::new, |n| n.trim().to_string()),
                "accepted names must be the trimmed final path component"
            );
        }
    }

    // Idempotence: sanitizing an already-sanitized name is a fixpoint.
    #[test]
    fn sanitizer_is_idempotent(raw in arbitrary_name()) {
        if let Some(clean) = sanitize_zip_name(&raw) {
            let again = sanitize_zip_name(&clean);
            prop_assert_eq!(again.as_deref(), Some(clean.as_str()));
        }
    }
}

/// Minimized corpus for the fuzz target (M25 A2: found behaviors become
/// regression tests). Traversal shapes are *neutralized* — reduced to the
/// bare final component — while dotfiles, dot-directories and non-zip
/// suffixes are refused outright.
#[test]
fn traversal_is_neutralized_and_bad_names_are_refused() {
    for hostile in ["../evil.zip", "a/../../evil.zip", "/abs/path/evil.zip"] {
        assert_eq!(
            sanitize_zip_name(hostile).as_deref(),
            Some("evil.zip"),
            "{hostile:?} must collapse to the bare component"
        );
    }
    for refused in ["", ".", "..", ".hidden.zip", "report.tar.gz"] {
        assert!(
            sanitize_zip_name(refused).is_none(),
            "{refused:?} must be refused"
        );
    }
    assert_eq!(
        sanitize_zip_name("bundle v2 (1).zip").as_deref(),
        Some("bundle v2 (1).zip"),
        "plain names pass through unchanged"
    );
}
