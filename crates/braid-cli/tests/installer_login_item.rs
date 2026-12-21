//! M91 (`docs/milestones/M91.md`) — Login item lifecycle and daemon
//! supervision via `SMAppService`.
//!
//! The acceptance criteria quoted in each test doc-comment are verbatim from
//! the milestone file so reviewers can verify plan-fidelity. The tests run
//! the real install engine against a fake [`InstallLayout`] rooted in a
//! temporary directory: no launchd, no `SMAppService`, no browser is touched —
//! the macOS-only registration calls stay behind the platform gate and are
//! exercised by the `swift-client` CI leg (the app-side registrar) and the
//! release runner (the installer's launchctl bootstrap).

use braid_cli::installer::engine::{FaultInjection, InstallOptions, InstallStep, run_install};
use braid_cli::installer::layout::InstallLayout;
use braid_cli::installer::login_item::{AGENT_PLIST_NAME, DAEMON_LABEL};
use braid_cli::installer::migration::scan_legacy_install;
use std::fs;
use std::path::{Path, PathBuf};

mod installer_support;
use installer_support::*;

/// The v0.2.0 launch-agent plist the old installer hand-wrote
/// (``~/Library/LaunchAgents/com.contextbraid.daemon.plist``, git `359310b1`):
/// unthrottled ``KeepAlive``, logs in the world-readable `/tmp`, no
/// `AssociatedBundleIdentifiers`. The migration (M91 T2) recognizes this
/// exact artifact family and removes it.
fn legacy_plist_bytes() -> &'static str {
    r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://apple.com">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.contextbraid.daemon</string>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>StandardOutPath</key>
    <string>/tmp/braidd.log</string>
    <key>StandardErrorPath</key>
    <string>/tmp/braidd.err.log</string>
</dict>
</plist>
"#
}

/// Seeds a v0.2.0-era profile: the hand-written launch-agent plist and the
/// `/tmp` log artifacts M91 T2 names, plus a durable-state marker under the
/// base directory the migration must never touch (A2 "loses no state").
fn seed_legacy_profile(layout: &InstallLayout, tmp_root: &Path) -> PathBuf {
    let launch_agents = layout.home.join("Library/LaunchAgents");
    fs::create_dir_all(&launch_agents).expect("launch agents dir");
    let plist = launch_agents.join("com.contextbraid.daemon.plist");
    fs::write(&plist, legacy_plist_bytes()).expect("legacy plist");

    fs::create_dir_all(tmp_root).expect("tmp root");
    fs::write(tmp_root.join("braidd.log"), "old stdout\n").expect("legacy log");
    fs::write(tmp_root.join("braidd.err.log"), "old stderr\n").expect("legacy err log");

    // Durable daemon state (store + config) lives under the base dir; the
    // migration must preserve every byte of it (M91 A2). The seeded
    // `store/` subtree is the A2 probe: the installer legitimately writes
    // the bundle/bin under the base too, so the assertion scopes to the
    // durable state, not the whole base tree.
    let state = layout.base().join("store");
    fs::create_dir_all(&state).expect("state dir");
    fs::write(state.join("state.db"), "durable-bytes").expect("state db");
    plist
}

/// **M91 T1** — "Embed the daemon as a login item/launch agent in the app
/// bundle (`Contents/Library/LaunchAgents`), register through
/// ``SMAppService``, handle approval states with UI guidance."
///
/// The Rust half of the noun is the embedded plist: every install stages
/// ``Contents/Library/LaunchAgents/`com.contextbraid.daemon.plist` into the
/// live bundle — the file ```SMAppService`.agent`(plistName:)` registers (the
/// Swift registrar in `packages/swift-client/`BraidLaunch`` pins the same
/// name and compiles against the real API on the CI macOS leg).
#[test]
fn staged_bundle_embeds_the_smappservice_agent_plist() -> anyhow::Result<()> {
    let fx = fixture("m91-embed")?;
    run_install(
        &fx.layout,
        &fx.exe,
        &InstallOptions::default(),
        &all_detected_probe(),
    )?;

    let embedded = fx
        .layout
        .app_bundle()
        .join("Contents/Library/LaunchAgents")
        .join(AGENT_PLIST_NAME);
    let bytes = fs::read_to_string(&embedded)
        .unwrap_or_else(|err| panic!("the bundle must embed {embedded:?}: {err}"));
    assert!(
        bytes.contains(DAEMON_LABEL),
        "the agent plist must keep the com.contextbraid.daemon label the \
         app-side SMAppService registrar and `launchctl bootout` both target"
    );
    // M91 A1: the plist rides a real bundle — the same file the app's
    // ```SMAppService`.agent`(plistName:)` call registers after the swap.
    assert_working_installation(&fx.layout)?;
    Ok(())
}

