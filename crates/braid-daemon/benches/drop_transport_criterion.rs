//! Criterion Drop-transport bench (M135, `docs/milestones/M135.md`): the
//! transport seam's hot paths — the GitHub release listing parse, the S3
//! `SigV4` signing chain (one `fetch_plan` descriptor) and the
//! watched-folder sweep over 500 files. Driven through the public seam
//! with the in-memory fakes, deterministic and network-free (INV-08; the
//! M24 discipline). Runs with
//! `cargo bench -p braid-daemon --bench drop_transport_criterion`.

use braid_daemon::drop_transport::{
    DropEntry, DropHttp, DropHttpResponse, DropSettings, TransportPollState, build_transport,
};
use criterion::{Criterion, criterion_group, criterion_main};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// One scripted route: `(method, url suffix, status, canned body)`.
type BenchRoute = (&'static str, &'static str, u16, &'static [u8]);

/// A scripted HTTP seam serving one canned answer per route (no network).
#[derive(Default)]
struct FakeHttp {
    routes: Mutex<Vec<BenchRoute>>,
    calls: AtomicUsize,
}

#[async_trait::async_trait]
impl DropHttp for FakeHttp {
    async fn request(
        &self,
        method: &str,
        url: &str,
        _headers: &[(String, String)],
        _body: Option<Vec<u8>>,
    ) -> anyhow::Result<DropHttpResponse> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let routes = self
            .routes
            .lock()
            .map_err(|err| anyhow::anyhow!("bench routes: {err}"))?;
        let route = routes
            .iter()
            .find(|(route_method, suffix, _, _)| *route_method == method && url.contains(suffix))
            .ok_or_else(|| anyhow::anyhow!("no bench route for {method} {url}"))?;
        Ok(DropHttpResponse {
            status: route.2,
            headers: Vec::new(),
            body: route.3.to_vec(),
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

/// A five-asset release listing (the realistic drop release).
const ASSETS_JSON: &[u8] = br#"[{"id": 1, "name": "widgets--20260101--aaaa1111.zip", "size": 1048576}, {"id": 2, "name": "gadgets--20260101--bbbb2222.zip", "size": 2097152}, {"id": 3, "name": "gizmos--20260101--cccc3333.zip", "size": 524288}, {"id": 4, "name": "doohickeys--20260101--dddd4444.zip", "size": 262144}, {"id": 5, "name": "contraptions--20260101--eeee5555.zip", "size": 131072}]"#;

/// The `ListObjectsV2` page shape (five keys).
const S3_LISTING: &[u8] = br"<ListBucketResult><IsTruncated>false</IsTruncated><Contents><Key>drops/widgets.zip</Key><Size>1048576</Size></Contents><Contents><Key>drops/gadgets.zip</Key><Size>2097152</Size></Contents><Contents><Key>drops/gizmos.zip</Key><Size>524288</Size></Contents><Contents><Key>drops/doohickeys.zip</Key><Size>262144</Size></Contents><Contents><Key>drops/contraptions.zip</Key><Size>131072</Size></Contents></ListBucketResult>";

/// M138 — the relay listing shape (five uploads), the `{"entries":
/// [...]}` manifest JSON the `RelayTransport` parses on each poll (the
/// shipped `/api/v1/manifest` shape, matching the test fake).
const RELAY_LISTING: &[u8] = br#"{"entries":[{"id":"relay-1","name":"widgets.zip","size":1048576},{"id":"relay-2","name":"gadgets.zip","size":2097152},{"id":"relay-3","name":"gizmos.zip","size":524288},{"id":"relay-4","name":"doohickeys.zip","size":262144},{"id":"relay-5","name":"contraptions.zip","size":131072}]}"#;

fn bench_drop_transports(c: &mut Criterion) {
    let runtime = bench_exit(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|err| anyhow::anyhow!("bench runtime: {err}")),
    );
    let _guard = runtime.enter();

    // M135 T1 — the GitHub listing path: one conditional-poll-shaped
    // `list()` per iteration (JSON parse + entry mapping).
    let github_http = Arc::new(FakeHttp {
        routes: Mutex::new(vec![("GET", "/releases/7/assets", 200, ASSETS_JSON)]),
        calls: AtomicUsize::new(0),
    });
    let github_settings = DropSettings::GitHubRelease {
        repo: "acme/drops".into(),
        release_id: 7,
    };
    let github_transport = bench_exit(build_transport(
        &github_settings,
        Arc::clone(&github_http) as Arc<dyn DropHttp>,
        Some("bench-token".into()),
    ));
    c.bench_function("drop/github_release_list_parse_5_assets", |b| {
        b.iter(|| {
            let (listing, _state) = runtime
                .block_on(github_transport.list(Some(&TransportPollState::default())))
                .unwrap_or_else(|err| bench_exit(Err(err)));
            listing.entries.len();
        });
    });

    // M135 T1 — the S3 path: one SigV4 signing chain per iteration (the
    // fetch descriptor builds the canonical request and the HMAC-SHA256
    // key ladder).
    let s3_http = Arc::new(FakeHttp {
        routes: Mutex::new(vec![("GET", "list-type=2", 200, S3_LISTING)]),
        calls: AtomicUsize::new(0),
    });
    let s3_settings = DropSettings::S3 {
        endpoint: "https://s3.example.test".into(),
        bucket: "agent-drops".into(),
        prefix: "drops/".into(),
        access_key_id: "AKIDEXAMPLE".into(),
        secret_access_key: "bench-secret-key".into(),
    };
    let s3_transport = bench_exit(build_transport(
        &s3_settings,
        Arc::clone(&s3_http) as Arc<dyn DropHttp>,
        None,
    ));
    let entry = DropEntry {
        id: "drops/widgets--20260101--aaaa1111.zip".into(),
        name: "widgets.zip".into(),
        size: 1_048_576,
    };
    c.bench_function("drop/s3_fetch_plan_sigv4_sign", |b| {
        b.iter(|| {
            let plan = runtime
                .block_on(s3_transport.fetch_plan(&entry))
                .unwrap_or_else(|err| bench_exit(Err(err)));
            plan.headers.len();
        });
    });

    // M138 — the relay list path: one conditional-poll-shaped `list()` per
    // iteration (JSON parse + entry mapping over five uploads).
    let relay_http = Arc::new(FakeHttp {
        routes: Mutex::new(vec![("GET", "/api/v1/manifest", 200, RELAY_LISTING)]),
        calls: AtomicUsize::new(0),
    });
    let relay_settings = DropSettings::Relay {
        endpoint: "https://relay.example.test".into(),
        read_key: "relay-bench-read-key".into(),
        upload_secret: b"bench-secret".to_vec(),
    };
    let relay_transport = bench_exit(build_transport(
        &relay_settings,
        Arc::clone(&relay_http) as Arc<dyn DropHttp>,
        None,
    ));
    c.bench_function("drop/relay_list_parse_5_uploads", |b| {
        b.iter(|| {
            let (listing, _state) = runtime
                .block_on(relay_transport.list(Some(&TransportPollState::default())))
                .unwrap_or_else(|err| bench_exit(Err(err)));
            listing.entries.len();
        });
    });

    // M135 T1 — the folder sweep: a 500-file watched-folder scan (the
    // fingerprint build is what the T2 "unchanged" answer rides).
    let root = std::env::temp_dir().join(format!(
        "braid-m135-bench-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_u128, |duration| duration.as_nanos())
    ));
    bench_exit(std::fs::create_dir_all(&root).map_err(|err| anyhow::anyhow!("bench dir: {err}")));
    for index in 0..500 {
        let name = root.join(format!("widget-{index:04}--20260101--deadbeef.zip"));
        bench_exit(
            std::fs::write(&name, b"PK\x03\x04")
                .map_err(|err| anyhow::anyhow!("bench fixture: {err}")),
        );
    }
    let folder_settings = DropSettings::Folder {
        root: root.clone(),
        delete_consumed: false,
    };
    let folder_transport = bench_exit(build_transport(
        &folder_settings,
        Arc::new(FakeHttp::default()),
        None,
    ));
    c.bench_function("drop/folder_sweep_500_files", |b| {
        b.iter(|| {
            let (listing, _next) = runtime
                .block_on(folder_transport.list(Some(&TransportPollState::default())))
                .unwrap_or_else(|err| bench_exit(Err(err)));
            listing.entries.len();
        });
    });
    std::fs::remove_dir_all(&root).unwrap_or(());
}

criterion_group!(benches, bench_drop_transports);
criterion_main!(benches);
