//! The M22 update-manifest round trip (`docs/milestones/M22.md`): signs a
//! manifest with a demo key, verifies it (the A1 gate), tampers a byte
//! and shows the rejection, then plans the decision for a running
//! version.
//!
//! Run: `cargo run -p braid-cli --example update_manifest_roundtrip`

use braid_daemon::update::{
    SigningKeyMaterial, UpdateChannel, UpdatePrefs, plan_update, sign_manifest,
    verify_manifest_signature,
};

fn main() {
    // Demo seed — the release key rotates per docs/security/key-rotation.md.
    let seed = [7_u8; 32];
    let key = SigningKeyMaterial::from_seed(&seed);
    let manifest = format!(
        "{{\"version\":\"0.3.0\",\"channel\":\"stable\",\"artifact_url\":\"https://example.invalid/braid\",\"artifact_sha256\":\"{}\"}}",
        "ab".repeat(32)
    );
    let signature = sign_manifest(&key, manifest.as_bytes());
    match verify_manifest_signature(&manifest, &signature, &key.public()) {
        Ok(manifest) => println!(
            "verified manifest for {} ({})",
            manifest.version,
            manifest.channel.as_str()
        ),
        Err(err) => println!("rejected: {err}"),
    }
    let tampered = manifest.replace("\"0.3.0\"", "\"9.9.9\"");
    match verify_manifest_signature(&tampered, &signature, &key.public()) {
        Ok(_) => println!("TAMPERED MANIFEST ACCEPTED — must not happen"),
        Err(err) => println!("tampered manifest rejected (A1): {err}"),
    }
    let prefs = UpdatePrefs::for_channel(UpdateChannel::Stable, "demo-install");
    match verify_manifest_signature(&manifest, &signature, &key.public()) {
        Ok(manifest) => match plan_update("0.2.0", &manifest, &prefs, None) {
            braid_daemon::update::UpdateDecision::Apply(m) => {
                println!("decision: apply {} from {}", m.version, m.artifact_url);
            }
            braid_daemon::update::UpdateDecision::Defer(reason) => {
                println!("decision: defer ({reason})");
            }
        },
        Err(err) => println!("rejected: {err}"),
    }
}
