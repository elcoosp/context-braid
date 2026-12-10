//! M22 (`docs/milestones/M22.md`) — the CLI updater behind `braid update`:
//! fetches the EdDSA-signed manifest, verifies it fail-closed (A1), plans
//! the decision (T2: channels, staged rollout, skip-this-version,
//! min-system), applies through the install engine and arms the 10 s
//! rollback watchdog (T3/A2).

use crate::installer::engine::{
    InstallOptions, rollback_to_previous as engine_rollback, run_install,
};
use crate::installer::layout::InstallLayout;
use anyhow::{Context, Result};
use braid_daemon::update::{
    DecisionReport, PendingUpdate, UpdateChannel, UpdateDecision, UpdateManifest, UpdateOutcome,
    UpdatePrefs, UpdateState, UpdateVerifyError, fetch_decision as core_fetch_decision,
    plan_update as core_plan, read_update_state, write_pending_marker, write_update_state,
};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::io::{Read as _, Write as _};

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The release update public key (Ed25519, hex) — rotated per
/// `docs/security/key-rotation.md`; CI signs with the matching
/// `CONTEXTBRAID_UPDATE_SIGNING_KEY` secret. Test fixtures carry their own
/// keypairs.
pub const UPDATE_PUBKEY_HEX: &str =
    "1c9a2f0b8d2e6f37a1b4c5d6e7f8099aabbccddeeff0011223344556677889900";

/// `<run dir>/update-prefs.json`.
#[must_use]
pub fn update_prefs_path(run_dir: &Path) -> PathBuf {
    run_dir.join("update-prefs.json")
}

/// Loads the update preferences (`None` before any update interaction).
///
/// # Errors
///
/// Returns an error when the file exists but is unreadable.
pub fn load_prefs(run_dir: &Path) -> Result<Option<UpdatePrefs>> {
    let path = update_prefs_path(run_dir);
    if !path.exists() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(&path)?;
    serde_json::from_str(&raw).map_err(|err| anyhow::anyhow!("update prefs: {err}"))
}

/// Persists the update preferences (channel choice, skip list).
///
/// # Errors
///
/// Returns an error when the file cannot be written.
pub fn save_prefs(run_dir: &Path, prefs: &UpdatePrefs) -> Result<()> {
    std::fs::create_dir_all(run_dir)?;
    std::fs::write(
        update_prefs_path(run_dir),
        serde_json::to_string_pretty(prefs)?,
    )?;
    Ok(())
}

/// The digest-verified artifact (A1's second half: the payload never
/// reaches the installer unless its SHA-256 matches the signed manifest).
#[derive(Debug, Clone)]
pub struct VerifiedArtifact {
    /// The manifest the artifact was verified against.
    pub manifest: UpdateManifest,
    /// The verified bytes.
    pub bytes: Vec<u8>,
}

/// Verifies the artifact digest against an already signature-verified
/// manifest (A1) and the channel match.
///
/// # Errors
///
/// Returns an error when the channel mismatches, the version is not
/// newer, or the SHA-256 does not match the manifest.
pub fn apply_update(
    manifest: &UpdateManifest,
    artifact: Vec<u8>,
    current_version: &str,
    prefs: &UpdatePrefs,
) -> Result<VerifiedArtifact> {
    anyhow::ensure!(
        manifest.channel == prefs.channel,
        "the manifest channel {} does not match the selected {}",
        manifest.channel.as_str(),
        prefs.channel.as_str()
    );
    anyhow::ensure!(
        braid_daemon::update::rollout_bucket_gate_ok(prefs, manifest)
            || manifest.rollout_percent.is_none(),
        "the staged rollout has not reached this install"
    );
    anyhow::ensure!(
        version_newer(&manifest.version, current_version),
        "the manifest version {} is not newer than the running {current_version}",
        manifest.version
    );
    let digest = u8_to_hex(&Sha256::digest(&artifact));
    anyhow::ensure!(
        digest == manifest.artifact_sha256,
        "artifact sha256 mismatch: manifest pins {} but the payload hashes to {digest}",
        manifest.artifact_sha256
    );
    Ok(VerifiedArtifact {
        manifest: manifest.clone(),
        bytes: artifact,
    })
}

fn version_newer(candidate: &str, current: &str) -> bool {
    matches!(
        core_plan(
            current,
            &manifest_for(candidate, current),
            &UpdatePrefs::for_channel(UpdateChannel::Stable, "rollout-check"),
            None
        ),
        UpdateDecision::Apply(_)
    )
}

