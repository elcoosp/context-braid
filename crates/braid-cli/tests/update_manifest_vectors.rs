//! M22 T4 (`docs/milestones/M22.md`) — the shared update-manifest vectors
//! replayed against the real Rust verifier, mirroring
//! `crates/braid-model/tests/status_machine_vectors.rs` (M38).
//!
//! The plan pins, quoted verbatim from `docs/milestones/M22.md`:
//!
//! - **T4** "Raycast bootstrap verifies the artifact against the signed
//!   manifest or defers to the app's updater."
//! - **A1** "Tampered update payload is rejected (negative test with
//!   modified binary)."
//!
//! The vector files under `packages/testkit/src/vectors/update-manifest/`
//! are the single source of truth; the TypeScript counterpart lives in
//! `packages/raycast/src/lib/updateManifest.test.ts` and replays the same
//! bytes through the bootstrap's verifier. The fixture keypair is public
//! test material (`update_support::keypair`, shared with `update_flow.rs`);
//! the release key rotates per `docs/security/key-rotation.md`.

use braid_cli::installer::update::apply_update;
use braid_daemon::update::{
    UpdateChannel, UpdateManifest, sign_manifest, verify_manifest_signature,
};
use sha2::{Digest, Sha256};

mod update_support;
use update_support::keypair;

const MANIFEST_JSON: &str = include_str!(
    "../../../packages/testkit/src/vectors/update-manifest/braid-update-manifest.json"
);
const MANIFEST_SIG: &str = include_str!(
    "../../../packages/testkit/src/vectors/update-manifest/braid-update-manifest.json.sig"
);
const META_JSON: &str =
    include_str!("../../../packages/testkit/src/vectors/update-manifest/meta.json");
const ARTIFACT: &[u8] =
    include_bytes!("../../../packages/testkit/src/vectors/update-manifest/artifact.bin");

/// The deterministic 64-byte artifact the vectors pin (A1's tamper target:
/// the TS suite flips its first byte and expects rejection).
#[must_use]
pub fn fixture_artifact() -> Vec<u8> {
    (0_u8..64).collect()
}

fn u8_to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(hex, "{byte:02x}"); // a String sink never fails
    }
    hex
}

/// The manifest the vectors carry (deterministic `to_json` field order).
fn vector_manifest() -> UpdateManifest {
    UpdateManifest {
        version: "1.1.0".to_string(),
        channel: UpdateChannel::Stable,
        artifact_url:
            "https://github.com/elcoosp/context-braid/releases/download/v1.1.0/braid-macos-universal"
                .to_string(),
        artifact_sha256: u8_to_hex(&Sha256::digest(fixture_artifact())),
        min_system_version: None,
        rollout_percent: None,
        notes: None,
    }
}

/// Regenerates the vector files from the real signer. Off by default —
/// `cargo test` replays the committed bytes; run with
/// `BRAID_GENERATE_UPDATE_MANIFEST_VECTORS=<dir>` to rewrite them.
#[test]
fn generate_vectors_when_braid_generate_env_is_set() {
    let Ok(dir) = std::env::var("BRAID_GENERATE_UPDATE_MANIFEST_VECTORS") else {
        return;
    };
    let manifest = vector_manifest();
    let json = manifest.to_json().expect("the vector manifest serialises");
    let signature = sign_manifest(keypair(), json.as_bytes());
    std::fs::create_dir_all(&dir).expect("vector dir creates");
    std::fs::write(
        std::path::Path::new(&dir).join("braid-update-manifest.json"),
        &json,
    )
    .expect("manifest writes");
    std::fs::write(
        std::path::Path::new(&dir).join("braid-update-manifest.json.sig"),
        &signature,
    )
    .expect("signature writes");
    std::fs::write(
        std::path::Path::new(&dir).join("artifact.bin"),
        fixture_artifact(),
    )
    .expect("artifact writes");
    let meta = format!(
        "{{\n  \"public_key_hex\": \"{}\",\n  \"manifest_version\": \"1.1.0\",\n  \"seed_provenance\": \"crates/braid-cli/tests/update_support.rs keypair()\",\n  \"generated_by\": \"cargo test -p braid-cli --test update_manifest_vectors generate_vectors_when_braid_generate_env_is_set (BRAID_GENERATE_UPDATE_MANIFEST_VECTORS=<dir>)\"\n}}\n",
        u8_to_hex(&keypair().public()),
    );
    std::fs::write(std::path::Path::new(&dir).join("meta.json"), meta).expect("meta writes");
}

