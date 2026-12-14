//! M204 (`docs/milestones/M204.md`) — the `braid registry` surface:
//! verify a published index (offline, fail-closed), plan updates against
//! the installed packs (T2/T3) and fetch the static index document (T1).
//!
//! > **T1.** Static, signed index hosted on GitHub Pages/CDN (no
//! > tracking, no per-user requests beyond file fetches), Ed25519
//! > signatures, transparency log, rollback protection, kill-switch
//! > list.
//! > **T2.** Adapter packs are data-only by default and auto-updatable;
//! > plugins with code require explicit user approval per version.
//! > **T3.** In-app browse/install/update/remove with permission diff;
//! > offline-safe.
//!
//! The A2 egress posture lives in [`build_index_request`]: the fetch is
//! a bare GET of the operator's URL — no query parameters, no cookies,
//! no install id, nothing user-derived — so the registry host cannot
//! fingerprint the client from the request, and nothing is fetched at
//! all unless the user runs `braid registry fetch`.

use crate::cli_args::RegistryCommand;
use anyhow::{Context, Result, anyhow};
use braid_model::registry::{
    InstalledPack, RegistryState, UpdateAction, UpdateActionKind, VerifiedIndex, verify_index,
};
use std::collections::BTreeSet;
use std::io::Write as _;
use std::path::Path;

/// Decodes the 64-hex publisher key into a verifying key.
///
/// # Errors
///
/// An error when the hex is malformed or the bytes are not a valid
/// Ed25519 verifying key.
pub fn publisher_key(hex: &str) -> Result<ed25519_dalek::VerifyingKey> {
    let raw = braid_model::plugins::hex_decode(hex)
        .ok_or_else(|| anyhow!("--key must be 64 hex chars (an Ed25519 verifying key)"))?;
    let bytes: [u8; 32] = raw
        .try_into()
        .map_err(|_| anyhow!("--key must decode to exactly 32 bytes"))?;
    ed25519_dalek::VerifyingKey::from_bytes(&bytes)
        .map_err(|err| anyhow!("--key is not a valid Ed25519 verifying key: {err}"))
}

/// Loads the client's accepted state (epoch + chain head) from disk.
///
/// # Errors
///
/// An unreadable file or a state document that does not parse.
pub fn load_state(path: &Path) -> Result<RegistryState> {
    let text = std::fs::read_to_string(path)
        .map_err(|err| anyhow!("reading {}: {err}", path.display()))?;
    serde_json::from_str(&text)
        .map_err(|err| anyhow!("{} is not a state document: {err}", path.display()))
}

/// Verifies an index document file against the publisher key and the
/// optional accepted state (T1: fail closed on every check). Returns the
/// verified index for the renderer and the tests.
///
/// # Errors
///
/// Any [`braid_model::registry::RegistryError`] wrapped with context.
pub fn verify_index_file(
    path: &Path,
    key: &ed25519_dalek::VerifyingKey,
    state: Option<&RegistryState>,
) -> Result<VerifiedIndex> {
    let bytes = std::fs::read_to_string(path)
        .map_err(|err| anyhow!("reading {}: {err}", path.display()))?;
    let trusted = state.cloned().unwrap_or_default();
    verify_index(&bytes, key, &trusted)
        .map_err(|err| anyhow!("the registry index failed verification: {err}"))
}

/// Loads the installed-packs document (a JSON list of id/kind/version/
/// permissions records).
///
/// # Errors
///
/// An unreadable file or a document that does not parse.
pub fn load_installed(path: &Path) -> Result<Vec<InstalledPack>> {
    let text = std::fs::read_to_string(path)
        .map_err(|err| anyhow!("reading {}: {err}", path.display()))?;
    serde_json::from_str(&text).map_err(|err| {
        anyhow!(
            "{} is not an installed-packs document: {err}",
            path.display()
        )
    })
}

/// Plans updates for a verified index against the installed packs (T2:
/// adapters auto-apply, plugins need the per-version approval; T3: the
/// permission diff rides every approval action).
///
/// # Errors
///
/// Verification failure or an unreadable input file.
pub fn plan_index(
    path: &Path,
    key: &ed25519_dalek::VerifyingKey,
    state: Option<&RegistryState>,
    installed: &[InstalledPack],
    approvals: &BTreeSet<String>,
) -> Result<Vec<UpdateAction>> {
    let verified = verify_index_file(path, key, state)?;
    Ok(braid_model::registry::plan_updates(
        &verified, installed, approvals,
    ))
}

