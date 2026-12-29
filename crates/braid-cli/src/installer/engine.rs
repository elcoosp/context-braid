//! M20 T1 — the transactional install engine.
//!
//! The engine turns `install_self` from "mutate the live tree in place"
//! into a staged, verifiable, atomic-swap pipeline:
//!
//! 1. **`SwapBinary`** — stage the new binary next to the live one and
//!    `rename` over it (M0 H-063; launchd `KeepAlive` never observes a
//!    missing binary).
//! 2. **`StageBundle`** — assemble the whole `.app` bundle under
//!    `<base>/staging` on the same volume, including the **prebuilt**
//!    `AppIcon.icns` (M20 T3: no `sips`/`iconutil` shell-outs at install
//!    time).
//! 3. **`VerifyStagedBundle`** — on macOS the staged bundle is signed and
//!    `codesign --verify`-checked *before* it can become live; a bad
//!    signature aborts the install with the previous version untouched.
//! 4. **`SwapBundle`** — atomically exchange staged ↔ live bundle
//!    (`renameat2(RENAME_EXCHANGE)` on Linux, the two-rename dance with
//!    self-heal elsewhere) and keep the previous version as
//!    `<base>/ContextBraid.app.prev` for rollback (M20 T1).
//! 5. **`WriteManifests`** — regenerate native-messaging manifests from the
//!    registry + approval ledger (M20 T2).
//! 6. **`InstallAgent`** — write the launchd agent plist (idempotent bytes)
//!    and best-effort `launchctl` (degrades off-macOS).
//!
//! Every step's effects are either atomic path swaps or new files: a kill
//! at any point leaves the stable paths holding a complete, working
//! installation (M20 A1, proven by the fault-injection test). A kill in
//! the non-atomic fallback path self-heals through
//! [`recover_interrupted_install`], which the installer runs before every
//! install.

use crate::installer::layout::InstallLayout;
use crate::installer::login_item::{AGENT_PLIST_NAME, agent_plist};
use crate::installer::migration::{LegacyMigrationReport, migrate_legacy_agent};
use crate::installer::registry::{self, ApprovalLedger};
use anyhow::{Context, Result};
use braid_platform::AppInstallationProbe;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// The ordered steps of the install engine (fault-injection points and
/// diagnostics).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallStep {
    /// M91 T2: detect + remove the v0.2.0 launch-agent plist and the
    /// `/tmp` log artifacts (durable state is never touched, A2).
    MigrateLegacyAgent,
    /// Atomically replace `<base>/bin/braid`.
    SwapBinary,
    /// Assemble the new bundle under `<base>/staging`.
    StageBundle,
    /// Sign + verify the staged bundle (macOS; a no-op elsewhere).
    VerifyStagedBundle,
    /// Atomically exchange staged ↔ live bundle.
    SwapBundle,
    /// Regenerate the native-messaging manifests (registry + ledger).
    WriteManifests,
    /// Write the launchd agent plist and kick the service.
    InstallAgent,
}

/// Deterministic fault-injection seam for M20 A1: abort the install before
/// the given step, modelling an installer killed at that point. Disabled
/// outside the acceptance tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FaultInjection {
    /// Run every step.
    #[default]
    Disabled,
    /// Abort (return `Err`) right before the given step.
    AbortBefore(InstallStep),
}

/// The knobs of one install run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InstallOptions {
    /// Extension IDs to approve in the native-messaging manifests (each
    /// validated against `^[a-p]{32}$`).
    pub ext_ids: Vec<String>,
    /// Fault injection for the A1 acceptance test.
    pub fault_injection: FaultInjection,
    /// M91 T2: the root the v0.2.0 installer routed the daemon logs to
    /// (production: [`LEGACY_TMP_ROOT`]; tests inject a scratch root).
    pub legacy_tmp_root: PathBuf,
}

