//! Update-manifest demo (`docs/milestones/M22.md` T4): walks the release
//! trust chain end-to-end over in-memory fixture material — sign the
//! manifest with an Ed25519 fixture key, verify the signature over the
//! exact published bytes, flip one byte and watch the verifier fail closed,
//! then pin the artifact digest the way the Raycast bootstrap's TypeScript
//! half does (`packages/raycast/src/lib/updateManifest.ts`, shared replay
//! vectors in `packages/testkit/src/vectors/update-manifest/`).
//!
//! Run with: `cargo run -p braid-daemon --example update_manifest_demo`

use braid_daemon::update::{
    SigningKeyMaterial, UpdateChannel, UpdateManifest, sign_manifest, verify_manifest_signature,
};
use sha2::{Digest, Sha256};

fn main() {
    let mut seed = [0_u8; 32];
    for (index, byte) in seed.iter_mut().enumerate() {
        *byte = (index as u8) ^ 0x5a;
    }
    let key = SigningKeyMaterial::from_seed(&seed);
    let public_key = key.public();

    let manifest = UpdateManifest {
        version: "1.1.0".to_string(),
        channel: UpdateChannel::Stable,
        artifact_url:
            "https://github.com/elcoosp/context-braid/releases/download/v1.1.0/braid-macos-universal"
                .to_string(),
        artifact_sha256: Sha256::digest(b"ContextBraid demo artifact bytes")
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        min_system_version: None,
        rollout_percent: None,
        notes: None,
    };
    let json = manifest.to_json().expect("manifest serialises");
    let signature = sign_manifest(&key, json.as_bytes());
    println!("signed manifest ({} bytes): {json}", json.len());
    println!("signature: {signature}");

    let verified = verify_manifest_signature(&json, &signature, &public_key).expect("clean verify");
    println!(
        "verified: version {} for channel {:?}",
        verified.version, verified.channel
    );

    let artifact = b"ContextBraid demo artifact bytes";
    let digest: String = Sha256::digest(artifact)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    println!(
        "artifact pin {} (digest {})",
        if digest == manifest.artifact_sha256 {
            "holds"
        } else {
            "BROKEN"
        },
        digest
    );

    let tampered = json.replacen("1.1.0", "9.9.9", 1);
    println!(
        "tampered manifest verdict: {:?}",
        verify_manifest_signature(&tampered, &signature, &public_key).is_err()
    );
}