#[test]
fn t4_update_support_fixture_manifest_verifies_too() {
    // The pre-existing M22 fixture manifest (update_support) verifies the
    // same way — one verifier, two vector sources.
    let (json, sig) = update_support::signed_default_manifest();
    let manifest = verify_manifest_signature(&json, &sig, &keypair().public())
        .expect("the update_support fixture manifest verifies");
    assert_eq!(manifest.version, "1.1.0");
    assert_eq!(manifest.artifact_sha256, update_support::DEFAULT_SHA);
}

#[test]
fn t4_committed_vectors_verify_through_the_real_verifier() {
    let public_key = keypair().public();
    let manifest = verify_manifest_signature(MANIFEST_JSON, MANIFEST_SIG.trim(), &public_key)
        .expect("the committed manifest must verify against the fixture public key");
    assert_eq!(manifest, vector_manifest());
    // A1: the artifact digest the manifest pins is the vector artifact's.
    assert_eq!(
        manifest.artifact_sha256,
        u8_to_hex(&Sha256::digest(ARTIFACT)),
        "the manifest must pin the committed artifact bytes",
    );
    // The fixture public key is recorded in meta.json for the TS side.
    let meta: serde_json::Value = serde_json::from_str(META_JSON).expect("meta.json parses");
    assert_eq!(
        meta["public_key_hex"].as_str().expect("public_key_hex"),
        u8_to_hex(&public_key),
        "meta.json must carry the fixture public key",
    );
}

#[test]
fn t4_signer_is_deterministic_over_the_published_bytes() {
    // The signature sidecar must be exactly what `sign_manifest` produces
    // over the published bytes — a re-ordered or re-serialised manifest
    // invalidates the signature (no canonicalisation, M22's contract).
    assert_eq!(
        sign_manifest(keypair(), MANIFEST_JSON.as_bytes()),
        MANIFEST_SIG.trim(),
        "the committed signature must match a fresh sign over the exact bytes",
    );
    // One flipped byte breaks it (A1).
    let tampered = MANIFEST_JSON.replacen("1.1.0", "9.9.9", 1);
    assert_ne!(tampered, MANIFEST_JSON);
    let public_key = keypair().public();
    assert!(
        verify_manifest_signature(&tampered, MANIFEST_SIG.trim(), &public_key).is_err(),
        "a tampered manifest must fail the signature check",
    );
}

#[test]
fn t4_tampered_artifact_digest_is_rejected_by_apply_update() {
    // The full A1 seam: `apply_update` refuses a payload whose digest
    // differs from the manifest pin even after signature success.
    let manifest = vector_manifest();
    let mut payload = fixture_artifact();
    payload[0] ^= 0xff;
    let prefs =
        braid_daemon::update::UpdatePrefs::for_channel(UpdateChannel::Stable, "vector-replay");
    let err = apply_update(&manifest, payload, "1.0.0", &prefs)
        .expect_err("a tampered artifact must be rejected");
    assert!(
        err.to_string().contains("sha256 mismatch"),
        "the rejection must name the digest mismatch, got: {err}",
    );
    // The untampered artifact passes the same gate.
    apply_update(&manifest, fixture_artifact(), "1.0.0", &prefs)
        .expect("the untampered artifact is accepted");
}
