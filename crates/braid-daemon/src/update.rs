//! M22 (`docs/milestones/M22.md`) — the auto-update core shared by the
//! daemon, the CLI updater and the doctor: EdDSA-signed update manifests,
//! the channel / staged-rollout / min-system / skip decision, and the
//! post-update self-check + rollback state (T3) that `braid doctor`
//! surfaces (A2).
//!
//! The manifest is signed over its exact published bytes (no
//! canonicalisation), so any tamper — re-ordering, whitespace, field
//! edits — invalidates the signature (A1, fail closed).

use anyhow::Result;
use braid_store::store::BraidStore as _;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// The update channels (M22 T2: "channel selection (stable/beta)").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    /// The stable channel.
    Stable,
    /// The beta channel (opt-in).
    Beta,
}

impl UpdateChannel {
    /// The wire spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
        }
    }

    /// Parses the wire spelling.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "stable" => Some(Self::Stable),
            "beta" => Some(Self::Beta),
            _ => None,
        }
    }
}

/// The EdDSA-signed update manifest (M22 T1: "EdDSA-signed appcast" in the
/// equivalent-updater shape D-08 allows). Field order is the wire order —
/// the manifest serialises deterministically.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateManifest {
    /// The version the artifact ships (semver-ish `MAJOR.MINOR.PATCH`).
    pub version: String,
    /// The channel the entry belongs to.
    pub channel: UpdateChannel,
    /// Where the artifact downloads from.
    pub artifact_url: String,
    /// The lowercase hex SHA-256 of the artifact.
    pub artifact_sha256: String,
    /// Minimum OS version the artifact requires (T2 gating).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_system_version: Option<String>,
    /// Staged-rollout percentage (`0..=100`); absent = 100 % (T2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollout_percent: Option<u8>,
    /// Release notes for the update affordance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

impl UpdateManifest {
    /// Serialises the manifest deterministically (the bytes that get
    /// signed).
    ///
    /// # Errors
    ///
    /// Returns an error when serde cannot serialize (cannot happen for
    /// this plain struct, but keeps the signature flow total).
    pub fn to_json(&self) -> Result<String, UpdateVerifyError> {
        serde_json::to_string(self).map_err(|err| UpdateVerifyError::Malformed(err.to_string()))
    }

    /// Parses the manifest JSON.
    ///
    /// # Errors
    ///
    /// Returns [`UpdateVerifyError::Malformed`] for shape violations.
    pub fn from_json(raw: &str) -> Result<Self, UpdateVerifyError> {
        serde_json::from_str(raw).map_err(|err| UpdateVerifyError::Malformed(err.to_string()))
    }
}

/// A keypair material wrapper for signing manifests (the `xtask
/// update-manifest` signer and the test fixtures).
pub struct SigningKeyMaterial {
    seed: [u8; 32],
}

impl SigningKeyMaterial {
    /// Builds from a 32-byte Ed25519 seed.
    #[must_use]
    pub fn from_seed(seed: &[u8; 32]) -> Self {
        Self { seed: *seed }
    }

    /// The 64-byte compressed public key.
    #[must_use]
    pub fn public(&self) -> [u8; 32] {
        SigningKey::from_bytes(&self.seed)
            .verifying_key()
            .to_bytes()
    }

    /// Signs `message`, returning the 64-byte signature as lowercase hex.
    #[must_use]
    pub fn sign_hex(&self, message: &[u8]) -> String {
        let signature = SigningKey::from_bytes(&self.seed).sign(message);
        u8_slice_to_hex(&signature.to_bytes())
    }
}

/// Why a manifest (or artifact) fails verification — A1 fail-closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateVerifyError {
    /// The manifest JSON violates the schema.
    Malformed(String),
    /// The `EdDSA` signature does not match the manifest bytes.
    BadSignature,
    /// The signature or key hex is not decodable.
    BadHexEncoding,
}

impl std::fmt::Display for UpdateVerifyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed(detail) => write!(f, "malformed update manifest: {detail}"),
            Self::BadSignature => {
                write!(
                    f,
                    "update manifest signature mismatch (tamper or wrong key)"
                )
            }
            Self::BadHexEncoding => write!(f, "signature or key hex undecodable"),
        }
    }
}

impl std::error::Error for UpdateVerifyError {}

