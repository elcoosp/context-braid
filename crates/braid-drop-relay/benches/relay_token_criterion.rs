//! Criterion bench for the relay upload-token hot path (M138 T2,
//! `docs/milestones/M138.md`): `OneTimeUploadToken::mint` and `verify`
//! (the HMAC-SHA256 chain over `id|expires|read_key`). Runs with
//! `cargo bench -p braid-drop-relay --bench relay_token_criterion`.

use braid_drop_relay::OneTimeUploadToken;
use criterion::{Criterion, criterion_group, criterion_main};

const SECRET: &[u8] = b"bench-shared-secret";
const READ_KEY: &str = "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4";
const NOW: u64 = 1_700_000_000_000;

fn bench_relay_token(c: &mut Criterion) {
    c.bench_function("relay/mint_upload_token", |b| {
        b.iter(|| OneTimeUploadToken::mint(SECRET, NOW, 60_000, READ_KEY).unwrap_or_default());
    });
    let token = OneTimeUploadToken::mint(SECRET, NOW, 60_000, READ_KEY).unwrap_or_default();
    c.bench_function("relay/verify_upload_token", |b| {
        b.iter(|| OneTimeUploadToken::verify(SECRET, &token, NOW + 1_000).unwrap_or_default());
    });
}

criterion_group!(benches, bench_relay_token);
criterion_main!(benches);
