//! The M96 slice-3 config-document seam's pure half (`docs/milestones/M96.md`
//! T4: "Import/export settings; reset"): the document parse/validate the
//! import rides, the section reset edit the restore-defaults rides, and the
//! live changed-keys diff the panes' honest answers carry. The daemon test
//! (`braid-daemon/tests/config_import_export_reset.rs`) pins the wire; these
//! pin the decisions the wire serves.

use braid_model::BraidConfig;
use braid_model::config_v2::{
    ConfigV2, RESETTABLE_SECTIONS, RuntimeOverrides, config_changed_keys, parse_config_document,
    reset_sections_document,
};

const V2_DOC: &str =
    "schema_version = 2\n\n[privacy]\nauto_download_zip = true\n\n[repos]\nignore = [\"vendor\"]\n";

/// The parse half of the import: a v2 document parses to the effective
/// config (defaults fill unspecified sections) and round-trips.
#[test]
fn parse_config_document_accepts_v2() {
    let (config, document) = parse_config_document(V2_DOC).expect("a v2 document parses");
    assert_eq!(config.schema_version, 2);
    assert!(config.privacy.auto_download_zip);
    assert_eq!(config.repos.ignore, vec!["vendor".to_string()]);
    // Unspecified sections inherit their defaults (the layered view).
    assert!(!config.notifications.notify_when_focused);
    // A v2 document is persisted verbatim (the file keeps its shape).
    assert_eq!(document, V2_DOC);
}

/// The import accepts a v1 document through the loader's own migration —
/// the persisted form is the migrated v2 document, never the v1 raw text.
#[test]
fn parse_config_document_migrates_v1_to_the_v2_document() {
    let v1 = "auto_download_zip = true\n\n[daemon]\nsocket_path = \"/tmp/braid.sock\"\nprotocol_v1_shim = true\n\n[repos]\nroot_dir = \"~/Documents/Repos\"\n";
    let (config, document) = parse_config_document(v1).expect("a v1 document migrates");
    assert_eq!(config.schema_version, 2);
    assert!(config.privacy.auto_download_zip);
    assert!(
        document.contains("schema_version = 2"),
        "the persisted form is v2: {document}"
    );
    assert!(
        !document.contains("auto_download_zip = true\n\n[repos]"),
        "the v1 top-level key moved into [privacy]: {document}"
    );
}

/// Garbage is the coded rejection message (the exact loader finding), not
/// a silent default.
#[test]
fn parse_config_document_rejects_garbage_with_the_exact_error() {
    let err = parse_config_document("this is [ not toml")
        .expect_err("garbage is rejected")
        .to_string();
    assert!(
        err.contains("E3003"),
        "the rejection carries the coded prefix: {err}"
    );
}

/// A well-formed document that fails `ConfigV2::validate` is rejected with
/// the joined problems — the pane's inline error (M96 A2).
#[test]
fn parse_config_document_rejects_invalid_values() {
    let invalid = "schema_version = 2\n\n[notifications]\nmin_working_ms = 0\n";
    let err = parse_config_document(invalid)
        .expect_err("an invalid document is rejected")
        .to_string();
    assert!(
        err.contains("min_working_ms"),
        "the rejection names the exact problem: {err}"
    );
}

/// The reset edit removes the named sections from the document,
/// comment-preserving — the untouched sections and their comments stay.
#[test]
fn reset_sections_document_removes_only_the_named_sections() {
    let raw = "# user settings\nschema_version = 2\n\n# privacy gates\n[privacy]\nauto_download_zip = true\n\n[repos]\nignore = [\"vendor\"]\n";
    let reset = reset_sections_document(raw, &["privacy"]).expect("the reset edit applies");
    assert!(!reset.contains("[privacy]"), "the section left: {reset}");
    assert!(
        reset.contains("# user settings"),
        "the leading comment survives: {reset}"
    );
    assert!(
        reset.contains("[repos]") && reset.contains("ignore"),
        "the untouched section stays: {reset}"
    );
}