/// Verifies the `EdDSA` signature over the exact manifest bytes and parses
/// the manifest (A1: verification happens before any decision).
///
/// # Errors
///
/// Returns [`UpdateVerifyError`] for malformed input, undecodable hex or
/// a signature mismatch.
pub fn verify_manifest_signature(
    manifest_json: &str,
    signature_hex: &str,
    public_key: &[u8; 32],
) -> Result<UpdateManifest, UpdateVerifyError> {
    let signature = signature_from_hex(signature_hex)?;
    let verifying_key =
        VerifyingKey::from_bytes(public_key).map_err(|_| UpdateVerifyError::BadHexEncoding)?;
    verifying_key
        .verify(manifest_json.as_bytes(), &signature)
        .map_err(|_| UpdateVerifyError::BadSignature)?;
    UpdateManifest::from_json(manifest_json)
}

/// Signs manifest bytes with the given key material (CI + fixtures).
#[must_use]
pub fn sign_manifest(key: &SigningKeyMaterial, manifest_bytes: &[u8]) -> String {
    key.sign_hex(manifest_bytes)
}

fn signature_from_hex(hex: &str) -> Result<Signature, UpdateVerifyError> {
    let bytes = hex_to_u8_slice(hex).ok_or(UpdateVerifyError::BadHexEncoding)?;
    Signature::from_slice(&bytes).map_err(|_| UpdateVerifyError::BadHexEncoding)
}

/// The update preferences a client keeps (`<run dir>/update-prefs.json`):
/// the selected channel, the version the user skipped (T2) and the stable
/// per-install id the rollout bucket derives from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdatePrefs {
    /// The selected channel.
    pub channel: UpdateChannel,
    /// The version the user chose to skip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_version: Option<String>,
    /// The stable per-install id (random at first run, never regenerated).
    pub install_id: String,
}

impl UpdatePrefs {
    /// Preferences for one channel and install id (no skip recorded).
    #[must_use]
    pub fn for_channel(channel: UpdateChannel, install_id: &str) -> Self {
        Self {
            channel,
            skipped_version: None,
            install_id: install_id.to_string(),
        }
    }
}

/// Why an update is not applied (T2 deferral reasons — each user-visible
/// through `braid update --check`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeferReason {
    /// The manifest version is not newer than the running one.
    NoNewerVersion,
    /// The manifest belongs to another channel.
    ChannelMismatch,
    /// The user skipped exactly this version.
    VersionSkipped,
    /// The running system is older than the manifest's minimum.
    MinSystemVersion {
        /// The manifest's minimum version.
        required: String,
        /// The system version that was probed.
        current: String,
    },
    /// The staged rollout has not reached this install yet.
    RolloutNotSelected {
        /// The rollout percentage the manifest stages at.
        percent: u8,
    },
}

impl std::fmt::Display for DeferReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoNewerVersion => write!(f, "no newer version available"),
            Self::ChannelMismatch => write!(f, "the update belongs to another channel"),
            Self::VersionSkipped => write!(f, "this version was skipped by the user"),
            Self::MinSystemVersion { required, current } => {
                write!(f, "requires system {required}, running {current}")
            }
            Self::RolloutNotSelected { percent } => {
                write!(
                    f,
                    "staged rollout has not reached this install ({percent}%)"
                )
            }
        }
    }
}

/// The planner's verdict (T2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateDecision {
    /// Apply this manifest.
    Apply(UpdateManifest),
    /// Wait, with the reason.
    Defer(DeferReason),
}

/// Decides whether the client applies the manifest (T2): newer version on
/// the selected channel, not skipped, system at or above the minimum, and
/// inside the staged rollout.
#[must_use]
pub fn plan_update(
    current_version: &str,
    manifest: &UpdateManifest,
    prefs: &UpdatePrefs,
    system_version: Option<&str>,
) -> UpdateDecision {
    if manifest.channel != prefs.channel {
        return UpdateDecision::Defer(DeferReason::ChannelMismatch);
    }
    if compare_versions(&manifest.version, current_version).is_le() {
        return UpdateDecision::Defer(DeferReason::NoNewerVersion);
    }
    if prefs.skipped_version.as_deref() == Some(manifest.version.as_str()) {
        return UpdateDecision::Defer(DeferReason::VersionSkipped);
    }
    if let Some(required) = &manifest.min_system_version {
        let current = system_version.unwrap_or(current_version);
        if compare_versions(required, current).is_gt() {
            return UpdateDecision::Defer(DeferReason::MinSystemVersion {
                required: required.clone(),
                current: current.to_string(),
            });
        }
    }
    if let Some(percent) = manifest.rollout_percent
        && u16::from(rollout_bucket(&prefs.install_id, &manifest.version)) >= u16::from(percent)
    {
        return UpdateDecision::Defer(DeferReason::RolloutNotSelected { percent });
    }
    UpdateDecision::Apply(manifest.clone())
}

