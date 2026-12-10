//! M22 T1 (`docs/milestones/M22.md`) — the CI appcast signer: builds the
//! deterministic update manifest from the built artifact and signs it
//! with the EdDSA seed from the `CONTEXTBRAID_UPDATE_SIGNING_KEY`
//! environment variable (never printed, never logged).

use anyhow::{Context, Result};
use braid_daemon::update::{SigningKeyMaterial, UpdateChannel, UpdateManifest, sign_manifest};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The CLI entry: `update-manifest --version V --channel stable
/// --artifact <path> [--url U] [--rollout N] [--min-system M] --out <dir>`.
///
/// # Errors
///
/// Returns an error for missing arguments, an unreadable artifact or a
/// missing/short signing seed.
pub fn run_update_manifest_cli(args: &[String]) -> Result<()> {
    let mut version: Option<String> = None;
    let mut channel = UpdateChannel::Stable;
    let mut artifact: Option<PathBuf> = None;
    let mut url: Option<String> = None;
    let mut rollout: Option<u8> = None;
    let mut min_system: Option<String> = None;
    let mut out: Option<PathBuf> = None;
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        match flag.as_str() {
            "--version" => version = Some(rest.next().context("--version needs a value")?.clone()),
            "--channel" => {
                channel = UpdateChannel::parse(rest.next().context("--channel needs a value")?)
                    .context("unknown channel")?;
            }
            "--artifact" => {
                artifact = Some(PathBuf::from(
                    rest.next().context("--artifact needs a path")?,
                ))
            }
            "--url" => url = Some(rest.next().context("--url needs a value")?.clone()),
            "--rollout" => {
                rollout = Some(
                    rest.next()
                        .context("--rollout needs a value")?
                        .parse::<u8>()
                        .context("rollout percent")?,
                )
            }
            "--min-system" => {
                min_system = Some(rest.next().context("--min-system needs a value")?.clone())
            }
            "--out" => out = Some(PathBuf::from(rest.next().context("--out needs a dir")?)),
            other => anyhow::bail!("unknown update-manifest flag: {other}"),
        }
    }
    let version =
        version.context("usage: update-manifest --version <v> --artifact <path> --out <dir>")?;
    let artifact =
        artifact.context("usage: update-manifest --version <v> --artifact <path> --out <dir>")?;
    let out = out.context("usage: update-manifest --version <v> --artifact <path> --out <dir>")?;
    let bytes = std::fs::read(&artifact)
        .with_context(|| format!("reading the artifact {}", artifact.display()))?;
    let digest = u8_to_hex(&Sha256::digest(&bytes));
    let manifest = UpdateManifest {
        version,
        channel,
        artifact_url: url.unwrap_or_else(|| {
            "https://github.com/elcoosp/context-braid/releases/latest/download/braid-macos-universal".to_string()
        }),
        artifact_sha256: digest,
        min_system_version: min_system,
        rollout_percent: rollout,
        notes: None,
    };
    let json = manifest.to_json()?;
    let seed_hex = std::env::var("CONTEXTBRAID_UPDATE_SIGNING_KEY")
        .context("CONTEXTBRAID_UPDATE_SIGNING_KEY (the EdDSA seed hex) must be set")?;
    anyhow::ensure!(
        seed_hex.len() == 64,
        "the signing seed must be 64 hex chars"
    );
    let mut seed = [0_u8; 32];
    for (index, byte) in seed.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&seed_hex[index * 2..index * 2 + 2], 16).context("seed hex")?;
    }
    let key = SigningKeyMaterial::from_seed(&seed);
    let signature = sign_manifest(&key, json.as_bytes());
    std::fs::create_dir_all(&out)?;
    let json_path = out.join("braid-update-manifest.json");
    let sig_path = out.join("braid-update-manifest.json.sig");
    std::fs::write(&json_path, &json)?;
    std::fs::write(&sig_path, &signature)?;
    println!(
        "signed manifest {} (sig {}) — publish both as release assets / Pages files",
        json_path.display(),
        sig_path.display()
    );
    Ok(())
}

fn u8_to_hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>()
}

#[allow(dead_code)]
fn unused(_: &Path) {}