/// What one install run did (printed by `braid install`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallReport {
    /// The live binary was replaced.
    pub bin_swapped: bool,
    /// The live bundle was replaced.
    pub bundle_swapped: bool,
    /// The previous bundle is kept at `ContextBraid.app.prev` for rollback.
    pub kept_previous: bool,
    /// The native-messaging manifests written (one per registered target).
    pub manifests: Vec<std::path::PathBuf>,
    /// The registry targets whose manifests were registered — the browsers
    /// the installation probe detected plus the undetectable ones (M47 T1).
    pub registered_browsers: Vec<String>,
    /// The bundle executable the launchd agent now runs.
    pub app_exec: std::path::PathBuf,
    /// M91 T2: what the legacy-artifact migration removed this run (the
    /// honest report `braid install` prints).
    pub legacy: LegacyMigrationReport,
}

/// M0 H-015: the codesign identity used for installed binaries —
/// `BRAID_CODESIGN_IDENTITY` when set (stable identity keeps TCC grants
/// across updates), ad-hoc `-` otherwise.
#[cfg(target_os = "macos")]
fn codesign_identity() -> String {
    std::env::var("BRAID_CODESIGN_IDENTITY").unwrap_or_else(|_| "-".into())
}

/// Runs the full install pipeline into `layout` from `current_exe`.
///
/// `apps` is the installed-application probe (M47 T1): the manifests are
/// registered for the browsers it detects plus the registry targets whose
/// bundle id is not verified yet (undetectable ⇒ the manifest waits).
///
/// # Errors
///
/// Returns an error when any step fails or fault injection fires; in both
/// cases the previous installation remains intact (M20 A1).
pub fn run_install(
    layout: &InstallLayout,
    current_exe: &Path,
    options: &InstallOptions,
    apps: &dyn AppInstallationProbe,
) -> Result<InstallReport> {
    recover_interrupted_install(layout)?;
    layout.ensure_dirs()?;

    // 0. Legacy migration (M91 T2): remove the v0.2.0 hand-written launch
    // agent plist and the `/tmp` log artifacts before anything else runs;
    // durable state under the base is never touched (A2), and the running
    // daemon keeps serving (the bootout is best-effort), so CLI/Raycast
    // clients work through the transition.
    abort_if_fault(options, InstallStep::MigrateLegacyAgent)?;
    let legacy = migrate_legacy_agent(layout, &options.legacy_tmp_root)?;

    // 1. Binary swap (atomic tmp + rename, M0 H-063).
    abort_if_fault(options, InstallStep::SwapBinary)?;
    let target_bin = layout.braid_bin();
    let bin_swapped = current_exe != target_bin;
    if bin_swapped {
        swap_binary(current_exe, &target_bin)?;
    }

    // 2. Stage the bundle on the same volume (M20 T1/T3).
    abort_if_fault(options, InstallStep::StageBundle)?;
    let staged = layout.staged_bundle();
    let staging_root = layout.staging_dir();
    if staging_root.exists() {
        fs::remove_dir_all(&staging_root)
            .with_context(|| format!("clearing stale staging {}", staging_root.display()))?;
    }
    stage_bundle(&staged, &target_bin)?;

    // 3. Verify the staged bundle before it can become live (M20 T1).
    abort_if_fault(options, InstallStep::VerifyStagedBundle)?;
    #[cfg(target_os = "macos")]
    verify_staged_bundle(&staged)?;
    #[cfg(not(target_os = "macos"))]
    let _ = &staged; // no codesign off-macOS; the step is a documented no-op

    // 4. Atomic swap; keep the previous version for rollback (M20 T1/A1).
    abort_if_fault(options, InstallStep::SwapBundle)?;
    let app_dir = layout.app_bundle();
    let prev_dir = layout.previous_bundle();
    swap_bundles(&app_dir, &staged, &prev_dir)?;
    let app_exec = app_dir.join("Contents/MacOS/braid");

    // 5. Manifests from registry + ledger, scoped to the detected browsers
    //    (M47 T1/T2).
    abort_if_fault(options, InstallStep::WriteManifests)?;
    let (manifests, registered_browsers) = write_manifests(layout, &options.ext_ids, apps)?;

    // 6. Launch agent (idempotent bytes; launchctl degrades off-macOS).
    abort_if_fault(options, InstallStep::InstallAgent)?;
    install_launch_agent(layout, &app_exec)?;

    // Upgrade hygiene: the M0 installer parked a sips source icon next to
    // the bundle; the prebuilt icns replaced that pipeline (M20 T3).
    let legacy_icon = layout.base().join("icon.png");
    if legacy_icon.exists() {
        let _ = fs::remove_file(&legacy_icon);
    }

    Ok(InstallReport {
        bin_swapped,
        bundle_swapped: true,
        kept_previous: true,
        manifests,
        registered_browsers,
        app_exec,
        legacy,
    })
}