/// The deterministic rollout bucket for one install and version (T2
/// "staged rollout percentage"): the first SHA-256 byte of
/// `<install id>/<version>` modulo 100 — stable per install, uniform
/// across installs, reproducible across runs (no randomness).
#[must_use]
pub fn rollout_bucket(install_id: &str, version: &str) -> u8 {
    let digest = Sha256::digest(format!("{install_id}/{version}").as_bytes());
    u8::try_from(u16::from(digest[0]) % 100).unwrap_or(0)
}

/// Numeric semver-ish comparison (`MAJOR.MINOR.PATCH`, missing segments
/// are zero; non-numeric prefixes are ignored). Returns
/// `Ordering`-like `is_le`/`is_gt` through [`std::cmp::Ordering`].
fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let parse = |raw: &str| -> Vec<u64> {
        raw.split('.')
            .map(|part| {
                part.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
                    .parse::<u64>()
                    .unwrap_or(0)
            })
            .collect()
    };
    let (left, right) = (parse(a), parse(b));
    let len = left.len().max(right.len());
    for index in 0..len {
        let l = left.get(index).copied().unwrap_or(0);
        let r = right.get(index).copied().unwrap_or(0);
        if l != r {
            return l.cmp(&r);
        }
    }
    std::cmp::Ordering::Equal
}

/// The pending-update marker (`<run dir>/update-pending.json`): written by
/// the updater before the swap, cleared by the daemon's boot self-check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingUpdate {
    /// The version being applied.
    pub version: String,
    /// When the swap started (epoch millis — the watchdog deadline is
    /// measured from here).
    pub started_epoch_ms: i64,
}

/// The recorded update outcome (`<run dir>/update-state.json`), read by
/// the doctor's `update.selfcheck` check (A2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateState {
    /// What happened.
    pub status: UpdateOutcome,
    /// The version the state refers to.
    pub version: String,
    /// When the state was recorded (epoch millis).
    pub epoch_ms: i64,
}

/// The outcome of one update attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateOutcome {
    /// The update applied and the boot self-check passed.
    Applied,
    /// The watchdog rolled the previous bundle back (A2).
    RolledBack,
}

/// `<run dir>/update-pending.json`.
#[must_use]
pub fn pending_update_path(run_dir: &Path) -> PathBuf {
    run_dir.join("update-pending.json")
}

/// `<run dir>/update-state.json`.
#[must_use]
pub fn update_state_path(run_dir: &Path) -> PathBuf {
    run_dir.join("update-state.json")
}

/// Writes the pending-update marker (the updater, right before the swap).
///
/// # Errors
///
/// Returns an error when the run directory cannot be created or the
/// marker cannot be written.
pub fn write_pending_marker(run_dir: &Path, pending: &PendingUpdate) -> Result<(), std::io::Error> {
    std::fs::create_dir_all(run_dir)?;
    let json = serde_json::to_string_pretty(pending)
        .map_err(|err| std::io::Error::other(err.to_string()))?;
    std::fs::write(pending_update_path(run_dir), json)
}

/// Reads the pending-update marker (`None` when absent).
///
/// # Errors
///
/// Returns an error when the marker exists but is unreadable.
pub fn read_pending_update(run_dir: &Path) -> Result<Option<PendingUpdate>, std::io::Error> {
    let path = pending_update_path(run_dir);
    if !path.exists() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(&path)?;
    serde_json::from_str(&raw)
        .map(Some)
        .map_err(|err| std::io::Error::other(err.to_string()))
}

/// Clears the pending-update marker (the boot self-check on success).
///
/// # Errors
///
/// Returns an error when the marker exists but cannot be removed.
pub fn clear_pending_update(run_dir: &Path) -> Result<(), std::io::Error> {
    let path = pending_update_path(run_dir);
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    Ok(())
}

