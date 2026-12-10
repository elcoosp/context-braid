//! M22 update-manifest benchmark (`docs/milestones/M22.md` A1, INV-16):
//! the hot path of every update check — `EdDSA` verification of the signed
//! manifest, the decision plan and the digest comparison — must stay far
//! below one client-visible millisecond.
//!
//! Runs with `cargo test -p braid-cli --bench update_manifest_bench`.

use braid_daemon::update::{
    SigningKeyMaterial, UpdateChannel, UpdatePrefs, plan_update, rollout_bucket,
    verify_manifest_signature,
};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

static KEY_SEED: [u8; 32] = [
    0x63, 0xb5, 0x12, 0x3e, 0xa1, 0xd2, 0x9c, 0x44, 0x58, 0x71, 0x0f, 0x23, 0x9a, 0xbb, 0x04, 0xe5,
    0x11, 0x76, 0x88, 0x3a, 0xcf, 0x21, 0x9d, 0x50, 0x7e, 0x2c, 0x60, 0x14, 0xf3, 0x8b, 0xa5, 0x39,
];

fn bench_update(c: &mut Criterion) {
    let key = SigningKeyMaterial::from_seed(&KEY_SEED);
    let manifest = format!(
        "{{\"version\":\"1.1.0\",\"channel\":\"stable\",\"artifact_url\":\"https://example.invalid/b\",\"artifact_sha256\":\"{}\",\"rollout_percent\":100}}",
        "a".repeat(64)
    );
    let sig = braid_daemon::update::sign_manifest(&key, manifest.as_bytes());
    let prefs = UpdatePrefs::for_channel(UpdateChannel::Stable, "bench-install");
    let mut group = c.benchmark_group("update_manifest");
    group.bench_function("verify_and_plan", |b| {
        b.iter(|| {
            if let Ok(m) = verify_manifest_signature(
                black_box(manifest.as_str()),
                black_box(sig.as_str()),
                &key.public(),
            ) {
                black_box(plan_update(black_box("0.2.0"), &m, &prefs, None));
            }
        });
    });
    group.bench_function("rollout_bucket", |b| {
        b.iter(|| {
            black_box(rollout_bucket(
                black_box("bench-install"),
                black_box("1.1.0"),
            ))
        });
    });
    group.finish();
}

criterion_group!(update_benches, bench_update);
criterion_main!(update_benches);
