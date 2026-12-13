//! Criterion bench for the M202 plugin host (`docs/milestones/M202.md`):
//! the manifest-validation and gate-chain decision hot paths (allow /
//! deny) so the host stays inside the M27 budget as the installed
//! plugin pack grows. Runs with
//! `cargo bench -p braid-daemon --bench plugins_criterion`.

use braid_daemon::plugins::{PluginHost, ScriptedTransport};
use braid_model::plugins::{PluginCapabilities, PluginFingerprint, PluginManifest};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::sync::Arc;

/// A representative consented plugin: one action, one event, one host,
/// one dir (the shape the pack ships).
fn echo_manifest() -> PluginManifest {
    PluginManifest::new(
        "echo",
        "Echo Plugin",
        "/bin/true",
        PluginCapabilities::new()
            .with_actions(&["echo"])
            .with_events(&["session.working"])
            .with_network_hosts(&["api.example.com"])
            .with_write_dirs(&["/tmp/plugin-sandbox"]),
    )
}

/// A host with the plugin registered, consented and wired to a looping
/// scripted transport (the steady-state Ran path).
fn consented_host() -> PluginHost {
    let manifest = echo_manifest();
    let host = PluginHost::new();
    assert_eq!(host.register(manifest.clone()), Vec::new());
    host.grant_consent(&manifest);
    host.set_transport(
        "echo",
        Arc::new(ScriptedTransport::looping("{\"result\":{}}")),
    );
    host
}

fn bench_manifest_validate(c: &mut Criterion) {
    // The registration hot path: every manifest re-read revalidates
    // (A2: invalid manifests never load).
    let manifest = echo_manifest();
    c.bench_function("plugins/manifest_validate", |b| {
        b.iter(|| {
            black_box(braid_model::plugins::validate(black_box(&manifest)));
        });
    });
}

fn bench_fingerprint_of(c: &mut Criterion) {
    // The consent hot path: every request re-fingerprints the live
    // manifest so capability drift re-prompts (the M180 semantics).
    let manifest = echo_manifest();
    c.bench_function("plugins/fingerprint_of", |b| {
        b.iter(|| {
            black_box(PluginFingerprint::of(black_box(&manifest)));
        });
    });
}

fn bench_gate_allow(c: &mut Criterion) {
    // The happy path: kill switch → enable → quarantine → consent →
    // capability → the looping transport's Ran.
    let host = consented_host();
    c.bench_function("plugins/gate_allow", |b| {
        b.iter(|| {
            black_box(host.call_action(black_box("echo"), black_box("echo"), black_box("{}")));
        });
    });
}

fn bench_gate_deny_undeclared(c: &mut Criterion) {
    // The A2 path: an undeclared action is denied before any transport
    // work — the gate is the hot path for misbehaving plugins.
    let host = consented_host();
    c.bench_function("plugins/gate_deny_undeclared", |b| {
        b.iter(|| {
            black_box(host.call_action(black_box("echo"), black_box("deploy"), black_box("{}")));
        });
    });
}

criterion_group!(
    benches,
    bench_manifest_validate,
    bench_fingerprint_of,
    bench_gate_allow,
    bench_gate_deny_undeclared
);
criterion_main!(benches);