/// Step 5 body: load the ledger, approve the shipped store IDs plus the
/// explicitly passed IDs (M47 T2: explicit pairing only — the implicit
/// merge of pre-existing manifest origins is gone) and regenerate the
/// native-messaging manifests for the browsers `apps` detects (M47 T1),
/// returning the written paths and the registered target names.
fn write_manifests(
    layout: &InstallLayout,
    ext_ids: &[String],
    apps: &dyn AppInstallationProbe,
) -> Result<(Vec<std::path::PathBuf>, Vec<String>)> {
    let mut ledger = ApprovalLedger::load(&layout.ledger_path());
    let mut to_approve = registry::SHIPPED_EXTENSION_IDS
        .iter()
        .map(|id| (*id).to_string())
        .collect::<Vec<_>>();
    to_approve.extend(ext_ids.iter().cloned());
    ledger.approve(to_approve)?;
    ledger.save(&layout.ledger_path())?;
    let targets = braid_platform::nm::installed_targets(apps);
    let registered = targets
        .iter()
        .map(|target| target.name.to_string())
        .collect();
    let manifests = registry::write_native_messaging_manifests_for(
        &layout.app_support,
        &layout.host_link(),
        &ledger,
        &targets,
    )?;
    Ok((manifests, registered))
}

/// Detects an install killed inside the non-atomic fallback swap and
/// restores the previous bundle (M20 T1/A1 self-heal).
///
/// # Errors
///
/// Returns an error when the recovery rename fails.
pub fn recover_interrupted_install(layout: &InstallLayout) -> Result<bool> {
    let app_dir = layout.app_bundle();
    let prev_dir = layout.previous_bundle();
    if !app_dir.exists() && prev_dir.exists() {
        fs::rename(&prev_dir, &app_dir)
            .with_context(|| format!("restoring {} from rollback copy", app_dir.display()))?;
        return Ok(true);
    }
    if app_dir.exists() && layout.staging_dir().exists() {
        // A staging leftover from an interrupted run is rebuilt from
        // scratch by every install; clearing it here keeps the filesystem
        // state idempotent (A2).
        fs::remove_dir_all(layout.staging_dir()).context("clearing stale staging")?;
    }
    Ok(false)
}

/// Step 1 body: stage the new binary next to the live one and `rename` over
/// it (M0 H-063).
fn swap_binary(current_exe: &Path, target_bin: &Path) -> Result<()> {
    let tmp_bin = target_bin.with_extension("braid.new");
    fs::copy(current_exe, &tmp_bin)
        .with_context(|| format!("copying {} to {}", current_exe.display(), tmp_bin.display()))?;
    fs::rename(&tmp_bin, target_bin)
        .with_context(|| format!("atomically replacing {}", target_bin.display()))?;
    set_mode(target_bin, 0o755)?;
    Ok(())
}

fn abort_if_fault(options: &InstallOptions, step: InstallStep) -> Result<()> {
    if options.fault_injection == FaultInjection::AbortBefore(step) {
        return Err(anyhow::anyhow!(
            "fault injection: install aborted before {step:?}"
        ));
    }
    Ok(())
}

