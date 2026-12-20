//! Criterion Safari-container bench (M48 T1, `docs/milestones/M48.md`):
//! the App Group rendezvous hot path — the atomic endpoint publish the
//! daemon pays once per boot, the read the extension pays per bridge
//! start, and the shutdown removal. Each step is filesystem I/O over a
//! temp container root; the publish must stay negligible against daemon
//! boot (INV-16). Runs with `cargo bench -p braid-daemon --bench
//! safari_container_criterion`.

use braid_daemon::app_group::{GroupEndpoint, read_endpoint, remove_endpoint, write_endpoint};
use criterion::{Criterion, criterion_group, criterion_main};
use std::path::PathBuf;

fn temp_root() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "braid-m48-bench-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or_else(|_| 0_u128, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(&dir).expect("bench container root creates");
    dir
}

fn endpoint(sock: &std::path::Path) -> GroupEndpoint {
    GroupEndpoint {
        socket_path: sock.to_string_lossy().into_owned(),
        protocol: "v2".to_string(),
        daemon_version: env!("CARGO_PKG_VERSION").to_string(),
    }
}

fn bench_endpoint_cycle(c: &mut Criterion) {
    let sock = std::env::temp_dir().join(format!("braid-m48-bench.sock-{}", std::process::id()));
    let endpoint = endpoint(&sock);
    c.bench_function("safari_container/endpoint_cycle", |b| {
        b.iter_batched(
            temp_root,
            |root| {
                write_endpoint(&root, &endpoint).expect("publish");
                let read = read_endpoint(&root).expect("read").expect("present");
                std::hint::black_box(read);
                remove_endpoint(&root).expect("remove");
            },
            criterion::BatchSize::SmallInput,
        );
    });
    let _ = std::fs::remove_file(&sock);
}

criterion_group!(benches, bench_endpoint_cycle);
criterion_main!(benches);
