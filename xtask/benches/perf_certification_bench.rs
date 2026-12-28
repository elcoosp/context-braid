//! Performance-certification bench (M164 T1/A1 — `docs/milestones/M164.md`):
//! the cost of certifying the ledger — parse + certify at a scale the
//! certification programme could reach (3 reference machines × 1,000
//! budget rows).
//!
//! Runs with `cargo bench -p xtask --bench perf_certification_bench` (or
//! `cargo test -p xtask --bench perf_certification_bench -- --bench`).
//!
//! The committed ledger is small (three machines, no runs yet); the bench
//! pins the shape a mature ledger would have — every row measured on every
//! machine — so the CI gate stays a cheap check as the budget table and
//! the machine fleet grow.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use xtask::budgets::Budgets;
use xtask::perf_certification::{certify, parse_ledger};
use xtask::security_findings::Day;

const ROWS: usize = 1_000;
const MACHINES: [(&str, &str); 3] = [
    ("mba-base", "m-series-base"),
    ("mbp-pro", "m-series-pro"),
    ("mbp-intel", "intel"),
];

/// 1,000 budget rows at a 100-unit budget (10 % tolerance), each measured
/// on all three reference machines within budget.
fn study_scale_text() -> (String, String) {
    let mut budgets = String::from("frozen = true\n");
    let mut ledger = String::from("certified = true\n");
    for (id, class) in MACHINES {
        ledger.push_str(&format!(
            "\n[[machine]]\nid = \"{id}\"\nclass = \"{class}\"\nmodel = \"bench\"\nos = \"bench\"\n"
        ));
    }
    for n in 0..ROWS {
        budgets.push_str(&format!(
            "[budgets.row_{n:04}_ms]\nbudget = 100.0\nbaseline = \"bench\"\n"
        ));
        for (id, _) in MACHINES {
            ledger.push_str(&format!(
                "[[run]]\nmachine = \"{id}\"\nrow = \"row_{n:04}_ms\"\nvalue = {}\nmeasured_on = \"2027-03-01\"\n",
                50 + (n % 50)
            ));
        }
    }
    (budgets, ledger)
}

fn bench_perf_certification(c: &mut Criterion) {
    let (budgets_text, ledger_text) = study_scale_text();
    c.bench_function("perf_certification/parse/3000", |b| {
        b.iter(|| black_box(parse_ledger(black_box(&ledger_text))));
    });
    let budgets: Budgets = toml::from_str(&budgets_text).unwrap_or_default();
    let ledger = parse_ledger(&ledger_text).unwrap_or_default();
    let today = Day::parse("2027-03-10").unwrap_or(Day(0));
    c.bench_function("perf_certification/certify/3000", |b| {
        b.iter(|| black_box(certify(black_box(&budgets), black_box(&ledger), today)));
    });
}

criterion_group!(benches, bench_perf_certification);
criterion_main!(benches);
