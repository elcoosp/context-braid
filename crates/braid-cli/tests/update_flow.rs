//! M22 (`docs/milestones/M22.md`) — auto-update with signature
//! verification and channels.
//!
//! The acceptance criteria quoted in each test doc-comment are verbatim
//! from the milestone file so reviewers can verify plan-fidelity. Every
//! cryptographic decision runs against an in-test Ed25519 keypair (fixed
//! seed, deterministic); the rollback watchdog runs against a scripted
//! health probe and clock — no sleeps, no network, no Sparkle.

use braid_cli::installer::engine::{InstallOptions, run_install};
use braid_cli::installer::layout::InstallLayout;
use braid_cli::installer::update::{
    apply_update, fetch_decision, rollback_to_previous, update_run_dir,
};
use braid_daemon::doctor::run_doctor;
use braid_daemon::doctor::{CheckStatus, DoctorContext, DoctorOptions};
use braid_daemon::update::{
    DeferReason, UpdateChannel, UpdateDecision, UpdateManifest, UpdateOutcome, UpdatePrefs,
    plan_update, post_update_selfcheck, read_update_state, rollout_bucket,
    verify_manifest_signature, write_pending_marker,
};
use braid_platform::FakeAppInstallation;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

mod update_support;
use braid_store::BraidStore as _;
use update_support::{keypair, signed_default_manifest};

fn scratch(tag: &str) -> anyhow::Result<(tempfile::TempDir, InstallLayout, PathBuf)> {
    let dir = tempfile::Builder::new()
        .prefix(&format!("braid-m22-{tag}-"))
        .tempdir()?;
    let home = dir.path().join("home");
    let layout = InstallLayout::for_roots(
        home.clone(),
        home.join("Library/Application Support"),
        home.join("Library/Caches"),
        home.join("Library/Logs"),
    );
    let exe = dir.path().join("braid");
    fs::write(&exe, b"contextbraid-v1-binary\n")?;
    Ok((dir, layout, exe))
}

/// **M22 A1** — "Tampered update payload is rejected (negative test with
/// modified binary)." Two tamper surfaces, both closed:
/// 1. a manifest whose bytes no longer match its signature;
/// 2. an artifact whose SHA-256 does not match the verified manifest.
#[test]
fn a1_tampered_manifest_is_rejected() {
    let (json, sig) = signed_default_manifest();
    // The payload is modified after signing (the channel flips).
    let tampered = json.replace("\"stable\"", "\"beta\"");
    let err = verify_manifest_signature(&tampered, &sig, &keypair().public())
        .expect_err("a re-written manifest with the old signature must fail");
    assert!(matches!(
        err,
        braid_daemon::update::UpdateVerifyError::BadSignature
    ));
}

#[test]
fn a1_tampered_binary_is_rejected() {
    let manifest = verify_manifest_signature(
        &signed_default_manifest().0,
        &signed_default_manifest().1,
        &keypair().public(),
    )
    .expect("a properly signed manifest verifies");
    let err = apply_update(
        &manifest,
        b"contextbraid-v2-binary\n".to_vec(),
        "0.2.0",
        &UpdatePrefs::for_channel(UpdateChannel::Stable, "inst-1"),
    )
    .expect_err("the artifact sha256 must match the manifest");
    assert!(
        err.to_string().contains("sha256"),
        "the rejection names the digest mismatch: {err:#}"
    );
}

/// **M22 T2** — the update decision: channels, staged rollout percentage,
/// minimum-system-version gating and "skip this version".
#[test]
fn t2_channel_mismatch_defers() {
    let (json, sig) = signed_default_manifest();
    let manifest = verify_manifest_signature(&json, &sig, &keypair().public()).expect("verify");
    let prefs = UpdatePrefs::for_channel(UpdateChannel::Beta, "inst-1");
    assert!(matches!(
        plan_update("0.2.0", &manifest, &prefs, None),
        UpdateDecision::Defer(DeferReason::ChannelMismatch)
    ));
}

#[test]
fn t2_staged_rollout_is_deterministic_and_gates() {
    // The bucket is a pure function of (install id, version): stable
    // across evaluations, so a staged rollout is reproducible per install
    // and different across installs.
    assert_eq!(
        rollout_bucket("install-a", "1.1.0"),
        rollout_bucket("install-a", "1.1.0")
    );
    assert_ne!(
        rollout_bucket("install-a", "1.1.0"),
        rollout_bucket("install-b", "1.1.0")
    );
    let manifest = UpdateManifest {
        version: "1.1.0".to_string(),
        channel: UpdateChannel::Stable,
        artifact_url: "https://example.invalid/braid".to_string(),
        artifact_sha256: "aa".repeat(32),
        min_system_version: None,
        rollout_percent: Some(0),
        notes: None,
    };
    let prefs = UpdatePrefs::for_channel(UpdateChannel::Stable, "inst-1");
    assert!(matches!(
        plan_update("0.2.0", &manifest, &prefs, None),
        UpdateDecision::Defer(DeferReason::RolloutNotSelected { .. })
    ));
}

