//! Criterion Drop-auth bench (M136, `docs/milestones/M136.md`): the
//! session-credential hot paths — mint/validate/consume over the
//! hash-only registry and one relayed upload through the fake transport
//! seam. Deterministic and network-free (INV-08; the M24 discipline).
//! Runs with `cargo bench -p braid-daemon --bench drop_auth_criterion`.

use braid_daemon::drop_auth::{
    DropSessionRegistry, DropSessionScope, DropUploadSink, GitHubReleaseUploadSink, UploadedAsset,
    relay_upload,
};
use braid_daemon::drop_transport::{DropHttp, DropHttpResponse};
use braid_platform::secrets::MemorySecretStore;
use criterion::{Criterion, criterion_group, criterion_main};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// A scripted upload sink (no network).
struct BenchSink {
    calls: AtomicU64,
}

#[async_trait::async_trait]
impl DropUploadSink for BenchSink {
    async fn upload(&self, asset_name: &str, _body: Vec<u8>) -> anyhow::Result<UploadedAsset> {
        Ok(UploadedAsset {
            asset_id: self.calls.fetch_add(1, Ordering::SeqCst) + 1,
            name: asset_name.to_string(),
        })
    }
}

/// A canned transport HTTP seam (no network).
struct BenchHttp;

#[async_trait::async_trait]
impl DropHttp for BenchHttp {
    async fn request(
        &self,
        _method: &str,
        _url: &str,
        _headers: &[(String, String)],
        _body: Option<Vec<u8>>,
    ) -> anyhow::Result<DropHttpResponse> {
        Ok(DropHttpResponse {
            status: 201,
            headers: Vec::new(),
            body: br#"{"id":7}"#.to_vec(),
        })
    }
}

/// Exits the bench process on error (expect/panic stay denied outside
/// tests; criterion closures cannot `?`).
fn bench_exit<T>(result: Result<T, anyhow::Error>) -> T {
    match result {
        Ok(value) => value,
        Err(err) => {
            eprintln!("bench failed: {err}");
            std::process::exit(1);
        }
    }
}

fn scope() -> DropSessionScope {
    DropSessionScope {
        repo: "elcoosp/agent-drops".into(),
        release_id: 42,
    }
}

fn bench_mint_validate_consume(criterion: &mut Criterion) {
    let store = Arc::new(MemorySecretStore::default());
    store.set_persistent(true);
    let registry = DropSessionRegistry::new(store);
    // The clock advances one full session lifetime per iteration so the
    // registry stays bounded (INV-13) — the pruning path is exercised too.
    let clock = AtomicU64::new(1_000);
    criterion.bench_function("drop_auth_mint_validate_consume", |b| {
        b.iter(|| {
            let now = clock.fetch_add(61_000, Ordering::SeqCst);
            let token = bench_exit(registry.mint(scope(), now, 60_000));
            bench_exit(registry.validate(&token.id, &token.secret, now + 1_000));
            bench_exit(registry.consume(&token.id, now + 2_000));
        });
    });
}

fn bench_registry_roundtrip(criterion: &mut Criterion) {
    let store = Arc::new(MemorySecretStore::default());
    store.set_persistent(true);
    let registry = DropSessionRegistry::new(store);
    criterion.bench_function("drop_auth_registry_roundtrip", |b| {
        b.iter(|| {
            bench_exit(registry.load_doc());
            bench_exit(registry.outstanding(1_000));
        });
    });
}

fn bench_relay_upload(criterion: &mut Criterion) {
    let store = Arc::new(MemorySecretStore::default());
    store.set_persistent(true);
    let registry = DropSessionRegistry::new(store);
    let http: Arc<dyn DropHttp> = Arc::new(BenchHttp);
    let github =
        GitHubReleaseUploadSink::new(http, "elcoosp/agent-drops", 42, "ghp_bench_bearer".into());
    criterion.bench_function("drop_auth_relay_upload", |b| {
        let clock = AtomicU64::new(1_000);
        b.iter(|| {
            let now = clock.fetch_add(61_000, Ordering::SeqCst);
            let token = bench_exit(registry.mint(scope(), now, 60_000));
            let secret = token.secret.clone();
            let id = token.id.clone();
            bench_exit(async_block_relay(
                &registry,
                &github,
                &id,
                &secret,
                now + 1_500,
            ));
        });
    });
}

fn async_block_relay(
    registry: &DropSessionRegistry,
    github: &GitHubReleaseUploadSink,
    id: &str,
    secret: &str,
    now_ms: u64,
) -> anyhow::Result<braid_daemon::drop_auth::UploadedAsset> {
    // The bench runs one current-thread runtime per relay (the production
    // relay is async; the bench keeps the same call shape).
    tokio::runtime::Builder::new_current_thread()
        .build()
        .map_err(|err| anyhow::anyhow!("bench runtime: {err}"))?
        .block_on(async {
            relay_upload(
                registry,
                github as &dyn DropUploadSink,
                id,
                secret,
                now_ms,
                "project--bench.zip",
                b"bytes".to_vec(),
            )
            .await
        })
}

fn bench_upload_sink_only(criterion: &mut Criterion) {
    let sink = BenchSink {
        calls: AtomicU64::new(0),
    };
    criterion.bench_function("drop_auth_sink_upload", |b| {
        b.iter(|| {
            let uploaded = tokio::runtime::Builder::new_current_thread()
                .build()
                .map_err(|err| anyhow::anyhow!("bench runtime: {err}"))
                .and_then(|runtime| {
                    runtime.block_on(sink.upload("project--bench.zip", b"bytes".to_vec()))
                });
            bench_exit(uploaded);
        });
    });
}

criterion_group!(
    drop_auth_benches,
    bench_mint_validate_consume,
    bench_registry_roundtrip,
    bench_relay_upload,
    bench_upload_sink_only,
);
criterion_main!(drop_auth_benches);
