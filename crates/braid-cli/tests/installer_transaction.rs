//! M20 (`docs/milestones/M20.md`) — Installer 2.0 and uninstaller.
//!
//! The acceptance criteria quoted in each test doc-comment are verbatim from
//! the milestone file so reviewers can verify plan-fidelity. The tests run
//! the real install engine against a fake `InstallLayout` rooted in a
//! temporary directory: no daemon, no launchd, no browser is touched.

use braid_cli::installer::engine::{
    FaultInjection, InstallOptions, InstallStep, recover_interrupted_install, run_install,
};
use braid_cli::installer::layout::InstallLayout;
use braid_cli::installer::registry::{
    ApprovalLedger, BrowserFamily, browser_registry, is_valid_extension_id,
    remove_native_messaging_manifests,
};
use braid_platform::FakeAppInstallation;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// The M20-era probe answer: every registry bundle id is installed, so the
/// manifests cover the whole table exactly like the pre-M47 writer did.
fn all_detected_probe() -> FakeAppInstallation {
    let probe = FakeAppInstallation::default();
    let ids: Vec<&str> = browser_registry()
        .iter()
        .flat_map(|target| target.bundle_ids.iter().copied())
        .collect();
    probe.set_installed(&ids);
    probe
}

/// Creates an isolated fake `~/Library` layout plus a source "binary" whose
/// bytes identify the version under test.
struct Fixture {
    _home_dir: tempfile::TempDir,
    _exe_dir: tempfile::TempDir,
    layout: InstallLayout,
    exe: PathBuf,
}

const V1: &[u8] = b"contextbraid-fake-binary-v1\n";
const V2: &[u8] = b"contextbraid-fake-binary-v2\n";

fn fixture(tag: &str) -> anyhow::Result<Fixture> {
    let home_dir = tempfile::Builder::new()
        .prefix(&format!("braid-m20-home-{tag}-"))
        .tempdir()?;
    let exe_dir = tempfile::Builder::new()
        .prefix(&format!("braid-m20-src-{tag}-"))
        .tempdir()?;
    let home = home_dir.path().to_path_buf();
    // Mirror the macOS Library layout the milestone's A3 names; the layout
    // is pure path algebra so the test is deterministic on any host.
    let layout = InstallLayout::for_roots(
        home.clone(),
        home.join("Library/Application Support"),
        home.join("Library/Caches"),
        home.join("Library/Logs"),
    );
    let exe = exe_dir.path().join("braid");
    fs::write(&exe, V1)?;
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o755))?;
    Ok(Fixture {
        _home_dir: home_dir,
        _exe_dir: exe_dir,
        layout,
        exe,
    })
}

fn app_exec(layout: &InstallLayout) -> PathBuf {
    layout.app_bundle().join("Contents/MacOS/braid")
}

/// Asserts the stable paths hold a complete, executable installation.
fn assert_working_installation(layout: &InstallLayout) -> anyhow::Result<()> {
    let bin = layout.braid_bin();
    let exec = app_exec(layout);
    for path in [&bin, &exec] {
        anyhow::ensure!(
            path.exists(),
            "stable install path missing: {}",
            path.display()
        );
        let mode = fs::metadata(path)?.permissions().mode();
        anyhow::ensure!(
            mode & 0o111 != 0,
            "{} is not executable (mode {mode:o})",
            path.display()
        );
    }
    let bundle = layout.app_bundle();
    for required in ["Contents/Info.plist", "Contents/Resources/AppIcon.icns"] {
        anyhow::ensure!(
            bundle.join(required).exists(),
            "bundle is missing {required} — installation would be broken"
        );
    }
    Ok(())
}

/// Deterministic snapshot of every regular file under `root`, keyed by
/// relative path. Idempotency compares two of these maps.
fn snapshot(root: &Path) -> anyhow::Result<BTreeMap<String, Vec<u8>>> {
    let mut map = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                let rel = path
                    .strip_prefix(root)
                    .map_err(|e| anyhow::anyhow!("strip_prefix failed: {e}"))?
                    .to_string_lossy()
                    .to_string();
                map.insert(rel, fs::read(&path)?);
            }
        }
    }
    Ok(map)
}