/// Builds the A2 bare-GET index request: no query parameters, no extra
/// headers, no cookies, no user-derived data — the exact URL the
/// operator configured, nothing else.
///
/// # Errors
///
/// A URL reqwest cannot parse.
pub fn build_index_request(
    client: &reqwest::blocking::Client,
    url: &str,
) -> reqwest::Result<reqwest::blocking::Request> {
    client.get(url.to_string()).build()
}

/// Renders one planned action for the human report.
fn render_action(action: &UpdateAction) -> String {
    let from = action.from_version.as_deref().unwrap_or("-");
    let to = action.to_version.as_deref().unwrap_or("-");
    match action.kind {
        UpdateActionKind::Kill => format!(
            "remove {} (installed {}): {}",
            action.id, from, action.reason
        ),
        UpdateActionKind::Apply => format!("update {} {from} -> {to}", action.id),
        UpdateActionKind::NeedsApproval => {
            let diff_note = if action.diff.added.is_empty() && action.diff.removed.is_empty() {
                String::new()
            } else {
                format!(
                    " (permissions +{:?} -{:?})",
                    action.diff.added, action.diff.removed
                )
            };
            format!("approve {} {from} -> {to}{diff_note}", action.id)
        }
    }
}

/// The `braid registry` entry point.
///
/// # Errors
///
/// Verification failures, unreadable inputs, fetch failures and write
/// failures — surfaced with context (the M15 convention).
pub fn dispatch(command: RegistryCommand) -> Result<()> {
    match command {
        RegistryCommand::Verify {
            file,
            key,
            state,
            json,
        } => {
            let key = publisher_key(&key)?;
            let accepted = state.as_deref().map(load_state).transpose()?;
            let verified = verify_index_file(&file, &key, accepted.as_ref())?;
            if json {
                let payload = serde_json::json!({
                    "epoch": verified.index.epoch,
                    "digest": verified.digest,
                    "entries": verified.index.entries,
                    "revoked": verified.index.revoked,
                });
                println!("{payload}");
            } else {
                println!(
                    "verified: epoch {} (digest {})",
                    verified.index.epoch, verified.digest
                );
                for entry in &verified.index.entries {
                    println!(
                        "  {} {} v{} ({}, {} permissions)",
                        entry.id,
                        entry.kind,
                        entry.version,
                        if entry.data_only { "data-only" } else { "code" },
                        entry.permissions.len()
                    );
                }
                for revocation in &verified.index.revoked {
                    println!("  revoked {}: {}", revocation.id, revocation.reason);
                }
            }
            Ok(())
        }
        RegistryCommand::Plan {
            file,
            key,
            installed,
            approve,
            json,
        } => {
            let key = publisher_key(&key)?;
            let installed_packs = installed.as_deref().map(load_installed).transpose()?;
            let approvals: BTreeSet<String> = approve.into_iter().collect();
            let plan = plan_index(
                &file,
                &key,
                None,
                installed_packs.as_deref().unwrap_or(&[]),
                &approvals,
            )?;
            if json {
                println!("{}", serde_json::to_string(&plan)?);
            } else if plan.is_empty() {
                println!("up to date: no actions planned");
            } else {
                for action in &plan {
                    println!("{}", render_action(action));
                }
            }
            Ok(())
        }
        RegistryCommand::Fetch { url, out } => {
            let client = reqwest::blocking::Client::new();
            let request = build_index_request(&client, &url)
                .map_err(|err| anyhow!("the registry URL is not usable: {err}"))?;
            let response = client.execute(request)?;
            let body = response
                .error_for_status()
                .with_context(|| format!("the registry at {url} did not serve the index"))?;
            let bytes = body
                .bytes()
                .with_context(|| format!("reading the index body from {url}"))?;
            if bytes.len() > braid_model::registry::MAX_INDEX_BYTES {
                return Err(anyhow!(
                    "the served index exceeds the {}-byte bound",
                    braid_model::registry::MAX_INDEX_BYTES
                ));
            }
            let mut file = std::fs::File::create(&out)
                .map_err(|err| anyhow!("creating {}: {err}", out.display()))?;
            file.write_all(&bytes)
                .map_err(|err| anyhow!("writing {}: {err}", out.display()))?;
            println!("wrote {} bytes to {}", bytes.len(), out.display());
            Ok(())
        }
    }
}