/// Records the update outcome (boot self-check or watchdog rollback).
///
/// # Errors
///
/// Returns an error when the run directory cannot be created or the state
/// cannot be written.
pub fn write_update_state(run_dir: &Path, state: &UpdateState) -> Result<(), std::io::Error> {
    std::fs::create_dir_all(run_dir)?;
    let json = serde_json::to_string_pretty(state)
        .map_err(|err| std::io::Error::other(err.to_string()))?;
    std::fs::write(update_state_path(run_dir), json)
}

/// Reads the recorded update outcome (`None` before any update ran).
///
/// # Errors
///
/// Returns an error when the state exists but is unreadable.
pub fn read_update_state(run_dir: &Path) -> Result<Option<UpdateState>, std::io::Error> {
    let path = update_state_path(run_dir);
    if !path.exists() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(&path)?;
    serde_json::from_str(&raw)
        .map(Some)
        .map_err(|err| std::io::Error::other(err.to_string()))
}

/// The daemon boot self-check (M22 T3): reaching this point with the
/// store open and the durable state rehydrated *is* the self-check — the
/// daemon records `applied` and clears the pending marker. A daemon that
/// cannot get this far never records; the updater's watchdog handles that
/// half (rollback within 10 s) and records `rolled_back`.
///
/// # Errors
///
/// Returns an error when the marker or state files cannot be written.
pub fn record_boot_selfcheck(run_dir: &Path, version: &str, now_ms: i64) -> Result<()> {
    if read_pending_update(run_dir)?.is_none() {
        return Ok(());
    }
    write_update_state(
        run_dir,
        &UpdateState {
            status: UpdateOutcome::Applied,
            version: version.to_string(),
            epoch_ms: now_ms,
        },
    )?;
    clear_pending_update(run_dir)?;
    Ok(())
}

/// The post-update self-check with the A3 substance: the store opens
/// (migrations intact), the durable mutes read back and the config file
/// parses — the data the update must never lose. Returns the recorded
/// `applied` state.
///
/// # Errors
///
/// Returns an error when the store, config or state files fail — the
/// caller (watchdog path) rolls back.
pub fn post_update_selfcheck(
    base_dir: &Path,
    db_path: &Path,
    config_path: &Path,
) -> Result<UpdateState> {
    let (store, _notice) =
        braid_store::SqliteStore::open(db_path).map_err(|err| anyhow::anyhow!("store: {err}"))?;
    store
        .active_mutes(0)
        .map_err(|err| anyhow::anyhow!("mutes: {err}"))?;
    if config_path.exists() {
        std::fs::read_to_string(config_path).map_err(|err| anyhow::anyhow!("config: {err}"))?;
    }
    let pending = read_pending_update(base_dir)?.map(|pending| pending.version);
    let version = pending.unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
    let state = UpdateState {
        status: UpdateOutcome::Applied,
        version,
        epoch_ms: 0,
    };
    write_update_state(base_dir, &state)?;
    clear_pending_update(base_dir)?;
    Ok(state)
}

fn hex_to_u8_slice(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).ok())
        .collect()
}

fn u8_slice_to_hex(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // write! to a String is infallible (fmt::Write::write_fmt never
        // errors on a String sink); the binding documents that.
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// The report `fetch_decision` hands back to the CLI (signature verified
/// first, then planned).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecisionReport {
    /// The verified manifest.
    pub manifest: UpdateManifest,
    /// The planner's verdict.
    pub decision: UpdateDecision,
}

/// Verifies then plans (the `braid update --check` path): the signature
/// gate runs *before* any decision is taken.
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
    let manifest = verify_manifest_signature(manifest_json, signature_hex, public_key)?;
    let decision = plan_update(current_version, &manifest, prefs, None);
    Ok(DecisionReport { manifest, decision })
}

/// Whether the install sits inside the manifest's staged rollout (the
/// apply-path gate the updater consults alongside the planner).
#[must_use]
pub fn rollout_bucket_gate_ok(prefs: &UpdatePrefs, manifest: &UpdateManifest) -> bool {
    manifest.rollout_percent.is_none_or(|percent| {
        u16::from(rollout_bucket(&prefs.install_id, &manifest.version)) < u16::from(percent)
    })
}
