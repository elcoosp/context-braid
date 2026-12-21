//! M91 example — the login-item lifecycle end to end, safely
//! (`docs/milestones/M91.md`).
//!
//! Runs the real M91 seams against an entirely synthetic `~/Library` in a
//! temp directory — no daemon, no launchd, no `SMAppService` dialog, no home
//! directory touched:
//!
//! 1. **Legacy profile** — seeds the exact v0.2.0 artifacts (the
//!    hand-written `~/Library/LaunchAgents/com.contextbraid.daemon.plist`
//!    with its `/tmp/braidd.log` routing, git `359310b1`) plus durable
//!    daemon state.
//! 2. **Upgrade** — `run_install` embeds the `SMAppService` agent plist into
//!    the swapped bundle (`Contents/Library/LaunchAgents/`, the file
//!    `SMAppService.agent(plistName:)` registers) and the migration removes
//!    the legacy artifacts while the durable state survives (T2/A2).
//! 3. **Report** — prints the migration report and the embedded plist so
//!    the T3 tuning keys (`ThrottleInterval`, `ProcessType`,
//!    `AssociatedBundleIdentifiers`) are visible.
//!
//! Run with `cargo run -p braid-cli --example login_item_demo`.

use braid_cli::installer::login_item::AGENT_PLIST_NAME;
use braid_cli::installer::migration::{LEGACY_AGENT_PLIST_NAME, LEGACY_TMP_LOGS};
use braid_cli::installer::{InstallLayout, InstallOptions, run_install};
use braid_platform::FakeAppInstallation;
use std::fs;

fn main() -> anyhow::Result<()> {
    let dir = tempfile::Builder::new()
        .prefix("braid-m91-login-item-")
        .tempdir()?;
    let home = dir.path().join("home");
    let layout = InstallLayout::for_roots(
        home.clone(),
        home.join("Library/Application Support"),
        home.join("Library/Caches"),
        home.join("Library/Logs"),
    );
    let exe = dir.path().join("braid");
    fs::write(&exe, b"contextbraid-m91-demo-binary\n")?;
    let tmp_root = home.join("tmp");
    fs::create_dir_all(&tmp_root)?;

    // 1. The v0.2.0 profile: hand-written agent plist + /tmp logs + state.
    let launch_agents = home.join("Library/LaunchAgents");
    fs::create_dir_all(&launch_agents)?;
    let legacy_plist = launch_agents.join(LEGACY_AGENT_PLIST_NAME);
    fs::write(
        &legacy_plist,
        "<?xml version=\"1.0\"?><plist><dict><key>KeepAlive</key><true/>\
         <key>StandardOutPath</key><string>/tmp/braidd.log</string></dict></plist>\n",
    )?;
    for name in LEGACY_TMP_LOGS {
        fs::write(tmp_root.join(name), format!("v0.2.0 {name}\n"))?;
    }
    let state = layout.base().join("store");
    fs::create_dir_all(&state)?;
    fs::write(state.join("state.db"), "durable-bytes")?;

    println!("v0.2.0 profile seeded under {}", home.display());
    println!("  legacy plist: {}", legacy_plist.display());
    println!(
        "  legacy /tmp logs: {}",
        LEGACY_TMP_LOGS
            .iter()
            .map(|name| tmp_root.join(name).display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );

    // 2. The upgrade: embeds the `SMAppService` agent plist, migrates the
    //    legacy artifacts, keeps every durable byte (A2).
    let report = run_install(
        &layout,
        &exe,
        &InstallOptions {
            ext_ids: Vec::new(),
            fault_injection: braid_cli::installer::FaultInjection::Disabled,
            legacy_tmp_root: tmp_root.clone(),
        },
        &FakeAppInstallation::default(),
    )?;

    // 3. The honest report + the embedded plist.
    println!("\nafter the upgrade:");
    println!("  legacy plist removed: {}", report.legacy.removed_plist);
    println!(
        "  legacy /tmp logs removed: {}",
        report
            .legacy
            .removed_logs
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );
    println!(
        "  durable state intact: {}",
        fs::read_to_string(state.join("state.db"))? == "durable-bytes"
    );
    let embedded = layout
        .app_bundle()
        .join("Contents/Library/LaunchAgents")
        .join(AGENT_PLIST_NAME);
    println!("\nSMAppService agent plist ({}):", embedded.display());
    println!("{}", fs::read_to_string(&embedded)?);
    Ok(())
}
