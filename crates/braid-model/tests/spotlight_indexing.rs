//! M100 — Spotlight indexing and Quick Look (`docs/milestones/M100.md`),
//! T3's setting seam: the daemon-owned `spotlight_indexing` flag.
//!
//! Plan lines pinned here, quoting `docs/milestones/M100.md`:
//! > **T1.** CoreSpotlight donations with privacy controls (titles/metadata
//! > only, opt-in), deletion on removal.
//! > **T3.** Respect "do not index" setting.
//!
//! "Opt-in" pins the default: privacy-impacting features default **off**
//! (the M14 T4 rule `config_v2.rs` documents). The flag lives in the
//! `[privacy]` v2 section next to `auto_download_zip`, projects through
//! `to_v1` (the daemon runs `BraidConfig`, M14), migrates back through
//! `from_v1`, and reports through `config_changed_keys` so the write
//! seams' honest changed-keys answers carry it.

use braid_model::BraidConfig;
use braid_model::config_v2::{ConfigV2, config_changed_keys};

/// T1 "opt-in": the default is off — nothing is indexed until the user
/// enables it, exactly like the other `[privacy]` switches (M14 T4).
#[test]
fn spotlight_indexing_defaults_off() {
    let config = BraidConfig::default();
    assert!(
        !config.spotlight_indexing,
        "M100 T1 (opt-in): spotlight_indexing must default to off"
    );
    let v2 = ConfigV2::default();
    assert!(!v2.privacy.spotlight_indexing);
}

/// The v2 `[privacy]` document parses the flag and projects it into the
/// v1 config the daemon core runs.
#[test]
fn v2_document_parses_spotlight_indexing_into_the_v1_projection() {
    let raw = "schema_version = 2\n\n[privacy]\nspotlight_indexing = true\n";
    let config = ConfigV2::parse(raw).expect("a v2 document with the flag parses");
    assert!(
        config.privacy.spotlight_indexing,
        "M100 T3: the do-not-index-inverse parses from [privacy]"
    );
    let v1 = config.to_v1();
    assert!(
        v1.spotlight_indexing,
        "to_v1 carries the flag the daemon runs"
    );
    // The untouched neighbour key stays off: a partial privacy section
    // never flips the whole section.
    assert!(!v1.auto_download_zip);
}

/// A v1 top-level document (the daemon's own write shape for fresh files)
/// migrates into the v2 privacy section, mirroring `auto_download_zip` —
/// through the same import/loader seam (`parse_config_document`), so both
/// the migrated view and the persisted document carry the flag.
#[test]
fn v1_document_migrates_spotlight_indexing_into_the_v2_section() {
    let v1 = "spotlight_indexing = true\n\n[daemon]\nsocket_path = \"/tmp/braid.sock\"\nprotocol_v1_shim = true\n\n[repos]\nroot_dir = \"~/Documents/Repos\"\n";
    let (config, document) =
        braid_model::config_v2::parse_config_document(v1).expect("a v1 document migrates");
    assert!(
        config.privacy.spotlight_indexing,
        "the migrated v2 view keeps the flag: {config:?}"
    );
    assert!(
        document.contains("spotlight_indexing = true"),
        "the persisted v2 document carries the flag: {document}"
    );
}

/// The flag round-trips v1 → v2 → v1 unchanged (the reload/import path).
#[test]
fn spotlight_indexing_round_trips_the_projection() {
    let v1 = BraidConfig {
        spotlight_indexing: true,
        ..BraidConfig::default()
    };
    let v2 = ConfigV2::from_v1(&v1);
    assert!(v2.privacy.spotlight_indexing);
    assert!(v2.to_v1().spotlight_indexing);
}

/// The changed-keys diff reports the flag so the write seams' honest
/// answers (`config.set` / import / reset) carry it and the app's
/// indexer learns about the flip through the same push it already reads.
#[test]
fn config_changed_keys_reports_spotlight_indexing() {
    let before = BraidConfig::default();
    let mut after = before.clone();
    assert!(
        config_changed_keys(&before, &after).is_empty(),
        "an unchanged config reports no changed keys"
    );
    after.spotlight_indexing = true;
    assert_eq!(
        config_changed_keys(&before, &after),
        vec!["spotlight_indexing".to_string()],
        "M100 T3: the flip is a named changed key"
    );
}