#[test]
fn t2_min_system_version_gates() {
    let manifest = UpdateManifest {
        version: "1.1.0".to_string(),
        channel: UpdateChannel::Stable,
        artifact_url: "https://example.invalid/braid".to_string(),
        artifact_sha256: "aa".repeat(32),
        min_system_version: Some("9.9.9".to_string()),
        rollout_percent: None,
        notes: None,
    };
    let prefs = UpdatePrefs::for_channel(UpdateChannel::Stable, "inst-1");
    assert!(matches!(
        plan_update("0.2.0", &manifest, &prefs, None),
        UpdateDecision::Defer(DeferReason::MinSystemVersion { .. })
    ));
    // A system at or above the minimum passes the gate (the current
    // system version rides in from the platform probe).
    let ok = UpdateManifest {
        min_system_version: Some("0.0.1".to_string()),
        ..manifest
    };
    assert!(matches!(
        plan_update("0.2.0", &ok, &prefs, None),
        UpdateDecision::Apply(_)
    ));
}

#[test]
fn t2_skip_this_version_defers() {
    let (json, sig) = signed_default_manifest();
    let manifest = verify_manifest_signature(&json, &sig, &keypair().public()).expect("verify");
    let mut prefs = UpdatePrefs::for_channel(UpdateChannel::Stable, "inst-1");
    prefs.skipped_version = Some(manifest.version.clone());
    assert!(matches!(
        plan_update("0.2.0", &manifest, &prefs, None),
        UpdateDecision::Defer(DeferReason::VersionSkipped)
    ));
}

#[test]
fn t2_no_newer_version_defers_and_newer_applies() {
    let (json, sig) = signed_default_manifest();
    let manifest = verify_manifest_signature(&json, &sig, &keypair().public()).expect("verify");
    let prefs = UpdatePrefs::for_channel(UpdateChannel::Stable, "inst-1");
    assert!(matches!(
        plan_update("1.1.0", &manifest, &prefs, None),
        UpdateDecision::Defer(DeferReason::NoNewerVersion)
    ));
    assert!(matches!(
        plan_update("0.2.0", &manifest, &prefs, None),
        UpdateDecision::Apply(_)
    ));
}

/// **M22 T2 (fetch seam)** — `fetch_decision` verifies the signature
/// before any decision is taken: a tampered feed never reaches the
/// planner.
#[test]
fn fetch_decision_verifies_before_planning() {
    let (json, sig) = signed_default_manifest();
    let prefs = UpdatePrefs::for_channel(UpdateChannel::Stable, "inst-1");
    let report = fetch_decision(&json, &sig, &keypair().public(), "0.2.0", &prefs)
        .expect("a valid feed verifies and plans");
    assert!(matches!(report.decision, UpdateDecision::Apply(_)));

    let tampered = json.replace("\"stable\"", "\"beta\"");
    assert!(
        fetch_decision(&tampered, &sig, &keypair().public(), "0.2.0", &prefs).is_err(),
        "a tampered feed is rejected before planning"
    );
}

/// **M22 A2** — "Rollback test: a deliberately broken update reverts
/// automatically and reports in doctor." The updater's 10 s watchdog
/// probes the daemon; a daemon that never becomes healthy rolls the
/// previous bundle back and records `rolled_back`, which `braid doctor`
/// surfaces as a failing `update.selfcheck` check.
#[test]
fn a2_broken_update_rolls_back_and_reports_in_doctor() -> anyhow::Result<()> {
    let (_dir, layout, exe) = scratch("rollback")?;
    // Seed a live v1 installation through the real engine.
    run_install(
        &layout,
        &exe,
        &InstallOptions::default(),
        &FakeAppInstallation::default(),
    )?;
    fs::write(&exe, b"contextbraid-broken-v2\n")?;

    // The updater applies the (broken) v2 and arms the watchdog.
    write_pending_marker(
        &layout.base(),
        &braid_daemon::update::PendingUpdate {
            version: "1.1.0".to_string(),
            started_epoch_ms: 0,
        },
    )?;
    let applied = apply_local(&layout, &exe)?;
    assert!(applied, "v2 was staged and swapped in");
    assert!(fs::read(layout.braid_bin())?.starts_with(b"contextbraid-broken-v2"));

    // The watchdog: the daemon never becomes healthy within the deadline.
    let never_healthy = |_deadline: Duration| false;
    let outcome = rollback_to_previous(
        &layout,
        &never_healthy,
        Duration::from_secs(10),
        Duration::from_secs(10),
    )?;
    assert!(outcome.rolled_back, "the broken update reverted (A2)");

    // The rollback restores the BUNDLE (`ContextBraid.app`); the standalone
    // `bin/braid` was swapped by the apply step and is not part of the
    // bundle rollback seam (engine.rs `rollback_to_previous`).
    let restored_bundle_bin = layout.app_bundle().join("Contents/MacOS/braid");
    assert!(
        fs::read(&restored_bundle_bin)?.starts_with(b"contextbraid-v1-binary"),
        "the previous bundle is live again"
    );
    // The updater records the rollback state in its run dir (the same
    // directory `rollback_to_previous` writes — not the install base).
    let state = read_update_state(&update_run_dir(&layout))?.expect("rollback recorded");
    assert_eq!(state.status, UpdateOutcome::RolledBack);

    // …and reports in doctor.
    let context = doctor_context(&layout);
    let results = run_doctor(&context, &DoctorOptions::default())?;
    let check = results
        .iter()
        .find(|check| check.id == "update.selfcheck")
        .expect("doctor carries the update.selfcheck check (A2)");
    assert_eq!(check.status, CheckStatus::Fail, "the rollback surfaces");
    Ok(())
}