/// M20 A1 — "Killing the installer at any step leaves a working previous
/// installation (fault-injection test)."
#[test]
fn fault_at_any_step_leaves_a_working_installation() -> anyhow::Result<()> {
    let steps = [
        InstallStep::SwapBinary,
        InstallStep::StageBundle,
        InstallStep::VerifyStagedBundle,
        InstallStep::SwapBundle,
        InstallStep::WriteManifests,
        InstallStep::InstallAgent,
    ];
    for step in steps {
        let fx = fixture("fault")?;
        let first = run_install(
            &fx.layout,
            &fx.exe,
            &InstallOptions::default(),
            &all_detected_probe(),
        )?;
        assert!(first.bundle_swapped, "seed install must place the bundle");
        let old_exec = fs::read(app_exec(&fx.layout))?;
        assert_eq!(old_exec, V1, "seed install carries v1");

        // Upgrade to v2, aborted at `step` — the model of the installer
        // dying at that point (all earlier effects already happened).
        fs::write(&fx.exe, V2)?;
        let outcome = run_install(
            &fx.layout,
            &fx.exe,
            &InstallOptions {
                ext_ids: Vec::new(),
                fault_injection: FaultInjection::AbortBefore(step),
            },
            &all_detected_probe(),
        );
        assert!(
            outcome.is_err(),
            "fault injection before {step:?} must abort the install"
        );
        // The installation still works — and the bundle is never torn down.
        assert_working_installation(&fx.layout)?;
        let surviving = fs::read(app_exec(&fx.layout))?;
        // Everything before the atomic swap must leave the previous bundle
        // live; everything after it leaves the new bundle live (the swap
        // itself is atomic — there is no torn state in between).
        let expected: &[u8] = match step {
            InstallStep::SwapBinary
            | InstallStep::StageBundle
            | InstallStep::VerifyStagedBundle
            | InstallStep::SwapBundle => V1,
            InstallStep::WriteManifests | InstallStep::InstallAgent => V2,
        };
        assert_eq!(
            surviving, expected,
            "fault before {step:?} must leave a complete bundle live"
        );

        // A clean retry completes the upgrade.
        let done = run_install(
            &fx.layout,
            &fx.exe,
            &InstallOptions::default(),
            &all_detected_probe(),
        )?;
        assert!(done.bundle_swapped);
        assert_eq!(fs::read(app_exec(&fx.layout))?, V2);
        drop(fx);
    }
    Ok(())
}

/// M20 A2 — "Reinstalling twice produces identical filesystem state
/// (idempotency test)."
#[test]
fn reinstall_is_idempotent() -> anyhow::Result<()> {
    let fx = fixture("idem")?;
    run_install(
        &fx.layout,
        &fx.exe,
        &InstallOptions::default(),
        &all_detected_probe(),
    )?;
    // Simulate runtime state a reinstall must not disturb on a *fresh*
    // run's ledger: approve one extra extension explicitly.
    let mut ledger = ApprovalLedger::load(&fx.layout.ledger_path());
    ledger.approve(["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaoa"])?;
    ledger.save(&fx.layout.ledger_path())?;

    run_install(
        &fx.layout,
        &fx.exe,
        &InstallOptions::default(),
        &all_detected_probe(),
    )?;
    let after_second = snapshot(&fx.layout.base())?;
    run_install(
        &fx.layout,
        &fx.exe,
        &InstallOptions::default(),
        &all_detected_probe(),
    )?;
    let after_third = snapshot(&fx.layout.base())?;

    assert!(
        !after_second.is_empty(),
        "install must produce files under the base dir"
    );
    assert_eq!(
        after_second, after_third,
        "the third install must produce byte-identical state to the second"
    );
    let exec = app_exec(&fx.layout);
    assert_eq!(fs::read(exec)?, V1);
    Ok(())
}

/// M20 A3 — "Uninstall `--purge` leaves no files under
/// `~/Library/{{Application Support,Caches,Logs,LaunchAgents}}/…ContextBraid…`."
#[test]
fn purge_uninstall_leaves_no_contextbraid_files() -> anyhow::Result<()> {
    let fx = fixture("purge")?;
    run_install(
        &fx.layout,
        &fx.exe,
        &InstallOptions::default(),
        &all_detected_probe(),
    )?;
    // Runtime state the daemon would have created after install.
    fs::create_dir_all(fx.layout.cache_dir())?;
    fs::create_dir_all(fx.layout.cache_dir().join("charts"))?;
    fs::write(fx.layout.cache_dir().join("charts/r.png"), b"png")?;
    fs::create_dir_all(fx.layout.logs_dir())?;
    fs::write(fx.layout.logs_dir().join("braidd.log"), b"log")?;
    fs::create_dir_all(fx.layout.base().join("store"))?;
    fs::write(fx.layout.base().join("store/state.sqlite"), b"db")?;

    let removed = braid_cli::installer::uninstall_with_layout(&fx.layout, true)?;
    assert!(
        removed.len() >= 10,
        "purge must remove a substantial set, got {removed:?}"
    );
    for root in [
        fx.layout.app_support.clone(),
        fx.layout.caches.clone(),
        fx.layout.logs.clone(),
        fx.layout.home.join("Library/LaunchAgents"),
    ] {
        let mut stack = vec![root];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries {
                let path = entry?.path();
                let name = path
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().to_string());
                if name.contains("ContextBraid") || name.contains("contextbraid") {
                    anyhow::bail!("purge left {path:?} behind (A3 violation)");
                }
                if path.is_dir() {
                    stack.push(path);
                }
            }
        }
    }
    Ok(())
}