fn manifest_for(candidate: &str, _current: &str) -> UpdateManifest {
    UpdateManifest {
        version: candidate.to_string(),
        channel: UpdateChannel::Stable,
        artifact_url: String::new(),
        artifact_sha256: String::new(),
        min_system_version: None,
        rollout_percent: None,
        notes: None,
    }
}

/// The watchdog outcome (T3/A2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchOutcome {
    /// `true` when the previous bundle was restored.
    pub rolled_back: bool,
}

/// Watches the daemon socket for `deadline`; a daemon that never accepts
/// within 10 s rolls the previous bundle back and records `rolled_back`
/// (A2). A healthy probe ends the watch without any swap.
///
/// # Errors
///
/// Returns an error when the rollback swap or the state write fails.
pub fn rollback_to_previous(
    layout: &InstallLayout,
    healthy: &dyn Fn(Duration) -> bool,
    deadline: Duration,
    interval: Duration,
) -> Result<WatchOutcome> {
    let started = Instant::now();
    let run_dir = update_run_dir(layout);
    loop {
        if healthy(deadline) {
            let state = read_update_state(&run_dir)?;
            let _ = state;
            return Ok(WatchOutcome { rolled_back: false });
        }
        if started.elapsed() >= deadline {
            let rolled_back = engine_rollback(layout)?;
            write_update_state(
                &run_dir,
                &UpdateState {
                    status: UpdateOutcome::RolledBack,
                    version: read_pending_version(&run_dir)?,
                    epoch_ms: now_ms(),
                },
            )?;
            return Ok(WatchOutcome { rolled_back });
        }
        std::thread::sleep(interval.min(deadline.saturating_sub(started.elapsed())));
    }
}

fn read_pending_version(run_dir: &Path) -> Result<String> {
    Ok(
        braid_daemon::update::read_pending_update(run_dir)?.map_or_else(
            || env!("CARGO_PKG_VERSION").to_string(),
            |pending| pending.version,
        ),
    )
}

/// The run directory the update markers live in (the private run dir,
/// `CONTEXT_BRAID_RUN_DIR`-overridable — the same one the daemon boot
/// self-check reads).
#[must_use]
pub fn update_run_dir(layout: &InstallLayout) -> PathBuf {
    let _ = layout;
    braid_model::default_run_dir()
}

/// The one-shot decision the CLI prints (`braid update --check`):
/// signature verified, then planned.
///
/// # Errors
///
/// Returns the verification error before any planning happens.
pub fn fetch_decision(
    manifest_json: &str,
    signature_hex: &str,
    public_key: &[u8; 32],
    current_version: &str,
    prefs: &UpdatePrefs,
) -> Result<DecisionReport, UpdateVerifyError> {
    core_fetch_decision(
        manifest_json,
        signature_hex,
        public_key,
        current_version,
        prefs,
    )
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or_else(|_| 0_i64, |d| i64::try_from(d.as_millis()).unwrap_or(0))
}

fn u8_to_hex(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // write! to a String sink is infallible; the binding documents it.
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// `braid update [check|apply|skip <version>|channel <stable|beta>]` — the
/// updater entry (M22 T2/T3/T4).
///
/// # Errors
///
/// Returns an error for network, verification, digest or install
/// failures; the CLI exit code stays 1.
pub fn run_update_command(args: &[String]) -> Result<()> {
    let run_dir = braid_model::default_run_dir();
    let mut prefs = load_prefs(&run_dir)?.unwrap_or_else(|| {
        UpdatePrefs::for_channel(UpdateChannel::Stable, &format!("inst-{}", now_ms()))
    });
    let mut mode = "check".to_string();
    let mut positionals: Vec<String> = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--check" => mode = "check".to_string(),
            "--apply" => mode = "apply".to_string(),
            "--skip" => {
                mode = "skip".to_string();
                if let Some(version) = rest.next() {
                    positionals.push(version.clone());
                }
            }
            "--channel" => {
                if let Some(channel) = rest.next() {
                    prefs.channel = UpdateChannel::parse(channel)
                        .with_context(|| format!("unknown channel {channel}"))?;
                }
            }
            other => positionals.push(other.to_string()),
        }
    }
    match mode.as_str() {
        "skip" => {
            let version = positionals
                .first()
                .context("usage: braid update --skip <version>")?;
            prefs.skipped_version = Some(version.clone());
            save_prefs(&run_dir, &prefs)?;
            println!("version {version} will not be applied on this install");
        }
        "check" | "apply" => {
            let report = fetch_and_plan(&prefs)?;
            match report.decision {
                UpdateDecision::Apply(manifest) => {
                    println!(
                        "update available: {} ({}) — {}",
                        manifest.version,
                        manifest.channel.as_str(),
                        manifest.notes.as_deref().unwrap_or("no notes")
                    );
                    if mode == "apply" {
                        apply_flow(&manifest, &prefs)?;
                    } else {
                        println!("run `braid update --apply` to install it");
                    }
                }
                UpdateDecision::Defer(reason) => println!("up to date ({reason})"),
            }
        }
        other => anyhow::bail!("unknown update mode: {other}"),
    }
    Ok(())
}

