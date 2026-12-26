//! Criterion update-manifest bench (M22 T4, `docs/milestones/M22.md`): the
//! trust decision every bootstrap/updater pays — the Ed25519 signature
//! verification over the exact manifest bytes plus the deterministic
//! re-sign the release pipeline and the shared vectors replay depend on.
//! Runs with `cargo bench -p braid-daemon --bench update_manifest_criterion`.

use braid_daemon::update::{
    SigningKeyMaterial, UpdateChannel, UpdateManifest, sign_manifest, verify_manifest_signature,
};
use criterion::{Criterion, criterion_group, criterion_main};

/// The in-test fixture keypair (public test material, never the release
/// signing key — `docs/security/key-rotation.md`).
fn fixture_key() -> SigningKeyMaterial {
    let mut seed = [0_u8; 32];
    for (index, byte) in seed.iter_mut().enumerate() {
        *byte = u8::try_from(index % 256).unwrap_or_default() ^ 0x5a;
    }
    SigningKeyMaterial::from_seed(&seed)
}

fn vector_manifest() -> UpdateManifest {
    UpdateManifest {
        version: "1.1.0".to_string(),
        channel: UpdateChannel::Stable,
        artifact_url:
            "https://github.com/elcoosp/context-braid/releases/download/v1.1.0/braid-macos-universal"
                .to_string(),
        artifact_sha256: "ab".repeat(32),
        min_system_version: Some("14.0".to_string()),
        rollout_percent: None,
        notes: None,
    }
}

fn bench_manifest_trust(c: &mut Criterion) {
    let manifest = vector_manifest();
    let json = manifest.to_json().expect("manifest serialises");
    let signature = sign_manifest(&fixture_key(), json.as_bytes());
    let public_key = fixture_key().public();
    let mut group = c.benchmark_group("update_manifest");
    group.throughput(criterion::Throughput::Bytes(json.len() as u64));
    group.bench_function("verify_signature", |b| {
        b.iter(|| {
            assert!(
                verify_manifest_signature(&json, &signature, &public_key).is_ok(),
                "the bench manifest must verify",
            );
        });
    });
    group.bench_function("sign_bytes", |b| {
        b.iter(|| {
            assert_eq!(sign_manifest(&fixture_key(), json.as_bytes()), signature);
        });
    });
    group.finish();
}

criterion_group!(benches, bench_manifest_trust);
criterion_main!(benches);