/// M20 T4 — plain uninstall keeps the data dir (store/config) but removes
/// the binary, bundle, agent, manifests and caches.
#[test]
fn plain_uninstall_keeps_data_and_removes_artifacts() -> anyhow::Result<()> {
    let fx = fixture("plain")?;
    run_install(
        &fx.layout,
        &fx.exe,
        &InstallOptions::default(),
        &all_detected_probe(),
    )?;
    fs::create_dir_all(fx.layout.cache_dir())?;
    fs::create_dir_all(fx.layout.base().join("store"))?;
    fs::write(fx.layout.base().join("store/state.sqlite"), b"db")?;

    let removed = braid_cli::installer::uninstall_with_layout(&fx.layout, false)?;
    assert!(!fx.layout.braid_bin().exists(), "binary removed");
    assert!(!fx.layout.app_bundle().exists(), "bundle removed");
    assert!(!fx.layout.launch_agent_plist().exists(), "agent removed");
    assert!(!fx.layout.cache_dir().exists(), "caches removed");
    for target in browser_registry() {
        assert!(
            !fx.layout
                .app_support
                .join(target.manifest_dir)
                .join("com.contextbraid.host.json")
                .exists(),
            "manifest for {} removed",
            target.name
        );
    }
    assert!(
        fx.layout.base().join("store/state.sqlite").exists(),
        "data (store) survives a plain uninstall"
    );
    assert!(
        removed.iter().any(|p| p == &fx.layout.app_bundle()),
        "the report prints what was removed"
    );
    Ok(())
}

/// M20 T2 — manifests are generated for every browser in the registry from
/// the approval ledger only.
#[test]
fn manifests_cover_the_whole_registry() -> anyhow::Result<()> {
    let fx = fixture("registry")?;
    let report = run_install(
        &fx.layout,
        &fx.exe,
        &InstallOptions {
            ext_ids: vec!["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaob".to_string()],
            fault_injection: FaultInjection::Disabled,
        },
        &all_detected_probe(),
    )?;
    let ledger = ApprovalLedger::load(&fx.layout.ledger_path());
    let origins = ledger.chromium_origins();
    assert!(
        origins.contains(&"chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaob/".to_string()),
        "explicitly approved id is in the ledger"
    );
    for target in browser_registry() {
        let manifest = fx
            .layout
            .app_support
            .join(target.manifest_dir)
            .join("com.contextbraid.host.json");
        assert!(manifest.exists(), "manifest for {} missing", target.name);
        let raw = fs::read_to_string(&manifest)?;
        let value: serde_json::Value = serde_json::from_str(&raw)?;
        match target.family {
            BrowserFamily::Chromium => {
                let listed = value["allowed_origins"]
                    .as_array()
                    .map_or_else(Vec::new, |a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect::<Vec<_>>()
                    });
                for origin in &listed {
                    let id = origin
                        .strip_prefix("chrome-extension://")
                        .and_then(|s| s.strip_suffix('/'))
                        .ok_or_else(|| anyhow::anyhow!("bad origin {origin}"))?;
                    assert!(
                        is_valid_extension_id(id),
                        "manifest of {} lists invalid id {id}",
                        target.name
                    );
                }
                for origin in &origins {
                    assert!(
                        listed.contains(origin),
                        "{} manifest misses ledger origin {origin}",
                        target.name
                    );
                }
            }
            BrowserFamily::Firefox => {
                assert_eq!(
                    value["allowed_extensions"][0], "contextbraid@extensions.local",
                    "firefox-family manifest gates on the add-on id"
                );
            }
        }
    }
    assert!(report.manifests.len() >= browser_registry().len());
    Ok(())
}