/// **M91 T3** — "Throttle/`KeepAlive` tuning, ``ProcessType``,
/// `AssociatedBundleIdentifiers`, memory/CPU limits." **M91 A3** — "Crash
/// loops are throttled by launchd + the safe mode from M18."
///
/// The plist is user-agnostic: the executable is referenced through the
/// documented ``BundleProgram`` key (relative to the bundle root), so the
/// bytes are identical for every user and every install path (M21 T3
/// byte-parity with `cargo xtask release-bundle`), and the logs go to the
/// private per-user logs root — never the world-readable `/tmp` the v0.2.0
/// plist used.
#[test]
fn agent_plist_carries_the_m91_t3_tuning_keys() -> anyhow::Result<()> {
    let fx = fixture("m91-tuning")?;
    run_install(
        &fx.layout,
        &fx.exe,
        &InstallOptions::default(),
        &all_detected_probe(),
    )?;
    let embedded = fx
        .layout
        .app_bundle()
        .join("Contents/Library/LaunchAgents")
        .join(AGENT_PLIST_NAME);
    let bytes = fs::read_to_string(&embedded)?;

    for (key, why) in [
        (
            "<key>ThrottleInterval</key>",
            "M91 A3: launchd must throttle the crash-restart loop",
        ),
        (
            "<key>KeepAlive</key>",
            "the daemon stays supervised across crashes (T3 KeepAlive tuning)",
        ),
        (
            "<key>ProcessType</key>",
            "M91 T3: the daemon runs at Background priority, not Adaptive",
        ),
        (
            "<key>AssociatedBundleIdentifiers</key>",
            "M91 T3: the agent is attributed to ContextBraid.app in System \
             Settings > Login Items",
        ),
        (
            "<key>BundleProgram</key>",
            "the executable is referenced relative to the bundle root so the \
             plist is byte-identical on every machine",
        ),
        (
            "<string>daemon</string>",
            "the agent runs `braid daemon`, not the bare installer binary",
        ),
    ] {
        assert!(bytes.contains(key), "agent plist missing {key}: {why}");
    }
    assert!(
        bytes.contains("Background"),
        "ProcessType must pin the daemon to Background scheduling"
    );
    assert!(
        bytes.contains("com.contextbraid.app"),
        "AssociatedBundleIdentifiers must name the app bundle so Login Items \
         shows the ContextBraid entry (M91 A1)"
    );
    assert!(
        !bytes.contains("/tmp/"),
        "the agent logs must live in the private per-user logs root, never \
         the world-readable /tmp (M91 why-this-matters)"
    );
    // The plist routes no stdout/stderr at all: the daemon owns the M15
    // structured log pipeline (private dir, rotation, redaction) and
    // launchd stdout goes to the unified logging system. The v0.2.0
    // plist's /tmp `StandardOutPath` is exactly what M91 removes — a
    // per-user absolute path here would also break the byte-parity the
    // M21 release bundle requires.
    assert!(
        !bytes.contains("StandardOutPath") && !bytes.contains("StandardErrorPath"),
        "the plist must not route logs to per-user absolute paths (M15 owns \
         the structured log files)"
    );
    Ok(())
}

