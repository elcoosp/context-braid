//! Security-findings triage bench (M162 T2 — `docs/milestones/M162.md`):
//! the cost of folding the register through the SLA clock.
//!
//! Runs with `cargo bench -p xtask --bench security_findings_bench` (or
//! `cargo test -p xtask --bench security_findings_bench -- --bench`).
//!
//! The committed register is small; the bench pins a register at the size
//! a multi-year audit programme would reach (2,000 rows across every
//! disposition) so the gate stays a cheap check as the history grows.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use xtask::security_findings::{Day, parse_register, triage};

/// A 2,000-row register text: every fourth row fixed, mitigated, accepted
/// and planned, alternating severities.
fn study_scale_register_text() -> String {
    let mut rows = String::new();
    for n in 0..2_000 {
        let (severity, status, extra) = match n % 4 {
            0 => (
                "low",
                "fixed",
                "\nfixed = \"2026-12-20\"\nregression_test = \"xtask/src/lib.rs\"",
            ),
            1 => (
                "medium",
                "mitigated",
                "\nmitigation = \"bounded by the frame cap\"",
            ),
            2 => (
                "low",
                "accepted",
                "\nowner = \"M10\"\nmitigation = \"same-UID residual\"",
            ),
            _ => (
                "medium",
                "planned",
                "\nplan_date = \"2099-01-01\"\nowner = \"M176\"",
            ),
        };
        rows.push_str(&format!(
            "[[finding]]\nid = \"SEC-{n:04}\"\ntitle = \"row {n}\"\nseverity = \"{severity}\"\n\
             source = \"bench\"\nstatus = \"{status}\"\nopened = \"2026-12-10\"{extra}\n"
        ));
    }
    rows
}

fn bench_security_findings(c: &mut Criterion) {
    let text = study_scale_register_text();
    c.bench_function("security_findings/parse/2000", |b| {
        b.iter(|| black_box(parse_register(black_box(&text))));
    });
    let register = parse_register(&text).unwrap_or_default();
    let today = Day::parse("2026-12-29").unwrap_or(Day(0));
    c.bench_function("security_findings/triage/2000", |b| {
        b.iter(|| black_box(triage(black_box(&register), today)));
    });
}

criterion_group!(benches, bench_security_findings);
criterion_main!(benches);
