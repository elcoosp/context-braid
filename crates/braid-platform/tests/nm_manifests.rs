//! M47 (`docs/milestones/M47.md`) — the native-messaging manifest
//! registry contract, tested over the public `braid_platform::nm` API so
//! the installer (`braid-cli`) and the doctor (`braid-daemon`) share one
//! verified implementation. The acceptance criteria are quoted verbatim in
//! each test doc-comment.

use anyhow::Result;
use braid_platform::FakeAppInstallation;
use braid_platform::nm::{
    ApprovalLedger, BrowserFamily, ManifestProblem, NM_MANIFEST_FILE, audit_manifests,
    browser_registry, detected_targets, host_link, installed_targets, is_valid_extension_id,
    write_native_messaging_manifests_for,
};
use std::fs;

fn scratch(tag: &str) -> Result<tempfile::TempDir> {
    tempfile::Builder::new()
        .prefix(&format!("braid-m47-nm-{tag}-"))
        .tempdir()
        .map_err(Into::into)
}

/// M47 T1: every registry target carries detection bundle ids and the
/// table stays well-formed (M20 T2 contract carried over).
#[test]
fn registry_targets_carry_detection_bundle_ids() {
    assert!(browser_registry().len() >= 16, "M20 table preserved");
    let mut seen = std::collections::BTreeSet::new();
    for target in browser_registry() {
        assert!(target.manifest_dir.ends_with("NativeMessagingHosts"));
        assert!(seen.insert(target.manifest_dir), "duplicate {target:?}");
        assert!(
            !target.name.is_empty()
                && target
                    .bundle_ids
                    .iter()
                    .all(|id| !id.is_empty() && id.contains('.')),
            "bundle ids look like reverse-DNS: {target:?}"
        );
    }
    assert!(
        browser_registry()
            .iter()
            .any(|t| t.family == BrowserFamily::Firefox)
    );
}

/// M47 A1 (`docs/milestones/M47.md`): "Installing with Arc and Vivaldi
/// present registers both" — detection scopes the manifest write to the
/// installed browsers.
#[test]
fn installed_targets_scope_the_manifest_write() -> Result<()> {
    let dir = scratch("scope")?;
    let app_support = dir.path().join("Library/Application Support");
    let host = host_link(&app_support);
    fs::create_dir_all(&host)?;

    let probe = FakeAppInstallation::default();
    probe.set_installed(&["company.thebrowser.Browser", "com.vivaldi.Vivaldi"]);
    let targets = installed_targets(&probe);
    let names: Vec<&str> = targets.iter().map(|t| t.name).collect();
    assert!(names.contains(&"Arc"), "Arc detected: {names:?}");
    assert!(names.contains(&"Vivaldi"), "Vivaldi detected: {names:?}");
    assert!(
        !names.contains(&"Chrome"),
        "uninstalled browsers are not registered: {names:?}"
    );

    let ledger = ApprovalLedger::shipped_only();
    let written = write_native_messaging_manifests_for(&app_support, &host, &ledger, &targets)?;
    assert_eq!(written.len(), targets.len(), "one manifest per target");
    assert!(
        app_support
            .join("Arc/User Data/NativeMessagingHosts")
            .join(NM_MANIFEST_FILE)
            .exists(),
        "Arc manifest registered"
    );
    assert!(
        app_support
            .join("Vivaldi/NativeMessagingHosts")
            .join(NM_MANIFEST_FILE)
            .exists(),
        "Vivaldi manifest registered"
    );
    assert!(
        !app_support
            .join("Google/Chrome/NativeMessagingHosts")
            .join(NM_MANIFEST_FILE)
            .exists(),
        "Chrome (absent) gets no manifest"
    );
    Ok(())
}

/// M47 T2: `allowed_origins` come from the explicit ledger only —
/// pre-existing manifest origins are never merged in (the removed
/// trust-on-first-use path stays removed).
#[test]
fn origins_come_from_explicit_pairing_only() -> Result<()> {
    let dir = scratch("origins")?;
    let ledger_file = dir.path().join("approved-extensions.json");
    let mut ledger = ApprovalLedger::shipped_only();
    ledger.approve(["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaac"])?;
    ledger.save(&ledger_file)?;
    let loaded = ApprovalLedger::load(&ledger_file);
    assert_eq!(loaded, ledger, "explicit approvals survive a reload");
    let origins = loaded.chromium_origins();
    assert!(
        origins.contains(&"chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaac/".to_string()),
        "user-approved id present: {origins:?}"
    );
    assert!(
        origins.contains(&"chrome-extension://dglmcdpnglffnfdnhaeaifholhncglgc/".to_string()),
        "the shipped store id is always present: {origins:?}"
    );
    assert!(is_valid_extension_id("nope") == false);
    Ok(())
}

/// M47 A2: a manifest pointing at a deleted binary is detected
/// (StaleBinary) and the audit reports every detected target. The
/// undetectable Zen target is excluded from verification (INV-15).
#[test]
fn audit_detects_stale_and_missing_manifests() -> Result<()> {
    let dir = scratch("audit")?;
    let app_support = dir.path().join("Library/Application Support");
    let host = host_link(&app_support);
    fs::create_dir_all(&host)?;

    let probe = FakeAppInstallation::default();
    probe.set_installed(&["com.google.Chrome", "company.thebrowser.Browser"]);
    let targets = detected_targets(&probe);
    let ledger = ApprovalLedger::shipped_only();
    write_native_messaging_manifests_for(&app_support, &host, &ledger, &targets)?;

    // Everything is fresh → no problems.
    let clean = audit_manifests(&app_support, &host, &targets);
    assert_eq!(clean.len(), targets.len());
    assert!(clean.iter().all(|a| a.problem.is_none()), "{clean:?}");

    // Repoint Chrome's manifest at a deleted binary → StaleBinary.
    let chrome_manifest = app_support
        .join("Google/Chrome/NativeMessagingHosts")
        .join(NM_MANIFEST_FILE);
    let stale: serde_json::Value = serde_json::from_str(&fs::read_to_string(&chrome_manifest)?)?;
    let mut stale = stale;
    stale["path"] = serde_json::json!(dir.path().join("gone/bin/braid-host"));
    fs::write(&chrome_manifest, serde_json::to_string_pretty(&stale)?)?;

    let audited = audit_manifests(&app_support, &host, &targets);
    let chrome = audited
        .iter()
        .find(|a| a.target == "Chrome")
        .expect("chrome audited");
    assert_eq!(
        chrome.problem,
        Some(ManifestProblem::StaleBinary {
            found: dir
                .path()
                .join("gone/bin/braid-host")
                .to_string_lossy()
                .into_owned(),
        }),
        "the deleted binary is detected: {audited:?}"
    );
    assert!(
        audited
            .iter()
            .all(|a| a.target != "Arc" || a.problem.is_none()),
        "Arc stays clean: {audited:?}"
    );

    // Remove Arc's manifest → Missing.
    fs::remove_file(
        app_support
            .join("Arc/User Data/NativeMessagingHosts")
            .join(NM_MANIFEST_FILE),
    )?;
    let audited = audit_manifests(&app_support, &host, &targets);
    assert!(
        audited
            .iter()
            .any(|a| a.target == "Arc" && a.problem == Some(ManifestProblem::Missing)),
        "missing manifest detected: {audited:?}"
    );
    Ok(())
}