/// **M91 T2** — "Migration: detect and remove the legacy plist and `/tmp`
/// artifacts; keep CLI/Raycast working during transition." **M91 A2** —
/// "Upgrading from v0.x removes legacy artifacts and loses no state."
///
/// The upgrade removes the v0.2.0 hand-written launch-agent plist and the
/// `/tmp/braidd*.log` artifacts while every durable byte under the base
/// directory survives, and the daemon's stable socket path is untouched so
/// CLI/Raycast clients keep working through the transition.
#[test]
fn upgrade_removes_legacy_artifacts_and_loses_no_state() -> anyhow::Result<()> {
    let fx = fixture("m91-migrate")?;
    let tmp_root = fx.layout.home.join("tmproot");
    let legacy_plist = seed_legacy_profile(&fx.layout, &tmp_root);
    let state_root = fx.layout.base().join("store");
    let state_before = snapshot(&state_root)?;
    assert!(
        !state_before.is_empty(),
        "the fixture must carry durable state"
    );
    // run_install's contract stages `current_exe` — the new-release binary
    // that downloaded itself and now runs the installer (M20 T1/T3). The
    // upgrade simulation therefore hands it the V2 marker, and the final
    // assertion reads the staged V2 back out of the swapped bundle.
    fs::write(&fx.exe, V2)?;

    let report = run_install(
        &fx.layout,
        &fx.exe,
        &InstallOptions {
            ext_ids: Vec::new(),
            fault_injection: FaultInjection::Disabled,
            legacy_tmp_root: tmp_root.clone(),
        },
        &all_detected_probe(),
    )?;

    assert!(
        !legacy_plist.exists(),
        "the hand-written ~/Library/LaunchAgents plist must be removed by the \
         upgrade (M91 T2)"
    );
    assert!(
        !tmp_root.join("braidd.log").exists() && !tmp_root.join("braidd.err.log").exists(),
        "the /tmp/braidd.log and /tmp/braidd.err.log artifacts must be removed"
    );
    assert!(
        report.legacy.removed_plist,
        "the install report must record the legacy plist removal"
    );
    assert_eq!(
        report.legacy.removed_logs.len(),
        2,
        "the report must list both removed /tmp logs"
    );
    let state_after = snapshot(&state_root)?;
    assert_eq!(
        state_before, state_after,
        "durable state under the base dir must survive the migration (M91 A2 \
         'loses no state')"
    );
    assert_working_installation(&fx.layout)?;
    // The upgrade swapped the new bundle in — the live executable carries
    // the V2 bytes (the shared M20 fixture version marker).
    assert_eq!(fs::read(app_exec(&fx.layout))?, V2, "the upgrade went live");
    Ok(())
}

/// **M91 T2** — the migration is idempotent and honest: a profile without
/// legacy artifacts reports exactly zero removals, and the detection seam
/// (``scan_legacy_install``) names what it found without touching anything.
#[test]
fn migration_is_idempotent_and_detection_is_read_only() -> anyhow::Result<()> {
    // A clean profile scans to "nothing legacy".
    let fx = fixture("m91-idempotent")?;
    let tmp_root = fx.layout.home.join("tmproot");
    fs::create_dir_all(&tmp_root)?;
    let clean = scan_legacy_install(&fx.layout.home, &tmp_root);
    assert!(
        clean.agent_plist.is_none() && clean.tmp_logs.is_empty(),
        "a clean profile must not be reported as legacy"
    );

    // A seeded profile scans to exactly the v0.2.0 artifact family.
    seed_legacy_profile(&fx.layout, &tmp_root);
    let seeded = scan_legacy_install(&fx.layout.home, &tmp_root);
    assert_eq!(
        seeded.agent_plist,
        Some(
            fx.layout
                .home
                .join("Library/LaunchAgents/com.contextbraid.daemon.plist")
        ),
        "the scan must name the legacy plist path"
    );
    assert_eq!(
        seeded.tmp_logs.len(),
        2,
        "the scan must name both /tmp log artifacts"
    );

    // Two installs in a row: the second reports zero removals (A2
    // idempotency — the same bar the M20 fault-injection suite sets).
    run_install(
        &fx.layout,
        &fx.exe,
        &InstallOptions::default(),
        &all_detected_probe(),
    )?;
    let second = run_install(
        &fx.layout,
        &fx.exe,
        &InstallOptions::default(),
        &all_detected_probe(),
    )?;
    assert!(
        !second.legacy.removed_plist && second.legacy.removed_logs.is_empty(),
        "the second install must find no legacy artifacts left to remove"
    );
    Ok(())
}

/// **M91 T2** — the migration participates in the M20 fault-injection
/// contract: it is the first install step, so a kill before it leaves the
/// legacy profile completely untouched (the artifacts are removed only
/// after the step actually runs).
#[test]
fn fault_before_migration_leaves_legacy_artifacts_in_place() -> anyhow::Result<()> {
    let fx = fixture("m91-fault")?;
    let tmp_root = fx.layout.home.join("tmproot");
    let legacy_plist = seed_legacy_profile(&fx.layout, &tmp_root);

    let outcome = run_install(
        &fx.layout,
        &fx.exe,
        &InstallOptions {
            ext_ids: Vec::new(),
            fault_injection: FaultInjection::AbortBefore(InstallStep::MigrateLegacyAgent),
            legacy_tmp_root: tmp_root.clone(),
        },
        &all_detected_probe(),
    );
    assert!(outcome.is_err(), "fault injection must abort the install");
    assert!(
        legacy_plist.exists(),
        "a kill before the migration step must leave the legacy plist in place"
    );
    assert!(
        tmp_root.join("braidd.log").exists(),
        "a kill before the migration step must leave the /tmp logs in place"
    );
    Ok(())
}