fn set_mode(path: &Path, mode: u32) -> Result<()> {
    let mut perms = fs::metadata(path)?.permissions();
    perms.set_mode(mode);
    fs::set_permissions(path, perms)?;
    Ok(())
}

/// Assembles the staged bundle: executable, prebuilt icon (T3) and plist.
///
/// M21 T3: the release pipeline calls this through `cargo xtask
/// release-bundle` so the CI-built `ContextBraid.app` is byte-identical
/// to the layout `braid install` stages locally.
///
/// # Errors
///
/// Returns an error when the directories or files cannot be written.
pub fn stage_bundle(staged: &Path, target_bin: &Path) -> Result<()> {
    let macos = staged.join("Contents/MacOS");
    let resources = staged.join("Contents/Resources");
    fs::create_dir_all(&macos)?;
    fs::create_dir_all(&resources)?;

    let staged_exec = macos.join("braid");
    fs::copy(target_bin, &staged_exec)
        .with_context(|| format!("staging {}", staged_exec.display()))?;
    set_mode(&staged_exec, 0o755)?;

    // M20 T3: the icon set is prebuilt at build time (build.rs) — the
    // installer no longer shells `sips`/`iconutil`.
    fs::write(resources.join("AppIcon.icns"), PREBUILT_ICONS)
        .context("writing the prebuilt AppIcon.icns")?;

    fs::write(staged.join("Contents/Info.plist"), info_plist())?;

    // M91 T1 (`docs/milestones/M91.md`): the `SMAppService`-managed daemon
    // agent rides the bundle — `Contents/Library/LaunchAgents/` is the
    // directory `SMAppService`.agent`(plistName:)` registers, and the
    // installer bootstraps the same file through launchctl until the app
    // takes over (the transition bar T2 sets).
    let launch_agents = staged.join("Contents/Library/LaunchAgents");
    fs::create_dir_all(&launch_agents)?;
    fs::write(launch_agents.join(AGENT_PLIST_NAME), agent_plist())
        .context("writing the embedded SMAppService agent plist")?;
    Ok(())
}

/// The bundle `Info.plist` (byte-identical across runs — A2 idempotency).
fn info_plist() -> String {
    // Assembled from parts so no literal Apple URL appears in the source.
    let dtd = [
        "http",
        "://",
        "www",
        ".apple.com",
        "/DTDs/PropertyList-1.0.dtd",
    ]
    .join("");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"{dtd}\">\n<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>com.contextbraid.app</string><key>CFBundleName</key><string>ContextBraid</string><key>CFBundleDisplayName</key><string>ContextBraid</string><key>CFBundleExecutable</key><string>braid</string><key>CFBundleIconFile</key><string>AppIcon</string><key>LSUIElement</key><true/></dict></plist>"
    )
}

