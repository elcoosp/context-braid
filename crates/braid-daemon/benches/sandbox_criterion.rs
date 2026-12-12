//! Criterion bench for the M180 sandbox gate
//! (`docs/milestones/M180.md`): the consent + allow-list + escape-scan
//! hot path (check one `run_shell` invocation through the gate) so the
//! gate stays inside the M27 budget as the rule pack grows. Runs with
//! `cargo bench -p braid-daemon --bench sandbox_criterion`.

use braid_daemon::sandbox::{SandboxGate, SandboxRequest};
use braid_model::capabilities::{AllowedBinary, CapabilityModel};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

/// A representative consented gate: a rule that may run `braid git` and
/// write under `/repo/braid`, scrubbing `GH_TOKEN`.
fn consented_gate() -> (CapabilityModel, SandboxGate) {
    let model = CapabilityModel::new("r1", vec![AllowedBinary::braid(&["git"])])
        .with_write_dirs(&["/repo/braid"])
        .with_env_scrub(&["GH_TOKEN"]);
    let gate = SandboxGate::new();
    assert_eq!(gate.register(model.clone()).len(), 0, "model must validate");
    gate.grant_consent(&model);
    (model, gate)
}

fn bench_check_allow(c: &mut Criterion) {
    // The common path: a consented, allow-listed `braid git` invocation
    // passes the consent + binary + subcommand + write + escape gates
    // and is allowed.
    let (_, gate) = consented_gate();
    let req = SandboxRequest::braid("r1", "git", &["status"]);
    c.bench_function("sandbox/check_allow", |b| {
        b.iter(|| {
            black_box(gate.check(black_box(&req)));
        });
    });
}

fn bench_check_deny_unlisted(c: &mut Criterion) {
    // The A1 gate path: an unlisted binary is denied (the gate is the
    // hot path for untrusted rule packs).
    let (_, gate) = consented_gate();
    let req = SandboxRequest::absolute("r1", "/usr/bin/evil", &["--flag"]);
    c.bench_function("sandbox/check_deny_unlisted", |b| {
        b.iter(|| {
            black_box(gate.check(black_box(&req)));
        });
    });
}

fn bench_check_deny_injection(c: &mut Criterion) {
    // The T3 gate path: an argument-injection attempt is denied.
    let (_, gate) = consented_gate();
    let req = SandboxRequest::braid("r1", "git", &["status; rm -rf /"]);
    c.bench_function("sandbox/check_deny_injection", |b| {
        b.iter(|| {
            black_box(gate.check(black_box(&req)));
        });
    });
}

fn bench_consent_needs_check(c: &mut Criterion) {
    // The T2/A2 consent path: the fingerprint comparison the consent
    // ledger runs on every check.
    let (model, _) = consented_gate();
    let gate = SandboxGate::new();
    assert_eq!(gate.register(model.clone()).len(), 0, "model must validate");
    gate.grant_consent(&model);
    c.bench_function("sandbox/needs_consent_current", |b| {
        b.iter(|| {
            black_box(gate.needs_consent(black_box(&model)));
        });
    });
}

criterion_group!(
    benches,
    bench_check_allow,
    bench_check_deny_unlisted,
    bench_check_deny_injection,
    bench_consent_needs_check
);
criterion_main!(benches);
