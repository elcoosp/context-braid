//! Compatibility-engine benchmark (M23, `docs/milestones/M23.md`; the
//! `[[bench]]` target the crate manifest declares): pins the cost of the
//! `session.open` verdict the daemon computes once per accepted v2
//! connection plus the client-side re-evaluation of a negotiated daemon.
//! Runs with `cargo test -p braid-proto --bench compat_bench` or
//! `cargo bench -p braid-proto` (harness-free, prints one line). Plain
//! loop-style like `error_codes_bench`: the verdict is a handful of
//! comparisons — far below criterion's clock resolution.

use braid_proto::v2::{
    CompatMatrix, ComponentCompat, EvaluatorIdentity, PeerIdentity, compare_versions,
    evaluate_compatibility,
};
use std::hint::black_box;
use std::time::Instant;

/// The shipped-shape matrix: every component inside a two-minor window, one
/// component carrying an explicit ceiling.
fn matrix() -> CompatMatrix {
    CompatMatrix {
        schema: 1,
        release: "0.2.0".to_string(),
        protocol_majors: vec!["v1".to_string(), "v2".to_string()],
        compat: vec![
            ComponentCompat {
                component: "daemon".to_string(),
                min: "0.2.0".to_string(),
                max: None,
            },
            ComponentCompat {
                component: "extension".to_string(),
                min: "0.2.0".to_string(),
                max: Some("0.2.0".to_string()),
            },
            ComponentCompat {
                component: "host".to_string(),
                min: "0.2.0".to_string(),
                max: None,
            },
            ComponentCompat {
                component: "raycast".to_string(),
                min: "0.2.0".to_string(),
                max: None,
            },
            ComponentCompat {
                component: "cli".to_string(),
                min: "0.2.0".to_string(),
                max: None,
            },
            ComponentCompat {
                component: "app".to_string(),
                min: "0.2.0".to_string(),
                max: None,
            },
            ComponentCompat {
                component: "plugin".to_string(),
                min: "0.2.0".to_string(),
                max: None,
            },
        ],
    }
}

/// The full verdict matrix of identities the daemon sees in practice:
/// in-window, too old, too new (ceiling), v1-capped, identity-free.
fn peers() -> Vec<PeerIdentity> {
    vec![
        PeerIdentity {
            component: "raycast".to_string(),
            version: Some("0.2.0".to_string()),
            protocol_min: Some("v2".to_string()),
            protocol_max: Some("v2".to_string()),
        },
        PeerIdentity {
            component: "extension".to_string(),
            version: Some("0.1.0".to_string()),
            protocol_min: Some("v2".to_string()),
            protocol_max: Some("v2".to_string()),
        },
        PeerIdentity {
            component: "extension".to_string(),
            version: Some("9.9.9".to_string()),
            protocol_min: Some("v2".to_string()),
            protocol_max: Some("v2".to_string()),
        },
        PeerIdentity {
            component: "raycast".to_string(),
            version: Some("0.2.0".to_string()),
            protocol_min: Some("v1".to_string()),
            protocol_max: Some("v1".to_string()),
        },
        PeerIdentity {
            component: "cli".to_string(),
            version: None,
            protocol_min: None,
            protocol_max: None,
        },
    ]
}

fn evaluator() -> EvaluatorIdentity {
    EvaluatorIdentity {
        component: "daemon".to_string(),
        version: "0.2.0".to_string(),
        protocol_majors: vec!["v1".to_string(), "v2".to_string()],
    }
}

fn main() {
    const ROUNDS: usize = 20_000;
    let matrix = matrix();
    let peers = peers();
    let daemon_eval = evaluator();

    // 1. The daemon verdict per handshake: 5 identities per round.
    let started = Instant::now();
    let mut sink = 0usize;
    for _ in 0..ROUNDS {
        for peer in &peers {
            let verdict = evaluate_compatibility(&daemon_eval, peer, &matrix);
            sink += usize::from(u8::try_from(verdict.degraded_features.len()).unwrap_or(255));
        }
        black_box(&sink);
    }
    let elapsed = started.elapsed();
    let handshakes = u64::try_from(ROUNDS * peers.len()).unwrap_or(u64::MAX);
    let per_verdict_ns = elapsed.as_nanos() / u128::from(handshakes);
    println!(
        "compat_bench: {handshakes} session.open verdicts in {elapsed:.1?} ({per_verdict_ns} ns/verdict)"
    );

    // 2. The client-side re-evaluation of a negotiated daemon (A1 half 2).
    let client_eval = EvaluatorIdentity {
        component: "raycast".to_string(),
        version: "0.3.0".to_string(),
        protocol_majors: vec!["v2".to_string()],
    };
    let old_daemon = PeerIdentity {
        component: "daemon".to_string(),
        version: Some("0.1.9".to_string()),
        protocol_min: None,
        protocol_max: None,
    };
    let started = Instant::now();
    let mut sink = 0usize;
    for _ in 0..ROUNDS {
        let verdict = evaluate_compatibility(&client_eval, &old_daemon, &matrix);
        sink += usize::from(verdict.reason.len());
        black_box(&sink);
    }
    let elapsed = started.elapsed();
    let per_check_ns = elapsed.as_nanos() / u128::try_from(ROUNDS).unwrap_or(1);
    println!(
        "compat_bench: {ROUNDS} client-side daemon checks in {elapsed:.1?} ({per_check_ns} ns/check)"
    );

    // 3. The semver-ish comparison underneath both paths.
    let started = Instant::now();
    let mut sink = 0usize;
    for round in 0..ROUNDS {
        let ordering = compare_versions("0.10.3", if round % 2 == 0 { "0.2.0" } else { "1.0.0" });
        sink += usize::try_from(match ordering {
            std::cmp::Ordering::Less => 0,
            std::cmp::Ordering::Equal => 1,
            std::cmp::Ordering::Greater => 2,
        })
        .unwrap_or(0);
        black_box(&sink);
    }
    let elapsed = started.elapsed();
    let per_cmp_ns = elapsed.as_nanos() / u128::try_from(ROUNDS).unwrap_or(1);
    println!("compat_bench: {ROUNDS} compare_versions in {elapsed:.1?} ({per_cmp_ns} ns/compare)");
}