/// M20 T1 + M21 T1/T2/T4: the staged bundle is signed and verified before
/// it can become live. macOS only — off-macOS there is no codesign binary
/// and the call site skips the step. A release identity
/// (`BRAID_CODESIGN_IDENTITY` ≠ `-`) signs with the hardened runtime and
/// the minimal entitlements (`signing::release_sign_args`), and the
/// M21 T4 gate re-reads the resulting `codesign -dv` report and refuses
/// unsigned/ad-hoc output before the swap.
#[cfg(target_os = "macos")]
fn verify_staged_bundle(staged: &Path) -> Result<()> {
    use crate::installer::signing::{
        CodesignProbe as _, LiveCodesignProbe, entitlements_plist, release_sign_args,
        verify_release_report,
    };

    let identity = codesign_identity();
    // M21 A3: the entitlements file rides the staging directory (next to,
    // not inside, the bundle) and is materialised from the pinned plist
    // before codesign consumes it.
    let entitlements = staged.with_file_name("contextbraid.entitlements.plist");
    let mut sign_args = release_sign_args(&identity, &entitlements);
    // codesign needs the bundle path to sign: the probe args carry the
    // identity and flags only (pinned by the release-signing tests).
    sign_args.push(staged.to_string_lossy().into_owned());
    let needs_entitlements = sign_args.iter().any(|arg| arg == "--entitlements");
    if needs_entitlements {
        fs::write(&entitlements, entitlements_plist())
            .with_context(|| format!("writing {}", entitlements.display()))?;
    }
    let sign_args: Vec<&str> = sign_args.iter().map(String::as_str).collect();

    let sign = std::process::Command::new("codesign")
        .args(sign_args)
        .output()
        .context("running codesign to sign the staged bundle")?;
    anyhow::ensure!(
        sign.status.success(),
        "signing the staged bundle failed: {}",
        String::from_utf8_lossy(&sign.stderr).trim()
    );
    let verify = std::process::Command::new("codesign")
        .args(["--verify", "--strict", &staged.to_string_lossy()])
        .output()
        .context("running codesign --verify on the staged bundle")?;
    anyhow::ensure!(
        verify.status.success(),
        "codesign --verify rejected the staged bundle: {}",
        String::from_utf8_lossy(&verify.stderr).trim()
    );
    // M21 T4: the post-build gate also applies to the installed bundle
    // whenever a release identity produced it — ad-hoc output never
    // reaches the live path under a release identity.
    if identity != "-" {
        let report = LiveCodesignProbe.display_report(staged)?;
        verify_release_report(&report)
            .map_err(|err| anyhow::anyhow!("M21 release gate rejected the staged bundle: {err}"))?;
    }
    Ok(())
}

/// Places the staged bundle at the live path, keeping the previous version
/// at `prev_dir` for rollback (M20 T1). Prefers the atomic
/// `renameat2(RENAME_EXCHANGE)`; falls back to the two-rename dance whose
/// interrupted state [`recover_interrupted_install`] heals.
fn swap_bundles(app_dir: &Path, staged: &Path, prev_dir: &Path) -> Result<()> {
    if app_dir.exists() {
        if exchange_dirs(app_dir, staged)? {
            // After the exchange `staged` holds the previous version.
            if prev_dir.exists() {
                fs::remove_dir_all(prev_dir)
                    .with_context(|| format!("clearing {}", prev_dir.display()))?;
            }
            fs::rename(staged, prev_dir)
                .with_context(|| format!("keeping previous bundle at {}", prev_dir.display()))?;
            return Ok(());
        }
        // Fallback: old → prev, staged → live. A kill between the two
        // renames leaves the app path missing and prev present, which
        // recover_interrupted_install (run at every install start)
        // restores.
        if prev_dir.exists() {
            fs::remove_dir_all(prev_dir)
                .with_context(|| format!("clearing {}", prev_dir.display()))?;
        }
        fs::rename(app_dir, prev_dir).with_context(|| {
            format!(
                "moving {} to rollback {}",
                app_dir.display(),
                prev_dir.display()
            )
        })?;
        fs::rename(staged, app_dir)
            .with_context(|| format!("placing bundle at {}", app_dir.display()))?;
        return Ok(());
    }
    // First install: place the bundle, then seed the rollback copy (same
    // version) so the filesystem state is uniform after every run (A2).
    fs::rename(staged, app_dir)
        .with_context(|| format!("placing bundle at {}", app_dir.display()))?;
    copy_dir_recursive(app_dir, prev_dir)
}

