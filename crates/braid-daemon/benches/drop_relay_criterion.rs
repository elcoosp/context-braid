//! M138 benchmarks (INV-16: budgets are code) — the relay seam's hot
//! paths: the signed-grant mint chain, the token verification and the
//! manifest parse the transport pays on every poll.

use braid_daemon::drop_relay::RelayUploadMinter;
use braid_relay::verify_upload_token;
use criterion::{Criterion, criterion_group, criterion_main};

fn bench_grant_chain(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("drop_relay_grant");
    let minter = RelayUploadMinter::new(b"bench-secret".to_vec()).unwrap_or_else(|error| {
        eprintln!("bench setup failed: {error}");
        std::process::exit(1);
    });
    let secret = b"bench-secret".to_vec();
    group.bench_function("mint_upload_grant", |b| {
        b.iter(|| {
            let _ = minter.mint(
                "https://relay.example.test",
                "widgets--20260101--abcd1234.zip",
                1024,
                60_000,
                true,
                1_000,
            );
        });
    });
    let grant = minter
        .mint(
            "https://relay.example.test",
            "widgets--20260101--abcd1234.zip",
            1024,
            60_000,
            true,
            1_000,
        )
        .unwrap_or_else(|error| {
            eprintln!("bench setup failed: {error}");
            std::process::exit(1);
        });
    let token = grant
        .upload_url
        .rsplit("/u/")
        .next()
        .unwrap_or_default()
        .to_owned();
    group.bench_function("verify_upload_token", |b| {
        b.iter(|| {
            let _ = verify_upload_token(&secret, &token, 2_000);
        });
    });
    group.finish();
}

fn bench_manifest_parse(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("drop_relay_transport");
    // A 64-entry manifest: the poll parse cost scales with the relay's
    // outstanding payloads (bounded by the server's own caps). The body is
    // the bare JSON array the daemon deserializes on every poll
    // (`drop_transport/relay.rs` → `Vec<RelayListingEntry>`).
    let entries: Vec<String> = (0..64)
        .map(|index| {
            format!(
                r#"{{"id": "nonce-{index}", "name": "widgets--20260101--{index:08}.zip", "size": 1024, "encrypted": true, "expires_at_ms": 9999999999999}}"#
            )
        })
        .collect();
    let body = format!("[{}]", entries.join(", "));
    group.bench_function("parse_64_entry_manifest", |b| {
        b.iter(|| {
            let _ =
                serde_json::from_slice::<Vec<braid_drop_relay::RelayListingEntry>>(body.as_bytes());
        });
    });
    group.finish();
}

criterion_group!(relay_benches, bench_grant_chain, bench_manifest_parse);
criterion_main!(relay_benches);
