//! M47 example — the native-messaging manifest lifecycle
//! (`docs/milestones/M47.md`).
//!
//! Walks the three M47 contracts end to end against a synthetic
//! `~/Library` tree and the fake platform, printing what each step does:
//!
//! 1. **T1 (detection-scoped install)** — the installation probe reports
//!    Chrome + Arc present, so `run_install` registers exactly those (plus
//!    Zen, whose bundle id is unverified and cannot be detected — the
//!    manifest waits for it).
//! 2. **T2 (explicit pairing)** — the approval ledger carries only the
//!    shipped store IDs plus explicitly approved IDs; pre-existing manifest
//!    origins are never merged.
//! 3. **T3/A2 (doctor verifies and repairs)** — the doctor's
//!    `host.manifests` check audits every detected browser's manifest
//!    against the current host link; a manifest repointed at a deleted
//!    binary fails the check and `doctor --fix` repairs it.
//!
//! Run with `cargo run -p braid-daemon --example browser_manifest_demo`.

use braid_cli::installer::{InstallLayout, InstallOptions, run_install};
use braid_daemon::doctor::{CheckStatus, DoctorContext, DoctorOptions, run_doctor};
use braid_model::BraidConfig;
use braid_platform::nm;
use braid_platform::{FakeAppInstallation, FakePlatform, PlatformHandles};
use std::fs;
use std::sync::Arc;

fn main() -> anyhow::Result<()> {
    let dir = tempfile::Builder::new()
        .prefix("braid-m47-demo-")
        .tempdir()?;
    let home = dir.path().join("home");
    let layout = InstallLayout::for_roots(
        home.clone(),
        home.join(".local/share"),
        home.join(".cache"),
        home.join(".local/state"),
    );
    let exe = dir.path().join("braid");
    fs::write(&exe, b"contextbraid-m47-demo-binary\n")?;

    // 1. T1 — detection-scoped install: Chrome + Arc present (Vivaldi and
    //    the other registry targets are absent and get no manifest).
    let apps = Arc::new(FakeAppInstallation::default());
    apps.set_installed(&["com.google.Chrome", "company.thebrowser.Browser"]);
    let report = run_install(&layout, &exe, &InstallOptions::default(), apps.as_ref())?;
    println!(
        "1. installed; registered browsers: {}",
        report.registered_browsers.join(", ")
    );
    println!(
        "   ({} manifests; Zen is registered too — no verified bundle id, the manifest waits)",
        report.manifests.len()
    );

    // 2. T2 — the ledger holds explicit pairing only.
    let ledger = nm::ApprovalLedger::load(&layout.ledger_path());
    println!("2. ledger origins: {:?}", ledger.chromium_origins());

    // 3. T3 — the doctor audits the detected browsers.
    let host = nm::host_link(&layout.app_support);
    fs::create_dir_all(&host)?;
    let mut config = BraidConfig::default();
    config.daemon.socket_path = dir
        .path()
        .join("run/braid.sock")
        .to_string_lossy()
        .into_owned();
    let handles = PlatformHandles {
        apps: apps.clone(),
        ..FakePlatform::new().handles()
    };
    let context = DoctorContext {
        config,
        handles,
        log_dir: layout.logs_dir(),
        home_dir: home.clone(),
        search_path: String::new(),
        now_ms: 0,
        config_path: None,
        secrets_to_scrub: Vec::new(),
        drop_config_path: None,
        secret_store: None,
    };
    let results = run_doctor(&context, &DoctorOptions::default())?;
    let Some(check) = results.iter().find(|r| r.id == "host.manifests") else {
        anyhow::bail!("doctor no longer reports the host.manifests check");
    };
    println!("3. host.manifests: {:?} — {}", check.status, check.evidence);

    // A2 — repoint Chrome's manifest at a deleted binary; the doctor fails
    // the check and --fix repairs it.
    let chrome_manifest = layout
        .app_support
        .join("Google/Chrome/NativeMessagingHosts")
        .join(nm::NM_MANIFEST_FILE);
    let mut value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&chrome_manifest)?)?;
    value["path"] = serde_json::json!(dir.path().join("deleted/bin/braid-host"));
    fs::write(&chrome_manifest, serde_json::to_string_pretty(&value)?)?;
    let results = run_doctor(&context, &DoctorOptions::default())?;
    let Some(check) = results.iter().find(|r| r.id == "host.manifests") else {
        anyhow::bail!("doctor no longer reports the host.manifests check");
    };
    println!(
        "4. after the binary moved away: {:?} — {}",
        check.status, check.evidence
    );

    let results = run_doctor(
        &context,
        &DoctorOptions {
            fix: true,
            ..DoctorOptions::default()
        },
    )?;
    let Some(check) = results.iter().find(|r| r.id == "host.manifests") else {
        anyhow::bail!("doctor no longer reports the host.manifests check");
    };
    let repaired: serde_json::Value = serde_json::from_str(&fs::read_to_string(&chrome_manifest)?)?;
    println!(
        "5. after doctor --fix: {:?} — manifest path back to {} (matches current link: {})",
        check.status,
        repaired["path"].as_str().unwrap_or_default(),
        repaired["path"].as_str() == Some(host.to_string_lossy().as_ref()),
    );
    debug_assert_eq!(check.status, CheckStatus::Pass);
    Ok(())
}