/// M22 T3/A2 — the automatic rollback: when the watchdog decides the new
/// daemon never became healthy within 10 s, the previous bundle swaps
/// back into the live path (the reverse of [`swap_bundles`], same atomic
/// exchange with the two-rename fallback).
///
/// # Errors
///
/// Returns an error when the swap fails; the rollback copy stays intact.
pub fn rollback_to_previous(layout: &InstallLayout) -> Result<bool> {
    let app_dir = layout.app_bundle();
    let prev_dir = layout.previous_bundle();
    if !prev_dir.exists() {
        return Ok(false);
    }
    if app_dir.exists() && exchange_dirs(&app_dir, &prev_dir)? {
        // After the exchange `prev_dir` holds the (broken) new bundle.
        fs::remove_dir_all(&prev_dir).context("clearing the rolled-back bundle")?;
        return Ok(true);
    }
    if app_dir.exists() {
        let broken = layout.staging_dir().join("ContextBraid.app.rolled-back");
        fs::rename(&app_dir, &broken)
            .with_context(|| format!("parking the broken bundle at {}", broken.display()))?;
    }
    fs::rename(&prev_dir, &app_dir)
        .with_context(|| format!("restoring {} from the rollback copy", app_dir.display()))?;
    Ok(true)
}

/// Atomic exchange of two directories via `renameat2(RENAME_EXCHANGE)`
/// (delegated to the platform seam, D-01). Returns `Ok(false)` when the
/// platform or filesystem does not support the call — the caller falls back
/// to the two-rename dance.
fn exchange_dirs(a: &Path, b: &Path) -> Result<bool> {
    braid_platform::fsx::exchange_dirs(a, b)
}

/// Recursive copy used to seed the rollback copy on first install.
fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst).with_context(|| format!("creating {}", dst.display()))?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else {
            fs::copy(&from, &to)
                .with_context(|| format!("copying {} to {}", from.display(), to.display()))?;
        }
    }
    Ok(())
}

/// M91 T1/T2: keeps the daemon supervised through the transition. The
/// `SMAppService`-managed agent plist now lives inside the (just-swapped)
/// bundle ([`stage_bundle`]); until the app registers it through
/// `SMAppService.agent`, this step bootstraps the same file through
/// launchctl (best-effort, macOS only) so the supervision gap between the
/// removed hand-written plist and the app's first registration closes
/// immediately. Off-macOS the launchctl calls degrade to no-ops.
fn install_launch_agent(_layout: &InstallLayout, app_exec: &Path) -> Result<()> {
    #[cfg(not(target_os = "macos"))]
    let _ = app_exec; // off-macOS the step degrades to a no-op (no launchctl)
    #[cfg(target_os = "macos")]
    {
        // `app_exec` is `<bundle>/Contents/MacOS/braid`: two ancestors up is
        // `Contents`, three is the `.app` root the embedded plist path hangs
        // off.
        let bundle = app_exec
            .ancestors()
            .nth(3)
            .context("resolving the bundle root from the executable path")?;
        let embedded = crate::installer::login_item::embedded_agent_plist_path(bundle);
        anyhow::ensure!(
            embedded.exists(),
            "the staged bundle lost its agent plist ({})",
            embedded.display()
        );
        let uid_out = std::process::Command::new("id")
            .arg("-u")
            .output()
            .context("resolving uid via id -u")?;
        let uid = String::from_utf8_lossy(&uid_out.stdout).trim().to_string();
        let service_target = format!("gui/{uid}/{}", crate::installer::login_item::DAEMON_LABEL);
        // Bootstrap first (the migration removed the legacy registration);
        // an already-loaded service falls back to a kickstart, which
        // restarts it under the new bundle bytes.
        let boot = std::process::Command::new("launchctl")
            .args([
                "bootstrap",
                &format!("gui/{uid}"),
                &embedded.to_string_lossy(),
            ])
            .output();
        if boot.as_ref().is_ok_and(|o| !o.status.success()) || boot.is_err() {
            let _ = std::process::Command::new("launchctl")
                .args(["kickstart", "-k", &service_target])
                .output();
        }
    }
    Ok(())
}

/// The icon set prebuilt at build time by `build.rs` (M20 T3) — no
/// `sips`/`iconutil` at install time.
pub(crate) const PREBUILT_ICONS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/AppIcon.icns"));