/// **M22 A2 (happy half) + T3** — a healthy daemon within the deadline
/// never rolls back; the daemon boot self-check (config, DB, mutes) runs
/// against a real store and clears the pending marker.
#[test]
fn a3_healthy_update_records_applied_and_keeps_data() -> anyhow::Result<()> {
    let (_dir, layout, exe) = scratch("healthy")?;
    run_install(
        &layout,
        &exe,
        &InstallOptions::default(),
        &FakeAppInstallation::default(),
    )?;
    fs::write(&exe, b"contextbraid-v2-binary\n")?;

    // A3: data (config, DB, mutes) lives in the base dir and survives the
    // program swap — a mute recorded before the update is still readable
    // after, through a real SQLite store.
    let db_path = layout.base().join("braid.db");
    let (store, _notice) = braid_store::SqliteStore::open(&db_path)?;
    store.set_mute("some-repo", 1_796_371_200_000 + 60_000)?;
    assert!(
        store
            .active_mutes(1_796_371_200_000)?
            .iter()
            .any(|(repo, _)| repo == "some-repo"),
        "the mute was recorded before the update"
    );

    write_pending_marker(
        &layout.base(),
        &braid_daemon::update::PendingUpdate {
            version: "1.1.0".to_string(),
            started_epoch_ms: 0,
        },
    )?;
    assert!(apply_local(&layout, &exe)?, "v2 staged and swapped in");

    // T3: the boot self-check opens the store (migrations intact), the
    // config parses and the mute survives (A3); it clears the marker.
    let config_path = layout.base().join("config.toml");
    fs::write(&config_path, "# contextbraid config (v2 schema)\n")?;
    let state = post_update_selfcheck(&layout.base(), &db_path, &config_path)?;
    assert_eq!(state.status, UpdateOutcome::Applied);
    assert!(
        braid_daemon::update::read_pending_update(&layout.base())?.is_none(),
        "the pending marker cleared"
    );
    let (store, _notice) = braid_store::SqliteStore::open(&db_path)?;
    assert!(
        store
            .active_mutes(1_796_371_200_000)?
            .iter()
            .any(|(repo, _)| repo == "some-repo"),
        "A3: the mute survived the update"
    );

    // The watchdog: a healthy probe ends the watch without rollback.
    let always_healthy = |_deadline: Duration| true;
    let outcome = rollback_to_previous(
        &layout,
        &always_healthy,
        Duration::from_secs(10),
        Duration::ZERO,
    )?;
    assert!(!outcome.rolled_back, "a healthy daemon never rolls back");
    Ok(())
}

/// Applies the already-written binary at `exe` through the engine (the
/// updater's apply path: the same staged, atomic, rollback-keeping swap).
fn apply_local(layout: &InstallLayout, exe: &std::path::Path) -> anyhow::Result<bool> {
    let report = run_install(
        layout,
        exe,
        &InstallOptions::default(),
        &FakeAppInstallation::default(),
    )?;
    Ok(report.bundle_swapped)
}

fn doctor_context(layout: &InstallLayout) -> DoctorContext {
    let mut config = braid_model::BraidConfig::default();
    config.daemon.socket_path = layout
        .base()
        .join("run/braid.sock")
        .to_string_lossy()
        .into_owned();
    DoctorContext {
        config,
        handles: braid_platform::FakePlatform::new().handles(),
        log_dir: layout.logs_dir(),
        home_dir: layout.home.clone(),
        search_path: String::new(),
        now_ms: 1_796_371_200_000,
        config_path: None,
        secrets_to_scrub: Vec::new(),
        drop_config_path: None,
        secret_store: None,
    }
}
