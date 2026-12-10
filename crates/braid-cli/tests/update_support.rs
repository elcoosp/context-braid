//! Shared M22 fixtures: a deterministic Ed25519 keypair (fixed seed, test
//! material only — the release key rotates per
//! `docs/security/key-rotation.md`) and signed update manifests.

use braid_daemon::update::{SigningKeyMaterial, sign_manifest};

/// The in-test keypair: the seed is public test material, never the
/// release signing key.
pub fn keypair() -> &'static SigningKeyMaterial {
    static KEYPAIR: std::sync::OnceLock<SigningKeyMaterial> = std::sync::OnceLock::new();
    KEYPAIR.get_or_init(|| {
        SigningKeyMaterial::from_seed(&[
            0x63, 0xb5, 0x12, 0x3e, 0xa1, 0xd2, 0x9c, 0x44, 0x58, 0x71, 0x0f, 0x23, 0x9a, 0xbb,
            0x04, 0xe5, 0x11, 0x76, 0x88, 0x3a, 0xcf, 0x21, 0x9d, 0x50, 0x7e, 0x2c, 0x60, 0x14,
            0xf3, 0x8b, 0xa5, 0x39,
        ])
    })
}

/// The artifact digest the default manifest pins (matches nothing on disk).
pub const DEFAULT_SHA: &str = "0011223344556677889900112233445566778899001122334455667788990011";

/// The signed manifest the tamper tests verify verbatim (version 1.1.0,
/// stable, rollout 100 %).
#[must_use]
pub fn signed_default_manifest() -> (String, String) {
    manifest_json(keypair(), "1.1.0", "stable", DEFAULT_SHA, 100)
}

/// Builds a signed manifest with the given fields (deterministic bytes).
#[must_use]
pub fn manifest_json(
    keypair: &SigningKeyMaterial,
    version: &str,
    channel: &str,
    sha256: &str,
    rollout_percent: u8,
) -> (String, String) {
    let manifest = format!(
        "{{\"version\":\"{version}\",\"channel\":\"{channel}\",\"artifact_url\":\"https://example.invalid/braid-macos-universal\",\"artifact_sha256\":\"{sha256}\",\"rollout_percent\":{rollout_percent}}}"
    );
    let sig = sign_manifest(keypair, manifest.as_bytes());
    (manifest, sig)
}