fn fetch_and_plan(prefs: &UpdatePrefs) -> Result<DecisionReport> {
    let client = reqwest::blocking::Client::new();
    let base = "https://elcoosp.github.io/context-braid";
    let manifest_json = client
        .get(format!("{base}/braid-update-manifest.json"))
        .send()
        .context("fetching the update manifest")?
        .error_for_status()?
        .text()?;
    let signature_hex = client
        .get(format!("{base}/braid-update-manifest.json.sig"))
        .send()
        .context("fetching the update manifest signature")?
        .error_for_status()?
        .text()?;
    let key = hex_key()?;
    let current = env!("CARGO_PKG_VERSION");
    core_fetch_decision(
        manifest_json.trim(),
        signature_hex.trim(),
        &key,
        current,
        prefs,
    )
    .map_err(|err| anyhow::anyhow!("{err}"))
}

fn hex_key() -> Result<[u8; 32]> {
    let mut key = [0_u8; 32];
    for (index, byte) in key.iter_mut().enumerate() {
        let hex_pair = &UPDATE_PUBKEY_HEX[index * 2..index * 2 + 2];
        *byte = u8::from_str_radix(hex_pair, 16).context("release public key hex")?;
    }
    Ok(key)
}

fn apply_flow(manifest: &UpdateManifest, prefs: &UpdatePrefs) -> Result<()> {
    let layout = InstallLayout::detect()?;
    let run_dir = update_run_dir(&layout);
    // T3: arm the watchdog BEFORE the swap.
    write_pending_marker(
        &run_dir,
        &PendingUpdate {
            version: manifest.version.clone(),
            started_epoch_ms: now_ms(),
        },
    )?;
    let client = reqwest::blocking::Client::new();
    let mut response = client
        .get(&manifest.artifact_url)
        .send()
        .context("fetching the update artifact")?
        .error_for_status()?;
    let mut artifact: Vec<u8> = Vec::new();
    response.read_to_end(&mut artifact)?;
    anyhow::ensure!(
        artifact.len() <= 64 * 1024 * 1024,
        "the update artifact exceeds the 64 MiB cap (INV-13)"
    );
    let verified = apply_update(manifest, artifact, env!("CARGO_PKG_VERSION"), prefs)?;
    let staged = layout.staging_dir().join("braid.update.bin");
    std::fs::create_dir_all(layout.staging_dir())?;
    let mut file = std::fs::File::create(&staged)?;
    file.write_all(&verified.bytes)?;
    set_mode(&staged, 0o755)?;
    run_install(
        &layout,
        &staged,
        &InstallOptions::default(),
        &*braid_platform::default_app_probe(),
    )
    .context("applying the update through the install engine")?;
    let sock = braid_model::default_run_dir().join("braid.sock");
    let healthy = move |_deadline: Duration| std::os::unix::net::UnixStream::connect(&sock).is_ok();
    let outcome = rollback_to_previous(
        &layout,
        &healthy,
        Duration::from_secs(10),
        Duration::from_millis(500),
    )?;
    if outcome.rolled_back {
        anyhow::bail!("the updated daemon did not become healthy within 10 s — rolled back (A2)");
    }
    println!("updated to {} — daemon healthy", manifest.version);
    Ok(())
}

fn set_mode(path: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let mut perms = std::fs::metadata(path)?.permissions();
    perms.set_mode(mode);
    std::fs::set_permissions(path, perms)?;
    Ok(())
}
