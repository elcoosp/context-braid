//! M138 benchmarks (INV-16: budgets are code) — the relay's hot paths:
//! the HMAC grant mint/verify chain, the base64url codec and the
//! manifest `ETag` materialization.

use braid_relay::{
    RateLimit, RelayConfig, RelayRequest, RelayState, UploadGrantParams, mint_upload_token,
};
use criterion::{Criterion, criterion_group, criterion_main};
use std::path::PathBuf;

fn grant_params(nonce: &str) -> UploadGrantParams {
    UploadGrantParams {
        name: "widgets--20260101--abcd1234.zip".to_owned(),
        max_bytes: 1024,
        ttl_ms: 60_000,
        encrypted: true,
        nonce: nonce.to_owned(),
        now_ms: 1_000,
    }
}

fn bench_config() -> RelayConfig {
    RelayConfig {
        data_dir: PathBuf::from("/tmp/braid-relay-bench"),
        secret: b"bench-secret".to_vec(),
        read_key: "bench-read".to_owned(),
        max_bytes: 64 * 1024 * 1024,
        ttl_secs: 3_600,
        upload_bucket: RateLimit {
            capacity: 1_000_000,
            refill_per_sec: 1_000_000,
        },
        read_bucket: RateLimit {
            capacity: 1_000_000,
            refill_per_sec: 1_000_000,
        },
    }
}

fn bench_grant_chain(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("drop_relay_grant");
    let secret = b"bench-secret".to_vec();
    let params = grant_params("bench-nonce");
    group.bench_function("mint_upload_token", |b| {
        b.iter(|| {
            let _ = mint_upload_token(&secret, &params);
        });
    });
    let token = mint_upload_token(&secret, &params).unwrap_or_default();
    group.bench_function("verify_upload_token", |b| {
        b.iter(|| {
            let _ = braid_relay::verify_upload_token(&secret, &token, 2_000);
        });
    });
    group.finish();
}

fn bench_upload_hot_path(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("drop_relay_upload");
    let state = RelayState::new(bench_config(), None);
    let secret = b"bench-secret".to_vec();
    group.bench_function("one_time_upload", |b| {
        let mut counter = 0u64;
        b.iter_batched(
            || {
                counter += 1;
                mint_upload_token(&secret, &grant_params(&format!("bench-{counter}")))
                    .unwrap_or_default()
            },
            |token| {
                let _ = state.handle(&RelayRequest {
                    method: "POST".to_owned(),
                    path: format!("/u/{token}"),
                    authorization: None,
                    if_none_match: None,
                    body: b"ciphertext".to_vec(),
                    client: "203.0.113.9".to_owned(),
                });
            },
            criterion::BatchSize::SmallInput,
        );
    });
    group.finish();
}

criterion_group!(relay_benches, bench_grant_chain, bench_upload_hot_path);
criterion_main!(relay_benches);