/// Resetting every resettable section (the empty list = the whole
/// settings document) leaves the transport section — `daemon` is
/// deliberately absent from the catalogue.
#[test]
fn reset_sections_document_never_removes_the_daemon_section() {
    let raw = "schema_version = 2\n\n[daemon]\nsocket_path = \"/tmp/braid.sock\"\nprotocol_v1_shim = true\n\n[privacy]\nauto_download_zip = true\n";
    let reset = reset_sections_document(raw, RESETTABLE_SECTIONS).expect("the whole reset applies");
    assert!(
        !reset.contains("[privacy]"),
        "every settings section left: {reset}"
    );
    assert!(
        reset.contains("socket_path"),
        "the transport section is never reset: {reset}"
    );
    assert!(
        !RESETTABLE_SECTIONS.contains(&"daemon"),
        "the catalogue never lists the transport section"
    );
}

/// An unknown section name is the params rejection the daemon answers
/// `E3004` with.
#[test]
fn reset_sections_document_rejects_unknown_sections() {
    let err = reset_sections_document(V2_DOC, &["nope"])
        .expect_err("unknown is rejected")
        .to_string();
    assert!(
        err.contains("E3004"),
        "the rejection carries the code: {err}"
    );
    assert!(
        err.contains("privacy"),
        "the rejection lists the valid set: {err}"
    );
}

/// A document missing on disk (`""`) resets to the empty document —
/// defaults already inherit, there is nothing to remove.
#[test]
fn reset_sections_document_of_an_empty_document_is_empty() {
    let reset = reset_sections_document("", &["privacy"]).expect("the empty reset applies");
    assert!(
        reset.trim().is_empty(),
        "an absent file resets to nothing: {reset:?}"
    );
}

/// The live changed-keys diff the import/reset answers carry: only the
/// fields that actually differ are named, in a stable order.
#[test]
fn config_changed_keys_names_only_the_differences() {
    let mut before = BraidConfig::default();
    let mut after = BraidConfig::default();
    assert!(
        config_changed_keys(&before, &after).is_empty(),
        "identical states change nothing"
    );
    after.auto_download_zip = true;
    after.terminals.default = "iterm2".to_string();
    let changed = config_changed_keys(&before, &after);
    assert_eq!(
        changed,
        vec![
            "auto_download_zip".to_string(),
            "terminals.default".to_string()
        ],
        "only the differences, stable order: {changed:?}"
    );
    // The repos catalogue rides its own key names.
    before.repos.roots = vec!["~/code".to_string()];
    let changed = config_changed_keys(&before, &after);
    assert!(
        changed.contains(&"repos.roots".to_string()),
        "the roots change is named: {changed:?}"
    );
}

/// The reload seam's honest projection: `to_v1` carries the terminals
/// section a user set (the M57 picker shipped in M96 slice 2 writes
/// `config.set`'s `terminals.default`) — a file reload must not revert it.
/// Regresses the pre-slice-3 `to_v1` gap the import/reset apply rides.
#[test]
fn v2_round_trip_preserves_the_terminal_choice() {
    let raw = "schema_version = 2\n\n[terminals]\ndefault = \"iterm2\"\n";
    let (config, _) = parse_config_document(raw).expect("the document parses");
    let projected = config.to_v1();
    assert_eq!(
        projected.terminals.default, "iterm2",
        "the terminal choice survives the v2 → v1 projection (no restart, A2)"
    );
    let back = ConfigV2::from_v1(&projected);
    assert_eq!(back.terminals.default, "iterm2");
}

/// The layered read the export serves: the effective config of a report
/// renders as a v2 document that parses back (the export/import round
/// trip at model level).
#[test]
fn effective_config_renders_a_parseable_v2_document() {
    let dir = tempfile::tempdir().expect("scratch dir");
    let path = dir.path().join("config.toml");
    std::fs::write(&path, V2_DOC).expect("the user file");
    let runtime = RuntimeOverrides::default();
    let report = braid_model::config_v2::load_layered_for_paths(None, &path, &runtime)
        .expect("the layered load");
    let document = report
        .effective_config(&runtime)
        .to_toml()
        .expect("the render");
    let (parsed, _) = parse_config_document(&document).expect("the export parses back");
    assert_eq!(parsed.schema_version, 2);
    assert!(parsed.privacy.auto_download_zip);
}