/// M20 T2 + M47 T2 — extension IDs are validated against `^[a-p]{32}$`;
/// pre-existing manifest origins are never merged (explicit pairing only).
#[test]
fn invalid_extension_ids_are_rejected() -> anyhow::Result<()> {
    assert!(is_valid_extension_id("dglmcdpnglffnfdnhaeaifholhncglgc"));
    assert!(is_valid_extension_id("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaoc"));
    for bad in [
        "",
        "short",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",   // 31 chars
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", // 33 chars
        "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",  // outside a-p
        "dglmcdpnglffnfdnhaeaifholhncglg0",  // digit outside a-p
    ] {
        assert!(
            !is_valid_extension_id(bad),
            "invalid id {bad:?} must be rejected"
        );
    }

    // A pre-existing manifest with a junk origin: the valid user origin is
    // A pre-existing manifest with origins (valid-looking or junk) is never
    // consulted after the M47 T2 removal of the implicit merge.
    let fx = fixture("junk")?;
    let chrome = fx
        .layout
        .app_support
        .join("Google/Chrome/NativeMessagingHosts");
    fs::create_dir_all(&chrome)?;
    fs::write(
        chrome.join("com.contextbraid.host.json"),
        r#"{"allowed_origins":["chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaod/","chrome-extension://totally-invalid/","chrome-extension://dglmcdpnglffnfdnhaeaifholhncglg5/"]}"#,
    )?;
    run_install(
        &fx.layout,
        &fx.exe,
        &InstallOptions::default(),
        &all_detected_probe(),
    )?;
    let ledger = ApprovalLedger::load(&fx.layout.ledger_path());
    let origins = ledger.chromium_origins();
    assert!(
        !origins
            .iter()
            .any(|o| o.contains("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaod")),
        "valid-looking origins from old manifests are NOT implicitly merged (M47 T2)"
    );
    assert!(!origins.iter().any(|o| o.contains("totally-invalid")));
    assert!(
        !origins
            .iter()
            .any(|o| o.contains("dglmcdpnglffnfdnhaeaifholhncglg5")),
        "invalid ids from old manifests are dropped"
    );
    assert_eq!(
        origins,
        vec!["chrome-extension://dglmcdpnglffnfdnhaeaifholhncglgc/".to_string()],
        "explicit store pairing only"
    );
    Ok(())
}

/// M47 A1 — "Installing with Arc and Vivaldi present registers both;
/// uninstall removes them." The install is scoped to the browsers the
/// installation probe detects (plus the undetectable registry targets),
/// and a plain uninstall removes the manifests it wrote.
#[test]
fn install_registers_detected_browsers_and_uninstall_removes_them() -> anyhow::Result<()> {
    let fx = fixture("m47")?;
    let probe = FakeAppInstallation::default();
    probe.set_installed(&["company.thebrowser.Browser", "com.vivaldi.Vivaldi"]);

    let report = run_install(&fx.layout, &fx.exe, &InstallOptions::default(), &probe)?;
    assert!(
        report.registered_browsers.contains(&"Arc".to_string())
            && report.registered_browsers.contains(&"Vivaldi".to_string()),
        "detected browsers are registered: {:?}",
        report.registered_browsers
    );
    assert_eq!(
        report.manifests.len(),
        report.registered_browsers.len(),
        "one manifest per registered target"
    );
    for (target_dir, name) in [
        ("Arc/User Data/NativeMessagingHosts", "Arc"),
        ("Vivaldi/NativeMessagingHosts", "Vivaldi"),
    ] {
        let manifest = fx
            .layout
            .app_support
            .join(target_dir)
            .join("com.contextbraid.host.json");
        assert!(manifest.exists(), "{name} manifest registered");
    }
    assert!(
        !fx.layout
            .app_support
            .join("Google/Chrome/NativeMessagingHosts")
            .join("com.contextbraid.host.json")
            .exists(),
        "the absent Chrome is not registered"
    );

    // Uninstall removes exactly what the install registered.
    braid_cli::installer::uninstall_with_layout(&fx.layout, false)?;
    for target_dir in [
        "Arc/User Data/NativeMessagingHosts",
        "Vivaldi/NativeMessagingHosts",
    ] {
        assert!(
            !fx.layout
                .app_support
                .join(target_dir)
                .join("com.contextbraid.host.json")
                .exists(),
            "{target_dir} manifest removed by uninstall"
        );
    }
    Ok(())
}

