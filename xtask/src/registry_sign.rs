//! M204 T1 (`docs/milestones/M204.md`) — the registry publisher: builds
//! the static, signed index from the pack-entry documents and signs it
//! with the `EdDSA` seed from the
//! `CONTEXTBRAID_REGISTRY_SIGNING_KEY` environment variable (never
//! printed, never logged — the M22 signer convention).
//!
//! > **T1.** Static, signed index hosted on GitHub Pages/CDN (no
//! > tracking, no per-user requests beyond file fetches), Ed25519
//! > signatures, transparency log, rollback protection, kill-switch
//! > list.
//!
//! The index is deterministic for a given input set: entries and
//! revocations are sorted by id, so republishing the same pack set
//! produces byte-identical canonical bytes. The tool prints the index
//! digest — the transparency-log head the next signing run passes as
//! `--prev` (T1 chain). The published document is exactly what the
//! static host serves; clients verify it with `braid registry verify`.

use anyhow::{Context, Result};
use braid_model::registry::{RegistryIndex, Revocation, index_digest};
use std::path::PathBuf;

/// Parses one `--revoke id=reason` flag (the kill-switch list, T1).
fn parse_revocation(raw: &str) -> Result<Revocation> {
    let (id, reason) = raw
        .split_once('=')
        .ok_or_else(|| anyhow::anyhow!("--revoke expects id=reason, got {raw:?}"))?;
    Ok(Revocation {
        id: id.to_string(),
        reason: reason.to_string(),
    })
}

/// Loads every `*.entry.json` in `dir` as a registry entry, sorted by id
/// (the deterministic publishing order).
///
/// # Errors
///
/// An unreadable directory, an unreadable entry file or an entry that
/// does not parse.
fn load_entries(dir: &std::path::Path) -> Result<Vec<braid_model::registry::RegistryEntry>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry
            .with_context(|| format!("reading {}", dir.display()))?
            .path();
        if path.extension().is_some_and(|ext| ext == "json") {
            files.push(path);
        }
    }
    files.sort();
    files
        .iter()
        .map(|path| {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?;
            serde_json::from_str(&text)
                .with_context(|| format!("{} is not a registry entry document", path.display()))
        })
        .collect()
}

/// Builds, signs and writes the index document (the tool's core; the
/// seed is passed explicitly so the tests never touch the environment).
///
/// # Errors
///
/// An unreadable entry set, a malformed seed or a write failure.
fn build_and_write(
    entries_dir: &std::path::Path,
    out: &std::path::Path,
    epoch: u64,
    prev: Option<String>,
    revoked: Vec<Revocation>,
    seed: &[u8; 32],
) -> Result<(usize, String)> {
    let key = ed25519_dalek::SigningKey::from_bytes(seed);

    let mut entries = load_entries(entries_dir)?;
    entries.sort_by(|a, b| a.id.cmp(&b.id));
    let mut index = RegistryIndex {
        format_version: braid_model::registry::REGISTRY_FORMAT_VERSION,
        epoch,
        generated_at_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .try_into()
            .unwrap_or(i64::MAX),
        prev_index_sha256: prev,
        entries,
        revoked,
        signature: None,
    };
    index.signature = Some(index.signed_with(&key));

    let published = index.to_json()?;
    std::fs::write(out, &published).with_context(|| format!("writing {}", out.display()))?;
    let digest = index_digest(published.as_bytes());
    Ok((index.entries.len(), digest))
}

