//! Criterion timing bench for the remote-host trust registry
//! (M209 T1/T3, `docs/milestones/M209.md`: "authenticate remote reporters,
//! rate limit, disable by default").
//!
//! Runs with: `cargo bench -p braid-model --bench remote_host_bench`.

use braid_model::config_v2::{RemoteHostV2, RemoteV2};
use braid_model::remote_host::{
    HostToken, RemoteHostId, RemoteHostPolicy, RemoteHostRegistry, RepoAlias, SshSession,
    match_ssh_sessions, ssh_session_from_argv,
};
use criterion::{Criterion, criterion_group, criterion_main};
use std::collections::BTreeMap;
use std::hint::black_box;

/// Builds a registry with `n` trusted hosts so the admit/alias hot paths
/// exercise a realistic lookup depth.
fn registry_with_hosts(n: usize) -> RemoteHostRegistry {
    let mut trusted = BTreeMap::new();
    for index in 0..n {
        let host = format!("host-{index:04}.lab");
        trusted.insert(
            host.clone(),
            RemoteHostV2 {
                repo_alias: Some(format!("repo-{index:04}")),
                token: format!("tok-{index:04}"),
            },
        );
    }
    let remote = RemoteV2 {
        enabled: true,
        trusted_hosts: trusted,
    };
    RemoteHostRegistry::from_config(&remote)
}

fn bench_admit(c: &mut Criterion) {
    let registry = registry_with_hosts(64);
    let host = RemoteHostId::new("host-0031.lab");
    let token = HostToken::new("tok-0031");
    c.benchmark_group("remote_host")
        .bench_function("admit_trusted_host", |b| {
            b.iter(|| {
                let verdict = registry.admit(black_box(&host), black_box(Some(&token)));
                black_box(verdict);
            });
        });
}

fn bench_resolve_alias(c: &mut Criterion) {
    let registry = registry_with_hosts(64);
    let host = RemoteHostId::new("host-0031.lab");
    c.benchmark_group("remote_host")
        .bench_function("resolve_repo_alias", |b| {
            b.iter(|| {
                let alias = registry.resolve_repo_alias(black_box(&host));
                black_box(alias.map(RepoAlias::as_str));
            });
        });
}

fn bench_match_ssh_session(c: &mut Criterion) {
    let host = RemoteHostId::new("host-0031.lab");
    let sessions: Vec<SshSession> = (0..64_u32)
        .map(|index| SshSession {
            pid: 1_000 + index,
            tty: Some(format!("/dev/ttys{index:03}")),
            host: RemoteHostId::new(&format!("host-{index:04}.lab")),
        })
        .collect();
    c.benchmark_group("remote_host")
        .bench_function("match_ssh_session", |b| {
            b.iter(|| {
                let matched = match_ssh_sessions(black_box(&host), black_box(&sessions));
                black_box(matched);
            });
        });
}

/// Benchmarks the M209 T2 sweep classification over a realistic M53
/// snapshot: 256 noise processes plus 32 `ssh <host>` invocations the
/// classifier must lift out before `match_ssh_sessions` runs.
fn bench_classify_sweep(c: &mut Criterion) {
    let mut argvs: Vec<(u32, Option<String>, Vec<String>)> = Vec::new();
    for index in 0..256_u32 {
        argvs.push((
            index,
            Some(format!("/dev/ttys{index:03}")),
            vec!["vim".to_string(), format!("notes-{index}.md")],
        ));
    }
    for index in 0..32_u32 {
        argvs.push((
            1_000 + index,
            Some(format!("/dev/ttys9{index:02}")),
            vec![
                "ssh".to_string(),
                "-p".to_string(),
                "2222".to_string(),
                format!("host-{index:04}.lab"),
            ],
        ));
    }
    c.benchmark_group("remote_host")
        .bench_function("classify_sweep_ssh_sessions", |b| {
            b.iter(|| {
                let sessions: Vec<SshSession> = argvs
                    .iter()
                    .filter_map(|(pid, tty, argv)| {
                        ssh_session_from_argv(*pid, tty.as_deref(), argv)
                    })
                    .collect();
                black_box(sessions.len());
            });
        });
}

criterion_group!(
    benches,
    bench_admit,
    bench_resolve_alias,
    bench_match_ssh_session,
    bench_classify_sweep
);
criterion_main!(benches);