/// M20 T1 — the swap keeps the previous version for rollback, and an
/// install killed between the two rename halves self-heals on the next run.
#[test]
fn previous_bundle_is_kept_and_interrupted_swaps_recover() -> anyhow::Result<()> {
    let fx = fixture("rollback")?;
    run_install(
        &fx.layout,
        &fx.exe,
        &InstallOptions::default(),
        &all_detected_probe(),
    )?;
    fs::write(&fx.exe, V2)?;
    run_install(
        &fx.layout,
        &fx.exe,
        &InstallOptions::default(),
        &all_detected_probe(),
    )?;
    let prev = layout_prev_exec(&fx.layout);
    assert!(prev.exists(), "previous bundle is kept for rollback");
    assert_eq!(fs::read(prev)?, V1, "prev holds the pre-swap version");
    assert_eq!(fs::read(app_exec(&fx.layout))?, V2);

    // Kill-model: app dir gone mid-swap, prev still present.
    fs::remove_dir_all(fx.layout.app_bundle())?;
    let recovered = recover_interrupted_install(&fx.layout)?;
    assert!(recovered, "interrupted swap must be detected");
    assert_eq!(fs::read(app_exec(&fx.layout))?, V1, "prev restored");
    // Idempotent when nothing is broken.
    assert!(!recover_interrupted_install(&fx.layout)?);
    drop(fx);
    Ok(())
}

fn layout_prev_exec(layout: &InstallLayout) -> PathBuf {
    layout.previous_bundle().join("Contents/MacOS/braid")
}

/// M20 T3 — the bundle ships a prebuilt `AppIcon.icns` (no `sips`/`iconutil`
/// shell-outs at install time): the container is well-formed and every entry
/// decodes as a PNG.
#[test]
fn staged_bundle_ships_a_valid_prebuilt_icns() -> anyhow::Result<()> {
    let fx = fixture("icns")?;
    run_install(
        &fx.layout,
        &fx.exe,
        &InstallOptions::default(),
        &all_detected_probe(),
    )?;
    let icns = fs::read(
        fx.layout
            .app_bundle()
            .join("Contents/Resources/AppIcon.icns"),
    )?;
    anyhow::ensure!(icns.len() > 8, "icns is empty");
    anyhow::ensure!(&icns[0..4] == b"icns", "bad icns magic");
    let total = u32::from_be_bytes([icns[4], icns[5], icns[6], icns[7]]) as usize;
    anyhow::ensure!(total == icns.len(), "icns length header mismatch");
    let mut offset = 8;
    let mut sizes = Vec::new();
    while offset + 8 <= icns.len() {
        let kind = &icns[offset..offset + 4];
        let len = u32::from_be_bytes([
            icns[offset + 4],
            icns[offset + 5],
            icns[offset + 6],
            icns[offset + 7],
        ]) as usize;
        anyhow::ensure!(
            len >= 8 && offset + len <= icns.len(),
            "bad icns chunk at {offset}"
        );
        let png = &icns[offset + 8..offset + len];
        let decoded = image::load_from_memory(png)?;
        sizes.push((
            String::from_utf8_lossy(kind).to_string(),
            decoded.width(),
            decoded.height(),
        ));
        offset += len;
    }
    anyhow::ensure!(
        sizes.len() >= 8,
        "expected the full icon set, got {sizes:?}"
    );
    for (_, w, h) in &sizes {
        anyhow::ensure!(
            [16u32, 32, 64, 128, 256, 512, 1024].contains(w) && w == h,
            "bad icon {w}x{h}"
        );
    }
    Ok(())
}

/// M20 T4 — manifest removal honours the registry (both families) so a
/// reinstall after uninstall starts from a clean manifest state.
#[test]
fn manifest_removal_covers_the_registry() -> anyhow::Result<()> {
    let fx = fixture("rmmanifests")?;
    run_install(
        &fx.layout,
        &fx.exe,
        &InstallOptions::default(),
        &all_detected_probe(),
    )?;
    let removed = remove_native_messaging_manifests(&fx.layout.app_support)?;
    assert!(removed.len() >= browser_registry().len());
    for target in browser_registry() {
        assert!(
            !fx.layout
                .app_support
                .join(target.manifest_dir)
                .join("com.contextbraid.host.json")
                .exists(),
            "{} manifest still present",
            target.name
        );
    }
    Ok(())
}