/// The CLI entry: `registry-sign --entries-dir <dir> --out <file>
/// --epoch N [--prev <sha256>] [--revoke id=reason ...]`.
///
/// # Errors
///
/// Missing arguments, a missing signing seed, an unreadable entry set or
/// a write failure.
pub fn run_registry_sign_cli(args: &[String]) -> Result<()> {
    let mut entries_dir: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut epoch: Option<u64> = None;
    let mut prev: Option<String> = None;
    let mut revoked: Vec<Revocation> = Vec::new();
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        match flag.as_str() {
            "--entries-dir" => {
                entries_dir = Some(PathBuf::from(
                    rest.next().context("--entries-dir needs a value")?,
                ));
            }
            "--out" => {
                out = Some(PathBuf::from(rest.next().context("--out needs a value")?));
            }
            "--epoch" => {
                epoch = Some(
                    rest.next()
                        .context("--epoch needs a value")?
                        .parse::<u64>()
                        .context("epoch must be an unsigned integer")?,
                );
            }
            "--prev" => {
                prev = Some(rest.next().context("--prev needs a value")?.clone());
            }
            "--revoke" => {
                revoked.push(parse_revocation(
                    rest.next().context("--revoke needs a value")?,
                )?);
            }
            other => anyhow::bail!("unknown flag {other:?}"),
        }
    }
    let entries_dir = entries_dir.context("--entries-dir is required")?;
    let out = out.context("--out is required")?;
    let epoch = epoch.context("--epoch is required")?;

    let seed_hex = std::env::var("CONTEXTBRAID_REGISTRY_SIGNING_KEY")
        .context("CONTEXTBRAID_REGISTRY_SIGNING_KEY must carry the 64-hex Ed25519 seed")?;
    let seed_raw = braid_model::plugins::hex_decode(&seed_hex)
        .context("the signing seed must be 64 hex chars")?;
    let seed: [u8; 32] = seed_raw
        .try_into()
        .map_err(|_| anyhow::anyhow!("the signing seed must decode to exactly 32 bytes"))?;

    let (count, digest) = build_and_write(&entries_dir, &out, epoch, prev, revoked, &seed)?;
    println!(
        "signed epoch {epoch} with {count} entries -> {} (digest {digest})",
        out.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use braid_model::registry::{EntryKind, RegistryEntry, RegistryState, verify_index};

    fn entry(id: &str) -> RegistryEntry {
        RegistryEntry {
            id: id.to_string(),
            kind: EntryKind::Adapter,
            version: "1.0.0".to_string(),
            artifact_sha256: "a".repeat(64),
            url: format!("https://registry.example.org/packs/{id}.zip"),
            data_only: true,
            permissions: Vec::new(),
        }
    }

    /// The publisher produces an index that verifies against the same
    /// seed's public key, with the printed digest the chain head the
    /// next run passes as `--prev`.
    #[test]
    fn signed_index_verifies_and_chains() {
        let dir = tempfile::tempdir().expect("tempdir");
        let out_dir = tempfile::tempdir().expect("tempdir");
        for id in ["claude", "gemini"] {
            std::fs::write(
                dir.path().join(format!("{id}.entry.json")),
                serde_json::to_string(&entry(id)).expect("serialises"),
            )
            .expect("write");
        }
        let out = out_dir.path().join("index.json");
        let mut seed_bytes = [0u8; 32];
        seed_bytes[0] = 21;
        let key = ed25519_dalek::SigningKey::from_bytes(&seed_bytes);
        let (count, digest) =
            build_and_write(dir.path(), &out, 3, None, Vec::new(), &seed_bytes).expect("signs");
        assert_eq!(count, 2);

        let published = std::fs::read_to_string(&out).expect("read");
        let verified = verify_index(&published, &key.verifying_key(), &RegistryState::default())
            .expect("the signed index verifies");
        assert_eq!(verified.index.epoch, 3);
        assert_eq!(verified.index.entries.len(), 2);
        assert_eq!(verified.digest, digest);
        assert_eq!(
            digest,
            index_digest(published.as_bytes()),
            "the printed digest is the published document's digest"
        );

        // A revocation rides the signature: re-signing with the
        // kill-switch entry yields a document whose revoked list the
        // verifier honours.
        let out2 = out_dir.path().join("index-2.json");
        let (count2, digest2) = build_and_write(
            dir.path(),
            &out2,
            4,
            Some(digest.clone()),
            vec![Revocation {
                id: "legacy".to_string(),
                reason: "compromised build".to_string(),
            }],
            &seed_bytes,
        )
        .expect("re-signs");
        assert_eq!(count2, 2);
        let published2 = std::fs::read_to_string(&out2).expect("read");
        let verified2 = verify_index(&published2, &key.verifying_key(), &verified.state)
            .expect("the chained successor verifies");
        assert_eq!(verified2.index.revoked.len(), 1);
        assert_eq!(verified2.digest, digest2);
        assert_eq!(verified2.digest, index_digest(published2.as_bytes()));
    }
}
